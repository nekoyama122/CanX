use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TopologyError {
    #[error("Node not found: {0}")]
    NodeNotFound(String),
    #[error("Invalid connection between {from_kind:?} and {to_kind:?}: {reason}")]
    InvalidConnection {
        from_kind: NodeTypeTag,
        to_kind: NodeTypeTag,
        reason: String,
    },
    #[error("Conflict prevented on Replay Bus '{bus_name}': {reason}")]
    ReplayBusConflict { bus_name: String, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeTypeTag {
    /// Hardware-agnostic logical CAN Channel module that maps to any physical or virtual hardware channel
    CanChannel,
    CanBus,
    EcuNode,
    AutomationScript,
    Trace,
    Oscilloscope,
    LogReplay,
    CustomModule,
    XcpMaster,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BusMode {
    /// Live bus: connects CAN Channel (mapped to Virtual or Real HW), ECU nodes, Automation scripts, Trace, Oscilloscope
    Live,
    /// Isolated Replay bus: connects LogReplay, Trace, Oscilloscope (blocks CAN Channel / ECU / Automation to prevent ID conflict)
    Replay,
}

pub const CANX_VIRTUAL_SERIAL: &str = "CANX-VIRT-0001";
pub const LEGACY_VIRTUAL_SERIAL: &str = "VN1630-VIRT-0001";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareKind {
    #[serde(rename = "canx_virtual", alias = "virtual_vn1630")]
    CanxVirtual,
    VectorVn1630,
    Pcan,
    ZlgCan,
    Kvaser,
    GenericCan,
}

/// Hardware-agnostic mapping target for a logical CAN Channel module.
/// Switching between CanX Virtual CAN, Vector XL, PCAN, ZLG, etc. only changes this mapping—no canvas rewiring!
#[derive(Debug, Clone, Serialize)]
pub struct ChannelMappingTarget {
    pub driver_kind: HardwareKind,
    pub device_serial: String,
    /// 1-based hardware or virtual channel index (e.g., 1..=4)
    pub hardware_channel: u8,
    pub is_virtual: bool,
}

impl<'de> Deserialize<'de> for ChannelMappingTarget {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawChannelMappingTarget {
            driver_kind: HardwareKind,
            device_serial: String,
            hardware_channel: u8,
            is_virtual: bool,
        }

        let mut raw = RawChannelMappingTarget::deserialize(deserializer)?;
        if raw.device_serial == LEGACY_VIRTUAL_SERIAL
            && (raw.is_virtual || raw.driver_kind == HardwareKind::CanxVirtual)
        {
            raw.device_serial = CANX_VIRTUAL_SERIAL.to_string();
        }

        Ok(Self {
            driver_kind: raw.driver_kind,
            device_serial: raw.device_serial,
            hardware_channel: raw.hardware_channel,
            is_virtual: raw.is_virtual,
        })
    }
}

impl Default for ChannelMappingTarget {
    fn default() -> Self {
        Self {
            driver_kind: HardwareKind::CanxVirtual,
            device_serial: CANX_VIRTUAL_SERIAL.to_string(),
            hardware_channel: 1,
            is_virtual: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanChannelNodeConfig {
    /// Logical channel number shown in Trace / Scripts (e.g. 1, 2, 3...)
    pub logical_channel: u8,
    pub enabled: bool,
    pub silent: bool,
    /// Enable single-node Self-ACK (virtual self-echo / XL TX-ACK receipt) when not in silent mode
    #[serde(default)]
    pub self_ack: bool,
    /// Bound physical or virtual transceiver channel (editable via Channel Mapping panel)
    pub mapping: ChannelMappingTarget,
    /// Optional virtual harness loopback partner hardware channel (active when mapped to virtual)
    #[serde(default)]
    pub virtual_loopback_to: Option<u8>,
    /// Virtual fault injection settings (active when mapped to virtual)
    #[serde(default)]
    pub fault_drop_rate_pct: f32,
    #[serde(default)]
    pub fault_latency_us: u32,
    #[serde(default)]
    pub fault_bus_off: bool,
}

impl Default for CanChannelNodeConfig {
    fn default() -> Self {
        Self {
            logical_channel: 1,
            enabled: true,
            silent: false,
            self_ack: false,
            mapping: ChannelMappingTarget::default(),
            virtual_loopback_to: None,
            fault_drop_rate_pct: 0.0,
            fault_latency_us: 0,
            fault_bus_off: false,
        }
    }
}

fn default_bus_length() -> f64 {
    680.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanBusConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub mode: BusMode,
    pub is_fd: bool,
    /// Arbitration phase bitrate in bps (e.g. 500_000)
    pub bitrate: u32,
    /// Data phase bitrate in bps for CAN-FD (e.g. 2_000_000)
    pub data_bitrate: u32,
    /// Arbitration sample point percentage (e.g. 80.0)
    pub sample_point: f32,
    /// Data phase sample point percentage (e.g. 75.0)
    pub data_sample_point: f32,
    /// Synchronization Jump Width
    pub sjw: u8,
    pub termination_resistor: bool,
    /// Visual horizontal bus bar length in canvas pixels (adjustable by dragging bus ends)
    #[serde(default = "default_bus_length")]
    pub length: f64,
    /// Attached DBC file paths (relative to project root or absolute)
    #[serde(default)]
    pub dbc_files: Vec<String>,
    /// Reserved for future CDD/UDS diagnostic description files
    #[serde(default)]
    pub cdd_files: Vec<String>,
}

impl Default for CanBusConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: BusMode::Live,
            is_fd: true,
            bitrate: 500_000,
            data_bitrate: 2_000_000,
            sample_point: 80.0,
            data_sample_point: 75.0,
            sjw: 1,
            termination_resistor: true,
            length: default_bus_length(),
            dbc_files: Vec::new(),
            cdd_files: Vec::new(),
        }
    }
}

fn default_report_theme() -> String {
    "industrial_classic".to_string()
}

pub fn normalize_report_theme(theme: &str) -> String {
    match theme.trim() {
        "" | "canoe_classic" => "industrial_classic".to_string(),
        "canoe_compact" => "industrial_compact".to_string(),
        other => other.to_string(),
    }
}

fn deserialize_report_theme<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    Ok(normalize_report_theme(&raw))
}

fn default_report_language() -> String {
    "en".to_string()
}

fn default_auto_capture_trace_count() -> usize {
    20
}

fn default_auto_save_formats() -> Vec<String> {
    vec!["html".to_string()]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestReportConfig {
    #[serde(
        default = "default_report_theme",
        deserialize_with = "deserialize_report_theme"
    )]
    pub theme: String,
    #[serde(default = "default_report_language")]
    pub language: String,
    #[serde(default)]
    pub report_title: Option<String>,
    #[serde(default)]
    pub logo_path: Option<String>,
    #[serde(default)]
    pub header_text: Option<String>,
    #[serde(default)]
    pub footer_text: Option<String>,
    #[serde(default)]
    pub custom_css_path: Option<String>,
    #[serde(default)]
    pub custom_template_path: Option<String>,
    #[serde(default = "default_true")]
    pub include_environment_info: bool,
    #[serde(default = "default_true")]
    pub embed_images: bool,
    #[serde(default = "default_true")]
    pub auto_capture_trace_on_fail: bool,
    #[serde(default = "default_auto_capture_trace_count")]
    pub auto_capture_trace_count: usize,
    #[serde(default)]
    pub auto_save_enabled: bool,
    #[serde(default)]
    pub auto_save_dir: Option<String>,
    #[serde(default = "default_auto_save_formats")]
    pub auto_save_formats: Vec<String>,
    #[serde(default)]
    pub default_sut_info: Vec<(String, String)>,
    #[serde(default)]
    pub default_engineer_info: Vec<(String, String)>,
    #[serde(default)]
    pub default_setup_info: Vec<(String, String)>,
}

