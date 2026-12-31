export type MeasurementState = "idle" | "running" | "paused";
export type BusMode = "live" | "replay";
export type HardwareKind =
  | "canx_virtual"
  | "virtual_vn1630" // legacy read compatibility
  | "vector_vn1630"
  | "pcan"
  | "zlg_can"
  | "kvaser"
  | "generic_can";

export interface ChannelMappingTarget {
  driver_kind: HardwareKind;
  device_serial: string;
  hardware_channel: number;
  is_virtual: boolean;
}

export interface CanChannelNodeConfig {
  logical_channel: number;
  enabled: boolean;
  silent: boolean;
  self_ack?: boolean;
  mapping: ChannelMappingTarget;
  virtual_loopback_to?: number | null;
  fault_drop_rate_pct: number;
  fault_latency_us: number;
  fault_bus_off: boolean;
}

export interface CanBusConfig {
  mode: BusMode;
  enabled?: boolean;
  is_fd: boolean;
  bitrate: number;
  data_bitrate: number;
  sample_point: number;
  data_sample_point: number;
  sjw: number;
  termination_resistor: boolean;
  length?: number;
  dbc_files: string[];
  cdd_files: string[];
}

export interface TestReportConfig {
  theme:
    | "industrial_classic"
    | "industrial_compact"
    | "modern_light"
    | "canoe_classic" // legacy read compatibility
    | "canoe_compact"; // legacy read compatibility
  language: "en" | "zh";
  report_title?: string | null;
  logo_path?: string | null;
  header_text?: string | null;
  footer_text?: string | null;
  custom_css_path?: string | null;
  custom_template_path?: string | null;
  include_environment_info: boolean;
  embed_images: boolean;
  auto_capture_trace_on_fail: boolean;
  auto_capture_trace_count: number;
  auto_save_enabled: boolean;
  auto_save_dir?: string | null;
  auto_save_formats: string[];
  default_sut_info: [string, string][];
  default_engineer_info: [string, string][];
  default_setup_info: [string, string][];
}

export type ScriptRuntime = "auto" | "python" | "rhai";

export interface ScriptNodeConfig {
  script_path: string;
  enabled: boolean;
  auto_start: boolean;
  runtime?: ScriptRuntime;
  args?: Record<string, string>;
  disabled_case_ids?: string[];
  stop_on_fail?: boolean;
  report_config?: TestReportConfig;
}

export interface TraceNodeConfig {
  enabled?: boolean;
  max_entries: number;
  display_mode: "chronological" | "fixed";
  auto_record_path?: string | null;
}

export interface ScopeSignalBinding {
  key: string;
  label: string;
  color: string;
  visible: boolean;
  unit: string;
}

export interface ScopeNodeConfig {
  enabled?: boolean;
  time_window_sec: number;
  signals: ScopeSignalBinding[];
  layout_mode?: "separate" | "overlay" | null;
  show_points?: boolean | null;
}

export interface DbcSignalSummary {
  name: string;
  unit: string;
  min: number;
  max: number;
  factor: number;
  offset: number;
  value_table?: Record<string, string>;
}

export interface DbcMessageSummary {
  id: number;
  id_hex: string;
  name: string;
  dlc: number;
  is_fd: boolean;
  cycle_time_ms?: number | null;
  signals: DbcSignalSummary[];
}

export interface BusDbcFileInfo {
  path: string;
  file_name: string;
  resolved_path: string;
  loaded: boolean;
  error?: string | null;
  node_count: number;
  message_count: number;
  signal_count: number;
  bus_type?: string | null;
  version: string;
}

export type DbcByteOrder = "intel" | "motorola";
export type DbcValueType = "unsigned" | "signed" | "ieee_float" | "ieee_double";

export interface DbcDetailSignal {
  name: string;
  start_bit: number;
  length: number;
  byte_order: DbcByteOrder;
  is_signed: boolean;
  value_type: DbcValueType;
  factor: number;
  offset: number;
  min: number;
  max: number;
  initial_raw_value?: number | null;
  initial_value: number;
  unit: string;
  multiplexer: "plain" | "multiplexor" | { multiplexed: number };
  multiplexer_label: string;
  signal_group?: string | null;
  receivers: string[];
  value_table: Record<string, string>;
  comment: string;
}

