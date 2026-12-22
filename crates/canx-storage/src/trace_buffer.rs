use canx_codec::DecodedSignal;
use canx_core::CanFrame;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEntry {
    pub seq: u64,
    pub frame: CanFrame,
    pub message_name: Option<String>,
    pub signals: Vec<DecodedSignal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixedTraceRow {
    pub entry: TraceEntry,
    pub count: u64,
    pub delta_us: u64,
    /// Bitmask of bytes (first 64 bytes) that changed compared to previous frame with same (bus_id, id)
    pub changed_byte_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalStatRow {
    pub name: String,
    pub unit: String,
    pub count: u64,
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub last: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceStatRow {
    pub bus_id: String,
    pub channel: u8,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub message_name: Option<String>,
    pub count: u64,
    pub delta_count: u64,
    pub min_delta_us: Option<u64>,
    pub max_delta_us: Option<u64>,
    pub avg_delta_us: Option<f64>,
    pub last_delta_us: Option<u64>,
    pub first_timestamp_us: u64,
    pub last_timestamp_us: u64,
    pub signals: Vec<SignalStatRow>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TraceQuery {
    #[serde(default)]
    pub bus_ids: Vec<String>,
    #[serde(default)]
    pub id_hex: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TracePage {
    pub total: usize,
    pub entries: Vec<TraceEntry>,
}

struct SignalStatAcc {
    name: String,
    unit: String,
    count: u64,
    min: f64,
    max: f64,
    sum: f64,
    last: f64,
}

impl SignalStatAcc {
    fn new(sig: &DecodedSignal) -> Self {
        let v = sig.physical_value;
        Self {
            name: sig.name.clone(),
            unit: sig.unit.clone(),
            count: 1,
            min: v,
            max: v,
            sum: v,
            last: v,
        }
    }

    fn update(&mut self, sig: &DecodedSignal) {
        let v = sig.physical_value;
        self.count += 1;
        if v < self.min {
            self.min = v;
        }
        if v > self.max {
            self.max = v;
        }
        self.sum += v;
        self.last = v;
        if self.unit.is_empty() && !sig.unit.is_empty() {
            self.unit = sig.unit.clone();
        }
    }

    fn to_row(&self) -> SignalStatRow {
        SignalStatRow {
            name: self.name.clone(),
            unit: self.unit.clone(),
            count: self.count,
            min: self.min,
            max: self.max,
            avg: if self.count > 0 {
                self.sum / self.count as f64
            } else {
                0.0
            },
            last: self.last,
        }
    }
}

struct MessageStatAcc {
    bus_id: String,
    channel: u8,
    id: u32,
    is_extended: bool,
    is_fd: bool,
    message_name: Option<String>,
    count: u64,
    delta_count: u64,
    min_delta_us: u64,
    max_delta_us: u64,
    sum_delta_us: u128,
    last_delta_us: Option<u64>,
    first_timestamp_us: u64,
    last_timestamp_us: u64,
    signals: BTreeMap<String, SignalStatAcc>,
}

impl MessageStatAcc {
    fn new(frame: &CanFrame, message_name: &Option<String>, signals: &[DecodedSignal]) -> Self {
        let mut sig_map = BTreeMap::new();
        for s in signals {
            if s.physical_value.is_finite() {
                sig_map.insert(s.name.clone(), SignalStatAcc::new(s));
            }
        }
        Self {
            bus_id: frame.bus_id.clone(),
            channel: frame.channel,
            id: frame.id,
            is_extended: frame.is_extended,
            is_fd: frame.is_fd,
            message_name: message_name.clone(),
            count: 1,
            delta_count: 0,
            min_delta_us: u64::MAX,
            max_delta_us: 0,
            sum_delta_us: 0,
            last_delta_us: None,
            first_timestamp_us: frame.timestamp_us,
            last_timestamp_us: frame.timestamp_us,
            signals: sig_map,
        }
    }

    fn update(&mut self, frame: &CanFrame, message_name: &Option<String>, signals: &[DecodedSignal]) {
        self.count += 1;
        self.channel = frame.channel;
        self.is_extended = frame.is_extended;
        self.is_fd = frame.is_fd;
        if self.message_name.is_none() && message_name.is_some() {
            self.message_name = message_name.clone();
        }
        // Ignore backward timestamps (e.g. Replay loop reset to 0) so Min/Max/Avg stay clean
        if frame.timestamp_us >= self.last_timestamp_us {
            let delta = frame.timestamp_us - self.last_timestamp_us;
            self.delta_count += 1;
            if delta < self.min_delta_us {
                self.min_delta_us = delta;
            }
            if delta > self.max_delta_us {
                self.max_delta_us = delta;
            }
            self.sum_delta_us += delta as u128;
            self.last_delta_us = Some(delta);
        }
        self.last_timestamp_us = frame.timestamp_us;

        for s in signals {
            if !s.physical_value.is_finite() {
                continue;
            }
            if let Some(acc) = self.signals.get_mut(&s.name) {
                acc.update(s);
            } else {
                self.signals.insert(s.name.clone(), SignalStatAcc::new(s));
            }
        }
    }

    fn to_row(&self) -> TraceStatRow {
        let (min_delta_us, max_delta_us, avg_delta_us) = if self.delta_count > 0 {
            (
                Some(self.min_delta_us),
                Some(self.max_delta_us),
                Some(self.sum_delta_us as f64 / self.delta_count as f64),
            )
        } else {
            (None, None, None)
        };
        TraceStatRow {
            bus_id: self.bus_id.clone(),
            channel: self.channel,
            id: self.id,
            is_extended: self.is_extended,
            is_fd: self.is_fd,
            message_name: self.message_name.clone(),
            count: self.count,
            delta_count: self.delta_count,
            min_delta_us,
            max_delta_us,
            avg_delta_us,
            last_delta_us: self.last_delta_us,
            first_timestamp_us: self.first_timestamp_us,
            last_timestamp_us: self.last_timestamp_us,
            signals: self.signals.values().map(SignalStatAcc::to_row).collect(),
        }
    }
}

struct TraceInner {
    max_entries: usize,
    next_seq: u64,
    ring: VecDeque<TraceEntry>,
    fixed: BTreeMap<(String, u32), FixedTraceRow>,
    stats: BTreeMap<(String, u32), MessageStatAcc>,
}

pub struct TraceBuffer {
    inner: RwLock<TraceInner>,
}

impl TraceBuffer {
    pub fn new(max_entries: usize) -> Self {
        Self {
            inner: RwLock::new(TraceInner {
                max_entries: max_entries.max(1000),
                next_seq: 1,
                ring: VecDeque::with_capacity(max_entries.min(65536)),
                fixed: BTreeMap::new(),
                stats: BTreeMap::new(),
            }),
        }
    }

    pub fn push(
        &self,
        frame: CanFrame,
        message_name: Option<String>,
        signals: Vec<DecodedSignal>,
    ) -> TraceEntry {
        let mut inner = self.inner.write();
        let seq = inner.next_seq;
        inner.next_seq += 1;

        let entry = TraceEntry {
            seq,
            frame: frame.clone(),
            message_name,
            signals,
        };

        let key = (frame.bus_id.clone(), frame.id);
        if let Some(existing) = inner.fixed.get_mut(&key) {
            let delta_us = frame
                .timestamp_us
                .saturating_sub(existing.entry.frame.timestamp_us);
            let mut changed = Vec::new();
            for (i, &b) in frame.data.iter().enumerate() {
                if existing.entry.frame.data.get(i).copied() != Some(b) {
                    changed.push(i);
                }
            }
            existing.count += 1;
            existing.delta_us = delta_us;
            existing.changed_byte_indices = changed;
            existing.entry = entry.clone();
        } else {
            inner.fixed.insert(
                key.clone(),
                FixedTraceRow {
                    entry: entry.clone(),
                    count: 1,
                    delta_us: 0,
                    changed_byte_indices: Vec::new(),
                },
            );
        }

        if let Some(acc) = inner.stats.get_mut(&key) {
            acc.update(&entry.frame, &entry.message_name, &entry.signals);
        } else {
            inner.stats.insert(
                key,
                MessageStatAcc::new(&entry.frame, &entry.message_name, &entry.signals),
            );
        }

        if inner.ring.len() >= inner.max_entries {
            inner.ring.pop_front();
        }
        inner.ring.push_back(entry.clone());
        entry
    }

    pub fn clear(&self) {
        let mut inner = self.inner.write();
        inner.ring.clear();
        inner.fixed.clear();
        inner.stats.clear();
    }

    pub fn clear_bus(&self, bus_id: &str) {
        let mut inner = self.inner.write();
        inner.ring.retain(|e| e.frame.bus_id != bus_id);
        inner.fixed.retain(|(b, _), _| b != bus_id);
        inner.stats.retain(|(b, _), _| b != bus_id);
    }

    pub fn reset_statistics(&self, bus_id: Option<&str>) {
        let mut inner = self.inner.write();
        if let Some(b) = bus_id {
            inner.stats.retain(|(k_bus, _), _| k_bus != b);
        } else {
            inner.stats.clear();
        }
    }

    pub fn query_statistics(&self, bus_ids: &[String]) -> Vec<TraceStatRow> {
        let inner = self.inner.read();
        inner
            .stats
            .values()
            .filter(|acc| bus_ids.is_empty() || bus_ids.contains(&acc.bus_id))
            .map(MessageStatAcc::to_row)
            .collect()
    }

    pub fn snapshot_frames(&self, bus_id: Option<&str>) -> Vec<CanFrame> {
        let inner = self.inner.read();
        inner
            .ring
            .iter()
            .filter(|e| bus_id.map_or(true, |b| e.frame.bus_id == b))
            .map(|e| e.frame.clone())
            .collect()
    }

    pub fn query_chronological(&self, q: &TraceQuery) -> TracePage {
        let inner = self.inner.read();
        let id_filter = q.id_hex.as_ref().and_then(|s| {
            let clean = s.trim().trim_start_matches("0x").trim_start_matches("0X");
            if clean.is_empty() {
                None
            } else {
                u32::from_str_radix(clean, 16).ok()
            }
        });
        let text_lower = q
            .text
            .as_ref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let matched: Vec<&TraceEntry> = inner
            .ring
            .iter()
            .filter(|e| {
                if !q.bus_ids.is_empty() && !q.bus_ids.contains(&e.frame.bus_id) {
                    return false;
                }
                if let Some(id) = id_filter {
                    if e.frame.id != id {
                        return false;
                    }
                }
                if let Some(ref txt) = text_lower {
                    let msg_match = e
                        .message_name
                        .as_ref()
                        .map_or(false, |m| m.to_ascii_lowercase().contains(txt));
                    let sig_match = e
                        .signals
                        .iter()
                        .any(|s| s.name.to_ascii_lowercase().contains(txt));
                    let src_match = e.frame.source.to_ascii_lowercase().contains(txt);
                    let id_str = format!("{:x}", e.frame.id);
                    if !msg_match && !sig_match && !src_match && !id_str.contains(txt) {
                        return false;
                    }
                }
                true
            })
            .collect();

        let total = matched.len();
        let limit = q.limit.unwrap_or(200).min(2000);
        // If offset is None, return the latest `limit` entries (tail mode)
        let entries = if let Some(offset) = q.offset {
            matched
                .into_iter()
                .skip(offset)
                .take(limit)
                .cloned()
                .collect()
        } else {
            let start = total.saturating_sub(limit);
            matched.into_iter().skip(start).cloned().collect()
        };

        TracePage { total, entries }
    }

    pub fn query_fixed(&self, bus_ids: &[String]) -> Vec<FixedTraceRow> {
        let inner = self.inner.read();
        inner
            .fixed
            .values()
            .filter(|row| bus_ids.is_empty() || bus_ids.contains(&row.entry.frame.bus_id))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_frame(bus: &str, id: u32, ts_us: u64) -> CanFrame {
        let mut f = CanFrame::new_data(bus, id, vec![1, 2, 3, 4], false, false, "test");
        f.timestamp_us = ts_us;
        f
    }

    fn make_signal(name: &str, val: f64, unit: &str) -> DecodedSignal {
        DecodedSignal {
            name: name.to_string(),
            raw_value: val as i64,
            physical_value: val,
            unit: unit.to_string(),
            value_label: None,
        }
    }

    #[test]
    fn test_trace_statistics_cycle_and_signals() {
        let buf = TraceBuffer::new(1000);
        buf.push(
            make_frame("bus1", 0x120, 10_000),
            Some("BMS_Status".into()),
            vec![make_signal("PackVolt", 350.0, "V")],
        );
        buf.push(
            make_frame("bus1", 0x120, 20_000), // delta = 10_000 us
            Some("BMS_Status".into()),
            vec![make_signal("PackVolt", 360.0, "V")],
        );
        buf.push(
            make_frame("bus1", 0x120, 50_000), // delta = 30_000 us
            Some("BMS_Status".into()),
            vec![make_signal("PackVolt", 370.0, "V")],
        );
        // Simulate replay loop backward timestamp -> must not corrupt min_delta_us to 0
        buf.push(
            make_frame("bus1", 0x120, 5_000),
            Some("BMS_Status".into()),
            vec![make_signal("PackVolt", 360.0, "V")],
        );

        let stats = buf.query_statistics(&["bus1".into()]);
        assert_eq!(stats.len(), 1);
        let row = &stats[0];
        assert_eq!(row.count, 4);
        assert_eq!(row.delta_count, 2);
        assert_eq!(row.min_delta_us, Some(10_000));
        assert_eq!(row.max_delta_us, Some(30_000));
        assert!((row.avg_delta_us.unwrap() - 20_000.0).abs() < 1e-6);

        assert_eq!(row.signals.len(), 1);
        let sig = &row.signals[0];
        assert_eq!(sig.count, 4);
        assert!((sig.min - 350.0).abs() < 1e-6);
        assert!((sig.max - 370.0).abs() < 1e-6);
        assert!((sig.avg - 360.0).abs() < 1e-6);

        buf.reset_statistics(Some("bus1"));
        assert!(buf.query_statistics(&["bus1".into()]).is_empty());
        // Trace ring buffer should still retain frames after reset_statistics
        assert_eq!(buf.snapshot_frames(Some("bus1")).len(), 4);
    }
}
