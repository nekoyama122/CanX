use crate::bridge::RtHostBridge;
use crate::clock::monotonic_ns;
use crate::e2e::{apply_e2e, validate_e2e_config, E2eConfig, E2eFault, E2eState};
use canx_core::CanFrame;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CyclicFault {
    #[default]
    None,
    Drop {
        #[serde(default)]
        count: Option<u32>,
    },
    Stop,
    BadCrc {
        #[serde(default)]
        xor_mask: Option<u8>,
    },
    FreezeCounter,
    JumpCounter {
        delta: i32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CyclicPayload {
    Raw {
        data: Vec<u8>,
    },
    Signals {
        message: String,
        signals: HashMap<String, f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CyclicTaskConfig {
    #[serde(default)]
    pub id: Option<String>,
    pub owner_id: String,
    pub bus_id: String,
    pub can_id: u32,
    #[serde(default)]
    pub is_extended: bool,
    #[serde(default)]
    pub is_fd: bool,
    #[serde(default)]
    pub brs: bool,
    pub period_us: u64,
    pub payload: CyclicPayload,
    #[serde(default)]
    pub e2e: Option<E2eConfig>,
    #[serde(default)]
    pub max_count: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CyclicTaskUpdate {
    #[serde(default)]
    pub data: Option<Vec<u8>>,
    #[serde(default)]
    pub signals: Option<HashMap<String, f64>>,
    #[serde(default)]
    pub period_us: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CyclicTaskStats {
    pub id: String,
    pub owner_id: String,
    pub bus_id: String,
    pub can_id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub period_us: u64,
    pub paused: bool,
    pub fault: CyclicFault,
    pub tx_count: u64,
    pub dropped_count: u64,
    pub error_count: u64,
    pub last_tx_us: Option<u64>,
    pub last_jitter_us: i64,
    pub max_abs_jitter_us: u64,
}

#[derive(Debug, Clone)]
struct CyclicTaskEntry {
    id: String,
    config: CyclicTaskConfig,
    paused: bool,
    fault: CyclicFault,
    e2e_state: E2eState,
    next_due_ns: u64,
    tx_count: u64,
    dropped_count: u64,
    error_count: u64,
    last_tx_us: Option<u64>,
    last_jitter_us: i64,
    max_abs_jitter_us: u64,
}

impl CyclicTaskEntry {
    fn to_stats(&self) -> CyclicTaskStats {
        CyclicTaskStats {
            id: self.id.clone(),
            owner_id: self.config.owner_id.clone(),
            bus_id: self.config.bus_id.clone(),
            can_id: self.config.can_id,
            is_extended: self.config.is_extended,
            is_fd: self.config.is_fd,
            period_us: self.config.period_us,
            paused: self.paused,
            fault: self.fault.clone(),
            tx_count: self.tx_count,
            dropped_count: self.dropped_count,
            error_count: self.error_count,
            last_tx_us: self.last_tx_us,
            last_jitter_us: self.last_jitter_us,
            max_abs_jitter_us: self.max_abs_jitter_us,
        }
    }
}

/// Prepared job extracted under lock, executed AFTER releasing the table lock.
pub(crate) struct PreparedCyclicTick {
    pub task_id: String,
    pub owner_id: String,
    pub bus_id: String,
    pub can_id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub brs: bool,
    pub payload: CyclicPayload,
    pub e2e: Option<E2eConfig>,
    pub e2e_state: E2eState,
    pub e2e_fault: E2eFault,
}

pub struct CyclicTaskTable {
    tasks: Mutex<HashMap<String, CyclicTaskEntry>>,
}

impl Default for CyclicTaskTable {
    fn default() -> Self {
        Self::new()
    }
}

impl CyclicTaskTable {
    pub fn new() -> Self {
        Self {
            tasks: Mutex::new(HashMap::new()),
        }
    }

    pub fn add(&self, mut config: CyclicTaskConfig, now_ns: u64) -> Result<String, String> {
        if config.period_us == 0 {
            return Err("Cyclic task period_us must be > 0".to_string());
        }
        if let Some(ref e2e) = config.e2e {
            validate_e2e_config(e2e)?;
        }
        let id = config
            .id
            .take()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("cyc_{}", Uuid::new_v4().simple()));
        let entry = CyclicTaskEntry {
            id: id.clone(),
            config,
            paused: false,
            fault: CyclicFault::None,
            e2e_state: E2eState::default(),
            next_due_ns: now_ns,
            tx_count: 0,
            dropped_count: 0,
            error_count: 0,
            last_tx_us: None,
            last_jitter_us: 0,
            max_abs_jitter_us: 0,
        };
        self.tasks.lock().insert(id.clone(), entry);
        Ok(id)
    }

    pub fn update(&self, task_id: &str, upd: CyclicTaskUpdate) -> Result<(), String> {
        let mut guard = self.tasks.lock();
        let entry = guard
            .get_mut(task_id)
            .ok_or_else(|| format!("Cyclic task '{}' not found", task_id))?;
        if let Some(period_us) = upd.period_us {
            if period_us == 0 {
                return Err("Cyclic task period_us must be > 0".to_string());
            }
            entry.config.period_us = period_us;
        }
        if let Some(data) = upd.data {
            entry.config.payload = CyclicPayload::Raw { data };
        } else if let Some(signals) = upd.signals {
            match &mut entry.config.payload {
                CyclicPayload::Signals { signals: cur, .. } => {
                    for (k, v) in signals {
                        cur.insert(k, v);
                    }
                }
                CyclicPayload::Raw { .. } => {
                    return Err("Cannot update signals on a raw cyclic task".to_string());
                }
            }
        }
        Ok(())
    }

    pub fn inject_fault(&self, task_id: &str, fault: CyclicFault) -> Result<(), String> {
        let mut guard = self.tasks.lock();
        let entry = guard
            .get_mut(task_id)
            .ok_or_else(|| format!("Cyclic task '{}' not found", task_id))?;
        entry.fault = fault;
        Ok(())
    }

    pub fn pause(&self, task_id: &str) -> Result<(), String> {
        let mut guard = self.tasks.lock();
        let entry = guard
            .get_mut(task_id)
            .ok_or_else(|| format!("Cyclic task '{}' not found", task_id))?;
        entry.paused = true;
        Ok(())
    }

    pub fn resume(&self, task_id: &str, now_ns: u64) -> Result<(), String> {
        let mut guard = self.tasks.lock();
        let entry = guard
            .get_mut(task_id)
            .ok_or_else(|| format!("Cyclic task '{}' not found", task_id))?;
        entry.paused = false;
        entry.next_due_ns = now_ns;
        Ok(())
    }

    pub fn stop(&self, task_id: &str) -> bool {
        self.tasks.lock().remove(task_id).is_some()
    }

    pub fn stop_by_owner(&self, owner_id: &str) -> usize {
        let mut guard = self.tasks.lock();
        let before = guard.len();
        guard.retain(|_, v| v.config.owner_id != owner_id);
        before - guard.len()
    }

    pub fn clear(&self) {
        self.tasks.lock().clear();
    }

    pub fn stats(&self) -> Vec<CyclicTaskStats> {
        let guard = self.tasks.lock();
        let mut list: Vec<CyclicTaskStats> = guard.values().map(|e| e.to_stats()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        self.tasks
            .lock()
            .values()
            .filter(|e| !e.paused)
            .map(|e| e.next_due_ns)
            .min()
    }

    /// Collect all due tasks under lock and advance their deadlines/counters without performing any I/O.
    pub(crate) fn collect_due(&self, now_ns: u64) -> Vec<PreparedCyclicTick> {
        let mut due = Vec::new();
        let mut to_remove = Vec::new();
        let mut guard = self.tasks.lock();

        for (id, entry) in guard.iter_mut() {
            if entry.paused || entry.next_due_ns > now_ns {
                continue;
            }
            let period_ns = entry.config.period_us.saturating_mul(1000).max(1_000);
            let jitter_ns = (now_ns as i128) - (entry.next_due_ns as i128);
            let jitter_us = (jitter_ns / 1000) as i64;
            entry.last_jitter_us = jitter_us;
            let abs_j = jitter_us.unsigned_abs();
            if abs_j > entry.max_abs_jitter_us {
                entry.max_abs_jitter_us = abs_j;
            }

            // Advance deadline cleanly without catch-up storm
            let next = entry.next_due_ns.saturating_add(period_ns);
            entry.next_due_ns = if now_ns.saturating_sub(entry.next_due_ns) > period_ns.saturating_mul(2) {
                now_ns.saturating_add(period_ns)
            } else {
                next
            };

            // Check Stop / Drop faults
            match entry.fault.clone() {
                CyclicFault::Stop => {
                    continue;
                }
                CyclicFault::Drop { count } => {
                    entry.dropped_count += 1;
                    if let Some(rem) = count {
                        if rem <= 1 {
                            entry.fault = CyclicFault::None;
                        } else {
                            entry.fault = CyclicFault::Drop { count: Some(rem - 1) };
                        }
                    }
                    continue;
                }
                _ => {}
            }

            let e2e_fault = match &entry.fault {
                CyclicFault::BadCrc { xor_mask } => E2eFault::BadCrc {
                    xor_mask: *xor_mask,
                },
                CyclicFault::FreezeCounter => E2eFault::FreezeCounter,
                CyclicFault::JumpCounter { delta } => E2eFault::JumpCounter { delta: *delta },
                _ => E2eFault::None,
            };

            // Pre-advance E2E state in deterministic lockstep with this tick
            let mut e2e_state_snap = entry.e2e_state.clone();
            if let Some(ref cfg) = entry.config.e2e {
                // Advance state counter deterministically using the same rules
                let modulus = cfg.effective_counter_max().saturating_add(1).max(1);
                if !entry.e2e_state.initialized {
                    entry.e2e_state.counter = 0;
                    entry.e2e_state.initialized = true;
                } else {
                    match e2e_fault {
                        E2eFault::FreezeCounter => {}
                        E2eFault::JumpCounter { delta } => {
                            let next_c = (entry.e2e_state.counter as i64 + delta as i64)
                                .rem_euclid(modulus as i64);
                            entry.e2e_state.counter = next_c as u32;
                        }
                        _ => {
                            entry.e2e_state.counter = (entry.e2e_state.counter + 1) % modulus;
                        }
                    }
                }
                e2e_state_snap = entry.e2e_state.clone();
            }

            let next_tx_count = entry.tx_count + 1;
            let reached_max = entry
                .config
                .max_count
                .is_some_and(|m| next_tx_count >= m);
            if reached_max {
                to_remove.push(id.clone());
            }

            due.push(PreparedCyclicTick {
                task_id: id.clone(),
                owner_id: entry.config.owner_id.clone(),
                bus_id: entry.config.bus_id.clone(),
                can_id: entry.config.can_id,
                is_extended: entry.config.is_extended,
                is_fd: entry.config.is_fd,
                brs: entry.config.brs,
                payload: entry.config.payload.clone(),
                e2e: entry.config.e2e.clone(),
                e2e_state: e2e_state_snap,
                e2e_fault,
            });
        }

        for id in to_remove {
            guard.remove(&id);
        }
        due
    }

    pub(crate) fn record_outcome(&self, task_id: &str, ok: bool, tx_us: u64) {
        let mut guard = self.tasks.lock();
        if let Some(entry) = guard.get_mut(task_id) {
            if ok {
                entry.tx_count += 1;
                entry.last_tx_us = Some(tx_us);
            } else {
                entry.error_count += 1;
            }
        }
    }

    /// Execute prepared ticks WITHOUT holding any cyclic lock.
    pub(crate) fn execute_prepared(&self, ticks: Vec<PreparedCyclicTick>, bridge: &dyn RtHostBridge) {
        for tick in ticks {
            if let Err(err) = bridge.validate_owner_bus(&tick.owner_id, &tick.bus_id) {
                self.record_outcome(&tick.task_id, false, bridge.now_us());
                bridge.push_log(&tick.owner_id, "warn", format!("Cyclic task {} skipped: {}", tick.task_id, err));
                continue;
            }

            let build_res: Result<(u32, bool, bool, Vec<u8>), String> = match &tick.payload {
                CyclicPayload::Raw { data } => {
                    Ok((tick.can_id, tick.is_extended, tick.is_fd, data.clone()))
                }
                CyclicPayload::Signals { message, signals } => {
                    bridge.encode_signal(&tick.bus_id, message, signals)
                }
            };

            let (can_id, is_ext, is_fd, mut data) = match build_res {
                Ok(v) => v,
                Err(err) => {
                    self.record_outcome(&tick.task_id, false, bridge.now_us());
                    bridge.push_log(
                        &tick.owner_id,
                        "error",
                        format!("Cyclic encode error ({}): {}", tick.task_id, err),
                    );
                    continue;
                }
            };

            if let Some(ref e2e_cfg) = tick.e2e {
                // `e2e_state` was already advanced to the exact counter for this tick;
                // run `apply_e2e` with `FreezeCounter` and `initialized = true` so it writes
                // that exact counter + CRC without double-incrementing, then apply BadCrc if set.
                let mut exact_state = E2eState {
                    counter: tick.e2e_state.counter,
                    initialized: true,
                };
                if let Err(err) =
                    apply_e2e(e2e_cfg, &mut exact_state, &mut data, &E2eFault::FreezeCounter)
                {
                    self.record_outcome(&tick.task_id, false, bridge.now_us());
                    bridge.push_log(
                        &tick.owner_id,
                        "error",
                        format!("Cyclic E2E error ({}): {}", tick.task_id, err),
                    );
                    continue;
                }
                if let E2eFault::BadCrc { xor_mask } = tick.e2e_fault {
                    if e2e_cfg.crc_byte_offset < data.len() {
                        data[e2e_cfg.crc_byte_offset] ^= xor_mask.unwrap_or(0xFF);
                    }
                }
            }

            let mut frame = CanFrame::new_data(
                &tick.bus_id,
                can_id,
                data,
                is_ext || tick.is_extended,
                is_fd || tick.is_fd,
                format!("rt_cyclic:{}", tick.task_id),
            );
            if frame.is_fd {
                frame.brs = tick.brs;
            }
            let now_ns = bridge.now_ns();
            frame.timestamp_us = now_ns / 1000;
            frame.hw_timestamp_ns = Some(monotonic_ns());

            match bridge.send_frame(frame) {
                Ok(()) => {
                    self.record_outcome(&tick.task_id, true, now_ns / 1000);
                }
                Err(err) => {
                    self.record_outcome(&tick.task_id, false, now_ns / 1000);
                    bridge.push_log(
                        &tick.owner_id,
                        "warn",
                        format!("Cyclic send error ({}): {}", tick.task_id, err),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::testing::MockRtHostBridge;
    use crate::e2e::{verify_e2e, E2eDataIdMode, E2eProfile};

    #[test]
    fn test_cyclic_e2e_and_fault_injection() {
        let bridge = MockRtHostBridge::new();
        let table = CyclicTaskTable::new();
        let e2e = E2eConfig {
            profile: E2eProfile::Profile1,
            data_id: 0x0102,
            data_id_list: vec![],
            data_id_mode: E2eDataIdMode::All16Bit,
            crc_byte_offset: 0,
            counter_bit_offset: 8,
            counter_max: Some(14),
            custom_crc_algo: None,
        };
        let id = table
            .add(
                CyclicTaskConfig {
                    id: None,
                    owner_id: "auto:1".into(),
                    bus_id: "bus0".into(),
                    can_id: 0x100,
                    is_extended: false,
                    is_fd: false,
                    brs: false,
                    period_us: 10_000,
                    payload: CyclicPayload::Raw {
                        data: vec![0, 0, 1, 2, 3, 4, 5, 6],
                    },
                    e2e: Some(e2e.clone()),
                    max_count: None,
                },
                0,
            )
            .unwrap();

        // Tick 0 & Tick 1
        let t0 = table.collect_due(0);
        table.execute_prepared(t0, &bridge);
        let t1 = table.collect_due(10_000_000);
        table.execute_prepared(t1, &bridge);

        let frames = bridge.take_sent_frames();
        assert_eq!(frames.len(), 2);
        assert_eq!(verify_e2e(&e2e, &frames[0].data).unwrap(), (true, 0));
        assert_eq!(verify_e2e(&e2e, &frames[1].data).unwrap(), (true, 1));

        // Drop count=2
        table
            .inject_fault(&id, CyclicFault::Drop { count: Some(2) })
            .unwrap();
        let td1 = table.collect_due(20_000_000);
        assert!(td1.is_empty());
        let td2 = table.collect_due(30_000_000);
        assert!(td2.is_empty());
        // Third tick sends again
        let td3 = table.collect_due(40_000_000);
        table.execute_prepared(td3, &bridge);
        let frames = bridge.take_sent_frames();
        assert_eq!(frames.len(), 1);
        assert_eq!(verify_e2e(&e2e, &frames[0].data).unwrap(), (true, 2));

        // BadCrc
        table
            .inject_fault(
                &id,
                CyclicFault::BadCrc {
                    xor_mask: Some(0xFF),
                },
            )
            .unwrap();
        let tb = table.collect_due(50_000_000);
        table.execute_prepared(tb, &bridge);
        let frames = bridge.take_sent_frames();
        assert_eq!(verify_e2e(&e2e, &frames[0].data).unwrap(), (false, 3));

        // FreezeCounter
        table.inject_fault(&id, CyclicFault::FreezeCounter).unwrap();
        let tf = table.collect_due(60_000_000);
        table.execute_prepared(tf, &bridge);
        let frames = bridge.take_sent_frames();
        assert_eq!(verify_e2e(&e2e, &frames[0].data).unwrap(), (true, 3));

        // JumpCounter +5 -> 8
        table
            .inject_fault(&id, CyclicFault::JumpCounter { delta: 5 })
            .unwrap();
        let tj = table.collect_due(70_000_000);
        table.execute_prepared(tj, &bridge);
        let frames = bridge.take_sent_frames();
        assert_eq!(verify_e2e(&e2e, &frames[0].data).unwrap(), (true, 8));

        // Stop fault
        table.inject_fault(&id, CyclicFault::Stop).unwrap();
        assert!(table.collect_due(80_000_000).is_empty());
    }
}
