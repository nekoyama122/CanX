use canx_codec::{DbcDatabase, LogRecording};
use canx_core::{
    BusMode, CanFrame, CanxProject, FrameDirection, MeasurementState, NodeKind, NodeLogEvent,
    ReplayPlaybackState, ReplayStatusEvent, SysVarDef, SysVarStore, SysVarValue, TopologyEdge,
    TopologyNode,
};
use canx_hal::{
    scan_all_hardware, set_custom_vxlapi_path, CanDriver, ChannelBitTiming, ChannelRuntimeStats,
    DetectedDevice, HalError, HardwareScanResult, VectorXlChannelSession, VirtualVn1630Driver,
};
use canx_mcp::{BoxFuture, McpBackend};
use canx_pybridge::{
    discover_test_suite as py_discover_test_suite, generate_python_stubs,
    resolve_python_executable, CoreToPyMessage, PyNodeDescriptor, PyToCoreMessage, PythonBridge,
    TestCaseRuntime, TestCaseVerdict, TestRunSnapshot, TestRunStatus, TestStepEvent,
    TestSuiteDiscovery, TestTreeNode,
};
use canx_storage::{
    FixedTraceRow, ScopeBuffer, ScopeSeriesWindow, TraceBuffer, TracePage, TraceQuery, TraceStatRow,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Mutex as AsyncMutex};
use tokio::sync::broadcast::error::RecvError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeMoveInput {
    pub id: String,
    pub x: f64,
    pub y: f64,
}