export interface DbcDetailMessage {
  id: number;
  id_hex: string;
  is_extended: boolean;
  name: string;
  dlc: number;
  transmitter: string;
  transmitters: string[];
  is_fd: boolean;
  cycle_time_ms?: number | null;
  send_type?: string | null;
  comment: string;
  signals: DbcDetailSignal[];
}

export interface DbcDetailResponse {
  bus_id?: string | null;
  bus_name: string;
  dbc_path?: string | null;
  resolved_path: string;
  file_name: string;
  mounted_files: string[];
  version: string;
  bus_type?: string | null;
  baudrate?: number | null;
  comment: string;
  nodes: string[];
  node_comments: Record<string, string>;
  messages: DbcDetailMessage[];
}

export interface LogReplayConfig {
  enabled?: boolean;
  log_path: string;
  speed: number;
  loop_playback: boolean;
  id_whitelist?: number[];
  id_blacklist?: number[];
}

export type PortDirection = "input" | "output" | "in_out";
export type PortKind = "can_bus" | "signal" | "event" | "json";
export type PortSide = "left" | "right" | "top" | "bottom";

export interface ModulePort {
  id: string;
  name: string;
  direction: PortDirection;
  kind: PortKind;
  side: PortSide;
  unit: string;
  read_only: boolean;
}

export type CustomUiMode = "panel" | "html";

export type PanelWidgetKind =
  | "button"
  | "toggle"
  | "slider"
  | "number_input"
  | "value_display"
  | "led"
  | "gauge"
  | "label"
  | "log_box";

export type PanelBindingKind = "none" | "port_out" | "port_in" | "sys_var" | "can_signal";

export interface PanelWidget {
  id: string;
  kind: PanelWidgetKind;
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
  binding_kind: PanelBindingKind;
  binding_target: string;
  min: number;
  max: number;
  step: number;
  unit: string;
  on_value: string;
  off_value: string;
  color: string;
}

export interface CustomModuleConfig {
  enabled?: boolean;
  module_dir: string;
  description: string;
  ui_mode: CustomUiMode;
  enable_python: boolean;
  script_path: string;
  html_path: string;
  ports: ModulePort[];
  panel_widgets: PanelWidget[];
}

export interface CustomModuleEvent {
  kind: "port_rx" | "port_tx" | "ui_state";
  node_id: string;
  port?: string | null;
  value: unknown;
  timestamp_us: number;
}

export interface CustomRuntimeSnapshot {
  node_id: string;
  connected_buses: string[];
  ports: Record<string, unknown>;
  ui_state: unknown;
  can_signals: Record<string, number>;
}

export interface ExternalCustomModuleCandidate {
  id: string;
  name: string;
  description: string;
  ui_mode: CustomUiMode;
  enable_python: boolean;
  port_count: number;
  widget_count: number;
  source_module_dir: string;
  config: CustomModuleConfig;
}

export interface ImportCustomModuleResult {
  project: CanxProject;
  imported_node: TopologyNode;
  original_id: string;
  original_name: string;
  id_renamed: boolean;
  name_renamed: boolean;
}

export type TopologyNode =
  | { id: string; name: string; position: { x: number; y: number }; kind: "can_channel"; config: CanChannelNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "can_bus"; config: CanBusConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "ecu_node"; config: ScriptNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "automation_script"; config: ScriptNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "trace"; config: TraceNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "oscilloscope"; config: ScopeNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "log_replay"; config: LogReplayConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "custom_module"; config: CustomModuleConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "xcp_master"; config: XcpMasterConfig };

export interface TopologyEdge {
  id: string;
  source: string;
  source_handle?: string | null;
  target: string;
  target_handle?: string | null;
  bus_tap_ratio?: number | null;
}

export interface IdeSettings {
  preferred_ide: "vscode" | "pycharm" | "custom";
  custom_command?: string | null;
  python_executable?: string | null;
}

