use crate::bridge::RtHostBridge;
use crate::clock::monotonic_ns;
use crate::cyclic::CyclicTaskTable;
use canx_core::{CanFrame, SysVarValue};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ByteMaskMatch {
    pub offset: usize,
    pub mask: u8,
    pub value: u8,
}

impl ByteMaskMatch {
    pub fn matches(&self, data: &[u8]) -> bool {
        data.get(self.offset)
            .is_some_and(|&b| (b & self.mask) == (self.value & self.mask))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

impl CompareOp {
    pub fn eval(&self, lhs: f64, rhs: f64) -> bool {
        match self {
            CompareOp::Eq => (lhs - rhs).abs() <= 1e-9,
            CompareOp::Ne => (lhs - rhs).abs() > 1e-9,
            CompareOp::Gt => lhs > rhs,
            CompareOp::Ge => lhs >= rhs,
            CompareOp::Lt => lhs < rhs,
            CompareOp::Le => lhs <= rhs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalPredicate {
    #[serde(default)]
    pub message: Option<String>,
    pub signal: String,
    pub op: CompareOp,
    pub value: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TriggerCondition {
    #[serde(default)]
    pub bus_id: Option<String>,
    #[serde(default)]
    pub can_id: Option<u32>,
    #[serde(default)]
    pub id_mask: Option<u32>,
    #[serde(default)]
    pub byte_matches: Vec<ByteMaskMatch>,
    #[serde(default)]
    pub signal_matches: Vec<SignalPredicate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerAction {
    SendFrame {
        #[serde(default)]
        bus_id: Option<String>,
        can_id: u32,
        data: Vec<u8>,
        #[serde(default)]
        is_extended: bool,
        #[serde(default)]
        is_fd: bool,
        #[serde(default)]
        brs: bool,
    },
    SendSignal {
        #[serde(default)]
        bus_id: Option<String>,
        message: String,
        signals: HashMap<String, f64>,
    },
    SetSysVar {
        name: String,
        value: SysVarValue,
    },
    StopCyclicTask {
        task_id: String,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerRuleConfig {
    #[serde(default)]
    pub id: Option<String>,
    pub owner_id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub condition: TriggerCondition,
    pub action: TriggerAction,
    #[serde(default)]
    pub delay_us: u64,
    #[serde(default)]
    pub one_shot: bool,
    #[serde(default)]
    pub cooldown_us: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerStats {
    pub id: String,
    pub owner_id: String,
    pub name: Option<String>,
    pub hit_count: u64,
    pub action_count: u64,
    pub delay_us: u64,
    pub one_shot: bool,
    pub enabled: bool,
    pub last_hit_us: Option<u64>,
    pub last_exec_latency_us: Option<u64>,
}

#[derive(Debug, Clone)]
struct TriggerRuleEntry {
    id: String,
    config: TriggerRuleConfig,
    hit_count: u64,
    action_count: u64,
    last_hit_ns: Option<u64>,
    last_hit_us: Option<u64>,
    last_exec_latency_us: Option<u64>,
}

impl TriggerRuleEntry {
    fn to_stats(&self) -> TriggerStats {
        TriggerStats {
            id: self.id.clone(),
            owner_id: self.config.owner_id.clone(),
            name: self.config.name.clone(),
            hit_count: self.hit_count,
            action_count: self.action_count,
            delay_us: self.config.delay_us,
            one_shot: self.config.one_shot,
            enabled: self.config.enabled,
            last_hit_us: self.last_hit_us,
            last_exec_latency_us: self.last_exec_latency_us,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedTriggerExec {
    pub rule_id: String,
    pub owner_id: String,
    pub rx_bus_id: String,
    pub action: TriggerAction,
    pub hit_ns: u64,
}

#[derive(Debug, Clone)]
struct DelayedTriggerJob {
    due_ns: u64,
    seq: u64,
    exec: PreparedTriggerExec,
}

impl PartialEq for DelayedTriggerJob {
    fn eq(&self, other: &Self) -> bool {
        self.due_ns == other.due_ns && self.seq == other.seq
    }
}

impl Eq for DelayedTriggerJob {}

impl PartialOrd for DelayedTriggerJob {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for DelayedTriggerJob {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // Reverse for min-heap
        other
            .due_ns
            .cmp(&self.due_ns)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

pub struct TriggerEngine {
    rules: Mutex<HashMap<String, TriggerRuleEntry>>,
    delayed_heap: Mutex<(BinaryHeap<DelayedTriggerJob>, u64)>,
}

impl Default for TriggerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TriggerEngine {
    pub fn new() -> Self {
        Self {
            rules: Mutex::new(HashMap::new()),
            delayed_heap: Mutex::new((BinaryHeap::new(), 0)),
        }
    }

    pub fn add(&self, mut config: TriggerRuleConfig) -> String {
        let id = config
            .id
            .take()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("trg_{}", Uuid::new_v4().simple()));
        let entry = TriggerRuleEntry {
            id: id.clone(),
            config,
            hit_count: 0,
            action_count: 0,
            last_hit_ns: None,
            last_hit_us: None,
            last_exec_latency_us: None,
        };
        self.rules.lock().insert(id.clone(), entry);
        id
    }

    pub fn remove(&self, rule_id: &str) -> bool {
        let removed = self.rules.lock().remove(rule_id).is_some();
        if removed {
            let mut heap_guard = self.delayed_heap.lock();
            let old = std::mem::take(&mut heap_guard.0);
            heap_guard.0 = old
                .into_iter()
                .filter(|j| j.exec.rule_id != rule_id)
                .collect();
        }
        removed
    }

    pub fn remove_by_owner(&self, owner_id: &str) -> usize {
        let mut rules = self.rules.lock();
        let before = rules.len();
        rules.retain(|_, r| r.config.owner_id != owner_id);
        let removed = before - rules.len();
        drop(rules);
        if removed > 0 {
            let mut heap_guard = self.delayed_heap.lock();
            let old = std::mem::take(&mut heap_guard.0);
            heap_guard.0 = old
                .into_iter()
                .filter(|j| j.exec.owner_id != owner_id)
                .collect();
        }
        removed
    }

    pub fn clear(&self) {
        self.rules.lock().clear();
        self.delayed_heap.lock().0.clear();
    }

    pub fn stats(&self) -> Vec<TriggerStats> {
        let guard = self.rules.lock();
        let mut list: Vec<TriggerStats> = guard.values().map(|e| e.to_stats()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        self.delayed_heap.lock().0.peek().map(|j| j.due_ns)
    }

    /// Evaluate incoming frame against trigger rules under lock, dropping lock before execution.
    /// Returns `true` if any delayed trigger was scheduled (caller should wake timer thread).
    pub(crate) fn on_frame(
        &self,
        frame: &CanFrame,
        decoded: Option<(&str, &HashMap<String, f64>)>,
        bridge: &dyn RtHostBridge,
        cyclic: &CyclicTaskTable,
    ) -> bool {
        let now_ns = monotonic_ns();
        let frame_us = frame.timestamp_us;

        // First collect candidate rule matches quickly; decode on demand if needed.
        let mut lazy_decoded: Option<Option<(String, HashMap<String, f64>)>> = None;
        let mut immediate_execs = Vec::new();
        let mut delayed_execs = Vec::new();

        {
            let mut guard = self.rules.lock();
            for entry in guard.values_mut() {
                if !entry.config.enabled {
                    continue;
                }
                // Self-loop guard: never let a rule re-trigger on frames it emitted
                if frame.source == format!("rt_trigger:{}", entry.id) {
                    continue;
                }

                let cond = &entry.config.condition;
                if let Some(ref b) = cond.bus_id {
                    if b != &frame.bus_id {
                        continue;
                    }
                }
                if let Some(cid) = cond.can_id {
                    let mask = cond.id_mask.unwrap_or(0x1FFF_FFFF);
                    if (frame.id & mask) != (cid & mask) {
                        continue;
                    }
                }
                if !cond.byte_matches.iter().all(|bm| bm.matches(&frame.data)) {
                    continue;
                }
                if !cond.signal_matches.is_empty() {
                    let matched_signals = if let Some((msg_name, sig_map)) = decoded {
                        eval_signal_preds(&cond.signal_matches, msg_name, sig_map)
                    } else {
                        let cached = lazy_decoded
                            .get_or_insert_with(|| bridge.decode_frame(&frame.bus_id, frame.id, &frame.data));
                        match cached {
                            Some((msg_name, sig_map)) => {
                                eval_signal_preds(&cond.signal_matches, msg_name, sig_map)
                            }
                            None => false,
                        }
                    };
                    if !matched_signals {
                        continue;
                    }
                }

                // Cooldown check
                if entry.config.cooldown_us > 0 {
                    if let Some(prev_ns) = entry.last_hit_ns {
                        if now_ns.saturating_sub(prev_ns) < entry.config.cooldown_us.saturating_mul(1000) {
                            continue;
                        }
                    }
                }

                entry.hit_count += 1;
                entry.last_hit_ns = Some(now_ns);
                entry.last_hit_us = Some(frame_us);
                if entry.config.one_shot {
                    entry.config.enabled = false;
                }

                let exec = PreparedTriggerExec {
                    rule_id: entry.id.clone(),
                    owner_id: entry.config.owner_id.clone(),
                    rx_bus_id: frame.bus_id.clone(),
                    action: entry.config.action.clone(),
                    hit_ns: now_ns,
                };
                if entry.config.delay_us == 0 {
                    immediate_execs.push(exec);
                } else {
                    delayed_execs.push((now_ns.saturating_add(entry.config.delay_us * 1000), exec));
                }
            }
        }

        let scheduled_delayed = !delayed_execs.is_empty();
        if scheduled_delayed {
            let mut heap_guard = self.delayed_heap.lock();
            for (due_ns, exec) in delayed_execs {
                let seq = heap_guard.1;
                heap_guard.1 = seq.wrapping_add(1);
                heap_guard.0.push(DelayedTriggerJob { due_ns, seq, exec });
            }
        }

        for exec in immediate_execs {
            self.execute_prepared(exec, bridge, cyclic);
        }

        scheduled_delayed
    }

    pub(crate) fn collect_due_delayed(&self, now_ns: u64) -> Vec<PreparedTriggerExec> {
        let mut out = Vec::new();
        let mut heap_guard = self.delayed_heap.lock();
        while let Some(top) = heap_guard.0.peek() {
            if top.due_ns > now_ns {
                break;
            }
            if let Some(job) = heap_guard.0.pop() {
                out.push(job.exec);
            }
        }
        out
    }

    pub(crate) fn execute_prepared(
        &self,
        exec: PreparedTriggerExec,
        bridge: &dyn RtHostBridge,
        cyclic: &CyclicTaskTable,
    ) {
        let ok = match &exec.action {
            TriggerAction::SendFrame {
                bus_id,
                can_id,
                data,
                is_extended,
                is_fd,
                brs,
            } => {
                let target_bus = bus_id.as_deref().unwrap_or(&exec.rx_bus_id);
                if let Err(err) = bridge.validate_owner_bus(&exec.owner_id, target_bus) {
                    bridge.push_log(&exec.owner_id, "warn", format!("Trigger {} blocked: {}", exec.rule_id, err));
                    false
                } else {
                    let mut frame = CanFrame::new_data(
                        target_bus,
                        *can_id,
                        data.clone(),
                        *is_extended,
                        *is_fd,
                        format!("rt_trigger:{}", exec.rule_id),
                    );
                    if frame.is_fd {
                        frame.brs = *brs;
                    }
                    let now_ns = bridge.now_ns();
                    frame.timestamp_us = now_ns / 1000;
                    frame.hw_timestamp_ns = Some(monotonic_ns());
                    if let Err(err) = bridge.send_frame(frame) {
                        bridge.push_log(
                            &exec.owner_id,
                            "warn",
                            format!("Trigger {} send failed: {}", exec.rule_id, err),
                        );
                        false
                    } else {
                        true
                    }
                }
            }
            TriggerAction::SendSignal {
                bus_id,
                message,
                signals,
            } => {
                let target_bus = bus_id.as_deref().unwrap_or(&exec.rx_bus_id);
                if let Err(err) = bridge.validate_owner_bus(&exec.owner_id, target_bus) {
                    bridge.push_log(&exec.owner_id, "warn", format!("Trigger {} blocked: {}", exec.rule_id, err));
                    false
                } else {
                    match bridge.encode_signal(target_bus, message, signals) {
                        Ok((can_id, is_ext, is_fd, data)) => {
                            let mut frame = CanFrame::new_data(
                                target_bus,
                                can_id,
                                data,
                                is_ext,
                                is_fd,
                                format!("rt_trigger:{}", exec.rule_id),
                            );
                            let now_ns = bridge.now_ns();
                            frame.timestamp_us = now_ns / 1000;
                            frame.hw_timestamp_ns = Some(monotonic_ns());
                            bridge.send_frame(frame).is_ok()
                        }
                        Err(err) => {
                            bridge.push_log(
                                &exec.owner_id,
                                "error",
                                format!("Trigger {} encode failed: {}", exec.rule_id, err),
                            );
                            false
                        }
                    }
                }
            }
            TriggerAction::SetSysVar { name, value } => {
                bridge.sysvar_set(name, value.clone(), &format!("rt_trigger:{}", exec.rule_id));
                true
            }
            TriggerAction::StopCyclicTask { task_id } => {
                cyclic.stop(task_id);
                true
            }
        };

        let latency_us = monotonic_ns().saturating_sub(exec.hit_ns) / 1000;
        let mut guard = self.rules.lock();
        if let Some(entry) = guard.get_mut(&exec.rule_id) {
            if ok {
                entry.action_count += 1;
            }
            entry.last_exec_latency_us = Some(latency_us);
        }
    }
}

fn eval_signal_preds(
    preds: &[SignalPredicate],
    msg_name: &str,
    sig_map: &HashMap<String, f64>,
) -> bool {
    preds.iter().all(|p| {
        if let Some(ref m) = p.message {
            if m != msg_name {
                return false;
            }
        }
        sig_map
            .get(&p.signal)
            .is_some_and(|&val| p.op.eval(val, p.value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::testing::MockRtHostBridge;
    use crate::cyclic::{CyclicPayload, CyclicTaskConfig};
    use canx_codec::DbcDatabase;

    #[test]
    fn test_trigger_id_mask_byte_signal_sysvar_and_stop_cyclic() {
        let bridge = MockRtHostBridge::new();
        let dbc = DbcDatabase::parse(
            r#"
BO_ 256 BMS_Status: 8 BMS
 SG_ PackSOC : 0|10@1+ (0.1,0) [0|100] "%" VCU
"#,
        )
        .unwrap();
        bridge.set_dbc("bus0", dbc);

        let cyclic = CyclicTaskTable::new();
        let cyc_id = cyclic
            .add(
                CyclicTaskConfig {
                    id: Some("cyc_test".into()),
                    owner_id: "auto:1".into(),
                    bus_id: "bus0".into(),
                    can_id: 0x300,
                    is_extended: false,
                    is_fd: false,
                    brs: false,
                    period_us: 10_000,
                    payload: CyclicPayload::Raw { data: vec![1, 2] },
                    e2e: None,
                    max_count: None,
                },
                0,
            )
            .unwrap();

        let engine = TriggerEngine::new();
        // Rule 1: ID mask 0x7F0 matching 0x200..0x20F + byte[0] & 0x0F == 0x05 -> 0ms SendFrame
        engine.add(TriggerRuleConfig {
            id: Some("r_frame".into()),
            owner_id: "auto:1".into(),
            name: Some("reply".into()),
            condition: TriggerCondition {
                bus_id: Some("bus0".into()),
                can_id: Some(0x200),
                id_mask: Some(0x7F0),
                byte_matches: vec![ByteMaskMatch {
                    offset: 0,
                    mask: 0x0F,
                    value: 0x05,
                }],
                signal_matches: vec![],
            },
            action: TriggerAction::SendFrame {
                bus_id: None,
                can_id: 0x208,
                data: vec![0xAA, 0xBB],
                is_extended: false,
                is_fd: false,
                brs: false,
            },
            delay_us: 0,
            one_shot: false,
            cooldown_us: 0,
            enabled: true,
        });

        // Rule 2: DBC signal PackSOC < 20.0 -> SetSysVar + Rule 3 stops cyclic
        engine.add(TriggerRuleConfig {
            id: Some("r_sig".into()),
            owner_id: "auto:1".into(),
            name: None,
            condition: TriggerCondition {
                bus_id: Some("bus0".into()),
                can_id: Some(256),
                id_mask: None,
                byte_matches: vec![],
                signal_matches: vec![SignalPredicate {
                    message: Some("BMS_Status".into()),
                    signal: "PackSOC".into(),
                    op: CompareOp::Lt,
                    value: 20.0,
                }],
            },
            action: TriggerAction::SetSysVar {
                name: "BMS::LowSoc".into(),
                value: SysVarValue::Bool(true),
            },
            delay_us: 0,
            one_shot: true,
            cooldown_us: 0,
            enabled: true,
        });

        engine.add(TriggerRuleConfig {
            id: Some("r_stop".into()),
            owner_id: "auto:1".into(),
            name: None,
            condition: TriggerCondition {
                bus_id: None,
                can_id: Some(0x7FF),
                id_mask: None,
                byte_matches: vec![],
                signal_matches: vec![],
            },
            action: TriggerAction::StopCyclicTask {
                task_id: cyc_id.clone(),
            },
            delay_us: 0,
            one_shot: true,
            cooldown_us: 0,
            enabled: true,
        });

        // Send frame matching r_frame
        let f1 = CanFrame::new_data("bus0", 0x205, vec![0xF5, 0x00], false, false, "sim");
        assert!(!engine.on_frame(&f1, None, &bridge, &cyclic));
        let sent = bridge.take_sent_frames();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id, 0x208);
        assert_eq!(sent[0].source, "rt_trigger:r_frame");

        // Self-loop guard: feeding sent[0] (whose ID also matches 0x7F0 mask!) must NOT fire r_frame again
        assert!(!engine.on_frame(&sent[0], None, &bridge, &cyclic));
        assert_eq!(bridge.sent_count(), 0);

        // Send DBC signal frame (PackSOC = 15.0)
        let mut sigs = HashMap::new();
        sigs.insert("PackSOC".to_string(), 15.0);
        let (id, ext, fd, raw_data) = bridge.encode_signal("bus0", "BMS_Status", &sigs).unwrap();
        let f2 = CanFrame::new_data("bus0", id, raw_data, ext, fd, "sim");
        engine.on_frame(&f2, None, &bridge, &cyclic);
        assert_eq!(
            bridge.sysvar_get("BMS::LowSoc"),
            Some(SysVarValue::Bool(true))
        );

        // Stop cyclic task via trigger
        let f3 = CanFrame::new_data("bus0", 0x7FF, vec![], false, false, "sim");
        engine.on_frame(&f3, None, &bridge, &cyclic);
        assert!(cyclic.stats().is_empty());
    }
}