#[inline]
pub fn frame_requires_can_fd(f: &CanFrame) -> bool {
    f.is_fd || f.brs || f.esi || f.data.len() > 8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentProjectEntry {
    pub name: String,
    pub path: String,
    pub last_opened_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomModuleEvent {
    /// "port_rx" | "port_tx" | "ui_state"
    pub kind: String,
    pub node_id: String,
    pub port: Option<String>,
    pub value: Value,
    pub timestamp_us: u64,
}

struct ReplaySession {
    node_id: String,
    bus_id: String,
    recording: LogRecording,
    state: ReplayPlaybackState,
    current_index: usize,
    current_us: u64,
    speed: f64,
    loop_playback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationResult {
    pub run_id: String,
    pub node_id: String,
    pub passed: bool,
    pub summary: String,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub total_cases: usize,
    #[serde(default)]
    pub passed_count: usize,
    #[serde(default)]
    pub failed_count: usize,
    #[serde(default)]
    pub aborted_count: usize,
    #[serde(default)]
    pub runtime_ms: u64,
    #[serde(default)]
    pub cases: Vec<TestCaseRuntime>,
}

pub struct CanxEngine {
    pub project_root: RwLock<PathBuf>,
    pub demo_template_dir: RwLock<PathBuf>,
    pub sdk_root: PathBuf,
    pub project: RwLock<CanxProject>,
    pub dirty: AtomicBool,
    pub bus_dbcs: RwLock<HashMap<String, DbcDatabase>>,
    pub sysvars: Arc<SysVarStore>,
    pub trace: Arc<TraceBuffer>,
    pub scope: Arc<ScopeBuffer>,
    pub virtual_vn1630: Arc<VirtualVn1630Driver>,
    pub state: RwLock<MeasurementState>,
    pub start_instant: RwLock<Option<Instant>>,
    pub safe_mode_unlocked: AtomicBool,
    pub mcp_url: RwLock<String>,
    pub node_logs: RwLock<Vec<NodeLogEvent>>,
    pub custom_events: broadcast::Sender<CustomModuleEvent>,
    pub project_events: broadcast::Sender<CanxProject>,
    pub sysvar_events: broadcast::Sender<()>,
    pub workspace_events: broadcast::Sender<()>,
    pub replay_events: broadcast::Sender<()>,
    pub trace_events: broadcast::Sender<()>,
    pub measurement_events: broadcast::Sender<MeasurementState>,
    pub test_run_events: broadcast::Sender<TestRunSnapshot>,
    pub test_runs: RwLock<HashMap<String, TestRunSnapshot>>,
    pub xcp_manager: RwLock<Option<Arc<canx_xcp::XcpManager>>>,
    pub xcp_events: broadcast::Sender<String>,
    /// O(1) hot-path cache: (node_id, symbol) -> [sysvar_name]
    pub xcp_sysvar_index: RwLock<HashMap<(String, String), Vec<String>>>,
    /// O(1) reverse cache: sysvar_name -> [(node_id, characteristic_symbol)]
    pub xcp_cal_sysvar_index: RwLock<HashMap<String, Vec<(String, String)>>>,
    pub has_xcp_sysvar_bindings: AtomicBool,
    pub port_values: RwLock<HashMap<(String, String), Value>>,
    pub module_ui_states: RwLock<HashMap<String, Value>>,
    pub latest_signals: RwLock<HashMap<String, f64>>,
    last_hardware_scan: RwLock<Option<HardwareScanResult>>,
    discover_cache: RwLock<HashMap<String, (u128, TestSuiteDiscovery)>>,
    real_xl_sessions: RwLock<HashMap<String, Vec<Arc<VectorXlChannelSession>>>>,
    real_rx_stop: Arc<AtomicBool>,
    replays: RwLock<HashMap<String, ReplaySession>>,
    replay_active_tx: watch::Sender<bool>,
    replay_active_rx: watch::Receiver<bool>,
    measurement_active_tx: watch::Sender<bool>,
    measurement_active_rx: watch::Receiver<bool>,
    has_wildcard_py_listener: AtomicBool,
    py_subscribed_buses: RwLock<HashSet<String>>,
    py_ecu_nodes_buses: RwLock<HashMap<String, Vec<String>>>,
    py_active_auto_buses: RwLock<HashMap<String, Vec<String>>>,
    py_bridge: AsyncMutex<Option<PythonBridge>>,
    tx_warn_throttle: RwLock<HashMap<(String, String), Instant>>,
    auto_waiters: RwLock<HashMap<String, oneshot::Sender<AutomationResult>>>,
    active_run_by_node: RwLock<HashMap<String, String>>,
    run_case_orders: RwLock<HashMap<String, Vec<String>>>,
}

impl CanxEngine {
    pub fn new(project_root: PathBuf, sdk_root: PathBuf) -> Arc<Self> {
        // Restore user-configured Vector XL DLL override (if any) before any hardware scans
        if let Some(saved_dll) = load_hardware_settings_file().vxlapi64_path {
            set_custom_vxlapi_path(Some(saved_dll));
        }

        let project = load_project_or_default(&project_root);
        let sysvars = Arc::new(SysVarStore::new());
        load_sysvars_file(&project_root, &sysvars);
        let (custom_events, _) = broadcast::channel(512);
        let (project_events, _) = broadcast::channel(128);
        let (sysvar_events, _) = broadcast::channel(128);
        let (workspace_events, _) = broadcast::channel(128);
        let (replay_events, _) = broadcast::channel(128);
        let (trace_events, _) = broadcast::channel(128);
        let (measurement_events, _) = broadcast::channel(64);
        let (test_run_events, _) = broadcast::channel(512);
        let (xcp_events, _) = broadcast::channel(256);
        let (replay_active_tx, replay_active_rx) = watch::channel(false);
        let (measurement_active_tx, measurement_active_rx) = watch::channel(false);

        let module_ui_states = project.module_ui_states.clone();
        let engine = Arc::new(Self {
            project_root: RwLock::new(project_root.clone()),
            demo_template_dir: RwLock::new(project_root),
            sdk_root,
            project: RwLock::new(project),
            dirty: AtomicBool::new(false),
            bus_dbcs: RwLock::new(HashMap::new()),
            sysvars,
            trace: Arc::new(TraceBuffer::new(200_000)),
            scope: Arc::new(ScopeBuffer::new(50_000)),
            virtual_vn1630: Arc::new(VirtualVn1630Driver::new("VN1630-VIRT-0001")),
            state: RwLock::new(MeasurementState::Idle),
            start_instant: RwLock::new(None),
            safe_mode_unlocked: AtomicBool::new(false),
            mcp_url: RwLock::new(String::new()),
            node_logs: RwLock::new(Vec::new()),
            custom_events,
            project_events,
            sysvar_events,
            workspace_events,
            replay_events,
            trace_events,
            measurement_events,
            test_run_events,
            test_runs: RwLock::new(HashMap::new()),
            xcp_manager: RwLock::new(None),
            xcp_events,
            xcp_sysvar_index: RwLock::new(HashMap::new()),
            xcp_cal_sysvar_index: RwLock::new(HashMap::new()),
            has_xcp_sysvar_bindings: AtomicBool::new(false),
            port_values: RwLock::new(HashMap::new()),
            module_ui_states: RwLock::new(module_ui_states),
            latest_signals: RwLock::new(HashMap::new()),
            last_hardware_scan: RwLock::new(None),
            discover_cache: RwLock::new(HashMap::new()),
            real_xl_sessions: RwLock::new(HashMap::new()),
            real_rx_stop: Arc::new(AtomicBool::new(true)),
            replays: RwLock::new(HashMap::new()),
            replay_active_tx,
            replay_active_rx,
            measurement_active_tx,
            measurement_active_rx,
            has_wildcard_py_listener: AtomicBool::new(false),
            py_subscribed_buses: RwLock::new(HashSet::new()),
            py_ecu_nodes_buses: RwLock::new(HashMap::new()),
            py_active_auto_buses: RwLock::new(HashMap::new()),
            py_bridge: AsyncMutex::new(None),
            tx_warn_throttle: RwLock::new(HashMap::new()),
            auto_waiters: RwLock::new(HashMap::new()),
            active_run_by_node: RwLock::new(HashMap::new()),
            run_case_orders: RwLock::new(HashMap::new()),
        });

        engine.reload_all_dbcs();
        engine.reload_all_replays();
        engine.sync_stubs();
        // Initialize XCP manager with Weak bridge and forward session change events
        let xcp_bridge = crate::xcp_engine::EngineXcpBridge::new(Arc::downgrade(&engine));
        let xcp_mgr = canx_xcp::XcpManager::new(xcp_bridge);
        let mut xcp_rx = xcp_mgr.events_tx.subscribe();
        let xcp_ev_tx = engine.xcp_events.clone();
        tokio::spawn(async move {
            loop {
                match xcp_rx.recv().await {
                    Ok(nid) => {
                        let _ = xcp_ev_tx.send(nid);
                    }
                    Err(RecvError::Lagged(_)) => {
                        let _ = xcp_ev_tx.send(String::new());
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });
        *engine.xcp_manager.write() = Some(xcp_mgr);
        engine.sync_xcp_sessions_from_project();
        engine.spawn_background_loops();
        engine
    }

    fn spawn_background_loops(self: &Arc<Self>) {
        // 1. Periodic virtual bus-load ticker (1 Hz, zero idle wakeups when Idle)
        let drv = self.virtual_vn1630.clone();
        let mut meas_rx = self.measurement_active_rx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                while !*meas_rx.borrow_and_update() {
                    if meas_rx.changed().await.is_err() {
                        return;
                    }
                    ticker.reset();
                }
                ticker.tick().await;
                if *meas_rx.borrow() {
                    drv.tick_bus_load();
                }
            }
        });

        // 2. SysVar change -> Scope recording (including nested Struct numeric fields!) + Python Worker + UI broadcast
        let eng_sv = self.clone();
        tokio::spawn(async move {
            let mut rx = eng_sv.sysvars.subscribe();
            loop {
                match rx.recv().await {
                    Ok(ev) => {
                        for (path, num) in ev.value.flatten_numeric(&ev.name) {
                            let key = format!("sysvar::{}", path);
                            eng_sv.scope.push(&key, ev.timestamp_us, num);
                        }
                        let _ = eng_sv.sysvar_events.send(());
                        if !ev.source.starts_with("xcp:") {
                            let eng_xcp = eng_sv.clone();
                            let sv_name = ev.name.clone();
                            let sv_val = ev.value.clone();
                            let sv_src = ev.source.clone();
                            tokio::spawn(async move {
                                eng_xcp
                                    .handle_external_sysvar_for_xcp(&sv_name, &sv_val, &sv_src)
                                    .await;
                            });
                        }
                        if let Some(ref bridge) = *eng_sv.py_bridge.lock().await {
                            bridge.send(CoreToPyMessage::SysVarChanged {
                                name: ev.name,
                                value: ev.value,
                            });
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            "SysVar broadcast consumer lagged by {} event(s); resyncing UI notification.",
                            skipped
                        );
                        let _ = eng_sv.sysvar_events.send(());
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });

        // 3. Isolated Log Replay ticker (20 ms granularity, zero idle wakeups when paused/stopped)
        let eng_rep = self.clone();
        let mut rep_rx = self.replay_active_rx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(20));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                while !*rep_rx.borrow_and_update() {
                    if rep_rx.changed().await.is_err() {
                        return;
                    }
                    ticker.reset();
                }

                ticker.tick().await;
                if !*rep_rx.borrow() {
                    continue;
                }

                let mut frames_to_emit: Vec<CanFrame> = Vec::new();
                let mut buses_wrapped: Vec<String> = Vec::new();
                let mut replay_state_changed = false;
                {
                    let mut replays = eng_rep.replays.write();
                    for sess in replays.values_mut() {
                        if sess.state != ReplayPlaybackState::Playing || sess.recording.frames.is_empty() {
                            continue;
                        }
                        let advance_us = (20_000.0 * sess.speed).max(1000.0) as u64;
                        sess.current_us = sess.current_us.saturating_add(advance_us);

                        while sess.current_index < sess.recording.frames.len() {
                            let f = &sess.recording.frames[sess.current_index];
                            if f.timestamp_us <= sess.current_us {
                                let mut emitted = f.clone();
                                emitted.bus_id = sess.bus_id.clone();
                                emitted.direction = FrameDirection::Replay;
                                emitted.source = format!("replay:{}", sess.node_id);
                                frames_to_emit.push(emitted);
                                sess.current_index += 1;
                            } else {
                                break;
                            }
                        }

                        if sess.current_index >= sess.recording.frames.len() {
                            if sess.loop_playback {
                                sess.current_index = 0;
                                sess.current_us = 0;
                                buses_wrapped.push(sess.bus_id.clone());
                            } else {
                                sess.state = ReplayPlaybackState::Stopped;
                                replay_state_changed = true;
                            }
                        }
                    }
                }
                for f in frames_to_emit {
                    eng_rep.ingest_replay_frame(f);
                }
                for bid in buses_wrapped {
                    eng_rep.scope.clear_prefix(&format!("{}::", bid));
                }
                if replay_state_changed {
                    eng_rep.sync_replay_active();
                    let _ = eng_rep.replay_events.send(());
                }
            }
        });
    }

    fn sync_replay_active(&self) {
        let has_playing = self
            .replays
            .read()
            .values()
            .any(|s| s.state == ReplayPlaybackState::Playing && !s.recording.frames.is_empty());
        let _ = self.replay_active_tx.send(has_playing);
    }

    fn recompute_py_listeners(&self) {
        let enabled_buses: HashSet<String> = {
            let proj = self.project.read();
            proj.nodes
                .iter()
                .filter_map(|n| match &n.kind {
                    NodeKind::CanBus(c) if c.enabled => Some(n.id.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut buses = HashSet::new();
        {
            let ecu_buses = self.py_ecu_nodes_buses.read();
            for list in ecu_buses.values() {
                for b in list {
                    if enabled_buses.contains(b) {
                        buses.insert(b.clone());
                    }
                }
            }
        }
        {
            let auto_buses = self.py_active_auto_buses.read();
            for list in auto_buses.values() {
                for b in list {
                    if enabled_buses.contains(b) {
                        buses.insert(b.clone());
                    }
                }
            }
        }
        self.has_wildcard_py_listener.store(false, Ordering::Relaxed);
        *self.py_subscribed_buses.write() = buses;
    }

    fn refresh_py_ecu_buses_and_push(&self) {
        let is_running = *self.state.read() == MeasurementState::Running;
        let updates: Vec<(String, Vec<String>, bool)> = {
            let proj = self.project.read();
            proj.nodes
                .iter()
                .filter_map(|n| match &n.kind {
                    NodeKind::EcuNode(_) => {
                        Some((n.id.clone(), enabled_connected_buses(&proj, &n.id), n.is_enabled()))
                    }
                    NodeKind::CustomModule(cm)
                        if cm.enable_python && !cm.script_path.trim().is_empty() =>
                    {
                        Some((n.id.clone(), enabled_connected_buses(&proj, &n.id), n.is_enabled()))
                    }
                    _ => None,
                })
                .collect()
        };

        if is_running {
            let mut map = self.py_ecu_nodes_buses.write();
            map.clear();
            for (nid, buses, enabled) in &updates {
                if *enabled && !buses.is_empty() {
                    map.insert(nid.clone(), buses.clone());
                }
            }
        } else {
            self.py_ecu_nodes_buses.write().clear();
        }
        self.recompute_py_listeners();

        if is_running {
            if let Ok(guard) = self.py_bridge.try_lock() {
                if let Some(ref bridge) = *guard {
                    for (nid, buses, _) in updates {
                        bridge.send(CoreToPyMessage::UpdateNodeBuses {
                            node_id: nid,
                            buses,
                        });
                    }
                }
            }
        }
    }

    #[inline]
    fn has_py_listener_for_bus(&self, bus_id: &str) -> bool {
        if self.has_wildcard_py_listener.load(Ordering::Relaxed) {
            return true;
        }
        self.py_subscribed_buses.read().contains(bus_id)
    }

    pub fn now_us(&self) -> u64 {
        self.start_instant
            .read()
            .map(|t| t.elapsed().as_micros() as u64)
            .unwrap_or(0)
    }

    pub fn write_mcp_config(&self, mcp_url: &str) {
        *self.mcp_url.write() = mcp_url.to_string();
        let root = self.project_root.read().clone();
        let cfg = json!({
            "mcpServers": {
                "canx": {
                    "type": "http",
                    "url": mcp_url
                }
            }
        });
        if let Ok(text) = serde_json::to_string_pretty(&cfg) {
            let _ = std::fs::write(root.join(".mcp.json"), text);
        }
    }

    pub fn mark_dirty(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            let _ = self.workspace_events.send(());
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Relaxed)
    }

    pub fn list_recent_projects(&self) -> Vec<RecentProjectEntry> {
        load_recent_projects_file()
    }

    pub fn record_recent_project(&self, name: &str, dir: &Path) {
        let mut list = load_recent_projects_file();
        let canonical = dir
            .canonicalize()
            .unwrap_or_else(|_| dir.to_path_buf())
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();
        list.retain(|e| !e.path.eq_ignore_ascii_case(&canonical));
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        list.insert(
            0,
            RecentProjectEntry {
                name: name.to_string(),
                path: canonical,
                last_opened_ms: now_ms,
            },
        );
        list.truncate(12);
        save_recent_projects_file(&list);
    }

    pub fn load_project(&self, raw_path: PathBuf) -> Result<CanxProject, String> {
        // Support selecting either the project folder OR the project.canx.yaml file itself
        let dir = if raw_path.is_file() {
            raw_path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or(raw_path)
        } else {
            raw_path
        };

        let yaml_path = dir.join("project.canx.yaml");
        let text = std::fs::read_to_string(&yaml_path)
            .map_err(|e| format!("无法读取工程文件 {}: {}", yaml_path.display(), e))?;
        let proj: CanxProject = serde_yaml::from_str(&text)
            .map_err(|e| format!("工程配置文件格式无效 (project.canx.yaml): {}", e))?;

        // Clear all previous project runtime state cleanly
        self.trace.clear();
        self.scope.clear();
        self.node_logs.write().clear();
        self.port_values.write().clear();
        *self.module_ui_states.write() = proj.module_ui_states.clone();
        self.latest_signals.write().clear();
        self.replays.write().clear();
        self.test_runs.write().clear();
        self.discover_cache.write().clear();
        self.active_run_by_node.write().clear();
        self.run_case_orders.write().clear();
        self.tx_warn_throttle.write().clear();

        *self.project_root.write() = dir.clone();
        *self.project.write() = proj.clone();
        load_sysvars_file(&dir, &self.sysvars);
        self.apply_virtual_channel_settings();
        self.reload_all_dbcs();
        self.reload_all_replays();
        self.sync_stubs();
        self.sync_xcp_sessions_from_project();
        let mcp_url = self.mcp_url.read().clone();
        if !mcp_url.is_empty() {
            self.write_mcp_config(&mcp_url);
        }

        self.dirty.store(false, Ordering::Relaxed);
        self.record_recent_project(&proj.name, &dir);
        let _ = self.project_events.send(proj.clone());
        let _ = self.sysvar_events.send(());
        let _ = self.replay_events.send(());
        let _ = self.workspace_events.send(());
        Ok(proj)
    }

    /// Safely open a project (stops active measurement first so real hardware handles are released cleanly).
    pub async fn open_project(&self, raw_path: PathBuf) -> Result<CanxProject, String> {
        if *self.state.read() != MeasurementState::Idle {
            let _ = self.stop_measurement().await;
        }
        self.load_project(raw_path)
    }

    /// Create a new structured CanX project folder from a template and switch into it.
    pub async fn create_project(
        &self,
        parent_dir: PathBuf,
        name: String,
        description: String,
        template: String,
    ) -> Result<CanxProject, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("工程名称不能为空".to_string());
        }
        let folder_slug: String = clean_name
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                _ => c,
            })
            .collect();
        let project_dir = parent_dir.join(folder_slug.trim());
        if project_dir.join("project.canx.yaml").exists() {
            return Err(format!(
                "目标目录已存在工程：{}",
                project_dir.display()
            ));
        }

        std::fs::create_dir_all(&project_dir).map_err(|e| e.to_string())?;
        for sub in ["databases", "nodes", "tests", "logs", "modules"] {
            std::fs::create_dir_all(project_dir.join(sub)).map_err(|e| e.to_string())?;
        }
        let _ = std::fs::write(
            project_dir.join(".gitignore"),
            ".canx/\n.mcp.json\n__pycache__/\n*.pyc\n*.blf\n",
        );

        if template == "copy_demo" {
            let demo_src = self.demo_template_dir.read().clone();
            if demo_src.join("project.canx.yaml").exists() {
                copy_dir_filtered(&demo_src, &project_dir)?;
                // Update copied project name & description
                let mut proj = load_project_or_default(&project_dir);
                proj.name = clean_name.to_string();
                if !description.trim().is_empty() {
                    proj.description = description.trim().to_string();
                }
                let yaml = serde_yaml::to_string(&proj).map_err(|e| e.to_string())?;
                std::fs::write(project_dir.join("project.canx.yaml"), yaml)
                    .map_err(|e| e.to_string())?;
                return self.open_project(project_dir).await;
            }
        }

        let proj = build_template_project(clean_name, description.trim(), &template);
        let yaml = serde_yaml::to_string(&proj).map_err(|e| e.to_string())?;
        std::fs::write(project_dir.join("project.canx.yaml"), yaml).map_err(|e| e.to_string())?;
        std::fs::write(project_dir.join("sysvars.yaml"), "[]\n").map_err(|e| e.to_string())?;

        self.open_project(project_dir).await
    }

    /// Explicit Manual Save: writes `project.canx.yaml`, `sysvars.yaml`, and syncs CustomModule manifests.
    pub fn save_project(&self) -> Result<(), String> {
        let root = self.project_root.read().clone();
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let mut proj = self.project.read().clone();
        proj.module_ui_states = self.module_ui_states.read().clone();
        let yaml = serde_yaml::to_string(&proj).map_err(|e| e.to_string())?;
        std::fs::write(root.join("project.canx.yaml"), yaml).map_err(|e| e.to_string())?;

        let svs = self.sysvars.list();
        let sv_yaml = serde_yaml::to_string(&svs).map_err(|e| e.to_string())?;
        std::fs::write(root.join("sysvars.yaml"), sv_yaml).map_err(|e| e.to_string())?;

        for node in &proj.nodes {
            if let NodeKind::CustomModule(cfg) = &node.kind {
                let _ = self.ensure_custom_module_scaffold(&node.id, &node.name, cfg);
            }
        }

        self.dirty.store(false, Ordering::Relaxed);
        self.record_recent_project(&proj.name, &root);
        let _ = self.workspace_events.send(());
        Ok(())
    }

    /// Save As: deep-copy project assets/scripts/modules into a new directory and switch to it.
    pub async fn save_project_as(
        &self,
        target_dir: PathBuf,
        new_name: Option<String>,
    ) -> Result<CanxProject, String> {
        if *self.state.read() != MeasurementState::Idle {
            let _ = self.stop_measurement().await;
        }
        let old_root = self.project_root.read().clone();
        std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;

        if old_root != target_dir {
            for sub in ["databases", "nodes", "tests", "logs", "modules"] {
                let src = old_root.join(sub);
                let dst = target_dir.join(sub);
                if src.exists() {
                    copy_dir_filtered(&src, &dst)?;
                } else {
                    let _ = std::fs::create_dir_all(&dst);
                }
            }
            if old_root.join(".gitignore").exists() {
                let _ = std::fs::copy(old_root.join(".gitignore"), target_dir.join(".gitignore"));
            }
        }

        {
            let mut proj = self.project.write();
            if let Some(n) = new_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                proj.name = n.to_string();
            }
        }
        *self.project_root.write() = target_dir.clone();
        self.save_project()?;
        self.sync_stubs();
        let mcp_url = self.mcp_url.read().clone();
        if !mcp_url.is_empty() {
            self.write_mcp_config(&mcp_url);
        }
        let cloned = self.project.read().clone();
        let _ = self.project_events.send(cloned.clone());
        let _ = self.workspace_events.send(());
        Ok(cloned)
    }

    /// Import an external DBC / Log / Python file into the project folder (optional copy) and return a clean relative path.
    pub fn import_project_asset(
        &self,
        source_path: &str,
        category: &str,
        copy_into_project: bool,
    ) -> Result<String, String> {
        let src = PathBuf::from(source_path);
        if !src.exists() {
            return Err(format!("文件不存在：{}", src.display()));
        }
        let root = self.project_root.read().clone();
        let canon_root = root.canonicalize().unwrap_or_else(|_| root.clone());
        let canon_src = src.canonicalize().unwrap_or_else(|_| src.clone());

        // Already inside the current project -> return portable relative path
        if let Ok(rel) = canon_src.strip_prefix(&canon_root) {
            return Ok(rel.to_string_lossy().replace('\\', "/"));
        }

        if !copy_into_project {
            return Ok(src.to_string_lossy().replace('\\', "/"));
        }

        let sub = match category {
            "dbc" => "databases",
            "log" => "logs",
            "node" => "nodes",
            "test" => "tests",
            "a2l" | "hex" | "dll" | "xcp" => "xcp",
            _ => "assets",
        };
        let dst_dir = root.join(sub);
        std::fs::create_dir_all(&dst_dir).map_err(|e| e.to_string())?;
        let fname = src
            .file_name()
            .ok_or("无效的文件名")?
            .to_string_lossy()
            .to_string();
        let dst = dst_dir.join(&fname);
        if dst != src {
            std::fs::copy(&src, &dst).map_err(|e| format!("复制文件到工程失败: {}", e))?;
        }
        Ok(format!("{}/{}", sub, fname))
    }

    pub fn project_snapshot(&self) -> CanxProject {
        let mut proj = self.project.read().clone();
        proj.module_ui_states = self.module_ui_states.read().clone();
        proj
    }

    pub fn get_module_ui_state(&self, key: &str) -> Value {
        self.module_ui_states
            .read()
            .get(key)
            .cloned()
            .unwrap_or(Value::Null)
    }

    pub fn set_module_ui_state(&self, key: &str, ui_state: Value) {
        if ui_state.is_null() {
            self.module_ui_states.write().remove(key);
        } else {
            self.module_ui_states
                .write()
                .insert(key.to_string(), ui_state);
        }
    }

    pub fn update_project(&self, mut proj: CanxProject) -> Result<(), String> {
        proj.module_ui_states = self.module_ui_states.read().clone();
        *self.project.write() = proj.clone();
        self.reload_all_dbcs();
        self.reload_all_replays();
        self.sync_stubs();
        self.sync_xcp_sessions_from_project();
        self.refresh_py_ecu_buses_and_push();
        self.mark_dirty();
        let _ = self.project_events.send(proj);
        Ok(())
    }

    pub fn add_edge(&self, mut edge: TopologyEdge) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        proj.validate_edge(&edge).map_err(|e| e.to_string())?;

        // Normalize missing port handles for custom modules so runtime port routing is always unambiguous
        let is_peer_custom = {
            let s = proj.nodes.iter().find(|n| n.id == edge.source);
            let t = proj.nodes.iter().find(|n| n.id == edge.target);
            matches!(
                (s.map(|x| &x.kind), t.map(|x| &x.kind)),
                (Some(NodeKind::CustomModule(_)), Some(NodeKind::CustomModule(_)))
            )
        };

        if is_peer_custom {
            if edge.source_handle.is_none() {
                if let Some(NodeKind::CustomModule(cfg)) = proj
                    .nodes
                    .iter()
                    .find(|n| n.id == edge.source)
                    .map(|n| &n.kind)
                {
                    edge.source_handle = cfg
                        .ports
                        .iter()
                        .find(|p| p.kind != canx_core::PortKind::CanBus)
                        .map(|p| p.id.clone());
                }
            }
            if edge.target_handle.is_none() {
                if let Some(NodeKind::CustomModule(cfg)) = proj
                    .nodes
                    .iter()
                    .find(|n| n.id == edge.target)
                    .map(|n| &n.kind)
                {
                    edge.target_handle = cfg
                        .ports
                        .iter()
                        .find(|p| p.kind != canx_core::PortKind::CanBus)
                        .map(|p| p.id.clone());
                }
            }
        }

        let exists = if is_peer_custom {
            proj.edges.iter().any(|e| {
                (e.source == edge.source
                    && e.target == edge.target
                    && e.source_handle == edge.source_handle
                    && e.target_handle == edge.target_handle)
                    || (e.source == edge.target
                        && e.target == edge.source
                        && e.source_handle == edge.target_handle
                        && e.target_handle == edge.source_handle)
            })
        } else {
            proj.edges.iter().any(|e| {
                (e.source == edge.source && e.target == edge.target)
                    || (e.source == edge.target && e.target == edge.source)
            })
        };

        if !exists {
            proj.edges.push(edge);
        }
        let cloned = proj.clone();
        drop(proj);
        self.reload_all_replays();
        self.sync_xcp_sessions_from_project();
        self.refresh_py_ecu_buses_and_push();
        self.mark_dirty();
        let _ = self.project_events.send(cloned.clone());
        Ok(cloned)
    }

    pub fn update_node(&self, node: TopologyNode) -> Result<CanxProject, String> {
        let custom_scaffold_target = match &node.kind {
            NodeKind::CustomModule(cfg) => Some((node.id.clone(), node.name.clone(), cfg.clone())),
            _ => None,
        };
        let script_starter_target = match &node.kind {
            NodeKind::EcuNode(sc) => Some((false, node.name.clone(), sc.script_path.clone())),
            NodeKind::AutomationScript(sc) => Some((true, node.name.clone(), sc.script_path.clone())),
            _ => None,
        };

        let (need_dbc_reload, need_channel_apply, need_replay_reload) = {
            let mut proj = self.project.write();
            let old_node = proj.nodes.iter().find(|n| n.id == node.id);
            let old_dbcs = old_node.and_then(|n| match &n.kind {
                NodeKind::CanBus(c) => Some(c.dbc_files.clone()),
                _ => None,
            });
            let new_dbcs = match &node.kind {
                NodeKind::CanBus(c) => Some(c.dbc_files.clone()),
                _ => None,
            };
            let dbc_changed = old_dbcs != new_dbcs;
            let ch_touched = matches!(old_node.map(|n| &n.kind), Some(NodeKind::CanChannel(_)))
                || matches!(&node.kind, NodeKind::CanChannel(_));
            let replay_touched = matches!(
                old_node.map(|n| &n.kind),
                Some(NodeKind::LogReplay(_)) | Some(NodeKind::CanBus(_))
            ) || matches!(&node.kind, NodeKind::LogReplay(_) | NodeKind::CanBus(_));

            if let Some(existing) = proj.nodes.iter_mut().find(|n| n.id == node.id) {
                *existing = node;
            } else {
                proj.nodes.push(node);
            }
            (dbc_changed, ch_touched, replay_touched)
        };

        let cloned = self.project.read().clone();
        if let Some((nid, name, cfg)) = custom_scaffold_target {
            let _ = self.ensure_custom_module_scaffold(&nid, &name, &cfg);
        }
        if let Some((is_test, name, rel_path)) = script_starter_target {
            if !rel_path.trim().is_empty() {
                let p = resolve_path(&self.project_root.read(), &rel_path);
                if !p.exists() {
                    if let Some(parent) = p.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let tpl = if is_test {
                        default_testcase_python(&name)
                    } else {
                        default_ecu_node_python(&name)
                    };
                    let _ = std::fs::write(&p, tpl);
                }
            }
        }
        if need_channel_apply {
            self.apply_virtual_channel_settings();
        }
        if need_dbc_reload {
            self.reload_all_dbcs();
            self.sync_stubs();
        }
        if need_replay_reload {
            self.reload_all_replays();
            let _ = self.replay_events.send(());
        }
        self.sync_xcp_sessions_from_project();
        self.refresh_py_ecu_buses_and_push();
        self.mark_dirty();
        let _ = self.project_events.send(cloned.clone());
        Ok(cloned)
    }

    pub async fn remove_node(&self, node_id: &str) -> Result<CanxProject, String> {
        self.remove_nodes(&[node_id.to_string()]).await
    }

    pub async fn remove_nodes(&self, node_ids: &[String]) -> Result<CanxProject, String> {
        let id_set: HashSet<String> = node_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if id_set.is_empty() {
            return Ok(self.project_snapshot());
        }

        let (removed_was_bus, removed_was_replay, removed_was_channel, removed_was_xcp, cloned) = {
            let mut proj = self.project.write();
            let was_bus = proj
                .nodes
                .iter()
                .any(|n| id_set.contains(&n.id) && matches!(n.kind, NodeKind::CanBus(_)));
            let was_replay = proj
                .nodes
                .iter()
                .any(|n| id_set.contains(&n.id) && matches!(n.kind, NodeKind::LogReplay(_)));
            let was_channel = proj
                .nodes
                .iter()
                .any(|n| id_set.contains(&n.id) && matches!(n.kind, NodeKind::CanChannel(_)));
            let was_xcp = proj
                .nodes
                .iter()
                .any(|n| id_set.contains(&n.id) && matches!(n.kind, NodeKind::XcpMaster(_)));
            proj.nodes.retain(|n| !id_set.contains(&n.id));
            proj.edges
                .retain(|e| !id_set.contains(&e.source) && !id_set.contains(&e.target));
            proj.module_ui_states
                .retain(|k, _| !id_set.iter().any(|id| ui_state_key_matches_node(k, id)));
            (was_bus, was_replay, was_channel, was_xcp, proj.clone())
        };

        {
            let mut replays = self.replays.write();
            for id in &id_set {
                replays.remove(id);
            }
        }
        self.sync_replay_active();

        {
            let mut runs = self.test_runs.write();
            for id in &id_set {
                runs.remove(id);
            }
        }
        let mut stopped_run_ids: Vec<String> = Vec::new();
        {
            let mut active = self.active_run_by_node.write();
            let mut orders = self.run_case_orders.write();
            let mut auto_buses = self.py_active_auto_buses.write();
            let mut waiters = self.auto_waiters.write();
            for id in &id_set {
                if let Some(run_id) = active.remove(id) {
                    orders.remove(&run_id);
                    auto_buses.remove(&run_id);
                    waiters.remove(&run_id);
                    stopped_run_ids.push(run_id);
                }
            }
        }
        {
            let mut dc = self.discover_cache.write();
            dc.retain(|k, _| !id_set.iter().any(|id| k.starts_with(&format!("{}::", id))));
        }
        {
            let mut pv = self.port_values.write();
            pv.retain(|(nid, _), _| !id_set.contains(nid));
        }
        {
            let mut ui = self.module_ui_states.write();
            ui.retain(|k, _| !id_set.iter().any(|id| ui_state_key_matches_node(k, id)));
        }
        {
            let mut ecu_buses = self.py_ecu_nodes_buses.write();
            for id in &id_set {
                ecu_buses.remove(id);
            }
        }

        let xcp_mgr = self.xcp_manager.read().clone();
        if let Some(mgr) = xcp_mgr {
            for id in &id_set {
                mgr.remove_session(id).await;
            }
        }
        if removed_was_xcp {
            self.rebuild_xcp_sysvar_index();
        }
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            for run_id in &stopped_run_ids {
                bridge.send(CoreToPyMessage::StopAutomation {
                    run_id: run_id.clone(),
                });
            }
            for id in &id_set {
                bridge.send(CoreToPyMessage::SetNodeEnabled {
                    node_id: id.clone(),
                    enabled: false,
                });
                bridge.send(CoreToPyMessage::UpdateNodeBuses {
                    node_id: id.clone(),
                    buses: Vec::new(),
                });
            }
        }
        self.refresh_py_ecu_buses_and_push();

        if removed_was_channel {
            self.apply_virtual_channel_settings();
        }
        if removed_was_bus {
            self.reload_all_dbcs();
            self.sync_stubs();
            self.reload_all_replays();
        }
        if removed_was_bus || removed_was_replay {
            let _ = self.replay_events.send(());
        }
        self.mark_dirty();
        let _ = self.project_events.send(cloned.clone());
        Ok(cloned)
    }

    pub fn remove_edge(&self, edge_id: &str) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        proj.edges.retain(|e| e.id != edge_id);
        let cloned = proj.clone();
        drop(proj);
        self.reload_all_replays();
        self.sync_xcp_sessions_from_project();
        self.refresh_py_ecu_buses_and_push();
        self.mark_dirty();
        let _ = self.project_events.send(cloned.clone());
        Ok(cloned)
    }

    /// Lightweight coordinate update when finishing a node drag (marks dirty; saved on manual Save)
    pub fn move_node(&self, node_id: &str, x: f64, y: f64) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        if let Some(n) = proj.nodes.iter_mut().find(|n| n.id == node_id) {
            n.position.x = x;
            n.position.y = y;
        }
        let cloned = proj.clone();
        drop(proj);
        self.mark_dirty();
        Ok(cloned)
    }

    /// Batch coordinate update for multi-select drag & drop.
    pub fn move_nodes(&self, moves: &[NodeMoveInput]) -> Result<CanxProject, String> {
        if moves.is_empty() {
            return Ok(self.project.read().clone());
        }
        let cloned = {
            let mut proj = self.project.write();
            for m in moves {
                if let Some(n) = proj.nodes.iter_mut().find(|n| n.id == m.id) {
                    n.position.x = m.x;
                    n.position.y = m.y;
                }
            }
            proj.clone()
        };
        self.mark_dirty();
        let _ = self.project_events.send(cloned.clone());
        Ok(cloned)
    }

    /// Enable or disable one or more topology nodes, syncing runtime workers, XCP, Replay, and virtual channels.
    pub async fn set_nodes_enabled(&self, ids: &[String], enabled: bool) -> Result<(), String> {
        let id_set: HashSet<String> = ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if id_set.is_empty() {
            return Ok(());
        }

        let (
            touched_channel,
            disabled_replays,
            disabled_xcp_ids,
            disabled_auto_ids,
            py_toggles,
            cloned,
        ) = {
            let mut proj = self.project.write();
            let mut ch = false;
            let mut dis_rep = Vec::new();
            let mut dis_xcp = Vec::new();
            let mut dis_auto = Vec::new();
            let mut py_list = Vec::new();

            for n in &mut proj.nodes {
                if !id_set.contains(&n.id) {
                    continue;
                }
                n.set_enabled(enabled);
                match &n.kind {
                    NodeKind::CanChannel(_) => ch = true,
                    NodeKind::LogReplay(_) if !enabled => dis_rep.push(n.id.clone()),
                    NodeKind::XcpMaster(_) if !enabled => dis_xcp.push(n.id.clone()),
                    NodeKind::AutomationScript(_) if !enabled => dis_auto.push(n.id.clone()),
                    NodeKind::EcuNode(_) => py_list.push(n.id.clone()),
                    NodeKind::CustomModule(cm)
                        if cm.enable_python && !cm.script_path.trim().is_empty() =>
                    {
                        py_list.push(n.id.clone());
                    }
                    _ => {}
                }
            }
            (ch, dis_rep, dis_xcp, dis_auto, py_list, proj.clone())
        };

        if touched_channel {
            self.apply_virtual_channel_settings();
        }
        if !disabled_replays.is_empty() {
            let mut changed = false;
            {
                let mut replays = self.replays.write();
                for rid in &disabled_replays {
                    if let Some(sess) = replays.get_mut(rid) {
                        if sess.state != ReplayPlaybackState::Stopped {
                            sess.state = ReplayPlaybackState::Stopped;
                            changed = true;
                        }
                    }
                }
            }
            self.sync_replay_active();
            if changed {
                let _ = self.replay_events.send(());
            }
        }
        if !disabled_xcp_ids.is_empty() {
            let xcp_mgr = self.xcp_manager.read().clone();
            if let Some(mgr) = xcp_mgr {
                for xid in &disabled_xcp_ids {
                    mgr.remove_session(xid).await;
                }
            }
        }

        let mut stopped_auto_runs: Vec<String> = Vec::new();
        if !disabled_auto_ids.is_empty() {
            let mut active = self.active_run_by_node.write();
            let mut orders = self.run_case_orders.write();
            let mut auto_buses = self.py_active_auto_buses.write();
            for aid in &disabled_auto_ids {
                if let Some(run_id) = active.remove(aid) {
                    orders.remove(&run_id);
                    auto_buses.remove(&run_id);
                    stopped_auto_runs.push((aid.clone(), run_id).1);
                    let mut snap_opt = None;
                    if let Some(snap) = self.test_runs.write().get_mut(aid) {
                        if matches!(snap.status, TestRunStatus::Running | TestRunStatus::Paused) {
                            snap.status = TestRunStatus::Stopped;
                            if let Some(cid) = snap.current_case_id.take() {
                                if let Some(c) = snap.cases.get_mut(&cid) {
                                    if c.verdict == TestCaseVerdict::Running {
                                        c.verdict = TestCaseVerdict::Aborted;
                                        c.summary = "ABORTED: Module disabled".to_string();
                                        snap.aborted_count += 1;
                                    }
                                }
                            }
                            snap.summary = "STOPPED: Module disabled".to_string();
                            snap_opt = Some(snap.clone());
                        }
                    }
                    if let Some(snap) = snap_opt {
                        let _ = self.test_run_events.send(snap.clone());
                        if let Some(tx) = self.auto_waiters.write().remove(&stopped_auto_runs.last().cloned().unwrap_or_default()) {
                            let _ = tx.send(AutomationResult {
                                run_id: snap.run_id.unwrap_or_default(),
                                node_id: aid.clone(),
                                passed: false,
                                summary: snap.summary,
                                stopped: true,
                                total_cases: snap.total_selected,
                                passed_count: snap.passed_count,
                                failed_count: snap.failed_count,
                                aborted_count: snap.aborted_count,
                                runtime_ms: snap.elapsed_ms,
                                cases: snap.cases.into_values().collect(),
                            });
                        }
                    }
                }
            }
        }

        self.refresh_py_ecu_buses_and_push();
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            for run_id in stopped_auto_runs {
                bridge.send(CoreToPyMessage::StopAutomation { run_id });
            }
            for pid in py_toggles {
                bridge.send(CoreToPyMessage::SetNodeEnabled {
                    node_id: pid,
                    enabled,
                });
            }
        }

        self.mark_dirty();
        let _ = self.project_events.send(cloned);
        Ok(())
    }

    /// Lightweight resize of a horizontal CAN Bus rail length (marks dirty; saved on manual Save)
    pub fn resize_bus(&self, node_id: &str, x: f64, length: f64) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        if let Some(n) = proj.nodes.iter_mut().find(|n| n.id == node_id) {
            n.position.x = x;
            if let NodeKind::CanBus(ref mut cfg) = n.kind {
                cfg.length = length.clamp(240.0, 2400.0);
            }
        }
        let cloned = proj.clone();
        drop(proj);
        self.mark_dirty();
        Ok(cloned)
    }

    /// Update (or clear to auto-perpendicular) a dynamic tap junction position along a horizontal CAN Bus rail
    pub fn update_edge_tap(
        &self,
        edge_id: &str,
        bus_tap_ratio: Option<f64>,
    ) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        if let Some(e) = proj.edges.iter_mut().find(|e| e.id == edge_id) {
            e.bus_tap_ratio = bus_tap_ratio.map(|r| r.clamp(0.02, 0.98));
        }
        let cloned = proj.clone();
        drop(proj);
        self.mark_dirty();
        Ok(cloned)
    }

    pub fn reload_all_dbcs(&self) {
        let root = self.project_root.read().clone();
        let proj = self.project.read().clone();
        let mut map = HashMap::new();

        for node in &proj.nodes {
            if let NodeKind::CanBus(cfg) = &node.kind {
                let mut merged = DbcDatabase::default();
                for rel in &cfg.dbc_files {
                    let p = resolve_path(&root, rel);
                    match DbcDatabase::from_file(&p) {
                        Ok(db) => merged.merge_from(db),
                        Err(e) => {
                            self.push_log(
                                &node.id,
                                "warn",
                                format!("Failed to load DBC '{}': {}", p.display(), e),
                            );
                        }
                    }
                }
                map.insert(node.id.clone(), merged);
            }
        }
        *self.bus_dbcs.write() = map;
    }

    pub fn list_bus_dbc_files(&self, bus_id: &str) -> Vec<Value> {
        let root = self.project_root.read().clone();
        let proj = self.project.read().clone();
        let Some(node) = proj.nodes.iter().find(|n| n.id == bus_id) else {
            return Vec::new();
        };
        let NodeKind::CanBus(cfg) = &node.kind else {
            return Vec::new();
        };

        cfg.dbc_files
            .iter()
            .map(|rel| {
                let p = resolve_path(&root, rel);
                let file_name = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| rel.clone());
                match DbcDatabase::from_file(&p) {
                    Ok(db) => {
                        let msg_count = db.messages_by_id.len();
                        let sig_count: usize =
                            db.messages_by_id.values().map(|m| m.signals.len()).sum();
                        let node_count = db.nodes.len();
                        json!({
                            "path": rel,
                            "file_name": file_name,
                            "resolved_path": p.to_string_lossy(),
                            "loaded": true,
                            "error": Value::Null,
                            "node_count": node_count,
                            "message_count": msg_count,
                            "signal_count": sig_count,
                            "bus_type": db.bus_type,
                            "version": db.version,
                        })
                    }
                    Err(e) => json!({
                        "path": rel,
                        "file_name": file_name,
                        "resolved_path": p.to_string_lossy(),
                        "loaded": false,
                        "error": e.to_string(),
                        "node_count": 0,
                        "message_count": 0,
                        "signal_count": 0,
                        "bus_type": Value::Null,
                        "version": "",
                    }),
                }
            })
            .collect()
    }

    pub fn inspect_dbc_detail(
        &self,
        bus_id: Option<&str>,
        dbc_path: Option<&str>,
    ) -> Result<Value, String> {
        let root = self.project_root.read().clone();
        let proj = self.project.read().clone();

        let (bus_name, mounted_files) = if let Some(bid) = bus_id {
            if let Some(node) = proj.nodes.iter().find(|n| n.id == bid) {
                if let NodeKind::CanBus(cfg) = &node.kind {
                    (node.name.clone(), cfg.dbc_files.clone())
                } else {
                    (node.name.clone(), Vec::new())
                }
            } else {
                (bid.to_string(), Vec::new())
            }
        } else {
            (String::new(), Vec::new())
        };

        let (db, active_dbc_path, resolved_path, file_name) =
            if let Some(rel) = dbc_path.filter(|s| !s.trim().is_empty()) {
                let p = resolve_path(&root, rel);
                let db = DbcDatabase::from_file(&p)
                    .map_err(|e| format!("Failed to parse DBC '{}': {}", p.display(), e))?;
                let fname = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| rel.to_string());
                (db, Some(rel.to_string()), p.to_string_lossy().to_string(), fname)
            } else if let Some(bid) = bus_id {
                let mut merged = DbcDatabase::default();
                let mut first_resolved = String::new();
                for rel in &mounted_files {
                    let p = resolve_path(&root, rel);
                    if first_resolved.is_empty() {
                        first_resolved = p.to_string_lossy().to_string();
                    }
                    if let Ok(part) = DbcDatabase::from_file(&p) {
                        merged.merge_from(part);
                    }
                }
                if mounted_files.is_empty() {
                    if let Some(cached) = self.bus_dbcs.read().get(bid).cloned() {
                        merged = cached;
                    }
                }
                let fname = if mounted_files.len() == 1 {
                    std::path::Path::new(&mounted_files[0])
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| bus_name.clone())
                } else {
                    format!("{} (All {} DBCs)", bus_name, mounted_files.len())
                };
                let resolved = if mounted_files.len() == 1 {
                    first_resolved
                } else {
                    mounted_files.join("; ")
                };
                (merged, None, resolved, fname)
            } else {
                return Err("Either bus_id or dbc_path must be specified".to_string());
            };

        let messages: Vec<Value> = db
            .messages_sorted()
            .into_iter()
            .map(|m| {
                let id_hex = if m.is_extended {
                    format!("0x{:08X}", m.id)
                } else {
                    format!("0x{:X}", m.id)
                };
                let signals: Vec<Value> = m
                    .signals
                    .iter()
                    .map(|s| {
                        let mux_label = match &s.multiplexer {
                            canx_codec::MultiplexerMode::Multiplexor => "M".to_string(),
                            canx_codec::MultiplexerMode::Multiplexed(v) => format!("m{}", v),
                            canx_codec::MultiplexerMode::Plain => {
                                s.signal_group.clone().unwrap_or_else(|| "-".to_string())
                            }
                        };
                        json!({
                            "name": s.name,
                            "start_bit": s.start_bit,
                            "length": s.length,
                            "byte_order": s.byte_order,
                            "is_signed": s.is_signed,
                            "value_type": s.value_type,
                            "factor": s.factor,
                            "offset": s.offset,
                            "min": s.min,
                            "max": s.max,
                            "initial_raw_value": s.initial_raw_value,
                            "initial_value": s.initial_value,
                            "unit": s.unit,
                            "multiplexer": s.multiplexer,
                            "multiplexer_label": mux_label,
                            "signal_group": s.signal_group,
                            "receivers": s.receivers,
                            "value_table": s.value_table,
                            "comment": s.comment,
                        })
                    })
                    .collect();

                json!({
                    "id": m.id,
                    "id_hex": id_hex,
                    "is_extended": m.is_extended,
                    "name": m.name,
                    "dlc": m.dlc,
                    "transmitter": m.transmitter,
                    "transmitters": m.transmitters,
                    "is_fd": m.is_fd,
                    "cycle_time_ms": m.cycle_time_ms,
                    "send_type": m.send_type,
                    "comment": m.comment,
                    "signals": signals,
                })
            })
            .collect();

        Ok(json!({
            "bus_id": bus_id,
            "bus_name": bus_name,
            "dbc_path": active_dbc_path,
            "resolved_path": resolved_path,
            "file_name": file_name,
            "mounted_files": mounted_files,
            "version": db.version,
            "bus_type": db.bus_type,
            "baudrate": db.baudrate,
            "comment": db.comment,
            "nodes": db.nodes,
            "node_comments": db.node_comments,
            "messages": messages,
        }))
    }

    pub fn reload_all_replays(&self) {
        let root = self.project_root.read().clone();
        let proj = self.project.read().clone();
        let mut replays = self.replays.write();

        for node in &proj.nodes {
            if let NodeKind::LogReplay(cfg) = &node.kind {
                let connected = proj.connected_buses(&node.id);
                let bus_id = connected.first().cloned().unwrap_or_default();
                let p = resolve_path(&root, &cfg.log_path);

                let needs_reload = match replays.get(&node.id) {
                    Some(existing) => {
                        existing.recording.path != p.to_string_lossy() || existing.bus_id != bus_id
                    }
                    None => true,
                };

                if needs_reload {
                    if let Ok(rec) = LogRecording::load_file(&p, &bus_id) {
                        replays.insert(
                            node.id.clone(),
                            ReplaySession {
                                node_id: node.id.clone(),
                                bus_id,
                                recording: rec,
                                state: ReplayPlaybackState::Stopped,
                                current_index: 0,
                                current_us: 0,
                                speed: cfg.speed.clamp(0.1, 10.0),
                                loop_playback: cfg.loop_playback,
                            },
                        );
                    }
                } else if let Some(existing) = replays.get_mut(&node.id) {
                    existing.speed = cfg.speed.clamp(0.1, 10.0);
                    existing.loop_playback = cfg.loop_playback;
                }
            }
        }
        drop(replays);
        self.sync_replay_active();
    }

    pub fn sync_stubs(&self) {
        let root = self.project_root.read().clone();
        let dbcs = self.bus_dbcs.read().clone();
        let svs = self.sysvars.list();
        let _ = generate_python_stubs(&root, &dbcs, &svs);
    }

    pub fn apply_virtual_channel_settings(&self) {
        for ch in 1..=4 {
            let _ = self.virtual_vn1630.set_channel_mode(ch, false, false);
            let _ = self.virtual_vn1630.set_loopback_partner(ch, None);
        }
        let proj = self.project.read();
        for node in &proj.nodes {
            if let NodeKind::CanChannel(ch) = &node.kind {
                if !ch.enabled {
                    continue;
                }
                if ch.mapping.is_virtual {
                    self.virtual_vn1630.set_fault_params(
                        ch.fault_drop_rate_pct,
                        ch.fault_latency_us,
                        ch.fault_bus_off,
                    );
                    let _ = self.virtual_vn1630.set_channel_mode(
                        ch.mapping.hardware_channel,
                        ch.silent,
                        ch.self_ack,
                    );
                    let _ = self
                        .virtual_vn1630
                        .set_loopback_partner(ch.mapping.hardware_channel, ch.virtual_loopback_to);
                }
            }
        }
    }

    pub fn push_log(&self, node_id: &str, level: &str, msg: impl Into<String>) {
        let ev = NodeLogEvent {
            timestamp_us: self.now_us(),
            node_id: node_id.to_string(),
            level: level.to_string(),
            message: msg.into(),
        };
        let mut logs = self.node_logs.write();
        if logs.len() >= 1000 {
            logs.remove(0);
        }
        logs.push(ev);
    }

    pub fn push_log_throttled(
        &self,
        bus_or_node: &str,
        source_key: &str,
        level: &str,
        msg: impl Into<String>,
    ) {
        let key = (bus_or_node.to_string(), source_key.to_string());
        let now = Instant::now();
        {
            let mut map = self.tx_warn_throttle.write();
            if let Some(last) = map.get(&key) {
                if now.duration_since(*last) < Duration::from_secs(2) {
                    return;
                }
            }
            if map.len() > 512 {
                map.clear();
            }
            map.insert(key, now);
        }
        self.push_log(bus_or_node, level, msg);
    }

    fn should_push_scope_for_bus(&self, bus_id: &str) -> bool {
        let proj = self.project.read();
        let mut any_scope_connected = false;
        for edge in &proj.edges {
            let peer_id = if edge.source == bus_id {
                &edge.target
            } else if edge.target == bus_id {
                &edge.source
            } else {
                continue;
            };
            if let Some(peer) = proj.nodes.iter().find(|n| n.id == *peer_id) {
                if let NodeKind::Oscilloscope(cfg) = &peer.kind {
                    any_scope_connected = true;
                    if cfg.enabled {
                        return true;
                    }
                }
            }
        }
        !any_scope_connected
    }

    pub fn recent_logs(&self, limit: usize) -> Vec<NodeLogEvent> {
        let logs = self.node_logs.read();
        let start = logs.len().saturating_sub(limit);
        logs[start..].to_vec()
    }

    pub async fn start_measurement(self: &Arc<Self>) -> Result<(), String> {
        if *self.state.read() == MeasurementState::Running {
            return Ok(());
        }
        // Clear previous live-bus and sysvar scope samples so fresh measurement starts cleanly from t=0
        {
            let proj = self.project.read();
            for node in &proj.nodes {
                if let NodeKind::CanBus(cfg) = &node.kind {
                    if cfg.mode == BusMode::Live {
                        self.scope.clear_prefix(&format!("{}::", node.id));
                    }
                }
            }
            self.scope.clear_prefix("sysvar::");
        }
        *self.start_instant.write() = Some(Instant::now());
        *self.state.write() = MeasurementState::Running;
        let _ = self.measurement_active_tx.send(true);
        let _ = self.measurement_events.send(MeasurementState::Running);
        self.apply_virtual_channel_settings();

        // Configure & start all mapped CAN channels (both Virtual VN1630 and Real Vector XL hardware)
        self.close_all_real_xl_sessions();
        self.real_rx_stop.store(false, Ordering::SeqCst);

        let proj = self.project.read().clone();
        let mut opened_real_count: usize = 0;

        for node in &proj.nodes {
            if let NodeKind::CanChannel(ch_cfg) = &node.kind {
                if !ch_cfg.enabled {
                    continue;
                }
                let buses = proj.connected_buses(&node.id);
                let timing = buses
                    .first()
                    .and_then(|bid| proj.nodes.iter().find(|n| n.id == *bid))
                    .and_then(|n| match &n.kind {
                        NodeKind::CanBus(b) => Some(ChannelBitTiming {
                            is_fd: b.is_fd,
                            bitrate: b.bitrate,
                            data_bitrate: b.data_bitrate,
                            sample_point: b.sample_point,
                            data_sample_point: b.data_sample_point,
                            sjw: b.sjw,
                        }),
                        _ => None,
                    })
                    .unwrap_or(ChannelBitTiming {
                        is_fd: true,
                        bitrate: 500_000,
                        data_bitrate: 2_000_000,
                        sample_point: 80.0,
                        data_sample_point: 75.0,
                        sjw: 1,
                    });

                if ch_cfg.mapping.is_virtual {
                    let _ = self
                        .virtual_vn1630
                        .configure_channel(ch_cfg.mapping.hardware_channel, timing);
                    let _ = self
                        .virtual_vn1630
                        .start_channel(ch_cfg.mapping.hardware_channel);
                } else {
                    let Some(bus_id) = buses.first().cloned() else {
                        self.push_log(
                            &node.id,
                            "warn",
                            format!(
                                "真实硬件通道 '{}' 未连接到任何 Live CAN 总线，已跳过打开",
                                node.name
                            ),
                        );
                        continue;
                    };

                    match VectorXlChannelSession::open_and_start(
                        bus_id.clone(),
                        ch_cfg.logical_channel,
                        &ch_cfg.mapping.device_serial,
                        ch_cfg.mapping.hardware_channel,
                        timing.clone(),
                        ch_cfg.silent,
                        ch_cfg.self_ack,
                    ) {
                        Ok(sess) => {
                            let mode_suffix = if sess.silent {
                                ", 只听模式"
                            } else if sess.self_ack {
                                ", Self-ACK"
                            } else {
                                ""
                            };
                            self.push_log(
                                &node.id,
                                "info",
                                format!(
                                    "已激活真实 Vector 硬件: {} CH{} -> {} ({} {}/{} bps{})",
                                    sess.device_serial,
                                    sess.hw_channel,
                                    bus_id,
                                    if sess.is_fd_mode { "CAN-FD" } else { "CAN 2.0" },
                                    timing.bitrate,
                                    timing.data_bitrate,
                                    mode_suffix,
                                ),
                            );
                            self.real_xl_sessions
                                .write()
                                .entry(bus_id)
                                .or_default()
                                .push(sess);
                            opened_real_count += 1;
                        }
                        Err(e) => {
                            // Clean rollback so no partial hardware handles leak
                            self.close_all_real_xl_sessions();
                            *self.state.write() = MeasurementState::Idle;
                            *self.start_instant.write() = None;
                            let _ = self.measurement_active_tx.send(false);
                            let _ = self.measurement_events.send(MeasurementState::Idle);
                            let err_msg = format!(
                                "打开真实硬件通道 '{}' ({} CH{}) 失败: {}",
                                node.name,
                                ch_cfg.mapping.device_serial,
                                ch_cfg.mapping.hardware_channel,
                                e
                            );
                            self.push_log(&node.id, "error", &err_msg);
                            return Err(err_msg);
                        }
                    }
                }
            }
        }

        // Spawn dedicated high-frequency RX polling loop for all active real Vector XL channels
        if opened_real_count > 0 {
            let eng_rx = self.clone();
            let stop_flag = self.real_rx_stop.clone();
            let sessions: Vec<Arc<VectorXlChannelSession>> = self
                .real_xl_sessions
                .read()
                .values()
                .flat_map(|v| v.iter().cloned())
                .collect();
            tokio::spawn(async move {
                if sessions.is_empty() {
                    return;
                }
                while !stop_flag.load(Ordering::Relaxed) {
                    let mut received_any = false;
                    let fallback_ts = eng_rx.now_us();
                    for sess in &sessions {
                        let frames = sess.poll_rx(fallback_ts);
                        if !frames.is_empty() {
                            received_any = true;
                            for f in frames {
                                eng_rx.ingest_hardware_rx_frame(f).await;
                            }
                        }
                    }
                    if !received_any {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                }
            });
        }

        // Launch Python Worker for ECU nodes and Automation Scripts (gracefully degraded if Python is not installed on target machine)
        let root = self.project_root.read().clone();
        let py_exe = resolve_python_executable(&root, proj.ide.python_executable.as_deref());
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<PyToCoreMessage>();

        match PythonBridge::spawn(&py_exe, &self.sdk_root, &root, in_tx).await {
            Ok(bridge) => {
                let ecu_nodes: Vec<PyNodeDescriptor> = proj
                    .nodes
                    .iter()
                    .filter_map(|n| match &n.kind {
                        NodeKind::EcuNode(sc) => Some(PyNodeDescriptor {
                            node_id: n.id.clone(),
                            name: n.name.clone(),
                            script_path: sc.script_path.clone(),
                            buses: enabled_connected_buses(&proj, &n.id),
                            enabled: sc.enabled,
                        }),
                        NodeKind::CustomModule(cm)
                            if cm.enable_python && !cm.script_path.trim().is_empty() =>
                        {
                            Some(PyNodeDescriptor {
                                node_id: n.id.clone(),
                                name: n.name.clone(),
                                script_path: cm.script_path.clone(),
                                buses: enabled_connected_buses(&proj, &n.id),
                                enabled: cm.enabled,
                            })
                        }
                        _ => None,
                    })
                    .collect();

                let sv_map: HashMap<String, SysVarValue> = self
                    .sysvars
                    .list()
                    .into_iter()
                    .map(|d| (d.name, d.value))
                    .collect();

                {
                    let mut map = self.py_ecu_nodes_buses.write();
                    map.clear();
                    for desc in &ecu_nodes {
                        if desc.enabled && !desc.buses.is_empty() {
                            map.insert(desc.node_id.clone(), desc.buses.clone());
                        }
                    }
                }
                self.recompute_py_listeners();

                bridge.send(CoreToPyMessage::StartNodes {
                    nodes: ecu_nodes,
                    sysvars: sv_map,
                });

                *self.py_bridge.lock().await = Some(bridge);
                self.push_log(
                    "system",
                    "info",
                    "Measurement started (Virtual/Mapped Channels + Python Worker active)",
                );

                // Pump incoming messages from Python Worker
                let eng = self.clone();
                tokio::spawn(async move {
                    while let Some(msg) = in_rx.recv().await {
                        eng.handle_py_message(msg).await;
                    }
                });
            }
            Err(e) => {
                self.push_log(
                    "python_worker",
                    "warn",
                    format!(
                        "Python 运行环境未就绪 ({}): {}。已跳过 Python 脚本节点，CAN 硬件通道与 Trace/示波器正常运行。",
                        py_exe, e
                    ),
                );
                self.push_log(
                    "system",
                    "info",
                    "Measurement started (Hardware/Virtual Channels active; Python Worker skipped)",
                );
            }
        }

        Ok(())
    }

    pub async fn stop_measurement(&self) -> Result<(), String> {
        *self.state.write() = MeasurementState::Idle;
        *self.start_instant.write() = None;
        let _ = self.measurement_active_tx.send(false);
        let _ = self.measurement_events.send(MeasurementState::Idle);
        let xcp_mgr = self.xcp_manager.read().clone();
        if let Some(mgr) = xcp_mgr {
            mgr.disconnect_all().await;
        }
        self.close_all_real_xl_sessions();
        self.py_ecu_nodes_buses.write().clear();
        self.py_active_auto_buses.write().clear();
        self.recompute_py_listeners();
        if let Some(mut bridge) = self.py_bridge.lock().await.take() {
            bridge.shutdown().await;
        }
        // Finalize any active automation runs interrupted by stopping measurement
        let interrupted_runs: Vec<(String, String)> = self
            .active_run_by_node
            .write()
            .drain()
            .collect();
        for (node_id, run_id) in interrupted_runs {
            self.run_case_orders.write().remove(&run_id);
            let mut snap_opt = None;
            if let Some(snap) = self.test_runs.write().get_mut(&node_id) {
                if matches!(snap.status, TestRunStatus::Running | TestRunStatus::Paused) {
                    snap.status = TestRunStatus::Stopped;
                    if let Some(cid) = snap.current_case_id.take() {
                        if let Some(c) = snap.cases.get_mut(&cid) {
                            if c.verdict == TestCaseVerdict::Running {
                                c.verdict = TestCaseVerdict::Aborted;
                                c.summary = "ABORTED: Measurement stopped".to_string();
                                snap.aborted_count += 1;
                            }
                        }
                    }
                    snap.summary = "STOPPED: Measurement stopped".to_string();
                    snap_opt = Some(snap.clone());
                }
            }
            if let Some(snap) = snap_opt {
                let _ = self.test_run_events.send(snap.clone());
                if let Some(tx) = self.auto_waiters.write().remove(&run_id) {
                    let _ = tx.send(AutomationResult {
                        run_id,
                        node_id,
                        passed: false,
                        summary: snap.summary,
                        stopped: true,
                        total_cases: snap.total_selected,
                        passed_count: snap.passed_count,
                        failed_count: snap.failed_count,
                        aborted_count: snap.aborted_count,
                        runtime_ms: snap.elapsed_ms,
                        cases: snap.cases.into_values().collect(),
                    });
                }
            }
        }
        for ch in 1..=4 {
            let _ = self.virtual_vn1630.stop_channel(ch);
        }
        // Reset virtual bus_load_pct cleanly to 0.0% before entering Idle (no 1Hz ticks while Idle)
        self.virtual_vn1630.tick_bus_load();
        self.virtual_vn1630.tick_bus_load();
        self.push_log("system", "info", "Measurement stopped");
        Ok(())
    }

    fn close_all_real_xl_sessions(&self) {
        self.real_rx_stop.store(true, Ordering::SeqCst);
        let mut map = self.real_xl_sessions.write();
        for sessions in map.values() {
            for s in sessions {
                s.close();
            }
        }
        map.clear();
    }

    async fn ingest_hardware_rx_frame(&self, frame: CanFrame) {
        let bus_enabled = self
            .project
            .read()
            .nodes
            .iter()
            .find(|n| n.id == frame.bus_id)
            .map(|n| n.is_enabled())
            .unwrap_or(false);
        if !bus_enabled {
            return;
        }
        let is_self_ack = frame.source.starts_with("hw_self_ack:");
        if !is_self_ack {
            if let Some(mgr) = self.xcp_manager.read().as_ref() {
                mgr.on_can_frame(&frame);
            }
        }
        let forward_py = !is_self_ack && self.has_py_listener_for_bus(&frame.bus_id);
        let (msg_name, sig_map) =
            self.record_decoded_frame_inner(frame.clone(), !is_self_ack, forward_py);
        if forward_py {
            if let Some(ref bridge) = *self.py_bridge.lock().await {
                bridge.send(CoreToPyMessage::FrameRx {
                    frame,
                    message_name: msg_name,
                    signals: sig_map,
                });
            }
        }
    }

    fn check_py_origin_bus_allowed(&self, node_id: &str, bus_id: &str) -> Result<(), String> {
        let proj = self.project.read();
        let Some(node) = proj.nodes.iter().find(|n| n.id == node_id) else {
            return Err(format!("未知或已删除模组 '{}' 尝试向总线 '{}' 发送帧，已拦截", node_id, bus_id));
        };
        if !node.is_enabled() {
            return Err(format!(
                "模组 '{}' ({}) 已停用，已拦截总线 '{}' 上的发送请求",
                node.name, node_id, bus_id
            ));
        }
        if !proj.connected_buses(node_id).iter().any(|b| b == bus_id) {
            return Err(format!(
                "模组 '{}' ({}) 未连接到 CAN 总线 '{}'，已拦截发送请求",
                node.name, node_id, bus_id
            ));
        }
        Ok(())
    }

    async fn handle_py_message(&self, msg: PyToCoreMessage) {
        match msg {
            PyToCoreMessage::Ready => {
                self.push_log("python_worker", "info", "Python worker connected");
            }
            PyToCoreMessage::SendFrame {
                node_id,
                bus_id,
                id,
                data,
                is_extended,
                is_fd,
            } => {
                let mut f = CanFrame::new_data(&bus_id, id, data, is_extended, is_fd, &node_id);
                f.timestamp_us = self.now_us();
                let _ = self.route_live_frame(f, Some(&node_id)).await;
            }
            PyToCoreMessage::SendSignal {
                node_id,
                bus_id,
                message,
                signals,
            } => {
                if let Err(reason) = self.check_py_origin_bus_allowed(&node_id, &bus_id) {
                    self.push_log_throttled(&bus_id, &node_id, "warn", reason);
                    return;
                }
                let encoded = {
                    let dbcs = self.bus_dbcs.read();
                    dbcs.get(&bus_id)
                        .and_then(|db| db.encode_frame(&message, &signals).ok())
                };
                if let Some((id, is_ext, is_fd, data)) = encoded {
                    let mut f = CanFrame::new_data(&bus_id, id, data, is_ext, is_fd, &node_id);
                    f.timestamp_us = self.now_us();
                    let _ = self.route_live_frame(f, Some(&node_id)).await;
                } else {
                    self.push_log(
                        &node_id,
                        "warn",
                        format!("DBC encode failed for '{}' on bus '{}'", message, bus_id),
                    );
                }
            }
            PyToCoreMessage::SetSysVar {
                node_id,
                name,
                value,
            } => {
                self.sysvars.set(&name, value, self.now_us(), node_id);
            }
            PyToCoreMessage::Log {
                node_id,
                level,
                message,
            } => {
                self.push_log(&node_id, &level, message);
            }
            PyToCoreMessage::TestSuiteStarted {
                run_id,
                node_id,
                suite_name,
                total_cases,
                case_order,
            } => {
                self.run_case_orders
                    .write()
                    .insert(run_id.clone(), case_order.clone());
                let snap_opt = {
                    let mut map = self.test_runs.write();
                    if let Some(snap) = map.get_mut(&node_id) {
                        snap.run_id = Some(run_id);
                        snap.suite_name = suite_name;
                        snap.status = TestRunStatus::Running;
                        snap.total_selected = total_cases;
                        snap.executed_count = 0;
                        snap.passed_count = 0;
                        snap.failed_count = 0;
                        snap.aborted_count = 0;
                        snap.skipped_count = 0;
                        snap.current_case_id = None;
                        snap.started_at_ms = Some(now_epoch_ms());
                        snap.elapsed_ms = 0;
                        snap.summary = format!("Running 0/{} test cases...", total_cases);
                        // Reset only the selected cases while preserving verdicts of unselected cases
                        for cid in &case_order {
                            if let Some(entry) = snap.cases.get_mut(cid) {
                                entry.verdict = TestCaseVerdict::NotRun;
                                entry.runtime_ms = 0;
                                entry.summary.clear();
                                entry.error = None;
                                entry.started_at_ms = None;
                                entry.finished_at_ms = None;
                            }
                        }
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snap) = snap_opt {
                    let _ = self.test_run_events.send(snap);
                }
            }
            PyToCoreMessage::TestCaseStarted {
                run_id: _,
                node_id,
                case_id,
                name,
                group_path,
                timestamp_ms,
            } => {
                let snap_opt = {
                    let mut map = self.test_runs.write();
                    if let Some(snap) = map.get_mut(&node_id) {
                        snap.status = TestRunStatus::Running;
                        snap.current_case_id = Some(case_id.clone());
                        if let Some(st) = snap.started_at_ms {
                            snap.elapsed_ms = timestamp_ms.saturating_sub(st);
                        }
                        snap.cases.insert(
                            case_id.clone(),
                            TestCaseRuntime {
                                case_id,
                                name: name.clone(),
                                group_path,
                                verdict: TestCaseVerdict::Running,
                                runtime_ms: 0,
                                summary: "Running...".to_string(),
                                error: None,
                                started_at_ms: Some(timestamp_ms),
                                finished_at_ms: None,
                            },
                        );
                        snap.summary = format!(
                            "Running ({}/{}) {}",
                            snap.executed_count + 1,
                            snap.total_selected,
                            name
                        );
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snap) = snap_opt {
                    let _ = self.test_run_events.send(snap);
                }
            }
            PyToCoreMessage::TestStep {
                run_id: _,
                node_id,
                step,
            } => {
                let snap_opt = {
                    let mut map = self.test_runs.write();
                    if let Some(snap) = map.get_mut(&node_id) {
                        snap.elapsed_ms = step.elapsed_ms;
                        snap.steps.push(step);
                        if snap.steps.len() > 5000 {
                            let overflow = snap.steps.len() - 5000;
                            snap.steps.drain(0..overflow);
                        }
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snap) = snap_opt {
                    let _ = self.test_run_events.send(snap);
                }
            }
            PyToCoreMessage::TestCaseFinished {
                run_id: _,
                node_id,
                case_id,
                name,
                group_path,
                verdict,
                runtime_ms,
                summary,
                error,
                timestamp_ms,
            } => {
                let snap_opt = {
                    let mut map = self.test_runs.write();
                    if let Some(snap) = map.get_mut(&node_id) {
                        if snap.current_case_id.as_deref() == Some(case_id.as_str()) {
                            snap.current_case_id = None;
                        }
                        snap.executed_count += 1;
                        match verdict {
                            TestCaseVerdict::Passed => snap.passed_count += 1,
                            TestCaseVerdict::Failed => snap.failed_count += 1,
                            TestCaseVerdict::Aborted => snap.aborted_count += 1,
                            TestCaseVerdict::Skipped => snap.skipped_count += 1,
                            _ => {}
                        }
                        if let Some(st) = snap.started_at_ms {
                            snap.elapsed_ms = timestamp_ms.saturating_sub(st);
                        }
                        let started = snap
                            .cases
                            .get(&case_id)
                            .and_then(|c| c.started_at_ms);
                        snap.cases.insert(
                            case_id.clone(),
                            TestCaseRuntime {
                                case_id,
                                name,
                                group_path,
                                verdict,
                                runtime_ms,
                                summary,
                                error,
                                started_at_ms: started,
                                finished_at_ms: Some(timestamp_ms),
                            },
                        );
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snap) = snap_opt {
                    let _ = self.test_run_events.send(snap);
                }
            }
            PyToCoreMessage::TestRunPaused {
                run_id: _,
                node_id,
                paused,
            } => {
                let snap_opt = {
                    let mut map = self.test_runs.write();
                    if let Some(snap) = map.get_mut(&node_id) {
                        snap.status = if paused {
                            TestRunStatus::Paused
                        } else {
                            TestRunStatus::Running
                        };
                        Some(snap.clone())
                    } else {
                        None
                    }
                };
                if let Some(snap) = snap_opt {
                    let _ = self.test_run_events.send(snap);
                }
            }
            PyToCoreMessage::AutomationFinished {
                run_id,
                node_id,
                passed,
                summary,
                stopped,
                total_cases,
                passed_count,
                failed_count,
                aborted_count,
                runtime_ms,
            } => {
                let level = if passed { "info" } else if stopped { "warn" } else { "error" };
                self.push_log(&node_id, level, &summary);

                {
                    let mut active = self.active_run_by_node.write();
                    if active.get(&node_id).map(|s| s.as_str()) == Some(run_id.as_str()) {
                        active.remove(&node_id);
                    }
                }
                self.py_active_auto_buses.write().remove(&run_id);
                self.recompute_py_listeners();
                let case_order = self
                    .run_case_orders
                    .write()
                    .remove(&run_id)
                    .unwrap_or_default();

                let (snap_opt, ordered_cases) = {
                    let mut map = self.test_runs.write();
                    if let Some(snap) = map.get_mut(&node_id) {
                        snap.status = if stopped {
                            TestRunStatus::Stopped
                        } else if !passed && total_cases == 0 {
                            TestRunStatus::Error
                        } else {
                            TestRunStatus::Completed
                        };
                        snap.current_case_id = None;
                        snap.elapsed_ms = runtime_ms;
                        snap.summary = summary.clone();
                        let mut ordered = Vec::new();
                        for cid in &case_order {
                            if let Some(c) = snap.cases.get(cid) {
                                ordered.push(c.clone());
                            }
                        }
                        if ordered.is_empty() {
                            ordered = snap.cases.values().cloned().collect();
                        }
                        (Some(snap.clone()), ordered)
                    } else {
                        (None, Vec::new())
                    }
                };
                if let Some(snap) = snap_opt {
                    let _ = self.test_run_events.send(snap);
                }
                if let Some(tx) = self.auto_waiters.write().remove(&run_id) {
                    let _ = tx.send(AutomationResult {
                        run_id,
                        node_id,
                        passed,
                        summary,
                        stopped,
                        total_cases,
                        passed_count,
                        failed_count,
                        aborted_count,
                        runtime_ms,
                        cases: ordered_cases,
                    });
                }
            }
            PyToCoreMessage::EmitPort {
                node_id,
                port,
                value,
            } => {
                self.emit_port_value(&node_id, &port, value).await;
            }
            PyToCoreMessage::PushUiState { node_id, state } => {
                self.module_ui_states.write().insert(node_id.clone(), state.clone());
                let _ = self.custom_events.send(CustomModuleEvent {
                    kind: "ui_state".to_string(),
                    node_id,
                    port: None,
                    value: state,
                    timestamp_us: self.now_us(),
                });
            }
        }
    }

    /// Emit a value from a CustomModule output/inout port and route it along all connected
    /// peer-to-peer topology edges to downstream CustomModules (both UI windows and Python workers).
    pub async fn emit_port_value(&self, source_node_id: &str, source_port: &str, value: Value) {
        let (src_enabled, routes) = {
            let proj = self.project.read();
            let enabled = proj
                .nodes
                .iter()
                .find(|n| n.id == source_node_id)
                .map(|n| n.is_enabled())
                .unwrap_or(false);
            if !enabled {
                (false, Vec::new())
            } else {
                let all_routes = proj.port_routes_from(source_node_id, source_port);
                let filtered: Vec<(String, String)> = all_routes
                    .into_iter()
                    .filter(|(tid, _)| {
                        proj.nodes
                            .iter()
                            .find(|n| n.id == *tid)
                            .map(|n| n.is_enabled())
                            .unwrap_or(false)
                    })
                    .collect();
                (true, filtered)
            }
        };
        if !src_enabled {
            return;
        }
        let ts = self.now_us();
        self.port_values
            .write()
            .insert((source_node_id.to_string(), source_port.to_string()), value.clone());
        let _ = self.custom_events.send(CustomModuleEvent {
            kind: "port_tx".to_string(),
            node_id: source_node_id.to_string(),
            port: Some(source_port.to_string()),
            value: value.clone(),
            timestamp_us: ts,
        });

        for (target_node_id, target_port) in routes {
            self.port_values
                .write()
                .insert((target_node_id.clone(), target_port.clone()), value.clone());
            let _ = self.custom_events.send(CustomModuleEvent {
                kind: "port_rx".to_string(),
                node_id: target_node_id.clone(),
                port: Some(target_port.clone()),
                value: value.clone(),
                timestamp_us: ts,
            });
            if let Some(ref bridge) = *self.py_bridge.lock().await {
                bridge.send(CoreToPyMessage::PortRx {
                    node_id: target_node_id,
                    port: target_port,
                    value: value.clone(),
                });
            }
        }
    }

    /// Dispatch a custom UI action (from HTML SDK or Panel button) into that module's Python worker.
    pub async fn dispatch_custom_ui_action(&self, node_id: &str, action: &str, payload: Value) {
        let enabled = self
            .project
            .read()
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .map(|n| n.is_enabled())
            .unwrap_or(false);
        if !enabled {
            return;
        }
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            bridge.send(CoreToPyMessage::UiAction {
                node_id: node_id.to_string(),
                action: action.to_string(),
                payload,
            });
        }
    }

    /// Ensure directory & starter template files exist for a CustomModule (`module.yaml`, `logic.py`, `ui/index.html`, `panel.json`).
    pub fn ensure_custom_module_scaffold(
        &self,
        node_id: &str,
        node_name: &str,
        cfg: &canx_core::CustomModuleConfig,
    ) -> Result<(), String> {
        let root = self.project_root.read().clone();
        let mod_dir = resolve_path(&root, &cfg.module_dir);
        let ui_dir = mod_dir.join("ui");
        std::fs::create_dir_all(&ui_dir).map_err(|e| e.to_string())?;

        // Always keep module.yaml & panel.json synchronized so CLI AI agents and Git can inspect them
        let manifest = json!({
            "id": node_id,
            "name": node_name,
            "description": cfg.description,
            "ui_mode": cfg.ui_mode,
            "enable_python": cfg.enable_python,
            "script_path": cfg.script_path,
            "html_path": cfg.html_path,
            "ports": cfg.ports,
        });
        if let Ok(yaml) = serde_yaml::to_string(&manifest) {
            let _ = std::fs::write(mod_dir.join("module.yaml"), yaml);
        }
        if let Ok(pjson) = serde_json::to_string_pretty(&cfg.panel_widgets) {
            let _ = std::fs::write(mod_dir.join("panel.json"), pjson);
        }

        // Create starter logic.py only if missing
        let script_p = resolve_path(&root, &cfg.script_path);
        if !script_p.exists() {
            if let Some(parent) = script_p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let py_template = default_custom_module_python(node_name, cfg);
            std::fs::write(&script_p, py_template).map_err(|e| e.to_string())?;
        }

        // Create starter ui/index.html only if missing
        let html_p = resolve_path(&root, &cfg.html_path);
        if !html_p.exists() {
            if let Some(parent) = html_p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let html_template = default_custom_module_html(node_name);
            std::fs::write(&html_p, html_template).map_err(|e| e.to_string())?;
        }

        Ok(())
    }

    pub fn read_custom_html(&self, node_id: &str) -> Result<String, String> {
        let (node_name, cfg) = self.find_custom_module(node_id)?;
        let _ = self.ensure_custom_module_scaffold(node_id, &node_name, &cfg);
        let p = resolve_path(&self.project_root.read(), &cfg.html_path);
        std::fs::read_to_string(&p)
            .map_err(|e| format!("Failed to read HTML '{}': {}", p.display(), e))
    }

    pub fn write_custom_html(&self, node_id: &str, content: &str) -> Result<(), String> {
        let (_, cfg) = self.find_custom_module(node_id)?;
        let p = resolve_path(&self.project_root.read(), &cfg.html_path);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, content)
            .map_err(|e| format!("Failed to write HTML '{}': {}", p.display(), e))
    }

    pub fn get_custom_runtime_snapshot(&self, node_id: &str) -> Value {
        let connected_buses = self.project.read().connected_buses(node_id);
        let mut ports = serde_json::Map::new();
        for ((nid, pname), val) in self.port_values.read().iter() {
            if nid == node_id {
                ports.insert(pname.clone(), val.clone());
            }
        }
        let ui_state = self
            .module_ui_states
            .read()
            .get(node_id)
            .cloned()
            .unwrap_or(Value::Null);
        let bus_prefixes: Vec<String> = connected_buses
            .iter()
            .map(|b| format!("{}::", b))
            .collect();
        let mut can_signals = serde_json::Map::new();
        if !bus_prefixes.is_empty() {
            for (k, v) in self.latest_signals.read().iter() {
                if bus_prefixes.iter().any(|p| k.starts_with(p.as_str())) {
                    can_signals.insert(k.clone(), json!(v));
                }
            }
        }
        json!({
            "node_id": node_id,
            "connected_buses": connected_buses,
            "ports": Value::Object(ports),
            "ui_state": ui_state,
            "can_signals": Value::Object(can_signals),
        })
    }

    fn find_custom_module(
        &self,
        node_id: &str,
    ) -> Result<(String, canx_core::CustomModuleConfig), String> {
        let proj = self.project.read();
        let node = proj
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| format!("Custom module '{}' not found", node_id))?;
        match &node.kind {
            NodeKind::CustomModule(cfg) => Ok((node.name.clone(), cfg.clone())),
            _ => Err(format!("Node '{}' is not a CustomModule", node_id)),
        }
    }

    /// Route a frame on a Live CAN Bus: verify origin connectivity/enabled, bus enabled & CAN 2.0 vs FD guard,
    /// verify not a Replay bus, pass through mapped CAN Channel, decode with DBC, store in Trace + Scope,
    /// and forward to Python listeners!
    pub async fn route_live_frame(
        &self,
        mut frame: CanFrame,
        origin_node_id: Option<&str>,
    ) -> Result<(), String> {
        let (
            origin_err,
            bus_name,
            bus_enabled,
            bus_is_fd,
            is_replay_bus,
            mapped_virtual_ch,
        ) = {
            let proj = self.project.read();
            let o_err = if let Some(origin_id) = origin_node_id {
                match proj.nodes.iter().find(|n| n.id == origin_id) {
                    None => Some(format!(
                        "未知或已删除模组 '{}' 尝试向总线 '{}' 发送帧，已拦截",
                        origin_id, frame.bus_id
                    )),
                    Some(origin_node) if !origin_node.is_enabled() => Some(format!(
                        "模组 '{}' ({}) 已停用，已拦截总线 '{}' 上的发送请求",
                        origin_node.name, origin_id, frame.bus_id
                    )),
                    Some(origin_node)
                        if !proj.connected_buses(origin_id).iter().any(|b| b == &frame.bus_id) =>
                    {
                        Some(format!(
                            "模组 '{}' ({}) 未连接到 CAN 总线 '{}'，已拦截发送请求",
                            origin_node.name, origin_id, frame.bus_id
                        ))
                    }
                    _ => None,
                }
            } else {
                None
            };

            let bus = proj
                .nodes
                .iter()
                .find(|n| n.id == frame.bus_id)
                .ok_or_else(|| format!("CAN Bus '{}' not found", frame.bus_id))?;
            let (b_enabled, b_is_fd, is_replay) = match &bus.kind {
                NodeKind::CanBus(c) => (c.enabled, c.is_fd, c.mode == BusMode::Replay),
                _ => return Err(format!("Node '{}' is not a CAN Bus", frame.bus_id)),
            };

            // Find any mapped CanChannel connected to this bus
            let mut v_ch: Option<(u8, u8, bool)> = None;
            for edge in &proj.edges {
                let peer = if edge.source == frame.bus_id {
                    &edge.target
                } else if edge.target == frame.bus_id {
                    &edge.source
                } else {
                    continue;
                };
                if let Some(p_node) = proj.nodes.iter().find(|n| n.id == *peer) {
                    if let NodeKind::CanChannel(ch) = &p_node.kind {
                        if ch.enabled && ch.mapping.is_virtual {
                            v_ch = Some((ch.logical_channel, ch.mapping.hardware_channel, ch.silent));
                            break;
                        }
                    }
                }
            }
            (o_err, bus.name.clone(), b_enabled, b_is_fd, is_replay, v_ch)
        };

        if let Some(err) = origin_err {
            if let Some(oid) = origin_node_id {
                self.push_log_throttled(&frame.bus_id, oid, "warn", &err);
            }
            return Err(err);
        }

        if !bus_enabled {
            let msg = format!(
                "CAN 总线 '{}' 已停用，已拦截帧 0x{:X} [来源: {}]",
                bus_name, frame.id, frame.source
            );
            if origin_node_id.is_some() {
                self.push_log_throttled(&frame.bus_id, &frame.source, "warn", &msg);
            } else {
                self.push_log(&frame.bus_id, "warn", &msg);
            }
            return Err(msg);
        }

        if is_replay_bus {
            return Err("Cannot transmit live frames onto an Isolated Replay Bus".to_string());
        }

        if !bus_is_fd && frame_requires_can_fd(&frame) {
            let msg = format!(
                "已拦截 CAN FD 帧 0x{:X} (is_fd={}, brs={}, esi={}, len={})：总线 '{}' 当前配置为 CAN 2.0，禁止发送 FD 帧 [来源: {}]",
                frame.id,
                frame.is_fd,
                frame.brs,
                frame.esi,
                frame.data.len(),
                bus_name,
                frame.source
            );
            if origin_node_id.is_some() {
                self.push_log_throttled(&frame.bus_id, &format!("fd_guard:{}", frame.source), "error", &msg);
            } else {
                self.push_log(&frame.bus_id, "error", &msg);
            }
            return Err(msg);
        }

        if let Some((logical_ch, hw_ch, is_silent)) = mapped_virtual_ch {
            frame.channel = logical_ch;
            if !is_silent {
                match self.virtual_vn1630.transmit(hw_ch, frame.clone()) {
                    Ok(loopback_frames) => {
                        for mut lf in loopback_frames {
                            if lf.source.ends_with("->self_ack") {
                                lf.channel = logical_ch;
                                self.record_decoded_frame_with_scope(lf, false);
                            } else {
                                self.record_decoded_frame(lf);
                            }
                        }
                    }
                    Err(HalError::BusOff) => {
                        let err_frame = CanFrame {
                            timestamp_us: frame.timestamp_us,
                            bus_id: frame.bus_id.clone(),
                            channel: logical_ch,
                            id: 0,
                            is_extended: false,
                            is_fd: false,
                            brs: false,
                            esi: false,
                            is_rtr: false,
                            is_error: true,
                            dlc: 0,
                            data: Vec::new(),
                            direction: FrameDirection::Tx,
                            source: format!("VN1630-VIRT-0001:ch{}:bus_off", hw_ch),
                        };
                        self.record_decoded_frame(err_frame);
                        let _ = self.trace_events.send(());
                        self.push_log(
                            &frame.bus_id,
                            "error",
                            "Virtual VN1630 TX error: Hardware channel is Bus-Off",
                        );
                        return Err(HalError::BusOff.to_string());
                    }
                    Err(e) => {
                        self.push_log(&frame.bus_id, "error", format!("Virtual VN1630 TX error: {}", e));
                        return Err(e.to_string());
                    }
                }
            }
        }

        // Transmit onto any active real Vector XL hardware channels bound to this bus
        let real_sessions: Vec<Arc<VectorXlChannelSession>> = self
            .real_xl_sessions
            .read()
            .get(&frame.bus_id)
            .cloned()
            .unwrap_or_default();
        for sess in real_sessions {
            frame.channel = sess.logical_channel;
            if sess.silent {
                continue;
            }
            if let Err(e) = sess.transmit(&frame) {
                self.push_log(
                    &frame.bus_id,
                    "error",
                    format!("Vector XL TX error ({} CH{}): {}", sess.device_serial, sess.hw_channel, e),
                );
                return Err(e.to_string());
            }
        }

        let forward_py = self.has_py_listener_for_bus(&frame.bus_id);
        let (msg_name, sig_map) =
            self.record_decoded_frame_inner(frame.clone(), true, forward_py);
        {
            if let Some(mgr) = self.xcp_manager.read().as_ref() {
                mgr.on_can_frame(&frame);
            }
        }

        // Forward to Python Worker only when an ECU/Custom node or active Automation suite listens on this bus
        if forward_py {
            if let Some(ref bridge) = *self.py_bridge.lock().await {
                let _ = origin_node_id;
                bridge.send(CoreToPyMessage::FrameRx {
                    frame,
                    message_name: msg_name,
                    signals: sig_map,
                });
            }
        }
        Ok(())
    }

    fn ingest_replay_frame(&self, frame: CanFrame) {
        self.record_decoded_frame(frame);
    }

    fn record_decoded_frame(&self, frame: CanFrame) {
        let _ = self.record_decoded_frame_inner(frame, true, false);
    }

    fn record_decoded_frame_with_scope(&self, frame: CanFrame, push_scope: bool) {
        let _ = self.record_decoded_frame_inner(frame, push_scope, false);
    }

    fn record_decoded_frame_inner(
        &self,
        frame: CanFrame,
        push_scope: bool,
        need_sig_map: bool,
    ) -> (Option<String>, HashMap<String, f64>) {
        let decoded = if frame.is_error {
            None
        } else {
            let dbcs = self.bus_dbcs.read();
            dbcs.get(&frame.bus_id)
                .and_then(|db| db.decode_frame(frame.id, &frame.data))
        };

        let allow_scope = push_scope && self.should_push_scope_for_bus(&frame.bus_id);
        let mut sig_map = if need_sig_map && push_scope {
            decoded
                .as_ref()
                .map(|d| HashMap::with_capacity(d.signals.len()))
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        let (msg_name, signals) = if let Some(d) = decoded {
            if push_scope {
                let mut scope_items: Vec<(String, f64)> = if allow_scope {
                    Vec::with_capacity(d.signals.len())
                } else {
                    Vec::new()
                };
                {
                    let mut latest = self.latest_signals.write();
                    for s in &d.signals {
                        let scope_key = format!("{}::{}.{}", frame.bus_id, d.message_name, s.name);
                        if let Some(slot) = latest.get_mut(&scope_key) {
                            *slot = s.physical_value;
                        } else {
                            latest.insert(scope_key.clone(), s.physical_value);
                        }
                        if need_sig_map {
                            sig_map.insert(s.name.clone(), s.physical_value);
                        }
                        if allow_scope {
                            scope_items.push((scope_key, s.physical_value));
                        }
                    }
                }
                if allow_scope && !scope_items.is_empty() {
                    let batch: Vec<(&str, u64, f64)> = scope_items
                        .iter()
                        .map(|(k, v)| (k.as_str(), frame.timestamp_us, *v))
                        .collect();
                    self.scope.push_batch(&batch);
                }
            }
            (Some(d.message_name), d.signals)
        } else {
            (None, Vec::new())
        };

        self.trace.push_discard(frame, msg_name.clone(), signals);
        (msg_name, sig_map)
    }

    fn resolve_virtual_logical_channel(&self, bus_id: &str, hw_channel: u8) -> u8 {
        let proj = self.project.read();
        for edge in &proj.edges {
            let peer = if edge.source == bus_id {
                &edge.target
            } else if edge.target == bus_id {
                &edge.source
            } else {
                continue;
            };
            if let Some(p_node) = proj.nodes.iter().find(|n| n.id == *peer) {
                if let NodeKind::CanChannel(ch) = &p_node.kind {
                    if ch.enabled && ch.mapping.is_virtual && ch.mapping.hardware_channel == hw_channel {
                        return ch.logical_channel;
                    }
                }
            }
        }
        hw_channel
    }

    pub fn inject_virtual_error(&self, hw_channel: u8, bus_id: &str) -> Result<(), String> {
        let logical_ch = self.resolve_virtual_logical_channel(bus_id, hw_channel);
        let mut err_frame = self
            .virtual_vn1630
            .inject_error_frame(hw_channel, bus_id, self.now_us())
            .map_err(|e| e.to_string())?;
        err_frame.channel = logical_ch;
        self.record_decoded_frame(err_frame);
        let _ = self.trace_events.send(());
        Ok(())
    }

    pub fn control_replay(
        &self,
        node_id: &str,
        action: &str,
        value: Option<f64>,
    ) -> Result<ReplayStatusEvent, String> {
        if action == "play" {
            let proj = self.project.read();
            if let Some(node) = proj.nodes.iter().find(|n| n.id == node_id) {
                if !node.is_enabled() {
                    return Err(format!("Log Replay '{}' 已停用，请先启用后再播放", node.name));
                }
            }
        }
        let mut replays = self.replays.write();
        let sess = replays
            .get_mut(node_id)
            .ok_or_else(|| format!("Replay session not loaded for node '{}'", node_id))?;

        match action {
            "play" => {
                if sess.current_index >= sess.recording.frames.len() {
                    sess.current_index = 0;
                    sess.current_us = 0;
                    self.scope.clear_prefix(&format!("{}::", sess.bus_id));
                }
                sess.state = ReplayPlaybackState::Playing;
            }
            "pause" => {
                sess.state = ReplayPlaybackState::Paused;
            }
            "stop" => {
                sess.state = ReplayPlaybackState::Stopped;
                sess.current_index = 0;
                sess.current_us = 0;
                self.scope.clear_prefix(&format!("{}::", sess.bus_id));
            }
            "seek_sec" => {
                let target_us = (value.unwrap_or(0.0).max(0.0) * 1_000_000.0) as u64;
                sess.current_us = target_us.min(sess.recording.duration_us);
                sess.current_index = sess
                    .recording
                    .frames
                    .partition_point(|f| f.timestamp_us < sess.current_us);
                // Clear replay trace/scope slice for clean scrub
                self.trace.clear_bus(&sess.bus_id);
                self.scope.clear_prefix(&format!("{}::", sess.bus_id));
                // Instantly pre-fill frames up to seek cursor for immediate waveform inspection!
                let preload: Vec<CanFrame> = sess.recording.frames[..sess.current_index]
                    .iter()
                    .map(|f| {
                        let mut c = f.clone();
                        c.bus_id = sess.bus_id.clone();
                        c.direction = FrameDirection::Replay;
                        c.source = format!("replay:{}", sess.node_id);
                        c
                    })
                    .collect();
                drop(replays);
                for f in preload {
                    self.ingest_replay_frame(f);
                }
                self.sync_replay_active();
                let _ = self.replay_events.send(());
                return self.get_replay_status(node_id);
            }
            "set_speed" => {
                sess.speed = value.unwrap_or(1.0).clamp(0.1, 10.0);
            }
            "set_loop" => {
                sess.loop_playback = value.unwrap_or(1.0) > 0.5;
            }
            other => return Err(format!("Unknown replay action: {}", other)),
        }

        let st = session_to_status(sess);
        drop(replays);
        self.sync_replay_active();
        let _ = self.replay_events.send(());
        Ok(st)
    }

    pub fn get_replay_status(&self, node_id: &str) -> Result<ReplayStatusEvent, String> {
        let replays = self.replays.read();
        let sess = replays
            .get(node_id)
            .ok_or_else(|| format!("Replay session not found for '{}'", node_id))?;
        Ok(session_to_status(sess))
    }

    pub fn list_replay_statuses(&self) -> Vec<ReplayStatusEvent> {
        self.replays.read().values().map(session_to_status).collect()
    }

    /// Discover TestGroups & TestCases defined in an Automation Test Module's master Python script.
    /// Caches valid discovery results keyed by `(node_id, script_path)` + latest `.py` mtime in the script folder.
    pub async fn discover_test_suite(&self, node_id: &str) -> Result<TestSuiteDiscovery, String> {
        let (script_path, configured_py) = {
            let proj = self.project.read();
            let node = proj
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .ok_or_else(|| format!("Automation node '{}' not found", node_id))?;
            match &node.kind {
                NodeKind::AutomationScript(sc) => {
                    (sc.script_path.clone(), proj.ide.python_executable.clone())
                }
                _ => return Err(format!("Node '{}' is not an Automation Script", node_id)),
            }
        };
        let root = self.project_root.read().clone();
        let abs_script = resolve_path(&root, &script_path);
        let cache_key = format!("{}::{}", node_id, abs_script.to_string_lossy().to_ascii_lowercase());
        let stamp = script_dir_mtime_fingerprint(&abs_script);

        if stamp > 0 {
            if let Some((cached_stamp, cached_disc)) = self.discover_cache.read().get(&cache_key) {
                if *cached_stamp == stamp && cached_disc.error.is_none() {
                    return Ok(cached_disc.clone());
                }
            }
        }

        let py_exe = resolve_python_executable(&root, configured_py.as_deref());
        let disc = py_discover_test_suite(&py_exe, &self.sdk_root, &root, node_id, &script_path).await;
        if stamp > 0 && disc.error.is_none() {
            self.discover_cache
                .write()
                .insert(cache_key, (stamp, disc.clone()));
        }
        Ok(disc)
    }

    pub fn get_test_run_snapshot(&self, node_id: &str) -> Option<TestRunSnapshot> {
        self.test_runs.read().get(node_id).cloned()
    }

    pub fn reset_test_run(&self, node_id: &str) -> Result<TestRunSnapshot, String> {
        if self.active_run_by_node.read().contains_key(node_id) {
            return Err("测试模块正在运行中，请先停止后再清空结果".to_string());
        }
        let (node_name, script_path, stop_on_fail) = {
            let proj = self.project.read();
            let node = proj
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .ok_or_else(|| format!("Automation node '{}' not found", node_id))?;
            match &node.kind {
                NodeKind::AutomationScript(sc) => {
                    (node.name.clone(), sc.script_path.clone(), sc.stop_on_fail)
                }
                _ => return Err(format!("Node '{}' is not an Automation Script", node_id)),
            }
        };
        let fresh = TestRunSnapshot {
            node_id: node_id.to_string(),
            run_id: None,
            suite_name: node_name,
            script_path,
            status: TestRunStatus::Idle,
            stop_on_fail,
            total_selected: 0,
            executed_count: 0,
            passed_count: 0,
            failed_count: 0,
            aborted_count: 0,
            skipped_count: 0,
            current_case_id: None,
            started_at_ms: None,
            elapsed_ms: 0,
            summary: "Ready".to_string(),
            cases: HashMap::new(),
            steps: Vec::new(),
        };
        self.test_runs
            .write()
            .insert(node_id.to_string(), fresh.clone());
        let _ = self.test_run_events.send(fresh.clone());
        Ok(fresh)
    }

    /// Start an Automation Test Suite non-blockingly and stream live `TestRunSnapshot` updates.
    /// Returns `(run_id, oneshot_receiver)` so callers can either fire-and-forget (UI) or await (MCP/tests).
    async fn launch_automation_suite_internal(
        self: &Arc<Self>,
        node_id: &str,
        case_ids: Option<Vec<String>>,
        stop_on_fail_override: Option<bool>,
    ) -> Result<(String, oneshot::Receiver<AutomationResult>), String> {
        if self.active_run_by_node.read().contains_key(node_id) {
            return Err(format!("Test module '{}' is already running", node_id));
        }

        if *self.state.read() != MeasurementState::Running {
            return Err("仿真测量未运行，请先点击「开始测量」启动仿真后再运行 Test Module".to_string());
        }

        let (node_name, script_path, buses, disabled_ids, cfg_stop_on_fail) = {
            let proj = self.project.read();
            let node = proj
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .ok_or_else(|| format!("Automation node '{}' not found", node_id))?;
            match &node.kind {
                NodeKind::AutomationScript(sc) => {
                    if !sc.enabled {
                        return Err(format!("测试模组 '{}' 已停用，请先启用后再运行", node.name));
                    }
                    (
                        node.name.clone(),
                        sc.script_path.clone(),
                        enabled_connected_buses(&proj, node_id),
                        sc.disabled_case_ids.clone(),
                        sc.stop_on_fail,
                    )
                }
                _ => return Err(format!("Node '{}' is not an Automation Script", node_id)),
            }
        };

        let effective_stop_on_fail = stop_on_fail_override.unwrap_or(cfg_stop_on_fail);

        // If caller didn't specify case_ids explicitly and the user unchecked some cases in UI,
        // discover the suite and filter out disabled_case_ids so canvas/MCP runs honor saved checkboxes.
        let effective_case_ids = if let Some(ids) = case_ids {
            Some(ids)
        } else if !disabled_ids.is_empty() {
            let disc = self.discover_test_suite(node_id).await?;
            if disc.error.is_none() {
                let mut all_ids = Vec::new();
                collect_tree_case_ids(&disc.tree, &mut all_ids);
                let filtered: Vec<String> = all_ids
                    .into_iter()
                    .filter(|id| !disabled_ids.contains(id))
                    .collect();
                Some(filtered)
            } else {
                None
            }
        } else {
            None
        };

        // Re-check after async suite discovery to close concurrent stop_measurement() race
        if *self.state.read() != MeasurementState::Running {
            return Err("仿真测量未运行，请先点击「开始测量」启动仿真后再运行 Test Module".to_string());
        }

        let run_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.auto_waiters.write().insert(run_id.clone(), tx);
        self.active_run_by_node
            .write()
            .insert(node_id.to_string(), run_id.clone());

        // Prepare snapshot (preserve unselected cases' previous verdicts if same script)
        let init_snap = {
            let mut map = self.test_runs.write();
            let prev_cases = map
                .get(node_id)
                .filter(|prev| prev.script_path == script_path)
                .map(|prev| prev.cases.clone())
                .unwrap_or_default();
            let snap = TestRunSnapshot {
                node_id: node_id.to_string(),
                run_id: Some(run_id.clone()),
                suite_name: node_name,
                script_path: script_path.clone(),
                status: TestRunStatus::Running,
                stop_on_fail: effective_stop_on_fail,
                total_selected: effective_case_ids.as_ref().map(|v| v.len()).unwrap_or(0),
                executed_count: 0,
                passed_count: 0,
                failed_count: 0,
                aborted_count: 0,
                skipped_count: 0,
                current_case_id: None,
                started_at_ms: Some(now_epoch_ms()),
                elapsed_ms: 0,
                summary: "Starting test suite...".to_string(),
                cases: prev_cases,
                steps: Vec::new(),
            };
            map.insert(node_id.to_string(), snap.clone());
            snap
        };
        let _ = self.test_run_events.send(init_snap);

        if let Some(ref bridge) = *self.py_bridge.lock().await {
            self.py_active_auto_buses
                .write()
                .insert(run_id.clone(), buses.clone());
            self.recompute_py_listeners();
            bridge.send(CoreToPyMessage::RunAutomation {
                run_id: run_id.clone(),
                node_id: node_id.to_string(),
                script_path,
                buses,
                case_ids: effective_case_ids,
                stop_on_fail: effective_stop_on_fail,
            });
            Ok((run_id, rx))
        } else {
            self.auto_waiters.write().remove(&run_id);
            self.active_run_by_node.write().remove(node_id);
            if let Some(snap) = self.test_runs.write().get_mut(node_id) {
                snap.status = TestRunStatus::Error;
                snap.summary = "Python worker is not connected".to_string();
                let _ = self.test_run_events.send(snap.clone());
            }
            Err("Python worker is not connected".to_string())
        }
    }

    pub async fn start_automation_suite(
        self: &Arc<Self>,
        node_id: &str,
        case_ids: Option<Vec<String>>,
        stop_on_fail: Option<bool>,
    ) -> Result<String, String> {
        let (run_id, _rx) = self
            .launch_automation_suite_internal(node_id, case_ids, stop_on_fail)
            .await?;
        Ok(run_id)
    }

    pub async fn run_automation_script_with_options(
        self: &Arc<Self>,
        node_id: &str,
        case_ids: Option<Vec<String>>,
        stop_on_fail: Option<bool>,
    ) -> Result<AutomationResult, String> {
        let (_run_id, rx) = self
            .launch_automation_suite_internal(node_id, case_ids, stop_on_fail)
            .await?;
        // No hardcoded 30s timeout: individual testcases enforce their own optional `timeout_sec`,
        // and users can stop any long-running suite at any time.
        rx.await
            .map_err(|_| "Automation script channel closed".to_string())
    }

    #[allow(dead_code)]
    pub async fn run_automation_script(
        self: &Arc<Self>,
        node_id: &str,
    ) -> Result<AutomationResult, String> {
        self.run_automation_script_with_options(node_id, None, None)
            .await
    }

    pub async fn pause_automation(&self, node_id: &str) -> Result<(), String> {
        if *self.state.read() != MeasurementState::Running {
            return Err("仿真测量未运行，无法暂停测试任务".to_string());
        }
        let run_id = self
            .active_run_by_node
            .read()
            .get(node_id)
            .cloned()
            .ok_or_else(|| "当前没有运行中的测试任务".to_string())?;
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            bridge.send(CoreToPyMessage::PauseAutomation { run_id });
            Ok(())
        } else {
            Err("Python worker is not connected".to_string())
        }
    }

    pub async fn resume_automation(&self, node_id: &str) -> Result<(), String> {
        if *self.state.read() != MeasurementState::Running {
            return Err("仿真测量未运行，无法恢复测试任务".to_string());
        }
        let run_id = self
            .active_run_by_node
            .read()
            .get(node_id)
            .cloned()
            .ok_or_else(|| "当前没有暂停中的测试任务".to_string())?;
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            bridge.send(CoreToPyMessage::ResumeAutomation { run_id });
            Ok(())
        } else {
            Err("Python worker is not connected".to_string())
        }
    }

    pub async fn stop_automation(&self, node_id: &str) -> Result<(), String> {
        let run_id = self
            .active_run_by_node
            .read()
            .get(node_id)
            .cloned()
            .ok_or_else(|| "当前没有运行中的测试任务".to_string())?;
        self.py_active_auto_buses.write().remove(&run_id);
        self.recompute_py_listeners();
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            bridge.send(CoreToPyMessage::StopAutomation { run_id });
            Ok(())
        } else {
            Err("Python worker is not connected".to_string())
        }
    }

    /// Export the latest test run snapshot of a Test Module to a standalone CANoe-style HTML or JSON report.
    pub fn export_test_report(
        &self,
        node_id: &str,
        format: &str,
        output_path: &str,
    ) -> Result<String, String> {
        let snap = self
            .test_runs
            .read()
            .get(node_id)
            .cloned()
            .ok_or_else(|| "暂无测试执行结果可导出，请先运行至少一条用例".to_string())?;
        let out_path = PathBuf::from(output_path);
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match format.to_lowercase().as_str() {
            "json" => {
                let text = serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())?;
                std::fs::write(&out_path, text).map_err(|e| e.to_string())?;
            }
            "html" => {
                let project_name = self.project.read().name.clone();
                let html = render_html_test_report(&project_name, &snap);
                std::fs::write(&out_path, html).map_err(|e| e.to_string())?;
            }
            other => return Err(format!("Unsupported report format: {}", other)),
        }
        Ok(out_path.to_string_lossy().to_string())
    }

    pub fn list_hardware_devices(&self) -> Vec<DetectedDevice> {
        if let Some(cached) = self.last_hardware_scan.read().as_ref() {
            return cached.devices.clone();
        }
        self.scan_hardware_devices().devices
    }

    pub fn scan_hardware_devices(&self) -> HardwareScanResult {
        let scan = scan_all_hardware();
        let diag = &scan.vector_xl;

        if diag.driver_loaded {
            let dll = diag.dll_path.as_deref().unwrap_or("vxlapi64.dll");
            let ver = diag.dll_version.as_deref().unwrap_or("vxlapi64.dll");
            if diag.real_device_count > 0 {
                self.push_log(
                    "hardware",
                    "info",
                    format!(
                        "硬件扫描成功：检测到 {} 台真实 Vector 硬件（共 {} 个 CAN 通道），已加载 {} [{}]",
                        diag.real_device_count, diag.total_xl_channels, ver, dll
                    ),
                );
            } else {
                self.push_log(
                    "hardware",
                    "warn",
                    format!(
                        "已加载 {} [{}]，但未检测到已连接的物理 Vector 硬件（当前仅内置 Virtual VN1630 可用）",
                        ver, dll
                    ),
                );
            }
        } else {
            let err = diag
                .error
                .as_deref()
                .unwrap_or("未检测到 Vector XL 驱动 (vxlapi64.dll)");
            self.push_log("hardware", "warn", format!("硬件扫描（Vector XL）未就绪：{}", err));
        }

        write_hardware_probe_log(&scan);
        *self.last_hardware_scan.write() = Some(scan.clone());
        scan
    }

    pub fn set_vxlapi_dll_path(&self, path: Option<String>) -> Result<HardwareScanResult, String> {
        let normalized = match path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let p = PathBuf::from(&raw);
                let target = if p.is_dir() {
                    p.join("vxlapi64.dll")
                } else {
                    p
                };
                if !target.exists() {
                    return Err(format!("指定的驱动文件不存在：{}", target.display()));
                }
                Some(target.to_string_lossy().to_string())
            }
            None => None,
        };

        save_hardware_settings_file(&HardwareSettings {
            vxlapi64_path: normalized.clone(),
        });
        set_custom_vxlapi_path(normalized);
        Ok(self.scan_hardware_devices())
    }

    pub fn virtual_channel_stats(&self) -> Vec<ChannelRuntimeStats> {
        (1..=4)
            .filter_map(|ch| self.virtual_vn1630.channel_stats(ch))
            .collect()
    }

    pub fn query_trace(&self, q: &TraceQuery) -> TracePage {
        self.trace.query_chronological(q)
    }

    pub fn query_trace_fixed(&self, bus_ids: &[String]) -> Vec<FixedTraceRow> {
        self.trace.query_fixed(bus_ids)
    }

    pub fn query_trace_statistics(&self, bus_ids: &[String]) -> Vec<TraceStatRow> {
        self.trace.query_statistics(bus_ids)
    }

    pub fn reset_trace_statistics(&self, bus_id: Option<&str>) {
        self.trace.reset_statistics(bus_id);
    }

    pub fn query_scope(
        &self,
        keys: &[String],
        t_start: Option<f64>,
        t_end: Option<f64>,
        max_points: usize,
    ) -> Vec<ScopeSeriesWindow> {
        self.scope.query_window(keys, t_start, t_end, max_points)
    }

    pub fn export_trace_asc(&self, path: &str, bus_id: Option<&str>) -> Result<usize, String> {
        let frames = self.trace.snapshot_frames(bus_id);
        let count = frames.len();
        let p = resolve_path(&self.project_root.read(), path);
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        LogRecording::write_asc(&p, &frames).map_err(|e| e.to_string())?;
        Ok(count)
    }

    pub fn list_all_signal_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for (bus_id, db) in self.bus_dbcs.read().iter() {
            for msg in db.messages_sorted() {
                for sig in &msg.signals {
                    keys.push(format!("{}::{}.{}", bus_id, msg.name, sig.name));
                }
            }
        }
        for sv in self.sysvars.list() {
            for leaf in sv.value.leaf_paths(&sv.name) {
                keys.push(format!("sysvar::{}", leaf));
            }
        }
        keys.sort();
        keys
    }
}

