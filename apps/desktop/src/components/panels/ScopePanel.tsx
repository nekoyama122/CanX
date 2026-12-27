import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Camera,
  CircleDot,
  Crosshair,
  Grid3X3,
  Layers,
  Magnet,
  Maximize2,
  MoveVertical,
  Pause,
  Play,
  Plus,
  RotateCcw,
  Rows3,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { ScopePoint, ScopeSeriesWindow, ScopeSignalBinding } from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";
import {
  SignalSearchModal,
  type ConnectedBusRef,
  type SignalCandidate,
} from "./SignalSearchModal";
import "./scopePanelOverrides.css";

// High-contrast industrial oscilloscope trace palette (Vector CANoe / Tektronix light-bg optimized)
const PALETTE = [
  "#005fb8",
  "#167936",
  "#c62828",
  "#b86200",
  "#5e35b1",
  "#00838f",
  "#111827",
  "#ad1457",
  "#2e7d32",
  "#4e342e",
  "#1565c0",
  "#e65100",
];

const PAD_L = 82;
const PAD_R = 16;
const CURSOR_BAR_H = 24;
const X_AXIS_H = 30;
const MIN_SEPARATE_PANE_H = 132;
const PANE_HDR_H = 21;
const PANE_PAD_B = 8;

type LayoutMode = "separate" | "overlay";
type CursorId = "c1" | "c2";

interface YRange {
  yMin: number;
  yMax: number;
}

interface PaneLayout {
  key: string;
  binding: ScopeSignalBinding;
  top: number;
  height: number;
  plotTop: number;
  plotHeight: number;
  domain: YRange;
}

interface HoverInfo {
  x: number;
  y: number;
  tSec: number;
  paneKey: string;
  nearestPoint: ScopePoint | null;
}

interface ScopePanelProps {
  nodeId?: string;
}

function niceStep(range: number, targetTicks: number): number {
  if (range <= 0 || !Number.isFinite(range)) return 1;
  const rough = range / Math.max(1, targetTicks);
  const mag = Math.pow(10, Math.floor(Math.log10(rough)));
  const norm = rough / mag;
  const nice = norm <= 1.5 ? 1 : norm <= 3 ? 2 : norm <= 7 ? 5 : 10;
  return nice * mag;
}

function formatAxisNumber(v: number): string {
  if (!Number.isFinite(v)) return "0";
  if (Math.abs(v) < 1e-12) return "0";
  const abs = Math.abs(v);
  if (abs >= 10000) return v.toFixed(0);
  if (abs >= 100) return Number(v.toFixed(1)).toString();
  if (abs >= 1) return Number(v.toFixed(2)).toString();
  return Number(v.toFixed(3)).toString();
}

function formatValue(v: number | null | undefined): string {
  if (v == null || !Number.isFinite(v)) return "—";
  const abs = Math.abs(v);
  if (abs >= 1000) return v.toFixed(1);
  if (abs >= 10) return v.toFixed(2);
  return v.toFixed(3);
}

function formatDeltaTime(dtSec: number, opts?: { signed?: boolean; compact?: boolean }): string {
  const sign = opts?.signed ? (dtSec >= 0 ? "+" : "-") : "";
  const abs = Math.abs(dtSec);
  if (abs < 1e-6) return `${sign}0.00 ms`;
  if (abs < 1e-3) return `${sign}${(abs * 1e6).toFixed(1)} µs`;
  if (abs < 1.0) {
    const msStr = `${sign}${(abs * 1000).toFixed(2)} ms`;
    return opts?.compact ? msStr : `${msStr} (${sign}${abs.toFixed(4)} s)`;
  }
  const sStr = `${sign}${abs.toFixed(4)} s`;
  return opts?.compact ? sStr : `${sStr} (${(abs * 1000).toFixed(1)} ms)`;
}

function computeFitRange(dMin: number, dMax: number): YRange {
  if (!Number.isFinite(dMin) || !Number.isFinite(dMax)) {
    return { yMin: 0, yMax: 100 };
  }
  const diff = dMax - dMin;
  if (diff < 1e-9) {
    const pad = Math.abs(dMin) < 1e-9 ? 1 : Math.max(0.5, Math.abs(dMin) * 0.12);
    return { yMin: dMin - pad, yMax: dMax + pad };
  }
  const pad = diff * 0.08;
  return { yMin: dMin - pad, yMax: dMax + pad };
}

/**
 * Strictly monotonic Y-axis update: range can ONLY expand to accommodate new extremes, never shrink.
 * Uses generous expansion headroom (20%) so live ramp signals don't micro-rescale Y on every frame.
 */
function expandYRangeMonotonic(prev: YRange | undefined, dMin: number, dMax: number): YRange {
  if (!Number.isFinite(dMin) || !Number.isFinite(dMax)) {
    return prev ?? { yMin: 0, yMax: 100 };
  }
  if (!prev) {
    return computeFitRange(dMin, dMax);
  }
  let nextMin = prev.yMin;
  let nextMax = prev.yMax;
  const combinedSpan = Math.max(nextMax - nextMin, dMax - dMin);
  const pad =
    combinedSpan > 1e-9 ? combinedSpan * 0.20 : Math.max(0.5, Math.abs(dMax) * 0.20);
  if (dMin < nextMin) {
    nextMin = dMin - pad;
  }
  if (dMax > nextMax) {
    nextMax = dMax + pad;
  }
  if (nextMin === prev.yMin && nextMax === prev.yMax) {
    return prev;
  }
  return { yMin: nextMin, yMax: nextMax };
}

function niceCeilTime(span: number): number {
  if (span <= 5) return 5;
  const step = niceStep(span, 4);
  return Math.ceil(span / step) * step;
}

function sampleAtTime(points: ScopePoint[], tSec: number, stepMode: boolean): number | null {
  if (points.length === 0) return null;
  if (tSec < points[0].t_sec) return null;
  if (tSec >= points[points.length - 1].t_sec) return points[points.length - 1].value;
  let lo = 0;
  let hi = points.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (points[mid].t_sec <= tSec) lo = mid;
    else hi = mid;
  }
  if (stepMode) return points[lo].value;
  const dt = points[hi].t_sec - points[lo].t_sec;
  if (dt <= 0) return points[lo].value;
  const ratio = (tSec - points[lo].t_sec) / dt;
  return points[lo].value + ratio * (points[hi].value - points[lo].value);
}

function findNearestPoint(points: ScopePoint[], tSec: number): ScopePoint | null {
  if (points.length === 0) return null;
  if (tSec <= points[0].t_sec) return points[0];
  if (tSec >= points[points.length - 1].t_sec) return points[points.length - 1];
  let lo = 0;
  let hi = points.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (points[mid].t_sec <= tSec) lo = mid;
    else hi = mid;
  }
  return Math.abs(points[lo].t_sec - tSec) <= Math.abs(points[hi].t_sec - tSec)
    ? points[lo]
    : points[hi];
}

function getWindowDataExtents(points: ScopePoint[], minT: number, maxT: number): [number, number] | null {
  if (points.length === 0) return null;
  let minV = Infinity;
  let maxV = -Infinity;
  let count = 0;
  for (const p of points) {
    if (p.t_sec >= minT && p.t_sec <= maxT) {
      if (p.value < minV) minV = p.value;
      if (p.value > maxV) maxV = p.value;
      count++;
    }
  }
  if (count === 0) {
    // Fallback to boundary hold value if signal was last updated just before minT
    for (let i = points.length - 1; i >= 0; i--) {
      if (points[i].t_sec <= maxT) {
        minV = points[i].value;
        maxV = points[i].value;
        count = 1;
        break;
      }
    }
  }
  if (count === 0) return null;
  return [minV, maxV];
}

function ensureCanvasSize(
  canvas: HTMLCanvasElement,
  cssW: number,
  cssH: number,
  dpr: number,
  minH = 1
): CanvasRenderingContext2D | null {
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  const targetW = Math.max(100, Math.floor(cssW * dpr));
  const targetH = Math.max(minH, Math.floor(cssH * dpr));
  if (canvas.width !== targetW || canvas.height !== targetH) {
    canvas.width = targetW;
    canvas.height = targetH;
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, cssW, cssH);
  return ctx;
}

function computeScopeResultSig(arr: ScopeSeriesWindow[]): string {
  if (arr.length === 0) return "empty";
  let sig = String(arr.length);
  for (let i = 0; i < arr.length; i++) {
    const s = arr[i];
    const pts = s.points;
    const first = pts[0];
    const last = pts[pts.length - 1];
    sig += `|${s.key}:${s.min_t_sec ?? ""}:${s.max_t_sec ?? ""}:${s.total_points ?? pts.length}:${pts.length}:${first ? `${first.t_sec},${first.value}` : ""}:${last ? `${last.t_sec},${last.value}` : ""}:${s.latest ?? ""}`;
  }
  return sig;
}

interface ScopeUiState {
  selectedKey: string | null;
  paused: boolean;
  manualViewRange: { minT: number; maxT: number } | null;
  windowSec: number;
  layoutMode: LayoutMode;
  showPoints: boolean;
  scrollMode: "sweep" | "roll";
  stepMode: boolean;
  showGrid: boolean;
  cursorMode: boolean;
  snapToSample: boolean;
  cursor1T: number | null;
  cursor2T: number | null;
  activeCursor: CursorId;
  leftWidth: number;
}

const DEFAULT_SCOPE_UI_STATE: ScopeUiState = {
  selectedKey: null,
  paused: false,
  manualViewRange: null,
  windowSec: 15,
  layoutMode: "separate",
  showPoints: true,
  scrollMode: "roll",
  stepMode: true,
  showGrid: true,
  cursorMode: false,
  snapToSample: false,
  cursor1T: null,
  cursor2T: null,
  activeCursor: "c1",
  leftWidth: 340,
};

