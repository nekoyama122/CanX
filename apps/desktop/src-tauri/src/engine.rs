use canx_codec::{DbcDatabase, LogRecording};
use canx_core::{
    BusMode, CanFrame, CanxProject, FrameDirection, MeasurementState, NodeKind, NodeLogEvent,
    ReplayPlaybackState, ReplayStatusEvent, SysVarDef, SysVarStore, SysVarValue, TopologyEdge,
    TopologyNode,
};
use canx_hal::{
    enumerate_all_devices, CanDriver, ChannelBitTiming, ChannelRuntimeStats, DetectedDevice,
    VectorXlChannelSession, VirtualVn1630Driver,
};
use canx_mcp::{BoxFuture, McpBackend};
use canx_pybridge::{
    generate_python_stubs, resolve_python_executable, CoreToPyMessage, PyNodeDescriptor,
    PyToCoreMessage, PythonBridge,
};
use canx_storage::{FixedTraceRow, ScopeBuffer, ScopeSeriesWindow, TraceBuffer, TracePage, TraceQuery};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex as AsyncMutex};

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
}

pub struct CanxEngine {
    pub project_root: RwLock<PathBuf>,
    pub sdk_root: PathBuf,
    pub project: RwLock<CanxProject>,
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
    pub port_values: RwLock<HashMap<(String, String), Value>>,
    pub module_ui_states: RwLock<HashMap<String, Value>>,
    pub latest_signals: RwLock<HashMap<String, f64>>,
    real_xl_sessions: RwLock<HashMap<String, Vec<Arc<VectorXlChannelSession>>>>,
    real_rx_stop: Arc<AtomicBool>,
    replays: RwLock<HashMap<String, ReplaySession>>,
    py_bridge: AsyncMutex<Option<PythonBridge>>,
    auto_waiters: RwLock<HashMap<String, oneshot::Sender<AutomationResult>>>,
}

impl CanxEngine {
    pub fn new(project_root: PathBuf, sdk_root: PathBuf) -> Arc<Self> {
        let project = load_project_or_default(&project_root);
        let sysvars = Arc::new(SysVarStore::new());
        load_sysvars_file(&project_root, &sysvars);
        let (custom_events, _) = broadcast::channel(512);

        let engine = Arc::new(Self {
            project_root: RwLock::new(project_root),
            sdk_root,
            project: RwLock::new(project),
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
            port_values: RwLock::new(HashMap::new()),
            module_ui_states: RwLock::new(HashMap::new()),
            latest_signals: RwLock::new(HashMap::new()),
            real_xl_sessions: RwLock::new(HashMap::new()),
            real_rx_stop: Arc::new(AtomicBool::new(true)),
            replays: RwLock::new(HashMap::new()),
            py_bridge: AsyncMutex::new(None),
            auto_waiters: RwLock::new(HashMap::new()),
        });

        engine.reload_all_dbcs();
        engine.reload_all_replays();
        engine.sync_stubs();
        engine.spawn_background_loops();
        engine
    }