export interface CanxProject {
  name: string;
  version: string;
  description: string;
  ide: IdeSettings;
  nodes: TopologyNode[];
  edges: TopologyEdge[];
  module_ui_states?: Record<string, unknown>;
}

export interface RecentProjectEntry {
  name: string;
  path: string;
  last_opened_ms: number;
}

export interface WorkspaceInfo {
  project_root: string;
  project: CanxProject;
  dirty: boolean;
  recent_projects: RecentProjectEntry[];
  state: MeasurementState;
  mcp_url: string;
  safe_mode_unlocked: boolean;
}

export interface CanFrame {
  timestamp_us: number;
  hw_timestamp_ns?: number | null;
  bus_id: string;
  channel: number;
  id: number;
  is_extended: boolean;
  is_fd: boolean;
  brs: boolean;
  esi: boolean;
  is_rtr: boolean;
  is_error: boolean;
  dlc: number;
  data: number[];
  direction: "rx" | "tx" | "replay";
  source: string;
}

export interface DecodedSignal {
  name: string;
  raw_value: number;
  physical_value: number;
  unit: string;
  value_label?: string | null;
}

export interface TraceEntry {
  seq: number;
  frame: CanFrame;
  message_name?: string | null;
  signals: DecodedSignal[];
}

export interface FixedTraceRow {
  entry: TraceEntry;
  count: number;
  delta_us: number;
  changed_byte_indices: number[];
}

export interface SignalStatRow {
  name: string;
  unit: string;
  count: number;
  min: number;
  max: number;
  avg: number;
  last: number;
}

export interface TraceStatRow {
  bus_id: string;
  channel: number;
  id: number;
  is_extended: boolean;
  is_fd: boolean;
  is_error?: boolean;
  message_name?: string | null;
  count: number;
  delta_count: number;
  min_delta_us?: number | null;
  max_delta_us?: number | null;
  avg_delta_us?: number | null;
  last_delta_us?: number | null;
  first_timestamp_us: number;
  last_timestamp_us: number;
  signals: SignalStatRow[];
}

export interface TracePage {
  total: number;
  entries: TraceEntry[];
}

export interface ScopePoint {
  t_sec: number;
  value: number;
}

export interface ScopeSeriesWindow {
  key: string;
  points: ScopePoint[];
  latest?: number | null;
  min_t_sec?: number | null;
  max_t_sec?: number | null;
  total_points?: number;
  downsampled?: boolean;
}

export type SysVarValue =
  | { type: "int"; value: number }
  | { type: "float"; value: number }
  | { type: "bool"; value: boolean }
  | { type: "string"; value: string }
  | { type: "bytes"; value: number[] }
  | { type: "struct"; value: Record<string, SysVarValue> };

export interface SysVarFieldDef {
  name: string;
  unit: string;
  description: string;
  min?: number | null;
  max?: number | null;
}

export interface SysVarDef {
  name: string;
  group?: string;
  value: SysVarValue;
  initial_value: SysVarValue;
  unit: string;
  description: string;
  min?: number | null;
  max?: number | null;
  fields?: SysVarFieldDef[];
}

export interface ChannelCapability {
  channel_index: number;
  label: string;
  supports_can: boolean;
  supports_can_fd: boolean;
  max_bitrate: number;
  max_data_bitrate: number;
}

export interface DetectedDevice {
  kind: HardwareKind;
  model: string;
  serial: string;
  is_virtual: boolean;
  driver_version: string;
  channels: ChannelCapability[];
}

export interface VectorXlDiagnostics {
  driver_loaded: boolean;
  dll_path?: string | null;
  dll_version?: string | null;
  real_device_count: number;
  total_xl_channels: number;
  custom_dll_path?: string | null;
  error?: string | null;
  tried_paths: string[];
}

export interface HardwareScanResult {
  devices: DetectedDevice[];
  vector_xl: VectorXlDiagnostics;
}

