use canx_core::{CanFrame, SysVarValue};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

/// Verdict of an individual testcase inside an Automation Test Module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestCaseVerdict {
    NotRun,
    Running,
    Passed,
    Failed,
    Skipped,
    Aborted,
}

impl Default for TestCaseVerdict {
    fn default() -> Self {
        Self::NotRun
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestNodeKind {
    Group,
    Case,
}

/// Tree node returned by Python TestSuite discovery (groups and leaf testcases).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestTreeNode {
    pub id: String,
    pub name: String,
    pub kind: TestNodeKind,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub timeout_sec: Option<f64>,
    #[serde(default)]
    pub children: Vec<TestTreeNode>,
}

/// Discovery result for an Automation Test Module's master Python file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestSuiteDiscovery {
    pub node_id: String,
    pub script_path: String,
    pub suite_name: String,
    #[serde(default)]
    pub is_legacy_single: bool,
    #[serde(default)]
    pub tree: Vec<TestTreeNode>,
    #[serde(default)]
    pub total_cases: usize,
    #[serde(default)]
    pub error: Option<String>,
}

/// Structured step or log entry emitted by a running testcase for Test Observer & reports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestStepEvent {
    pub timestamp_ms: u64,
    pub elapsed_ms: u64,
    pub case_id: String,
    pub case_name: String,
    /// "step" | "pass" | "fail" | "warn" | "info" | "error"
    pub level: String,
    pub message: String,
    #[serde(default)]
    pub detail: Option<String>,
}

/// Live or final execution status of a single testcase.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestCaseRuntime {
    pub case_id: String,
    pub name: String,
    #[serde(default)]
    pub group_path: Vec<String>,
    pub verdict: TestCaseVerdict,
    pub runtime_ms: u64,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestRunStatus {
    Idle,
    Running,
    Paused,
    Completed,
    Stopped,
    Error,
}

impl Default for TestRunStatus {
    fn default() -> Self {
        Self::Idle
    }
}

