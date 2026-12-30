use crate::driver::{
    CanDriver, ChannelBitTiming, ChannelCapability, ChannelRuntimeStats, DetectedDevice, HalError,
};
use canx_core::{CanFrame, FrameDirection, HardwareKind};
use parking_lot::RwLock;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_VIRTUAL_RX_QUEUE: usize = 4096;

struct VirtualChannelState {
    active: bool,
    bus_off: bool,
    silent: bool,
    self_ack: bool,
    timing: ChannelBitTiming,
    loopback_partner: Option<u8>,
    rx_queue: VecDeque<CanFrame>,
    tx_count: u64,
    rx_count: u64,
    error_count: u64,
    bits_accum: u64,
    bus_load_pct: f32,
}

impl Default for VirtualChannelState {
    fn default() -> Self {
        Self {
            active: false,
            bus_off: false,
            silent: false,
            self_ack: false,
            timing: ChannelBitTiming {
                is_fd: true,
                bitrate: 500_000,
                data_bitrate: 2_000_000,
                sample_point: 80.0,
                data_sample_point: 75.0,
                sjw: 1,
            },
            loopback_partner: None,
            rx_queue: VecDeque::new(),
            tx_count: 0,
            rx_count: 0,
            error_count: 0,
            bits_accum: 0,
            bus_load_pct: 0.0,
        }
    }
}

/// High-fidelity 4-channel software twin of Vector VN1630A for hardware-less testing.
pub struct VirtualVn1630Driver {
    serial: String,
    channels: RwLock<[VirtualChannelState; 4]>,
    fault_drop_rate_pct: RwLock<f32>,
    fault_latency_us: AtomicU64,
    rng_state: AtomicU64,
}

impl VirtualVn1630Driver {
    pub fn new(serial: impl Into<String>) -> Self {
        Self {
            serial: serial.into(),
            channels: RwLock::new([
                VirtualChannelState::default(),
                VirtualChannelState::default(),
                VirtualChannelState::default(),
                VirtualChannelState::default(),
            ]),
            fault_drop_rate_pct: RwLock::new(0.0),
            fault_latency_us: AtomicU64::new(0),
            rng_state: AtomicU64::new(0x9E37_79B9_7F4A_7C15),
        }
    }

    pub fn set_fault_params(&self, drop_rate_pct: f32, latency_us: u32, bus_off: bool) {
        *self.fault_drop_rate_pct.write() = drop_rate_pct.clamp(0.0, 100.0);
        self.fault_latency_us.store(latency_us as u64, Ordering::Relaxed);
        let mut chs = self.channels.write();
        for ch in chs.iter_mut() {
            ch.bus_off = bus_off;
        }
    }

    pub fn set_loopback_partner(&self, channel: u8, partner: Option<u8>) -> Result<(), HalError> {
        let idx = channel_to_idx(channel)?;
        if let Some(p) = partner {
            let _ = channel_to_idx(p)?;
        }
        self.channels.write()[idx].loopback_partner = partner;
        Ok(())
    }

    pub fn set_channel_mode(&self, channel: u8, silent: bool, self_ack: bool) -> Result<(), HalError> {
        let idx = channel_to_idx(channel)?;
        let mut chs = self.channels.write();
        chs[idx].silent = silent;
        chs[idx].self_ack = self_ack;
        Ok(())
    }

    /// Inject a simulated CAN Error Frame onto a specific channel.
    pub fn inject_error_frame(&self, channel: u8, bus_id: &str, timestamp_us: u64) -> Result<CanFrame, HalError> {
        let idx = channel_to_idx(channel)?;
        let mut chs = self.channels.write();
        chs[idx].error_count += 1;
        let err = CanFrame {
            timestamp_us,
            hw_timestamp_ns: Some(timestamp_us.saturating_mul(1000)),
            bus_id: bus_id.to_string(),
            channel,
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
            source: format!("{}:ch{}", self.serial, channel),
        };
        if chs[idx].rx_queue.len() >= MAX_VIRTUAL_RX_QUEUE {
            chs[idx].rx_queue.pop_front();
        }
        chs[idx].rx_queue.push_back(err.clone());
        Ok(err)
    }

    /// Periodically called (e.g. every 1s) to recompute virtual bus load percentages.
    pub fn tick_bus_load(&self) {
        let mut chs = self.channels.write();
        for ch in chs.iter_mut() {
            let cap = ch.timing.bitrate.max(1) as f64;
            let load = ((ch.bits_accum as f64) / cap) * 100.0;
            ch.bus_load_pct = (load as f32).clamp(0.0, 100.0);
            ch.bits_accum = 0;
        }
    }