impl McpBackend for CanxEngine {
    fn get_topology_json(&self) -> Value {
        let proj = self.project.read().clone();
        let cached_hw = self.last_hardware_scan.read().clone();
        let (hw_devices, hw_diag) = match cached_hw {
            Some(hw) => (hw.devices, Some(hw.vector_xl)),
            None => (vec![self.virtual_vn1630.info()], None),
        };
        json!({
            "state": *self.state.read(),
            "project_root": self.project_root.read().to_string_lossy(),
            "project": proj,
            "replays": self.list_replay_statuses(),
            "hardware_devices": hw_devices,
            "hardware_diagnostics": hw_diag
        })
    }

    fn get_dbc_summary(&self, bus_id: Option<&str>) -> Value {
        let dbcs = self.bus_dbcs.read();
        let mut out = serde_json::Map::new();
        for (bid, db) in dbcs.iter() {
            if let Some(filter) = bus_id {
                if bid != filter {
                    continue;
                }
            }
            let msgs: Vec<Value> = db
                .messages_sorted()
                .into_iter()
                .map(|m| {
                    json!({
                        "id": m.id,
                        "id_hex": format!("0x{:X}", m.id),
                        "name": m.name,
                        "dlc": m.dlc,
                        "is_fd": m.is_fd,
                        "cycle_time_ms": m.cycle_time_ms,
                        "signals": m.signals.iter().map(|s| json!({
                            "name": s.name,
                            "unit": s.unit,
                            "min": s.min,
                            "max": s.max,
                            "factor": s.factor,
                            "offset": s.offset,
                            "value_table": s.value_table,
                        })).collect::<Vec<_>>()
                    })
                })
                .collect();
            out.insert(bid.clone(), Value::Array(msgs));
        }
        Value::Object(out)
    }

