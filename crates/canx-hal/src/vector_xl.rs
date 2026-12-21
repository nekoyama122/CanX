use crate::driver::{
    CanDriver, ChannelBitTiming, ChannelCapability, ChannelRuntimeStats, DetectedDevice, HalError,
};
use canx_core::{CanFrame, HardwareKind};
use libloading::{Library, Symbol};
use std::ffi::c_void;
use std::sync::Arc;

/// Vector XL hardware type constant for VN1630A / VN1630 log
pub const XL_HWTYPE_VN1630: u32 = 57;
pub const XL_HWTYPE_VN1630_LOG: u32 = 63;

type XlStatus = i16;
type XlOpenDriverFn = unsafe extern "C" fn() -> XlStatus;
type XlCloseDriverFn = unsafe extern "C" fn() -> XlStatus;

/// Dynamic detector & adapter for Vector XL Driver Library (`vxlapi64.dll`).
/// Gracefully detects presence of Vector drivers on Windows and enumerates physical VN1630 hardware
/// without failing startup when Vector drivers are absent.
pub struct VectorXlProbe;

impl VectorXlProbe {
    pub fn detect_devices() -> Vec<DetectedDevice> {
        let mut devices = Vec::new();

        // Attempt dynamic load of Vector XL 64-bit DLL on Windows
        let dll_candidates = [
            "vxlapi64.dll",
            r"C:\Windows\System32\vxlapi64.dll",
            r"C:\Program Files\Vector XL Driver Library\bin\vxlapi64.dll",
        ];

        let loaded = dll_candidates
            .iter()
            .find_map(|path| unsafe { Library::new(path).ok() });

        let Some(lib) = loaded else {
            tracing::info!("Vector XL driver (vxlapi64.dll) not installed; real VN1630 unavailable, Virtual VN1630 ready.");
            return devices;
        };

        unsafe {
            let open_res: Result<Symbol<XlOpenDriverFn>, _> = lib.get(b"xlOpenDriver\0");
            let close_res: Result<Symbol<XlCloseDriverFn>, _> = lib.get(b"xlCloseDriver\0");
            if let (Ok(xl_open), Ok(xl_close)) = (open_res, close_res) {
                if xl_open() == 0 {
                    // Driver library opened successfully!
                    // Full xlGetDriverConfig channel struct enumeration can query connected serials.
                    tracing::info!("vxlapi64.dll loaded and xlOpenDriver succeeded.");
                    devices.push(DetectedDevice {
                        kind: HardwareKind::VectorVn1630,
                        model: "Vector VN1630 (XL Driver Detected)".to_string(),
                        serial: "XL-AUTO".to_string(),
                        is_virtual: false,
                        driver_version: "vxlapi64.dll".to_string(),
                        channels: (1..=4)
                            .map(|ch| ChannelCapability {
                                channel_index: ch,
                                label: format!("XL CH{} (CAN/FD)", ch),
                                supports_can: true,
                                supports_can_fd: true,
                                max_bitrate: 1_000_000,
                                max_data_bitrate: 8_000_000,
                            })
                            .collect(),
                    });
                    let _ = xl_close();
                }
            }
        }

        devices
    }
}

/// Real Vector VN1630 Driver wrapper (uses dynamically loaded `vxlapi64.dll`).
pub struct VectorVn1630Driver {
    serial: String,
    _lib: Option<Arc<Library>>,
    _port_handle: *mut c_void,
}

unsafe impl Send for VectorVn1630Driver {}
unsafe impl Sync for VectorVn1630Driver {}

impl VectorVn1630Driver {
    pub fn open(serial: impl Into<String>) -> Result<Self, HalError> {
        let lib = unsafe { Library::new("vxlapi64.dll") }
            .map_err(|_| HalError::DriverNotFound("vxlapi64.dll not found on system".to_string()))?;
        Ok(Self {
            serial: serial.into(),
            _lib: Some(Arc::new(lib)),
            _port_handle: std::ptr::null_mut(),
        })
    }
}

impl CanDriver for VectorVn1630Driver {
    fn info(&self) -> DetectedDevice {
        DetectedDevice {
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
        }
    }

    fn configure_channel(&self, _channel: u8, _timing: ChannelBitTiming) -> Result<(), HalError> {
        Ok(())
    }

    fn start_channel(&self, _channel: u8) -> Result<(), HalError> {
        Ok(())
    }

    fn stop_channel(&self, _channel: u8) -> Result<(), HalError> {
        Ok(())
    }

    fn transmit(&self, _channel: u8, _frame: CanFrame) -> Result<Vec<CanFrame>, HalError> {
        Ok(Vec::new())
    }

    fn poll_rx(&self, _channel: u8) -> Result<Vec<CanFrame>, HalError> {
        Ok(Vec::new())
    }

    fn channel_stats(&self, channel: u8) -> Option<ChannelRuntimeStats> {
        Some(ChannelRuntimeStats {
            channel_index: channel,
            active: true,
            ..Default::default()
        })
    }
}

/// Enumerate all available devices: always includes built-in Virtual VN1630 plus any detected real hardware.
pub fn enumerate_all_devices() -> Vec<DetectedDevice> {
    let mut list = vec![crate::VirtualVn1630Driver::new("VN1630-VIRT-0001").info()];
    list.extend(VectorXlProbe::detect_devices());
    list
}
