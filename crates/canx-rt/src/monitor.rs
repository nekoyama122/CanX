use crate::clock::monotonic_ns;
use crate::trigger::ByteMaskMatch;
use canx_core::CanFrame;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use uuid::Uuid;

const LATENCY_SAMPLE_CAP: usize = 4096;

/// Extract effective nanosecond timestamp prioritizing hardware raw timestamp.
/// Returns `(timestamp_ns, uses_hw_timestamp)`.
pub fn effective_frame_ns(frame: &CanFrame) -> (u64, bool) {
    if let Some(hw_ns) = frame.hw_timestamp_ns {
        (hw_ns, true)
    } else {
        (frame.timestamp_us.saturating_mul(1000), false)
    }
}

fn default_tolerance_pct() -> f64 {
    10.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CycleMonitorConfig {
    #[serde(default)]
    pub id: Option<String>,
    pub owner_id: String,
    pub bus_id: String,
    pub can_id: u32,
    pub expected_period_us: u64,
    #[serde(default = "default_tolerance_pct")]
    pub tolerance_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CycleMonitorStats {
    pub id: String,
    pub owner_id: String,
    pub bus_id: String,
    pub can_id: u32,
    pub expected_period_us: u64,
    pub tolerance_pct: f64,
    pub sample_count: u64,
    pub delta_count: u64,
    pub min_us: Option<u64>,
    pub max_us: Option<u64>,
    pub avg_us: f64,
    pub jitter_us: f64,
    pub peak_to_peak_jitter_us: u64,
    pub violations: u64,
    pub dropped_est: u64,
    pub uses_hw_timestamp: bool,
}

#[derive(Debug, Clone)]
struct CycleMonitorEntry {
    id: String,
    config: CycleMonitorConfig,
    last_ts_ns: Option<u64>,
    sample_count: u64,
    delta_count: u64,
    sum_us: u128,
    min_us: Option<u64>,
    max_us: Option<u64>,
    max_abs_dev_us: f64,
    violations: u64,
    dropped_est: u64,
    uses_hw_timestamp: bool,
}

impl CycleMonitorEntry {
    fn observe(&mut self, ts_ns: u64, is_hw: bool) {
        self.sample_count += 1;
        if is_hw {
            self.uses_hw_timestamp = true;
        }
        if let Some(prev_ns) = self.last_ts_ns {
            let delta_us = ts_ns.saturating_sub(prev_ns) / 1000;
            self.delta_count += 1;
            self.sum_us += delta_us as u128;
            self.min_us = Some(self.min_us.map_or(delta_us, |m| m.min(delta_us)));
            self.max_us = Some(self.max_us.map_or(delta_us, |m| m.max(delta_us)));

            let expected = self.config.expected_period_us as f64;
            let abs_dev = (delta_us as f64 - expected).abs();
            if abs_dev > self.max_abs_dev_us {
                self.max_abs_dev_us = abs_dev;
            }
            let allowed_dev = expected * (self.config.tolerance_pct.max(0.0) / 100.0);
            if abs_dev > allowed_dev + 1e-6 {
                self.violations += 1;
            }
            if self.config.expected_period_us > 0 {
                let drop_thresh = (expected * 1.5) as u64;
                if delta_us > drop_thresh {
                    let est = ((delta_us as f64 / expected).round() as u64).saturating_sub(1);
                    self.dropped_est += est;
                }
            }
        }
        self.last_ts_ns = Some(ts_ns);
    }

    fn to_stats(&self) -> CycleMonitorStats {
        let avg_us = if self.delta_count > 0 {
            (self.sum_us as f64) / (self.delta_count as f64)
        } else {
            0.0
        };
        let p2p = match (self.min_us, self.max_us) {
            (Some(lo), Some(hi)) => hi.saturating_sub(lo),
            _ => 0,
        };
        CycleMonitorStats {
            id: self.id.clone(),
            owner_id: self.config.owner_id.clone(),
            bus_id: self.config.bus_id.clone(),
            can_id: self.config.can_id,
            expected_period_us: self.config.expected_period_us,
            tolerance_pct: self.config.tolerance_pct,
            sample_count: self.sample_count,
            delta_count: self.delta_count,
            min_us: self.min_us,
            max_us: self.max_us,
            avg_us,
            jitter_us: self.max_abs_dev_us,
            peak_to_peak_jitter_us: p2p,
            violations: self.violations,
            dropped_est: self.dropped_est,
            uses_hw_timestamp: self.uses_hw_timestamp,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyMonitorConfig {
    #[serde(default)]
    pub id: Option<String>,
    pub owner_id: String,
    pub req_bus_id: String,
    pub req_id: u32,
    pub resp_bus_id: String,
    pub resp_id: u32,
    pub timeout_us: u64,
    #[serde(default)]
    pub req_byte_filter: Option<ByteMaskMatch>,
    #[serde(default)]
    pub resp_byte_filter: Option<ByteMaskMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyMonitorStats {
    pub id: String,
    pub owner_id: String,
    pub req_id: u32,
    pub resp_id: u32,
    pub timeout_us: u64,
    pub sample_count: u64,
    pub min_us: Option<u64>,
    pub max_us: Option<u64>,
    pub avg_us: f64,
    pub p99_us: Option<u64>,
    pub timeouts: u64,
}

#[derive(Debug, Clone)]
struct LatencyMonitorEntry {
    id: String,
    config: LatencyMonitorConfig,
    pending_req_ns: Option<u64>,
    pending_wall_ns: Option<u64>,
    samples_us: VecDeque<u64>,
    sample_count: u64,
    sum_us: u128,
    min_us: Option<u64>,
    max_us: Option<u64>,
    timeouts: u64,
}

impl LatencyMonitorEntry {
    fn check_pending_timeout(&mut self, now_ns: u64) {
        let timeout_ns = self.config.timeout_us.saturating_mul(1000);
        if let Some(req_ns) = self.pending_req_ns {
            if now_ns.saturating_sub(req_ns) > timeout_ns {
                self.timeouts += 1;
                self.pending_req_ns = None;
                self.pending_wall_ns = None;
            }
        }
    }

    fn check_pending_wall_timeout(&mut self, wall_now_ns: u64) {
        let timeout_ns = self.config.timeout_us.saturating_mul(1000);
        if let Some(wall_ns) = self.pending_wall_ns {
            if wall_now_ns.saturating_sub(wall_ns) > timeout_ns {
                self.timeouts += 1;
                self.pending_req_ns = None;
                self.pending_wall_ns = None;
            }
        }
    }

    fn on_frame(&mut self, frame: &CanFrame, ts_ns: u64) {
        let is_req = frame.bus_id == self.config.req_bus_id
            && frame.id == self.config.req_id
            && self
                .config
                .req_byte_filter
                .as_ref()
                .is_none_or(|f| f.matches(&frame.data));

        if is_req {
            self.check_pending_timeout(ts_ns);
            self.pending_req_ns = Some(ts_ns);
            self.pending_wall_ns = Some(monotonic_ns());
            return;
        }

        let is_resp = frame.bus_id == self.config.resp_bus_id
            && frame.id == self.config.resp_id
            && self
                .config
                .resp_byte_filter
                .as_ref()
                .is_none_or(|f| f.matches(&frame.data));

        if is_resp {
            if let Some(req_ns) = self.pending_req_ns.take() {
                self.pending_wall_ns = None;
                let elapsed_us = ts_ns.saturating_sub(req_ns) / 1000;
                if elapsed_us > self.config.timeout_us {
                    self.timeouts += 1;
                } else {
                    if self.samples_us.len() >= LATENCY_SAMPLE_CAP {
                        self.samples_us.pop_front();
                    }
                    self.samples_us.push_back(elapsed_us);
                    self.sample_count += 1;
                    self.sum_us += elapsed_us as u128;
                    self.min_us = Some(self.min_us.map_or(elapsed_us, |m| m.min(elapsed_us)));
                    self.max_us = Some(self.max_us.map_or(elapsed_us, |m| m.max(elapsed_us)));
                }
            }
        }
    }

    fn to_stats(&self) -> LatencyMonitorStats {
        let avg_us = if self.sample_count > 0 {
            (self.sum_us as f64) / (self.sample_count as f64)
        } else {
            0.0
        };
        let p99_us = if self.samples_us.is_empty() {
            None
        } else {
            let mut sorted: Vec<u64> = self.samples_us.iter().copied().collect();
            sorted.sort_unstable();
            let idx = ((sorted.len() as f64 * 0.99).ceil() as usize)
                .saturating_sub(1)
                .min(sorted.len() - 1);
            Some(sorted[idx])
        };
        LatencyMonitorStats {
            id: self.id.clone(),
            owner_id: self.config.owner_id.clone(),
            req_id: self.config.req_id,
            resp_id: self.config.resp_id,
            timeout_us: self.config.timeout_us,
            sample_count: self.sample_count,
            min_us: self.min_us,
            max_us: self.max_us,
            avg_us,
            p99_us,
            timeouts: self.timeouts,
        }
    }
}

pub struct TimingMonitorRegistry {
    cycle_monitors: Mutex<HashMap<String, CycleMonitorEntry>>,
    latency_monitors: Mutex<HashMap<String, LatencyMonitorEntry>>,
}

impl Default for TimingMonitorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TimingMonitorRegistry {
    pub fn new() -> Self {
        Self {
            cycle_monitors: Mutex::new(HashMap::new()),
            latency_monitors: Mutex::new(HashMap::new()),
        }
    }

    pub fn add_cycle(&self, mut cfg: CycleMonitorConfig) -> Result<String, String> {
        if cfg.expected_period_us == 0 {
            return Err("CycleMonitor expected_period_us must be > 0".to_string());
        }
        let id = cfg
            .id
            .take()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("cmon_{}", Uuid::new_v4().simple()));
        let entry = CycleMonitorEntry {
            id: id.clone(),
            config: cfg,
            last_ts_ns: None,
            sample_count: 0,
            delta_count: 0,
            sum_us: 0,
            min_us: None,
            max_us: None,
            max_abs_dev_us: 0.0,
            violations: 0,
            dropped_est: 0,
            uses_hw_timestamp: false,
        };
        self.cycle_monitors.lock().insert(id.clone(), entry);
        Ok(id)
    }

    pub fn add_latency(&self, mut cfg: LatencyMonitorConfig) -> Result<String, String> {
        if cfg.timeout_us == 0 {
            return Err("LatencyMonitor timeout_us must be > 0".to_string());
        }
        let id = cfg
            .id
            .take()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("lmon_{}", Uuid::new_v4().simple()));
        let entry = LatencyMonitorEntry {
            id: id.clone(),
            config: cfg,
            pending_req_ns: None,
            pending_wall_ns: None,
            samples_us: VecDeque::with_capacity(64),
            sample_count: 0,
            sum_us: 0,
            min_us: None,
            max_us: None,
            timeouts: 0,
        };
        self.latency_monitors.lock().insert(id.clone(), entry);
        Ok(id)
    }

    pub fn remove(&self, monitor_id: &str) -> bool {
        let c = self.cycle_monitors.lock().remove(monitor_id).is_some();
        let l = self.latency_monitors.lock().remove(monitor_id).is_some();
        c || l
    }

    pub fn remove_by_owner(&self, owner_id: &str) -> usize {
        let mut cm = self.cycle_monitors.lock();
        let cb = cm.len();
        cm.retain(|_, v| v.config.owner_id != owner_id);
        let cr = cb - cm.len();
        drop(cm);

        let mut lm = self.latency_monitors.lock();
        let lb = lm.len();
        lm.retain(|_, v| v.config.owner_id != owner_id);
        let lr = lb - lm.len();
        cr + lr
    }

    pub fn clear(&self) {
        self.cycle_monitors.lock().clear();
        self.latency_monitors.lock().clear();
    }

    pub fn on_frame(&self, frame: &CanFrame) {
        let (ts_ns, is_hw) = effective_frame_ns(frame);
        {
            let mut cm = self.cycle_monitors.lock();
            for entry in cm.values_mut() {
                if entry.config.bus_id == frame.bus_id && entry.config.can_id == frame.id {
                    entry.observe(ts_ns, is_hw);
                }
            }
        }
        {
            let mut lm = self.latency_monitors.lock();
            for entry in lm.values_mut() {
                entry.on_frame(frame, ts_ns);
            }
        }
    }

    pub fn check_timeouts(&self, now_ns: u64) {
        let mut lm = self.latency_monitors.lock();
        for entry in lm.values_mut() {
            entry.check_pending_timeout(now_ns);
        }
    }

    pub fn check_wall_timeouts(&self, wall_now_ns: u64) {
        let mut lm = self.latency_monitors.lock();
        for entry in lm.values_mut() {
            entry.check_pending_wall_timeout(wall_now_ns);
        }
    }

    pub fn next_wall_timeout_ns(&self) -> Option<u64> {
        let lm = self.latency_monitors.lock();
        lm.values()
            .filter_map(|e| {
                e.pending_wall_ns
                    .map(|w| w.saturating_add(e.config.timeout_us.saturating_mul(1000)))
            })
            .min()
    }

    pub fn cycle_stats(&self) -> Vec<CycleMonitorStats> {
        let guard = self.cycle_monitors.lock();
        let mut list: Vec<CycleMonitorStats> = guard.values().map(|e| e.to_stats()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    pub fn latency_stats(&self, wall_now_ns: Option<u64>) -> Vec<LatencyMonitorStats> {
        let mut guard = self.latency_monitors.lock();
        if let Some(ns) = wall_now_ns {
            for entry in guard.values_mut() {
                entry.check_pending_wall_timeout(ns);
            }
        }
        let mut list: Vec<LatencyMonitorStats> = guard.values().map(|e| e.to_stats()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cycle_monitor_hw_ts_violations_and_dropped() {
        let reg = TimingMonitorRegistry::new();
        let id = reg
            .add_cycle(CycleMonitorConfig {
                id: None,
                owner_id: "auto:1".into(),
                bus_id: "bus0".into(),
                can_id: 0x100,
                expected_period_us: 10_000,
                tolerance_pct: 10.0,
            })
            .unwrap();

        let timestamps_ns = [
            0u64,
            10_000_000,
            20_200_000, // 10_200us -> ok (<=10%)
            32_000_000, // 11_800us -> violation (>11_000us)
            52_000_000, // 20_000us -> violation + 1 dropped frame est
        ];
        for ts in timestamps_ns {
            let f = CanFrame::new_data("bus0", 0x100, vec![1], false, false, "test")
                .with_hw_timestamp_ns(Some(ts));
            reg.on_frame(&f);
        }

        let stats = reg
            .cycle_stats()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap();
        assert!(stats.uses_hw_timestamp);
        assert_eq!(stats.sample_count, 5);
        assert_eq!(stats.delta_count, 4);
        assert_eq!(stats.min_us, Some(10_000));
        assert_eq!(stats.max_us, Some(20_000));
        assert_eq!(stats.peak_to_peak_jitter_us, 10_000);
        assert_eq!(stats.violations, 2);
        assert_eq!(stats.dropped_est, 1);
    }

    #[test]
    fn test_latency_monitor_p99_and_timeout() {
        let reg = TimingMonitorRegistry::new();
        let id = reg
            .add_latency(LatencyMonitorConfig {
                id: None,
                owner_id: "auto:1".into(),
                req_bus_id: "bus0".into(),
                req_id: 0x7E0,
                resp_bus_id: "bus0".into(),
                resp_id: 0x7E8,
                timeout_us: 5_000,
                req_byte_filter: None,
                resp_byte_filter: None,
            })
            .unwrap();

        for i in 1..=100u64 {
            let req_ns = i * 100_000_000;
            let rtt_us = i * 40; // 40us .. 4000us
            let resp_ns = req_ns + rtt_us * 1000;
            reg.on_frame(
                &CanFrame::new_data("bus0", 0x7E0, vec![1], false, false, "req")
                    .with_hw_timestamp_ns(Some(req_ns)),
            );
            reg.on_frame(
                &CanFrame::new_data("bus0", 0x7E8, vec![2], false, false, "resp")
                    .with_hw_timestamp_ns(Some(resp_ns)),
            );
        }

        // Unanswered request that times out
        reg.on_frame(
            &CanFrame::new_data("bus0", 0x7E0, vec![1], false, false, "req")
                .with_hw_timestamp_ns(Some(20_000_000_000)),
        );
        reg.check_timeouts(20_010_000_000);

        let st = reg
            .latency_stats(None)
            .into_iter()
            .find(|s| s.id == id)
            .unwrap();
        assert_eq!(st.sample_count, 100);
        assert_eq!(st.min_us, Some(40));
        assert_eq!(st.max_us, Some(4000));
        assert_eq!(st.p99_us, Some(3960));
        assert_eq!(st.timeouts, 1);
    }
}