export interface ChannelRuntimeStats {
  channel_index: number;
  active: boolean;
  bus_off: boolean;
  tx_count: number;
  rx_count: number;
  error_count: number;
  bus_load_pct: number;
}

export interface ReplayStatusEvent {
  node_id: string;
  bus_id: string;
  state: "stopped" | "playing" | "paused";
  current_us: number;
  duration_us: number;
  total_frames: number;
  current_index: number;
  speed: number;
  loop_playback: boolean;
  log_path: string;
}

export interface NodeLogEvent {
  timestamp_us: number;
  node_id: string;
  level: string;
  message: string;
}

export type TestCaseVerdict =
  | "not_run"
  | "running"
  | "passed"
  | "failed"
  | "skipped"
  | "aborted";

export type TestNodeKind = "group" | "case";

export interface ReportKeyValue {
  key: string;
  value: string;
}

export interface ReportExternalRef {
  title: string;
  url: string;
  description?: string;
}

export interface ReportRequirement {
  id: string;
  title?: string;
  url?: string | null;
}

export interface ReportCheckRow {
  name: string;
  expected: string;
  actual: string;
  tolerance?: string | null;
  unit?: string;
  verdict: string;
}

export interface ReportChartSeries {
  name: string;
  unit?: string;
  color?: string | null;
  points: [number, number][];
}

export interface ReportChartThreshold {
  value: number;
  label?: string;
  color?: string | null;
}

export interface ReportTraceFrameRow {
  timestamp_sec: number;
  bus_id: string;
  channel: number;
  id: number;
  is_extended: boolean;
  is_fd: boolean;
  direction: string;
  dlc: number;
  data_hex: string;
  message_name?: string | null;
  signals_summary?: string;
}

export type ReportBlock =
  | {
      kind: "table";
      title: string;
      headers: string[];
      rows: string[][];
      cell_styles?: Record<string, string>;
      status?: string | null;
    }
  | { kind: "kv_table"; title: string; items: ReportKeyValue[] }
  | { kind: "check_table"; title: string; rows: ReportCheckRow[] }
  | {
      kind: "image";
      caption: string;
      path?: string | null;
      data_uri?: string | null;
      width?: string | null;
      height?: string | null;
    }
  | {
      kind: "chart";
      title: string;
      x_label?: string;
      y_label?: string;
      series: ReportChartSeries[];
      thresholds?: ReportChartThreshold[];
    }
  | { kind: "trace_snippet"; title: string; frames: ReportTraceFrameRow[] }
  | { kind: "hex_dump"; title: string; data: number[]; annotation?: string }
  | { kind: "code"; title: string; content: string; lang?: string }
  | { kind: "comment"; text: string }
  | { kind: "external_ref"; title: string; url: string; description?: string }
  | { kind: "html"; title?: string; html: string };

export interface TestReportMetadata {
  title?: string | null;
  sut_info?: ReportKeyValue[];
  engineer_info?: ReportKeyValue[];
  setup_info?: ReportKeyValue[];
  external_refs?: ReportExternalRef[];
  environment_info?: ReportKeyValue[];
}

export interface SavedReportEntry {
  file_name: string;
  path: string;
  format: string;
  size_bytes: number;
  modified_ms: number;
}

export interface TestTreeNode {
  id: string;
  name: string;
  kind: TestNodeKind;
  description?: string;
  timeout_sec?: number | null;
  req_ids?: string[];
  tags?: string[];
  children: TestTreeNode[];
}

export interface TestSuiteDiscovery {
  node_id: string;
  script_path: string;
  suite_name: string;
  is_legacy_single: boolean;
  tree: TestTreeNode[];
  total_cases: number;
  error?: string | null;
}

export interface TestStepEvent {
  timestamp_ms: number;
  elapsed_ms: number;
  case_id: string;
  case_name: string;
  level: string;
  message: string;
  detail?: string | null;
  ident?: string | null;
  phase?: string | null;
  indent?: number;
  block?: ReportBlock | null;
}

