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

/// Key-value metadata pair for CANoe-style Test Report tables.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReportKeyValue {
    pub key: String,
    pub value: String,
}

/// External requirement/document hyperlink reference.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportExternalRef {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub description: String,
}

/// Requirement tag attached to a testcase.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportRequirement {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
}

/// Single row inside a batch verification CheckTable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportCheckRow {
    pub name: String,
    pub expected: String,
    pub actual: String,
    #[serde(default)]
    pub tolerance: Option<String>,
    #[serde(default)]
    pub unit: String,
    /// "pass" | "fail" | "warn" | "info"
    pub verdict: String,
}

/// Signal waveform series rendered as inline SVG in reports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportChartSeries {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub color: Option<String>,
    pub points: Vec<[f64; 2]>,
}

/// Horizontal threshold/limit reference line on a waveform chart.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportChartThreshold {
    pub value: f64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub color: Option<String>,
}

/// Captured CAN/CAN-FD frame row with decoded signals summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportTraceFrameRow {
    pub timestamp_sec: f64,
    pub bus_id: String,
    pub channel: u8,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub direction: String,
    pub dlc: u8,
    pub data_hex: String,
    #[serde(default)]
    pub message_name: Option<String>,
    #[serde(default)]
    pub signals_summary: String,
}

/// Structured rich content block embedded inside a TestStepEvent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReportBlock {
    Table {
        title: String,
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        #[serde(default)]
        cell_styles: HashMap<String, String>,
        #[serde(default)]
        status: Option<String>,
    },
    KvTable {
        title: String,
        items: Vec<ReportKeyValue>,
    },
    CheckTable {
        title: String,
        rows: Vec<ReportCheckRow>,
    },
    Image {
        caption: String,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        data_uri: Option<String>,
        #[serde(default)]
        width: Option<String>,
        #[serde(default)]
        height: Option<String>,
    },
    Chart {
        title: String,
        #[serde(default)]
        x_label: String,
        #[serde(default)]
        y_label: String,
        series: Vec<ReportChartSeries>,
        #[serde(default)]
        thresholds: Vec<ReportChartThreshold>,
    },
    TraceSnippet {
        title: String,
        frames: Vec<ReportTraceFrameRow>,
    },
    HexDump {
        title: String,
        data: Vec<u8>,
        #[serde(default)]
        annotation: String,
    },
    Code {
        title: String,
        content: String,
        #[serde(default)]
        lang: String,
    },
    Comment {
        text: String,
    },
    ExternalRef {
        title: String,
        url: String,
        #[serde(default)]
        description: String,
    },
    Html {
        #[serde(default)]
        title: String,
        html: String,
    },
}