    fn should_drop(&self) -> bool {
        let pct = *self.fault_drop_rate_pct.read();
        if pct <= 0.0 {
            return false;
        }
        let prev = self.rng_state.fetch_add(0x517C_C1B7_2722_0A95, Ordering::Relaxed);
        let sample = ((prev ^ (prev >> 17)) % 10000) as f32 / 100.0;
        sample < pct
    }
}

fn channel_to_idx(channel: u8) -> Result<usize, HalError> {
    if (1..=4).contains(&channel) {
        Ok((channel - 1) as usize)
    } else {
        Err(HalError::InvalidChannel(channel))
    }
}

impl CanDriver for VirtualVn1630Driver {
    fn info(&self) -> DetectedDevice {
        DetectedDevice {
            kind: HardwareKind::VirtualVn1630,
            model: "Virtual VN1630 (Software Twin)".to_string(),
            serial: self.serial.clone(),
            is_virtual: true,
            driver_version: "CanX Virtual XL v1.0".to_string(),
            channels: (1..=4)
                .map(|ch| ChannelCapability {
                    channel_index: ch,
                    label: format!("CH{} (CAN/FD)", ch),
                    supports_can: true,
                    supports_can_fd: true,
                    max_bitrate: 1_000_000,
                    max_data_bitrate: 8_000_000,
                })
                .collect(),
        }
    }

    fn configure_channel(&self, channel: u8, timing: ChannelBitTiming) -> Result<(), HalError> {
        let idx = channel_to_idx(channel)?;
        self.channels.write()[idx].timing = timing;
        Ok(())
    }

    fn start_channel(&self, channel: u8) -> Result<(), HalError> {
        let idx = channel_to_idx(channel)?;
        let mut chs = self.channels.write();
        chs[idx].active = true;
        chs[idx].bus_off = false;
        Ok(())
    }

    fn stop_channel(&self, channel: u8) -> Result<(), HalError> {
        let idx = channel_to_idx(channel)?;
        self.channels.write()[idx].active = false;
        Ok(())
    }

    fn transmit(&self, channel: u8, mut frame: CanFrame) -> Result<Vec<CanFrame>, HalError> {
        let idx = channel_to_idx(channel)?;
        {
            let chs = self.channels.read();
            if !chs[idx].timing.is_fd && crate::vector_xl::frame_requires_can_fd(&frame) {
                return Err(HalError::ApiError {
                    code: -3,
                    msg: format!(
                        "Virtual CH{} 当前配置为 CAN 2.0，拒绝发送 CAN-FD 帧 0x{:X} (is_fd={}, brs={}, esi={}, len={})",
                        channel,
                        frame.id,
                        frame.is_fd,
                        frame.brs,
                        frame.esi,
                        frame.data.len()
                    ),
                });
            }
            if chs[idx].silent {
                return Err(HalError::ApiError {
                    code: -2,
                    msg: format!("Virtual CH{} is in Silent Mode (TX disabled)", channel),
                });
            }
        }
        if self.should_drop() {
            return Ok(Vec::new());
        }

        let latency = self.fault_latency_us.load(Ordering::Relaxed);
        frame.timestamp_us = frame.timestamp_us.saturating_add(latency);
        frame.channel = channel;

        let mut chs = self.channels.write();
        if !chs[idx].timing.is_fd && crate::vector_xl::frame_requires_can_fd(&frame) {
            return Err(HalError::ApiError {
                code: -3,
                msg: format!(
                    "Virtual CH{} 当前配置为 CAN 2.0，拒绝发送 CAN-FD 帧 0x{:X} (is_fd={}, brs={}, esi={}, len={})",
                    channel,
                    frame.id,
                    frame.is_fd,
                    frame.brs,
                    frame.esi,
                    frame.data.len()
                ),
            });
        }
        if chs[idx].silent {
            return Err(HalError::ApiError {
                code: -2,
                msg: format!("Virtual CH{} is in Silent Mode (TX disabled)", channel),
            });
        }
        if chs[idx].bus_off {
            chs[idx].error_count += 1;
            return Err(HalError::BusOff);
        }

        let bits = frame.estimated_bits() as u64;
        chs[idx].tx_count += 1;
        chs[idx].bits_accum += bits;

        let mut emitted = Vec::new();
        // Single-node Self-ACK: echo TX frame onto own RX queue when enabled and not silent
        if !chs[idx].silent && chs[idx].self_ack {
            let mut self_rx = frame.clone();
            self_rx.channel = channel;
            self_rx.direction = FrameDirection::Rx;
            self_rx.source = format!("{}:ch{}->self_ack", self.serial, channel);
            if self_rx.hw_timestamp_ns.is_none() {
                self_rx.hw_timestamp_ns = Some(self_rx.timestamp_us.saturating_mul(1000));
            }
            chs[idx].rx_count += 1;
            chs[idx].bits_accum += bits;
            if chs[idx].rx_queue.len() >= MAX_VIRTUAL_RX_QUEUE {
                chs[idx].rx_queue.pop_front();
            }
            chs[idx].rx_queue.push_back(self_rx.clone());
            emitted.push(self_rx);
        }

        // Optional virtual harness cross-channel loopback (e.g., CH1 wired to CH2)
        if let Some(partner) = chs[idx].loopback_partner {
            if let Ok(p_idx) = channel_to_idx(partner) {
                let mut rx_frame = frame.clone();
                rx_frame.channel = partner;
                rx_frame.direction = FrameDirection::Rx;
                rx_frame.source = format!("{}:ch{}->ch{}", self.serial, channel, partner);
                if rx_frame.hw_timestamp_ns.is_none() {
                    rx_frame.hw_timestamp_ns = Some(rx_frame.timestamp_us.saturating_mul(1000));
                }
                chs[p_idx].rx_count += 1;
                chs[p_idx].bits_accum += bits;
                if chs[p_idx].rx_queue.len() >= MAX_VIRTUAL_RX_QUEUE {
                    chs[p_idx].rx_queue.pop_front();
                }
                chs[p_idx].rx_queue.push_back(rx_frame.clone());
                emitted.push(rx_frame);
            }
        }
        Ok(emitted)
    }

