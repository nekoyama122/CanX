//! XCP 1.x on CAN / CAN-FD Protocol Constants, Packet Builders & Response Decoders.

use canx_core::XcpByteOrder;

// Standard Commands
pub const CMD_CONNECT: u8 = 0xFF;
pub const CMD_DISCONNECT: u8 = 0xFE;
pub const CMD_GET_STATUS: u8 = 0xFD;
pub const CMD_SYNCH: u8 = 0xFC;
pub const CMD_GET_COMM_MODE_INFO: u8 = 0xFB;
pub const CMD_GET_ID: u8 = 0xFA;
pub const CMD_GET_SEED: u8 = 0xF8;
pub const CMD_UNLOCK: u8 = 0xF7;
pub const CMD_SET_MTA: u8 = 0xF6;
pub const CMD_UPLOAD: u8 = 0xF5;
pub const CMD_SHORT_UPLOAD: u8 = 0xF4;
pub const CMD_BUILD_CHECKSUM: u8 = 0xF3;

// Calibration Commands
pub const CMD_DOWNLOAD: u8 = 0xF0;
pub const CMD_DOWNLOAD_NEXT: u8 = 0xEF;
pub const CMD_DOWNLOAD_MAX: u8 = 0xEE;
pub const CMD_SHORT_DOWNLOAD: u8 = 0xED;
pub const CMD_MODIFY_BITS: u8 = 0xEC;

// Page Switching Commands
pub const CMD_SET_CAL_PAGE: u8 = 0xEB;
pub const CMD_GET_CAL_PAGE: u8 = 0xEA;
pub const CMD_GET_PAG_PROCESSOR_INFO: u8 = 0xE9;
pub const CMD_COPY_CAL_PAGE: u8 = 0xE4;

// DAQ Commands
pub const CMD_CLEAR_DAQ_LIST: u8 = 0xE3;
pub const CMD_SET_DAQ_PTR: u8 = 0xE2;
pub const CMD_WRITE_DAQ: u8 = 0xE1;
pub const CMD_SET_DAQ_LIST_MODE: u8 = 0xE0;
pub const CMD_START_STOP_DAQ_LIST: u8 = 0xDE;
pub const CMD_START_STOP_SYNCH: u8 = 0xDD;
pub const CMD_GET_DAQ_PROCESSOR_INFO: u8 = 0xDA;
pub const CMD_GET_DAQ_RESOLUTION_INFO: u8 = 0xD9;
pub const CMD_GET_DAQ_EVENT_INFO: u8 = 0xD7;
pub const CMD_FREE_DAQ: u8 = 0xD6;
pub const CMD_ALLOC_DAQ: u8 = 0xD5;
pub const CMD_ALLOC_ODT: u8 = 0xD4;
pub const CMD_ALLOC_ODT_ENTRY: u8 = 0xD3;

// Slave Response PIDs
pub const PID_RES: u8 = 0xFF;
pub const PID_ERR: u8 = 0xFE;
pub const PID_EV: u8 = 0xFD;
pub const PID_SERV: u8 = 0xFC;

// Resource Bits (CONNECT / GET_STATUS / GET_SEED)
pub const RES_CAL_PAG: u8 = 0x01;
pub const RES_DAQ: u8 = 0x04;
pub const RES_STIM: u8 = 0x08;
pub const RES_PGM: u8 = 0x10;

pub fn xcp_error_name(code: u8) -> &'static str {
    match code {
        0x00 => "ERR_CMD_SYNCH",
        0x10 => "ERR_CMD_BUSY",
        0x11 => "ERR_DAQ_ACTIVE",
        0x12 => "ERR_PGM_ACTIVE",
        0x20 => "ERR_CMD_UNKNOWN",
        0x21 => "ERR_CMD_SYNTAX",
        0x22 => "ERR_OUT_OF_RANGE",
        0x23 => "ERR_WRITE_PROTECTED",
        0x24 => "ERR_ACCESS_DENIED",
        0x25 => "ERR_ACCESS_LOCKED",
        0x26 => "ERR_PAGE_NOT_VALID",
        0x27 => "ERR_MODE_NOT_VALID",
        0x28 => "ERR_SEGMENT_NOT_VALID",
        0x29 => "ERR_SEQUENCE",
        0x2A => "ERR_DAQ_CONFIG",
        0x30 => "ERR_MEMORY_OVERFLOW",
        0x31 => "ERR_GENERIC",
        0x32 => "ERR_VERIFY",
        0x33 => "ERR_RESOURCE_TEMPORARY_NOT_ACCESSIBLE",
        _ => "ERR_UNKNOWN",
    }
}

pub fn encode_u16(v: u16, bo: XcpByteOrder) -> [u8; 2] {
    match bo {
        XcpByteOrder::Intel => v.to_le_bytes(),
        XcpByteOrder::Motorola => v.to_be_bytes(),
    }
}

pub fn encode_u32(v: u32, bo: XcpByteOrder) -> [u8; 4] {
    match bo {
        XcpByteOrder::Intel => v.to_le_bytes(),
        XcpByteOrder::Motorola => v.to_be_bytes(),
    }
}

pub fn decode_u16(bytes: &[u8], bo: XcpByteOrder) -> u16 {
    let arr = [bytes.first().copied().unwrap_or(0), bytes.get(1).copied().unwrap_or(0)];
    match bo {
        XcpByteOrder::Intel => u16::from_le_bytes(arr),
        XcpByteOrder::Motorola => u16::from_be_bytes(arr),
    }
}

