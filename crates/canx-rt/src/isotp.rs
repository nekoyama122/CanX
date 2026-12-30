use crate::bridge::RtHostBridge;
use crate::clock::{monotonic_ns, precise_sleep_ns};
use canx_core::{iso_fd_dlc_and_len, CanFrame};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAX_RX_QUEUE: usize = 64;
/// Upper bound on reassembled ISO-TP PDU length to prevent OOM on malformed FF headers.
pub const MAX_ISOTP_PDU_LEN: usize = 16 * 1024 * 1024;
const INITIAL_ISOTP_PREALLOC_CAP: usize = 65_536;

fn default_padding() -> Option<u8> {
    Some(0xAA)
}

fn default_timeout_ms() -> u64 {
    1000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsoTpConfig {
    pub owner_id: String,
    pub bus_id: String,
    pub tx_id: u32,
    pub rx_id: u32,
    #[serde(default)]
    pub is_extended: bool,
    #[serde(default)]
    pub is_fd: bool,
    #[serde(default)]
    pub brs: bool,
    #[serde(default)]
    pub stmin_ms: f64,
    #[serde(default)]
    pub bs: u8,
    #[serde(default = "default_padding")]
    pub padding_byte: Option<u8>,
    #[serde(default = "default_timeout_ms")]
    pub n_bs_timeout_ms: u64,
    #[serde(default = "default_timeout_ms")]
    pub n_cr_timeout_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsoTpSessionStats {
    pub session_id: String,
    pub owner_id: String,
    pub bus_id: String,
    pub tx_id: u32,
    pub rx_id: u32,
    pub tx_pdus: u64,
    pub rx_pdus: u64,
    pub active: bool,
}

/// Encode STmin in milliseconds to ISO 15765-2 byte:
/// `0.0` -> `0x00`, `0.1..=0.9` -> `0xF1..=0xF9`, `1..=127` -> `1..=127`.
pub fn encode_stmin(stmin_ms: f64) -> u8 {
    if !stmin_ms.is_finite() || stmin_ms <= 0.0 {
        0x00
    } else if stmin_ms < 1.0 {
        let tenths = (stmin_ms * 10.0).round().clamp(1.0, 9.0) as u8;
        0xF0 + tenths
    } else {
        stmin_ms.round().clamp(1.0, 127.0) as u8
    }
}

/// Decode ISO 15765-2 STmin byte into nanoseconds.
pub fn decode_stmin_ns(byte: u8) -> u64 {
    match byte {
        0x00 => 0,
        0x01..=0x7F => (byte as u64) * 1_000_000,
        0xF1..=0xF9 => ((byte - 0xF0) as u64) * 100_000,
        _ => 127_000_000,
    }
}

#[derive(Debug, Default)]
struct FcState {
    fc_received: bool,
    flow_status: u8,
    peer_bs: u8,
    peer_stmin_ns: u64,
}

#[derive(Debug, Default)]
struct RxState {
    queue: VecDeque<Vec<u8>>,
    reassembly: Option<RxReassembly>,
}

#[derive(Debug)]
struct RxReassembly {
    buf: Vec<u8>,
    expected_len: usize,
    next_sn: u8,
    block_count: u8,
    last_rx_at: Instant,
}

pub struct IsoTpSession {
    pub session_id: String,
    pub config: IsoTpConfig,
    aborted: AtomicBool,
    tx_pdus: AtomicU64,
    rx_pdus: AtomicU64,
    fc_lock: StdMutex<FcState>,
    fc_cvar: Condvar,
    rx_lock: StdMutex<RxState>,
    rx_cvar: Condvar,
}

impl IsoTpSession {
    fn new(session_id: String, config: IsoTpConfig) -> Self {
        Self {
            session_id,
            config,
            aborted: AtomicBool::new(false),
            tx_pdus: AtomicU64::new(0),
            rx_pdus: AtomicU64::new(0),
            fc_lock: StdMutex::new(FcState::default()),
            fc_cvar: Condvar::new(),
            rx_lock: StdMutex::new(RxState::default()),
            rx_cvar: Condvar::new(),
        }
    }

    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        {
            let _g = self.fc_lock.lock().unwrap();
            self.fc_cvar.notify_all();
        }
        {
            let _g = self.rx_lock.lock().unwrap();
            self.rx_cvar.notify_all();
        }
    }

    fn build_frame(&self, mut data: Vec<u8>, bridge: &dyn RtHostBridge) -> CanFrame {
        if let Some(pad) = self.config.padding_byte {
            let target_len = if self.config.is_fd {
                iso_fd_dlc_and_len(data.len()).1
            } else {
                8
            };
            if data.len() < target_len {
                data.resize(target_len, pad);
            }
        }
        let mut frame = CanFrame::new_data(
            &self.config.bus_id,
            self.config.tx_id,
            data,
            self.config.is_extended,
            self.config.is_fd,
            format!("rt_isotp:{}", self.session_id),
        );
        if frame.is_fd {
            frame.brs = self.config.brs;
        }
        let now_ns = bridge.now_ns();
        frame.timestamp_us = now_ns / 1000;
        frame.hw_timestamp_ns = Some(monotonic_ns());
        frame
    }

    pub fn on_rx_frame(&self, frame: &CanFrame, bridge: &dyn RtHostBridge) {
        if frame.bus_id != self.config.bus_id || frame.id != self.config.rx_id {
            return;
        }
        if frame.data.is_empty() {
            return;
        }
        let pci_type = frame.data[0] >> 4;
        match pci_type {
            0 => {
                // Single Frame
                let (len, start) = if (frame.data[0] & 0x0F) > 0 {
                    ((frame.data[0] & 0x0F) as usize, 1usize)
                } else if frame.is_fd && frame.data.len() >= 2 {
                    (frame.data[1] as usize, 2usize)
                } else {
                    return;
                };
                if start + len > frame.data.len() {
                    return;
                }
                let pdu = frame.data[start..start + len].to_vec();
                let mut rx = self.rx_lock.lock().unwrap();
                rx.reassembly = None;
                if rx.queue.len() >= MAX_RX_QUEUE {
                    rx.queue.pop_front();
                }
                rx.queue.push_back(pdu);
                self.rx_pdus.fetch_add(1, Ordering::Relaxed);
                self.rx_cvar.notify_all();
            }
            1 => {
                // First Frame
                if frame.data.len() < 2 {
                    return;
                }
                let short_len = (((frame.data[0] & 0x0F) as usize) << 8) | (frame.data[1] as usize);
                let (total_len, start) = if short_len > 0 {
                    (short_len, 2usize)
                } else if frame.data.len() >= 6 {
                    let full_len = u32::from_be_bytes([
                        frame.data[2],
                        frame.data[3],
                        frame.data[4],
                        frame.data[5],
                    ]) as usize;
                    (full_len, 6usize)
                } else {
                    return;
                };
                if start > frame.data.len() || total_len == 0 {
                    return;
                }
                if total_len > MAX_ISOTP_PDU_LEN {
                    {
                        let mut rx = self.rx_lock.lock().unwrap();
                        rx.reassembly = None;
                    }
                    // Respond with FlowControl OVFLW (0x32) and reject without allocating
                    let fc_ovflw = vec![0x32, self.config.bs, encode_stmin(self.config.stmin_ms)];
                    let fc_frame = self.build_frame(fc_ovflw, bridge);
                    let _ = bridge.send_frame(fc_frame);
                    bridge.push_log(
                        &self.config.owner_id,
                        "warn",
                        format!(
                            "ISO-TP rejected oversized FF length {} > max {}",
                            total_len, MAX_ISOTP_PDU_LEN
                        ),
                    );
                    return;
                }
                let first_chunk = &frame.data[start..];
                let take_len = first_chunk.len().min(total_len);
                let mut buf = Vec::with_capacity(total_len.min(INITIAL_ISOTP_PREALLOC_CAP));
                buf.extend_from_slice(&first_chunk[..take_len]);

                if buf.len() >= total_len {
                    let mut rx = self.rx_lock.lock().unwrap();
                    if rx.queue.len() >= MAX_RX_QUEUE {
                        rx.queue.pop_front();
                    }
                    rx.queue.push_back(buf);
                    self.rx_pdus.fetch_add(1, Ordering::Relaxed);
                    self.rx_cvar.notify_all();
                    return;
                }

                {
                    let mut rx = self.rx_lock.lock().unwrap();
                    rx.reassembly = Some(RxReassembly {
                        buf,
                        expected_len: total_len,
                        next_sn: 1,
                        block_count: 0,
                        last_rx_at: Instant::now(),
                    });
                }

                // Immediately transmit FC (0x30 CTS) in RX callback (0 IPC!)
                let fc_payload = vec![0x30, self.config.bs, encode_stmin(self.config.stmin_ms)];
                let fc_frame = self.build_frame(fc_payload, bridge);
                if let Err(err) = bridge.send_frame(fc_frame) {
                    bridge.push_log(
                        &self.config.owner_id,
                        "warn",
                        format!("ISO-TP FC send failed: {}", err),
                    );
                }
            }
            2 => {
                // Consecutive Frame
                let sn = frame.data[0] & 0x0F;
                let mut send_next_fc = false;
                {
                    let mut rx = self.rx_lock.lock().unwrap();
                    let Some(ref mut reasm) = rx.reassembly else {
                        return;
                    };
                    if sn != reasm.next_sn {
                        rx.reassembly = None;
                        return;
                    }
                    let rem = reasm.expected_len.saturating_sub(reasm.buf.len());
                    let avail = frame.data.len().saturating_sub(1);
                    let take = rem.min(avail);
                    reasm.buf.extend_from_slice(&frame.data[1..1 + take]);
                    reasm.next_sn = (reasm.next_sn + 1) & 0x0F;
                    reasm.block_count = reasm.block_count.wrapping_add(1);
                    reasm.last_rx_at = Instant::now();

                    if reasm.buf.len() >= reasm.expected_len {
                        let completed = rx.reassembly.take().unwrap().buf;
                        if rx.queue.len() >= MAX_RX_QUEUE {
                            rx.queue.pop_front();
                        }
                        rx.queue.push_back(completed);
                        self.rx_pdus.fetch_add(1, Ordering::Relaxed);
                        self.rx_cvar.notify_all();
                    } else if self.config.bs > 0 && reasm.block_count >= self.config.bs {
                        reasm.block_count = 0;
                        send_next_fc = true;
                    }
                }
                if send_next_fc {
                    let fc_payload = vec![0x30, self.config.bs, encode_stmin(self.config.stmin_ms)];
                    let fc_frame = self.build_frame(fc_payload, bridge);
                    let _ = bridge.send_frame(fc_frame);
                }
            }
            3 => {
                // Flow Control
                if frame.data.len() < 3 {
                    return;
                }
                let fs = frame.data[0] & 0x0F;
                let bs = frame.data[1];
                let stmin_ns = decode_stmin_ns(frame.data[2]);
                let mut fc = self.fc_lock.lock().unwrap();
                fc.flow_status = fs;
                fc.peer_bs = bs;
                fc.peer_stmin_ns = stmin_ns;
                fc.fc_received = true;
                self.fc_cvar.notify_all();
            }
            _ => {}
        }
    }

    pub fn clear_rx_queue(&self) {
        let mut rx = self.rx_lock.lock().unwrap();
        rx.queue.clear();
        rx.reassembly = None;
    }

    fn wait_for_fc(&self, timeout_ms: u64) -> Result<(u8, u64), String> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(1));
        let mut fc = self.fc_lock.lock().unwrap();
        loop {
            if self.aborted.load(Ordering::Acquire) {
                return Err("ISO-TP session aborted".to_string());
            }
            if fc.fc_received {
                fc.fc_received = false;
                match fc.flow_status {
                    0x00 => return Ok((fc.peer_bs, fc.peer_stmin_ns)),
                    0x01 => {
                        // WAIT: continue waiting until next FC or timeout
                    }
                    0x02 => {
                        return Err("ISO-TP FlowControl OVFLW (0x32) received".to_string());
                    }
                    other => {
                        return Err(format!("ISO-TP invalid FlowControl status 0x{:X}", other));
                    }
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(format!("ISO-TP N_Bs FlowControl timeout ({}ms)", timeout_ms));
            }
            let rem = deadline - now;
            let (guard, _) = self.fc_cvar.wait_timeout(fc, rem).unwrap();
            fc = guard;
        }
    }

    fn pace_stmin(&self, stmin_ns: u64) -> Result<(), String> {
        if stmin_ns == 0 {
            if self.aborted.load(Ordering::Acquire) {
                return Err("ISO-TP session aborted".to_string());
            }
            return Ok(());
        }
        if stmin_ns <= 2_000_000 {
            if !precise_sleep_ns(stmin_ns, Some(&self.aborted)) {
                return Err("ISO-TP session aborted".to_string());
            }
            return Ok(());
        }
        // Longer STmin: interruptible Condvar wait on fc_lock/fc_cvar
        let deadline = Instant::now() + Duration::from_nanos(stmin_ns);
        let mut guard = self.fc_lock.lock().unwrap();
        loop {
            if self.aborted.load(Ordering::Acquire) {
                return Err("ISO-TP session aborted".to_string());
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            let (g, _) = self.fc_cvar.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
        }
    }

    pub fn send_pdu(&self, pdu: &[u8], bridge: &dyn RtHostBridge) -> Result<(), String> {
        if self.aborted.load(Ordering::Acquire) {
            return Err("ISO-TP session aborted".to_string());
        }
        bridge.validate_owner_bus(&self.config.owner_id, &self.config.bus_id)?;

        let max_frame = if self.config.is_fd { 64usize } else { 8usize };
        let sf_max = if self.config.is_fd { 62usize } else { 7usize };

        if pdu.len() <= sf_max {
            let mut payload = if pdu.len() <= 7 {
                let mut v = Vec::with_capacity(1 + pdu.len());
                v.push(pdu.len() as u8);
                v.extend_from_slice(pdu);
                v
            } else {
                let mut v = Vec::with_capacity(2 + pdu.len());
                v.push(0x00);
                v.push(pdu.len() as u8);
                v.extend_from_slice(pdu);
                v
            };
            if payload.len() > max_frame {
                payload.truncate(max_frame);
            }
            let frame = self.build_frame(payload, bridge);
            bridge.send_frame(frame)?;
            self.tx_pdus.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }

        // Multi-frame: reset FC state BEFORE sending FF
        {
            let mut fc = self.fc_lock.lock().unwrap();
            *fc = FcState::default();
        }

        let total = pdu.len();
        let (ff_hdr, first_cap) = if total <= 4095 {
            let h = vec![0x10 | ((total >> 8) as u8 & 0x0F), (total & 0xFF) as u8];
            (h, max_frame - 2)
        } else {
            let len_b = (total as u32).to_be_bytes();
            let h = vec![0x10, 0x00, len_b[0], len_b[1], len_b[2], len_b[3]];
            (h, max_frame - 6)
        };

        let first_take = total.min(first_cap);
        let mut ff_payload = Vec::with_capacity(max_frame);
        ff_payload.extend_from_slice(&ff_hdr);
        ff_payload.extend_from_slice(&pdu[..first_take]);

        let ff_frame = self.build_frame(ff_payload, bridge);
        bridge.send_frame(ff_frame)?;

        let mut offset = first_take;
        let mut sn: u8 = 1;
        let cfg_stmin_ns = decode_stmin_ns(encode_stmin(self.config.stmin_ms));

        let (mut peer_bs, mut peer_stmin_ns) = self.wait_for_fc(self.config.n_bs_timeout_ms)?;
        let mut block_sent: u8 = 0;

        while offset < total {
            let eff_stmin_ns = peer_stmin_ns.max(cfg_stmin_ns);
            self.pace_stmin(eff_stmin_ns)?;

            let chunk_cap = max_frame - 1;
            let take = (total - offset).min(chunk_cap);
            let mut cf_payload = Vec::with_capacity(1 + take);
            cf_payload.push(0x20 | (sn & 0x0F));
            cf_payload.extend_from_slice(&pdu[offset..offset + take]);

            let cf_frame = self.build_frame(cf_payload, bridge);
            bridge.send_frame(cf_frame)?;

            offset += take;
            sn = (sn + 1) & 0x0F;
            block_sent = block_sent.wrapping_add(1);

            if offset < total && peer_bs > 0 && block_sent >= peer_bs {
                block_sent = 0;
                let (next_bs, next_stmin) = self.wait_for_fc(self.config.n_bs_timeout_ms)?;
                peer_bs = next_bs;
                peer_stmin_ns = next_stmin;
            }
        }

        self.tx_pdus.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn receive_pdu(&self, timeout_ms: u64) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(1));
        let n_cr = Duration::from_millis(self.config.n_cr_timeout_ms.max(1));
        let mut rx = self.rx_lock.lock().unwrap();
        loop {
            if let Some(pdu) = rx.queue.pop_front() {
                return Ok(pdu);
            }
            if self.aborted.load(Ordering::Acquire) {
                return Err("ISO-TP session aborted".to_string());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(format!("ISO-TP RX timeout ({}ms)", timeout_ms));
            }
            let overall_rem = deadline - now;
            let wait_dur = if let Some(ref reasm) = rx.reassembly {
                let elapsed = now.saturating_duration_since(reasm.last_rx_at);
                if elapsed >= n_cr {
                    rx.reassembly = None;
                    return Err(format!(
                        "ISO-TP N_Cr timeout ({}ms)",
                        self.config.n_cr_timeout_ms
                    ));
                }
                overall_rem.min(n_cr - elapsed)
            } else {
                overall_rem
            };
            let (guard, _) = self.rx_cvar.wait_timeout(rx, wait_dur).unwrap();
            rx = guard;
        }
    }

    /// Race-free request/response: clears stale RX queue BEFORE `send_pdu`,
    /// then checks `rx_queue.pop_front()` under Mutex before `Condvar::wait_timeout`.
    pub fn request(&self, pdu: &[u8], timeout_ms: u64, bridge: &dyn RtHostBridge) -> Result<Vec<u8>, String> {
        self.clear_rx_queue();
        self.send_pdu(pdu, bridge)?;
        self.receive_pdu(timeout_ms)
    }

    pub fn stats(&self) -> IsoTpSessionStats {
        IsoTpSessionStats {
            session_id: self.session_id.clone(),
            owner_id: self.config.owner_id.clone(),
            bus_id: self.config.bus_id.clone(),
            tx_id: self.config.tx_id,
            rx_id: self.config.rx_id,
            tx_pdus: self.tx_pdus.load(Ordering::Relaxed),
            rx_pdus: self.rx_pdus.load(Ordering::Relaxed),
            active: !self.aborted.load(Ordering::Acquire),
        }
    }
}