/// Aggregated report header metadata collected from config, engine environment, and Python SDK.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestReportMetadata {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub sut_info: Vec<ReportKeyValue>,
    #[serde(default)]
    pub engineer_info: Vec<ReportKeyValue>,
    #[serde(default)]
    pub setup_info: Vec<ReportKeyValue>,
    #[serde(default)]
    pub external_refs: Vec<ReportExternalRef>,
    #[serde(default)]
    pub environment_info: Vec<ReportKeyValue>,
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
    pub req_ids: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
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
    #[serde(default)]
    pub ident: Option<String>,
    /// "before_all" | "before_each" | "body" | "after_each" | "after_all"
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub indent: u8,
    #[serde(default)]
    pub block: Option<ReportBlock>,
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
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub req_ids: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub requirements: Vec<ReportRequirement>,
    #[serde(default)]
    pub comments: Vec<String>,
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
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    pub elapsed_ms: u64,
    pub summary: String,
    pub cases: HashMap<String, TestCaseRuntime>,
    pub steps: Vec<TestStepEvent>,
    #[serde(default)]
    pub tree: Vec<TestTreeNode>,
    #[serde(default)]
    pub report_meta: TestReportMetadata,
    #[serde(default)]
    pub last_saved_reports: Vec<String>,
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
    ReportCaptureResponse {
        req_id: String,
        ok: bool,
        data: serde_json::Value,
        #[serde(default)]
        error: Option<String>,
    },
    RtResponse {
        req_id: String,
        ok: bool,
        data: serde_json::Value,
        #[serde(default)]
        error: Option<String>,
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
        #[serde(default)]
        tree: Vec<TestTreeNode>,
    },
    TestCaseStarted {
        run_id: String,
        node_id: String,
        case_id: String,
        name: String,
        #[serde(default)]
        group_path: Vec<String>,
        timestamp_ms: u64,
        #[serde(default)]
        description: String,
        #[serde(default)]
        req_ids: Vec<String>,
        #[serde(default)]
        tags: Vec<String>,
    },
    TestReportMeta {
        run_id: String,
        node_id: String,
        #[serde(default)]
        case_id: Option<String>,
        action: String,
        #[serde(default)]
        key: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        extra: Option<String>,
    },
    RequestReportCapture {
        run_id: String,
        node_id: String,
        req_id: String,
        kind: String,
        params: serde_json::Value,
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
    RtCommand {
        req_id: String,
        owner_id: String,
        op: String,
        #[serde(default)]
        params: serde_json::Value,
    },
    UpdateFrameFilter {
        node_id: String,
        bus_ids: Vec<String>,
        can_ids: Vec<u32>,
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

    #[test]
    fn rt_messages_serde_roundtrip_and_defaults() {
        let resp = CoreToPyMessage::RtResponse {
            req_id: "req-1".to_string(),
            ok: true,
            data: serde_json::json!({"task_id": "t1"}),
            error: None,
        };
        let resp_val: serde_json::Value = serde_json::to_value(&resp).unwrap();
        assert_eq!(resp_val["type"], "rt_response");
        assert_eq!(resp_val["req_id"], "req-1");
        assert_eq!(resp_val["ok"], true);
        assert_eq!(resp_val["data"]["task_id"], "t1");

        let resp_minimal: CoreToPyMessage =
            serde_json::from_str(r#"{"type":"rt_response","req_id":"r2","ok":false,"data":{}}"#)
                .expect("deserialize minimal rt_response");
        match resp_minimal {
            CoreToPyMessage::RtResponse {
                req_id,
                ok,
                data,
                error,
            } => {
                assert_eq!(req_id, "r2");
                assert!(!ok);
                assert_eq!(data, serde_json::json!({}));
                assert_eq!(error, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let cmd_json = r#"{"type":"rt_command","req_id":"r3","owner_id":"auto:run1","op":"cyclic.start"}"#;
        let cmd: PyToCoreMessage = serde_json::from_str(cmd_json).expect("deserialize rt_command");
        match &cmd {
            PyToCoreMessage::RtCommand {
                req_id,
                owner_id,
                op,
                params,
            } => {
                assert_eq!(req_id, "r3");
                assert_eq!(owner_id, "auto:run1");
                assert_eq!(op, "cyclic.start");
                assert_eq!(params, &serde_json::Value::Null);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let cmd_val: serde_json::Value = serde_json::to_value(&cmd).unwrap();
        assert_eq!(cmd_val["type"], "rt_command");
        assert_eq!(cmd_val["owner_id"], "auto:run1");

        let filter_msg = PyToCoreMessage::UpdateFrameFilter {
            node_id: "ecu_bms".to_string(),
            bus_ids: vec!["bus_pt".to_string()],
            can_ids: vec![0x100, 0x201],
        };
        let filter_str = serde_json::to_string(&filter_msg).unwrap();
        let filter_val: serde_json::Value = serde_json::from_str(&filter_str).unwrap();
        assert_eq!(filter_val["type"], "update_frame_filter");
        assert_eq!(filter_val["node_id"], "ecu_bms");
        assert_eq!(filter_val["bus_ids"], serde_json::json!(["bus_pt"]));
        assert_eq!(filter_val["can_ids"], serde_json::json!([256, 513]));

        let filter_roundtrip: PyToCoreMessage = serde_json::from_str(&filter_str).unwrap();
        match filter_roundtrip {
            PyToCoreMessage::UpdateFrameFilter {
                node_id,
                bus_ids,
                can_ids,
            } => {
                assert_eq!(node_id, "ecu_bms");
                assert_eq!(bus_ids, vec!["bus_pt"]);
                assert_eq!(can_ids, vec![0x100, 0x201]);
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let set_sv_json = r#"{"type":"set_sysvar","node_id":"n1","name":"G::X","value":{"type":"int","value":7}}"#;
        let set_sv: PyToCoreMessage = serde_json::from_str(set_sv_json).expect("set_sysvar preserved");
        assert!(matches!(set_sv, PyToCoreMessage::SetSysVar { .. }));
    }
}