    fn get_sysvars_json(&self) -> Value {
        serde_json::to_value(self.sysvars.list()).unwrap_or(Value::Null)
    }

    fn set_sysvar(&self, name: &str, value: Value) -> Result<Value, String> {
        let sv = json_to_sysvar(value);
        if self.sysvars.get(name).is_none() && !name.contains('.') {
            self.sysvars.define(SysVarDef {
                name: name.to_string(),
                group: String::new(),
                value: sv.clone(),
                initial_value: sv.clone(),
                unit: String::new(),
                description: "Defined via MCP".to_string(),
                min: None,
                max: None,
                fields: Vec::new(),
            });
            self.sync_stubs();
            self.mark_dirty();
            let _ = self.sysvar_events.send(());
        } else if self
            .sysvars
            .set(name, sv.clone(), self.now_us(), "mcp")
            .is_none()
            && self.sysvars.get(name).is_none()
        {
            return Err(format!("SysVar '{}' not found", name));
        } else {
            self.mark_dirty();
            let _ = self.sysvar_events.send(());
        }
        Ok(json!({ "name": name, "value": sv }))
    }

    fn define_sysvar(&self, args: Value) -> Result<Value, String> {
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("Missing required 'name'")?
            .to_string();
        let old_name = args
            .get("old_name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let group = args
            .get("group")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let type_hint = args.get("type").and_then(|v| v.as_str());
        let raw_val = args.get("value").cloned().unwrap_or(Value::Null);
        let raw_init = args
            .get("initial_value")
            .cloned()
            .unwrap_or_else(|| raw_val.clone());

        let value = json_to_sysvar_typed(raw_val, type_hint);
        let initial_value = json_to_sysvar_typed(raw_init, type_hint);
        let unit = args
            .get("unit")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let description = args
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let min = args.get("min").and_then(|v| v.as_f64());
        let max = args.get("max").and_then(|v| v.as_f64());
        let fields: Vec<canx_core::SysVarFieldDef> = args
            .get("fields")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();

        let def = SysVarDef {
            name: name.clone(),
            group,
            value,
            initial_value,
            unit,
            description,
            min,
            max,
            fields,
        }
        .normalize();

        if let Some(old) = old_name {
            self.sysvars.update_def(old, def.clone(), self.now_us());
        } else {
            self.sysvars.define(def.clone());
        }
        self.sync_stubs();
        self.mark_dirty();
        let _ = self.sysvar_events.send(());
        Ok(serde_json::to_value(def).unwrap_or(Value::Null))
    }

    fn remove_sysvar(&self, name: &str) -> Result<Value, String> {
        if name.trim().is_empty() {
            return Err("Missing required 'name'".to_string());
        }
        let removed = self.sysvars.remove(name);
        if !removed {
            return Err(format!("SysVar '{}' not found", name));
        }
        self.sync_stubs();
        self.mark_dirty();
        let _ = self.sysvar_events.send(());
        Ok(json!({ "removed": true, "name": name }))
    }

    fn add_topology_node(&self, args: Value) -> Result<Value, String> {
        let kind_str = args
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or("Missing required 'kind'")?;
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("Missing required 'name'")?
            .to_string();

        let existing_count = self.project.read().nodes.len();
        let id = args
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                let slug: String = name
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                    .collect();
                let short = &uuid::Uuid::new_v4().to_string()[..4];
                format!("{}_{}_{}", kind_str, slug.trim_matches('_'), short)
            });

