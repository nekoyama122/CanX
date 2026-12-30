import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { api } from "../api/client";
import type {
  CanxProject,
  ChannelRuntimeStats,
  DetectedDevice,
  HardwareScanResult,
  ImportCustomModuleResult,
  MeasurementState,
  NodeLogEvent,
  RecentProjectEntry,
  ReplayStatusEvent,
  RtStatusSnapshot,
  SysVarDef,
  TopologyEdge,
  TopologyNode,
  VectorXlDiagnostics,
} from "../types/canx";

export type TerminalDockPosition = "right" | "bottom" | "left" | "hidden";

export interface ToastNotice {
  id: number;
  kind: "info" | "success" | "error";
  text: string;
}

interface CanxStore {
  projectRoot: string;
  project: CanxProject | null;
  dirty: boolean;
  recentProjects: RecentProjectEntry[];
  measurementState: MeasurementState;
  mcpUrl: string;
  safeModeUnlocked: boolean;

  selectedNodeIds: string[];
  selectedNodeId: string | null;
  terminalDock: TerminalDockPosition;
  rtDrawerOpen: boolean;

  devices: DetectedDevice[];
  hardwareDiagnostics: VectorXlDiagnostics | null;
  virtualStats: ChannelRuntimeStats[];
  rtStatus: RtStatusSnapshot | null;
  rtRevision: number;
  sysvars: SysVarDef[];
  sysvarRevision: number;
  replays: ReplayStatusEvent[];
  replayRevision: number;
  logs: NodeLogEvent[];
  toasts: ToastNotice[];

  init: () => Promise<() => void>;
  scanHardware: () => Promise<HardwareScanResult | null>;
  setVxlapiDllPath: (path: string | null) => Promise<HardwareScanResult | null>;
  refreshWorkspace: () => Promise<void>;
  refreshRuntime: () => Promise<void>;
  refreshRtStatus: () => Promise<void>;
  refreshWindowData: (windowMode: string | null) => Promise<void>;
  createProject: (parentDir: string, name: string, description: string, template: string) => Promise<boolean>;
  openProject: (path: string) => Promise<boolean>;
  saveProjectToDisk: () => Promise<boolean>;
  saveProjectAs: (targetDir: string, newName?: string) => Promise<boolean>;
  selectNode: (nodeId: string | null) => void;
  selectNodes: (nodeIds: string[]) => void;
  setTerminalDock: (pos: TerminalDockPosition) => void;
  setRtDrawerOpen: (open: boolean) => void;

  openNodeWindow: (node: TopologyNode) => Promise<void>;
  openXcpExperimentWindow: (node: TopologyNode) => Promise<void>;
  openXcpSymbolPickerWindow: (
    nodeId: string,
    nodeName: string,
    winId: string,
    winTitle: string,
    kind: "measurement" | "characteristic"
  ) => Promise<void>;
  openDbcViewerWindow: (busId: string, busName: string, dbcPath?: string) => Promise<void>;
  openSysVarsWindow: () => Promise<void>;
  openLogsWindow: () => Promise<void>;
  openTerminalWindow: () => Promise<void>;
  openRtMonitorWindow: () => Promise<void>;

  toggleMeasurement: () => Promise<void>;
  upsertNode: (node: TopologyNode) => Promise<void>;
  importCustomModule: (
    sourcePath: string,
    sourceModuleId?: string,
    x?: number,
    y?: number
  ) => Promise<ImportCustomModuleResult>;
  moveNode: (nodeId: string, x: number, y: number) => Promise<void>;
  moveNodes: (moves: Array<{ id: string; x: number; y: number }>) => Promise<void>;
  setNodesEnabled: (ids: string[], enabled: boolean) => Promise<void>;
  resizeBus: (nodeId: string, x: number, length: number) => Promise<void>;
  applyAutoLayout: (updated: CanxProject) => Promise<void>;
  updateEdgeTap: (edgeId: string, busTapRatio: number | null) => Promise<void>;
  deleteNode: (nodeId: string) => Promise<void>;
  deleteNodes: (nodeIds: string[]) => Promise<void>;
  connectNodes: (edge: TopologyEdge) => Promise<void>;
  disconnectEdge: (edgeId: string) => Promise<void>;
  updateIdePreference: (ide: "vscode" | "pycharm") => Promise<void>;
  toggleSafeMode: () => Promise<void>;
  runAutomationNode: (nodeId: string) => Promise<void>;
  pushToast: (kind: ToastNotice["kind"], text: string) => void;
  dismissToast: (id: number) => void;
}

