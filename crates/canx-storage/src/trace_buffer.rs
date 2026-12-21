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

struct TraceInner {
    max_entries: usize,
    next_seq: u64,
    ring: VecDeque<TraceEntry>,
    fixed: BTreeMap<(String, u32), FixedTraceRow>,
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
                key,
                FixedTraceRow {
                    entry: entry.clone(),
                    count: 1,
                    delta_us: 0,
                    changed_byte_indices: Vec::new(),
                },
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
    }

    pub fn clear_bus(&self, bus_id: &str) {
        let mut inner = self.inner.write();
        inner.ring.retain(|e| e.frame.bus_id != bus_id);
        inner.fixed.retain(|(b, _), _| b != bus_id);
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