    fn poll_rx(&self, channel: u8) -> Result<Vec<CanFrame>, HalError> {
        let idx = channel_to_idx(channel)?;
        let mut chs = self.channels.write();
        let drained: Vec<CanFrame> = chs[idx].rx_queue.drain(..).collect();
        Ok(drained)
    }

    fn channel_stats(&self, channel: u8) -> Option<ChannelRuntimeStats> {
        let idx = channel_to_idx(channel).ok()?;
        let chs = self.channels.read();
        let st = &chs[idx];
        Some(ChannelRuntimeStats {
            channel_index: channel,
            active: st.active,
            bus_off: st.bus_off,
            silent: st.silent,
            self_ack: st.self_ack,
            tx_count: st.tx_count,
            rx_count: st.rx_count,
            error_count: st.error_count,
            bus_load_pct: st.bus_load_pct,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_virtual_vn1630_loopback_and_bus_off() {
        let drv = VirtualVn1630Driver::new("VN1630-VIRT-TEST");
        drv.start_channel(1).unwrap();
        drv.start_channel(2).unwrap();
        drv.set_loopback_partner(1, Some(2)).unwrap();

        let frame = CanFrame::new_data("bus_pt", 0x100, vec![1, 2, 3, 4], false, false, "test");
        let emitted = drv.transmit(1, frame.clone()).unwrap();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].channel, 2);

        let rx = drv.poll_rx(2).unwrap();
        assert_eq!(rx.len(), 1);
        assert_eq!(rx[0].id, 0x100);

        drv.set_fault_params(0.0, 0, true);
        assert!(matches!(drv.transmit(1, frame), Err(HalError::BusOff)));
    }

    #[test]
    fn test_virtual_rx_queue_bounded_no_leak() {
        let drv = VirtualVn1630Driver::new("VN1630-VIRT-BOUND");
        drv.start_channel(1).unwrap();
        drv.start_channel(2).unwrap();
        drv.set_loopback_partner(1, Some(2)).unwrap();

        let frame = CanFrame::new_data("bus_pt", 0x200, vec![0xAA; 8], false, false, "test");
        for _ in 0..5000 {
            let _ = drv.transmit(1, frame.clone()).unwrap();
        }
        let drained = drv.poll_rx(2).unwrap();
        assert_eq!(drained.len(), MAX_VIRTUAL_RX_QUEUE);
    }

    #[test]
    fn test_virtual_vn1630_self_ack_and_silent_mode() {
        let drv = VirtualVn1630Driver::new("VN1630-VIRT-MODE");
        drv.start_channel(1).unwrap();

        let frame = CanFrame::new_data("bus_pt", 0x123, vec![0x11, 0x22], false, false, "ecu");

        // 1. Default self_ack == false: TX succeeds without loopback partner and produces no self-echo
        let emitted = drv.transmit(1, frame.clone()).unwrap();
        assert!(emitted.is_empty());
        assert!(drv.poll_rx(1).unwrap().is_empty());
        let st0 = drv.channel_stats(1).unwrap();
        assert!(!st0.silent);
        assert!(!st0.self_ack);
        assert_eq!(st0.tx_count, 1);
        assert_eq!(st0.rx_count, 0);

        // 2. self_ack == true, silent == false: echoes onto own rx_queue + emitted, increments rx_count
        drv.set_channel_mode(1, false, true).unwrap();
        let emitted = drv.transmit(1, frame.clone()).unwrap();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].direction, FrameDirection::Rx);
        assert_eq!(emitted[0].channel, 1);
        assert_eq!(emitted[0].source, "VN1630-VIRT-MODE:ch1->self_ack");

