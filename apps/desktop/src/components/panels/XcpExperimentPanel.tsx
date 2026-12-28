import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  AlertTriangle,
  Circle,
  Download,
  Gauge,
  LayoutGrid,
  Link2,
  Lock,
  Maximize2,
  Minus,
  Play,
  Plus,
  RefreshCw,
  Sliders,
  Sparkles,
  Square,
  Table,
  Unlink,
  Upload,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type {
  A2lSymbolSummary,
  TopologyNode,
  XcpExperimentPanelConfig,
  XcpLiveValue,
  XcpSessionStatus,
  XcpSubWindowConfig,
  XcpSubWindowKind,
  XcpSysVarBinding,
  XcpWindowItem,
} from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";
import {
  CalibrationWindowBody,
  DEFAULT_XCP_SCOPE_VIEW_PREFS,
  MeasureWindowBody,
  XCP_SCOPE_PALETTE,
  type XcpScopeViewPrefs,
  YtOscilloscopeWindowBody,
} from "./XcpSubWindows";

interface XcpExperimentUiState {
  selectedWinId: string | null;
  scopePrefs: Record<string, XcpScopeViewPrefs>;
}

const DEFAULT_XCP_EXP_UI_STATE: XcpExperimentUiState = {
  selectedWinId: null,
  scopePrefs: {},
};

interface XcpExperimentPanelProps {
  nodeId?: string;
}

function basenameOf(p: string): string {
  if (!p) return "—";
  const parts = p.replace(/\\/g, "/").split("/");
  return parts[parts.length - 1] || p;
}

/** Auto-compute optimal width/height for a single MDI sub-window based on its content. */
function computeOptimalSize(win: XcpSubWindowConfig): { w: number; h: number } {
  if (win.kind === "oscilloscope") {
    return {
      w: Math.max(680, Math.min(1080, win.w)),
      h: Math.max(260, Math.min(440, 210 + Math.min(6, win.items.length) * 28)),
    };
  }
  const maxLen = win.items.reduce((acc, it) => Math.max(acc, it.symbol.length), 14);
  if (win.kind === "calibration") {
    const sliderCount = win.items.filter((i) => i.show_slider).length;
    return {
      w: Math.max(360, Math.min(720, Math.round(maxLen * 7.6 + 245))),
      h: Math.max(124, Math.min(480, 70 + Math.max(1, win.items.length) * 32 + sliderCount * 24)),
    };
  }
  return {
    w: Math.max(480, Math.min(860, Math.round(maxLen * 7.6 + 380))),
    h: Math.max(140, Math.min(460, 96 + Math.max(1, win.items.length) * 28)),
  };
}

interface MemoCalibrationPaneProps {
  nodeId: string;
  win: XcpSubWindowConfig;
  symbolMeta: Record<string, A2lSymbolSummary>;
  bindings: XcpSysVarBinding[];
  locked: boolean;
  readOnlyPage: boolean;
  refreshTick: number;
  onOpenPicker: (win: XcpSubWindowConfig) => void;
  onUpdateWindow: (winId: string, updater: (w: XcpSubWindowConfig) => XcpSubWindowConfig) => void;
  onToggleSysVar: (symbol: string, kind: "measurement" | "characteristic", existing?: XcpSysVarBinding) => void;
  onToast: (kind: "info" | "success" | "error", msg: string) => void;
}

const MemoCalibrationPane: React.FC<MemoCalibrationPaneProps> = React.memo(
  ({
    nodeId,
    win,
    symbolMeta,
    bindings,
    locked,
    readOnlyPage,
    refreshTick,
    onOpenPicker,
    onUpdateWindow,
    onToggleSysVar,
    onToast,
  }) => {
    const handleAdd = useCallback(() => onOpenPicker(win), [onOpenPicker, win]);
    const handleRemove = useCallback(
      (sym: string) =>
        onUpdateWindow(win.id, (w) => ({
          ...w,
          items: w.items.filter((i) => i.symbol !== sym),
        })),
      [onUpdateWindow, win.id]
    );
    const handleUpdate = useCallback(
      (sym: string, patch: Partial<XcpWindowItem>) =>
        onUpdateWindow(win.id, (w) => ({
          ...w,
          items: w.items.map((i) => (i.symbol === sym ? { ...i, ...patch } : i)),
        })),
      [onUpdateWindow, win.id]
    );
    const handleDone = useCallback((sym: string) => onToast("success", `已在线标定 ${sym}`), [onToast]);
    const handleErr = useCallback((m: string) => onToast("error", m), [onToast]);

    return (
      <CalibrationWindowBody
        nodeId={nodeId}
        win={win}
        symbolMeta={symbolMeta}
        bindings={bindings}
        locked={locked}
        readOnlyPage={readOnlyPage}
        refreshTick={refreshTick}
        onAddSymbolsClick={handleAdd}
        onRemoveItem={handleRemove}
        onUpdateItem={handleUpdate}
        onToggleSysVar={onToggleSysVar}
        onCalibrateDone={handleDone}
        onError={handleErr}
      />
    );
  }
);

