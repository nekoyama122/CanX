use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ScopePoint {
    pub t_sec: f64,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeSeriesWindow {
    pub key: String,
    pub points: Vec<ScopePoint>,
    pub latest: Option<f64>,
    pub min_t_sec: Option<f64>,
    pub max_t_sec: Option<f64>,
    pub total_points: usize,
    pub downsampled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeSignalStats {
    pub key: String,
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub last: f64,
    pub last_t_sec: f64,
}

pub struct ScopeBuffer {
    max_points_per_signal: usize,
    series: RwLock<HashMap<String, VecDeque<ScopePoint>>>,
}

impl ScopeBuffer {
    pub fn new(max_points_per_signal: usize) -> Self {
        Self {
            max_points_per_signal: max_points_per_signal.max(1000),
            series: RwLock::new(HashMap::new()),
        }
    }

    pub fn push(&self, key: &str, timestamp_us: u64, value: f64) {
        let t_sec = (timestamp_us as f64) / 1_000_000.0;
        let mut map = self.series.write();
        if let Some(dq) = map.get_mut(key) {
            push_point_to_deque(dq, self.max_points_per_signal, t_sec, value);
        } else {
            let mut dq = VecDeque::with_capacity(4096);
            dq.push_back(ScopePoint { t_sec, value });
            map.insert(key.to_string(), dq);
        }
    }

    /// Batch-insert multiple `(key, timestamp_us, value)` samples under a single write lock,
    /// avoiding per-signal lock acquisition and avoiding `String` allocation on existing keys.
    pub fn push_batch(&self, items: &[(&str, u64, f64)]) {
        if items.is_empty() {
            return;
        }
        let mut map = self.series.write();
        for &(key, timestamp_us, value) in items {
            let t_sec = (timestamp_us as f64) / 1_000_000.0;
            if let Some(dq) = map.get_mut(key) {
                push_point_to_deque(dq, self.max_points_per_signal, t_sec, value);
            } else {
                let mut dq = VecDeque::with_capacity(4096);
                dq.push_back(ScopePoint { t_sec, value });
                map.insert(key.to_string(), dq);
            }
        }
    }

    pub fn clear(&self) {
        self.series.write().clear();
    }

    pub fn clear_prefix(&self, prefix: &str) {
        self.series.write().retain(|k, _| !k.starts_with(prefix));
    }

    pub fn list_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.series.read().keys().cloned().collect();
        keys.sort();
        keys
    }

    /// Query downsampled waveform window using Min-Max bucket decimation (preserves signal spikes!).
    pub fn query_window(
        &self,
        keys: &[String],
        t_start_sec: Option<f64>,
        t_end_sec: Option<f64>,
        max_points: usize,
    ) -> Vec<ScopeSeriesWindow> {
        let map = self.series.read();
        let max_pts = max_points.max(64);
        let mut out = Vec::with_capacity(keys.len());

        for key in keys {
            let Some(dq) = map.get(key) else {
                out.push(ScopeSeriesWindow {
                    key: key.clone(),
                    points: Vec::new(),
                    latest: None,
                    min_t_sec: None,
                    max_t_sec: None,
                    total_points: 0,
                    downsampled: false,
                });
                continue;
            };
            let latest = dq.back().map(|p| p.value);
            let min_t_sec = dq.front().map(|p| p.t_sec);
            let max_t_sec = dq.back().map(|p| p.t_sec);

            // Binary search start index since `dq` is strictly monotonic in `t_sec` (O(log N + K))!
            // Include 1 preceding boundary point before t_start_sec and 1 trailing point after t_end_sec
            // so step (ZOH) and linear interpolation connect seamlessly to the left/right plot edges.
            let start_idx = if let Some(s) = t_start_sec {
                let first_ge = dq.partition_point(|p| p.t_sec < s);
                first_ge.saturating_sub(1)
            } else {
                0
            };

            let end_idx = if let Some(e) = t_end_sec {
                let first_gt = dq.partition_point(|p| p.t_sec <= e);
                (first_gt + 1).min(dq.len())
            } else {
                dq.len()
            };

            let with_bounds: Vec<ScopePoint> = if start_idx < end_idx {
                dq.range(start_idx..end_idx).copied().collect()
            } else {
                Vec::new()
            };

            let total_points = with_bounds.len();
            let (points, downsampled) = if total_points <= max_pts {
                (with_bounds, false)
            } else {
                (downsample_min_max(&with_bounds, max_pts), true)
            };

            out.push(ScopeSeriesWindow {
                key: key.clone(),
                points,
                latest,
                min_t_sec,
                max_t_sec,
                total_points,
                downsampled,
            });
        }
        out
    }

    pub fn stats(&self, key: &str, last_sec: Option<f64>) -> Option<ScopeSignalStats> {
        let map = self.series.read();
        let dq = map.get(key)?;
        let last_pt = *dq.back()?;
        let min_t = last_sec.map(|w| last_pt.t_sec - w).unwrap_or(f64::NEG_INFINITY);

        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        let mut sum = 0.0;
        let mut count = 0usize;

        for p in dq.iter().rev() {
            if p.t_sec < min_t {
                break;
            }
            if p.value < min_v {
                min_v = p.value;
            }
            if p.value > max_v {
                max_v = p.value;
            }
            sum += p.value;
            count += 1;
        }
        if count == 0 {
            return None;
        }
        Some(ScopeSignalStats {
            key: key.to_string(),
            count,
            min: min_v,
            max: max_v,
            avg: sum / (count as f64),
            last: last_pt.value,
            last_t_sec: last_pt.t_sec,
        })
    }
}

/// Enforce strict monotonic time order and capacity bound on a signal's deque.
#[inline]
fn push_point_to_deque(
    dq: &mut VecDeque<ScopePoint>,
    max_points_per_signal: usize,
    t_sec: f64,
    value: f64,
) {
    if let Some(last) = dq.back() {
        if t_sec < last.t_sec {
            dq.clear();
        }
    }
    if dq.len() >= max_points_per_signal {
        dq.pop_front();
    }
    dq.push_back(ScopePoint { t_sec, value });
}

/// Quantize bucket duration to a stable 1-2-5 time step so historical buckets
/// stay anchored to fixed absolute timestamps and NEVER shift/shimmer as new points arrive.
fn nice_bucket_dt(rough_dt: f64) -> f64 {
    if rough_dt <= 0.0 || !rough_dt.is_finite() {
        return 0.001;
    }
    let mag = 10f64.powf(rough_dt.log10().floor());
    let norm = rough_dt / mag;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    (nice * mag).max(1e-6)
}

fn downsample_min_max(points: &[ScopePoint], max_points: usize) -> Vec<ScopePoint> {
    if points.len() <= max_points || points.is_empty() {
        return points.to_vec();
    }
    let t_first = points.first().unwrap().t_sec;
    let t_last = points.last().unwrap().t_sec;
    let span = t_last - t_first;

    // Fallback for zero-span duplicate timestamps
    if span <= 1e-9 {
        return vec![points[0], *points.last().unwrap()];
    }

    let target_buckets = (max_points / 2).max(1);
    let bucket_dt = nice_bucket_dt(span / (target_buckets as f64));

    let mut result = Vec::with_capacity(max_points + 4);
    let mut i = 0usize;
    while i < points.len() {
        let bucket_id = (points[i].t_sec / bucket_dt).floor() as i64;
        let mut min_p = points[i];
        let mut max_p = points[i];
        i += 1;
        while i < points.len() && ((points[i].t_sec / bucket_dt).floor() as i64) == bucket_id {
            let p = points[i];
            if p.value < min_p.value {
                min_p = p;
            }
            if p.value > max_p.value {
                max_p = p;
            }
            i += 1;
        }
        if min_p.t_sec <= max_p.t_sec {
            result.push(min_p);
            if max_p.t_sec != min_p.t_sec || max_p.value != min_p.value {
                result.push(max_p);
            }
        } else {
            result.push(max_p);
            result.push(min_p);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_query_window_includes_boundary_points_and_metadata() {
        let buf = ScopeBuffer::new(1000);
        for i in 0..10 {
            buf.push("bus::Msg.Sig", i * 1_000_000, i as f64 * 10.0);
        }
        let res = buf.query_window(&["bus::Msg.Sig".to_string()], Some(3.0), Some(6.0), 100);
        assert_eq!(res.len(), 1);
        let w = &res[0];
        assert_eq!(w.min_t_sec, Some(0.0));
        assert_eq!(w.max_t_sec, Some(9.0));
        assert_eq!(w.latest, Some(90.0));
        assert!(!w.downsampled);
        // Should include boundary point at t=2.0, points 3..=6, and trailing boundary at t=7.0
        assert_eq!(w.points.first().unwrap().t_sec, 2.0);
        assert_eq!(w.points.last().unwrap().t_sec, 7.0);
        assert_eq!(w.points.len(), 6);
    }

    #[test]
    fn test_time_aligned_downsampling_keeps_past_points_immutable() {
        let mut pts = Vec::new();
        for i in 0..500 {
            let t = i as f64 * 0.01;
            pts.push(ScopePoint {
                t_sec: t,
                value: (t * 7.0).sin() * 100.0,
            });
        }
        let ds1 = downsample_min_max(&pts[..400], 100);
        let ds2 = downsample_min_max(&pts[..420], 100);
        // Historical points strictly before t=3.5s must be byte-for-byte identical
        let past1: Vec<(f64, f64)> = ds1
            .iter()
            .filter(|p| p.t_sec < 3.5)
            .map(|p| (p.t_sec, p.value))
            .collect();
        let past2: Vec<(f64, f64)> = ds2
            .iter()
            .filter(|p| p.t_sec < 3.5)
            .map(|p| (p.t_sec, p.value))
            .collect();
        assert_eq!(past1, past2);
    }

    #[test]
    fn test_push_backward_timestamp_resets_series() {
        let buf = ScopeBuffer::new(1000);
        buf.push("bus::M.S", 1_000_000, 10.0);
        buf.push("bus::M.S", 2_000_000, 20.0);
        // Restart at t=0.5s
        buf.push("bus::M.S", 500_000, 5.0);
        let res = buf.query_window(&["bus::M.S".to_string()], None, None, 100);
        assert_eq!(res[0].points.len(), 1);
        assert_eq!(res[0].points[0].t_sec, 0.5);
    }

    #[test]
    fn test_push_batch_updates_multiple_keys_and_resets_on_backward_time() {
        let buf = ScopeBuffer::new(1000);
        buf.push_batch(&[
            ("bus::M.A", 1_000_000, 1.0),
            ("bus::M.B", 1_000_000, 2.0),
        ]);
        buf.push_batch(&[
            ("bus::M.A", 2_000_000, 3.0),
            ("bus::M.B", 500_000, 4.0),
        ]);
        let res = buf.query_window(
            &["bus::M.A".to_string(), "bus::M.B".to_string()],
            None,
            None,
            100,
        );
        assert_eq!(res[0].points.len(), 2);
        assert_eq!(res[0].latest, Some(3.0));
        assert_eq!(res[1].points.len(), 1);
        assert_eq!(res[1].points[0].t_sec, 0.5);
        assert_eq!(res[1].latest, Some(4.0));
    }
}
