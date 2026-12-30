use canx_codec::DecodedSignal;
use canx_core::CanFrame;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};

const MAX_UNIQUE_TRACE_KEYS: usize = 16_384;

#[inline]
fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.len() > h.len() {
        return false;
    }
    h.windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower.iter()).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

#[inline]
fn wildcard_match_ci(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < text.len() {
        if p < pattern.len()
            && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&text[t]))
        {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(sp) = star_idx {
            p = sp + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

struct SearchToken {
    bytes_lower: Vec<u8>,
    is_glob: bool,
}

fn compile_search_tokens(raw: &str) -> Vec<SearchToken> {
    raw.split_whitespace()
        .filter(|s| !s.is_empty())
        .map(|tok| {
            let is_glob = tok.contains('*') || tok.contains('?');
            let mut bytes_lower = tok.to_ascii_lowercase().into_bytes();
            if is_glob && bytes_lower.starts_with(b"*") && !bytes_lower.ends_with(b"*") {
                bytes_lower.push(b'*');
            }
            SearchToken {
                bytes_lower,
                is_glob,
            }
        })
        .collect()
}

#[inline]
fn token_matches_str(tok: &SearchToken, text: &str) -> bool {
    if tok.is_glob {
        wildcard_match_ci(&tok.bytes_lower, text.as_bytes())
    } else {
        contains_ascii_ci(text, &tok.bytes_lower)
    }
}

#[inline]
fn token_matches_id_hex(tok: &SearchToken, id: u32) -> bool {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 10];
    buf[0] = b'0';
    buf[1] = b'x';
    let mut hex_rev = [0u8; 8];
    let mut v = id;
    let mut len = 0usize;
    if v == 0 {
        hex_rev[0] = b'0';
        len = 1;
    } else {
        while v > 0 {
            hex_rev[len] = HEX[(v & 0xF) as usize];
            len += 1;
            v >>= 4;
        }
    }
    for i in 0..len {
        buf[2 + i] = hex_rev[len - 1 - i];
    }
    let bare = &buf[2..2 + len];
    let prefixed = &buf[..2 + len];
    if tok.is_glob {
        wildcard_match_ci(&tok.bytes_lower, bare) || wildcard_match_ci(&tok.bytes_lower, prefixed)
    } else {
        let bare_str = std::str::from_utf8(bare).unwrap_or("");
        let pref_str = std::str::from_utf8(prefixed).unwrap_or("");
        contains_ascii_ci(bare_str, &tok.bytes_lower)
            || contains_ascii_ci(pref_str, &tok.bytes_lower)
    }
}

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
    #[serde(default)]
    pub is_error: bool,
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
    is_error: bool,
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
            is_error: frame.is_error,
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
            is_error: self.is_error,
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
    bus_counts: HashMap<String, usize>,
    fixed: HashMap<String, BTreeMap<(u32, bool), FixedTraceRow>>,
    stats: HashMap<String, BTreeMap<(u32, bool), MessageStatAcc>>,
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
                bus_counts: HashMap::new(),
                fixed: HashMap::new(),
                stats: HashMap::new(),
            }),
        }
    }

    pub fn push(
        &self,
        frame: CanFrame,
        message_name: Option<String>,
        signals: Vec<DecodedSignal>,
    ) -> TraceEntry {
        self.push_inner(frame, message_name, signals, true)
            .expect("push_inner with return_entry=true always returns Some")
    }

    /// Push a frame into Trace buffers without cloning a return `TraceEntry` for callers
    /// that do not need the entry back (hot path in `CanxEngine`).
    pub fn push_discard(
        &self,
        frame: CanFrame,
        message_name: Option<String>,
        signals: Vec<DecodedSignal>,
    ) {
        let _ = self.push_inner(frame, message_name, signals, false);
    }

    fn push_inner(
        &self,
        frame: CanFrame,
        message_name: Option<String>,
        signals: Vec<DecodedSignal>,
        return_entry: bool,
    ) -> Option<TraceEntry> {
        let mut inner = self.inner.write();
        let seq = inner.next_seq;
        inner.next_seq += 1;

        let entry = TraceEntry {
            seq,
            frame,
            message_name,
            signals,
        };

        let sub_key = (entry.frame.id, entry.frame.is_error);
        let bus_str = entry.frame.bus_id.as_str();

        if let Some(existing) = inner
            .fixed
            .get_mut(bus_str)
            .and_then(|m| m.get_mut(&sub_key))
        {
            let delta_us = entry
                .frame
                .timestamp_us
                .saturating_sub(existing.entry.frame.timestamp_us);
            let mut changed = Vec::new();
            for (i, &b) in entry.frame.data.iter().enumerate() {
                if existing.entry.frame.data.get(i).copied() != Some(b) {
                    changed.push(i);
                }
            }
            existing.count += 1;
            existing.delta_us = delta_us;
            existing.changed_byte_indices = changed;
            existing.entry = entry.clone();
        } else {
            let fixed_total: usize = inner.fixed.values().map(BTreeMap::len).sum();
            if fixed_total < MAX_UNIQUE_TRACE_KEYS {
                let row = FixedTraceRow {
                    entry: entry.clone(),
                    count: 1,
                    delta_us: 0,
                    changed_byte_indices: Vec::new(),
                };
                if let Some(bus_map) = inner.fixed.get_mut(bus_str) {
                    bus_map.insert(sub_key, row);
                } else {
                    let mut bus_map = BTreeMap::new();
                    bus_map.insert(sub_key, row);
                    inner.fixed.insert(entry.frame.bus_id.clone(), bus_map);
                }
            }
        }

        if let Some(acc) = inner
            .stats
            .get_mut(bus_str)
            .and_then(|m| m.get_mut(&sub_key))
        {
            acc.update(&entry.frame, &entry.message_name, &entry.signals);
        } else {
            let stats_total: usize = inner.stats.values().map(BTreeMap::len).sum();
            if stats_total < MAX_UNIQUE_TRACE_KEYS {
                let acc = MessageStatAcc::new(&entry.frame, &entry.message_name, &entry.signals);
                if let Some(bus_map) = inner.stats.get_mut(bus_str) {
                    bus_map.insert(sub_key, acc);
                } else {
                    let mut bus_map = BTreeMap::new();
                    bus_map.insert(sub_key, acc);
                    inner.stats.insert(entry.frame.bus_id.clone(), bus_map);
                }
            }
        }

        if inner.ring.len() >= inner.max_entries {
            if let Some(evicted) = inner.ring.pop_front() {
                if let Some(cnt) = inner.bus_counts.get_mut(evicted.frame.bus_id.as_str()) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        inner.bus_counts.remove(evicted.frame.bus_id.as_str());
                    }
                }
            }
        }
        if let Some(cnt) = inner.bus_counts.get_mut(entry.frame.bus_id.as_str()) {
            *cnt += 1;
        } else {
            inner.bus_counts.insert(entry.frame.bus_id.clone(), 1);
        }

        if return_entry {
            inner.ring.push_back(entry.clone());
            Some(entry)
        } else {
            inner.ring.push_back(entry);
            None
        }
    }

    pub fn clear(&self) {
        let mut inner = self.inner.write();
        inner.ring.clear();
        inner.bus_counts.clear();
        inner.fixed.clear();
        inner.stats.clear();
    }

    pub fn clear_bus(&self, bus_id: &str) {
        let mut inner = self.inner.write();
        inner.ring.retain(|e| e.frame.bus_id != bus_id);
        inner.bus_counts.remove(bus_id);
        inner.fixed.remove(bus_id);
        inner.stats.remove(bus_id);
    }

    pub fn reset_statistics(&self, bus_id: Option<&str>) {
        let mut inner = self.inner.write();
        if let Some(b) = bus_id {
            inner.stats.remove(b);
        } else {
            inner.stats.clear();
        }
    }

    pub fn query_statistics(&self, bus_ids: &[String]) -> Vec<TraceStatRow> {
        let inner = self.inner.read();
        let mut keys: Vec<&String> = if bus_ids.is_empty() {
            inner.stats.keys().collect()
        } else {
            inner.stats.keys().filter(|k| bus_ids.contains(k)).collect()
        };
        keys.sort();
        let mut out = Vec::new();
        for k in keys {
            if let Some(map) = inner.stats.get(k.as_str()) {
                out.extend(map.values().map(MessageStatAcc::to_row));
            }
        }
        out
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
        let search_tokens = q
            .text
            .as_deref()
            .map(compile_search_tokens)
            .filter(|v| !v.is_empty());

        let limit = q.limit.unwrap_or(200).min(2000);
        let has_bus_filter = !q.bus_ids.is_empty();

        // Fast O(limit) reverse tail path when no ID/text search filter is active!
        if q.offset.is_none() && id_filter.is_none() && search_tokens.is_none() {
            let total = if has_bus_filter {
                let mut sum = 0usize;
                for (i, b) in q.bus_ids.iter().enumerate() {
                    if !q.bus_ids[..i].contains(b) {
                        sum += inner.bus_counts.get(b).copied().unwrap_or(0);
                    }
                }
                sum
            } else {
                inner.ring.len()
            };

            let mut entries = Vec::with_capacity(limit.min(total));
            for e in inner.ring.iter().rev() {
                if has_bus_filter && !q.bus_ids.contains(&e.frame.bus_id) {
                    continue;
                }
                entries.push(e.clone());
                if entries.len() >= limit {
                    break;
                }
            }
            entries.reverse();
            return TracePage { total, entries };
        }

        let matches = |e: &TraceEntry| -> bool {
            if has_bus_filter && !q.bus_ids.contains(&e.frame.bus_id) {
                return false;
            }
            if let Some(id) = id_filter {
                if e.frame.id != id {
                    return false;
                }
            }
            if let Some(ref tokens) = search_tokens {
                for tok in tokens {
                    let msg_match = e
                        .message_name
                        .as_ref()
                        .map_or(false, |m| token_matches_str(tok, m));
                    let sig_match = e
                        .signals
                        .iter()
                        .any(|s| token_matches_str(tok, &s.name));
                    let src_match = token_matches_str(tok, &e.frame.source);
                    let err_match = e.frame.is_error && token_matches_str(tok, "error frame");
                    if !msg_match
                        && !sig_match
                        && !src_match
                        && !err_match
                        && !token_matches_id_hex(tok, e.frame.id)
                    {
                        return false;
                    }
                }
            }
            true
        };

        if let Some(offset) = q.offset {
            let mut total = 0usize;
            let mut entries = Vec::with_capacity(limit);
            for e in inner.ring.iter() {
                if !matches(e) {
                    continue;
                }
                if total >= offset && entries.len() < limit {
                    entries.push(e.clone());
                }
                total += 1;
            }
            TracePage { total, entries }
        } else {
            // Tail mode with filter: reverse scan so we never allocate a 200k Vec<&TraceEntry>
            let mut total = 0usize;
            let mut entries = Vec::with_capacity(limit);
            for e in inner.ring.iter().rev() {
                if !matches(e) {
                    continue;
                }
                if entries.len() < limit {
                    entries.push(e.clone());
                }
                total += 1;
            }
            entries.reverse();
            TracePage { total, entries }
        }
    }

    pub fn query_fixed(&self, bus_ids: &[String]) -> Vec<FixedTraceRow> {
        let inner = self.inner.read();
        let mut keys: Vec<&String> = if bus_ids.is_empty() {
            inner.fixed.keys().collect()
        } else {
            inner.fixed.keys().filter(|k| bus_ids.contains(k)).collect()
        };
        keys.sort();
        let mut out = Vec::new();
        for k in keys {
            if let Some(map) = inner.fixed.get(k.as_str()) {
                out.extend(map.values().cloned());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canx_core::FrameDirection;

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

    #[test]
    fn test_fast_tail_scan_bus_counts_and_ci_text_search() {
        let buf = TraceBuffer::new(1000);
        // Push 1200 frames across two buses so ring eviction (max=1000) exercises bus_counts decrements
        for i in 0..1200u64 {
            let bus = if i % 3 == 0 { "bus_a" } else { "bus_b" };
            let id = if i % 3 == 0 { 0x1A5 } else { 0x2F0 };
            let name = if i % 3 == 0 { "Engine_Data" } else { "BMS_Pack" };
            buf.push(
                make_frame(bus, id, i * 1000),
                Some(name.into()),
                vec![make_signal("TorqueNm", i as f64, "Nm")],
            );
        }

        // Fast tail path with per-bus O(1) total count
        let page_a = buf.query_chronological(&TraceQuery {
            bus_ids: vec!["bus_a".into()],
            limit: Some(5),
            ..Default::default()
        });
        assert_eq!(page_a.entries.len(), 5);
        assert!(page_a.entries.windows(2).all(|w| w[0].seq < w[1].seq));
        assert_eq!(page_a.total, buf.snapshot_frames(Some("bus_a")).len());

        // Zero-allocation ASCII case-insensitive search (by msg name & hex ID)
        let page_txt = buf.query_chronological(&TraceQuery {
            text: Some("1a5".into()),
            limit: Some(10),
            ..Default::default()
        });
        assert_eq!(page_txt.entries.len(), 10);
        assert_eq!(page_txt.total, page_a.total);

        let page_sig = buf.query_chronological(&TraceQuery {
            bus_ids: vec!["bus_b".into()],
            text: Some("torquenm".into()),
            limit: Some(4),
            ..Default::default()
        });
        assert_eq!(page_sig.entries.len(), 4);
        assert_eq!(page_sig.total, buf.snapshot_frames(Some("bus_b")).len());
    }

    #[test]
    fn test_error_frame_non_collision_with_id_zero_and_text_search() {
        let buf = TraceBuffer::new(1000);

        // Valid 0x000 data frame
        let data_frame = CanFrame {
            timestamp_us: 10_000,
            hw_timestamp_ns: None,
            bus_id: "bus_pt".into(),
            channel: 1,
            id: 0x000,
            is_extended: false,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: 2,
            data: vec![0xAA, 0xBB],
            direction: FrameDirection::Rx,
            source: "VN1630-VIRT-0001:ch1".into(),
        };
        buf.push(
            data_frame,
            Some("NMT_Msg".into()),
            vec![make_signal("Cmd", 1.0, "")],
        );

        // Error frame with id: 0 on the exact same bus
        let err_frame = CanFrame {
            timestamp_us: 20_000,
            hw_timestamp_ns: None,
            bus_id: "bus_pt".into(),
            channel: 1,
            id: 0x000,
            is_extended: false,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: true,
            dlc: 0,
            data: vec![],
            direction: FrameDirection::Rx,
            source: "VN1630-VIRT-0001:ch1".into(),
        };
        buf.push(err_frame, None, vec![]);

        // query_fixed keeps both rows distinct
        let fixed = buf.query_fixed(&["bus_pt".into()]);
        assert_eq!(fixed.len(), 2);
        assert_eq!(fixed.iter().filter(|r| !r.entry.frame.is_error).count(), 1);
        assert_eq!(fixed.iter().filter(|r| r.entry.frame.is_error).count(), 1);

        // query_statistics keeps both rows distinct and preserves TraceStatRow.is_error
        let stats = buf.query_statistics(&["bus_pt".into()]);
        assert_eq!(stats.len(), 2);
        let normal_stat = stats.iter().find(|r| !r.is_error).expect("normal 0x000 stat");
        let err_stat = stats.iter().find(|r| r.is_error).expect("error stat");
        assert_eq!(normal_stat.id, 0);
        assert_eq!(normal_stat.count, 1);
        assert_eq!(err_stat.id, 0);
        assert_eq!(err_stat.count, 1);

        // Chronological text search "error" matches the error frame (and not the normal frame)
        let err_page = buf.query_chronological(&TraceQuery {
            bus_ids: vec!["bus_pt".into()],
            text: Some("error".into()),
            ..Default::default()
        });
        assert_eq!(err_page.total, 1);
        assert_eq!(err_page.entries.len(), 1);
        assert!(err_page.entries[0].frame.is_error);

        // clear_bus removes both normal and error entries cleanly
        buf.clear_bus("bus_pt");
        assert!(buf.query_fixed(&["bus_pt".into()]).is_empty());
        assert!(buf.query_statistics(&["bus_pt".into()]).is_empty());
    }

    #[test]
    fn test_push_discard_updates_all_views_across_multiple_buses() {
        let buf = TraceBuffer::new(1000);
        buf.push_discard(
            make_frame("bus_a", 0x100, 1_000),
            Some("MsgA".into()),
            vec![make_signal("SigA", 12.0, "V")],
        );
        buf.push_discard(
            make_frame("bus_a", 0x100, 2_000),
            Some("MsgA".into()),
            vec![make_signal("SigA", 14.0, "V")],
        );
        buf.push_discard(
            make_frame("bus_b", 0x200, 3_000),
            Some("MsgB".into()),
            vec![make_signal("SigB", 55.0, "A")],
        );

        let page = buf.query_chronological(&TraceQuery::default());
        assert_eq!(page.total, 3);
        let fixed = buf.query_fixed(&[]);
        assert_eq!(fixed.len(), 2);
        assert_eq!(fixed[0].entry.frame.bus_id, "bus_a");
        assert_eq!(fixed[0].count, 2);
        assert_eq!(fixed[0].delta_us, 1_000);
        assert_eq!(fixed[1].entry.frame.bus_id, "bus_b");
        assert_eq!(fixed[1].count, 1);

        let stats_b = buf.query_statistics(&["bus_b".into()]);
        assert_eq!(stats_b.len(), 1);
        assert_eq!(stats_b[0].id, 0x200);
    }

    #[test]
    fn test_unified_wildcard_leading_star_equals_both_stars() {
        let buf = TraceBuffer::new(1000);
        buf.push(
            make_frame("bus_a", 0x1A5, 1_000),
            Some("BMS_PackStatus".into()),
            vec![make_signal("CellVoltMax", 3.8, "V")],
        );
        buf.push(
            make_frame("bus_a", 0x2B0, 2_000),
            Some("MCU_TorqueCmd".into()),
            vec![make_signal("TargetTorque", 120.0, "Nm")],
        );
        buf.push(
            make_frame("bus_a", 0x3C0, 3_000),
            Some("PackInfo".into()),
            vec![make_signal("TempAvg", 25.0, "C")],
        );

        let q_lead = buf.query_chronological(&TraceQuery {
            text: Some("*pack".into()),
            ..Default::default()
        });
        let q_both = buf.query_chronological(&TraceQuery {
            text: Some("*pack*".into()),
            ..Default::default()
        });
        assert_eq!(q_lead.total, 2);
        assert_eq!(q_lead.total, q_both.total);
        assert_eq!(
            q_lead.entries.iter().map(|e| e.frame.id).collect::<Vec<_>>(),
            q_both.entries.iter().map(|e| e.frame.id).collect::<Vec<_>>()
        );

        // Case-insensitive leading wildcard matching inside signal name
        let q_sig_lead = buf.query_chronological(&TraceQuery {
            text: Some("*VOLT".into()),
            ..Default::default()
        });
        let q_sig_both = buf.query_chronological(&TraceQuery {
            text: Some("*volt*".into()),
            ..Default::default()
        });
        assert_eq!(q_sig_lead.total, 1);
        assert_eq!(q_sig_lead.entries[0].frame.id, 0x1A5);
        assert_eq!(q_sig_lead.total, q_sig_both.total);

        // `?` single-char wildcard and hex ID wildcard
        let q_hex = buf.query_chronological(&TraceQuery {
            text: Some("*a5".into()),
            ..Default::default()
        });
        assert_eq!(q_hex.total, 1);
        assert_eq!(q_hex.entries[0].frame.id, 0x1A5);

        let q_qmark = buf.query_chronological(&TraceQuery {
            text: Some("0x2?0".into()),
            ..Default::default()
        });
        assert_eq!(q_qmark.total, 1);
        assert_eq!(q_qmark.entries[0].frame.id, 0x2B0);
    }
}
