use canx_core::{CanFrame, SysVarValue};
use std::collections::HashMap;

/// 100% synchronous host bridge for real-time engine callbacks.
///
/// Implementors MUST NEVER `.await`, block on async channels, or acquire any
/// `tokio::sync::Mutex` inside these methods.
pub trait RtHostBridge: Send + Sync + 'static {
    /// Synchronously transmit a CAN/CAN-FD frame onto a Live bus.
    fn send_frame(&self, frame: CanFrame) -> Result<(), String>;

    /// Synchronously encode DBC signals into `(can_id, is_extended, is_fd, data)`.
    fn encode_signal(
        &self,
        bus_id: &str,
        message: &str,
        signals: &HashMap<String, f64>,
    ) -> Result<(u32, bool, bool, Vec<u8>), String>;

    /// Synchronously decode a CAN frame using the bus DBC.
    fn decode_frame(&self, bus_id: &str, id: u32, data: &[u8]) -> Option<(String, HashMap<String, f64>)>;

    fn sysvar_get(&self, name: &str) -> Option<SysVarValue>;
    fn sysvar_set(&self, name: &str, value: SysVarValue, source: &str);

    /// Monotonic measurement elapsed microseconds (or 0 if idle).
    fn now_us(&self) -> u64;
    /// Monotonic nanosecond clock for high-resolution timing.
    fn now_ns(&self) -> u64;

    /// Non-blocking log forwarding (must be lock-free or bounded/fast).
    fn push_log(&self, node_id: &str, level: &str, message: String);

    /// Safety & topology checks:
    fn is_bus_real_hardware(&self, bus_id: &str) -> bool;
    fn is_safe_mode_unlocked(&self) -> bool;
    /// Validates `owner_id` (if `node:<id>`) / `bus_id` enabled & connected & Live.
    fn validate_owner_bus(&self, owner_id: &str, bus_id: &str) -> Result<(), String>;
}

/// Minimal no-op bridge useful for isolated unit tests.
#[derive(Debug, Default)]
pub struct NoopRtHostBridge;

impl RtHostBridge for NoopRtHostBridge {
    fn send_frame(&self, _frame: CanFrame) -> Result<(), String> {
        Ok(())
    }

    fn encode_signal(
        &self,
        _bus_id: &str,
        message: &str,
        _signals: &HashMap<String, f64>,
    ) -> Result<(u32, bool, bool, Vec<u8>), String> {
        Err(format!("No DBC configured for message '{}'", message))
    }

    fn decode_frame(&self, _bus_id: &str, _id: u32, _data: &[u8]) -> Option<(String, HashMap<String, f64>)> {
        None
    }

    fn sysvar_get(&self, _name: &str) -> Option<SysVarValue> {
        None
    }

    fn sysvar_set(&self, _name: &str, _value: SysVarValue, _source: &str) {}

    fn now_us(&self) -> u64 {
        crate::clock::monotonic_ns() / 1000
    }

    fn now_ns(&self) -> u64 {
        crate::clock::monotonic_ns()
    }

    fn push_log(&self, _node_id: &str, _level: &str, _message: String) {}

    fn is_bus_real_hardware(&self, _bus_id: &str) -> bool {
        false
    }

    fn is_safe_mode_unlocked(&self) -> bool {
        true
    }

    fn validate_owner_bus(&self, _owner_id: &str, _bus_id: &str) -> Result<(), String> {
        Ok(())
    }
}

pub mod testing {
    use super::RtHostBridge;
    use crate::clock::monotonic_ns;
    use canx_codec::DbcDatabase;
    use canx_core::{CanFrame, SysVarValue};
    use parking_lot::{Mutex, RwLock};
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    type TxHook = Arc<dyn Fn(&CanFrame) + Send + Sync>;

    /// Full-featured synchronous mock bridge for unit and E2E tests.
    pub struct MockRtHostBridge {
        pub start_ns: u64,
        pub sent_frames: Mutex<Vec<CanFrame>>,
        pub logs: Mutex<Vec<(String, String, String)>>,
        pub sysvars: RwLock<HashMap<String, SysVarValue>>,
        pub dbcs: RwLock<HashMap<String, DbcDatabase>>,
        pub real_hw_buses: RwLock<HashSet<String>>,
        pub blocked_owners: RwLock<HashSet<String>>,
        pub blocked_buses: RwLock<HashSet<String>>,
        pub safe_mode_unlocked: AtomicBool,
        pub tx_hook: RwLock<Option<TxHook>>,
    }

