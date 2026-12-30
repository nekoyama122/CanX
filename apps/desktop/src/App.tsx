import React, { Suspense, lazy, useEffect, useMemo, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Activity,
  Blocks,
  Bot,
  Cable,
  ChevronDown,
  Clock,
  Cpu,
  Disc3,
  FileCode2,
  FlaskConical,
  FolderOpen,
  FolderPlus,
  Gauge,
  ListTree,
  Lock,
  Play,
  Plus,
  Radio,
  Save,
  SaveAll,
  ScrollText,
  Square,
  Unlock,
  Variable,
  X,
} from "lucide-react";
import { ImportCustomModuleDialog } from "./components/panels/ImportCustomModuleDialog";
import { NewProjectDialog, SaveAsDialog } from "./components/panels/ProjectDialogs";
import { useCanxStore } from "./store/useCanxStore";
import type { TopologyNode } from "./types/canx";

const TopologyCanvas = lazy(() =>
  import("./components/canvas/TopologyCanvas").then((m) => ({ default: m.TopologyCanvas }))
);
const CanBusPanel = lazy(() =>
  import("./components/panels/CanBusPanel").then((m) => ({ default: m.CanBusPanel }))
);
const ChannelMappingPanel = lazy(() =>
  import("./components/panels/ChannelMappingPanel").then((m) => ({
    default: m.ChannelMappingPanel,
  }))
);
const CustomModulePanel = lazy(() =>
  import("./components/panels/CustomModulePanel").then((m) => ({ default: m.CustomModulePanel }))
);
const DbcViewerPanel = lazy(() =>
  import("./components/panels/DbcViewerPanel").then((m) => ({ default: m.DbcViewerPanel }))
);
const LogReplayPanel = lazy(() =>
  import("./components/panels/LogReplayPanel").then((m) => ({ default: m.LogReplayPanel }))
);
const LogsPanel = lazy(() =>
  import("./components/panels/LogsPanel").then((m) => ({ default: m.LogsPanel }))
);
const RtMonitorPanel = lazy(() =>
  import("./components/panels/RtMonitorPanel").then((m) => ({ default: m.RtMonitorPanel }))
);
const ScopePanel = lazy(() =>
  import("./components/panels/ScopePanel").then((m) => ({ default: m.ScopePanel }))
);
const SysVarPanel = lazy(() =>
  import("./components/panels/SysVarPanel").then((m) => ({ default: m.SysVarPanel }))
);
const TerminalPanel = lazy(() =>
  import("./components/panels/TerminalPanel").then((m) => ({ default: m.TerminalPanel }))
);
const TestModulePanel = lazy(() =>
  import("./components/panels/TestModulePanel").then((m) => ({ default: m.TestModulePanel }))
);
const TracePanel = lazy(() =>
  import("./components/panels/TracePanel").then((m) => ({ default: m.TracePanel }))
);
const XcpConfigPanel = lazy(() =>
  import("./components/panels/XcpConfigPanel").then((m) => ({ default: m.XcpConfigPanel }))
);
const XcpExperimentPanel = lazy(() =>
  import("./components/panels/XcpExperimentPanel").then((m) => ({ default: m.XcpExperimentPanel }))
);
const XcpSymbolPickerWindow = lazy(() =>
  import("./components/panels/XcpSymbolPickerModal").then((m) => ({
    default: m.XcpSymbolPickerWindow,
  }))
);