export interface TestCaseRuntime {
  case_id: string;
  name: string;
  group_path: string[];
  verdict: TestCaseVerdict;
  runtime_ms: number;
  summary: string;
  error?: string | null;
  started_at_ms?: number | null;
  finished_at_ms?: number | null;
  description?: string;
  req_ids?: string[];
  tags?: string[];
  requirements?: ReportRequirement[];
  comments?: string[];
}

export type TestRunStatus =
  | "idle"
  | "running"
  | "paused"
  | "completed"
  | "stopped"
  | "error";

export interface TestRunSnapshot {
  node_id: string;
  run_id?: string | null;
  suite_name: string;
  script_path: string;
  status: TestRunStatus;
  stop_on_fail: boolean;
  total_selected: number;
  executed_count: number;
  passed_count: number;
  failed_count: number;
  aborted_count: number;
  skipped_count: number;
  current_case_id?: string | null;
  started_at_ms?: number | null;
  finished_at_ms?: number | null;
  elapsed_ms: number;
  summary: string;
  cases: Record<string, TestCaseRuntime>;
  steps: TestStepEvent[];
  tree?: TestTreeNode[];
  report_meta?: TestReportMetadata;
  last_saved_reports?: string[];
}

export interface AutomationResult {
  run_id: string;
  node_id: string;
  passed: boolean;
  summary: string;
  stopped?: boolean;
  total_cases?: number;
  passed_count?: number;
  failed_count?: number;
  aborted_count?: number;
  runtime_ms?: number;
  cases?: TestCaseRuntime[];
}

// =========================================================================
// XCP Calibration & Experiment Panel Types
// =========================================================================

export type XcpByteOrder = "intel" | "motorola";
export type XcpAcquisitionMode = "auto" | "daq" | "polling";
export type XcpCompareMode = "panel_vars" | "full_segment" | "hybrid";
export type XcpSubWindowKind = "measure" | "calibration" | "oscilloscope";
export type XcpSymbolKind = "measurement" | "characteristic";
export type XcpConnectionState = "disconnected" | "connecting" | "connected" | "measuring" | "error";
export type XcpConsistencyState = "unknown" | "consistent" | "mismatch";

export interface XcpProtocolConfig {
  master_can_id: number;
  slave_can_id: number;
  broadcast_can_id?: number | null;
  is_extended: boolean;
  is_fd: boolean;
  brs?: boolean;
  max_dlc_required: boolean;
  max_cto: number;
  max_dto: number;
  byte_order: XcpByteOrder;
  addr_granularity: number;
  timeout_ms: number;
  max_retries: number;
  acquisition_mode: XcpAcquisitionMode;
  polling_period_ms: number;
  default_event_channel: number;
  timestamp_bytes: number;
  cal_segment: number;
  wp_page: number;
  rp_page: number;
  compare_mode: XcpCompareMode;
  auto_unlock_on_connect: boolean;
  auto_check_consistency_on_connect: boolean;
}

export interface XcpWindowItem {
  symbol: string;
  acq_mode?: XcpAcquisitionMode | null;
  event_channel?: number | null;
  prescaler?: number | null;
  polling_period_ms?: number | null;
  color?: string | null;
  visible: boolean;
  show_slider: boolean;
  format?: string | null;
}

export interface XcpScopeWindowOptions {
  time_window_sec: number;
  layout_mode?: "separate" | "overlay" | null;
  show_points: boolean;
}

export interface XcpSubWindowConfig {
  id: string;
  kind: XcpSubWindowKind;
  title: string;
  x: number;
  y: number;
  w: number;
  h: number;
  z_index: number;
  minimized: boolean;
  items: XcpWindowItem[];
  scope_options?: XcpScopeWindowOptions | null;
}

export interface XcpExperimentPanelConfig {
  windows: XcpSubWindowConfig[];
  grid_snap: boolean;
}

export interface XcpSysVarBinding {
  symbol_name: string;
  symbol_kind: XcpSymbolKind;
  sysvar_name: string;
  group: string;
}

export interface XcpRecordingConfig {
  output_dir: string;
  file_prefix: string;
}

