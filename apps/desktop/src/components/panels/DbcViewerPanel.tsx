import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Download,
  FolderKanban,
  Grid3X3,
  Info,
  RefreshCw,
  Search,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import { useModuleUiState } from "../../utils/useModuleUiState";
import { matchesWildcardTargets } from "../../utils/wildcardSearch";
import type {
  DbcDetailMessage,
  DbcDetailResponse,
  DbcDetailSignal,
} from "../../types/canx";

const CANDB_SIG_ROW_H = 21;
const CANDB_SIG_OVERSCAN = 15;

interface DbcViewerPanelProps {
  busId?: string;
  dbcPath?: string;
}

type TreeSelection =
  | { kind: "networks" }
  | { kind: "ecus" }
  | { kind: "network_nodes" }
  | { kind: "node"; node: string }
  | { kind: "node_tx_msgs"; node: string }
  | { kind: "node_tx_msg"; node: string; msgId: number }
  | { kind: "node_rx_msgs"; node: string }
  | { kind: "node_rx_msg"; node: string; msgId: number }
  | { kind: "node_tx_sigs"; node: string; highlightSig?: { msgId: number; sigName: string } }
  | { kind: "node_rx_sigs"; node: string; highlightSig?: { msgId: number; sigName: string } }
  | { kind: "messages" }
  | { kind: "message"; msgId: number }
  | { kind: "signals" };

type SortDir = "asc" | "desc";

interface SignalRow {
  key: string;
  message: DbcDetailMessage;
  signal: DbcDetailSignal;
}

const BIT_COLORS = [
  "#dbeafe",
  "#dcfce7",
  "#fef3c7",
  "#f3e8ff",
  "#ffe4e6",
  "#cffafe",
  "#ffedd5",
  "#e0e7ff",
  "#ecfccb",
  "#fce7f3",
];

const BIT_BORDERS = [
  "#3b82f6",
  "#22c55e",
  "#eab308",
  "#a855f7",
  "#f43f5e",
  "#06b6d4",
  "#f97316",
  "#6366f1",
  "#84cc16",
  "#ec4899",
];

// --- Crisp Vector CANdb++ Inspired Miniature SVG Icons ---

const IconNetwork: React.FC = () => (
  <svg width="14" height="14" viewBox="0 0 16 16" className="candb-ico">
    <line x1="2" y1="8" x2="14" y2="8" stroke="#334155" strokeWidth="1.5" />
    <rect x="3" y="2" width="4" height="4" fill="#cbd5e1" stroke="#334155" strokeWidth="1" />
    <line x1="5" y1="6" x2="5" y2="8" stroke="#334155" strokeWidth="1" />
    <rect x="9" y="10" width="4" height="4" fill="#cbd5e1" stroke="#334155" strokeWidth="1" />
    <line x1="11" y1="8" x2="11" y2="10" stroke="#334155" strokeWidth="1" />
  </svg>
);

const IconEcu: React.FC = () => (
  <svg width="14" height="14" viewBox="0 0 16 16" className="candb-ico">
    <rect x="3" y="3" width="10" height="10" rx="1" fill="#e2e8f0" stroke="#475569" strokeWidth="1.2" />
    <rect x="5.5" y="5.5" width="5" height="5" fill="#94a3b8" />
    <line x1="6" y1="1" x2="6" y2="3" stroke="#475569" strokeWidth="1" />
    <line x1="10" y1="1" x2="10" y2="3" stroke="#475569" strokeWidth="1" />
    <line x1="6" y1="13" x2="6" y2="15" stroke="#475569" strokeWidth="1" />
    <line x1="10" y1="13" x2="10" y2="15" stroke="#475569" strokeWidth="1" />
  </svg>
);

const IconNode: React.FC = () => (
  <svg width="14" height="14" viewBox="0 0 16 16" className="candb-ico">
    {/* Matches CANdb++ crimson-capped bus node T-icon */}
    <rect x="3" y="2" width="10" height="3.5" fill="#b91c1c" stroke="#7f1d1d" strokeWidth="0.9" />
    <line x1="8" y1="5.5" x2="8" y2="12" stroke="#334155" strokeWidth="1.3" />
    <line x1="3" y1="12" x2="13" y2="12" stroke="#334155" strokeWidth="1.5" />
    <circle cx="8" cy="12" r="1.4" fill="#1e293b" />
  </svg>
);

const IconMessage: React.FC<{ isFd?: boolean; dir?: "tx" | "rx" }> = ({ isFd, dir }) => (
  <svg width="15" height="14" viewBox="0 0 16 15" className="candb-ico">
    <rect x="1" y="2" width="11" height="8.5" fill="#f8fafc" stroke="#475569" strokeWidth="1" />
    <polyline points="1.5,2.5 6.5,6.8 11.5,2.5" fill="none" stroke="#475569" strokeWidth="0.9" />
    {dir === "tx" && (
      <path d="M12.5 4.5 L15 4.5 M13.8 3.2 L15 4.5 L13.8 5.8" stroke="#005fb8" strokeWidth="1.1" fill="none" />
    )}
    {dir === "rx" && (
      <path d="M15 4.5 L12.5 4.5 M13.7 3.2 L12.5 4.5 L13.7 5.8" stroke="#167936" strokeWidth="1.1" fill="none" />
    )}
    {isFd && (
      <>
        <rect x="7.5" y="7.5" width="8" height="6.5" rx="0.8" fill="#1e293b" />
        <text x="11.5" y="12.7" textAnchor="middle" fill="#ffffff" fontSize="5.6" fontWeight="700" fontFamily="Tahoma, sans-serif">
          FD
        </text>
      </>
    )}
  </svg>
);

const IconSignal: React.FC<{ dir?: "tx" | "rx" }> = ({ dir }) => (
  <svg width="15" height="14" viewBox="0 0 16 14" className="candb-ico">
    <circle cx="6.5" cy="7" r="5" fill="#f1f5f9" stroke="#64748b" strokeWidth="1" />
    <path
      d="M3 7 Q4.8 3.2 6.5 7 T10 7"
      fill="none"
      stroke="#1e293b"
      strokeWidth="1.2"
    />
    {dir === "tx" && (
      <path d="M12.2 7 L15.2 7 M13.9 5.5 L15.2 7 L13.9 8.5" stroke="#005fb8" strokeWidth="1.1" fill="none" />
    )}
    {dir === "rx" && (
      <path d="M15.2 7 L12.2 7 M13.5 5.5 L12.2 7 L13.5 8.5" stroke="#167936" strokeWidth="1.1" fill="none" />
    )}
  </svg>
);

const IconWaveSimple: React.FC = () => (
  <svg width="14" height="14" viewBox="0 0 16 14" className="candb-ico">
    <path d="M1.5 7.5 Q4.8 2 8 7.5 T14.5 7.5" fill="none" stroke="#1e293b" strokeWidth="1.4" />
  </svg>
);

function formatCanId(id: number, isExtended: boolean, hexMode: boolean): string {
  if (hexMode) {
    const hex = id.toString(16).toUpperCase();
    return isExtended ? `0x${hex.padStart(8, "0")}x` : `0x${hex}`;
  }
  return isExtended ? `${id}x` : `${id}`;
}

function formatByteOrder(bo: DbcDetailSignal["byte_order"]): string {
  return bo === "motorola" ? "Motorola" : "Intel";
}

function formatValueType(vt: DbcDetailSignal["value_type"]): string {
  switch (vt) {
    case "signed":
      return "Signed";
    case "ieee_float":
      return "IEEE Float";
    case "ieee_double":
      return "IEEE Double";
    default:
      return "Unsigned";
  }
}

function formatFrameType(m: DbcDetailMessage): string {
  if (m.is_fd) {
    return m.is_extended ? "CAN FD Extended" : "CAN FD Standard";
  }
  return m.is_extended ? "CAN Extended" : "CAN Standard";
}

function formatNum(n: number): string {
  if (!Number.isFinite(n)) return "0";
  if (Object.is(n, -0)) return "0";
  return String(Number(n.toPrecision(12)));
}

function formatValueTableSummary(vt: Record<string, string>): string {
  const entries = Object.entries(vt).sort((a, b) => Number(a[0]) - Number(b[0]));
  if (entries.length === 0) return "";
  const preview = entries
    .slice(0, 4)
    .map(([k, v]) => `${k}: ${v}`)
    .join("; ");
  return entries.length > 4 ? `${preview}; ... (+${entries.length - 4})` : preview;
}

function computeSignalBits(sig: DbcDetailSignal, dlcBytes: number): Array<{ byte: number; bit: number; isMsb: boolean; isLsb: boolean }> {
  const out: Array<{ byte: number; bit: number; isMsb: boolean; isLsb: boolean }> = [];
  if (sig.length <= 0 || sig.length > 64) return out;
  if (sig.byte_order === "intel") {
    for (let i = 0; i < sig.length; i++) {
      const bitIdx = sig.start_bit + i;
      const byte = Math.floor(bitIdx / 8);
      const bit = bitIdx % 8;
      if (byte < dlcBytes) {
        out.push({ byte, bit, isLsb: i === 0, isMsb: i === sig.length - 1 });
      }
    }
  } else {
    let byte = Math.floor(sig.start_bit / 8);
    let bit = sig.start_bit % 8;
    for (let i = 0; i < sig.length; i++) {
      if (byte < dlcBytes) {
        out.push({ byte, bit, isMsb: i === 0, isLsb: i === sig.length - 1 });
      }
      bit -= 1;
      if (bit < 0) {
        bit = 7;
        byte += 1;
      }
    }
  }
  return out;
}

