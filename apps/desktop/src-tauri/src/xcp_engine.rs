//! CanxEngine <-> canx-xcp integration: session lifecycle, bidirectional SysVar bridge,
//! XCP panel editing, config import/export, and AI MCP tool dispatcher.

use crate::engine::{resolve_path, CanxEngine};
use canx_core::{
    CanFrame, NodeKind, SysVarDef, SysVarValue, XcpAcquisitionMode, XcpCompareMode,
    XcpExperimentPanelConfig, XcpMasterConfig, XcpProtocolConfig, XcpScopeWindowOptions,
    XcpSubWindowConfig, XcpSubWindowKind, XcpSymbolKind, XcpSysVarBinding, XcpWindowItem,
};
use canx_storage::ScopeSeriesWindow;
use canx_xcp::{
    collect_panel_cal_symbols, collect_panel_meas_items, A2lSummary, A2lSymbolSummary, BoxFut,
    CharacteristicValue, SeedKeyDllInfo, XcpAcqRequest, XcpConnectionState, XcpHostBridge,
    XcpLiveValue, XcpRecordingStatus, XcpSession, XcpSessionStatus, RES_CAL_PAG,
};

/// Canonical error prompt returned whenever an MCP-lock-restricted endpoint is called while locked.
pub fn mcp_lock_blocked_message(operation: &str) -> String {
    format!(
        "MCP 锁已锁定（Safe Mode）：{} 涉及真实硬件总线写入/控制，请先在 CanX 顶栏点击「MCP」按钮解锁 MCP 锁后再执行。（MCP lock is active; please unlock the MCP lock in the CanX toolbar first.）",
        operation
    )
}
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

/// Host bridge linking `canx-xcp` sessions back to `CanxEngine` without Arc cycles.
pub struct EngineXcpBridge {
    engine: Weak<CanxEngine>,
}

impl EngineXcpBridge {
    pub fn new(engine: Weak<CanxEngine>) -> Arc<Self> {
        Arc::new(Self { engine })
    }
}