/// Full live/latest execution snapshot of a Test Module for UI synchronization and reporting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestRunSnapshot {
    pub node_id: String,
    pub run_id: Option<String>,
    pub suite_name: String,
    pub script_path: String,
    pub status: TestRunStatus,
    pub stop_on_fail: bool,
    pub total_selected: usize,
    pub executed_count: usize,
    pub passed_count: usize,
    pub failed_count: usize,
    pub aborted_count: usize,
    pub skipped_count: usize,
    pub current_case_id: Option<String>,
    pub started_at_ms: Option<u64>,
    pub elapsed_ms: u64,
    pub summary: String,
    pub cases: HashMap<String, TestCaseRuntime>,
    pub steps: Vec<TestStepEvent>,
}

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
        #[serde(default)]
        case_ids: Option<Vec<String>>,
        #[serde(default)]
        stop_on_fail: bool,
    },
    PauseAutomation {
        run_id: String,
    },
    ResumeAutomation {
        run_id: String,
    },
    StopAutomation {
        run_id: String,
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
    #[serde(rename = "set_node_enabled")]
    SetNodeEnabled {
        node_id: String,
        enabled: bool,
    },
    #[serde(rename = "update_node_buses")]
    UpdateNodeBuses {
        node_id: String,
        buses: Vec<String>,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyNodeDescriptor {
    pub node_id: String,
    pub name: String,
    pub script_path: String,
    pub buses: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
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
    TestSuiteStarted {
        run_id: String,
        node_id: String,
        suite_name: String,
        total_cases: usize,
        #[serde(default)]
        case_order: Vec<String>,
    },
    TestCaseStarted {
        run_id: String,
        node_id: String,
        case_id: String,
        name: String,
        #[serde(default)]
        group_path: Vec<String>,
        timestamp_ms: u64,
    },
    TestStep {
        run_id: String,
        node_id: String,
        step: TestStepEvent,
    },
    TestCaseFinished {
        run_id: String,
        node_id: String,
        case_id: String,
        name: String,
        #[serde(default)]
        group_path: Vec<String>,
        verdict: TestCaseVerdict,
        runtime_ms: u64,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        error: Option<String>,
        timestamp_ms: u64,
    },
    TestRunPaused {
        run_id: String,
        node_id: String,
        paused: bool,
    },
    AutomationFinished {
        run_id: String,
        node_id: String,
        passed: bool,
        summary: String,
        #[serde(default)]
        stopped: bool,
        #[serde(default)]
        total_cases: usize,
        #[serde(default)]
        passed_count: usize,
        #[serde(default)]
        failed_count: usize,
        #[serde(default)]
        aborted_count: usize,
        #[serde(default)]
        runtime_ms: u64,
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
            .env("PYTHONIOENCODING", "utf-8")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        {
            // Prevent transient console window flashes in portable GUI builds
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        let mut child = cmd.spawn()?;

        // Drain stdout continuously (forwarding as info logs) so heavy `print()` never fills the OS pipe and deadlocks the worker!
        if let Some(stdout) = child.stdout.take() {
            let out_log_tx = in_tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let _ = out_log_tx.send(PyToCoreMessage::Log {
                        node_id: "python_worker".to_string(),
                        level: "info".to_string(),
                        message: line,
                    });
                }
            });
        }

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

/// Discover the TestSuite tree from a master Python test script in a short-lived isolated process.
/// Works even when Measurement is Idle and always reflects latest edits on disk.
pub async fn discover_test_suite(
    python_exe: &str,
    sdk_root: &Path,
    project_root: &Path,
    node_id: &str,
    script_path: &str,
) -> TestSuiteDiscovery {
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
        .arg("--discover")
        .arg(script_path)
        .arg("--project")
        .arg(project_root)
        .arg("--node-id")
        .arg(node_id)
        .env("PYTHONPATH", new_pypath)
        .env("PYTHONIOENCODING", "utf-8")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        // Hide transient console window on Windows GUI builds
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    match cmd.output().await {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            // Parse the last non-empty JSON line (in case user script printed something at import time)
            for line in stdout.lines().rev() {
                let trimmed = line.trim();
                if trimmed.starts_with('{') {
                    if let Ok(parsed) = serde_json::from_str::<TestSuiteDiscovery>(trimmed) {
                        return parsed;
                    }
                }
            }
            TestSuiteDiscovery {
                node_id: node_id.to_string(),
                script_path: script_path.to_string(),
                suite_name: node_id.to_string(),
                is_legacy_single: false,
                tree: vec![],
                total_cases: 0,
                error: Some(format!(
                    "Failed to parse discovery output.\nstdout: {}\nstderr: {}",
                    stdout.trim(),
                    stderr.trim()
                )),
            }
        }
        Err(e) => TestSuiteDiscovery {
            node_id: node_id.to_string(),
            script_path: script_path.to_string(),
            suite_name: node_id.to_string(),
            is_legacy_single: false,
            tree: vec![],
            total_cases: 0,
            error: Some(format!("Failed to launch Python ({}): {}", python_exe, e)),
        },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn py_node_descriptor_defaults_enabled_true() {
        let json = r#"{"node_id":"n1","name":"N1","script_path":"n1.py","buses":["bus_a"]}"#;
        let desc: PyNodeDescriptor = serde_json::from_str(json).expect("deserialize descriptor");
        assert!(desc.enabled);
        assert_eq!(desc.buses, vec!["bus_a"]);

        let json_disabled =
            r#"{"node_id":"n2","name":"N2","script_path":"n2.py","buses":[],"enabled":false}"#;
        let desc_disabled: PyNodeDescriptor =
            serde_json::from_str(json_disabled).expect("deserialize disabled descriptor");
        assert!(!desc_disabled.enabled);
        assert!(desc_disabled.buses.is_empty());
    }

    #[test]
    fn core_to_py_message_renames_preserved_and_added() {
        let enable_msg = CoreToPyMessage::SetNodeEnabled {
            node_id: "ecu_1".to_string(),
            enabled: false,
        };
        let v1: serde_json::Value = serde_json::to_value(&enable_msg).unwrap();
        assert_eq!(v1["type"], "set_node_enabled");
        assert_eq!(v1["node_id"], "ecu_1");
        assert_eq!(v1["enabled"], false);

        let buses_msg = CoreToPyMessage::UpdateNodeBuses {
            node_id: "ecu_1".to_string(),
            buses: vec!["bus_1".to_string(), "bus_2".to_string()],
        };
        let v2: serde_json::Value = serde_json::to_value(&buses_msg).unwrap();
        assert_eq!(v2["type"], "update_node_buses");
        assert_eq!(v2["node_id"], "ecu_1");
        assert_eq!(v2["buses"], serde_json::json!(["bus_1", "bus_2"]));

        let sv_msg = CoreToPyMessage::SysVarChanged {
            name: "G::X".to_string(),
            value: SysVarValue::Int(42),
        };
        let v3: serde_json::Value = serde_json::to_value(&sv_msg).unwrap();
        assert_eq!(v3["type"], "sysvar_changed");
    }
}