impl Default for TestReportConfig {
    fn default() -> Self {
        Self {
            theme: default_report_theme(),
            language: default_report_language(),
            report_title: None,
            logo_path: None,
            header_text: None,
            footer_text: None,
            custom_css_path: None,
            custom_template_path: None,
            include_environment_info: true,
            embed_images: true,
            auto_capture_trace_on_fail: true,
            auto_capture_trace_count: default_auto_capture_trace_count(),
            auto_save_enabled: false,
            auto_save_dir: None,
            auto_save_formats: default_auto_save_formats(),
            default_sut_info: Vec::new(),
            default_engineer_info: Vec::new(),
            default_setup_info: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScriptRuntime {
    /// Infer from `script_path` extension (`.rhai` => Rhai, otherwise Python)
    #[default]
    Auto,
    Python,
    Rhai,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptNodeConfig {
    pub script_path: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub runtime: ScriptRuntime,
    #[serde(default)]
    pub args: HashMap<String, String>,
    /// Unselected testcase IDs persisted per Test Module (new cases default to checked)
    #[serde(default)]
    pub disabled_case_ids: Vec<String>,
    /// Stop executing remaining testcases on first failure
    #[serde(default)]
    pub stop_on_fail: bool,
    /// Industrial-style HTML report generation & customization config
    #[serde(default)]
    pub report_config: TestReportConfig,
}

impl ScriptNodeConfig {
    pub fn effective_runtime(&self) -> ScriptRuntime {
        match self.runtime {
            ScriptRuntime::Auto => {
                if self.script_path.trim().to_ascii_lowercase().ends_with(".rhai") {
                    ScriptRuntime::Rhai
                } else {
                    ScriptRuntime::Python
                }
            }
            explicit => explicit,
        }
    }

    pub fn is_rhai(&self) -> bool {
        self.effective_runtime() == ScriptRuntime::Rhai
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceNodeConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub max_entries: usize,
    pub display_mode: String, // "chronological" | "fixed"
    #[serde(default)]
    pub auto_record_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeNodeConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub time_window_sec: f64,
    #[serde(default)]
    pub signals: Vec<ScopeSignalBinding>,
    /// "separate" (one sub-window per signal) | "overlay" (shared plot area)
    #[serde(default)]
    pub layout_mode: Option<String>,
    /// Show actual received frame arrival point markers on step/linear waveforms
    #[serde(default)]
    pub show_points: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeSignalBinding {
    /// "bus_id::Message.Signal" or "sysvar::Namespace::Name"
    pub key: String,
    pub label: String,
    pub color: String,
    pub visible: bool,
    #[serde(default)]
    pub unit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogReplayConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub log_path: String,
    pub speed: f64,
    pub loop_playback: bool,
    #[serde(default)]
    pub id_whitelist: Vec<u32>,
    #[serde(default)]
    pub id_blacklist: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortDirection {
    Input,
    Output,
    InOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortKind {
    CanBus,
    Signal,
    Event,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModulePort {
    pub id: String,
    pub name: String,
    pub direction: PortDirection,
    pub kind: PortKind,
    pub side: PortSide,
    #[serde(default)]
    pub unit: String,
    /// When `kind == CanBus`, setting `read_only = true` allows attaching to an Isolated Replay Bus safely.
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomUiMode {
    Panel,
    Html,
}

impl Default for CustomUiMode {
    fn default() -> Self {
        CustomUiMode::Panel
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelWidgetKind {
    Button,
    Toggle,
    Slider,
    NumberInput,
    ValueDisplay,
    Led,
    Gauge,
    Label,
    LogBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelBindingKind {
    None,
    PortOut,
    PortIn,
    SysVar,
    CanSignal,
}

impl Default for PanelBindingKind {
    fn default() -> Self {
        PanelBindingKind::None
    }
}

fn default_step() -> f64 {
    1.0
}
fn default_max() -> f64 {
    100.0
}
fn default_on_val() -> String {
    "1".to_string()
}
fn default_off_val() -> String {
    "0".to_string()
}
fn default_widget_color() -> String {
    "#005fb8".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelWidget {
    pub id: String,
    pub kind: PanelWidgetKind,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub binding_kind: PanelBindingKind,
    #[serde(default)]
    pub binding_target: String,
    #[serde(default)]
    pub min: f64,
    #[serde(default = "default_max")]
    pub max: f64,
    #[serde(default = "default_step")]
    pub step: f64,
    #[serde(default)]
    pub unit: String,
    #[serde(default = "default_on_val")]
    pub on_value: String,
    #[serde(default = "default_off_val")]
    pub off_value: String,
    #[serde(default = "default_widget_color")]
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomModuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub module_dir: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub ui_mode: CustomUiMode,
    #[serde(default = "default_true")]
    pub enable_python: bool,
    #[serde(default)]
    pub script_path: String,
    #[serde(default)]
    pub html_path: String,
    #[serde(default)]
    pub ports: Vec<ModulePort>,
    #[serde(default)]
    pub panel_widgets: Vec<PanelWidget>,
}

fn default_true() -> bool {
    true
}

impl Default for CustomModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            module_dir: "modules/custom_module".to_string(),
            description: String::new(),
            ui_mode: CustomUiMode::Panel,
            enable_python: true,
            script_path: "modules/custom_module/logic.py".to_string(),
            html_path: "modules/custom_module/ui/index.html".to_string(),
            ports: Vec::new(),
            panel_widgets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpByteOrder {
    Intel,
    Motorola,
}

impl Default for XcpByteOrder {
    fn default() -> Self {
        XcpByteOrder::Intel
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpAcquisitionMode {
    Auto,
    Daq,
    Polling,
}

impl Default for XcpAcquisitionMode {
    fn default() -> Self {
        XcpAcquisitionMode::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpCompareMode {
    PanelVars,
    FullSegment,
    Hybrid,
}

impl Default for XcpCompareMode {
    fn default() -> Self {
        XcpCompareMode::Hybrid
    }
}

fn default_master_can_id() -> u32 {
    0x554
}
fn default_slave_can_id() -> u32 {
    0x555
}
fn default_max_cto() -> u8 {
    8
}
fn default_max_dto() -> u8 {
    8
}
fn default_addr_granularity() -> u8 {
    1
}
fn default_xcp_timeout_ms() -> u32 {
    1000
}
fn default_xcp_retries() -> u8 {
    2
}
fn default_polling_period_ms() -> u32 {
    50
}
fn default_wp_page() -> u8 {
    1
}
fn default_scope_window_sec() -> f64 {
    15.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpProtocolConfig {
    #[serde(default = "default_master_can_id")]
    pub master_can_id: u32,
    #[serde(default = "default_slave_can_id")]
    pub slave_can_id: u32,
    #[serde(default)]
    pub broadcast_can_id: Option<u32>,
    #[serde(default)]
    pub is_extended: bool,
    #[serde(default)]
    pub is_fd: bool,
    #[serde(default)]
    pub brs: bool,
    #[serde(default)]
    pub max_dlc_required: bool,
    #[serde(default = "default_max_cto")]
    pub max_cto: u8,
    #[serde(default = "default_max_dto")]
    pub max_dto: u8,
    #[serde(default)]
    pub byte_order: XcpByteOrder,
    #[serde(default = "default_addr_granularity")]
    pub addr_granularity: u8,
    #[serde(default = "default_xcp_timeout_ms")]
    pub timeout_ms: u32,
    #[serde(default = "default_xcp_retries")]
    pub max_retries: u8,
    #[serde(default)]
    pub acquisition_mode: XcpAcquisitionMode,
    #[serde(default = "default_polling_period_ms")]
    pub polling_period_ms: u32,
    #[serde(default)]
    pub default_event_channel: u16,
    #[serde(default)]
    pub timestamp_bytes: u8,
    #[serde(default)]
    pub cal_segment: u8,
    #[serde(default = "default_wp_page")]
    pub wp_page: u8,
    #[serde(default)]
    pub rp_page: u8,
    #[serde(default)]
    pub compare_mode: XcpCompareMode,
    #[serde(default = "default_true")]
    pub auto_unlock_on_connect: bool,
    #[serde(default = "default_true")]
    pub auto_check_consistency_on_connect: bool,
}

impl Default for XcpProtocolConfig {
    fn default() -> Self {
        Self {
            master_can_id: default_master_can_id(),
            slave_can_id: default_slave_can_id(),
            broadcast_can_id: None,
            is_extended: false,
            is_fd: false,
            brs: false,
            max_dlc_required: false,
            max_cto: default_max_cto(),
            max_dto: default_max_dto(),
            byte_order: XcpByteOrder::Intel,
            addr_granularity: default_addr_granularity(),
            timeout_ms: default_xcp_timeout_ms(),
            max_retries: default_xcp_retries(),
            acquisition_mode: XcpAcquisitionMode::Auto,
            polling_period_ms: default_polling_period_ms(),
            default_event_channel: 0,
            timestamp_bytes: 0,
            cal_segment: 0,
            wp_page: default_wp_page(),
            rp_page: 0,
            compare_mode: XcpCompareMode::Hybrid,
            auto_unlock_on_connect: true,
            auto_check_consistency_on_connect: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpSubWindowKind {
    Measure,
    Calibration,
    Oscilloscope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpWindowItem {
    pub symbol: String,
    /// Per-measurement acquisition mode override (`None` = inherit module default)
    #[serde(default)]
    pub acq_mode: Option<XcpAcquisitionMode>,
    #[serde(default)]
    pub event_channel: Option<u16>,
    /// DAQ prescaler multiplier (1..=255, effective period = event_period * prescaler)
    #[serde(default)]
    pub prescaler: Option<u8>,
    /// Per-measurement polling interval in ms when using Polling mode
    #[serde(default)]
    pub polling_period_ms: Option<u32>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub show_slider: bool,
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpScopeWindowOptions {
    #[serde(default = "default_scope_window_sec")]
    pub time_window_sec: f64,
    #[serde(default)]
    pub layout_mode: Option<String>, // "separate" | "overlay"
    #[serde(default)]
    pub show_points: bool,
}

impl Default for XcpScopeWindowOptions {
    fn default() -> Self {
        Self {
            time_window_sec: default_scope_window_sec(),
            layout_mode: Some("separate".to_string()),
            show_points: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpSubWindowConfig {
    pub id: String,
    pub kind: XcpSubWindowKind,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub z_index: i32,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default)]
    pub items: Vec<XcpWindowItem>,
    #[serde(default)]
    pub scope_options: Option<XcpScopeWindowOptions>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct XcpExperimentPanelConfig {
    #[serde(default)]
    pub windows: Vec<XcpSubWindowConfig>,
    #[serde(default)]
    pub grid_snap: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XcpSymbolKind {
    Measurement,
    Characteristic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpSysVarBinding {
    pub symbol_name: String,
    pub symbol_kind: XcpSymbolKind,
    pub sysvar_name: String,
    #[serde(default)]
    pub group: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpRecordingConfig {
    #[serde(default)]
    pub output_dir: String,
    #[serde(default)]
    pub file_prefix: String,
}

impl Default for XcpRecordingConfig {
    fn default() -> Self {
        Self {
            output_dir: "logs/xcp".to_string(),
            file_prefix: "xcp_rec".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XcpMasterConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub a2l_path: String,
    #[serde(default)]
    pub hex_path: String,
    #[serde(default)]
    pub seed_key_dll_path: String,
    #[serde(default)]
    pub selected_variant_index: Option<usize>,
    #[serde(default)]
    pub selected_variant_name: Option<String>,
    #[serde(default)]
    pub protocol: XcpProtocolConfig,
    #[serde(default)]
    pub panel: XcpExperimentPanelConfig,
    #[serde(default)]
    pub sysvar_bindings: Vec<XcpSysVarBinding>,
    #[serde(default)]
    pub recording: XcpRecordingConfig,
}

impl Default for XcpMasterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            a2l_path: String::new(),
            hex_path: String::new(),
            seed_key_dll_path: String::new(),
            selected_variant_index: None,
            selected_variant_name: None,
            protocol: XcpProtocolConfig::default(),
            panel: XcpExperimentPanelConfig::default(),
            sysvar_bindings: Vec::new(),
            recording: XcpRecordingConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "config", rename_all = "snake_case")]
pub enum NodeKind {
    CanChannel(CanChannelNodeConfig),
    CanBus(CanBusConfig),
    EcuNode(ScriptNodeConfig),
    AutomationScript(ScriptNodeConfig),
    Trace(TraceNodeConfig),
    Oscilloscope(ScopeNodeConfig),
    LogReplay(LogReplayConfig),
    CustomModule(CustomModuleConfig),
    XcpMaster(XcpMasterConfig),
}

impl NodeKind {
    pub fn tag(&self) -> NodeTypeTag {
        match self {
            NodeKind::CanChannel(_) => NodeTypeTag::CanChannel,
            NodeKind::CanBus(_) => NodeTypeTag::CanBus,
            NodeKind::EcuNode(_) => NodeTypeTag::EcuNode,
            NodeKind::AutomationScript(_) => NodeTypeTag::AutomationScript,
            NodeKind::Trace(_) => NodeTypeTag::Trace,
            NodeKind::Oscilloscope(_) => NodeTypeTag::Oscilloscope,
            NodeKind::LogReplay(_) => NodeTypeTag::LogReplay,
            NodeKind::CustomModule(_) => NodeTypeTag::CustomModule,
            NodeKind::XcpMaster(_) => NodeTypeTag::XcpMaster,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodePosition {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyNode {
    pub id: String,
    pub name: String,
    pub position: NodePosition,
    #[serde(flatten)]
    pub kind: NodeKind,
}

impl TopologyNode {
    pub fn is_enabled(&self) -> bool {
        match &self.kind {
            NodeKind::CanChannel(c) => c.enabled,
            NodeKind::CanBus(c) => c.enabled,
            NodeKind::EcuNode(c) | NodeKind::AutomationScript(c) => c.enabled,
            NodeKind::Trace(c) => c.enabled,
            NodeKind::Oscilloscope(c) => c.enabled,
            NodeKind::LogReplay(c) => c.enabled,
            NodeKind::CustomModule(c) => c.enabled,
            NodeKind::XcpMaster(c) => c.enabled,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        match &mut self.kind {
            NodeKind::CanChannel(c) => c.enabled = enabled,
            NodeKind::CanBus(c) => c.enabled = enabled,
            NodeKind::EcuNode(c) | NodeKind::AutomationScript(c) => c.enabled = enabled,
            NodeKind::Trace(c) => c.enabled = enabled,
            NodeKind::Oscilloscope(c) => c.enabled = enabled,
            NodeKind::LogReplay(c) => c.enabled = enabled,
            NodeKind::CustomModule(c) => c.enabled = enabled,
            NodeKind::XcpMaster(c) => c.enabled = enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyEdge {
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub source_handle: Option<String>,
    pub target: String,
    #[serde(default)]
    pub target_handle: Option<String>,
    /// Dynamic movable tap position along a horizontal CAN Bus rail (0.04..=0.96)
    #[serde(default)]
    pub bus_tap_ratio: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeSettings {
    /// "vscode" | "pycharm" | "custom"
    pub preferred_ide: String,
    #[serde(default)]
    pub custom_command: Option<String>,
    #[serde(default)]
    pub python_executable: Option<String>,
}

impl Default for IdeSettings {
    fn default() -> Self {
        Self {
            preferred_ide: "vscode".to_string(),
            custom_command: None,
            python_executable: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanxProject {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub ide: IdeSettings,
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub module_ui_states: HashMap<String, serde_json::Value>,
}

impl CanxProject {
    /// Validate whether connecting `source_id` -> `target_id` (without specific port handles) is allowed.
    pub fn validate_connection(
        &self,
        source_id: &str,
        target_id: &str,
    ) -> Result<(), TopologyError> {
        let dummy = TopologyEdge {
            id: String::new(),
            source: source_id.to_string(),
            source_handle: None,
            target: target_id.to_string(),
            target_handle: None,
            bus_tap_ratio: None,
        };
        self.validate_edge(&dummy)
    }

    /// Validate a full `TopologyEdge` including custom module ports and Replay Bus anti-conflict rules!
    pub fn validate_edge(&self, edge: &TopologyEdge) -> Result<(), TopologyError> {
        if edge.source == edge.target {
            return Err(TopologyError::InvalidConnection {
                from_kind: NodeTypeTag::CustomModule,
                to_kind: NodeTypeTag::CustomModule,
                reason: "Cannot connect a module to itself".to_string(),
            });
        }

        let src = self
            .nodes
            .iter()
            .find(|n| n.id == edge.source)
            .ok_or_else(|| TopologyError::NodeNotFound(edge.source.clone()))?;
        let dst = self
            .nodes
            .iter()
            .find(|n| n.id == edge.target)
            .ok_or_else(|| TopologyError::NodeNotFound(edge.target.clone()))?;

        // Case 1: CustomModule <-> CustomModule peer-to-peer port interconnection!
        if let (NodeKind::CustomModule(src_cfg), NodeKind::CustomModule(dst_cfg)) =
            (&src.kind, &dst.kind)
        {
            let src_port = find_port(src_cfg, edge.source_handle.as_deref(), false).ok_or_else(
                || TopologyError::InvalidConnection {
                    from_kind: NodeTypeTag::CustomModule,
                    to_kind: NodeTypeTag::CustomModule,
                    reason: format!(
                        "Module '{}' has no matching non-CAN port (add a Signal/Event/JSON port first)",
                        src.name
                    ),
                },
            )?;
            let dst_port = find_port(dst_cfg, edge.target_handle.as_deref(), false).ok_or_else(
                || TopologyError::InvalidConnection {
                    from_kind: NodeTypeTag::CustomModule,
                    to_kind: NodeTypeTag::CustomModule,
                    reason: format!(
                        "Module '{}' has no matching non-CAN port (add a Signal/Event/JSON port first)",
                        dst.name
                    ),
                },
            )?;

            if src_port.kind == PortKind::CanBus || dst_port.kind == PortKind::CanBus {
                return Err(TopologyError::InvalidConnection {
                    from_kind: NodeTypeTag::CustomModule,
                    to_kind: NodeTypeTag::CustomModule,
                    reason: "CAN Bus ports must connect to a CAN Bus rail, not directly to another module".to_string(),
                });
            }

            let kind_ok = src_port.kind == dst_port.kind
                || src_port.kind == PortKind::Json
                || dst_port.kind == PortKind::Json;
            if !kind_ok {
                return Err(TopologyError::InvalidConnection {
                    from_kind: NodeTypeTag::CustomModule,
                    to_kind: NodeTypeTag::CustomModule,
                    reason: format!(
                        "Incompatible port types: '{}' ({:?}) cannot connect to '{}' ({:?})",
                        src_port.name, src_port.kind, dst_port.name, dst_port.kind
                    ),
                });
            }

            let dir_ok = !matches!(
                (src_port.direction, dst_port.direction),
                (PortDirection::Input, PortDirection::Input)
                    | (PortDirection::Output, PortDirection::Output)
            );
            if !dir_ok {
                return Err(TopologyError::InvalidConnection {
                    from_kind: NodeTypeTag::CustomModule,
                    to_kind: NodeTypeTag::CustomModule,
                    reason: format!(
                        "Incompatible port directions: '{}' ({:?}) cannot connect to '{}' ({:?})",
                        src_port.name, src_port.direction, dst_port.name, dst_port.direction
                    ),
                });
            }

            return Ok(());
        }

        // Case 2: At least one side must be a CAN Bus rail
        let (bus_node, other_node, other_handle) = match (&src.kind, &dst.kind) {
            (NodeKind::CanBus(_), _) => (src, dst, edge.target_handle.as_deref()),
            (_, NodeKind::CanBus(_)) => (dst, src, edge.source_handle.as_deref()),
            _ => {
                return Err(TopologyError::InvalidConnection {
                    from_kind: src.kind.tag(),
                    to_kind: dst.kind.tag(),
                    reason: "Built-in modules must connect through a CAN Bus node (only Custom Modules can connect peer-to-peer)".to_string(),
                });
            }
        };

        let bus_cfg = match &bus_node.kind {
            NodeKind::CanBus(c) => c,
            _ => unreachable!(),
        };

        match (bus_cfg.mode, &other_node.kind) {
            // Replay bus ONLY accepts LogReplay, Trace, Oscilloscope, or read-only CustomModule CAN port!
            (BusMode::Replay, NodeKind::LogReplay(_))
            | (BusMode::Replay, NodeKind::Trace(_))
            | (BusMode::Replay, NodeKind::Oscilloscope(_)) => Ok(()),

            (BusMode::Replay, NodeKind::CustomModule(cm)) => {
                let port = find_port(cm, other_handle, true).ok_or_else(|| {
                    TopologyError::InvalidConnection {
                        from_kind: NodeTypeTag::CustomModule,
                        to_kind: NodeTypeTag::CanBus,
                        reason: format!(
                            "Custom module '{}' needs a CAN Bus port to connect to '{}'",
                            other_node.name, bus_node.name
                        ),
                    }
                })?;
                if port.read_only || port.direction == PortDirection::Input {
                    Ok(())
                } else {
                    Err(TopologyError::ReplayBusConflict {
                        bus_name: bus_node.name.clone(),
                        reason: format!(
                            "Port '{}' on '{}' must be Read-Only or Input to attach to an Isolated Replay Bus",
                            port.name, other_node.name
                        ),
                    })
                }
            }

            (BusMode::Replay, NodeKind::CanChannel(_)) => Err(TopologyError::ReplayBusConflict {
                bus_name: bus_node.name.clone(),
                reason: "CAN Channel cannot attach to an Isolated Replay Bus (prevents frame conflicts with hardware/virtual channel)".to_string(),
            }),
            (BusMode::Replay, NodeKind::EcuNode(_)) => Err(TopologyError::ReplayBusConflict {
                bus_name: bus_node.name.clone(),
                reason: "ECU Network Nodes cannot attach to an Isolated Replay Bus (prevents ID collision with recorded logs)".to_string(),
            }),
            (BusMode::Replay, NodeKind::AutomationScript(_)) => Err(TopologyError::ReplayBusConflict {
                bus_name: bus_node.name.clone(),
                reason: "Automation Scripts cannot attach to an Isolated Replay Bus (use a separate Live Bus)".to_string(),
            }),
            (BusMode::Replay, NodeKind::XcpMaster(_)) => Err(TopologyError::ReplayBusConflict {
                bus_name: bus_node.name.clone(),
                reason: "XCP Master cannot attach to an Isolated Replay Bus (attach to a Live CAN Bus)".to_string(),
            }),

            // Live bus accepts CanChannel, ECU nodes, Automation scripts, Trace, Oscilloscope, XcpMaster, CustomModule(with CAN port) — NOT LogReplay!
            (BusMode::Live, NodeKind::CanChannel(_))
            | (BusMode::Live, NodeKind::EcuNode(_))
            | (BusMode::Live, NodeKind::AutomationScript(_))
            | (BusMode::Live, NodeKind::Trace(_))
            | (BusMode::Live, NodeKind::Oscilloscope(_))
            | (BusMode::Live, NodeKind::XcpMaster(_)) => Ok(()),

            (BusMode::Live, NodeKind::CustomModule(cm)) => {
                if find_port(cm, other_handle, true).is_some() {
                    Ok(())
                } else {
                    Err(TopologyError::InvalidConnection {
                        from_kind: NodeTypeTag::CustomModule,
                        to_kind: NodeTypeTag::CanBus,
                        reason: format!(
                            "Custom module '{}' has no CAN Bus port — open the module and add a CAN Bus port first",
                            other_node.name
                        ),
                    })
                }
            }

            (BusMode::Live, NodeKind::LogReplay(_)) => Err(TopologyError::ReplayBusConflict {
                bus_name: bus_node.name.clone(),
                reason: "Log Replay cannot connect directly to a Live Bus with ECU/Scripts. Create an Isolated Replay Bus to avoid frame conflicts!".to_string(),
            }),

            (_, NodeKind::CanBus(_)) => Err(TopologyError::InvalidConnection {
                from_kind: NodeTypeTag::CanBus,
                to_kind: NodeTypeTag::CanBus,
                reason: "Connect two CAN buses via an ECU Gateway Node instead of directly".to_string(),
            }),
        }
    }

    /// Resolve downstream `(target_node_id, target_port_name)` routes for a signal/event/json emitted
    /// from `(source_node_id, source_port_name_or_id)`.
    pub fn port_routes_from(&self, source_node_id: &str, source_port: &str) -> Vec<(String, String)> {
        let src_node = match self.nodes.iter().find(|n| n.id == source_node_id) {
            Some(n) => n,
            None => return Vec::new(),
        };
        let src_cfg = match &src_node.kind {
            NodeKind::CustomModule(c) => c,
            _ => return Vec::new(),
        };
        let sp = match src_cfg
            .ports
            .iter()
            .find(|p| p.id == source_port || p.name == source_port)
        {
            Some(p) => p,
            None => return Vec::new(),
        };
        if sp.direction == PortDirection::Input || sp.kind == PortKind::CanBus {
            return Vec::new();
        }

        let mut routes = Vec::new();
        for edge in &self.edges {
            let (peer_id, peer_handle) = if edge.source == source_node_id
                && edge.source_handle.as_deref() == Some(sp.id.as_str())
            {
                (&edge.target, edge.target_handle.as_deref())
            } else if edge.target == source_node_id
                && edge.target_handle.as_deref() == Some(sp.id.as_str())
            {
                (&edge.source, edge.source_handle.as_deref())
            } else {
                continue;
            };

            if let Some(peer_node) = self.nodes.iter().find(|n| n.id == *peer_id) {
                if let NodeKind::CustomModule(peer_cfg) = &peer_node.kind {
                    if let Some(tp) = find_port(peer_cfg, peer_handle, false) {
                        if tp.direction != PortDirection::Output {
                            let pair = (peer_node.id.clone(), tp.name.clone());
                            if !routes.contains(&pair) {
                                routes.push(pair);
                            }
                        }
                    }
                }
            }
        }
        routes
    }

    /// Return all bus IDs connected to a given node ID.
    pub fn connected_buses(&self, node_id: &str) -> Vec<String> {
        let mut buses = Vec::new();
        for edge in &self.edges {
            let peer_id = if edge.source == node_id {
                &edge.target
            } else if edge.target == node_id {
                &edge.source
            } else {
                continue;
            };
            if let Some(peer) = self.nodes.iter().find(|n| n.id == *peer_id) {
                if matches!(peer.kind, NodeKind::CanBus(_)) && !buses.contains(&peer.id) {
                    buses.push(peer.id.clone());
                }
            }
        }
        buses
    }

    /// Check whether a given bus has any CAN Channel mapped to REAL (non-virtual) hardware.
    pub fn bus_has_real_hardware(&self, bus_id: &str) -> bool {
        for edge in &self.edges {
            let peer_id = if edge.source == bus_id {
                &edge.target
            } else if edge.target == bus_id {
                &edge.source
            } else {
                continue;
            };
            if let Some(peer) = self.nodes.iter().find(|n| n.id == *peer_id) {
                if let NodeKind::CanChannel(ch) = &peer.kind {
                    if !ch.mapping.is_virtual {
                        return true;
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_isolated_replay_bus_anti_conflict() {
        let proj = CanxProject {
            name: "Test".into(),
            version: "0.1.0".into(),
            description: String::new(),
            ide: IdeSettings::default(),
            nodes: vec![
                TopologyNode {
                    id: "ch1".into(),
                    name: "CAN Channel 1".into(),
                    position: NodePosition { x: 0.0, y: 0.0 },
                    kind: NodeKind::CanChannel(CanChannelNodeConfig::default()),
                },
                TopologyNode {
                    id: "bus_live".into(),
                    name: "Live Bus".into(),
                    position: NodePosition { x: 100.0, y: 0.0 },
                    kind: NodeKind::CanBus(CanBusConfig {
                        mode: BusMode::Live,
                        ..Default::default()
                    }),
                },
                TopologyNode {
                    id: "bus_rep".into(),
                    name: "Replay Bus".into(),
                    position: NodePosition { x: 100.0, y: 200.0 },
                    kind: NodeKind::CanBus(CanBusConfig {
                        mode: BusMode::Replay,
                        ..Default::default()
                    }),
                },
                TopologyNode {
                    id: "ecu1".into(),
                    name: "BMS".into(),
                    position: NodePosition { x: 200.0, y: 0.0 },
                    kind: NodeKind::EcuNode(ScriptNodeConfig {
                        script_path: "bms.py".into(),
                        enabled: true,
                        auto_start: true,
                        runtime: ScriptRuntime::Auto,
                        args: HashMap::new(),
                        disabled_case_ids: vec![],
                        stop_on_fail: false,
                        report_config: TestReportConfig::default(),
                    }),
                },
                TopologyNode {
                    id: "replay1".into(),
                    name: "Log Replay".into(),
                    position: NodePosition { x: 0.0, y: 200.0 },
                    kind: NodeKind::LogReplay(LogReplayConfig {
                        enabled: true,
                        log_path: "drive.asc".into(),
                        speed: 1.0,
                        loop_playback: true,
                        id_whitelist: vec![],
                        id_blacklist: vec![],
                    }),
                },
                TopologyNode {
                    id: "scope1".into(),
                    name: "Scope".into(),
                    position: NodePosition { x: 300.0, y: 100.0 },
                    kind: NodeKind::Oscilloscope(ScopeNodeConfig {
                        enabled: true,
                        time_window_sec: 10.0,
                        signals: vec![],
                        layout_mode: None,
                        show_points: None,
                    }),
                },
            ],
            edges: vec![],
            module_ui_states: HashMap::new(),
        };

        // Allowed Live & Replay connections
        assert!(proj.validate_connection("ch1", "bus_live").is_ok());
        assert!(proj.validate_connection("bus_live", "ecu1").is_ok());
        assert!(proj.validate_connection("replay1", "bus_rep").is_ok());
        assert!(proj.validate_connection("bus_live", "scope1").is_ok());
        assert!(proj.validate_connection("bus_rep", "scope1").is_ok());

        // Prevented conflicts!
        assert!(proj.validate_connection("replay1", "bus_live").is_err());
        assert!(proj.validate_connection("ecu1", "bus_rep").is_err());
        assert!(proj.validate_connection("ch1", "bus_rep").is_err());
    }

    #[test]
    fn test_custom_module_ports_and_interconnect() {
        let proj = CanxProject {
            name: "CustomTest".into(),
            version: "0.1.0".into(),
            description: String::new(),
            ide: IdeSettings::default(),
            nodes: vec![
                TopologyNode {
                    id: "bus_live".into(),
                    name: "Live".into(),
                    position: NodePosition { x: 0.0, y: 0.0 },
                    kind: NodeKind::CanBus(CanBusConfig {
                        mode: BusMode::Live,
                        ..Default::default()
                    }),
                },
                TopologyNode {
                    id: "bus_rep".into(),
                    name: "Replay".into(),
                    position: NodePosition { x: 0.0, y: 200.0 },
                    kind: NodeKind::CanBus(CanBusConfig {
                        mode: BusMode::Replay,
                        ..Default::default()
                    }),
                },
                TopologyNode {
                    id: "cm_a".into(),
                    name: "Controller".into(),
                    position: NodePosition { x: 100.0, y: 0.0 },
                    kind: NodeKind::CustomModule(CustomModuleConfig {
                        ports: vec![
                            ModulePort {
                                id: "p_can".into(),
                                name: "CAN_RW".into(),
                                direction: PortDirection::InOut,
                                kind: PortKind::CanBus,
                                side: PortSide::Bottom,
                                unit: String::new(),
                                read_only: false,
                            },
                            ModulePort {
                                id: "p_out".into(),
                                name: "target_rpm".into(),
                                direction: PortDirection::Output,
                                kind: PortKind::Signal,
                                side: PortSide::Right,
                                unit: "rpm".into(),
                                read_only: false,
                            },
                        ],
                        ..Default::default()
                    }),
                },
                TopologyNode {
                    id: "cm_b".into(),
                    name: "Dashboard".into(),
                    position: NodePosition { x: 400.0, y: 0.0 },
                    kind: NodeKind::CustomModule(CustomModuleConfig {
                        ports: vec![
                            ModulePort {
                                id: "p_can_ro".into(),
                                name: "CAN_RO".into(),
                                direction: PortDirection::Input,
                                kind: PortKind::CanBus,
                                side: PortSide::Bottom,
                                unit: String::new(),
                                read_only: true,
                            },
                            ModulePort {
                                id: "p_in".into(),
                                name: "display_rpm".into(),
                                direction: PortDirection::Input,
                                kind: PortKind::Signal,
                                side: PortSide::Left,
                                unit: "rpm".into(),
                                read_only: false,
                            },
                        ],
                        ..Default::default()
                    }),
                },
            ],
            edges: vec![TopologyEdge {
                id: "e_ab".into(),
                source: "cm_a".into(),
                source_handle: Some("p_out".into()),
                target: "cm_b".into(),
                target_handle: Some("p_in".into()),
                bus_tap_ratio: None,
            }],
            module_ui_states: HashMap::new(),
        };

        // Peer-to-peer Signal Output -> Input works!
        assert!(proj.validate_edge(&proj.edges[0]).is_ok());

        // Route resolution finds target node + target port name
        assert_eq!(
            proj.port_routes_from("cm_a", "target_rpm"),
            vec![("cm_b".to_string(), "display_rpm".to_string())]
        );

        // Live CAN bus accepts RW custom CAN port; Replay rejects RW but accepts Read-Only
        assert!(proj
            .validate_edge(&TopologyEdge {
                id: "e1".into(),
                source: "cm_a".into(),
                source_handle: Some("p_can".into()),
                target: "bus_live".into(),
                target_handle: None,
                bus_tap_ratio: None,
            })
            .is_ok());
        assert!(proj
            .validate_edge(&TopologyEdge {
                id: "e2".into(),
                source: "cm_a".into(),
                source_handle: Some("p_can".into()),
                target: "bus_rep".into(),
                target_handle: None,
                bus_tap_ratio: None,
            })
            .is_err());
        assert!(proj
            .validate_edge(&TopologyEdge {
                id: "e3".into(),
                source: "cm_b".into(),
                source_handle: Some("p_can_ro".into()),
                target: "bus_rep".into(),
                target_handle: None,
                bus_tap_ratio: None,
            })
            .is_ok());
    }

    #[test]
    fn test_can_channel_self_ack_serde_default_and_roundtrip() {
        use serde::de::value::{Error as DeError, MapDeserializer};
        use serde::de::IntoDeserializer;
        use serde::ser::{Impossible, SerializeStruct, Serializer};

        #[derive(Clone)]
        enum TestVal {
            Bool(bool),
            U8(u8),
            Str(String),
            Map(Vec<(&'static str, TestVal)>),
        }

        impl<'de> IntoDeserializer<'de, DeError> for TestVal {
            type Deserializer = Self;
            fn into_deserializer(self) -> Self::Deserializer {
                self
            }
        }

        impl<'de> serde::Deserializer<'de> for TestVal {
            type Error = DeError;

            fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
                match self {
                    TestVal::Bool(v) => visitor.visit_bool(v),
                    TestVal::U8(v) => visitor.visit_u8(v),
                    TestVal::Str(v) => visitor.visit_string(v),
                    TestVal::Map(entries) => {
                        let map = MapDeserializer::new(entries.into_iter());
                        visitor.visit_map(map)
                    }
                }
            }

            fn deserialize_enum<V: serde::de::Visitor<'de>>(
                self,
                _name: &'static str,
                _variants: &'static [&'static str],
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                match self {
                    TestVal::Str(s) => visitor.visit_enum(s.into_deserializer()),
                    other => other.deserialize_any(visitor),
                }
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf option unit unit_struct newtype_struct seq tuple
                tuple_struct map struct identifier ignored_any
            }
        }

        // Minimal serializer capturing top-level struct fields for round-trip verification
        struct CaptureStructSerializer(Vec<(&'static str, TestVal)>);
        struct CaptureTopSerializer;

        impl Serializer for CaptureTopSerializer {
            type Ok = Vec<(&'static str, TestVal)>;
            type Error = DeError;
            type SerializeSeq = Impossible<Self::Ok, Self::Error>;
            type SerializeTuple = Impossible<Self::Ok, Self::Error>;
            type SerializeTupleStruct = Impossible<Self::Ok, Self::Error>;
            type SerializeTupleVariant = Impossible<Self::Ok, Self::Error>;
            type SerializeMap = Impossible<Self::Ok, Self::Error>;
            type SerializeStruct = CaptureStructSerializer;
            type SerializeStructVariant = Impossible<Self::Ok, Self::Error>;

            fn serialize_struct(
                self,
                _name: &'static str,
                _len: usize,
            ) -> Result<Self::SerializeStruct, Self::Error> {
                Ok(CaptureStructSerializer(Vec::new()))
            }

            fn serialize_bool(self, _v: bool) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_i8(self, _v: i8) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_i16(self, _v: i16) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_i32(self, _v: i32) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_i64(self, _v: i64) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_u8(self, _v: u8) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_u16(self, _v: u16) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_u32(self, _v: u32) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_u64(self, _v: u64) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_f32(self, _v: f32) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_f64(self, _v: f64) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_char(self, _v: char) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_str(self, _v: &str) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_bytes(self, _v: &[u8]) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_none(self) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_some<T: ?Sized + Serialize>(self, _value: &T) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_unit(self) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_unit_struct(self, _name: &'static str) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_unit_variant(self, _name: &'static str, _variant_index: u32, _variant: &'static str) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _name: &'static str, _value: &T) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _name: &'static str, _variant_index: u32, _variant: &'static str, _value: &T) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> { unreachable!() }
            fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> { unreachable!() }
            fn serialize_tuple_struct(self, _name: &'static str, _len: usize) -> Result<Self::SerializeTupleStruct, Self::Error> { unreachable!() }
            fn serialize_tuple_variant(self, _name: &'static str, _variant_index: u32, _variant: &'static str, _len: usize) -> Result<Self::SerializeTupleVariant, Self::Error> { unreachable!() }
            fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> { unreachable!() }
            fn serialize_struct_variant(self, _name: &'static str, _variant_index: u32, _variant: &'static str, _len: usize) -> Result<Self::SerializeStructVariant, Self::Error> { unreachable!() }
        }

        struct CaptureValSerializer;
        impl Serializer for CaptureValSerializer {
            type Ok = TestVal;
            type Error = DeError;
            type SerializeSeq = Impossible<Self::Ok, Self::Error>;
            type SerializeTuple = Impossible<Self::Ok, Self::Error>;
            type SerializeTupleStruct = Impossible<Self::Ok, Self::Error>;
            type SerializeTupleVariant = Impossible<Self::Ok, Self::Error>;
            type SerializeMap = Impossible<Self::Ok, Self::Error>;
            type SerializeStruct = CaptureValStructSerializer;
            type SerializeStructVariant = Impossible<Self::Ok, Self::Error>;

            fn serialize_bool(self, v: bool) -> Result<Self::Ok, Self::Error> { Ok(TestVal::Bool(v)) }
            fn serialize_u8(self, v: u8) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(v)) }
            fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> { Ok(TestVal::Str(v.to_string())) }
            fn serialize_unit_variant(self, _n: &'static str, _i: u32, variant: &'static str) -> Result<Self::Ok, Self::Error> {
                Ok(TestVal::Str(variant.to_string()))
            }
            fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<Self::SerializeStruct, Self::Error> {
                Ok(CaptureValStructSerializer(Vec::new()))
            }
            fn serialize_i8(self, _v: i8) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_i16(self, _v: i16) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_i32(self, _v: i32) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_i64(self, _v: i64) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_u16(self, _v: u16) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_u32(self, _v: u32) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_u64(self, _v: u64) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_f32(self, _v: f32) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_f64(self, _v: f64) -> Result<Self::Ok, Self::Error> { Ok(TestVal::U8(0)) }
            fn serialize_char(self, v: char) -> Result<Self::Ok, Self::Error> { Ok(TestVal::Str(v.to_string())) }
            fn serialize_bytes(self, _v: &[u8]) -> Result<Self::Ok, Self::Error> { unreachable!() }
            fn serialize_none(self) -> Result<Self::Ok, Self::Error> { Ok(TestVal::Bool(false)) }
            fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> { value.serialize(self) }
            fn serialize_unit(self) -> Result<Self::Ok, Self::Error> { Ok(TestVal::Bool(false)) }
            fn serialize_unit_struct(self, _name: &'static str) -> Result<Self::Ok, Self::Error> { Ok(TestVal::Bool(false)) }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _name: &'static str, value: &T) -> Result<Self::Ok, Self::Error> { value.serialize(self) }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _name: &'static str, _i: u32, _v: &'static str, value: &T) -> Result<Self::Ok, Self::Error> { value.serialize(self) }
            fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> { unreachable!() }
            fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> { unreachable!() }
            fn serialize_tuple_struct(self, _name: &'static str, _len: usize) -> Result<Self::SerializeTupleStruct, Self::Error> { unreachable!() }
            fn serialize_tuple_variant(self, _name: &'static str, _i: u32, _v: &'static str, _len: usize) -> Result<Self::SerializeTupleVariant, Self::Error> { unreachable!() }
            fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> { unreachable!() }
            fn serialize_struct_variant(self, _name: &'static str, _i: u32, _v: &'static str, _len: usize) -> Result<Self::SerializeStructVariant, Self::Error> { unreachable!() }
        }

        struct CaptureValStructSerializer(Vec<(&'static str, TestVal)>);
        impl SerializeStruct for CaptureValStructSerializer {
            type Ok = TestVal;
            type Error = DeError;
            fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<(), Self::Error> {
                let v = value.serialize(CaptureValSerializer)?;
                self.0.push((key, v));
                Ok(())
            }
            fn end(self) -> Result<Self::Ok, Self::Error> {
                Ok(TestVal::Map(self.0))
            }
        }

        impl SerializeStruct for CaptureStructSerializer {
            type Ok = Vec<(&'static str, TestVal)>;
            type Error = DeError;
            fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<(), Self::Error> {
                // Skip optional/fault scalar fields when testing minimal legacy layout
                if matches!(key, "logical_channel" | "enabled" | "silent" | "self_ack" | "mapping") {
                    let v = value.serialize(CaptureValSerializer)?;
                    self.0.push((key, v));
                }
                Ok(())
            }
            fn end(self) -> Result<Self::Ok, Self::Error> {
                Ok(self.0)
            }
        }

        // 1. Default has self_ack == false
        let def = CanChannelNodeConfig::default();
        assert!(!def.self_ack);

        // 2. Legacy serialized config WITHOUT `self_ack` deserializes with self_ack == false
        let legacy_fields = vec![
            ("logical_channel", TestVal::U8(1)),
            ("enabled", TestVal::Bool(true)),
            ("silent", TestVal::Bool(false)),
            (
                "mapping",
                TestVal::Map(vec![
                    ("driver_kind", TestVal::Str("virtual_vn1630".into())),
                    ("device_serial", TestVal::Str("VN1630-VIRT-0001".into())),
                    ("hardware_channel", TestVal::U8(1)),
                    ("is_virtual", TestVal::Bool(true)),
                ]),
            ),
        ];
        let legacy_cfg =
            CanChannelNodeConfig::deserialize(MapDeserializer::new(legacy_fields.into_iter()))
                .expect("legacy config without self_ack must deserialize");
        assert!(!legacy_cfg.self_ack);

        // 3. Config with self_ack == true round-trips cleanly
        let mut enabled_cfg = CanChannelNodeConfig::default();
        enabled_cfg.self_ack = true;
        let serialized = enabled_cfg.serialize(CaptureTopSerializer).unwrap();
        let round_tripped =
            CanChannelNodeConfig::deserialize(MapDeserializer::new(serialized.into_iter()))
                .expect("round-tripped config must deserialize");
        assert!(round_tripped.self_ack);
        assert_eq!(round_tripped.logical_channel, 1);
    }

    #[test]
    fn test_node_enabled_and_xcp_defaults() {
        let mut node = TopologyNode {
            id: "xcp1".into(),
            name: "XCP".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::XcpMaster(XcpMasterConfig::default()),
        };
        assert!(node.is_enabled());
        assert!(!XcpProtocolConfig::default().brs);
        node.set_enabled(false);
        assert!(!node.is_enabled());
        node.set_enabled(true);
        assert!(node.is_enabled());

        let mut bus_node = TopologyNode {
            id: "bus1".into(),
            name: "Bus".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CanBus(CanBusConfig::default()),
        };
        assert!(bus_node.is_enabled());
        bus_node.set_enabled(false);
        assert!(!bus_node.is_enabled());

        let mut cm_node = TopologyNode {
            id: "cm1".into(),
            name: "CM".into(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind: NodeKind::CustomModule(CustomModuleConfig::default()),
        };
        assert!(cm_node.is_enabled());
        cm_node.set_enabled(false);
        assert!(!cm_node.is_enabled());
    }

    #[test]
    fn test_script_runtime_serde_backward_compat_and_inference() {
        // Legacy JSON without `runtime` defaults to ScriptRuntime::Auto
        let legacy_py: ScriptNodeConfig = serde_json::from_value(serde_json::json!({
            "script_path": "nodes/bms.py",
            "enabled": true,
            "auto_start": true
        }))
        .expect("legacy script config without runtime must deserialize");
        assert_eq!(legacy_py.runtime, ScriptRuntime::Auto);
        assert_eq!(legacy_py.effective_runtime(), ScriptRuntime::Python);
        assert!(!legacy_py.is_rhai());

        // Auto infers Rhai for .rhai extension (case-insensitive + whitespace)
        let auto_rhai: ScriptNodeConfig = serde_json::from_value(serde_json::json!({
            "script_path": "  nodes/rt_ecu.RHAI  "
        }))
        .unwrap();
        assert_eq!(auto_rhai.runtime, ScriptRuntime::Auto);
        assert_eq!(auto_rhai.effective_runtime(), ScriptRuntime::Rhai);
        assert!(auto_rhai.is_rhai());

        // Explicit overrides take precedence over file extension
        let explicit_rhai: ScriptNodeConfig = serde_json::from_value(serde_json::json!({
            "script_path": "nodes/custom.txt",
            "runtime": "rhai"
        }))
        .unwrap();
        assert_eq!(explicit_rhai.runtime, ScriptRuntime::Rhai);
        assert_eq!(explicit_rhai.effective_runtime(), ScriptRuntime::Rhai);
        assert!(explicit_rhai.is_rhai());

        let explicit_py: ScriptNodeConfig = serde_json::from_value(serde_json::json!({
            "script_path": "nodes/misnamed.rhai",
            "runtime": "python"
        }))
        .unwrap();
        assert_eq!(explicit_py.runtime, ScriptRuntime::Python);
        assert_eq!(explicit_py.effective_runtime(), ScriptRuntime::Python);
        assert!(!explicit_py.is_rhai());

        // Round-trip snake_case serialization
        let serialized = serde_json::to_value(&explicit_rhai).unwrap();
        assert_eq!(serialized["runtime"], "rhai");
        let round_trip: ScriptNodeConfig = serde_json::from_value(serialized).unwrap();
        assert_eq!(round_trip.runtime, ScriptRuntime::Rhai);
    }

    #[test]
    fn test_legacy_virtual_hardware_and_report_theme_backward_compat() {
        // 1. Legacy virtual_vn1630 + VN1630-VIRT-0001 normalizes to CanxVirtual + CANX-VIRT-0001
        let legacy_mapping: ChannelMappingTarget = serde_json::from_value(serde_json::json!({
            "driver_kind": "virtual_vn1630",
            "device_serial": "VN1630-VIRT-0001",
            "hardware_channel": 2,
            "is_virtual": true
        }))
        .expect("legacy virtual mapping must deserialize");
        assert_eq!(legacy_mapping.driver_kind, HardwareKind::CanxVirtual);
        assert_eq!(legacy_mapping.device_serial, CANX_VIRTUAL_SERIAL);
        assert_eq!(legacy_mapping.hardware_channel, 2);
        assert!(legacy_mapping.is_virtual);

        let reserialized = serde_json::to_value(&legacy_mapping).unwrap();
        assert_eq!(reserialized["driver_kind"], "canx_virtual");
        assert_eq!(reserialized["device_serial"], CANX_VIRTUAL_SERIAL);

        // 2. Physical Vector XL hardware mapping remains untouched
        let real_hw: ChannelMappingTarget = serde_json::from_value(serde_json::json!({
            "driver_kind": "vector_vn1630",
            "device_serial": "SN-123456",
            "hardware_channel": 1,
            "is_virtual": false
        }))
        .expect("real hardware mapping must deserialize");
        assert_eq!(real_hw.driver_kind, HardwareKind::VectorVn1630);
        assert_eq!(real_hw.device_serial, "SN-123456");
        assert!(!real_hw.is_virtual);

        // 3. Default ChannelMappingTarget uses CanxVirtual + CANX-VIRT-0001
        let def_mapping = ChannelMappingTarget::default();
        assert_eq!(def_mapping.driver_kind, HardwareKind::CanxVirtual);
        assert_eq!(def_mapping.device_serial, CANX_VIRTUAL_SERIAL);
        assert!(def_mapping.is_virtual);

        // 4. Legacy report themes ("canoe_classic", "canoe_compact", empty) normalize cleanly
        let classic: TestReportConfig =
            serde_json::from_value(serde_json::json!({ "theme": "canoe_classic" })).unwrap();
        assert_eq!(classic.theme, "industrial_classic");

        let compact: TestReportConfig =
            serde_json::from_value(serde_json::json!({ "theme": "canoe_compact" })).unwrap();
        assert_eq!(compact.theme, "industrial_compact");

        let empty_theme: TestReportConfig =
            serde_json::from_value(serde_json::json!({ "theme": "" })).unwrap();
        assert_eq!(empty_theme.theme, "industrial_classic");

        let omitted_theme: TestReportConfig = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(omitted_theme.theme, "industrial_classic");

        let modern: TestReportConfig =
            serde_json::from_value(serde_json::json!({ "theme": "modern_light" })).unwrap();
        assert_eq!(modern.theme, "modern_light");
    }
}

fn find_port<'a>(
    cfg: &'a CustomModuleConfig,
    handle: Option<&str>,
    want_can: bool,
) -> Option<&'a ModulePort> {
    if let Some(h) = handle {
        if !h.is_empty() && !h.starts_with("bus-snap-") {
            if let Some(p) = cfg.ports.iter().find(|p| p.id == h || p.name == h) {
                if want_can == (p.kind == PortKind::CanBus) {
                    return Some(p);
                }
                return None;
            }
        }
    }
    cfg.ports
        .iter()
        .find(|p| want_can == (p.kind == PortKind::CanBus))
}