pub struct IsoTpManager {
    sessions: RwLock<HashMap<String, Arc<IsoTpSession>>>,
}

impl Default for IsoTpManager {
    fn default() -> Self {
        Self::new()
    }
}

impl IsoTpManager {
    pub fn new() -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
        }
    }

    pub fn register_session(&self, config: IsoTpConfig) -> Arc<IsoTpSession> {
        let key = format!(
            "{}:{}:0x{:X}->0x{:X}",
            config.owner_id, config.bus_id, config.tx_id, config.rx_id
        );
        let mut guard = self.sessions.write();
        if let Some(existing) = guard.get(&key) {
            let same_cfg = !existing.aborted.load(Ordering::Acquire)
                && existing.config.is_extended == config.is_extended
                && existing.config.is_fd == config.is_fd
                && existing.config.brs == config.brs
                && existing.config.bs == config.bs
                && existing.config.padding_byte == config.padding_byte
                && (existing.config.stmin_ms - config.stmin_ms).abs() < 1e-6;
            if same_cfg {
                return Arc::clone(existing);
            }
            existing.abort();
        }
        let session_id = format!("isotp_{}", Uuid::new_v4().simple());
        let session = Arc::new(IsoTpSession::new(session_id, config));
        guard.insert(key, Arc::clone(&session));
        session
    }

    pub fn get_or_create_session(&self, config: IsoTpConfig) -> Arc<IsoTpSession> {
        self.register_session(config)
    }

    pub fn on_frame(&self, frame: &CanFrame, bridge: &dyn RtHostBridge) {
        let snapshot: Vec<Arc<IsoTpSession>> = self
            .sessions
            .read()
            .values()
            .filter(|s| s.config.bus_id == frame.bus_id && s.config.rx_id == frame.id)
            .cloned()
            .collect();
        for sess in snapshot {
            sess.on_rx_frame(frame, bridge);
        }
    }

    pub fn cleanup_owner(&self, owner_id: &str) -> usize {
        let removed: Vec<Arc<IsoTpSession>> = {
            let mut guard = self.sessions.write();
            let mut list = Vec::new();
            guard.retain(|_, s| {
                if s.config.owner_id == owner_id {
                    list.push(Arc::clone(s));
                    false
                } else {
                    true
                }
            });
            list
        };
        let count = removed.len();
        for s in removed {
            s.abort();
        }
        count
    }

    pub fn clear(&self) {
        let all: Vec<Arc<IsoTpSession>> = {
            let mut guard = self.sessions.write();
            guard.drain().map(|(_, v)| v).collect()
        };
        for s in all {
            s.abort();
        }
    }

    pub fn stats(&self) -> Vec<IsoTpSessionStats> {
        let mut list: Vec<IsoTpSessionStats> = self
            .sessions
            .read()
            .values()
            .map(|s| s.stats())
            .collect();
        list.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::testing::MockRtHostBridge;

    #[test]
    fn test_stmin_encoding_and_decoding() {
        assert_eq!(encode_stmin(0.0), 0x00);
        assert_eq!(encode_stmin(0.5), 0xF5);
        assert_eq!(encode_stmin(1.0), 0x01);
        assert_eq!(decode_stmin_ns(0x00), 0);
        assert_eq!(decode_stmin_ns(0xF5), 500_000);
        assert_eq!(decode_stmin_ns(0x01), 1_000_000);
    }

    #[test]
    fn test_isotp_multiframe_loopback_and_abort() {
        let bridge = Arc::new(MockRtHostBridge::new());
        let mgr = Arc::new(IsoTpManager::new());

        let tx_sess = mgr.register_session(IsoTpConfig {
            owner_id: "auto:1".into(),
            bus_id: "bus0".into(),
            tx_id: 0x7E0,
            rx_id: 0x7E8,
            is_extended: false,
            is_fd: false,
            brs: false,
            stmin_ms: 0.5,
            bs: 4,
            padding_byte: Some(0xAA),
            n_bs_timeout_ms: 1000,
            n_cr_timeout_ms: 1000,
        });

        let rx_sess = mgr.register_session(IsoTpConfig {
            owner_id: "ecu:rx".into(),
            bus_id: "bus0".into(),
            tx_id: 0x7E8,
            rx_id: 0x7E0,
            is_extended: false,
            is_fd: false,
            brs: false,
            stmin_ms: 0.5,
            bs: 4,
            padding_byte: Some(0xAA),
            n_bs_timeout_ms: 1000,
            n_cr_timeout_ms: 1000,
        });

        let mgr_hook = Arc::clone(&mgr);
        let bridge_hook = Arc::clone(&bridge);
        bridge.set_tx_hook(Arc::new(move |frame| {
            let mgr_c = Arc::clone(&mgr_hook);
            let br_c = Arc::clone(&bridge_hook);
            let f = frame.clone();
            // Deliver asynchronously like bus hardware RX
            std::thread::spawn(move || {
                mgr_c.on_frame(&f, br_c.as_ref());
            });
        }));

        let payload: Vec<u8> = (0..64u8).collect();
        tx_sess.send_pdu(&payload, bridge.as_ref()).unwrap();
        let received = rx_sess.receive_pdu(1000).unwrap();
        assert_eq!(received, payload);

        // Cleanup aborts cleanly
        assert_eq!(mgr.cleanup_owner("auto:1"), 1);
        assert!(tx_sess.send_pdu(&[1, 2, 3], bridge.as_ref()).is_err());
    }
}
