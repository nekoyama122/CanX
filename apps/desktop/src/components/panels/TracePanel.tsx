import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  BarChart3,
  CheckCircle2,
  Clock,
  Download,
  Filter,
  GripVertical,
  Mail,
  MinusCircle,
  MinusSquare,
  Pause,
  Play,
  PlusSquare,
  RotateCcw,
  Send,
  SlidersHorizontal,
  Trash2,
  Unlink,
  Waves,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { DecodedSignal, FixedTraceRow, TraceEntry, TraceStatRow } from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";
import { matchesWildcardTargets } from "../../utils/wildcardSearch";

const TRACE_ROW_H = 24;
const TRACE_OVERSCAN = 12;

interface TracePanelProps {
  nodeId?: string;
}

interface DbcMsgOption {
  busId: string;
  id: number;
  idHex: string;
  name: string;
}

interface FilterMsgItem {
  id: number;
  name?: string;
  isExtended?: boolean;
  isError?: boolean;
}

type FilterListKind = "pass" | "stop";
type DropZoneKind = FilterListKind | "stats";
type DragOrigin = "trace" | FilterListKind;

interface ActiveDragState {
  item: FilterMsgItem;
  origin: DragOrigin;
  overZone: DropZoneKind | null;
}

interface RowContextPayload {
  x: number;
  y: number;
  id: number;
  name?: string;
  isExtended?: boolean;
  isError?: boolean;
}

function computeStatsSig(rows: TraceStatRow[]): string {
  if (rows.length === 0) return "0";
  let totalCnt = 0;
  let tsMix = 0;
  let sigCnt = 0;
  let errCnt = 0;
  for (let i = 0; i < rows.length; i++) {
    const r = rows[i];
    totalCnt += r.count;
    tsMix = (tsMix + (r.last_timestamp_us % 1_000_000_007)) % 1_000_000_007;
    sigCnt += r.signals.length;
    if (r.is_error) errCnt += 1;
  }
  const first = rows[0];
  const last = rows[rows.length - 1];
  return `${rows.length}|${totalCnt}|${tsMix}|${sigCnt}|${errCnt}|${first.bus_id}:${first.id}:${first.is_error ? 1 : 0}|${last.bus_id}:${last.id}:${last.is_error ? 1 : 0}`;
}

function computeFixedSig(queryKey: string, rows: FixedTraceRow[]): string {
  if (rows.length === 0) return `${queryKey}|0`;
  let totalCnt = 0;
  let tsMix = 0;
  let errCnt = 0;
  for (let i = 0; i < rows.length; i++) {
    const r = rows[i];
    totalCnt += r.count;
    tsMix = (tsMix + (r.entry.frame.timestamp_us % 1_000_000_007)) % 1_000_000_007;
    if (r.entry.frame.is_error) errCnt += 1;
  }
  return `${queryKey}|${rows.length}|${totalCnt}|${tsMix}|${errCnt}`;
}

interface MemoChronoRowProps {
  entry: TraceEntry;
  rowKey: string;
  displayTime: string;
  isOpen: boolean;
  isSel: boolean;
  onBeginDrag: (ev: React.MouseEvent, item: FilterMsgItem, origin: DragOrigin) => void;
  onSelect: (rowKey: string, ev: React.MouseEvent) => void;
  onToggleExpand: (rowKey: string) => void;
  onContext: (rowKey: string, payload: RowContextPayload) => void;
}

const TraceChronoRow = React.memo<MemoChronoRowProps>(
  ({ entry: e, rowKey, displayTime, isOpen, isSel, onBeginDrag, onSelect, onToggleExpand, onContext }) => {
    const isError = Boolean(e.frame.is_error);
    const dragItem: FilterMsgItem = {
      id: e.frame.id,
      name: e.message_name ?? (isError ? "Error Frame" : undefined),
      isExtended: e.frame.is_extended,
      isError,
    };
    return (
      <tr
        className={`trace-row-draggable${isError ? " trace-row-error" : ""}${isSel ? " row-selected" : ""}`}
        style={{ height: TRACE_ROW_H }}
        onMouseDown={(ev) => onBeginDrag(ev, dragItem, "trace")}
        onClick={(ev) => {
          ev.stopPropagation();
          onSelect(rowKey, ev);
        }}
        onDoubleClick={() => e.signals.length > 0 && onToggleExpand(rowKey)}
        onContextMenu={(ev) => {
          ev.preventDefault();
          onContext(rowKey, {
            x: ev.clientX,
            y: ev.clientY,
            id: e.frame.id,
            name: e.message_name ?? (isError ? "Error Frame" : undefined),
            isExtended: e.frame.is_extended,
            isError,
          });
        }}
      >
        <td>
          <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
            {e.signals.length > 0 ? (
              <span
                data-no-drag="true"
                onClick={(ev) => {
                  ev.stopPropagation();
                  onToggleExpand(rowKey);
                }}
                style={{ cursor: "pointer", display: "inline-flex" }}
              >
                {isOpen ? <MinusSquare size={12} /> : <PlusSquare size={12} />}
              </span>
            ) : (
              <span style={{ width: 12 }} />
            )}
            {isError ? (
              <AlertTriangle size={12} color={isSel ? "#ffffff" : "#c62828"} />
            ) : (
              <Mail size={12} color={isSel ? "#ffffff" : "#4a5565"} />
            )}
          </div>
        </td>
        <td>{displayTime}</td>
        <td>CAN {e.frame.channel || 1}</td>
        <td style={{ fontWeight: 600 }}>
          {isError && e.frame.id === 0
            ? "ERR"
            : e.frame.id.toString(16).toUpperCase().padStart(3, "0")}
        </td>
        <td style={{ fontWeight: 600 }}>{e.message_name ?? (isError ? "Error Frame" : "")}</td>
        <td>{isError ? "Error Frame" : e.frame.is_fd ? "CAN FD Frame" : "CAN Frame"}</td>
        <td>{e.frame.direction === "replay" ? "Rpl" : e.frame.direction === "tx" ? "Tx" : "Rx"}</td>
        <td>{e.frame.dlc}</td>
        <td>{e.frame.data.length}</td>
        <td>
          {e.frame.data.map((b) => b.toString(16).toUpperCase().padStart(2, "0")).join(" ")}
        </td>
        <td>{e.frame.brs ? 1 : 0}</td>
        <td>{e.frame.esi ? 1 : 0}</td>
      </tr>
    );
  }
);

interface MemoFixedRowProps {
  row: FixedTraceRow;
  rowKey: string;
  displayTime: string;
  isOpen: boolean;
  isSel: boolean;
  onBeginDrag: (ev: React.MouseEvent, item: FilterMsgItem, origin: DragOrigin) => void;
  onSelect: (rowKey: string, ev: React.MouseEvent) => void;
  onToggleExpand: (rowKey: string) => void;
  onContext: (rowKey: string, payload: RowContextPayload) => void;
}

const TraceFixedRow = React.memo<MemoFixedRowProps>(
  ({ row: r, rowKey, displayTime, isOpen, isSel, onBeginDrag, onSelect, onToggleExpand, onContext }) => {
    const e = r.entry;
    const isError = Boolean(e.frame.is_error);
    const changedSet = useMemo(() => new Set(r.changed_byte_indices), [r.changed_byte_indices]);
    const dragItem: FilterMsgItem = {
      id: e.frame.id,
      name: e.message_name ?? (isError ? "Error Frame" : undefined),
      isExtended: e.frame.is_extended,
      isError,
    };
    return (
      <tr
        className={`trace-row-draggable${isError ? " trace-row-error" : ""}${isSel ? " row-selected" : ""}`}
        style={{ height: TRACE_ROW_H }}
        onMouseDown={(ev) => onBeginDrag(ev, dragItem, "trace")}
        onClick={(ev) => {
          ev.stopPropagation();
          onSelect(rowKey, ev);
        }}
        onDoubleClick={() => e.signals.length > 0 && onToggleExpand(rowKey)}
        onContextMenu={(ev) => {
          ev.preventDefault();
          onContext(rowKey, {
            x: ev.clientX,
            y: ev.clientY,
            id: e.frame.id,
            name: e.message_name ?? (isError ? "Error Frame" : undefined),
            isExtended: e.frame.is_extended,
            isError,
          });
        }}
      >
        <td>
          <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
            {e.signals.length > 0 ? (
              <span
                data-no-drag="true"
                onClick={(ev) => {
                  ev.stopPropagation();
                  onToggleExpand(rowKey);
                }}
                style={{ cursor: "pointer", display: "inline-flex" }}
              >
                {isOpen ? <MinusSquare size={12} /> : <PlusSquare size={12} />}
              </span>
            ) : (
              <span style={{ width: 12 }} />
            )}
            {isError ? (
              <AlertTriangle size={12} color={isSel ? "#ffffff" : "#c62828"} />
            ) : (
              <Mail size={12} color={isSel ? "#ffffff" : "#4a5565"} />
            )}
          </div>
        </td>
        <td>{displayTime}</td>
        <td>CAN {e.frame.channel || 1}</td>
        <td style={{ fontWeight: 600 }}>
          {isError && e.frame.id === 0
            ? "ERR"
            : e.frame.id.toString(16).toUpperCase().padStart(3, "0")}
        </td>
        <td style={{ fontWeight: 600 }}>{e.message_name ?? (isError ? "Error Frame" : "")}</td>
        <td>{isError ? "Error Frame" : e.frame.is_fd ? "CAN FD Frame" : "CAN Frame"}</td>
        <td>{e.frame.direction === "replay" ? "Rpl" : e.frame.direction === "tx" ? "Tx" : "Rx"}</td>
        <td>{e.frame.dlc}</td>
        <td>{e.frame.data.length}</td>
        <td>
          {e.frame.data.map((b, idx) => (
            <span
              key={idx}
              className={!isSel && changedSet.has(idx) ? "byte-changed" : ""}
              style={{ marginRight: 4 }}
            >
              {b.toString(16).toUpperCase().padStart(2, "0")}
            </span>
          ))}
        </td>
        <td>{e.frame.brs ? 1 : 0}</td>
        <td>{e.frame.esi ? 1 : 0}</td>
        <td>{(r.delta_us / 1000).toFixed(1)}</td>
        <td>{r.count}</td>
      </tr>
    );
  }
);

type VirtualTraceRowItem =
  | { kind: "chrono"; key: string; entry: TraceEntry; displayTime: string }
  | { kind: "chrono_sig"; key: string; signal: DecodedSignal }
  | { kind: "fixed"; key: string; row: FixedTraceRow; displayTime: string }
  | { kind: "fixed_sig"; key: string; signal: DecodedSignal };

interface VisibleFrameMeta {
  key: string;
  timestamp_us: number;
}

function formatCanIdHex(id: number, isExtended?: boolean): string {
  const pad = isExtended || id > 0x7ff ? 8 : 3;
  return `0x${id.toString(16).toUpperCase().padStart(pad, "0")}`;
}

function formatTimeDiffUs(diffUs: number): string {
  const absUs = Math.abs(diffUs);
  const secStr = (absUs / 1_000_000).toFixed(6);
  const msStr = (absUs / 1000).toFixed(3);
  if (absUs < 1000) {
    return `${absUs} µs (${msStr} ms / ${secStr} s)`;
  }
  return `${msStr} ms (${secStr} s)`;
}

function formatStatCycle(us: number | null | undefined, unit: "ms" | "s"): string {
  if (us === null || us === undefined) return "—";
  return unit === "ms" ? (us / 1000).toFixed(2) : (us / 1_000_000).toFixed(4);
}

function formatStatSignalVal(val: number): string {
  if (!Number.isFinite(val)) return "—";
  const abs = Math.abs(val);
  if (abs >= 1000) return val.toFixed(1);
  if (abs >= 10) return val.toFixed(2);
  return val.toFixed(3);
}

function filterMsgMatchKey(id: number, isError?: boolean): string {
  return `${id}:${isError ? "err" : "ok"}`;
}

function filterItemKey(list: FilterListKind, id: number, isError?: boolean): string {
  return `${list}:${id}:${isError ? "err" : "ok"}`;
}

