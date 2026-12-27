import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Activity,
  Crosshair,
  GripVertical,
  Layers,
  Lock,
  Maximize2,
  Pause,
  Play,
  Plus,
  RotateCcw,
  Rows3,
  SlidersHorizontal,
  Table2,
  Trash2,
  Variable,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { api } from "../../api/client";
import type {
  A2lSymbolSummary,
  CharacteristicValue,
  DaqEventChannel,
  ScopePoint,
  ScopeSeriesWindow,
  XcpAcquisitionMode,
  XcpLiveValue,
  XcpSubWindowConfig,
  XcpSysVarBinding,
  XcpWindowItem,
} from "../../types/canx";
import "./xcpPanelOverrides.css";

export const XCP_SCOPE_PALETTE = [
  "#38bdf8",
  "#4ade80",
  "#f87171",
  "#facc15",
  "#c084fc",
  "#fb923c",
  "#2dd4bf",
  "#f472b6",
  "#a3e635",
  "#60a5fa",
];

function formatNum(v: number): string {
  if (!Number.isFinite(v)) return "—";
  if (Math.abs(v) >= 10000) return v.toFixed(1);
  if (Math.abs(v) >= 100) return v.toFixed(2);
  return v.toFixed(5);
}

function formatDeltaTimeNoHz(dtSec: number): string {
  if (!Number.isFinite(dtSec)) return "—";
  const sign = dtSec >= 0 ? "+" : "-";
  const abs = Math.abs(dtSec);
  if (abs < 1e-6) return `${sign}0.00 ms`;
  if (abs < 1e-3) return `${sign}${(abs * 1000).toFixed(3)} ms`;
  if (abs < 1.0) return `${sign}${(abs * 1000).toFixed(2)} ms (${sign}${abs.toFixed(4)} s)`;
  return `${sign}${abs.toFixed(4)} s`;
}

const POLLING_PERIOD_OPTIONS = [10, 20, 50, 100, 200, 500, 1000, 2000];
const MEASURE_PRESCALER_OPTIONS = [1, 2, 4, 8, 16, 32];

function formatEventLabel(ev: DaqEventChannel): string {
  const period =
    ev.period_ms >= 1
      ? `${Number(ev.period_ms.toFixed(2))}ms`
      : `${Math.round(ev.period_ms * 1000)}µs`;
  const tag = ev.short_name || ev.name || `Ev${ev.channel}`;
  return `Ch${ev.channel} · ${tag} (${period})`;
}

// =========================================================================
// 1. Measure Window (ETAS INCA compact dense table + DAQ/Polling + Portal Context Menu)
// =========================================================================

interface MeasureWindowBodyProps {
  win: XcpSubWindowConfig;
  liveMap: Record<string, XcpLiveValue>;
  symbolMeta: Record<string, A2lSymbolSummary>;
  bindings: XcpSysVarBinding[];
  scopeWindows: XcpSubWindowConfig[];
  daqEvents: DaqEventChannel[];
  defaultAcqMode: XcpAcquisitionMode;
  defaultEventChannel: number;
  defaultPollingMs: number;
  onAddSymbolsClick: () => void;
  onRemoveItem: (symbol: string) => void;
  onUpdateItem: (symbol: string, patch: Partial<XcpWindowItem>) => void;
  onBatchUpdateItems: (patch: Partial<XcpWindowItem>) => void;
  onSendToScope: (symbol: string, targetScopeId?: string) => void;
  onToggleSysVar: (symbol: string, kind: "measurement" | "characteristic", existing?: XcpSysVarBinding) => void;
}

interface MeasureCtxMenuState {
  x: number;
  y: number;
  symbol: string | null;
}