export const App: React.FC = () => {
  const params = useMemo(() => new URLSearchParams(window.location.search), []);
  const windowMode = params.get("window"); // null => main canvas workbench
  const windowNodeId = params.get("nodeId") ?? undefined;
  const windowBusId = params.get("busId") ?? undefined;
  const windowDbcPath = params.get("dbcPath") ?? undefined;
  const windowWinId = params.get("winId") ?? undefined;
  const windowKind = (params.get("kind") as "measurement" | "characteristic" | null) ?? "measurement";
  const windowWinTitle = params.get("winTitle") ?? undefined;

  const init = useCanxStore((s) => s.init);
  const refreshWindowData = useCanxStore((s) => s.refreshWindowData);
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const dirty = useCanxStore((s) => s.dirty);
  const recentProjects = useCanxStore((s) => s.recentProjects);
  const replays = useCanxStore((s) => s.replays);
  const openProject = useCanxStore((s) => s.openProject);
  const saveProjectToDisk = useCanxStore((s) => s.saveProjectToDisk);
  const measurementState = useCanxStore((s) => s.measurementState);
  const toggleMeasurement = useCanxStore((s) => s.toggleMeasurement);
  const terminalDock = useCanxStore((s) => s.terminalDock);
  const setTerminalDock = useCanxStore((s) => s.setTerminalDock);
  const rtDrawerOpen = useCanxStore((s) => s.rtDrawerOpen);
  const setRtDrawerOpen = useCanxStore((s) => s.setRtDrawerOpen);
  const openSysVarsWindow = useCanxStore((s) => s.openSysVarsWindow);
  const openLogsWindow = useCanxStore((s) => s.openLogsWindow);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const updateIdePreference = useCanxStore((s) => s.updateIdePreference);
  const safeModeUnlocked = useCanxStore((s) => s.safeModeUnlocked);
  const toggleSafeMode = useCanxStore((s) => s.toggleSafeMode);
  const mcpUrl = useCanxStore((s) => s.mcpUrl);
  const toasts = useCanxStore((s) => s.toasts);
  const pushToast = useCanxStore((s) => s.pushToast);
  const dismissToast = useCanxStore((s) => s.dismissToast);

  const [fileMenuOpen, setFileMenuOpen] = useState(false);
  const [addMenuOpen, setAddMenuOpen] = useState(false);
  const [showNewDialog, setShowNewDialog] = useState(false);
  const [showSaveAsDialog, setShowSaveAsDialog] = useState(false);
  const [showImportCustomDialog, setShowImportCustomDialog] = useState(false);
  const [termWidth, setTermWidth] = useState(400);
  const [termHeight, setTermHeight] = useState(260);
  const [rtDrawerHeight, setRtDrawerHeight] = useState(290);

  useEffect(() => {
    let cleanup: (() => void) | undefined;
    init().then((fn) => {
      cleanup = fn;
    });
    return () => {
      if (cleanup) cleanup();
    };
  }, [init]);

  // Scoped, visibility-gated per-window data refresh (replaces blanket 600ms×4 IPC heartbeat in every window)
  const anyReplayPlaying = useMemo(
    () => replays.some((r) => r.state === "playing"),
    [replays]
  );

  useEffect(() => {
    const needsInitial =
      windowMode === "channel" ||
      windowMode === "replay" ||
      windowMode === "logs" ||
      windowMode === "sysvar" ||
      windowMode === "custom";
    if (!needsInitial) return;

    // Immediate first fetch on mount/state transition when visible
    if (document.visibilityState === "visible") {
      refreshWindowData(windowMode);
    }

    let intervalMs: number | null = null;
    if (windowMode === "channel") {
      intervalMs = measurementState === "running" ? 1500 : null;
    } else if (windowMode === "replay") {
      intervalMs = anyReplayPlaying ? 500 : null;
    } else if (windowMode === "logs") {
      intervalMs = measurementState === "running" ? 1500 : null;
    }
    // `sysvar` and `custom` push updates via `"sysvars-updated"` + visibilitychange catch-up (0 idle polling)

    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        refreshWindowData(windowMode);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    const timer =
      intervalMs !== null
        ? window.setInterval(() => {
            if (document.visibilityState === "visible") {
              refreshWindowData(windowMode);
            }
          }, intervalMs)
        : null;

    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [windowMode, measurementState, anyReplayPlaying, refreshWindowData]);

  // Global Ctrl+S manual save shortcut on main workbench & standalone windows (unless inside HTML textarea)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        const target = e.target as HTMLElement | null;
        if (target && target.tagName === "TEXTAREA") return;
        e.preventDefault();
        saveProjectToDisk();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [saveProjectToDisk]);

  // Update window document title with project name & dirty asterisk
  useEffect(() => {
    if (!windowMode && project) {
      document.title = `CanX — ${project.name}${dirty ? " *" : ""}`;
    }
  }, [windowMode, project, dirty]);

  // --- Independent Module Window Mode ---
  if (windowMode) {
    return (
      <div
        className={`standalone-window${
          windowMode === "dbc" || windowMode === "xcp_panel" ? " standalone-window-flush" : ""
        }`}
      >
        <Suspense fallback={<div className="panel-empty">正在加载模块...</div>}>
          {windowMode === "trace" && <TracePanel nodeId={windowNodeId} />}
          {windowMode === "scope" && <ScopePanel nodeId={windowNodeId} />}
          {windowMode === "channel" && <ChannelMappingPanel nodeId={windowNodeId} />}
          {windowMode === "bus" && <CanBusPanel nodeId={windowNodeId} />}
          {windowMode === "dbc" && <DbcViewerPanel busId={windowBusId} dbcPath={windowDbcPath} />}
          {windowMode === "replay" && <LogReplayPanel nodeId={windowNodeId} />}
          {windowMode === "custom" && <CustomModulePanel nodeId={windowNodeId} />}
          {windowMode === "test_module" && <TestModulePanel nodeId={windowNodeId} />}
          {windowMode === "xcp_config" && <XcpConfigPanel nodeId={windowNodeId} />}
          {windowMode === "xcp_panel" && <XcpExperimentPanel nodeId={windowNodeId} />}
          {windowMode === "xcp_picker" && (
            <XcpSymbolPickerWindow
              nodeId={windowNodeId}
              winId={windowWinId}
              kind={windowKind}
              winTitle={windowWinTitle}
            />
          )}
          {windowMode === "sysvar" && <SysVarPanel />}
          {windowMode === "logs" && <LogsPanel />}
          {windowMode === "terminal" && <TerminalPanel standalone />}
          {windowMode === "rt_monitor" && <RtMonitorPanel standalone />}
        </Suspense>

        <div className="toast-stack toast-stack-standalone">
          {toasts.map((t) => (
            <div
              key={t.id}
              className={`toast toast-${t.kind}`}
              onClick={() => dismissToast(t.id)}
              title="点击关闭提示"
            >
              <span className="toast-text">{t.text}</span>
              <button
                type="button"
                className="toast-close"
                aria-label="关闭提示"
                onClick={(e) => {
                  e.stopPropagation();
                  dismissToast(t.id);
                }}
              >
                <X size={12} />
              </button>
            </div>
          ))}
        </div>
      </div>
    );
  }

  // --- Main Workbench Window (Minimalist Antigravity Style) ---
  const addModule = (
    kind: TopologyNode["kind"],
    busMode: "live" | "replay" = "live",
    ecuRuntime: "python" | "rhai" = "python"
  ) => {
    setAddMenuOpen(false);
    const id = `${kind}_${Date.now().toString().slice(-4)}`;
    const pos = { x: 180 + Math.random() * 240, y: 120 + Math.random() * 200 };
    let node: TopologyNode;

    switch (kind) {
      case "can_channel":
        node = {
          id,
          name: `CAN Channel ${(project?.nodes.filter((n) => n.kind === "can_channel").length ?? 0) + 1}`,
          position: pos,
          kind: "can_channel",
          config: {
            logical_channel: (project?.nodes.filter((n) => n.kind === "can_channel").length ?? 0) + 1,
            enabled: true,
            silent: false,
            self_ack: false,
            mapping: {
              driver_kind: "virtual_vn1630",
              device_serial: "VN1630-VIRT-0001",
              hardware_channel: 1,
              is_virtual: true,
            },
            virtual_loopback_to: null,
            fault_drop_rate_pct: 0,
            fault_latency_us: 0,
            fault_bus_off: false,
          },
        };
        break;
      case "can_bus":
        node = {
          id,
          name: busMode === "live" ? "Live_CAN" : "Replay_CAN",
          position: pos,
          kind: "can_bus",
          config: {
            mode: busMode,
            enabled: true,
            is_fd: true,
            bitrate: 500000,
            data_bitrate: 2000000,
            sample_point: 80.0,
            data_sample_point: 75.0,
            sjw: 1,
            termination_resistor: busMode === "live",
            dbc_files: ["databases/demo_pt.dbc"],
            cdd_files: [],
          },
        };
        break;
      case "ecu_node":
        node = {
          id,
          name: ecuRuntime === "rhai" ? "New_RT_ECU" : "New_ECU",
          position: pos,
          kind: "ecu_node",
          config:
            ecuRuntime === "rhai"
              ? {
                  script_path: `nodes/${id}.rhai`,
                  enabled: true,
                  auto_start: true,
                  runtime: "rhai",
                }
              : {
                  script_path: `nodes/${id}.py`,
                  enabled: true,
                  auto_start: true,
                  runtime: "python",
                },
        };
        break;
      case "automation_script":
        node = {
          id,
          name: "New_Test_Module",
          position: pos,
          kind: "automation_script",
          config: {
            script_path: `tests/${id}.py`,
            enabled: true,
            auto_start: false,
            disabled_case_ids: [],
            stop_on_fail: false,
          },
        };
        break;
      case "trace":
        node = {
          id,
          name: "Trace",
          position: pos,
          kind: "trace",
          config: { enabled: true, max_entries: 100000, display_mode: "chronological" },
        };
        break;
      case "oscilloscope":
        node = {
          id,
          name: "Oscilloscope",
          position: pos,
          kind: "oscilloscope",
          config: { enabled: true, time_window_sec: 15, signals: [] },
        };
        break;
      case "log_replay":
        node = {
          id,
          name: "Log Replay",
          position: pos,
          kind: "log_replay",
          config: {
            enabled: true,
            log_path: "logs/sample_drive.asc",
            speed: 1.0,
            loop_playback: true,
          },
        };
        break;
      case "custom_module": {
        const count =
          (project?.nodes.filter((n) => n.kind === "custom_module").length ?? 0) + 1;
        const dir = `modules/${id}`;
        node = {
          id,
          name: `Custom_Module_${count}`,
          position: pos,
          kind: "custom_module",
          config: {
            enabled: true,
            module_dir: dir,
            description: "自定义空模组 — 支持可视化面板、HTML/JS 界面、自定义端口与 Python 逻辑",
            ui_mode: "panel",
            enable_python: true,
            script_path: `${dir}/logic.py`,
            html_path: `${dir}/ui/index.html`,
            ports: [],
            panel_widgets: [],
          },
        };
        break;
      }
      case "xcp_master": {
        const count =
          (project?.nodes.filter((n) => n.kind === "xcp_master").length ?? 0) + 1;
        node = {
          id,
          name: `XCP_${count}`,
          position: pos,
          kind: "xcp_master",
          config: {
            enabled: true,
            a2l_path: "",
            hex_path: "",
            seed_key_dll_path: "",
            selected_variant_index: null,
            selected_variant_name: null,
            protocol: {
              master_can_id: 0x554,
              slave_can_id: 0x555,
              broadcast_can_id: null,
              is_extended: false,
              is_fd: false,
              brs: false,
              max_dlc_required: false,
              max_cto: 8,
              max_dto: 8,
              byte_order: "intel",
              addr_granularity: 1,
              timeout_ms: 1000,
              max_retries: 2,
              acquisition_mode: "auto",
              polling_period_ms: 50,
              default_event_channel: 0,
              timestamp_bytes: 0,
              cal_segment: 0,
              wp_page: 1,
              rp_page: 0,
              compare_mode: "hybrid",
              auto_unlock_on_connect: true,
              auto_check_consistency_on_connect: true,
            },
            panel: {
              windows: [],
              grid_snap: false,
            },
            sysvar_bindings: [],
            recording: {
              output_dir: "logs/xcp",
              file_prefix: `xcp_${count}`,
            },
          },
        };
        break;
      }
    }
    upsertNode(node);
    pushToast("info", `已添加模块：${node.name}`);
  };

  const startResizeHorizontal = (e: React.MouseEvent) => {
    const startX = e.clientX;
    const startW = termWidth;
    const isLeft = terminalDock === "left";
    const onMove = (ev: MouseEvent) => {
      const delta = isLeft ? ev.clientX - startX : startX - ev.clientX;
      setTermWidth(Math.max(260, Math.min(window.innerWidth - 360, startW + delta)));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const startResizeVertical = (e: React.MouseEvent) => {
    const startY = e.clientY;
    const startH = termHeight;
    const onMove = (ev: MouseEvent) => {
      const delta = startY - ev.clientY;
      setTermHeight(Math.max(180, Math.min(window.innerHeight - 240, startH + delta)));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const confirmDiscardIfDirty = async (): Promise<boolean> => {
    if (!dirty) return true;
    const saveFirst = window.confirm(
      `当前工程 "${project?.name ?? ""}" 有未保存的修改。\n\n点击「确定」先保存当前工程再切换，点击「取消」放弃未保存修改直接继续？`
    );
    if (saveFirst) {
      return await saveProjectToDisk();
    }
    return true;
  };

  const handleOpenProjectFolder = async () => {
    setFileMenuOpen(false);
    if (!(await confirmDiscardIfDirty())) return;
    const picked = await openDialog({
      directory: true,
      multiple: false,
      title: "选择 CanX 工程文件夹（包含 project.canx.yaml）",
      defaultPath: projectRoot || undefined,
    });
    if (typeof picked === "string" && picked) {
      await openProject(picked);
    }
  };

  const handleOpenProjectYaml = async () => {
    setFileMenuOpen(false);
    if (!(await confirmDiscardIfDirty())) return;
    const picked = await openDialog({
      directory: false,
      multiple: false,
      title: "打开 CanX 工程文件 (project.canx.yaml)",
      defaultPath: projectRoot || undefined,
      filters: [{ name: "CanX Project", extensions: ["yaml", "yml"] }],
    });
    if (typeof picked === "string" && picked) {
      await openProject(picked);
    }
  };

  const handleOpenRecent = async (path: string) => {
    setFileMenuOpen(false);
    if (path.toLowerCase() === projectRoot.toLowerCase()) return;
    if (!(await confirmDiscardIfDirty())) return;
    await openProject(path);
  };

  const handleOpenNewProject = async () => {
    setFileMenuOpen(false);
    if (!(await confirmDiscardIfDirty())) return;
    setShowNewDialog(true);
  };

  return (
    <div
      className="app-shell"
      onClick={() => {
        if (addMenuOpen) setAddMenuOpen(false);
        if (fileMenuOpen) setFileMenuOpen(false);
      }}
    >
      {/* Industrial Top Bar with Project File Menu + Manual Save */}
      <header className="topbar">
        <div className="toolbar-group">
          <div className="brand">
            <span className="brand-badge">CanX</span>
            <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
              {project?.name ?? "Loading..."}
              {dirty && (
                <span
                  title="当前工程有未保存修改（按 Ctrl+S 保存）"
                  style={{ color: "#d97706", fontWeight: 800, fontSize: 14, lineHeight: 1 }}
                >
                  *
                </span>
              )}
            </span>
          </div>

          {/* File / Project Management Dropdown */}
          <div className="dropdown-wrap" onClick={(e) => e.stopPropagation()}>
            <button
              className="btn btn-sm"
              onClick={() => {
                setFileMenuOpen((v) => !v);
                setAddMenuOpen(false);
              }}
            >
              文件 <ChevronDown size={11} />
            </button>
            {fileMenuOpen && (
              <div className="dropdown-menu" style={{ minWidth: 250 }}>
                <button className="dropdown-item" onClick={handleOpenNewProject}>
                  <FolderPlus size={14} color="#005fb8" /> 新建工程...
                </button>
                <button className="dropdown-item" onClick={handleOpenProjectFolder}>
                  <FolderOpen size={14} color="#005fb8" /> 打开工程文件夹...
                </button>
                <button className="dropdown-item" onClick={handleOpenProjectYaml}>
                  <FileCode2 size={14} color="#475569" /> 打开工程文件 (.canx.yaml)...
                </button>
                <div style={{ height: 1, background: "var(--border)", margin: "4px 6px" }} />
                <button
                  className="dropdown-item"
                  onClick={() => {
                    setFileMenuOpen(false);
                    saveProjectToDisk();
                  }}
                >
                  <Save size={14} color={dirty ? "#005fb8" : "#64748b"} />
                  <span>保存工程 (Ctrl+S)</span>
                </button>
                <button
                  className="dropdown-item"
                  onClick={() => {
                    setFileMenuOpen(false);
                    setShowSaveAsDialog(true);
                  }}
                >
                  <SaveAll size={14} color="#005fb8" /> 工程另存为...
                </button>

                {recentProjects.length > 0 && (
                  <>
                    <div style={{ height: 1, background: "var(--border)", margin: "4px 6px" }} />
                    <div
                      style={{
                        padding: "3px 10px",
                        fontSize: 10.5,
                        color: "var(--text-muted)",
                        fontWeight: 600,
                        display: "flex",
                        alignItems: "center",
                        gap: 4,
                      }}
                    >
                      <Clock size={11} /> 最近工程
                    </div>
                    {recentProjects.slice(0, 6).map((rp) => (
                      <button
                        key={rp.path}
                        className="dropdown-item"
                        onClick={() => handleOpenRecent(rp.path)}
                        title={rp.path}
                        style={{ flexDirection: "column", alignItems: "flex-start", gap: 1, padding: "5px 10px" }}
                      >
                        <span style={{ fontWeight: 600, fontSize: 11.5 }}>{rp.name}</span>
                        <span
                          style={{
                            fontSize: 10,
                            color: "var(--text-muted)",
                            fontFamily: "var(--font-mono)",
                            maxWidth: 220,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {rp.path}
                        </span>
                      </button>
                    ))}
                  </>
                )}
              </div>
            )}
          </div>

          <button
            className={`btn btn-sm ${dirty ? "btn-primary" : ""}`}
            onClick={saveProjectToDisk}
            title="手动保存当前工程拓扑与系统变量 (Ctrl+S)"
          >
            <Save size={12} /> {dirty ? "保存 *" : "已保存"}
          </button>

          <div className="divider-v" />

          {/* Primary Action: Run / Stop */}
          <button
            className={`btn ${measurementState === "running" ? "btn-stop" : "btn-run"}`}
            onClick={toggleMeasurement}
          >
            {measurementState === "running" ? (
              <>
                <Square size={12} /> 停止测量
              </>
            ) : (
              <>
                <Play size={12} /> 开始测量
              </>
            )}
          </button>

          {/* Clean "+ 添加模块" Industrial Dropdown */}
          <div className="dropdown-wrap" onClick={(e) => e.stopPropagation()}>
            <button
              className="btn btn-primary"
              onClick={() => {
                setAddMenuOpen((v) => !v);
                setFileMenuOpen(false);
              }}
            >
              <Plus size={13} /> 添加模块 <ChevronDown size={12} />
            </button>

            {addMenuOpen && (
              <div className="dropdown-menu">
                <button className="dropdown-item" onClick={() => addModule("can_channel")}>
                  <Cable size={14} color="#1a73e8" /> CAN 通道（可映射硬件/虚拟）
                </button>
                <button className="dropdown-item" onClick={() => addModule("can_bus", "live")}>
                  <Radio size={14} color="#1a73e8" /> Live CAN 总线（横线结构）
                </button>
                <button className="dropdown-item" onClick={() => addModule("can_bus", "replay")}>
                  <Radio size={14} color="#d97706" /> Replay 独立回放总线
                </button>
                <button className="dropdown-item" onClick={() => addModule("log_replay")}>
                  <Disc3 size={14} color="#d97706" /> Log Replay 日志回放源
                </button>
                <div style={{ height: 1, background: "var(--border)", margin: "4px 6px" }} />
                <button className="dropdown-item" onClick={() => addModule("ecu_node", "live", "python")}>
                  <Cpu size={14} color="#7c3aed" /> ECU 网络节点（Python）
                </button>
                <button className="dropdown-item" onClick={() => addModule("ecu_node", "live", "rhai")}>
                  <Cpu size={14} color="#167936" /> ECU 实时节点（Rhai 无 GC）
                </button>
                <button className="dropdown-item" onClick={() => addModule("automation_script")}>
                  <FlaskConical size={14} color="#d93025" /> 自动化测试脚本（Python）
                </button>
                <div style={{ height: 1, background: "var(--border)", margin: "4px 6px" }} />
                <button className="dropdown-item" onClick={() => addModule("trace")}>
                  <ListTree size={14} color="#1a73e8" /> Trace 报文监控
                </button>
                <button className="dropdown-item" onClick={() => addModule("oscilloscope")}>
                  <Activity size={14} color="#188038" /> 示波器波形视图
                </button>
                <button className="dropdown-item" onClick={() => addModule("xcp_master")}>
                  <Gauge size={14} color="#0f766e" /> XCP 标定与观测模块（A2L / HEX / INCA 面板）
                </button>
                <div style={{ height: 1, background: "var(--border)", margin: "4px 6px" }} />
                <button className="dropdown-item" onClick={() => addModule("custom_module")}>
                  <Blocks size={14} color="#005fb8" /> 自定义空模组（端口 / 面板 / HTML）
                </button>
                <button
                  className="dropdown-item"
                  onClick={() => {
                    setAddMenuOpen(false);
                    setShowImportCustomDialog(true);
                  }}
                >
                  <FolderOpen size={14} color="#005fb8" /> 导入其他工程的自定义模组...
                </button>
              </div>
            )}
          </div>
        </div>

        {/* Right Utility Actions (Independent Windows + Terminal Toggle + IDE + MCP) */}
        <div className="toolbar-group">
          <button
            className={`btn btn-sm ${rtDrawerOpen ? "btn-primary" : ""}`}
            onClick={() => setRtDrawerOpen(!rtDrawerOpen)}
            title="展开/收起 Phase 1–3 RT 实时引擎监控面板"
          >
            <Gauge size={13} color={rtDrawerOpen ? "#ffffff" : "#167936"} /> RT 监控
          </button>
          <button className="btn btn-sm" onClick={openSysVarsWindow}>
            <Variable size={13} color="#1a73e8" /> 系统变量
          </button>
          <button className="btn btn-sm" onClick={openLogsWindow}>
            <ScrollText size={13} color="#7c3aed" /> 运行日志
          </button>
          <button
            className={`btn btn-sm ${terminalDock !== "hidden" ? "btn-primary" : ""}`}
            onClick={() => setTerminalDock(terminalDock === "hidden" ? "right" : "hidden")}
          >
            <Bot size={13} /> AI 终端
          </button>

          <div className="divider-v" />

          <select
            className="select"
            title="双击代码模块时使用的外部 IDE"
            value={project?.ide.preferred_ide ?? "vscode"}
            onChange={(e) => updateIdePreference(e.target.value as "vscode" | "pycharm")}
          >
            <option value="vscode">VS Code</option>
            <option value="pycharm">PyCharm</option>
          </select>

          <button
            className={`btn btn-sm ${safeModeUnlocked ? "btn-stop" : ""}`}
            onClick={toggleSafeMode}
            title={`MCP 地址: ${mcpUrl}`}
          >
            {safeModeUnlocked ? <Unlock size={12} /> : <Lock size={12} />}
            MCP
          </button>
        </div>
      </header>

      {/* Main Canvas + Repositionable AI Terminal (Default: Docked Right) */}
      <div
        className={`workspace-body ${
          terminalDock === "left"
            ? "dock-left"
            : terminalDock === "bottom"
            ? "dock-bottom"
            : "dock-right"
        }`}
      >
        <div className="canvas-pane">
          <div className="canvas-stage">
            <Suspense fallback={<div className="panel-empty">正在加载拓扑画布...</div>}>
              <TopologyCanvas />
            </Suspense>
          </div>
          {rtDrawerOpen && (
            <>
              <div
                className="resizer-h"
                onMouseDown={(e) => {
                  const startY = e.clientY;
                  const startH = rtDrawerHeight;
                  const onMove = (ev: MouseEvent) => {
                    const delta = startY - ev.clientY;
                    setRtDrawerHeight(
                      Math.max(180, Math.min(window.innerHeight - 220, startH + delta))
                    );
                  };
                  const onUp = () => {
                    window.removeEventListener("mousemove", onMove);
                    window.removeEventListener("mouseup", onUp);
                  };
                  window.addEventListener("mousemove", onMove);
                  window.addEventListener("mouseup", onUp);
                }}
              />
              <section className="rt-drawer-pane" style={{ height: rtDrawerHeight }}>
                <Suspense fallback={<div className="panel-empty">正在加载 RT 实时监控...</div>}>
                  <RtMonitorPanel onClose={() => setRtDrawerOpen(false)} />
                </Suspense>
              </section>
            </>
          )}
        </div>

        <div
          className={terminalDock === "bottom" ? "resizer-h" : "resizer-v"}
          style={{ display: terminalDock === "hidden" ? "none" : undefined }}
          onMouseDown={
            terminalDock === "bottom" ? startResizeVertical : startResizeHorizontal
          }
        />
        <aside
          className="terminal-dock-pane"
          style={
            terminalDock === "hidden"
              ? { display: "none" }
              : terminalDock === "bottom"
              ? { height: termHeight, width: "100%" }
              : { width: termWidth, height: "100%" }
          }
        >
          <Suspense fallback={<div className="panel-empty">正在加载 AI 终端...</div>}>
            <TerminalPanel visible={terminalDock !== "hidden"} />
          </Suspense>
        </aside>
      </div>

      {/* Industrial Bottom Status Bar */}
      <footer className="ind-statusbar">
        <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
          <span>
            状态:{" "}
            <b style={{ color: measurementState === "running" ? "#167936" : "#4a5565" }}>
              {measurementState === "running" ? "● 测量运行中 (Real-Time)" : "○ 就绪 (Idle)"}
            </b>
          </span>
          <span>节点: <b>{project?.nodes.length ?? 0}</b></span>
          <span>连线: <b>{project?.edges.length ?? 0}</b></span>
          <span
            style={{
              fontFamily: "var(--font-mono)",
              color: "var(--text-muted)",
              maxWidth: 340,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
            title={projectRoot}
          >
            工程: {projectRoot || "—"}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 14, fontFamily: "var(--font-mono)" }}>
          <span>MCP: {mcpUrl || "initializing"}</span>
          <span>IDE: {(project?.ide.preferred_ide ?? "vscode").toUpperCase()}</span>
        </div>
      </footer>

      {/* Project Modals */}
      {showNewDialog && (
        <NewProjectDialog
          defaultParentDir={projectRoot.replace(/[\\/][^\\/]+$/, "")}
          onClose={() => setShowNewDialog(false)}
        />
      )}
      {showSaveAsDialog && (
        <SaveAsDialog
          currentName={project?.name ?? "CanXProject"}
          currentRoot={projectRoot}
          onClose={() => setShowSaveAsDialog(false)}
        />
      )}
      {showImportCustomDialog && (
        <ImportCustomModuleDialog
          onClose={() => setShowImportCustomDialog(false)}
        />
      )}

      {/* Toast Notifications */}
      <div className="toast-stack toast-stack-main">
        {toasts.map((t) => (
          <div
            key={t.id}
            className={`toast toast-${t.kind}`}
            onClick={() => dismissToast(t.id)}
            title="点击关闭提示"
          >
            <span className="toast-text">{t.text}</span>
            <button
              type="button"
              className="toast-close"
              aria-label="关闭提示"
              onClick={(e) => {
                e.stopPropagation();
                dismissToast(t.id);
              }}
            >
              <X size={12} />
            </button>
          </div>
        ))}
      </div>
    </div>
  );
};
