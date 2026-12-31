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
    /// Raw hardware timestamp in nanoseconds (when provided by hardware/virtual driver)
    #[serde(default)]
    pub hw_timestamp_ns: Option<u64>,
    /// Logical CAN bus node ID in topology
    pub bus_id: String,
    /// Hardware channel index (1-based, e.g., 1..=4 for hardware/virtual channels, 0 for internal)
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
    /// Originating node ID or name (e.g. "CANX-VIRT-0001:ch1", "bms_sim", "replay_1")
    pub source: String,
}

/// Encode payload byte length into ISO 11898-1 CAN FD `(dlc, padded_byte_len)`.
///
/// Lengths `0..=8` keep exact byte length (`dlc = len`); `9..=64` map to
/// `dlc = 9..=15` with corresponding padded lengths `12, 16, 20, 24, 32, 48, 64`.
pub fn iso_fd_dlc_and_len(len: usize) -> (u8, usize) {
    match len {
        0..=8 => (len as u8, len),
        9..=12 => (9, 12),
        13..=16 => (10, 16),
        17..=20 => (11, 20),
        21..=24 => (12, 24),
        25..=32 => (13, 32),
        33..=48 => (14, 48),
        _ => (15, 64),
    }
}

/// Decode an ISO CAN FD DLC (`0..=15`) into its frame payload length in bytes.
pub fn iso_fd_dlc_to_len(dlc: u8) -> usize {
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

impl CanFrame {
    pub fn new_data(
        bus_id: impl Into<String>,
        id: u32,
        mut data: Vec<u8>,
        is_extended: bool,
        is_fd: bool,
        source: impl Into<String>,
    ) -> Self {
        let dlc = if is_fd {
            if data.len() > 64 {
                data.truncate(64);
            }
            let (dlc, padded_len) = iso_fd_dlc_and_len(data.len());
            if data.len() < padded_len {
                data.resize(padded_len, 0);
            }
            dlc
        } else {
            data.len().min(8) as u8
        };
        Self {
            timestamp_us: 0,
            hw_timestamp_ns: None,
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

    pub fn new_fd_data(
        bus_id: impl Into<String>,
        id: u32,
        data: Vec<u8>,
        is_extended: bool,
        brs: bool,
        source: impl Into<String>,
    ) -> Self {
        Self::new_data(bus_id, id, data, is_extended, true, source).with_brs(brs)
    }

    pub fn with_brs(mut self, brs: bool) -> Self {
        self.brs = brs;
        self
    }

    pub fn with_hw_timestamp_ns(mut self, ns: Option<u64>) -> Self {
        self.hw_timestamp_ns = ns;
        self
    }

    /// Estimate bits on wire for bus-load calculation
    pub fn estimated_bits(&self) -> u32 {
        let overhead = if self.is_extended { 67 } else { 47 };
        let payload_bits = (self.data.len() as u32) * 8;
        // Include ~15% average bit-stuffing overhead
        ((overhead + payload_bits) * 115) / 100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_iso_fd_dlc_encoding_and_padding() {
        // 0..=8 bytes preserve exact DLC & length (including 1-byte XCP GET_STATUS [0xFD])
        for n in 0..=8usize {
            let f = CanFrame::new_data("bus", 0x6B2, vec![0xFD; n], false, true, "test");
            assert_eq!(f.dlc, n as u8);
            assert_eq!(f.data.len(), n);
            assert!(f.is_fd);
            assert!(f.brs);
        }

        let cases = [
            (9usize, 9u8, 12usize),
            (12, 9, 12),
            (13, 10, 16),
            (16, 10, 16),
            (17, 11, 20),
            (20, 11, 20),
            (21, 12, 24),
            (24, 12, 24),
            (25, 13, 32),
            (32, 13, 32),
            (33, 14, 48),
            (48, 14, 48),
            (49, 15, 64),
            (64, 15, 64),
        ];

        for (raw_len, expected_dlc, expected_padded_len) in cases {
            let mut payload = vec![0xAAu8; raw_len];
            payload[0] = 0x55;
            let f = CanFrame::new_data("bus", 0x6B2, payload, false, true, "test");
            assert_eq!(f.dlc, expected_dlc, "raw_len={}", raw_len);
            assert_eq!(f.data.len(), expected_padded_len, "raw_len={}", raw_len);
            assert_eq!(f.data[0], 0x55);
            if expected_padded_len > raw_len {
                assert!(f.data[raw_len..].iter().all(|&b| b == 0));
            }
            assert_eq!(iso_fd_dlc_to_len(f.dlc), expected_padded_len);
        }

        // Over 64 bytes is clamped to 64 / DLC 15
        let f_over = CanFrame::new_data("bus", 0x6B2, vec![0x11; 80], false, true, "test");
        assert_eq!(f_over.dlc, 15);
        assert_eq!(f_over.data.len(), 64);
    }

    #[test]
    fn test_fd_brs_builder_and_classic_frame() {
        let fd_no_brs = CanFrame::new_fd_data("bus", 0x6B2, vec![0xFF, 0x00], false, false, "xcp");
        assert!(!fd_no_brs.is_extended);
        assert!(fd_no_brs.is_fd);
        assert!(!fd_no_brs.brs);
        assert_eq!(fd_no_brs.dlc, 2);

        let fd_brs = fd_no_brs.with_brs(true);
        assert!(fd_brs.brs);

        let cc = CanFrame::new_data("bus", 0x6B0, vec![0xFF, 0x00], false, false, "xcp");
        assert!(!cc.is_fd);
        assert!(!cc.brs);
        assert_eq!(cc.dlc, 2);
        assert_eq!(cc.hw_timestamp_ns, None);

        let with_ts = cc.clone().with_hw_timestamp_ns(Some(123_456_789));
        assert_eq!(with_ts.hw_timestamp_ns, Some(123_456_789));
        assert_eq!(with_ts.with_hw_timestamp_ns(None).hw_timestamp_ns, None);

        // Backward compatibility: JSON without hw_timestamp_ns deserializes with None
        let legacy_json = serde_json::json!({
            "timestamp_us": 1000,
            "bus_id": "bus",
            "channel": 1,
            "id": 0x100,
            "is_extended": false,
            "is_fd": false,
            "brs": false,
            "esi": false,
            "is_rtr": false,
            "is_error": false,
            "dlc": 1,
            "data": [1],
            "direction": "tx",
            "source": "test"
        });
        let parsed: CanFrame = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(parsed.hw_timestamp_ns, None);
    }
}