impl XcpHostBridge for EngineXcpBridge {
    fn send_can_frame(&self, frame: CanFrame) -> BoxFut<'_, Result<(), String>> {
        let Some(eng) = self.engine.upgrade() else {
            return Box::pin(async { Err("CanxEngine unavailable".to_string()) });
        };
        Box::pin(async move {
            eng.route_live_frame(frame, None).await?;
            let _ = eng.trace_events.send(());
            Ok(())
        })
    }

    fn bus_bitrate(&self, bus_id: &str) -> (u32, u32, bool) {
        let Some(eng) = self.engine.upgrade() else {
            return (500_000, 2_000_000, false);
        };
        let proj = eng.project.read();
        proj.nodes
            .iter()
            .find(|n| n.id == bus_id)
            .and_then(|n| match &n.kind {
                NodeKind::CanBus(b) => Some((b.bitrate, b.data_bitrate, b.is_fd)),
                _ => None,
            })
            .unwrap_or((500_000, 2_000_000, false))
    }

    fn now_us(&self) -> u64 {
        self.engine.upgrade().map(|e| e.now_us()).unwrap_or(0)
    }

    fn on_xcp_value_update(
        &self,
        node_id: &str,
        symbol: &str,
        physical: f64,
        _text: Option<String>,
        timestamp_us: u64,
    ) {
        let Some(eng) = self.engine.upgrade() else {
            return;
        };
        // Lock-free fast path when no XCP SysVar bindings exist
        if !eng.has_xcp_sysvar_bindings.load(Ordering::Relaxed) {
            return;
        }
        let target_sysvars: Vec<String> = {
            let idx = eng.xcp_sysvar_index.read();
            match idx.get(&(node_id.to_string(), symbol.to_string())) {
                Some(list) => list.clone(),
                None => return,
            }
        };
        let src = format!("xcp:{}", node_id);
        for sv_name in target_sysvars {
            let val = match eng.sysvars.get(&sv_name) {
                Some(SysVarValue::Bool(_)) => SysVarValue::Bool(physical != 0.0),
                Some(SysVarValue::Int(_)) => SysVarValue::Int(physical.round() as i64),
                _ => SysVarValue::Float(physical),
            };
            eng.sysvars.set(&sv_name, val, timestamp_us, src.clone());
        }
    }

    fn push_log(&self, node_id: &str, level: &str, msg: String) {
        if let Some(eng) = self.engine.upgrade() {
            eng.push_log(node_id, level, msg);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpExportBundle {
    pub version: String,
    pub node_name: String,
    #[serde(default)]
    pub a2l_path: String,
    #[serde(default)]
    pub hex_path: String,
    #[serde(default)]
    pub seed_key_dll_path: String,
    pub protocol: XcpProtocolConfig,
    pub panel: XcpExperimentPanelConfig,
    pub sysvar_bindings: Vec<XcpSysVarBinding>,
}

const SCOPE_COLORS: &[&str] = &[
    "#38bdf8", "#4ade80", "#f87171", "#facc15", "#c084fc", "#fb923c", "#2dd4bf", "#f472b6",
    "#a3e635", "#60a5fa",
];

impl CanxEngine {
    pub fn find_xcp_node(&self, node_id: &str) -> Result<(String, XcpMasterConfig), String> {
        let proj = self.project.read();
        let node = proj
            .nodes
            .iter()
            .find(|n| n.id == node_id)
            .ok_or_else(|| format!("XCP 节点 '{}' 不存在", node_id))?;
        match &node.kind {
            NodeKind::XcpMaster(cfg) => Ok((node.name.clone(), cfg.clone())),
            _ => Err(format!("节点 '{}' 不是 XCP Master 模块", node_id)),
        }
    }

    pub fn update_xcp_node_config<F>(&self, node_id: &str, mutator: F) -> Result<XcpMasterConfig, String>
    where
        F: FnOnce(&mut XcpMasterConfig),
    {
        let (updated_cfg, cloned_proj) = {
            let mut proj = self.project.write();
            let node = proj
                .nodes
                .iter_mut()
                .find(|n| n.id == node_id)
                .ok_or_else(|| format!("XCP 节点 '{}' 不存在", node_id))?;
            let cfg = match &mut node.kind {
                NodeKind::XcpMaster(c) => c,
                _ => return Err(format!("节点 '{}' 不是 XCP Master 模块", node_id)),
            };
            mutator(cfg);
            (cfg.clone(), proj.clone())
        };
        let bus_id = cloned_proj.connected_buses(node_id).into_iter().next();
        if let Some(mgr) = self.xcp_manager.read().clone() {
            let sess = mgr.get_or_create(node_id);
            sess.update_binding(bus_id, updated_cfg.protocol.clone());
        }
        self.rebuild_xcp_sysvar_index();
        self.mark_dirty();
        let _ = self.project_events.send(cloned_proj);
        Ok(updated_cfg)
    }

    /// Rebuild O(1) XCP <-> SysVar lookup tables so DAQ & SysVar hot paths never lock `project`.
    pub fn rebuild_xcp_sysvar_index(&self) {
        let mut fwd: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut rev: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut any = false;
        {
            let proj = self.project.read();
            for node in &proj.nodes {
                if let NodeKind::XcpMaster(cfg) = &node.kind {
                    for b in &cfg.sysvar_bindings {
                        any = true;
                        fwd.entry((node.id.clone(), b.symbol_name.clone()))
                            .or_default()
                            .push(b.sysvar_name.clone());
                        if b.symbol_kind == XcpSymbolKind::Characteristic {
                            rev.entry(b.sysvar_name.clone())
                                .or_default()
                                .push((node.id.clone(), b.symbol_name.clone()));
                        }
                    }
                }
            }
        }
        *self.xcp_sysvar_index.write() = fwd;
        *self.xcp_cal_sysvar_index.write() = rev;
        self.has_xcp_sysvar_bindings.store(any, Ordering::Relaxed);
    }

    pub fn ensure_xcp_session(&self, node_id: &str) -> Result<Arc<XcpSession>, String> {
        let (_, cfg) = self.find_xcp_node(node_id)?;
        let bus_id = self.project.read().connected_buses(node_id).into_iter().next();
        let mgr = self
            .xcp_manager
            .read()
            .clone()
            .ok_or_else(|| "XCP 管理器未初始化".to_string())?;
        let sess = mgr.get_or_create(node_id);
        sess.update_binding(bus_id, cfg.protocol.clone());
        Ok(sess)
    }

    /// Synchronize XCP sessions with all `XcpMaster` nodes in the current project and reload configured files.
    pub fn sync_xcp_sessions_from_project(&self) {
        let Some(mgr) = self.xcp_manager.read().clone() else {
            return;
        };
        let root = self.project_root.read().clone();
        let xcp_nodes: Vec<(String, Option<String>, XcpMasterConfig)> = {
            let proj = self.project.read();
            proj.nodes
                .iter()
                .filter_map(|n| match &n.kind {
                    NodeKind::XcpMaster(cfg) => {
                        let bus = proj.connected_buses(&n.id).into_iter().next();
                        Some((n.id.clone(), bus, cfg.clone()))
                    }
                    _ => None,
                })
                .collect()
        };

        self.rebuild_xcp_sysvar_index();
        for (nid, bus_id, cfg) in xcp_nodes {
            let sess = mgr.get_or_create(&nid);
            sess.update_binding(bus_id, cfg.protocol.clone());
            if !cfg.a2l_path.trim().is_empty() && sess.a2l.read().is_none() {
                let p = resolve_path(&root, &cfg.a2l_path);
                if p.exists() && sess.load_a2l(&p).is_ok() {
                    if let Some(idx) = cfg.selected_variant_index {
                        let _ = sess.select_a2l_variant(idx);
                    }
                }
            }
            if !cfg.hex_path.trim().is_empty() && sess.wp_hex.read().is_none() {
                let p = resolve_path(&root, &cfg.hex_path);
                if p.exists() {
                    let _ = sess.load_hex(&p);
                }
            }
            if !cfg.seed_key_dll_path.trim().is_empty() && sess.seed_key_info.read().is_none() {
                let p = resolve_path(&root, &cfg.seed_key_dll_path);
                if p.exists() {
                    let _ = sess.inspect_seed_key(&p);
                }
            }
        }
    }

    pub fn xcp_load_a2l(
        &self,
        node_id: &str,
        raw_path: &str,
        apply_xcp_params: bool,
    ) -> Result<A2lSummary, String> {
        let (_, prev_cfg) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;
        let root = self.project_root.read().clone();
        let abs = resolve_path(&root, raw_path);
        let loaded_summary = sess.load_a2l(&abs)?;

        let variant_idx = if !loaded_summary.can_variants.is_empty() {
            if prev_cfg.a2l_path == raw_path || prev_cfg.a2l_path.trim().is_empty() {
                prev_cfg
                    .selected_variant_index
                    .filter(|&i| i < loaded_summary.can_variants.len())
                    .unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };

        let summary = if !loaded_summary.can_variants.is_empty() {
            sess.select_a2l_variant(variant_idx)?
        } else {
            loaded_summary
        };

        let selected_name = summary
            .can_variants
            .get(variant_idx)
            .map(|v| v.name.clone());

        self.update_xcp_node_config(node_id, |cfg| {
            cfg.a2l_path = raw_path.to_string();
            if !summary.can_variants.is_empty() {
                cfg.selected_variant_index = Some(variant_idx);
                cfg.selected_variant_name = selected_name.clone();
            } else {
                cfg.selected_variant_index = None;
                cfg.selected_variant_name = None;
            }
            if apply_xcp_params {
                apply_a2l_params_to_protocol(&mut cfg.protocol, &summary);
            }
        })?;
        self.push_log(
            node_id,
            "info",
            format!(
                "已加载 A2L: {} (观测量 {}, 标定量 {}, XCP_ON_CAN 变体 {})",
                raw_path,
                summary.measurement_count,
                summary.characteristic_count,
                summary.can_variants.len()
            ),
        );
        Ok(summary)
    }

    pub fn xcp_select_a2l_variant(
        &self,
        node_id: &str,
        variant_index: usize,
    ) -> Result<XcpSessionStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        let summary = sess.select_a2l_variant(variant_index)?;
        let v_name = summary
            .can_variants
            .get(variant_index)
            .map(|v| v.name.clone());
        self.update_xcp_node_config(node_id, |cfg| {
            cfg.selected_variant_index = Some(variant_index);
            cfg.selected_variant_name = v_name.clone();
            apply_a2l_params_to_protocol(&mut cfg.protocol, &summary);
        })?;
        self.push_log(
            node_id,
            "info",
            format!(
                "已切换 XCP A2L 变体 #{}: {}",
                variant_index,
                v_name.as_deref().unwrap_or("default")
            ),
        );
        Ok(sess.status())
    }

    pub fn xcp_load_hex(&self, node_id: &str, raw_path: &str) -> Result<XcpSessionStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        let root = self.project_root.read().clone();
        let abs = resolve_path(&root, raw_path);
        let total = sess.load_hex(&abs)?;
        self.update_xcp_node_config(node_id, |cfg| {
            cfg.hex_path = raw_path.to_string();
        })?;
        self.push_log(
            node_id,
            "info",
            format!("已加载 HEX 数据集: {} ({} bytes)", raw_path, total),
        );
        Ok(sess.status())
    }

    pub fn xcp_save_hex(&self, node_id: &str, raw_path: &str) -> Result<usize, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        let root = self.project_root.read().clone();
        let abs = resolve_path(&root, raw_path);
        if let Some(parent) = abs.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let bytes = sess.save_hex(&abs)?;
        self.push_log(
            node_id,
            "info",
            format!("已将 Working Page 标定结果保存至 {} ({} bytes)", abs.display(), bytes),
        );
        Ok(bytes)
    }

    pub fn xcp_inspect_seedkey_dll(
        &self,
        node_id: &str,
        raw_path: &str,
    ) -> Result<SeedKeyDllInfo, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        let root = self.project_root.read().clone();
        let abs = resolve_path(&root, raw_path);
        let info = sess.inspect_seed_key(&abs);
        self.update_xcp_node_config(node_id, |cfg| {
            cfg.seed_key_dll_path = raw_path.to_string();
        })?;
        Ok(info)
    }

    pub fn xcp_get_status(&self, node_id: &str) -> Result<XcpSessionStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        Ok(sess.status())
    }

    pub fn xcp_list_statuses(&self) -> Vec<XcpSessionStatus> {
        self.sync_xcp_sessions_from_project();
        self.xcp_manager
            .read()
            .as_ref()
            .map(|m| m.list_statuses())
            .unwrap_or_default()
    }

    pub fn xcp_search_symbols(
        &self,
        node_id: &str,
        query: &str,
        kind: Option<&str>,
        group: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<(usize, Vec<A2lSymbolSummary>), String> {
        let sess = self.ensure_xcp_session(node_id)?;
        Ok(sess.search_symbols(query, kind, group, offset, limit))
    }

    pub fn xcp_get_live_values(
        &self,
        node_id: &str,
        symbols: Option<Vec<String>>,
    ) -> Result<Vec<XcpLiveValue>, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        Ok(sess.live_values_snapshot(symbols.as_deref()))
    }

    pub fn xcp_query_scope(
        &self,
        node_id: &str,
        symbols: &[String],
        t_start: Option<f64>,
        t_end: Option<f64>,
        max_points: usize,
    ) -> Result<Vec<ScopeSeriesWindow>, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        Ok(sess.query_scope(symbols, t_start, t_end, max_points))
    }

    pub async fn xcp_connect(&self, node_id: &str) -> Result<XcpSessionStatus, String> {
        let (_, mut cfg) = self.find_xcp_node(node_id)?;
        if !cfg.enabled {
            return Err(format!("XCP Master '{}' 已停用，请先启用后再连接", node_id));
        }
        {
            let proj = self.project.read();
            if let Some(bid) = proj.connected_buses(node_id).first() {
                if let Some(bnode) = proj.nodes.iter().find(|n| n.id == *bid) {
                    if !bnode.is_enabled() {
                        return Err(format!(
                            "连接的 CAN 总线 '{}' 已停用，无法连接 XCP",
                            bnode.name
                        ));
                    }
                }
            }
        }
        let root = self.project_root.read().clone();
        if !cfg.seed_key_dll_path.trim().is_empty() {
            cfg.seed_key_dll_path = resolve_path(&root, &cfg.seed_key_dll_path)
                .to_string_lossy()
                .to_string();
        }
        let sess = self.ensure_xcp_session(node_id)?;
        sess.connect(&cfg).await
    }

    pub async fn xcp_disconnect(&self, node_id: &str) -> Result<XcpSessionStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.disconnect().await
    }

    pub async fn xcp_unlock(&self, node_id: &str, resource: u8) -> Result<XcpSessionStatus, String> {
        let (_, cfg) = self.find_xcp_node(node_id)?;
        if cfg.seed_key_dll_path.trim().is_empty() {
            return Err("尚未配置 Seed&Key DLL 文件".to_string());
        }
        let dll_abs = resolve_path(&self.project_root.read(), &cfg.seed_key_dll_path);
        let sess = self.ensure_xcp_session(node_id)?;
        sess.unlock_resource(&dll_abs, resource).await?;
        Ok(sess.status())
    }

    pub async fn xcp_switch_page(
        &self,
        node_id: &str,
        page: &str,
    ) -> Result<XcpSessionStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.switch_page(page).await
    }

    pub async fn xcp_start_daq(
        &self,
        node_id: &str,
        explicit_symbols: Option<Vec<String>>,
    ) -> Result<XcpSessionStatus, String> {
        let (_, cfg) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;
        let panel_reqs = collect_panel_meas_items(&cfg);
        let items: Vec<XcpAcqRequest> = match explicit_symbols {
            Some(list) if !list.is_empty() => list
                .into_iter()
                .map(|s| {
                    panel_reqs
                        .iter()
                        .find(|r| r.symbol == s)
                        .cloned()
                        .unwrap_or(XcpAcqRequest {
                            symbol: s,
                            mode: None,
                            event_channel: None,
                            prescaler: None,
                            polling_period_ms: None,
                        })
                })
                .collect(),
            _ => panel_reqs,
        };
        sess.start_daq(items).await
    }

    pub async fn xcp_stop_daq(&self, node_id: &str) -> Result<XcpSessionStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.stop_daq().await
    }

    pub async fn xcp_read_characteristic(
        &self,
        node_id: &str,
        symbol: &str,
    ) -> Result<CharacteristicValue, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.read_characteristic(symbol).await
    }

    pub async fn xcp_write_characteristic(
        &self,
        node_id: &str,
        symbol: &str,
        value: CharacteristicValue,
    ) -> Result<CharacteristicValue, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.write_characteristic(symbol, value).await
    }

    pub async fn xcp_check_consistency(
        &self,
        node_id: &str,
        mode: Option<XcpCompareMode>,
    ) -> Result<XcpSessionStatus, String> {
        let (_, cfg) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;
        let syms = collect_panel_cal_symbols(&cfg);
        sess.check_consistency(mode.unwrap_or(cfg.protocol.compare_mode), &syms)
            .await
    }

    pub async fn xcp_sync_hex_to_ecu(&self, node_id: &str) -> Result<XcpSessionStatus, String> {
        let (_, cfg) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;
        let syms = collect_panel_cal_symbols(&cfg);
        sess.sync_hex_to_ecu(&syms).await
    }

    pub async fn xcp_sync_ecu_to_panel(&self, node_id: &str) -> Result<XcpSessionStatus, String> {
        let (_, cfg) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;
        let syms = collect_panel_cal_symbols(&cfg);
        sess.sync_ecu_to_panel(&syms).await
    }

    pub async fn xcp_raw_cto(&self, node_id: &str, bytes: Vec<u8>) -> Result<(Vec<u8>, f64), String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.raw_cto(bytes).await
    }

    pub fn xcp_start_recording(
        &self,
        node_id: &str,
        output_path: Option<String>,
        symbols: Option<Vec<String>>,
    ) -> Result<XcpRecordingStatus, String> {
        let (node_name, cfg) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;
        let root = self.project_root.read().clone();
        let target_path = if let Some(p) = output_path.filter(|s| !s.trim().is_empty()) {
            resolve_path(&root, &p)
        } else {
            let dir = if cfg.recording.output_dir.trim().is_empty() {
                root.join("logs").join("xcp")
            } else {
                resolve_path(&root, &cfg.recording.output_dir)
            };
            let prefix = if cfg.recording.file_prefix.trim().is_empty() {
                node_name.replace(' ', "_")
            } else {
                cfg.recording.file_prefix.clone()
            };
            let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
            dir.join(format!("{}_{}.mf4", prefix, stamp))
        };

        let syms = match symbols {
            Some(list) if !list.is_empty() => list,
            _ => collect_panel_meas_items(&cfg)
                .into_iter()
                .map(|r| r.symbol)
                .collect(),
        };
        sess.start_recording(&target_path, syms)
    }

    pub fn xcp_stop_recording(&self, node_id: &str) -> Result<XcpRecordingStatus, String> {
        let sess = self.ensure_xcp_session(node_id)?;
        sess.stop_recording()
    }

    /// Create a global SysVar bound to an XCP measurement or characteristic.
    pub fn xcp_bind_sysvar(
        &self,
        node_id: &str,
        symbol: &str,
        symbol_kind: Option<XcpSymbolKind>,
        custom_name: Option<String>,
        custom_group: Option<String>,
    ) -> Result<XcpSysVarBinding, String> {
        let (node_name, _) = self.find_xcp_node(node_id)?;
        let sess = self.ensure_xcp_session(node_id)?;

        // Auto-infer symbol_kind and metadata from loaded A2L if available
        let (inferred_kind, unit, min, max, desc, init_val) = {
            let db_opt = sess.a2l.read().clone();
            if let Some(db) = db_opt {
                if let Some(m) = db.measurements.get(symbol) {
                    let u = if !m.unit.is_empty() {
                        m.unit.clone()
                    } else {
                        db.compu_methods
                            .get(&m.compu_method)
                            .map(|c| c.unit.clone())
                            .unwrap_or_default()
                    };
                    let cur = sess
                        .live_values
                        .read()
                        .get(symbol)
                        .map(|v| v.physical)
                        .unwrap_or(0.0);
                    (
                        XcpSymbolKind::Measurement,
                        u,
                        Some(m.lower_limit),
                        Some(m.upper_limit),
                        format!("XCP 观测量 [{}] {}", node_name, m.description),
                        cur,
                    )
                } else if let Some(c) = db.characteristics.get(symbol) {
                    let u = if !c.unit.is_empty() {
                        c.unit.clone()
                    } else {
                        db.compu_methods
                            .get(&c.compu_method)
                            .map(|x| x.unit.clone())
                            .unwrap_or_default()
                    };
                    let cur = sess
                        .wp_hex
                        .read()
                        .as_ref()
                        .and_then(|img| db.decode_characteristic(symbol, img).ok())
                        .and_then(|v| match v {
                            CharacteristicValue::Scalar { physical, .. } => Some(physical),
                            _ => None,
                        })
                        .unwrap_or(0.0);
                    (
                        XcpSymbolKind::Characteristic,
                        u,
                        Some(c.lower_limit),
                        Some(c.upper_limit),
                        format!("XCP 标定量 [{}] {}", node_name, c.description),
                        cur,
                    )
                } else {
                    (
                        symbol_kind.unwrap_or(XcpSymbolKind::Measurement),
                        String::new(),
                        None,
                        None,
                        format!("XCP 变量 [{}]", node_name),
                        0.0,
                    )
                }
            } else {
                (
                    symbol_kind.unwrap_or(XcpSymbolKind::Measurement),
                    String::new(),
                    None,
                    None,
                    format!("XCP 变量 [{}]", node_name),
                    0.0,
                )
            }
        };

        let kind = symbol_kind.unwrap_or(inferred_kind);
        let group = custom_group
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("XCP/{}", node_name));
        let sysvar_name = custom_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("XCP::{}::{}", node_name, symbol));

        let binding = XcpSysVarBinding {
            symbol_name: symbol.to_string(),
            symbol_kind: kind,
            sysvar_name: sysvar_name.clone(),
            group: group.clone(),
        };

        self.sysvars.define(SysVarDef {
            name: sysvar_name.clone(),
            group,
            value: SysVarValue::Float(init_val),
            initial_value: SysVarValue::Float(init_val),
            unit,
            description: desc,
            min,
            max,
            fields: Vec::new(),
        });

        self.update_xcp_node_config(node_id, |cfg| {
            cfg.sysvar_bindings
                .retain(|b| b.symbol_name != symbol && b.sysvar_name != sysvar_name);
            cfg.sysvar_bindings.push(binding.clone());
        })?;

        self.sync_stubs();
        let _ = self.sysvar_events.send(());
        self.push_log(
            node_id,
            "info",
            format!("已创建 XCP 系统变量 '{}' <-> {}", sysvar_name, symbol),
        );
        Ok(binding)
    }

    /// Delete an XCP-created global SysVar and remove its binding.
    pub fn xcp_unbind_sysvar(
        &self,
        node_id: &str,
        symbol: Option<&str>,
        sysvar_name: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let mut removed_names = Vec::new();
        self.update_xcp_node_config(node_id, |cfg| {
            cfg.sysvar_bindings.retain(|b| {
                let match_sym = symbol.map(|s| b.symbol_name == s).unwrap_or(false);
                let match_sv = sysvar_name.map(|s| b.sysvar_name == s).unwrap_or(false);
                if match_sym || match_sv {
                    removed_names.push(b.sysvar_name.clone());
                    false
                } else {
                    true
                }
            });
        })?;

        for sv in &removed_names {
            self.sysvars.remove(sv);
        }
        if !removed_names.is_empty() {
            self.sync_stubs();
            let _ = self.sysvar_events.send(());
            self.push_log(
                node_id,
                "info",
                format!("已删除 XCP 系统变量: {}", removed_names.join(", ")),
            );
        }
        Ok(removed_names)
    }

    /// Called by the global SysVar listener when an external module (Python / CustomModule / UI / MCP)
    /// writes to a SysVar: if it is bound to an XCP Characteristic, forward it as online calibration!
    pub async fn handle_external_sysvar_for_xcp(
        &self,
        sysvar_name: &str,
        value: &SysVarValue,
        source: &str,
    ) {
        if source.starts_with("xcp:") || !self.has_xcp_sysvar_bindings.load(Ordering::Relaxed) {
            return; // Prevent echo loop & zero-cost skip when no XCP bindings
        }
        let targets: Vec<(String, String)> = {
            let rev = self.xcp_cal_sysvar_index.read();
            match rev.get(sysvar_name) {
                Some(list) => list.clone(),
                None => return,
            }
        };
        let Some(num) = value.as_f64() else { return };
        let mcp_locked = source == "mcp" && !self.safe_mode_unlocked.load(Ordering::Relaxed);
        for (nid, sym) in targets {
            if mcp_locked {
                let real_hw = {
                    let proj = self.project.read();
                    proj.connected_buses(&nid)
                        .iter()
                        .any(|b| proj.bus_has_real_hardware(b))
                };
                if real_hw {
                    self.push_log(
                        &nid,
                        "warn",
                        mcp_lock_blocked_message("sysvar_set (XCP calibration)"),
                    );
                    continue;
                }
            }
            let val = CharacteristicValue::Scalar {
                physical: num,
                raw: num,
                text: None,
            };
            if let Err(e) = self.xcp_write_characteristic(&nid, &sym, val).await {
                self.push_log(
                    &nid,
                    "warn",
                    format!("SysVar '{}' 联动 XCP 标定 '{}' 失败: {}", sysvar_name, sym, e),
                );
            }
        }
    }

    /// Export XCP variable list, Experiment Panel layout, protocol settings & SysVar bindings.
    pub fn xcp_export_config(&self, node_id: &str, output_path: &str) -> Result<String, String> {
        let (node_name, cfg) = self.find_xcp_node(node_id)?;
        let bundle = XcpExportBundle {
            version: "1.0".to_string(),
            node_name,
            a2l_path: cfg.a2l_path,
            hex_path: cfg.hex_path,
            seed_key_dll_path: cfg.seed_key_dll_path,
            protocol: cfg.protocol,
            panel: cfg.panel,
            sysvar_bindings: cfg.sysvar_bindings,
        };
        let abs = resolve_path(&self.project_root.read(), output_path);
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let ext = abs
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = if ext == "yaml" || ext == "yml" {
            serde_yaml::to_string(&bundle).map_err(|e| e.to_string())?
        } else {
            serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?
        };
        std::fs::write(&abs, text).map_err(|e| e.to_string())?;
        Ok(abs.to_string_lossy().to_string())
    }

    /// Import XCP variable list, Experiment Panel layout & SysVar bindings (`replace` or `merge`).
    pub fn xcp_import_config(
        &self,
        node_id: &str,
        input_path: &str,
        mode: &str,
    ) -> Result<Value, String> {
        let abs = resolve_path(&self.project_root.read(), input_path);
        let text = std::fs::read_to_string(&abs)
            .map_err(|e| format!("读取 XCP 配置文件失败: {}", e))?;
        let bundle: XcpExportBundle = serde_json::from_str(&text)
            .or_else(|_| serde_yaml::from_str(&text))
            .map_err(|e| format!("解析 XCP 配置文件失败: {}", e))?;

        let replace = !mode.eq_ignore_ascii_case("merge");
        let old_bindings = if replace {
            self.find_xcp_node(node_id)?.1.sysvar_bindings
        } else {
            Vec::new()
        };

        self.update_xcp_node_config(node_id, |cfg| {
            if replace {
                cfg.protocol = bundle.protocol.clone();
                cfg.panel = bundle.panel.clone();
                cfg.sysvar_bindings.clear();
            } else {
                for mut w in bundle.panel.windows.clone() {
                    if cfg.panel.windows.iter().any(|ew| ew.id == w.id) {
                        w.id = format!("{}_{}", w.id, &uuid::Uuid::new_v4().to_string()[..4]);
                    }
                    cfg.panel.windows.push(w);
                }
            }
            if !bundle.a2l_path.trim().is_empty() && cfg.a2l_path.trim().is_empty() {
                cfg.a2l_path = bundle.a2l_path.clone();
            }
            if !bundle.hex_path.trim().is_empty() && cfg.hex_path.trim().is_empty() {
                cfg.hex_path = bundle.hex_path.clone();
            }
        })?;

        for ob in old_bindings {
            self.sysvars.remove(&ob.sysvar_name);
        }
        for b in &bundle.sysvar_bindings {
            let _ = self.xcp_bind_sysvar(
                node_id,
                &b.symbol_name,
                Some(b.symbol_kind),
                Some(b.sysvar_name.clone()),
                Some(b.group.clone()),
            );
        }
        self.sync_xcp_sessions_from_project();

        let missing_symbols = self
            .xcp_manager
            .read()
            .as_ref()
            .and_then(|m| m.get(node_id))
            .and_then(|s| s.a2l.read().clone())
            .map(|db| {
                let mut missing = Vec::new();
                for w in &bundle.panel.windows {
                    for it in &w.items {
                        if !db.measurements.contains_key(&it.symbol)
                            && !db.characteristics.contains_key(&it.symbol)
                            && !missing.contains(&it.symbol)
                        {
                            missing.push(it.symbol.clone());
                        }
                    }
                }
                missing
            })
            .unwrap_or_default();

        Ok(json!({
            "imported_windows": bundle.panel.windows.len(),
            "imported_sysvars": bundle.sysvar_bindings.len(),
            "missing_symbols": missing_symbols,
        }))
    }

    fn apply_xcp_panel_edit(&self, node_id: &str, args: Value) -> Result<XcpMasterConfig, String> {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("add_window");

        self.update_xcp_node_config(node_id, |cfg| match action {
            "add_window" => {
                let kind = match args.get("kind").and_then(|v| v.as_str()).unwrap_or("measure") {
                    "calibration" => XcpSubWindowKind::Calibration,
                    "oscilloscope" => XcpSubWindowKind::Oscilloscope,
                    _ => XcpSubWindowKind::Measure,
                };
                let idx = cfg.panel.windows.len() + 1;
                let wid = args
                    .get("window_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        format!(
                            "xcp_win_{}_{}",
                            idx,
                            &uuid::Uuid::new_v4().to_string()[..4]
                        )
                    });
                let default_title = match kind {
                    XcpSubWindowKind::Measure => format!("Measure Window [{}]", idx),
                    XcpSubWindowKind::Calibration => format!("Calibration Window [{}]", idx),
                    XcpSubWindowKind::Oscilloscope => format!("YT Oscilloscope [{}]", idx),
                };
                let title = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&default_title)
                    .to_string();
                let mut items = Vec::new();
                if let Some(arr) = args.get("symbols").and_then(|v| v.as_array()) {
                    for (i, s) in arr.iter().enumerate() {
                        if let Some(sym) = s.as_str() {
                            items.push(XcpWindowItem {
                                symbol: sym.to_string(),
                                acq_mode: parse_acq_mode_opt(args.get("acq_mode").and_then(|v| v.as_str())),
                                event_channel: args.get("event_channel").and_then(|v| v.as_u64()).map(|n| n as u16),
                                prescaler: args.get("prescaler").and_then(|v| v.as_u64()).map(|n| n.clamp(1, 255) as u8),
                                polling_period_ms: args.get("polling_period_ms").and_then(|v| v.as_u64()).map(|n| n.max(10) as u32),
                                color: Some(SCOPE_COLORS[i % SCOPE_COLORS.len()].to_string()),
                                visible: true,
                                show_slider: args.get("show_slider").and_then(|v| v.as_bool()).unwrap_or(false),
                                format: None,
                            });
                        }
                    }
                }
                let max_z = cfg.panel.windows.iter().map(|w| w.z_index).max().unwrap_or(0);
                let (dw, dh) = match kind {
                    XcpSubWindowKind::Oscilloscope => (720.0, 320.0),
                    XcpSubWindowKind::Calibration => (420.0, (92.0 + items.len() as f64 * 34.0).clamp(160.0, 420.0)),
                    XcpSubWindowKind::Measure => (400.0, (80.0 + items.len() as f64 * 28.0).clamp(140.0, 420.0)),
                };
                cfg.panel.windows.push(XcpSubWindowConfig {
                    id: wid,
                    kind,
                    title,
                    x: args.get("x").and_then(|v| v.as_f64()).unwrap_or(16.0 + ((idx - 1) % 3) as f64 * 36.0),
                    y: args.get("y").and_then(|v| v.as_f64()).unwrap_or(16.0 + ((idx - 1) % 3) as f64 * 36.0),
                    w: args.get("w").and_then(|v| v.as_f64()).unwrap_or(dw),
                    h: args.get("h").and_then(|v| v.as_f64()).unwrap_or(dh),
                    z_index: max_z + 1,
                    minimized: false,
                    items,
                    scope_options: if kind == XcpSubWindowKind::Oscilloscope {
                        Some(XcpScopeWindowOptions::default())
                    } else {
                        None
                    },
                });
            }
            "update_window" => {
                if let Some(wid) = args.get("window_id").and_then(|v| v.as_str()) {
                    if let Some(w) = cfg.panel.windows.iter_mut().find(|w| w.id == wid) {
                        if let Some(t) = args.get("title").and_then(|v| v.as_str()) { w.title = t.to_string(); }
                        if let Some(x) = args.get("x").and_then(|v| v.as_f64()) { w.x = x; }
                        if let Some(y) = args.get("y").and_then(|v| v.as_f64()) { w.y = y; }
                        if let Some(wv) = args.get("w").and_then(|v| v.as_f64()) { w.w = wv.max(220.0); }
                        if let Some(hv) = args.get("h").and_then(|v| v.as_f64()) { w.h = hv.max(100.0); }
                        if let Some(m) = args.get("minimized").and_then(|v| v.as_bool()) { w.minimized = m; }
                    }
                }
            }
            "remove_window" => {
                if let Some(wid) = args.get("window_id").and_then(|v| v.as_str()) {
                    cfg.panel.windows.retain(|w| w.id != wid);
                }
            }
            "add_item" => {
                if let Some(wid) = args.get("window_id").and_then(|v| v.as_str()) {
                    if let Some(w) = cfg.panel.windows.iter_mut().find(|w| w.id == wid) {
                        let mut to_add = Vec::new();
                        if let Some(s) = args.get("symbol").and_then(|v| v.as_str()) {
                            to_add.push(s.to_string());
                        }
                        if let Some(arr) = args.get("symbols").and_then(|v| v.as_array()) {
                            for v in arr {
                                if let Some(s) = v.as_str() {
                                    to_add.push(s.to_string());
                                }
                            }
                        }
                        let acq_mode = parse_acq_mode_opt(args.get("acq_mode").and_then(|v| v.as_str()));
                        let ev = args.get("event_channel").and_then(|v| v.as_u64()).map(|n| n as u16);
                        let presc = args.get("prescaler").and_then(|v| v.as_u64()).map(|n| n.clamp(1, 255) as u8);
                        let poll_ms = args.get("polling_period_ms").and_then(|v| v.as_u64()).map(|n| n.max(10) as u32);
                        let slider = args.get("show_slider").and_then(|v| v.as_bool()).unwrap_or(false);
                        for sym in to_add {
                            if !w.items.iter().any(|i| i.symbol == sym) {
                                let c = SCOPE_COLORS[w.items.len() % SCOPE_COLORS.len()].to_string();
                                w.items.push(XcpWindowItem {
                                    symbol: sym,
                                    acq_mode,
                                    event_channel: ev,
                                    prescaler: presc,
                                    polling_period_ms: poll_ms,
                                    color: Some(c),
                                    visible: true,
                                    show_slider: slider,
                                    format: None,
                                });
                            }
                        }
                    }
                }
            }
            "update_item" => {
                if let Some(wid) = args.get("window_id").and_then(|v| v.as_str()) {
                    if let Some(w) = cfg.panel.windows.iter_mut().find(|w| w.id == wid) {
                        let target_sym = args.get("symbol").and_then(|v| v.as_str());
                        for it in &mut w.items {
                            if target_sym.map(|s| s == it.symbol).unwrap_or(true) {
                                if let Some(m) = args.get("acq_mode") {
                                    it.acq_mode = parse_acq_mode_opt(m.as_str());
                                }
                                if let Some(ev) = args.get("event_channel").and_then(|v| v.as_u64()) {
                                    it.event_channel = Some(ev as u16);
                                }
                                if let Some(pr) = args.get("prescaler").and_then(|v| v.as_u64()) {
                                    it.prescaler = Some(pr.clamp(1, 255) as u8);
                                }
                                if let Some(pm) = args.get("polling_period_ms").and_then(|v| v.as_u64()) {
                                    it.polling_period_ms = Some(pm.max(10) as u32);
                                }
                            }
                        }
                    }
                }
            }
            "remove_item" => {
                if let Some(wid) = args.get("window_id").and_then(|v| v.as_str()) {
                    if let Some(sym) = args.get("symbol").and_then(|v| v.as_str()) {
                        if let Some(w) = cfg.panel.windows.iter_mut().find(|w| w.id == wid) {
                            w.items.retain(|i| i.symbol != sym);
                        }
                    }
                }
            }
            "auto_layout" => {
                auto_optimize_xcp_panel_layout(&mut cfg.panel);
            }
            "replace_panel" => {
                if let Some(p) = args
                    .get("panel")
                    .and_then(|v| serde_json::from_value::<XcpExperimentPanelConfig>(v.clone()).ok())
                {
                    cfg.panel = p;
                }
            }
            _ => {}
        })
    }

    /// Programmatic Experiment Panel editing (sync variant retained until `lib.rs` switches to `xcp_edit_panel_async`).
    pub fn xcp_edit_panel(&self, node_id: &str, args: Value) -> Result<XcpExperimentPanelConfig, String> {
        Ok(self.apply_xcp_panel_edit(node_id, args)?.panel)
    }

    /// Async Experiment Panel editing: mutates `cfg.panel`, emits `project-updated`, and seamlessly
    /// reconfigures active DAQ/Polling acquisition if the XCP session is currently `Measuring`.
    pub async fn xcp_edit_panel_async(
        &self,
        node_id: &str,
        args: Value,
    ) -> Result<XcpExperimentPanelConfig, String> {
        let cfg = self.apply_xcp_panel_edit(node_id, args)?;
        let sess_opt = self
            .xcp_manager
            .read()
            .as_ref()
            .and_then(|m| m.get(node_id));
        if let Some(sess) = sess_opt {
            let is_measuring = *sess.state.read() == XcpConnectionState::Measuring;
            if is_measuring {
                sess.reconfigure_panel_acquisition(collect_panel_meas_items(&cfg))
                    .await?;
            }
        }
        Ok(cfg.panel)
    }

    /// Central async MCP tool dispatcher for all `xcp_*` tools.
    pub async fn xcp_mcp_dispatch(
        &self,
        tool_name: &str,
        args: Value,
        allow_real_hw: bool,
    ) -> Result<Value, String> {
        let node_id = args
            .get("node_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let node_id = node_id.as_str();
        let check_real_hw_write = |nid: &str, op: &str| -> Result<(), String> {
            let proj = self.project.read();
            let buses = proj.connected_buses(nid);
            let real = buses.iter().any(|b| proj.bus_has_real_hardware(b));
            if real && !allow_real_hw {
                Err(mcp_lock_blocked_message(op))
            } else {
                Ok(())
            }
        };

        match tool_name {
            "xcp_get_status" => {
                if node_id.is_empty() {
                    Ok(serde_json::to_value(self.xcp_list_statuses()).unwrap_or(Value::Null))
                } else {
                    let st = self.xcp_get_status(node_id)?;
                    Ok(serde_json::to_value(st).unwrap_or(Value::Null))
                }
            }
            "xcp_configure" => {
                if let Some(a2l) = args.get("a2l_path").and_then(|v| v.as_str()) {
                    if !a2l.trim().is_empty() {
                        let _ = self.xcp_load_a2l(node_id, a2l, true)?;
                    }
                }
                if let Some(vi) = args.get("variant_index").and_then(|v| v.as_u64()) {
                    let _ = self.xcp_select_a2l_variant(node_id, vi as usize)?;
                }
                if let Some(hex) = args.get("hex_path").and_then(|v| v.as_str()) {
                    if !hex.trim().is_empty() {
                        let _ = self.xcp_load_hex(node_id, hex)?;
                    }
                }
                if let Some(dll) = args.get("seed_key_dll_path").and_then(|v| v.as_str()) {
                    if !dll.trim().is_empty() {
                        let _ = self.xcp_inspect_seedkey_dll(node_id, dll)?;
                    }
                }
                if let Some(patch) = args.get("protocol").cloned() {
                    let (_, cur) = self.find_xcp_node(node_id)?;
                    let mut base = serde_json::to_value(cur.protocol).map_err(|e| e.to_string())?;
                    merge_json_patch(&mut base, patch);
                    let updated: XcpProtocolConfig =
                        serde_json::from_value(base).map_err(|e| e.to_string())?;
                    self.update_xcp_node_config(node_id, |c| {
                        c.protocol = updated;
                    })?;
                }
                Ok(serde_json::to_value(self.xcp_get_status(node_id)?).unwrap_or(Value::Null))
            }
            "xcp_search_symbols" => {
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let kind = args.get("kind").and_then(|v| v.as_str());
                let group = args.get("group").and_then(|v| v.as_str());
                let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).min(200) as usize;
                let (total, items) = self.xcp_search_symbols(node_id, q, kind, group, offset, limit)?;
                Ok(json!({ "total": total, "offset": offset, "limit": limit, "items": items }))
            }
            "xcp_connect" => {
                let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("connect");
                let st = match action {
                    "connect" => self.xcp_connect(node_id).await?,
                    "disconnect" => self.xcp_disconnect(node_id).await?,
                    "unlock" => {
                        let res = args.get("resource").and_then(|v| v.as_u64()).unwrap_or(RES_CAL_PAG as u64) as u8;
                        self.xcp_unlock(node_id, res).await?
                    }
                    "switch_page" => {
                        let page = args.get("page").and_then(|v| v.as_str()).unwrap_or("wp");
                        self.xcp_switch_page(node_id, page).await?
                    }
                    other => return Err(format!("Unknown xcp_connect action: {}", other)),
                };
                Ok(serde_json::to_value(st).unwrap_or(Value::Null))
            }
            "xcp_daq_control" => {
                let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("start");
                let syms = args.get("symbols").and_then(|v| v.as_array()).map(|arr| {
                    arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()
                });
                let st = match action {
                    "start" => self.xcp_start_daq(node_id, syms).await?,
                    "stop" => self.xcp_stop_daq(node_id).await?,
                    other => return Err(format!("Unknown xcp_daq_control action: {}", other)),
                };
                Ok(serde_json::to_value(st).unwrap_or(Value::Null))
            }
            "xcp_read_measurement" => {
                let sess = self.ensure_xcp_session(node_id)?;
                let syms: Vec<String> = args
                    .get("symbols")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                    .unwrap_or_default();
                if syms.is_empty() {
                    Ok(serde_json::to_value(sess.live_values_snapshot(None)).unwrap_or(Value::Null))
                } else {
                    let mut out = Vec::new();
                    for s in syms {
                        match sess.read_measurement_now(&s).await {
                            Ok(v) => out.push(v),
                            Err(e) => return Err(e),
                        }
                    }
                    Ok(serde_json::to_value(out).unwrap_or(Value::Null))
                }
            }
            "xcp_read_characteristic" => {
                let sym = args.get("symbol").and_then(|v| v.as_str()).ok_or("Missing 'symbol'")?;
                let val = self.xcp_read_characteristic(node_id, sym).await?;
                Ok(serde_json::to_value(val).unwrap_or(Value::Null))
            }
            "xcp_write_characteristic" => {
                check_real_hw_write(node_id, &format!("xcp_write_characteristic({})", node_id))?;
                let sym = args.get("symbol").and_then(|v| v.as_str()).ok_or("Missing 'symbol'")?;
                let raw_val = args.get("value").cloned().ok_or("Missing 'value'")?;
                let cval: CharacteristicValue = if let Some(n) = raw_val.as_f64() {
                    CharacteristicValue::Scalar {
                        physical: n,
                        raw: n,
                        text: None,
                    }
                } else if let Some(b) = raw_val.as_bool() {
                    let n = if b { 1.0 } else { 0.0 };
                    CharacteristicValue::Scalar {
                        physical: n,
                        raw: n,
                        text: None,
                    }
                } else {
                    serde_json::from_value(raw_val).map_err(|e| format!("Invalid CharacteristicValue: {}", e))?
                };
                let updated = self.xcp_write_characteristic(node_id, sym, cval).await?;
                Ok(serde_json::to_value(updated).unwrap_or(Value::Null))
            }
            "xcp_check_consistency" => {
                let mode = args.get("mode").and_then(|v| v.as_str()).map(|s| match s {
                    "panel_vars" => XcpCompareMode::PanelVars,
                    "full_segment" => XcpCompareMode::FullSegment,
                    _ => XcpCompareMode::Hybrid,
                });
                let st = self.xcp_check_consistency(node_id, mode).await?;
                Ok(serde_json::to_value(st).unwrap_or(Value::Null))
            }
            "xcp_sync_calibration" => {
                let dir = args.get("direction").and_then(|v| v.as_str()).unwrap_or("");
                match dir {
                    "hex_to_ecu" => {
                        check_real_hw_write(
                            node_id,
                            &format!("xcp_sync_calibration(hex_to_ecu, {})", node_id),
                        )?;
                        let st = self.xcp_sync_hex_to_ecu(node_id).await?;
                        Ok(serde_json::to_value(st).unwrap_or(Value::Null))
                    }
                    "ecu_to_panel" => {
                        let st = self.xcp_sync_ecu_to_panel(node_id).await?;
                        Ok(serde_json::to_value(st).unwrap_or(Value::Null))
                    }
                    "save_hex" => {
                        let out_p = args
                            .get("output_path")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing 'output_path'")?;
                        let bytes = self.xcp_save_hex(node_id, out_p)?;
                        Ok(json!({ "saved": true, "output_path": out_p, "bytes": bytes }))
                    }
                    other => Err(format!("Unknown sync direction: {}", other)),
                }
            }
            "xcp_raw_cto" => {
                check_real_hw_write(node_id, &format!("xcp_raw_cto({})", node_id))?;
                let bytes: Vec<u8> = args
                    .get("bytes")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_u64().map(|n| n as u8)).collect())
                    .unwrap_or_default();
                let (resp, rtt_ms) = self.xcp_raw_cto(node_id, bytes).await?;
                Ok(json!({
                    "response_bytes": resp,
                    "response_hex": resp.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" "),
                    "rtt_ms": rtt_ms,
                }))
            }
            "xcp_recording_control" => {
                let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("start");
                let st = match action {
                    "start" => {
                        let out_p = args.get("output_path").and_then(|v| v.as_str()).map(|s| s.to_string());
                        let syms = args.get("symbols").and_then(|v| v.as_array()).map(|arr| {
                            arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()
                        });
                        self.xcp_start_recording(node_id, out_p, syms)?
                    }
                    "stop" => self.xcp_stop_recording(node_id)?,
                    other => return Err(format!("Unknown recording action: {}", other)),
                };
                Ok(serde_json::to_value(st).unwrap_or(Value::Null))
            }
            "xcp_panel_get" => {
                let (_, cfg) = self.find_xcp_node(node_id)?;
                Ok(serde_json::to_value(cfg.panel).unwrap_or(Value::Null))
            }
            "xcp_panel_edit" => {
                let panel = self.xcp_edit_panel_async(node_id, args).await?;
                Ok(serde_json::to_value(panel).unwrap_or(Value::Null))
            }
            "xcp_sysvar_bind" => {
                let sym = args.get("symbol").and_then(|v| v.as_str()).ok_or("Missing 'symbol'")?;
                let kind = args.get("symbol_kind").and_then(|v| v.as_str()).map(|s| {
                    if s == "characteristic" {
                        XcpSymbolKind::Characteristic
                    } else {
                        XcpSymbolKind::Measurement
                    }
                });
                let sv_name = args.get("sysvar_name").and_then(|v| v.as_str()).map(|s| s.to_string());
                let group = args.get("group").and_then(|v| v.as_str()).map(|s| s.to_string());
                let binding = self.xcp_bind_sysvar(node_id, sym, kind, sv_name, group)?;
                Ok(serde_json::to_value(binding).unwrap_or(Value::Null))
            }
            "xcp_sysvar_unbind" => {
                let sym = args.get("symbol").and_then(|v| v.as_str());
                let sv = args.get("sysvar_name").and_then(|v| v.as_str());
                let removed = self.xcp_unbind_sysvar(node_id, sym, sv)?;
                Ok(json!({ "removed": removed }))
            }
            "xcp_sysvar_list" => {
                let (_, cfg) = self.find_xcp_node(node_id)?;
                Ok(serde_json::to_value(cfg.sysvar_bindings).unwrap_or(Value::Null))
            }
            "xcp_config_export" => {
                let out_p = args
                    .get("output_path")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing 'output_path'")?;
                let path = self.xcp_export_config(node_id, out_p)?;
                Ok(json!({ "exported": true, "path": path }))
            }
            "xcp_config_import" => {
                let in_p = args
                    .get("input_path")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing 'input_path'")?;
                let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("replace");
                self.xcp_import_config(node_id, in_p, mode)
            }
            other => Err(format!("Unknown XCP MCP tool: {}", other)),
        }
    }
}

