import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Blocks,
  Code2,
  Copy,
  Download,
  ExternalLink,
  Gauge as GaugeIcon,
  LayoutGrid,
  Play,
  Plus,
  RefreshCw,
  Save,
  Settings2,
  Sliders,
  Trash2,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import { useModuleUiState } from "../../utils/useModuleUiState";
import type {
  CustomModuleConfig,
  CustomModuleEvent,
  CustomRuntimeSnapshot,
  ModulePort,
  PanelBindingKind,
  PanelWidget,
  PanelWidgetKind,
  PortDirection,
  PortKind,
  PortSide,
  SysVarValue,
  TopologyNode,
} from "../../types/canx";

type TabMode = "run" | "designer" | "html" | "ports";

const WIDGET_PALETTE: Array<{
  kind: PanelWidgetKind;
  label: string;
  defaultW: number;
  defaultH: number;
  defaultBinding: PanelBindingKind;
  defaultColor: string;
}> = [
  { kind: "button", label: "按钮 Button", defaultW: 128, defaultH: 44, defaultBinding: "port_out", defaultColor: "#005fb8" },
  { kind: "toggle", label: "开关 Toggle", defaultW: 144, defaultH: 48, defaultBinding: "port_out", defaultColor: "#0f7b3e" },
  { kind: "slider", label: "滑块 Slider", defaultW: 224, defaultH: 64, defaultBinding: "port_out", defaultColor: "#005fb8" },
  { kind: "number_input", label: "数值输入 Input", defaultW: 168, defaultH: 58, defaultBinding: "port_out", defaultColor: "#005fb8" },
  { kind: "value_display", label: "数值显示 Display", defaultW: 168, defaultH: 68, defaultBinding: "port_in", defaultColor: "#005fb8" },
  { kind: "led", label: "指示灯 LED", defaultW: 120, defaultH: 68, defaultBinding: "port_in", defaultColor: "#16a34a" },
  { kind: "gauge", label: "仪表盘 Gauge", defaultW: 168, defaultH: 152, defaultBinding: "port_in", defaultColor: "#005fb8" },
  { kind: "label", label: "文本标签 Label", defaultW: 160, defaultH: 36, defaultBinding: "none", defaultColor: "#334155" },
  { kind: "log_box", label: "事件日志 LogBox", defaultW: 280, defaultH: 144, defaultBinding: "none", defaultColor: "#334155" },
];

function snap8(v: number): number {
  return Math.max(0, Math.round(v / 8) * 8);
}

function parseScalarValue(raw: string): unknown {
  const trimmed = raw.trim();
  if (trimmed === "true") return true;
  if (trimmed === "false") return false;
  if (trimmed !== "" && !Number.isNaN(Number(trimmed))) return Number(trimmed);
  try {
    if ((trimmed.startsWith("{") && trimmed.endsWith("}")) || (trimmed.startsWith("[") && trimmed.endsWith("]"))) {
      return JSON.parse(trimmed);
    }
  } catch {
    // keep string
  }
  return raw;
}

function toSysVarValue(val: unknown): SysVarValue {
  if (typeof val === "boolean") return { type: "bool", value: val };
  if (typeof val === "number") {
    return Number.isInteger(val) ? { type: "int", value: val } : { type: "float", value: val };
  }
  if (val && typeof val === "object" && !Array.isArray(val)) {
    const out: Record<string, SysVarValue> = {};
    for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
      out[k] = toSysVarValue(v);
    }
    return { type: "struct", value: out };
  }
  return { type: "string", value: String(val ?? "") };
}

function sysVarToPrimitive(sv: SysVarValue): unknown {
  if (sv.type === "struct") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(sv.value)) {
      out[k] = sysVarToPrimitive(v);
    }
    return out;
  }
  return sv.value;
}

function flattenSysVarPaths(svs: Array<{ name: string; group?: string; value: SysVarValue }>): Array<{ path: string; label: string }> {
  const out: Array<{ path: string; label: string }> = [];
  const walk = (prefix: string, val: SysVarValue, grp: string) => {
    if (val.type === "struct") {
      for (const [k, child] of Object.entries(val.value)) {
        walk(`${prefix}.${k}`, child, grp);
      }
    } else {
      out.push({ path: prefix, label: `[${grp}] ${prefix}` });
    }
  };
  for (const sv of svs) {
    const grp = sv.group || (sv.name.includes("::") ? sv.name.split("::")[0] : "General");
    walk(sv.name, sv.value, grp);
  }
  return out;
}

function lookupSysVarPath(svs: Array<{ name: string; value: SysVarValue }>, target: string): unknown {
  const exact = svs.find((s) => s.name === target);
  if (exact) return sysVarToPrimitive(exact.value);
  const dotIdx = target.indexOf(".");
  if (dotIdx > 0) {
    const rootName = target.slice(0, dotIdx);
    const rest = target.slice(dotIdx + 1).split(".");
    const root = svs.find((s) => s.name === rootName);
    if (!root) return undefined;
    let cur: unknown = sysVarToPrimitive(root.value);
    for (const part of rest) {
      if (cur && typeof cur === "object" && part in (cur as Record<string, unknown>)) {
        cur = (cur as Record<string, unknown>)[part];
      } else {
        return undefined;
      }
    }
    return cur;
  }
  return undefined;
}

/**
 * Inject the `window.canx` JS Bridge into a user's custom HTML document so it can run inside
 * a sandboxed iframe and seamlessly talk to CanX ports, Python logic, SysVars, and CAN buses.
 */
function buildInjectedHtml(rawHtml: string, bridgeToken: string): string {
  const bridgeScript = `<script>
(function() {
  const TOKEN = ${JSON.stringify(bridgeToken)};
  const state = {
    meta: { id: "", name: "", ports: [], connected_buses: [] },
    ports: {},
    sysvars: {},
    can_signals: {},
    ui_state: null,
    ready: false
  };
  const readyCbs = [];
  const portCbs = [];
  const stateCbs = [];
  const svCbs = [];
  let controlsRestored = false;
  const userTouchedControls = {};

  function post(type, payload) {
    window.parent.postMessage({ __canx_token: TOKEN, type, payload }, "*");
  }

  function getControlKey(el, idx) {
    const tag = el.tagName ? el.tagName.toLowerCase() : "";
    const type = (el.type || "").toLowerCase();
    if (
      tag === "input" &&
      (type === "hidden" ||
        type === "password" ||
        type === "file" ||
        type === "submit" ||
        type === "button" ||
        type === "reset")
    ) {
      return null;
    }
    if (el.id) return "id:" + el.id;
    if (el.name) return (type === "radio" ? "radio:" : "name:") + el.name;
    return "idx:" + idx;
  }

  function captureControls() {
    const out = {};
    const els = document.querySelectorAll("input, select, textarea");
    for (let i = 0; i < els.length; i++) {
      const el = els[i];
      const key = getControlKey(el, i);
      if (!key) continue;
      const tag = el.tagName.toLowerCase();
      const type = (el.type || "").toLowerCase();
      if (type === "checkbox") {
        out[key] = !!el.checked;
      } else if (type === "radio") {
        if (el.id) out[key] = !!el.checked;
        else if (el.checked) out[key] = el.value;
      } else if (tag === "select" && el.multiple) {
        const vals = [];
        for (let j = 0; j < el.options.length; j++) {
          if (el.options[j].selected) vals.push(el.options[j].value);
        }
        out[key] = vals;
      } else {
        out[key] = el.value;
      }
    }
    return out;
  }

  function applyControls(controls) {
    if (!controls || typeof controls !== "object") return;
    const els = document.querySelectorAll("input, select, textarea");
    for (let i = 0; i < els.length; i++) {
      const el = els[i];
      const key = getControlKey(el, i);
      if (!key || !(key in controls) || userTouchedControls[key]) continue;
      const val = controls[key];
      const tag = el.tagName.toLowerCase();
      const type = (el.type || "").toLowerCase();
      if (type === "checkbox") {
        el.checked = !!val;
      } else if (type === "radio") {
        if (el.id) el.checked = !!val;
        else el.checked = el.value === String(val);
      } else if (tag === "select" && el.multiple && Array.isArray(val)) {
        for (let j = 0; j < el.options.length; j++) {
          el.options[j].selected = val.indexOf(el.options[j].value) >= 0;
        }
      } else if (val !== undefined && val !== null) {
        el.value = String(val);
      }
    }
    controlsRestored = true;
  }

  function handleControlActivity(ev) {
    const target = ev && ev.target;
    if (!target || !target.matches || !target.matches("input, select, textarea")) return;
    const els = document.querySelectorAll("input, select, textarea");
    for (let i = 0; i < els.length; i++) {
      if (els[i] === target) {
        const key = getControlKey(target, i);
        if (key) userTouchedControls[key] = true;
        break;
      }
    }
    post("iframe_controls", { controls: captureControls() });
  }

  function flushControlsOnHide() {
    if (Object.keys(userTouchedControls).length > 0) {
      post("iframe_controls", { controls: captureControls() });
    }
  }

  document.addEventListener("input", handleControlActivity, true);
  document.addEventListener("change", handleControlActivity, true);
  window.addEventListener("pagehide", flushControlsOnHide);
  document.addEventListener("visibilitychange", function() {
    if (document.visibilityState === "hidden") {
      flushControlsOnHide();
    }
  });

  window.addEventListener("message", function(ev) {
    const d = ev.data;
    if (!d || d.__canx_token !== TOKEN) return;
    if (d.type === "snapshot") {
      const wasReady = state.ready;
      const prevUiJson = wasReady ? JSON.stringify(state.ui_state) : null;
      state.meta = d.payload.meta || state.meta;
      state.ports = d.payload.ports || {};
      state.sysvars = d.payload.sysvars || {};
      state.can_signals = d.payload.can_signals || {};
      if (d.payload.ui_state !== undefined) {
        state.ui_state = d.payload.ui_state;
      }
      if (!state.ready) {
        state.ready = true;
        readyCbs.forEach(fn => { try { fn(state.meta); } catch (e) { console.error(e); } });
      } else if (
        d.payload.ui_state !== undefined &&
        d.payload.ui_state !== null &&
        JSON.stringify(d.payload.ui_state) !== prevUiJson
      ) {
        stateCbs.forEach(fn => { try { fn(state.ui_state); } catch (e) {} });
      }
      if (!controlsRestored && d.payload.iframe_controls && typeof d.payload.iframe_controls === "object") {
        const savedControls = d.payload.iframe_controls;
        applyControls(savedControls);
        setTimeout(function() { applyControls(savedControls); }, 50);
      }
      svCbs.forEach(fn => { try { fn(state.sysvars); } catch (e) {} });
    } else if (d.type === "restore_controls") {
      applyControls(d.payload);
    } else if (d.type === "request_controls") {
      post("iframe_controls_sync", {
        controls: captureControls(),
        reqId: d.payload && d.payload.reqId
      });
    } else if (d.type === "port_event") {
      const { port, value } = d.payload;
      state.ports[port] = value;
      portCbs.forEach(item => {
        if (item.port === "*" || item.port === port) {
          try { item.fn(port, value); } catch (e) { console.error(e); }
        }
      });
    } else if (d.type === "ui_state") {
      state.ui_state = d.payload;
      stateCbs.forEach(fn => { try { fn(d.payload); } catch (e) { console.error(e); } });
    }
  });

  window.canx = {
    getMeta: () => state.meta,
    getPort: (name) => state.ports[name],
    getAllPorts: () => Object.assign({}, state.ports),
    emitPort: (port, value) => {
      state.ports[port] = value;
      post("emit_port", { port, value });
    },
    sendAction: (action, payload) => post("ui_action", { action, payload: payload ?? null }),
    getUiState: () => state.ui_state,
    setUiState: (nextState) => {
      state.ui_state = nextState;
      post("set_ui_state", { ui_state: nextState });
    },
    getSysVars: () => Object.assign({}, state.sysvars),
    getSysVar: (name) => {
      if (name in state.sysvars) return state.sysvars[name];
      const idx = name.indexOf(".");
      if (idx > 0) {
        let cur = state.sysvars[name.slice(0, idx)];
        for (const p of name.slice(idx + 1).split(".")) {
          if (cur && typeof cur === "object" && p in cur) cur = cur[p];
          else return undefined;
        }
        return cur;
      }
      return undefined;
    },
    setSysVar: (name, value) => {
      state.sysvars[name] = value;
      post("set_sysvar", { name, value });
    },
    getCanSignals: () => Object.assign({}, state.can_signals),
    sendCanSignal: (busId, message, signals) => post("send_can_signal", { busId, message, signals }),
    sendCanFrame: (busId, id, data, isExtended, isFd) =>
      post("send_can_frame", { busId, id, data, isExtended: !!isExtended, isFd: !!isFd }),
    onReady: (fn) => {
      if (state.ready) { try { fn(state.meta); } catch (e) {} }
      else readyCbs.push(fn);
    },
    onPort: (port, fn) => portCbs.push({ port, fn }),
    onState: (fn) => stateCbs.push(fn),
    onSysVar: (fn) => svCbs.push(fn),
  };

  window.addEventListener("DOMContentLoaded", function() {
    post("iframe_ready", {});
  });
})();
</script>`;

  if (rawHtml.includes("</head>")) {
    return rawHtml.replace("</head>", `${bridgeScript}\n</head>`);
  }
  if (rawHtml.includes("<body")) {
    return rawHtml.replace("<body", `${bridgeScript}\n<body`);
  }
  return `${bridgeScript}\n${rawHtml}`;
}

