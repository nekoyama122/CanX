//! XCP Master Session & Manager: CTO transactions, DAQ/Polling acquisition, HEX vs ECU
//! consistency checking & locking, bidirectional sync, real-time XCP load telemetry, and MDF4 recording.

use crate::a2l::{A2lDatabase, A2lSummary, A2lSymbolSummary, CharacteristicValue, XcpCanVariant};
use crate::hex::HexImage;
use crate::mdf4::{Mdf4ChannelSpec, Mdf4Writer, XcpRecordingStatus};
use crate::protocol::*;
use crate::seedkey::{compute_key_from_seed, inspect_seed_key_dll, SeedKeyDllInfo};
use canx_core::{
    CanFrame, XcpAcquisitionMode, XcpByteOrder, XcpCompareMode, XcpMasterConfig, XcpProtocolConfig,
    XcpSubWindowKind,
};
use canx_storage::{ScopeBuffer, ScopeSeriesWindow};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, Mutex as AsyncMutex};

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Transport bridge implemented by `CanxEngine` so `canx-xcp` sends CAN frames through
/// CanX's Live CAN Bus (Virtual or Vector VN1630 hardware) and updates global SysVars.
pub trait XcpHostBridge: Send + Sync + 'static {
    fn send_can_frame(&self, frame: CanFrame) -> BoxFut<'_, Result<(), String>>;
    fn bus_bitrate(&self, bus_id: &str) -> (u32, u32, bool);
    fn now_us(&self) -> u64;
    fn on_xcp_value_update(&self, node_id: &str, symbol: &str, physical: f64, text: Option<String>, timestamp_us: u64);
    fn push_log(&self, node_id: &str, level: &str, msg: String);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Measuring,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpConsistencyState {
    Unknown,
    Consistent,
    Mismatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpCalDiffEntry {
    pub symbol: String,
    pub address_hex: String,
    pub hex_value: String,
    pub ecu_value: String,
    pub byte_len: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct XcpLoadStats {
    pub tx_fps: f64,
    pub rx_fps: f64,
    pub dto_fps: f64,
    pub bytes_per_sec: f64,
    pub bus_load_pct: f32,
    pub daq_lists_active: u16,
    pub odt_allocated: u16,
    pub odt_entries_allocated: u16,
    pub odt_max_capacity: u16,
    pub dto_overrun_count: u64,
    pub cto_rtt_ms: f64,
    pub total_tx_frames: u64,
    pub total_rx_frames: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpLiveValue {
    pub symbol: String,
    pub physical: f64,
    pub raw: f64,
    pub text: Option<String>,
    pub unit: String,
    pub timestamp_us: u64,
}

/// Per-measurement acquisition request supporting mixed DAQ (event channel + prescaler)
/// and multi-rate Polling within the same active session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpAcqRequest {
    pub symbol: String,
    #[serde(default)]
    pub mode: Option<XcpAcquisitionMode>,
    #[serde(default)]
    pub event_channel: Option<u16>,
    #[serde(default)]
    pub prescaler: Option<u8>,
    #[serde(default)]
    pub polling_period_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpSlaveCaps {
    pub resource_cal_pag: bool,
    pub resource_daq: bool,
    pub resource_stim: bool,
    pub resource_pgm: bool,
    pub max_cto: u8,
    pub max_dto: u16,
    pub byte_order: XcpByteOrder,
    pub addr_granularity: u8,
    pub protocol_version: u8,
    pub transport_version: u8,
    pub protected_resources: u8,
    pub unlocked_resources: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastTxFrameInfo {
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub brs: bool,
    pub dlc: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpSessionStatus {
    pub node_id: String,
    pub bus_id: Option<String>,
    pub state: XcpConnectionState,
    pub active_page: String, // "wp" | "rp"
    pub a2l: Option<A2lSummary>,
    pub hex_loaded: bool,
    pub hex_path: String,
    pub hex_bytes: usize,
    pub hex_dirty: bool,
    pub seed_key_dll: Option<SeedKeyDllInfo>,
    pub slave_caps: Option<XcpSlaveCaps>,
    pub consistency: XcpConsistencyState,
    pub calibration_locked: bool,
    pub calibration_lock_reason: Option<String>,
    pub diff_count: usize,
    pub diffs: Vec<XcpCalDiffEntry>,
    pub load: XcpLoadStats,
    pub recording: XcpRecordingStatus,
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_tx_frame: Option<LastTxFrameInfo>,
}

pub fn describe_variant_diffs(proto: &XcpProtocolConfig, variants: &[XcpCanVariant]) -> String {
    if variants.is_empty() {
        return "A2L 中未定义 XCP_ON_CAN 变体".to_string();
    }
    let mut lines = Vec::with_capacity(variants.len() + 1);
    lines.push("A2L XCP_ON_CAN 变体比对:".to_string());
    for v in variants {
        let mut diffs = Vec::new();
        if proto.master_can_id != v.master_can_id {
            diffs.push(format!(
                "master_can_id: cfg=0x{:X} vs a2l=0x{:X}",
                proto.master_can_id, v.master_can_id
            ));
        }
        if proto.slave_can_id != v.slave_can_id {
            diffs.push(format!(
                "slave_can_id: cfg=0x{:X} vs a2l=0x{:X}",
                proto.slave_can_id, v.slave_can_id
            ));
        }
        let v_ext = v.master_is_extended || v.slave_is_extended;
        if proto.is_extended != v_ext {
            diffs.push(format!(
                "is_extended: cfg={} vs a2l={}",
                proto.is_extended, v_ext
            ));
        }
        if proto.is_fd != v.is_fd {
            diffs.push(format!("is_fd: cfg={} vs a2l={}", proto.is_fd, v.is_fd));
        }
        if proto.brs != v.brs {
            diffs.push(format!("BRS: cfg={} vs a2l={}", proto.brs, v.brs));
        }
        if proto.max_cto != v.max_cto {
            diffs.push(format!("max_cto: cfg={} vs a2l={}", proto.max_cto, v.max_cto));
        }
        if (proto.max_dto as u16) != v.max_dto {
            diffs.push(format!("max_dto: cfg={} vs a2l={}", proto.max_dto, v.max_dto));
        }
        if diffs.is_empty() {
            lines.push(format!(
                "  - Variant #{} '{}' (0x{:X}/0x{:X}, is_fd={}, BRS={}, max_cto={}): MATCH",
                v.index, v.name, v.master_can_id, v.slave_can_id, v.is_fd, v.brs, v.max_cto
            ));
        } else {
            lines.push(format!(
                "  - Variant #{} '{}' (0x{:X}/0x{:X}, is_fd={}, BRS={}, max_cto={}): MISMATCH [{}]",
                v.index,
                v.name,
                v.master_can_id,
                v.slave_can_id,
                v.is_fd,
                v.brs,
                v.max_cto,
                diffs.join(", ")
            ));
        }
    }
    lines.join("\n")
}

#[inline]
fn variant_core_matches(proto: &XcpProtocolConfig, v: &XcpCanVariant) -> bool {
    let ext_ok = proto.is_extended || (v.master_can_id <= 0x7FF && v.slave_can_id <= 0x7FF);
    ext_ok
        && proto.master_can_id == v.master_can_id
        && proto.slave_can_id == v.slave_can_id
        && proto.is_fd == v.is_fd
        && proto.max_cto == v.max_cto
        && (proto.max_dto as u16) == v.max_dto
}

/// Validate XCP protocol configuration before sending CONNECT to prevent illegal or mixed configs.
pub fn validate_xcp_protocol_config(
    proto: &XcpProtocolConfig,
    variants: &[XcpCanVariant],
) -> Result<(), String> {
    let diff_report = describe_variant_diffs(proto, variants);

    if proto.master_can_id >= 0x2000_0000
        || proto.slave_can_id >= 0x2000_0000
        || proto.broadcast_can_id.map_or(false, |b| b >= 0x2000_0000)
    {
        return Err(format!(
            "非法 CAN ID 配置: master=0x{:X}, slave=0x{:X} 包含未剥离的 ASAM 标志位 (>= 0x20000000)\n{}",
            proto.master_can_id, proto.slave_can_id, diff_report
        ));
    }

    if !proto.is_extended && (proto.master_can_id > 0x7FF || proto.slave_can_id > 0x7FF) {
        return Err(format!(
            "非法 CAN ID 配置: Standard 11-bit 模式 (is_extended=false) 不允许超过 0x7FF (master=0x{:X}, slave=0x{:X})\n{}",
            proto.master_can_id, proto.slave_can_id, diff_report
        ));
    }

    if !proto.is_fd && (proto.max_cto > 8 || proto.max_dto > 8 || proto.brs) {
        return Err(format!(
            "非法混合配置: Classic CAN 模式 (is_fd=false) 不支持 max_cto={} / max_dto={} (>8) 或 BRS={}\n{}",
            proto.max_cto, proto.max_dto, proto.brs, diff_report
        ));
    }

    if proto.is_fd
        && proto.max_cto <= 8
        && proto.max_dto <= 8
        && variants.iter().any(|v| v.is_fd && v.max_cto > 8)
    {
        return Err(format!(
            "非法混合配置: CAN-FD 模式 (is_fd=true) 但 max_cto={}, max_dto={} (<=8)，与 A2L CAN-FD 变体不匹配\n{}",
            proto.max_cto, proto.max_dto, diff_report
        ));
    }

    if !variants.is_empty() && !variants.iter().any(|v| variant_core_matches(proto, v)) {
        return Err(format!(
            "非法/不匹配的混合 XCP 配置 (master=0x{:X}, slave=0x{:X}, is_extended={}, is_fd={}, BRS={}, max_cto={}, max_dto={}) 与任何 A2L 变体均不匹配\n{}",
            proto.master_can_id,
            proto.slave_can_id,
            proto.is_extended,
            proto.is_fd,
            proto.brs,
            proto.max_cto,
            proto.max_dto,
            diff_report
        ));
    }

    Ok(())
}

#[derive(Debug, Clone)]
struct OdtEntryMap {
    symbol: String,
    unit: String,
    byte_offset: usize,
    byte_len: usize,
}

#[derive(Debug, Clone)]
struct OdtLayout {
    #[allow(dead_code)]
    pid: u8,
    entries: Vec<OdtEntryMap>,
}

#[derive(Default)]
struct LoadWindow {
    samples: VecDeque<(Instant, u32, usize, bool, bool)>, // (ts, bits, bytes, is_tx, is_dto)
    total_tx: u64,
    total_rx: u64,
    dto_overruns: u64,
    last_rtt_ms: f64,
    daq_lists_active: u16,
    odt_allocated: u16,
    odt_entries_allocated: u16,
    odt_max_capacity: u16,
}

impl LoadWindow {
    fn record(&mut self, bits: u32, bytes: usize, is_tx: bool, is_dto: bool) {
        let now = Instant::now();
        self.samples.push_back((now, bits, bytes, is_tx, is_dto));
        if is_tx {
            self.total_tx += 1;
        } else {
            self.total_rx += 1;
        }
        self.prune(now);
    }

    fn prune(&mut self, now: Instant) {
        while let Some((t, _, _, _, _)) = self.samples.front() {
            if now.duration_since(*t) > Duration::from_secs(1) {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    fn snapshot(&mut self, bitrate: u32, data_bitrate: u32, is_fd: bool) -> XcpLoadStats {
        let now = Instant::now();
        self.prune(now);
        let mut tx = 0u32;
        let mut rx = 0u32;
        let mut dto = 0u32;
        let mut bytes = 0usize;
        let mut total_bits = 0u64;
        for &(_, bits, b, is_tx, is_dto) in &self.samples {
            total_bits += bits as u64;
            bytes += b;
            if is_tx {
                tx += 1;
            } else {
                rx += 1;
                if is_dto {
                    dto += 1;
                }
            }
        }
        let eff_bitrate = if is_fd && data_bitrate > bitrate {
            ((bitrate as f64) * 0.35 + (data_bitrate as f64) * 0.65).max(1.0)
        } else {
            (bitrate.max(10_000)) as f64
        };
        let load_pct = ((total_bits as f64 / eff_bitrate) * 100.0).clamp(0.0, 100.0) as f32;
        XcpLoadStats {
            tx_fps: tx as f64,
            rx_fps: rx as f64,
            dto_fps: dto as f64,
            bytes_per_sec: bytes as f64,
            bus_load_pct: (load_pct * 100.0).round() / 100.0,
            daq_lists_active: self.daq_lists_active,
            odt_allocated: self.odt_allocated,
            odt_entries_allocated: self.odt_entries_allocated,
            odt_max_capacity: self.odt_max_capacity,
            dto_overrun_count: self.dto_overruns,
            cto_rtt_ms: (self.last_rtt_ms * 100.0).round() / 100.0,
            total_tx_frames: self.total_tx,
            total_rx_frames: self.total_rx,
        }
    }
}

pub struct XcpSession {
    pub node_id: String,
    host: Arc<dyn XcpHostBridge>,
    notify_tx: broadcast::Sender<String>,

    pub bus_id: RwLock<Option<String>>,
    pub protocol: RwLock<XcpProtocolConfig>,
    /// Lock-free hot-path CAN ID filter to skip non-XCP frames in <5ns with zero lock/alloc
    slave_can_id_fast: AtomicU32,
    is_extended_fast: AtomicBool,
    pub state: RwLock<XcpConnectionState>,
    pub active_page: RwLock<String>,
    pub a2l: RwLock<Option<Arc<A2lDatabase>>>,
    pub a2l_summary_cache: RwLock<Option<A2lSummary>>,
    /// Original Reference Page image from HEX file
    pub rp_hex: RwLock<Option<HexImage>>,
    /// Editable Working Page image (starts as clone of RP HEX)
    pub wp_hex: RwLock<Option<HexImage>>,
    pub hex_dirty: AtomicBool,
    pub seed_key_info: RwLock<Option<SeedKeyDllInfo>>,
    pub slave_caps: RwLock<Option<XcpSlaveCaps>>,

    pub consistency: RwLock<XcpConsistencyState>,
    pub calibration_locked: AtomicBool,
    pub calibration_lock_reason: RwLock<Option<String>>,
    pub diffs: RwLock<Vec<XcpCalDiffEntry>>,
    pub last_error: RwLock<Option<String>>,
    pub last_tx_frame: RwLock<Option<LastTxFrameInfo>>,

    pub live_values: RwLock<HashMap<String, XcpLiveValue>>,
    pub scope: Arc<ScopeBuffer>,
    load: RwLock<LoadWindow>,

    odt_table: RwLock<HashMap<u8, OdtLayout>>,
    daq_symbols: RwLock<Vec<String>>,
    polling_cancel: RwLock<Option<Arc<AtomicBool>>>,
    acq_lock: AsyncMutex<()>,
    active_acq_sig: RwLock<Vec<(String, bool, u16, u8, u32)>>,

    recorder: RwLock<Option<Mdf4Writer>>,

    // CTO request/response serialization
    cto_lock: AsyncMutex<()>,
    cto_rx: AsyncMutex<mpsc::Receiver<Vec<u8>>>,
    cto_tx: mpsc::Sender<Vec<u8>>,
}

impl XcpSession {
    pub fn new(
        node_id: String,
        host: Arc<dyn XcpHostBridge>,
        notify_tx: broadcast::Sender<String>,
    ) -> Arc<Self> {
        let (cto_tx, cto_rx) = mpsc::channel(64);
        Arc::new(Self {
            node_id,
            host,
            notify_tx,
            bus_id: RwLock::new(None),
            protocol: RwLock::new(XcpProtocolConfig::default()),
            slave_can_id_fast: AtomicU32::new(0x555),
            is_extended_fast: AtomicBool::new(false),
            state: RwLock::new(XcpConnectionState::Disconnected),
            active_page: RwLock::new("wp".to_string()),
            a2l: RwLock::new(None),
            a2l_summary_cache: RwLock::new(None),
            rp_hex: RwLock::new(None),
            wp_hex: RwLock::new(None),
            hex_dirty: AtomicBool::new(false),
            seed_key_info: RwLock::new(None),
            slave_caps: RwLock::new(None),
            consistency: RwLock::new(XcpConsistencyState::Unknown),
            calibration_locked: AtomicBool::new(false),
            calibration_lock_reason: RwLock::new(None),
            diffs: RwLock::new(Vec::new()),
            last_error: RwLock::new(None),
            last_tx_frame: RwLock::new(None),
            live_values: RwLock::new(HashMap::new()),
            scope: Arc::new(ScopeBuffer::new(50_000)),
            load: RwLock::new(LoadWindow::default()),
            odt_table: RwLock::new(HashMap::new()),
            daq_symbols: RwLock::new(Vec::new()),
            polling_cancel: RwLock::new(None),
            acq_lock: AsyncMutex::new(()),
            active_acq_sig: RwLock::new(Vec::new()),
            recorder: RwLock::new(None),
            cto_lock: AsyncMutex::new(()),
            cto_rx: AsyncMutex::new(cto_rx),
            cto_tx,
        })
    }

    fn emit_changed(&self) {
        let _ = self.notify_tx.send(self.node_id.clone());
    }

    pub fn update_binding(&self, bus_id: Option<String>, protocol: XcpProtocolConfig) {
        self.slave_can_id_fast.store(protocol.slave_can_id, Ordering::Relaxed);
        self.is_extended_fast.store(protocol.is_extended, Ordering::Relaxed);
        *self.bus_id.write() = bus_id;
        *self.protocol.write() = protocol;
    }

    pub fn load_a2l(&self, path: &Path) -> Result<A2lSummary, String> {
        let db = A2lDatabase::load_file(path).map_err(|e| e.to_string())?;
        let summary = db.summary();
        *self.a2l.write() = Some(Arc::new(db));
        *self.a2l_summary_cache.write() = Some(summary.clone());
        self.emit_changed();
        Ok(summary)
    }

    pub fn select_a2l_variant(&self, variant_index: usize) -> Result<A2lSummary, String> {
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;
        if variant_index >= db.can_variants.len() {
            return Err(format!(
                "A2L XCP_ON_CAN 变体索引 {} 越界（共 {} 个变体）",
                variant_index,
                db.can_variants.len()
            ));
        }
        let summary = db.summary_for_variant(variant_index);
        *self.a2l_summary_cache.write() = Some(summary.clone());
        self.emit_changed();
        Ok(summary)
    }

    pub fn load_hex(&self, path: &Path) -> Result<usize, String> {
        let img = HexImage::load_file(path).map_err(|e| e.to_string())?;
        let total = img.total_bytes;
        *self.rp_hex.write() = Some(img.clone());
        *self.wp_hex.write() = Some(img);
        self.hex_dirty.store(false, Ordering::Relaxed);
        *self.consistency.write() = XcpConsistencyState::Unknown;
        self.diffs.write().clear();
        self.emit_changed();
        Ok(total)
    }

    pub fn save_hex(&self, path: &Path) -> Result<usize, String> {
        let wp = self.wp_hex.read();
        let img = wp.as_ref().ok_or_else(|| "尚未加载 HEX 数据集，无法保存".to_string())?;
        img.write_intel_hex(path).map_err(|e| e.to_string())?;
        self.hex_dirty.store(false, Ordering::Relaxed);
        self.emit_changed();
        Ok(img.total_bytes)
    }

    pub fn inspect_seed_key(&self, path: &Path) -> SeedKeyDllInfo {
        let info = inspect_seed_key_dll(path);
        *self.seed_key_info.write() = Some(info.clone());
        self.emit_changed();
        info
    }

    pub fn search_symbols(
        &self,
        query: &str,
        kind: Option<&str>,
        group: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> (usize, Vec<A2lSymbolSummary>) {
        let guard = self.a2l.read();
        match guard.as_ref() {
            Some(db) => db.search_symbols(query, kind, group, offset, limit),
            None => (0, Vec::new()),
        }
    }

    pub fn status(&self) -> XcpSessionStatus {
        let bus_id = self.bus_id.read().clone();
        let (br, dbr, fd) = bus_id
            .as_deref()
            .map(|b| self.host.bus_bitrate(b))
            .unwrap_or((500_000, 2_000_000, false));
        let load = self.load.write().snapshot(br, dbr, fd);
        let a2l_summary = self
            .a2l_summary_cache
            .read()
            .clone()
            .or_else(|| self.a2l.read().as_ref().map(|d| d.summary()));
        let (hex_loaded, hex_path, hex_bytes) = self
            .wp_hex
            .read()
            .as_ref()
            .map(|h| (true, h.source_path.clone(), h.total_bytes))
            .unwrap_or((false, String::new(), 0));
        let recording = self
            .recorder
            .read()
            .as_ref()
            .map(|r| r.status())
            .unwrap_or_default();

        XcpSessionStatus {
            node_id: self.node_id.clone(),
            bus_id,
            state: *self.state.read(),
            active_page: self.active_page.read().clone(),
            a2l: a2l_summary,
            hex_loaded,
            hex_path,
            hex_bytes,
            hex_dirty: self.hex_dirty.load(Ordering::Relaxed),
            seed_key_dll: self.seed_key_info.read().clone(),
            slave_caps: self.slave_caps.read().clone(),
            consistency: *self.consistency.read(),
            calibration_locked: self.calibration_locked.load(Ordering::Relaxed),
            calibration_lock_reason: self.calibration_lock_reason.read().clone(),
            diff_count: self.diffs.read().len(),
            diffs: self.diffs.read().clone(),
            load,
            recording,
            last_error: self.last_error.read().clone(),
            last_tx_frame: self.last_tx_frame.read().clone(),
        }
    }

    pub fn live_values_snapshot(&self, symbols: Option<&[String]>) -> Vec<XcpLiveValue> {
        let map = self.live_values.read();
        match symbols {
            Some(list) => list.iter().filter_map(|s| map.get(s).cloned()).collect(),
            None => map.values().cloned().collect(),
        }
    }

    pub fn query_scope(
        &self,
        symbols: &[String],
        t_start: Option<f64>,
        t_end: Option<f64>,
        max_points: usize,
    ) -> Vec<ScopeSeriesWindow> {
        self.scope.query_window(symbols, t_start, t_end, max_points)
    }

    /// Called directly by `CanxEngine` on every incoming CAN frame (non-blocking, lock-free fast reject).
    #[inline]
    pub fn on_can_frame(&self, frame: &CanFrame) {
        // Lock-free fast reject for >99% of non-XCP CAN traffic
        if frame.id != self.slave_can_id_fast.load(Ordering::Relaxed)
            || frame.is_extended != self.is_extended_fast.load(Ordering::Relaxed)
        {
            return;
        }
        if frame.source.starts_with("xcp_master:") {
            return;
        }
        let bus_match = self.bus_id.read().as_deref() == Some(frame.bus_id.as_str());
        if !bus_match {
            return;
        }
        let Some(&pid) = frame.data.first() else { return };

        if pid >= PID_SERV {
            // CTO response / EV / SERV
            self.load
                .write()
                .record(frame.estimated_bits(), frame.data.len(), false, false);
            if pid == PID_RES || pid == PID_ERR {
                let _ = self.cto_tx.try_send(frame.data.clone());
            }
        } else {
            // DAQ DTO packet (PID 0x00..0xFB)
            self.load
                .write()
                .record(frame.estimated_bits(), frame.data.len(), false, true);
            self.handle_daq_dto(pid, &frame.data, frame.timestamp_us);
        }
    }

    fn handle_daq_dto(&self, pid: u8, data: &[u8], frame_ts_us: u64) {
        let db = match self.a2l.read().clone() {
            Some(d) => d,
            None => return,
        };
        let ts_us = if frame_ts_us > 0 { frame_ts_us } else { self.host.now_us() };

        let odt_guard = self.odt_table.read();
        let Some(layout) = odt_guard.get(&pid) else {
            return;
        };

        let mut updated = Vec::with_capacity(layout.entries.len());
        for entry in &layout.entries {
            if entry.byte_offset + entry.byte_len > data.len() {
                continue;
            }
            if let Some(m) = db.measurements.get(&entry.symbol) {
                let slice = &data[entry.byte_offset..entry.byte_offset + entry.byte_len];
                if let Some((phys, raw, text)) = db.decode_measurement(m, slice) {
                    updated.push(XcpLiveValue {
                        symbol: entry.symbol.clone(),
                        physical: phys,
                        raw,
                        text,
                        unit: entry.unit.clone(),
                        timestamp_us: ts_us,
                    });
                }
            }
        }
        drop(odt_guard);

        if updated.is_empty() {
            return;
        }
        {
            let mut lv = self.live_values.write();
            for u in &updated {
                self.scope.push(&u.symbol, u.timestamp_us, u.physical);
                self.host.on_xcp_value_update(
                    &self.node_id,
                    &u.symbol,
                    u.physical,
                    u.text.clone(),
                    u.timestamp_us,
                );
                lv.insert(u.symbol.clone(), u.clone());
            }
        }
        self.record_mdf4_snapshot(ts_us);
    }

    fn record_mdf4_snapshot(&self, ts_us: u64) {
        let mut rec_guard = self.recorder.write();
        let Some(writer) = rec_guard.as_mut() else {
            return;
        };
        let lv = self.live_values.read();
        let vals: Vec<f64> = writer
            .channels
            .iter()
            .map(|c| lv.get(&c.name).map(|v| v.physical).unwrap_or(f64::NAN))
            .collect();
        let _ = writer.write_sample((ts_us as f64) / 1_000_000.0, &vals);
    }

    /// Execute one XCP CTO request/response roundtrip with timeout & retries.
    pub async fn send_cto(&self, raw_cmd: Vec<u8>) -> Result<Vec<u8>, String> {
        let _guard = self.cto_lock.lock().await;
        let bus_id = self
            .bus_id
            .read()
            .clone()
            .ok_or_else(|| "XCP 模块尚未连接到任何 Live CAN 总线".to_string())?;
        let proto = self.protocol.read().clone();
        let payload = pad_cto(raw_cmd, proto.max_cto, proto.max_dlc_required);

        // Drain any stale response in channel
        {
            let mut rx = self.cto_rx.lock().await;
            while rx.try_recv().is_ok() {}
        }

        let retries = proto.max_retries;
        let timeout = Duration::from_millis(proto.timeout_ms.max(50) as u64);
        let mut last_err = "XCP CTO timeout".to_string();

        for attempt in 0..=retries {
            let mut frame = CanFrame::new_data(
                &bus_id,
                proto.master_can_id,
                payload.clone(),
                proto.is_extended,
                proto.is_fd,
                format!("xcp_master:{}", self.node_id),
            )
            .with_brs(proto.is_fd && proto.brs);
            frame.timestamp_us = self.host.now_us();
            let tx_info = LastTxFrameInfo {
                id: frame.id,
                is_extended: frame.is_extended,
                is_fd: frame.is_fd,
                brs: frame.brs,
                dlc: frame.dlc,
                data: frame.data.clone(),
            };
            *self.last_tx_frame.write() = Some(tx_info.clone());
            let bits = frame.estimated_bits();
            let byte_len = frame.data.len();

            let t0 = Instant::now();
            if let Err(bus_err) = self.host.send_can_frame(frame).await {
                let data_hex: String = tx_info
                    .data
                    .iter()
                    .map(|b| format!("{:02X}", b))
                    .collect::<Vec<_>>()
                    .join(" ");
                let variants = self
                    .a2l
                    .read()
                    .as_ref()
                    .map(|d| d.can_variants.clone())
                    .unwrap_or_default();
                let variant_report = describe_variant_diffs(&proto, &variants);
                return Err(format!(
                    "{}\n实际发送帧: CAN ID=0x{:X} (is_extended={}, is_fd={}, BRS={}, DLC={}, data=[{}], retry={}/{})\n{}",
                    bus_err,
                    tx_info.id,
                    tx_info.is_extended,
                    tx_info.is_fd,
                    tx_info.brs,
                    tx_info.dlc,
                    data_hex,
                    attempt + 1,
                    retries + 1,
                    variant_report
                ));
            }
            self.load.write().record(bits, byte_len, true, false);

            let resp = {
                let mut rx = self.cto_rx.lock().await;
                tokio::time::timeout(timeout, rx.recv()).await
            };

            match resp {
                Ok(Some(data)) => {
                    let rtt = t0.elapsed().as_secs_f64() * 1000.0;
                    self.load.write().last_rtt_ms = rtt;
                    if data.first() == Some(&PID_RES) {
                        return Ok(data);
                    }
                    if data.first() == Some(&PID_ERR) {
                        let code = data.get(1).copied().unwrap_or(0x31);
                        return Err(format!(
                            "ECU 返回 XCP 错误: {} (0x{:02X})",
                            xcp_error_name(code),
                            code
                        ));
                    }
                    return Ok(data);
                }
                Ok(None) => {
                    last_err = "XCP 接收通道已关闭".to_string();
                    break;
                }
                Err(_) => {
                    let data_hex: String = tx_info
                        .data
                        .iter()
                        .map(|b| format!("{:02X}", b))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let variants = self
                        .a2l
                        .read()
                        .as_ref()
                        .map(|d| d.can_variants.clone())
                        .unwrap_or_default();
                    let variant_report = describe_variant_diffs(&proto, &variants);
                    last_err = format!(
                        "XCP 应答超时 ({} ms, 重试 {}/{} 次): TX CAN ID=0x{:X} (is_extended={}, is_fd={}, BRS={}, DLC={}, data=[{}]), 期望 Slave=0x{:X}\n{}",
                        proto.timeout_ms,
                        attempt + 1,
                        retries + 1,
                        tx_info.id,
                        tx_info.is_extended,
                        tx_info.is_fd,
                        tx_info.brs,
                        tx_info.dlc,
                        data_hex,
                        proto.slave_can_id,
                        variant_report
                    );
                }
            }
        }
        Err(last_err)
    }

    pub async fn raw_cto(&self, cmd_bytes: Vec<u8>) -> Result<(Vec<u8>, f64), String> {
        let t0 = Instant::now();
        let resp = self.send_cto(cmd_bytes).await?;
        Ok((resp, t0.elapsed().as_secs_f64() * 1000.0))
    }

    pub async fn connect(
        self: &Arc<Self>,
        cfg: &XcpMasterConfig,
    ) -> Result<XcpSessionStatus, String> {
        let proto = self.protocol.read().clone();
        let variants = self
            .a2l
            .read()
            .as_ref()
            .map(|d| d.can_variants.clone())
            .unwrap_or_default();
        if let Err(err) = validate_xcp_protocol_config(&proto, &variants) {
            *self.state.write() = XcpConnectionState::Error;
            *self.last_error.write() = Some(err.clone());
            self.host.push_log(&self.node_id, "error", err.clone());
            self.emit_changed();
            return Err(err);
        }

        *self.state.write() = XcpConnectionState::Connecting;
        *self.last_error.write() = None;
        self.emit_changed();

        let res = self.send_cto(build_connect(0x00)).await;
        let data = match res {
            Ok(d) => d,
            Err(e) => {
                *self.state.write() = XcpConnectionState::Error;
                *self.last_error.write() = Some(e.clone());
                self.emit_changed();
                return Err(e);
            }
        };

        let resource = data.get(1).copied().unwrap_or(0);
        let comm_basic = data.get(2).copied().unwrap_or(0);
        let max_cto = data.get(3).copied().unwrap_or(8).max(8);
        let bo = if (comm_basic & 0x01) != 0 {
            XcpByteOrder::Motorola
        } else {
            XcpByteOrder::Intel
        };
        let ag = match (comm_basic >> 1) & 0x03 {
            1 => 2,
            2 => 4,
            _ => 1,
        };
        let max_dto = if data.len() >= 6 {
            decode_u16(&data[4..6], bo).max(8)
        } else {
            8
        };
        let proto_ver = data.get(6).copied().unwrap_or(1);
        let trans_ver = data.get(7).copied().unwrap_or(1);

        // Query GET_STATUS for current resource protection mask
        let protected = match self.send_cto(build_get_status()).await {
            Ok(st) => st.get(2).copied().unwrap_or(0),
            Err(_) => 0,
        };

        let caps = XcpSlaveCaps {
            resource_cal_pag: (resource & RES_CAL_PAG) != 0,
            resource_daq: (resource & RES_DAQ) != 0,
            resource_stim: (resource & RES_STIM) != 0,
            resource_pgm: (resource & RES_PGM) != 0,
            max_cto,
            max_dto,
            byte_order: bo,
            addr_granularity: ag,
            protocol_version: proto_ver,
            transport_version: trans_ver,
            protected_resources: protected,
            unlocked_resources: 0,
        };
        *self.slave_caps.write() = Some(caps.clone());
        {
            let mut p = self.protocol.write();
            p.max_cto = max_cto;
            p.max_dto = max_dto.min(64) as u8;
            p.byte_order = bo;
            p.addr_granularity = ag;
        }
        *self.state.write() = XcpConnectionState::Connected;
        self.host.push_log(
            &self.node_id,
            "info",
            format!(
                "XCP 已连接 ECU (CTO={}, DTO={}, {:?}, Protected=0x{:02X})",
                max_cto, max_dto, bo, protected
            ),
        );

        // Auto unlock with Seed&Key DLL if configured and resources are protected
        if cfg.protocol.auto_unlock_on_connect && protected != 0 && !cfg.seed_key_dll_path.trim().is_empty() {
            let dll_path = PathBuf::from(&cfg.seed_key_dll_path);
            for res_bit in [RES_CAL_PAG, RES_DAQ] {
                if (protected & res_bit) != 0 {
                    if let Err(e) = self.unlock_resource(&dll_path, res_bit).await {
                        self.host.push_log(
                            &self.node_id,
                            "warn",
                            format!("自动 Seed&Key 解锁资源 0x{:02X} 失败: {}", res_bit, e),
                        );
                    }
                }
            }
        }

        // Auto consistency check when HEX + A2L are loaded
        if cfg.protocol.auto_check_consistency_on_connect
            && self.a2l.read().is_some()
            && self.wp_hex.read().is_some()
        {
            let panel_cal_syms = collect_panel_cal_symbols(cfg);
            if let Err(e) = self
                .check_consistency(cfg.protocol.compare_mode, &panel_cal_syms)
                .await
            {
                self.host.push_log(
                    &self.node_id,
                    "warn",
                    format!("连接后一致性校验异常: {}", e),
                );
            }
        }

        self.emit_changed();
        Ok(self.status())
    }

    pub async fn disconnect(&self) -> Result<XcpSessionStatus, String> {
        self.stop_daq().await.ok();
        let _ = self.send_cto(build_disconnect()).await;
        *self.state.write() = XcpConnectionState::Disconnected;
        *self.slave_caps.write() = None;
        self.emit_changed();
        self.host.push_log(&self.node_id, "info", "XCP 已断开 ECU 连接".to_string());
        Ok(self.status())
    }

    pub async fn unlock_resource(&self, dll_path: &Path, resource: u8) -> Result<u8, String> {
        // Multi-part GET_SEED (mode 0 = first part, mode 1 = remaining)
        let mut seed = Vec::new();
        let mut mode = 0u8;
        loop {
            let resp = self.send_cto(build_get_seed(mode, resource)).await?;
            let remaining = resp.get(1).copied().unwrap_or(0);
            if remaining == 0 {
                break;
            }
            let chunk = &resp[2..];
            let take = (remaining as usize).min(chunk.len());
            seed.extend_from_slice(&chunk[..take]);
            if take >= remaining as usize {
                break;
            }
            mode = 1;
        }
        if seed.is_empty() {
            return Ok(resource);
        }

        let key = compute_key_from_seed(dll_path, resource, &seed).map_err(|e| e.to_string())?;
        let max_cto = self.protocol.read().max_cto.max(8) as usize;
        let max_chunk = max_cto.saturating_sub(2).max(1);

        let mut offset = 0usize;
        let mut final_prot = 0u8;
        while offset < key.len() {
            let remaining = (key.len() - offset) as u8;
            let end = (offset + max_chunk).min(key.len());
            let resp = self.send_cto(build_unlock(remaining, &key[offset..end])).await?;
            final_prot = resp.get(1).copied().unwrap_or(0);
            offset = end;
        }

        if let Some(caps) = self.slave_caps.write().as_mut() {
            caps.protected_resources = final_prot;
            caps.unlocked_resources |= resource;
        }
        self.host.push_log(
            &self.node_id,
            "info",
            format!("Seed&Key 解锁成功 (资源 0x{:02X}, 剩余保护掩码 0x{:02X})", resource, final_prot),
        );
        self.emit_changed();
        Ok(final_prot)
    }

    pub async fn switch_page(&self, target: &str) -> Result<XcpSessionStatus, String> {
        let proto = self.protocol.read().clone();
        let page = if target.eq_ignore_ascii_case("rp") {
            proto.rp_page
        } else {
            proto.wp_page
        };
        let _ = self.send_cto(build_set_cal_page(0x83, proto.cal_segment, page)).await;
        *self.active_page.write() = if target.eq_ignore_ascii_case("rp") {
            "rp".to_string()
        } else {
            "wp".to_string()
        };
        self.emit_changed();
        Ok(self.status())
    }

    /// Upload `len` bytes from ECU at `(addr, ext)`.
    pub async fn upload_memory(&self, addr: u32, ext: u8, len: usize) -> Result<Vec<u8>, String> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let proto = self.protocol.read().clone();
        let max_chunk = (proto.max_cto as usize).saturating_sub(1).max(1);

        // Single-shot SHORT_UPLOAD for small reads
        if len <= max_chunk {
            if let Ok(resp) = self
                .send_cto(build_short_upload(len as u8, addr, ext, proto.byte_order))
                .await
            {
                if resp.len() >= 1 + len {
                    return Ok(resp[1..1 + len].to_vec());
                }
            }
        }

        // Standard SET_MTA + repeated UPLOAD
        self.send_cto(build_set_mta(addr, ext, proto.byte_order)).await?;
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let req = (len - out.len()).min(max_chunk) as u8;
            let resp = self.send_cto(build_upload(req)).await?;
            let avail = resp.len().saturating_sub(1).min(req as usize);
            out.extend_from_slice(&resp[1..1 + avail]);
            if avail == 0 {
                return Err(format!("ECU UPLOAD at 0x{:08X} returned 0 bytes", addr));
            }
        }
        Ok(out)
    }

    /// Download `bytes` to ECU at `(addr, ext)`.
    pub async fn download_memory(&self, addr: u32, ext: u8, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let proto = self.protocol.read().clone();
        let max_cto = proto.max_cto.max(8) as usize;
        let max_chunk = max_cto.saturating_sub(2).max(1);

        // Fast SHORT_DOWNLOAD when CAN-FD / fits in single CTO (header 8 bytes)
        if bytes.len() + 8 <= max_cto {
            if self
                .send_cto(build_short_download(addr, ext, bytes, proto.byte_order))
                .await
                .is_ok()
            {
                return Ok(());
            }
        }

        // Standard SET_MTA + chunked DOWNLOAD
        self.send_cto(build_set_mta(addr, ext, proto.byte_order)).await?;
        let mut offset = 0usize;
        while offset < bytes.len() {
            let chunk_len = (bytes.len() - offset).min(max_chunk);
            self.send_cto(build_download(chunk_len as u8, &bytes[offset..offset + chunk_len]))
                .await?;
            offset += chunk_len;
        }
        Ok(())
    }

    /// Compare loaded HEX calibration image against live ECU memory.
    /// If any mismatch is detected, locks calibration (`calibration_locked = true`) until synced!
    pub async fn check_consistency(
        &self,
        mode: XcpCompareMode,
        panel_cal_symbols: &[String],
    ) -> Result<XcpSessionStatus, String> {
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;
        let wp_img = self
            .wp_hex
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 HEX 文件".to_string())?;

        let mut target_syms: Vec<String> = panel_cal_symbols.to_vec();
        if target_syms.is_empty() {
            // Fallback: check up to 64 non-readonly characteristics present in HEX
            for name in &db.characteristic_order {
                if let Some(c) = db.characteristics.get(name) {
                    if !c.read_only && wp_img.read_bytes(c.address, 1).is_some() {
                        target_syms.push(name.clone());
                        if target_syms.len() >= 64 {
                            break;
                        }
                    }
                }
            }
        }

        let mut diffs = Vec::new();
        let mut segment_mismatch = false;

        // 1. Symbol-level exact comparison (panel_vars & hybrid)
        if mode != XcpCompareMode::FullSegment || !target_syms.is_empty() {
            for sym in &target_syms {
                let Some(c) = db.characteristics.get(sym) else {
                    continue;
                };
                let regions = db.characteristic_memory_regions(c);
                let mut ecu_tmp = HexImage::new();
                let mut any_diff = false;
                let mut total_len = 0usize;

                for (addr, len) in regions {
                    let Some(hex_bytes) = wp_img.read_bytes(addr, len) else {
                        continue;
                    };
                    let ecu_bytes = self.upload_memory(addr, c.address_ext, len).await?;
                    total_len += len;
                    ecu_tmp.write_bytes(addr, &ecu_bytes);
                    if hex_bytes != ecu_bytes {
                        any_diff = true;
                    }
                }

                if any_diff {
                    let hex_str = db
                        .decode_characteristic(sym, &wp_img)
                        .map(|v| format_char_summary(&v))
                        .unwrap_or_else(|_| "?".to_string());
                    let ecu_str = db
                        .decode_characteristic(sym, &ecu_tmp)
                        .map(|v| format_char_summary(&v))
                        .unwrap_or_else(|_| "?".to_string());
                    diffs.push(XcpCalDiffEntry {
                        symbol: sym.clone(),
                        address_hex: format!("0x{:08X}", c.address),
                        hex_value: hex_str,
                        ecu_value: ecu_str,
                        byte_len: total_len,
                    });
                }
            }
        }

        // 2. Optional segment-level BUILD_CHECKSUM check (full_segment & hybrid when DATA segments exist)
        if matches!(mode, XcpCompareMode::FullSegment | XcpCompareMode::Hybrid) {
            let proto = self.protocol.read().clone();
            for seg in &db.memory_segments {
                if !seg.prg_type.eq_ignore_ascii_case("DATA") || seg.size == 0 || seg.size > 4 * 1024 * 1024 {
                    continue;
                }
                if let Some(hex_crc) = wp_img.xcp_checksum_crc16_ccitt(seg.address, seg.size as usize) {
                    if self.send_cto(build_set_mta(seg.address, 0, proto.byte_order)).await.is_ok() {
                        if let Ok(resp) = self.send_cto(build_checksum(seg.size, proto.byte_order)).await {
                            if resp.len() >= 8 {
                                let cksum_type = resp[1];
                                let ecu_cksum = decode_u32(&resp[4..8], proto.byte_order);
                                let hex_cksum = match cksum_type {
                                    0x03 => wp_img.xcp_checksum_add_44(seg.address, seg.size as usize),
                                    0x07 => Some(hex_crc),
                                    _ => None,
                                };
                                if let Some(expected) = hex_cksum {
                                    if expected != ecu_cksum {
                                        segment_mismatch = true;
                                        if diffs.is_empty() {
                                            diffs.push(XcpCalDiffEntry {
                                                symbol: format!("[Segment {}]", seg.name),
                                                address_hex: format!("0x{:08X}", seg.address),
                                                hex_value: format!("CRC 0x{:08X}", expected),
                                                ecu_value: format!("CRC 0x{:08X}", ecu_cksum),
                                                byte_len: seg.size as usize,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let has_mismatch = !diffs.is_empty() || segment_mismatch;
        *self.diffs.write() = diffs.clone();
        if has_mismatch {
            *self.consistency.write() = XcpConsistencyState::Mismatch;
            self.calibration_locked.store(true, Ordering::Relaxed);
            let reason = format!(
                "HEX 标定数据与 ECU 实际数据不一致（检测到 {} 项差异），已自动关闭在线标定功能，请先执行「HEX → ECU」或「ECU → 面板」同步。",
                diffs.len()
            );
            *self.calibration_lock_reason.write() = Some(reason.clone());
            self.host.push_log(&self.node_id, "warn", reason);
        } else {
            *self.consistency.write() = XcpConsistencyState::Consistent;
            self.calibration_locked.store(false, Ordering::Relaxed);
            *self.calibration_lock_reason.write() = None;
            self.host.push_log(
                &self.node_id,
                "info",
                format!("HEX 与 ECU 标定数据一致性校验通过 (Diff: 0, 已核验 {} 项)", target_syms.len()),
            );
        }

        self.emit_changed();
        Ok(self.status())
    }

    /// Sync Working Page HEX data -> ECU memory, then re-verify and unlock calibration.
    pub async fn sync_hex_to_ecu(&self, panel_cal_symbols: &[String]) -> Result<XcpSessionStatus, String> {
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;
        let wp_img = self
            .wp_hex
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 HEX 文件".to_string())?;

        let mut syms: Vec<String> = self
            .diffs
            .read()
            .iter()
            .filter(|d| !d.symbol.starts_with('['))
            .map(|d| d.symbol.clone())
            .collect();
        if syms.is_empty() {
            syms = panel_cal_symbols.to_vec();
        }
        if syms.is_empty() {
            for name in &db.characteristic_order {
                if let Some(c) = db.characteristics.get(name) {
                    if !c.read_only && wp_img.read_bytes(c.address, 1).is_some() {
                        syms.push(name.clone());
                    }
                }
            }
        }

        let mut written_count = 0usize;
        for sym in &syms {
            let Some(c) = db.characteristics.get(sym) else { continue };
            if c.read_only {
                continue;
            }
            for (addr, len) in db.characteristic_memory_regions(c) {
                if let Some(hex_bytes) = wp_img.read_bytes(addr, len) {
                    self.download_memory(addr, c.address_ext, &hex_bytes).await?;
                    written_count += 1;
                }
            }
        }

        self.host.push_log(
            &self.node_id,
            "info",
            format!("已将 HEX 数据同步到 ECU（共下发 {} 段），正在复核一致性...", written_count),
        );
        self.check_consistency(XcpCompareMode::PanelVars, &syms).await
    }

    /// Sync ECU actual memory -> Working Page HEX & panel cache, then unlock calibration.
    pub async fn sync_ecu_to_panel(&self, panel_cal_symbols: &[String]) -> Result<XcpSessionStatus, String> {
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;

        let mut syms: Vec<String> = self
            .diffs
            .read()
            .iter()
            .filter(|d| !d.symbol.starts_with('['))
            .map(|d| d.symbol.clone())
            .collect();
        for s in panel_cal_symbols {
            if !syms.contains(s) {
                syms.push(s.clone());
            }
        }
        if syms.is_empty() {
            for name in &db.characteristic_order {
                if let Some(c) = db.characteristics.get(name) {
                    if !c.read_only {
                        syms.push(name.clone());
                        if syms.len() >= 64 {
                            break;
                        }
                    }
                }
            }
        }

        let mut pulled = 0usize;
        let ts_us = self.host.now_us();
        for sym in &syms {
            let Some(c) = db.characteristics.get(sym) else { continue };
            for (addr, len) in db.characteristic_memory_regions(c) {
                let ecu_bytes = self.upload_memory(addr, c.address_ext, len).await?;
                {
                    let mut wp = self.wp_hex.write();
                    let img = wp.get_or_insert_with(HexImage::new);
                    img.write_bytes(addr, &ecu_bytes);
                }
                pulled += 1;
            }
            if let Some(img) = self.wp_hex.read().as_ref() {
                if let Ok(CharacteristicValue::Scalar { physical, text, .. }) =
                    db.decode_characteristic(sym, img)
                {
                    self.host
                        .on_xcp_value_update(&self.node_id, sym, physical, text, ts_us);
                }
            }
        }

        self.hex_dirty.store(true, Ordering::Relaxed);
        *self.diffs.write() = Vec::new();
        *self.consistency.write() = XcpConsistencyState::Consistent;
        self.calibration_locked.store(false, Ordering::Relaxed);
        *self.calibration_lock_reason.write() = None;
        self.host.push_log(
            &self.node_id,
            "info",
            format!("已将 ECU 数据同步到面板与内存 HEX（共读取 {} 段），在线标定已解锁", pulled),
        );
        self.emit_changed();
        Ok(self.status())
    }

    /// Read a characteristic's value (from live ECU if connected, else from Working/Reference HEX).
    pub async fn read_characteristic(&self, symbol: &str) -> Result<CharacteristicValue, String> {
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;
        let c = db
            .characteristics
            .get(symbol)
            .ok_or_else(|| format!("A2L 中未找到标定量 '{}'", symbol))?
            .clone();

        let use_rp = self.active_page.read().as_str() == "rp";
        if !use_rp && matches!(*self.state.read(), XcpConnectionState::Connected | XcpConnectionState::Measuring) {
            let mut tmp = self.wp_hex.read().clone().unwrap_or_else(HexImage::new);
            for (addr, len) in db.characteristic_memory_regions(&c) {
                let bytes = self.upload_memory(addr, c.address_ext, len).await?;
                tmp.write_bytes(addr, &bytes);
            }
            return db.decode_characteristic(symbol, &tmp).map_err(|e| e.to_string());
        }

        let img_opt = if use_rp {
            self.rp_hex.read().clone()
        } else {
            self.wp_hex.read().clone()
        };
        let img = img_opt.ok_or_else(|| "未连接 ECU 且尚未加载 HEX 文件".to_string())?;
        db.decode_characteristic(symbol, &img).map_err(|e| e.to_string())
    }

    /// Write a characteristic online to ECU + update Working Page HEX (strictly enforces consistency lock!).
    pub async fn write_characteristic(
        &self,
        symbol: &str,
        value: CharacteristicValue,
    ) -> Result<CharacteristicValue, String> {
        if self.active_page.read().as_str() == "rp" {
            return Err("当前处于 Reference Page (RP) 只读页，请切换至 Working Page (WP) 再进行标定".to_string());
        }
        if self.calibration_locked.load(Ordering::Relaxed) {
            let reason = self
                .calibration_lock_reason
                .read()
                .clone()
                .unwrap_or_else(|| "HEX 与 ECU 数据不一致，标定功能已锁定，请先执行同步".to_string());
            return Err(reason);
        }
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;
        let c = db
            .characteristics
            .get(symbol)
            .ok_or_else(|| format!("A2L 中未找到标定量 '{}'", symbol))?
            .clone();

        let existing = self.wp_hex.read().clone();
        let patches = db
            .encode_characteristic_patches(symbol, &value, existing.as_ref())
            .map_err(|e| e.to_string())?;

        // If connected to ECU, download patches online first
        if matches!(*self.state.read(), XcpConnectionState::Connected | XcpConnectionState::Measuring) {
            for (addr, bytes) in &patches {
                self.download_memory(*addr, c.address_ext, bytes).await?;
            }
        }

        // Update Working Page HEX in memory
        {
            let mut wp = self.wp_hex.write();
            let img = wp.get_or_insert_with(HexImage::new);
            for (addr, bytes) in &patches {
                img.write_bytes(*addr, bytes);
            }
        }
        self.hex_dirty.store(true, Ordering::Relaxed);

        let decoded = self
            .wp_hex
            .read()
            .as_ref()
            .and_then(|img| db.decode_characteristic(symbol, img).ok())
            .unwrap_or(value);

        if let CharacteristicValue::Scalar { physical, text, .. } = &decoded {
            self.host.on_xcp_value_update(
                &self.node_id,
                symbol,
                *physical,
                text.clone(),
                self.host.now_us(),
            );
        }
        self.emit_changed();
        Ok(decoded)
    }

    /// Start hybrid DAQ + multi-rate Polling acquisition for the requested measurements.
    pub async fn start_daq(
        self: &Arc<Self>,
        items: Vec<XcpAcqRequest>,
    ) -> Result<XcpSessionStatus, String> {
        let _acq_guard = self.acq_lock.lock().await;
        self.start_daq_inner(items).await
    }

    /// Seamlessly reconfigure active acquisition when panel measurement items change.
    /// No-op if session is not currently `Measuring` or if the effective acquisition signature is unchanged.
    pub async fn reconfigure_panel_acquisition(
        self: &Arc<Self>,
        items: Vec<XcpAcqRequest>,
    ) -> Result<XcpSessionStatus, String> {
        let _acq_guard = self.acq_lock.lock().await;
        if *self.state.read() != XcpConnectionState::Measuring {
            return Ok(self.status());
        }
        if items.is_empty() {
            self.stop_daq_inner(true).await;
            return Ok(self.status());
        }
        let Some(db) = self.a2l.read().clone() else {
            return Ok(self.status());
        };
        let proto = self.protocol.read().clone();
        let slave_supports_daq = self
            .slave_caps
            .read()
            .as_ref()
            .map(|c| c.resource_daq)
            .unwrap_or(true);
        let (_, _, _, next_sig) =
            Self::resolve_acq_plan(&db, &proto, slave_supports_daq, &items);
        if next_sig.is_empty() {
            self.stop_daq_inner(true).await;
            return Ok(self.status());
        }
        if *self.active_acq_sig.read() == next_sig {
            return Ok(self.status());
        }
        self.start_daq_inner(items).await
    }

    fn resolve_acq_plan(
        db: &A2lDatabase,
        proto: &XcpProtocolConfig,
        slave_supports_daq: bool,
        items: &[XcpAcqRequest],
    ) -> (
        Vec<(String, u16, u8)>,
        Vec<(String, u32)>,
        Vec<String>,
        Vec<(String, bool, u16, u8, u32)>,
    ) {
        let mut daq_items: Vec<(String, u16, u8)> = Vec::new();
        let mut poll_items: Vec<(String, u32)> = Vec::new();
        let mut all_syms: Vec<String> = Vec::new();
        let mut sig: Vec<(String, bool, u16, u8, u32)> = Vec::new();

        for req in items {
            let Some(m) = db.measurements.get(&req.symbol) else {
                continue;
            };
            if all_syms.contains(&req.symbol) {
                continue;
            }
            all_syms.push(req.symbol.clone());

            let eff_mode = req.mode.unwrap_or(proto.acquisition_mode);
            let want_daq = match eff_mode {
                XcpAcquisitionMode::Daq => true,
                XcpAcquisitionMode::Polling => false,
                XcpAcquisitionMode::Auto => slave_supports_daq,
            };

            if want_daq {
                let ev = req
                    .event_channel
                    .or(m.default_event_channel)
                    .unwrap_or(proto.default_event_channel);
                let prescaler = req.prescaler.unwrap_or(1).max(1);
                daq_items.push((req.symbol.clone(), ev, prescaler));
                sig.push((req.symbol.clone(), true, ev, prescaler, 0));
            } else {
                let period = req
                    .polling_period_ms
                    .unwrap_or(proto.polling_period_ms)
                    .max(10);
                poll_items.push((req.symbol.clone(), period));
                sig.push((req.symbol.clone(), false, 0, 0, period));
            }
        }

        (daq_items, poll_items, all_syms, sig)
    }

    async fn start_daq_inner(
        self: &Arc<Self>,
        items: Vec<XcpAcqRequest>,
    ) -> Result<XcpSessionStatus, String> {
        if !matches!(
            *self.state.read(),
            XcpConnectionState::Connected | XcpConnectionState::Measuring
        ) {
            return Err("请先连接 XCP ECU 再启动观测量采集".to_string());
        }
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;

        let proto = self.protocol.read().clone();
        let slave_supports_daq = self
            .slave_caps
            .read()
            .as_ref()
            .map(|c| c.resource_daq)
            .unwrap_or(true);

        let (daq_items, mut poll_items, all_syms, next_sig) =
            Self::resolve_acq_plan(&db, &proto, slave_supports_daq, &items);

        if all_syms.is_empty() {
            return Err("当前面板没有可采集的 A2L 观测量，请先在观测窗口中添加变量".to_string());
        }

        let was_measuring = *self.state.read() == XcpConnectionState::Measuring;
        self.stop_daq_inner(false).await;

        *self.daq_symbols.write() = all_syms;

        if !daq_items.is_empty() {
            match self.configure_and_start_dynamic_daq(&db, &daq_items).await {
                Ok(()) => {}
                Err(e) => {
                    if proto.acquisition_mode == XcpAcquisitionMode::Daq && poll_items.is_empty() {
                        if was_measuring {
                            *self.state.write() = XcpConnectionState::Connected;
                            self.emit_changed();
                        }
                        return Err(e);
                    }
                    self.host.push_log(
                        &self.node_id,
                        "warn",
                        format!("动态 DAQ 配置失败（{}），已自动将 DAQ 变量回退至 Polling 轮询模式", e),
                    );
                    for (sym, _, _) in daq_items {
                        poll_items.push((sym, proto.polling_period_ms.max(10)));
                    }
                }
            }
        }

        if !poll_items.is_empty() {
            self.start_polling_loop(poll_items);
        }

        *self.active_acq_sig.write() = next_sig;
        *self.state.write() = XcpConnectionState::Measuring;
        self.emit_changed();
        Ok(self.status())
    }

    async fn configure_and_start_dynamic_daq(
        &self,
        db: &A2lDatabase,
        items: &[(String, u16, u8)],
    ) -> Result<(), String> {
        let proto = self.protocol.read().clone();
        let bo = proto.byte_order;
        let max_dto = (proto.max_dto as usize).max(8);
        let ts_bytes = (proto.timestamp_bytes as usize).min(4);

        // Group symbols by (event_channel, prescaler) so different sampling rates run simultaneously!
        let mut by_raster: HashMap<(u16, u8), Vec<String>> = HashMap::new();
        for (sym, ev, presc) in items {
            let entry = by_raster.entry((*ev, (*presc).max(1))).or_default();
            if !entry.contains(sym) {
                entry.push(sym.clone());
            }
        }

        // Pack each raster's symbols into ODTs respecting max_dto
        let mut daq_lists: Vec<(u16, u8, Vec<Vec<(String, u32, u8, usize)>>)> = Vec::new();
        for ((ev, presc), syms) in by_raster {
            let mut odts: Vec<Vec<(String, u32, u8, usize)>> = Vec::new();
            let mut cur_odt: Vec<(String, u32, u8, usize)> = Vec::new();
            let mut cur_len = 1 + ts_bytes; // PID + optional timestamp in first ODT
            for sym in syms {
                let Some(m) = db.measurements.get(&sym) else { continue };
                let sz = m.byte_size().min(max_dto.saturating_sub(1));
                if cur_len + sz > max_dto && !cur_odt.is_empty() {
                    odts.push(std::mem::take(&mut cur_odt));
                    cur_len = 1; // Subsequent ODTs only have 1-byte PID
                }
                cur_odt.push((sym, m.address, m.address_ext, sz));
                cur_len += sz;
            }
            if !cur_odt.is_empty() {
                odts.push(cur_odt);
            }
            if !odts.is_empty() {
                daq_lists.push((ev, presc, odts));
            }
        }

        self.send_cto(build_free_daq()).await?;
        self.send_cto(build_alloc_daq(daq_lists.len() as u16, bo)).await?;

        for (daq_idx, (_, _, odts)) in daq_lists.iter().enumerate() {
            self.send_cto(build_alloc_odt(daq_idx as u16, odts.len() as u8, bo)).await?;
        }

        let mut total_odts = 0u16;
        let mut total_entries = 0u16;
        for (daq_idx, (_, _, odts)) in daq_lists.iter().enumerate() {
            for (odt_idx, entries) in odts.iter().enumerate() {
                self.send_cto(build_alloc_odt_entry(
                    daq_idx as u16,
                    odt_idx as u8,
                    entries.len() as u8,
                    bo,
                ))
                .await?;
                total_odts += 1;
                total_entries += entries.len() as u16;
            }
        }

        for (daq_idx, (_, _, odts)) in daq_lists.iter().enumerate() {
            for (odt_idx, entries) in odts.iter().enumerate() {
                self.send_cto(build_set_daq_ptr(daq_idx as u16, odt_idx as u8, 0, bo)).await?;
                for &(_, addr, ext, sz) in entries {
                    self.send_cto(build_write_daq(0xFF, sz as u8, ext, addr, bo)).await?;
                }
            }
        }

        let mut pid_map = HashMap::new();
        let mode_byte = if ts_bytes > 0 { 0x10 } else { 0x00 };
        for (daq_idx, (ev, presc, odts)) in daq_lists.iter().enumerate() {
            self.send_cto(build_set_daq_list_mode(
                mode_byte,
                daq_idx as u16,
                *ev,
                *presc,
                0,
                bo,
            ))
            .await?;
            let resp = self
                .send_cto(build_start_stop_daq_list(0x02, daq_idx as u16, bo))
                .await?;
            let first_pid = resp.get(1).copied().unwrap_or(0);
            for (odt_idx, entries) in odts.iter().enumerate() {
                let mut byte_off = 1 + if odt_idx == 0 { ts_bytes } else { 0 };
                let mut mapped = Vec::with_capacity(entries.len());
                for (sym, _, _, sz) in entries {
                    let unit = db
                        .measurements
                        .get(sym)
                        .map(|m| {
                            if !m.unit.is_empty() {
                                m.unit.clone()
                            } else {
                                db.compu_methods
                                    .get(&m.compu_method)
                                    .map(|c| c.unit.clone())
                                    .unwrap_or_default()
                            }
                        })
                        .unwrap_or_default();
                    mapped.push(OdtEntryMap {
                        symbol: sym.clone(),
                        unit,
                        byte_offset: byte_off,
                        byte_len: *sz,
                    });
                    byte_off += *sz;
                }
                pid_map.insert(
                    first_pid.wrapping_add(odt_idx as u8),
                    OdtLayout {
                        pid: first_pid.wrapping_add(odt_idx as u8),
                        entries: mapped,
                    },
                );
            }
        }

        *self.odt_table.write() = pid_map;
        {
            let mut lw = self.load.write();
            lw.daq_lists_active = daq_lists.len() as u16;
            lw.odt_allocated = total_odts;
            lw.odt_entries_allocated = total_entries;
            lw.odt_max_capacity = 252; // Max PIDs in XCP DAQ (0x00..0xFB)
        }

        self.send_cto(build_start_stop_synch(0x01)).await?;
        self.host.push_log(
            &self.node_id,
            "info",
            format!(
                "XCP DAQ 已启动 ({} Lists, {} ODTs, {} Entries)",
                daq_lists.len(),
                total_odts,
                total_entries
            ),
        );
        Ok(())
    }

    fn stop_polling_only(&self) {
        if let Some(prev) = self.polling_cancel.write().take() {
            prev.store(true, Ordering::SeqCst);
        }
    }

    /// Multi-rate Polling scheduler: each measurement is polled on its own configured interval (ms).
    fn start_polling_loop(self: &Arc<Self>, items: Vec<(String, u32)>) {
        self.stop_polling_only();
        let stop = Arc::new(AtomicBool::new(false));
        *self.polling_cancel.write() = Some(stop.clone());
        let sess = self.clone();
        tokio::spawn(async move {
            let min_period_ms = items
                .iter()
                .map(|(_, p)| *p)
                .min()
                .unwrap_or(50)
                .clamp(10, 100) as u64;
            let now0 = Instant::now();
            let mut schedule: Vec<(String, Duration, Instant)> = items
                .into_iter()
                .map(|(s, p)| (s, Duration::from_millis(p.max(10) as u64), now0))
                .collect();

            let mut ticker = tokio::time::interval(Duration::from_millis(min_period_ms));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            while !stop.load(Ordering::Relaxed) {
                ticker.tick().await;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let db = match sess.a2l.read().clone() {
                    Some(d) => d,
                    None => continue,
                };
                let now = Instant::now();
                let mut any = false;
                for (sym, period, next_due) in &mut schedule {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if now < *next_due {
                        continue;
                    }
                    *next_due = now + *period;
                    let Some(m) = db.measurements.get(sym) else { continue };
                    if let Ok(bytes) = sess.upload_memory(m.address, m.address_ext, m.byte_size()).await {
                        if let Some((phys, raw, text)) = db.decode_measurement(m, &bytes) {
                            let ts_us = sess.host.now_us();
                            let unit = if !m.unit.is_empty() {
                                m.unit.clone()
                            } else {
                                db.compu_methods
                                    .get(&m.compu_method)
                                    .map(|c| c.unit.clone())
                                    .unwrap_or_default()
                            };
                            sess.scope.push(sym, ts_us, phys);
                            sess.host
                                .on_xcp_value_update(&sess.node_id, sym, phys, text.clone(), ts_us);
                            sess.live_values.write().insert(
                                sym.clone(),
                                XcpLiveValue {
                                    symbol: sym.clone(),
                                    physical: phys,
                                    raw,
                                    text,
                                    unit,
                                    timestamp_us: ts_us,
                                },
                            );
                            any = true;
                        }
                    }
                }
                if any {
                    sess.record_mdf4_snapshot(sess.host.now_us());
                }
            }
        });
    }

    async fn stop_daq_inner(&self, emit_event: bool) {
        self.stop_polling_only();
        let had_daq = !self.odt_table.read().is_empty();
        if *self.state.read() == XcpConnectionState::Measuring {
            if had_daq {
                let _ = self.send_cto(build_start_stop_synch(0x00)).await;
            }
            if emit_event {
                *self.state.write() = XcpConnectionState::Connected;
            }
        }
        self.odt_table.write().clear();
        self.active_acq_sig.write().clear();
        {
            let mut lw = self.load.write();
            lw.daq_lists_active = 0;
            lw.odt_allocated = 0;
            lw.odt_entries_allocated = 0;
        }
        if emit_event {
            self.emit_changed();
        }
    }

    pub async fn stop_daq(&self) -> Result<XcpSessionStatus, String> {
        let _acq_guard = self.acq_lock.lock().await;
        self.stop_daq_inner(true).await;
        Ok(self.status())
    }

    pub async fn read_measurement_now(&self, symbol: &str) -> Result<XcpLiveValue, String> {
        if let Some(cached) = self.live_values.read().get(symbol).cloned() {
            if *self.state.read() == XcpConnectionState::Measuring {
                return Ok(cached);
            }
        }
        let db = self
            .a2l
            .read()
            .clone()
            .ok_or_else(|| "尚未加载 A2L 文件".to_string())?;
        let m = db
            .measurements
            .get(symbol)
            .ok_or_else(|| format!("A2L 中未找到观测量 '{}'", symbol))?
            .clone();
        let bytes = self.upload_memory(m.address, m.address_ext, m.byte_size()).await?;
        let (phys, raw, text) = db
            .decode_measurement(&m, &bytes)
            .ok_or_else(|| "观测量解码失败".to_string())?;
        let unit = if !m.unit.is_empty() {
            m.unit.clone()
        } else {
            db.compu_methods
                .get(&m.compu_method)
                .map(|c| c.unit.clone())
                .unwrap_or_default()
        };
        let lv = XcpLiveValue {
            symbol: symbol.to_string(),
            physical: phys,
            raw,
            text,
            unit,
            timestamp_us: self.host.now_us(),
        };
        self.live_values.write().insert(symbol.to_string(), lv.clone());
        Ok(lv)
    }

    pub fn start_recording(&self, output_path: &Path, symbols: Vec<String>) -> Result<XcpRecordingStatus, String> {
        if self.recorder.read().is_some() {
            return Err("当前已有正在进行的 XCP 录制任务".to_string());
        }
        let db_opt = self.a2l.read().clone();
        let mut syms = symbols;
        if syms.is_empty() {
            syms = self.daq_symbols.read().clone();
        }
        if syms.is_empty() {
            syms = self.live_values.read().keys().cloned().collect();
        }
        if syms.is_empty() {
            return Err("没有可录制的 XCP 观测量，请先在实验面板添加观测量".to_string());
        }

        let specs: Vec<Mdf4ChannelSpec> = syms
            .into_iter()
            .map(|name| {
                let (unit, comment) = db_opt
                    .as_ref()
                    .and_then(|db| db.measurements.get(&name).map(|m| {
                        let u = if !m.unit.is_empty() {
                            m.unit.clone()
                        } else {
                            db.compu_methods
                                .get(&m.compu_method)
                                .map(|c| c.unit.clone())
                                .unwrap_or_default()
                        };
                        (u, m.description.clone())
                    }))
                    .unwrap_or_default();
                Mdf4ChannelSpec { name, unit, comment }
            })
            .collect();

        let writer = Mdf4Writer::create(output_path, specs).map_err(|e| e.to_string())?;
        let st = writer.status();
        *self.recorder.write() = Some(writer);
        self.host.push_log(
            &self.node_id,
            "info",
            format!("已开始 XCP MDF4 录制 -> {}", output_path.display()),
        );
        self.emit_changed();
        Ok(st)
    }

    pub fn stop_recording(&self) -> Result<XcpRecordingStatus, String> {
        let mut guard = self.recorder.write();
        let Some(mut writer) = guard.take() else {
            return Ok(XcpRecordingStatus::default());
        };
        let st = writer.finalize().map_err(|e| e.to_string())?;
        self.host.push_log(
            &self.node_id,
            "info",
            format!(
                "已停止 XCP MDF4 录制（共 {} 条样本，保存至 {}）",
                st.sample_count, st.file_path
            ),
        );
        drop(guard);
        self.emit_changed();
        Ok(st)
    }
}

pub fn collect_panel_cal_symbols(cfg: &XcpMasterConfig) -> Vec<String> {
    let mut out = Vec::new();
    for w in &cfg.panel.windows {
        if w.kind == XcpSubWindowKind::Calibration {
            for item in &w.items {
                if !out.contains(&item.symbol) {
                    out.push(item.symbol.clone());
                }
            }
        }
    }
    for b in &cfg.sysvar_bindings {
        if b.symbol_kind == canx_core::XcpSymbolKind::Characteristic && !out.contains(&b.symbol_name) {
            out.push(b.symbol_name.clone());
        }
    }
    out
}

pub fn collect_panel_meas_items(cfg: &XcpMasterConfig) -> Vec<XcpAcqRequest> {
    let mut out: Vec<XcpAcqRequest> = Vec::new();
    // Measure windows take priority for per-symbol acquisition settings (mode/raster/polling rate)
    for w in &cfg.panel.windows {
        if w.kind == XcpSubWindowKind::Measure {
            for item in &w.items {
                if !out.iter().any(|r| r.symbol == item.symbol) {
                    out.push(XcpAcqRequest {
                        symbol: item.symbol.clone(),
                        mode: item.acq_mode,
                        event_channel: item.event_channel,
                        prescaler: item.prescaler,
                        polling_period_ms: item.polling_period_ms,
                    });
                }
            }
        }
    }
    for w in &cfg.panel.windows {
        if w.kind == XcpSubWindowKind::Oscilloscope {
            for item in &w.items {
                if !out.iter().any(|r| r.symbol == item.symbol) {
                    out.push(XcpAcqRequest {
                        symbol: item.symbol.clone(),
                        mode: item.acq_mode,
                        event_channel: item.event_channel,
                        prescaler: item.prescaler,
                        polling_period_ms: item.polling_period_ms,
                    });
                }
            }
        }
    }
    for b in &cfg.sysvar_bindings {
        if b.symbol_kind == canx_core::XcpSymbolKind::Measurement
            && !out.iter().any(|r| r.symbol == b.symbol_name)
        {
            out.push(XcpAcqRequest {
                symbol: b.symbol_name.clone(),
                mode: None,
                event_channel: None,
                prescaler: None,
                polling_period_ms: None,
            });
        }
    }
    out
}

fn format_char_summary(v: &CharacteristicValue) -> String {
    match v {
        CharacteristicValue::Scalar { physical, text, .. } => {
            if let Some(t) = text {
                format!("{} ({})", t, physical)
            } else {
                format!("{:.5}", physical)
            }
        }
        CharacteristicValue::Array { values } => format!("[{} pts]", values.len()),
        CharacteristicValue::Curve { values, .. } => format!("Curve[{}]", values.len()),
        CharacteristicValue::Map { axis_x, axis_y, .. } => {
            format!("Map[{}x{}]", axis_x.len(), axis_y.len())
        }
        CharacteristicValue::Ascii { text } => format!("\"{}\"", text),
    }
}

/// Manages all `XcpSession` instances across topology nodes.
pub struct XcpManager {
    host: Arc<dyn XcpHostBridge>,
    sessions: RwLock<HashMap<String, Arc<XcpSession>>>,
    session_count: AtomicUsize,
    pub events_tx: broadcast::Sender<String>,
}

impl XcpManager {
    pub fn new(host: Arc<dyn XcpHostBridge>) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(256);
        Arc::new(Self {
            host,
            sessions: RwLock::new(HashMap::new()),
            session_count: AtomicUsize::new(0),
            events_tx,
        })
    }

    pub fn get_or_create(&self, node_id: &str) -> Arc<XcpSession> {
        if let Some(s) = self.sessions.read().get(node_id).cloned() {
            return s;
        }
        let mut map = self.sessions.write();
        let res = map
            .entry(node_id.to_string())
            .or_insert_with(|| XcpSession::new(node_id.to_string(), self.host.clone(), self.events_tx.clone()))
            .clone();
        self.session_count.store(map.len(), Ordering::Relaxed);
        res
    }

    pub fn get(&self, node_id: &str) -> Option<Arc<XcpSession>> {
        self.sessions.read().get(node_id).cloned()
    }

    pub fn list_statuses(&self) -> Vec<XcpSessionStatus> {
        self.sessions.read().values().map(|s| s.status()).collect()
    }

    /// Zero-allocation CAN RX dispatch: skips with a single atomic load when no XCP sessions exist.
    #[inline]
    pub fn on_can_frame(&self, frame: &CanFrame) {
        if self.session_count.load(Ordering::Relaxed) == 0 {
            return;
        }
        let map = self.sessions.read();
        for s in map.values() {
            s.on_can_frame(frame);
        }
    }

    pub async fn disconnect_all(&self) {
        let list: Vec<Arc<XcpSession>> = self.sessions.read().values().cloned().collect();
        for s in list {
            let _ = s.stop_recording();
            let _ = s.disconnect().await;
        }
    }

    pub async fn remove_session(&self, node_id: &str) {
        let sess_opt = self.sessions.read().get(node_id).cloned();
        if let Some(s) = sess_opt {
            let _ = s.stop_recording();
            if matches!(
                *s.state.read(),
                XcpConnectionState::Connected | XcpConnectionState::Measuring
            ) {
                if tokio::time::timeout(Duration::from_millis(400), s.disconnect())
                    .await
                    .is_err()
                {
                    s.stop_polling_only();
                    s.active_acq_sig.write().clear();
                    *s.state.write() = XcpConnectionState::Disconnected;
                }
            } else {
                s.stop_polling_only();
                s.active_acq_sig.write().clear();
                *s.state.write() = XcpConnectionState::Disconnected;
            }
            let mut map = self.sessions.write();
            if let Some(cur) = map.get(node_id) {
                if Arc::ptr_eq(cur, &s) {
                    map.remove(node_id);
                }
            }
            self.session_count.store(map.len(), Ordering::Relaxed);
        }
    }

    pub async fn clear_all(&self) {
        let list: Vec<Arc<XcpSession>> = self.sessions.read().values().cloned().collect();
        for s in &list {
            let _ = s.stop_recording();
            if matches!(
                *s.state.read(),
                XcpConnectionState::Connected | XcpConnectionState::Measuring
            ) {
                if tokio::time::timeout(Duration::from_millis(400), s.disconnect())
                    .await
                    .is_err()
                {
                    s.stop_polling_only();
                    s.active_acq_sig.write().clear();
                    *s.state.write() = XcpConnectionState::Disconnected;
                }
            } else {
                s.stop_polling_only();
                s.active_acq_sig.write().clear();
                *s.state.write() = XcpConnectionState::Disconnected;
            }
        }
        let mut map = self.sessions.write();
        map.clear();
        self.session_count.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use canx_core::{FrameDirection, XcpSubWindowConfig, XcpWindowItem};
    use std::sync::Mutex;

    /// In-memory mock XCP Slave used exclusively inside unit tests to verify the full XCP protocol state machine.
    struct MockXcpHost {
        ecu_mem: Mutex<HexImage>,
        mta: Mutex<u32>,
        daq_entries: Mutex<Vec<(u32, usize)>>,
        session_ref: RwLock<Option<Arc<XcpSession>>>,
        sysvar_updates: Mutex<Vec<(String, f64)>>,
    }

    impl MockXcpHost {
        fn new() -> Arc<Self> {
            let mut mem = HexImage::new();
            // Measurement tqEm at 0x70001000 (SWORD, factor 0.01) => 25.00 Nm (raw 2500)
            mem.write_bytes(0x7000_1000, &2500i16.to_le_bytes());
            // Calibration Gain_C at 0x80020000 (FLOAT32) => 9.5 in ECU (intentionally different from HEX 12.5!)
            mem.write_bytes(0x8002_0000, &9.5f32.to_le_bytes());
            Arc::new(Self {
                ecu_mem: Mutex::new(mem),
                mta: Mutex::new(0),
                daq_entries: Mutex::new(Vec::new()),
                session_ref: RwLock::new(None),
                sysvar_updates: Mutex::new(Vec::new()),
            })
        }
    }

    impl XcpHostBridge for MockXcpHost {
        fn send_can_frame(&self, frame: CanFrame) -> BoxFut<'_, Result<(), String>> {
            let cmd = frame.data.first().copied().unwrap_or(0);
            let resp_payload = match cmd {
                CMD_CONNECT => vec![PID_RES, RES_CAL_PAG | RES_DAQ, 0x00, 8, 8, 0, 1, 1],
                CMD_DISCONNECT => vec![PID_RES],
                CMD_GET_STATUS => vec![PID_RES, 0, 0, 0, 0, 0],
                CMD_SET_MTA => {
                    let addr = decode_u32(&frame.data[4..8], XcpByteOrder::Intel);
                    *self.mta.lock().unwrap() = addr;
                    vec![PID_RES]
                }
                CMD_SHORT_UPLOAD => {
                    let n = frame.data[1] as usize;
                    let addr = decode_u32(&frame.data[4..8], XcpByteOrder::Intel);
                    let data = self
                        .ecu_mem
                        .lock()
                        .unwrap()
                        .read_bytes(addr, n)
                        .unwrap_or_else(|| vec![0u8; n]);
                    let mut r = vec![PID_RES];
                    r.extend_from_slice(&data);
                    r
                }
                CMD_UPLOAD => {
                    let n = frame.data[1] as usize;
                    let mut mta = self.mta.lock().unwrap();
                    let data = self
                        .ecu_mem
                        .lock()
                        .unwrap()
                        .read_bytes(*mta, n)
                        .unwrap_or_else(|| vec![0u8; n]);
                    *mta = mta.wrapping_add(n as u32);
                    let mut r = vec![PID_RES];
                    r.extend_from_slice(&data);
                    r
                }
                CMD_DOWNLOAD => {
                    let n = frame.data[1] as usize;
                    let mut mta = self.mta.lock().unwrap();
                    self.ecu_mem
                        .lock()
                        .unwrap()
                        .write_bytes(*mta, &frame.data[2..2 + n]);
                    *mta = mta.wrapping_add(n as u32);
                    vec![PID_RES]
                }
                CMD_FREE_DAQ | CMD_ALLOC_DAQ | CMD_ALLOC_ODT | CMD_ALLOC_ODT_ENTRY
                | CMD_SET_DAQ_PTR | CMD_SET_DAQ_LIST_MODE => vec![PID_RES],
                CMD_WRITE_DAQ => {
                    let sz = frame.data[2] as usize;
                    let addr = decode_u32(&frame.data[4..8], XcpByteOrder::Intel);
                    self.daq_entries.lock().unwrap().push((addr, sz));
                    vec![PID_RES]
                }
                CMD_START_STOP_DAQ_LIST => vec![PID_RES, 0x00], // first_pid = 0
                CMD_START_STOP_SYNCH => vec![PID_RES],
                _ => vec![PID_ERR, 0x20],
            };

            if let Some(sess) = self.session_ref.read().clone() {
                let rx_frame = CanFrame {
                    timestamp_us: 1000,
                    hw_timestamp_ns: None,
                    bus_id: frame.bus_id.clone(),
                    channel: 1,
                    id: 0x601,
                    is_extended: false,
                    is_fd: false,
                    brs: false,
                    esi: false,
                    is_rtr: false,
                    is_error: false,
                    dlc: resp_payload.len() as u8,
                    data: resp_payload,
                    direction: FrameDirection::Rx,
                    source: "mock_ecu".to_string(),
                };
                sess.on_can_frame(&rx_frame);
            }
            Box::pin(async { Ok(()) })
        }

        fn bus_bitrate(&self, _bus_id: &str) -> (u32, u32, bool) {
            (500_000, 2_000_000, false)
        }

        fn now_us(&self) -> u64 {
            10_000
        }

        fn on_xcp_value_update(
            &self,
            _node_id: &str,
            symbol: &str,
            physical: f64,
            _text: Option<String>,
            _timestamp_us: u64,
        ) {
            self.sysvar_updates
                .lock()
                .unwrap()
                .push((symbol.to_string(), physical));
        }

        fn push_log(&self, _node_id: &str, _level: &str, _msg: String) {}
    }

    #[tokio::test]
    async fn test_xcp_protocol_consistency_lock_sync_daq_and_load() {
        let a2l_text = r#"
ASAP2_VERSION 1 71
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin COMPU_METHOD CM_Nm "" RAT_FUNC "%6.2" "Nm" COEFFS 0 100 0 0 0 1 /end COMPU_METHOD
    /begin RECORD_LAYOUT RL_F32 FNC_VALUES 1 FLOAT32_IEEE ROW_DIR DIRECT /end RECORD_LAYOUT
    /begin MEASUREMENT tqEm "" SWORD CM_Nm 0 0 -500 500 ECU_ADDRESS 0x70001000 /end MEASUREMENT
    /begin CHARACTERISTIC Gain_C "" VALUE 0x80020000 RL_F32 0 NO_COMPU_METHOD 0 100 /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#;
        let host = MockXcpHost::new();
        let (tx, _) = broadcast::channel(32);
        let sess = XcpSession::new("xcp_1".into(), host.clone(), tx);
        *host.session_ref.write() = Some(sess.clone());

        let db = A2lDatabase::parse_str(a2l_text).unwrap();
        *sess.a2l.write() = Some(Arc::new(db));
        let mut hex = HexImage::new();
        hex.write_bytes(0x8002_0000, &12.5f32.to_le_bytes()); // Mismatches ECU's 9.5!
        *sess.rp_hex.write() = Some(hex.clone());
        *sess.wp_hex.write() = Some(hex);

        let mut cfg = XcpMasterConfig::default();
        cfg.protocol.master_can_id = 0x600;
        cfg.protocol.slave_can_id = 0x601;
        cfg.panel.windows.push(XcpSubWindowConfig {
            id: "cal1".into(),
            kind: XcpSubWindowKind::Calibration,
            title: "Cal".into(),
            x: 0.0,
            y: 0.0,
            w: 300.0,
            h: 200.0,
            z_index: 1,
            minimized: false,
            items: vec![XcpWindowItem {
                symbol: "Gain_C".into(),
                acq_mode: None,
                event_channel: None,
                prescaler: None,
                polling_period_ms: None,
                color: None,
                visible: true,
                show_slider: false,
                format: None,
            }],
            scope_options: None,
        });
        sess.update_binding(Some("bus_live".into()), cfg.protocol.clone());

        // 1. Connect -> auto consistency check detects HEX (12.5) != ECU (9.5) and LOCKS calibration!
        let st = sess.connect(&cfg).await.unwrap();
        assert_eq!(st.state, XcpConnectionState::Connected);
        assert_eq!(st.consistency, XcpConsistencyState::Mismatch);
        assert!(st.calibration_locked);
        assert_eq!(st.diff_count, 1);

        // 2. Writing while locked MUST fail
        let blocked = sess
            .write_characteristic(
                "Gain_C",
                CharacteristicValue::Scalar {
                    physical: 15.0,
                    raw: 15.0,
                    text: None,
                },
            )
            .await;
        assert!(blocked.is_err());

        // 3. Sync HEX -> ECU unlocks calibration and brings ECU to 12.5
        let st2 = sess.sync_hex_to_ecu(&["Gain_C".into()]).await.unwrap();
        assert_eq!(st2.consistency, XcpConsistencyState::Consistent);
        assert!(!st2.calibration_locked);
        assert_eq!(st2.diff_count, 0);

        // 4. Online calibration write now succeeds!
        let written = sess
            .write_characteristic(
                "Gain_C",
                CharacteristicValue::Scalar {
                    physical: 20.0,
                    raw: 20.0,
                    text: None,
                },
            )
            .await
            .unwrap();
        match written {
            CharacteristicValue::Scalar { physical, .. } => assert!((physical - 20.0).abs() < 1e-4),
            _ => panic!("expected scalar"),
        }

        // 5. Start DAQ with explicit per-symbol mode/event/prescaler and feed a simulated DTO frame
        let st3 = sess
            .start_daq(vec![XcpAcqRequest {
                symbol: "tqEm".into(),
                mode: Some(XcpAcquisitionMode::Daq),
                event_channel: Some(0),
                prescaler: Some(2),
                polling_period_ms: None,
            }])
            .await
            .unwrap();
        assert_eq!(st3.state, XcpConnectionState::Measuring);
        let raw_tq = 3125i16.to_le_bytes();
        sess.on_can_frame(&CanFrame {
            timestamp_us: 20_000,
            hw_timestamp_ns: None,
            bus_id: "bus_live".into(),
            channel: 1,
            id: 0x601,
            is_extended: false,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: 3,
            data: vec![0x00, raw_tq[0], raw_tq[1]],
            direction: FrameDirection::Rx,
            source: "mock_ecu".into(),
        });
        let vals = sess.live_values_snapshot(Some(&["tqEm".into()]));
        assert_eq!(vals.len(), 1);
        assert!((vals[0].physical - 31.25).abs() < 1e-6);
        assert!(sess.status().load.total_rx_frames > 0);
        assert!(sess.status().load.bus_load_pct > 0.0);
    }

    #[test]
    fn test_load_a2l_populates_summary_cache_for_status() {
        let a2l_text = r#"
ASAP2_VERSION 1 71
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin RECORD_LAYOUT RL_F32 FNC_VALUES 1 FLOAT32_IEEE ROW_DIR DIRECT /end RECORD_LAYOUT
    /begin MEASUREMENT sigA "" FLOAT32_IEEE NO_COMPU_METHOD 0 0 0 100 ECU_ADDRESS 0x1000 /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;
        let tmp_path = std::env::temp_dir().join(format!("canx_xcp_a2l_cache_{}.a2l", std::process::id()));
        std::fs::write(&tmp_path, a2l_text).unwrap();

        let host = MockXcpHost::new();
        let (tx, _) = broadcast::channel(8);
        let sess = XcpSession::new("xcp_cache".into(), host, tx);
        assert!(sess.a2l_summary_cache.read().is_none());

        let loaded = sess.load_a2l(&tmp_path).unwrap();
        let cached = sess.a2l_summary_cache.read().clone().expect("cache populated");
        assert_eq!(cached.measurement_count, loaded.measurement_count);
        let st = sess.status();
        assert_eq!(st.a2l.unwrap().measurement_count, 1);

        let _ = std::fs::remove_file(&tmp_path);
    }

    struct CaptureXcpHost {
        tx_frames: Mutex<Vec<CanFrame>>,
        session_ref: RwLock<Option<Arc<XcpSession>>>,
        respond_to_fd: AtomicBool,
    }

    impl CaptureXcpHost {
        fn new(respond_to_fd: bool) -> Arc<Self> {
            Arc::new(Self {
                tx_frames: Mutex::new(Vec::new()),
                session_ref: RwLock::new(None),
                respond_to_fd: AtomicBool::new(respond_to_fd),
            })
        }
    }

    impl XcpHostBridge for CaptureXcpHost {
        fn send_can_frame(&self, frame: CanFrame) -> BoxFut<'_, Result<(), String>> {
            self.tx_frames.lock().unwrap().push(frame.clone());
            if self.respond_to_fd.load(Ordering::Relaxed) {
                let cmd = frame.data.first().copied().unwrap_or(0);
                let resp = match cmd {
                    CMD_CONNECT => Some(vec![PID_RES, RES_CAL_PAG | RES_DAQ, 0x00, 64, 64, 0, 1, 1]),
                    CMD_GET_STATUS => Some(vec![PID_RES, 0, 0, 0, 0, 0]),
                    CMD_DISCONNECT => Some(vec![PID_RES]),
                    _ => Some(vec![PID_RES]),
                };
                if let (Some(payload), Some(sess)) = (resp, self.session_ref.read().clone()) {
                    let rx_frame = CanFrame::new_data(
                        &frame.bus_id,
                        0x6B3,
                        payload,
                        frame.is_extended,
                        frame.is_fd,
                        "mock_ecu_fd",
                    )
                    .with_brs(frame.brs);
                    let mut rx_frame = rx_frame;
                    rx_frame.direction = FrameDirection::Rx;
                    sess.on_can_frame(&rx_frame);
                }
            }
            Box::pin(async { Ok(()) })
        }

        fn bus_bitrate(&self, _bus_id: &str) -> (u32, u32, bool) {
            (500_000, 2_000_000, true)
        }

        fn now_us(&self) -> u64 {
            1000
        }

        fn on_xcp_value_update(
            &self,
            _node_id: &str,
            _symbol: &str,
            _physical: f64,
            _text: Option<String>,
            _timestamp_us: u64,
        ) {
        }

        fn push_log(&self, _node_id: &str, _level: &str, _msg: String) {}
    }

    const TWO_VARIANT_A2L: &str = r#"
ASAP2_VERSION 1 71
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin IF_DATA XCP
      /begin PROTOCOL_LAYER 0x0100 0x07D0 0x2710 0 0 0 0 0 8 8 BYTE_ORDER_MSB_LAST ADDRESS_GRANULARITY_BYTE /end PROTOCOL_LAYER
      /begin XCP_ON_CAN
        CAN_ID_MASTER 0x6B0
        CAN_ID_SLAVE 0x6B1
        TRANSPORT_LAYER_INSTANCE "CAN1"
      /end XCP_ON_CAN
      /begin XCP_ON_CAN
        CAN_ID_MASTER 0x400006B2
        CAN_ID_SLAVE 0x400006B3
        TRANSPORT_LAYER_INSTANCE "CAN1_FD"
        /begin CAN_FD
          MAX_DLC 64
          CAN_FD_DATA_TRANSFER_BAUDRATE 2000000
          SAMPLE_POINT 75
        /end CAN_FD
      /end XCP_ON_CAN
    /end IF_DATA
    /begin MEASUREMENT sigA "" UWORD NO_COMPU_METHOD 0 0 0 100 ECU_ADDRESS 0x1000 /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

    #[test]
    fn test_validate_mixed_xcp_configs_and_explicit_ext_override() {
        let db = A2lDatabase::parse_str(TWO_VARIANT_A2L).unwrap();
        let variants = &db.can_variants;
        assert_eq!(variants.len(), 2);

        // 1. Valid Classic CAN1 (0x6B0/0x6B1, is_extended=false, is_fd=false, max_cto=8)
        let mut p_classic = XcpProtocolConfig::default();
        p_classic.master_can_id = 0x6B0;
        p_classic.slave_can_id = 0x6B1;
        p_classic.is_extended = false;
        p_classic.is_fd = false;
        p_classic.brs = false;
        p_classic.max_cto = 8;
        p_classic.max_dto = 8;
        assert!(validate_xcp_protocol_config(&p_classic, variants).is_ok());

        // 2. Valid INCA Standard CAN1_FD (0x6B2/0x6B3, is_extended=false, is_fd=true, brs=true, max_cto=64)
        let mut p_fd = XcpProtocolConfig::default();
        p_fd.master_can_id = 0x6B2;
        p_fd.slave_can_id = 0x6B3;
        p_fd.is_extended = false;
        p_fd.is_fd = true;
        p_fd.brs = true;
        p_fd.max_cto = 64;
        p_fd.max_dto = 64;
        assert!(validate_xcp_protocol_config(&p_fd, variants).is_ok());

        // 3. Explicit is_extended=true override on valid <=0x7FF CAN1_FD IDs is permitted
        let mut p_fd_ext = p_fd.clone();
        p_fd_ext.is_extended = true;
        assert!(validate_xcp_protocol_config(&p_fd_ext, variants).is_ok());

        // 4. Reject unmasked ASAM flag bits (0x400006B2)
        let mut p_raw = p_fd.clone();
        p_raw.master_can_id = 0x4000_06B2;
        assert!(validate_xcp_protocol_config(&p_raw, variants).is_err());

        // 5. Reject mixed Variant A IDs (0x6B0/0x6B1) + FD format/CTO
        let mut p_mixed_id_fd = p_fd.clone();
        p_mixed_id_fd.master_can_id = 0x6B0;
        p_mixed_id_fd.slave_can_id = 0x6B1;
        let err_mixed = validate_xcp_protocol_config(&p_mixed_id_fd, variants).unwrap_err();
        assert!(err_mixed.contains("CAN1"));
        assert!(err_mixed.contains("CAN1_FD"));

        // 6. Reject is_fd=true + max_cto=8 when FD variant expects 64
        let mut p_fd_cto8 = p_fd.clone();
        p_fd_cto8.max_cto = 8;
        p_fd_cto8.max_dto = 8;
        assert!(validate_xcp_protocol_config(&p_fd_cto8, variants).is_err());

        // 7. Reject classic CAN with BRS=true or max_cto=64
        let mut p_cc_brs = p_classic.clone();
        p_cc_brs.brs = true;
        assert!(validate_xcp_protocol_config(&p_cc_brs, variants).is_err());

        // 8. Reject standard mode with >0x7FF CAN ID
        let mut p_std_over = p_classic.clone();
        p_std_over.master_can_id = 0x18DA00F1;
        assert!(validate_xcp_protocol_config(&p_std_over, variants).is_err());
    }

    #[tokio::test]
    async fn test_inca_standard_fd_connect_variable_dlc_and_timeout_diag() {
        let db = Arc::new(A2lDatabase::parse_str(TWO_VARIANT_A2L).unwrap());

        // Part A: Successful INCA 0x6B2/0x6B3 standard 11-bit CAN FD connection with BRS & variable DLC
        let host_ok = CaptureXcpHost::new(true);
        let (tx, _) = broadcast::channel(16);
        let sess = XcpSession::new("xcp_fd".into(), host_ok.clone(), tx);
        *host_ok.session_ref.write() = Some(sess.clone());
        *sess.a2l.write() = Some(db.clone());
        *sess.a2l_summary_cache.write() = Some(db.summary());

        // Switch summary cache to Variant 1 (CAN1_FD)
        let s1 = sess.select_a2l_variant(1).unwrap();
        assert_eq!(s1.xcp_params.as_ref().unwrap().master_can_id, Some(0x6B2));
        assert!(s1.xcp_params.as_ref().unwrap().is_fd);

        let mut cfg = XcpMasterConfig::default();
        cfg.protocol.master_can_id = 0x6B2;
        cfg.protocol.slave_can_id = 0x6B3;
        cfg.protocol.is_extended = false;
        cfg.protocol.is_fd = true;
        cfg.protocol.brs = true;
        cfg.protocol.max_dlc_required = false;
        cfg.protocol.max_cto = 64;
        cfg.protocol.max_dto = 64;
        cfg.protocol.auto_check_consistency_on_connect = false;
        sess.update_binding(Some("bus_fd".into()), cfg.protocol.clone());

        let status = sess.connect(&cfg).await.unwrap();
        assert_eq!(status.state, XcpConnectionState::Connected);
        let tx_frames = host_ok.tx_frames.lock().unwrap().clone();
        assert_eq!(tx_frames.len(), 2); // CONNECT + GET_STATUS
        // CONNECT: 11-bit std, FD, BRS=true, DLC=2, [0xFF, 0x00]
        assert_eq!(tx_frames[0].id, 0x6B2);
        assert!(!tx_frames[0].is_extended);
        assert!(tx_frames[0].is_fd);
        assert!(tx_frames[0].brs);
        assert_eq!(tx_frames[0].dlc, 2);
        assert_eq!(tx_frames[0].data, vec![0xFF, 0x00]);
        // GET_STATUS: DLC=1, [0xFD]
        assert_eq!(tx_frames[1].dlc, 1);
        assert_eq!(tx_frames[1].data, vec![0xFD]);

        // Verify variable ISO FD DLC for 10-byte CTO -> DLC=9, padded to 12 bytes
        let _ = sess.raw_cto(vec![0xF0; 10]).await.unwrap();
        let last_tx = sess.status().last_tx_frame.unwrap();
        assert_eq!(last_tx.dlc, 9);
        assert_eq!(last_tx.data.len(), 12);

        // Part B: Timeout produces rich TX frame + retry + per-variant diff diagnostic
        let host_to = CaptureXcpHost::new(false);
        let (tx2, _) = broadcast::channel(16);
        let sess_to = XcpSession::new("xcp_to".into(), host_to.clone(), tx2);
        *sess_to.a2l.write() = Some(db);
        cfg.protocol.timeout_ms = 50;
        cfg.protocol.max_retries = 1;
        sess_to.update_binding(Some("bus_fd".into()), cfg.protocol.clone());

        let err = sess_to.connect(&cfg).await.unwrap_err();
        assert!(err.contains("0x6B2"));
        assert!(err.contains("is_extended=false"));
        assert!(err.contains("is_fd=true"));
        assert!(err.contains("BRS=true"));
        assert!(err.contains("DLC=2"));
        assert!(err.contains("FF 00"));
        assert!(err.contains("2/2"));
        assert!(err.contains("CAN1"));
        assert!(err.contains("CAN1_FD"));

        // Part C: Mixed configuration fails pre-connect BEFORE sending any frame
        let host_mix = CaptureXcpHost::new(false);
        let (tx3, _) = broadcast::channel(16);
        let sess_mix = XcpSession::new("xcp_mix".into(), host_mix.clone(), tx3);
        *sess_mix.a2l.write() = Some(Arc::new(A2lDatabase::parse_str(TWO_VARIANT_A2L).unwrap()));
        let mut bad_cfg = cfg.clone();
        bad_cfg.protocol.master_can_id = 0x6B0;
        bad_cfg.protocol.slave_can_id = 0x6B1;
        bad_cfg.protocol.is_fd = true;
        sess_mix.update_binding(Some("bus_fd".into()), bad_cfg.protocol.clone());
        let mix_err = sess_mix.connect(&bad_cfg).await.unwrap_err();
        assert!(mix_err.contains("MISMATCH"));
        assert!(host_mix.tx_frames.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_xcp_manager_remove_session_routes_disconnect_reply_without_timeout_stall() {
        struct ManagerRoutingHost {
            mgr: RwLock<Option<std::sync::Weak<XcpManager>>>,
            tx_cmds: Mutex<Vec<u8>>,
        }

        impl XcpHostBridge for ManagerRoutingHost {
            fn send_can_frame(&self, frame: CanFrame) -> BoxFut<'_, Result<(), String>> {
                let cmd = frame.data.first().copied().unwrap_or(0);
                self.tx_cmds.lock().unwrap().push(cmd);
                let resp = match cmd {
                    CMD_CONNECT => vec![PID_RES, RES_CAL_PAG | RES_DAQ, 0x00, 8, 8, 0, 1, 1],
                    CMD_GET_STATUS => vec![PID_RES, 0, 0, 0, 0, 0],
                    CMD_DISCONNECT => vec![PID_RES],
                    _ => vec![PID_RES],
                };
                if let Some(mgr) = self.mgr.read().as_ref().and_then(|w| w.upgrade()) {
                    let mut rx_frame = CanFrame::new_data(
                        &frame.bus_id,
                        0x601,
                        resp,
                        false,
                        false,
                        "mock_ecu_mgr",
                    );
                    rx_frame.direction = FrameDirection::Rx;
                    mgr.on_can_frame(&rx_frame);
                }
                Box::pin(async { Ok(()) })
            }

            fn bus_bitrate(&self, _bus_id: &str) -> (u32, u32, bool) {
                (500_000, 2_000_000, false)
            }

            fn now_us(&self) -> u64 {
                1000
            }

            fn on_xcp_value_update(
                &self,
                _node_id: &str,
                _symbol: &str,
                _physical: f64,
                _text: Option<String>,
                _timestamp_us: u64,
            ) {
            }

            fn push_log(&self, _node_id: &str, _level: &str, _msg: String) {}
        }

        let host = Arc::new(ManagerRoutingHost {
            mgr: RwLock::new(None),
            tx_cmds: Mutex::new(Vec::new()),
        });
        let mgr = XcpManager::new(host.clone());
        *host.mgr.write() = Some(Arc::downgrade(&mgr));

        let sess = mgr.get_or_create("xcp_node_1");
        let mut cfg = XcpMasterConfig::default();
        cfg.protocol.master_can_id = 0x600;
        cfg.protocol.slave_can_id = 0x601;
        cfg.protocol.timeout_ms = 1000;
        cfg.protocol.max_retries = 2;
        cfg.protocol.auto_check_consistency_on_connect = false;
        sess.update_binding(Some("bus_live".into()), cfg.protocol.clone());

        let st = sess.connect(&cfg).await.unwrap();
        assert_eq!(st.state, XcpConnectionState::Connected);
        host.tx_cmds.lock().unwrap().clear();

        let t0 = Instant::now();
        mgr.remove_session("xcp_node_1").await;
        let elapsed = t0.elapsed();

        assert!(
            elapsed < Duration::from_millis(500),
            "remove_session stalled for {:?} instead of routing DISCONNECT PID_RES",
            elapsed
        );
        assert!(mgr.get("xcp_node_1").is_none());
        let sent = host.tx_cmds.lock().unwrap().clone();
        assert_eq!(sent, vec![CMD_DISCONNECT]);
    }

    #[tokio::test]
    async fn test_reconfigure_panel_acquisition_daq_and_polling_live_add() {
        struct LiveAddHost {
            ecu_mem: Mutex<HexImage>,
            mta: Mutex<u32>,
            tx_cmds: Mutex<Vec<u8>>,
            daq_entries: Mutex<Vec<(u32, usize)>>,
            session_ref: RwLock<Option<Arc<XcpSession>>>,
            ignore_start_stop_synch_zero: AtomicBool,
        }

        impl XcpHostBridge for LiveAddHost {
            fn send_can_frame(&self, frame: CanFrame) -> BoxFut<'_, Result<(), String>> {
                let cmd = frame.data.first().copied().unwrap_or(0);
                self.tx_cmds.lock().unwrap().push(cmd);

                // In pure Polling mode, stop_daq_inner must NOT send START_STOP_SYNCH(0x00)
                if cmd == CMD_START_STOP_SYNCH
                    && frame.data.get(1).copied() == Some(0x00)
                    && self.ignore_start_stop_synch_zero.load(Ordering::Relaxed)
                {
                    return Box::pin(async { Ok(()) });
                }

                let resp_payload = match cmd {
                    CMD_CONNECT => vec![PID_RES, RES_CAL_PAG | RES_DAQ, 0x00, 8, 8, 0, 1, 1],
                    CMD_DISCONNECT => vec![PID_RES],
                    CMD_GET_STATUS => vec![PID_RES, 0, 0, 0, 0, 0],
                    CMD_SET_MTA => {
                        let addr = decode_u32(&frame.data[4..8], XcpByteOrder::Intel);
                        *self.mta.lock().unwrap() = addr;
                        vec![PID_RES]
                    }
                    CMD_SHORT_UPLOAD => {
                        let n = frame.data[1] as usize;
                        let addr = decode_u32(&frame.data[4..8], XcpByteOrder::Intel);
                        let data = self
                            .ecu_mem
                            .lock()
                            .unwrap()
                            .read_bytes(addr, n)
                            .unwrap_or_else(|| vec![0u8; n]);
                        let mut r = vec![PID_RES];
                        r.extend_from_slice(&data);
                        r
                    }
                    CMD_UPLOAD => {
                        let n = frame.data[1] as usize;
                        let mut mta = self.mta.lock().unwrap();
                        let data = self
                            .ecu_mem
                            .lock()
                            .unwrap()
                            .read_bytes(*mta, n)
                            .unwrap_or_else(|| vec![0u8; n]);
                        *mta = mta.wrapping_add(n as u32);
                        let mut r = vec![PID_RES];
                        r.extend_from_slice(&data);
                        r
                    }
                    CMD_FREE_DAQ => {
                        self.daq_entries.lock().unwrap().clear();
                        vec![PID_RES]
                    }
                    CMD_ALLOC_DAQ | CMD_ALLOC_ODT | CMD_ALLOC_ODT_ENTRY | CMD_SET_DAQ_PTR
                    | CMD_SET_DAQ_LIST_MODE | CMD_START_STOP_SYNCH => vec![PID_RES],
                    CMD_WRITE_DAQ => {
                        let sz = frame.data[2] as usize;
                        let addr = decode_u32(&frame.data[4..8], XcpByteOrder::Intel);
                        self.daq_entries.lock().unwrap().push((addr, sz));
                        vec![PID_RES]
                    }
                    CMD_START_STOP_DAQ_LIST => vec![PID_RES, 0x00],
                    _ => vec![PID_ERR, 0x20],
                };

                if let Some(sess) = self.session_ref.read().clone() {
                    let mut rx_frame = CanFrame::new_data(
                        &frame.bus_id,
                        0x601,
                        resp_payload,
                        false,
                        false,
                        "mock_ecu",
                    );
                    rx_frame.direction = FrameDirection::Rx;
                    sess.on_can_frame(&rx_frame);
                }
                Box::pin(async { Ok(()) })
            }

            fn bus_bitrate(&self, _bus_id: &str) -> (u32, u32, bool) {
                (500_000, 2_000_000, false)
            }

            fn now_us(&self) -> u64 {
                10_000
            }

            fn on_xcp_value_update(
                &self,
                _node_id: &str,
                _symbol: &str,
                _physical: f64,
                _text: Option<String>,
                _timestamp_us: u64,
            ) {
            }

            fn push_log(&self, _node_id: &str, _level: &str, _msg: String) {}
        }

        let a2l_text = r#"
ASAP2_VERSION 1 71
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin MEASUREMENT sigA "" UWORD NO_COMPU_METHOD 0 0 0 65535 ECU_ADDRESS 0x70001000 /end MEASUREMENT
    /begin MEASUREMENT sigB "" UWORD NO_COMPU_METHOD 0 0 0 65535 ECU_ADDRESS 0x70001002 /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;
        let mut mem = HexImage::new();
        mem.write_bytes(0x7000_1000, &111u16.to_le_bytes());
        mem.write_bytes(0x7000_1002, &222u16.to_le_bytes());

        let host = Arc::new(LiveAddHost {
            ecu_mem: Mutex::new(mem),
            mta: Mutex::new(0),
            tx_cmds: Mutex::new(Vec::new()),
            daq_entries: Mutex::new(Vec::new()),
            session_ref: RwLock::new(None),
            ignore_start_stop_synch_zero: AtomicBool::new(false),
        });
        let (tx, mut rx) = broadcast::channel(32);
        let sess = XcpSession::new("xcp_r2".into(), host.clone(), tx);
        *host.session_ref.write() = Some(sess.clone());
        *sess.a2l.write() = Some(Arc::new(A2lDatabase::parse_str(a2l_text).unwrap()));

        let mut cfg = XcpMasterConfig::default();
        cfg.protocol.master_can_id = 0x600;
        cfg.protocol.slave_can_id = 0x601;
        cfg.protocol.timeout_ms = 500;
        cfg.protocol.max_retries = 0;
        cfg.protocol.auto_check_consistency_on_connect = false;
        sess.update_binding(Some("bus_live".into()), cfg.protocol.clone());
        sess.connect(&cfg).await.unwrap();
        while rx.try_recv().is_ok() {}

        // --- Part A: DAQ mode live-add ---
        let req_a = XcpAcqRequest {
            symbol: "sigA".into(),
            mode: Some(XcpAcquisitionMode::Daq),
            event_channel: Some(0),
            prescaler: Some(1),
            polling_period_ms: None,
        };
        let req_b = XcpAcqRequest {
            symbol: "sigB".into(),
            mode: Some(XcpAcquisitionMode::Daq),
            event_channel: Some(0),
            prescaler: Some(1),
            polling_period_ms: None,
        };
        sess.start_daq(vec![req_a.clone()]).await.unwrap();
        while rx.try_recv().is_ok() {}
        // Seed live value for sigA before live-add to ensure existing live_values are preserved
        sess.on_can_frame(&CanFrame {
            timestamp_us: 1000,
            hw_timestamp_ns: None,
            bus_id: "bus_live".into(),
            channel: 1,
            id: 0x601,
            is_extended: false,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: 3,
            data: vec![0x00, 111, 0],
            direction: FrameDirection::Rx,
            source: "mock_ecu".into(),
        });

        // Calling reconfigure with identical signature must be a no-op (no FREE_DAQ)
        host.tx_cmds.lock().unwrap().clear();
        sess.reconfigure_panel_acquisition(vec![req_a.clone()])
            .await
            .unwrap();
        assert!(host.tx_cmds.lock().unwrap().is_empty());

        // Live-add sigB while Measuring -> must NOT emit Connected flicker, must keep sigA live value
        let st_daq = sess
            .reconfigure_panel_acquisition(vec![req_a.clone(), req_b.clone()])
            .await
            .unwrap();
        assert_eq!(st_daq.state, XcpConnectionState::Measuring);
        let entries = host.daq_entries.lock().unwrap().clone();
        assert!(entries.contains(&(0x7000_1000, 2)));
        assert!(entries.contains(&(0x7000_1002, 2)));
        assert!(sess.live_values_snapshot(Some(&["sigA".into()])).len() == 1);

        // Feed DTO containing both sigA and sigB
        sess.on_can_frame(&CanFrame {
            timestamp_us: 2000,
            hw_timestamp_ns: None,
            bus_id: "bus_live".into(),
            channel: 1,
            id: 0x601,
            is_extended: false,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: 5,
            data: vec![0x00, 111, 0, 222, 0],
            direction: FrameDirection::Rx,
            source: "mock_ecu".into(),
        });
        let vals_daq = sess.live_values_snapshot(Some(&["sigA".into(), "sigB".into()]));
        assert_eq!(vals_daq.len(), 2);
        assert!((vals_daq[0].physical - 111.0).abs() < 1e-6);
        assert!((vals_daq[1].physical - 222.0).abs() < 1e-6);

        sess.stop_daq().await.unwrap();

        // --- Part B: Pure Polling mode live-add (no START_STOP_SYNCH(0x00) stall, immediate tick 0, no zombie task) ---
        host.ignore_start_stop_synch_zero.store(true, Ordering::Relaxed);
        sess.live_values.write().clear();
        let poll_a = XcpAcqRequest {
            symbol: "sigA".into(),
            mode: Some(XcpAcquisitionMode::Polling),
            event_channel: None,
            prescaler: None,
            polling_period_ms: Some(200),
        };
        let poll_b = XcpAcqRequest {
            symbol: "sigB".into(),
            mode: Some(XcpAcquisitionMode::Polling),
            event_channel: None,
            prescaler: None,
            polling_period_ms: Some(200),
        };

        sess.start_daq(vec![poll_a.clone()]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(sess.live_values_snapshot(Some(&["sigA".into()])).len(), 1);

        host.tx_cmds.lock().unwrap().clear();
        let t0 = Instant::now();
        let st_poll = sess
            .reconfigure_panel_acquisition(vec![poll_a.clone(), poll_b.clone()])
            .await
            .unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(st_poll.state, XcpConnectionState::Measuring);
        assert!(
            elapsed < Duration::from_millis(250),
            "Pure polling reconfigure stalled for {:?}",
            elapsed
        );
        assert!(
            !host.tx_cmds.lock().unwrap().contains(&CMD_START_STOP_SYNCH),
            "Pure polling mode must not send START_STOP_SYNCH"
        );

        // First poll of new task executes immediately (tick 0), populating sigB well before 200ms
        tokio::time::sleep(Duration::from_millis(60)).await;
        let vals_poll = sess.live_values_snapshot(Some(&["sigA".into(), "sigB".into()]));
        assert_eq!(vals_poll.len(), 2);
        assert!((vals_poll[1].physical - 222.0).abs() < 1e-6);

        // Empty reconfigure cleanly stops acquisition
        let st_empty = sess.reconfigure_panel_acquisition(Vec::new()).await.unwrap();
        assert_eq!(st_empty.state, XcpConnectionState::Connected);
    }
}
