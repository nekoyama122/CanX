import { invoke } from "@tauri-apps/api/core";
import type {
  AutomationResult,
  CanxProject,
  ChannelRuntimeStats,
  CustomRuntimeSnapshot,
  DbcMessageSummary,
  DetectedDevice,
  FixedTraceRow,
  HardwareScanResult,
  MeasurementState,
  NodeLogEvent,
  RecentProjectEntry,
  ReplayStatusEvent,
  ScopeSeriesWindow,
  SysVarDef,
  SysVarValue,
  TopologyEdge,
  TopologyNode,
  TracePage,
  WorkspaceInfo,
} from "../types/canx";

export const api = {
  openModuleWindow: (
    label: string,
    title: string,
    query: string,
    width?: number,
    height?: number
  ) =>
    invoke<void>("open_module_window", {
      label,
      title,
      query,
      width: width ?? null,
      height: height ?? null,
    }),

  getWorkspaceInfo: () => invoke<WorkspaceInfo>("get_workspace_info"),
  createProject: (parentDir: string, name: string, description: string, template: string) =>
    invoke<CanxProject>("create_project", { parentDir, name, description, template }),
  loadProjectDir: (dir: string) => invoke<CanxProject>("load_project_dir", { dir }),
  saveProject: (project: CanxProject) => invoke<void>("save_project", { project }),
  saveProjectDisk: () => invoke<void>("save_project_disk"),
  saveProjectAs: (targetDir: string, newName?: string) =>
    invoke<CanxProject>("save_project_as", { targetDir, newName: newName ?? null }),
  listRecentProjects: () => invoke<RecentProjectEntry[]>("list_recent_projects"),
  importProjectAsset: (
    sourcePath: string,
    category: "dbc" | "log" | "node" | "test",
    copyIntoProject = true
  ) =>
    invoke<string>("import_project_asset", {
      sourcePath,
      category,
      copyIntoProject,
    }),
  upsertNode: (node: TopologyNode) => invoke<CanxProject>("upsert_node", { node }),
  deleteNode: (nodeId: string) => invoke<CanxProject>("delete_node", { nodeId }),
  connectNodes: (edge: TopologyEdge) => invoke<CanxProject>("connect_nodes", { edge }),
  disconnectEdge: (edgeId: string) => invoke<CanxProject>("disconnect_edge", { edgeId }),
  moveNode: (nodeId: string, x: number, y: number) =>
    invoke<CanxProject>("move_node", { nodeId, x, y }),
  resizeBus: (nodeId: string, x: number, length: number) =>
    invoke<CanxProject>("resize_bus", { nodeId, x, length }),
  updateEdgeTap: (edgeId: string, busTapRatio: number | null) =>
    invoke<CanxProject>("update_edge_tap", { edgeId, busTapRatio }),

  startMeasurement: () => invoke<MeasurementState>("start_measurement"),
  stopMeasurement: () => invoke<MeasurementState>("stop_measurement"),

  listHardwareDevices: () => invoke<DetectedDevice[]>("list_hardware_devices"),
  scanHardwareDevices: () => invoke<HardwareScanResult>("scan_hardware_devices"),
  setVxlapiDllPath: (path: string | null) =>
    invoke<HardwareScanResult>("set_vxlapi_dll_path", { path }),
  getVirtualChannelStats: () => invoke<ChannelRuntimeStats[]>("get_virtual_channel_stats"),
  injectVirtualError: (hwChannel: number, busId: string) =>
    invoke<void>("inject_virtual_error", { hwChannel, busId }),

  sendManualFrame: (busId: string, id: number, data: number[], isExtended: boolean, isFd: boolean) =>
    invoke<void>("send_manual_frame", { busId, id, data, isExtended, isFd }),
  sendManualSignal: (busId: string, message: string, signals: Record<string, number>) =>
    invoke<void>("send_manual_signal", { busId, message, signals }),

  queryTrace: (query: {
    bus_ids?: string[];
    id_hex?: string;
    text?: string;
    limit?: number;
    offset?: number;
  }) => invoke<TracePage>("query_trace", { query }),
  queryTraceFixed: (busIds: string[]) => invoke<FixedTraceRow[]>("query_trace_fixed", { busIds }),
  clearTrace: (busId?: string) => invoke<void>("clear_trace", { busId: busId ?? null }),
  exportTraceAsc: (path: string, busId?: string) =>
    invoke<number>("export_trace_asc", { path, busId: busId ?? null }),

  queryScope: (keys: string[], tStart?: number, tEnd?: number, maxPoints = 600) =>
    invoke<ScopeSeriesWindow[]>("query_scope", {
      keys,
      tStart: tStart ?? null,
      tEnd: tEnd ?? null,
      maxPoints,
    }),
  listAvailableSignals: () => invoke<string[]>("list_available_signals"),
  getDbcSummary: (busId?: string) =>
    invoke<Record<string, DbcMessageSummary[]>>("get_dbc_summary", { busId: busId ?? null }),

  listSysvars: () => invoke<SysVarDef[]>("list_sysvars"),
  defineSysvar: (def: SysVarDef) => invoke<void>("define_sysvar", { def }),
  updateSysvarDef: (oldName: string, def: SysVarDef) =>
    invoke<void>("update_sysvar_def", { oldName, def }),
  resetSysvars: () => invoke<void>("reset_sysvars"),
  setSysvar: (name: string, value: SysVarValue) => invoke<void>("set_sysvar", { name, value }),
  removeSysvar: (name: string) => invoke<void>("remove_sysvar", { name }),

  controlReplay: (nodeId: string, action: string, value?: number) =>
    invoke<ReplayStatusEvent>("control_replay", { nodeId, action, value: value ?? null }),
  listReplayStatuses: () => invoke<ReplayStatusEvent[]>("list_replay_statuses"),

  runAutomation: (nodeId: string) => invoke<AutomationResult>("run_automation", { nodeId }),
  getNodeLogs: (limit = 200) => invoke<NodeLogEvent[]>("get_node_logs", { limit }),
  openInIde: (scriptPath: string) => invoke<string>("open_in_ide", { scriptPath }),
  setSafeModeUnlocked: (unlocked: boolean) =>
    invoke<void>("set_safe_mode_unlocked", { unlocked }),

  emitCustomPort: (nodeId: string, port: string, value: unknown) =>
    invoke<void>("emit_custom_port", { nodeId, port, value }),
  sendCustomUiAction: (nodeId: string, action: string, payload: unknown) =>
    invoke<void>("send_custom_ui_action", { nodeId, action, payload }),
  readCustomHtml: (nodeId: string) => invoke<string>("read_custom_html", { nodeId }),
  writeCustomHtml: (nodeId: string, content: string) =>
    invoke<void>("write_custom_html", { nodeId, content }),
  getCustomRuntime: (nodeId: string) =>
    invoke<CustomRuntimeSnapshot>("get_custom_runtime", { nodeId }),

  ptyCreate: (cols: number, rows: number, title?: string) =>
    invoke<{ id: string; title: string; alive: boolean }>("pty_create", {
      cols,
      rows,
      title: title ?? null,
    }),
  ptyList: () => invoke<Array<{ id: string; title: string; alive: boolean }>>("pty_list"),
  ptyHistory: (sessionId: string) => invoke<string>("pty_history", { sessionId }),
  ptyWrite: (sessionId: string, data: string) =>
    invoke<void>("pty_write", { sessionId, data }),
  ptyResize: (sessionId: string, cols: number, rows: number) =>
    invoke<void>("pty_resize", { sessionId, cols, rows }),
  ptyClose: (sessionId: string) => invoke<void>("pty_close", { sessionId }),
};