export const ScopePanel: React.FC<ScopePanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const measurementState = useCanxStore((s) => s.measurementState);
  const replays = useCanxStore((s) => s.replays);
  const replayRevision = useCanxStore((s) => s.replayRevision);
  const sysvarRevision = useCanxStore((s) => s.sysvarRevision);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const pushToast = useCanxStore((s) => s.pushToast);

  const scopeNode = useMemo(
    () =>
      project?.nodes.find((n) => (nodeId ? n.id === nodeId : n.kind === "oscilloscope")) ?? null,
    [project, nodeId]
  );

  const isDisabled = scopeNode?.kind === "oscilloscope" && scopeNode.config.enabled === false;
  const uiKey = scopeNode ? `panel::${scopeNode.id}` : nodeId ? `panel::${nodeId}` : "";
  const [uiState, setUiState, { loaded: uiLoaded }] = useModuleUiState<ScopeUiState>(
    uiKey,
    DEFAULT_SCOPE_UI_STATE
  );

  const {
    selectedKey,
    paused,
    manualViewRange,
    windowSec,
    layoutMode,
    showPoints,
    scrollMode,
    stepMode,
    showGrid,
    cursorMode,
    snapToSample,
    cursor1T,
    cursor2T,
    activeCursor,
    leftWidth,
  } = uiState;

  const setUiField = useCallback(
    <K extends keyof ScopeUiState>(
      field: K,
      valOrFn: ScopeUiState[K] | ((prev: ScopeUiState[K]) => ScopeUiState[K])
    ) => {
      setUiState((prev) => {
        const nextVal =
          typeof valOrFn === "function"
            ? (valOrFn as (p: ScopeUiState[K]) => ScopeUiState[K])(prev[field])
            : valOrFn;
        if (Object.is(prev[field], nextVal)) return prev;
        return { ...prev, [field]: nextVal };
      });
    },
    [setUiState]
  );

  const setSelectedKey = useCallback((v: string | null) => setUiField("selectedKey", v), [setUiField]);
  const setPaused = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("paused", v), [setUiField]);
  const setManualViewRange = useCallback(
    (v: { minT: number; maxT: number } | null) => setUiField("manualViewRange", v),
    [setUiField]
  );
  const setWindowSec = useCallback((v: number | ((p: number) => number)) => setUiField("windowSec", v), [setUiField]);
  const setLayoutMode = useCallback((v: LayoutMode) => setUiField("layoutMode", v), [setUiField]);
  const setShowPoints = useCallback((v: boolean) => setUiField("showPoints", v), [setUiField]);
  const setScrollMode = useCallback(
    (v: "sweep" | "roll" | ((p: "sweep" | "roll") => "sweep" | "roll")) => setUiField("scrollMode", v),
    [setUiField]
  );
  const setStepMode = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("stepMode", v), [setUiField]);
  const setShowGrid = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showGrid", v), [setUiField]);
  const setCursorMode = useCallback((v: boolean) => setUiField("cursorMode", v), [setUiField]);
  const setSnapToSample = useCallback(
    (v: boolean | ((p: boolean) => boolean)) => setUiField("snapToSample", v),
    [setUiField]
  );
  const setCursor1T = useCallback((v: number | null) => setUiField("cursor1T", v), [setUiField]);
  const setCursor2T = useCallback((v: number | null) => setUiField("cursor2T", v), [setUiField]);
  const setActiveCursor = useCallback((v: CursorId) => setUiField("activeCursor", v), [setUiField]);
  const setLeftWidth = useCallback((v: number) => setUiField("leftWidth", v), [setUiField]);

  // Strictly determine connected buses for this Oscilloscope node
  const connectedBuses = useMemo<ConnectedBusRef[]>(() => {
    if (!project || !scopeNode) return [];
    const busIds = new Set<string>();
    for (const e of project.edges) {
      const peer = e.source === scopeNode.id ? e.target : e.target === scopeNode.id ? e.source : null;
      if (peer && project.nodes.some((n) => n.id === peer && n.kind === "can_bus")) {
        busIds.add(peer);
      }
    }
    return project.nodes
      .filter((n): n is Extract<typeof n, { kind: "can_bus" }> => n.kind === "can_bus" && busIds.has(n.id))
      .map((b) => ({ id: b.id, name: b.name, mode: b.config.mode }));
  }, [project, scopeNode]);

  const connectedBusIdSet = useMemo(() => new Set(connectedBuses.map((b) => b.id)), [connectedBuses]);

  // Persisted / configuration states
  const [bindings, setBindings] = useState<ScopeSignalBinding[]>([]);

  // Transient interactive UI states (not persisted)
  const [hoveredCursor, setHoveredCursor] = useState<CursorId | null>(null);
  const [draggingCursor, setDraggingCursor] = useState<CursorId | null>(null);
  const [isPanning, setIsPanning] = useState(false);
  const [hoverInfo, setHoverInfo] = useState<HoverInfo | null>(null);

  const [series, setSeries] = useState<ScopeSeriesWindow[]>([]);
  const [searchModalOpen, setSearchModalOpen] = useState(false);
  const [colorPickerState, setColorPickerState] = useState<{
    key: string;
    x: number;
    y: number;
  } | null>(null);
  const colorPopoverRef = useRef<HTMLDivElement | null>(null);

  // Monotonic per-signal Y-axis ranges (only expands automatically; shrinks ONLY on Fit Y or manual zoom)
  const yRangesRef = useRef<Map<string, YRange>>(new Map());
  const [yRangeEpoch, setYRangeEpoch] = useState(0);

  // Plot geometry & DOM refs
  const plotColumnRef = useRef<HTMLDivElement | null>(null);
  const scrollWrapRef = useRef<HTMLDivElement | null>(null);
  const cursorBarCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const mainCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const overlayCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const xAxisCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const pollInFlightRef = useRef(false);
  const fetchSeqRef = useRef(0);
  const lastScopeSigRef = useRef("");
  const hoverRafRef = useRef<number | null>(null);
  const pendingHoverEvRef = useRef<{ clientX: number; clientY: number } | null>(null);

  const [plotViewport, setPlotViewport] = useState({ width: 640, height: 360 });
  const plotViewportWidthRef = useRef(640);
  plotViewportWidthRef.current = plotViewport.width;
  const latestGlobalTRef = useRef<number>(0);

  const plotGeomRef = useRef<{
    padL: number;
    plotW: number;
    minT: number;
    spanT: number;
    panes: PaneLayout[];
  }>({
    padL: PAD_L,
    plotW: 500,
    minT: 0,
    spanT: 15,
    panes: [],
  });

  // Sync from topology node config (without clobbering hydrated UI state on mount)
  const lastConfigMetaSigRef = useRef<string | null>(null);
  useEffect(() => {
    if (scopeNode && scopeNode.kind === "oscilloscope") {
      setBindings(scopeNode.config.signals);
      const metaSig = `${scopeNode.id}|${scopeNode.config.time_window_sec ?? 15}|${scopeNode.config.layout_mode ?? ""}|${scopeNode.config.show_points ?? ""}`;
      if (lastConfigMetaSigRef.current === null) {
        lastConfigMetaSigRef.current = metaSig;
      } else if (lastConfigMetaSigRef.current !== metaSig) {
        lastConfigMetaSigRef.current = metaSig;
        setUiState((prev) => ({
          ...prev,
          windowSec: scopeNode.config.time_window_sec ?? prev.windowSec,
          layoutMode:
            scopeNode.config.layout_mode === "overlay" || scopeNode.config.layout_mode === "separate"
              ? scopeNode.config.layout_mode
              : prev.layoutMode,
          showPoints:
            typeof scopeNode.config.show_points === "boolean"
              ? scopeNode.config.show_points
              : prev.showPoints,
        }));
      }
    }
  }, [scopeNode, setUiState]);

  // Strict bus-connection isolation for signals
  const activeBindings = useMemo(
    () =>
      bindings.filter((b) => {
        if (b.key.startsWith("sysvar::")) return true;
        const busId = b.key.split("::")[0];
        return connectedBusIdSet.has(busId);
      }),
    [bindings, connectedBusIdSet]
  );

  const visibleBindings = useMemo(
    () => activeBindings.filter((b) => b.visible),
    [activeBindings]
  );

  const existingKeys = useMemo(() => new Set(bindings.map((b) => b.key)), [bindings]);

  useEffect(() => {
    if (!uiLoaded) return;
    if (activeBindings.length > 0 && (!selectedKey || !activeBindings.some((b) => b.key === selectedKey))) {
      setSelectedKey(activeBindings[0].key);
    } else if (activeBindings.length === 0 && selectedKey !== null) {
      setSelectedKey(null);
    }
  }, [uiLoaded, activeBindings, selectedKey, setSelectedKey]);

  // Track plot container dimensions cleanly (including scrollbar width compensation!)
  useEffect(() => {
    const el = scrollWrapRef.current;
    if (!el) return;
    const update = () => {
      const w = Math.max(260, el.clientWidth);
      const h = Math.max(160, el.clientHeight);
      setPlotViewport((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [visibleBindings.length, layoutMode]);

  // Global mousedown outside-click close for color picker popover
  useEffect(() => {
    if (!colorPickerState) return;
    const onMouseDown = (ev: MouseEvent) => {
      const target = ev.target as HTMLElement | null;
      if (target && colorPopoverRef.current?.contains(target)) return;
      if (target?.closest("[data-scope-color-trigger='true']")) return;
      setColorPickerState(null);
    };
    window.addEventListener("mousedown", onMouseDown);
    return () => window.removeEventListener("mousedown", onMouseDown);
  }, [colorPickerState]);

  // Fetch waveform series with stale-response drop and result-signature deduplication
  const fetchSeries = useCallback(
    async (keys: string[], rangeOverride: { minT: number; maxT: number } | null, winSec: number) => {
      if (keys.length === 0) {
        if (lastScopeSigRef.current !== "empty") {
          lastScopeSigRef.current = "empty";
          setSeries([]);
        }
        return;
      }
      const seq = ++fetchSeqRef.current;
      let tStart: number | undefined;
      let tEnd: number | undefined;
      if (rangeOverride) {
        tStart = rangeOverride.minT;
        tEnd = rangeOverride.maxT;
      } else if (winSec > 0 && latestGlobalTRef.current > winSec + 2) {
        tStart = Math.max(0, latestGlobalTRef.current - winSec - 2);
      }

      const maxPts =
        winSec > 0
          ? Math.min(2000, Math.max(1500, Math.round(plotViewportWidthRef.current * 2)))
          : 2000;

      let res = await api.queryScope(keys, tStart, tEnd, maxPts);
      if (seq !== fetchSeqRef.current) return;

      const calcMaxT = (arr: ScopeSeriesWindow[]) => {
        let m = 0;
        let any = false;
        for (const s of arr) {
          if (s.max_t_sec != null) {
            if (s.max_t_sec > m) m = s.max_t_sec;
            any = true;
          } else if (s.points.length > 0) {
            const lastT = s.points[s.points.length - 1].t_sec;
            if (lastT > m) m = lastT;
            any = true;
          }
        }
        return { maxT: m, any };
      };

      let { maxT, any } = calcMaxT(res);

      // Detect actual measurement restart / replay wrap (global max timestamp jumped backwards)
      if (!rangeOverride && tStart != null && (!any || maxT < tStart)) {
        res = await api.queryScope(keys, undefined, undefined, maxPts);
        if (seq !== fetchSeqRef.current) return;
        ({ maxT, any } = calcMaxT(res));
      }

      if (!rangeOverride && any && maxT < latestGlobalTRef.current - 0.5) {
        // Fresh measurement or replay loop started: reset monotonic Y ranges cleanly
        yRangesRef.current.clear();
        setYRangeEpoch((e) => e + 1);
      }

      latestGlobalTRef.current = any ? maxT : 0;
      const sig = computeScopeResultSig(res);
      if (sig !== lastScopeSigRef.current) {
        lastScopeSigRef.current = sig;
        setSeries(res);
      }
    },
    []
  );

  const connectedReplayPlaying = useMemo(
    () =>
      replays.some(
        (r) => connectedBusIdSet.has(r.bus_id) && r.state === "playing"
      ),
    [replays, connectedBusIdSet]
  );

  const hasSysvarBindings = useMemo(
    () => visibleBindings.some((b) => b.key.startsWith("sysvar::")),
    [visibleBindings]
  );

  const hasActiveSource =
    !isDisabled && (measurementState === "running" || connectedReplayPlaying);
  const effectiveSysvarRev = hasSysvarBindings ? sysvarRevision : 0;

  useEffect(() => {
    const visibleKeys = visibleBindings.map((b) => b.key);
    if (visibleKeys.length === 0) {
      lastScopeSigRef.current = "empty";
      setSeries([]);
      return;
    }

    if (isDisabled) {
      return;
    }

    let cancelled = false;
    const run = async (ignoreVisibility = false) => {
      if (cancelled || pollInFlightRef.current) return;
      if (!ignoreVisibility && document.visibilityState !== "visible") return;
      pollInFlightRef.current = true;
      try {
        await fetchSeries(visibleKeys, manualViewRange, windowSec);
      } catch {
        // ignore transient polling error
      } finally {
        pollInFlightRef.current = false;
      }
    };

    // Debounce pan/zoom range fetches so dragging doesn't storm query_scope; stale seqs are dropped cleanly
    if (manualViewRange) {
      const debounceId = window.setTimeout(() => {
        if (!cancelled) void run(true);
      }, 50);
      return () => {
        cancelled = true;
        window.clearTimeout(debounceId);
      };
    }

    if (paused) {
      void run(true);
      return () => {
        cancelled = true;
      };
    }

    // Always pull 1 fresh snapshot immediately (covers open, stop, replay Seek/Stop, SysVar update)
    void run(false);

    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        void run(false);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    // Zero polling when measurement is idle AND no connected replay is actively playing!
    const timer = hasActiveSource ? window.setInterval(() => void run(false), 150) : null;
    return () => {
      cancelled = true;
      document.removeEventListener("visibilitychange", onVisibility);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [
    visibleBindings,
    paused,
    isDisabled,
    manualViewRange,
    windowSec,
    hasActiveSource,
    replayRevision,
    effectiveSysvarRev,
    fetchSeries,
  ]);

  useEffect(() => {
    return () => {
      if (hoverRafRef.current !== null) {
        cancelAnimationFrame(hoverRafRef.current);
        hoverRafRef.current = null;
      }
    };
  }, []);

  const seriesMap = useMemo(() => {
    const m = new Map<string, ScopeSeriesWindow>();
    for (const s of series) m.set(s.key, s);
    return m;
  }, [series]);
  const seriesMapRef = useRef(seriesMap);
  seriesMapRef.current = seriesMap;

  // Compute global buffer time span and active view time domain [minT, maxT]
  const timeDomain = useMemo(() => {
    let bufMinT = Infinity;
    let bufMaxT = 0;
    let hasData = false;
    let anyDownsampled = false;

    for (const s of series) {
      if (s.downsampled) anyDownsampled = true;
      if (s.min_t_sec != null) {
        if (s.min_t_sec < bufMinT) bufMinT = s.min_t_sec;
        hasData = true;
      } else if (s.points.length > 0) {
        if (s.points[0].t_sec < bufMinT) bufMinT = s.points[0].t_sec;
        hasData = true;
      }
      if (s.max_t_sec != null) {
        if (s.max_t_sec > bufMaxT) bufMaxT = s.max_t_sec;
        hasData = true;
      } else if (s.points.length > 0) {
        const lt = s.points[s.points.length - 1].t_sec;
        if (lt > bufMaxT) bufMaxT = lt;
        hasData = true;
      }
    }
    if (!hasData || !Number.isFinite(bufMinT)) {
      bufMinT = 0;
      bufMaxT = windowSec > 0 ? windowSec : 15;
    }

    let minT: number;
    let maxT: number;
    if (manualViewRange) {
      minT = manualViewRange.minT;
      maxT = manualViewRange.maxT;
    } else if (windowSec > 0) {
      if (scrollMode === "sweep") {
        // Fixed-page sweep mode: past waveforms on the current page stay 100% pixel-stationary
        const page = Math.floor(Math.max(0, bufMaxT) / windowSec);
        minT = page * windowSec;
        maxT = (page + 1) * windowSec;
      } else if (bufMaxT <= windowSec) {
        // First window fills left-to-right with fixed [0..windowSec] so past points never shift
        minT = 0;
        maxT = windowSec;
      } else {
        // Smooth strip-chart rolling once bufMaxT exceeds windowSec
        maxT = bufMaxT;
        minT = Math.max(0, maxT - windowSec);
      }
    } else {
      // Fit All: quantize right edge to stable time steps so past waveforms don't squish every 100ms
      minT = bufMinT;
      const rawSpan = Math.max(1.0, bufMaxT - bufMinT);
      maxT = minT + niceCeilTime(rawSpan);
    }

    const spanT = Math.max(0.05, maxT - minT);
    return { minT, maxT: minT + spanT, spanT, bufMinT, bufMaxT, hasData, anyDownsampled };
  }, [series, manualViewRange, windowSec, scrollMode]);

  // Synchronously update STRICTLY MONOTONIC Y-axis ranges BEFORE paneMetrics renders
  // (eliminates 1-frame overshoot jitter; ranges only expand, never shrink until Fit Y is clicked)
  const yRangesRevision = useMemo(() => {
    let sig = `${yRangeEpoch}`;
    for (const b of visibleBindings) {
      const s = seriesMap.get(b.key);
      if (s && s.points.length > 0) {
        const ext = getWindowDataExtents(s.points, timeDomain.minT, timeDomain.maxT);
        if (ext) {
          const prev = yRangesRef.current.get(b.key);
          const next = expandYRangeMonotonic(prev, ext[0], ext[1]);
          if (next !== prev) {
            yRangesRef.current.set(b.key, next);
          }
        }
      }
      const cur = yRangesRef.current.get(b.key);
      if (cur) sig += `|${b.key}:${cur.yMin},${cur.yMax}`;
    }
    return sig;
  }, [seriesMap, visibleBindings, timeDomain.minT, timeDomain.maxT, yRangeEpoch]);

  // Auto-Fit Y-Axis to current visible time window's signal range (can both shrink & grow)
  const fitYRange = useCallback(
    (targetKey?: string) => {
      const targets = targetKey
        ? visibleBindings.filter((b) => b.key === targetKey)
        : visibleBindings;
      let updated = 0;
      for (const b of targets) {
        const s = seriesMap.get(b.key);
        if (!s || s.points.length === 0) {
          yRangesRef.current.delete(b.key);
          continue;
        }
        const ext = getWindowDataExtents(s.points, timeDomain.minT, timeDomain.maxT);
        if (ext) {
          yRangesRef.current.set(b.key, computeFitRange(ext[0], ext[1]));
          updated++;
        }
      }
      setYRangeEpoch((e) => e + 1);
      if (updated > 0) {
        pushToast(
          "info",
          targetKey ? "已按当前窗口范围适配所选信号纵坐标" : `已按当前窗口范围适配 ${updated} 个信号的纵坐标`
        );
      }
    },
    [visibleBindings, seriesMap, timeDomain.minT, timeDomain.maxT, pushToast]
  );

  // Persist oscilloscope node configuration cleanly
  const persistConfig = useCallback(
    (
      nextSignals: ScopeSignalBinding[],
      opts?: { winSec?: number; layout?: LayoutMode; pts?: boolean }
    ) => {
      const nextWin = opts?.winSec ?? windowSec;
      const nextLayout = opts?.layout ?? layoutMode;
      const nextPts = opts?.pts ?? showPoints;
      setBindings(nextSignals);
      if (scopeNode && scopeNode.kind === "oscilloscope") {
        upsertNode({
          ...scopeNode,
          config: {
            ...scopeNode.config,
            time_window_sec: nextWin,
            signals: nextSignals,
            layout_mode: nextLayout,
            show_points: nextPts,
          },
        });
      }
    },
    [scopeNode, upsertNode, windowSec, layoutMode, showPoints]
  );

  // Add signals returned by DBC wildcard search modal
  const handleAddSignalsFromModal = useCallback(
    (items: SignalCandidate[]) => {
      if (items.length === 0) return;
      const next = [...bindings];
      let lastAddedKey: string | null = null;
      for (const item of items) {
        if (next.some((b) => b.key === item.key)) continue;
        next.push({
          key: item.key,
          label: item.defaultLabel,
          color: PALETTE[next.length % PALETTE.length],
          visible: true,
          unit: item.unit || "",
        });
        lastAddedKey = item.key;
      }
      persistConfig(next);
      if (lastAddedKey) setSelectedKey(lastAddedKey);
    },
    [bindings, persistConfig]
  );

  // Reorder signal up/down (handy in Separate Mode)
  const moveSignalOrder = (key: string, dir: -1 | 1) => {
    const idx = bindings.findIndex((b) => b.key === key);
    if (idx < 0) return;
    const target = idx + dir;
    if (target < 0 || target >= bindings.length) return;
    const next = [...bindings];
    const [removed] = next.splice(idx, 1);
    next.splice(target, 0, removed);
    persistConfig(next);
  };

  // Compute per-signal statistics (current window min/max + latest + C1/C2 cursor values)
  const seriesStats = useMemo(() => {
    const map = new Map<
      string,
      {
        last: number | null;
        min: number | null;
        max: number | null;
        c1: number | null;
        c2: number | null;
        count: number;
      }
    >();
    for (const b of activeBindings) {
      const s = seriesMap.get(b.key);
      if (!s) continue;
      const ext = getWindowDataExtents(s.points, timeDomain.minT, timeDomain.maxT);
      map.set(b.key, {
        last: s.latest ?? null,
        min: ext ? ext[0] : null,
        max: ext ? ext[1] : null,
        c1: cursor1T != null ? sampleAtTime(s.points, cursor1T, stepMode) : null,
        c2: cursor2T != null ? sampleAtTime(s.points, cursor2T, stepMode) : null,
        count: s.total_points ?? s.points.length,
      });
    }
    return map;
  }, [activeBindings, seriesMap, timeDomain.minT, timeDomain.maxT, cursor1T, cursor2T, stepMode]);

  // Compute stacked / overlay pane layout geometry
  const paneMetrics = useMemo(() => {
    const w = plotViewport.width;
    const availH = Math.max(160, plotViewport.height);
    const plotW = Math.max(40, w - PAD_L - PAD_R);

    if (visibleBindings.length === 0) {
      return { totalHeight: availH, panes: [] as PaneLayout[], plotW };
    }

    if (layoutMode === "separate") {
      const count = visibleBindings.length;
      const paneH = Math.max(MIN_SEPARATE_PANE_H, Math.floor(availH / count));
      const totalHeight = Math.max(availH, paneH * count);
      const panes: PaneLayout[] = visibleBindings.map((b, i) => {
        const top = i * paneH;
        const height = i === count - 1 && paneH * count < availH ? availH - top : paneH;
        const domain = yRangesRef.current.get(b.key) ?? { yMin: 0, yMax: 100 };
        return {
          key: b.key,
          binding: b,
          top,
          height,
          plotTop: top + PANE_HDR_H + 6,
          plotHeight: Math.max(30, height - PANE_HDR_H - 6 - PANE_PAD_B),
          domain,
        };
      });
      return { totalHeight, panes, plotW };
    }

    // Overlay mode: single full-height pane driven by active/selected signal's Y domain
    const activeBinding =
      visibleBindings.find((b) => b.key === selectedKey) ?? visibleBindings[0];
    const domain = yRangesRef.current.get(activeBinding.key) ?? { yMin: 0, yMax: 100 };
    const panes: PaneLayout[] = [
      {
        key: activeBinding.key,
        binding: activeBinding,
        top: 0,
        height: availH,
        plotTop: 12,
        plotHeight: Math.max(40, availH - 22),
        domain,
      },
    ];
    return { totalHeight: availH, panes, plotW };
  }, [plotViewport, visibleBindings, layoutMode, selectedKey, yRangesRevision]);

  // Keep imperative ref up to date for mouse/keyboard hit-testing
  plotGeomRef.current = {
    padL: PAD_L,
    plotW: paneMetrics.plotW,
    minT: timeDomain.minT,
    spanT: timeDomain.spanT,
    panes: paneMetrics.panes,
  };

  // --- CANVAS 1: Top Draggable Cursor Handle Bar ---
  useEffect(() => {
    const canvas = cursorBarCanvasRef.current;
    if (!canvas) return;
    const dpr = window.devicePixelRatio || 1;
    const w = plotViewport.width;
    const h = CURSOR_BAR_H;
    const ctx = ensureCanvasSize(canvas, w, h, dpr, 1);
    if (!ctx) return;

    ctx.fillStyle = "#f2f5f9";
    ctx.fillRect(0, 0, w, h);

    // Bottom separator line
    ctx.strokeStyle = "#c5ccd6";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(0, h - 0.5);
    ctx.lineTo(w, h - 0.5);
    ctx.stroke();

    // Left axis header label
    ctx.fillStyle = "#4a5565";
    ctx.font = "600 10px 'Segoe UI', sans-serif";
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    ctx.fillText(layoutMode === "separate" ? "独立 Y 轴" : "主 Y 轴", PAD_L - 8, h / 2);

    // Vertical divider at PAD_L
    ctx.strokeStyle = "#d0d7e2";
    ctx.beginPath();
    ctx.moveTo(PAD_L + 0.5, 0);
    ctx.lineTo(PAD_L + 0.5, h);
    ctx.stroke();

    const { plotW } = paneMetrics;
    const { minT, spanT } = timeDomain;

    if (!cursorMode) {
      ctx.fillStyle = "#6b7688";
      ctx.font = "10.5px 'Segoe UI', sans-serif";
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      const hint = manualViewRange
        ? "回看模式：拖动波形平移时间轴 · 滚轮缩放 · 点击「恢复实时」返回跟随"
        : "滚轮缩放时间轴 · 拖拽背景平移回看 · 鼠标悬停左侧 Y 轴可滚轮缩放 / 双击适配";
      ctx.fillText(hint, PAD_L + 8, h / 2);
      return;
    }

    // Draw shaded delta-T span bar between C1 and C2
    if (cursor1T != null && cursor2T != null) {
      const x1 = PAD_L + ((cursor1T - minT) / spanT) * plotW;
      const x2 = PAD_L + ((cursor2T - minT) / spanT) * plotW;
      const leftX = Math.max(PAD_L, Math.min(x1, x2));
      const rightX = Math.min(PAD_L + plotW, Math.max(x1, x2));
      if (rightX > leftX) {
        ctx.fillStyle = "rgba(0, 95, 184, 0.11)";
        ctx.fillRect(leftX, 2, rightX - leftX, h - 4);
        // Only draw centered Δt in top bar when wide enough not to collide with C1/C2 handle pills
        if (rightX - leftX > 180) {
          const dt = Math.abs(cursor2T - cursor1T);
          ctx.fillStyle = "#004c94";
          ctx.font = "600 10px Consolas, monospace";
          ctx.textAlign = "center";
          ctx.textBaseline = "middle";
          ctx.fillText(
            `Δt = ${formatDeltaTime(dt, { compact: true })}`,
            (leftX + rightX) / 2,
            h / 2
          );
        }
      }
    }

    const drawHandle = (id: CursorId, tVal: number | null, color: string, label: string) => {
      if (tVal == null) return;
      const x = PAD_L + ((tVal - minT) / spanT) * plotW;
      if (x < PAD_L - 2 || x > PAD_L + plotW + 2) return;

      const isActive = activeCursor === id;
      const isHot = hoveredCursor === id || draggingCursor === id;
      const text = `${label} ${tVal.toFixed(3)}s`;
      ctx.font = "bold 10px Consolas, monospace";
      const textW = ctx.measureText(text).width;
      const pillW = Math.max(38, textW + 10);
      const pillH = 16;
      const pillX = Math.max(PAD_L + 1, Math.min(PAD_L + plotW - pillW - 1, x - pillW / 2));
      const pillY = 2;

      // Pointer triangle at bottom
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.moveTo(x - 4, h - 5);
      ctx.lineTo(x + 4, h - 5);
      ctx.lineTo(x, h - 0.5);
      ctx.closePath();
      ctx.fill();

      // Flag pill
      ctx.fillStyle = isActive || isHot ? color : "#ffffff";
      ctx.strokeStyle = color;
      ctx.lineWidth = isHot ? 1.8 : 1.2;
      ctx.beginPath();
      ctx.roundRect(pillX, pillY, pillW, pillH, 3);
      ctx.fill();
      ctx.stroke();

      ctx.fillStyle = isActive || isHot ? "#ffffff" : color;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(text, pillX + pillW / 2, pillY + pillH / 2 + 0.5);
    };

    // Draw inactive first so active handle sits on top
    if (activeCursor === "c1") {
      drawHandle("c2", cursor2T, "#b86200", "C2");
      drawHandle("c1", cursor1T, "#005fb8", "C1");
    } else {
      drawHandle("c1", cursor1T, "#005fb8", "C1");
      drawHandle("c2", cursor2T, "#b86200", "C2");
    }
  }, [
    plotViewport.width,
    paneMetrics,
    timeDomain,
    layoutMode,
    cursorMode,
    cursor1T,
    cursor2T,
    activeCursor,
    hoveredCursor,
    draggingCursor,
    manualViewRange,
  ]);

  // --- CANVAS 2: Main Engineering Waveform Canvas (Separate Stacked Panes OR Overlay) ---
  useEffect(() => {
    const canvas = mainCanvasRef.current;
    if (!canvas) return;
    const dpr = window.devicePixelRatio || 1;
    const w = plotViewport.width;
    const h = paneMetrics.totalHeight;
    const ctx = ensureCanvasSize(canvas, w, h, dpr, 100);
    if (!ctx) return;

    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, w, h);

    const { plotW, panes } = paneMetrics;
    const { minT, maxT, spanT } = timeDomain;

    if (panes.length === 0) {
      ctx.fillStyle = "#6b7688";
      ctx.font = "12px 'Segoe UI', sans-serif";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText("在左侧信号窗口右击鼠标，从 DBC 搜索并添加信号波形", w / 2, h / 2);
      return;
    }

    const xStep = niceStep(spanT, Math.max(6, Math.floor(plotW / 72)));
    const xTickStart = Math.ceil(minT / xStep) * xStep;

    const drawSeriesTrace = (
      pts: ScopePoint[],
      dom: YRange,
      plotTop: number,
      plotH: number,
      color: string,
      lineWidth: number,
      isSelected: boolean
    ) => {
      if (pts.length === 0) return;
      const ySpan = Math.max(1e-12, dom.yMax - dom.yMin);
      const toX = (t: number) => PAD_L + ((t - minT) / spanT) * plotW;
      const toY = (v: number) => plotTop + (1 - (v - dom.yMin) / ySpan) * plotH;

      // 1. Waveform polyline (Step ZOH or Linear)
      ctx.strokeStyle = color;
      ctx.lineWidth = lineWidth;
      ctx.lineJoin = "miter";
      ctx.beginPath();
      for (let i = 0; i < pts.length; i++) {
        const x = toX(pts[i].t_sec);
        const y = toY(pts[i].value);
        if (i === 0) {
          ctx.moveTo(x, y);
        } else if (stepMode) {
          const prevY = toY(pts[i - 1].value);
          ctx.lineTo(x, prevY);
          ctx.lineTo(x, y);
        } else {
          ctx.lineTo(x, y);
        }
      }
      ctx.stroke();

      // 2. Actual received message arrival dots (rendered in BOTH Step and Linear modes!)
      // Batched into 1-2 Canvas draw calls; skips halo pass when >180 points for low-spec speed.
      if (showPoints) {
        const inView = pts.filter((p) => p.t_sec >= minT && p.t_sec <= maxT);
        if (inView.length > 0) {
          const sparse = inView.length <= 90;
          const drawHalo = inView.length <= 180;
          const radius = sparse ? (isSelected ? 3.1 : 2.7) : isSelected ? 2.5 : 2.1;
          const useTimeThinning = inView.length > 420;
          const dotSlotSec = useTimeThinning
            ? niceStep(spanT / Math.max(80, Math.floor(plotW / 4)), 1)
            : 0;
          let lastSlot = -Infinity;

          const drawnCoords: Array<{ x: number; y: number }> = [];
          for (let i = 0; i < inView.length; i++) {
            const p = inView[i];
            if (useTimeThinning && i < inView.length - 1) {
              const slot = Math.floor(p.t_sec / dotSlotSec);
              if (slot === lastSlot) continue;
              lastSlot = slot;
            }
            drawnCoords.push({ x: toX(p.t_sec), y: toY(p.value) });
          }

          if (drawnCoords.length > 0) {
            if (drawHalo) {
              const haloR = radius + 0.9;
              ctx.beginPath();
              for (let i = 0; i < drawnCoords.length; i++) {
                const { x, y } = drawnCoords[i];
                ctx.moveTo(x + haloR, y);
                ctx.arc(x, y, haloR, 0, Math.PI * 2);
              }
              ctx.fillStyle = "#ffffff";
              ctx.fill();
            }

            ctx.beginPath();
            for (let i = 0; i < drawnCoords.length; i++) {
              const { x, y } = drawnCoords[i];
              ctx.moveTo(x + radius, y);
              ctx.arc(x, y, radius, 0, Math.PI * 2);
            }
            ctx.fillStyle = color;
            ctx.fill();
          }
        }
      }
    };

    const drawYAxisAndGrid = (pane: PaneLayout, targetTicks: number) => {
      const { plotTop, plotHeight, domain } = pane;
      const ySpan = Math.max(1e-12, domain.yMax - domain.yMin);
      const yStep = niceStep(ySpan, targetTicks);
      const yTickStart = Math.ceil(domain.yMin / yStep) * yStep;

      // Vertical time grid lines
      if (showGrid) {
        for (let t = xTickStart; t <= maxT + xStep * 0.01; t += xStep) {
          const x = PAD_L + ((t - minT) / spanT) * plotW;
          if (x < PAD_L || x > PAD_L + plotW) continue;
          ctx.strokeStyle = "#edf0f5";
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(x, plotTop);
          ctx.lineTo(x, plotTop + plotHeight);
          ctx.stroke();
        }
      }

      // Horizontal grid lines + Y ticks
      ctx.font = "10.5px Consolas, monospace";
      for (let v = yTickStart; v <= domain.yMax + yStep * 0.01; v += yStep) {
        const y = plotTop + (1 - (v - domain.yMin) / ySpan) * plotHeight;
        if (y < plotTop - 1 || y > plotTop + plotHeight + 1) continue;

        if (showGrid) {
          const isZero = Math.abs(v) < yStep * 1e-4;
          ctx.strokeStyle = isZero ? "#cbd4e1" : "#edf0f5";
          ctx.lineWidth = isZero ? 1.15 : 1;
          ctx.beginPath();
          ctx.moveTo(PAD_L, y);
          ctx.lineTo(PAD_L + plotW, y);
          ctx.stroke();
        }

        // Major Y tick mark
        ctx.strokeStyle = "#222222";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(PAD_L - 5, y);
        ctx.lineTo(PAD_L, y);
        ctx.stroke();

        // Numeric tick label
        ctx.fillStyle = "#1f2937";
        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        ctx.fillText(formatAxisNumber(v), PAD_L - 8, y);
      }

      // Crisp left Y-axis spine + right/bottom subtle frame
      ctx.strokeStyle = "#222222";
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.moveTo(PAD_L, plotTop);
      ctx.lineTo(PAD_L, plotTop + plotHeight);
      ctx.lineTo(PAD_L + plotW, plotTop + plotHeight);
      ctx.stroke();
    };

    if (layoutMode === "separate") {
      // Render each signal in its own dedicated stacked sub-window!
      panes.forEach((pane, idx) => {
        const isSel = pane.key === selectedKey;
        const s = seriesMap.get(pane.key);
        const st = seriesStats.get(pane.key);

        // Sub-pane top header strip
        ctx.fillStyle = isSel ? "#e8f2fc" : "#f5f7fa";
        ctx.fillRect(0, pane.top, w, PANE_HDR_H);

        // Colored left accent stripe
        ctx.fillStyle = pane.binding.color;
        ctx.fillRect(0, pane.top, 4, pane.height);

        // Header divider border
        ctx.strokeStyle = isSel ? "#8cb8e8" : "#d5dce6";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(0, pane.top + PANE_HDR_H - 0.5);
        ctx.lineTo(w, pane.top + PANE_HDR_H - 0.5);
        ctx.stroke();

        if (idx > 0) {
          ctx.strokeStyle = "#adb6c4";
          ctx.lineWidth = 1.2;
          ctx.beginPath();
          ctx.moveTo(0, pane.top + 0.5);
          ctx.lineTo(w, pane.top + 0.5);
          ctx.stroke();
        }

        // Signal title + unit in pane header
        ctx.fillStyle = pane.binding.color;
        ctx.fillRect(10, pane.top + 6, 9, 9);
        ctx.fillStyle = "#111827";
        ctx.font = "bold 11px 'Segoe UI', sans-serif";
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        const title = `${pane.binding.label}${pane.binding.unit ? ` [${pane.binding.unit}]` : ""}`;
        ctx.fillText(title, 24, pane.top + PANE_HDR_H / 2);

        // Right-aligned live value & current monotonic Y-range badge
        const curStr = st?.last != null ? `Cur: ${formatValue(st.last)}` : "Cur: —";
        const rangeStr = `Y: [${formatAxisNumber(pane.domain.yMin)} .. ${formatAxisNumber(pane.domain.yMax)}]`;
        ctx.fillStyle = "#4a5565";
        ctx.font = "10.5px Consolas, monospace";
        ctx.textAlign = "right";
        ctx.fillText(`${curStr}   |   ${rangeStr}`, w - PAD_R, pane.top + PANE_HDR_H / 2);

        // Y-axis & grid
        const ticks = Math.max(3, Math.min(7, Math.floor(pane.plotHeight / 26)));
        drawYAxisAndGrid(pane, ticks);

        // Clipped trace + sample dots
        ctx.save();
        ctx.beginPath();
        ctx.rect(PAD_L, pane.plotTop - 4, plotW, pane.plotHeight + 8);
        ctx.clip();
        if (s && s.points.length > 0) {
          drawSeriesTrace(
            s.points,
            pane.domain,
            pane.plotTop,
            pane.plotHeight,
            pane.binding.color,
            isSel ? 2.0 : 1.6,
            isSel
          );
        }
        ctx.restore();
      });
    } else {
      // Overlay Mode: single full-height diagram with all visible signals
      const pane = panes[0];
      drawYAxisAndGrid(pane, Math.max(6, Math.min(12, Math.floor(pane.plotHeight / 36))));

      // Rotated vertical Y-axis title of selected signal
      ctx.save();
      ctx.translate(14, pane.plotTop + 4);
      ctx.rotate(-Math.PI / 2);
      ctx.fillStyle = pane.binding.color;
      ctx.font = "bold 11px 'Segoe UI', sans-serif";
      ctx.textAlign = "right";
      ctx.textBaseline = "top";
      const axisTitle = `${pane.binding.label}${pane.binding.unit ? ` [${pane.binding.unit}]` : ""}`;
      ctx.fillText(axisTitle, 0, 0);
      ctx.restore();

      ctx.save();
      ctx.beginPath();
      ctx.rect(PAD_L, pane.plotTop - 4, plotW, pane.plotHeight + 8);
      ctx.clip();

      visibleBindings.forEach((b) => {
        const s = seriesMap.get(b.key);
        if (!s || s.points.length === 0) return;
        const isSel = b.key === pane.key;
        const dom = yRangesRef.current.get(b.key) ?? { yMin: 0, yMax: 100 };
        drawSeriesTrace(
          s.points,
          dom,
          pane.plotTop,
          pane.plotHeight,
          b.color,
          isSel ? 2.1 : 1.4,
          isSel
        );
      });
      ctx.restore();
    }

    // Draw Dual Interactive Measurement Cursors (C1 / C2) spanning ALL panes + intersection markers
    if (cursorMode) {
      // Shaded region between C1 & C2
      if (cursor1T != null && cursor2T != null) {
        const x1 = PAD_L + ((cursor1T - minT) / spanT) * plotW;
        const x2 = PAD_L + ((cursor2T - minT) / spanT) * plotW;
        const leftX = Math.max(PAD_L, Math.min(x1, x2));
        const rightX = Math.min(PAD_L + plotW, Math.max(x1, x2));
        if (rightX > leftX) {
          ctx.fillStyle = "rgba(0, 95, 184, 0.045)";
          ctx.fillRect(leftX, 0, rightX - leftX, h);
        }
      }

      const drawCursorLine = (id: CursorId, tVal: number | null, color: string, tag: string) => {
        if (tVal == null || tVal < minT || tVal > maxT) return;
        const x = PAD_L + ((tVal - minT) / spanT) * plotW;
        const isActive = activeCursor === id;
        const isHot = draggingCursor === id;

        ctx.save();
        ctx.strokeStyle = color;
        ctx.lineWidth = isHot ? 2.0 : isActive ? 1.6 : 1.25;
        if (!isActive && !isHot) {
          ctx.setLineDash([5, 3]);
        }
        ctx.beginPath();
        ctx.moveTo(x, 0);
        ctx.lineTo(x, h);
        ctx.stroke();
        ctx.setLineDash([]);

        // Draw intersection dots & value badges on each pane
        for (const pane of panes) {
          const s = seriesMap.get(pane.key);
          if (!s || s.points.length === 0) continue;
          const val = sampleAtTime(s.points, tVal, stepMode);
          if (val == null) continue;
          const ySpan = Math.max(1e-12, pane.domain.yMax - pane.domain.yMin);
          const y = pane.plotTop + (1 - (val - pane.domain.yMin) / ySpan) * pane.plotHeight;
          if (y < pane.plotTop - 2 || y > pane.plotTop + pane.plotHeight + 2) continue;

          // Intersection dot
          ctx.beginPath();
          ctx.arc(x, y, 4.2, 0, Math.PI * 2);
          ctx.fillStyle = "#ffffff";
          ctx.fill();
          ctx.lineWidth = 2;
          ctx.strokeStyle = color;
          ctx.stroke();

          // Inline value tag in Separate mode (or on active signal in Overlay mode)
          const badge = `${tag}: ${formatValue(val)}`;
          ctx.font = "bold 10px Consolas, monospace";
          const bw = ctx.measureText(badge).width + 8;
          const bh = 15;
          const flipLeft = x + 7 + bw > PAD_L + plotW;
          const bx = flipLeft ? x - bw - 7 : x + 7;
          const by = Math.max(
            pane.plotTop + 2,
            Math.min(pane.plotTop + pane.plotHeight - bh - 2, y - bh / 2)
          );

          ctx.fillStyle = "rgba(255, 255, 255, 0.92)";
          ctx.strokeStyle = color;
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.roundRect(bx, by, bw, bh, 2);
          ctx.fill();
          ctx.stroke();

          ctx.fillStyle = color;
          ctx.textAlign = "left";
          ctx.textBaseline = "middle";
          ctx.fillText(badge, bx + 4, by + bh / 2 + 0.5);
        }

        ctx.restore();
      };

      drawCursorLine("c1", cursor1T, "#005fb8", "C1");
      drawCursorLine("c2", cursor2T, "#b86200", "C2");

      // Draw crisp oscilloscope-style horizontal Δt dimension arrow + badge right between C1 & C2!
      if (cursor1T != null && cursor2T != null && panes.length > 0) {
        const rawX1 = PAD_L + ((cursor1T - minT) / spanT) * plotW;
        const rawX2 = PAD_L + ((cursor2T - minT) / spanT) * plotW;
        const leftX = Math.max(PAD_L, Math.min(rawX1, rawX2));
        const rightX = Math.min(PAD_L + plotW, Math.max(rawX1, rawX2));
        const bothVisible = rightX >= PAD_L && leftX <= PAD_L + plotW;

        if (bothVisible) {
          const absDt = Math.abs(cursor2T - cursor1T);
          const dimY = panes[0].plotTop + 13;
          const spanPx = Math.max(0, rightX - leftX);
          const dtLabel = `Δt = ${formatDeltaTime(absDt, { compact: true })}`;

          ctx.save();
          ctx.strokeStyle = "#005fb8";
          ctx.fillStyle = "#005fb8";
          ctx.lineWidth = 1.4;

          // Dimension line & arrowheads between C1 and C2
          if (spanPx >= 4) {
            ctx.beginPath();
            ctx.moveTo(leftX, dimY);
            ctx.lineTo(rightX, dimY);
            ctx.stroke();

            if (spanPx >= 18) {
              // Left arrowhead ◄
              ctx.beginPath();
              ctx.moveTo(leftX, dimY);
              ctx.lineTo(leftX + 6, dimY - 3.5);
              ctx.lineTo(leftX + 6, dimY + 3.5);
              ctx.closePath();
              ctx.fill();

              // Right arrowhead ►
              ctx.beginPath();
              ctx.moveTo(rightX, dimY);
              ctx.lineTo(rightX - 6, dimY - 3.5);
              ctx.lineTo(rightX - 6, dimY + 3.5);
              ctx.closePath();
              ctx.fill();
            }
          }

          // Floating Δt readout pill (centered inside span if wide enough, otherwise placed neatly beside it)
          ctx.font = "bold 10.5px Consolas, monospace";
          const tw = ctx.measureText(dtLabel).width;
          const pillW = tw + 12;
          const pillH = 18;
          let pillX: number;
          if (spanPx >= pillW + 20) {
            pillX = (leftX + rightX - pillW) / 2;
          } else if (rightX + 8 + pillW <= PAD_L + plotW) {
            pillX = rightX + 8;
          } else {
            pillX = Math.max(PAD_L + 4, leftX - pillW - 8);
          }
          const pillY = dimY - pillH / 2;

          ctx.fillStyle = "rgba(236, 245, 255, 0.96)";
          ctx.strokeStyle = "#005fb8";
          ctx.lineWidth = 1.2;
          ctx.beginPath();
          ctx.roundRect(pillX, pillY, pillW, pillH, 3);
          ctx.fill();
          ctx.stroke();

          ctx.fillStyle = "#00478a";
          ctx.textAlign = "center";
          ctx.textBaseline = "middle";
          ctx.fillText(dtLabel, pillX + pillW / 2, dimY + 0.5);
          ctx.restore();
        }
      }
    }
  }, [
    plotViewport.width,
    paneMetrics,
    timeDomain,
    layoutMode,
    seriesMap,
    seriesStats,
    visibleBindings,
    selectedKey,
    stepMode,
    showPoints,
    showGrid,
    cursorMode,
    cursor1T,
    cursor2T,
    activeCursor,
    draggingCursor,
  ]);

  // --- CANVAS 2B: Lightweight Hover Crosshair, Cursor Hover Highlight & Tooltip Overlay (NEVER redraws main waveform canvas!) ---
  useEffect(() => {
    const canvas = overlayCanvasRef.current;
    if (!canvas) return;
    const dpr = window.devicePixelRatio || 1;
    const w = plotViewport.width;
    const h = paneMetrics.totalHeight;
    const ctx = ensureCanvasSize(canvas, w, h, dpr, 100);
    if (!ctx) return;

    const { plotW, panes } = paneMetrics;
    const { minT, maxT, spanT } = timeDomain;

    // Draw hovered cursor highlight on lightweight overlay instead of redrawing main canvas
    if (cursorMode && hoveredCursor && hoveredCursor !== draggingCursor) {
      const tVal = hoveredCursor === "c1" ? cursor1T : cursor2T;
      if (tVal != null && tVal >= minT && tVal <= maxT) {
        const cx = PAD_L + ((tVal - minT) / spanT) * plotW;
        ctx.save();
        ctx.strokeStyle = hoveredCursor === "c1" ? "#005fb8" : "#b86200";
        ctx.lineWidth = 2.2;
        ctx.beginPath();
        ctx.moveTo(cx, 0);
        ctx.lineTo(cx, h);
        ctx.stroke();
        ctx.restore();
      }
    }

    if (!hoverInfo || draggingCursor || isPanning) return;
    if (panes.length === 0) return;
    const hx = hoverInfo.x;
    if (hx < PAD_L || hx > PAD_L + plotW) return;

    ctx.save();
    ctx.strokeStyle = "rgba(100, 116, 139, 0.45)";
    ctx.lineWidth = 1;
    ctx.setLineDash([2, 3]);
    ctx.beginPath();
    ctx.moveTo(hx, 0);
    ctx.lineTo(hx, h);
    ctx.stroke();
    ctx.setLineDash([]);

    if (hoverInfo.nearestPoint) {
      const targetPane = panes.find((p) => p.key === hoverInfo.paneKey) ?? panes[0];
      if (targetPane) {
        const dom = targetPane.domain;
        const ySpan = Math.max(1e-12, dom.yMax - dom.yMin);
        const px = PAD_L + ((hoverInfo.nearestPoint.t_sec - minT) / spanT) * plotW;
        const py =
          targetPane.plotTop +
          (1 - (hoverInfo.nearestPoint.value - dom.yMin) / ySpan) * targetPane.plotHeight;

        if (
          px >= PAD_L &&
          px <= PAD_L + plotW &&
          py >= targetPane.plotTop &&
          py <= targetPane.plotTop + targetPane.plotHeight
        ) {
          ctx.beginPath();
          ctx.arc(px, py, 5.2, 0, Math.PI * 2);
          ctx.strokeStyle = targetPane.binding.color;
          ctx.lineWidth = 1.8;
          ctx.fillStyle = "rgba(255, 255, 255, 0.9)";
          ctx.fill();
          ctx.stroke();

          const label = `t=${hoverInfo.nearestPoint.t_sec.toFixed(4)}s  y=${formatValue(hoverInfo.nearestPoint.value)}${targetPane.binding.unit ? " " + targetPane.binding.unit : ""}`;
          ctx.font = "10.5px Consolas, monospace";
          const tw = ctx.measureText(label).width + 12;
          const th = 19;
          const tx =
            px + 10 + tw < PAD_L + plotW ? px + 10 : Math.max(PAD_L + 4, px - tw - 10);
          // Flip tooltip below py when near top edge or Δt cursor dimension pill
          const ty =
            py - th - 6 < targetPane.plotTop + 24
              ? Math.min(
                  targetPane.plotTop + targetPane.plotHeight - th - 2,
                  Math.max(targetPane.plotTop + 24, py + 12)
                )
              : py - th - 6;

          ctx.fillStyle = "rgba(17, 24, 39, 0.88)";
          ctx.beginPath();
          ctx.roundRect(tx, ty, tw, th, 3);
          ctx.fill();

          ctx.fillStyle = "#ffffff";
          ctx.textAlign = "left";
          ctx.textBaseline = "middle";
          ctx.fillText(label, tx + 6, ty + th / 2);
        }
      }
    }
    ctx.restore();
  }, [
    plotViewport.width,
    paneMetrics,
    timeDomain,
    hoverInfo,
    draggingCursor,
    isPanning,
    cursorMode,
    hoveredCursor,
    cursor1T,
    cursor2T,
  ]);

  // --- CANVAS 3: Sticky Synchronized Bottom X-Axis Time Ruler ---
  useEffect(() => {
    const canvas = xAxisCanvasRef.current;
    if (!canvas) return;
    const dpr = window.devicePixelRatio || 1;
    const w = plotViewport.width;
    const h = X_AXIS_H;
    const ctx = ensureCanvasSize(canvas, w, h, dpr, 1);
    if (!ctx) return;

    ctx.fillStyle = "#f7f9fc";
    ctx.fillRect(0, 0, w, h);

    // Top axis border line
    ctx.strokeStyle = "#222222";
    ctx.lineWidth = 1.2;
    ctx.beginPath();
    ctx.moveTo(PAD_L, 0.5);
    ctx.lineTo(PAD_L + paneMetrics.plotW, 0.5);
    ctx.stroke();

    const { plotW } = paneMetrics;
    const { minT, maxT, spanT } = timeDomain;
    const xStep = niceStep(spanT, Math.max(6, Math.floor(plotW / 72)));
    const xTickStart = Math.ceil(minT / xStep) * xStep;
    const xMinor = xStep / 5;

    // Minor ticks
    for (let t = Math.floor(minT / xMinor) * xMinor; t <= maxT; t += xMinor) {
      if (t < minT) continue;
      const x = PAD_L + ((t - minT) / spanT) * plotW;
      ctx.strokeStyle = "#555555";
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(x, 0.5);
      ctx.lineTo(x, 4);
      ctx.stroke();
    }

    // Major ticks + labels
    ctx.font = "10.5px Consolas, monospace";
    for (let t = xTickStart; t <= maxT + xStep * 0.01; t += xStep) {
      const x = PAD_L + ((t - minT) / spanT) * plotW;
      if (x < PAD_L || x > PAD_L + plotW) continue;

      ctx.strokeStyle = "#222222";
      ctx.lineWidth = 1.1;
      ctx.beginPath();
      ctx.moveTo(x, 0.5);
      ctx.lineTo(x, 7);
      ctx.stroke();

      ctx.fillStyle = "#1f2937";
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      ctx.fillText(formatAxisNumber(t), x, 9);
    }

    // Unit [s] on left & right
    ctx.fillStyle = "#4a5565";
    ctx.font = "600 10.5px Consolas, monospace";
    ctx.textAlign = "right";
    ctx.textBaseline = "top";
    ctx.fillText("Time [s]", PAD_L - 8, 9);
  }, [plotViewport.width, paneMetrics, timeDomain]);

  // --- Cursor Hit-Testing & Dragging Helpers ---
  const hitTestCursor = useCallback(
    (localX: number, tolerancePx: number): CursorId | null => {
      if (!cursorMode) return null;
      const { padL, plotW, minT, spanT } = plotGeomRef.current;
      const candidates: Array<{ id: CursorId; dist: number }> = [];
      if (cursor1T != null) {
        const c1X = padL + ((cursor1T - minT) / spanT) * plotW;
        const d = Math.abs(localX - c1X);
        if (d <= tolerancePx) candidates.push({ id: "c1", dist: d });
      }
      if (cursor2T != null) {
        const c2X = padL + ((cursor2T - minT) / spanT) * plotW;
        const d = Math.abs(localX - c2X);
        if (d <= tolerancePx) candidates.push({ id: "c2", dist: d });
      }
      if (candidates.length === 0) return null;
      candidates.sort((a, b) => a.dist - b.dist);
      return candidates[0].id;
    },
    [cursorMode, cursor1T, cursor2T]
  );

  const clientXToSnappedTime = useCallback(
    (clientX: number, rectLeft: number, preferredPaneKey?: string): number => {
      const { padL, plotW, minT, spanT } = plotGeomRef.current;
      const localX = clientX - rectLeft;
      const ratio = Math.max(0, Math.min(1, (localX - padL) / Math.max(1, plotW)));
      const rawT = minT + ratio * spanT;

      if (snapToSample) {
        const key = preferredPaneKey ?? selectedKey ?? visibleBindings[0]?.key;
        const s = key ? seriesMapRef.current.get(key) : undefined;
        if (s && s.points.length > 0) {
          const nearest = findNearestPoint(s.points, rawT);
          if (nearest && Math.abs(nearest.t_sec - rawT) <= spanT * 0.04) {
            return nearest.t_sec;
          }
        }
      }
      return rawT;
    },
    [snapToSample, selectedKey, visibleBindings]
  );

  const startCursorDrag = useCallback(
    (cursorId: CursorId, anchorEl: HTMLElement, paneKey?: string) => {
      setActiveCursor(cursorId);
      setDraggingCursor(cursorId);
      const rect = anchorEl.getBoundingClientRect();

      const onMove = (ev: MouseEvent) => {
        const nextT = clientXToSnappedTime(ev.clientX, rect.left, paneKey);
        if (cursorId === "c1") setCursor1T(nextT);
        else setCursor2T(nextT);
      };
      const onUp = () => {
        setDraggingCursor(null);
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
      };
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [clientXToSnappedTime]
  );

  const handleCursorBarMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (!cursorMode || !cursorBarCanvasRef.current) return;
    const rect = cursorBarCanvasRef.current.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    const hit = hitTestCursor(localX, 24);
    if (hit) {
      e.preventDefault();
      startCursorDrag(hit, cursorBarCanvasRef.current);
    } else if (localX >= PAD_L && localX <= PAD_L + paneMetrics.plotW) {
      const target: CursorId = e.shiftKey ? "c2" : activeCursor;
      const t = clientXToSnappedTime(e.clientX, rect.left);
      if (target === "c1") setCursor1T(t);
      else setCursor2T(t);
      startCursorDrag(target, cursorBarCanvasRef.current);
    }
  };

  const handleCursorBarMouseMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (!cursorMode || draggingCursor || !cursorBarCanvasRef.current) return;
    const rect = cursorBarCanvasRef.current.getBoundingClientRect();
    const hit = hitTestCursor(e.clientX - rect.left, 24);
    setHoveredCursor(hit);
  };

  const findPaneAtY = (localY: number): PaneLayout | undefined => {
    return plotGeomRef.current.panes.find(
      (p) => localY >= p.top && localY <= p.top + p.height
    );
  };

  const handleMainCanvasMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (e.button !== 0 || !mainCanvasRef.current) return;
    const rect = mainCanvasRef.current.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    const localY = e.clientY - rect.top;
    const pane = findPaneAtY(localY);

    if (pane && layoutMode === "separate") {
      setSelectedKey(pane.key);
    }

    // 1. Grab existing C1 / C2 cursor line to drag
    if (cursorMode) {
      const hit = hitTestCursor(localX, 9);
      if (hit) {
        e.preventDefault();
        startCursorDrag(hit, mainCanvasRef.current, pane?.key);
        return;
      }
    }

    // 2. Inside plot area: drag to pan time axis (or click to place active cursor if cursorMode is on)
    const { padL, plotW, minT, spanT } = plotGeomRef.current;
    if (localX < padL || localX > padL + plotW) return;

    const startClientX = e.clientX;
    const startMinT = minT;
    const startMaxT = minT + spanT;
    let dragged = false;

    const onMove = (ev: MouseEvent) => {
      const dx = ev.clientX - startClientX;
      if (!dragged && Math.abs(dx) >= 4) {
        dragged = true;
        setIsPanning(true);
        setPaused(true);
      }
      if (dragged) {
        const dt = -(dx / Math.max(1, plotW)) * spanT;
        const nextMin = Math.max(0, startMinT + dt);
        setManualViewRange({ minT: nextMin, maxT: nextMin + (startMaxT - startMinT) });
      }
    };

    const onUp = (ev: MouseEvent) => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      setIsPanning(false);

      if (!dragged && cursorMode) {
        const target: CursorId = ev.shiftKey ? "c2" : activeCursor;
        const t = clientXToSnappedTime(ev.clientX, rect.left, pane?.key);
        setActiveCursor(target);
        if (target === "c1") setCursor1T(t);
        else setCursor2T(t);
      }
    };

    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const handleMainCanvasMouseMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (!mainCanvasRef.current || draggingCursor || isPanning) return;
    pendingHoverEvRef.current = { clientX: e.clientX, clientY: e.clientY };
    if (hoverRafRef.current !== null) return;
    hoverRafRef.current = requestAnimationFrame(() => {
      hoverRafRef.current = null;
      const ev = pendingHoverEvRef.current;
      if (!ev || !mainCanvasRef.current || draggingCursor || isPanning) return;
      const rect = mainCanvasRef.current.getBoundingClientRect();
      const localX = ev.clientX - rect.left;
      const localY = ev.clientY - rect.top;

      if (cursorMode) {
        const hit = hitTestCursor(localX, 9);
        setHoveredCursor((prev) => (prev === hit ? prev : hit));
      } else {
        setHoveredCursor((prev) => (prev !== null ? null : prev));
      }

      const { padL, plotW, minT, spanT } = plotGeomRef.current;
      const pane = findPaneAtY(localY);
      if (pane && localX >= padL && localX <= padL + plotW) {
        const tSec = minT + ((localX - padL) / Math.max(1, plotW)) * spanT;
        const s = seriesMapRef.current.get(pane.key);
        const nearestPoint = s ? findNearestPoint(s.points, tSec) : null;
        setHoverInfo({ x: localX, y: localY, tSec, paneKey: pane.key, nearestPoint });
      } else {
        setHoverInfo((prev) => (prev !== null ? null : prev));
      }
    });
  };

  const handleMainCanvasDoubleClick = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (!mainCanvasRef.current) return;
    const rect = mainCanvasRef.current.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    const localY = e.clientY - rect.top;
    const pane = findPaneAtY(localY);
    if (pane && localX < PAD_L) {
      // Double-clicking a signal's Y-axis auto-fits THAT signal's Y-axis!
      fitYRange(pane.key);
    }
  };

  // Mouse wheel: over Y-axis strip -> zoom Y axis; over plot -> zoom X time axis
  const handleWheelZoom = (e: React.WheelEvent<HTMLCanvasElement>) => {
    e.preventDefault();
    if (!mainCanvasRef.current) return;
    const rect = mainCanvasRef.current.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    const localY = e.clientY - rect.top;
    const factor = e.deltaY > 0 ? 1.22 : 0.82;

    // 1. Wheel over left Y-axis strip zooms that pane's Y range
    if (localX < PAD_L) {
      const pane = findPaneAtY(localY);
      if (pane) {
        const cur = yRangesRef.current.get(pane.key) ?? pane.domain;
        const center = (cur.yMin + cur.yMax) / 2;
        const half = Math.max(1e-6, ((cur.yMax - cur.yMin) / 2) * factor);
        yRangesRef.current.set(pane.key, { yMin: center - half, yMax: center + half });
        setYRangeEpoch((v) => v + 1);
      }
      return;
    }

    // 2. Wheel over plot zooms X time axis
    const { padL, plotW, minT, spanT } = plotGeomRef.current;
    if (paused || manualViewRange) {
      const ratio = Math.max(0, Math.min(1, (localX - padL) / Math.max(1, plotW)));
      const anchorT = minT + ratio * spanT;
      const nextSpan = Math.max(0.05, Math.min(3600, spanT * factor));
      const nextMin = Math.max(0, anchorT - ratio * nextSpan);
      setManualViewRange({ minT: nextMin, maxT: nextMin + nextSpan });
    } else {
      setWindowSec((prev) => {
        const base = prev <= 0 ? spanT : prev;
        return Math.max(0.5, Math.min(600, Number((base * factor).toFixed(2))));
      });
    }
  };

  // Keyboard fine-tuning for selected cursor (Left/Right arrow)
  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!cursorMode) return;
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const dir = e.key === "ArrowRight" ? 1 : -1;
    const curT = activeCursor === "c1" ? cursor1T : cursor2T;
    if (curT == null) return;

    let nextT: number;
    if (snapToSample && selectedKey) {
      const pts = seriesMap.get(selectedKey)?.points ?? [];
      if (pts.length > 0) {
        let idx = pts.findIndex((p) => p.t_sec >= curT);
        if (idx < 0) idx = pts.length - 1;
        const stepCount = e.shiftKey ? 5 : 1;
        const nextIdx = Math.max(0, Math.min(pts.length - 1, idx + dir * stepCount));
        nextT = pts[nextIdx].t_sec;
      } else {
        nextT = curT + dir * timeDomain.spanT * (e.shiftKey ? 0.04 : 0.005);
      }
    } else {
      nextT = curT + dir * timeDomain.spanT * (e.shiftKey ? 0.04 : 0.005);
    }
    nextT = Math.max(timeDomain.minT, Math.min(timeDomain.maxT, nextT));
    if (activeCursor === "c1") setCursor1T(nextT);
    else setCursor2T(nextT);
  };

  const toggleCursors = () => {
    if (cursorMode) {
      setCursorMode(false);
      setHoveredCursor(null);
      setDraggingCursor(null);
    } else {
      setCursorMode(true);
      if (leftWidth < 320) {
        setLeftWidth(320);
      }
      const { minT, spanT, maxT } = timeDomain;
      if (cursor1T == null || cursor1T < minT || cursor1T > maxT) {
        setCursor1T(minT + spanT * 0.3);
      }
      if (cursor2T == null || cursor2T < minT || cursor2T > maxT) {
        setCursor2T(minT + spanT * 0.7);
      }
      setActiveCursor("c1");
    }
  };

  useEffect(() => {
    if (uiLoaded && cursorMode && leftWidth < 320) {
      setLeftWidth(320);
    }
  }, [uiLoaded, cursorMode, leftWidth, setLeftWidth]);

  const zoomXByButton = (factor: number) => {
    if (paused || manualViewRange) {
      const center = (timeDomain.minT + timeDomain.maxT) / 2;
      const nextSpan = Math.max(0.05, Math.min(3600, timeDomain.spanT * factor));
      const nextMin = Math.max(0, center - nextSpan / 2);
      setManualViewRange({ minT: nextMin, maxT: nextMin + nextSpan });
    } else {
      setWindowSec((prev) => {
        const base = prev <= 0 ? timeDomain.spanT : prev;
        return Math.max(0.5, Math.min(600, Number((base * factor).toFixed(2))));
      });
    }
  };

  const resumeLiveFollow = () => {
    setManualViewRange(null);
    setPaused(false);
  };

  const exportPng = () => {
    const c1 = cursorBarCanvasRef.current;
    const c2 = mainCanvasRef.current;
    const c3 = xAxisCanvasRef.current;
    if (!c1 || !c2 || !c3) return;

    const out = document.createElement("canvas");
    out.width = c2.width;
    out.height = c1.height + c2.height + c3.height;
    const ctx = out.getContext("2d");
    if (!ctx) return;

    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, out.width, out.height);
    ctx.drawImage(c1, 0, 0);
    ctx.drawImage(c2, 0, c1.height);
    ctx.drawImage(c3, 0, c1.height + c2.height);

    const a = document.createElement("a");
    a.href = out.toDataURL("image/png");
    a.download = `canx-scope-${new Date().toISOString().replace(/[:.]/g, "-")}.png`;
    a.click();
    pushToast("success", "示波器波形截图已导出为 PNG");
  };

  const startResizeSplit = (e: React.MouseEvent) => {
    const startX = e.clientX;
    const startW = leftWidth;
    const minW = cursorMode ? 320 : 240;
    const onMove = (ev: MouseEvent) => {
      setLeftWidth(Math.max(minW, Math.min(580, startW + (ev.clientX - startX))));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const signedDeltaT = cursor1T != null && cursor2T != null ? cursor2T - cursor1T : null;

  if (project !== null && nodeId && !scopeNode) {
    return (
      <div className="empty-state">
        未找到对应的示波器模块（可能已被删除）。
      </div>
    );
  }

  const mainCanvasCursorStyle = draggingCursor || hoveredCursor
    ? "ew-resize"
    : isPanning
    ? "grabbing"
    : cursorMode
    ? "crosshair"
    : "default";

  return (
    <div
      tabIndex={0}
      onKeyDown={handleKeyDown}
      onClick={() => colorPickerState && setColorPickerState(null)}
      style={{
        display: "flex",
        flexDirection: "column",
        height: "100%",
        background: "var(--bg-chrome)",
        border: "1px solid var(--border-strong)",
        outline: "none",
      }}
    >
      {/* Professional Oscilloscope Dense Industrial Toolbar */}
      <div
        className="ind-toolbar"
        style={{ border: "none", borderBottom: "1px solid var(--border-strong)", borderRadius: 0 }}
      >
        {/* Acquisition Run / Freeze */}
        <button
          className={`btn btn-sm ${paused ? "btn-active" : "btn-ghost"}`}
          title={paused ? "恢复实时波形采集" : "冻结波形以精细分析 (Pause)"}
          onClick={() => {
            if (paused) resumeLiveFollow();
            else setPaused(true);
          }}
        >
          {paused ? <Play size={12} color="#167936" /> : <Pause size={12} color="#b86200" />}
          {paused ? "恢复实时" : "冻结"}
        </button>

        {manualViewRange && (
          <button
            className="btn btn-sm btn-primary"
            title="退出历史平移回看，回到实时跟随模式"
            onClick={resumeLiveFollow}
          >
            <RotateCcw size={11} /> 回到实时
          </button>
        )}

        <div className="divider-v" />

        {/* Layout Mode: Separate (1 signal = 1 sub-window) vs Overlay */}
        <button
          className={`btn btn-sm ${layoutMode === "separate" ? "btn-active" : "btn-ghost"}`}
          title="独立分轨显示：每个信号一个独立子窗口 (Separate Diagrams)"
          onClick={() => {
            setLayoutMode("separate");
            persistConfig(bindings, { layout: "separate" });
          }}
        >
          <Rows3 size={12} /> 分轨
        </button>
        <button
          className={`btn btn-sm ${layoutMode === "overlay" ? "btn-active" : "btn-ghost"}`}
          title="同屏叠加显示：所有信号叠放在同一绘图区 (Overlay)"
          onClick={() => {
            setLayoutMode("overlay");
            persistConfig(bindings, { layout: "overlay" });
          }}
        >
          <Layers size={12} /> 叠加
        </button>

        <div className="divider-v" />

        {/* Auto-Fit Y Axis Button (crucial companion to monotonic expand-only Y axis!) */}
        <button
          className="btn btn-sm"
          title="按当前时间窗口内的信号数值范围重新适配所有纵坐标轴（平时纵坐标只增不减）"
          onClick={() => fitYRange()}
          disabled={visibleBindings.length === 0}
        >
          <MoveVertical size={12} color="#005fb8" /> 适配纵坐标
        </button>

        {/* Time Window & X-Zoom Controls */}
        <button
          className="btn btn-icon btn-ghost"
          title="放大时间轴 (Zoom In X)"
          onClick={() => zoomXByButton(0.65)}
        >
          <ZoomIn size={13} />
        </button>
        <button
          className="btn btn-icon btn-ghost"
          title="缩小时间轴 (Zoom Out X)"
          onClick={() => zoomXByButton(1.5)}
        >
          <ZoomOut size={13} />
        </button>
        <button
          className="btn btn-icon btn-ghost"
          title="显示全部已采集时间范围 (Fit All X)"
          onClick={() => {
            setManualViewRange(null);
            setWindowSec(0);
            persistConfig(bindings, { winSec: 0 });
          }}
        >
          <Maximize2 size={12} />
        </button>

        <select
          className="select"
          title="实时时间窗口宽度"
          value={windowSec}
          onChange={(e) => {
            const v = Number(e.target.value);
            setManualViewRange(null);
            setWindowSec(v);
            persistConfig(bindings, { winSec: v });
          }}
        >
          <option value={2}>2 s</option>
          <option value={5}>5 s</option>
          <option value={10}>10 s</option>
          <option value={15}>15 s</option>
          <option value={30}>30 s</option>
          <option value={60}>60 s</option>
          <option value={0}>Fit All</option>
        </select>

        {windowSec > 0 && (
          <button
            className={`btn btn-sm ${scrollMode === "sweep" ? "btn-active" : "btn-ghost"}`}
            title={
              scrollMode === "sweep"
                ? "当前：固定页扫描（本页内过去时刻波形完全不动，满页后翻下一页）；点击切换为连续滚动"
                : "当前：连续滚动（满窗后时间轴向左平滑滚动）；点击切换为固定页扫描"
            }
            onClick={() => setScrollMode((m) => (m === "roll" ? "sweep" : "roll"))}
          >
            {scrollMode === "sweep" ? "固定页" : "滚动"}
          </button>
        )}

        <div className="divider-v" />

        {/* Waveform Interpolation & Received Sample Point Markers */}
        <button
          className={`btn btn-sm ${stepMode ? "btn-active" : "btn-ghost"}`}
          title="切换阶梯保持 (Step/ZOH) 与线性连线 (Linear)"
          onClick={() => setStepMode((v) => !v)}
        >
          {stepMode ? "┌─┘ Step" : "╱ Linear"}
        </button>

        <button
          className={`btn btn-sm ${showPoints ? "btn-active" : "btn-ghost"}`}
          title="在 Step 和 Linear 波形上标记每帧实际报文收到的精确位置点"
          onClick={() => {
            const next = !showPoints;
            setShowPoints(next);
            persistConfig(bindings, { pts: next });
          }}
        >
          <CircleDot size={12} /> 报文点位
        </button>

        <button
          className={`btn btn-icon ${showGrid ? "btn-active" : "btn-ghost"}`}
          title="显示/隐藏背景网格"
          onClick={() => setShowGrid((v) => !v)}
        >
          <Grid3X3 size={12} />
        </button>

        <div className="divider-v" />

        {/* Interactive Draggable Measurement Cursors */}
        <button
          className={`btn btn-sm ${cursorMode ? "btn-primary" : "btn-ghost"}`}
          title="开启双游标测量：可直接拖动顶部 C1/C2 标签或游标竖线，方向键微调"
          onClick={toggleCursors}
        >
          <Crosshair size={12} /> 游标
        </button>

        {cursorMode && (
          <button
            className={`btn btn-sm ${snapToSample ? "btn-active" : "btn-ghost"}`}
            title="拖动游标时自动吸附到最近的实际 CAN 报文采样点"
            onClick={() => setSnapToSample((v) => !v)}
          >
            <Magnet size={11} /> 吸附点
          </button>
        )}

        <div className="divider-v" />

        {/* DBC Signal Search Modal Button */}
        <button
          className="btn btn-primary btn-sm"
          title="从 DBC 搜索并添加信号（也可在左侧信号区右击鼠标弹出）"
          onClick={() => setSearchModalOpen(true)}
        >
          <Plus size={12} /> 添加信号
        </button>

        <button
          className="btn btn-icon btn-ghost"
          title="导出当前示波器波形为 PNG 图片"
          onClick={exportPng}
          disabled={visibleBindings.length === 0}
        >
          <Camera size={13} />
        </button>

        {/* Connected Bus Badges */}
        <div style={{ marginLeft: "auto", display: "flex", gap: 4 }}>
          {connectedBuses.length === 0 ? (
            <span className="pill pill-rose">未连总线</span>
          ) : (
            connectedBuses.map((b) => (
              <span
                key={b.id}
                className={`pill ${b.mode === "replay" ? "pill-amber" : "pill-blue"}`}
              >
                {b.name}
              </span>
            ))
          )}
        </div>
      </div>

      {isDisabled && (
        <div className="panel-disabled-banner">
          <AlertTriangle size={14} color="#d97706" style={{ flexShrink: 0 }} />
          <span>模组已停用 — 实时波形采集已暂停，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}

      {/* Main Split Pane: Left Signal Legend Table (Right-Click to Search DBC) | Right Plot */}
      <div style={{ flex: 1, display: "flex", minHeight: 0, overflow: "hidden", background: "#ffffff" }}>
        {/* Left Signal Selection Window */}
        <div
          onContextMenu={(e) => {
            e.preventDefault();
            setSearchModalOpen(true);
          }}
          style={{
            width: leftWidth,
            display: "flex",
            flexDirection: "column",
            flexShrink: 0,
            background: "#ffffff",
            overflow: "hidden",
          }}
          title="在此区域右击鼠标可弹出 DBC 信号搜索窗口"
        >
          {/* Dedicated Cursor Selector Strip (Δt is displayed cleanly inside the left table below) */}
          {cursorMode && (
            <div className="scope-cursor-summary">
              <div className="scope-cursor-row">
                <button
                  className={`scope-cursor-chip ${activeCursor === "c1" ? "active-c1" : ""}`}
                  title="点击选中 C1（若超出当前时间窗将自动拉回）"
                  onClick={() => {
                    setActiveCursor("c1");
                    if (cursor1T == null || cursor1T < timeDomain.minT || cursor1T > timeDomain.maxT) {
                      setCursor1T(timeDomain.minT + timeDomain.spanT * 0.3);
                    }
                  }}
                >
                  <span className="dot" style={{ background: "#005fb8" }} />
                  C1: {cursor1T != null ? `${cursor1T.toFixed(4)}s` : "—"}
                </button>
                <button
                  className={`scope-cursor-chip ${activeCursor === "c2" ? "active-c2" : ""}`}
                  title="点击选中 C2（若超出当前时间窗将自动拉回）"
                  onClick={() => {
                    setActiveCursor("c2");
                    if (cursor2T == null || cursor2T < timeDomain.minT || cursor2T > timeDomain.maxT) {
                      setCursor2T(timeDomain.minT + timeDomain.spanT * 0.7);
                    }
                  }}
                >
                  <span className="dot" style={{ background: "#b86200" }} />
                  C2: {cursor2T != null ? `${cursor2T.toFixed(4)}s` : "—"}
                </button>
              </div>
            </div>
          )}

          <div className="table-wrap" style={{ border: "none", flex: 1 }}>
            <table className="data-table scope-signal-table">
              <colgroup>
                <col style={{ width: 38 }} />
                <col />
                {cursorMode ? (
                  <>
                    <col style={{ width: 62 }} />
                    <col style={{ width: 62 }} />
                    <col style={{ width: 62 }} />
                  </>
                ) : (
                  <>
                    <col style={{ width: 68 }} />
                    {leftWidth >= 330 && <col style={{ width: 84 }} />}
                  </>
                )}
                <col style={{ width: 54 }} />
              </colgroup>
              <thead>
                <tr>
                  <th></th>
                  <th>Signal</th>
                  {cursorMode ? (
                    <>
                      <th className="scope-num" style={{ color: "#005fb8" }}>C1</th>
                      <th className="scope-num" style={{ color: "#b86200" }}>C2</th>
                      <th className="scope-num">Δy</th>
                    </>
                  ) : (
                    <>
                      <th className="scope-num">Value</th>
                      {leftWidth >= 330 && <th className="scope-num">Min / Max</th>}
                    </>
                  )}
                  <th className="scope-num"></th>
                </tr>
              </thead>
              <tbody>
                {activeBindings.length === 0 ? (
                  <tr>
                    <td
                      colSpan={cursorMode ? 6 : leftWidth >= 330 ? 5 : 4}
                      style={{
                        color: "var(--text-muted)",
                        padding: "24px 12px",
                        textAlign: "center",
                        fontFamily: "var(--font-ui)",
                        whiteSpace: "normal",
                        lineHeight: 1.6,
                        height: "auto",
                      }}
                    >
                      在此信号窗口<b>右击鼠标</b>，从 DBC 搜索并添加信号
                      <br />
                      <span style={{ fontSize: 11 }}>支持 <code>*</code> 模糊搜索（如 <code>*SOC*</code>、<code>BMS*Temp</code>）</span>
                    </td>
                  </tr>
                ) : (
                  activeBindings.map((b, idx) => {
                    const st = seriesStats.get(b.key);
                    const isSel = b.key === selectedKey;
                    const deltaY =
                      cursorMode && st?.c1 != null && st?.c2 != null ? st.c2 - st.c1 : null;

                    return (
                      <tr
                        key={b.key}
                        className={isSel ? "row-selected" : ""}
                        onClick={() => setSelectedKey(b.key)}
                        style={{ cursor: "pointer" }}
                      >
                        <td>
                          <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                            <input
                              type="checkbox"
                              checked={b.visible}
                              onClick={(e) => e.stopPropagation()}
                              onChange={() =>
                                persistConfig(
                                  bindings.map((x) =>
                                    x.key === b.key ? { ...x, visible: !x.visible } : x
                                  )
                                )
                              }
                            />
                            <span
                              data-scope-color-trigger="true"
                              title="点击修改波形颜色"
                              onClick={(e) => {
                                e.stopPropagation();
                                const r = (e.target as HTMLElement).getBoundingClientRect();
                                setColorPickerState((prev) =>
                                  prev?.key === b.key ? null : { key: b.key, x: r.left, y: r.bottom + 4 }
                                );
                              }}
                              style={{
                                width: 10,
                                height: 10,
                                background: b.color,
                                border: isSel ? "1px solid #ffffff" : "1px solid #555",
                                borderRadius: 1,
                                display: "inline-block",
                                cursor: "pointer",
                                flexShrink: 0,
                              }}
                            />
                          </div>
                        </td>
                        <td
                          className="scope-signal-cell"
                          title={`${b.key}${b.unit ? ` [${b.unit}]` : ""}`}
                        >
                          <span style={{ fontWeight: isSel ? 600 : 500 }}>{b.label}</span>
                          {b.unit && (
                            <span style={{ opacity: 0.72, marginLeft: 3, fontSize: 10.5 }}>
                              [{b.unit}]
                            </span>
                          )}
                        </td>

                        {cursorMode ? (
                          <>
                            <td className="scope-num" style={{ fontWeight: 600 }} title={formatValue(st?.c1)}>
                              {formatValue(st?.c1)}
                            </td>
                            <td className="scope-num" style={{ fontWeight: 600 }} title={formatValue(st?.c2)}>
                              {formatValue(st?.c2)}
                            </td>
                            <td
                              className="scope-num"
                              title={
                                deltaY != null
                                  ? `${deltaY >= 0 ? "+" : ""}${formatValue(deltaY)}`
                                  : undefined
                              }
                            >
                              {deltaY != null
                                ? `${deltaY >= 0 ? "+" : ""}${formatValue(deltaY)}`
                                : "—"}
                            </td>
                          </>
                        ) : (
                          <>
                            <td className="scope-num" style={{ fontWeight: 600 }} title={formatValue(st?.last)}>
                              {formatValue(st?.last)}
                            </td>
                            {leftWidth >= 330 && (
                              <td
                                className="scope-num"
                                style={{ fontSize: 10.5, opacity: 0.85 }}
                                title={
                                  st?.min != null && st?.max != null
                                    ? `${formatAxisNumber(st.min)}/${formatAxisNumber(st.max)}`
                                    : undefined
                                }
                              >
                                {st?.min != null && st?.max != null
                                  ? `${formatAxisNumber(st.min)}/${formatAxisNumber(st.max)}`
                                  : "—"}
                              </td>
                            )}
                          </>
                        )}

                        <td className="scope-num" style={{ paddingRight: 4 }}>
                          <div style={{ display: "inline-flex", alignItems: "center", gap: 1 }}>
                            <button
                              className="scope-row-action"
                              style={{ color: isSel ? "#ffffff" : "#005fb8" }}
                              title="按当前窗口适配此信号 Y 轴"
                              onClick={(e) => {
                                e.stopPropagation();
                                fitYRange(b.key);
                              }}
                            >
                              <MoveVertical size={11} />
                            </button>
                            {layoutMode === "separate" && activeBindings.length > 1 && (
                              <>
                                <button
                                  className="scope-row-action"
                                  style={{ color: isSel ? "#ffffff" : "#4a5565" }}
                                  title="上移子窗口"
                                  disabled={idx === 0}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    moveSignalOrder(b.key, -1);
                                  }}
                                >
                                  <ArrowUp size={10} />
                                </button>
                                <button
                                  className="scope-row-action"
                                  style={{ color: isSel ? "#ffffff" : "#4a5565" }}
                                  title="下移子窗口"
                                  disabled={idx === activeBindings.length - 1}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    moveSignalOrder(b.key, 1);
                                  }}
                                >
                                  <ArrowDown size={10} />
                                </button>
                              </>
                            )}
                            <button
                              className="scope-row-action"
                              style={{ color: isSel ? "#ffffff" : "#788292" }}
                              title="移除信号"
                              onClick={(e) => {
                                e.stopPropagation();
                                yRangesRef.current.delete(b.key);
                                persistConfig(bindings.filter((x) => x.key !== b.key));
                              }}
                            >
                              <X size={11} />
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
              {cursorMode && (
                <tfoot className="scope-table-tfoot">
                  <tr>
                    <td>
                      <span className="scope-tfoot-badge">Δt</span>
                    </td>
                    <td>时间差 (C2 − C1)</td>
                    <td
                      colSpan={3}
                      className="scope-num"
                      title={
                        signedDeltaT != null
                          ? formatDeltaTime(signedDeltaT, { signed: true })
                          : undefined
                      }
                    >
                      {signedDeltaT != null
                        ? formatDeltaTime(signedDeltaT, { signed: true })
                        : "—"}
                    </td>
                    <td />
                  </tr>
                </tfoot>
              )}
            </table>
          </div>

          <div className="scope-left-hint">
            <span>右键此处搜索 DBC 信号 (支持 *)</span>
            <span style={{ fontFamily: "var(--font-mono)" }}>
              {visibleBindings.length}/{activeBindings.length} 轨
            </span>
          </div>
        </div>

        {/* Resizable Vertical Divider */}
        <div className="resizer-v" onMouseDown={startResizeSplit} />

        {/* Right Engineering Plot Column: Top Cursor Bar + Scrollable Stacked/Overlay Canvas + Sticky X-Axis */}
        <div
          ref={plotColumnRef}
          style={{
            flex: 1,
            minWidth: 260,
            display: "flex",
            flexDirection: "column",
            overflow: "hidden",
            background: "#ffffff",
          }}
        >
          {/* Top Draggable Cursor Handle Bar (pixel-aligned to main canvas width) */}
          <div style={{ height: CURSOR_BAR_H, flexShrink: 0, background: "#f2f5f9", overflow: "hidden" }}>
            <canvas
              ref={cursorBarCanvasRef}
              onMouseDown={handleCursorBarMouseDown}
              onMouseMove={handleCursorBarMouseMove}
              onMouseLeave={() => !draggingCursor && setHoveredCursor(null)}
              style={{
                width: plotViewport.width,
                height: CURSOR_BAR_H,
                display: "block",
                cursor: cursorMode
                  ? draggingCursor || hoveredCursor
                    ? "ew-resize"
                    : "pointer"
                  : "default",
              }}
            />
          </div>

          {/* Vertically Scrollable Waveform Panes Area */}
          <div
            ref={scrollWrapRef}
            style={{
              flex: 1,
              minHeight: 0,
              overflowY: layoutMode === "separate" ? "auto" : "hidden",
              overflowX: "hidden",
              position: "relative",
              background: "#ffffff",
            }}
          >
            <canvas
              ref={mainCanvasRef}
              onMouseDown={handleMainCanvasMouseDown}
              onMouseMove={handleMainCanvasMouseMove}
              onMouseLeave={() => {
                pendingHoverEvRef.current = null;
                setHoverInfo(null);
                if (!draggingCursor) setHoveredCursor(null);
              }}
              onDoubleClick={handleMainCanvasDoubleClick}
              onWheel={handleWheelZoom}
              style={{
                width: plotViewport.width,
                height: paneMetrics.totalHeight,
                display: "block",
                cursor: mainCanvasCursorStyle,
              }}
            />
            <canvas
              ref={overlayCanvasRef}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                width: plotViewport.width,
                height: paneMetrics.totalHeight,
                pointerEvents: "none",
                display: "block",
              }}
            />
          </div>

          {/* Sticky Bottom Shared X-Axis Ruler (pixel-aligned to main canvas width) */}
          <div style={{ height: X_AXIS_H, flexShrink: 0, background: "#f7f9fc", overflow: "hidden" }}>
            <canvas
              ref={xAxisCanvasRef}
              style={{
                width: plotViewport.width,
                height: X_AXIS_H,
                display: "block",
              }}
            />
          </div>
        </div>
      </div>

      {/* Bottom Industrial Status & Cursor Measurement Readout Bar */}
      <div className="ind-statusbar" style={{ fontFamily: "var(--font-mono)" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 14, overflow: "hidden" }}>
          <span>
            模式: <b>{layoutMode === "separate" ? "分轨独立" : "同屏叠加"}</b>
          </span>
          <span>
            Y轴: <b style={{ color: "#005fb8" }}>只增不减</b>
          </span>
          {cursorMode && (
            <>
              <span
                style={{
                  color: "#005fb8",
                  fontWeight: activeCursor === "c1" ? 700 : 500,
                  cursor: "pointer",
                }}
                title="点击选中 C1（若超出视野将自动拉回当前窗口）"
                onClick={() => {
                  setActiveCursor("c1");
                  if (cursor1T == null || cursor1T < timeDomain.minT || cursor1T > timeDomain.maxT) {
                    setCursor1T(timeDomain.minT + timeDomain.spanT * 0.3);
                  }
                }}
              >
                C1: {cursor1T != null ? `${cursor1T.toFixed(4)}s` : "—"}
              </span>
              <span
                style={{
                  color: "#b86200",
                  fontWeight: activeCursor === "c2" ? 700 : 500,
                  cursor: "pointer",
                }}
                title="点击选中 C2（若超出视野将自动拉回当前窗口）"
                onClick={() => {
                  setActiveCursor("c2");
                  if (cursor2T == null || cursor2T < timeDomain.minT || cursor2T > timeDomain.maxT) {
                    setCursor2T(timeDomain.minT + timeDomain.spanT * 0.7);
                  }
                }}
              >
                C2: {cursor2T != null ? `${cursor2T.toFixed(4)}s` : "—"}
              </span>
              {signedDeltaT != null && (
                <span>
                  Δt: <b>{formatDeltaTime(Math.abs(signedDeltaT))}</b>
                </span>
              )}
            </>
          )}
          {timeDomain.anyDownsampled && (
            <span className="pill pill-amber" style={{ fontFamily: "var(--font-ui)" }}>
              已降采样 · 放大可看逐帧点位
            </span>
          )}
        </div>
        <span style={{ fontFamily: "var(--font-ui)", whiteSpace: "nowrap" }}>
          {cursorMode
            ? "拖拽 C1/C2 游标测量 · ←/→ 微调 · 左侧右键搜 DBC"
            : "左侧右键搜 DBC 添加信号 · 双击 Y 轴适配单轨"}
        </span>
      </div>

      {/* Inline Color Picker Popover (clamped above .ind-statusbar, outside-click closes) */}
      {colorPickerState && (
        <div
          ref={colorPopoverRef}
          className="scope-color-popover"
          style={{
            left: Math.max(8, Math.min(colorPickerState.x, window.innerWidth - 154)),
            top:
              colorPickerState.y + 62 > window.innerHeight - 28
                ? Math.max(8, colorPickerState.y - 78)
                : Math.max(8, Math.min(colorPickerState.y, window.innerHeight - 88)),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          {PALETTE.map((c) => (
            <button
              key={c}
              className="scope-color-chip"
              style={{ background: c }}
              title={c}
              onClick={() => {
                persistConfig(
                  bindings.map((x) => (x.key === colorPickerState.key ? { ...x, color: c } : x))
                );
                setColorPickerState(null);
              }}
            />
          ))}
        </div>
      )}

      {/* DBC Signal Wildcard Search Modal */}
      <SignalSearchModal
        open={searchModalOpen}
        onClose={() => setSearchModalOpen(false)}
        connectedBuses={connectedBuses}
        existingKeys={existingKeys}
        onAddSignals={handleAddSignalsFromModal}
      />
    </div>
  );
};
