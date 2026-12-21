use canx_core::{CanFrame, SysVarValue};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

/// Messages sent from Rust Core -> Python Worker
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreToPyMessage {
    StartNodes {
        nodes: Vec<PyNodeDescriptor>,
        sysvars: HashMap<String, SysVarValue>,
    },
    StopAll,
    FrameRx {
        frame: CanFrame,
        message_name: Option<String>,
        signals: HashMap<String, f64>,
    },
    #[serde(rename = "sysvar_changed")]
    SysVarChanged {
        name: String,
        value: SysVarValue,
    },
    RunAutomation {
        run_id: String,
        node_id: String,
        script_path: String,
        buses: Vec<String>,
    },
    PortRx {
        node_id: String,
        port: String,
        value: serde_json::Value,
    },
    UiAction {
        node_id: String,
        action: String,
        payload: serde_json::Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyNodeDescriptor {
    pub node_id: String,
    pub name: String,
    pub script_path: String,
    pub buses: Vec<String>,
}

/// Messages sent from Python Worker -> Rust Core
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PyToCoreMessage {
    Ready,
    SendFrame {
        node_id: String,
        bus_id: String,
        id: u32,
        data: Vec<u8>,
        is_extended: bool,
        is_fd: bool,
    },
    SendSignal {
        node_id: String,
        bus_id: String,
        message: String,
        signals: HashMap<String, f64>,
    },
    #[serde(rename = "set_sysvar")]
    SetSysVar {
        node_id: String,
        name: String,
        value: SysVarValue,
    },
    Log {
        node_id: String,
        level: String,
        message: String,
    },
    AutomationFinished {
        run_id: String,
        node_id: String,
        passed: bool,
        summary: String,
    },
    EmitPort {
        node_id: String,
        port: String,
        value: serde_json::Value,
    },
    PushUiState {
        node_id: String,
        state: serde_json::Value,
    },
}

pub struct PythonBridge {
    out_tx: mpsc::UnboundedSender<CoreToPyMessage>,
    child: Option<Child>,
    port: u16,
}

impl PythonBridge {
    /// Start local TCP JSON-Lines server and spawn the Python Worker process.
    pub async fn spawn(
        python_exe: &str,
        sdk_root: &Path,
        project_root: &Path,
        in_tx: mpsc::UnboundedSender<PyToCoreMessage>,
    ) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<CoreToPyMessage>();

        let existing_pypath = std::env::var("PYTHONPATH").unwrap_or_default();
        let new_pypath = if existing_pypath.is_empty() {
            sdk_root.to_string_lossy().to_string()
        } else {
            format!("{};{}", sdk_root.to_string_lossy(), existing_pypath)
        };

        let mut cmd = Command::new(python_exe);
        cmd.arg("-u")
            .arg("-m")
            .arg("canx_worker")
            .arg("--port")
            .arg(port.to_string())
            .arg("--project")
            .arg(project_root)
            .env("PYTHONPATH", new_pypath)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn()?;

        // Forward stderr lines as error logs
        if let Some(stderr) = child.stderr.take() {
            let err_tx = in_tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = err_tx.send(PyToCoreMessage::Log {
                        node_id: "python_worker".to_string(),
                        level: "error".to_string(),
                        message: line,
                    });
                }
            });
        }

        // Accept worker TCP connection and pump JSON-lines in both directions
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                let (read_half, mut write_half) = stream.into_split();

                let write_task = tokio::spawn(async move {
                    while let Some(msg) = out_rx.recv().await {
                        if let Ok(mut line) = serde_json::to_string(&msg) {
                            line.push('\n');
                            if write_half.write_all(line.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    }
                });

                let mut reader = BufReader::new(read_half).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    if let Ok(msg) = serde_json::from_str::<PyToCoreMessage>(&line) {
                        let _ = in_tx.send(msg);
                    }
                }
                write_task.abort();
            }
        });

        Ok(Self {
            out_tx,
            child: Some(child),
            port,
        })
    }

    pub fn send(&self, msg: CoreToPyMessage) {
        let _ = self.out_tx.send(msg);
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn shutdown(&mut self) {
        self.send(CoreToPyMessage::StopAll);
        if let Some(mut c) = self.child.take() {
            let _ = c.kill().await;
        }
    }
}

/// Resolve Python executable path (prefer project `.venv`, fallback to configured or `python`).
pub fn resolve_python_executable(project_root: &Path, configured: Option<&str>) -> String {
    if let Some(cfg) = configured {
        if !cfg.trim().is_empty() {
            return cfg.to_string();
        }
    }
    let venv_win: PathBuf = project_root.join(".venv").join("Scripts").join("python.exe");
    if venv_win.exists() {
        return venv_win.to_string_lossy().to_string();
    }
    let venv_unix: PathBuf = project_root.join(".venv").join("bin").join("python");
    if venv_unix.exists() {
        return venv_unix.to_string_lossy().to_string();
    }
    "python".to_string()
}