/// Automatically compute optimal width/height for every non-minimized XCP sub-window and tile them cleanly.
pub fn auto_optimize_xcp_panel_layout(panel: &mut XcpExperimentPanelConfig) {
    let mut non_scope = Vec::new();
    let mut scopes = Vec::new();

    for (idx, w) in panel.windows.iter_mut().enumerate() {
        if w.minimized {
            continue;
        }
        match w.kind {
            XcpSubWindowKind::Measure => {
                let max_name_len = w.items.iter().map(|i| i.symbol.len()).max().unwrap_or(16);
                w.w = ((max_name_len as f64) * 7.6 + 380.0).clamp(480.0, 860.0);
                w.h = (96.0 + (w.items.len().max(1) as f64) * 28.0).clamp(140.0, 460.0);
                non_scope.push(idx);
            }
            XcpSubWindowKind::Calibration => {
                let max_name_len = w.items.iter().map(|i| i.symbol.len()).max().unwrap_or(16);
                let slider_extra: f64 = w.items.iter().filter(|i| i.show_slider).count() as f64 * 24.0;
                w.w = ((max_name_len as f64) * 7.6 + 250.0).clamp(360.0, 720.0);
                w.h = (78.0 + (w.items.len().max(1) as f64) * 32.0 + slider_extra).clamp(130.0, 480.0);
                non_scope.push(idx);
            }
            XcpSubWindowKind::Oscilloscope => {
                w.w = w.w.clamp(680.0, 1120.0);
                w.h = (220.0 + (w.items.len().min(6) as f64) * 28.0).clamp(260.0, 460.0);
                scopes.push(idx);
            }
        }
    }

    // Tile Measure & Calibration windows in clean non-overlapping rows above oscilloscopes
    let canvas_w = 1280.0;
    let gap = 12.0;
    let mut cx = gap;
    let mut cy = gap;
    let mut row_max_h = 0.0f64;

    for idx in non_scope {
        let w = &mut panel.windows[idx];
        if cx > gap && cx + w.w > canvas_w {
            cx = gap;
            cy += row_max_h + gap;
            row_max_h = 0.0;
        }
        w.x = cx;
        w.y = cy;
        cx += w.w + gap;
        row_max_h = row_max_h.max(w.h);
    }

    if row_max_h > 0.0 {
        cy += row_max_h + gap;
    }

    for idx in scopes {
        let w = &mut panel.windows[idx];
        w.x = gap;
        w.y = cy;
        cy += w.h + gap;
    }
}