pub fn decode_u32(bytes: &[u8], bo: XcpByteOrder) -> u32 {
    let arr = [
        bytes.first().copied().unwrap_or(0),
        bytes.get(1).copied().unwrap_or(0),
        bytes.get(2).copied().unwrap_or(0),
        bytes.get(3).copied().unwrap_or(0),
    ];
    match bo {
        XcpByteOrder::Intel => u32::from_le_bytes(arr),
        XcpByteOrder::Motorola => u32::from_be_bytes(arr),
    }
}

pub fn pad_cto(mut payload: Vec<u8>, max_cto: u8, max_dlc_required: bool) -> Vec<u8> {
    if max_dlc_required {
        let target = (max_cto as usize).max(8);
        if payload.len() < target {
            payload.resize(target, 0);
        }
    }
    payload
}

pub fn build_connect(mode: u8) -> Vec<u8> {
    vec![CMD_CONNECT, mode]
}

pub fn build_disconnect() -> Vec<u8> {
    vec![CMD_DISCONNECT]
}

pub fn build_get_status() -> Vec<u8> {
    vec![CMD_GET_STATUS]
}

pub fn build_synch() -> Vec<u8> {
    vec![CMD_SYNCH]
}

pub fn build_get_seed(mode: u8, resource: u8) -> Vec<u8> {
    vec![CMD_GET_SEED, mode, resource]
}

pub fn build_unlock(remaining_len: u8, key_chunk: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + key_chunk.len());
    v.push(CMD_UNLOCK);
    v.push(remaining_len);
    v.extend_from_slice(key_chunk);
    v
}

pub fn build_set_mta(addr: u32, ext: u8, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_SET_MTA, 0, 0, ext];
    v.extend_from_slice(&encode_u32(addr, bo));
    v
}

pub fn build_upload(num_elements: u8) -> Vec<u8> {
    vec![CMD_UPLOAD, num_elements]
}

pub fn build_short_upload(num_elements: u8, addr: u32, ext: u8, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_SHORT_UPLOAD, num_elements, 0, ext];
    v.extend_from_slice(&encode_u32(addr, bo));
    v
}

pub fn build_download(num_elements: u8, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + data.len());
    v.push(CMD_DOWNLOAD);
    v.push(num_elements);
    v.extend_from_slice(data);
    v
}

pub fn build_download_next(remaining_elements: u8, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + data.len());
    v.push(CMD_DOWNLOAD_NEXT);
    v.push(remaining_elements);
    v.extend_from_slice(data);
    v
}

pub fn build_short_download(addr: u32, ext: u8, data: &[u8], bo: XcpByteOrder) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + data.len());
    v.push(CMD_SHORT_DOWNLOAD);
    v.push(data.len() as u8);
    v.push(0);
    v.push(ext);
    v.extend_from_slice(&encode_u32(addr, bo));
    v.extend_from_slice(data);
    v
}

pub fn build_checksum(block_size: u32, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_BUILD_CHECKSUM, 0, 0, 0];
    v.extend_from_slice(&encode_u32(block_size, bo));
    v
}

pub fn build_set_cal_page(mode: u8, segment: u8, page: u8) -> Vec<u8> {
    vec![CMD_SET_CAL_PAGE, mode, segment, page]
}

pub fn build_get_cal_page(mode: u8, segment: u8) -> Vec<u8> {
    vec![CMD_GET_CAL_PAGE, mode, segment]
}

pub fn build_free_daq() -> Vec<u8> {
    vec![CMD_FREE_DAQ]
}

pub fn build_alloc_daq(daq_count: u16, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_ALLOC_DAQ, 0];
    v.extend_from_slice(&encode_u16(daq_count, bo));
    v
}

pub fn build_alloc_odt(daq_list: u16, odt_count: u8, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_ALLOC_ODT, 0];
    v.extend_from_slice(&encode_u16(daq_list, bo));
    v.push(odt_count);
    v
}

pub fn build_alloc_odt_entry(
    daq_list: u16,
    odt: u8,
    entry_count: u8,
    bo: XcpByteOrder,
) -> Vec<u8> {
    let mut v = vec![CMD_ALLOC_ODT_ENTRY, 0];
    v.extend_from_slice(&encode_u16(daq_list, bo));
    v.push(odt);
    v.push(entry_count);
    v
}

pub fn build_set_daq_ptr(daq_list: u16, odt: u8, entry: u8, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_SET_DAQ_PTR, 0];
    v.extend_from_slice(&encode_u16(daq_list, bo));
    v.push(odt);
    v.push(entry);
    v
}

pub fn build_write_daq(bit_offset: u8, size: u8, ext: u8, addr: u32, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_WRITE_DAQ, bit_offset, size, ext];
    v.extend_from_slice(&encode_u32(addr, bo));
    v
}

pub fn build_set_daq_list_mode(
    mode: u8,
    daq_list: u16,
    event_channel: u16,
    prescaler: u8,
    priority: u8,
    bo: XcpByteOrder,
) -> Vec<u8> {
    let mut v = vec![CMD_SET_DAQ_LIST_MODE, mode];
    v.extend_from_slice(&encode_u16(daq_list, bo));
    v.extend_from_slice(&encode_u16(event_channel, bo));
    v.push(prescaler);
    v.push(priority);
    v
}

pub fn build_start_stop_daq_list(mode: u8, daq_list: u16, bo: XcpByteOrder) -> Vec<u8> {
    let mut v = vec![CMD_START_STOP_DAQ_LIST, mode];
    v.extend_from_slice(&encode_u16(daq_list, bo));
    v
}

pub fn build_start_stop_synch(mode: u8) -> Vec<u8> {
    vec![CMD_START_STOP_SYNCH, mode]
}
