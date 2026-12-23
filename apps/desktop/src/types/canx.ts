export type MeasurementState = "idle" | "running" | "paused";
export type BusMode = "live" | "replay";
export type HardwareKind =
  | "virtual_vn1630"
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

export interface ScriptNodeConfig {
  script_path: string;
  enabled: boolean;
  auto_start: boolean;
  args?: Record<string, string>;
  disabled_case_ids?: string[];
  stop_on_fail?: boolean;
}

export interface TraceNodeConfig {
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

export type TopologyNode =
  | { id: string; name: string; position: { x: number; y: number }; kind: "can_channel"; config: CanChannelNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "can_bus"; config: CanBusConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "ecu_node"; config: ScriptNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "automation_script"; config: ScriptNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "trace"; config: TraceNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "oscilloscope"; config: ScopeNodeConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "log_replay"; config: LogReplayConfig }
  | { id: string; name: string; position: { x: number; y: number }; kind: "custom_module"; config: CustomModuleConfig };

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

export interface TestTreeNode {
  id: string;
  name: string;
  kind: TestNodeKind;
  description?: string;
  timeout_sec?: number | null;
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
  elapsed_ms: number;
  summary: string;
  cases: Record<string, TestCaseRuntime>;
  steps: TestStepEvent[];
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