export const XcpExperimentPanel: React.FC<XcpExperimentPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const openXcpSymbolPickerWindow = useCanxStore((s) => s.openXcpSymbolPickerWindow);
  const pushToast = useCanxStore((s) => s.pushToast);

  const node = useMemo(
    () =>
      project?.nodes.find((n) => n.id === nodeId && n.kind === "xcp_master") as
        | Extract<TopologyNode, { kind: "xcp_master" }>
        | undefined,
    [project, nodeId]
  );

  const [status, setStatus] = useState<XcpSessionStatus | null>(null);
  const [liveMap, setLiveMap] = useState<Record<string, XcpLiveValue>>({});
  const [symbolMeta, setSymbolMeta] = useState<Record<string, A2lSymbolSummary>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [calRefreshTick, setCalRefreshTick] = useState(0);
  const [uiState, setUiState] = useModuleUiState<XcpExperimentUiState>(
    nodeId ? `panel::${nodeId}::experiment` : "",
    DEFAULT_XCP_EXP_UI_STATE
  );

  // Ref-backed transient drag/resize geometry so dragging is 60fps smooth with ZERO React re-renders,
  // and concurrent liveMap/bringToFront renders never overwrite el.style mid-drag.
  const dragGeomRef = useRef<Record<string, { x: number; y: number; w: number; h: number }>>({});
  const winElRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const canvasRef = useRef<HTMLDivElement | null>(null);
  const requestedSymbolsRef = useRef<{ key: string; set: Set<string> }>({ key: "", set: new Set() });

  // Track calibration-relevant status fields so 60ms load/recording events never trigger redundant ECU calibration reads!
  const calStateKeyRef = useRef<string>("");

  const fetchStatus = useCallback(async () => {
    if (!nodeId) return;
    try {
      const st = await api.xcpGetStatus(nodeId);
      setStatus(st);
      const nextKey = `${st.state}|${st.active_page}|${st.consistency}|${st.calibration_locked}|${st.hex_path}|${st.hex_bytes}`;
      if (calStateKeyRef.current !== nextKey) {
        calStateKeyRef.current = nextKey;
        setCalRefreshTick((t) => t + 1);
      }
    } catch {
      // ignore transient
    }
  }, [nodeId]);

  useEffect(() => {
    fetchStatus();
    let unlisten: (() => void) | undefined;
    listen<string>("xcp-updated", (ev) => {
      if (!ev.payload || ev.payload === nodeId) {
        fetchStatus();
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [nodeId, fetchStatus]);

  // Only poll live values for symbols actually displayed in visible Measure/Oscilloscope windows!
  const activeMeasSymbols = useMemo(() => {
    if (!node) return [] as string[];
    const set = new Set<string>();
    for (const w of node.config.panel.windows) {
      if (!w.minimized && (w.kind === "measure" || w.kind === "oscilloscope")) {
        for (const it of w.items) set.add(it.symbol);
      }
    }
    return Array.from(set);
  }, [node]);
  const activeMeasKey = activeMeasSymbols.join("|");

  // Poll status & live measurement values ONLY while measuring or recording & window is visible (zero idle polling!)
  useEffect(() => {
    if (!nodeId || !status) return;
    const isMeasuring = status.state === "measuring";
    const isActive = isMeasuring || status.recording.active;
    if (!isActive) return;

    const statusTimer = window.setInterval(() => {
      if (document.visibilityState === "visible") fetchStatus();
    }, 600);

    let liveTimer: number | null = null;
    if (isMeasuring && activeMeasSymbols.length > 0) {
      const pull = () => {
        if (document.visibilityState !== "visible") return;
        api
          .xcpGetLiveValues(nodeId, activeMeasSymbols)
          .then((list) => {
            const next: Record<string, XcpLiveValue> = {};
            for (const v of list) next[v.symbol] = v;
            setLiveMap(next);
          })
          .catch(() => {});
      };
      pull();
      liveTimer = window.setInterval(pull, 120);
    }

    return () => {
      window.clearInterval(statusTimer);
      if (liveTimer !== null) window.clearInterval(liveTimer);
    };
  }, [nodeId, status?.state, status?.recording.active, activeMeasKey, fetchStatus]);

  // Fetch A2L metadata for all symbols currently displayed in panel windows (batched to avoid N IPC calls)
  const allPanelSymbolsKey = useMemo(() => {
    if (!node) return "";
    const set = new Set<string>();
    for (const w of node.config.panel.windows) {
      for (const it of w.items) set.add(it.symbol);
    }
    return Array.from(set).sort().join("|");
  }, [node]);

  const a2lSourcePath = status?.a2l?.source_path ?? "";

  useEffect(() => {
    if (!nodeId || !allPanelSymbolsKey || !status?.a2l) return;
    const cacheKey = `${nodeId}|${a2lSourcePath}`;
    if (requestedSymbolsRef.current.key !== cacheKey) {
      requestedSymbolsRef.current = { key: cacheKey, set: new Set() };
    }
    const requested = requestedSymbolsRef.current.set;
    const needed = allPanelSymbolsKey
      .split("|")
      .filter((s) => s && !symbolMeta[s] && !requested.has(s));
    if (needed.length === 0) return;
    needed.forEach((s) => requested.add(s));

    let cancelled = false;
    (async () => {
      const patch: Record<string, A2lSymbolSummary> = {};
      let remaining = needed;

      // Batch fetch first 500 symbols in a single IPC call when looking up >=3 symbols
      if (needed.length >= 3) {
        try {
          const batch = await api.xcpSearchSymbols(nodeId, "", "all", undefined, 0, 500);
          if (cancelled) return;
          const byName = new Map(batch.items.map((it) => [it.name, it]));
          const stillMissing: string[] = [];
          for (const sym of needed) {
            const hit = byName.get(sym);
            if (hit) patch[sym] = hit;
            else if (batch.total > batch.items.length) stillMissing.push(sym);
          }
          remaining = stillMissing;
        } catch {
          // fall back to individual lookups below
        }
      }

      if (remaining.length > 0 && !cancelled) {
        const found = await Promise.all(
          remaining.map((sym) =>
            api
              .xcpSearchSymbols(nodeId, sym, "all", undefined, 0, 10)
              .then((r) => r.items.find((i) => i.name === sym))
              .catch(() => undefined)
          )
        );
        if (cancelled) return;
        for (const f of found) {
          if (f) patch[f.name] = f;
        }
      }

      if (!cancelled && Object.keys(patch).length > 0) {
        setSymbolMeta((prev) => ({ ...prev, ...patch }));
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [nodeId, allPanelSymbolsKey, a2lSourcePath, status?.a2l]); // eslint-disable-line react-hooks/exhaustive-deps

  const nodeRef = useRef(node);
  nodeRef.current = node;

  const commitPanel = useCallback(
    async (nextPanel: XcpExperimentPanelConfig) => {
      const curNode = nodeRef.current;
      if (!curNode) return;
      await upsertNode({
        ...curNode,
        config: {
          ...curNode.config,
          panel: nextPanel,
        },
      });
    },
    [upsertNode]
  );

  const updateWindow = useCallback(
    async (winId: string, updater: (w: XcpSubWindowConfig) => XcpSubWindowConfig) => {
      const curNode = nodeRef.current;
      if (!curNode) return null;
      const curPanel = curNode.config.panel;
      const nextPanel: XcpExperimentPanelConfig = {
        ...curPanel,
        windows: curPanel.windows.map((w) => (w.id === winId ? updater(w) : w)),
      };
      await commitPanel(nextPanel);
      return nextPanel;
    },
    [commitPanel]
  );

  const openPickerForWindow = useCallback(
    (win: XcpSubWindowConfig) => {
      const curNode = nodeRef.current;
      if (!curNode) return;
      const kind = win.kind === "calibration" ? "characteristic" : "measurement";
      openXcpSymbolPickerWindow(curNode.id, curNode.name, win.id, win.title, kind);
    },
    [openXcpSymbolPickerWindow]
  );

  const handleToggleSysVar = useCallback(
    async (
      symbol: string,
      kind: "measurement" | "characteristic",
      existing?: XcpSysVarBinding
    ) => {
      const curNode = nodeRef.current;
      if (!curNode) return;
      try {
        if (existing) {
          await api.xcpUnbindSysvar(curNode.id, symbol, existing.sysvar_name);
          pushToast("info", `已删除 XCP 系统变量: ${existing.sysvar_name}`);
        } else {
          const b = await api.xcpBindSysvar(curNode.id, symbol, kind);
          pushToast("success", `已创建全局系统变量: ${b.sysvar_name}`);
        }
      } catch (e) {
        pushToast("error", String(e));
      }
    },
    [pushToast]
  );

  const updateScopePrefs = useCallback(
    (winId: string, patch: Partial<XcpScopeViewPrefs>) => {
      setUiState((prev) => {
        const cur = prev.scopePrefs?.[winId] ?? DEFAULT_XCP_SCOPE_VIEW_PREFS;
        return {
          ...prev,
          scopePrefs: {
            ...(prev.scopePrefs ?? {}),
            [winId]: { ...cur, ...patch },
          },
        };
      });
    },
    [setUiState]
  );

  if (!node) {
    return (
      <div className="panel-empty">
        未找到指定的 XCP 模块节点（{nodeId ?? "未知"}），该模组可能已被删除或移除。
      </div>
    );
  }

  const isNodeDisabled = node.config.enabled === false;
  const panel: XcpExperimentPanelConfig = node.config.panel;
  const windows = panel.windows;
  const scopeWindows = windows.filter((w) => w.kind === "oscilloscope");
  const isConnected = status?.state === "connected" || status?.state === "measuring";
  const isMeasuring = status?.state === "measuring";

  const nextZ = () => windows.reduce((m, w) => Math.max(m, w.z_index), 0) + 1;

  const bringToFront = (winId: string) => {
    setUiState((prev) =>
      prev.selectedWinId === winId ? prev : { ...prev, selectedWinId: winId }
    );
    const target = windows.find((w) => w.id === winId);
    const maxZ = windows.reduce((m, w) => Math.max(m, w.z_index), 0);
    if (!target || target.z_index === maxZ) return;
    commitPanel({
      ...panel,
      windows: windows.map((w) => (w.id === winId ? { ...w, z_index: maxZ + 1 } : w)),
    });
  };

  const addWindow = async (kind: XcpSubWindowKind, initialSymbols: string[] = []) => {
    const sameCount = windows.filter((w) => w.kind === kind).length + 1;
    const id = `xcp_win_${kind}_${Date.now().toString().slice(-4)}`;
    const title =
      kind === "measure"
        ? `Measure Window [${sameCount}]`
        : kind === "calibration"
        ? `Calibration Window [${sameCount}]`
        : `YT Oscilloscope [${sameCount}]`;
    const items: XcpWindowItem[] = initialSymbols.map((s, idx) => ({
      symbol: s,
      color: XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length],
      visible: true,
      show_slider: false,
    }));
    const offset = (windows.length % 5) * 28;
    const newWin: XcpSubWindowConfig = {
      id,
      kind,
      title,
      x: 16 + offset,
      y: kind === "oscilloscope" ? 280 + offset : 16 + offset,
      w: kind === "oscilloscope" ? 740 : kind === "calibration" ? 410 : 540,
      h: kind === "oscilloscope" ? 310 : 220,
      z_index: nextZ(),
      minimized: false,
      items,
      scope_options:
        kind === "oscilloscope"
          ? { time_window_sec: 15, layout_mode: "separate", show_points: false }
          : null,
    };
    setUiState((prev) => ({ ...prev, selectedWinId: id }));
    const nextPanel: XcpExperimentPanelConfig = { ...panel, windows: [...windows, newWin] };
    await commitPanel(nextPanel);
    return nextPanel;
  };

  const reconcileActiveAcquisition = async (
    nextPanel: XcpExperimentPanelConfig,
    successToast?: string
  ) => {
    if (!isMeasuring) return;
    const curNode = nodeRef.current ?? node;
    const hasMeasItems =
      nextPanel.windows.some(
        (w) => (w.kind === "measure" || w.kind === "oscilloscope") && w.items.length > 0
      ) ||
      curNode.config.sysvar_bindings.some((b) => b.symbol_kind === "measurement");
    try {
      if (hasMeasItems) {
        const st = await api.xcpStartDaq(curNode.id);
        setStatus(st);
        if (successToast) pushToast("info", successToast);
      } else {
        const st = await api.xcpStopDaq(curNode.id);
        setStatus(st);
        pushToast("info", "面板已无观测量，已自动停止 XCP 采集");
      }
    } catch (e) {
      pushToast("error", `热更新采样配置失败: ${String(e)}`);
    }
  };

  const removeWindow = async (winId: string) => {
    setUiState((prev) => {
      const nextScopePrefs = { ...(prev.scopePrefs ?? {}) };
      delete nextScopePrefs[winId];
      return {
        ...prev,
        selectedWinId: prev.selectedWinId === winId ? null : prev.selectedWinId,
        scopePrefs: nextScopePrefs,
      };
    });
    const nextPanel: XcpExperimentPanelConfig = {
      ...panel,
      windows: windows.filter((w) => w.id !== winId),
    };
    await commitPanel(nextPanel);
    await reconcileActiveAcquisition(nextPanel);
  };

  const autoFitWindow = async (win: XcpSubWindowConfig) => {
    const opt = computeOptimalSize(win);
    await updateWindow(win.id, (w) => ({ ...w, w: opt.w, h: opt.h }));
  };

  const autoOptimizeAllWindows = async () => {
    try {
      await api.xcpEditPanel(node.id, { action: "auto_layout" });
      pushToast("info", "已自动优化所有窗口大小与防重叠排布");
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const applyMeasureSamplingChange = async (
    winId: string,
    updater: (items: XcpWindowItem[]) => XcpWindowItem[]
  ) => {
    const nextPanel = await updateWindow(winId, (w) => ({ ...w, items: updater(w.items) }));
    if (nextPanel) {
      await reconcileActiveAcquisition(nextPanel, "已实时热更新 XCP 采样方式与采样率");
    }
  };

  const sendMeasureToScope = async (symbol: string, targetScopeId?: string) => {
    if (!targetScopeId) {
      const nextPanel = await addWindow("oscilloscope", [symbol]);
      pushToast("info", `已创建示波器窗口并添加信号 ${symbol}`);
      await reconcileActiveAcquisition(nextPanel);
      return;
    }
    const nextPanel = await updateWindow(targetScopeId, (w) => {
      if (w.items.some((i) => i.symbol === symbol)) return { ...w, minimized: false };
      return {
        ...w,
        minimized: false,
        items: [
          ...w.items,
          {
            symbol,
            color: XCP_SCOPE_PALETTE[w.items.length % XCP_SCOPE_PALETTE.length],
            visible: true,
            show_slider: false,
          },
        ],
      };
    });
    pushToast("success", `已将 ${symbol} 放入示波器`);
    if (nextPanel) {
      await reconcileActiveAcquisition(nextPanel);
    }
  };

  const startMove = (e: React.MouseEvent, win: XcpSubWindowConfig) => {
    if ((e.target as HTMLElement).closest("button")) return;
    e.preventDefault();
    bringToFront(win.id);
    const startX = e.clientX;
    const startY = e.clientY;
    const orig = { x: win.x, y: win.y, w: win.w, h: win.h };
    let latest = orig;

    const onMove = (ev: MouseEvent) => {
      latest = {
        ...orig,
        x: Math.max(0, orig.x + (ev.clientX - startX)),
        y: Math.max(0, orig.y + (ev.clientY - startY)),
      };
      dragGeomRef.current[win.id] = latest;
      const el = winElRefs.current[win.id];
      if (el) {
        el.style.left = `${latest.x}px`;
        el.style.top = `${latest.y}px`;
      }
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      delete dragGeomRef.current[win.id];
      if (latest.x !== orig.x || latest.y !== orig.y) {
        updateWindow(win.id, (w) => ({ ...w, x: Math.round(latest.x), y: Math.round(latest.y) }));
      }
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const startResize = (e: React.MouseEvent, win: XcpSubWindowConfig) => {
    e.preventDefault();
    e.stopPropagation();
    bringToFront(win.id);
    const startX = e.clientX;
    const startY = e.clientY;
    const orig = { x: win.x, y: win.y, w: win.w, h: win.h };
    let latest = orig;

    const onMove = (ev: MouseEvent) => {
      latest = {
        ...orig,
        w: Math.max(240, orig.w + (ev.clientX - startX)),
        h: Math.max(100, orig.h + (ev.clientY - startY)),
      };
      dragGeomRef.current[win.id] = latest;
      const el = winElRefs.current[win.id];
      if (el) {
        el.style.width = `${latest.w}px`;
        el.style.height = `${latest.h}px`;
      }
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      delete dragGeomRef.current[win.id];
      if (latest.w !== orig.w || latest.h !== orig.h) {
        updateWindow(win.id, (w) => ({ ...w, w: Math.round(latest.w), h: Math.round(latest.h) }));
      }
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const handleRecordingToggle = async () => {
    try {
      if (status?.recording.active) {
        const res = await api.xcpStopRecording(node.id);
        pushToast("success", `MDF4 录制已完成 (${res.sample_count} 样本): ${res.file_path}`);
      } else {
        const res = await api.xcpStartRecording(node.id);
        pushToast("info", `已开始录制 MDF4 (${res.channel_count} 通道)`);
      }
      await fetchStatus();
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleSync = async (dir: "hex_to_ecu" | "ecu_to_panel") => {
    setBusy(dir === "hex_to_ecu" ? "HEX → ECU 同步中..." : "ECU → 面板同步中...");
    try {
      const st =
        dir === "hex_to_ecu"
          ? await api.xcpSyncHexToEcu(node.id)
          : await api.xcpSyncEcuToPanel(node.id);
      setStatus(st);
      setCalRefreshTick((t) => t + 1);
      pushToast(
        "success",
        dir === "hex_to_ecu" ? "已将 HEX 数据同步至 ECU，标定功能已恢复" : "已将 ECU 数据同步至面板，标定功能已恢复"
      );
    } catch (e) {
      pushToast("error", `同步失败: ${String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleExportConfig = async () => {
    const out = await saveDialog({
      title: "导出 XCP 变量与实验面板配置",
      defaultPath: `${node.name}_experiment.xcpcfg.json`,
      filters: [{ name: "XCP Config", extensions: ["json", "yaml"] }],
    });
    if (!out) return;
    try {
      await api.xcpExportConfig(node.id, out);
      pushToast("success", `配置已导出至 ${out}`);
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleImportConfig = async () => {
    const inp = await openDialog({
      title: "导入 XCP 变量与实验面板配置",
      filters: [{ name: "XCP Config", extensions: ["json", "yaml", "yml"] }],
    });
    if (!inp || typeof inp !== "string") return;
    try {
      const res = await api.xcpImportConfig(node.id, inp, "replace");
      pushToast(
        "success",
        `已导入 ${res.imported_windows} 个子窗口与 ${res.imported_sysvars} 个 XCP 系统变量`
      );
      setCalRefreshTick((t) => t + 1);
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const visibleWindows = windows.filter((w) => !w.minimized);
  const minimizedWindows = windows.filter((w) => w.minimized);

  return (
    <div className="xcp-exp-shell">
      {/* Row 1: ETAS INCA-style Experiment Header (XCP:1 | A2L | WP/RP | HEX | Diff | Load) */}
      <div className="xcp-exp-header">
        <div className="xcp-exp-ecu-box">
          <div style={{ fontWeight: 700, fontSize: 11.5, display: "flex", alignItems: "center", gap: 5 }}>
            <Gauge size={13} color="#005fb8" />
            <span>XCP:{node.name}</span>
          </div>
          <div className="mono" style={{ fontSize: 10.5, color: "#475569" }}>
            {status?.a2l?.module_name || basenameOf(node.config.a2l_path)}
          </div>
        </div>

        <div className="xcp-exp-page-box">
          <label className="xcp-page-radio">
            <input
              type="radio"
              name="xcp-page"
              checked={(status?.active_page ?? "wp") === "wp"}
              onChange={() =>
                api
                  .xcpSwitchPage(node.id, "wp")
                  .then((st) => {
                    setStatus(st);
                    setCalRefreshTick((t) => t + 1);
                  })
                  .catch((e) => pushToast("error", String(e)))
              }
            />
            <strong>WP:</strong> <span className="mono">{basenameOf(node.config.hex_path)}</span>
            {status?.hex_dirty ? <span style={{ color: "#d97706" }}>*</span> : null}
          </label>
          <label className="xcp-page-radio">
            <input
              type="radio"
              name="xcp-page"
              checked={status?.active_page === "rp"}
              onChange={() =>
                api
                  .xcpSwitchPage(node.id, "rp")
                  .then((st) => {
                    setStatus(st);
                    setCalRefreshTick((t) => t + 1);
                  })
                  .catch((e) => pushToast("error", String(e)))
              }
            />
            <strong>RP:</strong> <span className="mono">{basenameOf(node.config.hex_path)}</span>
          </label>
        </div>

        <div className="xcp-exp-diff-box">
          <span
            className="mono"
            style={{
              fontWeight: 700,
              fontSize: 12,
              color: (status?.diff_count ?? 0) > 0 ? "#b91c1c" : "#15803d",
            }}
          >
            Diff: {status?.diff_count ?? 0}
          </span>
          <button
            className="btn btn-xs"
            disabled={!isConnected || Boolean(busy)}
            onClick={() =>
              api
                .xcpCheckConsistency(node.id)
                .then((st) => setStatus(st))
                .catch((e) => pushToast("error", String(e)))
            }
            title="校验 HEX 与 ECU 数据一致性"
          >
            <RefreshCw size={11} />
          </button>
        </div>

        {/* Action Toolbar */}
        <div className="xcp-exp-actions">
          <button
            className={`btn btn-xs ${isConnected ? "btn-stop" : "btn-run"}`}
            disabled={Boolean(busy) || (isNodeDisabled && !isConnected)}
            onClick={() => {
              setBusy(isConnected ? "断开中..." : "连接中...");
              (isConnected ? api.xcpDisconnect(node.id) : api.xcpConnect(node.id))
                .then((st) => {
                  setStatus(st);
                  setCalRefreshTick((t) => t + 1);
                })
                .catch((e) => pushToast("error", String(e)))
                .finally(() => setBusy(null));
            }}
          >
            {isConnected ? <Unlink size={12} /> : <Link2 size={12} />}
            {isConnected ? "断开" : "连接"}
          </button>

          <button
            className="btn btn-xs"
            disabled={!isConnected || Boolean(busy) || isNodeDisabled}
            onClick={() => {
              (isMeasuring ? api.xcpStopDaq(node.id) : api.xcpStartDaq(node.id))
                .then(setStatus)
                .catch((e) => pushToast("error", String(e)));
            }}
          >
            {isMeasuring ? <Square size={11} /> : <Play size={11} />}
            {isMeasuring ? "停止观测" : "开始观测"}
          </button>

          <button
            className={`btn btn-xs ${status?.recording.active ? "btn-stop" : ""}`}
            disabled={isNodeDisabled && !status?.recording.active}
            onClick={handleRecordingToggle}
            title="录制 MDF4 (.mf4) 日志，与 XCP 模块配置页面同步"
          >
            <Circle
              size={10}
              fill={status?.recording.active ? "#ffffff" : "#dc2626"}
              color={status?.recording.active ? "#ffffff" : "#dc2626"}
            />
            {status?.recording.active
              ? `停止录制 ${status.recording.elapsed_sec.toFixed(1)}s`
              : "录制 Log"}
          </button>

          <div className="xcp-toolbar-sep" />

          <button className="btn btn-xs" onClick={() => addWindow("measure")}>
            <Table size={11} /> + 观测窗口
          </button>
          <button className="btn btn-xs" onClick={() => addWindow("calibration")}>
            <Sliders size={11} /> + 标定窗口
          </button>
          <button className="btn btn-xs" onClick={() => addWindow("oscilloscope")}>
            <Activity size={11} /> + YT 示波器
          </button>
          <button className="btn btn-xs" onClick={autoOptimizeAllWindows} title="自动优化全部子窗口尺寸并整齐排布">
            <Sparkles size={11} /> 自动优化窗口
          </button>

          <div className="xcp-toolbar-sep" />

          <button className="btn btn-xs" onClick={handleImportConfig} title="导入 XCP 变量与面板配置">
            <Upload size={11} /> 导入
          </button>
          <button className="btn btn-xs" onClick={handleExportConfig} title="导出 XCP 变量与面板配置">
            <Download size={11} /> 导出
          </button>
        </div>
      </div>

      {isNodeDisabled && (
        <div className="xcp-disabled-banner" style={{ margin: "4px 6px 0" }}>
          <AlertTriangle size={14} color="#d97706" />
          <span>
            模组已停用（Disabled）：连接、DAQ 采集与在线标定已暂停。请在主拓扑画布选中此 XCP 模组后按 Space 或右键启用。
          </span>
        </div>
      )}

      {/* Consistency Mismatch Lock Banner */}
      {status?.calibration_locked && (
        <div className="xcp-lock-banner">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <AlertTriangle size={15} color="#b91c1c" />
            <span>
              <strong>检测到 HEX 与 ECU 标定数据不一致（Diff: {status.diff_count}）</strong>
              — 在线标定已自动关闭，请选择同步方向以恢复标定：
            </span>
          </div>
          <div style={{ display: "flex", gap: 6 }}>
            <button
              className="btn btn-xs btn-primary"
              disabled={Boolean(busy)}
              onClick={() => handleSync("hex_to_ecu")}
            >
              HEX 数据同步给 ECU
            </button>
            <button
              className="btn btn-xs"
              disabled={Boolean(busy)}
              onClick={() => handleSync("ecu_to_panel")}
            >
              ECU 数据同步给面板
            </button>
          </div>
        </div>
      )}

      {/* Free MDI Experiment Canvas (INCA style light metallic workspace) */}
      <div ref={canvasRef} className="xcp-mdi-canvas">
        {visibleWindows.length === 0 && (
          <div className="xcp-canvas-watermark">
            <LayoutGrid size={36} color="#94a3b8" />
            <div style={{ fontSize: 14, fontWeight: 600, color: "#475569" }}>XCP 空白实验面板</div>
            <div style={{ fontSize: 12, color: "#64748b" }}>
              点击顶栏「+ 观测窗口」「+ 标定窗口」「+ YT 示波器」自由搭建您的 INCA 风格实验台，或让 AI Agent 通过 MCP 直接编排
            </div>
          </div>
        )}

        {visibleWindows.map((win) => {
          const g = dragGeomRef.current[win.id] ?? { x: win.x, y: win.y, w: win.w, h: win.h };
          return (
            <div
              key={win.id}
              ref={(el) => {
                winElRefs.current[win.id] = el;
              }}
              className={`xcp-mdi-win xcp-mdi-win-${win.kind}`}
              style={{
                left: g.x,
                top: g.y,
                width: g.w,
                height: g.h,
                zIndex: win.z_index,
                borderColor: uiState.selectedWinId === win.id ? "#005fb8" : undefined,
              }}
              onMouseDown={() => bringToFront(win.id)}
            >
              {/* Draggable Sub-Window Title Bar */}
              <div className="xcp-mdi-titlebar" onMouseDown={(e) => startMove(e, win)}>
                <span className="xcp-mdi-title">
                  {win.kind === "calibration" && status?.calibration_locked && (
                    <Lock size={11} color="#b91c1c" style={{ marginRight: 4 }} />
                  )}
                  {win.title}
                </span>
                <div className="xcp-mdi-win-btns">
                  <button
                    className="xcp-win-btn"
                    title={win.kind === "calibration" ? "添加标定量（独立搜索窗口）" : "添加观测量（独立搜索窗口）"}
                    onClick={() => openPickerForWindow(win)}
                  >
                    <Plus size={11} />
                  </button>
                  <button
                    className="xcp-win-btn"
                    title="自动优化此窗口大小"
                    onClick={() => autoFitWindow(win)}
                  >
                    <Maximize2 size={10} />
                  </button>
                  <button
                    className="xcp-win-btn"
                    title="最小化到底部栏"
                    onClick={() => updateWindow(win.id, (w) => ({ ...w, minimized: true }))}
                  >
                    <Minus size={11} />
                  </button>
                  <button
                    className="xcp-win-btn danger"
                    title="关闭窗口"
                    onClick={() => removeWindow(win.id)}
                  >
                    <X size={11} />
                  </button>
                </div>
              </div>

              {/* Sub-Window Body */}
              {win.kind === "measure" && (
                <MeasureWindowBody
                  win={win}
                  liveMap={liveMap}
                  symbolMeta={symbolMeta}
                  bindings={node.config.sysvar_bindings}
                  scopeWindows={scopeWindows}
                  daqEvents={status?.a2l?.xcp_params?.events ?? []}
                  defaultAcqMode={node.config.protocol.acquisition_mode}
                  defaultEventChannel={node.config.protocol.default_event_channel}
                  defaultPollingMs={node.config.protocol.polling_period_ms}
                  onAddSymbolsClick={() => openPickerForWindow(win)}
                  onRemoveItem={(sym) =>
                    applyMeasureSamplingChange(win.id, (items) =>
                      items.filter((i) => i.symbol !== sym)
                    )
                  }
                  onUpdateItem={(sym, patch) =>
                    applyMeasureSamplingChange(win.id, (items) =>
                      items.map((i) => (i.symbol === sym ? { ...i, ...patch } : i))
                    )
                  }
                  onBatchUpdateItems={(patch) =>
                    applyMeasureSamplingChange(win.id, (items) =>
                      items.map((i) => ({ ...i, ...patch }))
                    )
                  }
                  onSendToScope={sendMeasureToScope}
                  onToggleSysVar={handleToggleSysVar}
                />
              )}

              {win.kind === "calibration" && (
                <MemoCalibrationPane
                  nodeId={node.id}
                  win={win}
                  symbolMeta={symbolMeta}
                  bindings={node.config.sysvar_bindings}
                  locked={Boolean(status?.calibration_locked) || isNodeDisabled}
                  readOnlyPage={status?.active_page === "rp"}
                  refreshTick={calRefreshTick}
                  onOpenPicker={openPickerForWindow}
                  onUpdateWindow={updateWindow}
                  onToggleSysVar={handleToggleSysVar}
                  onToast={pushToast}
                />
              )}

              {win.kind === "oscilloscope" && (
                <YtOscilloscopeWindowBody
                  nodeId={node.id}
                  win={win}
                  isMeasuring={isMeasuring}
                  liveMap={liveMap}
                  viewPrefs={uiState.scopePrefs?.[win.id] ?? DEFAULT_XCP_SCOPE_VIEW_PREFS}
                  onUpdateViewPrefs={(patch) => updateScopePrefs(win.id, patch)}
                  onDropSymbol={(sym) => sendMeasureToScope(sym, win.id)}
                  onAddSymbolsClick={() => openPickerForWindow(win)}
                  onRemoveItem={async (sym) => {
                    const nextPanel = await updateWindow(win.id, (w) => ({
                      ...w,
                      items: w.items.filter((i) => i.symbol !== sym),
                    }));
                    if (nextPanel) {
                      await reconcileActiveAcquisition(nextPanel);
                    }
                  }}
                  onToggleVisible={(sym) =>
                    updateWindow(win.id, (w) => ({
                      ...w,
                      items: w.items.map((i) => (i.symbol === sym ? { ...i, visible: !i.visible } : i)),
                    }))
                  }
                  onUpdateScopeOptions={(patch) =>
                    updateWindow(win.id, (w) => ({
                      ...w,
                      scope_options: {
                        time_window_sec: w.scope_options?.time_window_sec ?? 15,
                        layout_mode: w.scope_options?.layout_mode ?? "separate",
                        show_points: w.scope_options?.show_points ?? false,
                        ...patch,
                      },
                    }))
                  }
                />
              )}

              {/* Bottom-Right Resize Grip */}
              <div className="xcp-mdi-resize-handle" onMouseDown={(e) => startResize(e, win)} />
            </div>
          );
        })}
      </div>

      {/* Minimized Sub-Windows Dock Bar (ETAS INCA style bottom strip) */}
      {minimizedWindows.length > 0 && (
        <div className="xcp-minimized-bar">
          {minimizedWindows.map((w) => (
            <button
              key={w.id}
              className="xcp-min-tab"
              onClick={() => updateWindow(w.id, (item) => ({ ...item, minimized: false, z_index: nextZ() }))}
            >
              {w.title}
            </button>
          ))}
        </div>
      )}

      {/* INCA-style Bottom Status Bar */}
      <div className="xcp-exp-statusbar">
        <span>
          {isMeasuring ? "Visualization on (DAQ active)" : isConnected ? "Connected (Idle)" : "Disconnected"} /{" "}
          {status?.recording.active
            ? `MDF4 Rec. active (${status.recording.elapsed_sec.toFixed(1)}s, ${status.recording.sample_count} samples)`
            : "Default rec. stopped"}
        </span>
        <span className="mono" style={{ marginLeft: "auto" }}>
          XCP Load: {(status?.load.bus_load_pct ?? 0).toFixed(2)}% · DTO {(status?.load.dto_fps ?? 0).toFixed(0)} fps ·
          SysVars: {node.config.sysvar_bindings.length}
          {busy ? ` · ${busy}` : ""}
        </span>
      </div>
    </div>
  );
};