/**
 * Export the dragged Panel Designer widgets into a clean standalone HTML/CSS/JS file powered by `window.canx`.
 */
function exportPanelToHtml(moduleName: string, widgets: PanelWidget[]): string {
  const widgetsJson = JSON.stringify(widgets, null, 2);
  return `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <title>${moduleName}</title>
  <style>
    * { box-sizing: border-box; }
    body { margin: 0; background: #f4f6f9; font-family: "Segoe UI", system-ui, sans-serif; font-size: 12px; color: #161c24; }
    #stage { position: relative; min-height: 100vh; padding: 12px; }
    .w { position: absolute; background: #fff; border: 1px solid #c5cdd8; border-radius: 3px; padding: 6px 8px; display: flex; flex-direction: column; justify-content: center; }
    .w-lbl { font-size: 11px; color: #526072; margin-bottom: 4px; font-weight: 600; }
    .w-val { font-family: Consolas, monospace; font-size: 18px; font-weight: 700; color: #005fb8; }
    button.act { width: 100%; height: 100%; border: none; border-radius: 2px; color: #fff; font-weight: 600; cursor: pointer; }
  </style>
</head>
<body>
  <div id="stage"></div>
  <script>
    const WIDGETS = ${widgetsJson};
    const stage = document.getElementById("stage");
    const refs = {};

    function writeBinding(w, val) {
      if (w.binding_kind === "port_out" && w.binding_target) window.canx.emitPort(w.binding_target, val);
      else if (w.binding_kind === "sys_var" && w.binding_target) window.canx.setSysVar(w.binding_target, val);
      else window.canx.sendAction(w.label || w.id, val);
    }

    function readBinding(w) {
      if (w.binding_kind === "port_in" || w.binding_kind === "port_out") return window.canx.getPort(w.binding_target);
      if (w.binding_kind === "sys_var") return window.canx.getSysVar(w.binding_target);
      if (w.binding_kind === "can_signal") return window.canx.getCanSignals()[w.binding_target];
      return undefined;
    }

    WIDGETS.forEach(w => {
      const el = document.createElement("div");
      el.className = "w";
      el.style.left = w.x + "px";
      el.style.top = w.y + "px";
      el.style.width = w.w + "px";
      el.style.height = w.h + "px";
      if (w.kind === "button") {
        el.style.padding = "3px";
        const b = document.createElement("button");
        b.className = "act";
        b.style.background = w.color || "#005fb8";
        b.textContent = w.label;
        b.onclick = () => writeBinding(w, Number.isNaN(Number(w.on_value)) ? w.on_value : Number(w.on_value));
        el.appendChild(b);
      } else if (w.kind === "slider") {
        el.innerHTML = '<div class="w-lbl">' + w.label + ' <span class="sv"></span></div><input type="range" min="' + w.min + '" max="' + w.max + '" step="' + w.step + '" />';
        const inp = el.querySelector("input");
        const sv = el.querySelector(".sv");
        inp.oninput = () => { sv.textContent = inp.value + " " + (w.unit || ""); writeBinding(w, Number(inp.value)); };
        refs[w.id] = { inp, sv };
      } else {
        el.innerHTML = '<div class="w-lbl">' + w.label + '</div><div class="w-val">--</div>';
        refs[w.id] = { valEl: el.querySelector(".w-val") };
      }
      stage.appendChild(el);
    });

    function refresh() {
      WIDGETS.forEach(w => {
        const v = readBinding(w);
        if (refs[w.id]?.valEl && v !== undefined) {
          refs[w.id].valEl.textContent = String(v) + (w.unit ? " " + w.unit : "");
        }
      });
    }

    window.canx.onReady(refresh);
    window.canx.onPort("*", refresh);
    window.canx.onSysVar(refresh);
  </script>
</body>
</html>
`;
}

const TAB_LABELS: Record<TabMode, string> = {
  run: "运行视图",
  designer: "可视化拖拽设计器",
  html: "HTML/JS 源码",
  ports: "接口与属性",
};

type PendingNavigation =
  | { kind: "tab"; fromTab: TabMode; toTab: TabMode }
  | { kind: "close" };

/**
 * SVG precision industrial gauge used in both Run view and Panel Designer.
 * Uses concentric fixed <circle> elements with stroke-dasharray/stroke-dashoffset
 * instead of endpoint-parameterized SVG arc paths (`A r r ...`), eliminating
 * endpoint-rounding circle-center drift and large-arc-flag jumps around 75% (180 deg),
 * while enabling silky GPU-friendly CSS transitions on both arc and needle.
 */
const GAUGE_CX = 60;
const GAUGE_CY = 60;
const GAUGE_R = 42;
const GAUGE_START_DEG = 150; // -210 deg (7 o'clock)
const GAUGE_SWEEP_DEG = 240; // clockwise 240 deg to +30 deg (5 o'clock)
const GAUGE_CIRCUMFERENCE = 2 * Math.PI * GAUGE_R;
const GAUGE_ARC_LEN = GAUGE_CIRCUMFERENCE * (GAUGE_SWEEP_DEG / 360);
const GAUGE_TICKS = [0, 0.25, 0.5, 0.75, 1].map((t) => {
  const rad = (((-210 + t * GAUGE_SWEEP_DEG) * Math.PI) / 180);
  const cos = Math.cos(rad);
  const sin = Math.sin(rad);
  return {
    t,
    x1: GAUGE_CX + cos * (GAUGE_R - 7.5),
    y1: GAUGE_CY + sin * (GAUGE_R - 7.5),
    x2: GAUGE_CX + cos * (GAUGE_R - 11),
    y2: GAUGE_CY + sin * (GAUGE_R - 11),
  };
});

const MiniGauge: React.FC<{
  value: number;
  min: number;
  max: number;
  unit: string;
  color: string;
  animate?: boolean;
}> = React.memo(({ value, min, max, unit, color, animate = true }) => {
  const span = max - min || 1;
  const clampedVal = Number.isFinite(value) ? value : min;
  const pct = Math.max(0, Math.min(1, (clampedVal - min) / span));
  const needleDeg = -210 + pct * GAUGE_SWEEP_DEG;
  const dashOffset = GAUGE_ARC_LEN * (1 - pct);

  return (
    <svg
      viewBox="0 0 120 100"
      preserveAspectRatio="xMidYMid meet"
      style={{ width: "100%", height: "100%", display: "block" }}
    >
      {/* Invariant Background Track Circle */}
      <circle
        cx={GAUGE_CX}
        cy={GAUGE_CY}
        r={GAUGE_R}
        fill="none"
        stroke="#dce2ea"
        strokeWidth={8}
        strokeLinecap="round"
        strokeDasharray={`${GAUGE_ARC_LEN} ${GAUGE_CIRCUMFERENCE}`}
        strokeDashoffset={0}
        transform={`rotate(${GAUGE_START_DEG} ${GAUGE_CX} ${GAUGE_CY})`}
      />
      {/* Concentric Value Arc — zero endpoint re-fitting, zero center wobble */}
      <circle
        cx={GAUGE_CX}
        cy={GAUGE_CY}
        r={GAUGE_R}
        fill="none"
        stroke={color || "#005fb8"}
        strokeWidth={8}
        strokeLinecap="round"
        strokeDasharray={`${GAUGE_ARC_LEN} ${GAUGE_CIRCUMFERENCE}`}
        strokeDashoffset={dashOffset}
        transform={`rotate(${GAUGE_START_DEG} ${GAUGE_CX} ${GAUGE_CY})`}
        className={animate ? "cm-gauge-arc-live" : undefined}
        style={{ opacity: pct > 0.002 ? 1 : 0 }}
      />
      {/* Precision Dial Ticks */}
      {GAUGE_TICKS.map((tk) => (
        <line
          key={tk.t}
          x1={tk.x1}
          y1={tk.y1}
          x2={tk.x2}
          y2={tk.y2}
          stroke="#94a3b8"
          strokeWidth={1.3}
          strokeLinecap="round"
        />
      ))}
      {/* Center-Anchored Tapered Needle */}
      <g transform={`translate(${GAUGE_CX}, ${GAUGE_CY})`}>
        <g
          className={animate ? "cm-gauge-needle-live" : undefined}
          style={{ transform: `rotate(${needleDeg}deg)`, transformOrigin: "0px 0px" }}
        >
          <polygon points={`-7,-1.7 ${GAUGE_R - 8},0 -7,1.7`} fill="#1e293b" />
        </g>
        <circle cx={0} cy={0} r={4.5} fill="#1e293b" />
        <circle cx={0} cy={0} r={1.8} fill="#ffffff" />
      </g>
      <text
        x={GAUGE_CX}
        y={84}
        textAnchor="middle"
        fontSize={13}
        fontFamily="Consolas, monospace"
        fontWeight={700}
        fill="#161c24"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {Number.isFinite(value) ? value.toFixed(1) : "--"}
      </text>
      <text x={GAUGE_CX} y={96} textAnchor="middle" fontSize={9} fill="#64748b">
        {unit || `${min}..${max}`}
      </text>
    </svg>
  );
});

