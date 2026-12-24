import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Activity,
  GripVertical,
  Layers,
  Lock,
  Pause,
  Play,
  Plus,
  Rows3,
  SlidersHorizontal,
  Table2,
  Trash2,
  Variable,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import type {
  A2lSymbolSummary,
  CharacteristicValue,
  DaqEventChannel,
  ScopeSeriesWindow,
  XcpAcquisitionMode,
  XcpLiveValue,
  XcpSubWindowConfig,
  XcpSysVarBinding,
  XcpWindowItem,
} from "../../types/canx";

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

const POLLING_PERIOD_OPTIONS = [10, 20, 50, 100, 200, 500, 1000, 2000];
const PRESCALER_OPTIONS = [1, 2, 4, 5, 10, 20, 50];

function formatEventLabel(ev: DaqEventChannel): string {
  const period =
    ev.period_ms >= 1
      ? `${Number(ev.period_ms.toFixed(2))}ms`
      : `${Math.round(ev.period_ms * 1000)}µs`;
  const tag = ev.short_name || ev.name || `Ev${ev.channel}`;
  return `Ch${ev.channel} · ${tag} (${period})`;
}

// =========================================================================
// 1. Measure Window (ETAS INCA compact dense table + DAQ/Polling + Rate)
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
  const [batchPrescaler, setBatchPrescaler] = useState<number>(1);
  const [batchPollMs, setBatchPollMs] = useState<number>(defaultPollingMs || 50);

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

  return (
    <div className="xcp-mdi-body xcp-measure-body">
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
                  {ms} ms ({(1000 / ms).toFixed(ms >= 1000 ? 1 : 0)} Hz)
                </option>
              ))}
            </select>
          ) : (
            <>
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
              <select
                className="xcp-cell-select mono"
                style={{ width: 48 }}
                value={batchPrescaler}
                onChange={(e) => setBatchPrescaler(Number(e.target.value))}
                title="DAQ 分频系数 (Prescaler)"
              >
                {PRESCALER_OPTIONS.map((p) => (
                  <option key={p} value={p}>
                    ×{p}
                  </option>
                ))}
              </select>
            </>
          )}
          <button
            className="btn btn-xs"
            onClick={() =>
              onBatchUpdateItems(
                batchMode === "polling"
                  ? { acq_mode: "polling", polling_period_ms: batchPollMs }
                  : { acq_mode: batchMode, event_channel: batchEvent, prescaler: batchPrescaler }
              )
            }
          >
            应用整窗
          </button>
        </div>
      )}

      {win.items.length === 0 ? (
        <div className="xcp-empty-subwin">
          <span>暂无观测量</span>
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
                  onClick={() => setSelectedSym(item.symbol)}
                  title="可拖动此行到任意 YT 示波器窗口"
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

                  {/* Per-Measurement Sampling Rate (DAQ Event + Prescaler OR Polling Period ms) */}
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
                      <div style={{ display: "inline-flex", alignItems: "center", gap: 2 }}>
                        <select
                          className="xcp-cell-select mono"
                          style={{ maxWidth: 118 }}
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
                        <select
                          className="xcp-cell-select mono"
                          style={{ width: 42 }}
                          value={effPresc}
                          title="DAQ Prescaler 分频倍率（实际周期 = Event周期 × Prescaler）"
                          onChange={(e) =>
                            onUpdateItem(item.symbol, {
                              prescaler: Number(e.target.value) || 1,
                            })
                          }
                        >
                          {PRESCALER_OPTIONS.map((p) => (
                            <option key={p} value={p}>
                              ×{p}
                            </option>
                          ))}
                        </select>
                      </div>
                    )}
                  </td>

                  <td className="xcp-act-cell">
                    <button
                      className="xcp-icon-btn"
                      title={
                        scopeWindows.length > 0
                          ? `放入示波器 (${scopeWindows[0].title})`
                          : "新建示波器并添加此信号"
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        onSendToScope(item.symbol, scopeWindows[0]?.id);
                      }}
                    >
                      <Activity size={11} />
                    </button>
                    <button
                      className={`xcp-icon-btn ${bound ? "active-sv" : ""}`}
                      title={
                        bound
                          ? `点击删除 XCP 系统变量 (${bound.sysvar_name})`
                          : "将此观测量创建为全局系统变量"
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        onToggleSysVar(item.symbol, "measurement", bound);
                      }}
                    >
                      <Variable size={11} />
                    </button>
                    <button
                      className="xcp-icon-btn danger"
                      title="从窗口移除"
                      onClick={(e) => {
                        e.stopPropagation();
                        onRemoveItem(item.symbol);
                      }}
                    >
                      <X size={11} />
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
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
// 3. YT Oscilloscope Window (ETAS INCA dark multi-channel waveform + drop zone)
// =========================================================================

