use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameDirection {
    Rx,
    Tx,
    Replay,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanFrame {
    /// Timestamp in microseconds since measurement start (or log start for Replay)
    pub timestamp_us: u64,
    /// Logical CAN bus node ID in topology
    pub bus_id: String,
    /// Hardware channel index (1-based, e.g., 1..=4 for VN1630, 0 for virtual/internal)
    pub channel: u8,
    /// Arbitration CAN ID (11-bit standard or 29-bit extended)
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    /// Bit Rate Switch (CAN-FD)
    pub brs: bool,
    /// Error State Indicator (CAN-FD)
    pub esi: bool,
    pub is_rtr: bool,
    pub is_error: bool,
    /// Payload length in bytes (0..=8 for CAN 2.0, 0..=64 for CAN-FD)
    pub dlc: u8,
    pub data: Vec<u8>,
    pub direction: FrameDirection,
    /// Originating node ID or name (e.g. "vn1630_1:ch1", "bms_sim", "replay_1")
    pub source: String,
}

impl CanFrame {
    pub fn new_data(
        bus_id: impl Into<String>,
        id: u32,
        data: Vec<u8>,
        is_extended: bool,
        is_fd: bool,
        source: impl Into<String>,
    ) -> Self {
        let dlc = data.len().min(64) as u8;
        Self {
            timestamp_us: 0,
            bus_id: bus_id.into(),
            channel: 1,
            id,
            is_extended,
            is_fd,
            brs: is_fd,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc,
            data,
            direction: FrameDirection::Tx,
            source: source.into(),
        }
    }

    /// Estimate bits on wire for bus-load calculation
    pub fn estimated_bits(&self) -> u32 {
        let overhead = if self.is_extended { 67 } else { 47 };
        let payload_bits = (self.data.len() as u32) * 8;
        // Include ~15% average bit-stuffing overhead
        ((overhead + payload_bits) * 115) / 100
    }
}
