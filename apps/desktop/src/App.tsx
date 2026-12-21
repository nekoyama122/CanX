import React, { useEffect, useMemo, useState } from "react";
import {
  Activity,
  Blocks,
  Bot,
  Cable,
  ChevronDown,
  Cpu,
  Disc3,
  FlaskConical,
  ListTree,
  Lock,
  Play,
  Plus,
  Radio,
  ScrollText,
  Square,
  Unlock,
  Variable,
} from "lucide-react";
import { TopologyCanvas } from "./components/canvas/TopologyCanvas";
import { CanBusPanel } from "./components/panels/CanBusPanel";
import { ChannelMappingPanel } from "./components/panels/ChannelMappingPanel";
import { CustomModulePanel } from "./components/panels/CustomModulePanel";
import { LogReplayPanel } from "./components/panels/LogReplayPanel";
import { LogsPanel } from "./components/panels/LogsPanel";
import { ScopePanel } from "./components/panels/ScopePanel";
import { SysVarPanel } from "./components/panels/SysVarPanel";
import { TerminalPanel } from "./components/panels/TerminalPanel";
import { TracePanel } from "./components/panels/TracePanel";
import { useCanxStore } from "./store/useCanxStore";
import type { TopologyNode } from "./types/canx";

export const App: React.FC = () => {
  const params = useMemo(() => new URLSearchParams(window.location.search), []);
  const windowMode = params.get("window"); // null => main canvas workbench
  const windowNodeId = params.get("nodeId") ?? undefined;

  const init = useCanxStore((s) => s.init);
  const refreshRuntime = useCanxStore((s) => s.refreshRuntime);
  const project = useCanxStore((s) => s.project);
  const measurementState = useCanxStore((s) => s.measurementState);
  const toggleMeasurement = useCanxStore((s) => s.toggleMeasurement);
  const terminalDock = useCanxStore((s) => s.terminalDock);
  const setTerminalDock = useCanxStore((s) => s.setTerminalDock);
  const openSysVarsWindow = useCanxStore((s) => s.openSysVarsWindow);
  const openLogsWindow = useCanxStore((s) => s.openLogsWindow);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const updateIdePreference = useCanxStore((s) => s.updateIdePreference);
  const safeModeUnlocked = useCanxStore((s) => s.safeModeUnlocked);
  const toggleSafeMode = useCanxStore((s) => s.toggleSafeMode);
  const mcpUrl = useCanxStore((s) => s.mcpUrl);
  const toasts = useCanxStore((s) => s.toasts);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [addMenuOpen, setAddMenuOpen] = useState(false);
  const [termWidth, setTermWidth] = useState(400);
  const [termHeight, setTermHeight] = useState(260);

  useEffect(() => {
    let cleanup: (() => void) | undefined;
    init().then((fn) => {
      cleanup = fn;
    });
    const timer = setInterval(() => refreshRuntime(), 600);
    return () => {
      clearInterval(timer);
      if (cleanup) cleanup();
    };
  }, [init, refreshRuntime]);

  // --- Independent Module Window Mode ---
  if (windowMode) {
    return (
      <div className="standalone-window">
        {windowMode === "trace" && <TracePanel nodeId={windowNodeId} />}
        {windowMode === "scope" && <ScopePanel nodeId={windowNodeId} />}
        {windowMode === "channel" && <ChannelMappingPanel nodeId={windowNodeId} />}
        {windowMode === "bus" && <CanBusPanel nodeId={windowNodeId} />}
        {windowMode === "replay" && <LogReplayPanel nodeId={windowNodeId} />}
        {windowMode === "custom" && <CustomModulePanel nodeId={windowNodeId} />}
        {windowMode === "sysvar" && <SysVarPanel />}
        {windowMode === "logs" && <LogsPanel />}
        {windowMode === "terminal" && <TerminalPanel standalone />}

        <div className="toast-stack">
          {toasts.map((t) => (
            <div key={t.id} className={`toast toast-${t.kind}`}>
              {t.text}
            </div>
          ))}
        </div>
      </div>
    );
  }

  // --- Main Workbench Window (Minimalist Antigravity Style) ---
  const addModule = (kind: TopologyNode["kind"], busMode: "live" | "replay" = "live") => {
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
          name: "New_ECU",
          position: pos,
          kind: "ecu_node",
          config: { script_path: `nodes/${id}.py`, enabled: true, auto_start: true },
        };
        break;
      case "automation_script":
        node = {
          id,
          name: "New_Test",
          position: pos,
          kind: "automation_script",
          config: { script_path: `tests/${id}.py`, enabled: true, auto_start: false },
        };
        break;
      case "trace":
        node = {
          id,
          name: "Trace",
          position: pos,
          kind: "trace",
          config: { max_entries: 100000, display_mode: "chronological" },
        };
        break;
      case "oscilloscope":
        node = {
          id,
          name: "Oscilloscope",
          position: pos,
          kind: "oscilloscope",
          config: { time_window_sec: 15, signals: [] },
        };
        break;
      case "log_replay":
        node = {
          id,
          name: "Log Replay",
          position: pos,
          kind: "log_replay",
          config: { log_path: "logs/sample_drive.asc", speed: 1.0, loop_playback: true },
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

  return (
    <div className="app-shell" onClick={() => addMenuOpen && setAddMenuOpen(false)}>
      {/* Ultra-Clean Minimalist Antigravity Top Bar */}
      <header className="topbar">
        <div className="toolbar-group">
          <div className="brand">
            <span className="brand-badge">CanX</span>
            <span>{project?.name ?? "Loading..."}</span>
          </div>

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
              onClick={() => setAddMenuOpen((v) => !v)}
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
                <button className="dropdown-item" onClick={() => addModule("ecu_node")}>
                  <Cpu size={14} color="#7c3aed" /> ECU 网络节点（Python）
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
                <div style={{ height: 1, background: "var(--border)", margin: "4px 6px" }} />
                <button className="dropdown-item" onClick={() => addModule("custom_module")}>
                  <Blocks size={14} color="#005fb8" /> 自定义空模组（端口 / 面板 / HTML）
                </button>
              </div>
            )}
          </div>
        </div>

        {/* Right Utility Actions (Independent Windows + Terminal Toggle + IDE + MCP) */}
        <div className="toolbar-group">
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
          <TopologyCanvas />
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
          <TerminalPanel visible={terminalDock !== "hidden"} />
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
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 14, fontFamily: "var(--font-mono)" }}>
          <span>MCP: {mcpUrl || "initializing"}</span>
          <span>IDE: {(project?.ide.preferred_ide ?? "vscode").toUpperCase()}</span>
        </div>
      </footer>

      {/* Toast Notifications */}
      <div className="toast-stack">
        {toasts.map((t) => (
          <div key={t.id} className={`toast toast-${t.kind}`}>
            {t.text}
          </div>
        ))}
      </div>
    </div>
  );
};