/** Smooth optimistic range slider so dragging never fights async IPC / polling snapshots */
const PanelSliderWidget: React.FC<{
  widget: PanelWidget;
  externalVal: number;
  interactive: boolean;
  onCommit: (val: number) => void;
}> = ({ widget, externalVal, interactive, onCommit }) => {
  const safeExternal = Number.isFinite(externalVal) ? externalVal : widget.min;
  const [localVal, setLocalVal] = useState<number>(safeExternal);
  const [isDragging, setIsDragging] = useState(false);
  const holdUntilRef = useRef<number>(0);
  const lastEmitRef = useRef<number>(0);
  const pendingTimerRef = useRef<number | null>(null);
  const latestValRef = useRef<number>(safeExternal);

  useEffect(() => {
    if (!isDragging && Date.now() >= holdUntilRef.current) {
      setLocalVal(safeExternal);
      latestValRef.current = safeExternal;
    }
  }, [safeExternal, isDragging]);

  useEffect(() => {
    return () => {
      if (pendingTimerRef.current !== null) window.clearTimeout(pendingTimerRef.current);
    };
  }, []);

  const emitThrottled = (nextVal: number, immediate = false) => {
    latestValRef.current = nextVal;
    const now = Date.now();
    if (immediate || now - lastEmitRef.current >= 45) {
      if (pendingTimerRef.current !== null) {
        window.clearTimeout(pendingTimerRef.current);
        pendingTimerRef.current = null;
      }
      lastEmitRef.current = now;
      onCommit(nextVal);
      return;
    }
    if (pendingTimerRef.current === null) {
      pendingTimerRef.current = window.setTimeout(() => {
        pendingTimerRef.current = null;
        lastEmitRef.current = Date.now();
        onCommit(latestValRef.current);
      }, 45);
    }
  };

  const displayVal = interactive ? localVal : widget.min;
  const span = widget.max - widget.min || 1;
  const pct = Math.max(0, Math.min(100, ((displayVal - widget.min) / span) * 100));
  const accent = widget.color || "#005fb8";

  return (
    <div style={{ display: "flex", flexDirection: "column", justifyContent: "center", gap: 5, width: "100%", height: "100%", padding: "2px 8px" }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", fontSize: 11 }}>
        <span style={{ fontWeight: 600 }}>{widget.label}</span>
        <span className="cm-tabular" style={{ fontFamily: "var(--font-mono)", color: accent, fontWeight: 700 }}>
          {displayVal} {widget.unit}
        </span>
      </div>
      <div className="cm-slider-wrap">
        <div className="cm-slider-track">
          <div
            className={`cm-slider-fill ${!isDragging && interactive ? "cm-slider-fill-smooth" : ""}`}
            style={{ width: `${pct}%`, background: accent }}
          />
        </div>
        <input
          className="cm-slider-input"
          type="range"
          min={widget.min}
          max={widget.max}
          step={widget.step || 1}
          value={displayVal}
          disabled={!interactive}
          style={{ ["--slider-accent" as string]: accent }}
          onPointerDown={() => {
            if (!interactive) return;
            setIsDragging(true);
            holdUntilRef.current = Date.now() + 600;
          }}
          onPointerUp={() => {
            if (!interactive) return;
            setIsDragging(false);
            holdUntilRef.current = Date.now() + 260;
            emitThrottled(latestValRef.current, true);
          }}
          onBlur={() => {
            setIsDragging(false);
          }}
          onChange={(e) => {
            if (!interactive) return;
            const v = Number(e.target.value);
            setLocalVal(v);
            holdUntilRef.current = Date.now() + 300;
            emitThrottled(v, false);
          }}
        />
      </div>
    </div>
  );
};

/** Smooth optimistic sliding toggle switch */
const PanelToggleWidget: React.FC<{
  widget: PanelWidget;
  externalBool: boolean;
  interactive: boolean;
  onToggle: (nextBool: boolean) => void;
}> = ({ widget, externalBool, interactive, onToggle }) => {
  const [optimistic, setOptimistic] = useState<boolean | null>(null);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    if (optimistic !== null && externalBool === optimistic) {
      setOptimistic(null);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    }
  }, [externalBool, optimistic]);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    };
  }, []);

  const active = interactive ? (optimistic ?? externalBool) : false;
  const accent = widget.color || "#0f7b3e";

  return (
    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", width: "100%", height: "100%", padding: "0 8px", gap: 6 }}>
      <span style={{ fontWeight: 600, fontSize: 11, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {widget.label}
      </span>
      <button
        type="button"
        className="cm-toggle-btn"
        style={{ pointerEvents: interactive ? "auto" : "none" }}
        onClick={() => {
          if (!interactive) return;
          const next = !active;
          setOptimistic(next);
          if (timerRef.current !== null) window.clearTimeout(timerRef.current);
          timerRef.current = window.setTimeout(() => {
            setOptimistic(null);
            timerRef.current = null;
          }, 450);
          onToggle(next);
        }}
      >
        <span
          className="cm-toggle-track"
          style={{
            backgroundColor: active ? accent : "#d5dce6",
            borderColor: active ? accent : "#aeb8c6",
          }}
        >
          <span
            className="cm-toggle-thumb"
            style={{ transform: `translateX(${active ? 18 : 0}px)` }}
          />
        </span>
        <span className="cm-toggle-state" style={{ color: active ? accent : "#64748b" }}>
          {active ? "ON" : "OFF"}
        </span>
      </button>
    </div>
  );
};

/** Controlled numeric input that syncs with live values when not focused */
const PanelNumberInputWidget: React.FC<{
  widget: PanelWidget;
  externalVal: number;
  interactive: boolean;
  onCommit: (val: number) => void;
}> = ({ widget, externalVal, interactive, onCommit }) => {
  const safeExternal = Number.isFinite(externalVal) ? externalVal : 0;
  const [text, setText] = useState<string>(String(safeExternal));
  const [focused, setFocused] = useState(false);

  useEffect(() => {
    if (!focused) {
      setText(String(safeExternal));
    }
  }, [safeExternal, focused]);

  return (
    <div style={{ display: "flex", flexDirection: "column", justifyContent: "center", gap: 3, width: "100%", height: "100%", padding: "2px 6px" }}>
      <span style={{ fontSize: 11, fontWeight: 600, color: "var(--text-secondary)" }}>
        {widget.label} {widget.unit ? `(${widget.unit})` : ""}
      </span>
      <input
        className="input cm-tabular"
        type="number"
        step={widget.step || 1}
        value={interactive ? text : String(widget.min)}
        disabled={!interactive}
        onFocus={() => setFocused(true)}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (interactive && e.key === "Enter") {
            const parsed = Number(text);
            if (Number.isFinite(parsed)) onCommit(parsed);
            (e.target as HTMLInputElement).blur();
          }
        }}
        onBlur={() => {
          setFocused(false);
          if (!interactive) return;
          const parsed = Number(text);
          if (Number.isFinite(parsed)) onCommit(parsed);
        }}
        style={{ fontFamily: "var(--font-mono)", height: 24 }}
      />
    </div>
  );
};

interface CustomModuleUiState {
  tab: TabMode;
  eventLogOpen: boolean;
  designerZoom: number;
  selectedWidgetId: string | null;
  showSdkRef: boolean;
  iframe_controls: Record<string, unknown>;
}

const DEFAULT_CUSTOM_UI_STATE: CustomModuleUiState = {
  tab: "run",
  eventLogOpen: false,
  designerZoom: 1,
  selectedWidgetId: null,
  showSdkRef: false,
  iframe_controls: {},
};

