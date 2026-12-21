use crate::driver::{
    CanDriver, ChannelBitTiming, ChannelCapability, ChannelRuntimeStats, DetectedDevice, HalError,
};
use canx_core::{CanFrame, FrameDirection, HardwareKind};
use libloading::{Library, Symbol};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::ffi::{c_char, CStr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

// ============================================================================
// Vector XL Driver Library (`vxlapi64.dll`) Exact 64-bit Windows C ABI
// Verified byte-for-byte against official Vector vxlapi.h / python-can layouts
// ============================================================================

pub type XlStatus = i16;
pub type XlPortHandle = i32; // Windows x64 C `long` is 32-bit
pub type XlAccess = u64;
pub type XlUint64 = u64;

pub const XL_SUCCESS: XlStatus = 0;
pub const XL_ERR_QUEUE_IS_EMPTY: XlStatus = 10;
pub const XL_INVALID_PORTHANDLE: XlPortHandle = -1;

pub const XL_BUS_TYPE_CAN: u32 = 0x0000_0001;
pub const XL_BUS_COMPATIBLE_CAN: u32 = 0x0000_0001;

pub const XL_INTERFACE_VERSION_V3: u32 = 3;
pub const XL_INTERFACE_VERSION_V4: u32 = 4;

pub const XL_ACTIVATE_NONE: u32 = 0;
pub const XL_ACTIVATE_RESET_CLOCK: u32 = 8;

pub const XL_OUTPUT_MODE_SILENT: c_char = 0;
pub const XL_OUTPUT_MODE_NORMAL: c_char = 1;

pub const XL_CHANNEL_FLAG_CANFD_BOSCH_SUPPORT: u32 = 0x2000_0000;
pub const XL_CHANNEL_FLAG_CANFD_ISO_SUPPORT: u32 = 0x8000_0000;

pub const XL_CAN_EXT_MSG_ID: u32 = 0x8000_0000;

// Classic CAN (V3) event tags & flags
pub const XL_RECEIVE_MSG: u8 = 1;
pub const XL_CHIP_STATE: u8 = 4;
pub const XL_TRANSMIT_MSG: u8 = 10;

pub const XL_CAN_MSG_FLAG_ERROR_FRAME: u16 = 0x0001;
pub const XL_CAN_MSG_FLAG_REMOTE_FRAME: u16 = 0x0010;
pub const XL_CAN_MSG_FLAG_TX_COMPLETED: u16 = 0x0040;

// CAN-FD (V4) event tags & flags
pub const XL_CAN_EV_TAG_RX_OK: u16 = 0x0400;
pub const XL_CAN_EV_TAG_RX_ERROR: u16 = 0x0401;
pub const XL_CAN_EV_TAG_TX_ERROR: u16 = 0x0402;
pub const XL_CAN_EV_TAG_TX_OK: u16 = 0x0404;
pub const XL_CAN_EV_TAG_CHIP_STATE: u16 = 0x0409;
pub const XL_CAN_EV_TAG_TX_MSG: u16 = 0x0440;

pub const XL_CAN_RXMSG_FLAG_EDL: u32 = 0x0001;
pub const XL_CAN_RXMSG_FLAG_BRS: u32 = 0x0002;
pub const XL_CAN_RXMSG_FLAG_ESI: u32 = 0x0004;
pub const XL_CAN_RXMSG_FLAG_RTR: u32 = 0x0010;
pub const XL_CAN_RXMSG_FLAG_EF: u32 = 0x0200;

pub const XL_CAN_TXMSG_FLAG_EDL: u32 = 0x0001;
pub const XL_CAN_TXMSG_FLAG_BRS: u32 = 0x0002;
pub const XL_CAN_TXMSG_FLAG_RTR: u32 = 0x0010;

pub const XL_CHIPSTAT_BUSOFF: u8 = 0x01;

// Vector Hardware Types
pub const XL_HWTYPE_VIRTUAL: u8 = 1;
pub const XL_HWTYPE_VN1610: u8 = 55;
pub const XL_HWTYPE_VN1630: u8 = 57;
pub const XL_HWTYPE_VN1640: u8 = 59;
pub const XL_HWTYPE_VN1611: u8 = 63;
pub const XL_HWTYPE_VN1630_LOG: u8 = 79;
pub const XL_HWTYPE_VN1670: u8 = 120;

const XL_CONFIG_MAX_CHANNELS: usize = 64;
const XL_CAN_MAX_DATA_LEN: usize = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanMsg {
    pub id: u32,
    pub flags: u16,
    pub dlc: u16,
    pub res1: XlUint64,
    pub data: [u8; 8],
    pub res2: XlUint64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlChipState {
    pub bus_status: u8,
    pub tx_error_counter: u8,
    pub rx_error_counter: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union XlTagData {
    pub msg: XlCanMsg,
    pub chip_state: XlChipState,
    pub raw: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlEvent {
    pub tag: u8,
    pub chan_index: u8,
    pub trans_id: u16,
    pub port_handle: u16,
    pub flags: u8,
    pub reserved: u8,
    pub time_stamp: XlUint64,
    pub tag_data: XlTagData,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanEvRxMsg {
    pub can_id: u32,
    pub msg_flags: u32,
    pub crc: u32,
    pub reserved1: [u8; 12],
    pub total_bit_cnt: u16,
    pub dlc: u8,
    pub reserved: [u8; 5],
    pub data: [u8; XL_CAN_MAX_DATA_LEN],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanEvError {
    pub error_code: u8,
    pub reserved: [u8; 95],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanEvChipState {
    pub bus_status: u8,
    pub tx_error_counter: u8,
    pub rx_error_counter: u8,
    pub reserved: u8,
    pub reserved0: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union XlCanRxTagData {
    pub can_rx_ok_msg: XlCanEvRxMsg,
    pub can_tx_ok_msg: XlCanEvRxMsg,
    pub can_error: XlCanEvError,
    pub can_chip_state: XlCanEvChipState,
    pub raw: [u8; 96],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanRxEvent {
    pub size: i32,
    pub tag: u16,
    pub chan_index: u8,
    pub reserved: u8,
    pub user_handle: i32,
    pub flags_chip: u16,
    pub reserved0: u16,
    pub reserved1: XlUint64,
    pub time_stamp: XlUint64,
    pub tag_data: XlCanRxTagData,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanTxMsg {
    pub can_id: u32,
    pub msg_flags: u32,
    pub dlc: u8,
    pub reserved: [u8; 7],
    pub data: [u8; XL_CAN_MAX_DATA_LEN],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union XlCanTxTagData {
    pub can_msg: XlCanTxMsg,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlCanTxEvent {
    pub tag: u16,
    pub trans_id: u16,
    pub chan_index: u8,
    pub reserved: [u8; 3],
    pub tag_data: XlCanTxTagData,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct XlCanFdConf {
    pub arbitration_bit_rate: u32,
    pub sjw_abr: u32,
    pub tseg1_abr: u32,
    pub tseg2_abr: u32,
    pub data_bit_rate: u32,
    pub sjw_dbr: u32,
    pub tseg1_dbr: u32,
    pub tseg2_dbr: u32,
    pub reserved: u8,
    pub options: u8,
    pub reserved1: [u8; 2],
    pub reserved2: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlBusParams {
    pub bus_type: u32,
    pub data: [u8; 28],
}

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct XlChannelConfig {
    pub name: [u8; 32],
    pub hw_type: u8,
    pub hw_index: u8,
    pub hw_channel: u8,
    pub transceiver_type: u16,
    pub transceiver_state: u16,
    pub config_error: u16,
    pub channel_index: u8,
    pub channel_mask: XlAccess,
    pub channel_capabilities: u32,
    pub channel_bus_capabilities: u32,
    pub is_on_bus: u8,
    pub connected_bus_type: u32,
    pub bus_params: XlBusParams,
    pub do_not_use: u32,
    pub driver_version: u32,
    pub interface_version: u32,
    pub raw_data: [u32; 10],
    pub serial_number: u32,
    pub article_number: u32,
    pub transceiver_name: [u8; 32],
    pub special_cab_flags: u32,
    pub dominant_timeout: u32,
    pub dominant_recessive_delay: u8,
    pub recessive_dominant_delay: u8,
    pub connection_info: u8,
    pub currently_available_timestamps: u8,
    pub minimal_supply_voltage: u16,
    pub maximal_supply_voltage: u16,
    pub maximal_baudrate: u32,
    pub fpga_core_capabilities: u8,
    pub special_device_status: u8,
    pub channel_bus_active_capabilities: u16,
    pub break_offset: u16,
    pub delimiter_offset: u16,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XlDriverConfig {
    pub dll_version: u32,
    pub channel_count: u32,
    pub reserved: [u32; 10],
    pub channel: [XlChannelConfig; XL_CONFIG_MAX_CHANNELS],
}

// ============================================================================
// DLL Function Prototypes (`vxlapi64.dll` uses standard C / win64 ABI)
// ============================================================================

type FnXlOpenDriver = unsafe extern "C" fn() -> XlStatus;
type FnXlCloseDriver = unsafe extern "C" fn() -> XlStatus;
type FnXlGetErrorString = unsafe extern "C" fn(XlStatus) -> *const c_char;
type FnXlGetDriverConfig = unsafe extern "C" fn(*mut XlDriverConfig) -> XlStatus;
type FnXlOpenPort = unsafe extern "C" fn(
    *mut XlPortHandle,
    *const c_char,
    XlAccess,
    *mut XlAccess,
    u32,
    u32,
    u32,
) -> XlStatus;
type FnXlClosePort = unsafe extern "C" fn(XlPortHandle) -> XlStatus;
type FnXlActivateChannel = unsafe extern "C" fn(XlPortHandle, XlAccess, u32, u32) -> XlStatus;
type FnXlDeactivateChannel = unsafe extern "C" fn(XlPortHandle, XlAccess) -> XlStatus;
type FnXlCanSetChannelBitrate = unsafe extern "C" fn(XlPortHandle, XlAccess, u32) -> XlStatus;
type FnXlCanFdSetConfiguration =
    unsafe extern "C" fn(XlPortHandle, XlAccess, *mut XlCanFdConf) -> XlStatus;
type FnXlCanSetChannelOutput = unsafe extern "C" fn(XlPortHandle, XlAccess, c_char) -> XlStatus;
type FnXlCanSetChannelMode = unsafe extern "C" fn(XlPortHandle, XlAccess, i32, i32) -> XlStatus;
type FnXlCanTransmit =
    unsafe extern "C" fn(XlPortHandle, XlAccess, *mut u32, *mut XlEvent) -> XlStatus;
type FnXlCanTransmitEx =
    unsafe extern "C" fn(XlPortHandle, XlAccess, u32, *mut u32, *mut XlCanTxEvent) -> XlStatus;
type FnXlReceive = unsafe extern "C" fn(XlPortHandle, *mut u32, *mut XlEvent) -> XlStatus;
type FnXlCanReceive = unsafe extern "C" fn(XlPortHandle, *mut XlCanRxEvent) -> XlStatus;

// ============================================================================
// Helper Conversions (DLC, Timing, Hardware Names, C Strings)
// ============================================================================

pub fn dlc_to_len(dlc: u8, is_fd: bool) -> usize {
    if !is_fd {
        return (dlc as usize).min(8);
    }
    match dlc {
        0..=8 => dlc as usize,
        9 => 12,
        10 => 16,
        11 => 20,
        12 => 24,
        13 => 32,
        14 => 48,
        _ => 64,
    }
}

pub fn len_to_dlc(len: usize, is_fd: bool) -> u8 {
    if !is_fd {
        return len.min(8) as u8;
    }
    match len {
        0..=8 => len as u8,
        9..=12 => 9,
        13..=16 => 10,
        17..=20 => 11,
        21..=24 => 12,
        25..=32 => 13,
        33..=48 => 14,
        _ => 15,
    }
}

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

fn hw_type_name(hw_type: u8) -> &'static str {
    match hw_type {
        XL_HWTYPE_VIRTUAL => "Vector Virtual CAN",
        XL_HWTYPE_VN1610 => "Vector VN1610",
        XL_HWTYPE_VN1611 => "Vector VN1611",
        XL_HWTYPE_VN1630 => "Vector VN1630 / VN1630A",
        XL_HWTYPE_VN1630_LOG => "Vector VN1630 log",
        XL_HWTYPE_VN1640 => "Vector VN1640 / VN1640A",
        XL_HWTYPE_VN1670 => "Vector VN1670",
        53 => "Vector VN2640",
        65 => "Vector VN5610",
        66 => "Vector VN5620",
        89 => "Vector VN5640",
        41 | 81 => "Vector VN7600/VN7610",
        45 | 47 | 61 | 85 => "Vector VN8900 Series",
        _ => "Vector XL Interface",
    }
}

fn format_device_serial(hw_type: u8, hw_index: u8, serial_number: u32) -> String {
    if serial_number > 0 {
        format!("SN-{}", serial_number)
    } else if hw_type == XL_HWTYPE_VIRTUAL {
        format!("VECTOR-VIRT-{}", hw_index + 1)
    } else {
        format!("XL-HW{}-{}", hw_type, hw_index + 1)
    }
}

/// Compute Vector XL CAN-FD bit timing parameters (`tseg1`, `tseg2`, `sjw`) from
/// desired bitrate + sample point percentage targeting the standard 80 MHz Vector CAN-FD clock.
pub fn compute_canfd_phase(bitrate: u32, sample_point_pct: f32, sjw_req: u8, is_data: bool) -> (u32, u32, u32) {
    let br = bitrate.max(10_000);
    let sp = (sample_point_pct as f64).clamp(50.0, 92.0) / 100.0;
    let clock_hz: u64 = 80_000_000;

    // Pick a clean total Time Quanta count (TQ = 1 + tseg1 + tseg2) that divides 80 MHz cleanly
    let (min_tq, max_tq, default_tq) = if is_data { (8, 40, 20) } else { (16, 80, 40) };
    let mut best_tq: u32 = default_tq;
    let mut best_err = f64::MAX;

    for tq in (min_tq..=max_tq).rev() {
        let denom = (br as u64) * (tq as u64);
        if denom == 0 || clock_hz % denom != 0 {
            continue;
        }
        let tseg1 = ((tq as f64 * sp).round() as i32 - 1).clamp(2, tq as i32 - 2) as u32;
        let tseg2 = tq - 1 - tseg1;
        if tseg2 < 1 {
            continue;
        }
        let actual_sp = (1.0 + tseg1 as f64) / (tq as f64);
        let err = (actual_sp - sp).abs();
        if err < best_err - 1e-6 {
            best_err = err;
            best_tq = tq;
            if err < 0.002 {
                break;
            }
        }
    }

    let tseg1 = ((best_tq as f64 * sp).round() as i32 - 1).clamp(2, best_tq as i32 - 2) as u32;
    let tseg2 = (best_tq - 1 - tseg1).max(1);
    let sjw = (sjw_req.max(1) as u32).min(tseg2);
    (tseg1, tseg2, sjw)
}

pub fn build_canfd_conf(timing: &ChannelBitTiming) -> XlCanFdConf {
    let (tseg1_abr, tseg2_abr, sjw_abr) =
        compute_canfd_phase(timing.bitrate, timing.sample_point, timing.sjw, false);
    let data_br = if timing.data_bitrate >= timing.bitrate {
        timing.data_bitrate
    } else {
        timing.bitrate
    };
    let (tseg1_dbr, tseg2_dbr, sjw_dbr) =
        compute_canfd_phase(data_br, timing.data_sample_point, timing.sjw, true);

    XlCanFdConf {
        arbitration_bit_rate: timing.bitrate,
        sjw_abr,
        tseg1_abr,
        tseg2_abr,
        data_bit_rate: data_br,
        sjw_dbr,
        tseg1_dbr,
        tseg2_dbr,
        reserved: 0,
        options: 0, // 0 = ISO CAN-FD (standard)
        reserved1: [0, 0],
        reserved2: 0,
    }
}

// ============================================================================
// Dynamically Loaded `vxlapi64.dll` API Table
// ============================================================================

struct VectorXlApi {
    _lib: Library,
    xl_open_driver: FnXlOpenDriver,
    xl_close_driver: FnXlCloseDriver,
    xl_get_error_string: Option<FnXlGetErrorString>,
    xl_get_driver_config: FnXlGetDriverConfig,
    xl_open_port: FnXlOpenPort,
    xl_close_port: FnXlClosePort,
    xl_activate_channel: FnXlActivateChannel,
    xl_deactivate_channel: FnXlDeactivateChannel,
    xl_can_set_channel_bitrate: FnXlCanSetChannelBitrate,
    xl_can_fd_set_configuration: Option<FnXlCanFdSetConfiguration>,
    xl_can_set_channel_output: Option<FnXlCanSetChannelOutput>,
    xl_can_set_channel_mode: Option<FnXlCanSetChannelMode>,
    xl_can_transmit: FnXlCanTransmit,
    xl_can_transmit_ex: Option<FnXlCanTransmitEx>,
    xl_receive: FnXlReceive,
    xl_can_receive: Option<FnXlCanReceive>,
}

unsafe impl Send for VectorXlApi {}
unsafe impl Sync for VectorXlApi {}

impl VectorXlApi {
    fn load() -> Result<Arc<Self>, HalError> {
        let dll_candidates = [
            "vxlapi64.dll",
            r"C:\Windows\System32\vxlapi64.dll",
            r"C:\Program Files\Vector XL Driver Library\bin\vxlapi64.dll",
            r"C:\Users\Public\Documents\Vector\XL Driver Library\bin\vxlapi64.dll",
        ];

        let lib = dll_candidates
            .iter()
            .find_map(|p| unsafe { Library::new(p).ok() })
            .ok_or_else(|| {
                HalError::DriverNotFound(
                    "未检测到 Vector XL 驱动 (vxlapi64.dll)。请先安装 Vector Driver Setup 或切换为内置虚拟 VN1630。"
                        .to_string(),
                )
            })?;

        unsafe {
            let get_req = |name: &[u8]| -> Result<*const (), HalError> {
                let sym: Symbol<*const ()> = lib.get(name).map_err(|e| {
                    HalError::DriverNotFound(format!(
                        "vxlapi64.dll 缺少符号 {}: {}",
                        String::from_utf8_lossy(name),
                        e
                    ))
                })?;
                Ok(*sym)
            };

            let xl_open_driver: FnXlOpenDriver = std::mem::transmute(get_req(b"xlOpenDriver\0")?);
            let xl_close_driver: FnXlCloseDriver =
                std::mem::transmute(get_req(b"xlCloseDriver\0")?);
            let xl_get_driver_config: FnXlGetDriverConfig =
                std::mem::transmute(get_req(b"xlGetDriverConfig\0")?);
            let xl_open_port: FnXlOpenPort = std::mem::transmute(get_req(b"xlOpenPort\0")?);
            let xl_close_port: FnXlClosePort = std::mem::transmute(get_req(b"xlClosePort\0")?);
            let xl_activate_channel: FnXlActivateChannel =
                std::mem::transmute(get_req(b"xlActivateChannel\0")?);
            let xl_deactivate_channel: FnXlDeactivateChannel =
                std::mem::transmute(get_req(b"xlDeactivateChannel\0")?);
            let xl_can_set_channel_bitrate: FnXlCanSetChannelBitrate =
                std::mem::transmute(get_req(b"xlCanSetChannelBitrate\0")?);
            let xl_can_transmit: FnXlCanTransmit =
                std::mem::transmute(get_req(b"xlCanTransmit\0")?);
            let xl_receive: FnXlReceive = std::mem::transmute(get_req(b"xlReceive\0")?);

            let xl_get_error_string: Option<FnXlGetErrorString> = lib
                .get::<FnXlGetErrorString>(b"xlGetErrorString\0")
                .ok()
                .map(|s| *s);
            let xl_can_fd_set_configuration: Option<FnXlCanFdSetConfiguration> = lib
                .get::<FnXlCanFdSetConfiguration>(b"xlCanFdSetConfiguration\0")
                .ok()
                .map(|s| *s);
            let xl_can_set_channel_output: Option<FnXlCanSetChannelOutput> = lib
                .get::<FnXlCanSetChannelOutput>(b"xlCanSetChannelOutput\0")
                .ok()
                .map(|s| *s);
            let xl_can_set_channel_mode: Option<FnXlCanSetChannelMode> = lib
                .get::<FnXlCanSetChannelMode>(b"xlCanSetChannelMode\0")
                .ok()
                .map(|s| *s);
            let xl_can_transmit_ex: Option<FnXlCanTransmitEx> = lib
                .get::<FnXlCanTransmitEx>(b"xlCanTransmitEx\0")
                .ok()
                .map(|s| *s);
            let xl_can_receive: Option<FnXlCanReceive> = lib
                .get::<FnXlCanReceive>(b"xlCanReceive\0")
                .ok()
                .map(|s| *s);

            Ok(Arc::new(Self {
                _lib: lib,
                xl_open_driver,
                xl_close_driver,
                xl_get_error_string,
                xl_get_driver_config,
                xl_open_port,
                xl_close_port,
                xl_activate_channel,
                xl_deactivate_channel,
                xl_can_set_channel_bitrate,
                xl_can_fd_set_configuration,
                xl_can_set_channel_output,
                xl_can_set_channel_mode,
                xl_can_transmit,
                xl_can_transmit_ex,
                xl_receive,
                xl_can_receive,
            }))
        }
    }

    fn err_text(&self, status: XlStatus) -> String {
        if let Some(f) = self.xl_get_error_string {
            let ptr = unsafe { f(status) };
            if !ptr.is_null() {
                if let Ok(s) = unsafe { CStr::from_ptr(ptr) }.to_str() {
                    return format!("{} (XL_STATUS={})", s, status);
                }
            }
        }
        format!("XL_STATUS={}", status)
    }
}

#[derive(Debug, Clone)]
pub struct EnumeratedXlChannel {
    pub hw_type: u8,
    pub hw_index: u8,
    /// 1-based channel number on the hardware box (e.g., 1..=4 for VN1630)
    pub hw_channel_1based: u8,
    pub global_channel_index: u8,
    pub channel_mask: XlAccess,
    pub serial: String,
    pub model: String,
    pub channel_name: String,
    pub transceiver_name: String,
    pub supports_can_fd: bool,
    pub is_vector_virtual: bool,
}

fn query_driver_channels(api: &VectorXlApi) -> Result<(u32, Vec<EnumeratedXlChannel>), HalError> {
    let mut cfg: XlDriverConfig = unsafe { std::mem::zeroed() };
    let st = unsafe { (api.xl_get_driver_config)(&mut cfg) };
    if st != XL_SUCCESS {
        return Err(HalError::ApiError {
            code: st as i32,
            msg: format!("xlGetDriverConfig failed: {}", api.err_text(st)),
        });
    }

    let count = (cfg.channel_count as usize).min(XL_CONFIG_MAX_CHANNELS);
    let mut out = Vec::new();

    for i in 0..count {
        // Copy packed struct by value before reading fields safely
        let ch: XlChannelConfig = cfg.channel[i];
        let bus_caps = ch.channel_bus_capabilities;
        if (bus_caps & XL_BUS_COMPATIBLE_CAN) == 0 {
            continue;
        }
        let ch_caps = ch.channel_capabilities;
        let supports_can_fd = (ch_caps
            & (XL_CHANNEL_FLAG_CANFD_ISO_SUPPORT | XL_CHANNEL_FLAG_CANFD_BOSCH_SUPPORT))
            != 0;
        let serial = format_device_serial(ch.hw_type, ch.hw_index, ch.serial_number);
        let model = hw_type_name(ch.hw_type).to_string();
        let ch_name = c_buf_to_string(&ch.name);
        let trcv = c_buf_to_string(&ch.transceiver_name);

        out.push(EnumeratedXlChannel {
            hw_type: ch.hw_type,
            hw_index: ch.hw_index,
            hw_channel_1based: ch.hw_channel.saturating_add(1),
            global_channel_index: ch.channel_index,
            channel_mask: ch.channel_mask,
            serial,
            model,
            channel_name: ch_name,
            transceiver_name: trcv,
            supports_can_fd,
            is_vector_virtual: ch.hw_type == XL_HWTYPE_VIRTUAL,
        });
    }

    Ok((cfg.dll_version, out))
}

// ============================================================================
// Dynamic Hardware Probe (Enumerates real VN1630 / Vector XL devices)
// ============================================================================

pub struct VectorXlProbe;

impl VectorXlProbe {
    pub fn detect_devices() -> Vec<DetectedDevice> {
        let api = match VectorXlApi::load() {
            Ok(a) => a,
            Err(_) => {
                tracing::info!(
                    "Vector XL driver (vxlapi64.dll) not installed; real VN1630 unavailable, Virtual VN1630 ready."
                );
                return Vec::new();
            }
        };

        let st = unsafe { (api.xl_open_driver)() };
        if st != XL_SUCCESS {
            tracing::warn!("vxlapi64.dll xlOpenDriver failed: {}", api.err_text(st));
            return Vec::new();
        }

        let res = query_driver_channels(&api);
        unsafe {
            let _ = (api.xl_close_driver)();
        }

        let (dll_ver, channels) = match res {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("Vector XL channel enumeration failed: {}", e);
                return Vec::new();
            }
        };

        let ver_str = format!(
            "vxlapi64.dll ({}.{}.{})",
            (dll_ver >> 24) & 0xFF,
            (dll_ver >> 16) & 0xFF,
            dll_ver & 0xFFFF
        );

        // Group channels by (serial, hw_type, hw_index)
        let mut grouped: BTreeMap<(String, u8, u8), Vec<EnumeratedXlChannel>> = BTreeMap::new();
        for ch in channels {
            grouped
                .entry((ch.serial.clone(), ch.hw_type, ch.hw_index))
                .or_default()
                .push(ch);
        }

        let mut devices = Vec::new();
        for ((serial, _hw_type, _hw_index), mut chs) in grouped {
            chs.sort_by_key(|c| c.hw_channel_1based);
            let first = &chs[0];
            let caps: Vec<ChannelCapability> = chs
                .iter()
                .map(|c| {
                    let fd_tag = if c.supports_can_fd { "CAN-FD" } else { "CAN 2.0" };
                    let trcv_suffix = if c.transceiver_name.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", c.transceiver_name)
                    };
                    ChannelCapability {
                        channel_index: c.hw_channel_1based,
                        label: format!("CH{} ({}{})", c.hw_channel_1based, fd_tag, trcv_suffix),
                        supports_can: true,
                        supports_can_fd: c.supports_can_fd,
                        max_bitrate: 1_000_000,
                        max_data_bitrate: if c.supports_can_fd { 8_000_000 } else { 1_000_000 },
                    }
                })
                .collect();

            devices.push(DetectedDevice {
                kind: HardwareKind::VectorVn1630,
                model: first.model.clone(),
                serial,
                is_virtual: false, // Exposed as real Vector XL driver target (even for Vector Virtual CAN)
                driver_version: ver_str.clone(),
                channels: caps,
            });
        }

        tracing::info!(
            "Vector XL enumeration found {} device(s) via {}",
            devices.len(),
            ver_str
        );
        devices
    }
}

// ============================================================================
// Active Real Vector XL Channel Session (Full CAN & CAN-FD TX/RX)
// ============================================================================

pub struct VectorXlChannelSession {
    api: Arc<VectorXlApi>,
    port_handle: Mutex<XlPortHandle>,
    access_mask: XlAccess,
    pub bus_id: String,
    pub logical_channel: u8,
    pub hw_channel: u8,
    pub device_serial: String,
    pub is_fd_mode: bool,
    pub silent: bool,
    tx_count: AtomicU64,
    rx_count: AtomicU64,
    error_count: AtomicU64,
    bus_off: AtomicBool,
    closed: AtomicBool,
}

unsafe impl Send for VectorXlChannelSession {}
unsafe impl Sync for VectorXlChannelSession {}

impl VectorXlChannelSession {
    /// Open, configure (bitrate/sample point/FD/silent), and activate a real Vector XL channel.
    pub fn open_and_start(
        bus_id: String,
        logical_channel: u8,
        device_serial: &str,
        hardware_channel: u8,
        timing: ChannelBitTiming,
        silent: bool,
    ) -> Result<Arc<Self>, HalError> {
        let api = VectorXlApi::load()?;

        let st = unsafe { (api.xl_open_driver)() };
        if st != XL_SUCCESS {
            return Err(HalError::ApiError {
                code: st as i32,
                msg: format!("xlOpenDriver failed: {}", api.err_text(st)),
            });
        }

        let (_, all_channels) = match query_driver_channels(&api) {
            Ok(v) => v,
            Err(e) => {
                unsafe {
                    let _ = (api.xl_close_driver)();
                }
                return Err(e);
            }
        };

        // Resolve target channel:
        // 1) Exact (serial + 1-based hw_channel) match
        // 2) Fallback for "XL-AUTO" or changed serial: match hardware_channel on real (non-virtual) Vector HW first, then any Vector channel
        let matched = all_channels
            .iter()
            .find(|c| c.serial == device_serial && c.hw_channel_1based == hardware_channel)
            .or_else(|| {
                all_channels
                    .iter()
                    .find(|c| !c.is_vector_virtual && c.hw_channel_1based == hardware_channel)
            })
            .or_else(|| {
                all_channels
                    .iter()
                    .find(|c| c.hw_channel_1based == hardware_channel)
            })
            .cloned();

        let target = match matched {
            Some(c) => c,
            None => {
                unsafe {
                    let _ = (api.xl_close_driver)();
                }
                return Err(HalError::InvalidChannel(hardware_channel));
            }
        };

        let use_fd = timing.is_fd
            && target.supports_can_fd
            && api.xl_can_fd_set_configuration.is_some()
            && api.xl_can_transmit_ex.is_some()
            && api.xl_can_receive.is_some();

        let iface_ver = if use_fd {
            XL_INTERFACE_VERSION_V4
        } else {
            XL_INTERFACE_VERSION_V3
        };
        // V4 FD requires rxQueueSize in bytes (power of 2, 8192..524288); V3 uses event count
        let rx_queue_size: u32 = if use_fd { 32768 } else { 4096 };

        let mut port_handle: XlPortHandle = XL_INVALID_PORTHANDLE;
        let mut perm_mask: XlAccess = target.channel_mask;
        let app_name = b"CanX\0";

        let st = unsafe {
            (api.xl_open_port)(
                &mut port_handle,
                app_name.as_ptr() as *const c_char,
                target.channel_mask,
                &mut perm_mask,
                rx_queue_size,
                iface_ver,
                XL_BUS_TYPE_CAN,
            )
        };
        if st != XL_SUCCESS || port_handle == XL_INVALID_PORTHANDLE {
            unsafe {
                let _ = (api.xl_close_driver)();
            }
            return Err(HalError::ApiError {
                code: st as i32,
                msg: format!(
                    "xlOpenPort failed for {} CH{}: {}",
                    target.serial,
                    target.hw_channel_1based,
                    api.err_text(st)
                ),
            });
        }

        let has_init_access = (perm_mask & target.channel_mask) != 0;
        if has_init_access {
            if use_fd {
                if let Some(set_fd) = api.xl_can_fd_set_configuration {
                    let mut fd_conf = build_canfd_conf(&timing);
                    let st = unsafe { set_fd(port_handle, target.channel_mask, &mut fd_conf) };
                    if st != XL_SUCCESS {
                        unsafe {
                            let _ = (api.xl_close_port)(port_handle);
                            let _ = (api.xl_close_driver)();
                        }
                        return Err(HalError::ApiError {
                            code: st as i32,
                            msg: format!(
                                "xlCanFdSetConfiguration ({}/{} bps) failed: {}",
                                timing.bitrate,
                                timing.data_bitrate,
                                api.err_text(st)
                            ),
                        });
                    }
                }
            } else {
                let st = unsafe {
                    (api.xl_can_set_channel_bitrate)(port_handle, target.channel_mask, timing.bitrate)
                };
                if st != XL_SUCCESS {
                    unsafe {
                        let _ = (api.xl_close_port)(port_handle);
                        let _ = (api.xl_close_driver)();
                    }
                    return Err(HalError::ApiError {
                        code: st as i32,
                        msg: format!(
                            "xlCanSetChannelBitrate ({} bps) failed: {}",
                            timing.bitrate,
                            api.err_text(st)
                        ),
                    });
                }
            }

            if let Some(set_out) = api.xl_can_set_channel_output {
                let mode = if silent {
                    XL_OUTPUT_MODE_SILENT
                } else {
                    XL_OUTPUT_MODE_NORMAL
                };
                let _ = unsafe { set_out(port_handle, target.channel_mask, mode) };
            }
        } else {
            tracing::warn!(
                "Vector XL channel {} CH{} opened without init access (shared with another app); keeping existing bus bitrate.",
                target.serial,
                target.hw_channel_1based
            );
        }

        if let Some(set_mode) = api.xl_can_set_channel_mode {
            // txReceipt=1, txrq=0
            let _ = unsafe { set_mode(port_handle, target.channel_mask, 1, 0) };
        }

        let st = unsafe {
            (api.xl_activate_channel)(
                port_handle,
                target.channel_mask,
                XL_BUS_TYPE_CAN,
                XL_ACTIVATE_RESET_CLOCK,
            )
        };
        if st != XL_SUCCESS {
            unsafe {
                let _ = (api.xl_close_port)(port_handle);
                let _ = (api.xl_close_driver)();
            }
            return Err(HalError::ApiError {
                code: st as i32,
                msg: format!("xlActivateChannel failed: {}", api.err_text(st)),
            });
        }

        tracing::info!(
            "Activated Vector XL {} CH{} (mask=0x{:X}, mode={}, silent={}, bus={})",
            target.serial,
            target.hw_channel_1based,
            target.channel_mask,
            if use_fd { "CAN-FD V4" } else { "CAN 2.0 V3" },
            silent,
            bus_id
        );

        Ok(Arc::new(Self {
            api,
            port_handle: Mutex::new(port_handle),
            access_mask: target.channel_mask,
            bus_id,
            logical_channel,
            hw_channel: target.hw_channel_1based,
            device_serial: target.serial,
            is_fd_mode: use_fd,
            silent,
            tx_count: AtomicU64::new(0),
            rx_count: AtomicU64::new(0),
            error_count: AtomicU64::new(0),
            bus_off: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }))
    }

    pub fn transmit(&self, frame: &CanFrame) -> Result<(), HalError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(HalError::ApiError {
                code: -1,
                msg: format!("CH{} 尚未启动或已关闭", self.hw_channel),
            });
        }
        if self.silent {
            return Err(HalError::ApiError {
                code: -2,
                msg: format!(
                    "CH{} 处于只听模式 (Silent Mode)，禁止向真实总线发送报文",
                    self.hw_channel
                ),
            });
        }
        if self.bus_off.load(Ordering::Relaxed) {
            return Err(HalError::BusOff);
        }

        let ph = *self.port_handle.lock();
        if ph == XL_INVALID_PORTHANDLE {
            return Err(HalError::ApiError {
                code: -1,
                msg: format!("CH{} 端口句柄无效", self.hw_channel),
            });
        }

        let raw_id = if frame.is_extended {
            (frame.id & 0x1FFF_FFFF) | XL_CAN_EXT_MSG_ID
        } else {
            frame.id & 0x7FF
        };

        if self.is_fd_mode {
            let tx_ex = self.api.xl_can_transmit_ex.ok_or_else(|| HalError::ApiError {
                code: -3,
                msg: "xlCanTransmitEx unavailable".to_string(),
            })?;

            let mut msg_flags = 0u32;
            if frame.is_fd || frame.data.len() > 8 {
                msg_flags |= XL_CAN_TXMSG_FLAG_EDL;
                if frame.brs {
                    msg_flags |= XL_CAN_TXMSG_FLAG_BRS;
                }
            }
            if frame.is_rtr {
                msg_flags |= XL_CAN_TXMSG_FLAG_RTR;
            }

            let dlc = len_to_dlc(frame.data.len(), (msg_flags & XL_CAN_TXMSG_FLAG_EDL) != 0);
            let mut data = [0u8; XL_CAN_MAX_DATA_LEN];
            let copy_len = frame.data.len().min(XL_CAN_MAX_DATA_LEN);
            data[..copy_len].copy_from_slice(&frame.data[..copy_len]);

            let mut tx_ev = XlCanTxEvent {
                tag: XL_CAN_EV_TAG_TX_MSG,
                trans_id: 0xFFFF,
                chan_index: 0,
                reserved: [0; 3],
                tag_data: XlCanTxTagData {
                    can_msg: XlCanTxMsg {
                        can_id: raw_id,
                        msg_flags,
                        dlc,
                        reserved: [0; 7],
                        data,
                    },
                },
            };

            let mut sent_cnt: u32 = 0;
            let st = unsafe { tx_ex(ph, self.access_mask, 1, &mut sent_cnt, &mut tx_ev) };
            if st != XL_SUCCESS {
                self.error_count.fetch_add(1, Ordering::Relaxed);
                return Err(HalError::ApiError {
                    code: st as i32,
                    msg: format!(
                        "xlCanTransmitEx failed on {} CH{}: {}",
                        self.device_serial,
                        self.hw_channel,
                        self.api.err_text(st)
                    ),
                });
            }
        } else {
            let mut flags = 0u16;
            if frame.is_rtr {
                flags |= XL_CAN_MSG_FLAG_REMOTE_FRAME;
            }
            let copy_len = frame.data.len().min(8);
            let mut data = [0u8; 8];
            data[..copy_len].copy_from_slice(&frame.data[..copy_len]);

            let mut ev = XlEvent {
                tag: XL_TRANSMIT_MSG,
                chan_index: 0,
                trans_id: 0,
                port_handle: 0,
                flags: 0,
                reserved: 0,
                time_stamp: 0,
                tag_data: XlTagData {
                    msg: XlCanMsg {
                        id: raw_id,
                        flags,
                        dlc: copy_len as u16,
                        res1: 0,
                        data,
                        res2: 0,
                    },
                },
            };

            let mut msg_cnt: u32 = 1;
            let st = unsafe { (self.api.xl_can_transmit)(ph, self.access_mask, &mut msg_cnt, &mut ev) };
            if st != XL_SUCCESS {
                self.error_count.fetch_add(1, Ordering::Relaxed);
                return Err(HalError::ApiError {
                    code: st as i32,
                    msg: format!(
                        "xlCanTransmit failed on {} CH{}: {}",
                        self.device_serial,
                        self.hw_channel,
                        self.api.err_text(st)
                    ),
                });
            }
        }

        self.tx_count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Drain all pending RX frames/errors from the Vector XL hardware queue (non-blocking).
    pub fn poll_rx(&self, fallback_ts_us: u64) -> Vec<CanFrame> {
        if self.closed.load(Ordering::Acquire) {
            return Vec::new();
        }
        let ph = *self.port_handle.lock();
        if ph == XL_INVALID_PORTHANDLE {
            return Vec::new();
        }

        let mut frames = Vec::new();
        const MAX_BATCH: usize = 256;

        if self.is_fd_mode {
            let Some(rx_fn) = self.api.xl_can_receive else {
                return frames;
            };
            for _ in 0..MAX_BATCH {
                let mut rx_ev: XlCanRxEvent = unsafe { std::mem::zeroed() };
                let st = unsafe { rx_fn(ph, &mut rx_ev) };
                if st == XL_ERR_QUEUE_IS_EMPTY {
                    break;
                }
                if st != XL_SUCCESS {
                    break;
                }

                let ts_us = if rx_ev.time_stamp > 0 {
                    rx_ev.time_stamp / 1000
                } else {
                    fallback_ts_us
                };

                match rx_ev.tag {
                    XL_CAN_EV_TAG_RX_OK => {
                        let msg = unsafe { rx_ev.tag_data.can_rx_ok_msg };
                        let is_extended = (msg.can_id & XL_CAN_EXT_MSG_ID) != 0;
                        let id = if is_extended {
                            msg.can_id & 0x1FFF_FFFF
                        } else {
                            msg.can_id & 0x7FF
                        };
                        let is_fd = (msg.msg_flags & XL_CAN_RXMSG_FLAG_EDL) != 0;
                        let brs = (msg.msg_flags & XL_CAN_RXMSG_FLAG_BRS) != 0;
                        let esi = (msg.msg_flags & XL_CAN_RXMSG_FLAG_ESI) != 0;
                        let is_rtr = (msg.msg_flags & XL_CAN_RXMSG_FLAG_RTR) != 0;
                        let is_error = (msg.msg_flags & XL_CAN_RXMSG_FLAG_EF) != 0;
                        let len = dlc_to_len(msg.dlc, is_fd);

                        self.rx_count.fetch_add(1, Ordering::Relaxed);
                        frames.push(CanFrame {
                            timestamp_us: ts_us,
                            bus_id: self.bus_id.clone(),
                            channel: self.logical_channel,
                            id,
                            is_extended,
                            is_fd,
                            brs,
                            esi,
                            is_rtr,
                            is_error,
                            dlc: msg.dlc,
                            data: msg.data[..len].to_vec(),
                            direction: FrameDirection::Rx,
                            source: format!("hw:{}:ch{}", self.device_serial, self.hw_channel),
                        });
                    }
                    XL_CAN_EV_TAG_RX_ERROR | XL_CAN_EV_TAG_TX_ERROR => {
                        let err = unsafe { rx_ev.tag_data.can_error };
                        self.error_count.fetch_add(1, Ordering::Relaxed);
                        frames.push(CanFrame {
                            timestamp_us: ts_us,
                            bus_id: self.bus_id.clone(),
                            channel: self.logical_channel,
                            id: 0,
                            is_extended: false,
                            is_fd: false,
                            brs: false,
                            esi: false,
                            is_rtr: false,
                            is_error: true,
                            dlc: 1,
                            data: vec![err.error_code],
                            direction: FrameDirection::Rx,
                            source: format!("hw_err:{}:ch{}", self.device_serial, self.hw_channel),
                        });
                    }
                    XL_CAN_EV_TAG_CHIP_STATE => {
                        let cs = unsafe { rx_ev.tag_data.can_chip_state };
                        self.bus_off
                            .store((cs.bus_status & XL_CHIPSTAT_BUSOFF) != 0, Ordering::Relaxed);
                    }
                    XL_CAN_EV_TAG_TX_OK => {
                        // Local TX confirmation; already recorded by CanxEngine upon transmit
                    }
                    _ => {}
                }
            }
        } else {
            for _ in 0..MAX_BATCH {
                let mut count: u32 = 1;
                let mut ev: XlEvent = unsafe { std::mem::zeroed() };
                let st = unsafe { (self.api.xl_receive)(ph, &mut count, &mut ev) };
                if st == XL_ERR_QUEUE_IS_EMPTY || count == 0 {
                    break;
                }
                if st != XL_SUCCESS {
                    break;
                }

                let ts_us = if ev.time_stamp > 0 {
                    ev.time_stamp / 1000
                } else {
                    fallback_ts_us
                };

                match ev.tag {
                    XL_RECEIVE_MSG => {
                        let msg = unsafe { ev.tag_data.msg };
                        if (msg.flags & XL_CAN_MSG_FLAG_TX_COMPLETED) != 0 {
                            continue;
                        }
                        let is_extended = (msg.id & XL_CAN_EXT_MSG_ID) != 0;
                        let id = if is_extended {
                            msg.id & 0x1FFF_FFFF
                        } else {
                            msg.id & 0x7FF
                        };
                        let is_rtr = (msg.flags & XL_CAN_MSG_FLAG_REMOTE_FRAME) != 0;
                        let is_error = (msg.flags & XL_CAN_MSG_FLAG_ERROR_FRAME) != 0;
                        let len = (msg.dlc as usize).min(8);

                        if is_error {
                            self.error_count.fetch_add(1, Ordering::Relaxed);
                        } else {
                            self.rx_count.fetch_add(1, Ordering::Relaxed);
                        }

                        frames.push(CanFrame {
                            timestamp_us: ts_us,
                            bus_id: self.bus_id.clone(),
                            channel: self.logical_channel,
                            id,
                            is_extended,
                            is_fd: false,
                            brs: false,
                            esi: false,
                            is_rtr,
                            is_error,
                            dlc: len as u8,
                            data: msg.data[..len].to_vec(),
                            direction: FrameDirection::Rx,
                            source: format!("hw:{}:ch{}", self.device_serial, self.hw_channel),
                        });
                    }
                    XL_CHIP_STATE => {
                        let cs = unsafe { ev.tag_data.chip_state };
                        self.bus_off
                            .store((cs.bus_status & XL_CHIPSTAT_BUSOFF) != 0, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
        }

        frames
    }

    pub fn stats(&self) -> ChannelRuntimeStats {
        ChannelRuntimeStats {
            channel_index: self.hw_channel,
            active: !self.closed.load(Ordering::Relaxed),
            bus_off: self.bus_off.load(Ordering::Relaxed),
            tx_count: self.tx_count.load(Ordering::Relaxed),
            rx_count: self.rx_count.load(Ordering::Relaxed),
            error_count: self.error_count.load(Ordering::Relaxed),
            bus_load_pct: 0.0,
        }
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut ph_guard = self.port_handle.lock();
        let ph = *ph_guard;
        if ph != XL_INVALID_PORTHANDLE {
            unsafe {
                let _ = (self.api.xl_deactivate_channel)(ph, self.access_mask);
                let _ = (self.api.xl_close_port)(ph);
                let _ = (self.api.xl_close_driver)();
            }
            *ph_guard = XL_INVALID_PORTHANDLE;
        }
    }
}

impl Drop for VectorXlChannelSession {
    fn drop(&mut self) {
        self.close();
    }
}

// ============================================================================
// CanDriver Trait Adapter (for generic HAL consumers)
// ============================================================================

pub struct VectorVn1630Driver {
    serial: String,
    timings: Mutex<BTreeMap<u8, ChannelBitTiming>>,
    sessions: Mutex<BTreeMap<u8, Arc<VectorXlChannelSession>>>,
}

impl VectorVn1630Driver {
    pub fn open(serial: impl Into<String>) -> Result<Self, HalError> {
        let _ = VectorXlApi::load()?;
        Ok(Self {
            serial: serial.into(),
            timings: Mutex::new(BTreeMap::new()),
            sessions: Mutex::new(BTreeMap::new()),
        })
    }
}

impl CanDriver for VectorVn1630Driver {
    fn info(&self) -> DetectedDevice {
        VectorXlProbe::detect_devices()
            .into_iter()
            .find(|d| d.serial == self.serial)
            .unwrap_or_else(|| DetectedDevice {
                kind: HardwareKind::VectorVn1630,
                model: "Vector VN1630".to_string(),
                serial: self.serial.clone(),
                is_virtual: false,
                driver_version: "vxlapi64.dll".to_string(),
                channels: (1..=4)
                    .map(|ch| ChannelCapability {
                        channel_index: ch,
                        label: format!("VN1630 CH{}", ch),
                        supports_can: true,
                        supports_can_fd: true,
                        max_bitrate: 1_000_000,
                        max_data_bitrate: 8_000_000,
                    })
                    .collect(),
            })
    }

    fn configure_channel(&self, channel: u8, timing: ChannelBitTiming) -> Result<(), HalError> {
        self.timings.lock().insert(channel, timing);
        Ok(())
    }

    fn start_channel(&self, channel: u8) -> Result<(), HalError> {
        let timing = self
            .timings
            .lock()
            .get(&channel)
            .cloned()
            .unwrap_or(ChannelBitTiming {
                is_fd: true,
                bitrate: 500_000,
                data_bitrate: 2_000_000,
                sample_point: 80.0,
                data_sample_point: 75.0,
                sjw: 1,
            });
        let sess = VectorXlChannelSession::open_and_start(
            format!("xl_ch{}", channel),
            channel,
            &self.serial,
            channel,
            timing,
            false,
        )?;
        self.sessions.lock().insert(channel, sess);
        Ok(())
    }

    fn stop_channel(&self, channel: u8) -> Result<(), HalError> {
        if let Some(sess) = self.sessions.lock().remove(&channel) {
            sess.close();
        }
        Ok(())
    }

    fn transmit(&self, channel: u8, frame: CanFrame) -> Result<Vec<CanFrame>, HalError> {
        let sess = self
            .sessions
            .lock()
            .get(&channel)
            .cloned()
            .ok_or_else(|| HalError::ApiError {
                code: -1,
                msg: format!("CH{} not started", channel),
            })?;
        sess.transmit(&frame)?;
        Ok(Vec::new())
    }

    fn poll_rx(&self, channel: u8) -> Result<Vec<CanFrame>, HalError> {
        let sess = self
            .sessions
            .lock()
            .get(&channel)
            .cloned()
            .ok_or_else(|| HalError::ApiError {
                code: -1,
                msg: format!("CH{} not started", channel),
            })?;
        Ok(sess.poll_rx(0))
    }

    fn channel_stats(&self, channel: u8) -> Option<ChannelRuntimeStats> {
        self.sessions.lock().get(&channel).map(|s| s.stats())
    }
}

/// Enumerate all available devices: always includes built-in Virtual VN1630 plus any detected real hardware.
pub fn enumerate_all_devices() -> Vec<DetectedDevice> {
    let mut list = vec![crate::VirtualVn1630Driver::new("VN1630-VIRT-0001").info()];
    list.extend(VectorXlProbe::detect_devices());
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn test_vector_xl_64bit_abi_exact_sizes_and_offsets() {
        assert_eq!(size_of::<XlEvent>(), 48);
        assert_eq!(size_of::<XlCanRxEvent>(), 128);
        assert_eq!(offset_of!(XlCanRxEvent, time_stamp), 24);
        assert_eq!(offset_of!(XlCanRxEvent, tag_data), 32);
        assert_eq!(size_of::<XlCanTxEvent>(), 88);
        assert_eq!(offset_of!(XlCanTxEvent, tag_data), 8);
        assert_eq!(size_of::<XlCanFdConf>(), 40);
        assert_eq!(size_of::<XlBusParams>(), 32);
        assert_eq!(size_of::<XlChannelConfig>(), 227);
        assert_eq!(offset_of!(XlChannelConfig, channel_mask), 42);
        assert_eq!(offset_of!(XlChannelConfig, serial_number), 147);
        assert_eq!(offset_of!(XlChannelConfig, transceiver_name), 155);
        assert_eq!(size_of::<XlDriverConfig>(), 14576);
        assert_eq!(offset_of!(XlDriverConfig, channel), 48);
    }

    #[test]
    fn test_canfd_timing_and_dlc_math() {
        let timing = ChannelBitTiming {
            is_fd: true,
            bitrate: 500_000,
            data_bitrate: 2_000_000,
            sample_point: 80.0,
            data_sample_point: 75.0,
            sjw: 4,
        };
        let conf = build_canfd_conf(&timing);
        assert_eq!(conf.arbitration_bit_rate, 500_000);
        assert_eq!(conf.data_bit_rate, 2_000_000);
        let abr_sp = (1 + conf.tseg1_abr) as f64 / (1 + conf.tseg1_abr + conf.tseg2_abr) as f64;
        let dbr_sp = (1 + conf.tseg1_dbr) as f64 / (1 + conf.tseg1_dbr + conf.tseg2_dbr) as f64;
        assert!((abr_sp - 0.80).abs() < 0.01, "ABR sample point={}", abr_sp);
        assert!((dbr_sp - 0.75).abs() < 0.01, "DBR sample point={}", dbr_sp);
        assert!(conf.sjw_abr >= 1 && conf.sjw_abr <= conf.tseg2_abr);
        assert!(conf.sjw_dbr >= 1 && conf.sjw_dbr <= conf.tseg2_dbr);

        assert_eq!(dlc_to_len(len_to_dlc(12, true), true), 12);
        assert_eq!(dlc_to_len(len_to_dlc(64, true), true), 64);
        assert_eq!(dlc_to_len(len_to_dlc(8, false), false), 8);
    }
}