fn apply_a2l_params_to_protocol(protocol: &mut XcpProtocolConfig, summary: &A2lSummary) {
    if let Some(xp) = &summary.xcp_params {
        if let Some(m) = xp.master_can_id {
            protocol.master_can_id = m;
        }
        if let Some(s) = xp.slave_can_id {
            protocol.slave_can_id = s;
        }
        protocol.broadcast_can_id = xp.broadcast_can_id;
        protocol.is_extended = xp.is_extended;
        protocol.is_fd = xp.is_fd;
        protocol.brs = xp.brs;
        protocol.max_dlc_required = xp.max_dlc_required;
        if let Some(mc) = xp.max_cto {
            protocol.max_cto = mc;
        }
        if let Some(md) = xp.max_dto {
            protocol.max_dto = md;
        }
        if let Some(bo) = xp.byte_order {
            protocol.byte_order = bo;
        }
        if let Some(ag) = xp.addr_granularity {
            protocol.addr_granularity = ag;
        }
        if let Some(first_ev) = xp.events.first() {
            protocol.default_event_channel = first_ev.channel;
        }
    } else {
        protocol.byte_order = summary.byte_order;
    }
}

fn parse_acq_mode_opt(s: Option<&str>) -> Option<XcpAcquisitionMode> {
    match s.map(|x| x.to_ascii_lowercase()).as_deref() {
        Some("daq") => Some(XcpAcquisitionMode::Daq),
        Some("polling") => Some(XcpAcquisitionMode::Polling),
        Some("auto") => Some(XcpAcquisitionMode::Auto),
        _ => None,
    }
}