export const MeasureWindowBody: React.FC<MeasureWindowBodyProps> = React.memo(({
  win,
  liveMap,
  symbolMeta,
  bindings,
  scopeWindows,
  daqEvents,
  defaultAcqMode,
  defaultEventChannel,
  defaultPollingMs,
  onAddSymbolsClick,
  onRemoveItem,
  onUpdateItem,
  onBatchUpdateItems,
  onSendToScope,
  onToggleSysVar,
}) => {
  const [selectedSym, setSelectedSym] = useState<string | null>(null);
  const [batchMode, setBatchMode] = useState<XcpAcquisitionMode>(defaultAcqMode);
  const [batchEvent, setBatchEvent] = useState<number>(
    daqEvents[0]?.channel ?? defaultEventChannel
  );
  const [batchPollMs, setBatchPollMs] = useState<number>(defaultPollingMs || 50);
  const [ctxMenu, setCtxMenu] = useState<MeasureCtxMenuState | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const ctxMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (selectedSym && !win.items.some((i) => i.symbol === selectedSym)) {
      setSelectedSym(win.items[0]?.symbol ?? null);
    }
  }, [win.items, selectedSym]);

  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    const onDown = (e: MouseEvent) => {
      if (ctxMenuRef.current && ctxMenuRef.current.contains(e.target as Node)) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("blur", close);
    };
  }, [ctxMenu]);

  const eventOptions = useMemo(() => {
    if (daqEvents.length > 0) return daqEvents;
    return [0, 1, 2, 3, 4].map((ch) => ({
      channel: ch,
      name: `Event_${ch}`,
      short_name: `Ev${ch}`,
      time_cycle: 10,
      time_unit: 6,
      max_daq_list: 1,
      period_ms: 0,
    }));
  }, [daqEvents]);

  const focusContainerIfNotInput = (target: EventTarget | null) => {
    const el = target as HTMLElement | null;
    if (el && el.closest("input, select, textarea, button")) return;
    bodyRef.current?.focus({ preventScroll: true });
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const targetEl = e.target as HTMLElement | null;
    if (targetEl && (targetEl.tagName === "INPUT" || targetEl.tagName === "SELECT" || targetEl.tagName === "TEXTAREA")) {
      return;
    }
    if (e.key === "Insert") {
      e.preventDefault();
      e.stopPropagation();
      setCtxMenu(null);
      onAddSymbolsClick();
      return;
    }
    if (e.key === "Delete" && selectedSym && win.items.some((i) => i.symbol === selectedSym)) {
      e.preventDefault();
      e.stopPropagation();
      const idx = win.items.findIndex((i) => i.symbol === selectedSym);
      const nextSym = win.items[idx + 1]?.symbol ?? win.items[idx - 1]?.symbol ?? null;
      onRemoveItem(selectedSym);
      setSelectedSym(nextSym);
    }
  };

  const openContextMenu = (e: React.MouseEvent, symbol: string | null) => {
    e.preventDefault();
    e.stopPropagation();
    focusContainerIfNotInput(e.target);
    if (symbol) setSelectedSym(symbol);
    const estW = 246;
    const estH = symbol ? 295 : 52;
    const x = Math.max(6, Math.min(e.clientX, window.innerWidth - estW - 8));
    const y = Math.max(6, Math.min(e.clientY, window.innerHeight - estH - 8));
    setCtxMenu({ x, y, symbol });
  };

  const ctxItem = ctxMenu?.symbol ? win.items.find((i) => i.symbol === ctxMenu.symbol) : undefined;
  const ctxMeta = ctxItem ? symbolMeta[ctxItem.symbol] : undefined;
  const ctxBound = ctxItem ? bindings.find((b) => b.symbol_name === ctxItem.symbol) : undefined;
  const ctxEffMode: XcpAcquisitionMode = ctxItem?.acq_mode ?? defaultAcqMode;
  const ctxEffPresc = ctxItem?.prescaler ?? 1;

  return (
    <div
      ref={bodyRef}
      tabIndex={0}
      className="xcp-mdi-body xcp-measure-body"
      onMouseDown={(e) => focusContainerIfNotInput(e.target)}
      onKeyDown={handleKeyDown}
      onContextMenu={(e) => openContextMenu(e, null)}
    >
      {win.items.length > 0 && (
        <div className="xcp-meas-batch-bar">
          <span style={{ color: "#475569", fontWeight: 600 }}>整窗采样:</span>
          <select
            className="xcp-cell-select"
            value={batchMode}
            onChange={(e) => setBatchMode(e.target.value as XcpAcquisitionMode)}
          >
            <option value="auto">Auto</option>
            <option value="daq">DAQ</option>
            <option value="polling">Polling</option>
          </select>
          {batchMode === "polling" ? (
            <select
              className="xcp-cell-select mono"
              value={batchPollMs}
              onChange={(e) => setBatchPollMs(Number(e.target.value))}
            >
              {POLLING_PERIOD_OPTIONS.map((ms) => (
                <option key={ms} value={ms}>
                  {ms} ms
                </option>
              ))}
            </select>
          ) : (
            <select
              className="xcp-cell-select mono"
              value={batchEvent}
              onChange={(e) => setBatchEvent(Number(e.target.value))}
            >
              {eventOptions.map((ev) => (
                <option key={ev.channel} value={ev.channel}>
                  {ev.period_ms > 0 ? formatEventLabel(ev) : `Event ${ev.channel}`}
                </option>
              ))}
            </select>
          )}
          <button
            className="btn btn-xs"
            onClick={() =>
              onBatchUpdateItems(
                batchMode === "polling"
                  ? { acq_mode: "polling", polling_period_ms: batchPollMs }
                  : { acq_mode: batchMode, event_channel: batchEvent }
              )
            }
          >
            应用整窗
          </button>
        </div>
      )}

      {win.items.length === 0 ? (
        <div className="xcp-empty-subwin">
          <span>暂无观测量 — 右键菜单或按 Insert 添加</span>
          <button className="btn btn-sm btn-primary" onClick={onAddSymbolsClick}>
            <Plus size={11} /> 添加观测量
          </button>
        </div>
      ) : (
        <table className="xcp-inca-table">
          <tbody>
            {win.items.map((item) => {
              const lv = liveMap[item.symbol];
              const meta = symbolMeta[item.symbol];
              const bound = bindings.find((b) => b.symbol_name === item.symbol);
              const valStr = lv
                ? lv.text
                  ? lv.text
                  : formatNum(lv.physical)
                : "—";
              const unitStr = lv?.unit || meta?.unit || "-";
              const isSelected = selectedSym === item.symbol;
              const effMode: XcpAcquisitionMode = item.acq_mode ?? defaultAcqMode;
              const effEvent =
                item.event_channel ?? meta?.default_event_channel ?? defaultEventChannel;
              const effPresc = item.prescaler ?? 1;
              const effPoll = item.polling_period_ms ?? defaultPollingMs;

              return (
                <tr
                  key={item.symbol}
                  className={isSelected ? "xcp-row-selected" : ""}
                  draggable
                  onDragStart={(e) => {
                    e.dataTransfer.setData("application/x-canx-xcp-symbol", item.symbol);
                    e.dataTransfer.setData("text/plain", item.symbol);
                    e.dataTransfer.effectAllowed = "copy";
                  }}
                  onClick={() => {
                    setSelectedSym(item.symbol);
                    bodyRef.current?.focus({ preventScroll: true });
                  }}
                  onContextMenu={(e) => openContextMenu(e, item.symbol)}
                  title="可拖动此行到 YT 示波器（保留原变量），或右键打开操作菜单"
                >
                  <td className="xcp-drag-cell">
                    <GripVertical size={11} color="#64748b" />
                  </td>
                  <td className="xcp-name-cell mono" title={item.symbol}>
                    {item.symbol}
                    {bound && (
                      <span className="xcp-sv-pill" title={`已绑定系统变量: ${bound.sysvar_name}`}>
                        SV
                      </span>
                    )}
                    {effMode !== "polling" && effPresc > 1 && (
                      <span className="xcp-presc-badge" title={`DAQ 分频倍率 ×${effPresc}`}>
                        ×{effPresc}
                      </span>
                    )}
                  </td>
                  <td className="xcp-val-cell mono">{valStr}</td>
                  <td className="xcp-unit-cell mono">[{unitStr}]</td>

                  {/* Per-Measurement Sampling Mode (Auto / DAQ / Polling) */}
                  <td className="xcp-rate-cell" onClick={(e) => e.stopPropagation()}>
                    <select
                      className="xcp-cell-select"
                      value={item.acq_mode ?? "auto"}
                      title="更改该观测量的采样方式（Auto / DAQ / Polling）"
                      onChange={(e) => {
                        const mode = e.target.value as XcpAcquisitionMode;
                        onUpdateItem(item.symbol, { acq_mode: mode });
                      }}
                    >
                      <option value="auto">Auto</option>
                      <option value="daq">DAQ</option>
                      <option value="polling">Polling</option>
                    </select>
                  </td>

                  {/* Per-Measurement Sampling Rate (DAQ Event OR Polling Period ms; prescaler managed via context menu) */}
                  <td className="xcp-rate-cell" onClick={(e) => e.stopPropagation()}>
                    {effMode === "polling" ? (
                      <div style={{ display: "inline-flex", alignItems: "center", gap: 2 }}>
                        <select
                          className="xcp-cell-select mono"
                          style={{ width: 68 }}
                          value={POLLING_PERIOD_OPTIONS.includes(effPoll) ? effPoll : -1}
                          title="Polling 采样周期 (ms)"
                          onChange={(e) => {
                            const v = Number(e.target.value);
                            if (v > 0) onUpdateItem(item.symbol, { polling_period_ms: v });
                          }}
                        >
                          {POLLING_PERIOD_OPTIONS.map((ms) => (
                            <option key={ms} value={ms}>
                              {ms}ms
                            </option>
                          ))}
                          {!POLLING_PERIOD_OPTIONS.includes(effPoll) && (
                            <option value={-1}>{effPoll}ms</option>
                          )}
                        </select>
                        <input
                          className="xcp-cell-num mono"
                          type="number"
                          min={10}
                          max={60000}
                          step={10}
                          value={effPoll}
                          title="自定义 Polling 采样周期 (ms)"
                          onChange={(e) => {
                            const v = Math.max(10, Number(e.target.value) || 50);
                            onUpdateItem(item.symbol, { polling_period_ms: v });
                          }}
                        />
                      </div>
                    ) : (
                      <select
                        className="xcp-cell-select mono"
                        style={{ maxWidth: 145 }}
                        value={effEvent}
                        title="DAQ Event Channel 采样周期"
                        onChange={(e) =>
                          onUpdateItem(item.symbol, {
                            event_channel: Number(e.target.value),
                          })
                        }
                      >
                        {eventOptions.map((ev) => (
                          <option key={ev.channel} value={ev.channel}>
                            {ev.period_ms > 0 ? formatEventLabel(ev) : `Ev${ev.channel}`}
                          </option>
                        ))}
                        {!eventOptions.some((ev) => ev.channel === effEvent) && (
                          <option value={effEvent}>Ev{effEvent}</option>
                        )}
                      </select>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}

      {win.items.length > 0 && (
        <div className="xcp-measure-footer-hint">
          <span>Insert 添加 · Delete 移除 · 右键操作菜单 · 拖拽到示波器(保留原项)</span>
          <span className="mono">{win.items.length} 项</span>
        </div>
      )}

      {ctxMenu &&
        createPortal(
          <div
            ref={ctxMenuRef}
            className="xcp-ctx-menu"
            style={{ left: ctxMenu.x, top: ctxMenu.y }}
            onContextMenu={(e) => e.preventDefault()}
          >
            {ctxItem && (
              <div className="xcp-ctx-hdr" title={ctxItem.symbol}>
                {ctxItem.symbol} {ctxMeta?.unit ? `[${ctxMeta.unit}]` : ""}
              </div>
            )}

            <button
              className="xcp-ctx-item"
              onClick={() => {
                setCtxMenu(null);
                onAddSymbolsClick();
              }}
            >
              <Plus size={12} />
              <span>添加观测变量...</span>
              <span className="xcp-ctx-shortcut">Insert</span>
            </button>

            {ctxItem && (
              <>
                <div className="xcp-ctx-sep" />
                {scopeWindows.length <= 1 ? (
                  <button
                    className="xcp-ctx-item"
                    onClick={() => {
                      const sym = ctxItem.symbol;
                      setCtxMenu(null);
                      onSendToScope(sym, scopeWindows[0]?.id);
                    }}
                  >
                    <Activity size={12} />
                    <span>
                      {scopeWindows[0]
                        ? `发送到示波器 (${scopeWindows[0].title})`
                        : "发送到新示波器"}
                    </span>
                  </button>
                ) : (
                  <>
                    <div className="xcp-ctx-section-label">发送到示波器</div>
                    {scopeWindows.map((sw) => (
                      <button
                        key={sw.id}
                        className="xcp-ctx-item"
                        onClick={() => {
                          const sym = ctxItem.symbol;
                          setCtxMenu(null);
                          onSendToScope(sym, sw.id);
                        }}
                      >
                        <Activity size={12} />
                        <span>{sw.title}</span>
                      </button>
                    ))}
                    <button
                      className="xcp-ctx-item"
                      onClick={() => {
                        const sym = ctxItem.symbol;
                        setCtxMenu(null);
                        onSendToScope(sym);
                      }}
                    >
                      <Plus size={12} />
                      <span>新建示波器窗口</span>
                    </button>
                  </>
                )}

                <button
                  className="xcp-ctx-item"
                  onClick={() => {
                    const sym = ctxItem.symbol;
                    setCtxMenu(null);
                    onToggleSysVar(sym, "measurement", ctxBound);
                  }}
                >
                  <Variable size={12} />
                  <span>
                    {ctxBound
                      ? `解绑系统变量 (${ctxBound.sysvar_name})`
                      : "绑定系统变量"}
                  </span>
                </button>

                {ctxEffMode !== "polling" && (
                  <>
                    <div className="xcp-ctx-sep" />
                    <div className="xcp-ctx-section-label">分频倍率 (Prescaler)</div>
                    <div className="xcp-ctx-presc-row">
                      {MEASURE_PRESCALER_OPTIONS.map((p) => (
                        <button
                          key={p}
                          className={`xcp-ctx-presc-chip ${ctxEffPresc === p ? "active" : ""}`}
                          onClick={() => {
                            const sym = ctxItem.symbol;
                            setCtxMenu(null);
                            onUpdateItem(sym, { prescaler: p });
                          }}
                        >
                          ×{p}
                        </button>
                      ))}
                    </div>
                  </>
                )}

                <div className="xcp-ctx-sep" />
                <button
                  className="xcp-ctx-item danger"
                  onClick={() => {
                    const sym = ctxItem.symbol;
                    setCtxMenu(null);
                    onRemoveItem(sym);
                  }}
                >
                  <Trash2 size={12} />
                  <span>从观测列表移除</span>
                  <span className="xcp-ctx-shortcut">Delete</span>
                </button>
              </>
            )}
          </div>,
          document.body
        )}
    </div>
  );
});

// =========================================================================
// 2. Calibration Window (Scalar / Enum / Slider / VAL_BLK / CURVE / MAP)
// =========================================================================

interface CalibrationWindowBodyProps {
  nodeId: string;
  win: XcpSubWindowConfig;
  symbolMeta: Record<string, A2lSymbolSummary>;
  bindings: XcpSysVarBinding[];
  locked: boolean;
  readOnlyPage: boolean;
  refreshTick: number;
  onAddSymbolsClick: () => void;
  onRemoveItem: (symbol: string) => void;
  onUpdateItem: (symbol: string, patch: Partial<XcpWindowItem>) => void;
  onToggleSysVar: (symbol: string, kind: "measurement" | "characteristic", existing?: XcpSysVarBinding) => void;
  onCalibrateDone: (symbol: string, val: CharacteristicValue) => void;
  onError: (msg: string) => void;
}

export const CalibrationWindowBody: React.FC<CalibrationWindowBodyProps> = React.memo(({
  nodeId,
  win,
  symbolMeta,
  bindings,
  locked,
  readOnlyPage,
  refreshTick,
  onAddSymbolsClick,
  onRemoveItem,
  onUpdateItem,
  onToggleSysVar,
  onCalibrateDone,
  onError,
}) => {
  const [values, setValues] = useState<Record<string, CharacteristicValue>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [editingComplex, setEditingComplex] = useState<{
    symbol: string;
    value: CharacteristicValue;
    unit: string;
  } | null>(null);

  const disabled = locked || readOnlyPage;

  const symbolsKey = useMemo(() => win.items.map((i) => i.symbol).join("|"), [win.items]);

  const reloadAll = useCallback(async () => {
    const syms = win.items.map((i) => i.symbol);
    if (syms.length === 0) return;
    const next: Record<string, CharacteristicValue> = {};
    for (const sym of syms) {
      try {
        next[sym] = await api.xcpReadCharacteristic(nodeId, sym);
      } catch {
        // leave empty if HEX not loaded and ECU disconnected
      }
    }
    setValues((prev) => ({ ...prev, ...next }));
  }, [nodeId, symbolsKey]);

  useEffect(() => {
    reloadAll();
  }, [reloadAll, refreshTick]);

  const commitScalar = async (symbol: string, num: number) => {
    if (disabled) {
      onError(readOnlyPage ? "当前为只读 RP 页，无法标定" : "HEX 与 ECU 数据不一致，标定已锁定");
      return;
    }
    if (!Number.isFinite(num)) return;
    try {
      const updated = await api.xcpWriteCharacteristic(nodeId, symbol, {
        kind: "scalar",
        physical: num,
        raw: num,
        text: null,
      });
      setValues((prev) => ({ ...prev, [symbol]: updated }));
      setDrafts((prev) => {
        const n = { ...prev };
        delete n[symbol];
        return n;
      });
      onCalibrateDone(symbol, updated);
    } catch (e) {
      onError(String(e));
    }
  };

  const commitComplex = async (symbol: string, val: CharacteristicValue) => {
    if (disabled) {
      onError(readOnlyPage ? "当前为只读 RP 页，无法标定" : "HEX 与 ECU 数据不一致，标定已锁定");
      return;
    }
    try {
      const updated = await api.xcpWriteCharacteristic(nodeId, symbol, val);
      setValues((prev) => ({ ...prev, [symbol]: updated }));
      setEditingComplex(null);
      onCalibrateDone(symbol, updated);
    } catch (e) {
      onError(String(e));
    }
  };

  return (
    <div className="xcp-mdi-body xcp-cal-body">
      {disabled && (
        <div className="xcp-cal-locked-strip">
          <Lock size={11} />
          {readOnlyPage ? "RP 只读页模式" : "不一致已锁定标定 — 请在顶栏同步后编辑"}
        </div>
      )}

      {win.items.length === 0 ? (
        <div className="xcp-empty-subwin">
          <span>暂无标定量</span>
          <button className="btn btn-sm btn-primary" onClick={onAddSymbolsClick}>
            <Plus size={11} /> 添加标定量
          </button>
        </div>
      ) : (
        <div className="xcp-cal-list">
          {win.items.map((item) => {
            const meta = symbolMeta[item.symbol];
            const val = values[item.symbol];
            const bound = bindings.find((b) => b.symbol_name === item.symbol);
            const enumOpts = meta?.enum_options;
            const minLim = meta && Number.isFinite(meta.lower_limit) ? meta.lower_limit : 0;
            const maxLim = meta && Number.isFinite(meta.upper_limit) ? meta.upper_limit : 100;
            const isComplex =
              val?.kind === "array" ||
              val?.kind === "curve" ||
              val?.kind === "map" ||
              meta?.char_type === "VAL_BLK" ||
              meta?.char_type === "CURVE" ||
              meta?.char_type === "MAP";

            return (
              <div key={item.symbol} className="xcp-cal-item">
                <div className="xcp-cal-item-row">
                  <span className="xcp-name-cell mono" title={item.symbol}>
                    {item.symbol}
                    {bound && (
                      <span className="xcp-sv-pill" title={`已绑定系统变量: ${bound.sysvar_name}`}>
                        SV
                      </span>
                    )}
                  </span>

                  <div className="xcp-cal-editor-cell">
                    {isComplex ? (
                      <button
                        className="btn btn-xs"
                        onClick={() =>
                          setEditingComplex({
                            symbol: item.symbol,
                            value: val ?? { kind: "array", values: [0] },
                            unit: meta?.unit ?? "",
                          })
                        }
                      >
                        <Table2 size={11} />
                        {val?.kind === "map"
                          ? `MAP ${val.axis_y.length}×${val.axis_x.length}`
                          : val?.kind === "curve"
                          ? `CURVE [${val.values.length}]`
                          : val?.kind === "array"
                          ? `ARRAY [${val.values.length}]`
                          : meta?.char_type ?? "编辑表"}
                      </button>
                    ) : enumOpts && Object.keys(enumOpts).length > 0 ? (
                      <select
                        className="xcp-cal-input"
                        disabled={disabled || meta?.read_only}
                        value={val?.kind === "scalar" ? String(Math.round(val.raw)) : ""}
                        onChange={(e) => commitScalar(item.symbol, Number(e.target.value))}
                      >
                        {Object.entries(enumOpts).map(([k, label]) => (
                          <option key={k} value={k}>
                            {label} ({k})
                          </option>
                        ))}
                      </select>
                    ) : (
                      <input
                        className="xcp-cal-input mono"
                        disabled={disabled || meta?.read_only}
                        value={
                          drafts[item.symbol] !== undefined
                            ? drafts[item.symbol]
                            : val?.kind === "scalar"
                            ? String(Number(val.physical.toFixed(5)))
                            : ""
                        }
                        placeholder="—"
                        onChange={(e) =>
                          setDrafts((prev) => ({ ...prev, [item.symbol]: e.target.value }))
                        }
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            commitScalar(item.symbol, Number(drafts[item.symbol]));
                          }
                        }}
                        onBlur={() => {
                          if (drafts[item.symbol] !== undefined) {
                            commitScalar(item.symbol, Number(drafts[item.symbol]));
                          }
                        }}
                      />
                    )}
                  </div>

                  <span className="xcp-unit-cell mono">[{meta?.unit || "-"}]</span>

                  <div className="xcp-act-cell">
                    {!isComplex && (
                      <button
                        className={`xcp-icon-btn ${item.show_slider ? "active-sv" : ""}`}
                        title="切换范围滑块显示"
                        onClick={() => onUpdateItem(item.symbol, { show_slider: !item.show_slider })}
                      >
                        <SlidersHorizontal size={11} />
                      </button>
                    )}
                    <button
                      className={`xcp-icon-btn ${bound ? "active-sv" : ""}`}
                      title={
                        bound
                          ? `点击删除 XCP 系统变量 (${bound.sysvar_name})`
                          : "将此标定量设为全局系统变量（其他模块可读写）"
                      }
                      onClick={() => onToggleSysVar(item.symbol, "characteristic", bound)}
                    >
                      <Variable size={11} />
                    </button>
                    <button
                      className="xcp-icon-btn danger"
                      title="从窗口移除"
                      onClick={() => onRemoveItem(item.symbol)}
                    >
                      <X size={11} />
                    </button>
                  </div>
                </div>

                {/* Optional INCA-style inline slider (like DSMAUX_xClearTrg_ in IMG_7075) */}
                {!isComplex && item.show_slider && (
                  <div className="xcp-cal-slider-row">
                    <span className="mono">{minLim}</span>
                    <input
                      type="range"
                      disabled={disabled || meta?.read_only}
                      min={minLim}
                      max={maxLim > minLim ? maxLim : minLim + 100}
                      step={(maxLim - minLim) > 10 ? 1 : 0.1}
                      value={val?.kind === "scalar" ? val.physical : minLim}
                      onChange={(e) => commitScalar(item.symbol, Number(e.target.value))}
                      style={{ flex: 1 }}
                    />
                    <span className="mono">{maxLim}</span>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {/* Complex Table Editor Modal for VAL_BLK / CURVE / MAP */}
      {editingComplex && (
        <ComplexCalibrationModal
          symbol={editingComplex.symbol}
          initialValue={editingComplex.value}
          unit={editingComplex.unit}
          disabled={disabled}
          onSave={(v) => commitComplex(editingComplex.symbol, v)}
          onClose={() => setEditingComplex(null)}
        />
      )}
    </div>
  );
});

interface ComplexCalibrationModalProps {
  symbol: string;
  initialValue: CharacteristicValue;
  unit: string;
  disabled: boolean;
  onSave: (val: CharacteristicValue) => void;
  onClose: () => void;
}

const ComplexCalibrationModal: React.FC<ComplexCalibrationModalProps> = ({
  symbol,
  initialValue,
  unit,
  disabled,
  onSave,
  onClose,
}) => {
  const [val, setVal] = useState<CharacteristicValue>(initialValue);

  const mapStats = useMemo(() => {
    if (val.kind !== "map") return { min: 0, max: 1 };
    let mn = Infinity;
    let mx = -Infinity;
    for (const row of val.values) {
      for (const cell of row) {
        if (cell < mn) mn = cell;
        if (cell > mx) mx = cell;
      }
    }
    return { min: Number.isFinite(mn) ? mn : 0, max: Number.isFinite(mx) && mx > mn ? mx : mn + 1 };
  }, [val]);

  const heatBg = (v: number) => {
    const ratio = Math.max(0, Math.min(1, (v - mapStats.min) / (mapStats.max - mapStats.min)));
    const hue = 210 - ratio * 190; // Blue -> Green -> Amber -> Red
    return `hsla(${hue}, 75%, 86%, 0.72)`;
  };

  return createPortal(
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card"
        style={{ width: 780, maxWidth: "94vw", maxHeight: "82vh", display: "flex", flexDirection: "column" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <span className="modal-title mono">
            {symbol} {unit ? `[${unit}]` : ""} —{" "}
            {val.kind === "map" ? "2D MAP 表标定" : val.kind === "curve" ? "1D 曲线标定" : "数组标定"}
          </span>
          <button className="btn btn-xs btn-ghost" onClick={onClose}>
            <X size={14} />
          </button>
        </div>

        <div style={{ flex: 1, overflow: "auto", padding: 12 }}>
          {val.kind === "array" && (
            <table className="data-table mono" style={{ width: "100%", fontSize: 12 }}>
              <thead>
                <tr>
                  <th style={{ width: 64 }}>Index</th>
                  <th>Value {unit ? `[${unit}]` : ""}</th>
                </tr>
              </thead>
              <tbody>
                {val.values.map((v, i) => (
                  <tr key={i}>
                    <td>[{i}]</td>
                    <td>
                      <input
                        className="input mono"
                        disabled={disabled}
                        type="number"
                        step="any"
                        value={v}
                        onChange={(e) => {
                          const next = [...val.values];
                          next[i] = Number(e.target.value);
                          setVal({ ...val, values: next });
                        }}
                      />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          {val.kind === "curve" && (
            <table className="data-table mono" style={{ width: "100%", fontSize: 12 }}>
              <thead>
                <tr>
                  <th style={{ width: 90 }}>Index</th>
                  {val.axis_x.map((_, i) => (
                    <th key={i}>#{i}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                <tr>
                  <td style={{ fontWeight: 600 }}>X {val.axis_x_unit ? `[${val.axis_x_unit}]` : ""}</td>
                  {val.axis_x.map((x, i) => (
                    <td key={i}>
                      <input
                        className="input mono"
                        style={{ width: 78 }}
                        disabled={disabled || !val.axis_x_editable}
                        type="number"
                        step="any"
                        value={x}
                        onChange={(e) => {
                          const nx = [...val.axis_x];
                          nx[i] = Number(e.target.value);
                          setVal({ ...val, axis_x: nx });
                        }}
                      />
                    </td>
                  ))}
                </tr>
                <tr>
                  <td style={{ fontWeight: 600 }}>Y {unit ? `[${unit}]` : ""}</td>
                  {val.values.map((y, i) => (
                    <td key={i}>
                      <input
                        className="input mono"
                        style={{ width: 78 }}
                        disabled={disabled}
                        type="number"
                        step="any"
                        value={y}
                        onChange={(e) => {
                          const nv = [...val.values];
                          nv[i] = Number(e.target.value);
                          setVal({ ...val, values: nv });
                        }}
                      />
                    </td>
                  ))}
                </tr>
              </tbody>
            </table>
          )}

          {val.kind === "map" && (
            <table className="data-table mono" style={{ fontSize: 11.5 }}>
              <thead>
                <tr>
                  <th>
                    Y \ X {val.axis_x_unit ? `[${val.axis_x_unit}]` : ""}
                  </th>
                  {val.axis_x.map((x, xi) => (
                    <th key={xi}>
                      <input
                        className="input mono"
                        style={{ width: 68, fontSize: 11 }}
                        disabled={disabled || !val.axis_x_editable}
                        type="number"
                        step="any"
                        value={x}
                        onChange={(e) => {
                          const nx = [...val.axis_x];
                          nx[xi] = Number(e.target.value);
                          setVal({ ...val, axis_x: nx });
                        }}
                      />
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {val.values.map((row, yi) => (
                  <tr key={yi}>
                    <td style={{ background: "var(--bg-subtle)", fontWeight: 600 }}>
                      <input
                        className="input mono"
                        style={{ width: 68, fontSize: 11 }}
                        disabled={disabled || !val.axis_y_editable}
                        type="number"
                        step="any"
                        value={val.axis_y[yi] ?? yi}
                        onChange={(e) => {
                          const ny = [...val.axis_y];
                          ny[yi] = Number(e.target.value);
                          setVal({ ...val, axis_y: ny });
                        }}
                      />
                    </td>
                    {row.map((cell, xi) => (
                      <td key={xi} style={{ background: heatBg(cell), padding: 2 }}>
                        <input
                          className="input mono"
                          style={{ width: 68, fontSize: 11, background: "transparent", borderColor: "rgba(0,0,0,0.15)" }}
                          disabled={disabled}
                          type="number"
                          step="any"
                          value={cell}
                          onChange={(e) => {
                            const nextRows = val.values.map((r, rIdx) =>
                              rIdx === yi
                                ? r.map((c, cIdx) => (cIdx === xi ? Number(e.target.value) : c))
                                : r
                            );
                            setVal({ ...val, values: nextRows });
                          }}
                        />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>

        <div
          style={{
            display: "flex",
            justifyContent: "flex-end",
            gap: 8,
            padding: "8px 12px",
            borderTop: "1px solid var(--border)",
          }}
        >
          <button className="btn btn-sm" onClick={onClose}>
            取消
          </button>
          <button className="btn btn-sm btn-primary" disabled={disabled} onClick={() => onSave(val)}>
            下发写入 ECU & Working HEX
          </button>
        </div>
      </div>
    </div>,
    document.body
  );
};

// =========================================================================
// 3. YT Oscilloscope Window (ETAS INCA dark multi-channel waveform + axis & cursors)
// =========================================================================

export interface XcpScopeViewPrefs {
  x_zoom_span_sec?: number | null;
  x_end_sec?: number | null;
  auto_y: boolean;
  y_min?: number | null;
  y_max?: number | null;
  per_signal_y?: Record<string, { min: number; max: number }>;
  selected_symbol?: string | null;
  cursors_enabled: boolean;
  c1_t?: number | null;
  c2_t?: number | null;
  active_cursor?: "c1" | "c2";
}

export const DEFAULT_XCP_SCOPE_VIEW_PREFS: XcpScopeViewPrefs = {
  x_zoom_span_sec: null,
  x_end_sec: null,
  auto_y: true,
  y_min: null,
  y_max: null,
  per_signal_y: {},
  selected_symbol: null,
  cursors_enabled: false,
  c1_t: null,
  c2_t: null,
  active_cursor: "c1",
};

interface YtOscilloscopeWindowBodyProps {
  nodeId: string;
  win: XcpSubWindowConfig;
  isMeasuring: boolean;
  liveMap: Record<string, XcpLiveValue>;
  viewPrefs?: XcpScopeViewPrefs;
  onUpdateViewPrefs?: (patch: Partial<XcpScopeViewPrefs>) => void;
  onDropSymbol: (symbol: string) => void;
  onAddSymbolsClick: () => void;
  onRemoveItem: (symbol: string) => void;
  onToggleVisible: (symbol: string) => void;
  onUpdateScopeOptions: (patch: { time_window_sec?: number; layout_mode?: "separate" | "overlay" }) => void;
}

function computeXcpScopeSig(arr: ScopeSeriesWindow[]): string {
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

function computeAutoRange(pts: ScopePoint[], tStart: number, tEnd: number): { min: number; max: number } {
  let yMin = Infinity;
  let yMax = -Infinity;
  for (const p of pts) {
    if (p.t_sec < tStart || p.t_sec > tEnd) continue;
    if (p.value < yMin) yMin = p.value;
    if (p.value > yMax) yMax = p.value;
  }
  if (!Number.isFinite(yMin) && pts.length > 0) {
    for (const p of pts) {
      if (p.value < yMin) yMin = p.value;
      if (p.value > yMax) yMax = p.value;
    }
  }
  if (!Number.isFinite(yMin)) return { min: -1, max: 1 };
  if (Math.abs(yMax - yMin) < 1e-9) {
    const pad = Math.abs(yMin) < 1e-9 ? 1 : Math.max(0.5, Math.abs(yMin) * 0.12);
    return { min: yMin - pad, max: yMax + pad };
  }
  const pad = (yMax - yMin) * 0.1;
  return { min: yMin - pad, max: yMax + pad };
}

function sampleSeriesAtTime(pts: ScopePoint[], tSec: number): number | null {
  if (pts.length === 0) return null;
  if (tSec < pts[0].t_sec) return null;
  if (tSec >= pts[pts.length - 1].t_sec) return pts[pts.length - 1].value;
  let lo = 0;
  let hi = pts.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (pts[mid].t_sec <= tSec) lo = mid;
    else hi = mid;
  }
  const dt = pts[hi].t_sec - pts[lo].t_sec;
  if (dt <= 0) return pts[lo].value;
  const r = (tSec - pts[lo].t_sec) / dt;
  return pts[lo].value + r * (pts[hi].value - pts[lo].value);
}

const SCOPE_PAD_L = 58;
const SCOPE_PAD_R = 10;
const SCOPE_PAD_T = 16;
const SCOPE_PAD_B = 22;

export const YtOscilloscopeWindowBody: React.FC<YtOscilloscopeWindowBodyProps> = React.memo(({
  nodeId,
  win,
  isMeasuring,
  liveMap,
  viewPrefs,
  onUpdateViewPrefs,
  onDropSymbol,
  onAddSymbolsClick,
  onRemoveItem,
  onToggleVisible,
  onUpdateScopeOptions,
}) => {
  const [paused, setPaused] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [series, setSeries] = useState<ScopeSeriesWindow[]>([]);
  const [wrapSize, setWrapSize] = useState<{ w: number; h: number }>({ w: 360, h: 200 });
  const [localPrefs, setLocalPrefs] = useState<XcpScopeViewPrefs>(DEFAULT_XCP_SCOPE_VIEW_PREFS);
  const [yMinDraft, setYMinDraft] = useState<string | null>(null);
  const [yMaxDraft, setYMaxDraft] = useState<string | null>(null);
  const [canvasCursor, setCanvasCursor] = useState<string>("crosshair");

  const prefs = viewPrefs ?? localPrefs;
  const updatePrefs = useCallback(
    (patch: Partial<XcpScopeViewPrefs>) => {
      if (onUpdateViewPrefs) {
        onUpdateViewPrefs(patch);
      } else {
        setLocalPrefs((prev) => ({ ...prev, ...patch }));
      }
    },
    [onUpdateViewPrefs]
  );

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const lastSeriesSigRef = useRef<string>("");

  const timeWindowSec = win.scope_options?.time_window_sec ?? 15;
  const layoutMode = win.scope_options?.layout_mode ?? "separate";
  const visibleItems = useMemo(() => win.items.filter((i) => i.visible), [win.items]);
  const symbolKey = useMemo(() => visibleItems.map((i) => i.symbol).join("|"), [visibleItems]);

  const activeSymbol = useMemo(() => {
    if (prefs.selected_symbol && visibleItems.some((i) => i.symbol === prefs.selected_symbol)) {
      return prefs.selected_symbol;
    }
    return visibleItems[0]?.symbol ?? null;
  }, [prefs.selected_symbol, visibleItems]);

  // Compute effective X window [tStart, tEnd]
  const xWindow = useMemo(() => {
    let tMaxData = 0;
    for (const s of series) {
      if (s.max_t_sec != null && s.max_t_sec > tMaxData) tMaxData = s.max_t_sec;
    }
    const spanT = Math.max(0.05, Math.min(3600, prefs.x_zoom_span_sec ?? timeWindowSec));
    const rawEnd = prefs.x_end_sec ?? Math.max(spanT, tMaxData);
    const tEnd = Math.max(spanT, rawEnd);
    const tStart = Math.max(0, tEnd - spanT);
    return { tStart, tEnd, spanT, tMaxData };
  }, [series, prefs.x_zoom_span_sec, prefs.x_end_sec, timeWindowSec]);

  // Compute effective Y ranges for overlay & each track
  const yRanges = useMemo(() => {
    const byKey = new Map(series.map((s) => [s.key, s]));
    const perSignal = new Map<string, { min: number; max: number }>();

    let ovMin = Infinity;
    let ovMax = -Infinity;
    for (const item of visibleItems) {
      const pts = byKey.get(item.symbol)?.points ?? [];
      const auto = computeAutoRange(pts, xWindow.tStart, xWindow.tEnd);
      let range = auto;
      if (!prefs.auto_y) {
        const customSig = prefs.per_signal_y?.[item.symbol];
        if (customSig && customSig.max > customSig.min) {
          range = customSig;
        } else if (
          prefs.y_min != null &&
          prefs.y_max != null &&
          prefs.y_max > prefs.y_min &&
          (layoutMode === "overlay" || activeSymbol === item.symbol || !prefs.per_signal_y)
        ) {
          range = { min: prefs.y_min, max: prefs.y_max };
        }
      }
      perSignal.set(item.symbol, range);

      for (const p of pts) {
        if (p.t_sec < xWindow.tStart || p.t_sec > xWindow.tEnd) continue;
        if (p.value < ovMin) ovMin = p.value;
        if (p.value > ovMax) ovMax = p.value;
      }
    }

    let overlay: { min: number; max: number };
    if (!prefs.auto_y && prefs.y_min != null && prefs.y_max != null && prefs.y_max > prefs.y_min) {
      overlay = { min: prefs.y_min, max: prefs.y_max };
    } else if (!Number.isFinite(ovMin)) {
      overlay = { min: -1, max: 1 };
    } else if (Math.abs(ovMax - ovMin) < 1e-9) {
      const pad = Math.abs(ovMin) < 1e-9 ? 1 : Math.max(0.5, Math.abs(ovMin) * 0.12);
      overlay = { min: ovMin - pad, max: ovMax + pad };
    } else {
      const pad = (ovMax - ovMin) * 0.1;
      overlay = { min: ovMin - pad, max: ovMax + pad };
    }

    return { perSignal, overlay };
  }, [series, visibleItems, xWindow.tStart, xWindow.tEnd, prefs.auto_y, prefs.y_min, prefs.y_max, prefs.per_signal_y, layoutMode, activeSymbol]);

  const activeYRange = useMemo(() => {
    if (layoutMode === "overlay") return yRanges.overlay;
    if (activeSymbol && yRanges.perSignal.has(activeSymbol)) {
      return yRanges.perSignal.get(activeSymbol)!;
    }
    return { min: -1, max: 1 };
  }, [layoutMode, activeSymbol, yRanges]);

  // Observe container resize so ref-backed MDI drag/resize updates canvas size immediately
  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const sync = () => {
      const w = Math.max(160, Math.floor(el.clientWidth));
      const h = Math.max(110, Math.floor(el.clientHeight));
      setWrapSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
    };
    sync();
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const queryRangeKey = prefs.x_end_sec != null ? `${xWindow.tStart.toFixed(3)}:${xWindow.tEnd.toFixed(3)}` : "live";

  const fetchScope = useCallback(async () => {
    const keys = visibleItems.map((i) => i.symbol);
    if (keys.length === 0) {
      if (lastSeriesSigRef.current !== "empty") {
        lastSeriesSigRef.current = "empty";
        setSeries([]);
      }
      return;
    }
    try {
      const tStartArg = prefs.x_end_sec != null ? xWindow.tStart : undefined;
      const tEndArg = prefs.x_end_sec != null ? xWindow.tEnd : undefined;
      const res = await api.xcpQueryScope(nodeId, keys, tStartArg, tEndArg, 800);
      const sig = computeXcpScopeSig(res);
      if (sig !== lastSeriesSigRef.current) {
        lastSeriesSigRef.current = sig;
        setSeries(res);
      }
    } catch {
      // ignore transient
    }
  }, [nodeId, symbolKey, queryRangeKey]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    fetchScope();
    if (!isMeasuring || paused || visibleItems.length === 0 || prefs.x_end_sec != null) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") {
        fetchScope();
      }
    }, 120);
    return () => window.clearInterval(timer);
  }, [fetchScope, isMeasuring, paused, visibleItems.length, prefs.x_end_sec]);

  // Ref snapshot of geometry/prefs for smooth non-passive wheel & drag handlers
  const interactStateRef = useRef({
    wrapSize,
    xWindow,
    yRanges,
    prefs,
    layoutMode,
    visibleItems,
    activeSymbol,
    timeWindowSec,
  });
  interactStateRef.current = {
    wrapSize,
    xWindow,
    yRanges,
    prefs,
    layoutMode,
    visibleItems,
    activeSymbol,
    timeWindowSec,
  };

  // Wheel zoom: normal wheel = X zoom around pointer; Shift+Wheel = Y zoom around pointer
  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const st = interactStateRef.current;
      const rect = el.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      const plotW = Math.max(40, st.wrapSize.w - SCOPE_PAD_L - SCOPE_PAD_R);
      const plotH = Math.max(40, st.wrapSize.h - SCOPE_PAD_T - SCOPE_PAD_B);
      const zoomFactor = e.deltaY < 0 ? 0.8 : 1.25;

      if (e.shiftKey) {
        if (st.visibleItems.length === 0) return;
        if (st.layoutMode === "overlay") {
          const cur = st.yRanges.overlay;
          const span = Math.max(1e-6, cur.max - cur.min);
          const ratioY = Math.max(0, Math.min(1, 1 - (my - SCOPE_PAD_T) / plotH));
          const anchor = cur.min + ratioY * span;
          const nextSpan = Math.max(1e-6, Math.min(1e9, span * zoomFactor));
          const nextMin = anchor - ratioY * nextSpan;
          const nextMax = nextMin + nextSpan;
          updatePrefs({ auto_y: false, y_min: nextMin, y_max: nextMax });
        } else {
          const trackH = plotH / st.visibleItems.length;
          const trackIdx = Math.max(
            0,
            Math.min(st.visibleItems.length - 1, Math.floor((my - SCOPE_PAD_T) / trackH))
          );
          const sym = st.visibleItems[trackIdx]?.symbol;
          if (!sym) return;
          const cur = st.yRanges.perSignal.get(sym) ?? { min: -1, max: 1 };
          const span = Math.max(1e-6, cur.max - cur.min);
          const top = SCOPE_PAD_T + trackIdx * trackH + 4;
          const innerH = Math.max(12, trackH - 8);
          const ratioY = Math.max(0, Math.min(1, 1 - (my - top) / innerH));
          const anchor = cur.min + ratioY * span;
          const nextSpan = Math.max(1e-6, Math.min(1e9, span * zoomFactor));
          const nextMin = anchor - ratioY * nextSpan;
          const nextMax = nextMin + nextSpan;
          updatePrefs({
            auto_y: false,
            selected_symbol: sym,
            y_min: nextMin,
            y_max: nextMax,
            per_signal_y: {
              ...(st.prefs.per_signal_y ?? {}),
              [sym]: { min: nextMin, max: nextMax },
            },
          });
        }
        return;
      }

      // X-axis zoom centered on pointer
      const ratioX = Math.max(0, Math.min(1, (mx - SCOPE_PAD_L) / plotW));
      const { tStart, spanT } = st.xWindow;
      const anchorT = tStart + ratioX * spanT;
      const nextSpan = Math.max(0.1, Math.min(3600, spanT * zoomFactor));
      const nextStart = Math.max(0, anchorT - ratioX * nextSpan);
      const nextEnd = nextStart + nextSpan;
      updatePrefs({ x_zoom_span_sec: nextSpan, x_end_sec: nextEnd });
    };

    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [updatePrefs]);

  const applyFitY = () => {
    const byKey = new Map(series.map((s) => [s.key, s]));
    if (visibleItems.length === 0) return;
    if (layoutMode === "overlay") {
      let dMin = Infinity;
      let dMax = -Infinity;
      for (const item of visibleItems) {
        for (const p of byKey.get(item.symbol)?.points ?? []) {
          if (p.t_sec < xWindow.tStart || p.t_sec > xWindow.tEnd) continue;
          if (p.value < dMin) dMin = p.value;
          if (p.value > dMax) dMax = p.value;
        }
      }
      if (!Number.isFinite(dMin)) return;
      if (Math.abs(dMax - dMin) < 1e-9) {
        const pad = Math.abs(dMin) < 1e-9 ? 1 : Math.max(0.5, Math.abs(dMin) * 0.12);
        updatePrefs({ auto_y: false, y_min: dMin - pad, y_max: dMax + pad });
      } else {
        const pad = (dMax - dMin) * 0.08;
        updatePrefs({ auto_y: false, y_min: dMin - pad, y_max: dMax + pad });
      }
    } else {
      const nextPer: Record<string, { min: number; max: number }> = {};
      for (const item of visibleItems) {
        const r = computeAutoRange(byKey.get(item.symbol)?.points ?? [], xWindow.tStart, xWindow.tEnd);
        nextPer[item.symbol] = r;
      }
      const focusRange = activeSymbol ? nextPer[activeSymbol] : undefined;
      updatePrefs({
        auto_y: false,
        per_signal_y: nextPer,
        y_min: focusRange?.min ?? null,
        y_max: focusRange?.max ?? null,
      });
    }
  };

  const applyManualY = (nextMin: number, nextMax: number) => {
    if (!Number.isFinite(nextMin) || !Number.isFinite(nextMax) || nextMax <= nextMin) return;
    if (layoutMode === "overlay" || !activeSymbol) {
      updatePrefs({ auto_y: false, y_min: nextMin, y_max: nextMax });
    } else {
      updatePrefs({
        auto_y: false,
        selected_symbol: activeSymbol,
        y_min: nextMin,
        y_max: nextMax,
        per_signal_y: {
          ...(prefs.per_signal_y ?? {}),
          [activeSymbol]: { min: nextMin, max: nextMax },
        },
      });
    }
  };

  const toggleCursors = () => {
    const next = !prefs.cursors_enabled;
    if (next) {
      const c1 = prefs.c1_t ?? xWindow.tStart + xWindow.spanT * 0.3;
      const c2 = prefs.c2_t ?? xWindow.tStart + xWindow.spanT * 0.7;
      updatePrefs({
        cursors_enabled: true,
        c1_t: c1,
        c2_t: c2,
        active_cursor: prefs.active_cursor ?? "c1",
      });
    } else {
      updatePrefs({ cursors_enabled: false });
    }
  };

  const hitTestCursor = (mx: number): "c1" | "c2" | null => {
    if (!prefs.cursors_enabled) return null;
    const plotW = Math.max(40, wrapSize.w - SCOPE_PAD_L - SCOPE_PAD_R);
    const toX = (t: number) => SCOPE_PAD_L + ((t - xWindow.tStart) / xWindow.spanT) * plotW;
    const dist1 = prefs.c1_t != null ? Math.abs(mx - toX(prefs.c1_t)) : Infinity;
    const dist2 = prefs.c2_t != null ? Math.abs(mx - toX(prefs.c2_t)) : Infinity;
    if (dist1 <= 7 && dist1 <= dist2) return "c1";
    if (dist2 <= 7) return "c2";
    return null;
  };

  const handleCanvasMouseMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const mx = e.clientX - rect.left;
    if (hitTestCursor(mx)) {
      setCanvasCursor("ew-resize");
    } else if (mx < SCOPE_PAD_L) {
      setCanvasCursor("ns-resize");
    } else if (prefs.x_end_sec != null || paused) {
      setCanvasCursor("grab");
    } else {
      setCanvasCursor("crosshair");
    }
  };

  const handleCanvasMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const rect = e.currentTarget.getBoundingClientRect();
    const startClientX = e.clientX;
    const startClientY = e.clientY;
    const mx = e.clientX - rect.left;
    const my = e.clientY - rect.top;
    const plotW = Math.max(40, wrapSize.w - SCOPE_PAD_L - SCOPE_PAD_R);
    const plotH = Math.max(40, wrapSize.h - SCOPE_PAD_T - SCOPE_PAD_B);

    const hit = hitTestCursor(mx);
    if (hit) {
      updatePrefs({ active_cursor: hit });
      const onMove = (ev: MouseEvent) => {
        const rx = ev.clientX - rect.left;
        const ratio = Math.max(0, Math.min(1, (rx - SCOPE_PAD_L) / plotW));
        const t = xWindow.tStart + ratio * xWindow.spanT;
        updatePrefs(hit === "c1" ? { c1_t: t } : { c2_t: t });
      };
      const onUp = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
      };
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
      return;
    }

    // Y-axis gutter drag -> Y pan
    if (mx < SCOPE_PAD_L && visibleItems.length > 0) {
      if (layoutMode === "overlay") {
        const orig = yRanges.overlay;
        const span = orig.max - orig.min;
        const onMove = (ev: MouseEvent) => {
          const dy = ev.clientY - startClientY;
          const deltaVal = (dy / plotH) * span;
          updatePrefs({
            auto_y: false,
            y_min: orig.min + deltaVal,
            y_max: orig.max + deltaVal,
          });
        };
        const onUp = () => {
          window.removeEventListener("mousemove", onMove);
          window.removeEventListener("mouseup", onUp);
        };
        window.addEventListener("mousemove", onMove);
        window.addEventListener("mouseup", onUp);
        return;
      } else {
        const trackH = plotH / visibleItems.length;
        const trackIdx = Math.max(
          0,
          Math.min(visibleItems.length - 1, Math.floor((my - SCOPE_PAD_T) / trackH))
        );
        const sym = visibleItems[trackIdx]?.symbol;
        if (sym) {
          const orig = yRanges.perSignal.get(sym) ?? { min: -1, max: 1 };
          const span = orig.max - orig.min;
          const innerH = Math.max(12, trackH - 8);
          const onMove = (ev: MouseEvent) => {
            const dy = ev.clientY - startClientY;
            const deltaVal = (dy / innerH) * span;
            const nextMin = orig.min + deltaVal;
            const nextMax = orig.max + deltaVal;
            updatePrefs({
              auto_y: false,
              selected_symbol: sym,
              y_min: nextMin,
              y_max: nextMax,
              per_signal_y: {
                ...(interactStateRef.current.prefs.per_signal_y ?? {}),
                [sym]: { min: nextMin, max: nextMax },
              },
            });
          };
          const onUp = () => {
            window.removeEventListener("mousemove", onMove);
            window.removeEventListener("mouseup", onUp);
          };
          window.addEventListener("mousemove", onMove);
          window.addEventListener("mouseup", onUp);
          return;
        }
      }
    }

    // Horizontal X pan (or click to place active cursor when cursors enabled & no drag)
    const origEnd = xWindow.tEnd;
    const origSpan = xWindow.spanT;
    let moved = false;

    const onMove = (ev: MouseEvent) => {
      const dx = ev.clientX - startClientX;
      if (Math.abs(dx) > 3) moved = true;
      if (!moved) return;
      const dt = -(dx / plotW) * origSpan;
      const nextEnd = Math.max(origSpan, origEnd + dt);
      updatePrefs({ x_zoom_span_sec: origSpan, x_end_sec: nextEnd });
    };
    const onUp = (ev: MouseEvent) => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      if (!moved && prefs.cursors_enabled && mx >= SCOPE_PAD_L) {
        const rx = ev.clientX - rect.left;
        const ratio = Math.max(0, Math.min(1, (rx - SCOPE_PAD_L) / plotW));
        const t = xWindow.tStart + ratio * xWindow.spanT;
        const target = prefs.active_cursor ?? "c1";
        updatePrefs(target === "c1" ? { c1_t: t } : { c2_t: t });
      }
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  // Render dark INCA-style oscilloscope traces & cursors onto reused Canvas
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const w = wrapSize.w;
    const h = wrapSize.h;
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
      canvas.width = Math.floor(w * dpr);
      canvas.height = Math.floor(h * dpr);
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    // Dark INCA oscilloscope background
    ctx.fillStyle = "#08141c";
    ctx.fillRect(0, 0, w, h);

    const padL = SCOPE_PAD_L;
    const padR = SCOPE_PAD_R;
    const padT = SCOPE_PAD_T;
    const padB = SCOPE_PAD_B;
    const plotW = Math.max(40, w - padL - padR);
    const plotH = Math.max(40, h - padT - padB);

    const { tStart, spanT } = xWindow;

    // Grid lines
    ctx.strokeStyle = "rgba(148, 163, 184, 0.16)";
    ctx.lineWidth = 1;
    for (let i = 0; i <= 6; i++) {
      const gx = padL + (plotW * i) / 6;
      ctx.beginPath();
      ctx.moveTo(gx, padT);
      ctx.lineTo(gx, padT + plotH);
      ctx.stroke();
      const tVal = tStart + (spanT * i) / 6;
      ctx.fillStyle = "#94a3b8";
      ctx.font = "10px Consolas, monospace";
      ctx.fillText(`${tVal.toFixed(2)}s`, Math.max(padL, Math.min(w - 36, gx - 14)), h - 6);
    }

    if (visibleItems.length === 0) {
      ctx.fillStyle = "#64748b";
      ctx.font = "12px sans-serif";
      ctx.fillText("拖拽观测窗口中的变量至此，或点击上方 + 添加信号", padL + 16, padT + plotH / 2);
      return;
    }

    const byKey = new Map(series.map((s) => [s.key, s]));

    if (layoutMode === "separate") {
      const trackH = plotH / visibleItems.length;
      visibleItems.forEach((item, idx) => {
        const top = padT + idx * trackH;
        const innerT = top + 4;
        const innerH = Math.max(12, trackH - 8);
        const color = item.color || XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length];

        // Track separator
        ctx.strokeStyle = "rgba(148, 163, 184, 0.25)";
        ctx.beginPath();
        ctx.moveTo(padL, top + trackH);
        ctx.lineTo(padL + plotW, top + trackH);
        ctx.stroke();

        const range = yRanges.perSignal.get(item.symbol) ?? { min: -1, max: 1 };
        const yMin = range.min;
        const yMax = range.max;

        // Y-axis labels
        ctx.fillStyle = color;
        ctx.font = "10px Consolas, monospace";
        ctx.fillText(yMax.toFixed(1), 4, innerT + 9);
        ctx.fillText(yMin.toFixed(1), 4, innerT + innerH);

        const pts = byKey.get(item.symbol)?.points ?? [];
        if (pts.length > 0) {
          ctx.save();
          ctx.beginPath();
          ctx.rect(padL, innerT - 1, plotW, innerH + 2);
          ctx.clip();

          ctx.strokeStyle = color;
          ctx.lineWidth = 1.6;
          ctx.beginPath();
          let started = false;
          for (const p of pts) {
            if (p.t_sec < tStart - spanT * 0.1 || p.t_sec > xWindow.tEnd + spanT * 0.1) continue;
            const px = padL + ((p.t_sec - tStart) / spanT) * plotW;
            const py = innerT + innerH - ((p.value - yMin) / (yMax - yMin)) * innerH;
            if (!started) {
              ctx.moveTo(px, py);
              started = true;
            } else {
              ctx.lineTo(px, py);
            }
          }
          ctx.stroke();
          ctx.restore();
        }
      });
    } else {
      // Overlay mode
      const yMin = yRanges.overlay.min;
      const yMax = yRanges.overlay.max;

      ctx.fillStyle = "#cbd5e1";
      ctx.font = "10px Consolas, monospace";
      ctx.fillText(yMax.toFixed(2), 4, padT + 10);
      ctx.fillText(((yMax + yMin) / 2).toFixed(2), 4, padT + plotH / 2 + 3);
      ctx.fillText(yMin.toFixed(2), 4, padT + plotH);

      // Horizontal mid grid
      ctx.strokeStyle = "rgba(148, 163, 184, 0.14)";
      ctx.beginPath();
      ctx.moveTo(padL, padT + plotH / 2);
      ctx.lineTo(padL + plotW, padT + plotH / 2);
      ctx.stroke();

      ctx.save();
      ctx.beginPath();
      ctx.rect(padL, padT, plotW, plotH);
      ctx.clip();

      visibleItems.forEach((item, idx) => {
        const color = item.color || XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length];
        const pts = byKey.get(item.symbol)?.points ?? [];
        if (pts.length === 0) return;
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.6;
        ctx.beginPath();
        let started = false;
        for (const p of pts) {
          if (p.t_sec < tStart - spanT * 0.1 || p.t_sec > xWindow.tEnd + spanT * 0.1) continue;
          const px = padL + ((p.t_sec - tStart) / spanT) * plotW;
          const py = padT + plotH - ((p.value - yMin) / (yMax - yMin)) * plotH;
          if (!started) {
            ctx.moveTo(px, py);
            started = true;
          } else {
            ctx.lineTo(px, py);
          }
        }
        ctx.stroke();
      });
      ctx.restore();
    }

    // Draw C1 / C2 Cursors
    if (prefs.cursors_enabled) {
      const drawOneCursor = (tVal: number | null | undefined, label: string, color: string) => {
        if (tVal == null || !Number.isFinite(tVal)) return;
        const cx = padL + ((tVal - tStart) / spanT) * plotW;
        if (cx < padL || cx > padL + plotW) return;

        ctx.save();
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.3;
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(cx, padT);
        ctx.lineTo(cx, padT + plotH);
        ctx.stroke();
        ctx.setLineDash([]);

        // Tag pill at top
        ctx.fillStyle = color;
        ctx.fillRect(cx - 10, 1, 20, 13);
        ctx.fillStyle = "#08141c";
        ctx.font = "bold 9.5px Consolas, monospace";
        ctx.fillText(label, cx - 6, 11);

        // Intersection dots on traces
        visibleItems.forEach((item, idx) => {
          const pts = byKey.get(item.symbol)?.points ?? [];
          const val = sampleSeriesAtTime(pts, tVal);
          if (val == null) return;
          let py: number;
          if (layoutMode === "separate") {
            const trackH = plotH / visibleItems.length;
            const innerT = padT + idx * trackH + 4;
            const innerH = Math.max(12, trackH - 8);
            const r = yRanges.perSignal.get(item.symbol) ?? { min: -1, max: 1 };
            py = innerT + innerH - ((val - r.min) / (r.max - r.min)) * innerH;
            if (py < innerT || py > innerT + innerH) return;
          } else {
            const r = yRanges.overlay;
            py = padT + plotH - ((val - r.min) / (r.max - r.min)) * plotH;
            if (py < padT || py > padT + plotH) return;
          }
          ctx.beginPath();
          ctx.arc(cx, py, 3, 0, Math.PI * 2);
          ctx.fillStyle = color;
          ctx.fill();
        });
        ctx.restore();
      };

      drawOneCursor(prefs.c1_t, "C1", "#38bdf8");
      drawOneCursor(prefs.c2_t, "C2", "#fb923c");
    }
  }, [series, visibleItems, xWindow, yRanges, layoutMode, wrapSize.w, wrapSize.h, prefs.cursors_enabled, prefs.c1_t, prefs.c2_t]);

  const cursorRows = useMemo(() => {
    if (!prefs.cursors_enabled) return [];
    const byKey = new Map(series.map((s) => [s.key, s]));
    return visibleItems.map((item, idx) => {
      const pts = byKey.get(item.symbol)?.points ?? [];
      const y1 = prefs.c1_t != null ? sampleSeriesAtTime(pts, prefs.c1_t) : null;
      const y2 = prefs.c2_t != null ? sampleSeriesAtTime(pts, prefs.c2_t) : null;
      const dy = y1 != null && y2 != null ? y2 - y1 : null;
      return {
        symbol: item.symbol,
        color: item.color || XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length],
        y1,
        y2,
        dy,
      };
    });
  }, [prefs.cursors_enabled, prefs.c1_t, prefs.c2_t, series, visibleItems]);

  const dtSec = prefs.c1_t != null && prefs.c2_t != null ? prefs.c2_t - prefs.c1_t : null;

  return (
    <div
      className={`xcp-mdi-body xcp-scope-body ${dragOver ? "xcp-drop-highlight" : ""}`}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("application/x-canx-xcp-symbol") || e.dataTransfer.types.includes("text/plain")) {
          e.preventDefault();
          e.dataTransfer.dropEffect = "copy";
          setDragOver(true);
        }
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        const sym =
          e.dataTransfer.getData("application/x-canx-xcp-symbol") ||
          e.dataTransfer.getData("text/plain");
        if (sym && sym.trim()) {
          onDropSymbol(sym.trim());
        }
      }}
    >
      {/* Oscilloscope Toolbar: Playback, Layout, X-Axis, Y-Axis, Cursors */}
      <div className="xcp-scope-toolbar">
        <button className="xcp-icon-btn" onClick={() => setPaused((p) => !p)} title={paused ? "继续刷新" : "暂停波形"}>
          {paused ? <Play size={11} /> : <Pause size={11} />}
        </button>
        <button
          className="xcp-icon-btn"
          onClick={() =>
            onUpdateScopeOptions({
              layout_mode: layoutMode === "separate" ? "overlay" : "separate",
            })
          }
          title={layoutMode === "separate" ? "当前: 分轨显示 (点击切换叠加)" : "当前: 叠加显示 (点击切换分轨)"}
        >
          {layoutMode === "separate" ? <Rows3 size={11} /> : <Layers size={11} />}
        </button>

        <div className="xcp-scope-sep" />

        <select
          className="xcp-mini-select"
          value={timeWindowSec}
          title="X轴预设时间窗口"
          onChange={(e) => {
            onUpdateScopeOptions({ time_window_sec: Number(e.target.value) });
            updatePrefs({ x_zoom_span_sec: null, x_end_sec: null });
          }}
        >
          <option value={1}>1 s</option>
          <option value={2}>2 s</option>
          <option value={5}>5 s</option>
          <option value={15}>15 s</option>
          <option value={30}>30 s</option>
          <option value={60}>60 s</option>
          <option value={120}>120 s</option>
        </select>
        <button
          className="xcp-icon-btn"
          title="X轴放大 (或直接滚轮放大)"
          onClick={() => {
            const nextSpan = Math.max(0.1, xWindow.spanT * 0.7);
            updatePrefs({ x_zoom_span_sec: nextSpan, x_end_sec: xWindow.tEnd });
          }}
        >
          <ZoomIn size={11} />
        </button>
        <button
          className="xcp-icon-btn"
          title="X轴缩小 (或直接滚轮缩小)"
          onClick={() => {
            const nextSpan = Math.min(3600, xWindow.spanT * 1.4);
            updatePrefs({ x_zoom_span_sec: nextSpan, x_end_sec: Math.max(nextSpan, xWindow.tEnd) });
          }}
        >
          <ZoomOut size={11} />
        </button>
        <button
          className="xcp-scope-btn"
          title="重置 X 轴并跟随实时数据"
          onClick={() => updatePrefs({ x_zoom_span_sec: null, x_end_sec: null })}
        >
          <RotateCcw size={10} />
          <span>Reset X</span>
        </button>

        <div className="xcp-scope-sep" />

        <button
          className={`xcp-scope-btn ${prefs.auto_y ? "active" : ""}`}
          title="切换 Y 轴自动缩放"
          onClick={() => updatePrefs({ auto_y: !prefs.auto_y })}
        >
          Auto Y
        </button>
        <button
          className="xcp-scope-btn"
          title="一键适应当前窗口 Y 轴范围"
          onClick={applyFitY}
        >
          <Maximize2 size={10} />
          <span>Fit Y</span>
        </button>
        <input
          className="xcp-scope-y-input"
          type="text"
          title={
            layoutMode === "separate" && activeSymbol
              ? `Y Min (${activeSymbol})`
              : "Y Min"
          }
          value={yMinDraft !== null ? yMinDraft : Number(activeYRange.min.toFixed(2)).toString()}
          onChange={(e) => setYMinDraft(e.target.value)}
          onBlur={() => {
            if (yMinDraft !== null) {
              const v = Number(yMinDraft);
              if (Number.isFinite(v) && v < activeYRange.max) applyManualY(v, activeYRange.max);
              setYMinDraft(null);
            }
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              const v = Number(yMinDraft ?? activeYRange.min);
              if (Number.isFinite(v) && v < activeYRange.max) applyManualY(v, activeYRange.max);
              setYMinDraft(null);
              (e.target as HTMLInputElement).blur();
            }
          }}
        />
        <span style={{ fontSize: 10, color: "#64748b" }}>~</span>
        <input
          className="xcp-scope-y-input"
          type="text"
          title={
            layoutMode === "separate" && activeSymbol
              ? `Y Max (${activeSymbol})`
              : "Y Max"
          }
          value={yMaxDraft !== null ? yMaxDraft : Number(activeYRange.max.toFixed(2)).toString()}
          onChange={(e) => setYMaxDraft(e.target.value)}
          onBlur={() => {
            if (yMaxDraft !== null) {
              const v = Number(yMaxDraft);
              if (Number.isFinite(v) && v > activeYRange.min) applyManualY(activeYRange.min, v);
              setYMaxDraft(null);
            }
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              const v = Number(yMaxDraft ?? activeYRange.max);
              if (Number.isFinite(v) && v > activeYRange.min) applyManualY(activeYRange.min, v);
              setYMaxDraft(null);
              (e.target as HTMLInputElement).blur();
            }
          }}
        />

        <div className="xcp-scope-sep" />

        <button
          className={`xcp-scope-btn ${prefs.cursors_enabled ? "active" : ""}`}
          title="显示/隐藏测量光标 C1 / C2"
          onClick={toggleCursors}
        >
          <Crosshair size={10} />
          <span>Cursors</span>
        </button>

        <button className="xcp-icon-btn" onClick={onAddSymbolsClick} title="添加观测量">
          <Plus size={11} />
        </button>
      </div>

      {/* Main Plot + Right Legend */}
      <div className="xcp-scope-split">
        <div ref={wrapRef} className="xcp-scope-canvas-wrap">
          <canvas
            ref={canvasRef}
            style={{ width: "100%", height: "100%", display: "block", cursor: canvasCursor }}
            onMouseMove={handleCanvasMouseMove}
            onMouseDown={handleCanvasMouseDown}
          />
        </div>
        <div className="xcp-scope-legend">
          <div className="xcp-scope-legend-hdr">Style / Name</div>
          {win.items.map((item, idx) => {
            const color = item.color || XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length];
            const lv = liveMap[item.symbol];
            const isActive = activeSymbol === item.symbol;
            return (
              <div
                key={item.symbol}
                className={`xcp-scope-legend-row ${item.visible ? "" : "muted"} ${
                  isActive ? "selected" : ""
                }`}
                onClick={() => {
                  updatePrefs({ selected_symbol: item.symbol });
                }}
                onDoubleClick={() => onToggleVisible(item.symbol)}
                title={`${item.symbol}（单击选中调轴，双击或点击色块切换显隐）`}
              >
                <span
                  className="xcp-color-swatch"
                  style={{ background: color }}
                  onClick={(e) => {
                    e.stopPropagation();
                    onToggleVisible(item.symbol);
                  }}
                />
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div className="mono xcp-legend-name">{item.symbol}</div>
                  <div className="mono xcp-legend-val">
                    {lv ? `${formatNum(lv.physical)} ${lv.unit}` : "—"}
                  </div>
                </div>
                <button
                  className="xcp-icon-btn danger"
                  onClick={(e) => {
                    e.stopPropagation();
                    onRemoveItem(item.symbol);
                  }}
                >
                  <Trash2 size={10} />
                </button>
              </div>
            );
          })}
        </div>
      </div>

      {/* Dark INCA Cursor Readout Strip (C1 / C2 / Δt / y1 / y2 / Δy — NO Hz) */}
      {prefs.cursors_enabled && (
        <div className="xcp-scope-cursor-strip">
          <div className="xcp-scope-cursor-hdr">
            <button
              className={`xcp-cursor-pill ${(prefs.active_cursor ?? "c1") === "c1" ? "active-c1" : ""}`}
              onClick={() => updatePrefs({ active_cursor: "c1" })}
            >
              C1: {prefs.c1_t != null ? `${prefs.c1_t.toFixed(4)} s` : "—"}
            </button>
            <button
              className={`xcp-cursor-pill ${(prefs.active_cursor ?? "c1") === "c2" ? "active-c2" : ""}`}
              onClick={() => updatePrefs({ active_cursor: "c2" })}
            >
              C2: {prefs.c2_t != null ? `${prefs.c2_t.toFixed(4)} s` : "—"}
            </button>
            <span className="xcp-cursor-dt">
              Δt = {dtSec != null ? formatDeltaTimeNoHz(dtSec) : "—"}
            </span>
          </div>

          {cursorRows.length > 0 && (
            <table className="xcp-scope-cursor-table">
              <thead>
                <tr>
                  <th>Signal</th>
                  <th>y1 (C1)</th>
                  <th>y2 (C2)</th>
                  <th>Δy</th>
                </tr>
              </thead>
              <tbody>
                {cursorRows.map((r) => (
                  <tr key={r.symbol}>
                    <td>
                      <span
                        className="xcp-color-swatch"
                        style={{
                          display: "inline-block",
                          width: 7,
                          height: 7,
                          background: r.color,
                          marginRight: 5,
                          verticalAlign: "middle",
                        }}
                      />
                      {r.symbol}
                    </td>
                    <td>{r.y1 != null ? formatNum(r.y1) : "—"}</td>
                    <td>{r.y2 != null ? formatNum(r.y2) : "—"}</td>
                    <td>{r.dy != null ? formatNum(r.dy) : "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      )}
    </div>
  );
});