interface YtOscilloscopeWindowBodyProps {
  nodeId: string;
  win: XcpSubWindowConfig;
  isMeasuring: boolean;
  liveMap: Record<string, XcpLiveValue>;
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

export const YtOscilloscopeWindowBody: React.FC<YtOscilloscopeWindowBodyProps> = React.memo(({
  nodeId,
  win,
  isMeasuring,
  liveMap,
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
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const lastSeriesSigRef = useRef<string>("");

  const timeWindowSec = win.scope_options?.time_window_sec ?? 15;
  const layoutMode = win.scope_options?.layout_mode ?? "separate";
  const visibleItems = useMemo(() => win.items.filter((i) => i.visible), [win.items]);
  const symbolKey = useMemo(() => visibleItems.map((i) => i.symbol).join("|"), [visibleItems]);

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
      const res = await api.xcpQueryScope(nodeId, keys, undefined, undefined, 600);
      const sig = computeXcpScopeSig(res);
      if (sig !== lastSeriesSigRef.current) {
        lastSeriesSigRef.current = sig;
        setSeries(res);
      }
    } catch {
      // ignore transient
    }
  }, [nodeId, symbolKey]);

  useEffect(() => {
    fetchScope();
    if (!isMeasuring || paused || visibleItems.length === 0) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") {
        fetchScope();
      }
    }, 120);
    return () => window.clearInterval(timer);
  }, [fetchScope, isMeasuring, paused, visibleItems.length]);

  // Render dark INCA-style oscilloscope traces onto reused Canvas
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

    // Dark INCA oscilloscope background (matching IMG_7076)
    ctx.fillStyle = "#08141c";
    ctx.fillRect(0, 0, w, h);

    const padL = 56;
    const padR = 10;
    const padT = 8;
    const padB = 22;
    const plotW = Math.max(40, w - padL - padR);
    const plotH = Math.max(40, h - padT - padB);

    // Determine right-edge time tMax
    let tMax = 0;
    for (const s of series) {
      if (s.max_t_sec != null && s.max_t_sec > tMax) tMax = s.max_t_sec;
    }
    const tEnd = Math.max(timeWindowSec, tMax);
    const tStart = Math.max(0, tEnd - timeWindowSec);

    // Grid lines
    ctx.strokeStyle = "rgba(148, 163, 184, 0.16)";
    ctx.lineWidth = 1;
    for (let i = 0; i <= 6; i++) {
      const gx = padL + (plotW * i) / 6;
      ctx.beginPath();
      ctx.moveTo(gx, padT);
      ctx.lineTo(gx, padT + plotH);
      ctx.stroke();
      const tVal = tStart + (timeWindowSec * i) / 6;
      ctx.fillStyle = "#94a3b8";
      ctx.font = "10px Consolas, monospace";
      ctx.fillText(`${tVal.toFixed(1)}s`, gx - 12, h - 6);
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

        // Separator line
        ctx.strokeStyle = "rgba(148, 163, 184, 0.25)";
        ctx.beginPath();
        ctx.moveTo(padL, top + trackH);
        ctx.lineTo(padL + plotW, top + trackH);
        ctx.stroke();

        const ser = byKey.get(item.symbol);
        const pts = ser?.points ?? [];
        let yMin = Infinity;
        let yMax = -Infinity;
        for (const p of pts) {
          if (p.t_sec < tStart) continue;
          if (p.value < yMin) yMin = p.value;
          if (p.value > yMax) yMax = p.value;
        }
        if (!Number.isFinite(yMin)) {
          yMin = -1;
          yMax = 1;
        } else if (Math.abs(yMax - yMin) < 1e-9) {
          yMin -= 1;
          yMax += 1;
        } else {
          const pad = (yMax - yMin) * 0.12;
          yMin -= pad;
          yMax += pad;
        }

        // Y-axis labels
        ctx.fillStyle = color;
        ctx.font = "10px Consolas, monospace";
        ctx.fillText(yMax.toFixed(1), 4, innerT + 9);
        ctx.fillText(yMin.toFixed(1), 4, innerT + innerH);

        // Plot polyline
        if (pts.length > 0) {
          ctx.strokeStyle = color;
          ctx.lineWidth = 1.6;
          ctx.beginPath();
          let started = false;
          for (const p of pts) {
            if (p.t_sec < tStart) continue;
            const px = padL + ((p.t_sec - tStart) / timeWindowSec) * plotW;
            const py = innerT + innerH - ((p.value - yMin) / (yMax - yMin)) * innerH;
            if (!started) {
              ctx.moveTo(px, py);
              started = true;
            } else {
              ctx.lineTo(px, py);
            }
          }
          ctx.stroke();
        }
      });
    } else {
      // Overlay mode
      let yMin = Infinity;
      let yMax = -Infinity;
      for (const item of visibleItems) {
        for (const p of byKey.get(item.symbol)?.points ?? []) {
          if (p.t_sec < tStart) continue;
          if (p.value < yMin) yMin = p.value;
          if (p.value > yMax) yMax = p.value;
        }
      }
      if (!Number.isFinite(yMin)) {
        yMin = -1;
        yMax = 1;
      } else if (Math.abs(yMax - yMin) < 1e-9) {
        yMin -= 1;
        yMax += 1;
      } else {
        const pad = (yMax - yMin) * 0.1;
        yMin -= pad;
        yMax += pad;
      }

      ctx.fillStyle = "#cbd5e1";
      ctx.font = "10px Consolas, monospace";
      ctx.fillText(yMax.toFixed(2), 4, padT + 10);
      ctx.fillText(((yMax + yMin) / 2).toFixed(2), 4, padT + plotH / 2 + 3);
      ctx.fillText(yMin.toFixed(2), 4, padT + plotH);

      visibleItems.forEach((item, idx) => {
        const color = item.color || XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length];
        const pts = byKey.get(item.symbol)?.points ?? [];
        if (pts.length === 0) return;
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.6;
        ctx.beginPath();
        let started = false;
        for (const p of pts) {
          if (p.t_sec < tStart) continue;
          const px = padL + ((p.t_sec - tStart) / timeWindowSec) * plotW;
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
    }
  }, [series, visibleItems, timeWindowSec, layoutMode, wrapSize.w, wrapSize.h]);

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
      {/* Compact Oscilloscope Mini-Toolbar */}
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
        <select
          className="xcp-mini-select"
          value={timeWindowSec}
          onChange={(e) => onUpdateScopeOptions({ time_window_sec: Number(e.target.value) })}
        >
          <option value={5}>5 s</option>
          <option value={15}>15 s</option>
          <option value={30}>30 s</option>
          <option value={60}>60 s</option>
        </select>
        <button className="xcp-icon-btn" onClick={onAddSymbolsClick} title="添加观测量">
          <Plus size={11} />
        </button>
        <span style={{ marginLeft: "auto", fontSize: 10.5, color: "#64748b" }}>
          支持从观测窗口拖入信号
        </span>
      </div>

      {/* Main Plot + Right Legend (INCA IMG_7076 layout) */}
      <div className="xcp-scope-split">
        <div ref={wrapRef} className="xcp-scope-canvas-wrap">
          <canvas ref={canvasRef} style={{ width: "100%", height: "100%", display: "block" }} />
        </div>
        <div className="xcp-scope-legend">
          <div className="xcp-scope-legend-hdr">Style / Name</div>
          {win.items.map((item, idx) => {
            const color = item.color || XCP_SCOPE_PALETTE[idx % XCP_SCOPE_PALETTE.length];
            const lv = liveMap[item.symbol];
            return (
              <div
                key={item.symbol}
                className={`xcp-scope-legend-row ${item.visible ? "" : "muted"}`}
                onClick={() => onToggleVisible(item.symbol)}
                title={`${item.symbol}（点击切换显隐）`}
              >
                <span className="xcp-color-swatch" style={{ background: color }} />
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
    </div>
  );
});
