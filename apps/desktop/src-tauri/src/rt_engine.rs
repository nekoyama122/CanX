//! CanxEngine <-> canx-rt integration: synchronous RtHostBridge,
//! Python RtCommand dispatcher, Tauri/MCP RT command handlers, Safe Mode gating,
//! and starter `.rhai` ECU node templates.

use crate::engine::CanxEngine;
use crate::xcp_engine::mcp_lock_blocked_message;
use canx_core::{BusMode, CanFrame, NodeKind, SysVarValue};
use canx_rt::{
    monotonic_ns, CycleMonitorConfig, CyclicFault, CyclicPayload, CyclicTaskConfig,
    CyclicTaskUpdate, IsoTpConfig, LatencyMonitorConfig, RealtimeManager, RtCleanupReport,
    RtHostBridge, RtStatusSnapshot, TriggerAction, TriggerRuleConfig,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

/// Synchronous host bridge linking `canx-rt` back into `CanxEngine` without `Arc` cycles,
/// `.await`, or `tokio::sync::Mutex`.
pub struct EngineRtBridge {
    engine: Weak<CanxEngine>,
}

impl EngineRtBridge {
    pub fn new(engine: Weak<CanxEngine>) -> Arc<Self> {
        Arc::new(Self { engine })
    }
}

impl RtHostBridge for EngineRtBridge {
    fn send_frame(&self, frame: CanFrame) -> Result<(), String> {
        let Some(eng) = self.engine.upgrade() else {
            return Err("CanxEngine unavailable".to_string());
        };
        eng.route_live_frame_sync(frame, None)?;
        let _ = eng.trace_events.send(());
        Ok(())
    }

    fn encode_signal(
        &self,
        bus_id: &str,
        message: &str,
        signals: &HashMap<String, f64>,
    ) -> Result<(u32, bool, bool, Vec<u8>), String> {
        let Some(eng) = self.engine.upgrade() else {
            return Err("CanxEngine unavailable".to_string());
        };
        let dbcs = eng.bus_dbcs.read();
        let db = dbcs
            .get(bus_id)
            .ok_or_else(|| format!("No DBC loaded on bus '{}'", bus_id))?;
        db.encode_frame(message, signals).map_err(|e| e.to_string())
    }

    fn decode_frame(
        &self,
        bus_id: &str,
        id: u32,
        data: &[u8],
    ) -> Option<(String, HashMap<String, f64>)> {
        let eng = self.engine.upgrade()?;
        let dbcs = eng.bus_dbcs.read();
        let db = dbcs.get(bus_id)?;
        let dec = db.decode_frame(id, data)?;
        let map = dec
            .signals
            .into_iter()
            .map(|s| (s.name, s.physical_value))
            .collect();
        Some((dec.message_name, map))
    }

    fn sysvar_get(&self, name: &str) -> Option<SysVarValue> {
        self.engine.upgrade()?.sysvars.get(name)
    }

    fn sysvar_set(&self, name: &str, value: SysVarValue, source: &str) {
        if let Some(eng) = self.engine.upgrade() {
            eng.sysvars.set(name, value, eng.now_us(), source);
        }
    }

    fn now_us(&self) -> u64 {
        self.engine.upgrade().map(|e| e.now_us()).unwrap_or(0)
    }

    fn now_ns(&self) -> u64 {
        monotonic_ns()
    }

    fn push_log(&self, node_id: &str, level: &str, message: String) {
        if let Some(eng) = self.engine.upgrade() {
            eng.push_log(node_id, level, message);
        }
    }

    fn is_bus_real_hardware(&self, bus_id: &str) -> bool {
        self.engine
            .upgrade()
            .map(|e| e.project.read().bus_has_real_hardware(bus_id))
            .unwrap_or(false)
    }

    fn is_safe_mode_unlocked(&self) -> bool {
        self.engine
            .upgrade()
            .map(|e| e.safe_mode_unlocked.load(Ordering::Relaxed))
            .unwrap_or(false)
    }

    fn validate_owner_bus(&self, owner_id: &str, bus_id: &str) -> Result<(), String> {
        let Some(eng) = self.engine.upgrade() else {
            return Err("CanxEngine unavailable".to_string());
        };
        if bus_id.trim().is_empty() {
            return Err("Target bus_id cannot be empty".to_string());
        }

        let proj = eng.project.read();
        let bus_node = proj
            .nodes
            .iter()
            .find(|n| n.id == bus_id)
            .ok_or_else(|| format!("CAN 总线 '{}' 不存在", bus_id))?;

        match &bus_node.kind {
            NodeKind::CanBus(cfg) => {
                if !cfg.enabled {
                    return Err(format!("CAN 总线 '{}' 已停用，禁止操作", bus_node.name));
                }
                if cfg.mode == BusMode::Replay {
                    return Err(format!(
                        "CAN 总线 '{}' 为独立回放总线 (Replay)，禁止实时发送/触发",
                        bus_node.name
                    ));
                }
            }
            _ => return Err(format!("节点 '{}' 不是 CAN 总线", bus_id)),
        }

        if let Some(node_id) = owner_id.strip_prefix("node:") {
            let owner_node = proj
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .ok_or_else(|| format!("节点 '{}' 不存在，已拦截 RT 操作", node_id))?;
            if !owner_node.is_enabled() {
                return Err(format!(
                    "节点 '{}' ({}) 已停用，已拦截总线 '{}' 上的 RT 操作",
                    owner_node.name, node_id, bus_id
                ));
            }
            if !proj.connected_buses(node_id).iter().any(|b| b == bus_id) {
                return Err(format!(
                    "节点 '{}' ({}) 未连接到 CAN 总线 '{}'，已拦截 RT 操作",
                    owner_node.name, node_id, bus_id
                ));
            }
        } else if let Some(run_id) = owner_id.strip_prefix("auto:") {
            let auto_node_id = eng
                .active_run_by_node
                .read()
                .iter()
                .find(|(_, rid)| rid.as_str() == run_id)
                .map(|(nid, _)| nid.clone());
            if let Some(nid) = auto_node_id {
                let owner_node = proj
                    .nodes
                    .iter()
                    .find(|n| n.id == nid)
                    .ok_or_else(|| format!("测试节点 '{}' 不存在，已拦截 RT 操作", nid))?;
                if !owner_node.is_enabled() {
                    return Err(format!(
                        "测试节点 '{}' ({}) 已停用，已拦截总线 '{}' 上的 RT 操作",
                        owner_node.name, nid, bus_id
                    ));
                }
                if !proj.connected_buses(&nid).iter().any(|b| b == bus_id) {
                    return Err(format!(
                        "测试节点 '{}' ({}) 未连接到 CAN 总线 '{}'，已拦截 RT 操作",
                        owner_node.name, nid, bus_id
                    ));
                }
            }
        }

        Ok(())
    }
}

pub fn default_ecu_node_rhai(name: &str) -> String {
    format!(
        r#"// CanX Real-Time ECU Node (Rhai GC-Free): {name}
// Available native functions:
//   rt_tx_frame(bus_id, can_id, data) / rt_tx_frame(bus_id, can_id, data, is_extended, is_fd)
//   rt_tx_signal(bus_id, message, #{{ Sig: val }})
//   rt_pack(data_or_len, start_bit, length, is_motorola, raw_val)
//   rt_unpack_sig(data, start_bit, length, is_motorola, is_signed)
//   rt_crc8_sae_j1850(data) / rt_crc8_autosar_2f(data) / rt_crc16_ccitt(data) / rt_xor_checksum(data)
//   rt_set_bits(val_or_arr, start_bit, len, bits) / rt_get_bits(val_or_arr, start_bit, len)
//   rt_set_timer(name, period_ms, fn_name) / rt_cancel_timer(name)
//   rt_now_us() / rt_sysvar_get(name) / rt_sysvar_set(name, value)
//   rt_log_info(msg) / rt_log_warn(msg) / rt_log_error(msg)

let counter = 0;

fn on_start() {{
    rt_log_info("Rhai RT ECU '{name}' started");
    // rt_set_timer("tick_10ms", 10, "on_tick");
}}

fn on_tick() {{
    counter = (counter + 1) & 0xFF;
    // rt_tx_frame("bus_pt", 0x300, [counter, 0x01, 0x02, 0x03, 0x00, 0x00, 0x00, 0x00]);
}}

fn on_message(frame) {{
    // Example: inspect frame.id, frame.bus_id, frame.data, frame.signals, frame.hw_timestamp_ns
}}

fn on_sysvar_change(name, value) {{
}}

fn on_stop() {{
    rt_log_info("Rhai RT ECU '{name}' stopped");
}}
"#
    )
}

impl CanxEngine {
    pub fn rt_mgr(&self) -> Result<Arc<RealtimeManager>, String> {
        self.rt_manager
            .read()
            .clone()
            .ok_or_else(|| "RealtimeManager 尚未初始化".to_string())
    }

    pub fn emit_rt_updated(&self) {
        let _ = self.rt_events.send(());
    }

    pub fn rt_get_status(&self) -> RtStatusSnapshot {
        self.rt_manager
            .read()
            .as_ref()
            .map(|m| m.status_snapshot())
            .unwrap_or_default()
    }

    /// JSON snapshot enriched with UI-friendly node names and `op_count` / `timer_count` aliases.
    pub fn rt_get_status_json(&self) -> Value {
        let snap = self.rt_get_status();
        let mut val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
        let names: HashMap<String, String> = {
            let proj = self.project.read();
            proj.nodes
                .iter()
                .map(|n| (n.id.clone(), n.name.clone()))
                .collect()
        };
        if let Some(arr) = val.get_mut("rhai_nodes").and_then(|v| v.as_array_mut()) {
            for item in arr {
                if let Some(obj) = item.as_object_mut() {
                    if let Some(nid) = obj.get("node_id").and_then(|v| v.as_str()) {
                        if let Some(name) = names.get(nid) {
                            obj.insert("name".to_string(), json!(name));
                        }
                    }
                    if let Some(cc) = obj.get("call_count").cloned() {
                        obj.entry("op_count".to_string()).or_insert(cc);
                    }
                    if let Some(tc) = obj.get("active_timers").cloned() {
                        obj.entry("timer_count".to_string()).or_insert(tc);
                    }
                }
            }
        }
        val
    }

    fn validate_trigger_buses(&self, mgr: &RealtimeManager, rule: &TriggerRuleConfig) -> Result<(), String> {
        if let Some(ref b) = rule.condition.bus_id {
            mgr.bridge().validate_owner_bus(&rule.owner_id, b)?;
        }
        match &rule.action {
            TriggerAction::SendFrame { bus_id, .. } | TriggerAction::SendSignal { bus_id, .. } => {
                if let Some(target_bus) = bus_id.as_ref().or(rule.condition.bus_id.as_ref()) {
                    mgr.bridge().validate_owner_bus(&rule.owner_id, target_bus)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn rt_start_cyclic(&self, config: CyclicTaskConfig) -> Result<String, String> {
        let mgr = self.rt_mgr()?;
        let id = mgr.start_cyclic(config)?;
        self.emit_rt_updated();
        Ok(id)
    }

    pub fn rt_update_cyclic(&self, task_id: &str, update: CyclicTaskUpdate) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        mgr.update_cyclic(task_id, update)?;
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_inject_cyclic_fault(&self, task_id: &str, fault: CyclicFault) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        mgr.inject_cyclic_fault(task_id, fault)?;
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_pause_cyclic(&self, task_id: &str) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        mgr.pause_cyclic(task_id)?;
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_resume_cyclic(&self, task_id: &str) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        mgr.resume_cyclic(task_id)?;
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_stop_cyclic(&self, task_id: &str) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        if !mgr.stop_cyclic(task_id) {
            return Err(format!("Cyclic task '{}' not found", task_id));
        }
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_add_trigger(&self, rule: TriggerRuleConfig) -> Result<String, String> {
        let mgr = self.rt_mgr()?;
        self.validate_trigger_buses(&mgr, &rule)?;
        let id = mgr.add_trigger(rule)?;
        self.emit_rt_updated();
        Ok(id)
    }

    pub fn rt_remove_trigger(&self, trigger_id: &str) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        if !mgr.remove_trigger(trigger_id) {
            return Err(format!("Trigger '{}' not found", trigger_id));
        }
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_add_cycle_monitor(&self, config: CycleMonitorConfig) -> Result<String, String> {
        let mgr = self.rt_mgr()?;
        mgr.bridge()
            .validate_owner_bus(&config.owner_id, &config.bus_id)?;
        let id = mgr.add_cycle_monitor(config)?;
        self.emit_rt_updated();
        Ok(id)
    }

    pub fn rt_add_latency_monitor(&self, config: LatencyMonitorConfig) -> Result<String, String> {
        let mgr = self.rt_mgr()?;
        mgr.bridge()
            .validate_owner_bus(&config.owner_id, &config.req_bus_id)?;
        mgr.bridge()
            .validate_owner_bus(&config.owner_id, &config.resp_bus_id)?;
        let id = mgr.add_latency_monitor(config)?;
        self.emit_rt_updated();
        Ok(id)
    }

    pub fn rt_remove_monitor(&self, monitor_id: &str) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        if !mgr.remove_monitor(monitor_id) {
            return Err(format!("Monitor '{}' not found", monitor_id));
        }
        self.emit_rt_updated();
        Ok(())
    }

    pub fn rt_isotp_send(&self, config: IsoTpConfig, data: Vec<u8>) -> Result<(), String> {
        let mgr = self.rt_mgr()?;
        mgr.bridge()
            .validate_owner_bus(&config.owner_id, &config.bus_id)?;
        let res = mgr.isotp_send(config, &data);
        self.emit_rt_updated();
        res
    }

    pub fn rt_isotp_request(
        &self,
        config: IsoTpConfig,
        data: Vec<u8>,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, String> {
        let mgr = self.rt_mgr()?;
        mgr.bridge()
            .validate_owner_bus(&config.owner_id, &config.bus_id)?;
        let res = mgr.isotp_request(config, &data, timeout_ms.max(1));
        self.emit_rt_updated();
        res
    }

    pub fn rt_cleanup_owner(&self, owner_id: &str) -> RtCleanupReport {
        if let Some(mgr) = self.rt_manager.read().as_ref() {
            let report = mgr.cleanup_owner(owner_id);
            self.emit_rt_updated();
            report
        } else {
            RtCleanupReport {
                owner_id: owner_id.to_string(),
                ..Default::default()
            }
        }
    }

    /// Synchronous dispatcher for Python `PyToCoreMessage::RtCommand`.
    /// Callers MUST invoke blocking ops (`isotp.send`, `isotp.request`) inside `spawn_blocking`.
    pub fn rt_dispatch_py_command(
        &self,
        owner_id: &str,
        op: &str,
        mut params: Value,
    ) -> Result<Value, String> {
        let mgr = self.rt_mgr()?;
        match op {
            "cyclic.start" => {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let cfg: CyclicTaskConfig = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid cyclic.start params: {}", e))?;
                let id = self.rt_start_cyclic(cfg)?;
                Ok(json!({ "task_id": id }))
            }
            "cyclic.update" => {
                let task_id = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing task_id")?
                    .to_string();
                let upd: CyclicTaskUpdate = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid cyclic.update params: {}", e))?;
                self.rt_update_cyclic(&task_id, upd)?;
                Ok(json!({}))
            }
            "cyclic.inject_fault" => {
                let task_id = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing task_id")?;
                let fault_val = params
                    .get("fault")
                    .cloned()
                    .ok_or("Missing fault")?;
                let fault: CyclicFault = serde_json::from_value(fault_val)
                    .map_err(|e| format!("Invalid cyclic.inject_fault params: {}", e))?;
                self.rt_inject_cyclic_fault(task_id, fault)?;
                Ok(json!({}))
            }
            "cyclic.pause" => {
                let task_id = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing task_id")?;
                self.rt_pause_cyclic(task_id)?;
                Ok(json!({}))
            }
            "cyclic.resume" => {
                let task_id = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing task_id")?;
                self.rt_resume_cyclic(task_id)?;
                Ok(json!({}))
            }
            "cyclic.stop" => {
                let task_id = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing task_id")?;
                self.rt_stop_cyclic(task_id)?;
                Ok(json!({}))
            }
            "trigger.add" => {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let rule: TriggerRuleConfig = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid trigger.add params: {}", e))?;
                let id = self.rt_add_trigger(rule)?;
                Ok(json!({ "trigger_id": id }))
            }
            "trigger.stats" => {
                let trigger_id = params
                    .get("trigger_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing trigger_id")?;
                let stats = mgr
                    .trigger_stats()
                    .into_iter()
                    .find(|s| s.id == trigger_id)
                    .ok_or_else(|| format!("Trigger '{}' not found", trigger_id))?;
                serde_json::to_value(stats).map_err(|e| e.to_string())
            }
            "trigger.remove" => {
                let trigger_id = params
                    .get("trigger_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing trigger_id")?;
                self.rt_remove_trigger(trigger_id)?;
                Ok(json!({}))
            }
            "monitor.cycle" => {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let cfg: CycleMonitorConfig = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid monitor.cycle params: {}", e))?;
                let id = self.rt_add_cycle_monitor(cfg)?;
                Ok(json!({ "monitor_id": id }))
            }
            "monitor.cycle_stats" => {
                let monitor_id = params
                    .get("monitor_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing monitor_id")?;
                let stats = mgr
                    .cycle_monitor_stats()
                    .into_iter()
                    .find(|s| s.id == monitor_id)
                    .ok_or_else(|| format!("CycleMonitor '{}' not found", monitor_id))?;
                serde_json::to_value(stats).map_err(|e| e.to_string())
            }
            "monitor.latency" => {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let cfg: LatencyMonitorConfig = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid monitor.latency params: {}", e))?;
                let id = self.rt_add_latency_monitor(cfg)?;
                Ok(json!({ "monitor_id": id }))
            }
            "monitor.latency_stats" => {
                let monitor_id = params
                    .get("monitor_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing monitor_id")?;
                let stats = mgr
                    .latency_monitor_stats()
                    .into_iter()
                    .find(|s| s.id == monitor_id)
                    .ok_or_else(|| format!("LatencyMonitor '{}' not found", monitor_id))?;
                serde_json::to_value(stats).map_err(|e| e.to_string())
            }
            "monitor.remove" => {
                let monitor_id = params
                    .get("monitor_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing monitor_id")?;
                self.rt_remove_monitor(monitor_id)?;
                Ok(json!({}))
            }
            "isotp.send" => {
                let data: Vec<u8> = params
                    .get("data")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .ok_or("Missing or invalid isotp.send data")?;
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let cfg: IsoTpConfig = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid isotp.send params: {}", e))?;
                self.rt_isotp_send(cfg, data)?;
                Ok(json!({}))
            }
            "isotp.request" => {
                let data: Vec<u8> = params
                    .get("data")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .ok_or("Missing or invalid isotp.request data")?;
                let timeout_ms = params
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2000);
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let cfg: IsoTpConfig = serde_json::from_value(params)
                    .map_err(|e| format!("Invalid isotp.request params: {}", e))?;
                let resp = self.rt_isotp_request(cfg, data, timeout_ms)?;
                Ok(json!({ "payload": resp }))
            }
            other => Err(format!("Unknown RT command op: '{}'", other)),
        }
    }

    fn bus_has_real_hw_or_any(&self, bus_id: Option<&str>) -> bool {
        let proj = self.project.read();
        match bus_id {
            Some(bid) => proj.bus_has_real_hardware(bid),
            None => proj.nodes.iter().any(|n| {
                matches!(&n.kind, NodeKind::CanBus(_)) && proj.bus_has_real_hardware(&n.id)
            }),
        }
    }

    pub async fn rt_mcp_dispatch(
        self: &Arc<Self>,
        tool_name: &str,
        args: Value,
        allow_real_hw: bool,
    ) -> Result<Value, String> {
        match tool_name {
            "rt_status" => Ok(self.rt_get_status_json()),
            "rt_cyclic_control" => {
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing required 'action'")?;
                let owner_id = args
                    .get("owner_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("mcp")
                    .to_string();

                match action {
                    "start" => {
                        let bus_id = args
                            .get("bus_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'bus_id'")?
                            .to_string();
                        if self.bus_has_real_hw_or_any(Some(&bus_id)) && !allow_real_hw {
                            return Err(mcp_lock_blocked_message(&format!(
                                "rt_cyclic_control(start, bus={})",
                                bus_id
                            )));
                        }
                        let can_id = args
                            .get("can_id")
                            .and_then(|v| v.as_u64())
                            .ok_or("Missing required 'can_id'")?
                            as u32;
                        let period_us = if let Some(us) = args.get("period_us").and_then(|v| v.as_u64()) {
                            us.max(1)
                        } else if let Some(ms) = args.get("period_ms").and_then(|v| v.as_f64()) {
                            (ms * 1000.0).round().max(1.0) as u64
                        } else {
                            10_000
                        };
                        let payload: CyclicPayload = if let Some(p) = args.get("payload") {
                            serde_json::from_value(p.clone())
                                .map_err(|e| format!("Invalid payload: {}", e))?
                        } else if let (Some(msg), Some(sigs)) = (
                            args.get("message").and_then(|v| v.as_str()),
                            args.get("signals"),
                        ) {
                            let sig_map: HashMap<String, f64> = serde_json::from_value(sigs.clone())
                                .map_err(|e| format!("Invalid signals: {}", e))?;
                            CyclicPayload::Signals {
                                message: msg.to_string(),
                                signals: sig_map,
                            }
                        } else {
                            let data: Vec<u8> = args
                                .get("data")
                                .and_then(|v| serde_json::from_value(v.clone()).ok())
                                .unwrap_or_default();
                            CyclicPayload::Raw { data }
                        };
                        let e2e = args
                            .get("e2e")
                            .filter(|v| !v.is_null())
                            .map(|v| serde_json::from_value(v.clone()))
                            .transpose()
                            .map_err(|e| format!("Invalid e2e config: {}", e))?;
                        let cfg = CyclicTaskConfig {
                            id: args.get("id").and_then(|v| v.as_str()).map(String::from),
                            owner_id,
                            bus_id,
                            can_id,
                            is_extended: args.get("is_extended").and_then(|v| v.as_bool()).unwrap_or(false),
                            is_fd: args.get("is_fd").and_then(|v| v.as_bool()).unwrap_or(false),
                            brs: args.get("brs").and_then(|v| v.as_bool()).unwrap_or(false),
                            period_us,
                            payload,
                            e2e,
                            max_count: args.get("max_count").and_then(|v| v.as_u64()),
                        };
                        let task_id = self.rt_start_cyclic(cfg)?;
                        Ok(json!({ "started": true, "task_id": task_id }))
                    }
                    "update" => {
                        let task_id = args
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'task_id'")?;
                        if let Some(task_bus) = self
                            .rt_get_status()
                            .cyclic_tasks
                            .into_iter()
                            .find(|t| t.id == task_id)
                            .map(|t| t.bus_id)
                        {
                            if self.bus_has_real_hw_or_any(Some(&task_bus)) && !allow_real_hw {
                                return Err(mcp_lock_blocked_message(&format!(
                                    "rt_cyclic_control(update, task={}, bus={})",
                                    task_id, task_bus
                                )));
                            }
                        }
                        let period_us = args
                            .get("period_us")
                            .and_then(|v| v.as_u64())
                            .or_else(|| {
                                args.get("period_ms")
                                    .and_then(|v| v.as_f64())
                                    .map(|ms| (ms * 1000.0).round().max(1.0) as u64)
                            });
                        let upd = CyclicTaskUpdate {
                            data: args
                                .get("data")
                                .and_then(|v| serde_json::from_value(v.clone()).ok()),
                            signals: args
                                .get("signals")
                                .and_then(|v| serde_json::from_value(v.clone()).ok()),
                            period_us,
                        };
                        self.rt_update_cyclic(task_id, upd)?;
                        Ok(json!({ "updated": true, "task_id": task_id }))
                    }
                    "inject_fault" => {
                        let task_id = args
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'task_id'")?;
                        if let Some(task_bus) = self
                            .rt_get_status()
                            .cyclic_tasks
                            .into_iter()
                            .find(|t| t.id == task_id)
                            .map(|t| t.bus_id)
                        {
                            if self.bus_has_real_hw_or_any(Some(&task_bus)) && !allow_real_hw {
                                return Err(mcp_lock_blocked_message(&format!(
                                    "rt_cyclic_control(inject_fault, task={}, bus={})",
                                    task_id, task_bus
                                )));
                            }
                        }
                        let fault_val = args.get("fault").cloned().unwrap_or_else(|| json!({ "kind": "none" }));
                        let fault: CyclicFault = serde_json::from_value(fault_val)
                            .map_err(|e| format!("Invalid fault: {}", e))?;
                        self.rt_inject_cyclic_fault(task_id, fault)?;
                        Ok(json!({ "fault_injected": true, "task_id": task_id }))
                    }
                    "pause" => {
                        let task_id = args
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'task_id'")?;
                        self.rt_pause_cyclic(task_id)?;
                        Ok(json!({ "paused": true, "task_id": task_id }))
                    }
                    "resume" => {
                        let task_id = args
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'task_id'")?;
                        self.rt_resume_cyclic(task_id)?;
                        Ok(json!({ "resumed": true, "task_id": task_id }))
                    }
                    "stop" => {
                        let task_id = args
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'task_id'")?;
                        self.rt_stop_cyclic(task_id)?;
                        Ok(json!({ "stopped": true, "task_id": task_id }))
                    }
                    "cleanup_owner" => {
                        let report = self.rt_cleanup_owner(&owner_id);
                        serde_json::to_value(report).map_err(|e| e.to_string())
                    }
                    other => Err(format!("Unknown rt_cyclic_control action: '{}'", other)),
                }
            }
            "rt_trigger_control" => {
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing required 'action'")?;
                match action {
                    "add" => {
                        let owner_id = args
                            .get("owner_id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("mcp")
                            .to_string();
                        let rule: TriggerRuleConfig = if let Some(r) = args.get("rule") {
                            let mut rv = r.clone();
                            if let Some(obj) = rv.as_object_mut() {
                                obj.entry("owner_id".to_string()).or_insert_with(|| json!(owner_id));
                            }
                            serde_json::from_value(rv)
                                .map_err(|e| format!("Invalid trigger rule: {}", e))?
                        } else {
                            let condition = args
                                .get("condition")
                                .cloned()
                                .ok_or("Missing required 'condition'")?;
                            let trigger_action = args
                                .get("trigger_action")
                                .cloned()
                                .ok_or("Missing required 'trigger_action'")?;
                            let delay_us = args
                                .get("delay_us")
                                .and_then(|v| v.as_u64())
                                .or_else(|| {
                                    args.get("delay_ms")
                                        .and_then(|v| v.as_f64())
                                        .map(|ms| (ms * 1000.0).round().max(0.0) as u64)
                                })
                                .unwrap_or(0);
                            serde_json::from_value(json!({
                                "id": args.get("id").cloned().unwrap_or(Value::Null),
                                "owner_id": owner_id,
                                "name": args.get("name").cloned().unwrap_or(Value::Null),
                                "condition": condition,
                                "action": trigger_action,
                                "delay_us": delay_us,
                                "one_shot": args.get("one_shot").and_then(|v| v.as_bool()).unwrap_or(false),
                                "cooldown_us": args.get("cooldown_us").and_then(|v| v.as_u64()).unwrap_or(0),
                                "enabled": args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                            }))
                            .map_err(|e| format!("Invalid trigger config: {}", e))?
                        };

                        match &rule.action {
                            TriggerAction::SendFrame { bus_id, .. }
                            | TriggerAction::SendSignal { bus_id, .. } => {
                                let target_bus = bus_id.as_deref().or(rule.condition.bus_id.as_deref());
                                if self.bus_has_real_hw_or_any(target_bus) && !allow_real_hw {
                                    return Err(mcp_lock_blocked_message(
                                        "rt_trigger_control(add SendFrame/SendSignal)",
                                    ));
                                }
                            }
                            _ => {}
                        }

                        let trigger_id = self.rt_add_trigger(rule)?;
                        Ok(json!({ "added": true, "trigger_id": trigger_id }))
                    }
                    "remove" => {
                        let trigger_id = args
                            .get("trigger_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'trigger_id'")?;
                        self.rt_remove_trigger(trigger_id)?;
                        Ok(json!({ "removed": true, "trigger_id": trigger_id }))
                    }
                    "stats" => {
                        let all = self.rt_get_status().triggers;
                        if let Some(tid) = args.get("trigger_id").and_then(|v| v.as_str()) {
                            let found = all
                                .into_iter()
                                .find(|t| t.id == tid)
                                .ok_or_else(|| format!("Trigger '{}' not found", tid))?;
                            serde_json::to_value(found).map_err(|e| e.to_string())
                        } else {
                            serde_json::to_value(all).map_err(|e| e.to_string())
                        }
                    }
                    other => Err(format!("Unknown rt_trigger_control action: '{}'", other)),
                }
            }
            "rt_monitor_control" => {
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing required 'action'")?;
                let owner_id = args
                    .get("owner_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("mcp")
                    .to_string();
                match action {
                    "add_cycle" => {
                        let bus_id = args
                            .get("bus_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'bus_id'")?
                            .to_string();
                        let can_id = args
                            .get("can_id")
                            .and_then(|v| v.as_u64())
                            .ok_or("Missing required 'can_id'")?
                            as u32;
                        let expected_period_us = args
                            .get("expected_period_us")
                            .and_then(|v| v.as_u64())
                            .or_else(|| {
                                args.get("expected_period_ms")
                                    .and_then(|v| v.as_f64())
                                    .map(|ms| (ms * 1000.0).round().max(1.0) as u64)
                            })
                            .unwrap_or(10_000);
                        let cfg = CycleMonitorConfig {
                            id: args.get("id").and_then(|v| v.as_str()).map(String::from),
                            owner_id,
                            bus_id,
                            can_id,
                            expected_period_us,
                            tolerance_pct: args
                                .get("tolerance_pct")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(10.0),
                        };
                        let monitor_id = self.rt_add_cycle_monitor(cfg)?;
                        Ok(json!({ "added": true, "monitor_id": monitor_id }))
                    }
                    "add_latency" => {
                        let req_bus_id = args
                            .get("req_bus_id")
                            .or_else(|| args.get("bus_id"))
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'req_bus_id'")?
                            .to_string();
                        let resp_bus_id = args
                            .get("resp_bus_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&req_bus_id)
                            .to_string();
                        let req_id = args
                            .get("req_id")
                            .and_then(|v| v.as_u64())
                            .ok_or("Missing required 'req_id'")?
                            as u32;
                        let resp_id = args
                            .get("resp_id")
                            .and_then(|v| v.as_u64())
                            .ok_or("Missing required 'resp_id'")?
                            as u32;
                        let timeout_us = args
                            .get("timeout_us")
                            .and_then(|v| v.as_u64())
                            .or_else(|| {
                                args.get("timeout_ms")
                                    .and_then(|v| v.as_f64())
                                    .map(|ms| (ms * 1000.0).round().max(1.0) as u64)
                            })
                            .unwrap_or(1_000_000);
                        let cfg = LatencyMonitorConfig {
                            id: args.get("id").and_then(|v| v.as_str()).map(String::from),
                            owner_id,
                            req_bus_id,
                            req_id,
                            resp_bus_id,
                            resp_id,
                            timeout_us,
                            req_byte_filter: args
                                .get("req_byte_filter")
                                .and_then(|v| serde_json::from_value(v.clone()).ok()),
                            resp_byte_filter: args
                                .get("resp_byte_filter")
                                .and_then(|v| serde_json::from_value(v.clone()).ok()),
                        };
                        let monitor_id = self.rt_add_latency_monitor(cfg)?;
                        Ok(json!({ "added": true, "monitor_id": monitor_id }))
                    }
                    "remove" => {
                        let monitor_id = args
                            .get("monitor_id")
                            .and_then(|v| v.as_str())
                            .ok_or("Missing required 'monitor_id'")?;
                        self.rt_remove_monitor(monitor_id)?;
                        Ok(json!({ "removed": true, "monitor_id": monitor_id }))
                    }
                    "stats" => {
                        let snap = self.rt_get_status();
                        if let Some(mid) = args.get("monitor_id").and_then(|v| v.as_str()) {
                            if let Some(cm) = snap.cycle_monitors.into_iter().find(|m| m.id == mid) {
                                return serde_json::to_value(cm).map_err(|e| e.to_string());
                            }
                            if let Some(lm) = snap.latency_monitors.into_iter().find(|m| m.id == mid) {
                                return serde_json::to_value(lm).map_err(|e| e.to_string());
                            }
                            return Err(format!("Monitor '{}' not found", mid));
                        }
                        Ok(json!({
                            "cycle_monitors": snap.cycle_monitors,
                            "latency_monitors": snap.latency_monitors,
                        }))
                    }
                    other => Err(format!("Unknown rt_monitor_control action: '{}'", other)),
                }
            }
            "rt_isotp_transfer" => {
                let action = args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing required 'action'")?;
                let bus_id = args
                    .get("bus_id")
                    .and_then(|v| v.as_str())
                    .ok_or("Missing required 'bus_id'")?
                    .to_string();
                if self.bus_has_real_hw_or_any(Some(&bus_id)) && !allow_real_hw {
                    return Err(mcp_lock_blocked_message(&format!(
                        "rt_isotp_transfer({}, bus={})",
                        action, bus_id
                    )));
                }
                let owner_id = args
                    .get("owner_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("mcp")
                    .to_string();
                let data: Vec<u8> = args
                    .get("data")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .ok_or("Missing or invalid 'data' byte array")?;
                let mut cfg_val = args.clone();
                if let Some(obj) = cfg_val.as_object_mut() {
                    obj.insert("owner_id".to_string(), json!(owner_id));
                }
                let cfg: IsoTpConfig = serde_json::from_value(cfg_val)
                    .map_err(|e| format!("Invalid IsoTpConfig: {}", e))?;
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2000);
                let eng = self.clone();
                match action {
                    "send" => {
                        tokio::task::spawn_blocking(move || eng.rt_isotp_send(cfg, data))
                            .await
                            .map_err(|e| e.to_string())??;
                        Ok(json!({ "sent": true }))
                    }
                    "request" => {
                        let resp = tokio::task::spawn_blocking(move || {
                            eng.rt_isotp_request(cfg, data, timeout_ms)
                        })
                        .await
                        .map_err(|e| e.to_string())??;
                        Ok(json!({ "payload": resp }))
                    }
                    other => Err(format!("Unknown rt_isotp_transfer action: '{}'", other)),
                }
            }
            _ => Err(format!("Unknown RT MCP tool: '{}'", tool_name)),
        }
    }
}
