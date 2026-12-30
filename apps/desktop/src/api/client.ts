import { invoke } from "@tauri-apps/api/core";
import type {
  A2lSummary,
  A2lSymbolSummary,
  AutomationResult,
  BusDbcFileInfo,
  CanxProject,
  ChannelRuntimeStats,
  CharacteristicValue,
  CustomRuntimeSnapshot,
  CycleMonitorConfig,
  CyclicFault,
  CyclicTaskConfig,
  CyclicTaskUpdate,
  DbcDetailResponse,
  DbcMessageSummary,
  DetectedDevice,
  ExternalCustomModuleCandidate,
  FixedTraceRow,
  HardwareScanResult,
  ImportCustomModuleResult,
  IsoTpConfig,
  LatencyMonitorConfig,
  MeasurementState,
  NodeLogEvent,
  RecentProjectEntry,
  ReplayStatusEvent,
  RtCleanupReport,
  RtStatusSnapshot,
  ScopeSeriesWindow,
  SeedKeyDllInfo,
  SysVarDef,
  SysVarValue,
  TestRunSnapshot,
  TestSuiteDiscovery,
  TopologyEdge,
  TopologyNode,
  TracePage,
  TraceStatRow,
  TriggerRuleConfig,
  WorkspaceInfo,
  XcpCompareMode,
  XcpExperimentPanelConfig,
  XcpLiveValue,
  XcpRecordingStatus,
  XcpSessionStatus,
  XcpSymbolKind,
  XcpSysVarBinding,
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
    category: "dbc" | "log" | "node" | "test" | "a2l" | "hex" | "dll" | "xcp",
    copyIntoProject = true
  ) =>
    invoke<string>("import_project_asset", {
      sourcePath,
      category,
      copyIntoProject,
    }),
  inspectExternalCustomModules: (sourcePath: string) =>
    invoke<ExternalCustomModuleCandidate[]>("inspect_external_custom_modules", {
      sourcePath,
    }),
  importCustomModule: (
    sourcePath: string,
    sourceModuleId?: string,
    x?: number,
    y?: number
  ) =>
    invoke<ImportCustomModuleResult>("import_custom_module", {
      sourcePath,
      sourceModuleId: sourceModuleId ?? null,
      x: x ?? null,
      y: y ?? null,
    }),
  upsertNode: (node: TopologyNode) => invoke<CanxProject>("upsert_node", { node }),
  deleteNode: (nodeId: string) => invoke<CanxProject>("delete_node", { nodeId }),
  deleteNodes: (nodeIds: string[]) => invoke<CanxProject>("delete_nodes", { nodeIds }),
  connectNodes: (edge: TopologyEdge) => invoke<CanxProject>("connect_nodes", { edge }),
  disconnectEdge: (edgeId: string) => invoke<CanxProject>("disconnect_edge", { edgeId }),
  moveNode: (nodeId: string, x: number, y: number) =>
    invoke<CanxProject>("move_node", { nodeId, x, y }),
  moveNodes: (moves: Array<{ id: string; x: number; y: number }>) =>
    invoke<void>("move_nodes", { moves }),
  setNodesEnabled: (ids: string[], enabled: boolean) =>
    invoke<void>("set_nodes_enabled", { ids, enabled }),
  getModuleUiState: (key: string) => invoke<unknown>("get_module_ui_state", { key }),
  setModuleUiState: (key: string, uiState: unknown) =>
    invoke<void>("set_module_ui_state", { key, uiState }),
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
  queryTraceStatistics: (busIds: string[]) =>
    invoke<TraceStatRow[]>("query_trace_statistics", { busIds }),
  resetTraceStatistics: (busId?: string) =>
    invoke<void>("reset_trace_statistics", { busId: busId ?? null }),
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
  listBusDbcFiles: (busId: string) =>
    invoke<BusDbcFileInfo[]>("list_bus_dbc_files", { busId }),
  reloadBusDbcs: (busId?: string) =>
    invoke<{ reloaded: boolean; buses?: unknown }>("reload_bus_dbcs", {
      busId: busId ?? null,
    }),
  inspectDbcDetail: (busId?: string, dbcPath?: string) =>
    invoke<DbcDetailResponse>("inspect_dbc_detail", {
      busId: busId ?? null,
      dbcPath: dbcPath ?? null,
    }),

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

  runAutomation: (
    nodeId: string,
    caseIds?: string[] | null,
    stopOnFail?: boolean | null
  ) =>
    invoke<AutomationResult>("run_automation", {
      nodeId,
      caseIds: caseIds ?? null,
      stopOnFail: stopOnFail ?? null,
    }),
  discoverTestSuite: (nodeId: string) =>
    invoke<TestSuiteDiscovery>("discover_test_suite", { nodeId }),
  getTestRunSnapshot: (nodeId: string) =>
    invoke<TestRunSnapshot | null>("get_test_run_snapshot", { nodeId }),
  resetTestRun: (nodeId: string) =>
    invoke<TestRunSnapshot>("reset_test_run", { nodeId }),
  startAutomationSuite: (
    nodeId: string,
    caseIds?: string[] | null,
    stopOnFail?: boolean | null
  ) =>
    invoke<string>("start_automation_suite", {
      nodeId,
      caseIds: caseIds ?? null,
      stopOnFail: stopOnFail ?? null,
    }),
  pauseAutomation: (nodeId: string) =>
    invoke<void>("pause_automation", { nodeId }),
  resumeAutomation: (nodeId: string) =>
    invoke<void>("resume_automation", { nodeId }),
  stopAutomation: (nodeId: string) =>
    invoke<void>("stop_automation", { nodeId }),
  exportTestReport: (
    nodeId: string,
    format: "html" | "json" | "junit_xml",
    outputPath: string
  ) => invoke<string>("export_test_report", { nodeId, format, outputPath }),
  listTestReports: (nodeId: string) =>
    invoke<Array<{
      file_name: string;
      path: string;
      format: string;
      size_bytes: number;
      modified_ms: number;
    }>>("list_test_reports", { nodeId }),
  openReportInBrowser: (path: string) =>
    invoke<void>("open_report_in_browser", { path }),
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

  // --- XCP Calibration & Experiment Panel APIs ---
  xcpLoadA2l: (nodeId: string, path: string, applyXcpParams = true) =>
    invoke<A2lSummary>("xcp_load_a2l", { nodeId, path, applyXcpParams }),
  xcpSelectA2lVariant: (nodeId: string, variantIndex: number) =>
    invoke<XcpSessionStatus>("xcp_select_a2l_variant", { nodeId, variantIndex }),
  xcpLoadHex: (nodeId: string, path: string) =>
    invoke<XcpSessionStatus>("xcp_load_hex", { nodeId, path }),
  xcpSaveHex: (nodeId: string, path: string) =>
    invoke<number>("xcp_save_hex", { nodeId, path }),
  xcpInspectSeedkeyDll: (nodeId: string, path: string) =>
    invoke<SeedKeyDllInfo>("xcp_inspect_seedkey_dll", { nodeId, path }),
  xcpGetStatus: (nodeId: string) =>
    invoke<XcpSessionStatus>("xcp_get_status", { nodeId }),
  xcpListStatuses: () => invoke<XcpSessionStatus[]>("xcp_list_statuses"),
  xcpSearchSymbols: (
    nodeId: string,
    query: string,
    kind?: "all" | "measurement" | "characteristic",
    group?: string,
    offset = 0,
    limit = 100
  ) =>
    invoke<{ total: number; items: A2lSymbolSummary[] }>("xcp_search_symbols", {
      nodeId,
      query,
      kind: kind ?? null,
      group: group ?? null,
      offset,
      limit,
    }),
  xcpGetLiveValues: (nodeId: string, symbols?: string[]) =>
    invoke<XcpLiveValue[]>("xcp_get_live_values", {
      nodeId,
      symbols: symbols ?? null,
    }),
  xcpQueryScope: (
    nodeId: string,
    symbols: string[],
    tStart?: number,
    tEnd?: number,
    maxPoints = 600
  ) =>
    invoke<ScopeSeriesWindow[]>("xcp_query_scope", {
      nodeId,
      symbols,
      tStart: tStart ?? null,
      tEnd: tEnd ?? null,
      maxPoints,
    }),
  xcpConnect: (nodeId: string) => invoke<XcpSessionStatus>("xcp_connect", { nodeId }),
  xcpDisconnect: (nodeId: string) => invoke<XcpSessionStatus>("xcp_disconnect", { nodeId }),
  xcpUnlock: (nodeId: string, resource: number) =>
    invoke<XcpSessionStatus>("xcp_unlock", { nodeId, resource }),
  xcpSwitchPage: (nodeId: string, page: "wp" | "rp") =>
    invoke<XcpSessionStatus>("xcp_switch_page", { nodeId, page }),
  xcpStartDaq: (nodeId: string, symbols?: string[]) =>
    invoke<XcpSessionStatus>("xcp_start_daq", { nodeId, symbols: symbols ?? null }),
  xcpStopDaq: (nodeId: string) => invoke<XcpSessionStatus>("xcp_stop_daq", { nodeId }),
  xcpReadCharacteristic: (nodeId: string, symbol: string) =>
    invoke<CharacteristicValue>("xcp_read_characteristic", { nodeId, symbol }),
  xcpWriteCharacteristic: (nodeId: string, symbol: string, value: CharacteristicValue) =>
    invoke<CharacteristicValue>("xcp_write_characteristic", { nodeId, symbol, value }),
  xcpCheckConsistency: (nodeId: string, mode?: XcpCompareMode) =>
    invoke<XcpSessionStatus>("xcp_check_consistency", { nodeId, mode: mode ?? null }),
  xcpSyncHexToEcu: (nodeId: string) =>
    invoke<XcpSessionStatus>("xcp_sync_hex_to_ecu", { nodeId }),
  xcpSyncEcuToPanel: (nodeId: string) =>
    invoke<XcpSessionStatus>("xcp_sync_ecu_to_panel", { nodeId }),
  xcpRawCto: (nodeId: string, bytes: number[]) =>
    invoke<{ response: number[]; rtt_ms: number }>("xcp_raw_cto", { nodeId, bytes }),
  xcpStartRecording: (nodeId: string, outputPath?: string, symbols?: string[]) =>
    invoke<XcpRecordingStatus>("xcp_start_recording", {
      nodeId,
      outputPath: outputPath ?? null,
      symbols: symbols ?? null,
    }),
  xcpStopRecording: (nodeId: string) =>
    invoke<XcpRecordingStatus>("xcp_stop_recording", { nodeId }),
  xcpBindSysvar: (
    nodeId: string,
    symbol: string,
    symbolKind?: XcpSymbolKind,
    sysvarName?: string,
    group?: string
  ) =>
    invoke<XcpSysVarBinding>("xcp_bind_sysvar", {
      nodeId,
      symbol,
      symbolKind: symbolKind ?? null,
      sysvarName: sysvarName ?? null,
      group: group ?? null,
    }),
  xcpUnbindSysvar: (nodeId: string, symbol?: string, sysvarName?: string) =>
    invoke<string[]>("xcp_unbind_sysvar", {
      nodeId,
      symbol: symbol ?? null,
      sysvarName: sysvarName ?? null,
    }),
  xcpEditPanel: (nodeId: string, args: Record<string, unknown>) =>
    invoke<XcpExperimentPanelConfig>("xcp_edit_panel", { nodeId, args }),
  xcpExportConfig: (nodeId: string, outputPath: string) =>
    invoke<string>("xcp_export_config", { nodeId, outputPath }),
  xcpImportConfig: (nodeId: string, inputPath: string, mode: "replace" | "merge" = "replace") =>
    invoke<{ imported_windows: number; imported_sysvars: number; missing_symbols: string[] }>(
      "xcp_import_config",
      { nodeId, inputPath, mode }
    ),

  // --- Phase 1–3 Real-Time Engine (`canx-rt`) APIs ---
  rtGetStatus: () => invoke<RtStatusSnapshot>("rt_get_status"),
  rtStartCyclic: (config: CyclicTaskConfig) =>
    invoke<string>("rt_start_cyclic", { config }),
  rtUpdateCyclic: (taskId: string, update: CyclicTaskUpdate) =>
    invoke<void>("rt_update_cyclic", { taskId, update }),
  rtInjectCyclicFault: (taskId: string, fault: CyclicFault) =>
    invoke<void>("rt_inject_cyclic_fault", { taskId, fault }),
  rtPauseCyclic: (taskId: string) => invoke<void>("rt_pause_cyclic", { taskId }),
  rtResumeCyclic: (taskId: string) => invoke<void>("rt_resume_cyclic", { taskId }),
  rtStopCyclic: (taskId: string) => invoke<void>("rt_stop_cyclic", { taskId }),
  rtAddTrigger: (rule: TriggerRuleConfig) =>
    invoke<string>("rt_add_trigger", { rule }),
  rtRemoveTrigger: (triggerId: string) =>
    invoke<void>("rt_remove_trigger", { triggerId }),
  rtAddCycleMonitor: (config: CycleMonitorConfig) =>
    invoke<string>("rt_add_cycle_monitor", { config }),
  rtAddLatencyMonitor: (config: LatencyMonitorConfig) =>
    invoke<string>("rt_add_latency_monitor", { config }),
  rtRemoveMonitor: (monitorId: string) =>
    invoke<void>("rt_remove_monitor", { monitorId }),
  rtIsotpSend: (config: IsoTpConfig, data: number[]) =>
    invoke<void>("rt_isotp_send", { config, data }),
  rtIsotpRequest: (config: IsoTpConfig, data: number[], timeoutMs?: number) =>
    invoke<number[]>("rt_isotp_request", {
      config,
      data,
      timeoutMs: timeoutMs ?? null,
    }),
  rtCleanupOwner: (ownerId: string) =>
    invoke<RtCleanupReport>("rt_cleanup_owner", { ownerId }),
};