    impl Default for MockRtHostBridge {
        fn default() -> Self {
            Self::new()
        }
    }

    impl MockRtHostBridge {
        pub fn new() -> Self {
            Self {
                start_ns: monotonic_ns(),
                sent_frames: Mutex::new(Vec::new()),
                logs: Mutex::new(Vec::new()),
                sysvars: RwLock::new(HashMap::new()),
                dbcs: RwLock::new(HashMap::new()),
                real_hw_buses: RwLock::new(HashSet::new()),
                blocked_owners: RwLock::new(HashSet::new()),
                blocked_buses: RwLock::new(HashSet::new()),
                safe_mode_unlocked: AtomicBool::new(true),
                tx_hook: RwLock::new(None),
            }
        }

        pub fn set_dbc(&self, bus_id: impl Into<String>, dbc: DbcDatabase) {
            self.dbcs.write().insert(bus_id.into(), dbc);
        }

        pub fn set_tx_hook(&self, hook: TxHook) {
            *self.tx_hook.write() = Some(hook);
        }

        pub fn take_sent_frames(&self) -> Vec<CanFrame> {
            std::mem::take(&mut *self.sent_frames.lock())
        }

        pub fn sent_count(&self) -> usize {
            self.sent_frames.lock().len()
        }

        pub fn logs_snapshot(&self) -> Vec<(String, String, String)> {
            self.logs.lock().clone()
        }
    }

    impl RtHostBridge for MockRtHostBridge {
        fn send_frame(&self, mut frame: CanFrame) -> Result<(), String> {
            let now = self.now_ns();
            if frame.timestamp_us == 0 {
                frame.timestamp_us = now / 1000;
            }
            if frame.hw_timestamp_ns.is_none() {
                frame.hw_timestamp_ns = Some(now);
            }
            self.sent_frames.lock().push(frame.clone());
            let hook = self.tx_hook.read().clone();
            if let Some(h) = hook {
                h(&frame);
            }
            Ok(())
        }

        fn encode_signal(
            &self,
            bus_id: &str,
            message: &str,
            signals: &HashMap<String, f64>,
        ) -> Result<(u32, bool, bool, Vec<u8>), String> {
            let guard = self.dbcs.read();
            let db = guard
                .get(bus_id)
                .ok_or_else(|| format!("No DBC on bus '{}'", bus_id))?;
            db.encode_frame(message, signals).map_err(|e| e.to_string())
        }

        fn decode_frame(&self, bus_id: &str, id: u32, data: &[u8]) -> Option<(String, HashMap<String, f64>)> {
            let guard = self.dbcs.read();
            let db = guard.get(bus_id)?;
            let dec = db.decode_frame(id, data)?;
            let map = dec
                .signals
                .into_iter()
                .map(|s| (s.name, s.physical_value))
                .collect();
            Some((dec.message_name, map))
        }

        fn sysvar_get(&self, name: &str) -> Option<SysVarValue> {
            self.sysvars.read().get(name).cloned()
        }

        fn sysvar_set(&self, name: &str, value: SysVarValue, _source: &str) {
            self.sysvars.write().insert(name.to_string(), value);
        }

        fn now_us(&self) -> u64 {
            self.now_ns() / 1000
        }

        fn now_ns(&self) -> u64 {
            monotonic_ns().saturating_sub(self.start_ns)
        }

        fn push_log(&self, node_id: &str, level: &str, message: String) {
            self.logs
                .lock()
                .push((node_id.to_string(), level.to_string(), message));
        }

        fn is_bus_real_hardware(&self, bus_id: &str) -> bool {
            self.real_hw_buses.read().contains(bus_id)
        }

        fn is_safe_mode_unlocked(&self) -> bool {
            self.safe_mode_unlocked.load(Ordering::Acquire)
        }

        fn validate_owner_bus(&self, owner_id: &str, bus_id: &str) -> Result<(), String> {
            if self.blocked_owners.read().contains(owner_id) {
                return Err(format!("Owner '{}' is disabled/disconnected", owner_id));
            }
            if self.blocked_buses.read().contains(bus_id) {
                return Err(format!("Bus '{}' is disabled or Replay", bus_id));
            }
            Ok(())
        }
    }
}