fn merge_json_patch(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                merge_json_patch(b.entry(k).or_insert(Value::Null), v);
            }
        }
        (slot, v) => *slot = v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canx_core::{BusMode, CanBusConfig, NodePosition, TopologyEdge, TopologyNode};
    use std::path::PathBuf;

    #[tokio::test]
    async fn test_xcp_engine_sysvar_mcp_panel_edit_and_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("canx_xcp_e2e_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let a2l_path = dir.join("demo.a2l");
        std::fs::write(
            &a2l_path,
            r#"
ASAP2_VERSION 1 71
/begin PROJECT Demo ""
  /begin MODULE INV_Demo ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin IF_DATA XCP
      /begin XCP_ON_CAN CAN_ID_MASTER 0x620 CAN_ID_SLAVE 0x621 /end XCP_ON_CAN
    /end IF_DATA
    /begin RECORD_LAYOUT RL_F32 FNC_VALUES 1 FLOAT32_IEEE ROW_DIR DIRECT /end RECORD_LAYOUT
    /begin MEASUREMENT MotorSpd "Speed" SWORD NO_COMPU_METHOD 0 0 -10000 10000 ECU_ADDRESS 0x70001000 /end MEASUREMENT
    /begin CHARACTERISTIC IqLimit_C "Current limit" VALUE 0x80020000 RL_F32 0 NO_COMPU_METHOD 0 500 /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#,
        )
        .unwrap();

        let mut hex = canx_xcp::HexImage::new();
        hex.write_bytes(0x8002_0000, &150.0f32.to_le_bytes());
        let hex_path = dir.join("demo.hex");
        hex.write_intel_hex(&hex_path).unwrap();

        let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("python");
        let eng = CanxEngine::new(dir.clone(), sdk);

        // 1. Add Live Bus, Replay Bus, and XCP Master node
        eng.update_node(TopologyNode {
            id: "bus_live".into(),
            name: "Live_CAN".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CanBus(CanBusConfig {
                mode: BusMode::Live,
                ..Default::default()
            }),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "bus_rep".into(),
            name: "Replay_CAN".into(),
            position: NodePosition { x: 0.0, y: 200.0 },
            kind: NodeKind::CanBus(CanBusConfig {
                mode: BusMode::Replay,
                ..Default::default()
            }),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "xcp_1".into(),
            name: "INV_XCP".into(),
            position: NodePosition { x: 100.0, y: 0.0 },
            kind: NodeKind::XcpMaster(XcpMasterConfig::default()),
        })
        .unwrap();

        // Replay bus MUST reject XCP Master; Live bus MUST accept it
        assert!(eng
            .add_edge(TopologyEdge {
                id: "e_bad".into(),
                source: "xcp_1".into(),
                source_handle: None,
                target: "bus_rep".into(),
                target_handle: None,
                bus_tap_ratio: None,
            })
            .is_err());
        eng.add_edge(TopologyEdge {
            id: "e_ok".into(),
            source: "xcp_1".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();

        // 2. Load A2L + HEX via MCP xcp_configure and verify CAN IDs auto-extracted from A2L
        let st_val = eng
            .xcp_mcp_dispatch(
                "xcp_configure",
                json!({
                    "node_id": "xcp_1",
                    "a2l_path": a2l_path.to_string_lossy(),
                    "hex_path": hex_path.to_string_lossy(),
                }),
                false,
            )
            .await
            .unwrap();
        assert_eq!(st_val["hex_loaded"], true);
        let (_, cfg) = eng.find_xcp_node("xcp_1").unwrap();
        assert_eq!(cfg.protocol.master_can_id, 0x620);
        assert_eq!(cfg.protocol.slave_can_id, 0x621);

        // 3. Edit Experiment Panel via MCP (add measure, calibration, scope, then auto_layout)
        let panel = eng
            .xcp_mcp_dispatch(
                "xcp_panel_edit",
                json!({
                    "node_id": "xcp_1",
                    "action": "add_window",
                    "kind": "measure",
                    "title": "Measure Window [1]",
                    "symbols": ["MotorSpd"]
                }),
                false,
            )
            .await
            .unwrap();
        assert_eq!(panel["windows"].as_array().unwrap().len(), 1);

        eng.xcp_mcp_dispatch(
            "xcp_panel_edit",
            json!({
                "node_id": "xcp_1",
                "action": "add_window",
                "kind": "calibration",
                "title": "Calibration Window [1]",
                "symbols": ["IqLimit_C"]
            }),
            false,
        )
        .await
        .unwrap();

        let laid_out = eng
            .xcp_mcp_dispatch(
                "xcp_panel_edit",
                json!({ "node_id": "xcp_1", "action": "auto_layout" }),
                false,
            )
            .await
            .unwrap();
        assert_eq!(laid_out["windows"].as_array().unwrap().len(), 2);

        // 4. Bind Measurement & Characteristic to global SysVars via MCP and verify external SysVar write updates WP HEX!
        eng.xcp_mcp_dispatch(
            "xcp_sysvar_bind",
            json!({
                "node_id": "xcp_1",
                "symbol": "IqLimit_C",
                "symbol_kind": "characteristic",
                "sysvar_name": "XCP::INV::IqLimit_C"
            }),
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            eng.sysvars.get("XCP::INV::IqLimit_C"),
            Some(SysVarValue::Float(150.0))
        );

        // External module modifies bound Characteristic SysVar -> triggers XCP write into Working HEX
        eng.handle_external_sysvar_for_xcp("XCP::INV::IqLimit_C", &SysVarValue::Float(220.0), "python")
            .await;
        let read_back = eng.xcp_read_characteristic("xcp_1", "IqLimit_C").await.unwrap();
        match read_back {
            CharacteristicValue::Scalar { physical, .. } => assert!((physical - 220.0).abs() < 1e-4),
            _ => panic!("expected scalar"),
        }

        // 5. Export & re-import XCP config bundle
        let export_path = dir.join("export.xcpcfg.json");
        eng.xcp_mcp_dispatch(
            "xcp_config_export",
            json!({ "node_id": "xcp_1", "output_path": export_path.to_string_lossy() }),
            false,
        )
        .await
        .unwrap();
        assert!(export_path.exists());

        // Delete SysVar via MCP unbind -> verify removed from global SysVarStore
        eng.xcp_mcp_dispatch(
            "xcp_sysvar_unbind",
            json!({ "node_id": "xcp_1", "sysvar_name": "XCP::INV::IqLimit_C" }),
            false,
        )
        .await
        .unwrap();
        assert!(eng.sysvars.get("XCP::INV::IqLimit_C").is_none());

        // Re-import config -> restores windows AND recreates the XCP SysVar!
        let imp = eng
            .xcp_mcp_dispatch(
                "xcp_config_import",
                json!({ "node_id": "xcp_1", "input_path": export_path.to_string_lossy(), "mode": "replace" }),
                false,
            )
            .await
            .unwrap();
        assert_eq!(imp["imported_windows"], 2);
        assert_eq!(imp["imported_sysvars"], 1);
        assert!(eng.sysvars.get("XCP::INV::IqLimit_C").is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_xcp_a2l_variant_switch_decoupled_from_can_bus_fd_and_timing() {
        let dir = std::env::temp_dir().join(format!("canx_xcp_var_bus_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let a2l_path = dir.join("multi.a2l");
        std::fs::write(
            &a2l_path,
            r#"
ASAP2_VERSION 1 71
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin IF_DATA XCP
      /begin PROTOCOL_LAYER 0x0100 0x07D0 0x2710 0 0 0 0 0 8 8 BYTE_ORDER_MSB_LAST ADDRESS_GRANULARITY_BYTE /end PROTOCOL_LAYER
      /begin XCP_ON_CAN
        CAN_ID_MASTER 0x6B0
        CAN_ID_SLAVE 0x6B1
        TRANSPORT_LAYER_INSTANCE "CAN1"
        BAUDRATE 250000
        SAMPLE_POINT 85
      /end XCP_ON_CAN
      /begin XCP_ON_CAN
        CAN_ID_MASTER 0x400006B2
        CAN_ID_SLAVE 0x400006B3
        TRANSPORT_LAYER_INSTANCE "CAN1_FD"
        /begin CAN_FD
          MAX_DLC 64
          CAN_FD_DATA_TRANSFER_BAUDRATE 5000000
          SAMPLE_POINT 70
        /end CAN_FD
      /end XCP_ON_CAN
    /end IF_DATA
    /begin MEASUREMENT sigA "" UWORD NO_COMPU_METHOD 0 0 0 100 ECU_ADDRESS 0x1000 /end MEASUREMENT
  /end MODULE
/end PROJECT
"#,
        )
        .unwrap();

        let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("python");
        let eng = CanxEngine::new(dir.clone(), sdk);

        // Configure Live CAN Bus with standard CanX defaults: FD=true, 500k/2M, SP 80/75, SJW 1
        eng.update_node(TopologyNode {
            id: "bus_live".into(),
            name: "Live_CAN".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CanBus(CanBusConfig::default()),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "xcp_1".into(),
            name: "XCP_1".into(),
            position: NodePosition { x: 100.0, y: 0.0 },
            kind: NodeKind::XcpMaster(XcpMasterConfig::default()),
        })
        .unwrap();
        eng.add_edge(TopologyEdge {
            id: "e1".into(),
            source: "xcp_1".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();

        // 1. Load multi-variant A2L -> auto-applies Variant 0 (CAN1 classic)
        let summary = eng
            .xcp_load_a2l("xcp_1", &a2l_path.to_string_lossy(), true)
            .unwrap();
        assert_eq!(summary.can_variants.len(), 2);
        let (_, cfg0) = eng.find_xcp_node("xcp_1").unwrap();
        assert_eq!(cfg0.selected_variant_index, Some(0));
        assert_eq!(cfg0.selected_variant_name.as_deref(), Some("CAN1"));
        assert_eq!(cfg0.protocol.master_can_id, 0x6B0);
        assert_eq!(cfg0.protocol.slave_can_id, 0x6B1);
        assert!(!cfg0.protocol.is_extended);
        assert!(!cfg0.protocol.is_fd);
        assert!(!cfg0.protocol.brs);
        assert_eq!(cfg0.protocol.max_cto, 8);

        // CAN bus FD & timing MUST remain untouched!
        {
            let proj = eng.project.read();
            let bus = proj.nodes.iter().find(|n| n.id == "bus_live").unwrap();
            let NodeKind::CanBus(bcfg) = &bus.kind else {
                panic!("expected CanBus");
            };
            assert!(bcfg.is_fd, "Selecting classic XCP must NOT alter CAN bus is_fd");
            assert_eq!(bcfg.bitrate, 500_000);
            assert_eq!(bcfg.data_bitrate, 2_000_000);
            assert_eq!(bcfg.sample_point, 80.0);
            assert_eq!(bcfg.data_sample_point, 75.0);
            assert_eq!(bcfg.sjw, 1);
        }

        // 2. Switch to Variant 1 (CAN1_FD) -> applies full FD config & updates session cache
        let st1 = eng.xcp_select_a2l_variant("xcp_1", 1).unwrap();
        let (_, cfg1) = eng.find_xcp_node("xcp_1").unwrap();
        assert_eq!(cfg1.selected_variant_index, Some(1));
        assert_eq!(cfg1.selected_variant_name.as_deref(), Some("CAN1_FD"));
        assert_eq!(cfg1.protocol.master_can_id, 0x6B2);
        assert_eq!(cfg1.protocol.slave_can_id, 0x6B3);
        assert!(!cfg1.protocol.is_extended);
        assert!(cfg1.protocol.is_fd);
        assert!(cfg1.protocol.brs);
        assert_eq!(cfg1.protocol.max_cto, 64);
        assert_eq!(cfg1.protocol.max_dto, 64);
        assert_eq!(
            st1.a2l.as_ref().unwrap().xcp_params.as_ref().unwrap().master_can_id,
            Some(0x6B2)
        );

        // 3. Switch back to Variant 0 (CAN1 classic) -> clears is_fd, brs, max_cto back to 8!
        let st0 = eng.xcp_select_a2l_variant("xcp_1", 0).unwrap();
        let (_, cfg_back) = eng.find_xcp_node("xcp_1").unwrap();
        assert!(!cfg_back.protocol.is_fd);
        assert!(!cfg_back.protocol.brs);
        assert_eq!(cfg_back.protocol.max_cto, 8);
        assert_eq!(cfg_back.protocol.master_can_id, 0x6B0);
        assert_eq!(
            st0.a2l.as_ref().unwrap().xcp_params.as_ref().unwrap().is_fd,
            false
        );

        // CAN bus timing still untouched after all switches!
        {
            let proj = eng.project.read();
            let bus = proj.nodes.iter().find(|n| n.id == "bus_live").unwrap();
            let NodeKind::CanBus(bcfg) = &bus.kind else {
                panic!("expected CanBus");
            };
            assert!(bcfg.is_fd);
            assert_eq!(bcfg.bitrate, 500_000);
            assert_eq!(bcfg.data_bitrate, 2_000_000);
            assert_eq!(bcfg.sample_point, 80.0);
            assert_eq!(bcfg.data_sample_point, 75.0);
            assert_eq!(bcfg.sjw, 1);
        }

        // 4. Disabled XCP Master rejects xcp_connect cleanly
        eng.set_nodes_enabled(&["xcp_1".into()], false).await.unwrap();
        let dis_err = eng.xcp_connect("xcp_1").await.unwrap_err();
        assert!(dis_err.contains("停用"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_xcp_edit_panel_async_live_reconfigures_daq_and_polling() {
        use canx_xcp::{
            decode_u32, CMD_ALLOC_DAQ, CMD_ALLOC_ODT, CMD_ALLOC_ODT_ENTRY, CMD_CONNECT,
            CMD_DISCONNECT, CMD_FREE_DAQ, CMD_GET_STATUS, CMD_SET_DAQ_LIST_MODE, CMD_SET_DAQ_PTR,
            CMD_SET_MTA, CMD_SHORT_UPLOAD, CMD_START_STOP_DAQ_LIST, CMD_START_STOP_SYNCH,
            CMD_UPLOAD, CMD_WRITE_DAQ, PID_ERR, PID_RES, RES_DAQ,
        };
        use std::sync::Mutex;

        let dir = std::env::temp_dir().join(format!("canx_xcp_r2_eng_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let a2l_path = dir.join("r2.a2l");
        std::fs::write(
            &a2l_path,
            r#"
ASAP2_VERSION 1 71
/begin PROJECT Demo ""
  /begin MODULE ECU ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin IF_DATA XCP
      /begin XCP_ON_CAN CAN_ID_MASTER 0x620 CAN_ID_SLAVE 0x621 /end XCP_ON_CAN
    /end IF_DATA
    /begin MEASUREMENT sigA "" UWORD NO_COMPU_METHOD 0 0 0 65535 ECU_ADDRESS 0x70001000 /end MEASUREMENT
    /begin MEASUREMENT sigB "" UWORD NO_COMPU_METHOD 0 0 0 65535 ECU_ADDRESS 0x70001002 /end MEASUREMENT
  /end MODULE
/end PROJECT
"#,
        )
        .unwrap();

        let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("python");
        let eng = CanxEngine::new(dir.clone(), sdk);

        eng.update_node(TopologyNode {
            id: "bus_live".into(),
            name: "Live_CAN".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CanBus(CanBusConfig {
                mode: BusMode::Live,
                is_fd: false,
                ..Default::default()
            }),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "xcp_1".into(),
            name: "XCP_1".into(),
            position: NodePosition { x: 100.0, y: 0.0 },
            kind: NodeKind::XcpMaster(XcpMasterConfig::default()),
        })
        .unwrap();
        eng.add_edge(TopologyEdge {
            id: "e1".into(),
            source: "xcp_1".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();

        eng.xcp_load_a2l("xcp_1", &a2l_path.to_string_lossy(), true)
            .unwrap();
        eng.update_xcp_node_config("xcp_1", |c| {
            c.protocol.timeout_ms = 400;
            c.protocol.max_retries = 0;
            c.protocol.auto_check_consistency_on_connect = false;
            c.protocol.acquisition_mode = XcpAcquisitionMode::Daq;
        })
        .unwrap();

        let sess = eng.ensure_xcp_session("xcp_1").unwrap();
        let daq_addrs = Arc::new(Mutex::new(Vec::<u32>::new()));
        let daq_addrs_bg = daq_addrs.clone();
        let eng_bg = eng.clone();
        let sess_bg = sess.clone();
        let stop_bg = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg_task = stop_bg.clone();

        let responder = tokio::spawn(async move {
            let mut rx = eng_bg.trace_events.subscribe();
            let mut seen = 0usize;
            let mut mta = 0u32;
            while !stop_bg_task.load(Ordering::Relaxed) {
                let frames = eng_bg.trace.snapshot_frames(Some("bus_live"));
                while seen < frames.len() {
                    let f = &frames[seen];
                    seen += 1;
                    if !f.source.starts_with("xcp_master:") {
                        continue;
                    }
                    let cmd = f.data.first().copied().unwrap_or(0);
                    let resp = match cmd {
                        CMD_CONNECT => vec![PID_RES, RES_CAL_PAG | RES_DAQ, 0x00, 8, 8, 0, 1, 1],
                        CMD_DISCONNECT => vec![PID_RES],
                        CMD_GET_STATUS => vec![PID_RES, 0, 0, 0, 0, 0],
                        CMD_SET_MTA => {
                            mta = decode_u32(&f.data[4..8], canx_core::XcpByteOrder::Intel);
                            vec![PID_RES]
                        }
                        CMD_SHORT_UPLOAD => {
                            let addr = decode_u32(&f.data[4..8], canx_core::XcpByteOrder::Intel);
                            let val: u16 = if addr == 0x7000_1000 { 101 } else { 202 };
                            let b = val.to_le_bytes();
                            vec![PID_RES, b[0], b[1]]
                        }
                        CMD_UPLOAD => {
                            let val: u16 = if mta == 0x7000_1000 { 101 } else { 202 };
                            let b = val.to_le_bytes();
                            vec![PID_RES, b[0], b[1]]
                        }
                        CMD_FREE_DAQ => {
                            daq_addrs_bg.lock().unwrap().clear();
                            vec![PID_RES]
                        }
                        CMD_ALLOC_DAQ | CMD_ALLOC_ODT | CMD_ALLOC_ODT_ENTRY | CMD_SET_DAQ_PTR
                        | CMD_SET_DAQ_LIST_MODE | CMD_START_STOP_SYNCH => vec![PID_RES],
                        CMD_WRITE_DAQ => {
                            let addr = decode_u32(&f.data[4..8], canx_core::XcpByteOrder::Intel);
                            daq_addrs_bg.lock().unwrap().push(addr);
                            vec![PID_RES]
                        }
                        CMD_START_STOP_DAQ_LIST => vec![PID_RES, 0x00],
                        _ => vec![PID_ERR, 0x20],
                    };
                    let mut rx_frame = CanFrame::new_data("bus_live", 0x621, resp, false, false, "mock_ecu");
                    rx_frame.direction = canx_core::FrameDirection::Rx;
                    sess_bg.on_can_frame(&rx_frame);
                }
                let _ = tokio::time::timeout(std::time::Duration::from_millis(20), rx.recv()).await;
            }
        });

        // Connect and create Measure window with [sigA]
        eng.xcp_connect("xcp_1").await.unwrap();
        let panel = eng
            .xcp_edit_panel_async(
                "xcp_1",
                json!({
                    "action": "add_window",
                    "kind": "measure",
                    "window_id": "win_meas",
                    "symbols": ["sigA"]
                }),
            )
            .await
            .unwrap();
        assert_eq!(panel.windows[0].items.len(), 1);

        // Start DAQ while only sigA is present
        let st = eng.xcp_start_daq("xcp_1", None).await.unwrap();
        assert_eq!(st.state, XcpConnectionState::Measuring);
        assert_eq!(*daq_addrs.lock().unwrap(), vec![0x7000_1000]);

        // Live-add sigB via xcp_edit_panel_async while Measuring -> DAQ reconfigures automatically!
        eng.xcp_edit_panel_async(
            "xcp_1",
            json!({
                "action": "add_item",
                "window_id": "win_meas",
                "symbol": "sigB"
            }),
        )
        .await
        .unwrap();
        assert_eq!(*sess.state.read(), XcpConnectionState::Measuring);
        assert_eq!(*daq_addrs.lock().unwrap(), vec![0x7000_1000, 0x7000_1002]);

        // Feed DTO containing both sigA and sigB
        sess.on_can_frame(&CanFrame {
            timestamp_us: 5000,
            hw_timestamp_ns: None,
            bus_id: "bus_live".into(),
            channel: 1,
            id: 0x621,
            is_extended: false,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: 5,
            data: vec![0x00, 101, 0, 202, 0],
            direction: canx_core::FrameDirection::Rx,
            source: "mock_ecu".into(),
        });
        let vals = eng
            .xcp_get_live_values("xcp_1", Some(vec!["sigA".into(), "sigB".into()]))
            .unwrap();
        assert_eq!(vals.len(), 2);

        // Switch to Polling mode, remove sigB, restart, then live-add sigB via MCP xcp_panel_edit
        eng.xcp_stop_daq("xcp_1").await.unwrap();
        sess.live_values.write().clear();
        eng.update_xcp_node_config("xcp_1", |c| {
            c.protocol.acquisition_mode = XcpAcquisitionMode::Polling;
            c.protocol.polling_period_ms = 120;
        })
        .unwrap();
        eng.xcp_edit_panel_async(
            "xcp_1",
            json!({ "action": "remove_item", "window_id": "win_meas", "symbol": "sigB" }),
        )
        .await
        .unwrap();
        eng.xcp_start_daq("xcp_1", None).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            eng.xcp_get_live_values("xcp_1", Some(vec!["sigA".into()]))
                .unwrap()
                .len(),
            1
        );

        // Live-add sigB via xcp_mcp_dispatch("xcp_panel_edit") in Polling mode
        eng.xcp_mcp_dispatch(
            "xcp_panel_edit",
            json!({
                "node_id": "xcp_1",
                "action": "add_item",
                "window_id": "win_meas",
                "symbol": "sigB"
            }),
            false,
        )
        .await
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let poll_vals = eng
            .xcp_get_live_values("xcp_1", Some(vec!["sigA".into(), "sigB".into()]))
            .unwrap();
        assert_eq!(poll_vals.len(), 2);
        assert!((poll_vals[1].physical - 202.0).abs() < 1e-6);

        eng.xcp_stop_daq("xcp_1").await.unwrap();
        stop_bg.store(true, Ordering::Relaxed);
        let _ = responder.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_xcp_mcp_lock_gating_on_real_hardware_bus() {
        use canx_core::{CanChannelNodeConfig, ChannelMappingTarget, HardwareKind};

        let dir = std::env::temp_dir().join(format!("canx_xcp_r4_lock_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let a2l_path = dir.join("lock.a2l");
        std::fs::write(
            &a2l_path,
            r#"
ASAP2_VERSION 1 71
/begin PROJECT Demo ""
  /begin MODULE ECU ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin RECORD_LAYOUT RL_F32 FNC_VALUES 1 FLOAT32_IEEE ROW_DIR DIRECT /end RECORD_LAYOUT
    /begin CHARACTERISTIC Gain_C "Gain" VALUE 0x80020000 RL_F32 0 NO_COMPU_METHOD 0 500 /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#,
        )
        .unwrap();

        let mut hex = canx_xcp::HexImage::new();
        hex.write_bytes(0x8002_0000, &10.0f32.to_le_bytes());
        let hex_path = dir.join("lock.hex");
        hex.write_intel_hex(&hex_path).unwrap();

        let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("python");
        let eng = CanxEngine::new(dir.clone(), sdk);

        eng.update_node(TopologyNode {
            id: "bus_live".into(),
            name: "Real_CAN".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CanBus(CanBusConfig::default()),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "ch_real".into(),
            name: "VN1630_CH1".into(),
            position: NodePosition { x: 0.0, y: 100.0 },
            kind: NodeKind::CanChannel(CanChannelNodeConfig {
                mapping: ChannelMappingTarget {
                    driver_kind: HardwareKind::VectorVn1630,
                    device_serial: "VN1630-REAL-0001".into(),
                    hardware_channel: 1,
                    is_virtual: false,
                },
                ..Default::default()
            }),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "xcp_1".into(),
            name: "ECU_XCP".into(),
            position: NodePosition { x: 100.0, y: 0.0 },
            kind: NodeKind::XcpMaster(XcpMasterConfig::default()),
        })
        .unwrap();
        eng.add_edge(TopologyEdge {
            id: "e_ch".into(),
            source: "ch_real".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();
        eng.add_edge(TopologyEdge {
            id: "e_xcp".into(),
            source: "xcp_1".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();

        eng.xcp_load_a2l("xcp_1", &a2l_path.to_string_lossy(), false)
            .unwrap();
        eng.xcp_load_hex("xcp_1", &hex_path.to_string_lossy())
            .unwrap();

        // When locked (allow_real_hw = false), all XCP write/control endpoints MUST reject with unlock prompt
        let err_write = eng
            .xcp_mcp_dispatch(
                "xcp_write_characteristic",
                json!({ "node_id": "xcp_1", "symbol": "Gain_C", "value": 42.0 }),
                false,
            )
            .await
            .unwrap_err();
        assert!(err_write.contains("MCP 锁"));
        assert!(err_write.contains("解锁"));

        let err_sync = eng
            .xcp_mcp_dispatch(
                "xcp_sync_calibration",
                json!({ "node_id": "xcp_1", "direction": "hex_to_ecu" }),
                false,
            )
            .await
            .unwrap_err();
        assert!(err_sync.contains("MCP 锁"));
        assert!(err_sync.contains("解锁"));

        let err_cto_write = eng
            .xcp_mcp_dispatch(
                "xcp_raw_cto",
                json!({ "node_id": "xcp_1", "bytes": [0xF0, 0x01, 0x55] }),
                false,
            )
            .await
            .unwrap_err();
        assert!(err_cto_write.contains("MCP 锁"));

        let err_cto_any = eng
            .xcp_mcp_dispatch(
                "xcp_raw_cto",
                json!({ "node_id": "xcp_1", "bytes": [0xFD] }),
                false,
            )
            .await
            .unwrap_err();
        assert!(err_cto_any.contains("MCP 锁"));
        assert!(err_cto_any.contains("解锁"));

        // Read-only endpoints remain allowed while locked
        assert!(eng
            .xcp_mcp_dispatch(
                "xcp_read_characteristic",
                json!({ "node_id": "xcp_1", "symbol": "Gain_C" }),
                false,
            )
            .await
            .is_ok());

        // When unlocked (allow_real_hw = true), xcp_write_characteristic is allowed (not blocked by MCP lock)
        let res_unlocked = eng
            .xcp_mcp_dispatch(
                "xcp_write_characteristic",
                json!({ "node_id": "xcp_1", "symbol": "Gain_C", "value": 42.0 }),
                true,
            )
            .await
            .unwrap();
        assert!((res_unlocked["physical"].as_f64().unwrap() - 42.0).abs() < 1e-4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_handle_external_sysvar_for_xcp_respects_mcp_lock_on_real_hw() {
        use canx_core::{CanChannelNodeConfig, ChannelMappingTarget, HardwareKind};

        let dir = std::env::temp_dir().join(format!("canx_xcp_r4_sv_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let a2l_path = dir.join("sv_lock.a2l");
        std::fs::write(
            &a2l_path,
            r#"
ASAP2_VERSION 1 71
/begin PROJECT Demo ""
  /begin MODULE ECU ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin RECORD_LAYOUT RL_F32 FNC_VALUES 1 FLOAT32_IEEE ROW_DIR DIRECT /end RECORD_LAYOUT
    /begin CHARACTERISTIC Gain_C "Gain" VALUE 0x80020000 RL_F32 0 NO_COMPU_METHOD 0 500 /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#,
        )
        .unwrap();

        let mut hex = canx_xcp::HexImage::new();
        hex.write_bytes(0x8002_0000, &10.0f32.to_le_bytes());
        let hex_path = dir.join("sv_lock.hex");
        hex.write_intel_hex(&hex_path).unwrap();

        let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("python");
        let eng = CanxEngine::new(dir.clone(), sdk);

        eng.update_node(TopologyNode {
            id: "bus_live".into(),
            name: "Real_CAN".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CanBus(CanBusConfig::default()),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "ch_real".into(),
            name: "VN1630_CH1".into(),
            position: NodePosition { x: 0.0, y: 100.0 },
            kind: NodeKind::CanChannel(CanChannelNodeConfig {
                mapping: ChannelMappingTarget {
                    driver_kind: HardwareKind::VectorVn1630,
                    device_serial: "VN1630-REAL-0001".into(),
                    hardware_channel: 1,
                    is_virtual: false,
                },
                ..Default::default()
            }),
        })
        .unwrap();
        eng.update_node(TopologyNode {
            id: "xcp_1".into(),
            name: "ECU_XCP".into(),
            position: NodePosition { x: 100.0, y: 0.0 },
            kind: NodeKind::XcpMaster(XcpMasterConfig::default()),
        })
        .unwrap();
        eng.add_edge(TopologyEdge {
            id: "e_ch".into(),
            source: "ch_real".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();
        eng.add_edge(TopologyEdge {
            id: "e_xcp".into(),
            source: "xcp_1".into(),
            source_handle: None,
            target: "bus_live".into(),
            target_handle: None,
            bus_tap_ratio: None,
        })
        .unwrap();

        eng.xcp_load_a2l("xcp_1", &a2l_path.to_string_lossy(), false)
            .unwrap();
        eng.xcp_load_hex("xcp_1", &hex_path.to_string_lossy())
            .unwrap();
        eng.xcp_bind_sysvar(
            "xcp_1",
            "Gain_C",
            Some(XcpSymbolKind::Characteristic),
            Some("XCP::ECU::Gain_C".to_string()),
            None,
        )
        .unwrap();

        // 1. Locked (safe_mode_unlocked = false) + source = "mcp" -> MUST skip writing
        eng.safe_mode_unlocked.store(false, Ordering::Relaxed);
        eng.handle_external_sysvar_for_xcp("XCP::ECU::Gain_C", &SysVarValue::Float(55.0), "mcp")
            .await;

        let val_after_locked = eng.xcp_read_characteristic("xcp_1", "Gain_C").await.unwrap();
        match val_after_locked {
            CharacteristicValue::Scalar { physical, .. } => {
                assert!(
                    (physical - 10.0).abs() < 1e-4,
                    "Expected Gain_C to remain 10.0 when MCP-locked, got {}",
                    physical
                );
            }
            _ => panic!("expected scalar"),
        }
        let logs = eng.recent_logs(20);
        assert!(logs
            .iter()
            .any(|l| l.node_id == "xcp_1" && l.message.contains("sysvar_set (XCP calibration)")));

        // 2. Unlocked (safe_mode_unlocked = true) + source = "mcp" -> writes 55.0
        eng.safe_mode_unlocked.store(true, Ordering::Relaxed);
        eng.handle_external_sysvar_for_xcp("XCP::ECU::Gain_C", &SysVarValue::Float(55.0), "mcp")
            .await;

        let val_after_unlocked = eng.xcp_read_characteristic("xcp_1", "Gain_C").await.unwrap();
        match val_after_unlocked {
            CharacteristicValue::Scalar { physical, .. } => {
                assert!(
                    (physical - 55.0).abs() < 1e-4,
                    "Expected Gain_C to update to 55.0 when MCP-unlocked, got {}",
                    physical
                );
            }
            _ => panic!("expected scalar"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