function escapeCsvCell(v: unknown): string {
  const s = String(v ?? "");
  if (s.includes(",") || s.includes('"') || s.includes("\n")) {
    return `"${s.replace(/"/g, '""')}"`;
  }
  return s;
}

interface DbcViewerUiState {
  hexMode: boolean;
  search: string;
  treeWidth: number;
  expanded: Record<string, boolean>;
  selection: TreeSelection | null;
  selectedRowKey: string | null;
  showBitLayout: boolean;
  showInspector: boolean;
  bottomHeight: number;
  sortCol: string;
  sortDir: SortDir;
}

const DEFAULT_DBC_UI_STATE: DbcViewerUiState = {
  hexMode: true,
  search: "",
  treeWidth: 265,
  expanded: {
    network_nodes: true,
    messages: false,
  },
  selection: null,
  selectedRowKey: null,
  showBitLayout: false,
  showInspector: false,
  bottomHeight: 210,
  sortCol: "",
  sortDir: "asc",
};

export const DbcViewerPanel: React.FC<DbcViewerPanelProps> = ({ busId, dbcPath }) => {
  const project = useCanxStore((s) => s.project);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [activeDbcPath, setActiveDbcPath] = useState<string>(dbcPath ?? "");
  const [data, setData] = useState<DbcDetailResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const uiKey = `dbc::${busId || "none"}::${activeDbcPath || "all"}`;
  const [uiState, setUiState, { loaded: uiLoaded }] = useModuleUiState<DbcViewerUiState>(
    uiKey,
    DEFAULT_DBC_UI_STATE
  );

  const {
    hexMode,
    search,
    treeWidth,
    expanded,
    selection,
    selectedRowKey,
    showBitLayout,
    showInspector,
    bottomHeight,
    sortCol,
    sortDir,
  } = uiState;

  const setUiField = useCallback(
    <K extends keyof DbcViewerUiState>(
      field: K,
      valOrFn: DbcViewerUiState[K] | ((prev: DbcViewerUiState[K]) => DbcViewerUiState[K])
    ) => {
      setUiState((prev) => {
        const nextVal =
          typeof valOrFn === "function"
            ? (valOrFn as (p: DbcViewerUiState[K]) => DbcViewerUiState[K])(prev[field])
            : valOrFn;
        if (Object.is(prev[field], nextVal)) return prev;
        return { ...prev, [field]: nextVal };
      });
    },
    [setUiState]
  );

  const setHexMode = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("hexMode", v), [setUiField]);
  const setSearch = useCallback((v: string) => setUiField("search", v), [setUiField]);
  const setTreeWidth = useCallback((v: number) => setUiField("treeWidth", v), [setUiField]);
  const setExpanded = useCallback(
    (v: Record<string, boolean> | ((p: Record<string, boolean>) => Record<string, boolean>)) =>
      setUiField("expanded", v),
    [setUiField]
  );
  const setSelection = useCallback((v: TreeSelection) => setUiField("selection", v), [setUiField]);
  const setSelectedRowKey = useCallback((v: string | null) => setUiField("selectedRowKey", v), [setUiField]);
  const setShowBitLayout = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showBitLayout", v), [setUiField]);
  const setShowInspector = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showInspector", v), [setUiField]);
  const setBottomHeight = useCallback((v: number) => setUiField("bottomHeight", v), [setUiField]);
  const setSortCol = useCallback((v: string) => setUiField("sortCol", v), [setUiField]);
  const setSortDir = useCallback((v: SortDir | ((p: SortDir) => SortDir)) => setUiField("sortDir", v), [setUiField]);

  const [openMenu, setOpenMenu] = useState<"file" | "view" | "options" | null>(null);

  // Column widths (resizable)
  const [colWidths, setColWidths] = useState<Record<string, number>>({
    name: 210,
    message: 150,
    mux: 115,
    startbit: 68,
    length: 78,
    byte_order: 86,
    value_type: 90,
    initial_value: 92,
    factor: 70,
    offset: 70,
    min: 76,
    max: 82,
    unit: 72,
    value_table: 190,
    receivers: 130,
    comment: 220,
    // Messages table columns
    msg_name: 190,
    msg_id: 96,
    msg_dir: 66,
    msg_type: 126,
    msg_dlc: 92,
    msg_tx: 110,
    msg_cycle: 108,
    msg_sendtype: 100,
    msg_sigs: 76,
  });

  const initializedRef = useRef(false);
  const tablePaneRef = useRef<HTMLDivElement | null>(null);
  const tableScrollRafRef = useRef<number | null>(null);
  const [tableScrollTop, setTableScrollTop] = useState(0);
  const [tableViewportH, setTableViewportH] = useState(520);

  useEffect(() => {
    const el = tablePaneRef.current;
    if (!el) return;
    const syncH = () => {
      const h = Math.max(160, el.clientHeight);
      setTableViewportH((prev) => (prev === h ? prev : h));
    };
    syncH();
    const ro = new ResizeObserver(syncH);
    ro.observe(el);
    return () => {
      ro.disconnect();
      if (tableScrollRafRef.current !== null) {
        cancelAnimationFrame(tableScrollRafRef.current);
        tableScrollRafRef.current = null;
      }
    };
  }, [data]);

  useEffect(() => {
    if (tablePaneRef.current) {
      tablePaneRef.current.scrollTop = 0;
    }
    setTableScrollTop(0);
  }, [selection, search, sortCol, sortDir]);

  const applySmartDefaultSelection = useCallback(
    (res: DbcDetailResponse) => {
      const nodeList = computeAllNodes(res);
      for (const nodeName of nodeList) {
        const txMsgs = res.messages.filter(
          (m) => m.transmitter === nodeName || m.transmitters.includes(nodeName)
        );
        if (txMsgs.length > 0) {
          setUiState((prev) => ({
            ...prev,
            expanded: {
              network_nodes: true,
              [`node:${nodeName}`]: true,
              [`node_tx:${nodeName}`]: true,
            },
            selection: { kind: "node_tx_msg", node: nodeName, msgId: txMsgs[0].id },
          }));
          return;
        }
      }
      if (res.messages.length > 0) {
        setUiState((prev) => ({
          ...prev,
          expanded: { network_nodes: true, messages: true },
          selection: { kind: "message", msgId: res.messages[0].id },
        }));
      } else {
        setUiState((prev) => ({
          ...prev,
          expanded: { network_nodes: true },
          selection: { kind: "networks" },
        }));
      }
    },
    [setUiState]
  );

  const loadDbc = useCallback(
    async (targetPath: string, resetSelection = false) => {
      setLoading(true);
      setError(null);
      try {
        const res = await api.inspectDbcDetail(busId, targetPath || undefined);
        setData(res);

        // Update native window title to match Vector CANdb++ style
        const titleTarget = res.resolved_path || res.file_name || res.bus_name || "Database";
        document.title = `CanX DBC Viewer - ${titleTarget} - [Overall View]`;

        if (resetSelection) {
          applySmartDefaultSelection(res);
        }
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [busId, applySmartDefaultSelection]
  );

  useEffect(() => {
    initializedRef.current = false;
  }, [uiKey]);

  useEffect(() => {
    loadDbc(activeDbcPath, false);
  }, [activeDbcPath, loadDbc]);

  // Once UI state has hydrated, apply smart default selection only if no saved selection existed
  useEffect(() => {
    if (!uiLoaded || !data || selection !== null) return;
    if (initializedRef.current) return;
    initializedRef.current = true;
    applySmartDefaultSelection(data);
  }, [uiLoaded, data, selection, applySmartDefaultSelection]);

  // Derived network model: nodes, Tx/Rx messages, Mapped Tx/Rx signals
  const model = useMemo(() => {
    const empty = {
      nodes: [] as string[],
      messagesById: new Map<number, DbcDetailMessage>(),
      txMsgsByNode: new Map<string, DbcDetailMessage[]>(),
      rxMsgsByNode: new Map<string, DbcDetailMessage[]>(),
      txSigsByNode: new Map<string, SignalRow[]>(),
      rxSigsByNode: new Map<string, SignalRow[]>(),
      allSignals: [] as SignalRow[],
    };
    if (!data) return empty;

    const nodes = computeAllNodes(data);
    const messagesById = new Map<number, DbcDetailMessage>();
    const txMsgsByNode = new Map<string, DbcDetailMessage[]>();
    const rxMsgsByNode = new Map<string, DbcDetailMessage[]>();
    const txSigsByNode = new Map<string, SignalRow[]>();
    const rxSigsByNode = new Map<string, SignalRow[]>();
    const allSignals: SignalRow[] = [];

    for (const n of nodes) {
      txMsgsByNode.set(n, []);
      rxMsgsByNode.set(n, []);
      txSigsByNode.set(n, []);
      rxSigsByNode.set(n, []);
    }

    for (const msg of data.messages) {
      messagesById.set(msg.id, msg);
      const txSet = new Set<string>();
      if (msg.transmitter && msg.transmitter !== "Vector__XXX") {
        txSet.add(msg.transmitter);
      }
      for (const t of msg.transmitters ?? []) {
        if (t && t !== "Vector__XXX") txSet.add(t);
      }

      for (const txNode of txSet) {
        txMsgsByNode.get(txNode)?.push(msg);
      }

      const rxNodeSeenForMsg = new Set<string>();
      for (const sig of msg.signals) {
        const row: SignalRow = { key: `${msg.id}:${sig.name}`, message: msg, signal: sig };
        allSignals.push(row);

        for (const txNode of txSet) {
          txSigsByNode.get(txNode)?.push(row);
        }

        for (const rx of sig.receivers) {
          if (!rx || rx === "Vector__XXX") continue;
          rxSigsByNode.get(rx)?.push(row);
          if (!rxNodeSeenForMsg.has(rx)) {
            rxNodeSeenForMsg.add(rx);
            rxMsgsByNode.get(rx)?.push(msg);
          }
        }
      }
    }

    return {
      nodes,
      messagesById,
      txMsgsByNode,
      rxMsgsByNode,
      txSigsByNode,
      rxSigsByNode,
      allSignals,
    };
  }, [data]);

  const toggleExpand = (key: string) => {
    setExpanded((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const expandAllTree = () => {
    const next: Record<string, boolean> = {
      network_nodes: true,
      messages: true,
    };
    for (const n of model.nodes) {
      next[`node:${n}`] = true;
      next[`node_tx:${n}`] = true;
      next[`node_rx:${n}`] = true;
      next[`node_tx_sigs:${n}`] = false;
      next[`node_rx_sigs:${n}`] = false;
    }
    setExpanded(next);
  };

  const collapseAllTree = () => {
    setExpanded({ network_nodes: true });
  };

  const startResizeTree = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = treeWidth;
    const onMove = (ev: MouseEvent) => {
      setTreeWidth(Math.max(180, Math.min(520, startW + (ev.clientX - startX))));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const startResizeBottom = (e: React.MouseEvent) => {
    e.preventDefault();
    const startY = e.clientY;
    const startH = bottomHeight;
    const onMove = (ev: MouseEvent) => {
      setBottomHeight(Math.max(130, Math.min(440, startH + (startY - ev.clientY))));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const startResizeCol = (colKey: string, e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startW = colWidths[colKey] ?? 100;
    const onMove = (ev: MouseEvent) => {
      const nextW = Math.max(46, Math.min(480, startW + (ev.clientX - startX)));
      setColWidths((prev) => ({ ...prev, [colKey]: nextW }));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const toggleSort = (col: string) => {
    if (sortCol === col) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortCol(col);
      setSortDir("asc");
    }
  };

  const q = search.trim();

  // Compute active table kind & rows based on tree selection
  const activeView = useMemo(() => {
    if (!data || !selection) return { kind: "empty" as const, statusPath: "No DBC loaded" };

    switch (selection.kind) {
      case "networks":
        return {
          kind: "networks" as const,
          statusPath: `Networks: ${data.file_name || data.bus_name}`,
        };

      case "ecus":
      case "network_nodes": {
        const rows = model.nodes
          .filter((n) => !q || matchesWildcardTargets([n, data.node_comments[n] ?? ""], q))
          .map((n) => ({
            name: n,
            txMsgs: model.txMsgsByNode.get(n)?.length ?? 0,
            rxMsgs: model.rxMsgsByNode.get(n)?.length ?? 0,
            txSigs: model.txSigsByNode.get(n)?.length ?? 0,
            rxSigs: model.rxSigsByNode.get(n)?.length ?? 0,
            comment: data.node_comments[n] ?? "",
          }));
        return {
          kind: "nodes" as const,
          rows,
          statusPath: selection.kind === "ecus" ? `ECUs (${rows.length})` : `Network nodes (${rows.length})`,
        };
      }

      case "node": {
        const tx = (model.txMsgsByNode.get(selection.node) ?? []).map((m) => ({ msg: m, dir: "Tx" as const }));
        const rx = (model.rxMsgsByNode.get(selection.node) ?? []).map((m) => ({ msg: m, dir: "Rx" as const }));
        const combined = [...tx, ...rx].filter(
          ({ msg }) =>
            !q ||
            matchesWildcardTargets(
              [msg.name, msg.id_hex, String(msg.id), formatCanId(msg.id, msg.is_extended, hexMode), msg.comment],
              q
            )
        );
        return {
          kind: "messages" as const,
          showDir: true,
          nodeContext: selection.node,
          rows: combined,
          statusPath: `Network node: ${selection.node}`,
        };
      }

      case "node_tx_msgs": {
        const rows = (model.txMsgsByNode.get(selection.node) ?? [])
          .filter(
            (m) =>
              !q ||
              matchesWildcardTargets([m.name, m.id_hex, String(m.id), formatCanId(m.id, m.is_extended, hexMode)], q)
          )
          .map((m) => ({ msg: m, dir: "Tx" as const }));
        return {
          kind: "messages" as const,
          showDir: false,
          nodeContext: selection.node,
          rows,
          statusPath: `Node - Tx Messages [${selection.node}]`,
        };
      }

      case "node_rx_msgs": {
        const rows = (model.rxMsgsByNode.get(selection.node) ?? [])
          .filter(
            (m) =>
              !q ||
              matchesWildcardTargets([m.name, m.id_hex, String(m.id), formatCanId(m.id, m.is_extended, hexMode)], q)
          )
          .map((m) => ({ msg: m, dir: "Rx" as const }));
        return {
          kind: "messages" as const,
          showDir: false,
          nodeContext: selection.node,
          rows,
          statusPath: `Node - Rx Messages [${selection.node}]`,
        };
      }

      case "messages": {
        const rows = data.messages
          .filter(
            (m) =>
              !q ||
              matchesWildcardTargets(
                [
                  m.name,
                  m.id_hex,
                  String(m.id),
                  formatCanId(m.id, m.is_extended, hexMode),
                  m.transmitter,
                  ...m.signals.map((s) => s.name),
                ],
                q
              )
          )
          .map((m) => ({ msg: m, dir: undefined }));
        return {
          kind: "messages" as const,
          showDir: false,
          rows,
          statusPath: `Messages (${rows.length})`,
        };
      }

      case "node_tx_msg": {
        const msg = model.messagesById.get(selection.msgId);
        const rows: SignalRow[] = (msg?.signals ?? [])
          .filter((s) => matchSignalFilter(s, msg!, q, hexMode))
          .map((s) => ({ key: `${msg!.id}:${s.name}`, message: msg!, signal: s }));
        return {
          kind: "signals" as const,
          activeMessage: msg ?? null,
          rows,
          statusPath: `Node - Tx Message: ${msg?.name ?? "?"} [${selection.node}]`,
        };
      }

      case "node_rx_msg": {
        const msg = model.messagesById.get(selection.msgId);
        const rows: SignalRow[] = (msg?.signals ?? [])
          .filter((s) => s.receivers.includes(selection.node))
          .filter((s) => matchSignalFilter(s, msg!, q, hexMode))
          .map((s) => ({ key: `${msg!.id}:${s.name}`, message: msg!, signal: s }));
        return {
          kind: "signals" as const,
          activeMessage: msg ?? null,
          rows,
          statusPath: `Node - Rx Message: ${msg?.name ?? "?"} [${selection.node}]`,
        };
      }

      case "node_tx_sigs": {
        const rows = (model.txSigsByNode.get(selection.node) ?? []).filter((r) =>
          matchSignalFilter(r.signal, r.message, q, hexMode)
        );
        return {
          kind: "signals" as const,
          activeMessage: null,
          rows,
          statusPath: `Node - Mapped Tx Signals [${selection.node}]`,
        };
      }

      case "node_rx_sigs": {
        const rows = (model.rxSigsByNode.get(selection.node) ?? []).filter((r) =>
          matchSignalFilter(r.signal, r.message, q, hexMode)
        );
        return {
          kind: "signals" as const,
          activeMessage: null,
          rows,
          statusPath: `Node - Mapped Rx Signals [${selection.node}]`,
        };
      }

      case "message": {
        const msg = model.messagesById.get(selection.msgId);
        const rows: SignalRow[] = (msg?.signals ?? [])
          .filter((s) => matchSignalFilter(s, msg!, q, hexMode))
          .map((s) => ({ key: `${msg!.id}:${s.name}`, message: msg!, signal: s }));
        return {
          kind: "signals" as const,
          activeMessage: msg ?? null,
          rows,
          statusPath: `Message: ${msg?.name ?? "?"} (${msg ? formatCanId(msg.id, msg.is_extended, hexMode) : ""})`,
        };
      }

      case "signals": {
        const rows = model.allSignals.filter((r) => matchSignalFilter(r.signal, r.message, q, hexMode));
        return {
          kind: "signals" as const,
          activeMessage: null,
          rows,
          statusPath: `Signals (${rows.length})`,
        };
      }
    }
  }, [data, selection, model, q, hexMode]);

  // Apply sorting to signals/messages/nodes rows
  const sortedSignalRows = useMemo(() => {
    if (activeView.kind !== "signals") return [];
    const list = [...activeView.rows];
    if (!sortCol) return list;
    const mul = sortDir === "asc" ? 1 : -1;
    list.sort((a, b) => {
      const sa = a.signal;
      const sb = b.signal;
      switch (sortCol) {
        case "name":
          return sa.name.localeCompare(sb.name) * mul;
        case "message":
          return a.message.name.localeCompare(b.message.name) * mul;
        case "mux":
          return sa.multiplexer_label.localeCompare(sb.multiplexer_label) * mul;
        case "startbit":
          return (sa.start_bit - sb.start_bit) * mul;
        case "length":
          return (sa.length - sb.length) * mul;
        case "byte_order":
          return sa.byte_order.localeCompare(sb.byte_order) * mul;
        case "value_type":
          return sa.value_type.localeCompare(sb.value_type) * mul;
        case "initial_value":
          return (sa.initial_value - sb.initial_value) * mul;
        case "factor":
          return (sa.factor - sb.factor) * mul;
        case "offset":
          return (sa.offset - sb.offset) * mul;
        case "min":
          return (sa.min - sb.min) * mul;
        case "max":
          return (sa.max - sb.max) * mul;
        case "unit":
          return sa.unit.localeCompare(sb.unit) * mul;
        default:
          return 0;
      }
    });
    return list;
  }, [activeView, sortCol, sortDir]);

  const sortedMessageRows = useMemo(() => {
    if (activeView.kind !== "messages") return [];
    const list = [...activeView.rows];
    if (!sortCol) return list;
    const mul = sortDir === "asc" ? 1 : -1;
    list.sort((a, b) => {
      switch (sortCol) {
        case "msg_name":
          return a.msg.name.localeCompare(b.msg.name) * mul;
        case "msg_id":
          return (a.msg.id - b.msg.id) * mul;
        case "msg_dlc":
          return (a.msg.dlc - b.msg.dlc) * mul;
        case "msg_tx":
          return a.msg.transmitter.localeCompare(b.msg.transmitter) * mul;
        case "msg_cycle":
          return ((a.msg.cycle_time_ms ?? -1) - (b.msg.cycle_time_ms ?? -1)) * mul;
        case "msg_sigs":
          return (a.msg.signals.length - b.msg.signals.length) * mul;
        default:
          return 0;
      }
    });
    return list;
  }, [activeView, sortCol, sortDir]);

  // Selected signal & message for optional bottom Bit Layout / Inspector
  const selectedSignalRow = useMemo(() => {
    if (activeView.kind !== "signals") return null;
    if (selectedRowKey) {
      const found = sortedSignalRows.find((r) => r.key === selectedRowKey);
      if (found) return found;
    }
    return sortedSignalRows[0] ?? null;
  }, [activeView.kind, sortedSignalRows, selectedRowKey]);

  const layoutMessage = useMemo<DbcDetailMessage | null>(() => {
    if (activeView.kind === "signals") {
      return activeView.activeMessage ?? selectedSignalRow?.message ?? null;
    }
    if (activeView.kind === "messages" && selectedRowKey) {
      const id = Number(selectedRowKey.split(":")[0]);
      return model.messagesById.get(id) ?? null;
    }
    return null;
  }, [activeView, selectedSignalRow, selectedRowKey, model.messagesById]);

  const exportCurrentCsv = () => {
    if (!data) return;
    let lines: string[] = [];
    if (activeView.kind === "signals") {
      lines.push(
        [
          "Name",
          "Message",
          "Multiplexing/Group",
          "Startbit",
          "Length [Bit]",
          "Byte Order",
          "Value Type",
          "Initial Value",
          "Factor",
          "Offset",
          "Minimum",
          "Maximum",
          "Unit",
          "Value Table",
          "Receivers",
          "Comment",
        ].join(",")
      );
      for (const r of sortedSignalRows) {
        const s = r.signal;
        lines.push(
          [
            s.name,
            r.message.name,
            s.multiplexer_label,
            s.start_bit,
            s.length,
            formatByteOrder(s.byte_order),
            formatValueType(s.value_type),
            formatNum(s.initial_value),
            formatNum(s.factor),
            formatNum(s.offset),
            formatNum(s.min),
            formatNum(s.max),
            s.unit,
            formatValueTableSummary(s.value_table),
            s.receivers.join("; "),
            s.comment,
          ]
            .map(escapeCsvCell)
            .join(",")
        );
      }
    } else if (activeView.kind === "messages") {
      lines.push(
        ["Name", "ID", "Type", "Length [Byte]", "Transmitter", "Cycle Time [ms]", "Send Type", "Signals", "Comment"].join(",")
      );
      for (const r of sortedMessageRows) {
        const m = r.msg;
        lines.push(
          [
            m.name,
            formatCanId(m.id, m.is_extended, hexMode),
            formatFrameType(m),
            m.dlc,
            m.transmitter,
            m.cycle_time_ms ?? "",
            m.send_type ?? "",
            m.signals.length,
            m.comment,
          ]
            .map(escapeCsvCell)
            .join(",")
        );
      }
    } else {
      return;
    }
    const blob = new Blob(["\uFEFF" + lines.join("\r\n")], { type: "text/csv;charset=utf-8;" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${(data.file_name || "dbc").replace(/\.dbc$/i, "")}_export.csv`;
    a.click();
    URL.revokeObjectURL(url);
    pushToast("success", "已导出当前视图 CSV");
  };

  const renderSortMark = (col: string) => {
    if (sortCol !== col) return null;
    return <span className="candb-sort-arrow">{sortDir === "asc" ? "▲" : "▼"}</span>;
  };

  const renderColHeader = (colKey: string, label: string, sortable = true) => (
    <th
      key={colKey}
      style={{ width: colWidths[colKey] ?? 100, minWidth: 46 }}
      onClick={sortable ? () => toggleSort(colKey) : undefined}
      className={sortable ? "candb-th-sortable" : undefined}
      title={label}
    >
      <div className="candb-th-inner">
        <span className="candb-th-text">
          {label}
          {sortable && renderSortMark(colKey)}
        </span>
        <span
          className="candb-col-resizer"
          onMouseDown={(e) => startResizeCol(colKey, e)}
          onClick={(e) => e.stopPropagation()}
        />
      </div>
    </th>
  );

  const isSelectedTree = (target: TreeSelection): boolean => {
    if (!selection || selection.kind !== target.kind) return false;
    switch (selection.kind) {
      case "node":
      case "node_tx_msgs":
      case "node_rx_msgs":
        return selection.node === (target as typeof selection).node;
      case "node_tx_msg":
      case "node_rx_msg":
        return (
          selection.node === (target as typeof selection).node &&
          selection.msgId === (target as typeof selection).msgId
        );
      case "node_tx_sigs":
      case "node_rx_sigs": {
        const t = target as typeof selection;
        return (
          selection.node === t.node &&
          selection.highlightSig?.msgId === t.highlightSig?.msgId &&
          selection.highlightSig?.sigName === t.highlightSig?.sigName
        );
      }
      case "message":
        return selection.msgId === (target as typeof selection).msgId;
      default:
        return true;
    }
  };

  const itemCountText = useMemo(() => {
    if (activeView.kind === "signals") return `${sortedSignalRows.length} Signals`;
    if (activeView.kind === "messages") return `${sortedMessageRows.length} Messages`;
    if (activeView.kind === "nodes") return `${activeView.rows.length} Nodes`;
    if (activeView.kind === "networks") return `1 Network`;
    return "0 Items";
  }, [activeView, sortedSignalRows.length, sortedMessageRows.length]);

  const useSigVirtual = activeView.kind === "signals" && sortedSignalRows.length > 150;
  const maxSigIdx = Math.max(0, sortedSignalRows.length - 1);
  const sigVirtStart = useSigVirtual
    ? Math.max(0, Math.min(maxSigIdx, Math.floor(tableScrollTop / CANDB_SIG_ROW_H) - CANDB_SIG_OVERSCAN))
    : 0;
  const sigVirtEnd = useSigVirtual
    ? Math.min(
        sortedSignalRows.length,
        Math.ceil((tableScrollTop + tableViewportH) / CANDB_SIG_ROW_H) + CANDB_SIG_OVERSCAN
      )
    : sortedSignalRows.length;
  const visibleSignalRows = useSigVirtual
    ? sortedSignalRows.slice(sigVirtStart, sigVirtEnd)
    : sortedSignalRows;
  const sigTopPad = useSigVirtual ? sigVirtStart * CANDB_SIG_ROW_H : 0;
  const sigBottomPad = useSigVirtual
    ? Math.max(0, (sortedSignalRows.length - sigVirtEnd) * CANDB_SIG_ROW_H)
    : 0;

  const showBottomDrawer = showBitLayout || showInspector;

  const busMissing =
    Boolean(project && busId && !project.nodes.some((n) => n.id === busId && n.kind === "can_bus"));
  if (busMissing && !data) {
    return (
      <div className="empty-state">
        未找到对应的 CAN 总线模块（可能已被删除）。
      </div>
    );
  }

  return (
    <div
      className="candb-shell"
      onClick={() => {
        if (openMenu) setOpenMenu(null);
      }}
    >
      {/* Classic Vector CANdb++ Menu Bar */}
      <div className="candb-menubar">
        <div className="candb-menu-group" onClick={(e) => e.stopPropagation()}>
          <button
            className={`candb-menu-btn ${openMenu === "file" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "file" ? null : "file")}
          >
            File
          </button>
          {openMenu === "file" && (
            <div className="candb-menu-dropdown">
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  loadDbc(activeDbcPath, false);
                }}
              >
                <RefreshCw size={12} /> Reload DBC from Disk
              </button>
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  exportCurrentCsv();
                }}
              >
                <Download size={12} /> Export Current Table (CSV)...
              </button>
            </div>
          )}
        </div>

        <div className="candb-menu-group" onClick={(e) => e.stopPropagation()}>
          <button
            className={`candb-menu-btn ${openMenu === "view" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "view" ? null : "view")}
          >
            View
          </button>
          {openMenu === "view" && (
            <div className="candb-menu-dropdown">
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  setShowBitLayout((v) => !v);
                }}
              >
                <Grid3X3 size={12} /> {showBitLayout ? "✓ " : ""}Message Bit Layout
              </button>
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  setShowInspector((v) => !v);
                }}
              >
                <Info size={12} /> {showInspector ? "✓ " : ""}Signal Value Table & Details
              </button>
              <div className="candb-menu-sep" />
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  expandAllTree();
                }}
              >
                Expand All Tree Nodes
              </button>
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  collapseAllTree();
                }}
              >
                Collapse All Tree Nodes
              </button>
            </div>
          )}
        </div>

        <div className="candb-menu-group" onClick={(e) => e.stopPropagation()}>
          <button
            className={`candb-menu-btn ${openMenu === "options" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "options" ? null : "options")}
          >
            Options
          </button>
          {openMenu === "options" && (
            <div className="candb-menu-dropdown">
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  setHexMode(true);
                }}
              >
                {hexMode ? "● " : "○ "}Hexadecimal ID Display (0x...)
              </button>
              <button
                className="candb-menu-item"
                onClick={() => {
                  setOpenMenu(null);
                  setHexMode(false);
                }}
              >
                {!hexMode ? "● " : "○ "}Decimal ID Display
              </button>
            </div>
          )}
        </div>

        <div className="candb-menubar-file" title={data?.resolved_path ?? ""}>
          {data ? (
            <>
              <span className="candb-view-tag">[Overall View]</span>
              <span className="candb-file-path">{data.resolved_path || data.file_name}</span>
            </>
          ) : (
            <span>Loading DBC...</span>
          )}
        </div>
      </div>

      {/* Classic Vector CANdb++ Icon Toolbar */}
      <div className="candb-toolbar">
        <button
          className="candb-tool-btn"
          title="重新加载 DBC 文件"
          onClick={() => loadDbc(activeDbcPath, false)}
        >
          <RefreshCw size={13} />
        </button>
        <button
          className="candb-tool-btn"
          title="导出当前列表为 CSV"
          onClick={exportCurrentCsv}
        >
          <Download size={13} />
        </button>

        <div className="candb-tool-sep" />

        <button
          className="candb-tool-btn"
          title="展开全部节点"
          onClick={expandAllTree}
        >
          <ChevronDown size={13} />
          <span className="candb-tool-lbl">展开</span>
        </button>
        <button
          className="candb-tool-btn"
          title="折叠节点树"
          onClick={collapseAllTree}
        >
          <ChevronRight size={13} />
          <span className="candb-tool-lbl">折叠</span>
        </button>

        <div className="candb-tool-sep" />

        {/* Iconic CANdb++ stacked dec/hex toggle button */}
        <button
          className={`candb-tool-btn candb-dechex-btn ${hexMode ? "active" : ""}`}
          title={hexMode ? "当前: Hexadecimal (点击切换 Decimal)" : "当前: Decimal (点击切换 Hexadecimal)"}
          onClick={() => setHexMode((v) => !v)}
        >
          <span className={!hexMode ? "dechex-hi" : ""}>dec</span>
          <span className={hexMode ? "dechex-hi" : ""}>hex</span>
        </button>

        <div className="candb-tool-sep" />

        <button
          className={`candb-tool-btn ${showBitLayout ? "active" : ""}`}
          title="显示/隐藏报文位布局矩阵 (CAN / CAN-FD Layout)"
          onClick={() => setShowBitLayout((v) => !v)}
        >
          <Grid3X3 size={13} />
          <span className="candb-tool-lbl">Layout</span>
        </button>
        <button
          className={`candb-tool-btn ${showInspector ? "active" : ""}`}
          title="显示/隐藏信号值表与注释详情"
          onClick={() => setShowInspector((v) => !v)}
        >
          <Info size={13} />
          <span className="candb-tool-lbl">Value Table</span>
        </button>

        {data && data.mounted_files.length > 1 && (
          <>
            <div className="candb-tool-sep" />
            <div style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
              <FolderKanban size={12} color="#475569" />
              <select
                className="candb-select"
                value={activeDbcPath}
                onChange={(e) => {
                  const next = e.target.value;
                  initializedRef.current = false;
                  setActiveDbcPath(next);
                }}
                title="切换当前总线挂载的 DBC 文件"
              >
                <option value="">全部合并 ({data.mounted_files.length} DBC)</option>
                {data.mounted_files.map((f) => (
                  <option key={f} value={f}>
                    {f}
                  </option>
                ))}
              </select>
            </div>
          </>
        )}

        <div style={{ flex: 1 }} />

        <div className="candb-search-box">
          <Search size={12} color="#64748b" />
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="过滤信号 / 报文 / ID / 节点..."
          />
          {search && (
            <button className="candb-search-clear" onClick={() => setSearch("")} title="清空搜索">
              <X size={11} />
            </button>
          )}
        </div>
      </div>

      {/* Main Split Body: Left Tree + Right Table (+ Optional Bottom Bit Layout / Inspector) */}
      {error ? (
        <div className="candb-error-box">
          <b>DBC 解析失败</b>
          <div>{error}</div>
          <button className="btn btn-sm" onClick={() => loadDbc(activeDbcPath, false)}>
            重试加载
          </button>
        </div>
      ) : (
        <div className="candb-body">
          {/* Left Hierarchical Object Tree (Vector CANdb++ Overall View Tree) */}
          <aside className="candb-tree-pane" style={{ width: treeWidth }}>
            {loading && !data ? (
              <div className="candb-muted-pad">正在解析 DBC...</div>
            ) : data ? (
              <div className="candb-tree-scroll">
                {/* 1. Networks */}
                <div
                  className={`candb-tree-row ${isSelectedTree({ kind: "networks" }) ? "selected" : ""}`}
                  style={{ paddingLeft: 4 }}
                  onClick={() => {
                    setSelection({ kind: "networks" });
                    setSortCol("");
                    setSelectedRowKey(null);
                  }}
                >
                  <span className="candb-twist-spacer" />
                  <IconNetwork />
                  <span className="candb-tree-label">Networks</span>
                </div>

                {/* 2. ECUs */}
                <div
                  className={`candb-tree-row ${isSelectedTree({ kind: "ecus" }) ? "selected" : ""}`}
                  style={{ paddingLeft: 4 }}
                  onClick={() => {
                    setSelection({ kind: "ecus" });
                    setSortCol("");
                    setSelectedRowKey(null);
                  }}
                >
                  <span className="candb-twist-spacer" />
                  <IconEcu />
                  <span className="candb-tree-label">ECUs</span>
                </div>

                {/* 3. Network nodes */}
                <div
                  className={`candb-tree-row ${isSelectedTree({ kind: "network_nodes" }) ? "selected" : ""}`}
                  style={{ paddingLeft: 4 }}
                  onClick={() => {
                    setSelection({ kind: "network_nodes" });
                    setSortCol("");
                    setSelectedRowKey(null);
                  }}
                  onDoubleClick={() => toggleExpand("network_nodes")}
                >
                  {model.nodes.length > 0 ? (
                    <button
                      className="candb-twist"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleExpand("network_nodes");
                      }}
                    >
                      {expanded["network_nodes"] ? "−" : "+"}
                    </button>
                  ) : (
                    <span className="candb-twist-spacer" />
                  )}
                  <IconNode />
                  <span className="candb-tree-label">Network nodes</span>
                </div>

                {expanded["network_nodes"] &&
                  model.nodes.map((nodeName) => {
                    const nodeKey = `node:${nodeName}`;
                    const nodeOpen = !!expanded[nodeKey];
                    const txMsgs = model.txMsgsByNode.get(nodeName) ?? [];
                    const rxMsgs = model.rxMsgsByNode.get(nodeName) ?? [];
                    const txSigs = model.txSigsByNode.get(nodeName) ?? [];
                    const rxSigs = model.rxSigsByNode.get(nodeName) ?? [];
                    const txKey = `node_tx:${nodeName}`;
                    const rxKey = `node_rx:${nodeName}`;
                    const txSigKey = `node_tx_sigs:${nodeName}`;
                    const rxSigKey = `node_rx_sigs:${nodeName}`;

                    return (
                      <div key={nodeName} className="candb-tree-branch">
                        <div
                          className={`candb-tree-row ${isSelectedTree({ kind: "node", node: nodeName }) ? "selected" : ""}`}
                          style={{ paddingLeft: 18 }}
                          onClick={() => {
                            setSelection({ kind: "node", node: nodeName });
                            setSortCol("");
                            setSelectedRowKey(null);
                          }}
                          onDoubleClick={() => toggleExpand(nodeKey)}
                        >
                          <button
                            className="candb-twist"
                            onClick={(e) => {
                              e.stopPropagation();
                              toggleExpand(nodeKey);
                            }}
                          >
                            {nodeOpen ? "−" : "+"}
                          </button>
                          <IconNode />
                          <span className="candb-tree-label">{nodeName}</span>
                        </div>

                        {nodeOpen && (
                          <div className="candb-tree-children">
                            {/* Tx Messages */}
                            <div
                              className={`candb-tree-row ${isSelectedTree({ kind: "node_tx_msgs", node: nodeName }) ? "selected" : ""}`}
                              style={{ paddingLeft: 34 }}
                              onClick={() => {
                                setSelection({ kind: "node_tx_msgs", node: nodeName });
                                setSortCol("");
                                setSelectedRowKey(null);
                              }}
                              onDoubleClick={() => txMsgs.length > 0 && toggleExpand(txKey)}
                            >
                              {txMsgs.length > 0 ? (
                                <button
                                  className="candb-twist"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    toggleExpand(txKey);
                                  }}
                                >
                                  {expanded[txKey] ? "−" : "+"}
                                </button>
                              ) : (
                                <span className="candb-twist-spacer" />
                              )}
                              <IconMessage dir="tx" />
                              <span className="candb-tree-label">Tx Messages</span>
                            </div>

                            {expanded[txKey] &&
                              txMsgs.map((m) => (
                                <div
                                  key={`tx_${m.id}`}
                                  className={`candb-tree-row ${
                                    isSelectedTree({ kind: "node_tx_msg", node: nodeName, msgId: m.id })
                                      ? "selected"
                                      : ""
                                  }`}
                                  style={{ paddingLeft: 50 }}
                                  onClick={() => {
                                    setSelection({ kind: "node_tx_msg", node: nodeName, msgId: m.id });
                                    setSortCol("");
                                    setSelectedRowKey(null);
                                  }}
                                  title={`${m.name} (${formatCanId(m.id, m.is_extended, hexMode)})`}
                                >
                                  <span className="candb-twist-spacer" />
                                  <IconMessage isFd={m.is_fd} />
                                  <span className="candb-tree-label">
                                    {m.name} ({formatCanId(m.id, m.is_extended, hexMode)})
                                  </span>
                                </div>
                              ))}

                            {/* Rx Messages */}
                            <div
                              className={`candb-tree-row ${isSelectedTree({ kind: "node_rx_msgs", node: nodeName }) ? "selected" : ""}`}
                              style={{ paddingLeft: 34 }}
                              onClick={() => {
                                setSelection({ kind: "node_rx_msgs", node: nodeName });
                                setSortCol("");
                                setSelectedRowKey(null);
                              }}
                              onDoubleClick={() => rxMsgs.length > 0 && toggleExpand(rxKey)}
                            >
                              {rxMsgs.length > 0 ? (
                                <button
                                  className="candb-twist"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    toggleExpand(rxKey);
                                  }}
                                >
                                  {expanded[rxKey] ? "−" : "+"}
                                </button>
                              ) : (
                                <span className="candb-twist-spacer" />
                              )}
                              <IconMessage dir="rx" />
                              <span className="candb-tree-label">Rx Messages</span>
                            </div>

                            {expanded[rxKey] &&
                              rxMsgs.map((m) => (
                                <div
                                  key={`rx_${m.id}`}
                                  className={`candb-tree-row ${
                                    isSelectedTree({ kind: "node_rx_msg", node: nodeName, msgId: m.id })
                                      ? "selected"
                                      : ""
                                  }`}
                                  style={{ paddingLeft: 50 }}
                                  onClick={() => {
                                    setSelection({ kind: "node_rx_msg", node: nodeName, msgId: m.id });
                                    setSortCol("");
                                    setSelectedRowKey(null);
                                  }}
                                  title={`${m.name} (${formatCanId(m.id, m.is_extended, hexMode)})`}
                                >
                                  <span className="candb-twist-spacer" />
                                  <IconMessage isFd={m.is_fd} />
                                  <span className="candb-tree-label">
                                    {m.name} ({formatCanId(m.id, m.is_extended, hexMode)})
                                  </span>
                                </div>
                              ))}

                            {/* Mapped Tx Signals */}
                            <div
                              className={`candb-tree-row ${
                                isSelectedTree({ kind: "node_tx_sigs", node: nodeName }) ? "selected" : ""
                              }`}
                              style={{ paddingLeft: 34 }}
                              onClick={() => {
                                setSelection({ kind: "node_tx_sigs", node: nodeName });
                                setSortCol("");
                                setSelectedRowKey(null);
                              }}
                              onDoubleClick={() => txSigs.length > 0 && toggleExpand(txSigKey)}
                            >
                              {txSigs.length > 0 ? (
                                <button
                                  className="candb-twist"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    toggleExpand(txSigKey);
                                  }}
                                >
                                  {expanded[txSigKey] ? "−" : "+"}
                                </button>
                              ) : (
                                <span className="candb-twist-spacer" />
                              )}
                              <IconSignal dir="tx" />
                              <span className="candb-tree-label">Mapped Tx Signals</span>
                            </div>

                            {expanded[txSigKey] &&
                              txSigs.map((r) => (
                                <div
                                  key={`txsig_${r.key}`}
                                  className={`candb-tree-row ${
                                    isSelectedTree({
                                      kind: "node_tx_sigs",
                                      node: nodeName,
                                      highlightSig: { msgId: r.message.id, sigName: r.signal.name },
                                    })
                                      ? "selected"
                                      : ""
                                  }`}
                                  style={{ paddingLeft: 50 }}
                                  onClick={() => {
                                    setSelection({
                                      kind: "node_tx_sigs",
                                      node: nodeName,
                                      highlightSig: { msgId: r.message.id, sigName: r.signal.name },
                                    });
                                    setSelectedRowKey(r.key);
                                  }}
                                >
                                  <span className="candb-twist-spacer" />
                                  <IconSignal />
                                  <span className="candb-tree-label">{r.signal.name}</span>
                                </div>
                              ))}

                            {/* Mapped Rx Signals */}
                            <div
                              className={`candb-tree-row ${
                                isSelectedTree({ kind: "node_rx_sigs", node: nodeName }) ? "selected" : ""
                              }`}
                              style={{ paddingLeft: 34 }}
                              onClick={() => {
                                setSelection({ kind: "node_rx_sigs", node: nodeName });
                                setSortCol("");
                                setSelectedRowKey(null);
                              }}
                              onDoubleClick={() => rxSigs.length > 0 && toggleExpand(rxSigKey)}
                            >
                              {rxSigs.length > 0 ? (
                                <button
                                  className="candb-twist"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    toggleExpand(rxSigKey);
                                  }}
                                >
                                  {expanded[rxSigKey] ? "−" : "+"}
                                </button>
                              ) : (
                                <span className="candb-twist-spacer" />
                              )}
                              <IconSignal dir="rx" />
                              <span className="candb-tree-label">Mapped Rx Signals</span>
                            </div>

                            {expanded[rxSigKey] &&
                              rxSigs.map((r) => (
                                <div
                                  key={`rxsig_${r.key}`}
                                  className={`candb-tree-row ${
                                    isSelectedTree({
                                      kind: "node_rx_sigs",
                                      node: nodeName,
                                      highlightSig: { msgId: r.message.id, sigName: r.signal.name },
                                    })
                                      ? "selected"
                                      : ""
                                  }`}
                                  style={{ paddingLeft: 50 }}
                                  onClick={() => {
                                    setSelection({
                                      kind: "node_rx_sigs",
                                      node: nodeName,
                                      highlightSig: { msgId: r.message.id, sigName: r.signal.name },
                                    });
                                    setSelectedRowKey(r.key);
                                  }}
                                >
                                  <span className="candb-twist-spacer" />
                                  <IconSignal />
                                  <span className="candb-tree-label">{r.signal.name}</span>
                                </div>
                              ))}
                          </div>
                        )}
                      </div>
                    );
                  })}

                {/* 4. Messages */}
                <div
                  className={`candb-tree-row ${isSelectedTree({ kind: "messages" }) ? "selected" : ""}`}
                  style={{ paddingLeft: 4 }}
                  onClick={() => {
                    setSelection({ kind: "messages" });
                    setSortCol("");
                    setSelectedRowKey(null);
                  }}
                  onDoubleClick={() => data.messages.length > 0 && toggleExpand("messages")}
                >
                  {data.messages.length > 0 ? (
                    <button
                      className="candb-twist"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleExpand("messages");
                      }}
                    >
                      {expanded["messages"] ? "−" : "+"}
                    </button>
                  ) : (
                    <span className="candb-twist-spacer" />
                  )}
                  <IconMessage />
                  <span className="candb-tree-label">Messages</span>
                </div>

                {expanded["messages"] &&
                  data.messages.map((m) => (
                    <div
                      key={`allmsg_${m.id}`}
                      className={`candb-tree-row ${isSelectedTree({ kind: "message", msgId: m.id }) ? "selected" : ""}`}
                      style={{ paddingLeft: 20 }}
                      onClick={() => {
                        setSelection({ kind: "message", msgId: m.id });
                        setSortCol("");
                        setSelectedRowKey(null);
                      }}
                      title={`${m.name} (${formatCanId(m.id, m.is_extended, hexMode)})`}
                    >
                      <span className="candb-twist-spacer" />
                      <IconMessage isFd={m.is_fd} />
                      <span className="candb-tree-label">
                        {m.name} ({formatCanId(m.id, m.is_extended, hexMode)})
                      </span>
                    </div>
                  ))}

                {/* 5. Signals */}
                <div
                  className={`candb-tree-row ${isSelectedTree({ kind: "signals" }) ? "selected" : ""}`}
                  style={{ paddingLeft: 4 }}
                  onClick={() => {
                    setSelection({ kind: "signals" });
                    setSortCol("");
                    setSelectedRowKey(null);
                  }}
                >
                  <span className="candb-twist-spacer" />
                  <IconWaveSimple />
                  <span className="candb-tree-label">Signals</span>
                </div>
              </div>
            ) : null}
          </aside>

          {/* Resizable Vertical Splitter */}
          <div className="candb-splitter-v" onMouseDown={startResizeTree} />

          {/* Right Detail Area (Table + Optional Bottom Bit Layout / Inspector) */}
          <div className="candb-right-col">
            <div
              ref={tablePaneRef}
              className="candb-table-pane"
              onScroll={(ev) => {
                const el = ev.currentTarget;
                if (tableScrollRafRef.current === null) {
                  tableScrollRafRef.current = requestAnimationFrame(() => {
                    tableScrollRafRef.current = null;
                    setTableScrollTop(el.scrollTop);
                  });
                }
              }}
            >
              {activeView.kind === "signals" && (
                <table className="candb-table">
                  <thead>
                    <tr>
                      {renderColHeader("name", "Name")}
                      {renderColHeader("message", "Message")}
                      {renderColHeader("mux", "Multiplexing/Group")}
                      {renderColHeader("startbit", "Startbit")}
                      {renderColHeader("length", "Length [Bit]")}
                      {renderColHeader("byte_order", "Byte Order")}
                      {renderColHeader("value_type", "Value Type")}
                      {renderColHeader("initial_value", "Initial Value")}
                      {renderColHeader("factor", "Factor")}
                      {renderColHeader("offset", "Offset")}
                      {renderColHeader("min", "Minimum")}
                      {renderColHeader("max", "Maximum")}
                      {renderColHeader("unit", "Unit")}
                      {renderColHeader("value_table", "Value Table", false)}
                      {renderColHeader("receivers", "Receivers", false)}
                      {renderColHeader("comment", "Comment", false)}
                    </tr>
                  </thead>
                  <tbody>
                    {sortedSignalRows.length === 0 ? (
                      <tr>
                        <td colSpan={16} className="candb-empty-cell">
                          {q ? (
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                              <span>当前视图下未找到匹配 "{search}" 的信号</span>
                              {selection?.kind !== "signals" && (
                                <button
                                  className="btn btn-sm"
                                  onClick={() => setSelection({ kind: "signals" })}
                                >
                                  在全部 Signals 中查找
                                </button>
                              )}
                            </span>
                          ) : (
                            "当前节点下暂无信号"
                          )}
                        </td>
                      </tr>
                    ) : (
                      <>
                        {sigTopPad > 0 && (
                          <tr aria-hidden="true" style={{ height: sigTopPad }}>
                            <td colSpan={16} style={{ padding: 0, border: 0 }} />
                          </tr>
                        )}
                        {visibleSignalRows.map((row) => {
                          const s = row.signal;
                          const isSel = selectedRowKey === row.key;
                          return (
                            <tr
                              key={row.key}
                              className={isSel ? "selected" : undefined}
                              onClick={() => setSelectedRowKey(row.key)}
                              onDoubleClick={() => setShowInspector(true)}
                            >
                              <td className="candb-name-cell" title={s.name}>
                                <IconSignal />
                                <span>{s.name}</span>
                              </td>
                              <td title={row.message.name}>{row.message.name}</td>
                              <td>{s.multiplexer_label}</td>
                              <td className="candb-num">{s.start_bit}</td>
                              <td className="candb-num candb-blue">{s.length}</td>
                              <td className="candb-blue">{formatByteOrder(s.byte_order)}</td>
                              <td className="candb-blue">{formatValueType(s.value_type)}</td>
                              <td className="candb-num candb-blue">{formatNum(s.initial_value)}</td>
                              <td className="candb-num candb-blue">{formatNum(s.factor)}</td>
                              <td className="candb-num candb-blue">{formatNum(s.offset)}</td>
                              <td className="candb-num candb-blue">{formatNum(s.min)}</td>
                              <td className="candb-num candb-blue">{formatNum(s.max)}</td>
                              <td>{s.unit}</td>
                              <td title={formatValueTableSummary(s.value_table)}>
                                {formatValueTableSummary(s.value_table)}
                              </td>
                              <td title={s.receivers.join(", ")}>
                                {s.receivers.filter((r) => r !== "Vector__XXX").join(", ")}
                              </td>
                              <td title={s.comment}>{s.comment}</td>
                            </tr>
                          );
                        })}
                        {sigBottomPad > 0 && (
                          <tr aria-hidden="true" style={{ height: sigBottomPad }}>
                            <td colSpan={16} style={{ padding: 0, border: 0 }} />
                          </tr>
                        )}
                      </>
                    )}
                  </tbody>
                </table>
              )}

              {activeView.kind === "messages" && (
                <table className="candb-table">
                  <thead>
                    <tr>
                      {renderColHeader("msg_name", "Name")}
                      {renderColHeader("msg_id", "ID")}
                      {activeView.showDir && renderColHeader("msg_dir", "Dir", false)}
                      {renderColHeader("msg_type", "Type", false)}
                      {renderColHeader("msg_dlc", "Length [Byte]")}
                      {renderColHeader("msg_tx", "Transmitter")}
                      {renderColHeader("msg_cycle", "Cycle Time [ms]")}
                      {renderColHeader("msg_sendtype", "Send Type", false)}
                      {renderColHeader("msg_sigs", "Signals")}
                      {renderColHeader("comment", "Comment", false)}
                    </tr>
                  </thead>
                  <tbody>
                    {sortedMessageRows.length === 0 ? (
                      <tr>
                        <td colSpan={activeView.showDir ? 10 : 9} className="candb-empty-cell">
                          {q ? "未找到匹配的报文" : "暂无报文"}
                        </td>
                      </tr>
                    ) : (
                      sortedMessageRows.map(({ msg: m, dir }) => {
                        const rowKey = `${m.id}:${dir ?? "all"}`;
                        const isSel = selectedRowKey === rowKey;
                        return (
                          <tr
                            key={rowKey}
                            className={isSel ? "selected" : undefined}
                            onClick={() => setSelectedRowKey(rowKey)}
                            onDoubleClick={() => {
                              if (activeView.nodeContext && dir === "Tx") {
                                setExpanded((p) => ({
                                  ...p,
                                  network_nodes: true,
                                  [`node:${activeView.nodeContext}`]: true,
                                  [`node_tx:${activeView.nodeContext}`]: true,
                                }));
                                setSelection({
                                  kind: "node_tx_msg",
                                  node: activeView.nodeContext,
                                  msgId: m.id,
                                });
                              } else if (activeView.nodeContext && dir === "Rx") {
                                setExpanded((p) => ({
                                  ...p,
                                  network_nodes: true,
                                  [`node:${activeView.nodeContext}`]: true,
                                  [`node_rx:${activeView.nodeContext}`]: true,
                                }));
                                setSelection({
                                  kind: "node_rx_msg",
                                  node: activeView.nodeContext,
                                  msgId: m.id,
                                });
                              } else {
                                setExpanded((p) => ({ ...p, messages: true }));
                                setSelection({ kind: "message", msgId: m.id });
                              }
                              setSortCol("");
                              setSelectedRowKey(null);
                            }}
                          >
                            <td className="candb-name-cell" title={m.name}>
                              <IconMessage isFd={m.is_fd} />
                              <span>{m.name}</span>
                            </td>
                            <td className="candb-mono candb-blue">
                              {formatCanId(m.id, m.is_extended, hexMode)}
                            </td>
                            {activeView.showDir && (
                              <td className={dir === "Tx" ? "candb-blue" : ""}>{dir}</td>
                            )}
                            <td className="candb-blue">{formatFrameType(m)}</td>
                            <td className="candb-num candb-blue">{m.dlc}</td>
                            <td>{m.transmitter}</td>
                            <td className="candb-num candb-blue">
                              {m.cycle_time_ms != null ? m.cycle_time_ms : "-"}
                            </td>
                            <td className="candb-blue">{m.send_type ?? "-"}</td>
                            <td className="candb-num candb-blue">{m.signals.length}</td>
                            <td title={m.comment}>{m.comment}</td>
                          </tr>
                        );
                      })
                    )}
                  </tbody>
                </table>
              )}

              {activeView.kind === "nodes" && (
                <table className="candb-table">
                  <thead>
                    <tr>
                      {renderColHeader("name", "Name", false)}
                      {renderColHeader("msg_sigs", "Tx Messages", false)}
                      {renderColHeader("msg_dlc", "Rx Messages", false)}
                      {renderColHeader("startbit", "Tx Signals", false)}
                      {renderColHeader("length", "Rx Signals", false)}
                      {renderColHeader("comment", "Comment", false)}
                    </tr>
                  </thead>
                  <tbody>
                    {activeView.rows.length === 0 ? (
                      <tr>
                        <td colSpan={6} className="candb-empty-cell">
                          暂无网络节点定义 (BU_)
                        </td>
                      </tr>
                    ) : (
                      activeView.rows.map((row) => (
                        <tr
                          key={row.name}
                          className={selectedRowKey === row.name ? "selected" : undefined}
                          onClick={() => setSelectedRowKey(row.name)}
                          onDoubleClick={() => {
                            setExpanded((p) => ({
                              ...p,
                              network_nodes: true,
                              [`node:${row.name}`]: true,
                              [`node_tx:${row.name}`]: true,
                            }));
                            setSelection({ kind: "node", node: row.name });
                            setSelectedRowKey(null);
                          }}
                        >
                          <td className="candb-name-cell">
                            <IconNode />
                            <span>{row.name}</span>
                          </td>
                          <td className="candb-num candb-blue">{row.txMsgs}</td>
                          <td className="candb-num candb-blue">{row.rxMsgs}</td>
                          <td className="candb-num candb-blue">{row.txSigs}</td>
                          <td className="candb-num candb-blue">{row.rxSigs}</td>
                          <td title={row.comment}>{row.comment}</td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              )}

              {activeView.kind === "networks" && data && (
                <table className="candb-table">
                  <thead>
                    <tr>
                      <th style={{ width: 200 }}>Attribute</th>
                      <th>Value</th>
                    </tr>
                  </thead>
                  <tbody>
                    <tr>
                      <td>Database File</td>
                      <td className="candb-blue">{data.file_name}</td>
                    </tr>
                    <tr>
                      <td>Resolved Path</td>
                      <td className="candb-mono">{data.resolved_path || "-"}</td>
                    </tr>
                    <tr>
                      <td>CAN Bus</td>
                      <td>{data.bus_name || "-"}</td>
                    </tr>
                    <tr>
                      <td>Protocol / BusType</td>
                      <td className="candb-blue">{data.bus_type || (data.messages.some((m) => m.is_fd) ? "CAN FD" : "CAN")}</td>
                    </tr>
                    <tr>
                      <td>Version</td>
                      <td className="candb-blue">{data.version || "-"}</td>
                    </tr>
                    <tr>
                      <td>Baudrate</td>
                      <td className="candb-blue">{data.baudrate ? `${data.baudrate} bps` : "-"}</td>
                    </tr>
                    <tr>
                      <td>Network Nodes</td>
                      <td className="candb-blue">{model.nodes.length}</td>
                    </tr>
                    <tr>
                      <td>Messages</td>
                      <td className="candb-blue">{data.messages.length}</td>
                    </tr>
                    <tr>
                      <td>Signals</td>
                      <td className="candb-blue">{model.allSignals.length}</td>
                    </tr>
                    <tr>
                      <td>Comment</td>
                      <td>{data.comment || "-"}</td>
                    </tr>
                  </tbody>
                </table>
              )}
            </div>

            {/* Optional Bottom Drawer: Message Bit Layout & Signal Value Table Inspector */}
            {showBottomDrawer && (
              <>
                <div className="candb-splitter-h" onMouseDown={startResizeBottom} />
                <div className="candb-bottom-drawer" style={{ height: bottomHeight }}>
                  {showBitLayout && (
                    <div className="candb-drawer-section" style={{ flex: showInspector ? 1.35 : 1 }}>
                      <div className="candb-drawer-hdr">
                        <span>
                          <Grid3X3 size={12} /> Message Bit Layout
                          {layoutMessage
                            ? ` — ${layoutMessage.name} (${formatCanId(
                                layoutMessage.id,
                                layoutMessage.is_extended,
                                hexMode
                              )}, ${layoutMessage.dlc} Bytes)`
                            : ""}
                        </span>
                        <button
                          className="candb-drawer-close"
                          onClick={() => setShowBitLayout(false)}
                          title="关闭位布局视图"
                        >
                          <X size={12} />
                        </button>
                      </div>
                      <div className="candb-drawer-body">
                        {layoutMessage ? (
                          <MessageBitLayout
                            message={layoutMessage}
                            selectedSigName={selectedSignalRow?.signal.name ?? null}
                            onSelectSignal={(sigName) => {
                              setSelectedRowKey(`${layoutMessage.id}:${sigName}`);
                            }}
                          />
                        ) : (
                          <div className="candb-muted-pad">
                            请选择一条报文或信号以查看其 CAN / CAN-FD 字节位布局矩阵。
                          </div>
                        )}
                      </div>
                    </div>
                  )}

                  {showInspector && (
                    <div className="candb-drawer-section" style={{ flex: 1 }}>
                      <div className="candb-drawer-hdr">
                        <span>
                          <Info size={12} /> Signal Details & Value Table
                          {selectedSignalRow ? ` — ${selectedSignalRow.signal.name}` : ""}
                        </span>
                        <button
                          className="candb-drawer-close"
                          onClick={() => setShowInspector(false)}
                          title="关闭详情面板"
                        >
                          <X size={12} />
                        </button>
                      </div>
                      <div className="candb-drawer-body">
                        {selectedSignalRow ? (
                          <SignalDetailInspector row={selectedSignalRow} hexMode={hexMode} />
                        ) : (
                          <div className="candb-muted-pad">请选择一条信号以查看值表 (VAL_) 与详细注释。</div>
                        )}
                      </div>
                    </div>
                  )}
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {/* Classic Vector CANdb++ Two-Line Bottom Status Bar */}
      <div className="candb-context-bar">{activeView.statusPath}</div>
      <div className="candb-statusbar">
        <span className="candb-status-left">{loading ? "Loading..." : "Ready"}</span>
        <div className="candb-status-right">
          <span className="candb-status-cell">{itemCountText}</span>
          <span className="candb-status-cell">{hexMode ? "HEX" : "DEC"}</span>
          <span className="candb-status-cell">NUM</span>
        </div>
      </div>
    </div>
  );
};

// --- Subcomponents: Message Bit Layout & Signal Value Table Inspector ---

const MessageBitLayout: React.FC<{
  message: DbcDetailMessage;
  selectedSigName: string | null;
  onSelectSignal: (sigName: string) => void;
}> = ({ message, selectedSigName, onSelectSignal }) => {
  const dlc = Math.max(1, Math.min(64, message.dlc || 8));

  const grid = useMemo(() => {
    const cells: Array<
      Array<{
        sigName: string;
        colorIdx: number;
        isMsb: boolean;
        isLsb: boolean;
      } | null>
    > = Array.from({ length: dlc }, () => Array.from({ length: 8 }, () => null));

    message.signals.forEach((sig, idx) => {
      const bits = computeSignalBits(sig, dlc);
      for (const b of bits) {
        if (b.byte >= 0 && b.byte < dlc && b.bit >= 0 && b.bit < 8) {
          cells[b.byte][b.bit] = {
            sigName: sig.name,
            colorIdx: idx % BIT_COLORS.length,
            isMsb: b.isMsb,
            isLsb: b.isLsb,
          };
        }
      }
    });
    return cells;
  }, [message, dlc]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <table className="candb-bit-table">
        <thead>
          <tr>
            <th style={{ width: 58 }}>Byte \ Bit</th>
            {[7, 6, 5, 4, 3, 2, 1, 0].map((b) => (
              <th key={b}>Bit {b}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {grid.map((row, byteIdx) => (
            <tr key={byteIdx}>
              <td className="candb-bit-byte">Byte {byteIdx}</td>
              {[7, 6, 5, 4, 3, 2, 1, 0].map((bitInByte) => {
                const cell = row[bitInByte];
                const absBit = byteIdx * 8 + bitInByte;
                const isActive = cell && cell.sigName === selectedSigName;
                return (
                  <td
                    key={bitInByte}
                    className={`candb-bit-cell ${isActive ? "active" : ""}`}
                    style={
                      cell
                        ? {
                            background: BIT_COLORS[cell.colorIdx],
                            borderColor: isActive ? "#0033bb" : BIT_BORDERS[cell.colorIdx],
                          }
                        : undefined
                    }
                    title={
                      cell
                        ? `${cell.sigName} | Byte ${byteIdx}, Bit ${bitInByte} (abs ${absBit})${
                            cell.isMsb ? " [MSB]" : ""
                          }${cell.isLsb ? " [LSB]" : ""}`
                        : `Unused | Byte ${byteIdx}, Bit ${bitInByte} (abs ${absBit})`
                    }
                    onClick={() => cell && onSelectSignal(cell.sigName)}
                  >
                    <span className="candb-bit-idx">{absBit}</span>
                    {cell && (
                      <span className="candb-bit-sig">
                        {cell.isMsb && !cell.isLsb
                          ? `M:${cell.sigName}`
                          : cell.isLsb && !cell.isMsb
                          ? `L:${cell.sigName}`
                          : cell.sigName}
                      </span>
                    )}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
};

const SignalDetailInspector: React.FC<{ row: SignalRow; hexMode: boolean }> = ({ row, hexMode }) => {
  const s = row.signal;
  const vtEntries = Object.entries(s.value_table).sort((a, b) => Number(a[0]) - Number(b[0]));

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 11.5 }}>
      <div className="candb-detail-kv">
        <span>
          <b>Message:</b> {row.message.name} ({formatCanId(row.message.id, row.message.is_extended, hexMode)})
        </span>
        <span>
          <b>Bits:</b> {s.start_bit}|{s.length} ({formatByteOrder(s.byte_order)}, {formatValueType(s.value_type)})
        </span>
        <span>
          <b>Scale:</b> y = x · {formatNum(s.factor)} + ({formatNum(s.offset)}) [{formatNum(s.min)} ..{" "}
          {formatNum(s.max)}] {s.unit}
        </span>
        <span>
          <b>Initial:</b> {formatNum(s.initial_value)}
          {s.initial_raw_value != null ? ` (raw: ${formatNum(s.initial_raw_value)})` : ""}
        </span>
      </div>

      {s.comment && (
        <div className="candb-detail-comment">
          <b>Comment:</b> {s.comment}
        </div>
      )}

      {vtEntries.length > 0 ? (
        <table className="candb-table" style={{ border: "1px solid #cbd5e1" }}>
          <thead>
            <tr>
              <th style={{ width: 90 }}>Raw Value</th>
              <th>Description (VAL_)</th>
            </tr>
          </thead>
          <tbody>
            {vtEntries.map(([k, v]) => (
              <tr key={k}>
                <td className="candb-mono candb-blue">
                  {hexMode ? `0x${Number(k).toString(16).toUpperCase()} (${k})` : k}
                </td>
                <td>{v}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div style={{ color: "#64748b", fontSize: 11 }}>该信号未定义值表 (VAL_)。</div>
      )}
    </div>
  );
};

function computeAllNodes(data: DbcDetailResponse): string[] {
  const ordered: string[] = [];
  const seen = new Set<string>();
  const add = (n: string) => {
    const t = n.trim();
    if (!t || t === "Vector__XXX" || seen.has(t)) return;
    seen.add(t);
    ordered.push(t);
  };
  for (const n of data.nodes) add(n);
  for (const m of data.messages) {
    add(m.transmitter);
    for (const t of m.transmitters ?? []) add(t);
    for (const s of m.signals) {
      for (const r of s.receivers) add(r);
    }
  }
  return ordered;
}

function matchSignalFilter(
  sig: DbcDetailSignal,
  msg: DbcDetailMessage,
  q: string,
  hexMode: boolean
): boolean {
  if (!q) return true;
  return matchesWildcardTargets(
    [
      sig.name,
      msg.name,
      `${msg.name}.${sig.name}`,
      msg.id_hex,
      String(msg.id),
      formatCanId(msg.id, msg.is_extended, hexMode),
      sig.unit,
      sig.comment,
      ...sig.receivers,
      ...Object.values(sig.value_table),
    ],
    q
  );
}