        let x = args
            .get("x")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(|| 160.0 + ((existing_count % 4) as f64) * 230.0);
        let y = args
            .get("y")
            .and_then(|v| v.as_f64())
            .unwrap_or_else(|| 80.0 + ((existing_count / 4) as f64) * 140.0);

        let cfg_patch = args.get("config").cloned().unwrap_or_else(|| json!({}));
        let script_code = args.get("script_code").and_then(|v| v.as_str());
        let html_code = args.get("html_code").and_then(|v| v.as_str());

        let node_kind = match kind_str {
            "can_channel" => {
                let mut base = serde_json::to_value(canx_core::CanChannelNodeConfig::default())
                    .map_err(|e| e.to_string())?;
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::CanChannelNodeConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                NodeKind::CanChannel(cfg)
            }
            "can_bus" => {
                let mut base = serde_json::to_value(canx_core::CanBusConfig::default())
                    .map_err(|e| e.to_string())?;
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::CanBusConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                NodeKind::CanBus(cfg)
            }
            "ecu_node" => {
                let mut base = json!({
                    "script_path": format!("nodes/{}.py", id),
                    "enabled": true,
                    "auto_start": true,
                    "args": {}
                });
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::ScriptNodeConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                let root = self.project_root.read().clone();
                let sp = resolve_path(&root, &cfg.script_path);
                if let Some(parent) = sp.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Some(code) = script_code {
                    std::fs::write(&sp, code).map_err(|e| e.to_string())?;
                } else if !sp.exists() {
                    std::fs::write(&sp, default_ecu_node_python(&name))
                        .map_err(|e| e.to_string())?;
                }
                NodeKind::EcuNode(cfg)
            }
            "automation_script" => {
                let mut base = json!({
                    "script_path": format!("tests/{}.py", id),
                    "enabled": true,
                    "auto_start": false,
                    "args": {}
                });
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::ScriptNodeConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                let root = self.project_root.read().clone();
                let sp = resolve_path(&root, &cfg.script_path);
                if let Some(parent) = sp.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Some(code) = script_code {
                    std::fs::write(&sp, code).map_err(|e| e.to_string())?;
                } else if !sp.exists() {
                    std::fs::write(&sp, default_testcase_python(&name))
                        .map_err(|e| e.to_string())?;
                }
                NodeKind::AutomationScript(cfg)
            }
            "trace" => {
                let mut base = json!({
                    "max_entries": 100000,
                    "display_mode": "chronological",
                    "auto_record_path": null
                });
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::TraceNodeConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                NodeKind::Trace(cfg)
            }
            "oscilloscope" => {
                let mut base = json!({
                    "time_window_sec": 15.0,
                    "signals": []
                });
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::ScopeNodeConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                NodeKind::Oscilloscope(cfg)
            }
            "log_replay" => {
                let mut base = json!({
                    "log_path": "logs/sample_drive.asc",
                    "speed": 1.0,
                    "loop_playback": true
                });
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::LogReplayConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                NodeKind::LogReplay(cfg)
            }
            "xcp_master" => {
                let mut base = serde_json::to_value(canx_core::XcpMasterConfig::default())
                    .map_err(|e| e.to_string())?;
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::XcpMasterConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                NodeKind::XcpMaster(cfg)
            }
            "custom_module" => {
                let dir = format!("modules/{}", id);
                let mut base = json!({
                    "module_dir": dir,
                    "description": format!("Custom module '{}' created via MCP", name),
                    "ui_mode": "panel",
                    "enable_python": true,
                    "script_path": format!("{}/logic.py", dir),
                    "html_path": format!("{}/ui/index.html", dir),
                    "ports": [],
                    "panel_widgets": []
                });
                merge_json(&mut base, cfg_patch);
                let cfg: canx_core::CustomModuleConfig =
                    serde_json::from_value(base).map_err(|e| e.to_string())?;
                let _ = self.ensure_custom_module_scaffold(&id, &name, &cfg);
                let root = self.project_root.read().clone();
                if let Some(code) = script_code {
                    let sp = resolve_path(&root, &cfg.script_path);
                    std::fs::write(&sp, code).map_err(|e| e.to_string())?;
                }
                if let Some(html) = html_code {
                    let hp = resolve_path(&root, &cfg.html_path);
                    std::fs::write(&hp, html).map_err(|e| e.to_string())?;
                }
                NodeKind::CustomModule(cfg)
            }
            other => return Err(format!("Unsupported node kind: '{}'", other)),
        };

        let node = TopologyNode {
            id: id.clone(),
            name: name.clone(),
            position: canx_core::NodePosition { x, y },
            kind: node_kind,
        };
        self.update_node(node.clone())?;

        let mut connected_edge: Option<TopologyEdge> = None;
        if let Some(bus_id) = args
            .get("connect_to_bus")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            let edge = TopologyEdge {
                id: format!("e_{}_{}_{}", id, bus_id, &uuid::Uuid::new_v4().to_string()[..4]),
                source: id.clone(),
                source_handle: None,
                target: bus_id.to_string(),
                target_handle: None,
                bus_tap_ratio: None,
            };
            self.add_edge(edge.clone())?;
            connected_edge = Some(edge);
        }

        self.push_log(
            "mcp",
            "info",
            format!("MCP created {} module '{}' (id={})", kind_str, name, id),
        );
        Ok(json!({
            "created": true,
            "node": node,
            "connected_edge": connected_edge
        }))
    }

    fn update_topology_node(&self, args: Value) -> Result<Value, String> {
        let node_id = args
            .get("node_id")
            .and_then(|v| v.as_str())
            .ok_or("Missing required 'node_id'")?;
        let existing = self
            .project
            .read()
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .cloned()
            .ok_or_else(|| format!("Node '{}' not found", node_id))?;

        let mut node_val = serde_json::to_value(&existing).map_err(|e| e.to_string())?;
        if let Some(name) = args.get("name").and_then(|v| v.as_str()) {
            node_val["name"] = Value::String(name.to_string());
        }
        if let Some(x) = args.get("x").and_then(|v| v.as_f64()) {
            node_val["position"]["x"] = json!(x);
        }
        if let Some(y) = args.get("y").and_then(|v| v.as_f64()) {
            node_val["position"]["y"] = json!(y);
        }
        if let Some(cfg_patch) = args.get("config") {
            merge_json(&mut node_val["config"], cfg_patch.clone());
        }

        let updated: TopologyNode =
            serde_json::from_value(node_val).map_err(|e| format!("Invalid config update: {}", e))?;

        let root = self.project_root.read().clone();
        if let Some(code) = args.get("script_code").and_then(|v| v.as_str()) {
            let sp = match &updated.kind {
                NodeKind::EcuNode(s) | NodeKind::AutomationScript(s) => Some(&s.script_path),
                NodeKind::CustomModule(c) => Some(&c.script_path),
                _ => None,
            };
            if let Some(rel) = sp {
                let p = resolve_path(&root, rel);
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::write(&p, code).map_err(|e| e.to_string())?;
            }
        }
        if let Some(html) = args.get("html_code").and_then(|v| v.as_str()) {
            if let NodeKind::CustomModule(c) = &updated.kind {
                let p = resolve_path(&root, &c.html_path);
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::write(&p, html).map_err(|e| e.to_string())?;
            }
        }

        self.update_node(updated.clone())?;
        Ok(json!({ "updated": true, "node": updated }))
    }

    fn delete_topology_node(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
        let nid = node_id.to_string();
        Box::pin(async move {
            if nid.trim().is_empty() {
                return Err("Missing required 'node_id'".to_string());
            }
            self.remove_node(&nid).await?;
            Ok(json!({ "deleted": true, "node_id": nid }))
        })
    }

    fn connect_topology_nodes(&self, args: Value) -> Result<Value, String> {
        let source = args
            .get("source")
            .and_then(|v| v.as_str())
            .ok_or("Missing required 'source'")?
            .to_string();
        let target = args
            .get("target")
            .and_then(|v| v.as_str())
            .ok_or("Missing required 'target'")?
            .to_string();
        let source_handle = args
            .get("source_handle")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let target_handle = args
            .get("target_handle")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let edge = TopologyEdge {
            id: format!("e_{}_{}_{}", source, target, &uuid::Uuid::new_v4().to_string()[..4]),
            source,
            source_handle,
            target,
            target_handle,
            bus_tap_ratio: None,
        };
        self.add_edge(edge.clone())?;
        Ok(json!({ "connected": true, "edge": edge }))
    }

    fn disconnect_topology_edge(&self, args: Value) -> Result<Value, String> {
        if let Some(eid) = args.get("edge_id").and_then(|v| v.as_str()) {
            self.remove_edge(eid)?;
            return Ok(json!({ "disconnected": true, "edge_id": eid }));
        }
        let src = args.get("source").and_then(|v| v.as_str());
        let dst = args.get("target").and_then(|v| v.as_str());
        if let (Some(s), Some(t)) = (src, dst) {
            let matching: Vec<String> = self
                .project
                .read()
                .edges
                .iter()
                .filter(|e| (e.source == s && e.target == t) || (e.source == t && e.target == s))
                .map(|e| e.id.clone())
                .collect();
            for eid in &matching {
                self.remove_edge(eid)?;
            }
            return Ok(json!({ "disconnected": true, "removed_edges": matching }));
        }
        Err("Provide either 'edge_id' or both 'source' and 'target'".to_string())
    }

    fn control_measurement(&self, _action: &str) -> BoxFuture<'_, Result<Value, String>> {
        // Handled through wrapper below in Arc<CanxEngine>
        Box::pin(async { Err("Use Arc<CanxEngine> McpBackend wrapper".to_string()) })
    }

    fn send_frame(
        &self,
        bus_id: &str,
        id: u32,
        data: Vec<u8>,
        is_fd: bool,
        allow_real_hw: bool,
    ) -> Result<Value, String> {
        let (bus_name, bus_enabled, bus_is_fd, is_replay, has_real_hw) = {
            let proj = self.project.read();
            let bus = proj
                .nodes
                .iter()
                .find(|n| n.id == bus_id)
                .ok_or_else(|| format!("CAN Bus '{}' not found", bus_id))?;
            let (b_enabled, b_fd, replay) = match &bus.kind {
                NodeKind::CanBus(c) => (c.enabled, c.is_fd, c.mode == BusMode::Replay),
                _ => return Err(format!("Node '{}' is not a CAN Bus", bus_id)),
            };
            (bus.name.clone(), b_enabled, b_fd, replay, proj.bus_has_real_hardware(bus_id))
        };
        if has_real_hw && !allow_real_hw {
            return Err("Safe Mode blocked TX on real hardware bus. Unlock MCP Safe Mode in CanX toolbar first.".to_string());
        }
        if !bus_enabled {
            return Err(format!("CAN 总线 '{}' 已停用，拒绝发送帧 0x{:X}", bus_name, id));
        }
        if is_replay {
            return Err("Cannot transmit live frames onto an Isolated Replay Bus".to_string());
        }
        let mut frame = CanFrame::new_data(bus_id, id, data, id > 0x7FF, is_fd, "mcp");
        frame.timestamp_us = self.now_us();
        if !bus_is_fd && frame_requires_can_fd(&frame) {
            let msg = format!(
                "已拦截 CAN FD 帧 0x{:X} (is_fd={}, brs={}, esi={}, len={})：总线 '{}' 当前配置为 CAN 2.0，禁止发送 FD 帧 [来源: mcp]",
                frame.id, frame.is_fd, frame.brs, frame.esi, frame.data.len(), bus_name
            );
            self.push_log(bus_id, "error", &msg);
            return Err(msg);
        }
        if let Some(sessions) = self.real_xl_sessions.read().get(bus_id) {
            for sess in sessions {
                frame.channel = sess.logical_channel;
                if !sess.silent {
                    sess.transmit(&frame).map_err(|e| e.to_string())?;
                }
            }
        }
        self.record_decoded_frame(frame.clone());
        let _ = self.trace_events.send(());
        Ok(json!({ "sent": true, "bus_id": bus_id, "id_hex": format!("0x{:X}", id), "dlc": frame.dlc }))
    }

    fn send_signal(
        &self,
        bus_id: &str,
        message: &str,
        signals: Value,
        allow_real_hw: bool,
    ) -> Result<Value, String> {
        let (bus_name, bus_enabled, bus_is_fd, is_replay, has_real_hw) = {
            let proj = self.project.read();
            let bus = proj
                .nodes
                .iter()
                .find(|n| n.id == bus_id)
                .ok_or_else(|| format!("CAN Bus '{}' not found", bus_id))?;
            let (b_enabled, b_fd, replay) = match &bus.kind {
                NodeKind::CanBus(c) => (c.enabled, c.is_fd, c.mode == BusMode::Replay),
                _ => return Err(format!("Node '{}' is not a CAN Bus", bus_id)),
            };
            (bus.name.clone(), b_enabled, b_fd, replay, proj.bus_has_real_hardware(bus_id))
        };
        if has_real_hw && !allow_real_hw {
            return Err("Safe Mode blocked signal TX on real hardware bus.".to_string());
        }
        if !bus_enabled {
            return Err(format!("CAN 总线 '{}' 已停用，拒绝发送信号 '{}'", bus_name, message));
        }
        if is_replay {
            return Err("Cannot transmit live signals onto an Isolated Replay Bus".to_string());
        }
        let sig_map: HashMap<String, f64> = signals
            .as_object()
            .ok_or("signals must be a JSON object")?
            .iter()
            .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
            .collect();
        let (id, is_ext, is_fd, data) = {
            let dbcs = self.bus_dbcs.read();
            let db = dbcs
                .get(bus_id)
                .ok_or_else(|| format!("No DBC loaded on bus '{}'", bus_id))?;
            db.encode_frame(message, &sig_map).map_err(|e| e.to_string())?
        };
        let mut frame = CanFrame::new_data(bus_id, id, data, is_ext, is_fd, "mcp");
        frame.timestamp_us = self.now_us();
        if !bus_is_fd && frame_requires_can_fd(&frame) {
            let msg = format!(
                "已拦截 CAN FD 信号帧 '{}' 0x{:X} (is_fd={}, brs={}, esi={}, len={})：总线 '{}' 当前配置为 CAN 2.0，禁止发送 FD 帧 [来源: mcp]",
                message, frame.id, frame.is_fd, frame.brs, frame.esi, frame.data.len(), bus_name
            );
            self.push_log(bus_id, "error", &msg);
            return Err(msg);
        }
        if let Some(sessions) = self.real_xl_sessions.read().get(bus_id) {
            for sess in sessions {
                frame.channel = sess.logical_channel;
                if !sess.silent {
                    sess.transmit(&frame).map_err(|e| e.to_string())?;
                }
            }
        }
        self.record_decoded_frame(frame);
        let _ = self.trace_events.send(());
        Ok(json!({ "sent": true, "bus_id": bus_id, "message": message, "id_hex": format!("0x{:X}", id) }))
    }

    fn query_trace(
        &self,
        bus_id: Option<&str>,
        id_hex: Option<&str>,
        text: Option<&str>,
        limit: usize,
    ) -> Value {
        let page = self.trace.query_chronological(&TraceQuery {
            bus_ids: bus_id.map(|b| vec![b.to_string()]).unwrap_or_default(),
            id_hex: id_hex.map(|s| s.to_string()),
            text: text.map(|s| s.to_string()),
            limit: Some(limit.min(500)),
            offset: None,
        });
        serde_json::to_value(page).unwrap_or(Value::Null)
    }

    fn get_scope_stats(&self, signal_key: &str, last_sec: Option<f64>) -> Value {
        match self.scope.stats(signal_key, last_sec) {
            Some(st) => serde_json::to_value(st).unwrap_or(Value::Null),
            None => json!({ "error": format!("No samples recorded yet for '{}'", signal_key), "available_keys": self.scope.list_keys() }),
        }
    }

    fn control_replay(&self, node_id: &str, action: &str, value: Option<f64>) -> Result<Value, String> {
        let st = CanxEngine::control_replay(self, node_id, action, value)?;
        Ok(serde_json::to_value(st).unwrap_or(Value::Null))
    }

    fn list_automation_cases(&self, _node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("Use Arc<CanxEngine> McpBackend wrapper".to_string()) })
    }

    fn run_automation(
        &self,
        _node_id: &str,
        _case_ids: Option<Vec<String>>,
        _stop_on_fail: Option<bool>,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("Use Arc<CanxEngine> McpBackend wrapper".to_string()) })
    }

    fn is_safe_mode_unlocked(&self) -> bool {
        self.safe_mode_unlocked.load(Ordering::Relaxed)
    }
}

/// Wrapper implementing `McpBackend` with full async `Arc<CanxEngine>` access.
pub struct EngineMcpAdapter(pub Arc<CanxEngine>);

impl McpBackend for EngineMcpAdapter {
    fn get_topology_json(&self) -> Value { self.0.get_topology_json() }
    fn get_dbc_summary(&self, bus_id: Option<&str>) -> Value { self.0.get_dbc_summary(bus_id) }
    fn get_sysvars_json(&self) -> Value { self.0.get_sysvars_json() }
    fn set_sysvar(&self, name: &str, value: Value) -> Result<Value, String> { self.0.set_sysvar(name, value) }
    fn define_sysvar(&self, args: Value) -> Result<Value, String> { self.0.define_sysvar(args) }
    fn remove_sysvar(&self, name: &str) -> Result<Value, String> { self.0.remove_sysvar(name) }
    fn add_topology_node(&self, args: Value) -> Result<Value, String> { self.0.add_topology_node(args) }
    fn update_topology_node(&self, args: Value) -> Result<Value, String> { self.0.update_topology_node(args) }
    fn delete_topology_node(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
        let eng = self.0.clone();
        let nid = node_id.to_string();
        Box::pin(async move {
            if nid.trim().is_empty() {
                return Err("Missing required 'node_id'".to_string());
            }
            eng.remove_node(&nid).await?;
            Ok(json!({ "deleted": true, "node_id": nid }))
        })
    }
    fn connect_topology_nodes(&self, args: Value) -> Result<Value, String> { self.0.connect_topology_nodes(args) }
    fn disconnect_topology_edge(&self, args: Value) -> Result<Value, String> { self.0.disconnect_topology_edge(args) }