        let rx = drv.poll_rx(1).unwrap();
        assert_eq!(rx.len(), 1);
        assert_eq!(rx[0].id, 0x123);
        assert_eq!(rx[0].direction, FrameDirection::Rx);
        assert_eq!(rx[0].source, "VN1630-VIRT-MODE:ch1->self_ack");

        let st1 = drv.channel_stats(1).unwrap();
        assert!(!st1.silent);
        assert!(st1.self_ack);
        assert_eq!(st1.tx_count, 2);
        assert_eq!(st1.rx_count, 1);

        // 3. silent == true (even with self_ack == true): rejects TX and suppresses self_ack
        drv.set_channel_mode(1, true, true).unwrap();
        let err = drv.transmit(1, frame).unwrap_err();
        assert!(matches!(err, HalError::ApiError { code: -2, .. }));
        assert!(drv.poll_rx(1).unwrap().is_empty());
        let st2 = drv.channel_stats(1).unwrap();
        assert!(st2.silent);
        assert!(st2.self_ack);
        assert_eq!(st2.tx_count, 2);
        assert_eq!(st2.rx_count, 1);
    }

    #[test]
    fn test_virtual_vn1630_can20_blocks_fd_frames() {
        let drv = VirtualVn1630Driver::new("VN1630-VIRT-CAN20");
        drv.configure_channel(
            1,
            ChannelBitTiming {
                is_fd: false,
                bitrate: 500_000,
                data_bitrate: 500_000,
                sample_point: 80.0,
                data_sample_point: 80.0,
                sjw: 1,
            },
        )
        .unwrap();
        drv.start_channel(1).unwrap();

        let cc_frame = CanFrame::new_data("bus_cc", 0x100, vec![1, 2, 3, 4], false, false, "test");
        assert!(drv.transmit(1, cc_frame).is_ok());

        let fd_frame = CanFrame::new_fd_data("bus_cc", 0x6B2, vec![0xFD], false, true, "xcp");
        let err = drv.transmit(1, fd_frame).unwrap_err();
        assert!(matches!(err, HalError::ApiError { code: -3, .. }));

        let mut long_frame = CanFrame::new_data("bus_cc", 0x200, vec![0x55; 8], false, false, "test");
        long_frame.data = vec![0x55; 12];
        let err2 = drv.transmit(1, long_frame).unwrap_err();
        assert!(matches!(err2, HalError::ApiError { code: -3, .. }));

        let st = drv.channel_stats(1).unwrap();
        assert_eq!(st.tx_count, 1);
    }

    #[test]
    fn test_virtual_vn1630_hw_timestamp_ns_preserve_and_populate() {
        let drv = VirtualVn1630Driver::new("VN1630-VIRT-TS");
        drv.start_channel(1).unwrap();
        drv.start_channel(2).unwrap();
        drv.set_channel_mode(1, false, true).unwrap();
        drv.set_loopback_partner(1, Some(2)).unwrap();

        // 1. Frame without hw_timestamp_ns populates timestamp_us * 1000 on self-ack & loopback
        let mut f_no_hw = CanFrame::new_data("bus_ts", 0x300, vec![1, 2], false, false, "test");
        f_no_hw.timestamp_us = 42_000;
        let emitted = drv.transmit(1, f_no_hw).unwrap();
        assert_eq!(emitted.len(), 2);
        for f in &emitted {
            assert_eq!(f.hw_timestamp_ns, Some(42_000_000));
        }

        // 2. Frame with explicit hw_timestamp_ns preserves exact ns
        let mut f_with_hw = CanFrame::new_data("bus_ts", 0x301, vec![3, 4], false, false, "test")
            .with_hw_timestamp_ns(Some(98_765_432));
        f_with_hw.timestamp_us = 42_000;
        let emitted2 = drv.transmit(1, f_with_hw).unwrap();
        assert_eq!(emitted2.len(), 2);
        for f in &emitted2 {
            assert_eq!(f.hw_timestamp_ns, Some(98_765_432));
        }

        // 3. inject_error_frame populates hw_timestamp_ns
        let err = drv.inject_error_frame(1, "bus_ts", 55_500).unwrap();
        assert_eq!(err.hw_timestamp_ns, Some(55_500_000));
    }
}