export interface XcpMasterConfig {
  enabled?: boolean;
  a2l_path: string;
  hex_path: string;
  seed_key_dll_path: string;
  selected_variant_index?: number | null;
  selected_variant_name?: string | null;
  protocol: XcpProtocolConfig;
  panel: XcpExperimentPanelConfig;
  sysvar_bindings: XcpSysVarBinding[];
  recording: XcpRecordingConfig;
}

export interface DaqEventChannel {
  channel: number;
  name: string;
  short_name: string;
  time_cycle: number;
  time_unit: number;
  max_daq_list: number;
  period_ms: number;
}

export interface A2lXcpParams {
  master_can_id?: number | null;
  slave_can_id?: number | null;
  broadcast_can_id?: number | null;
  is_extended: boolean;
  is_fd: boolean;
  max_dlc_required: boolean;
  max_cto?: number | null;
  max_dto?: number | null;
  byte_order?: XcpByteOrder | null;
  addr_granularity?: number | null;
  events: DaqEventChannel[];
}

export interface A2lMemorySegment {
  name: string;
  description: string;
  prg_type: string;
  memory_type: string;
  address: number;
  size: number;
}

export interface XcpCanVariant {
  index: number;
  name: string;
  is_fd: boolean;
  brs: boolean;
  master_can_id: number;
  master_is_extended: boolean;
  slave_can_id: number;
  slave_is_extended: boolean;
  broadcast_can_id?: number | null;
  max_cto: number;
  max_dto: number;
  max_dlc?: number | null;
  max_dlc_required: boolean;
  baudrate_hz?: number | null;
  sample_point_pct?: number | null;
  data_baudrate_hz?: number | null;
  data_sample_point_pct?: number | null;
}

export interface A2lSummary {
  source_path: string;
  project_name: string;
  module_name: string;
  epk?: string | null;
  byte_order: XcpByteOrder;
  measurement_count: number;
  characteristic_count: number;
  axis_pts_count: number;
  memory_segments: A2lMemorySegment[];
  xcp_params?: A2lXcpParams | null;
  can_variants?: XcpCanVariant[];
  groups: string[];
}

export interface A2lSymbolSummary {
  name: string;
  kind: "measurement" | "characteristic";
  char_type?: "VALUE" | "VAL_BLK" | "CURVE" | "MAP" | "CUBOID" | "ASCII" | null;
  datatype?: string | null;
  address_hex: string;
  unit: string;
  lower_limit: number;
  upper_limit: number;
  description: string;
  groups: string[];
  enum_options?: Record<string, string> | null;
  read_only: boolean;
  default_event_channel?: number | null;
}

export interface SeedKeyDllInfo {
  path: string;
  arch: "x64" | "x86";
  export_symbol: string;
  available_privileges?: number | null;
  valid: boolean;
  error?: string | null;
}

export interface XcpCalDiffEntry {
  symbol: string;
  address_hex: string;
  hex_value: string;
  ecu_value: string;
  byte_len: number;
}

export interface XcpLoadStats {
  tx_fps: number;
  rx_fps: number;
  dto_fps: number;
  bytes_per_sec: number;
  bus_load_pct: number;
  daq_lists_active: number;
  odt_allocated: number;
  odt_entries_allocated: number;
  odt_max_capacity: number;
  dto_overrun_count: number;
  cto_rtt_ms: number;
  total_tx_frames: number;
  total_rx_frames: number;
}

export interface XcpRecordingStatus {
  active: boolean;
  file_path: string;
  channel_count: number;
  sample_count: number;
  bytes_written: number;
  elapsed_sec: number;
}

export interface XcpSlaveCaps {
  resource_cal_pag: boolean;
  resource_daq: boolean;
  resource_stim: boolean;
  resource_pgm: boolean;
  max_cto: number;
  max_dto: number;
  byte_order: XcpByteOrder;
  addr_granularity: number;
  protocol_version: number;
  transport_version: number;
  protected_resources: number;
  unlocked_resources: number;
}