    fn control_measurement(&self, action: &str) -> BoxFuture<'_, Result<Value, String>> {
        let eng = self.0.clone();
        let act = action.to_string();
        Box::pin(async move {
            match act.as_str() {
                "start" => {
                    eng.start_measurement().await?;
                    Ok(json!({ "state": "running" }))
                }
                "stop" => {
                    eng.stop_measurement().await?;
                    Ok(json!({ "state": "idle" }))
                }
                other => Err(format!("Unknown action: {}", other)),
            }
        })
    }

    fn send_frame(&self, bus_id: &str, id: u32, data: Vec<u8>, is_fd: bool, allow_real_hw: bool) -> Result<Value, String> {
        self.0.send_frame(bus_id, id, data, is_fd, allow_real_hw)
    }
    fn send_signal(&self, bus_id: &str, message: &str, signals: Value, allow_real_hw: bool) -> Result<Value, String> {
        self.0.send_signal(bus_id, message, signals, allow_real_hw)
    }
    fn query_trace(&self, bus_id: Option<&str>, id_hex: Option<&str>, text: Option<&str>, limit: usize) -> Value {
        <CanxEngine as McpBackend>::query_trace(&self.0, bus_id, id_hex, text, limit)
    }
    fn get_scope_stats(&self, signal_key: &str, last_sec: Option<f64>) -> Value {
        <CanxEngine as McpBackend>::get_scope_stats(&self.0, signal_key, last_sec)
    }
    fn control_replay(&self, node_id: &str, action: &str, value: Option<f64>) -> Result<Value, String> {
        <CanxEngine as McpBackend>::control_replay(&self.0, node_id, action, value)
    }
    fn list_automation_cases(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
        let eng = self.0.clone();
        let nid = node_id.to_string();
        Box::pin(async move {
            let disc = eng.discover_test_suite(&nid).await?;
            Ok(serde_json::to_value(disc).unwrap_or(Value::Null))
        })
    }
    fn run_automation(
        &self,
        node_id: &str,
        case_ids: Option<Vec<String>>,
        stop_on_fail: Option<bool>,
    ) -> BoxFuture<'_, Result<Value, String>> {
        let eng = self.0.clone();
        let nid = node_id.to_string();
        Box::pin(async move {
            let res = eng
                .run_automation_script_with_options(&nid, case_ids, stop_on_fail)
                .await?;
            Ok(serde_json::to_value(res).unwrap_or(Value::Null))
        })
    }
    fn is_safe_mode_unlocked(&self) -> bool { self.0.is_safe_mode_unlocked() }

    fn xcp_list_sessions(&self) -> Value {
        serde_json::to_value(self.0.xcp_list_statuses()).unwrap_or(Value::Null)
    }

    fn xcp_dispatch(
        &self,
        tool_name: &str,
        args: Value,
        allow_real_hw: bool,
    ) -> BoxFuture<'_, Result<Value, String>> {
        let eng = self.0.clone();
        let tname = tool_name.to_string();
        Box::pin(async move { eng.xcp_mcp_dispatch(&tname, args, allow_real_hw).await })
    }
}

fn session_to_status(s: &ReplaySession) -> ReplayStatusEvent {
    ReplayStatusEvent {
        node_id: s.node_id.clone(),
        bus_id: s.bus_id.clone(),
        state: s.state,
        current_us: s.current_us,
        duration_us: s.recording.duration_us,
        total_frames: s.recording.frames.len(),
        current_index: s.current_index,
        speed: s.speed,
        loop_playback: s.loop_playback,
        log_path: s.recording.path.clone(),
    }
}

pub(crate) fn resolve_path(root: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

fn load_project_or_default(root: &Path) -> CanxProject {
    let yaml_path = root.join("project.canx.yaml");
    if let Ok(text) = std::fs::read_to_string(&yaml_path) {
        if let Ok(proj) = serde_yaml::from_str::<CanxProject>(&text) {
            return proj;
        }
    }
    CanxProject {
        name: "New CanX Project".to_string(),
        version: "0.1.0".to_string(),
        description: String::new(),
        ide: Default::default(),
        nodes: Vec::new(),
        edges: Vec::new(),
        module_ui_states: HashMap::new(),
    }
}

fn enabled_connected_buses(proj: &CanxProject, node_id: &str) -> Vec<String> {
    proj.connected_buses(node_id)
        .into_iter()
        .filter(|bid| {
            proj.nodes
                .iter()
                .find(|n| n.id == *bid)
                .map(|n| n.is_enabled())
                .unwrap_or(false)
        })
        .collect()
}

fn ui_state_key_matches_node(key: &str, node_id: &str) -> bool {
    if key == node_id {
        return true;
    }
    if key == format!("panel::{}", node_id)
        || key.starts_with(&format!("panel::{}::", node_id))
    {
        return true;
    }
    if key.starts_with(&format!("dbc::{}::", node_id)) {
        return true;
    }
    if let Some(label) = key.strip_prefix("window::") {
        let san_id: String = node_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let exact_labels = [
            format!("win_channel_{}", san_id),
            format!("win_bus_{}", san_id),
            format!("win_trace_{}", san_id),
            format!("win_scope_{}", san_id),
            format!("win_replay_{}", san_id),
            format!("win_test_{}", san_id),
            format!("win_custom_{}", san_id),
            format!("win_xcp_cfg_{}", san_id),
            format!("win_xcp_panel_{}", san_id),
        ];
        if exact_labels.iter().any(|l| l == label) {
            return true;
        }
        if label.starts_with(&format!("win_xcp_picker_{}_", san_id))
            || label.starts_with(&format!("win_dbc_{}_", san_id))
        {
            return true;
        }
    }
    false
}

fn load_sysvars_file(root: &Path, store: &SysVarStore) {
    let p = root.join("sysvars.yaml");
    if let Ok(text) = std::fs::read_to_string(p) {
        if let Ok(defs) = serde_yaml::from_str::<Vec<SysVarDef>>(&text) {
            store.load_defs(defs);
            return;
        }
    }
    store.load_defs(Vec::new());
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HardwareSettings {
    vxlapi64_path: Option<String>,
}

fn canx_user_config_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .or_else(|_| std::env::var("XDG_CONFIG_HOME"))
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("CanX")
}

fn recent_projects_config_path() -> PathBuf {
    canx_user_config_dir().join("recent_projects.json")
}

fn hardware_settings_config_path() -> PathBuf {
    canx_user_config_dir().join("hardware_settings.json")
}

fn load_hardware_settings_file() -> HardwareSettings {
    let p = hardware_settings_config_path();
    let Ok(text) = std::fs::read_to_string(p) else {
        return HardwareSettings::default();
    };
    serde_json::from_str::<HardwareSettings>(&text).unwrap_or_default()
}

fn save_hardware_settings_file(settings: &HardwareSettings) {
    let p = hardware_settings_config_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(p, text);
    }
}

fn write_hardware_probe_log(scan: &HardwareScanResult) {
    let dir = canx_user_config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let log_path = dir.join("hardware_probe.log");
    let mut lines = Vec::new();
    lines.push(format!(
        "CanX Vector XL Hardware Probe Report ({})",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    ));
    lines.push(format!("driver_loaded: {}", scan.vector_xl.driver_loaded));
    lines.push(format!(
        "dll_path: {}",
        scan.vector_xl.dll_path.as_deref().unwrap_or("<none>")
    ));
    lines.push(format!(
        "dll_version: {}",
        scan.vector_xl.dll_version.as_deref().unwrap_or("<none>")
    ));
    lines.push(format!(
        "custom_dll_path: {}",
        scan.vector_xl.custom_dll_path.as_deref().unwrap_or("<auto>")
    ));
    lines.push(format!(
        "real_device_count: {} (total_xl_channels: {})",
        scan.vector_xl.real_device_count, scan.vector_xl.total_xl_channels
    ));
    if let Some(err) = &scan.vector_xl.error {
        lines.push(format!("error: {}", err));
    }
    lines.push("devices:".to_string());
    for d in &scan.devices {
        lines.push(format!(
            "  - {} [{}] (virtual={}, channels={}, driver={})",
            d.model,
            d.serial,
            d.is_virtual,
            d.channels.len(),
            d.driver_version
        ));
    }
    lines.push("tried_paths:".to_string());
    for t in &scan.vector_xl.tried_paths {
        lines.push(format!("  - {}", t));
    }
    let _ = std::fs::write(log_path, lines.join("\n"));
}

pub fn load_recent_projects_file() -> Vec<RecentProjectEntry> {
    let p = recent_projects_config_path();
    let Ok(text) = std::fs::read_to_string(p) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<RecentProjectEntry>>(&text).unwrap_or_default()
}

fn save_recent_projects_file(list: &[RecentProjectEntry]) {
    let p = recent_projects_config_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(p, text);
    }
}

fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    let entries = std::fs::read_dir(src).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".canx" || name == "__pycache__" || name == ".mcp.json" || name == ".git" {
            continue;
        }
        let s_path = entry.path();
        let d_path = dst.join(&name);
        if s_path.is_dir() {
            copy_dir_filtered(&s_path, &d_path)?;
        } else if s_path.is_file() {
            std::fs::copy(&s_path, &d_path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn build_template_project(name: &str, description: &str, template: &str) -> CanxProject {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();

    match template {
        "single_canfd" => {
            nodes.push(TopologyNode {
                id: "ch_1".into(),
                name: "CAN Channel 1".into(),
                position: canx_core::NodePosition { x: 40.0, y: 164.0 },
                kind: NodeKind::CanChannel(canx_core::CanChannelNodeConfig::default()),
            });
            nodes.push(TopologyNode {
                id: "bus_live_1".into(),
                name: "Live_CAN1".into(),
                position: canx_core::NodePosition { x: 290.0, y: 175.0 },
                kind: NodeKind::CanBus(canx_core::CanBusConfig::default()),
            });
            nodes.push(TopologyNode {
                id: "trace_1".into(),
                name: "Trace".into(),
                position: canx_core::NodePosition { x: 380.0, y: 290.0 },
                kind: NodeKind::Trace(canx_core::TraceNodeConfig {
                    enabled: true,
                    max_entries: 100_000,
                    display_mode: "chronological".into(),
                    auto_record_path: None,
                }),
            });
            nodes.push(TopologyNode {
                id: "scope_1".into(),
                name: "Oscilloscope".into(),
                position: canx_core::NodePosition { x: 640.0, y: 290.0 },
                kind: NodeKind::Oscilloscope(canx_core::ScopeNodeConfig {
                    enabled: true,
                    time_window_sec: 15.0,
                    signals: vec![],
                    layout_mode: None,
                    show_points: None,
                }),
            });
            for (eid, src, dst) in [
                ("e_ch1_bus1", "ch_1", "bus_live_1"),
                ("e_bus1_trace1", "bus_live_1", "trace_1"),
                ("e_bus1_scope1", "bus_live_1", "scope_1"),
            ] {
                edges.push(TopologyEdge {
                    id: eid.into(),
                    source: src.into(),
                    source_handle: None,
                    target: dst.into(),
                    target_handle: None,
                    bus_tap_ratio: None,
                });
            }
        }
        "dual_live_replay" => {
            let mut base = build_template_project(name, description, "single_canfd");
            nodes.append(&mut base.nodes);
            edges.append(&mut base.edges);
            nodes.push(TopologyNode {
                id: "replay_1".into(),
                name: "Log Replay".into(),
                position: canx_core::NodePosition { x: 40.0, y: 464.0 },
                kind: NodeKind::LogReplay(canx_core::LogReplayConfig {
                    enabled: true,
                    log_path: String::new(),
                    speed: 1.0,
                    loop_playback: true,
                    id_whitelist: vec![],
                    id_blacklist: vec![],
                }),
            });
            nodes.push(TopologyNode {
                id: "bus_replay_1".into(),
                name: "Replay_CAN".into(),
                position: canx_core::NodePosition { x: 290.0, y: 475.0 },
                kind: NodeKind::CanBus(canx_core::CanBusConfig {
                    mode: BusMode::Replay,
                    termination_resistor: false,
                    ..Default::default()
                }),
            });
            edges.push(TopologyEdge {
                id: "e_rep1_busrep1".into(),
                source: "replay_1".into(),
                source_handle: None,
                target: "bus_replay_1".into(),
                target_handle: None,
                bus_tap_ratio: None,
            });
            edges.push(TopologyEdge {
                id: "e_busrep1_scope1".into(),
                source: "bus_replay_1".into(),
                source_handle: None,
                target: "scope_1".into(),
                target_handle: None,
                bus_tap_ratio: None,
            });
        }
        _ => {
            // "blank" -> empty canvas ready for custom architecture
        }
    }

    CanxProject {
        name: name.to_string(),
        version: "0.1.0".to_string(),
        description: description.to_string(),
        ide: Default::default(),
        nodes,
        edges,
        module_ui_states: HashMap::new(),
    }
}

fn json_to_sysvar(v: Value) -> SysVarValue {
    match v {
        Value::Bool(b) => SysVarValue::Bool(b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SysVarValue::Int(i)
            } else {
                SysVarValue::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SysVarValue::String(s),
        Value::Array(arr) => {
            let bytes: Vec<u8> = arr
                .into_iter()
                .filter_map(|x| x.as_u64().map(|n| n as u8))
                .collect();
            SysVarValue::Bytes(bytes)
        }
        Value::Object(map) => {
            let mut fields = std::collections::BTreeMap::new();
            for (k, val) in map {
                fields.insert(k, json_to_sysvar(val));
            }
            SysVarValue::Struct(fields)
        }
        Value::Null => SysVarValue::String(String::new()),
    }
}

fn json_to_sysvar_typed(v: Value, type_hint: Option<&str>) -> SysVarValue {
    match type_hint {
        Some("int") => SysVarValue::Int(
            v.as_i64()
                .or_else(|| v.as_f64().map(|f| f as i64))
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
                .unwrap_or(0),
        ),
        Some("float") => SysVarValue::Float(
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                .unwrap_or(0.0),
        ),
        Some("bool") => SysVarValue::Bool(
            v.as_bool()
                .or_else(|| v.as_i64().map(|i| i != 0))
                .or_else(|| v.as_str().map(|s| s.eq_ignore_ascii_case("true") || s == "1"))
                .unwrap_or(false),
        ),
        Some("string") => SysVarValue::String(
            v.as_str()
                .map(|s| s.to_string())
                .unwrap_or_else(|| v.to_string()),
        ),
        Some("struct") => match v {
            Value::Object(_) => json_to_sysvar(v),
            _ => SysVarValue::Struct(std::collections::BTreeMap::new()),
        },
        _ => json_to_sysvar(v),
    }
}

fn merge_json(target: &mut Value, patch: Value) {
    match (target, patch) {
        (Value::Object(t), Value::Object(p)) => {
            for (k, v) in p {
                merge_json(t.entry(k).or_insert(Value::Null), v);
            }
        }
        (t, p) => {
            *t = p;
        }
    }
}

fn default_ecu_node_python(name: &str) -> String {
    format!(
        r#""""
CanX ECU Network Node: {name}
"""
from canx_sdk import Context, EcuNode, ReceivedFrame, on_message, on_start, on_timer


class {cls}(EcuNode):
    @on_start
    async def setup(self, ctx: Context) -> None:
        ctx.log.info("ECU node '{name}' started")

    @on_timer(100)
    async def cyclic_100ms(self, ctx: Context) -> None:
        # Example: read a global SysVar (scalar or struct dot-path) and send a CAN frame
        # rpm = ctx.sysvar.get("Powertrain::MotorState.rpm", 0)
        # await ctx.bus().send_frame(0x321, [0x01, 0x02, 0x03, 0x04])
        pass

    @on_message()
    async def on_any_frame(self, ctx: Context, frame: ReceivedFrame) -> None:
        pass
"#,
        cls = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .to_string()
            + "Node"
    )
}

fn default_testcase_python(name: &str) -> String {
    format!(
        r#""""
CanX Automation Test Module: {name}
Define TestGroups and TestCases in this master script (you can also import helper modules).
"""
from canx_sdk import TestContext, TestSuite

suite = TestSuite("{name}")


@suite.before_all
async def setup_bench(ctx: TestContext) -> None:
    ctx.step("Initialize test bench before suite execution")


with suite.group("Smoke Cases"):
    @suite.testcase("TC_001 - Basic Connectivity Check", id="tc_001")
    async def tc_001_basic(ctx: TestContext) -> None:
        ctx.step("Verify test context and SysVar access")
        await ctx.sleep_ms(100)
        ctx.pass_step("{name} basic check passed")
"#
    )
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Compute a lightweight mtime+size fingerprint for a Python test script and its sibling `.py` helpers
/// so discovery cache automatically invalidates when either the master suite or any imported helper changes.
fn script_dir_mtime_fingerprint(script_path: &Path) -> u128 {
    let mut hash: u128 = 0xcbf29ce484222325u128;
    let mut mix = |v: u128| {
        hash ^= v;
        hash = hash.wrapping_mul(0x100000001b3u128);
    };
    let Ok(meta) = std::fs::metadata(script_path) else {
        return 0;
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    mix(mtime);
    mix(meta.len() as u128);

    if let Some(dir) = script_path.parent() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut items: Vec<(String, u128, u64)> = Vec::new();
            for entry in entries.flatten().take(48) {
                if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_string();
                if !fname.ends_with(".py") {
                    continue;
                }
                if let Ok(m) = entry.metadata() {
                    let mt = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    items.push((fname, mt, m.len()));
                }
            }
            items.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, mt, sz) in items {
                mix(mt);
                mix(sz as u128);
            }
        }
    }
    hash
}

fn collect_tree_case_ids(nodes: &[TestTreeNode], out: &mut Vec<String>) {
    for n in nodes {
        match n.kind {
            canx_pybridge::TestNodeKind::Case => out.push(n.id.clone()),
            canx_pybridge::TestNodeKind::Group => collect_tree_case_ids(&n.children, out),
        }
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn render_html_test_report(project_name: &str, snap: &TestRunSnapshot) -> String {
    let mut case_list: Vec<&TestCaseRuntime> = snap.cases.values().collect();
    case_list.sort_by_key(|c| (c.started_at_ms.unwrap_or(u64::MAX), c.case_id.clone()));

    let overall_badge = if snap.failed_count > 0 {
        format!("<span class='badge fail'>FAILED ({})</span>", snap.failed_count)
    } else if snap.aborted_count > 0 || snap.status == TestRunStatus::Stopped {
        "<span class='badge warn'>STOPPED / ABORTED</span>".to_string()
    } else if snap.passed_count > 0 {
        format!("<span class='badge pass'>PASSED ({})</span>", snap.passed_count)
    } else {
        "<span class='badge neutral'>NOT RUN</span>".to_string()
    };

    let mut rows_html = String::new();
    for c in &case_list {
        let (v_cls, v_label) = match c.verdict {
            TestCaseVerdict::Passed => ("pass", "✓ PASS"),
            TestCaseVerdict::Failed => ("fail", "✗ FAIL"),
            TestCaseVerdict::Aborted => ("warn", "⊘ ABORTED"),
            TestCaseVerdict::Skipped => ("neutral", "– SKIPPED"),
            TestCaseVerdict::Running => ("neutral", "● RUNNING"),
            TestCaseVerdict::NotRun => ("neutral", "? NOT RUN"),
        };
        let group_str = if c.group_path.is_empty() {
            "—".to_string()
        } else {
            escape_html(&c.group_path.join(" / "))
        };
        let case_steps: Vec<&TestStepEvent> = snap
            .steps
            .iter()
            .filter(|s| s.case_id == c.case_id)
            .collect();
        let mut steps_html = String::new();
        for st in case_steps {
            let lvl_cls = match st.level.as_str() {
                "pass" => "pass",
                "fail" | "error" => "fail",
                "warn" => "warn",
                _ => "neutral",
            };
            let detail_block = match &st.detail {
                Some(d) if !d.trim().is_empty() => {
                    format!("<pre class='detail'>{}</pre>", escape_html(d))
                }
                _ => String::new(),
            };
            steps_html.push_str(&format!(
                "<tr><td class='mono'>{:.3}s</td><td><span class='badge {}'>{}</span></td><td>{}{}</td></tr>",
                st.elapsed_ms as f64 / 1000.0,
                lvl_cls,
                escape_html(&st.level.to_uppercase()),
                escape_html(&st.message),
                detail_block
            ));
        }
        let err_block = match &c.error {
            Some(e) if !e.trim().is_empty() => {
                format!("<div class='err-box'><pre>{}</pre></div>", escape_html(e))
            }
            _ => String::new(),
        };
        rows_html.push_str(&format!(
            "<details class='case-card {}' {}>
              <summary>
                <span class='case-name'>{}</span>
                <span class='case-group'>{}</span>
                <span class='badge {}'>{}</span>
                <span class='mono runtime'>{:.3} s</span>
              </summary>
              <div class='case-body'>
                <div class='case-summary'>{}</div>
                {}
                <table class='step-table'>
                  <thead><tr><th style='width:80px'>Elapsed</th><th style='width:80px'>Level</th><th>Message / Details</th></tr></thead>
                  <tbody>{}</tbody>
                </table>
              </div>
            </details>",
            v_cls,
            if c.verdict == TestCaseVerdict::Failed { "open" } else { "" },
            escape_html(&c.name),
            group_str,
            v_cls,
            v_label,
            c.runtime_ms as f64 / 1000.0,
            escape_html(&c.summary),
            err_block,
            if steps_html.is_empty() {
                "<tr><td colspan='3' style='color:#64748b'>No steps recorded.</td></tr>".to_string()
            } else {
                steps_html
            }
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<title>CanX Test Report — {suite}</title>
<style>
  body {{ font-family: "Segoe UI", "Microsoft YaHei UI", sans-serif; background: #eef1f5; color: #1a1f26; margin: 0; padding: 20px; font-size: 13px; }}
  .wrap {{ max-width: 1120px; margin: 0 auto; background: #fff; border: 1px solid #c5ccd6; border-radius: 4px; box-shadow: 0 2px 8px rgba(15,23,42,.08); overflow: hidden; }}
  .hdr {{ background: linear-gradient(180deg, #f6f8fa 0%, #e7ebf0 100%); border-bottom: 1px solid #9aa4b2; padding: 16px 20px; display: flex; justify-content: space-between; align-items: center; }}
  .hdr h1 {{ margin: 0 0 4px; font-size: 18px; }}
  .meta {{ color: #4a5565; font-size: 12px; font-family: Consolas, monospace; }}
  .kpis {{ display: grid; grid-template-columns: repeat(5, 1fr); gap: 10px; padding: 14px 20px; background: #f8fafc; border-bottom: 1px solid #dadfe6; }}
  .kpi {{ background: #fff; border: 1px solid #dadfe6; border-radius: 3px; padding: 10px 12px; }}
  .kpi .lbl {{ font-size: 11px; color: #64748b; text-transform: uppercase; }}
  .kpi .val {{ font-size: 20px; font-weight: 700; font-family: Consolas, monospace; margin-top: 2px; }}
  .content {{ padding: 16px 20px; }}
  .badge {{ display: inline-block; padding: 2px 8px; border-radius: 3px; font-size: 11px; font-weight: 700; font-family: Consolas, monospace; }}
  .badge.pass {{ background: #dcfce7; color: #166534; border: 1px solid #86efac; }}
  .badge.fail {{ background: #fee2e2; color: #991b1b; border: 1px solid #fca5a5; }}
  .badge.warn {{ background: #fef3c7; color: #92400e; border: 1px solid #fcd34d; }}
  .badge.neutral {{ background: #f1f5f9; color: #475569; border: 1px solid #cbd5e1; }}
  .mono {{ font-family: Consolas, monospace; }}
  details.case-card {{ border: 1px solid #cbd5e1; border-radius: 3px; margin-bottom: 8px; background: #fff; }}
  details.case-card.fail {{ border-left: 4px solid #dc2626; }}
  details.case-card.pass {{ border-left: 4px solid #16a34a; }}
  details.case-card.warn {{ border-left: 4px solid #d97706; }}
  details.case-card summary {{ cursor: pointer; padding: 8px 12px; display: grid; grid-template-columns: 1fr 240px 110px 90px; gap: 8px; align-items: center; background: #f8fafc; }}
  details.case-card summary:hover {{ background: #eef4fc; }}
  .case-name {{ font-weight: 600; }}
  .case-group {{ color: #64748b; font-size: 11.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
  .runtime {{ text-align: right; color: #334155; }}
  .case-body {{ padding: 10px 14px; border-top: 1px solid #e2e8f0; }}
  .case-summary {{ font-weight: 500; margin-bottom: 8px; color: #334155; }}
  .err-box {{ background: #fef2f2; border: 1px solid #fecaca; padding: 8px; border-radius: 3px; margin-bottom: 8px; overflow-x: auto; }}
  .err-box pre, pre.detail {{ margin: 4px 0 0; font-family: Consolas, monospace; font-size: 11.5px; white-space: pre-wrap; color: #7f1d1d; }}
  pre.detail {{ color: #334155; background: #f8fafc; padding: 4px 6px; border: 1px solid #e2e8f0; border-radius: 2px; }}
  table.step-table {{ width: 100%; border-collapse: collapse; font-size: 12px; }}
  table.step-table th, table.step-table td {{ border: 1px solid #e2e8f0; padding: 5px 8px; text-align: left; vertical-align: top; }}
  table.step-table th {{ background: #f1f5f9; font-weight: 600; }}
</style>
</head>
<body>
  <div class="wrap">
    <div class="hdr">
      <div>
        <h1>CanX Test Report — {suite}</h1>
        <div class="meta">Project: {project} | Script: {script} | Total Time: {elapsed:.3} s</div>
      </div>
      <div>{overall_badge}</div>
    </div>
    <div class="kpis">
      <div class="kpi"><div class="lbl">Selected</div><div class="val">{total}</div></div>
      <div class="kpi"><div class="lbl">Executed</div><div class="val">{executed}</div></div>
      <div class="kpi"><div class="lbl">Passed</div><div class="val" style="color:#167936">{passed}</div></div>
      <div class="kpi"><div class="lbl">Failed</div><div class="val" style="color:#c62828">{failed}</div></div>
      <div class="kpi"><div class="lbl">Runtime</div><div class="val">{elapsed:.3}s</div></div>
    </div>
    <div class="content">
      {rows}
    </div>
  </div>
</body>
</html>"#,
        suite = escape_html(&snap.suite_name),
        project = escape_html(project_name),
        script = escape_html(&snap.script_path),
        elapsed = snap.elapsed_ms as f64 / 1000.0,
        overall_badge = overall_badge,
        total = snap.total_selected,
        executed = snap.executed_count,
        passed = snap.passed_count,
        failed = snap.failed_count,
        rows = rows_html,
    )
}

fn default_custom_module_python(name: &str, cfg: &canx_core::CustomModuleConfig) -> String {
    let mut ports_doc = String::new();
    for p in &cfg.ports {
        ports_doc.push_str(&format!("#   - {} ({:?} / {:?})\n", p.name, p.direction, p.kind));
    }
    if ports_doc.is_empty() {
        ports_doc.push_str("#   (no custom ports yet — add ports in the Ports tab)\n");
    }
    format!(
        r#""""
CanX Custom Module: {name}
Ports:
{ports_doc}
You can use:
  - @on_start / @on_stop / @on_timer(period_ms) / @on_message(...)
  - @on_port("port_name")  -> triggered when an upstream module sends data into an input port
  - @on_ui_action("act")   -> triggered when your custom HTML/Panel UI calls canx.sendAction("act", payload)
  - await ctx.port.emit("out_port", value) -> sends data to all connected downstream modules
  - await ctx.ui.push({{"status": "ok"}})  -> pushes live state JSON to your custom HTML UI
"""
from canx_sdk import Context, CustomNode, on_port, on_start, on_ui_action


class CustomModuleLogic(CustomNode):
    @on_start
    async def setup(self, ctx: Context) -> None:
        ctx.log.info("Custom module '{name}' started")
        await ctx.ui.push({{"status": "ready", "message": "Python logic active"}})

    @on_port("*")
    async def handle_any_port(self, ctx: Context, port: str, value) -> None:
        ctx.log.info(f"[{{port}}] received: {{value}}")
        await ctx.ui.push({{"last_port": port, "last_value": value}})

    @on_ui_action("*")
    async def handle_ui_action(self, ctx: Context, action: str, payload) -> None:
        ctx.log.info(f"UI action '{{action}}': {{payload}}")
        await ctx.ui.push({{"last_action": action, "payload": payload}})
"#
    )
}

fn default_custom_module_html(name: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <title>{name}</title>
  <style>
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      padding: 14px;
      font-family: "Segoe UI", system-ui, sans-serif;
      font-size: 12px;
      color: #161c24;
      background: #f4f6f9;
    }}
    .card {{
      background: #ffffff;
      border: 1px solid #c5cdd8;
      border-radius: 3px;
      padding: 12px;
      margin-bottom: 10px;
    }}
    h3 {{
      margin: 0 0 8px 0;
      font-size: 13px;
      color: #005fb8;
      display: flex;
      justify-content: space-between;
      align-items: center;
    }}
    .row {{
      display: flex;
      gap: 8px;
      align-items: center;
      flex-wrap: wrap;
      margin-bottom: 8px;
    }}
    input, select {{
      border: 1px solid #aeb8c6;
      border-radius: 2px;
      padding: 4px 8px;
      font-size: 12px;
      background: #fff;
    }}
    button {{
      border: 1px solid #005fb8;
      background: #005fb8;
      color: #fff;
      border-radius: 2px;
      padding: 4px 10px;
      font-size: 12px;
      cursor: pointer;
    }}
    button:hover {{ background: #004e98; }}
    .port-grid {{
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(170px, 1fr));
      gap: 8px;
    }}
    .port-box {{
      border: 1px solid #d5dce6;
      background: #f8fafc;
      padding: 8px;
      border-radius: 2px;
    }}
    .port-name {{ font-weight: 600; color: #161c24; }}
    .port-meta {{ font-size: 11px; color: #64748b; margin-top: 2px; }}
    .port-val {{
      margin-top: 6px;
      font-family: Consolas, monospace;
      font-size: 14px;
      color: #005fb8;
      font-weight: 700;
    }}
    pre {{
      margin: 0;
      background: #161c24;
      color: #e2e8f0;
      padding: 8px;
      border-radius: 2px;
      max-height: 160px;
      overflow: auto;
      font-family: Consolas, monospace;
      font-size: 11px;
    }}
  </style>
</head>
<body>
  <div class="card">
    <h3>
      <span>{name} — Custom HTML Interface</span>
      <span id="meta-info" style="font-weight:400; color:#64748b; font-size:11px;"></span>
    </h3>
    <div class="row">
      <label>输出端口:</label>
      <select id="out-port"></select>
      <input id="out-val" value="42" placeholder="输入数值或文本" style="width:120px;" />
      <button id="btn-emit">发射端口值 (Emit)</button>
      <button id="btn-action" style="background:#0f7b3e; border-color:#0f7b3e;">调用 Python 动作</button>
    </div>
    <div id="ports-container" class="port-grid"></div>
  </div>

  <div class="card">
    <h3>实时事件与 Python 状态</h3>
    <pre id="log-view">等待端口数据或 Python 状态推送...</pre>
  </div>

  <script>
    const logs = [];
    function appendLog(line) {{
      logs.push(`[${{new Date().toLocaleTimeString()}}] ${{line}}`);
      if (logs.length > 50) logs.shift();
      document.getElementById("log-view").textContent = logs.join("\n");
    }}

    function renderPorts() {{
      const meta = window.canx.getMeta();
      const ports = meta.ports || [];
      document.getElementById("meta-info").textContent =
        `Ports: ${{ports.length}} · Buses: ${{(meta.connected_buses || []).join(", ") || "None"}}`;

      const sel = document.getElementById("out-port");
      const prev = sel.value;
      const outPorts = ports.filter(p => p.kind !== "can_bus" && p.direction !== "input");
      sel.innerHTML = outPorts.length
        ? outPorts.map(p => `<option value="${{p.name}}">${{p.name}} (${{p.kind}})</option>`).join("")
        : `<option value="">(请先在“接口配置”添加输出端口)</option>`;
      if (prev && outPorts.some(p => p.name === prev)) sel.value = prev;

      const grid = document.getElementById("ports-container");
      grid.innerHTML = ports.length
        ? ports.map(p => {{
            const v = window.canx.getPort(p.name);
            return `<div class="port-box">
              <div class="port-name">${{p.name}}</div>
              <div class="port-meta">${{p.direction.toUpperCase()}} · ${{p.kind}} ${{p.unit ? "· " + p.unit : ""}}</div>
              <div class="port-val">${{v === undefined ? "--" : JSON.stringify(v)}}</div>
            </div>`;
          }}).join("")
        : `<div style="color:#64748b;">暂无自定义接口，请切换到“接口配置”标签页添加端口。</div>`;
    }}

    document.getElementById("btn-emit").addEventListener("click", () => {{
      const p = document.getElementById("out-port").value;
      const raw = document.getElementById("out-val").value;
      if (!p) return appendLog("请先添加一个非 CAN 的输出/双向端口");
      const num = Number(raw);
      const val = raw !== "" && !Number.isNaN(num) ? num : raw;
      window.canx.emitPort(p, val);
      appendLog(`TX [${{p}}] = ${{JSON.stringify(val)}}`);
      renderPorts();
    }});

    document.getElementById("btn-action").addEventListener("click", () => {{
      window.canx.sendAction("ping", {{ from: "custom_html", ts: Date.now() }});
      appendLog("已发送 UI Action: ping");
    }});

    window.canx.onReady(() => {{
      renderPorts();
      appendLog("CanX HTML SDK 已就绪");
    }});
    window.canx.onPort("*", (port, val) => {{
      appendLog(`RX [${{port}}] = ${{JSON.stringify(val)}}`);
      renderPorts();
    }});
    window.canx.onState((st) => {{
      appendLog(`PY STATE: ${{JSON.stringify(st)}}`);
    }});
  </script>
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_end_to_end_demo_vehicle_live_python_and_isolated_replay() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let demo_dir = repo_root.join("examples").join("demo_vehicle");
        let sdk_dir = repo_root.join("python");

        let engine = CanxEngine::new(demo_dir, sdk_dir);

        // 1. Verify demo topology & DBC & Replay ASC & VCU_Cockpit custom module loaded
        assert!(engine.project.read().nodes.len() >= 8);
        assert!(engine.project.read().edges.len() >= 6);
        assert!(engine
            .project
            .read()
            .nodes
            .iter()
            .any(|n| n.id == "cm_vcu_cockpit"));
        assert!(engine
            .project
            .read()
            .edges
            .iter()
            .any(|e| e.id == "e_bus_vcu_cockpit"));
        assert!(engine.bus_dbcs.read().contains_key("bus_pt_live"));
        assert!(engine.bus_dbcs.read().contains_key("bus_pt_replay"));

        let replay_st = engine.get_replay_status("replay_src_1").expect("replay loaded");
        assert!(replay_st.total_frames >= 40, "expected >= 40 ASC frames");
        assert_eq!(replay_st.bus_id, "bus_pt_replay");

        // 2. Start measurement -> launches Python Worker with BMS_Sim, MCU_Sim & cm_vcu_cockpit
        engine.start_measurement().await.expect("start measurement");
        tokio::time::sleep(Duration::from_millis(800)).await;

        let live_trace = engine.query_trace(&TraceQuery {
            bus_ids: vec!["bus_pt_live".to_string()],
            limit: Some(50),
            ..Default::default()
        });
        assert!(
            live_trace.total > 0,
            "Expected live CAN frames from Python BMS_Sim/MCU_Sim nodes, got 0. Logs: {:?}",
            engine.recent_logs(20)
        );
        assert!(
            live_trace
                .entries
                .iter()
                .any(|e| e.message_name.as_deref() == Some("BMS_Status")),
            "Expected DBC-decoded BMS_Status frame"
        );

        // 2b. Verify cm_vcu_cockpit custom module is running in Python Worker, emitting ports & handling UI actions
        let vcu_snap = engine.get_custom_runtime_snapshot("cm_vcu_cockpit");
        assert!(
            vcu_snap["ports"]["vehicle_speed"].is_number(),
            "Expected cm_vcu_cockpit to emit vehicle_speed port, got: {:?}, logs: {:?}",
            vcu_snap,
            engine.recent_logs(25)
        );
        assert!(
            vcu_snap["ports"]["telemetry_json"].is_object(),
            "Expected cm_vcu_cockpit to emit telemetry_json port, got: {:?}",
            vcu_snap
        );
        assert!(
            vcu_snap["ui_state"]["status"].is_string(),
            "Expected cm_vcu_cockpit ui_state populated, got: {:?}",
            vcu_snap
        );

        engine
            .dispatch_custom_ui_action("cm_vcu_cockpit", "Send Sport VCU Cmd", json!({}))
            .await;
        tokio::time::sleep(Duration::from_millis(350)).await;
        let vcu_snap_after_cmd = engine.get_custom_runtime_snapshot("cm_vcu_cockpit");
        assert_eq!(
            vcu_snap_after_cmd["ui_state"]["drive_mode"],
            json!("Sport"),
            "Expected Send Sport VCU Cmd to update VCU_Cockpit drive_mode to Sport: {:?}",
            vcu_snap_after_cmd
        );
        let cmd_trace = engine.query_trace(&TraceQuery {
            bus_ids: vec!["bus_pt_live".to_string()],
            text: Some("VCU_Command".to_string()),
            limit: Some(10),
            ..Default::default()
        });
        assert!(
            cmd_trace.total > 0,
            "Expected VCU_Command transmitted on bus_pt_live after custom UI action"
        );

        // 3. Test Isolated Replay seek -> pushes frames ONLY onto bus_pt_replay
        engine
            .control_replay("replay_src_1", "seek_sec", Some(1.0))
            .expect("seek replay");
        let replay_trace = engine.query_trace(&TraceQuery {
            bus_ids: vec!["bus_pt_replay".to_string()],
            limit: Some(50),
            ..Default::default()
        });
        assert!(replay_trace.total >= 15, "Expected replayed frames on isolated bus");

        // 4. Verify Automation Test Script passes end-to-end!
        let auto_res = engine
            .run_automation_script("auto_smoke")
            .await
            .expect("automation run");
        assert!(
            auto_res.passed,
            "Smoke test failed: {}\nLogs: {:#?}",
            auto_res.summary,
            engine.recent_logs(30)
        );

        // 5. Verify Scope collected both Live and Replay signals simultaneously!
        let scope_keys = engine.scope.list_keys();
        assert!(scope_keys.iter().any(|k| k == "bus_pt_live::BMS_Status.PackSOC"));
        assert!(scope_keys.iter().any(|k| k == "bus_pt_replay::BMS_Status.PackSOC"));

        engine.stop_measurement().await.expect("stop measurement");
    }

    #[tokio::test]
    async fn test_custom_module_scaffold_and_peer_port_routing() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_cm_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);

        let mod_a = TopologyNode {
            id: "cm_src".into(),
            name: "Bench_Ctrl".into(),
            position: canx_core::NodePosition { x: 80.0, y: 80.0 },
            kind: NodeKind::CustomModule(canx_core::CustomModuleConfig {
                enabled: true,
                module_dir: "modules/cm_src".into(),
                description: "Source module".into(),
                ui_mode: canx_core::CustomUiMode::Panel,
                enable_python: false,
                script_path: "modules/cm_src/logic.py".into(),
                html_path: "modules/cm_src/ui/index.html".into(),
                ports: vec![canx_core::ModulePort {
                    id: "p_out".into(),
                    name: "cmd_rpm".into(),
                    direction: canx_core::PortDirection::Output,
                    kind: canx_core::PortKind::Signal,
                    side: canx_core::PortSide::Right,
                    unit: "rpm".into(),
                    read_only: false,
                }],
                panel_widgets: vec![],
            }),
        };

        let mod_b = TopologyNode {
            id: "cm_dst".into(),
            name: "Bench_Meter".into(),
            position: canx_core::NodePosition { x: 400.0, y: 80.0 },
            kind: NodeKind::CustomModule(canx_core::CustomModuleConfig {
                enabled: true,
                module_dir: "modules/cm_dst".into(),
                description: "Sink module".into(),
                ui_mode: canx_core::CustomUiMode::Html,
                enable_python: true,
                script_path: "modules/cm_dst/logic.py".into(),
                html_path: "modules/cm_dst/ui/index.html".into(),
                ports: vec![
                    canx_core::ModulePort {
                        id: "p_in".into(),
                        name: "in_rpm".into(),
                        direction: canx_core::PortDirection::Input,
                        kind: canx_core::PortKind::Signal,
                        side: canx_core::PortSide::Left,
                        unit: "rpm".into(),
                        read_only: false,
                    },
                    canx_core::ModulePort {
                        id: "p_echo".into(),
                        name: "doubled_rpm".into(),
                        direction: canx_core::PortDirection::Output,
                        kind: canx_core::PortKind::Signal,
                        side: canx_core::PortSide::Right,
                        unit: "rpm".into(),
                        read_only: false,
                    },
                ],
                panel_widgets: vec![],
            }),
        };

        engine.update_node(mod_a).expect("create mod_a");
        engine.update_node(mod_b).expect("create mod_b");

        // Verify scaffold files were generated automatically
        assert!(tmp_dir.join("modules/cm_src/module.yaml").exists());
        assert!(tmp_dir.join("modules/cm_src/ui/index.html").exists());
        assert!(tmp_dir.join("modules/cm_dst/logic.py").exists());

        // Overwrite mod_b logic.py to double received port value and push UI state
        std::fs::write(
            tmp_dir.join("modules/cm_dst/logic.py"),
            r#"from canx_sdk import Context, CustomNode, on_port

class MeterLogic(CustomNode):
    @on_port("in_rpm")
    async def on_rpm(self, ctx: Context, val) -> None:
        doubled = float(val) * 2.0
        await ctx.port.emit("doubled_rpm", doubled)
        await ctx.ui.push({"doubled": doubled})
"#,
        )
        .unwrap();

        // Connect CustomModule A -> CustomModule B directly!
        engine
            .add_edge(TopologyEdge {
                id: "e_cm_ab".into(),
                source: "cm_src".into(),
                source_handle: Some("p_out".into()),
                target: "cm_dst".into(),
                target_handle: Some("p_in".into()),
                bus_tap_ratio: None,
            })
            .expect("peer custom connect");

        // 1. Test live UI->UI port routing even before measurement starts
        let mut rx = engine.custom_events.subscribe();
        engine.emit_port_value("cm_src", "cmd_rpm", json!(1500)).await;
        let snap = engine.get_custom_runtime_snapshot("cm_dst");
        assert_eq!(snap["ports"]["in_rpm"], json!(1500));

        // Ensure broadcast emitted both port_tx and port_rx
        let ev1 = rx.try_recv().expect("tx event");
        let ev2 = rx.try_recv().expect("rx event");
        assert_eq!(ev1.kind, "port_tx");
        assert_eq!(ev2.kind, "port_rx");
        assert_eq!(ev2.node_id, "cm_dst");
        assert_eq!(ev2.port.as_deref(), Some("in_rpm"));

        // 2. Test full Python worker @on_port -> ctx.port.emit & ctx.ui.push round-trip!
        engine.start_measurement().await.expect("start");
        tokio::time::sleep(Duration::from_millis(400)).await;
        engine.emit_port_value("cm_src", "cmd_rpm", json!(2100)).await;
        tokio::time::sleep(Duration::from_millis(450)).await;

        let snap2 = engine.get_custom_runtime_snapshot("cm_dst");
        assert_eq!(
            snap2["ports"]["doubled_rpm"],
            json!(4200.0),
            "Expected Python @on_port to emit doubled_rpm=4200.0, logs: {:?}",
            engine.recent_logs(20)
        );
        assert_eq!(snap2["ui_state"]["doubled"], json!(4200.0));

        engine.stop_measurement().await.expect("stop");
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_mcp_create_nodes_testcase_and_struct_sysvars() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_mcp_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        let mut proj_rx = engine.project_events.subscribe();
        let mut sv_rx = engine.sysvar_events.subscribe();

        // 1. MCP defines a grouped Struct SysVar
        engine
            .define_sysvar(json!({
                "name": "OBC::Status",
                "group": "Charging",
                "type": "struct",
                "value": { "voltage": 380.5, "current": 16.0, "active": true },
                "description": "On-Board Charger status struct"
            }))
            .expect("define struct sysvar");
        assert!(sv_rx.try_recv().is_ok(), "UI should receive sysvars-updated broadcast");
        assert!(engine
            .list_all_signal_keys()
            .contains(&"sysvar::OBC::Status.voltage".to_string()));

        // 2. MCP creates a Live CAN Bus
        engine
            .add_topology_node(json!({
                "id": "bus_chg",
                "kind": "can_bus",
                "name": "Charging_CAN",
                "config": { "mode": "live", "bitrate": 500000 }
            }))
            .expect("add bus");
        assert!(proj_rx.try_recv().is_ok(), "UI should receive project-updated broadcast");

        // 3. MCP creates an ECU Network Node with custom Python code and connects it to bus_chg
        engine
            .add_topology_node(json!({
                "id": "ecu_obc",
                "kind": "ecu_node",
                "name": "OBC_Sim",
                "connect_to_bus": "bus_chg",
                "script_code": r#"from canx_sdk import Context, EcuNode, on_sysvar_change

class ObcNode(EcuNode):
    @on_sysvar_change("OBC::Status.current")
    async def on_curr(self, ctx: Context, val) -> None:
        v = ctx.sysvar.get("OBC::Status.voltage", 0.0)
        await ctx.sysvar.set("OBC::Status.power_w", float(v) * float(val))
"#
            }))
            .expect("add ecu_node");
        assert!(tmp_dir.join("nodes/ecu_obc.py").exists());

        // 4. MCP creates an Automation Testcase that modifies a struct field via dot-path and asserts ECU reaction
        engine
            .add_topology_node(json!({
                "id": "tc_obc",
                "kind": "automation_script",
                "name": "Test_OBC_Power",
                "connect_to_bus": "bus_chg",
                "script_code": r#"from canx_sdk import Context

async def run(ctx: Context) -> str:
    await ctx.sysvar.set("OBC::Status.current", 20.0)
    await ctx.sleep_ms(300)
    p = ctx.sysvar.get("OBC::Status.power_w")
    assert p == 380.5 * 20.0, f"Unexpected power_w: {p}"
    return f"PASS: OBC power_w={p}"
"#
            }))
            .expect("add testcase");
        assert!(tmp_dir.join("tests/tc_obc.py").exists());

        // 5. Running automation while Idle MUST be rejected (no auto-start!)
        let mut meas_rx = engine.measurement_events.subscribe();
        let idle_err = engine
            .run_automation_script("tc_obc")
            .await
            .expect_err("automation must fail while simulation is Idle");
        assert!(!idle_err.is_empty());
        assert_eq!(*engine.state.read(), MeasurementState::Idle);
        assert!(engine.active_run_by_node.read().is_empty());
        assert!(engine.pause_automation("tc_obc").await.is_err());
        assert!(engine.resume_automation("tc_obc").await.is_err());

        // 6. Start measurement explicitly, verify measurement_events, then run MCP testcase!
        engine.start_measurement().await.expect("start measurement");
        assert_eq!(meas_rx.try_recv(), Ok(MeasurementState::Running));

        let res = engine.run_automation_script("tc_obc").await.expect("run tc_obc");
        assert!(
            res.passed,
            "MCP testcase failed: {}\nLogs: {:?}",
            res.summary,
            engine.recent_logs(20)
        );
        assert_eq!(
            engine.sysvars.get("OBC::Status.power_w"),
            Some(SysVarValue::Float(7610.0))
        );

        engine.stop_measurement().await.expect("stop");
        assert_eq!(meas_rx.try_recv(), Ok(MeasurementState::Idle));
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_project_create_manual_save_save_as_and_open() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let demo_dir = repo_root.join("examples").join("demo_vehicle");
        let base_tmp = std::env::temp_dir().join(format!("canx_proj_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base_tmp).unwrap();

        let engine = CanxEngine::new(demo_dir, sdk_dir);
        assert!(!engine.is_dirty());

        // 1. Create a new project from single_canfd template
        let created = engine
            .create_project(
                base_tmp.clone(),
                "Bench_A".into(),
                "Bench A test".into(),
                "single_canfd".into(),
            )
            .await
            .expect("create project");
        assert_eq!(created.name, "Bench_A");
        assert_eq!(created.nodes.len(), 4);
        assert!(!engine.is_dirty());
        let proj_a_dir = base_tmp.join("Bench_A");
        assert!(proj_a_dir.join("project.canx.yaml").exists());
        assert!(proj_a_dir.join("databases").exists());

        // 2. Edit topology -> MUST mark dirty WITHOUT overwriting disk until manual save!
        let disk_before = std::fs::read_to_string(proj_a_dir.join("project.canx.yaml")).unwrap();
        engine
            .add_topology_node(json!({
                "id": "ecu_temp",
                "kind": "ecu_node",
                "name": "Temp_ECU",
                "connect_to_bus": "bus_live_1"
            }))
            .expect("add node");
        assert!(engine.is_dirty(), "Editing topology must set dirty flag");
        let disk_after_edit = std::fs::read_to_string(proj_a_dir.join("project.canx.yaml")).unwrap();
        assert_eq!(disk_before, disk_after_edit, "Manual save mode must NOT auto-overwrite project.canx.yaml");

        // 3. Manual save persists to disk and clears dirty flag
        engine.save_project().expect("manual save");
        assert!(!engine.is_dirty());
        let disk_after_save = std::fs::read_to_string(proj_a_dir.join("project.canx.yaml")).unwrap();
        assert!(disk_after_save.contains("ecu_temp"));

        // 4. Import external asset copies into databases/ and returns portable relative path
        let ext_dbc = base_tmp.join("external_test.dbc");
        std::fs::write(&ext_dbc, "VERSION \"\"\n").unwrap();
        let rel = engine
            .import_project_asset(&ext_dbc.to_string_lossy(), "dbc", true)
            .expect("import dbc");
        assert_eq!(rel, "databases/external_test.dbc");
        assert!(proj_a_dir.join("databases/external_test.dbc").exists());

        // 5. Save As copies all assets & scripts cleanly into Bench_B
        let proj_b_dir = base_tmp.join("Bench_B");
        let saved_b = engine
            .save_project_as(proj_b_dir.clone(), Some("Bench_B".into()))
            .await
            .expect("save as");
        assert_eq!(saved_b.name, "Bench_B");
        assert!(proj_b_dir.join("databases/external_test.dbc").exists());
        assert!(proj_b_dir.join("nodes/ecu_temp.py").exists());

        // 6. Open Bench_A via its project.canx.yaml file directly
        let reopened = engine
            .open_project(proj_a_dir.join("project.canx.yaml"))
            .await
            .expect("open via yaml path");
        assert_eq!(reopened.name, "Bench_A");
        assert!(!engine.is_dirty());

        let _ = std::fs::remove_dir_all(&base_tmp);
    }

    #[tokio::test]
    async fn test_multi_testcase_suite_discovery_subset_stop_on_fail_and_report() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let demo_dir = repo_root.join("examples").join("demo_vehicle");
        let sdk_dir = repo_root.join("python");

        // 1. Discover multi-group Demo TestSuite without starting measurement
        let demo_eng = CanxEngine::new(demo_dir, sdk_dir.clone());
        let disc = demo_eng
            .discover_test_suite("auto_smoke")
            .await
            .expect("discover demo suite");
        assert!(disc.error.is_none(), "Discovery error: {:?}", disc.error);
        assert!(!disc.is_legacy_single);
        assert_eq!(disc.total_cases, 6, "Expected 6 cases in Powertrain HIL suite");

        // 1b. Attempting to run automation while Idle MUST be rejected
        let idle_err = demo_eng
            .run_automation_script_with_options(
                "auto_smoke",
                Some(vec!["tc_begin".to_string()]),
                Some(false),
            )
            .await
            .expect_err("must reject automation when Idle");
        assert!(!idle_err.is_empty());
        assert_eq!(*demo_eng.state.read(), MeasurementState::Idle);
        assert!(demo_eng.active_run_by_node.read().is_empty());

        // 2. Start measurement, then run a specific subset of 2 cases via options and verify per-case verdicts
        demo_eng.start_measurement().await.expect("start demo");
        let sub_res = demo_eng
            .run_automation_script_with_options(
                "auto_smoke",
                Some(vec!["tc_begin".to_string(), "tc_002".to_string()]),
                Some(false),
            )
            .await
            .expect("subset run");
        assert!(sub_res.passed, "Subset failed: {}", sub_res.summary);
        assert_eq!(sub_res.total_cases, 2);
        assert_eq!(sub_res.passed_count, 2);
        assert_eq!(sub_res.cases.len(), 2);
        assert_eq!(sub_res.cases[0].case_id, "tc_begin");
        assert_eq!(sub_res.cases[1].case_id, "tc_002");

        // 3. Export standalone HTML & JSON reports
        let rep_tmp = std::env::temp_dir().join(format!("canx_rep_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&rep_tmp).unwrap();
        let html_path = rep_tmp.join("report.html");
        let json_path = rep_tmp.join("report.json");
        demo_eng
            .export_test_report("auto_smoke", "html", &html_path.to_string_lossy())
            .expect("export html");
        demo_eng
            .export_test_report("auto_smoke", "json", &json_path.to_string_lossy())
            .expect("export json");
        let html_body = std::fs::read_to_string(&html_path).unwrap();
        assert!(html_body.contains("Powertrain_ECU_Tester"));
        assert!(html_body.contains("PT_BMS_ECUTEST_002"));
        assert!(std::fs::read_to_string(&json_path).unwrap().contains("tc_begin"));
        demo_eng.stop_measurement().await.expect("stop demo");

        // 4. Verify continue-on-fail vs stop-on-fail + lifecycle hooks in an isolated temp project
        let tmp_proj = rep_tmp.join("suite_proj");
        std::fs::create_dir_all(&tmp_proj).unwrap();
        let eng = CanxEngine::new(tmp_proj.clone(), sdk_dir);
        eng.define_sysvar(json!({
            "name": "Suite::Ran",
            "group": "Suite",
            "type": "int",
            "value": 0
        }))
        .expect("define Suite::Ran");
        eng.add_topology_node(json!({
            "id": "tm_fail",
            "kind": "automation_script",
            "name": "FailMode_Suite",
            "script_code": r#"from canx_sdk import TestContext, TestSuite

suite = TestSuite("FailMode_Suite")

@suite.before_all
async def init_counter(ctx: TestContext) -> None:
    await ctx.sysvar.set("Suite::Ran", 0)

@suite.after_each
async def inc_after(ctx: TestContext) -> None:
    cur = int(ctx.sysvar.get("Suite::Ran", 0))
    await ctx.sysvar.set("Suite::Ran", cur + 1)

with suite.group("Sequence"):
    @suite.testcase("Case 1 Pass", id="c1")
    async def c1(ctx: TestContext) -> None:
        ctx.expect_eq(1 + 1, 2, "Math works")

    @suite.testcase("Case 2 Fail", id="c2")
    async def c2(ctx: TestContext) -> None:
        ctx.expect_eq(1, 2, "Intentional failure")

    @suite.testcase("Case 3 Pass", id="c3")
    async def c3(ctx: TestContext) -> None:
        ctx.pass_step("Reached case 3")
"#
        }))
        .expect("add suite node");

        // 4a. Must reject running when Idle, then start measurement
        assert!(eng
            .run_automation_script_with_options("tm_fail", None, Some(false))
            .await
            .is_err());
        assert_eq!(*eng.state.read(), MeasurementState::Idle);

        eng.start_measurement().await.expect("start eng");

        // 4b. Default continue-on-fail runs all 3 cases (2 passed, 1 failed)
        let cont_res = eng
            .run_automation_script_with_options("tm_fail", None, Some(false))
            .await
            .expect("continue run");
        assert!(!cont_res.passed);
        assert_eq!(cont_res.passed_count, 2);
        assert_eq!(cont_res.failed_count, 1);
        assert_eq!(cont_res.cases.len(), 3);
        assert_eq!(eng.sysvars.get("Suite::Ran"), Some(SysVarValue::Int(3)));

        // 4c. stop_on_fail = true halts right after Case 2 (Case 3 not executed)
        let sof_res = eng
            .run_automation_script_with_options("tm_fail", None, Some(true))
            .await
            .expect("stop_on_fail run");
        assert!(!sof_res.passed);
        assert_eq!(sof_res.passed_count, 1);
        assert_eq!(sof_res.failed_count, 1);
        assert_eq!(eng.sysvars.get("Suite::Ran"), Some(SysVarValue::Int(2)));

        eng.stop_measurement().await.expect("stop eng");
        let _ = std::fs::remove_dir_all(&rep_tmp);
    }

    #[tokio::test]
    async fn test_error_frame_ingestion_virtual_error_and_bus_off() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_err_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(tmp_dir.join("databases")).unwrap();

        // Define a DBC that explicitly has message ID 0x000 so we prove error frames skip DBC decoding
        std::fs::write(
            tmp_dir.join("databases/zero_id.dbc"),
            r#"VERSION ""
NS_ :
BS_:
BU_: ECU
BO_ 0 NMT_Zero: 2 ECU
 SG_ Cmd : 0|8@1+ (1,0) [0|255] "" Vector__XXX
"#,
        )
        .unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .add_topology_node(json!({
                "id": "bus_live",
                "kind": "can_bus",
                "name": "Live_CAN",
                "config": { "mode": "live", "bitrate": 500000, "dbc_files": ["databases/zero_id.dbc"] }
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "ch_1",
                "kind": "can_channel",
                "name": "CH1",
                "connect_to_bus": "bus_live",
                "config": {
                    "logical_channel": 2,
                    "enabled": true,
                    "silent": false,
                    "self_ack": false,
                    "mapping": {
                        "driver_kind": "virtual_vn1630",
                        "device_serial": "VN1630-VIRT-0001",
                        "hardware_channel": 1,
                        "is_virtual": true
                    }
                }
            }))
            .unwrap();

        let mut trace_rx = engine.trace_events.subscribe();

        // 1. Inject virtual error while Idle -> records error frame with resolved logical channel, skips DBC decode, emits trace_events
        engine
            .inject_virtual_error(1, "bus_live")
            .expect("inject virtual error");
        assert!(trace_rx.try_recv().is_ok(), "trace_events should fire on inject_virtual_error");

        let page = engine.query_trace(&TraceQuery {
            bus_ids: vec!["bus_live".into()],
            ..Default::default()
        });
        assert_eq!(page.total, 1);
        let entry = &page.entries[0];
        assert!(entry.frame.is_error);
        assert_eq!(entry.frame.id, 0);
        assert_eq!(entry.frame.channel, 2, "should resolve logical_channel=2 for hw_channel=1");
        assert!(entry.message_name.is_none(), "error frame must NOT decode via DBC 0x000");
        assert!(entry.signals.is_empty());
        assert!(engine.scope.list_keys().is_empty());
        assert!(engine.latest_signals.read().is_empty());

        // 2. Normal 0x000 data frame coexists cleanly without colliding in fixed / statistics
        let mut normal = CanFrame::new_data("bus_live", 0x000, vec![0x55, 0x00], false, false, "test");
        normal.timestamp_us = 10_000;
        engine.route_live_frame(normal, None).await.expect("send normal 0x000");

        let fixed = engine.query_trace_fixed(&["bus_live".into()]);
        assert_eq!(fixed.len(), 2);
        let stats = engine.query_trace_statistics(&["bus_live".into()]);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats.iter().filter(|s| s.is_error).count(), 1);
        assert_eq!(stats.iter().filter(|s| !s.is_error).count(), 1);

        // 3. Bus-Off in route_live_frame injects error frame and emits trace_events before returning Err
        engine
            .update_topology_node(json!({
                "node_id": "ch_1",
                "config": { "fault_bus_off": true }
            }))
            .unwrap();
        let mut tx_fail = CanFrame::new_data("bus_live", 0x123, vec![1, 2], false, false, "test");
        tx_fail.timestamp_us = 20_000;
        let err = engine
            .route_live_frame(tx_fail, None)
            .await
            .expect_err("Bus-Off must fail TX");
        assert!(err.contains("Bus-Off"));
        assert!(trace_rx.try_recv().is_ok(), "trace_events should fire on Bus-Off error frame");

        let err_page = engine.query_trace(&TraceQuery {
            bus_ids: vec!["bus_live".into()],
            text: Some("error".into()),
            ..Default::default()
        });
        assert_eq!(err_page.total, 2);
        let bus_off_entry = &err_page.entries[1];
        assert!(bus_off_entry.frame.is_error);
        assert_eq!(bus_off_entry.frame.direction, FrameDirection::Tx);
        assert_eq!(bus_off_entry.frame.channel, 2);
        assert_eq!(bus_off_entry.frame.source, "VN1630-VIRT-0001:ch1:bus_off");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_channel_self_ack_and_silent_mode_wiring() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_selfack_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(tmp_dir.join("databases")).unwrap();

        std::fs::write(
            tmp_dir.join("databases/pt.dbc"),
            r#"VERSION ""
NS_ :
BS_:
BU_: BMS
BO_ 256 BMS_Status: 8 BMS
 SG_ PackSOC : 0|16@1+ (0.1,0) [0|100] "%" Vector__XXX
"#,
        )
        .unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .add_topology_node(json!({
                "id": "bus_live",
                "kind": "can_bus",
                "name": "Live_CAN",
                "config": { "mode": "live", "bitrate": 500000, "dbc_files": ["databases/pt.dbc"] }
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "ch_1",
                "kind": "can_channel",
                "name": "CH1",
                "connect_to_bus": "bus_live",
                "config": {
                    "logical_channel": 1,
                    "enabled": true,
                    "silent": false,
                    "self_ack": false,
                    "mapping": {
                        "driver_kind": "virtual_vn1630",
                        "device_serial": "VN1630-VIRT-0001",
                        "hardware_channel": 1,
                        "is_virtual": true
                    }
                }
            }))
            .unwrap();

        // 1. self_ack = false -> 1 TX frame, 0 RX echo, 1 Scope sample
        let mut f1 = CanFrame::new_data("bus_live", 0x100, vec![0xE8, 0x03, 0, 0, 0, 0, 0, 0], false, false, "test");
        f1.timestamp_us = 10_000;
        engine.route_live_frame(f1, None).await.expect("tx 1");

        let st1 = engine.virtual_channel_stats().into_iter().find(|s| s.channel_index == 1).unwrap();
        assert!(!st1.self_ack);
        assert!(!st1.silent);
        assert_eq!(st1.tx_count, 1);
        assert_eq!(st1.rx_count, 0);
        assert_eq!(engine.query_trace(&TraceQuery::default()).total, 1);
        let scope1 = engine.query_scope(&["bus_live::BMS_Status.PackSOC".into()], None, None, 100);
        assert_eq!(scope1[0].points.len(), 1);

        // 2. Enable self_ack = true via update_topology_node -> records self_ack RX echo in Trace ONLY (no double Scope push!)
        engine
            .update_topology_node(json!({
                "node_id": "ch_1",
                "config": { "self_ack": true }
            }))
            .unwrap();

        let mut f2 = CanFrame::new_data("bus_live", 0x100, vec![0xD0, 0x07, 0, 0, 0, 0, 0, 0], false, false, "test");
        f2.timestamp_us = 20_000;
        engine.route_live_frame(f2, None).await.expect("tx 2");

        let st2 = engine.virtual_channel_stats().into_iter().find(|s| s.channel_index == 1).unwrap();
        assert!(st2.self_ack);
        assert_eq!(st2.tx_count, 2);
        assert_eq!(st2.rx_count, 1);

        let page2 = engine.query_trace(&TraceQuery::default());
        assert_eq!(page2.total, 3, "Expected original TX + self_ack RX + second TX");
        assert!(page2.entries.iter().any(|e| {
            e.frame.direction == FrameDirection::Rx
                && e.frame.source == "VN1630-VIRT-0001:ch1->self_ack"
                && e.message_name.as_deref() == Some("BMS_Status")
        }));
        let scope2 = engine.query_scope(&["bus_live::BMS_Status.PackSOC".into()], None, None, 100);
        assert_eq!(
            scope2[0].points.len(),
            2,
            "Self-ACK RX echo must NOT double-sample ScopeBuffer"
        );

        // 3. Silent mode suppresses virtual TX and self_ack without returning error
        engine
            .update_topology_node(json!({
                "node_id": "ch_1",
                "config": { "silent": true }
            }))
            .unwrap();
        let mut f3 = CanFrame::new_data("bus_live", 0x100, vec![0x64, 0, 0, 0, 0, 0, 0, 0], false, false, "test");
        f3.timestamp_us = 30_000;
        engine.route_live_frame(f3, None).await.expect("silent skips virtual tx cleanly");
        let st3 = engine.virtual_channel_stats().into_iter().find(|s| s.channel_index == 1).unwrap();
        assert!(st3.silent);
        assert_eq!(st3.tx_count, 2);
        assert_eq!(st3.rx_count, 1);

        // 4. Disabled channel resets virtual mode when applied
        engine
            .update_topology_node(json!({
                "node_id": "ch_1",
                "config": { "enabled": false }
            }))
            .unwrap();
        let st4 = engine.virtual_channel_stats().into_iter().find(|s| s.channel_index == 1).unwrap();
        assert!(!st4.silent);
        assert!(!st4.self_ack);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_automation_simulation_guard_all_entrypoints() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_guard_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .add_topology_node(json!({
                "id": "tm_guard",
                "kind": "automation_script",
                "name": "Guard_Suite"
            }))
            .unwrap();

        // Discovery, snapshot, reset & MCP list remain usable while Idle
        let disc = engine.discover_test_suite("tm_guard").await.expect("discover while Idle");
        assert!(disc.error.is_none());
        let reset_snap = engine.reset_test_run("tm_guard").expect("reset while Idle");
        assert_eq!(reset_snap.status, TestRunStatus::Idle);
        assert!(engine.get_test_run_snapshot("tm_guard").is_some());

        let rep_path = tmp_dir.join("idle_report.json");
        engine
            .export_test_report("tm_guard", "json", &rep_path.to_string_lossy())
            .expect("export while Idle");
        assert!(rep_path.exists());

        // Execution entrypoints must all reject while Idle
        assert!(engine.start_automation_suite("tm_guard", None, None).await.is_err());
        assert!(engine.run_automation_script_with_options("tm_guard", None, None).await.is_err());
        assert!(engine.pause_automation("tm_guard").await.is_err());
        assert!(engine.resume_automation("tm_guard").await.is_err());

        let mcp = EngineMcpAdapter(engine.clone());
        assert!(mcp.list_automation_cases("tm_guard").await.is_ok());
        assert!(mcp.run_automation("tm_guard", None, None).await.is_err());
        assert_eq!(*engine.state.read(), MeasurementState::Idle);
        assert!(engine.active_run_by_node.read().is_empty());

        // Starting via MCP emits measurement_events and unlocks execution
        let mut meas_rx = engine.measurement_events.subscribe();
        mcp.control_measurement("start").await.expect("mcp start");
        assert_eq!(meas_rx.try_recv(), Ok(MeasurementState::Running));

        let mcp_res = mcp
            .run_automation("tm_guard", None, None)
            .await
            .expect("mcp automation_run while Running");
        assert_eq!(mcp_res["passed"], json!(true));

        mcp.control_measurement("stop").await.expect("mcp stop");
        assert_eq!(meas_rx.try_recv(), Ok(MeasurementState::Idle));
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_idle_bus_load_reset_and_python_listener_tracking() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_m2_opt_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .add_topology_node(json!({
                "id": "bus_1",
                "kind": "can_bus",
                "name": "Bus1",
                "config": { "mode": "live", "bitrate": 500000 }
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "ch_1",
                "kind": "can_channel",
                "name": "CH1",
                "connect_to_bus": "bus_1"
            }))
            .unwrap();

        // Initially no Python listeners exist
        assert!(!engine.has_py_listener_for_bus("bus_1"));
        assert!(!engine.has_py_listener_for_bus("bus_2"));

        // Bus-specific ECU listener
        engine
            .py_ecu_nodes_buses
            .write()
            .insert("ecu_1".to_string(), vec!["bus_1".to_string()]);
        engine.recompute_py_listeners();
        assert!(engine.has_py_listener_for_bus("bus_1"));
        assert!(!engine.has_py_listener_for_bus("bus_2"));

        // R1.2: Empty buses list MUST NOT activate wildcard listener!
        engine
            .py_active_auto_buses
            .write()
            .insert("run_empty".to_string(), vec![]);
        engine.recompute_py_listeners();
        assert!(!engine.has_wildcard_py_listener.load(Ordering::Relaxed));
        assert!(engine.has_py_listener_for_bus("bus_1"));
        assert!(!engine.has_py_listener_for_bus("bus_2"));

        // Removing empty run preserves bus-specific filtering
        engine.py_active_auto_buses.write().remove("run_empty");
        engine.recompute_py_listeners();
        assert!(engine.has_py_listener_for_bus("bus_1"));
        assert!(!engine.has_py_listener_for_bus("bus_2"));

        // Start measurement, send frames to raise virtual bus load, then stop -> bus_load_pct resets to 0.0%
        engine.start_measurement().await.expect("start");
        let f = CanFrame::new_data("bus_1", 0x100, vec![1, 2, 3, 4, 5, 6, 7, 8], false, false, "test");
        engine.route_live_frame(f, None).await.expect("tx");
        engine.stop_measurement().await.expect("stop");

        let stats = engine.virtual_channel_stats();
        for s in stats {
            assert_eq!(s.bus_load_pct, 0.0, "channel {} bus_load_pct must reset to 0.0 on stop", s.channel_index);
        }
        assert!(!engine.has_py_listener_for_bus("bus_1"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_m3_async_remove_node_cleanup_move_nodes_and_ui_state_persistence() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_m3_life_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .add_topology_node(json!({
                "id": "bus_1",
                "kind": "can_bus",
                "name": "Bus1",
                "x": 100.0,
                "y": 100.0
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "xcp_1",
                "kind": "xcp_master",
                "name": "XCP1",
                "x": 200.0,
                "y": 200.0,
                "connect_to_bus": "bus_1"
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "ecu_1",
                "kind": "ecu_node",
                "name": "ECU1",
                "x": 300.0,
                "y": 200.0,
                "connect_to_bus": "bus_1"
            }))
            .unwrap();

        // Save baseline project so dirty is false, then populate per-node UI states
        engine.save_project().unwrap();
        assert!(!engine.is_dirty());
        let mut proj_rx = engine.project_events.subscribe();

        let _ = engine.ensure_xcp_session("xcp_1").unwrap();
        engine.set_module_ui_state("panel::xcp_1", json!({ "tab": "measure" }));
        engine.set_module_ui_state("panel::xcp_1::config", json!({ "activeTab": "a2l" }));
        engine.set_module_ui_state("panel::xcp_1::experiment", json!({ "scopePrefs": { "w1": { "autoY": false } } }));
        engine.set_module_ui_state("window::win_xcp_cfg_xcp_1", json!({ "x": 50, "y": 60, "width": 900, "height": 600 }));
        engine.set_module_ui_state("panel::ecu_1", json!({ "tab": "code" }));
        engine.set_module_ui_state("panel::ecu_1::config", json!({ "preserve": true }));
        assert!(!engine.is_dirty(), "set_module_ui_state must NOT mark project dirty");
        assert!(proj_rx.try_recv().is_err(), "set_module_ui_state must NOT emit project-updated");

        // Save and reload project -> UI states persist in YAML
        engine.save_project().unwrap();
        let reloaded = engine.open_project(tmp_dir.clone()).await.unwrap();
        assert_eq!(reloaded.module_ui_states.get("panel::ecu_1"), Some(&json!({ "tab": "code" })));
        assert_eq!(engine.get_module_ui_state("panel::xcp_1"), json!({ "tab": "measure" }));
        assert_eq!(engine.get_module_ui_state("panel::xcp_1::config"), json!({ "activeTab": "a2l" }));
        assert_eq!(
            engine.get_module_ui_state("panel::xcp_1::experiment"),
            json!({ "scopePrefs": { "w1": { "autoY": false } } })
        );

        // Multi-node move_nodes updates positions in one call
        let moved = engine
            .move_nodes(&[
                NodeMoveInput { id: "bus_1".into(), x: 150.0, y: 120.0 },
                NodeMoveInput { id: "ecu_1".into(), x: 350.0, y: 240.0 },
            ])
            .unwrap();
        let b_pos = &moved.nodes.iter().find(|n| n.id == "bus_1").unwrap().position;
        let e_pos = &moved.nodes.iter().find(|n| n.id == "ecu_1").unwrap().position;
        assert_eq!((b_pos.x, b_pos.y), (150.0, 120.0));
        assert_eq!((e_pos.x, e_pos.y), (350.0, 240.0));

        // Async remove_node cleanly removes node, edges, XCP session & all split UI states without panic
        let after_del = engine.remove_node("xcp_1").await.unwrap();
        assert!(!after_del.nodes.iter().any(|n| n.id == "xcp_1"));
        assert!(!after_del.edges.iter().any(|e| e.source == "xcp_1" || e.target == "xcp_1"));
        assert_eq!(engine.get_module_ui_state("panel::xcp_1"), Value::Null);
        assert_eq!(engine.get_module_ui_state("panel::xcp_1::config"), Value::Null);
        assert_eq!(engine.get_module_ui_state("panel::xcp_1::experiment"), Value::Null);
        assert_eq!(engine.get_module_ui_state("window::win_xcp_cfg_xcp_1"), Value::Null);
        assert!(engine.xcp_manager.read().as_ref().unwrap().get("xcp_1").is_none());
        // Other node's UI states stay intact
        assert_eq!(engine.get_module_ui_state("panel::ecu_1"), json!({ "tab": "code" }));
        assert_eq!(engine.get_module_ui_state("panel::ecu_1::config"), json!({ "preserve": true }));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_m3_disconnected_and_disabled_ecu_rx_tx_guard_and_can20_fd_block() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_m3_guards_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .add_topology_node(json!({
                "id": "bus_cc",
                "kind": "can_bus",
                "name": "Classic_CAN",
                "config": { "mode": "live", "is_fd": false, "bitrate": 500000 }
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "ecu_disc",
                "kind": "ecu_node",
                "name": "Disconnected_ECU",
                "script_code": r#"from canx_sdk import Context, EcuNode, ReceivedFrame, on_message, on_timer

class DiscEcu(EcuNode):
    @on_timer(50)
    async def tick(self, ctx: Context) -> None:
        await ctx.bus("bus_cc").send_frame(0x321, [1, 2, 3, 4])

    @on_message()
    async def on_rx(self, ctx: Context, frame: ReceivedFrame) -> None:
        await ctx.sysvar.set("Guard::DiscRxCount", int(ctx.sysvar.get("Guard::DiscRxCount", 0)) + 1)
"#
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "ecu_conn",
                "kind": "ecu_node",
                "name": "Connected_ECU",
                "connect_to_bus": "bus_cc",
                "script_code": r#"from canx_sdk import Context, EcuNode, ReceivedFrame, on_message

class ConnEcu(EcuNode):
    @on_message()
    async def on_rx(self, ctx: Context, frame: ReceivedFrame) -> None:
        await ctx.sysvar.set("Guard::ConnRxCount", int(ctx.sysvar.get("Guard::ConnRxCount", 0)) + 1)
"#
            }))
            .unwrap();
        engine
            .define_sysvar(json!({ "name": "Guard::DiscRxCount", "type": "int", "value": 0 }))
            .unwrap();
        engine
            .define_sysvar(json!({ "name": "Guard::ConnRxCount", "type": "int", "value": 0 }))
            .unwrap();

        // 1. Start measurement: disconnected ecu_disc MUST NOT send or receive on bus_cc
        engine.start_measurement().await.expect("start");
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(!engine.has_wildcard_py_listener.load(Ordering::Relaxed));

        // Send a classic frame onto bus_cc -> only Connected_ECU receives it, Disconnected_ECU does NOT!
        let mut cc_f = CanFrame::new_data("bus_cc", 0x101, vec![0x11, 0x22], false, false, "test");
        cc_f.timestamp_us = engine.now_us();
        engine.route_live_frame(cc_f, None).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(engine.sysvars.get("Guard::DiscRxCount"), Some(SysVarValue::Int(0)));
        assert_eq!(engine.sysvars.get("Guard::ConnRxCount"), Some(SysVarValue::Int(1)));

        // Direct route_live_frame with disconnected origin_node_id MUST be rejected!
        let rogue = CanFrame::new_data("bus_cc", 0x321, vec![1, 2], false, false, "ecu_disc");
        assert!(engine.route_live_frame(rogue, Some("ecu_disc")).await.is_err());

        // Trace should contain ONLY the 1 valid 0x101 frame (never 0x321 from disconnected ECU!)
        let page = engine.query_trace(&TraceQuery {
            bus_ids: vec!["bus_cc".into()],
            ..Default::default()
        });
        assert_eq!(page.total, 1);
        assert_eq!(page.entries[0].frame.id, 0x101);

        // 2. Disable Connected_ECU live via set_nodes_enabled -> no longer receives subsequent frames!
        engine.set_nodes_enabled(&["ecu_conn".into()], false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut cc_f2 = CanFrame::new_data("bus_cc", 0x102, vec![0x33, 0x44], false, false, "test");
        cc_f2.timestamp_us = engine.now_us();
        engine.route_live_frame(cc_f2, None).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(engine.sysvars.get("Guard::ConnRxCount"), Some(SysVarValue::Int(1)));

        // 3. R2 CAN 2.0 vs CAN FD Guard: sending FD frame on CAN 2.0 bus is blocked & logged as error!
        let fd_f = CanFrame::new_fd_data("bus_cc", 0x6B2, vec![0xFD, 0x00], false, true, "test");
        let fd_err = engine.route_live_frame(fd_f, None).await.unwrap_err();
        assert!(fd_err.contains("CAN 2.0"));
        assert!(engine
            .recent_logs(20)
            .iter()
            .any(|l| l.level == "error" && l.message.contains("0x6B2") && l.message.contains("CAN 2.0")));
        // Blocked FD frame must NOT enter Trace
        assert_eq!(
            engine
                .query_trace(&TraceQuery {
                    bus_ids: vec!["bus_cc".into()],
                    ..Default::default()
                })
                .total,
            2
        );

        // Also MCP send_frame blocks FD frame on CAN 2.0 bus!
        let mcp = EngineMcpAdapter(engine.clone());
        assert!(mcp
            .send_frame("bus_cc", 0x6B2, vec![0xFD], true, true)
            .is_err());

        engine.stop_measurement().await.expect("stop");
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_m3_disabled_automation_script_rejected_and_stopped() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
        let sdk_dir = repo_root.join("python");
        let tmp_dir = std::env::temp_dir().join(format!("canx_m3_auto_dis_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let engine = CanxEngine::new(tmp_dir.clone(), sdk_dir);
        engine
            .define_sysvar(json!({ "name": "AutoGuard::Ticks", "type": "int", "value": 0 }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "bus_auto",
                "kind": "can_bus",
                "name": "AutoBus",
                "config": { "mode": "live", "bitrate": 500000 }
            }))
            .unwrap();
        engine
            .add_topology_node(json!({
                "id": "tm_dis",
                "kind": "automation_script",
                "name": "Disabled_Test",
                "connect_to_bus": "bus_auto",
                "script_code": r#"from canx_sdk import TestContext, TestSuite

suite = TestSuite("Disabled_Test")

@suite.testcase("Long Loop", id="tc_loop")
async def tc_loop(ctx: TestContext) -> None:
    for i in range(40):
        await ctx.sysvar.set("AutoGuard::Ticks", i + 1)
        await ctx.sleep_ms(50)
"#
            }))
            .unwrap();

        engine.start_measurement().await.expect("start");

        // 1. Disabled AutomationScript MUST be rejected on launch
        engine.set_nodes_enabled(&["tm_dis".into()], false).await.unwrap();
        let err = engine
            .start_automation_suite("tm_dis", None, None)
            .await
            .expect_err("disabled automation script must be rejected");
        assert!(err.contains("已停用"));

        // 2. Enable, start running, wait until loop begins, then disable mid-run -> active suite stops immediately
        engine.set_nodes_enabled(&["tm_dis".into()], true).await.unwrap();
        let _run_id = engine
            .start_automation_suite("tm_dis", None, None)
            .await
            .expect("enabled automation script starts");
        for _ in 0..40 {
            if matches!(engine.sysvars.get("AutoGuard::Ticks"), Some(SysVarValue::Int(n)) if n >= 1) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(engine.active_run_by_node.read().contains_key("tm_dis"));

        engine.set_nodes_enabled(&["tm_dis".into()], false).await.unwrap();
        assert!(!engine.active_run_by_node.read().contains_key("tm_dis"));
        tokio::time::sleep(Duration::from_millis(60)).await;
        let ticks_at_stop = engine.sysvars.get("AutoGuard::Ticks");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            engine.sysvars.get("AutoGuard::Ticks"),
            ticks_at_stop,
            "Stopped test suite must not continue mutating SysVars after disable"
        );

        // 3. Re-enable, start running, wait until loop advances, then delete node mid-run -> active suite stops immediately
        engine.set_nodes_enabled(&["tm_dis".into()], true).await.unwrap();
        let _run_id2 = engine
            .start_automation_suite("tm_dis", None, None)
            .await
            .expect("re-enabled automation script starts");
        tokio::time::sleep(Duration::from_millis(180)).await;
        engine.remove_node("tm_dis").await.unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let ticks_at_del = engine.sysvars.get("AutoGuard::Ticks");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            engine.sysvars.get("AutoGuard::Ticks"),
            ticks_at_del,
            "Deleted test suite must not continue mutating SysVars after removal"
        );

        engine.stop_measurement().await.expect("stop");
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