let toastSeq = 1;
let lastToastMeta: { kind: ToastNotice["kind"]; text: string; at: number } | null = null;
const toastTimers = new Map<number, number>();
const windowRefreshInFlight = new Set<string>();

export const useCanxStore = create<CanxStore>((set, get) => ({
  projectRoot: "",
  project: null,
  dirty: false,
  recentProjects: [],
  measurementState: "idle",
  mcpUrl: "",
  safeModeUnlocked: false,

  selectedNodeIds: [],
  selectedNodeId: null,
  terminalDock: "right", // Default docked on the right as requested
  rtDrawerOpen: false,

  devices: [],
  hardwareDiagnostics: null,
  virtualStats: [],
  rtStatus: null,
  rtRevision: 0,
  sysvars: [],
  sysvarRevision: 0,
  replays: [],
  replayRevision: 0,
  logs: [],
  toasts: [],

  pushToast: (kind, text) => {
    const now = Date.now();
    if (
      lastToastMeta &&
      lastToastMeta.kind === kind &&
      lastToastMeta.text === text &&
      now - lastToastMeta.at < 1500
    ) {
      return;
    }
    lastToastMeta = { kind, text, at: now };

    const id = toastSeq++;
    const durationMs = kind === "error" ? 4500 : 2800;
    set((s) => {
      const dropped = s.toasts.length >= 3 ? s.toasts.slice(0, s.toasts.length - 2) : [];
      for (const d of dropped) {
        const tm = toastTimers.get(d.id);
        if (tm !== undefined) {
          window.clearTimeout(tm);
          toastTimers.delete(d.id);
        }
      }
      return { toasts: [...s.toasts.slice(-2), { id, kind, text }] };
    });
    const timer = window.setTimeout(() => {
      toastTimers.delete(id);
      set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
    }, durationMs);
    toastTimers.set(id, timer);
  },

  dismissToast: (id) => {
    const tm = toastTimers.get(id);
    if (tm !== undefined) {
      window.clearTimeout(tm);
      toastTimers.delete(id);
    }
    set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
  },

  refreshWorkspace: async () => {
    try {
      const [info, sysvars, replays] = await Promise.all([
        api.getWorkspaceInfo(),
        api.listSysvars(),
        api.listReplayStatuses(),
      ]);
      set({
        projectRoot: info.project_root,
        project: info.project,
        dirty: info.dirty,
        recentProjects: info.recent_projects ?? [],
        measurementState: info.state,
        mcpUrl: info.mcp_url,
        safeModeUnlocked: info.safe_mode_unlocked,
        sysvars,
        replays,
      });
    } catch {
      // ignore transient errors
    }
  },

  scanHardware: async () => {
    try {
      const res = await api.scanHardwareDevices();
      set({ devices: res.devices, hardwareDiagnostics: res.vector_xl });
      return res;
    } catch (e) {
      get().pushToast("error", `硬件扫描调用失败: ${String(e)}`);
      return null;
    }
  },

  setVxlapiDllPath: async (path) => {
    try {
      const res = await api.setVxlapiDllPath(path);
      set({ devices: res.devices, hardwareDiagnostics: res.vector_xl });
      return res;
    } catch (e) {
      get().pushToast("error", `设置 vxlapi64.dll 路径失败: ${String(e)}`);
      return null;
    }
  },

  init: async () => {
    try {
      const info = await api.getWorkspaceInfo();
      const [sysvars, replays] = await Promise.all([
        api.listSysvars(),
        api.listReplayStatuses(),
      ]);
      set({
        projectRoot: info.project_root,
        project: info.project,
        dirty: info.dirty,
        recentProjects: info.recent_projects ?? [],
        measurementState: info.state,
        mcpUrl: info.mcp_url,
        safeModeUnlocked: info.safe_mode_unlocked,
        sysvars,
        replays,
      });
    } catch (e) {
      get().pushToast("error", `Workspace init failed: ${String(e)}`);
    }

    // Cross-window live synchronization
    const unlisteners = await Promise.all([
      listen<CanxProject>("project-updated", (ev) => {
        set((s) => {
          const validIds = new Set(ev.payload.nodes.map((n) => n.id));
          const nextSelectedIds = s.selectedNodeIds.filter((id) => validIds.has(id));
          return {
            project: ev.payload,
            selectedNodeIds: nextSelectedIds,
            selectedNodeId: nextSelectedIds[0] ?? null,
          };
        });
      }),
      listen<MeasurementState>("measurement-state", (ev) => {
        set({ measurementState: ev.payload });
      }),
      listen("sysvars-updated", () => {
        api
          .listSysvars()
          .then((sysvars) => set((s) => ({ sysvars, sysvarRevision: s.sysvarRevision + 1 })))
          .catch(() => {});
      }),
      listen("replays-updated", () => {
        api
          .listReplayStatuses()
          .then((replays) => set((s) => ({ replays, replayRevision: s.replayRevision + 1 })))
          .catch(() => {});
      }),
      listen("workspace-changed", () => {
        get().refreshWorkspace();
      }),
      listen("rt-updated", () => {
        get().refreshRtStatus();
      }),
    ]);

    return () => {
      unlisteners.forEach((u) => u());
    };
  },

  createProject: async (parentDir, name, description, template) => {
    try {
      await api.createProject(parentDir, name, description, template);
      await get().refreshWorkspace();
      set({ selectedNodeIds: [], selectedNodeId: null });
      get().pushToast("success", `已创建并打开工程：${name}`);
      return true;
    } catch (e) {
      get().pushToast("error", `创建工程失败: ${String(e)}`);
      return false;
    }
  },

  openProject: async (path) => {
    try {
      const proj = await api.loadProjectDir(path);
      await get().refreshWorkspace();
      set({ selectedNodeIds: [], selectedNodeId: null });
      get().pushToast("success", `已打开工程：${proj.name}`);
      return true;
    } catch (e) {
      get().pushToast("error", `打开工程失败: ${String(e)}`);
      return false;
    }
  },

  saveProjectToDisk: async () => {
    try {
      await api.saveProjectDisk();
      await get().refreshWorkspace();
      get().pushToast("success", `工程已保存：${get().project?.name ?? ""}`);
      return true;
    } catch (e) {
      get().pushToast("error", `保存工程失败: ${String(e)}`);
      return false;
    }
  },

  saveProjectAs: async (targetDir, newName) => {
    try {
      const proj = await api.saveProjectAs(targetDir, newName);
      await get().refreshWorkspace();
      get().pushToast("success", `工程已另存为：${proj.name}`);
      return true;
    } catch (e) {
      get().pushToast("error", `另存为失败: ${String(e)}`);
      return false;
    }
  },

  refreshRuntime: async () => {
    try {
      const [virtualStats, replays, logs, sysvars] = await Promise.all([
        api.getVirtualChannelStats(),
        api.listReplayStatuses(),
        api.getNodeLogs(150),
        api.listSysvars(),
      ]);
      set({ virtualStats, replays, logs, sysvars });
    } catch {
      // ignore transient poll errors
    }
  },

  refreshRtStatus: async () => {
    if (windowRefreshInFlight.has("rt_status")) return;
    windowRefreshInFlight.add("rt_status");
    try {
      const rtStatus = await api.rtGetStatus();
      set((s) => ({ rtStatus, rtRevision: s.rtRevision + 1 }));
    } catch {
      // ignore transient poll errors
    } finally {
      windowRefreshInFlight.delete("rt_status");
    }
  },

  refreshWindowData: async (windowMode) => {
    const key = windowMode ?? "main";
    if (windowRefreshInFlight.has(key)) return;
    windowRefreshInFlight.add(key);
    try {
      switch (windowMode) {
        case "channel": {
          const virtualStats = await api.getVirtualChannelStats();
          set({ virtualStats });
          break;
        }
        case "replay": {
          const replays = await api.listReplayStatuses();
          set({ replays });
          break;
        }
        case "logs": {
          const logs = await api.getNodeLogs(150);
          set({ logs });
          break;
        }
        case "sysvar":
        case "custom": {
          const sysvars = await api.listSysvars();
          set({ sysvars });
          break;
        }
        case "rt_monitor": {
          const rtStatus = await api.rtGetStatus();
          set((s) => ({ rtStatus, rtRevision: s.rtRevision + 1 }));
          break;
        }
        default:
          break;
      }
    } catch {
      // ignore transient poll errors
    } finally {
      windowRefreshInFlight.delete(key);
    }
  },

  selectNode: (nodeId) =>
    set({
      selectedNodeIds: nodeId ? [nodeId] : [],
      selectedNodeId: nodeId,
    }),
  selectNodes: (nodeIds) => {
    const deduped = Array.from(new Set(nodeIds.filter(Boolean)));
    set({
      selectedNodeIds: deduped,
      selectedNodeId: deduped[0] ?? null,
    });
  },
  setTerminalDock: (terminalDock) => set({ terminalDock }),
  setRtDrawerOpen: (rtDrawerOpen) => set({ rtDrawerOpen }),

  openNodeWindow: async (node) => {
    set({ selectedNodeIds: [node.id], selectedNodeId: node.id });
    try {
      switch (node.kind) {
        case "can_channel":
          await api.openModuleWindow(
            `win_channel_${node.id}`,
            `Channel Mapping — ${node.name}`,
            `window=channel&nodeId=${encodeURIComponent(node.id)}`,
            820,
            560
          );
          break;
        case "can_bus":
          await api.openModuleWindow(
            `win_bus_${node.id}`,
            `CAN Bus & DBC — ${node.name}`,
            `window=bus&nodeId=${encodeURIComponent(node.id)}`,
            880,
            640
          );
          break;
        case "trace":
          await api.openModuleWindow(
            `win_trace_${node.id}`,
            `Trace — ${node.name}`,
            `window=trace&nodeId=${encodeURIComponent(node.id)}`,
            1240,
            680
          );
          break;
        case "oscilloscope":
          await api.openModuleWindow(
            `win_scope_${node.id}`,
            `Oscilloscope — ${node.name}`,
            `window=scope&nodeId=${encodeURIComponent(node.id)}`,
            1040,
            640
          );
          break;
        case "log_replay":
          await api.openModuleWindow(
            `win_replay_${node.id}`,
            `Log Replay — ${node.name}`,
            `window=replay&nodeId=${encodeURIComponent(node.id)}`,
            760,
            460
          );
          break;
        case "ecu_node": {
          const msg = await api.openInIde(node.config.script_path);
          get().pushToast("success", msg);
          break;
        }
        case "automation_script": {
          await api.openModuleWindow(
            `win_test_${node.id}`,
            `Test Module — ${node.name}`,
            `window=test_module&nodeId=${encodeURIComponent(node.id)}`,
            980,
            680
          );
          break;
        }
        case "custom_module":
          await api.openModuleWindow(
            `win_custom_${node.id}`,
            `Custom Module — ${node.name}`,
            `window=custom&nodeId=${encodeURIComponent(node.id)}`,
            1080,
            680
          );
          break;
        case "xcp_master":
          await api.openModuleWindow(
            `win_xcp_cfg_${node.id}`,
            `XCP Configuration — ${node.name}`,
            `window=xcp_config&nodeId=${encodeURIComponent(node.id)}`,
            1060,
            720
          );
          break;
      }
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openXcpExperimentWindow: async (node) => {
    try {
      await api.openModuleWindow(
        `win_xcp_panel_${node.id}`,
        `XCP Experiment — ${node.name}`,
        `window=xcp_panel&nodeId=${encodeURIComponent(node.id)}`,
        1320,
        820
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openXcpSymbolPickerWindow: async (nodeId, nodeName, winId, winTitle, kind) => {
    try {
      const labelTitle = kind === "characteristic" ? "添加标定量" : "添加观测量";
      const params = new URLSearchParams({
        window: "xcp_picker",
        nodeId,
        winId,
        kind,
        winTitle,
      });
      await api.openModuleWindow(
        `win_xcp_picker_${nodeId}_${winId}`,
        `${labelTitle} — ${winTitle} (${nodeName})`,
        params.toString(),
        900,
        620
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openDbcViewerWindow: async (busId, busName, dbcPath) => {
    try {
      const cleanPath = dbcPath?.trim() || "";
      let suffix = "all";
      if (cleanPath) {
        let hash = 2166136261;
        for (let i = 0; i < cleanPath.length; i++) {
          hash ^= cleanPath.charCodeAt(i);
          hash = Math.imul(hash, 16777619);
        }
        const baseName = cleanPath.split(/[\\/]/).pop()?.replace(/[^a-zA-Z0-9_-]/g, "_") ?? "file";
        suffix = `${baseName.slice(0, 20)}_${(hash >>> 0).toString(16)}`;
      }
      const displayTarget = cleanPath || busName;
      const params = new URLSearchParams({ window: "dbc", busId });
      if (cleanPath) params.set("dbcPath", cleanPath);
      await api.openModuleWindow(
        `win_dbc_${busId}_${suffix}`,
        `CanX DBC Viewer - ${displayTarget} - [Overall View]`,
        params.toString(),
        1200,
        740
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openSysVarsWindow: async () => {
    try {
      await api.openModuleWindow(
        "win_sysvars",
        "Global System Variables — CanX",
        "window=sysvar",
        960,
        600
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openLogsWindow: async () => {
    try {
      await api.openModuleWindow(
        "win_logs",
        "Console Logs — CanX",
        "window=logs",
        860,
        520
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openTerminalWindow: async () => {
    try {
      set({ terminalDock: "hidden" });
      await api.openModuleWindow(
        "win_terminal",
        "AI Terminal (CLI + MCP) — CanX",
        "window=terminal",
        900,
        560
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  openRtMonitorWindow: async () => {
    try {
      set({ rtDrawerOpen: false });
      await api.openModuleWindow(
        "win_rt_monitor",
        "Real-Time Engine Monitor — CanX",
        "window=rt_monitor",
        1180,
        720
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  toggleMeasurement: async () => {
    const cur = get().measurementState;
    try {
      const next =
        cur === "running" ? await api.stopMeasurement() : await api.startMeasurement();
      set({ measurementState: next });
      get().pushToast(
        "success",
        next === "running"
          ? "测量已启动（虚拟通道与 Python ECU 节点运行中）"
          : "测量已停止"
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  upsertNode: async (node) => {
    try {
      const project = await api.upsertNode(node);
      const replays = await api.listReplayStatuses();
      set({ project, replays });
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  importCustomModule: async (sourcePath, sourceModuleId, x, y) => {
    try {
      const res = await api.importCustomModule(sourcePath, sourceModuleId, x, y);
      set({
        project: res.project,
        dirty: true,
        selectedNodeIds: [res.imported_node.id],
        selectedNodeId: res.imported_node.id,
      });
      return res;
    } catch (e) {
      get().pushToast("error", `导入自定义模组失败: ${String(e)}`);
      throw e;
    }
  },

  moveNode: async (nodeId, x, y) => {
    // Optimistically update local store so canvas never snaps back
    set((s) => {
      if (!s.project) return s;
      return {
        project: {
          ...s.project,
          nodes: s.project.nodes.map((n) =>
            n.id === nodeId ? { ...n, position: { x, y } } : n
          ),
        },
      };
    });
    try {
      await api.moveNode(nodeId, x, y);
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  moveNodes: async (moves) => {
    if (moves.length === 0) return;
    const moveMap = new Map(moves.map((m) => [m.id, { x: m.x, y: m.y }]));
    set((s) => {
      if (!s.project) return s;
      return {
        project: {
          ...s.project,
          nodes: s.project.nodes.map((n) => {
            const pos = moveMap.get(n.id);
            return pos ? { ...n, position: pos } : n;
          }),
        },
      };
    });
    try {
      await api.moveNodes(moves);
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  setNodesEnabled: async (ids, enabled) => {
    const uniqueIds = Array.from(new Set(ids.filter(Boolean)));
    if (uniqueIds.length === 0) return;
    const idSet = new Set(uniqueIds);
    set((s) => {
      if (!s.project) return s;
      return {
        project: {
          ...s.project,
          nodes: s.project.nodes.map((n) =>
            idSet.has(n.id)
              ? ({ ...n, config: { ...n.config, enabled } } as TopologyNode)
              : n
          ),
        },
      };
    });
    try {
      await api.setNodesEnabled(uniqueIds, enabled);
      get().pushToast(
        "info",
        uniqueIds.length === 1
          ? enabled
            ? "已启用模组"
            : "已停用模组"
          : `${enabled ? "已启用" : "已停用"} ${uniqueIds.length} 个模组`
      );
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  resizeBus: async (nodeId, x, length) => {
    const clamped = Math.max(240, Math.min(2400, Math.round(length)));
    set((s) => {
      if (!s.project) return s;
      return {
        project: {
          ...s.project,
          nodes: s.project.nodes.map((n) =>
            n.id === nodeId && n.kind === "can_bus"
              ? { ...n, position: { ...n.position, x }, config: { ...n.config, length: clamped } }
              : n
          ),
        },
      };
    });
    try {
      await api.resizeBus(nodeId, Math.round(x), clamped);
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  applyAutoLayout: async (updated) => {
    set({ project: updated });
    try {
      await api.saveProject(updated);
      get().pushToast("success", "已完成拓扑自动排布与连线优化");
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  updateEdgeTap: async (edgeId, busTapRatio) => {
    set((s) => {
      if (!s.project) return s;
      return {
        project: {
          ...s.project,
          edges: s.project.edges.map((e) =>
            e.id === edgeId ? { ...e, bus_tap_ratio: busTapRatio } : e
          ),
        },
      };
    });
    try {
      await api.updateEdgeTap(edgeId, busTapRatio);
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  deleteNode: async (nodeId) => {
    await get().deleteNodes([nodeId]);
  },

  deleteNodes: async (nodeIds) => {
    const uniqueIds = Array.from(new Set(nodeIds.filter(Boolean)));
    if (uniqueIds.length === 0) return;
    try {
      const project = await api.deleteNodes(uniqueIds);
      const removed = new Set(uniqueIds);
      set((s) => {
        const nextSelectedIds = s.selectedNodeIds.filter((id) => !removed.has(id));
        return {
          project,
          selectedNodeIds: nextSelectedIds,
          selectedNodeId: nextSelectedIds[0] ?? null,
        };
      });
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  connectNodes: async (edge) => {
    try {
      const project = await api.connectNodes(edge);
      const replays = await api.listReplayStatuses();
      set({ project, replays });
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  disconnectEdge: async (edgeId) => {
    try {
      const project = await api.disconnectEdge(edgeId);
      set({ project });
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },

  updateIdePreference: async (preferred_ide) => {
    const proj = get().project;
    if (!proj) return;
    const updated: CanxProject = {
      ...proj,
      ide: { ...proj.ide, preferred_ide },
    };
    await api.saveProject(updated);
    set({ project: updated });
    get().pushToast("info", `代码编辑器已切换为 ${preferred_ide.toUpperCase()}`);
  },

  toggleSafeMode: async () => {
    const next = !get().safeModeUnlocked;
    await api.setSafeModeUnlocked(next);
    set({ safeModeUnlocked: next });
    get().pushToast(
      next ? "info" : "success",
      next
        ? "MCP Safe Mode 已解锁（允许 AI 向真实硬件发帧）"
        : "MCP Safe Mode 已锁定（真实硬件发帧受保护）"
    );
  },

  runAutomationNode: async (nodeId) => {
    if (get().measurementState !== "running") {
      get().pushToast("error", "仿真测量未运行，请先点击「开始测量」启动仿真后再运行测试模块");
      return;
    }
    get().pushToast("info", `正在运行自动化脚本 (${nodeId})...`);
    try {
      const res = await api.runAutomation(nodeId);
      get().pushToast(res.passed ? "success" : "error", res.summary);
      await get().refreshRuntime();
    } catch (e) {
      get().pushToast("error", String(e));
    }
  },
}));