export interface XcpSessionStatus {
  node_id: string;
  bus_id?: string | null;
  state: XcpConnectionState;
  active_page: "wp" | "rp";
  a2l?: A2lSummary | null;
  hex_loaded: boolean;
  hex_path: string;
  hex_bytes: number;
  hex_dirty: boolean;
  seed_key_dll?: SeedKeyDllInfo | null;
  slave_caps?: XcpSlaveCaps | null;
  consistency: XcpConsistencyState;
  calibration_locked: boolean;
  calibration_lock_reason?: string | null;
  diff_count: number;
  diffs: XcpCalDiffEntry[];
  load: XcpLoadStats;
  recording: XcpRecordingStatus;
  last_error?: string | null;
}

export interface XcpLiveValue {
  symbol: string;
  physical: number;
  raw: number;
  text?: string | null;
  unit: string;
  timestamp_us: number;
}

export type CharacteristicValue =
  | { kind: "scalar"; physical: number; raw: number; text?: string | null }
  | { kind: "array"; values: number[] }
  | { kind: "curve"; axis_x: number[]; values: number[]; axis_x_unit: string; axis_x_editable: boolean }
  | {
      kind: "map";
      axis_x: number[];
      axis_y: number[];
      values: number[][];
      axis_x_unit: string;
      axis_y_unit: string;
      axis_x_editable: boolean;
      axis_y_editable: boolean;
    }
  | { kind: "ascii"; text: string };

// =========================================================================
// Phase 1–3 Real-Time Engine (`canx-rt`) Types
// =========================================================================

export type E2eProfile =
  | "profile1"
  | "profile2"
  | "profile4"
  | "profile5"
  | "profile6"
  | "profile11"
  | "custom_crc";

export type E2eDataIdMode = "all16_bit" | "alternating" | "lower8_bit" | "nibble";

export interface E2eConfig {
  profile: E2eProfile;
  data_id?: number;
  data_id_list?: number[];
  data_id_mode?: E2eDataIdMode;
  crc_byte_offset?: number;
  counter_bit_offset?: number;
  counter_max?: number | null;
  custom_crc_algo?: string | null;
}

export type CyclicFault =
  | { kind: "none" }
  | { kind: "drop"; count?: number | null }
  | { kind: "stop" }
  | { kind: "bad_crc"; xor_mask?: number | null }
  | { kind: "freeze_counter" }
  | { kind: "jump_counter"; delta: number };

export type CyclicPayload =
  | { kind: "raw"; data: number[] }
  | { kind: "signals"; message: string; signals: Record<string, number> };

export interface CyclicTaskConfig {
  id?: string | null;
  owner_id: string;
  bus_id: string;
  can_id: number;
  is_extended?: boolean;
  is_fd?: boolean;
  brs?: boolean;
  period_us: number;
  payload: CyclicPayload;
  e2e?: E2eConfig | null;
  max_count?: number | null;
}

export interface CyclicTaskUpdate {
  data?: number[] | null;
  signals?: Record<string, number> | null;
  period_us?: number | null;
}

export interface CyclicTaskStats {
  id: string;
  owner_id: string;
  bus_id: string;
  can_id: number;
  is_extended: boolean;
  is_fd: boolean;
  period_us: number;
  paused: boolean;
  fault: CyclicFault;
  tx_count: number;
  dropped_count: number;
  error_count: number;
  last_tx_us: number | null;
  last_jitter_us: number;
  max_abs_jitter_us: number;
}

export interface ByteMaskMatch {
  offset: number;
  mask: number;
  value: number;
}

export type CompareOp = "eq" | "ne" | "gt" | "ge" | "lt" | "le";

export interface SignalPredicate {
  message?: string | null;
  signal: string;
  op: CompareOp;
  value: number;
}

export interface TriggerCondition {
  bus_id?: string | null;
  can_id?: number | null;
  id_mask?: number | null;
  byte_matches?: ByteMaskMatch[];
  signal_matches?: SignalPredicate[];
}