export const CustomModulePanel: React.FC<{ nodeId?: string }> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const sysvars = useCanxStore((s) => s.sysvars);
  const measurementState = useCanxStore((s) => s.measurementState);
  const replays = useCanxStore((s) => s.replays);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const pushToast = useCanxStore((s) => s.pushToast);

  const node = useMemo(() => {
    if (!project) return null;
    const found = nodeId
      ? project.nodes.find((n) => n.id === nodeId && n.kind === "custom_module")
      : project.nodes.find((n) => n.kind === "custom_module");
    return found && found.kind === "custom_module" ? found : null;
  }, [project, nodeId]);

  const isDisabled = node?.config.enabled === false;
  const effectiveNodeId = node?.id ?? nodeId ?? "";

  const [uiState, setUiState, { loaded: uiLoaded, flush: flushUiState }] =
    useModuleUiState<CustomModuleUiState>(
      effectiveNodeId ? `panel::${effectiveNodeId}` : "",
      DEFAULT_CUSTOM_UI_STATE,
      { handleWindowClose: false }
    );

  const { tab, eventLogOpen, designerZoom, selectedWidgetId, showSdkRef, iframe_controls } = uiState;

  const setUiField = useCallback(
    <K extends keyof CustomModuleUiState>(
      field: K,
      valOrFn: CustomModuleUiState[K] | ((prev: CustomModuleUiState[K]) => CustomModuleUiState[K])
    ) => {
      setUiState((prev) => {
        const nextVal =
          typeof valOrFn === "function"
            ? (valOrFn as (p: CustomModuleUiState[K]) => CustomModuleUiState[K])(prev[field])
            : valOrFn;
        if (Object.is(prev[field], nextVal)) return prev;
        return { ...prev, [field]: nextVal };
      });
    },
    [setUiState]
  );

  const setTab = useCallback((v: TabMode) => setUiField("tab", v), [setUiField]);
  const setEventLogOpen = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("eventLogOpen", v), [setUiField]);
  const setDesignerZoom = useCallback((v: number | ((p: number) => number)) => setUiField("designerZoom", v), [setUiField]);
  const setSelectedWidgetId = useCallback(
    (v: string | null | ((p: string | null) => string | null)) => setUiField("selectedWidgetId", v),
    [setUiField]
  );
  const setShowSdkRef = useCallback((v: boolean | ((p: boolean) => boolean)) => setUiField("showSdkRef", v), [setUiField]);

  const anyReplayPlaying = useMemo(
    () => replays.some((r) => r.state === "playing"),
    [replays]
  );

  const [pendingNav, setPendingNav] = useState<PendingNavigation | null>(null);
  const [savingBeforeLeave, setSavingBeforeLeave] = useState(false);
  const [runtime, setRuntime] = useState<CustomRuntimeSnapshot | null>(null);
  const [persistedIframeUiState, setPersistedIframeUiState] = useState<unknown>(null);
  const [customUiLoaded, setCustomUiLoaded] = useState(false);
  const [eventLog, setEventLog] = useState<string[]>([]);
  const [availableSignals, setAvailableSignals] = useState<string[]>([]);

  // HTML Editor & Sandbox state
  const [htmlCode, setHtmlCode] = useState<string>("");
  const [savedHtmlCode, setSavedHtmlCode] = useState<string>("");
  const [iframeKey, setIframeKey] = useState(1);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const iframeReadyRef = useRef(false);
  const designerCanvasRef = useRef<HTMLDivElement | null>(null);
  const closingWindowRef = useRef(false);
  const pendingControlsSyncRef = useRef<{ reqId: string; resolve: () => void } | null>(null);
  const bridgeToken = useMemo(() => `canx_${nodeId ?? "cm"}_${Math.random().toString(36).slice(2, 8)}`, [nodeId]);

  // Panel Designer local editable draft
  const [draftWidgets, setDraftWidgets] = useState<PanelWidget[]>([]);

  // Ports & Meta draft
  const [draftName, setDraftName] = useState("");
  const [draftDesc, setDraftDesc] = useState("");
  const [draftUiMode, setDraftUiMode] = useState<"panel" | "html">("panel");
  const [draftEnablePy, setDraftEnablePy] = useState(true);
  const [draftPorts, setDraftPorts] = useState<ModulePort[]>([]);

  // Exact baseline dirty comparisons (prevents false positives from 0px click-jitter)
  const savedWidgetsJson = useMemo(
    () => JSON.stringify(node?.config.panel_widgets ?? []),
    [node?.config.panel_widgets]
  );
  const savedPortsBaselineJson = useMemo(
    () =>
      node
        ? JSON.stringify({
            name: node.name,
            description: node.config.description ?? "",
            ui_mode: node.config.ui_mode ?? "panel",
            enable_python: node.config.enable_python ?? true,
            ports: node.config.ports ?? [],
          })
        : "",
    [node]
  );

  const designerDirty = useMemo(
    () => Boolean(node) && JSON.stringify(draftWidgets) !== savedWidgetsJson,
    [node, draftWidgets, savedWidgetsJson]
  );
  const htmlDirty = htmlCode !== savedHtmlCode;
  const portsDirty = useMemo(
    () =>
      Boolean(node) &&
      JSON.stringify({
        name: draftName,
        description: draftDesc,
        ui_mode: draftUiMode,
        enable_python: draftEnablePy,
        ports: draftPorts,
      }) !== savedPortsBaselineJson,
    [node, draftName, draftDesc, draftUiMode, draftEnablePy, draftPorts, savedPortsBaselineJson]
  );

  const anyDirty = designerDirty || htmlDirty || portsDirty;
  const anyDirtyRef = useRef(false);
  anyDirtyRef.current = anyDirty;

  // Sync drafts cleanly on initial load or when saved node changes while local draft matches previous baseline
  const lastSyncedNodeIdRef = useRef<string | null>(null);
  const prevSavedWidgetsRef = useRef<string>("");
  const prevSavedPortsRef = useRef<string>("");

  useEffect(() => {
    if (!node) return;
    const prevNodeId = lastSyncedNodeIdRef.current;
    const isNewNode = prevNodeId !== node.id;
    if (isNewNode) {
      lastSyncedNodeIdRef.current = node.id;
      prevSavedWidgetsRef.current = savedWidgetsJson;
      prevSavedPortsRef.current = savedPortsBaselineJson;
      setDraftWidgets(node.config.panel_widgets ?? []);
      if (prevNodeId !== null) {
        setSelectedWidgetId(null);
      }
      setDraftName(node.name);
      setDraftDesc(node.config.description ?? "");
      setDraftUiMode(node.config.ui_mode ?? "panel");
      setDraftEnablePy(node.config.enable_python ?? true);
      setDraftPorts(node.config.ports ?? []);
      return;
    }

    if (prevSavedWidgetsRef.current !== savedWidgetsJson) {
      const wasClean = JSON.stringify(draftWidgets) === prevSavedWidgetsRef.current;
      prevSavedWidgetsRef.current = savedWidgetsJson;
      if (wasClean) {
        setDraftWidgets(node.config.panel_widgets ?? []);
      }
    }

    if (prevSavedPortsRef.current !== savedPortsBaselineJson) {
      const curPortsJson = JSON.stringify({
        name: draftName,
        description: draftDesc,
        ui_mode: draftUiMode,
        enable_python: draftEnablePy,
        ports: draftPorts,
      });
      const wasClean = curPortsJson === prevSavedPortsRef.current;
      prevSavedPortsRef.current = savedPortsBaselineJson;
      if (wasClean) {
        setDraftName(node.name);
        setDraftDesc(node.config.description ?? "");
        setDraftUiMode(node.config.ui_mode ?? "panel");
        setDraftEnablePy(node.config.enable_python ?? true);
        setDraftPorts(node.config.ports ?? []);
      }
    }
  }, [
    node,
    savedWidgetsJson,
    savedPortsBaselineJson,
    draftWidgets,
    draftName,
    draftDesc,
    draftUiMode,
    draftEnablePy,
    draftPorts,
  ]);

  // Load HTML file content
  const reloadHtml = useCallback(async () => {
    if (!node) return;
    try {
      const content = await api.readCustomHtml(node.id);
      setHtmlCode(content);
      setSavedHtmlCode(content);
      setIframeKey((k) => k + 1);
    } catch (e) {
      pushToast("error", `加载 HTML 失败: ${String(e)}`);
    }
  }, [node, pushToast]);

  useEffect(() => {
    iframeReadyRef.current = false;
  }, [iframeKey, tab, node?.config.ui_mode, node?.id]);

  useEffect(() => {
    if (!node) {
      setCustomUiLoaded(false);
      return;
    }
    let cancelled = false;
    setCustomUiLoaded(false);
    reloadHtml();
    api
      .getModuleUiState(node.id)
      .then((raw) => {
        if (!cancelled) {
          setPersistedIframeUiState(raw ?? null);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) {
          setCustomUiLoaded(true);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [node?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  // Fetch available DBC/SysVar signals only when needed (project change or entering Designer) — never in hot poll loop
  useEffect(() => {
    if (!node) return;
    let cancelled = false;
    api
      .listAvailableSignals()
      .then((sigs) => {
        if (!cancelled) setAvailableSignals(sigs);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [node?.id, project, tab]);

  // Non-overlapping runtime snapshot fetch (150ms while active & visible, 0 polling while idle/hidden)
  const refreshRuntimeSnapshot = useCallback(async () => {
    if (!node) return;
    try {
      const snap = await api.getCustomRuntime(node.id);
      setRuntime(snap);
    } catch {
      // ignore transient errors
    }
  }, [node]);

  useEffect(() => {
    if (!node) return;
    let cancelled = false;
    let timerId: number | null = null;
    const isLiveActive = measurementState === "running" || anyReplayPlaying;
    const shouldPoll = !isDisabled && isLiveActive && tab === "run";

    const scheduleNext = () => {
      if (cancelled || !shouldPoll) return;
      timerId = window.setTimeout(async () => {
        if (cancelled) return;
        if (document.visibilityState === "visible") {
          await refreshRuntimeSnapshot();
        }
        scheduleNext();
      }, 150);
    };

    if (document.visibilityState === "visible") {
      refreshRuntimeSnapshot().then(() => {
        scheduleNext();
      });
    } else {
      scheduleNext();
    }

    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        refreshRuntimeSnapshot();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      cancelled = true;
      if (timerId !== null) window.clearTimeout(timerId);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [node, tab, isDisabled, measurementState, anyReplayPlaying, refreshRuntimeSnapshot]);

  // Real-time CustomModuleEvent subscription (port_rx / port_tx / ui_state)
  useEffect(() => {
    if (!node) return;
    let unlisten: (() => void) | undefined;
    listen<CustomModuleEvent>("custom-module-event", (ev) => {
      const payload = ev.payload;
      if (payload.node_id !== node.id) return;
      if (payload.kind === "port_rx" || payload.kind === "port_tx") {
        const portName = payload.port ?? "";
        setRuntime((prev) =>
          prev
            ? { ...prev, ports: { ...prev.ports, [portName]: payload.value } }
            : prev
        );
        const ts = new Date().toLocaleTimeString();
        setEventLog((prev) => [
          ...prev.slice(-49),
          `[${ts}] ${payload.kind === "port_rx" ? "RX" : "TX"} ${portName} = ${JSON.stringify(payload.value)}`,
        ]);
        iframeRef.current?.contentWindow?.postMessage(
          { __canx_token: bridgeToken, type: "port_event", payload: { port: portName, value: payload.value } },
          "*"
        );
      } else if (payload.kind === "ui_state") {
        setPersistedIframeUiState(payload.value);
        setRuntime((prev) => (prev ? { ...prev, ui_state: payload.value } : prev));
        iframeRef.current?.contentWindow?.postMessage(
          { __canx_token: bridgeToken, type: "ui_state", payload: payload.value },
          "*"
        );
      }
    }).then((fn) => {
      unlisten = fn;
    });

    return () => {
      if (unlisten) unlisten();
    };
  }, [node, bridgeToken]);

  const captureAndFlushBeforeClose = useCallback(async () => {
    const iframeWin = iframeRef.current?.contentWindow;
    if (iframeWin) {
      const reqId = `${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
      await new Promise<void>((resolve) => {
        const timer = window.setTimeout(() => {
          if (pendingControlsSyncRef.current?.reqId === reqId) {
            pendingControlsSyncRef.current = null;
          }
          resolve();
        }, 120);
        pendingControlsSyncRef.current = {
          reqId,
          resolve: () => {
            window.clearTimeout(timer);
            resolve();
          },
        };
        try {
          iframeWin.postMessage({ __canx_token: bridgeToken, type: "request_controls", payload: { reqId } }, "*");
        } catch {
          window.clearTimeout(timer);
          pendingControlsSyncRef.current = null;
          resolve();
        }
      });
    }
    await flushUiState();
  }, [bridgeToken, flushUiState]);

  const captureAndFlushRef = useRef(captureAndFlushBeforeClose);
  captureAndFlushRef.current = captureAndFlushBeforeClose;

  // Intercept standalone window close: flush UI state cleanly & prompt if unsaved edits exist
  useEffect(() => {
    let unlistenClose: (() => void) | undefined;
    try {
      const win = getCurrentWindow();
      win
        .onCloseRequested(async (event) => {
          if (closingWindowRef.current) return;
          event.preventDefault();
          if (anyDirtyRef.current) {
            setPendingNav({ kind: "close" });
            return;
          }
          closingWindowRef.current = true;
          try {
            await captureAndFlushRef.current();
          } finally {
            await win.destroy().catch(() => {});
          }
        })
        .then((fn) => {
          unlistenClose = fn;
        })
        .catch(() => {});
    } catch {
      // Non-Tauri browser preview fallback
    }

    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      if (!closingWindowRef.current) {
        void flushUiState();
      }
      if (!anyDirtyRef.current) return;
      e.preventDefault();
      e.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);

    return () => {
      if (unlistenClose) unlistenClose();
      window.removeEventListener("beforeunload", onBeforeUnload);
    };
  }, [flushUiState]);

  // Push latest snapshot into HTML sandbox iframe only once both iframe & persisted UI states are ready
  const pushSnapshotToIframe = useCallback(() => {
    if (
      !node ||
      !iframeRef.current?.contentWindow ||
      !iframeReadyRef.current ||
      !customUiLoaded ||
      !uiLoaded
    ) {
      return;
    }
    const svMap: Record<string, unknown> = {};
    for (const sv of sysvars) {
      svMap[sv.name] = sysVarToPrimitive(sv.value);
    }
    iframeRef.current.contentWindow.postMessage(
      {
        __canx_token: bridgeToken,
        type: "snapshot",
        payload: {
          meta: {
            id: node.id,
            name: node.name,
            ports: node.config.ports,
            connected_buses: runtime?.connected_buses ?? [],
          },
          ports: runtime?.ports ?? {},
          sysvars: svMap,
          can_signals: runtime?.can_signals ?? {},
          ui_state: runtime?.ui_state ?? persistedIframeUiState ?? null,
          iframe_controls: iframe_controls,
        },
      },
      "*"
    );
  }, [node, runtime, sysvars, bridgeToken, persistedIframeUiState, customUiLoaded, uiLoaded, iframe_controls]);

  useEffect(() => {
    pushSnapshotToIframe();
  }, [pushSnapshotToIframe]);

  // Listen to messages coming OUT of the sandboxed HTML iframe
  useEffect(() => {
    if (!node) return;
    const onMessage = async (ev: MessageEvent) => {
      const d = ev.data;
      if (!d || d.__canx_token !== bridgeToken) return;
      try {
        if (d.type === "iframe_ready") {
          iframeReadyRef.current = true;
          pushSnapshotToIframe();
        } else if (d.type === "iframe_controls") {
          const controls = d.payload?.controls;
          if (controls && typeof controls === "object") {
            setUiField("iframe_controls", controls as Record<string, unknown>);
          }
        } else if (d.type === "iframe_controls_sync") {
          const controls = d.payload?.controls;
          if (controls && typeof controls === "object") {
            setUiField("iframe_controls", controls as Record<string, unknown>);
          }
          if (
            pendingControlsSyncRef.current &&
            (!d.payload?.reqId || pendingControlsSyncRef.current.reqId === d.payload.reqId)
          ) {
            const done = pendingControlsSyncRef.current.resolve;
            pendingControlsSyncRef.current = null;
            done();
          }
        } else if (d.type === "set_ui_state") {
          const nextUi = d.payload?.ui_state ?? null;
          setPersistedIframeUiState(nextUi);
          setRuntime((prev) => (prev ? { ...prev, ui_state: nextUi } : prev));
          await api.setModuleUiState(node.id, nextUi);
        } else if (d.type === "emit_port") {
          await api.emitCustomPort(node.id, d.payload.port, d.payload.value);
        } else if (d.type === "ui_action") {
          await api.sendCustomUiAction(node.id, d.payload.action, d.payload.payload);
        } else if (d.type === "set_sysvar") {
          await api.setSysvar(d.payload.name, toSysVarValue(d.payload.value));
        } else if (d.type === "send_can_signal") {
          await api.sendManualSignal(d.payload.busId, d.payload.message, d.payload.signals);
        } else if (d.type === "send_can_frame") {
          await api.sendManualFrame(
            d.payload.busId,
            d.payload.id,
            d.payload.data,
            d.payload.isExtended,
            d.payload.isFd
          );
        }
      } catch (e) {
        pushToast("error", `HTML SDK 调用失败: ${String(e)}`);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [node, bridgeToken, pushSnapshotToIframe, pushToast, setUiField]);

  const injectedSrcDoc = useMemo(
    () => buildInjectedHtml(htmlCode, bridgeToken),
    [htmlCode, bridgeToken]
  );

  // --- Save & Discard helpers ---
  const commitNodeConfig = useCallback(
    async (
      nextName: string,
      nextConfig: CustomModuleConfig,
      toastMsg: string
    ): Promise<boolean> => {
      if (!node) return false;
      const updated: TopologyNode = {
        ...node,
        name: nextName.trim() || node.name,
        kind: "custom_module",
        config: nextConfig,
      };
      try {
        await upsertNode(updated);
        pushToast("success", toastMsg);
        return true;
      } catch (e) {
        pushToast("error", `保存失败: ${String(e)}`);
        return false;
      }
    },
    [node, upsertNode, pushToast]
  );

  const handleSavePorts = useCallback(async (): Promise<boolean> => {
    if (!node) return false;
    return commitNodeConfig(
      draftName,
      {
        ...node.config,
        description: draftDesc,
        ui_mode: draftUiMode,
        enable_python: draftEnablePy,
        ports: draftPorts,
      },
      "已保存接口与模组属性（画布接线柱已更新）"
    );
  }, [node, draftName, draftDesc, draftUiMode, draftEnablePy, draftPorts, commitNodeConfig]);

  const handleSaveDesigner = useCallback(async (): Promise<boolean> => {
    if (!node) return false;
    return commitNodeConfig(
      node.name,
      { ...node.config, panel_widgets: draftWidgets },
      "已保存可视化面板布局"
    );
  }, [node, draftWidgets, commitNodeConfig]);

  const handleSaveHtml = useCallback(async (): Promise<boolean> => {
    if (!node) return false;
    try {
      await api.writeCustomHtml(node.id, htmlCode);
      setSavedHtmlCode(htmlCode);
      setIframeKey((k) => k + 1);
      pushToast("success", "已保存 HTML 并热重载");
      return true;
    } catch (e) {
      pushToast("error", String(e));
      return false;
    }
  }, [node, htmlCode, pushToast]);

  const discardTabDraft = useCallback(
    (which: TabMode | "all") => {
      if (!node) return;
      if (which === "designer" || which === "all") {
        setDraftWidgets(node.config.panel_widgets ?? []);
        setSelectedWidgetId(null);
      }
      if (which === "html" || which === "all") {
        setHtmlCode(savedHtmlCode);
      }
      if (which === "ports" || which === "all") {
        setDraftName(node.name);
        setDraftDesc(node.config.description ?? "");
        setDraftUiMode(node.config.ui_mode ?? "panel");
        setDraftEnablePy(node.config.enable_python ?? true);
        setDraftPorts(node.config.ports ?? []);
      }
    },
    [node, savedHtmlCode]
  );

  const isTabDirty = (t: TabMode): boolean => {
    if (t === "designer") return designerDirty;
    if (t === "html") return htmlDirty;
    if (t === "ports") return portsDirty;
    return false;
  };

  const requestTabChange = useCallback(
    async (nextTab: TabMode) => {
      if (nextTab === tab) return;
      if (
        (tab === "designer" && designerDirty) ||
        (tab === "html" && htmlDirty) ||
        (tab === "ports" && portsDirty)
      ) {
        setPendingNav({ kind: "tab", fromTab: tab, toTab: nextTab });
        return;
      }
      if (tab === "run") {
        await captureAndFlushBeforeClose();
      } else {
        await flushUiState();
      }
      setTab(nextTab);
    },
    [tab, designerDirty, htmlDirty, portsDirty, captureAndFlushBeforeClose, flushUiState, setTab]
  );

  const closeStandaloneWindowNow = async () => {
    closingWindowRef.current = true;
    await captureAndFlushBeforeClose();
    try {
      await getCurrentWindow().destroy();
    } catch {
      window.close();
    }
  };

  const handleConfirmSaveAndContinue = async () => {
    if (!pendingNav || !node) return;
    setSavingBeforeLeave(true);
    try {
      if (pendingNav.kind === "tab") {
        let ok = true;
        if (pendingNav.fromTab === "designer" && designerDirty) ok = await handleSaveDesigner();
        else if (pendingNav.fromTab === "html" && htmlDirty) ok = await handleSaveHtml();
        else if (pendingNav.fromTab === "ports" && portsDirty) ok = await handleSavePorts();
        if (ok) {
          const target = pendingNav.toTab;
          setPendingNav(null);
          setTab(target);
        }
      } else {
        // Save all dirty tabs cleanly before closing the window
        if (designerDirty || portsDirty) {
          const ok = await commitNodeConfig(
            portsDirty ? draftName : node.name,
            {
              ...node.config,
              ...(portsDirty
                ? {
                    description: draftDesc,
                    ui_mode: draftUiMode,
                    enable_python: draftEnablePy,
                    ports: draftPorts,
                  }
                : {}),
              ...(designerDirty ? { panel_widgets: draftWidgets } : {}),
            },
            "已保存未提交修改"
          );
          if (!ok) return;
        }
        if (htmlDirty) {
          const ok = await handleSaveHtml();
          if (!ok) return;
        }
        anyDirtyRef.current = false;
        setPendingNav(null);
        await closeStandaloneWindowNow();
      }
    } finally {
      setSavingBeforeLeave(false);
    }
  };

  const handleConfirmDiscardAndContinue = async () => {
    if (!pendingNav) return;
    if (pendingNav.kind === "tab") {
      discardTabDraft(pendingNav.fromTab);
      const target = pendingNav.toTab;
      setPendingNav(null);
      setTab(target);
    } else {
      discardTabDraft("all");
      anyDirtyRef.current = false;
      setPendingNav(null);
      await closeStandaloneWindowNow();
    }
  };

  const deleteWidget = useCallback((id: string) => {
    setDraftWidgets((prev) => prev.filter((w) => w.id !== id));
    setSelectedWidgetId((cur) => (cur === id ? null : cur));
  }, []);

  // Keyboard shortcuts for Panel Designer (Delete/Backspace to delete selected widget, Esc to deselect, Ctrl+S to save)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (pendingNav) {
        if (e.key === "Escape") {
          e.preventDefault();
          setPendingNav(null);
        }
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        if (tab === "designer" && designerDirty) {
          e.preventDefault();
          e.stopPropagation();
          handleSaveDesigner();
          return;
        }
        if (tab === "ports" && portsDirty) {
          e.preventDefault();
          e.stopPropagation();
          handleSavePorts();
          return;
        }
        if (tab === "html" && htmlDirty) {
          e.preventDefault();
          e.stopPropagation();
          handleSaveHtml();
          return;
        }
      }

      if (tab !== "designer") return;
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable ||
          target.closest(".scope-modal-backdrop"))
      ) {
        return;
      }

      if ((e.key === "Delete" || e.key === "Backspace") && selectedWidgetId) {
        e.preventDefault();
        deleteWidget(selectedWidgetId);
      } else if (e.key === "Escape" && selectedWidgetId) {
        setSelectedWidgetId(null);
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [
    tab,
    pendingNav,
    selectedWidgetId,
    designerDirty,
    portsDirty,
    htmlDirty,
    deleteWidget,
    handleSaveDesigner,
    handleSavePorts,
    handleSaveHtml,
  ]);

  if (!node) {
    return (
      <div className="panel-shell" style={{ padding: 24, color: "var(--text-secondary)" }}>
        未找到对应的自定义模组（请从主拓扑画布双击打开）。
      </div>
    );
  }

  const handleSwitchUiMode = async (mode: "panel" | "html") => {
    setDraftUiMode(mode);
    await commitNodeConfig(
      node.name,
      { ...node.config, ui_mode: mode },
      `运行界面已切换为：${mode === "panel" ? "可视化拖拽面板" : "自定义 HTML"}`
    );
  };

  const handleExportPanelToHtml = async () => {
    const generated = exportPanelToHtml(node.name, draftWidgets);
    setHtmlCode(generated);
    await api.writeCustomHtml(node.id, generated);
    setSavedHtmlCode(generated);
    setIframeKey((k) => k + 1);
    setDraftUiMode("html");
    await commitNodeConfig(
      node.name,
      { ...node.config, panel_widgets: draftWidgets, ui_mode: "html" },
      "已保存面板并导出为 ui/index.html，可自由二次开发"
    );
    setTab("html");
  };

  // --- Runtime widget binding read/write ---
  const readWidgetValue = (w: PanelWidget): unknown => {
    if (w.binding_kind === "port_in" || w.binding_kind === "port_out") {
      return runtime?.ports?.[w.binding_target];
    }
    if (w.binding_kind === "sys_var") {
      return lookupSysVarPath(sysvars, w.binding_target);
    }
    if (w.binding_kind === "can_signal") {
      return runtime?.can_signals?.[w.binding_target];
    }
    return undefined;
  };

  const writeWidgetValue = async (w: PanelWidget, val: unknown) => {
    try {
      if (w.binding_kind === "port_out" && w.binding_target) {
        await api.emitCustomPort(node.id, w.binding_target, val);
      } else if (w.binding_kind === "sys_var" && w.binding_target) {
        await api.setSysvar(w.binding_target, toSysVarValue(val));
      } else {
        await api.sendCustomUiAction(node.id, w.label || w.id, val);
      }
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  // --- Panel Designer Interactions (drag move & resize) ---
  const addWidget = (kind: PanelWidgetKind) => {
    const tpl = WIDGET_PALETTE.find((p) => p.kind === kind)!;
    const idx = draftWidgets.length;
    const defaultTarget =
      tpl.defaultBinding === "port_out"
        ? node.config.ports.find((p) => p.kind !== "can_bus" && p.direction !== "input")?.name ?? ""
        : tpl.defaultBinding === "port_in"
        ? node.config.ports.find((p) => p.kind !== "can_bus" && p.direction !== "output")?.name ?? ""
        : "";
    const w: PanelWidget = {
      id: `w_${Date.now().toString().slice(-5)}_${idx}`,
      kind,
      label: `${tpl.label.split(" ")[0]} ${idx + 1}`,
      x: snap8(24 + (idx % 4) * 32),
      y: snap8(24 + Math.floor(idx / 4) * 40),
      w: tpl.defaultW,
      h: tpl.defaultH,
      binding_kind: tpl.defaultBinding,
      binding_target: defaultTarget,
      min: 0,
      max: 100,
      step: 1,
      unit: "",
      on_value: "1",
      off_value: "0",
      color: tpl.defaultColor,
    };
    setDraftWidgets((prev) => [...prev, w]);
    setSelectedWidgetId(w.id);
    designerCanvasRef.current?.focus({ preventScroll: true });
  };

  const updateWidget = (id: string, patch: Partial<PanelWidget>) => {
    setDraftWidgets((prev) => prev.map((w) => (w.id === id ? { ...w, ...patch } : w)));
  };

  const startDragWidget = (w: PanelWidget, mode: "move" | "resize", e: React.PointerEvent) => {
    e.stopPropagation();
    e.preventDefault();
    const active = document.activeElement as HTMLElement | null;
    if (active && active !== designerCanvasRef.current) {
      active.blur();
    }
    designerCanvasRef.current?.focus({ preventScroll: true });
    setSelectedWidgetId(w.id);

    const startX = e.clientX;
    const startY = e.clientY;
    const origX = w.x;
    const origY = w.y;
    const origW = w.w;
    const origH = w.h;
    let lastX = origX;
    let lastY = origY;
    let lastW = origW;
    let lastH = origH;

    const onMove = (ev: PointerEvent) => {
      const scale = Math.max(0.25, designerZoom || 1);
      const dx = (ev.clientX - startX) / scale;
      const dy = (ev.clientY - startY) / scale;
      if (mode === "move") {
        const nx = snap8(origX + dx);
        const ny = snap8(origY + dy);
        if (nx !== lastX || ny !== lastY) {
          lastX = nx;
          lastY = ny;
          updateWidget(w.id, { x: nx, y: ny });
        }
      } else {
        const nw = Math.max(72, snap8(origW + dx));
        const nh = Math.max(32, snap8(origH + dy));
        if (nw !== lastW || nh !== lastH) {
          lastW = nw;
          lastH = nh;
          updateWidget(w.id, { w: nw, h: nh });
        }
      }
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  // --- Port Editor Helpers ---
  const addPort = (preset?: { name: string; kind: PortKind; direction: PortDirection; side: PortSide; read_only?: boolean }) => {
    const idx = draftPorts.length + 1;
    const p: ModulePort = {
      id: `p_${Date.now().toString().slice(-4)}_${idx}`,
      name: preset?.name ?? `port_${idx}`,
      kind: preset?.kind ?? "signal",
      direction: preset?.direction ?? "output",
      side: preset?.side ?? "right",
      unit: "",
      read_only: preset?.read_only ?? false,
    };
    setDraftPorts((prev) => [...prev, p]);
  };

  const updatePort = (id: string, patch: Partial<ModulePort>) => {
    setDraftPorts((prev) => prev.map((p) => (p.id === id ? { ...p, ...patch } : p)));
  };

  const removePort = (id: string) => {
    setDraftPorts((prev) => prev.filter((p) => p.id !== id));
  };

  const selectedWidget = draftWidgets.find((w) => w.id === selectedWidgetId) ?? null;
  const outputPorts = node.config.ports.filter((p) => p.kind !== "can_bus" && p.direction !== "input");
  const inputPorts = node.config.ports.filter((p) => p.kind !== "can_bus" && p.direction !== "output");

  // Shared widget renderer for both Live Run mode and Designer preview
  const renderWidgetContent = (w: PanelWidget, interactive: boolean) => {
    const rawVal = interactive ? readWidgetValue(w) : undefined;
    const numVal = typeof rawVal === "number" ? rawVal : Number(rawVal ?? 0);
    const boolVal = Boolean(rawVal && rawVal !== "0" && rawVal !== "false");

    switch (w.kind) {
      case "button":
        return (
          <button
            className="btn cm-widget-btn"
            style={{
              width: "100%",
              height: "100%",
              background: w.color || "#005fb8",
              borderColor: w.color || "#005fb8",
              color: "#ffffff",
              fontWeight: 600,
              justifyContent: "center",
              pointerEvents: interactive ? "auto" : "none",
            }}
            onClick={() => interactive && writeWidgetValue(w, parseScalarValue(w.on_value))}
          >
            {w.label}
          </button>
        );
      case "toggle":
        return (
          <PanelToggleWidget
            widget={w}
            externalBool={boolVal}
            interactive={interactive}
            onToggle={(nextBool) =>
              writeWidgetValue(w, parseScalarValue(nextBool ? w.on_value : w.off_value))
            }
          />
        );
      case "slider":
        return (
          <PanelSliderWidget
            widget={w}
            externalVal={Number.isFinite(numVal) ? numVal : w.min}
            interactive={interactive}
            onCommit={(val) => writeWidgetValue(w, val)}
          />
        );
      case "number_input":
        return (
          <PanelNumberInputWidget
            widget={w}
            externalVal={Number.isFinite(numVal) ? numVal : 0}
            interactive={interactive}
            onCommit={(val) => writeWidgetValue(w, val)}
          />
        );
      case "value_display":
        return (
          <div style={{ display: "flex", flexDirection: "column", justifyContent: "center", width: "100%", height: "100%", padding: "2px 8px" }}>
            <span style={{ fontSize: 10, color: "var(--text-muted)", fontWeight: 600 }}>{w.label}</span>
            <div className="cm-tabular" style={{ fontFamily: "var(--font-mono)", fontSize: 20, fontWeight: 700, color: w.color || "#005fb8", marginTop: 2 }}>
              {rawVal === undefined ? "--" : typeof rawVal === "number" ? rawVal.toFixed(2).replace(/\.00$/, "") : String(rawVal)}
              {w.unit && <span style={{ fontSize: 11, fontWeight: 500, color: "var(--text-muted)", marginLeft: 4 }}>{w.unit}</span>}
            </div>
          </div>
        );
      case "led":
        return (
          <div style={{ display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", gap: 5, width: "100%", height: "100%" }}>
            <div
              className="cm-led-bulb"
              style={{
                backgroundColor: boolVal ? w.color || "#16a34a" : "#cbd5e1",
                borderColor: boolVal ? "#1e293b" : "#64748b",
                boxShadow: boolVal
                  ? `0 0 12px ${w.color || "#16a34a"}, inset 0 -2px 4px rgba(0,0,0,0.22)`
                  : "inset 0 2px 3px rgba(0,0,0,0.18)",
              }}
            />
            <span style={{ fontSize: 11, fontWeight: 600 }}>{w.label}</span>
          </div>
        );
      case "gauge":
        return (
          <div style={{ display: "flex", flexDirection: "column", width: "100%", height: "100%", padding: 4 }}>
            <div style={{ fontSize: 11, fontWeight: 600, textAlign: "center", color: "var(--text-secondary)" }}>{w.label}</div>
            <div style={{ flex: 1, minHeight: 0 }}>
              <MiniGauge
                value={Number.isFinite(numVal) ? numVal : w.min}
                min={w.min}
                max={w.max}
                unit={w.unit}
                color={w.color}
                animate={interactive}
              />
            </div>
          </div>
        );
      case "label":
        return (
          <div style={{ display: "flex", alignItems: "center", padding: "0 8px", width: "100%", height: "100%", fontWeight: 700, fontSize: 13, color: w.color || "#161c24" }}>
            {w.label}
          </div>
        );
      case "log_box":
        return (
          <div style={{ display: "flex", flexDirection: "column", width: "100%", height: "100%", padding: 4 }}>
            <div style={{ fontSize: 10, fontWeight: 600, color: "var(--text-muted)", marginBottom: 3 }}>{w.label}</div>
            <pre
              style={{
                flex: 1,
                margin: 0,
                background: "#161c24",
                color: "#e2e8f0",
                fontFamily: "var(--font-mono)",
                fontSize: 10,
                padding: 5,
                overflow: "auto",
                borderRadius: 2,
              }}
            >
              {eventLog.length > 0 ? eventLog.join("\n") : "等待端口/事件数据..."}
            </pre>
          </div>
        );
    }
  };

  return (
    <div className="panel-shell" style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      {/* Industrial Toolbar Header */}
      <div className="panel-header" style={{ justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Blocks size={15} color="#005fb8" />
          <span style={{ fontWeight: 700 }}>{node.name}</span>
          <span className="pill pill-blue">{node.config.ports.length} Ports</span>
          <div className="divider-v" />
          <button className={`btn btn-sm ${tab === "run" ? "btn-primary" : ""}`} onClick={() => requestTabChange("run")}>
            <Play size={12} /> 运行视图
          </button>
          <button className={`btn btn-sm ${tab === "designer" ? "btn-primary" : ""}`} onClick={() => requestTabChange("designer")}>
            <LayoutGrid size={12} /> 可视化拖拽设计器{isTabDirty("designer") ? " *" : ""}
          </button>
          <button className={`btn btn-sm ${tab === "html" ? "btn-primary" : ""}`} onClick={() => requestTabChange("html")}>
            <Code2 size={12} /> HTML/JS 源码{isTabDirty("html") ? " *" : ""}
          </button>
          <button className={`btn btn-sm ${tab === "ports" ? "btn-primary" : ""}`} onClick={() => requestTabChange("ports")}>
            <Settings2 size={12} /> 接口与属性{isTabDirty("ports") ? " *" : ""}
          </button>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <button
            className={`btn btn-sm ${eventLogOpen ? "btn-primary" : ""}`}
            onClick={() => setEventLogOpen((v) => !v)}
            title="展开/折叠底部端口事件日志"
          >
            事件日志 ({eventLog.length})
          </button>
          <span style={{ fontSize: 11, color: "var(--text-muted)" }}>运行UI:</span>
          <select
            className="select"
            value={node.config.ui_mode}
            onChange={(e) => handleSwitchUiMode(e.target.value as "panel" | "html")}
            style={{ height: 24 }}
          >
            <option value="panel">可视化 Panel</option>
            <option value="html">自定义 HTML</option>
          </select>
          <button
            className="btn btn-sm"
            onClick={() => api.openInIde(node.config.script_path).then((m) => pushToast("success", m)).catch((e) => pushToast("error", String(e)))}
            title={`在外部 IDE 打开 ${node.config.script_path}`}
          >
            <ExternalLink size={12} /> 打开 logic.py
          </button>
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
          <span>模组已停用 — 运行态端口与脚本通信已暂停，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}

      {/* TAB 1: LIVE RUN VIEW (Panel Mode OR Sandboxed HTML Mode) */}
      {tab === "run" && (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column", background: "#f4f6f9" }}>
          {node.config.ui_mode === "panel" ? (
            <div style={{ flex: 1, position: "relative", overflow: "auto", padding: 12 }}>
              {node.config.panel_widgets.length === 0 ? (
                <div
                  style={{
                    height: "100%",
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "center",
                    justifyContent: "center",
                    gap: 10,
                    color: "var(--text-secondary)",
                  }}
                >
                  <Sliders size={28} color="#94a3b8" />
                  <div style={{ fontWeight: 600 }}>当前可视化面板为空</div>
                  <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                    可先在「接口与属性」定义输入/输出端口，再到「可视化拖拽设计器」拖入按钮/滑块/仪表盘，或切到「自定义 HTML」模式编写界面。
                  </div>
                  <div style={{ display: "flex", gap: 8 }}>
                    <button className="btn btn-primary" onClick={() => requestTabChange("ports")}>
                      1. 编辑自定义接口
                    </button>
                    <button className="btn" onClick={() => requestTabChange("designer")}>
                      2. 打开拖拽设计器
                    </button>
                    <button className="btn" onClick={() => handleSwitchUiMode("html")}>
                      切换为 HTML 模式
                    </button>
                  </div>
                </div>
              ) : (
                node.config.panel_widgets.map((w) => (
                  <div
                    key={w.id}
                    style={{
                      position: "absolute",
                      left: w.x,
                      top: w.y,
                      width: w.w,
                      height: w.h,
                      background: w.kind === "label" ? "transparent" : "#ffffff",
                      border: w.kind === "label" ? "none" : "1px solid #c5cdd8",
                      borderRadius: 3,
                      boxShadow: w.kind === "label" ? "none" : "0 1px 2px rgba(15,23,42,0.05)",
                      overflow: "hidden",
                    }}
                  >
                    {renderWidgetContent(w, true)}
                  </div>
                ))
              )}
            </div>
          ) : (
            <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  padding: "4px 10px",
                  background: "#e6e9ef",
                  borderBottom: "1px solid var(--border-strong)",
                  fontSize: 11,
                }}
              >
                <span style={{ fontFamily: "var(--font-mono)", color: "var(--text-secondary)" }}>
                  HTML Sandbox: {node.config.html_path}
                </span>
                <div style={{ display: "flex", gap: 6 }}>
                  <button className="btn btn-sm" onClick={reloadHtml}>
                    <RefreshCw size={11} /> 热重载 HTML
                  </button>
                  <button
                    className="btn btn-sm"
                    onClick={() => api.openInIde(node.config.html_path).then((m) => pushToast("success", m)).catch((e) => pushToast("error", String(e)))}
                  >
                    <ExternalLink size={11} /> 在 IDE 编辑
                  </button>
                </div>
              </div>
              <iframe
                key={iframeKey}
                ref={iframeRef}
                title={`custom_ui_${node.id}`}
                sandbox="allow-scripts allow-forms"
                srcDoc={injectedSrcDoc}
                style={{ flex: 1, width: "100%", border: "none", background: "#ffffff" }}
              />
            </div>
          )}
        </div>
      )}

      {/* TAB 2: VISUAL DRAG-AND-DROP PANEL DESIGNER */}
      {tab === "designer" && (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
          <div
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
              padding: "6px 10px",
              background: "#edf0f5",
              borderBottom: "1px solid var(--border-strong)",
            }}
          >
            <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>
              点击左侧添加控件 · 拖动移动 (8px 网格) · 拖动右下角缩放 · 选中按 <b>Del</b> 删除 · <b>Ctrl+S</b> 保存
            </div>
            <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
              <div style={{ display: "inline-flex", alignItems: "center", gap: 3, marginRight: 4 }}>
                <button
                  className="btn btn-sm"
                  title="缩小设计器画布"
                  onClick={() => setDesignerZoom((z) => Math.max(0.5, Number((z - 0.1).toFixed(2))))}
                >
                  −
                </button>
                <button
                  className="btn btn-sm"
                  title="重置缩放为 100%"
                  style={{ minWidth: 46, justifyContent: "center", fontFamily: "var(--font-mono)" }}
                  onClick={() => setDesignerZoom(1)}
                >
                  {Math.round(designerZoom * 100)}%
                </button>
                <button
                  className="btn btn-sm"
                  title="放大设计器画布"
                  onClick={() => setDesignerZoom((z) => Math.min(2.0, Number((z + 0.1).toFixed(2))))}
                >
                  +
                </button>
              </div>
              <button className="btn btn-sm" onClick={handleExportPanelToHtml} title="将当前拖拽布局生成独立的 HTML/JS 源码">
                <Download size={12} /> 导出为 HTML
              </button>
              <button className="btn btn-sm btn-primary" onClick={handleSaveDesigner}>
                <Save size={12} /> 保存面板 {designerDirty ? "*" : ""}
              </button>
            </div>
          </div>

          <div style={{ flex: 1, minHeight: 0, display: "flex" }}>
            {/* Left Toolbox */}
            <div
              style={{
                width: 175,
                background: "#f4f6f9",
                borderRight: "1px solid var(--border-strong)",
                padding: 8,
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: 5,
              }}
            >
              <div style={{ fontSize: 11, fontWeight: 700, color: "var(--text-secondary)", marginBottom: 2 }}>
                工业控件箱
              </div>
              {WIDGET_PALETTE.map((item) => (
                <button
                  key={item.kind}
                  className="btn btn-sm"
                  style={{ justifyContent: "flex-start", width: "100%", background: "#ffffff" }}
                  onClick={() => addWidget(item.kind)}
                >
                  <Plus size={11} color="#005fb8" /> {item.label}
                </button>
              ))}
            </div>

            {/* Center Grid Design Canvas */}
            <div
              ref={designerCanvasRef}
              tabIndex={-1}
              style={{
                flex: 1,
                position: "relative",
                overflow: "auto",
                outline: "none",
                backgroundColor: "#fafbfd",
                backgroundImage:
                  "linear-gradient(to right, #e5e9f0 1px, transparent 1px), linear-gradient(to bottom, #e5e9f0 1px, transparent 1px)",
                backgroundSize: `${16 * designerZoom}px ${16 * designerZoom}px`,
              }}
              onPointerDown={() => {
                const active = document.activeElement as HTMLElement | null;
                if (active && active !== designerCanvasRef.current) {
                  active.blur();
                }
                designerCanvasRef.current?.focus({ preventScroll: true });
              }}
              onClick={() => setSelectedWidgetId(null)}
            >
              <div
                style={{
                  position: "relative",
                  minWidth: "100%",
                  minHeight: "100%",
                  transform: `scale(${designerZoom})`,
                  transformOrigin: "top left",
                }}
              >
                {draftWidgets.map((w) => {
                  const sel = w.id === selectedWidgetId;
                  return (
                    <div
                      key={w.id}
                      onPointerDown={(e) => startDragWidget(w, "move", e)}
                      onClick={(e) => {
                        e.stopPropagation();
                        setSelectedWidgetId(w.id);
                      }}
                      style={{
                        position: "absolute",
                        left: w.x,
                        top: w.y,
                        width: w.w,
                        height: w.h,
                        background: w.kind === "label" ? "rgba(255,255,255,0.65)" : "#ffffff",
                        border: sel ? "2px solid #005fb8" : "1px solid #aeb8c6",
                        borderRadius: 3,
                        cursor: "move",
                        userSelect: "none",
                        boxShadow: sel ? "0 0 0 2px rgba(0,95,184,0.18)" : "none",
                      }}
                    >
                      {renderWidgetContent(w, false)}
                      {/* Binding tag overlay */}
                      {w.binding_kind !== "none" && (
                        <div
                          style={{
                            position: "absolute",
                            top: w.y >= 18 ? -15 : 2,
                            left: w.y >= 18 ? 0 : 2,
                            maxWidth: w.y >= 18 ? "100%" : "calc(100% - 4px)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            fontSize: 9,
                            fontFamily: "var(--font-mono)",
                            background: "#005fb8",
                            color: "#fff",
                            padding: "0 4px",
                            borderRadius: 2,
                            pointerEvents: "none",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {w.binding_kind}:{w.binding_target || "(未绑定)"}
                        </div>
                      )}
                      {/* Bottom-right resize handle */}
                      {sel && (
                        <div
                          onPointerDown={(e) => startDragWidget(w, "resize", e)}
                          style={{
                            position: "absolute",
                            right: -4,
                            bottom: -4,
                            width: 10,
                            height: 10,
                            background: "#005fb8",
                            border: "1px solid #fff",
                            cursor: "nwse-resize",
                          }}
                        />
                      )}
                    </div>
                  );
                })}
              </div>
            </div>

            {/* Right Property Inspector */}
            <div
              style={{
                width: 268,
                background: "#f4f6f9",
                borderLeft: "1px solid var(--border-strong)",
                padding: 10,
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div style={{ fontSize: 11, fontWeight: 700, color: "var(--text-secondary)" }}>
                控件属性与数据绑定
              </div>
              {!selectedWidget ? (
                <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 8 }}>
                  在画布上点击选中一个控件以编辑其标题、尺寸、端口或信号绑定。
                </div>
              ) : (
                <>
                  <label className="form-field">
                    <span>标题 Label</span>
                    <input
                      className="input"
                      value={selectedWidget.label}
                      onChange={(e) => updateWidget(selectedWidget.id, { label: e.target.value })}
                    />
                  </label>

                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                    <label className="form-field">
                      <span>X</span>
                      <input
                        className="input"
                        type="number"
                        value={selectedWidget.x}
                        onChange={(e) => updateWidget(selectedWidget.id, { x: Number(e.target.value) })}
                      />
                    </label>
                    <label className="form-field">
                      <span>Y</span>
                      <input
                        className="input"
                        type="number"
                        value={selectedWidget.y}
                        onChange={(e) => updateWidget(selectedWidget.id, { y: Number(e.target.value) })}
                      />
                    </label>
                    <label className="form-field">
                      <span>宽 W</span>
                      <input
                        className="input"
                        type="number"
                        value={selectedWidget.w}
                        onChange={(e) => updateWidget(selectedWidget.id, { w: Number(e.target.value) })}
                      />
                    </label>
                    <label className="form-field">
                      <span>高 H</span>
                      <input
                        className="input"
                        type="number"
                        value={selectedWidget.h}
                        onChange={(e) => updateWidget(selectedWidget.id, { h: Number(e.target.value) })}
                      />
                    </label>
                  </div>

                  <label className="form-field">
                    <span>绑定类型</span>
                    <select
                      className="select"
                      value={selectedWidget.binding_kind}
                      onChange={(e) =>
                        updateWidget(selectedWidget.id, {
                          binding_kind: e.target.value as PanelBindingKind,
                          binding_target: "",
                        })
                      }
                    >
                      <option value="none">无 / 触发 Python UI Action</option>
                      <option value="port_out">本模组输出端口 (Port Out)</option>
                      <option value="port_in">本模组输入端口 (Port In)</option>
                      <option value="sys_var">全局系统变量 (SysVar)</option>
                      <option value="can_signal">CAN DBC 信号 (只读监控)</option>
                    </select>
                  </label>

                  {selectedWidget.binding_kind !== "none" && (
                    <label className="form-field">
                      <span>绑定目标</span>
                      <select
                        className="select"
                        value={selectedWidget.binding_target}
                        onChange={(e) =>
                          updateWidget(selectedWidget.id, { binding_target: e.target.value })
                        }
                      >
                        <option value="">-- 请选择目标 --</option>
                        {selectedWidget.binding_kind === "port_out" &&
                          outputPorts.map((p) => (
                            <option key={p.id} value={p.name}>
                              {p.name} ({p.kind})
                            </option>
                          ))}
                        {selectedWidget.binding_kind === "port_in" &&
                          inputPorts.map((p) => (
                            <option key={p.id} value={p.name}>
                              {p.name} ({p.kind})
                            </option>
                          ))}
                        {selectedWidget.binding_kind === "sys_var" &&
                          flattenSysVarPaths(sysvars).map((item) => (
                            <option key={item.path} value={item.path}>
                              {item.label}
                            </option>
                          ))}
                        {selectedWidget.binding_kind === "can_signal" &&
                          availableSignals
                            .filter((k) => !k.startsWith("sysvar::"))
                            .map((k) => (
                              <option key={k} value={k}>
                                {k}
                              </option>
                            ))}
                      </select>
                    </label>
                  )}

                  {(selectedWidget.kind === "slider" ||
                    selectedWidget.kind === "gauge" ||
                    selectedWidget.kind === "number_input") && (
                    <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 4 }}>
                      <label className="form-field">
                        <span>Min</span>
                        <input
                          className="input"
                          type="number"
                          value={selectedWidget.min}
                          onChange={(e) => updateWidget(selectedWidget.id, { min: Number(e.target.value) })}
                        />
                      </label>
                      <label className="form-field">
                        <span>Max</span>
                        <input
                          className="input"
                          type="number"
                          value={selectedWidget.max}
                          onChange={(e) => updateWidget(selectedWidget.id, { max: Number(e.target.value) })}
                        />
                      </label>
                      <label className="form-field">
                        <span>Step</span>
                        <input
                          className="input"
                          type="number"
                          value={selectedWidget.step}
                          onChange={(e) => updateWidget(selectedWidget.id, { step: Number(e.target.value) })}
                        />
                      </label>
                    </div>
                  )}

                  {(selectedWidget.kind === "button" || selectedWidget.kind === "toggle") && (
                    <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                      <label className="form-field">
                        <span>按下/ON 值</span>
                        <input
                          className="input"
                          value={selectedWidget.on_value}
                          onChange={(e) => updateWidget(selectedWidget.id, { on_value: e.target.value })}
                        />
                      </label>
                      {selectedWidget.kind === "toggle" && (
                        <label className="form-field">
                          <span>OFF 值</span>
                          <input
                            className="input"
                            value={selectedWidget.off_value}
                            onChange={(e) => updateWidget(selectedWidget.id, { off_value: e.target.value })}
                          />
                        </label>
                      )}
                    </div>
                  )}

                  <div style={{ display: "grid", gridTemplateColumns: "1fr 80px", gap: 6 }}>
                    <label className="form-field">
                      <span>单位 Unit</span>
                      <input
                        className="input"
                        value={selectedWidget.unit}
                        onChange={(e) => updateWidget(selectedWidget.id, { unit: e.target.value })}
                        placeholder="rpm / V / °C"
                      />
                    </label>
                    <label className="form-field">
                      <span>颜色</span>
                      <input
                        className="input"
                        type="color"
                        value={selectedWidget.color || "#005fb8"}
                        onChange={(e) => updateWidget(selectedWidget.id, { color: e.target.value })}
                        style={{ padding: 2, height: 26 }}
                      />
                    </label>
                  </div>

                  <button
                    className="btn btn-sm btn-stop"
                    style={{ marginTop: 8, justifyContent: "center" }}
                    onClick={() => deleteWidget(selectedWidget.id)}
                  >
                    <Trash2 size={12} /> 删除此控件 (Del)
                  </button>
                </>
              )}
            </div>
          </div>
        </div>
      )}

      {/* TAB 3: HTML / JS SOURCE EDITOR */}
      {tab === "html" && (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
          <div
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
              padding: "6px 10px",
              background: "#edf0f5",
              borderBottom: "1px solid var(--border-strong)",
              gap: 8,
            }}
          >
            <span style={{ fontFamily: "var(--font-mono)", fontSize: 11, color: "var(--text-secondary)" }}>
              {node.config.html_path} {htmlDirty ? "(未保存)" : ""}
            </span>
            <div style={{ display: "flex", gap: 6 }}>
              <button className="btn btn-sm" onClick={() => setShowSdkRef((v) => !v)}>
                <GaugeIcon size={12} /> {showSdkRef ? "隐藏" : "查看"} window.canx API
              </button>
              <button
                className="btn btn-sm"
                onClick={() => {
                  const prompt = `请帮我修改自定义模组 "${node.name}" 的界面和逻辑：HTML 文件在 ${node.config.html_path}，Python 逻辑在 ${node.config.script_path}，接口清单见 ${node.config.module_dir}/module.yaml。可使用 window.canx.emitPort / onPort / sendAction / setSysVar。`;
                  navigator.clipboard?.writeText(prompt);
                  pushToast("success", "已复制 AI 提示词，可直接粘贴到右侧 AI 终端");
                }}
              >
                <Copy size={12} /> 复制 AI 提示词
              </button>
              <button
                className="btn btn-sm"
                onClick={() => api.openInIde(node.config.html_path).then((m) => pushToast("success", m)).catch((e) => pushToast("error", String(e)))}
              >
                <ExternalLink size={12} /> 外部 IDE
              </button>
              <button className="btn btn-sm btn-primary" onClick={handleSaveHtml}>
                <Save size={12} /> 保存并热重载 (Ctrl+S)
              </button>
            </div>
          </div>

          {showSdkRef && (
            <div
              style={{
                padding: "8px 12px",
                background: "#f8fafc",
                borderBottom: "1px solid var(--border-strong)",
                fontFamily: "var(--font-mono)",
                fontSize: 11,
                color: "#1e293b",
                lineHeight: 1.55,
              }}
            >
              <b>window.canx SDK:</b>{" "}
              <code>emitPort(port, value)</code> · <code>onPort(port|"*", (port, val) =&gt; ...)</code> ·{" "}
              <code>getPort(port)</code> · <code>sendAction(action, payload)</code> ·{" "}
              <code>getUiState()</code> · <code>setUiState(state)</code> ·{" "}
              <code>onState(st =&gt; ...)</code> · <code>setSysVar(name, val)</code> ·{" "}
              <code>getCanSignals()</code> · <code>sendCanSignal(busId, msg, &#123;Sig: val&#125;)</code>
            </div>
          )}

          <textarea
            value={htmlCode}
            onChange={(e) => {
              setHtmlCode(e.target.value);
            }}
            onKeyDown={(e) => {
              if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
                e.preventDefault();
                e.stopPropagation();
                handleSaveHtml();
              }
            }}
            spellCheck={false}
            style={{
              flex: 1,
              width: "100%",
              resize: "none",
              border: "none",
              outline: "none",
              padding: 12,
              fontFamily: "var(--font-mono)",
              fontSize: 12,
              lineHeight: 1.5,
              background: "#ffffff",
              color: "#161c24",
            }}
          />
        </div>
      )}

      {/* TAB 4: PORTS & MODULE SETTINGS */}
      {tab === "ports" && (
        <div style={{ flex: 1, minHeight: 0, overflowY: "auto", padding: 14, display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="card" style={{ padding: 12 }}>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 10 }}>
              <span style={{ fontWeight: 700, fontSize: 12 }}>基本属性与目录结构</span>
              <button className="btn btn-sm btn-primary" onClick={handleSavePorts}>
                <Save size={12} /> 保存接口与属性 {portsDirty ? "*" : ""}
              </button>
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 10 }}>
              <label className="form-field">
                <span>模组名称</span>
                <input
                  className="input"
                  value={draftName}
                  onChange={(e) => {
                    setDraftName(e.target.value);
                  }}
                />
              </label>
              <label className="form-field">
                <span>默认界面形态</span>
                <select
                  className="select"
                  value={draftUiMode}
                  onChange={(e) => {
                    setDraftUiMode(e.target.value as "panel" | "html");
                  }}
                >
                  <option value="panel">可视化拖拽面板 (Panel Designer)</option>
                  <option value="html">自定义 HTML / JS 页面</option>
                </select>
              </label>
              <label className="form-field">
                <span>Python 逻辑脚本</span>
                <div style={{ display: "flex", alignItems: "center", gap: 8, height: 28 }}>
                  <input
                    type="checkbox"
                    checked={draftEnablePy}
                    onChange={(e) => {
                      setDraftEnablePy(e.target.checked);
                    }}
                  />
                  <span style={{ fontSize: 11 }}>测量时运行 {node.config.script_path}</span>
                </div>
              </label>
            </div>
            <label className="form-field" style={{ marginTop: 8 }}>
              <span>模组说明（自动同步到 {node.config.module_dir}/module.yaml，方便 AI 理解）</span>
              <input
                className="input"
                value={draftDesc}
                onChange={(e) => {
                  setDraftDesc(e.target.value);
                }}
                placeholder="例如：电机台架目标转速控制器，输出 target_rpm 给下游仪表模组..."
              />
            </label>
          </div>

          <div className="card" style={{ padding: 12 }}>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 8, flexWrap: "wrap", gap: 6 }}>
              <div>
                <span style={{ fontWeight: 700, fontSize: 12 }}>自定义接口（Ports）</span>
                <span style={{ fontSize: 11, color: "var(--text-muted)", marginLeft: 8 }}>
                  支持挂接 CAN 总线，以及自定义模组之间直接连线通信
                </span>
              </div>
              <div style={{ display: "flex", gap: 6 }}>
                <button
                  className="btn btn-sm"
                  onClick={() => addPort({ name: "CAN1", kind: "can_bus", direction: "in_out", side: "bottom" })}
                >
                  + CAN 总线口
                </button>
                <button
                  className="btn btn-sm"
                  onClick={() => addPort({ name: `in_${draftPorts.length + 1}`, kind: "signal", direction: "input", side: "left" })}
                >
                  + 左侧输入口
                </button>
                <button
                  className="btn btn-sm"
                  onClick={() => addPort({ name: `out_${draftPorts.length + 1}`, kind: "signal", direction: "output", side: "right" })}
                >
                  + 右侧输出口
                </button>
                <button
                  className="btn btn-sm"
                  onClick={() => addPort({ name: `ev_${draftPorts.length + 1}`, kind: "event", direction: "in_out", side: "right" })}
                >
                  + 事件/JSON口
                </button>
              </div>
            </div>

            {draftPorts.length === 0 ? (
              <div style={{ padding: 18, textAlign: "center", color: "var(--text-muted)", fontSize: 12 }}>
                暂无端口。点击上方按钮添加 CAN 总线接口或模块间信号/事件接口，保存后即可在主画布上直接连线。
              </div>
            ) : (
              <table className="data-table">
                <thead>
                  <tr>
                    <th>端口名称</th>
                    <th>类型</th>
                    <th>方向</th>
                    <th>画布方位</th>
                    <th>单位</th>
                    <th>只读(Replay安全)</th>
                    <th style={{ width: 52 }}>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {draftPorts.map((p) => (
                    <tr key={p.id}>
                      <td>
                        <input
                          className="input"
                          value={p.name}
                          onChange={(e) => updatePort(p.id, { name: e.target.value })}
                          style={{ height: 24, fontFamily: "var(--font-mono)" }}
                        />
                      </td>
                      <td>
                        <select
                          className="select"
                          value={p.kind}
                          onChange={(e) => updatePort(p.id, { kind: e.target.value as PortKind })}
                          style={{ height: 24 }}
                        >
                          <option value="signal">Signal (数值信号)</option>
                          <option value="event">Event (触发事件)</option>
                          <option value="json">JSON (任意数据)</option>
                          <option value="can_bus">CAN Bus (总线接口)</option>
                        </select>
                      </td>
                      <td>
                        <select
                          className="select"
                          value={p.direction}
                          onChange={(e) => updatePort(p.id, { direction: e.target.value as PortDirection })}
                          style={{ height: 24 }}
                        >
                          <option value="input">Input (输入)</option>
                          <option value="output">Output (输出)</option>
                          <option value="in_out">InOut (双向)</option>
                        </select>
                      </td>
                      <td>
                        <select
                          className="select"
                          value={p.side}
                          onChange={(e) => updatePort(p.id, { side: e.target.value as PortSide })}
                          style={{ height: 24 }}
                        >
                          <option value="left">Left (左)</option>
                          <option value="right">Right (右)</option>
                          <option value="top">Top (上)</option>
                          <option value="bottom">Bottom (下)</option>
                        </select>
                      </td>
                      <td>
                        <input
                          className="input"
                          value={p.unit}
                          onChange={(e) => updatePort(p.id, { unit: e.target.value })}
                          placeholder="-"
                          style={{ height: 24, width: 70 }}
                        />
                      </td>
                      <td style={{ textAlign: "center" }}>
                        <input
                          type="checkbox"
                          disabled={p.kind !== "can_bus"}
                          checked={p.read_only}
                          onChange={(e) => updatePort(p.id, { read_only: e.target.checked })}
                          title="勾选后此 CAN 端口可安全接入 Replay 独立回放总线"
                        />
                      </td>
                      <td>
                        <button className="btn btn-sm btn-stop" onClick={() => removePort(p.id)}>
                          <Trash2 size={11} />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        </div>
      )}

      {/* Collapsible Event Log Drawer */}
      {eventLogOpen && (
        <div
          style={{
            height: 118,
            flexShrink: 0,
            display: "flex",
            flexDirection: "column",
            borderTop: "1px solid var(--border-strong)",
            background: "#161c24",
            color: "#e2e8f0",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "3px 8px",
              background: "#1e293b",
              fontSize: 11,
              borderBottom: "1px solid #334155",
            }}
          >
            <span style={{ fontWeight: 600 }}>端口事件日志 ({eventLog.length})</span>
            <div style={{ display: "flex", gap: 6 }}>
              <button
                className="btn btn-sm btn-ghost"
                style={{ color: "#cbd5e1", height: 20, fontSize: 10.5 }}
                onClick={() => setEventLog([])}
              >
                清空
              </button>
              <button
                className="btn btn-sm btn-ghost"
                style={{ color: "#cbd5e1", height: 20, fontSize: 10.5 }}
                onClick={() => setEventLogOpen(false)}
              >
                收起
              </button>
            </div>
          </div>
          <pre
            style={{
              flex: 1,
              margin: 0,
              padding: "4px 8px",
              fontFamily: "var(--font-mono)",
              fontSize: 10.5,
              overflow: "auto",
            }}
          >
            {eventLog.length > 0 ? eventLog.join("\n") : "暂无端口 RX/TX 事件..."}
          </pre>
        </div>
      )}

      {/* Unsaved Changes Confirmation Dialog */}
      {pendingNav && (
        <div
          className="scope-modal-backdrop"
          onClick={() => !savingBeforeLeave && setPendingNav(null)}
        >
          <div className="cm-confirm-modal" onClick={(e) => e.stopPropagation()}>
            <div className="scope-modal-hdr">
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <AlertTriangle size={14} color="#b86200" />
                未保存的变更
              </span>
            </div>
            <div className="cm-confirm-body">
              {pendingNav.kind === "tab" ? (
                <>
                  「<b>{TAB_LABELS[pendingNav.fromTab]}</b>」存在尚未保存的修改。切换到「
                  <b>{TAB_LABELS[pendingNav.toTab]}</b>」前，是否保存当前变更？
                </>
              ) : (
                <>
                  当前自定义模组存在尚未保存的修改（
                  {[
                    designerDirty ? "可视化拖拽设计器" : null,
                    htmlDirty ? "HTML/JS 源码" : null,
                    portsDirty ? "接口与属性" : null,
                  ]
                    .filter(Boolean)
                    .join("、")}
                  ）。关闭窗口前是否保存？
                </>
              )}
            </div>
            <div className="cm-confirm-ftr">
              <button
                className="btn btn-sm"
                disabled={savingBeforeLeave}
                onClick={() => setPendingNav(null)}
              >
                取消
              </button>
              <button
                className="btn btn-sm btn-stop"
                disabled={savingBeforeLeave}
                onClick={handleConfirmDiscardAndContinue}
              >
                {pendingNav.kind === "tab" ? "不保存，直接离开" : "不保存，直接关闭"}
              </button>
              <button
                className="btn btn-sm btn-primary"
                disabled={savingBeforeLeave}
                onClick={handleConfirmSaveAndContinue}
              >
                <Save size={12} />
                {savingBeforeLeave
                  ? "保存中..."
                  : pendingNav.kind === "tab"
                  ? "保存并切换"
                  : "保存并关闭"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
