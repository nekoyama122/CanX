use canx_core::{CanFrame, HardwareKind};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HalError {
    #[error("Driver library not found: {0}")]
    DriverNotFound(String),
    #[error("Hardware device not found: {0}")]
    DeviceNotFound(String),
    #[error("Invalid channel index: {0}")]
    InvalidChannel(u8),
    #[error("Hardware channel is Bus-Off")]
    BusOff,
    #[error("Hardware API error (code {code}): {msg}")]
    ApiError { code: i32, msg: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelCapability {
    pub channel_index: u8,
    pub label: String,
    pub supports_can: bool,
    pub supports_can_fd: bool,
    pub max_bitrate: u32,
    pub max_data_bitrate: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedDevice {
    pub kind: HardwareKind,
    pub model: String,
    pub serial: String,
    pub is_virtual: bool,
    pub driver_version: String,
    pub channels: Vec<ChannelCapability>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VectorXlDiagnostics {
    pub driver_loaded: bool,
    pub dll_path: Option<String>,
    pub dll_version: Option<String>,
    pub real_device_count: usize,
    pub total_xl_channels: usize,
    pub custom_dll_path: Option<String>,
    pub error: Option<String>,
    pub tried_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareScanResult {
    pub devices: Vec<DetectedDevice>,
    pub vector_xl: VectorXlDiagnostics,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelRuntimeStats {
    pub channel_index: u8,
    pub active: bool,
    pub bus_off: bool,
    #[serde(default)]
    pub silent: bool,
    #[serde(default)]
    pub self_ack: bool,
    pub tx_count: u64,
    pub rx_count: u64,
    pub error_count: u64,
    pub bus_load_pct: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelBitTiming {
    pub is_fd: bool,
    pub bitrate: u32,
    pub data_bitrate: u32,
    pub sample_point: f32,
    pub data_sample_point: f32,
    pub sjw: u8,
}

/// Unified hardware driver interface for CanX Virtual CAN, Vector XL, and future adapters (PCAN, Kvaser, ZLG, etc.)
pub trait CanDriver: Send + Sync {
    fn info(&self) -> DetectedDevice;
    fn configure_channel(&self, channel: u8, timing: ChannelBitTiming) -> Result<(), HalError>;
    fn start_channel(&self, channel: u8) -> Result<(), HalError>;
    fn stop_channel(&self, channel: u8) -> Result<(), HalError>;
    fn transmit(&self, channel: u8, frame: CanFrame) -> Result<Vec<CanFrame>, HalError>;
    fn poll_rx(&self, channel: u8) -> Result<Vec<CanFrame>, HalError>;
    fn channel_stats(&self, channel: u8) -> Option<ChannelRuntimeStats>;
}