function traceStatKey(busId: string, id: number, isError?: boolean): string {
  return `${busId}_${id}_${isError ? "err" : "ok"}`;
}

function parseStatKeyMeta(statKey: string): { id: number; isError: boolean } | null {
  const lastIdx = statKey.lastIndexOf("_");
  if (lastIdx <= 0) return null;
  const errFlag = statKey.slice(lastIdx + 1);
  const prevIdx = statKey.lastIndexOf("_", lastIdx - 1);
  if (prevIdx < 0) return null;
  const id = Number(statKey.slice(prevIdx + 1, lastIdx));
  if (Number.isNaN(id)) return null;
  return { id, isError: errFlag === "err" };
}

function formatTraceIdDisplay(id: number, isExtended?: boolean, isError?: boolean): string {
  if (isError && id === 0) return "ERR";
  return formatCanIdHex(id, isExtended);
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

interface TraceUiState {
  mode: "chronological" | "fixed";
  paused: boolean;
  relativeTime: boolean;
  showFilterPane: boolean;
  showStatsPane: boolean;
  filterWidth: number;
  statsWidth: number;
  statsMode: "all" | "custom";
  statsUnit: "ms" | "s";
  pinnedStatItems: FilterMsgItem[];
  showTxBar: boolean;
  filterActive: boolean;
  passFilterEnabled: boolean;
  stopFilterEnabled: boolean;
  passItems: FilterMsgItem[];
  stopItems: FilterMsgItem[];
  changedOnly: boolean;
  activeBusTab: string;
  searchText: string;
}

const DEFAULT_TRACE_UI_STATE: TraceUiState = {
  mode: "chronological",
  paused: false,
  relativeTime: false,
  showFilterPane: true,
  showStatsPane: true,
  filterWidth: 214,
  statsWidth: 356,
  statsMode: "all",
  statsUnit: "ms",
  pinnedStatItems: [],
  showTxBar: false,
  filterActive: false,
  passFilterEnabled: true,
  stopFilterEnabled: true,
  passItems: [],
  stopItems: [],
  changedOnly: false,
  activeBusTab: "",
  searchText: "",
};

export const TracePanel: React.FC<TracePanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const measurementState = useCanxStore((s) => s.measurementState);
  const replays = useCanxStore((s) => s.replays);
  const replayRevision = useCanxStore((s) => s.replayRevision);
  const pushToast = useCanxStore((s) => s.pushToast);

  const traceNode = useMemo(
    () => (project?.nodes ?? []).find((n) => (nodeId ? n.id === nodeId && n.kind === "trace" : n.kind === "trace")),
    [project, nodeId]
  );

  const isDisabled = traceNode?.kind === "trace" && traceNode.config.enabled === false;
  const uiKey = traceNode ? `panel::${traceNode.id}` : nodeId ? `panel::${nodeId}` : "";
  const [uiState, setUiState, { loaded: uiLoaded }] = useModuleUiState<TraceUiState>(
    uiKey,
    DEFAULT_TRACE_UI_STATE
  );

  const {
    mode,
    paused,
    relativeTime,
    showFilterPane,
    showStatsPane,
    filterWidth,
    statsWidth,
    statsMode,
    statsUnit,
    pinnedStatItems,
    showTxBar,
    filterActive,
    passFilterEnabled,
    stopFilterEnabled,
    passItems,
    stopItems,
    changedOnly,
    activeBusTab,
    searchText,
  } = uiState;

  const setUiField = useCallback(
    <K extends keyof TraceUiState>(
      field: K,
      valOrFn: TraceUiState[K] | ((prev: TraceUiState[K]) => TraceUiState[K])
    ) => {
      setUiState((prev) => {
        const nextVal =
          typeof valOrFn === "function"
            ? (valOrFn as (p: TraceUiState[K]) => TraceUiState[K])(prev[field])
            : valOrFn;
        if (Object.is(prev[field], nextVal)) return prev;
        return { ...prev, [field]: nextVal };
      });
    },
    [setUiState]
  );

  const setMode = useCallback((v: "chronological" | "fixed") => setUiField("mode", v), [setUiField]);
  const setPaused = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("paused", v), [setUiField]);
  const setRelativeTime = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("relativeTime", v), [setUiField]);
  const setShowFilterPane = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showFilterPane", v), [setUiField]);
  const setShowStatsPane = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showStatsPane", v), [setUiField]);
  const setFilterWidth = useCallback((v: number) => setUiField("filterWidth", v), [setUiField]);
  const setStatsWidth = useCallback((v: number) => setUiField("statsWidth", v), [setUiField]);
  const setStatsMode = useCallback((v: "all" | "custom") => setUiField("statsMode", v), [setUiField]);
  const setStatsUnit = useCallback((v: "ms" | "s" | ((p: "ms" | "s") => "ms" | "s")) => setUiField("statsUnit", v), [setUiField]);
  const setPinnedStatItems = useCallback((v: FilterMsgItem[] | ((p: FilterMsgItem[]) => FilterMsgItem[])) => setUiField("pinnedStatItems", v), [setUiField]);
  const setShowTxBar = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showTxBar", v), [setUiField]);
  const setFilterActive = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("filterActive", v), [setUiField]);
  const setPassFilterEnabled = useCallback((v: boolean) => setUiField("passFilterEnabled", v), [setUiField]);
  const setStopFilterEnabled = useCallback((v: boolean) => setUiField("stopFilterEnabled", v), [setUiField]);
  const setPassItems = useCallback((v: FilterMsgItem[] | ((p: FilterMsgItem[]) => FilterMsgItem[])) => setUiField("passItems", v), [setUiField]);
  const setStopItems = useCallback((v: FilterMsgItem[] | ((p: FilterMsgItem[]) => FilterMsgItem[])) => setUiField("stopItems", v), [setUiField]);
  const setChangedOnly = useCallback((v: boolean) => setUiField("changedOnly", v), [setUiField]);
  const setActiveBusTab = useCallback((v: string) => setUiField("activeBusTab", v), [setUiField]);
  const setSearchText = useCallback((v: string) => setUiField("searchText", v), [setUiField]);

  // Strictly compute ONLY connected CAN buses for this Trace module
  const connectedBuses = useMemo(() => {
    if (!project || !traceNode) return [];
    const busIds = new Set<string>();
    for (const e of project.edges) {
      const peerId = e.source === traceNode.id ? e.target : e.target === traceNode.id ? e.source : null;
      if (peerId && project.nodes.some((n) => n.id === peerId && n.kind === "can_bus")) {
        busIds.add(peerId);
      }
    }
    return project.nodes.filter((n) => n.kind === "can_bus" && busIds.has(n.id));
  }, [project, traceNode]);

  const connectedBusIds = useMemo(() => connectedBuses.map((b) => b.id), [connectedBuses]);
  const connectedBusSig = connectedBusIds.join(",");
  const connectedDbcSig = useMemo(
    () =>
      connectedBuses
        .map((b) =>
          b.kind === "can_bus" ? `${b.id}:${b.config.dbc_files.join(",")}` : b.id
        )
        .join("|"),
    [connectedBuses]
  );
  const connectedLiveBuses = useMemo(
    () => connectedBuses.filter((b) => b.kind === "can_bus" && b.config.mode === "live"),
    [connectedBuses]
  );

  // Transient UI states (not persisted)
  const [autoPaused, setAutoPaused] = useState(false);
  const [statRows, setStatRows] = useState<TraceStatRow[]>([]);
  const [selectedStatIds, setSelectedStatIds] = useState<Set<string>>(() => new Set());
  const [selectedFilterKeys, setSelectedFilterKeys] = useState<Set<string>>(() => new Set());
  const [expandedStats, setExpandedStats] = useState<Record<string, boolean>>({});

  // Pointer-based Drag & Drop state (ghost position updated via ref transform -> 0 table re-renders on mousemove!)
  const [dragState, setDragState] = useState<ActiveDragState | null>(null);
  const dragGhostRef = useRef<HTMLDivElement | null>(null);
  const dragPosRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 });
  const isDraggingTraceRef = useRef(false);
  const passSectionRef = useRef<HTMLDivElement | null>(null);
  const stopSectionRef = useRef<HTMLDivElement | null>(null);
  const statsPaneRef = useRef<HTMLDivElement | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);
  const showFilterPaneRef = useRef(showFilterPane);
  showFilterPaneRef.current = showFilterPane;
  const showStatsPaneRef = useRef(showStatsPane);
  showStatsPaneRef.current = showStatsPane;

  // Virtual table scroll viewport state
  const [virtScrollTop, setVirtScrollTop] = useState(0);
  const [virtViewportH, setVirtViewportH] = useState(520);
  const scrollRafRef = useRef<number | null>(null);
  const [manualRefreshTick, setManualRefreshTick] = useState(0);

  // Transient selection & data state
  const [dbcOptions, setDbcOptions] = useState<DbcMsgOption[]>([]);
  const [entries, setEntries] = useState<TraceEntry[]>([]);
  const [fixedRows, setFixedRows] = useState<FixedTraceRow[]>([]);
  const [total, setTotal] = useState(0);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [selectedRowKeys, setSelectedRowKeys] = useState<Set<string>>(() => new Set());
  const selectionAnchorKeyRef = useRef<string | null>(null);
  const selectionFocusKeyRef = useRef<string | null>(null);
  const visibleFrameMetasRef = useRef<VisibleFrameMeta[]>([]);
  const [rowMenu, setRowMenu] = useState<RowContextPayload | null>(null);
  const [rowMenuPos, setRowMenuPos] = useState<{ left: number; top: number } | null>(null);
  const rowMenuRef = useRef<HTMLDivElement | null>(null);

  // Bounded seq -> TraceEntry identity cache so unchanged rows preserve reference identity for React.memo
  const entryCacheRef = useRef<Map<number, TraceEntry>>(new Map());
  const prevTotalRef = useRef<number>(0);

  // Refs for race-free auto-pause, scroll tracking and snapshot polling
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const autoPausedRef = useRef(autoPaused);
  autoPausedRef.current = autoPaused;
  const hasDataRef = useRef(false);
  hasDataRef.current = entries.length > 0 || fixedRows.length > 0;
  const lastQueryKeyRef = useRef<string>("");
  const lastTraceSigRef = useRef<string>("");
  const lastStatsSigRef = useRef<string>("");
  const lastStatsFetchMsRef = useRef<number>(0);
  const pollInFlightRef = useRef(false);
  const tableWrapRef = useRef<HTMLDivElement | null>(null);
  const lastScrollPosRef = useRef<{ top: number; left: number }>({ top: 0, left: 0 });
  const ignoreScrollUntilRef = useRef<number>(0);
  const modeRef = useRef(mode);
  modeRef.current = mode;

  // Quick Manual TX
  const [txBus, setTxBus] = useState<string>("");
  const [txIdHex, setTxIdHex] = useState("120");
  const [txDataHex, setTxDataHex] = useState("E8 03 01 10 00 00 00 00");

  const dbcNameById = useMemo(() => {
    const map = new Map<number, string>();
    for (const opt of dbcOptions) {
      if (!map.has(opt.id) && opt.name) {
        map.set(opt.id, opt.name);
      }
    }
    return map;
  }, [dbcOptions]);

  const triggerAutoPause = useCallback(() => {
    if (pausedRef.current || !hasDataRef.current) return;
    pausedRef.current = true;
    setPaused(true);
    setAutoPaused(true);
  }, []);

  const resumeTrace = useCallback(() => {
    ignoreScrollUntilRef.current = performance.now() + 220;
    if (modeRef.current === "chronological" && tableWrapRef.current) {
      tableWrapRef.current.scrollTop = 0;
      lastScrollPosRef.current = { top: 0, left: tableWrapRef.current.scrollLeft };
    } else if (tableWrapRef.current) {
      lastScrollPosRef.current = {
        top: tableWrapRef.current.scrollTop,
        left: tableWrapRef.current.scrollLeft,
      };
    }
    pausedRef.current = false;
    setPaused(false);
    setAutoPaused(false);
  }, []);

  const toggleManualPause = useCallback(() => {
    if (pausedRef.current) {
      resumeTrace();
    } else {
      pausedRef.current = true;
      setPaused(true);
      setAutoPaused(false);
    }
  }, [resumeTrace]);

  const upsertFilterItem = useCallback((list: FilterListKind, item: FilterMsgItem) => {
    const updater = (prev: FilterMsgItem[]) => {
      const idx = prev.findIndex(
        (x) => x.id === item.id && Boolean(x.isError) === Boolean(item.isError)
      );
      if (idx >= 0) {
        if (!prev[idx].name && item.name) {
          const next = [...prev];
          next[idx] = { ...next[idx], name: item.name };
          return next;
        }
        return prev;
      }
      return [...prev, item];
    };

    if (list === "pass") {
      setPassItems(updater);
      setPassFilterEnabled(true);
    } else {
      setStopItems(updater);
      setStopFilterEnabled(true);
    }
    setFilterActive(true);
  }, []);

  const removeFilterItem = useCallback((list: FilterListKind, id: number, isError?: boolean) => {
    if (list === "pass") {
      setPassItems((prev) =>
        prev.filter((x) => !(x.id === id && Boolean(x.isError) === Boolean(isError)))
      );
    } else {
      setStopItems((prev) =>
        prev.filter((x) => !(x.id === id && Boolean(x.isError) === Boolean(isError)))
      );
    }
    const key = filterItemKey(list, id, isError);
    setSelectedFilterKeys((prev) => {
      if (!prev.has(key)) return prev;
      const next = new Set(prev);
      next.delete(key);
      return next;
    });
  }, []);

  const removeSelectedFilterItems = useCallback(() => {
    setSelectedFilterKeys((sel) => {
      if (sel.size === 0) return sel;
      const passDel = new Set<string>();
      const stopDel = new Set<string>();
      for (const k of sel) {
        const [list, rawId, errFlag] = k.split(":");
        const id = Number(rawId);
        const matchKey = filterMsgMatchKey(id, errFlag === "err");
        if (list === "pass") passDel.add(matchKey);
        else if (list === "stop") stopDel.add(matchKey);
      }
      if (passDel.size > 0) {
        setPassItems((prev) => prev.filter((x) => !passDel.has(filterMsgMatchKey(x.id, x.isError))));
      }
      if (stopDel.size > 0) {
        setStopItems((prev) => prev.filter((x) => !stopDel.has(filterMsgMatchKey(x.id, x.isError))));
      }
      return new Set();
    });
  }, []);

  const addPinnedStatItem = useCallback((item: FilterMsgItem) => {
    setPinnedStatItems((prev) => {
      const idx = prev.findIndex(
        (x) => x.id === item.id && Boolean(x.isError) === Boolean(item.isError)
      );
      if (idx >= 0) {
        if (!prev[idx].name && item.name) {
          const next = [...prev];
          next[idx] = { ...next[idx], name: item.name };
          return next;
        }
        return prev;
      }
      return [...prev, item];
    });
    setShowStatsPane(true);
    setStatsMode("custom");
  }, []);

  const removePinnedStatItem = useCallback((id: number, isError?: boolean) => {
    setPinnedStatItems((prev) =>
      prev.filter((x) => !(x.id === id && Boolean(x.isError) === Boolean(isError)))
    );
    setSelectedStatIds((prev) => {
      if (prev.size === 0) return prev;
      let changed = false;
      const next = new Set<string>();
      for (const k of prev) {
        const meta = parseStatKeyMeta(k);
        if (meta && meta.id === id && meta.isError === Boolean(isError)) {
          changed = true;
        } else {
          next.add(k);
        }
      }
      return changed ? next : prev;
    });
  }, []);

  const removeSelectedStatItems = useCallback(() => {
    setSelectedStatIds((sel) => {
      if (sel.size === 0) return sel;
      const delSet = new Set<string>();
      for (const k of sel) {
        const meta = parseStatKeyMeta(k);
        if (meta) {
          delSet.add(filterMsgMatchKey(meta.id, meta.isError));
        }
      }
      if (delSet.size > 0) {
        setPinnedStatItems((prev) =>
          prev.filter((x) => !delSet.has(filterMsgMatchKey(x.id, x.isError)))
        );
      }
      return new Set();
    });
  }, []);

  // Close context menu on window click & clamp menu inside viewport bounds
  useEffect(() => {
    const close = () => setRowMenu(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  useLayoutEffect(() => {
    if (!rowMenu) {
      setRowMenuPos(null);
      return;
    }
    const el = rowMenuRef.current;
    const w = el?.offsetWidth || 225;
    const h = el?.offsetHeight || 132;
    const left = Math.max(8, Math.min(rowMenu.x, window.innerWidth - w - 8));
    const top = Math.max(8, Math.min(rowMenu.y, window.innerHeight - h - 8));
    setRowMenuPos({ left, top });
  }, [rowMenu]);

  // Clear seq->TraceEntry cache when connected buses or projectRoot change
  useEffect(() => {
    entryCacheRef.current.clear();
    prevTotalRef.current = 0;
  }, [connectedBusSig, projectRoot]);

  // Clean up any active pointer drag, resize listeners, or scroll rAF on unmount
  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
      resizeCleanupRef.current?.();
      resizeCleanupRef.current = null;
      if (scrollRafRef.current !== null) {
        cancelAnimationFrame(scrollRafRef.current);
        scrollRafRef.current = null;
      }
    };
  }, []);

  // Track visible Trace table viewport height for row virtualization
  useEffect(() => {
    const el = tableWrapRef.current;
    if (!el) return;
    const syncH = () => {
      const h = Math.max(200, el.clientHeight);
      setVirtViewportH((prev) => (prev === h ? prev : h));
    };
    syncH();
    const ro = new ResizeObserver(syncH);
    ro.observe(el);
    return () => ro.disconnect();
  }, [connectedBusIds.length]);

  // Apply initial drag ghost coordinates immediately when dragState mounts
  useEffect(() => {
    if (dragState && dragGhostRef.current) {
      dragGhostRef.current.style.transform = `translate3d(${dragPosRef.current.x + 12}px, ${dragPosRef.current.y + 10}px, 0)`;
    }
  }, [dragState]);

  const clearTraceSelection = useCallback(() => {
    setSelectedRowKeys((prev) => (prev.size === 0 ? prev : new Set()));
    selectionAnchorKeyRef.current = null;
    selectionFocusKeyRef.current = null;
  }, []);

  useEffect(() => {
    clearTraceSelection();
  }, [mode, clearTraceSelection]);

  // Keyboard shortcuts: Delete selected filter/stat items, Ctrl+A select all trace frames, Escape clear selection, Space pause
  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (isEditableElement(ev.target)) return;

      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "a") {
        const metas = visibleFrameMetasRef.current;
        if (metas.length > 0) {
          ev.preventDefault();
          triggerAutoPause();
          setSelectedFilterKeys(new Set());
          setSelectedStatIds(new Set());
          setSelectedRowKeys(new Set(metas.map((m) => m.key)));
          selectionAnchorKeyRef.current = metas[0].key;
          selectionFocusKeyRef.current = metas[metas.length - 1].key;
        }
        return;
      }

      if (ev.key === "Delete" || ev.key === "Backspace") {
        if (selectedFilterKeys.size > 0) {
          ev.preventDefault();
          removeSelectedFilterItems();
        } else if (statsMode === "custom" && selectedStatIds.size > 0) {
          ev.preventDefault();
          removeSelectedStatItems();
        }
      } else if (ev.key === "Escape") {
        if (selectedFilterKeys.size > 0) {
          setSelectedFilterKeys(new Set());
        }
        if (selectedStatIds.size > 0) {
          setSelectedStatIds(new Set());
        }
        clearTraceSelection();
        setRowMenu(null);
      } else if (ev.key === " " && !ev.repeat) {
        ev.preventDefault();
        toggleManualPause();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    selectedFilterKeys,
    selectedStatIds,
    statsMode,
    removeSelectedFilterItems,
    removeSelectedStatItems,
    clearTraceSelection,
    triggerAutoPause,
    toggleManualPause,
  ]);

  // Load DBC message catalog for resolving display names (keyed on stable connectedDbcSig)
  useEffect(() => {
    if (connectedBusIds.length === 0) {
      setDbcOptions([]);
      return;
    }
    api
      .getDbcSummary()
      .then((summary) => {
        const list: DbcMsgOption[] = [];
        const seen = new Set<string>();
        for (const bid of connectedBusIds) {
          const msgs = summary[bid] ?? [];
          for (const m of msgs) {
            const key = `${bid}:${m.id}`;
            if (!seen.has(key)) {
              seen.add(key);
              list.push({ busId: bid, id: m.id, idHex: m.id_hex, name: m.name });
            }
          }
        }
        setDbcOptions(list);
      })
      .catch(() => {});
  }, [connectedBusSig, connectedDbcSig]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!uiLoaded || project === null) return;
    if (activeBusTab && !connectedBusIds.includes(activeBusTab)) {
      setActiveBusTab("");
    }
  }, [uiLoaded, project, connectedBusIds, activeBusTab, setActiveBusTab]);

  useEffect(() => {
    if (connectedLiveBuses.length > 0 && !connectedLiveBuses.some((b) => b.id === txBus)) {
      setTxBus(connectedLiveBuses[0].id);
    } else if (connectedLiveBuses.length === 0) {
      setTxBus("");
    }
  }, [connectedLiveBuses, txBus]);

  const connectedReplayPlaying = useMemo(
    () =>
      replays.some(
        (r) => connectedBusIds.includes(r.bus_id) && r.state === "playing"
      ),
    [replays, connectedBusIds]
  );

  // Refresh immediately on discrete backend trace mutations (error injection, Quick TX, clear) even when idle
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen("trace-updated", () => {
      setManualRefreshTick((n) => n + 1);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const hasActiveSource =
    !isDisabled && (measurementState === "running" || connectedReplayPlaying);

  // Poll Trace backend:
  // - Strict in-flight guard + document.visibilityState gate (instant catch-up on visibilitychange)
  // - 200ms Trace cadence; independent ~500ms Statistics cadence
  // - Signature skip avoids React reconciliation when nothing changed
  // - Zero background polling when measurement is idle AND no connected replay is playing
  //   (still performs an immediate 1-shot refresh on open, stop, replay Seek/Stop, or Quick TX!)
  useEffect(() => {
    if (connectedBusIds.length === 0) {
      setEntries([]);
      setFixedRows([]);
      setStatRows([]);
      setTotal(0);
      lastQueryKeyRef.current = "";
      lastTraceSigRef.current = "";
      lastStatsSigRef.current = "";
      return;
    }

    if (isDisabled) {
      return;
    }

    let active = true;
    const targetBuses = activeBusTab ? [activeBusTab] : connectedBusIds;
    const queryKey = `${mode}|${targetBuses.join(",")}|${searchText}|${showStatsPane ? 1 : 0}`;
    const queryChanged = queryKey !== lastQueryKeyRef.current;
    lastQueryKeyRef.current = queryKey;
    if (queryChanged) {
      lastTraceSigRef.current = "";
      lastStatsSigRef.current = "";
      lastStatsFetchMsRef.current = 0;
    }

    const poll = async (forceStats = false) => {
      if (!active || pollInFlightRef.current || isDraggingTraceRef.current) return;
      if (document.visibilityState !== "visible") return;
      pollInFlightRef.current = true;
      try {
        const nowMs = performance.now();
        const shouldFetchStats =
          showStatsPane && (forceStats || nowMs - lastStatsFetchMsRef.current >= 480);
        if (shouldFetchStats) {
          lastStatsFetchMsRef.current = nowMs;
        }
        const statsPromise = shouldFetchStats
          ? api.queryTraceStatistics(targetBuses)
          : Promise.resolve<TraceStatRow[] | null>(null);

        if (mode === "chronological") {
          const [page, stats] = await Promise.all([
            api.queryTrace({
              bus_ids: targetBuses,
              text: searchText || undefined,
              limit: 300,
            }),
            statsPromise,
          ]);
          if (active) {
            const firstSeq = page.entries[0]?.seq ?? 0;
            const lastSeq = page.entries[page.entries.length - 1]?.seq ?? 0;
            const sig = `${queryKey}|${page.total}|${page.entries.length}|${firstSeq}|${lastSeq}`;
            if (sig !== lastTraceSigRef.current) {
              lastTraceSigRef.current = sig;
              const cache = entryCacheRef.current;
              if (page.total < prevTotalRef.current) {
                cache.clear();
              }
              prevTotalRef.current = page.total;
              const stableEntries = page.entries.map((e) => {
                const cached = cache.get(e.seq);
                if (
                  cached &&
                  cached.frame.id === e.frame.id &&
                  cached.frame.timestamp_us === e.frame.timestamp_us
                ) {
                  return cached;
                }
                cache.set(e.seq, e);
                return e;
              });
              if (cache.size > 1500) {
                const excess = cache.size - 1000;
                let removed = 0;
                for (const k of cache.keys()) {
                  cache.delete(k);
                  removed++;
                  if (removed >= excess) break;
                }
              }
              setEntries(stableEntries);
              setTotal(page.total);
            }
            if (stats !== null) {
              const sSig = computeStatsSig(stats);
              if (sSig !== lastStatsSigRef.current) {
                lastStatsSigRef.current = sSig;
                setStatRows(stats);
              }
            }
          }
        } else {
          const [rows, stats] = await Promise.all([
            api.queryTraceFixed(targetBuses),
            statsPromise,
          ]);
          if (active) {
            const sig = computeFixedSig(queryKey, rows);
            if (sig !== lastTraceSigRef.current) {
              lastTraceSigRef.current = sig;
              setFixedRows(rows);
              setTotal(rows.length);
            }
            if (stats !== null) {
              const sSig = computeStatsSig(stats);
              if (sSig !== lastStatsSigRef.current) {
                lastStatsSigRef.current = sSig;
                setStatRows(stats);
              }
            }
          }
        }
      } catch {
        // ignore transient poll errors
      } finally {
        pollInFlightRef.current = false;
      }
    };

    if (paused) {
      if (queryChanged) {
        void poll(true);
      }
      return () => {
        active = false;
      };
    }

    // Always pull 1 fresh snapshot immediately (covers open, stop, replay seek, Quick TX, filter/tab changes)
    void poll(true);

    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        void poll(true);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    // Only keep an interval alive while a live measurement or connected replay is actively streaming
    const timer = hasActiveSource ? window.setInterval(() => void poll(false), 200) : null;

    return () => {
      active = false;
      document.removeEventListener("visibilitychange", onVisibility);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [
    mode,
    activeBusTab,
    searchText,
    connectedBusIds,
    paused,
    isDisabled,
    showStatsPane,
    hasActiveSource,
    replayRevision,
    manualRefreshTick,
  ]);

  // Apply CANoe-style Analysis Filters (Stop Filter, Pass Filter, Changed Events Only)
  const filteredChrono = useMemo(() => {
    let list = entries;
    if (filterActive) {
      if (stopFilterEnabled && stopItems.length > 0) {
        const stopSet = new Set(stopItems.map((x) => filterMsgMatchKey(x.id, x.isError)));
        list = list.filter((e) => !stopSet.has(filterMsgMatchKey(e.frame.id, e.frame.is_error)));
      }
      if (passFilterEnabled && passItems.length > 0) {
        const passSet = new Set(passItems.map((x) => filterMsgMatchKey(x.id, x.isError)));
        list = list.filter((e) => passSet.has(filterMsgMatchKey(e.frame.id, e.frame.is_error)));
      }
      if (changedOnly) {
        const lastPayload = new Map<string, string>();
        const out: TraceEntry[] = [];
        for (const e of list) {
          const k = `${e.frame.bus_id}:${e.frame.id}:${e.frame.is_error ? "err" : "ok"}`;
          const sig = e.frame.data.join(",");
          if (lastPayload.get(k) !== sig) {
            lastPayload.set(k, sig);
            out.push(e);
          }
        }
        list = out;
      }
    }
    return [...list].reverse();
  }, [entries, filterActive, stopFilterEnabled, passFilterEnabled, stopItems, passItems, changedOnly]);

  const filteredFixed = useMemo(() => {
    let list = fixedRows;
    const q = searchText.trim();
    if (q) {
      list = list.filter((r) =>
        matchesWildcardTargets(
          [
            r.entry.message_name ?? "",
            r.entry.frame.id.toString(16),
            formatCanIdHex(r.entry.frame.id, r.entry.frame.is_extended),
            r.entry.frame.is_error ? "Error Frame ERR" : "",
            ...r.entry.signals.map((s) => s.name),
          ],
          q
        )
      );
    }
    if (filterActive) {
      if (stopFilterEnabled && stopItems.length > 0) {
        const stopSet = new Set(stopItems.map((x) => filterMsgMatchKey(x.id, x.isError)));
        list = list.filter((r) => !stopSet.has(filterMsgMatchKey(r.entry.frame.id, r.entry.frame.is_error)));
      }
      if (passFilterEnabled && passItems.length > 0) {
        const passSet = new Set(passItems.map((x) => filterMsgMatchKey(x.id, x.isError)));
        list = list.filter((r) => passSet.has(filterMsgMatchKey(r.entry.frame.id, r.entry.frame.is_error)));
      }
    }
    return list;
  }, [fixedRows, searchText, filterActive, stopFilterEnabled, passFilterEnabled, stopItems, passItems]);

  const displayedStatRows = useMemo<TraceStatRow[]>(() => {
    if (statsMode === "custom") {
      const rows: TraceStatRow[] = [];
      for (const pinned of pinnedStatItems) {
        const isErr = Boolean(pinned.isError);
        const matches = statRows.filter(
          (r) => r.id === pinned.id && Boolean(r.is_error) === isErr
        );
        if (matches.length > 0) {
          rows.push(...matches);
        } else {
          rows.push({
            bus_id: activeBusTab || connectedBusIds[0] || "",
            channel: 1,
            id: pinned.id,
            is_extended: !!pinned.isExtended,
            is_fd: false,
            is_error: isErr,
            message_name: isErr
              ? pinned.name ?? "Error Frame"
              : pinned.name ?? dbcNameById.get(pinned.id) ?? null,
            count: 0,
            delta_count: 0,
            min_delta_us: null,
            max_delta_us: null,
            avg_delta_us: null,
            last_delta_us: null,
            first_timestamp_us: 0,
            last_timestamp_us: 0,
            signals: [],
          });
        }
      }
      return rows;
    }

    let list = statRows;
    const q = searchText.trim();
    if (q) {
      list = list.filter((r) =>
        matchesWildcardTargets(
          [
            r.message_name ?? "",
            r.id.toString(16),
            formatCanIdHex(r.id, r.is_extended),
            r.is_error ? "Error Frame ERR" : "",
            ...r.signals.map((s) => s.name),
          ],
          q
        )
      );
    }
    if (filterActive) {
      if (stopFilterEnabled && stopItems.length > 0) {
        const stopSet = new Set(stopItems.map((x) => filterMsgMatchKey(x.id, x.isError)));
        list = list.filter((r) => !stopSet.has(filterMsgMatchKey(r.id, r.is_error)));
      }
      if (passFilterEnabled && passItems.length > 0) {
        const passSet = new Set(passItems.map((x) => filterMsgMatchKey(x.id, x.isError)));
        list = list.filter((r) => passSet.has(filterMsgMatchKey(r.id, r.is_error)));
      }
    }
    return [...list].sort(
      (a, b) =>
        a.id - b.id ||
        Number(Boolean(a.is_error)) - Number(Boolean(b.is_error)) ||
        a.bus_id.localeCompare(b.bus_id)
    );
  }, [
    statsMode,
    pinnedStatItems,
    statRows,
    activeBusTab,
    connectedBusIds,
    dbcNameById,
    searchText,
    filterActive,
    stopFilterEnabled,
    passFilterEnabled,
    stopItems,
    passItems,
  ]);

  const latestTimeSec = useMemo(() => {
    if (mode === "chronological" && entries.length > 0) {
      return entries[entries.length - 1].frame.timestamp_us / 1_000_000;
    }
    if (mode === "fixed" && fixedRows.length > 0) {
      return Math.max(...fixedRows.map((r) => r.entry.frame.timestamp_us)) / 1_000_000;
    }
    return 0;
  }, [mode, entries, fixedRows]);

  // Pointer-based drag starter for Trace rows and Filter list items
  const hitTestDropZone = useCallback((x: number, y: number): DropZoneKind | null => {
    const inRect = (el: HTMLDivElement | null) => {
      if (!el) return false;
      const r = el.getBoundingClientRect();
      return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
    };
    if (inRect(passSectionRef.current)) return "pass";
    if (inRect(stopSectionRef.current)) return "stop";
    if (inRect(statsPaneRef.current)) return "stats";
    return null;
  }, []);

  const beginMessageDrag = useCallback(
    (ev: React.MouseEvent, item: FilterMsgItem, origin: DragOrigin) => {
      if (ev.button !== 0) return;
      if (ev.ctrlKey || ev.metaKey || ev.shiftKey) {
        if (origin === "trace" && ev.shiftKey) ev.preventDefault();
        return;
      }
      if ((ev.target as HTMLElement | null)?.closest("[data-no-drag='true']")) return;
      if (origin === "trace" && !showFilterPaneRef.current && !showStatsPaneRef.current) return;

      const startX = ev.clientX;
      const startY = ev.clientY;
      let dragging = false;
      let lastZone: DropZoneKind | null = null;
      const prevCursor = document.body.style.cursor;
      const prevUserSelect = document.body.style.userSelect;

      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        window.removeEventListener("keydown", onEsc);
        document.body.style.cursor = prevCursor;
        document.body.style.userSelect = prevUserSelect;
        isDraggingTraceRef.current = false;
        dragCleanupRef.current = null;
      };

      const onMove = (moveEv: MouseEvent) => {
        const dist = Math.hypot(moveEv.clientX - startX, moveEv.clientY - startY);
        if (!dragging && dist < 5) return;
        dragPosRef.current = { x: moveEv.clientX, y: moveEv.clientY };
        const overZone = hitTestDropZone(moveEv.clientX, moveEv.clientY);

        if (!dragging) {
          dragging = true;
          lastZone = overZone;
          isDraggingTraceRef.current = origin === "trace";
          document.body.style.cursor = "grabbing";
          document.body.style.userSelect = "none";
          setDragState({ item, origin, overZone });
        } else {
          // Move floating ghost directly via transform -> ZERO React re-renders of Trace rows!
          if (dragGhostRef.current) {
            dragGhostRef.current.style.transform = `translate3d(${moveEv.clientX + 12}px, ${moveEv.clientY + 10}px, 0)`;
          }
          if (overZone !== lastZone) {
            lastZone = overZone;
            setDragState({ item, origin, overZone });
          }
        }
      };

      const onEsc = (keyEv: KeyboardEvent) => {
        if (keyEv.key === "Escape") {
          cleanup();
          setDragState(null);
        }
      };

      const onUp = (upEv: MouseEvent) => {
        cleanup();
        if (!dragging) return;
        const targetZone = hitTestDropZone(upEv.clientX, upEv.clientY);
        setDragState(null);

        if (targetZone === "pass") {
          upsertFilterItem("pass", item);
          if (origin === "stop") {
            removeFilterItem("stop", item.id, item.isError);
          }
        } else if (targetZone === "stop") {
          upsertFilterItem("stop", item);
          if (origin === "pass") {
            removeFilterItem("pass", item.id, item.isError);
          }
        } else if (targetZone === "stats") {
          addPinnedStatItem(item);
        }
      };

      dragCleanupRef.current?.();
      dragCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
      window.addEventListener("keydown", onEsc);
    },
    [hitTestDropZone, upsertFilterItem, removeFilterItem, addPinnedStatItem]
  );

  const startPaneResize = useCallback(
    (ev: React.MouseEvent, which: "filter" | "stats") => {
      ev.preventDefault();
      const startX = ev.clientX;
      const startW = which === "filter" ? filterWidth : statsWidth;
      const prevCursor = document.body.style.cursor;
      const prevUserSelect = document.body.style.userSelect;
      let pendingWidth: number | null = null;
      let rafId: number | null = null;
      document.body.style.cursor = "ew-resize";
      document.body.style.userSelect = "none";

      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        if (rafId !== null) {
          cancelAnimationFrame(rafId);
          rafId = null;
        }
        document.body.style.cursor = prevCursor;
        document.body.style.userSelect = prevUserSelect;
        resizeCleanupRef.current = null;
      };

      const onMove = (moveEv: MouseEvent) => {
        const delta = moveEv.clientX - startX;
        pendingWidth =
          which === "filter"
            ? Math.max(170, Math.min(360, startW + delta))
            : Math.max(240, Math.min(660, startW + delta));
        if (rafId === null) {
          rafId = requestAnimationFrame(() => {
            rafId = null;
            if (pendingWidth === null) return;
            if (which === "filter") setFilterWidth(pendingWidth);
            else setStatsWidth(pendingWidth);
          });
        }
      };

      const onUp = () => cleanup();

      resizeCleanupRef.current?.();
      resizeCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [filterWidth, statsWidth]
  );

  const handleSelectFilterItem = (
    ev: React.MouseEvent,
    list: FilterListKind,
    id: number,
    isError?: boolean
  ) => {
    ev.stopPropagation();
    const key = filterItemKey(list, id, isError);
    clearTraceSelection();
    setSelectedStatIds(new Set());
    setSelectedFilterKeys((prev) => {
      if (ev.ctrlKey || ev.metaKey) {
        const next = new Set(prev);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        return next;
      }
      return new Set([key]);
    });
  };

  const handleSelectStatRow = (ev: React.MouseEvent, statKey: string) => {
    ev.stopPropagation();
    clearTraceSelection();
    setSelectedFilterKeys(new Set());
    setSelectedStatIds((prev) => {
      if (ev.ctrlKey || ev.metaKey) {
        const next = new Set(prev);
        if (next.has(statKey)) next.delete(statKey);
        else next.add(statKey);
        return next;
      }
      return new Set([statKey]);
    });
  };

  const handleResetStats = async () => {
    if (connectedBusIds.length === 0) return;
    try {
      if (activeBusTab) {
        await api.resetTraceStatistics(activeBusTab);
      } else {
        await Promise.all(connectedBusIds.map((b) => api.resetTraceStatistics(b)));
      }
      setStatRows([]);
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleClearTrace = () => {
    if (activeBusTab) api.clearTrace(activeBusTab);
    else connectedBusIds.forEach((b) => api.clearTrace(b));
    entryCacheRef.current.clear();
    prevTotalRef.current = 0;
    lastTraceSigRef.current = "";
    setEntries([]);
    setFixedRows([]);
    setStatRows([]);
    setTotal(0);
    setExpanded({});
    clearTraceSelection();
    if (autoPaused) {
      resumeTrace();
    }
  };

  const handleManualSend = async () => {
    if (!txBus) return;
    const id = parseInt(txIdHex.replace(/^0x/i, ""), 16);
    if (Number.isNaN(id)) {
      pushToast("error", "无效的十六进制 CAN ID");
      return;
    }
    const bytes = txDataHex
      .trim()
      .split(/\s+/)
      .filter(Boolean)
      .map((b) => parseInt(b, 16))
      .filter((n) => !Number.isNaN(n));
    try {
      await api.sendManualFrame(txBus, id, bytes, id > 0x7ff, bytes.length > 8);
      setManualRefreshTick((n) => n + 1);
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const handleExportAsc = async () => {
    if (connectedBusIds.length === 0) return;
    try {
      const filename = `logs/capture_${Date.now()}.asc`;
      const target = activeBusTab || (connectedBusIds.length === 1 ? connectedBusIds[0] : undefined);
      const count = await api.exportTraceAsc(filename, target);
      pushToast("success", `已导出 ${count} 帧报文到 ${filename}`);
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const toggleExpand = useCallback(
    (key: string) => setExpanded((prev) => ({ ...prev, [key]: !prev[key] })),
    []
  );

  const handleSelectTraceRow = useCallback(
    (rowKey: string, ev: React.MouseEvent) => {
      setSelectedFilterKeys(new Set());
      setSelectedStatIds(new Set());
      tableWrapRef.current?.focus({ preventScroll: true });

      if (ev.shiftKey) {
        triggerAutoPause();
        const metas = visibleFrameMetasRef.current;
        const anchorKey = selectionAnchorKeyRef.current;
        const anchorIdx = anchorKey ? metas.findIndex((m) => m.key === anchorKey) : -1;
        const targetIdx = metas.findIndex((m) => m.key === rowKey);

        if (anchorIdx >= 0 && targetIdx >= 0) {
          const lo = Math.min(anchorIdx, targetIdx);
          const hi = Math.max(anchorIdx, targetIdx);
          const rangeKeys = metas.slice(lo, hi + 1).map((m) => m.key);
          setSelectedRowKeys((prev) => {
            if (ev.ctrlKey || ev.metaKey) {
              const next = new Set(prev);
              for (const k of rangeKeys) next.add(k);
              return next;
            }
            return new Set(rangeKeys);
          });
          selectionFocusKeyRef.current = rowKey;
          return;
        }
      }

      if (ev.ctrlKey || ev.metaKey) {
        triggerAutoPause();
        setSelectedRowKeys((prev) => {
          const next = new Set(prev);
          if (next.has(rowKey)) next.delete(rowKey);
          else next.add(rowKey);
          return next;
        });
        selectionAnchorKeyRef.current = rowKey;
        selectionFocusKeyRef.current = rowKey;
        return;
      }

      setSelectedRowKeys(new Set([rowKey]));
      selectionAnchorKeyRef.current = rowKey;
      selectionFocusKeyRef.current = rowKey;
    },
    [triggerAutoPause]
  );

  const handleRowContext = useCallback((rowKey: string, payload: RowContextPayload) => {
    setSelectedFilterKeys(new Set());
    setSelectedStatIds(new Set());
    setSelectedRowKeys((prev) => {
      if (prev.has(rowKey)) return prev;
      selectionAnchorKeyRef.current = rowKey;
      selectionFocusKeyRef.current = rowKey;
      return new Set([rowKey]);
    });
    setRowMenu(payload);
  }, []);

  // Ordered visible message row metadata for Shift-range selection & Δt / count measurement
  const visibleFrameMetas = useMemo<VisibleFrameMeta[]>(() => {
    if (mode === "chronological") {
      return filteredChrono.map((e) => ({
        key: `c_${e.seq}`,
        timestamp_us: e.frame.timestamp_us,
      }));
    }
    return filteredFixed.map((r) => {
      const e = r.entry;
      return {
        key: `f_${e.frame.bus_id}_${e.frame.id}_${e.frame.is_error ? "err" : "ok"}`,
        timestamp_us: e.frame.timestamp_us,
      };
    });
  }, [mode, filteredChrono, filteredFixed]);
  visibleFrameMetasRef.current = visibleFrameMetas;

  const traceSelectionSummary = useMemo(() => {
    if (selectedRowKeys.size === 0) {
      return {
        count: 0,
        diffUs: null as number | null,
        minTsUs: null as number | null,
        maxTsUs: null as number | null,
      };
    }
    let count = 0;
    let minTs = Number.POSITIVE_INFINITY;
    let maxTs = Number.NEGATIVE_INFINITY;
    for (const item of visibleFrameMetas) {
      if (selectedRowKeys.has(item.key)) {
        count++;
        if (item.timestamp_us < minTs) minTs = item.timestamp_us;
        if (item.timestamp_us > maxTs) maxTs = item.timestamp_us;
      }
    }
    if (count === 0) {
      return { count: 0, diffUs: null, minTsUs: null, maxTsUs: null };
    }
    return {
      count,
      diffUs: count >= 2 ? maxTs - minTs : null,
      minTsUs: minTs,
      maxTsUs: maxTs,
    };
  }, [selectedRowKeys, visibleFrameMetas]);

  // Flatten visible rows (including expanded signal sub-rows) for lightweight DOM virtualization
  const virtualRows = useMemo<VirtualTraceRowItem[]>(() => {
    const out: VirtualTraceRowItem[] = [];
    if (mode === "chronological") {
      for (let idx = 0; idx < filteredChrono.length; idx++) {
        const e = filteredChrono[idx];
        const rowKey = `c_${e.seq}`;
        const prevTs = filteredChrono[idx + 1]?.frame.timestamp_us ?? e.frame.timestamp_us;
        const displayTime = relativeTime
          ? ((e.frame.timestamp_us - prevTs) / 1_000_000).toFixed(6)
          : (e.frame.timestamp_us / 1_000_000).toFixed(6);
        out.push({ kind: "chrono", key: rowKey, entry: e, displayTime });
        if (expanded[rowKey]) {
          for (const s of e.signals) {
            out.push({ kind: "chrono_sig", key: `${rowKey}_${s.name}`, signal: s });
          }
        }
      }
    } else {
      for (let idx = 0; idx < filteredFixed.length; idx++) {
        const r = filteredFixed[idx];
        const e = r.entry;
        const rowKey = `f_${e.frame.bus_id}_${e.frame.id}_${e.frame.is_error ? "err" : "ok"}`;
        const displayTime = relativeTime
          ? (r.delta_us / 1_000_000).toFixed(6)
          : (e.frame.timestamp_us / 1_000_000).toFixed(6);
        out.push({ kind: "fixed", key: rowKey, row: r, displayTime });
        if (expanded[rowKey]) {
          for (const s of e.signals) {
            out.push({ kind: "fixed_sig", key: `${rowKey}_${s.name}`, signal: s });
          }
        }
      }
    }
    return out;
  }, [mode, filteredChrono, filteredFixed, relativeTime, expanded]);

  const maxVirtIdx = Math.max(0, virtualRows.length - 1);
  const virtStart = Math.max(
    0,
    Math.min(maxVirtIdx, Math.floor(virtScrollTop / TRACE_ROW_H) - TRACE_OVERSCAN)
  );
  const virtEnd = Math.min(
    virtualRows.length,
    Math.ceil((virtScrollTop + virtViewportH) / TRACE_ROW_H) + TRACE_OVERSCAN
  );
  const visibleVirtualRows = virtualRows.slice(virtStart, virtEnd);
  const virtTopPad = virtStart * TRACE_ROW_H;
  const virtBottomPad = Math.max(0, (virtualRows.length - virtEnd) * TRACE_ROW_H);
  const traceColCount = mode === "fixed" ? 14 : 12;

  // Reset scrollTop if filtering/mode change shrinks virtualRows past current scroll offset
  useEffect(() => {
    const el = tableWrapRef.current;
    if (!el) return;
    const totalH = virtualRows.length * TRACE_ROW_H;
    if (virtualRows.length === 0 || el.scrollTop >= totalH) {
      el.scrollTop = 0;
      setVirtScrollTop(0);
    }
  }, [virtualRows.length, mode, searchText, activeBusTab]);

  const renderFilterDropZone = (
    list: FilterListKind,
    title: string,
    enabled: boolean,
    setEnabled: (v: boolean) => void,
    items: FilterMsgItem[],
    clearAll: () => void,
    sectionRef: React.RefObject<HTMLDivElement | null>
  ) => {
    const isPass = list === "pass";
    const isDragActive = dragState !== null;
    const isDragOver = dragState?.overZone === list;
    const zoneClass = [
      "filter-drop-zone",
      isDragOver
        ? isPass
          ? "drag-over-pass"
          : "drag-over-stop"
        : isDragActive
        ? isPass
          ? "drag-ready-pass"
          : "drag-ready-stop"
        : "",
    ]
      .filter(Boolean)
      .join(" ");

    return (
      <div ref={sectionRef} className="filter-section">
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 4 }}>
          <label style={{ display: "flex", alignItems: "center", gap: 5, fontWeight: 600, cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={enabled}
              onChange={(e) => setEnabled(e.target.checked)}
            />
            {isPass ? (
              <CheckCircle2 size={13} color="#167936" />
            ) : (
              <MinusCircle size={13} color="#c62828" />
            )}
            <span>
              {title} ({items.length})
            </span>
          </label>
          {items.length > 0 && (
            <button
              type="button"
              className="btn btn-ghost"
              style={{ height: 18, padding: "0 4px", fontSize: 10.5, color: "var(--text-muted)" }}
              title={`清空 ${title}`}
              onClick={clearAll}
            >
              清空
            </button>
          )}
        </div>

        <div
          className={zoneClass}
          onClick={() => setSelectedFilterKeys(new Set())}
        >
          {items.length === 0 ? (
            <div className="filter-drop-empty">
              <span>
                {isDragOver
                  ? `松开添加到 ${title}`
                  : isDragActive
                  ? `拖放到此处加入 ${title}`
                  : "从右侧报文窗口拖入报文"}
              </span>
              {!isDragActive && (
                <span style={{ fontSize: 10, opacity: 0.85 }}>
                  {isPass ? "仅显示拖入的报文" : "隐藏拖入的报文"}
                </span>
              )}
            </div>
          ) : (
            items.map((item) => {
              const isErr = Boolean(item.isError);
              const key = filterItemKey(list, item.id, isErr);
              const isSelected = selectedFilterKeys.has(key);
              const displayName = isErr
                ? item.name || "Error Frame"
                : item.name || dbcNameById.get(item.id) || "";
              const idLabel = formatTraceIdDisplay(item.id, item.isExtended, isErr);

              return (
                <div
                  key={key}
                  className={`filter-item ${isSelected ? "selected" : ""}`}
                  title={`${idLabel}${displayName ? ` ${displayName}` : ""} — 选中后按 Del 删除，或拖拽到另一过滤区`}
                  onMouseDown={(ev) => beginMessageDrag(ev, item, list)}
                  onClick={(ev) => handleSelectFilterItem(ev, list, item.id, isErr)}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0, overflow: "hidden" }}>
                    {isErr ? (
                      <AlertTriangle
                        size={11}
                        color={isSelected ? "#ffffff" : "#c62828"}
                        style={{ flexShrink: 0 }}
                      />
                    ) : (
                      <Mail
                        size={11}
                        color={isSelected ? "#ffffff" : isPass ? "#167936" : "#c62828"}
                        style={{ flexShrink: 0 }}
                      />
                    )}
                    <span style={{ fontWeight: 600, flexShrink: 0 }}>{idLabel}</span>
                    {displayName && (
                      <span
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                          opacity: isSelected ? 0.95 : 0.8,
                        }}
                      >
                        {displayName}
                      </span>
                    )}
                  </div>
                  <span
                    className="filter-item-remove"
                    data-no-drag="true"
                    title="移除该过滤项 (Del)"
                    onClick={(ev) => {
                      ev.stopPropagation();
                      removeFilterItem(list, item.id, isErr);
                    }}
                  >
                    <X size={11} />
                  </span>
                </div>
              );
            })
          )}
        </div>
      </div>
    );
  };

  if (project !== null && nodeId && !traceNode) {
    return (
      <div className="empty-state">
        未找到对应的 Trace 模块（可能已被删除）。
      </div>
    );
  }

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        height: "100%",
        background: "var(--bg-chrome)",
        border: "1px solid var(--border-strong)",
      }}
    >
      {/* CANoe-style Dense Top Icon Toolbar */}
      <div className="ind-toolbar" style={{ border: "none", borderBottom: "1px solid var(--border-strong)", borderRadius: 0 }}>
        <button
          className={`btn btn-icon ${paused ? "btn-active" : "btn-ghost"}`}
          title={paused ? "恢复 Trace 实时刷新 (Space)" : "暂停 Trace 刷新 (Space)"}
          onClick={toggleManualPause}
        >
          {paused ? <Play size={13} color="#167936" /> : <Pause size={13} color="#b86200" />}
        </button>

        {paused && (
          <button
            type="button"
            className="pill pill-amber"
            style={{ cursor: "pointer", padding: "2px 6px", fontSize: 10.5 }}
            title="点击恢复实时刷新 (或按 Space)"
            onClick={resumeTrace}
          >
            {autoPaused ? "已自动暂停 · 点击继续" : "已暂停 · 点击继续"}
          </button>
        )}

        <button
          className="btn btn-icon btn-ghost"
          title="清空 Trace 缓冲"
          disabled={connectedBusIds.length === 0}
          onClick={handleClearTrace}
        >
          <Trash2 size={13} color="#c62828" />
        </button>

        <div className="divider-v" />

        <button
          className={`btn btn-sm ${mode === "chronological" ? "btn-active" : "btn-ghost"}`}
          title="时间流瀑布模式 (Chronological)"
          onClick={() => setMode("chronological")}
        >
          Chrono
        </button>
        <button
          className={`btn btn-sm ${mode === "fixed" ? "btn-active" : "btn-ghost"}`}
          title="固定位 Diff 高亮模式 (Fixed Position)"
          onClick={() => setMode("fixed")}
        >
          Fixed Diff
        </button>

        <button
          className={`btn btn-sm ${relativeTime ? "btn-active" : "btn-ghost"}`}
          title={
            relativeTime
              ? "当前: Δt 相对时间 (点击切换为绝对时间)"
              : "当前: 绝对时间 (点击切换为 Δt 相对时间)"
          }
          onClick={() => setRelativeTime((v) => !v)}
        >
          <Clock size={12} /> {relativeTime ? "Δt 相对" : "Abs 绝对"}
        </button>

        <div className="divider-v" />

        <button
          className={`btn btn-sm ${showFilterPane ? "btn-active" : "btn-ghost"}`}
          title="显示 / 隐藏左侧 Analysis Filter 面板"
          onClick={() => setShowFilterPane((v) => !v)}
        >
          <SlidersHorizontal size={12} /> Filter Pane
        </button>

        <button
          className={`btn btn-sm ${showStatsPane ? "btn-active" : "btn-ghost"}`}
          title="显示 / 隐藏左侧 Statistics 统计窗口 (Minimum / Maximum / Average / Count)"
          onClick={() => setShowStatsPane((v) => !v)}
        >
          <BarChart3 size={12} /> Statistics
        </button>

        <button
          className={`btn btn-sm ${filterActive ? "btn-primary" : "btn-ghost"}`}
          title="启用 / 停用左侧过滤规则"
          onClick={() => setFilterActive((v) => !v)}
        >
          <Filter size={12} /> {filterActive ? "Filter ON" : "Filter OFF"}
        </button>

        <div className="divider-v" />

        <input
          className="input"
          style={{ width: 170 }}
          placeholder="<Search ID / Name / Signal>"
          value={searchText}
          onChange={(e) => setSearchText(e.target.value)}
        />

        <div style={{ marginLeft: "auto", display: "flex", alignItems: "center", gap: 4 }}>
          {connectedLiveBuses.length > 0 && (
            <button
              className={`btn btn-sm ${showTxBar ? "btn-active" : "btn-ghost"}`}
              onClick={() => setShowTxBar((v) => !v)}
            >
              <Send size={11} /> Quick TX
            </button>
          )}
          <button
            className="btn btn-sm btn-ghost"
            disabled={connectedBusIds.length === 0}
            onClick={handleExportAsc}
            title="导出为 Vector CANoe .asc 日志"
          >
            <Download size={12} /> .asc
          </button>
          <span className="pill pill-blue" style={{ marginLeft: 4 }}>
            CAN FD
          </span>
        </div>
      </div>

      {isDisabled && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "5px 10px",
            background: "#fef3c7",
            borderBottom: "1px solid #f59e0b",
            color: "#92400e",
            fontSize: 11.5,
            fontWeight: 600,
            flexShrink: 0,
          }}
        >
          <AlertTriangle size={14} color="#d97706" style={{ flexShrink: 0 }} />
          <span>模组已停用 — 实时报文采集已暂停，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}

      {/* Main Split: Left Analysis Filter Pane | Statistics Pane | Right Trace Tree Grid */}
      <div style={{ flex: 1, display: "flex", minHeight: 0, overflow: "hidden" }}>
        {showFilterPane && (
          <>
            <aside
              style={{
                width: filterWidth,
                background: "#f4f6f9",
                display: "flex",
                flexDirection: "column",
                fontSize: 11.5,
                flexShrink: 0,
              }}
              onClick={() => {
                setSelectedFilterKeys(new Set());
                setSelectedStatIds(new Set());
              }}
            >
            {/* CANoe Filter Active/Deactivated Banner */}
            <div
              style={{
                padding: "5px 8px",
                background: filterActive ? "#e3f4e8" : "#fef7dc",
                borderBottom: "1px solid var(--border)",
                display: "flex",
                alignItems: "center",
                gap: 6,
                color: filterActive ? "#13612b" : "#8a5a00",
                fontWeight: 600,
                cursor: "pointer",
              }}
              onClick={(ev) => {
                ev.stopPropagation();
                setFilterActive((v) => !v);
              }}
              title="点击切换过滤总开关"
            >
              {filterActive ? <CheckCircle2 size={13} /> : <AlertTriangle size={13} />}
              <span>{filterActive ? "Filter is active" : "Filter is deactivated"}</span>
            </div>

            <div style={{ flex: 1, overflow: "auto", padding: "7px 8px", display: "flex", flexDirection: "column", gap: 10 }}>
              {/* Pass Filter Drop Zone */}
              {renderFilterDropZone(
                "pass",
                "Pass Filter",
                passFilterEnabled,
                setPassFilterEnabled,
                passItems,
                () => {
                  setPassItems([]);
                  setSelectedFilterKeys((prev) => new Set([...prev].filter((k) => !k.startsWith("pass:"))));
                },
                passSectionRef
              )}

              {/* Stop Filter Drop Zone */}
              {renderFilterDropZone(
                "stop",
                "Stop Filter",
                stopFilterEnabled,
                setStopFilterEnabled,
                stopItems,
                () => {
                  setStopItems([]);
                  setSelectedFilterKeys((prev) => new Set([...prev].filter((k) => !k.startsWith("stop:"))));
                },
                stopSectionRef
              )}

              <div
                style={{
                  fontSize: 10.5,
                  color: "var(--text-muted)",
                  lineHeight: 1.4,
                  padding: "2px 2px 0",
                }}
              >
                拖入报文添加到筛选框，点击选中后按 <b>Del</b> 删除（支持 Ctrl 多选）。
              </div>

              {/* Other Section */}
              <div style={{ borderTop: "1px solid var(--border)", paddingTop: 8 }}>
                <div style={{ fontWeight: 600, marginBottom: 4, color: "var(--text-secondary)" }}>Other</div>
                <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                  <input
                    type="checkbox"
                    checked={changedOnly}
                    onChange={(e) => {
                      setChangedOnly(e.target.checked);
                      if (e.target.checked) setFilterActive(true);
                    }}
                  />
                  <span>Show changed events only</span>
                </label>
              </div>
            </div>
            </aside>
            <div
              className="trace-splitter"
              title="拖动调整 Filter 面板宽度"
              onMouseDown={(ev) => startPaneResize(ev, "filter")}
            />
          </>
        )}

        {/* CANoe-style Trace Statistics Pane (Statistics... | Minimum | Maximum | Average | Count) */}
        {showStatsPane && (
          <>
            <aside
              ref={statsPaneRef}
              className={`stats-pane ${
                dragState?.overZone === "stats"
                  ? "drag-over-stats"
                  : dragState
                  ? "drag-ready-stats"
                  : ""
              }`}
              style={{ width: statsWidth }}
              onClick={() => {
                setSelectedStatIds(new Set());
                setSelectedFilterKeys(new Set());
              }}
            >
              <div className="stats-pane-hdr" onClick={(ev) => ev.stopPropagation()}>
                <div style={{ display: "flex", alignItems: "center", gap: 5, fontWeight: 600, minWidth: 0 }}>
                  <BarChart3 size={12} color="#005fb8" style={{ flexShrink: 0 }} />
                  <span style={{ whiteSpace: "nowrap" }}>Statistics</span>
                </div>

                <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                  <div className="stats-seg" title="切换统计范围：全部报文 / 自选拖入报文">
                    <button
                      type="button"
                      className={statsMode === "all" ? "active" : ""}
                      onClick={() => setStatsMode("all")}
                    >
                      全部
                    </button>
                    <button
                      type="button"
                      className={statsMode === "custom" ? "active" : ""}
                      onClick={() => setStatsMode("custom")}
                    >
                      自选{pinnedStatItems.length > 0 ? `(${pinnedStatItems.length})` : ""}
                    </button>
                  </div>

                  <button
                    type="button"
                    className="btn btn-ghost"
                    style={{ height: 19, padding: "0 5px", fontSize: 10.5, fontFamily: "var(--font-mono)" }}
                    title={`周期时间单位: ${statsUnit}（点击切换 ms / s）`}
                    onClick={() => setStatsUnit((u) => (u === "ms" ? "s" : "ms"))}
                  >
                    {statsUnit}
                  </button>

                  <button
                    type="button"
                    className="btn btn-ghost"
                    style={{ height: 19, width: 20, padding: 0, justifyContent: "center" }}
                    title="重置统计计数 (Minimum / Maximum / Average / Count)"
                    disabled={connectedBusIds.length === 0}
                    onClick={handleResetStats}
                  >
                    <RotateCcw size={11} color="#4a5565" />
                  </button>

                  {statsMode === "custom" && pinnedStatItems.length > 0 && (
                    <button
                      type="button"
                      className="btn btn-ghost"
                      style={{ height: 19, padding: "0 4px", fontSize: 10, color: "var(--text-muted)" }}
                      title="清空自选统计列表"
                      onClick={() => {
                        setPinnedStatItems([]);
                        setSelectedStatIds(new Set());
                      }}
                    >
                      清空
                    </button>
                  )}

                  <button
                    type="button"
                    className="btn btn-ghost"
                    style={{ height: 19, width: 19, padding: 0, justifyContent: "center" }}
                    title="关闭 Statistics 统计窗口"
                    onClick={() => setShowStatsPane(false)}
                  >
                    <X size={11} color="#4a5565" />
                  </button>
                </div>
              </div>

              <div className="stats-table-wrap">
                <table className="stats-table">
                  <colgroup>
                    <col style={{ width: "36%" }} />
                    <col style={{ width: "17%" }} />
                    <col style={{ width: "17%" }} />
                    <col style={{ width: "17%" }} />
                    <col style={{ width: "13%" }} />
                  </colgroup>
                  <thead>
                    <tr>
                      <th title="报文或信号名称（点击 + 展开信号统计）">Statistics...</th>
                      <th className="num" title={`报文最小周期 [${statsUnit}] / 信号最小值`}>
                        Minimum
                      </th>
                      <th className="num" title={`报文最大周期 [${statsUnit}] / 信号最大值`}>
                        Maximum
                      </th>
                      <th className="num" title={`报文平均周期 [${statsUnit}] / 信号平均值`}>
                        Average
                      </th>
                      <th className="num" title="累计帧数 / 采样次数">
                        Count
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {displayedStatRows.map((row) => {
                      const isErr = Boolean(row.is_error);
                      const statKey = traceStatKey(row.bus_id, row.id, isErr);
                      const isOpen = !!expandedStats[statKey];
                      const isSel = selectedStatIds.has(statKey);
                      const idLabel = formatTraceIdDisplay(row.id, row.is_extended, isErr);
                      const msgName = isErr
                        ? row.message_name || "Error Frame"
                        : row.message_name || dbcNameById.get(row.id) || "";
                      const fullLabel = msgName ? `${idLabel} ${msgName}` : idLabel;

                      return (
                        <React.Fragment key={statKey}>
                          <tr
                            className={[isSel ? "row-selected" : "", isErr ? "stats-row-error" : ""]
                              .filter(Boolean)
                              .join(" ")}
                            title={`${fullLabel} — 周期单位: ${statsUnit}${
                              statsMode === "custom" ? "（选中按 Del 删除）" : ""
                            }`}
                            onClick={(ev) => handleSelectStatRow(ev, statKey)}
                            onDoubleClick={() =>
                              row.signals.length > 0 &&
                              setExpandedStats((prev) => ({ ...prev, [statKey]: !prev[statKey] }))
                            }
                          >
                            <td>
                              <div style={{ display: "flex", alignItems: "center", gap: 3, minWidth: 0 }}>
                                {row.signals.length > 0 ? (
                                  <span
                                    onClick={(ev) => {
                                      ev.stopPropagation();
                                      setExpandedStats((prev) => ({ ...prev, [statKey]: !prev[statKey] }));
                                    }}
                                    style={{ cursor: "pointer", display: "inline-flex", flexShrink: 0 }}
                                  >
                                    {isOpen ? <MinusSquare size={11} /> : <PlusSquare size={11} />}
                                  </span>
                                ) : (
                                  <span style={{ width: 11, flexShrink: 0 }} />
                                )}
                                {isErr ? (
                                  <AlertTriangle
                                    size={11}
                                    color={isSel ? "#ffffff" : "#c62828"}
                                    style={{ flexShrink: 0 }}
                                  />
                                ) : (
                                  <Mail
                                    size={11}
                                    color={isSel ? "#ffffff" : "#4a5565"}
                                    style={{ flexShrink: 0 }}
                                  />
                                )}
                                <span
                                  style={{
                                    overflow: "hidden",
                                    textOverflow: "ellipsis",
                                    whiteSpace: "nowrap",
                                    fontWeight: 600,
                                  }}
                                >
                                  {fullLabel}
                                </span>
                                {statsMode === "custom" && (
                                  <span
                                    className="filter-item-remove"
                                    style={{ marginLeft: "auto" }}
                                    title="从统计列表移除 (Del)"
                                    onClick={(ev) => {
                                      ev.stopPropagation();
                                      removePinnedStatItem(row.id, isErr);
                                    }}
                                  >
                                    <X size={10} />
                                  </span>
                                )}
                              </div>
                            </td>
                            <td className="num">{formatStatCycle(row.min_delta_us, statsUnit)}</td>
                            <td className="num">{formatStatCycle(row.max_delta_us, statsUnit)}</td>
                            <td className="num">{formatStatCycle(row.avg_delta_us, statsUnit)}</td>
                            <td className="num">{row.count}</td>
                          </tr>

                          {isOpen &&
                            row.signals.map((sig) => (
                              <tr key={`${statKey}_${sig.name}`} className="stats-sig-row">
                                <td
                                  style={{ paddingLeft: 18 }}
                                  title={`${sig.name}${sig.unit ? ` (${sig.unit})` : ""}`}
                                >
                                  <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                                    <Waves size={10} color="#005fb8" style={{ flexShrink: 0 }} />
                                    <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                                      {sig.name}
                                      {sig.unit ? ` [${sig.unit}]` : ""}
                                    </span>
                                  </span>
                                </td>
                                <td className="num">{formatStatSignalVal(sig.min)}</td>
                                <td className="num">{formatStatSignalVal(sig.max)}</td>
                                <td className="num">{formatStatSignalVal(sig.avg)}</td>
                                <td className="num">{sig.count}</td>
                              </tr>
                            ))}
                        </React.Fragment>
                      );
                    })}
                  </tbody>
                </table>

                {displayedStatRows.length === 0 && (
                  <div className="stats-empty-banner">
                    {dragState?.overZone === "stats"
                      ? "松开添加到 Statistics 统计窗口"
                      : statsMode === "custom"
                      ? "从右侧报文窗口拖入报文，或右键选择“加入 Statistics 统计”（选中按 Del 删除）"
                      : connectedBusIds.length === 0
                      ? "连接 CAN 总线后显示实时报文统计"
                      : "等待报文到达后显示周期 Min / Max / Avg / Count（也可直接拖入指定报文）"}
                  </div>
                )}
              </div>
            </aside>
            <div
              className="trace-splitter"
              title="拖动调整 Statistics 统计窗口宽度"
              onMouseDown={(ev) => startPaneResize(ev, "stats")}
            />
          </>
        )}

        {/* Right Main Trace Data Grid */}
        <div style={{ flex: 1, display: "flex", flexDirection: "column", minWidth: 0, overflow: "hidden" }}>
          {connectedBusIds.length === 0 ? (
            <div className="empty-state" style={{ border: "none" }}>
              <Unlink size={26} color="#788292" />
              <div style={{ fontWeight: 600, fontSize: 13 }}>
                {traceNode?.name ?? "Trace"} 未连接到任何 CAN 总线
              </div>
              <div style={{ fontSize: 12 }}>
                请在主拓扑画布中将该 Trace 模块连接到一条 <b>Live 总线</b> 或 <b>Replay 独立回放总线</b>。
              </div>
            </div>
          ) : (
            <div
              ref={tableWrapRef}
              className="table-wrap"
              tabIndex={-1}
              style={{ border: "none", outline: "none" }}
              onWheel={(ev) => {
                // Only auto-pause when user scrolls away from top; scrolling back to top resumes live view
                if (ev.deltaY > 0) {
                  triggerAutoPause();
                } else if (
                  ev.deltaY < 0 &&
                  autoPausedRef.current &&
                  (tableWrapRef.current?.scrollTop ?? 0) <= 2
                ) {
                  resumeTrace();
                }
              }}
              onScroll={(ev) => {
                const curTop = ev.currentTarget.scrollTop;
                const curLeft = ev.currentTarget.scrollLeft;
                lastScrollPosRef.current = { top: curTop, left: curLeft };

                if (scrollRafRef.current === null) {
                  scrollRafRef.current = requestAnimationFrame(() => {
                    scrollRafRef.current = null;
                    if (tableWrapRef.current) {
                      setVirtScrollTop(tableWrapRef.current.scrollTop);
                    }
                  });
                }

                if (performance.now() > ignoreScrollUntilRef.current) {
                  if (curTop > 2) {
                    triggerAutoPause();
                  } else if (curTop <= 2 && autoPausedRef.current) {
                    resumeTrace();
                  }
                }
              }}
              onKeyDown={(ev) => {
                if (ev.key === "ArrowUp" || ev.key === "ArrowDown") {
                  const metas = visibleFrameMetasRef.current;
                  if (metas.length === 0) return;
                  ev.preventDefault();
                  triggerAutoPause();
                  const curKey = selectionFocusKeyRef.current ?? selectionAnchorKeyRef.current;
                  const curIdx = curKey ? metas.findIndex((m) => m.key === curKey) : -1;
                  const nextIdx =
                    curIdx < 0
                      ? ev.key === "ArrowDown"
                        ? 0
                        : metas.length - 1
                      : Math.max(0, Math.min(metas.length - 1, curIdx + (ev.key === "ArrowDown" ? 1 : -1)));
                  const nextKey = metas[nextIdx].key;

                  if (ev.shiftKey) {
                    const anchorKey = selectionAnchorKeyRef.current ?? metas[Math.max(0, curIdx)].key;
                    selectionAnchorKeyRef.current = anchorKey;
                    const anchorIdx = metas.findIndex((m) => m.key === anchorKey);
                    const lo = Math.min(anchorIdx >= 0 ? anchorIdx : nextIdx, nextIdx);
                    const hi = Math.max(anchorIdx >= 0 ? anchorIdx : nextIdx, nextIdx);
                    setSelectedRowKeys(new Set(metas.slice(lo, hi + 1).map((m) => m.key)));
                    selectionFocusKeyRef.current = nextKey;
                  } else {
                    setSelectedRowKeys(new Set([nextKey]));
                    selectionAnchorKeyRef.current = nextKey;
                    selectionFocusKeyRef.current = nextKey;
                  }
                } else if (["PageUp", "PageDown", "End"].includes(ev.key)) {
                  triggerAutoPause();
                } else if (ev.key === "Home" && autoPausedRef.current) {
                  resumeTrace();
                }
              }}
              onClick={(ev) => {
                setSelectedFilterKeys(new Set());
                setSelectedStatIds(new Set());
                if (ev.target === ev.currentTarget) {
                  clearTraceSelection();
                }
              }}
            >
              <table className="data-table">
                <thead>
                  <tr>
                    <th style={{ width: 46 }}></th>
                    <th style={{ width: 92 }}>{relativeTime ? "Δt [s]" : "Time [s]"}</th>
                    <th style={{ width: 58 }}>Chn</th>
                    <th style={{ width: 64 }}>ID</th>
                    <th style={{ width: 135 }}>Name</th>
                    <th style={{ width: 105 }}>Event Type</th>
                    <th style={{ width: 46 }}>Dir</th>
                    <th style={{ width: 38 }}>DLC</th>
                    <th style={{ width: 38 }}>Len</th>
                    <th>Data (Hex)</th>
                    <th style={{ width: 38 }}>BRS</th>
                    <th style={{ width: 38 }}>ESI</th>
                    {mode === "fixed" && <th style={{ width: 64 }}>Cycle ms</th>}
                    {mode === "fixed" && <th style={{ width: 58 }}>Count</th>}
                  </tr>
                </thead>
                <tbody>
                  {virtTopPad > 0 && (
                    <tr aria-hidden="true" style={{ height: virtTopPad }}>
                      <td colSpan={traceColCount} style={{ padding: 0, border: 0 }} />
                    </tr>
                  )}
                  {visibleVirtualRows.map((item) => {
                    if (item.kind === "chrono") {
                      return (
                        <TraceChronoRow
                          key={item.key}
                          entry={item.entry}
                          rowKey={item.key}
                          displayTime={item.displayTime}
                          isOpen={!!expanded[item.key]}
                          isSel={selectedRowKeys.has(item.key)}
                          onBeginDrag={beginMessageDrag}
                          onSelect={handleSelectTraceRow}
                          onToggleExpand={toggleExpand}
                          onContext={handleRowContext}
                        />
                      );
                    }
                    if (item.kind === "chrono_sig") {
                      const s = item.signal;
                      return (
                        <tr key={item.key} style={{ background: "#fafbfd", height: TRACE_ROW_H }}>
                          <td></td>
                          <td></td>
                          <td></td>
                          <td colSpan={2} style={{ paddingLeft: 20, color: "#1f2937" }}>
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                              <Waves size={11} color="#005fb8" />
                              <span>{s.name}</span>
                            </span>
                          </td>
                          <td style={{ textAlign: "right", fontWeight: 600, color: "#004c94" }}>
                            {s.physical_value.toFixed(4)} {s.unit}
                          </td>
                          <td colSpan={3} style={{ color: "#4a5565" }}>
                            Raw: {s.raw_value} (0x{(s.raw_value >>> 0).toString(16).toUpperCase()})
                          </td>
                          <td colSpan={3} style={{ color: "#167936" }}>
                            {s.value_label ?? ""}
                          </td>
                        </tr>
                      );
                    }
                    if (item.kind === "fixed") {
                      return (
                        <TraceFixedRow
                          key={item.key}
                          row={item.row}
                          rowKey={item.key}
                          displayTime={item.displayTime}
                          isOpen={!!expanded[item.key]}
                          isSel={selectedRowKeys.has(item.key)}
                          onBeginDrag={beginMessageDrag}
                          onSelect={handleSelectTraceRow}
                          onToggleExpand={toggleExpand}
                          onContext={handleRowContext}
                        />
                      );
                    }
                    const s = item.signal;
                    return (
                      <tr key={item.key} style={{ background: "#fafbfd", height: TRACE_ROW_H }}>
                        <td></td>
                        <td></td>
                        <td></td>
                        <td colSpan={2} style={{ paddingLeft: 20 }}>
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                            <Waves size={11} color="#005fb8" />
                            <span>{s.name}</span>
                          </span>
                        </td>
                        <td style={{ textAlign: "right", fontWeight: 600, color: "#004c94" }}>
                          {s.physical_value.toFixed(4)} {s.unit}
                        </td>
                        <td colSpan={4} style={{ color: "#4a5565" }}>
                          Raw: {s.raw_value}
                        </td>
                        <td colSpan={4} style={{ color: "#167936" }}>
                          {s.value_label ?? ""}
                        </td>
                      </tr>
                    );
                  })}
                  {virtBottomPad > 0 && (
                    <tr aria-hidden="true" style={{ height: virtBottomPad }}>
                      <td colSpan={traceColCount} style={{ padding: 0, border: 0 }} />
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
          )}

          {/* Multi-Frame Selection Measurement Strip (Δt for 2 frames / Count + Span for N frames) */}
          {traceSelectionSummary.count >= 2 && traceSelectionSummary.diffUs !== null && (
            <div className="trace-selection-bar">
              <span className="pill pill-blue">已选 {traceSelectionSummary.count} 帧</span>
              <span className="trace-selection-metric">
                <Clock size={12} color="#005fb8" />
                <span>{traceSelectionSummary.count === 2 ? "时间差 Δt:" : "时间跨度 Δt:"}</span>
                <b>{formatTimeDiffUs(traceSelectionSummary.diffUs)}</b>
              </span>
              {traceSelectionSummary.minTsUs !== null && traceSelectionSummary.maxTsUs !== null && (
                <>
                  <span className="trace-selection-sep" />
                  <span className="trace-selection-metric" style={{ color: "#3b5878", fontSize: 11 }}>
                    {traceSelectionSummary.count === 2 ? "T1" : "首帧"}:{" "}
                    {(traceSelectionSummary.minTsUs / 1_000_000).toFixed(6)}s →{" "}
                    {traceSelectionSummary.count === 2 ? "T2" : "末帧"}:{" "}
                    {(traceSelectionSummary.maxTsUs / 1_000_000).toFixed(6)}s
                  </span>
                </>
              )}
              <button
                type="button"
                className="btn btn-ghost"
                style={{ marginLeft: "auto", height: 20, padding: "0 6px", fontSize: 10.5, color: "#0b3c6e" }}
                title="清除报文多选 (Esc)"
                onClick={clearTraceSelection}
              >
                <X size={11} /> 清除选择
              </button>
            </div>
          )}

          {/* Optional Compact Quick TX Strip */}
          {showTxBar && connectedLiveBuses.length > 0 && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                padding: "4px 8px",
                background: "var(--bg-toolbar)",
                borderTop: "1px solid var(--border)",
              }}
            >
              <span style={{ fontSize: 11, fontWeight: 600 }}>Quick TX:</span>
              <select className="select" value={txBus} onChange={(e) => setTxBus(e.target.value)}>
                {connectedLiveBuses.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.name}
                  </option>
                ))}
              </select>
              <input
                className="input"
                style={{ width: 72, fontFamily: "var(--font-mono)" }}
                value={txIdHex}
                onChange={(e) => setTxIdHex(e.target.value)}
                placeholder="ID hex"
              />
              <input
                className="input"
                style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                value={txDataHex}
                onChange={(e) => setTxDataHex(e.target.value)}
              />
              <button className="btn btn-primary btn-sm" onClick={handleManualSend}>
                <Send size={11} /> Send
              </button>
            </div>
          )}
        </div>
      </div>

      {/* Bottom CANoe-style Time & Bus Sheet Tabs Status Bar */}
      <div className="ind-statusbar">
        <div style={{ display: "flex", alignItems: "center", gap: 14, fontFamily: "var(--font-mono)" }}>
          <span>
            Time: <b>{latestTimeSec.toFixed(6)}s</b> ({relativeTime ? "Δt" : "Abs"})
          </span>
          <span>
            Events: <b>{mode === "chronological" ? filteredChrono.length : filteredFixed.length}</b> / {total}
          </span>
          {traceSelectionSummary.count === 1 && (
            <span style={{ color: "var(--text-muted)", fontFamily: "var(--font-ui)" }}>
              已选 1 帧（Ctrl / Shift 多选可测 Δt 与计数）
            </span>
          )}
          {traceSelectionSummary.count === 2 && traceSelectionSummary.diffUs !== null && (
            <span style={{ color: "#005fb8", fontWeight: 600 }}>
              Selected: 2 | Δt: {formatTimeDiffUs(traceSelectionSummary.diffUs)}
            </span>
          )}
          {traceSelectionSummary.count > 2 && (
            <span style={{ color: "#005fb8", fontWeight: 600 }}>
              Selected: {traceSelectionSummary.count} 帧
            </span>
          )}
          <span style={{ color: paused ? "#b86200" : "#167936", fontWeight: 600 }}>
            {paused ? (autoPaused ? "AUTO-PAUSED" : "PAUSED") : "LIVE"}
          </span>
        </div>

        <div className="sheet-tabs">
          <button
            className={`sheet-tab ${activeBusTab === "" ? "active" : ""}`}
            onClick={() => setActiveBusTab("")}
          >
            ALL
          </button>
          {connectedBuses.map((b, idx) => (
            <button
              key={b.id}
              className={`sheet-tab ${activeBusTab === b.id ? "active" : ""}`}
              onClick={() => setActiveBusTab(b.id)}
            >
              CAN{idx + 1}: {b.name}
            </button>
          ))}
        </div>
      </div>

      {/* Floating Drag Ghost Preview (positioned via DOM transform -> 0 React re-renders on mousemove!) */}
      {dragState && (
        <div
          ref={dragGhostRef}
          className={`trace-drag-ghost ${
            dragState.overZone === "pass"
              ? "over-pass"
              : dragState.overZone === "stop"
              ? "over-stop"
              : dragState.overZone === "stats"
              ? "over-stats"
              : ""
          }`}
          style={{
            left: 0,
            top: 0,
            transform: `translate3d(${dragPosRef.current.x + 12}px, ${dragPosRef.current.y + 10}px, 0)`,
          }}
        >
          <GripVertical size={12} color="#788292" />
          {dragState.item.isError ? (
            <AlertTriangle size={12} color="#c62828" />
          ) : (
            <Mail size={12} color="#005fb8" />
          )}
          <span>
            {formatTraceIdDisplay(dragState.item.id, dragState.item.isExtended, dragState.item.isError)}
            {dragState.item.name || (!dragState.item.isError && dbcNameById.get(dragState.item.id))
              ? ` ${dragState.item.name || (!dragState.item.isError ? dbcNameById.get(dragState.item.id) : "")}`
              : ""}
          </span>
          {dragState.overZone === "pass" ? (
            <span className="pill pill-green">+ Pass</span>
          ) : dragState.overZone === "stop" ? (
            <span className="pill pill-rose">+ Stop</span>
          ) : dragState.overZone === "stats" ? (
            <span className="pill pill-blue">+ Statistics</span>
          ) : (
            <span className="pill pill-slate">拖入过滤框 / 统计窗口</span>
          )}
        </div>
      )}

      {/* Viewport-Clamped Right-click Trace Row Menu */}
      {rowMenu && (
        <div
          ref={rowMenuRef}
          className="context-menu"
          style={{
            left: rowMenuPos?.left ?? Math.max(8, Math.min(rowMenu.x, window.innerWidth - 230)),
            top: rowMenuPos?.top ?? Math.max(8, Math.min(rowMenu.y, window.innerHeight - 140)),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <div style={{ padding: "3px 8px 5px", fontSize: 11, color: "var(--text-muted)", borderBottom: "1px solid var(--border)" }}>
            {rowMenu.name
              ? `${rowMenu.name} (${formatTraceIdDisplay(rowMenu.id, rowMenu.isExtended, rowMenu.isError)})`
              : formatTraceIdDisplay(rowMenu.id, rowMenu.isExtended, rowMenu.isError)}
          </div>
          <button
            className="context-menu-item"
            onClick={() => {
              upsertFilterItem("pass", {
                id: rowMenu.id,
                name: rowMenu.name,
                isExtended: rowMenu.isExtended,
                isError: rowMenu.isError,
              });
              setRowMenu(null);
            }}
          >
            <CheckCircle2 size={12} color="#167936" /> 加入 Pass Filter (仅看此报文)
          </button>
          <button
            className="context-menu-item danger"
            onClick={() => {
              upsertFilterItem("stop", {
                id: rowMenu.id,
                name: rowMenu.name,
                isExtended: rowMenu.isExtended,
                isError: rowMenu.isError,
              });
              setRowMenu(null);
            }}
          >
            <MinusCircle size={12} /> 加入 Stop Filter (屏蔽此报文)
          </button>
          <button
            className="context-menu-item"
            onClick={() => {
              addPinnedStatItem({
                id: rowMenu.id,
                name: rowMenu.name,
                isExtended: rowMenu.isExtended,
                isError: rowMenu.isError,
              });
              setRowMenu(null);
            }}
          >
            <BarChart3 size={12} color="#005fb8" /> 加入 Statistics 统计
          </button>
        </div>
      )}
    </div>
  );
};