    fn spawn_background_loops(self: &Arc<Self>) {
        // 1. Periodic virtual bus-load ticker (1 Hz)
        let drv = self.virtual_vn1630.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            loop {
                ticker.tick().await;
                drv.tick_bus_load();
            }
        });

        // 2. SysVar change -> Scope recording + Python Worker forwarding
        let eng_sv = self.clone();
        tokio::spawn(async move {
            let mut rx = eng_sv.sysvars.subscribe();
            while let Ok(ev) = rx.recv().await {
                if let Some(num) = ev.value.as_f64() {
                    let key = format!("sysvar::{}", ev.name);
                    eng_sv.scope.push(&key, ev.timestamp_us, num);
                }
                if let Some(ref bridge) = *eng_sv.py_bridge.lock().await {
                    bridge.send(CoreToPyMessage::SysVarChanged {
                        name: ev.name,
                        value: ev.value,
                    });
                }
            }
        });

        // 3. Isolated Log Replay ticker (20 ms granularity, supports 0.1x..10x speed & seeking!)
        let eng_rep = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(20));
            loop {
                ticker.tick().await;
                let mut frames_to_emit: Vec<CanFrame> = Vec::new();
                let mut buses_wrapped: Vec<String> = Vec::new();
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
            }
        });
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

    pub fn load_project(&self, dir: PathBuf) -> Result<CanxProject, String> {
        let yaml_path = dir.join("project.canx.yaml");
        let text = std::fs::read_to_string(&yaml_path)
            .map_err(|e| format!("Failed to read {}: {}", yaml_path.display(), e))?;
        let proj: CanxProject = serde_yaml::from_str(&text)
            .map_err(|e| format!("Invalid project.canx.yaml: {}", e))?;

        *self.project_root.write() = dir.clone();
        *self.project.write() = proj.clone();
        load_sysvars_file(&dir, &self.sysvars);
        self.reload_all_dbcs();
        self.reload_all_replays();
        self.sync_stubs();
        let mcp_url = self.mcp_url.read().clone();
        if !mcp_url.is_empty() {
            self.write_mcp_config(&mcp_url);
        }
        Ok(proj)
    }

    pub fn save_project(&self) -> Result<(), String> {
        let root = self.project_root.read().clone();
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let proj = self.project.read().clone();
        let yaml = serde_yaml::to_string(&proj).map_err(|e| e.to_string())?;
        std::fs::write(root.join("project.canx.yaml"), yaml).map_err(|e| e.to_string())?;

        let svs = self.sysvars.list();
        let sv_yaml = serde_yaml::to_string(&svs).map_err(|e| e.to_string())?;
        std::fs::write(root.join("sysvars.yaml"), sv_yaml).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_project(&self, proj: CanxProject) -> Result<(), String> {
        *self.project.write() = proj;
        self.reload_all_dbcs();
        self.reload_all_replays();
        self.sync_stubs();
        let _ = self.save_project();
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
        let _ = self.save_project();
        Ok(cloned)
    }

    pub fn update_node(&self, node: TopologyNode) -> Result<CanxProject, String> {
        let custom_scaffold_target = match &node.kind {
            NodeKind::CustomModule(cfg) => Some((node.id.clone(), node.name.clone(), cfg.clone())),
            _ => None,
        };
        let mut proj = self.project.write();
        if let Some(existing) = proj.nodes.iter_mut().find(|n| n.id == node.id) {
            *existing = node;
        } else {
            proj.nodes.push(node);
        }
        let cloned = proj.clone();
        drop(proj);
        if let Some((nid, name, cfg)) = custom_scaffold_target {
            let _ = self.ensure_custom_module_scaffold(&nid, &name, &cfg);
        }
        self.apply_virtual_channel_settings();
        self.reload_all_dbcs();
        self.reload_all_replays();
        self.sync_stubs();
        let _ = self.save_project();
        Ok(cloned)
    }

    pub fn remove_node(&self, node_id: &str) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        proj.nodes.retain(|n| n.id != node_id);
        proj.edges.retain(|e| e.source != node_id && e.target != node_id);
        let cloned = proj.clone();
        drop(proj);
        self.replays.write().remove(node_id);
        let _ = self.save_project();
        Ok(cloned)
    }

    pub fn remove_edge(&self, edge_id: &str) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        proj.edges.retain(|e| e.id != edge_id);
        let cloned = proj.clone();
        drop(proj);
        self.reload_all_replays();
        let _ = self.save_project();
        Ok(cloned)
    }

    /// Lightweight coordinate update when finishing a node drag (avoids reloading DBCs/stubs)
    pub fn move_node(&self, node_id: &str, x: f64, y: f64) -> Result<CanxProject, String> {
        let mut proj = self.project.write();
        if let Some(n) = proj.nodes.iter_mut().find(|n| n.id == node_id) {
            n.position.x = x;
            n.position.y = y;
        }
        let cloned = proj.clone();
        drop(proj);
        let _ = self.save_project();
        Ok(cloned)
    }

    /// Lightweight resize of a horizontal CAN Bus rail length (and optional x shift if dragged from left end)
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
        let _ = self.save_project();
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
        let _ = self.save_project();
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
    }

    pub fn sync_stubs(&self) {
        let root = self.project_root.read().clone();
        let dbcs = self.bus_dbcs.read().clone();
        let svs = self.sysvars.list();
        let _ = generate_python_stubs(&root, &dbcs, &svs);
    }

    pub fn apply_virtual_channel_settings(&self) {
        let proj = self.project.read();
        for node in &proj.nodes {
            if let NodeKind::CanChannel(ch) = &node.kind {
                if ch.mapping.is_virtual {
                    self.virtual_vn1630.set_fault_params(
                        ch.fault_drop_rate_pct,
                        ch.fault_latency_us,
                        ch.fault_bus_off,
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
                    ) {
                        Ok(sess) => {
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
                                    if sess.silent { ", 只听模式" } else { "" }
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
            tokio::spawn(async move {
                while !stop_flag.load(Ordering::Relaxed) {
                    let sessions: Vec<Arc<VectorXlChannelSession>> = eng_rx
                        .real_xl_sessions
                        .read()
                        .values()
                        .flat_map(|v| v.iter().cloned())
                        .collect();
                    if sessions.is_empty() {
                        break;
                    }
                    let mut received_any = false;
                    let fallback_ts = eng_rx.now_us();
                    for sess in sessions {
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
                        NodeKind::EcuNode(sc) if sc.enabled => Some(PyNodeDescriptor {
                            node_id: n.id.clone(),
                            name: n.name.clone(),
                            script_path: sc.script_path.clone(),
                            buses: proj.connected_buses(&n.id),
                        }),
                        NodeKind::CustomModule(cm)
                            if cm.enable_python && !cm.script_path.trim().is_empty() =>
                        {
                            Some(PyNodeDescriptor {
                                node_id: n.id.clone(),
                                name: n.name.clone(),
                                script_path: cm.script_path.clone(),
                                buses: proj.connected_buses(&n.id),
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
        self.close_all_real_xl_sessions();
        if let Some(mut bridge) = self.py_bridge.lock().await.take() {
            bridge.shutdown().await;
        }
        for ch in 1..=4 {
            let _ = self.virtual_vn1630.stop_channel(ch);
        }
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
        let (msg_name, sig_map) = self.record_decoded_frame(frame.clone());
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            bridge.send(CoreToPyMessage::FrameRx {
                frame,
                message_name: msg_name,
                signals: sig_map,
            });
        }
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
            PyToCoreMessage::AutomationFinished {
                run_id,
                node_id,
                passed,
                summary,
            } => {
                let level = if passed { "info" } else { "error" };
                self.push_log(&node_id, level, &summary);
                if let Some(tx) = self.auto_waiters.write().remove(&run_id) {
                    let _ = tx.send(AutomationResult {
                        run_id,
                        node_id,
                        passed,
                        summary,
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

        let routes = self.project.read().port_routes_from(source_node_id, source_port);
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
        let mut can_signals = serde_json::Map::new();
        for (k, v) in self.latest_signals.read().iter() {
            if connected_buses
                .iter()
                .any(|b| k.starts_with(&format!("{}::", b)))
            {
                can_signals.insert(k.clone(), json!(v));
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

    /// Route a frame on a Live CAN Bus: verify not a Replay bus, pass through mapped CAN Channel,
    /// decode with DBC, store in Trace + Scope, and forward to Python listeners!
    pub async fn route_live_frame(
        &self,
        mut frame: CanFrame,
        origin_node_id: Option<&str>,
    ) -> Result<(), String> {
        let (is_replay_bus, mapped_virtual_ch) = {
            let proj = self.project.read();
            let bus = proj
                .nodes
                .iter()
                .find(|n| n.id == frame.bus_id)
                .ok_or_else(|| format!("CAN Bus '{}' not found", frame.bus_id))?;
            let is_replay = matches!(&bus.kind, NodeKind::CanBus(c) if c.mode == BusMode::Replay);

            // Find any mapped CanChannel connected to this bus
            let mut v_ch: Option<(u8, u8)> = None;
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
                            v_ch = Some((ch.logical_channel, ch.mapping.hardware_channel));
                            break;
                        }
                    }
                }
            }
            (is_replay, v_ch)
        };

        if is_replay_bus {
            return Err("Cannot transmit live frames onto an Isolated Replay Bus".to_string());
        }

        if let Some((logical_ch, hw_ch)) = mapped_virtual_ch {
            frame.channel = logical_ch;
            match self.virtual_vn1630.transmit(hw_ch, frame.clone()) {
                Ok(loopback_frames) => {
                    for lf in loopback_frames {
                        self.record_decoded_frame(lf);
                    }
                }
                Err(e) => {
                    self.push_log(&frame.bus_id, "error", format!("Virtual VN1630 TX error: {}", e));
                    return Err(e.to_string());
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

        let (msg_name, sig_map) = self.record_decoded_frame(frame.clone());

        // Forward to Python Worker (so ECU nodes & Automation scripts see bus traffic)
        if let Some(ref bridge) = *self.py_bridge.lock().await {
            // Avoid echoing raw frame back only if needed; here all nodes inspect bus traffic
            let _ = origin_node_id;
            bridge.send(CoreToPyMessage::FrameRx {
                frame,
                message_name: msg_name,
                signals: sig_map,
            });
        }
        Ok(())
    }

    fn ingest_replay_frame(&self, frame: CanFrame) {
        self.record_decoded_frame(frame);
    }

    fn record_decoded_frame(&self, frame: CanFrame) -> (Option<String>, HashMap<String, f64>) {
        let decoded = {
            let dbcs = self.bus_dbcs.read();
            dbcs.get(&frame.bus_id)
                .and_then(|db| db.decode_frame(frame.id, &frame.data))
        };

        let mut sig_map = HashMap::new();
        let (msg_name, signals) = if let Some(d) = decoded {
            let mut latest = self.latest_signals.write();
            for s in &d.signals {
                let scope_key = format!("{}::{}.{}", frame.bus_id, d.message_name, s.name);
                self.scope.push(&scope_key, frame.timestamp_us, s.physical_value);
                latest.insert(scope_key, s.physical_value);
                sig_map.insert(s.name.clone(), s.physical_value);
            }
            (Some(d.message_name), d.signals)
        } else {
            (None, Vec::new())
        };

        self.trace.push(frame, msg_name.clone(), signals);
        (msg_name, sig_map)
    }

    pub fn inject_virtual_error(&self, hw_channel: u8, bus_id: &str) -> Result<(), String> {
        let err_frame = self
            .virtual_vn1630
            .inject_error_frame(hw_channel, bus_id, self.now_us())
            .map_err(|e| e.to_string())?;
        self.record_decoded_frame(err_frame);
        Ok(())
    }

    pub fn control_replay(
        &self,
        node_id: &str,
        action: &str,
        value: Option<f64>,
    ) -> Result<ReplayStatusEvent, String> {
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

        Ok(session_to_status(sess))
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

    pub async fn run_automation_script(
        self: &Arc<Self>,
        node_id: &str,
    ) -> Result<AutomationResult, String> {
        // Ensure Python worker is running (auto-start measurement if idle)
        if *self.state.read() != MeasurementState::Running {
            self.start_measurement().await?;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        let (script_path, buses) = {
            let proj = self.project.read();
            let node = proj
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .ok_or_else(|| format!("Automation node '{}' not found", node_id))?;
            match &node.kind {
                NodeKind::AutomationScript(sc) => (sc.script_path.clone(), proj.connected_buses(node_id)),
                _ => return Err(format!("Node '{}' is not an Automation Script", node_id)),
            }
        };

        let run_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.auto_waiters.write().insert(run_id.clone(), tx);

        if let Some(ref bridge) = *self.py_bridge.lock().await {
            bridge.send(CoreToPyMessage::RunAutomation {
                run_id: run_id.clone(),
                node_id: node_id.to_string(),
                script_path,
                buses,
            });
        } else {
            return Err("Python worker is not connected".to_string());
        }

        tokio::time::timeout(Duration::from_secs(30), rx)
            .await
            .map_err(|_| "Automation script timed out after 30s".to_string())?
            .map_err(|_| "Automation script channel closed".to_string())
    }

    pub fn list_hardware_devices(&self) -> Vec<DetectedDevice> {
        enumerate_all_devices()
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
            keys.push(format!("sysvar::{}", sv.name));
        }
        keys.sort();
        keys
    }
}

impl McpBackend for CanxEngine {
    fn get_topology_json(&self) -> Value {
        let proj = self.project.read().clone();
        json!({
            "state": *self.state.read(),
            "project_root": self.project_root.read().to_string_lossy(),
            "project": proj,
            "replays": self.list_replay_statuses(),
            "hardware_devices": self.list_hardware_devices()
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
        if self.sysvars.get(name).is_none() {
            self.sysvars.define(SysVarDef {
                name: name.to_string(),
                value: sv.clone(),
                initial_value: sv.clone(),
                unit: String::new(),
                description: "Defined via MCP".to_string(),
                min: None,
                max: None,
            });
        } else {
            self.sysvars.set(name, sv.clone(), self.now_us(), "mcp");
        }
        Ok(json!({ "name": name, "value": sv }))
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
        if self.project.read().bus_has_real_hardware(bus_id) && !allow_real_hw {
            return Err("Safe Mode blocked TX on real hardware bus. Unlock MCP Safe Mode in CanX toolbar first.".to_string());
        }
        let mut frame = CanFrame::new_data(bus_id, id, data, id > 0x7FF, is_fd, "mcp");
        frame.timestamp_us = self.now_us();
        if let Some(sessions) = self.real_xl_sessions.read().get(bus_id) {
            for sess in sessions {
                frame.channel = sess.logical_channel;
                if !sess.silent {
                    sess.transmit(&frame).map_err(|e| e.to_string())?;
                }
            }
        }
        self.record_decoded_frame(frame.clone());
        Ok(json!({ "sent": true, "bus_id": bus_id, "id_hex": format!("0x{:X}", id), "dlc": frame.dlc }))
    }

    fn send_signal(
        &self,
        bus_id: &str,
        message: &str,
        signals: Value,
        allow_real_hw: bool,
    ) -> Result<Value, String> {
        if self.project.read().bus_has_real_hardware(bus_id) && !allow_real_hw {
            return Err("Safe Mode blocked signal TX on real hardware bus.".to_string());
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
        if let Some(sessions) = self.real_xl_sessions.read().get(bus_id) {
            for sess in sessions {
                frame.channel = sess.logical_channel;
                if !sess.silent {
                    sess.transmit(&frame).map_err(|e| e.to_string())?;
                }
            }
        }
        self.record_decoded_frame(frame);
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

    fn run_automation(&self, _node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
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
    fn run_automation(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
        let eng = self.0.clone();
        let nid = node_id.to_string();
        Box::pin(async move {
            let res = eng.run_automation_script(&nid).await?;
            Ok(serde_json::to_value(res).unwrap_or(Value::Null))
        })
    }
    fn is_safe_mode_unlocked(&self) -> bool { self.0.is_safe_mode_unlocked() }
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

fn resolve_path(root: &Path, raw: &str) -> PathBuf {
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
    }
}

fn load_sysvars_file(root: &Path, store: &SysVarStore) {
    let p = root.join("sysvars.yaml");
    if let Ok(text) = std::fs::read_to_string(p) {
        if let Ok(defs) = serde_yaml::from_str::<Vec<SysVarDef>>(&text) {
            store.load_defs(defs);
        }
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
        other => SysVarValue::String(other.to_string()),
    }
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

        // 1. Verify demo topology & DBC & Replay ASC loaded
        assert!(engine.project.read().nodes.len() >= 8);
        assert!(engine.project.read().edges.len() >= 6);
        assert!(engine.bus_dbcs.read().contains_key("bus_pt_live"));
        assert!(engine.bus_dbcs.read().contains_key("bus_pt_replay"));

        let replay_st = engine.get_replay_status("replay_src_1").expect("replay loaded");
        assert!(replay_st.total_frames >= 40, "expected >= 40 ASC frames");
        assert_eq!(replay_st.bus_id, "bus_pt_replay");

        // 2. Start measurement -> launches Python Worker with BMS_Sim & MCU_Sim
        engine.start_measurement().await.expect("start measurement");
        tokio::time::sleep(Duration::from_millis(700)).await;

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
}
