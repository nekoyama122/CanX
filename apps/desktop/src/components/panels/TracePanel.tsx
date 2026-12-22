import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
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
import type { FixedTraceRow, TraceEntry, TraceStatRow } from "../../types/canx";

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
}

type FilterListKind = "pass" | "stop";
type DropZoneKind = FilterListKind | "stats";
type DragOrigin = "trace" | FilterListKind;

interface ActiveDragState {
  item: FilterMsgItem;
  origin: DragOrigin;
  x: number;
  y: number;
  overZone: DropZoneKind | null;
}

function formatCanIdHex(id: number, isExtended?: boolean): string {
  const pad = isExtended || id > 0x7ff ? 8 : 3;
  return `0x${id.toString(16).toUpperCase().padStart(pad, "0")}`;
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

function filterItemKey(list: FilterListKind, id: number): string {
  return `${list}:${id}`;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

export const TracePanel: React.FC<TracePanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const pushToast = useCanxStore((s) => s.pushToast);

  const traceNode = useMemo(
    () => (project?.nodes ?? []).find((n) => n.id === nodeId && n.kind === "trace"),
    [project, nodeId]
  );

  // Strictly compute ONLY connected CAN buses for this Trace module
  const connectedBuses = useMemo(() => {
    if (!project || !nodeId) return [];
    const busIds = new Set<string>();
    for (const e of project.edges) {
      const peerId = e.source === nodeId ? e.target : e.target === nodeId ? e.source : null;
      if (peerId && project.nodes.some((n) => n.id === peerId && n.kind === "can_bus")) {
        busIds.add(peerId);
      }
    }
    return project.nodes.filter((n) => n.kind === "can_bus" && busIds.has(n.id));
  }, [project, nodeId]);

  const connectedBusIds = useMemo(() => connectedBuses.map((b) => b.id), [connectedBuses]);
  const connectedLiveBuses = useMemo(
    () => connectedBuses.filter((b) => b.kind === "can_bus" && b.config.mode === "live"),
    [connectedBuses]
  );

  // Industrial Trace Controls
  const [mode, setMode] = useState<"chronological" | "fixed">("chronological");
  const [paused, setPaused] = useState(false);
  const [autoPaused, setAutoPaused] = useState(false);
  const [relativeTime, setRelativeTime] = useState(false);
  const [showFilterPane, setShowFilterPane] = useState(true);
  const [showStatsPane, setShowStatsPane] = useState(true);
  const [filterWidth, setFilterWidth] = useState(214);
  const [statsWidth, setStatsWidth] = useState(356);
  const [statsMode, setStatsMode] = useState<"all" | "custom">("all");
  const [statsUnit, setStatsUnit] = useState<"ms" | "s">("ms");
  const [statRows, setStatRows] = useState<TraceStatRow[]>([]);
  const [pinnedStatItems, setPinnedStatItems] = useState<FilterMsgItem[]>([]);
  const [selectedStatIds, setSelectedStatIds] = useState<Set<number>>(() => new Set());
  const [expandedStats, setExpandedStats] = useState<Record<string, boolean>>({});
  const [showTxBar, setShowTxBar] = useState(false);

  // CANoe-style Drag-to-Filter Analysis Filter State
  const [filterActive, setFilterActive] = useState(false);
  const [passFilterEnabled, setPassFilterEnabled] = useState(true);
  const [stopFilterEnabled, setStopFilterEnabled] = useState(true);
  const [passItems, setPassItems] = useState<FilterMsgItem[]>([]);
  const [stopItems, setStopItems] = useState<FilterMsgItem[]>([]);
  const [selectedFilterKeys, setSelectedFilterKeys] = useState<Set<string>>(() => new Set());
  const [changedOnly, setChangedOnly] = useState(false);

  // Pointer-based Drag & Drop state (immune to Tauri v2 WebView2 HTML5 DnD interception)
  const [dragState, setDragState] = useState<ActiveDragState | null>(null);
  const passSectionRef = useRef<HTMLDivElement | null>(null);
  const stopSectionRef = useRef<HTMLDivElement | null>(null);
  const statsPaneRef = useRef<HTMLDivElement | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);
  const showFilterPaneRef = useRef(showFilterPane);
  showFilterPaneRef.current = showFilterPane;
  const showStatsPaneRef = useRef(showStatsPane);
  showStatsPaneRef.current = showStatsPane;

  // Search, sheet tab & selection
  const [activeBusTab, setActiveBusTab] = useState<string>(""); // "" => All connected
  const [searchText, setSearchText] = useState("");
  const [dbcOptions, setDbcOptions] = useState<DbcMsgOption[]>([]);
  const [entries, setEntries] = useState<TraceEntry[]>([]);
  const [fixedRows, setFixedRows] = useState<FixedTraceRow[]>([]);
  const [total, setTotal] = useState(0);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [selectedRowKey, setSelectedRowKey] = useState<string | null>(null);
  const [rowMenu, setRowMenu] = useState<{
    x: number;
    y: number;
    id: number;
    name?: string;
    isExtended?: boolean;
  } | null>(null);

  // Refs for race-free auto-pause, scroll tracking and snapshot polling
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const hasDataRef = useRef(false);
  hasDataRef.current = entries.length > 0 || fixedRows.length > 0;
  const lastQueryKeyRef = useRef<string>("");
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
      const idx = prev.findIndex((x) => x.id === item.id);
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

  const removeFilterItem = useCallback((list: FilterListKind, id: number) => {
    if (list === "pass") {
      setPassItems((prev) => prev.filter((x) => x.id !== id));
    } else {
      setStopItems((prev) => prev.filter((x) => x.id !== id));
    }
    const key = filterItemKey(list, id);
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
      const passDel = new Set<number>();
      const stopDel = new Set<number>();
      for (const k of sel) {
        const [list, rawId] = k.split(":");
        const id = Number(rawId);
        if (list === "pass") passDel.add(id);
        else if (list === "stop") stopDel.add(id);
      }
      if (passDel.size > 0) {
        setPassItems((prev) => prev.filter((x) => !passDel.has(x.id)));
      }
      if (stopDel.size > 0) {
        setStopItems((prev) => prev.filter((x) => !stopDel.has(x.id)));
      }
      return new Set();
    });
  }, []);

  const addPinnedStatItem = useCallback((item: FilterMsgItem) => {
    setPinnedStatItems((prev) => {
      const idx = prev.findIndex((x) => x.id === item.id);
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

  const removePinnedStatItem = useCallback((id: number) => {
    setPinnedStatItems((prev) => prev.filter((x) => x.id !== id));
    setSelectedStatIds((prev) => {
      if (!prev.has(id)) return prev;
      const next = new Set(prev);
      next.delete(id);
      return next;
    });
  }, []);

  const removeSelectedStatItems = useCallback(() => {
    setSelectedStatIds((sel) => {
      if (sel.size === 0) return sel;
      setPinnedStatItems((prev) => prev.filter((x) => !sel.has(x.id)));
      return new Set();
    });
  }, []);

  // Close context menu on window click
  useEffect(() => {
    const close = () => setRowMenu(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  // Clean up any active pointer drag or resize listeners on unmount
  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
      resizeCleanupRef.current?.();
      resizeCleanupRef.current = null;
    };
  }, []);

  // Keyboard shortcuts: Delete selected filter/stat items, Escape to clear selection, Space to toggle pause
  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (isEditableElement(ev.target)) return;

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
    toggleManualPause,
  ]);

  // Load DBC message catalog for resolving display names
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
  }, [connectedBusIds, project]);

  useEffect(() => {
    if (activeBusTab && !connectedBusIds.includes(activeBusTab)) {
      setActiveBusTab("");
    }
  }, [connectedBusIds, activeBusTab]);

  useEffect(() => {
    if (connectedLiveBuses.length > 0 && !connectedLiveBuses.some((b) => b.id === txBus)) {
      setTxBus(connectedLiveBuses[0].id);
    } else if (connectedLiveBuses.length === 0) {
      setTxBus("");
    }
  }, [connectedLiveBuses, txBus]);

  // Poll Trace backend (when paused, freeze table unless user explicitly changes mode/tab/search/stats toggle)
  useEffect(() => {
    if (connectedBusIds.length === 0) {
      setEntries([]);
      setFixedRows([]);
      setStatRows([]);
      setTotal(0);
      lastQueryKeyRef.current = "";
      return;
    }

    let active = true;
    const targetBuses = activeBusTab ? [activeBusTab] : connectedBusIds;
    const queryKey = `${mode}|${targetBuses.join(",")}|${searchText}|${showStatsPane ? 1 : 0}`;
    const queryChanged = queryKey !== lastQueryKeyRef.current;
    lastQueryKeyRef.current = queryKey;

    const poll = async () => {
      try {
        const statsPromise = showStatsPane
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
            setEntries(page.entries);
            setTotal(page.total);
            if (stats !== null) setStatRows(stats);
          }
        } else {
          const [rows, stats] = await Promise.all([
            api.queryTraceFixed(targetBuses),
            statsPromise,
          ]);
          if (active) {
            setFixedRows(rows);
            setTotal(rows.length);
            if (stats !== null) setStatRows(stats);
          }
        }
      } catch {
        // ignore transient poll errors
      }
    };

    if (paused) {
      if (queryChanged) {
        poll();
      }
      return () => {
        active = false;
      };
    }

    poll();
    const timer = setInterval(poll, 160);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [mode, activeBusTab, searchText, connectedBusIds, paused, showStatsPane]);

  // Apply CANoe-style Analysis Filters (Stop Filter, Pass Filter, Changed Events Only)
  const filteredChrono = useMemo(() => {
    let list = entries;
    if (filterActive) {
      if (stopFilterEnabled && stopItems.length > 0) {
        const stopSet = new Set(stopItems.map((x) => x.id));
        list = list.filter((e) => !stopSet.has(e.frame.id));
      }
      if (passFilterEnabled && passItems.length > 0) {
        const passSet = new Set(passItems.map((x) => x.id));
        list = list.filter((e) => passSet.has(e.frame.id));
      }
      if (changedOnly) {
        const lastPayload = new Map<string, string>();
        const out: TraceEntry[] = [];
        for (const e of list) {
          const k = `${e.frame.bus_id}:${e.frame.id}`;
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
    const q = searchText.trim().toLowerCase();
    if (q) {
      list = list.filter(
        (r) =>
          (r.entry.message_name ?? "").toLowerCase().includes(q) ||
          r.entry.frame.id.toString(16).includes(q) ||
          r.entry.signals.some((s) => s.name.toLowerCase().includes(q))
      );
    }
    if (filterActive) {
      if (stopFilterEnabled && stopItems.length > 0) {
        const stopSet = new Set(stopItems.map((x) => x.id));
        list = list.filter((r) => !stopSet.has(r.entry.frame.id));
      }
      if (passFilterEnabled && passItems.length > 0) {
        const passSet = new Set(passItems.map((x) => x.id));
        list = list.filter((r) => passSet.has(r.entry.frame.id));
      }
    }
    return list;
  }, [fixedRows, searchText, filterActive, stopFilterEnabled, passFilterEnabled, stopItems, passItems]);

  const displayedStatRows = useMemo<TraceStatRow[]>(() => {
    if (statsMode === "custom") {
      const rows: TraceStatRow[] = [];
      for (const pinned of pinnedStatItems) {
        const matches = statRows.filter((r) => r.id === pinned.id);
        if (matches.length > 0) {
          rows.push(...matches);
        } else {
          rows.push({
            bus_id: activeBusTab || connectedBusIds[0] || "",
            channel: 1,
            id: pinned.id,
            is_extended: !!pinned.isExtended,
            is_fd: false,
            message_name: pinned.name ?? dbcNameById.get(pinned.id) ?? null,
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
    const q = searchText.trim().toLowerCase();
    if (q) {
      list = list.filter(
        (r) =>
          (r.message_name ?? "").toLowerCase().includes(q) ||
          r.id.toString(16).includes(q) ||
          r.signals.some((s) => s.name.toLowerCase().includes(q))
      );
    }
    if (filterActive) {
      if (stopFilterEnabled && stopItems.length > 0) {
        const stopSet = new Set(stopItems.map((x) => x.id));
        list = list.filter((r) => !stopSet.has(r.id));
      }
      if (passFilterEnabled && passItems.length > 0) {
        const passSet = new Set(passItems.map((x) => x.id));
        list = list.filter((r) => passSet.has(r.id));
      }
    }
    return [...list].sort((a, b) => a.id - b.id || a.bus_id.localeCompare(b.bus_id));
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
      if ((ev.target as HTMLElement | null)?.closest("[data-no-drag='true']")) return;
      if (origin === "trace" && !showFilterPaneRef.current && !showStatsPaneRef.current) return;

      const startX = ev.clientX;
      const startY = ev.clientY;
      let dragging = false;
      const prevCursor = document.body.style.cursor;
      const prevUserSelect = document.body.style.userSelect;

      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        window.removeEventListener("keydown", onEsc);
        document.body.style.cursor = prevCursor;
        document.body.style.userSelect = prevUserSelect;
        dragCleanupRef.current = null;
      };

      const onMove = (moveEv: MouseEvent) => {
        const dist = Math.hypot(moveEv.clientX - startX, moveEv.clientY - startY);
        if (!dragging && dist < 5) return;
        if (!dragging) {
          dragging = true;
          document.body.style.cursor = "grabbing";
          document.body.style.userSelect = "none";
        }
        const overZone = hitTestDropZone(moveEv.clientX, moveEv.clientY);
        setDragState({
          item,
          origin,
          x: moveEv.clientX,
          y: moveEv.clientY,
          overZone,
        });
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
            removeFilterItem("stop", item.id);
          }
        } else if (targetZone === "stop") {
          upsertFilterItem("stop", item);
          if (origin === "pass") {
            removeFilterItem("pass", item.id);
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
      document.body.style.cursor = "ew-resize";
      document.body.style.userSelect = "none";

      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        document.body.style.cursor = prevCursor;
        document.body.style.userSelect = prevUserSelect;
        resizeCleanupRef.current = null;
      };

      const onMove = (moveEv: MouseEvent) => {
        const delta = moveEv.clientX - startX;
        if (which === "filter") {
          setFilterWidth(Math.max(170, Math.min(360, startW + delta)));
        } else {
          setStatsWidth(Math.max(240, Math.min(660, startW + delta)));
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

  const handleSelectFilterItem = (ev: React.MouseEvent, list: FilterListKind, id: number) => {
    ev.stopPropagation();
    const key = filterItemKey(list, id);
    setSelectedRowKey(null);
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

  const handleSelectStatRow = (ev: React.MouseEvent, id: number) => {
    ev.stopPropagation();
    setSelectedRowKey(null);
    setSelectedFilterKeys(new Set());
    setSelectedStatIds((prev) => {
      if (ev.ctrlKey || ev.metaKey) {
        const next = new Set(prev);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return next;
      }
      return new Set([id]);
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
    setEntries([]);
    setFixedRows([]);
    setStatRows([]);
    setTotal(0);
    setExpanded({});
    setSelectedRowKey(null);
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

  const toggleExpand = (key: string) =>
    setExpanded((prev) => ({ ...prev, [key]: !prev[key] }));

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
              const key = filterItemKey(list, item.id);
              const isSelected = selectedFilterKeys.has(key);
              const displayName = item.name || dbcNameById.get(item.id) || "";
              const idLabel = formatCanIdHex(item.id, item.isExtended);

              return (
                <div
                  key={key}
                  className={`filter-item ${isSelected ? "selected" : ""}`}
                  title={`${idLabel}${displayName ? ` ${displayName}` : ""} — 选中后按 Del 删除，或拖拽到另一过滤区`}
                  onMouseDown={(ev) => beginMessageDrag(ev, item, list)}
                  onClick={(ev) => handleSelectFilterItem(ev, list, item.id)}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0, overflow: "hidden" }}>
                    <Mail size={11} color={isSelected ? "#ffffff" : isPass ? "#167936" : "#c62828"} style={{ flexShrink: 0 }} />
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
                      removeFilterItem(list, item.id);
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
                      const statKey = `${row.bus_id}_${row.id}`;
                      const isOpen = !!expandedStats[statKey];
                      const isSel = selectedStatIds.has(row.id);
                      const idLabel = formatCanIdHex(row.id, row.is_extended);
                      const msgName = row.message_name || dbcNameById.get(row.id) || "";
                      const fullLabel = msgName ? `${idLabel} ${msgName}` : idLabel;

                      return (
                        <React.Fragment key={statKey}>
                          <tr
                            className={isSel ? "row-selected" : ""}
                            title={`${fullLabel} — 周期单位: ${statsUnit}${
                              statsMode === "custom" ? "（选中按 Del 删除）" : ""
                            }`}
                            onClick={(ev) => handleSelectStatRow(ev, row.id)}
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
                                <Mail
                                  size={11}
                                  color={isSel ? "#ffffff" : "#4a5565"}
                                  style={{ flexShrink: 0 }}
                                />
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
                                      removePinnedStatItem(row.id);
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
              onWheel={() => triggerAutoPause()}
              onMouseDown={() => triggerAutoPause()}
              onScroll={(ev) => {
                const curTop = ev.currentTarget.scrollTop;
                const curLeft = ev.currentTarget.scrollLeft;
                const moved =
                  Math.abs(curTop - lastScrollPosRef.current.top) > 1 ||
                  Math.abs(curLeft - lastScrollPosRef.current.left) > 1;
                lastScrollPosRef.current = { top: curTop, left: curLeft };
                if (moved && performance.now() > ignoreScrollUntilRef.current) {
                  triggerAutoPause();
                }
              }}
              onContextMenu={() => triggerAutoPause()}
              onKeyDown={(ev) => {
                if (["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"].includes(ev.key)) {
                  triggerAutoPause();
                }
              }}
              onClick={() => {
                setSelectedFilterKeys(new Set());
                setSelectedStatIds(new Set());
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
                  {mode === "chronological"
                    ? filteredChrono.map((e, idx) => {
                        const rowKey = `c_${e.seq}`;
                        const isOpen = !!expanded[rowKey];
                        const isSel = selectedRowKey === rowKey;
                        const prevTs = filteredChrono[idx + 1]?.frame.timestamp_us ?? e.frame.timestamp_us;
                        const displayTime = relativeTime
                          ? ((e.frame.timestamp_us - prevTs) / 1_000_000).toFixed(6)
                          : (e.frame.timestamp_us / 1_000_000).toFixed(6);
                        const dragItem: FilterMsgItem = {
                          id: e.frame.id,
                          name: e.message_name ?? undefined,
                          isExtended: e.frame.is_extended,
                        };

                        return (
                          <React.Fragment key={e.seq}>
                            <tr
                              className={`trace-row-draggable ${isSel ? "row-selected" : ""}`}
                              onMouseDown={(ev) => beginMessageDrag(ev, dragItem, "trace")}
                              onClick={() => {
                                setSelectedRowKey(rowKey);
                                setSelectedFilterKeys(new Set());
                              }}
                              onDoubleClick={() => e.signals.length > 0 && toggleExpand(rowKey)}
                              onContextMenu={(ev) => {
                                ev.preventDefault();
                                setSelectedRowKey(rowKey);
                                setRowMenu({
                                  x: ev.clientX,
                                  y: ev.clientY,
                                  id: e.frame.id,
                                  name: e.message_name ?? undefined,
                                  isExtended: e.frame.is_extended,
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
                                        toggleExpand(rowKey);
                                      }}
                                      style={{ cursor: "pointer", display: "inline-flex" }}
                                    >
                                      {isOpen ? <MinusSquare size={12} /> : <PlusSquare size={12} />}
                                    </span>
                                  ) : (
                                    <span style={{ width: 12 }} />
                                  )}
                                  <Mail size={12} color={isSel ? "#ffffff" : e.frame.is_error ? "#c62828" : "#4a5565"} />
                                </div>
                              </td>
                              <td>{displayTime}</td>
                              <td>CAN {e.frame.channel || 1}</td>
                              <td style={{ fontWeight: 600 }}>
                                {e.frame.id.toString(16).toUpperCase().padStart(3, "0")}
                              </td>
                              <td style={{ fontWeight: 600 }}>{e.message_name ?? ""}</td>
                              <td>
                                {e.frame.is_error
                                  ? "Error Frame"
                                  : e.frame.is_fd
                                  ? "CAN FD Frame"
                                  : "CAN Frame"}
                              </td>
                              <td>
                                {e.frame.direction === "replay"
                                  ? "Rpl"
                                  : e.frame.direction === "tx"
                                  ? "Tx"
                                  : "Rx"}
                              </td>
                              <td>{e.frame.dlc}</td>
                              <td>{e.frame.data.length}</td>
                              <td>
                                {e.frame.data
                                  .map((b) => b.toString(16).toUpperCase().padStart(2, "0"))
                                  .join(" ")}
                              </td>
                              <td>{e.frame.brs ? 1 : 0}</td>
                              <td>{e.frame.esi ? 1 : 0}</td>
                            </tr>
                            {/* Inline CANoe Signal Tree Rows */}
                            {isOpen &&
                              e.signals.map((s) => (
                                <tr key={`${rowKey}_${s.name}`} style={{ background: "#fafbfd" }}>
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
                              ))}
                          </React.Fragment>
                        );
                      })
                    : filteredFixed.map((r) => {
                        const e = r.entry;
                        const rowKey = `f_${e.frame.bus_id}_${e.frame.id}`;
                        const isOpen = !!expanded[rowKey];
                        const isSel = selectedRowKey === rowKey;
                        const changedSet = new Set(r.changed_byte_indices);
                        const displayTime = relativeTime
                          ? (r.delta_us / 1_000_000).toFixed(6)
                          : (e.frame.timestamp_us / 1_000_000).toFixed(6);
                        const dragItem: FilterMsgItem = {
                          id: e.frame.id,
                          name: e.message_name ?? undefined,
                          isExtended: e.frame.is_extended,
                        };

                        return (
                          <React.Fragment key={rowKey}>
                            <tr
                              className={`trace-row-draggable ${isSel ? "row-selected" : ""}`}
                              onMouseDown={(ev) => beginMessageDrag(ev, dragItem, "trace")}
                              onClick={() => {
                                setSelectedRowKey(rowKey);
                                setSelectedFilterKeys(new Set());
                              }}
                              onDoubleClick={() => e.signals.length > 0 && toggleExpand(rowKey)}
                              onContextMenu={(ev) => {
                                ev.preventDefault();
                                setSelectedRowKey(rowKey);
                                setRowMenu({
                                  x: ev.clientX,
                                  y: ev.clientY,
                                  id: e.frame.id,
                                  name: e.message_name ?? undefined,
                                  isExtended: e.frame.is_extended,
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
                                        toggleExpand(rowKey);
                                      }}
                                      style={{ cursor: "pointer", display: "inline-flex" }}
                                    >
                                      {isOpen ? <MinusSquare size={12} /> : <PlusSquare size={12} />}
                                    </span>
                                  ) : (
                                    <span style={{ width: 12 }} />
                                  )}
                                  <Mail size={12} color={isSel ? "#ffffff" : "#4a5565"} />
                                </div>
                              </td>
                              <td>{displayTime}</td>
                              <td>CAN {e.frame.channel || 1}</td>
                              <td style={{ fontWeight: 600 }}>
                                {e.frame.id.toString(16).toUpperCase().padStart(3, "0")}
                              </td>
                              <td style={{ fontWeight: 600 }}>{e.message_name ?? ""}</td>
                              <td>{e.frame.is_fd ? "CAN FD Frame" : "CAN Frame"}</td>
                              <td>
                                {e.frame.direction === "replay"
                                  ? "Rpl"
                                  : e.frame.direction === "tx"
                                  ? "Tx"
                                  : "Rx"}
                              </td>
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
                            {isOpen &&
                              e.signals.map((s) => (
                                <tr key={`${rowKey}_${s.name}`} style={{ background: "#fafbfd" }}>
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
                              ))}
                          </React.Fragment>
                        );
                      })}
                </tbody>
              </table>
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
        <div style={{ display: "flex", alignItems: "center", gap: 16, fontFamily: "var(--font-mono)" }}>
          <span>
            Time: <b>{latestTimeSec.toFixed(6)}s</b> ({relativeTime ? "Δt" : "Abs"})
          </span>
          <span>
            Events: <b>{mode === "chronological" ? filteredChrono.length : filteredFixed.length}</b> / {total}
          </span>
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

      {/* Floating Drag Ghost Preview */}
      {dragState && (
        <div
          className={`trace-drag-ghost ${
            dragState.overZone === "pass"
              ? "over-pass"
              : dragState.overZone === "stop"
              ? "over-stop"
              : dragState.overZone === "stats"
              ? "over-stats"
              : ""
          }`}
          style={{ left: dragState.x + 12, top: dragState.y + 10 }}
        >
          <GripVertical size={12} color="#788292" />
          <Mail size={12} color="#005fb8" />
          <span>
            {formatCanIdHex(dragState.item.id, dragState.item.isExtended)}
            {dragState.item.name || dbcNameById.get(dragState.item.id)
              ? ` ${dragState.item.name || dbcNameById.get(dragState.item.id)}`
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

      {/* Right-click Trace Row Menu (Quick shortcut alongside Drag & Drop) */}
      {rowMenu && (
        <div
          className="context-menu"
          style={{ left: rowMenu.x, top: rowMenu.y }}
          onClick={(e) => e.stopPropagation()}
        >
          <div style={{ padding: "3px 8px 5px", fontSize: 11, color: "var(--text-muted)", borderBottom: "1px solid var(--border)" }}>
            {rowMenu.name
              ? `${rowMenu.name} (${formatCanIdHex(rowMenu.id, rowMenu.isExtended)})`
              : formatCanIdHex(rowMenu.id, rowMenu.isExtended)}
          </div>
          <button
            className="context-menu-item"
            onClick={() => {
              upsertFilterItem("pass", {
                id: rowMenu.id,
                name: rowMenu.name,
                isExtended: rowMenu.isExtended,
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