export type TriggerAction =
  | {
      kind: "send_frame";
      bus_id?: string | null;
      can_id: number;
      data: number[];
      is_extended?: boolean;
      is_fd?: boolean;
      brs?: boolean;
    }
  | {
      kind: "send_signal";
      bus_id?: string | null;
      message: string;
      signals: Record<string, number>;
    }
  | {
      kind: "set_sys_var";
      name: string;
      value: SysVarValue;
    }
  | {
      kind: "stop_cyclic_task";
      task_id: string;
    };

export interface TriggerRuleConfig {
  id?: string | null;
  owner_id: string;
  name?: string | null;
  condition: TriggerCondition;
  action: TriggerAction;
  delay_us?: number;
  one_shot?: boolean;
  cooldown_us?: number;
  enabled?: boolean;
}

export interface TriggerStats {
  id: string;
  owner_id: string;
  name?: string | null;
  hit_count: number;
  action_count: number;
  delay_us: number;
  one_shot: boolean;
  enabled: boolean;
  last_hit_us: number | null;
  last_exec_latency_us: number | null;
}

export interface CycleMonitorConfig {
  id?: string | null;
  owner_id: string;
  bus_id: string;
  can_id: number;
  expected_period_us: number;
  tolerance_pct?: number;
}

export interface CycleMonitorStats {
  id: string;
  owner_id: string;
  bus_id: string;
  can_id: number;
  expected_period_us: number;
  tolerance_pct: number;
  sample_count: number;
  delta_count: number;
  min_us?: number | null;
  max_us?: number | null;
  avg_us: number;
  jitter_us: number;
  peak_to_peak_jitter_us: number;
  violations: number;
  dropped_est: number;
  uses_hw_timestamp: boolean;
}

export interface LatencyMonitorConfig {
  id?: string | null;
  owner_id: string;
  req_bus_id: string;
  req_id: number;
  resp_bus_id: string;
  resp_id: number;
  timeout_us: number;
  req_byte_filter?: ByteMaskMatch | null;
  resp_byte_filter?: ByteMaskMatch | null;
}

export interface LatencyMonitorStats {
  id: string;
  owner_id: string;
  req_id: number;
  resp_id: number;
  timeout_us: number;
  sample_count: number;
  min_us?: number | null;
  max_us?: number | null;
  avg_us: number;
  p99_us?: number | null;
  timeouts: number;
}

export interface RhaiNodeStatus {
  node_id: string;
  name?: string | null;
  script_path: string;
  bus_ids?: string[];
  active_timers?: number;
  call_count?: number;
  op_count?: number;
  timer_count?: number;
  tripped: boolean;
  last_error?: string | null;
}

export interface IsoTpConfig {
  owner_id: string;
  bus_id: string;
  tx_id: number;
  rx_id: number;
  is_extended?: boolean;
  is_fd?: boolean;
  brs?: boolean;
  stmin_ms?: number;
  bs?: number;
  padding_byte?: number | null;
  n_bs_timeout_ms?: number;
  n_cr_timeout_ms?: number;
}

export interface IsoTpSessionStats {
  session_id: string;
  owner_id: string;
  bus_id: string;
  tx_id: number;
  rx_id: number;
  tx_pdus: number;
  rx_pdus: number;
  active: boolean;
}

export interface RtCleanupReport {
  owner_id: string;
  cyclic_removed: number;
  triggers_removed: number;
  monitors_removed: number;
  isotp_removed: number;
  rhai_removed: number;
}

export interface RtStatusSnapshot {
  running: boolean;
  timer_thread_active: boolean;
  timer_wakeup_count: number;
  cyclic_tasks: CyclicTaskStats[];
  triggers: TriggerStats[];
  cycle_monitors: CycleMonitorStats[];
  latency_monitors: LatencyMonitorStats[];
  rhai_nodes: RhaiNodeStatus[];
  isotp_sessions: IsoTpSessionStats[];
}

export type RtCyclicTaskStats = CyclicTaskStats;
export type RtTriggerStats = TriggerStats;
export type RtCycleMonitorStats = CycleMonitorStats;
export type RtLatencyMonitorStats = LatencyMonitorStats;
export type RtRhaiNodeStatus = RhaiNodeStatus;
export type RtIsoTpStats = IsoTpSessionStats;
