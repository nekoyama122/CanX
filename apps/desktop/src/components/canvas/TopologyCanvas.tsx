import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  applyNodeChanges,
  Background,
  BackgroundVariant,
  BaseEdge,
  ConnectionMode,
  Controls,
  Handle,
  MiniMap,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useInternalNode,
  useReactFlow,
  useStore,
  useUpdateNodeInternals,
  type Connection,
  type Edge,
  type EdgeProps,
  type FinalConnectionState,
  type Node,
  type NodeChange,
  type NodeProps,
} from "@xyflow/react";
import {
  Activity,
  Blocks,
  Cable,
  Cpu,
  Disc3,
  ExternalLink,
  FlaskConical,
  Gauge,
  HelpCircle,
  LayoutGrid,
  ListTree,
  Play,
  Power,
  PowerOff,
  Radio,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useCanxStore } from "../../store/useCanxStore";
import type { CanxProject, TopologyNode } from "../../types/canx";

const DEFAULT_BUS_LENGTH = 680;
const BUS_RAIL_HEIGHT = 54;

function isTopoNodeEnabled(node: TopologyNode): boolean {
  return (node.config as { enabled?: boolean }).enabled !== false;
}

type CanxFlowData = {
  topo: TopologyNode;
  running: boolean;
  busLength?: number;
  onDoubleClick: (node: TopologyNode) => void;
  onRunAuto: (id: string) => void;
  onBusResizePreview?: (busId: string, x: number, length: number) => void;
  onBusResizeCommit?: (busId: string, x: number, length: number) => void;
};

type BusEdgeData = {
  isReplay: boolean;
  busTapRatio: number | null;
  laneIndex: number;
  laneCount: number;
  peerLabel?: string;
  peerColor?: string;
  onTapCommit: (edgeId: string, ratio: number | null) => void;
};

const PORT_KIND_META: Record<
  string,
  { tag: string; color: string; bg: string; border: string }
> = {
  can_bus: { tag: "CAN", color: "#005fb8", bg: "#e3f0fc", border: "#a6c9ee" },
  signal: { tag: "SIG", color: "#13612b", bg: "#e3f4e8", border: "#a3d4b2" },
  event: { tag: "EVT", color: "#995300", bg: "#fdf2dc", border: "#e6c486" },
  json: { tag: "JSON", color: "#4c2894", bg: "#eee7fa", border: "#c8b5ec" },
};

const PORT_KIND_COLOR: Record<string, string> = {
  can_bus: PORT_KIND_META.can_bus.color,
  signal: PORT_KIND_META.signal.color,
  event: PORT_KIND_META.event.color,
  json: PORT_KIND_META.json.color,
};

function portDirArrow(side: string, direction: string): string {
  if (direction === "in_out") {
    return side === "top" || side === "bottom" ? "↕" : "↔";
  }
  const isInput = direction === "input";
  switch (side) {
    case "left":
      return isInput ? "→" : "←";
    case "right":
      return isInput ? "←" : "→";
    case "top":
      return isInput ? "↓" : "↑";
    case "bottom":
      return isInput ? "↑" : "↓";
    default:
      return "•";
  }
}

function portDirectionLabel(direction: string): string {
  if (direction === "input") return "输入 Input";
  if (direction === "output") return "输出 Output";
  return "双向 InOut";
}

function getHandleCenter(
  node: ReturnType<typeof useInternalNode>,
  handleId?: string | null
): { x: number; y: number; side: Position } {
  if (!node) return { x: 0, y: 0, side: Position.Right };
  const absX = node.internals.positionAbsolute.x;
  const absY = node.internals.positionAbsolute.y;
  const bounds = node.internals.handleBounds?.source ?? [];
  if (handleId) {
    const found = bounds.find((h) => h.id === handleId);
    if (found) {
      return {
        x: absX + found.x + found.width / 2,
        y: absY + found.y + found.height / 2,
        side: found.position,
      };
    }
  }
  const w = node.measured.width ?? 200;
  const h = node.measured.height ?? 84;
  return { x: absX + w / 2, y: absY + h / 2, side: Position.Right };
}

/**
 * Build an aesthetic orthogonal SVG path with smooth rounded corners (fillet radius `r`).
 */
function buildRoundedOrthogonalPath(
  pts: Array<{ x: number; y: number }>,
  radius = 10
): string {
  if (pts.length < 2) return "";
  if (pts.length === 2) {
    return `M ${pts[0].x} ${pts[0].y} L ${pts[1].x} ${pts[1].y}`;
  }

  let d = `M ${pts[0].x} ${pts[0].y}`;
  for (let i = 1; i < pts.length - 1; i++) {
    const prev = pts[i - 1];
    const curr = pts[i];
    const next = pts[i + 1];

    const v1x = curr.x - prev.x;
    const v1y = curr.y - prev.y;
    const len1 = Math.hypot(v1x, v1y);

    const v2x = next.x - curr.x;
    const v2y = next.y - curr.y;
    const len2 = Math.hypot(v2x, v2y);

    if (len1 < 1 || len2 < 1) {
      d += ` L ${curr.x} ${curr.y}`;
      continue;
    }

    const r = Math.min(radius, len1 / 2, len2 / 2);
    const p1x = curr.x - (v1x / len1) * r;
    const p1y = curr.y - (v1y / len1) * r;
    const p2x = curr.x + (v2x / len2) * r;
    const p2y = curr.y + (v2y / len2) * r;

    d += ` L ${p1x} ${p1y} Q ${curr.x} ${curr.y} ${p2x} ${p2y}`;
  }
  const last = pts[pts.length - 1];
  d += ` L ${last.x} ${last.y}`;
  return d;
}

/**
 * Custom 60fps Auto-Optimized Perpendicular CAN Bus Edge:
 * - Always drops strictly perpendicular to the horizontal bus (zero pointless bends).
 * - Uses smooth rounded orthogonal corners whenever a module extends outside the bus endpoints.
 * - Renders a draggable tap junction circle directly on the horizontal CAN Bus rail.
 */
const CanBusPerpendicularEdge: React.FC<EdgeProps> = React.memo(({
  id,
  source,
  target,
  sourceHandleId,
  targetHandleId,
  selected,
  style,
  data,
}) => {
  const edgeData = (data ?? {}) as unknown as BusEdgeData;
  const srcNode = useInternalNode(source);
  const dstNode = useInternalNode(target);
  const { screenToFlowPosition } = useReactFlow();
  const [dragRatio, setDragRatio] = useState<number | null>(null);

  if (!srcNode || !dstNode) return null;

  const isSrcBus = srcNode.type === "canBusRail";
  const isDstBus = dstNode.type === "canBusRail";

  // Peer-to-peer CustomModule <-> CustomModule orthogonal port connection!
  if (!isSrcBus && !isDstBus) {
    const p1 = getHandleCenter(srcNode, sourceHandleId);
    const p2 = getHandleCenter(dstNode, targetHandleId);
    const offset = 24;
    const stepOut = (pt: { x: number; y: number; side: Position }) => {
      switch (pt.side) {
        case Position.Left:
          return { x: pt.x - offset, y: pt.y };
        case Position.Right:
          return { x: pt.x + offset, y: pt.y };
        case Position.Top:
          return { x: pt.x, y: pt.y - offset };
        case Position.Bottom:
          return { x: pt.x, y: pt.y + offset };
      }
    };
    const o1 = stepOut(p1);
    const o2 = stepOut(p2);

    const pts: Array<{ x: number; y: number }> = [{ x: p1.x, y: p1.y }, o1];
    const horiz1 = p1.side === Position.Left || p1.side === Position.Right;
    const horiz2 = p2.side === Position.Left || p2.side === Position.Right;
    if (horiz1 && horiz2) {
      const midX = (o1.x + o2.x) / 2;
      pts.push({ x: midX, y: o1.y }, { x: midX, y: o2.y });
    } else if (!horiz1 && !horiz2) {
      const midY = (o1.y + o2.y) / 2;
      pts.push({ x: o1.x, y: midY }, { x: o2.x, y: midY });
    } else if (horiz1) {
      pts.push({ x: o2.x, y: o1.y });
    } else {
      pts.push({ x: o1.x, y: o2.y });
    }
    pts.push(o2, { x: p2.x, y: p2.y });

    const peerPath = buildRoundedOrthogonalPath(pts, 8);
    const midPt = pts[Math.floor(pts.length / 2)];
    const stroke = selected ? "#005fb8" : edgeData.peerColor ?? "#0f7b3e";

    return (
      <g>
        <BaseEdge
          id={id}
          path={peerPath}
          interactionWidth={22}
          style={{ ...style, stroke, strokeWidth: selected ? 3 : 2 }}
        />
        <circle cx={p1.x} cy={p1.y} r={3.5} fill={stroke} />
        <circle cx={p2.x} cy={p2.y} r={3.5} fill="#ffffff" stroke={stroke} strokeWidth={2} />
        {edgeData.peerLabel && (
          <g transform={`translate(${midPt.x}, ${midPt.y - 10})`} style={{ pointerEvents: "none" }}>
            <rect
              x={-Math.max(36, edgeData.peerLabel.length * 3.5 + 8)}
              y={-9}
              width={Math.max(72, edgeData.peerLabel.length * 7 + 16)}
              height={16}
              rx={2}
              fill="#ffffff"
              stroke={selected ? "#005fb8" : "#c5cdd8"}
              strokeWidth={1}
            />
            <text
              textAnchor="middle"
              dominantBaseline="central"
              y={-1}
              fontSize={10}
              fontFamily="Consolas, monospace"
              fill={selected ? "#005fb8" : "#334155"}
            >
              {edgeData.peerLabel}
            </text>
          </g>
        )}
      </g>
    );
  }

  const busNode = isSrcBus ? srcNode : dstNode;
  const modNode = isSrcBus ? dstNode : srcNode;
  const modHandleId = isSrcBus ? targetHandleId : sourceHandleId;
  const busData = busNode.data as unknown as CanxFlowData | undefined;

  const busLeft = busNode.internals.positionAbsolute.x;
  const busW = busData?.busLength ?? busNode.measured.width ?? DEFAULT_BUS_LENGTH;
  const busH = busNode.measured.height ?? BUS_RAIL_HEIGHT;
  const busRight = busLeft + busW;
  const busY = busNode.internals.positionAbsolute.y + busH / 2;

  const modLeft = modNode.internals.positionAbsolute.x;
  const modTop = modNode.internals.positionAbsolute.y;
  const modW = modNode.measured.width ?? 185;
  const modH = modNode.measured.height ?? 76;
  const modRight = modLeft + modW;
  const modBottom = modTop + modH;
  const modCenterX = modLeft + modW / 2;
  const modCenterY = modTop + modH / 2;

  const customPortPt =
    modNode.type === "customModule" && modHandleId
      ? getHandleCenter(modNode, modHandleId)
      : null;

  const effectiveRatio = dragRatio ?? edgeData.busTapRatio;
  const isInlineLeft = modRight <= busLeft + 24 && modTop < busY + 14 && modBottom > busY - 14;
  const isInlineRight = modLeft >= busRight - 24 && modTop < busY + 14 && modBottom > busY - 14;

  let path = "";
  let tapX = busLeft + busW / 2;
  let tapMovable = true;

  if (customPortPt && (customPortPt.side === Position.Left || customPortPt.side === Position.Right)) {
    const stepX = customPortPt.side === Position.Left ? customPortPt.x - 20 : customPortPt.x + 20;
    const desiredX = effectiveRatio != null ? busLeft + effectiveRatio * busW : stepX;
    tapX = Math.max(busLeft + 14, Math.min(busRight - 14, desiredX));
    if (Math.abs(customPortPt.y - busY) < 6 && (isInlineLeft || isInlineRight)) {
      tapX = isInlineLeft ? busLeft + 3 : busRight - 3;
      tapMovable = false;
      path = buildRoundedOrthogonalPath([
        { x: customPortPt.x, y: customPortPt.y },
        { x: tapX, y: busY },
      ]);
    } else {
      path = buildRoundedOrthogonalPath([
        { x: customPortPt.x, y: customPortPt.y },
        { x: stepX, y: customPortPt.y },
        { x: stepX, y: (customPortPt.y + busY) / 2 },
        { x: tapX, y: (customPortPt.y + busY) / 2 },
        { x: tapX, y: busY },
      ]);
    }
  } else if (isInlineLeft) {
    tapX = busLeft + 3;
    tapMovable = false;
    if (busY >= modTop + 8 && busY <= modBottom - 8) {
      path = buildRoundedOrthogonalPath([
        { x: modRight, y: busY },
        { x: tapX, y: busY },
      ]);
    } else {
      const midX = (modRight + tapX) / 2;
      path = buildRoundedOrthogonalPath([
        { x: modRight, y: modCenterY },
        { x: midX, y: modCenterY },
        { x: midX, y: busY },
        { x: tapX, y: busY },
      ]);
    }
  } else if (isInlineRight) {
    tapX = busRight - 3;
    tapMovable = false;
    if (busY >= modTop + 8 && busY <= modBottom - 8) {
      path = buildRoundedOrthogonalPath([
        { x: modLeft, y: busY },
        { x: tapX, y: busY },
      ]);
    } else {
      const midX = (modLeft + tapX) / 2;
      path = buildRoundedOrthogonalPath([
        { x: modLeft, y: modCenterY },
        { x: midX, y: modCenterY },
        { x: midX, y: busY },
        { x: tapX, y: busY },
      ]);
    }
  } else {
    const isAbove = modCenterY < busY;
    const modEdgeY = customPortPt ? customPortPt.y : isAbove ? modBottom : modTop;
    const defaultAnchorX = customPortPt ? customPortPt.x : modCenterX;
    const desiredX = effectiveRatio != null ? busLeft + effectiveRatio * busW : defaultAnchorX;
    tapX = Math.max(busLeft + 14, Math.min(busRight - 14, desiredX));

    const modAnchorX = customPortPt
      ? customPortPt.x
      : tapX >= modLeft + 14 && tapX <= modRight - 14
      ? tapX
      : Math.max(modLeft + 14, Math.min(modRight - 14, modCenterX));

    if (Math.abs(modAnchorX - tapX) < 1.5) {
      path = `M ${tapX} ${modEdgeY} L ${tapX} ${busY}`;
    } else {
      const laneOffset =
        edgeData.laneCount > 1
          ? (edgeData.laneIndex - (edgeData.laneCount - 1) / 2) * 14
          : 0;
      const midY = (modEdgeY + busY) / 2 + laneOffset;
      path = buildRoundedOrthogonalPath([
        { x: modAnchorX, y: modEdgeY },
        { x: modAnchorX, y: midY },
        { x: tapX, y: midY },
        { x: tapX, y: busY },
      ]);
    }
  }

  const strokeColor = selected
    ? "#1a73e8"
    : edgeData.isReplay
    ? "#d97706"
    : "#1a73e8";

  const startDragTap = (e: React.PointerEvent<SVGCircleElement>) => {
    if (!tapMovable) return;
    e.stopPropagation();
    e.preventDefault();

    let latestRatio = Math.max(0.02, Math.min(0.98, (tapX - busLeft) / busW));

    const onMove = (ev: PointerEvent) => {
      const flowPt = screenToFlowPosition({ x: ev.clientX, y: ev.clientY });
      latestRatio = Math.max(0.02, Math.min(0.98, (flowPt.x - busLeft) / busW));
      setDragRatio(latestRatio);
    };

    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      setDragRatio(null);
      edgeData.onTapCommit?.(id, latestRatio);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  return (
    <g>
      <BaseEdge id={id} path={path} interactionWidth={24} style={style} />
      <circle
        cx={tapX}
        cy={busY}
        r={selected ? 6.5 : 5}
        fill={selected ? strokeColor : "#ffffff"}
        stroke={strokeColor}
        strokeWidth={2.4}
        style={{
          cursor: tapMovable ? "ew-resize" : "default",
          pointerEvents: "all",
        }}
        onPointerDown={startDragTap}
      >
        <title>
          {tapMovable ? "拖动圆点可沿总线微调接入位置" : "总线端点接入"}
        </title>
      </circle>
    </g>
  );
});

/**
 * Horizontal CAN Bus Rail Node:
 * - Adjustable length via sleek left & right end resize grips!
 * - Zero visible fixed dots; dense invisible magnetic snap handles across the full length
 *   so dropping a wire ANYWHERE along the bus snaps cleanly and reliably!
 */
const CanBusRailNode: React.FC<NodeProps> = React.memo(({ id, data, selected, positionAbsoluteX }) => {
  const { topo, busLength, onDoubleClick, onBusResizePreview, onBusResizeCommit } =
    data as unknown as CanxFlowData;
  const isConnecting = useStore((s) => Boolean(s.connection?.inProgress));
  const { screenToFlowPosition } = useReactFlow();
  const updateNodeInternals = useUpdateNodeInternals();

  const length =
    busLength ?? (topo.kind === "can_bus" ? topo.config.length : undefined) ?? DEFAULT_BUS_LENGTH;

  // Dense invisible snap points along the bus (spaced ~70px apart) so React Flow snaps anywhere!
  const snapStops = useMemo(() => {
    const count = Math.max(4, Math.min(28, Math.round(length / 70)));
    return Array.from({ length: count + 1 }, (_, i) => i / count);
  }, [length]);

  useEffect(() => {
    updateNodeInternals(id);
  }, [id, length, snapStops.length, updateNodeInternals]);

  if (topo.kind !== "can_bus") return null;
  const isLive = topo.config.mode === "live";
  const isEnabled = isTopoNodeEnabled(topo);

  const startResize = (side: "left" | "right", e: React.PointerEvent) => {
    e.stopPropagation();
    e.preventDefault();

    const startX = positionAbsoluteX;
    const startLen = length;
    const startFlowX = screenToFlowPosition({ x: e.clientX, y: e.clientY }).x;

    let latestX = startX;
    let latestLen = startLen;

    const onMove = (ev: PointerEvent) => {
      const currFlowX = screenToFlowPosition({ x: ev.clientX, y: ev.clientY }).x;
      const dx = currFlowX - startFlowX;
      if (side === "right") {
        latestX = startX;
        latestLen = Math.max(240, Math.min(2400, startLen + dx));
      } else {
        const clampedLen = Math.max(240, Math.min(2400, startLen - dx));
        latestX = startX + (startLen - clampedLen);
        latestLen = clampedLen;
      }
      onBusResizePreview?.(id, latestX, latestLen);
    };

    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      onBusResizeCommit?.(id, latestX, latestLen);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  return (
    <div
      className={`canx-bus-rail ${isLive ? "live" : "replay"} ${selected ? "selected" : ""} ${
        !isEnabled ? "canx-bus-disabled" : ""
      }`}
      style={{ width: length }}
      onDoubleClick={(e) => {
        e.stopPropagation();
        onDoubleClick(topo);
      }}
      title="双击打开总线与 DBC 配置；拖动左右两端可调整总线长度；拖线至任意位置自动吸附"
    >
      {/* Visual highlight zone while dragging a wire */}
      {isConnecting && (
        <div
          style={{
            position: "absolute",
            inset: "6px 0",
            borderRadius: 10,
            background: isLive ? "rgba(26, 115, 232, 0.08)" : "rgba(217, 119, 6, 0.09)",
            border: `1.5px dashed ${isLive ? "#1a73e8" : "#d97706"}`,
            pointerEvents: "none",
          }}
        />
      )}

      {/* Dense invisible magnetic snap handles along the entire bus bar (type="source" required by ConnectionMode.Loose!) */}
      {snapStops.map((ratio, idx) => (
        <Handle
          key={idx}
          id={`bus-snap-${idx}`}
          type="source"
          position={Position.Top}
          isConnectable={true}
          style={{
            left: `${ratio * 100}%`,
            top: "50%",
            transform: "translate(-50%, -50%)",
            width: 32,
            height: 44,
            borderRadius: 8,
            opacity: 0,
            pointerEvents: isConnecting ? "all" : "none",
            zIndex: isConnecting ? 10 : 0,
          }}
        />
      ))}

      {/* Clean Horizontal Bus Trunk Line */}
      <div className="canx-bus-line" />

      {/* Left & Right Drag-to-Resize End Grips */}
      <div
        className="bus-resize-grip nodrag nopan"
        style={{ left: -7 }}
        title="向左/右拖动调整总线左端长度"
        onPointerDown={(e) => startResize("left", e)}
      />
      <div
        className="bus-resize-grip nodrag nopan"
        style={{ right: -7 }}
        title="向左/右拖动调整总线右端长度"
        onPointerDown={(e) => startResize("right", e)}
      />

      {/* Minimalist Floating Bus Pill Label (offset cleanly above left end so wires never overlap text) */}
      <div className="canx-bus-label">
        <Radio size={12} color={isLive ? "#1a73e8" : "#d97706"} />
        <span>{topo.name}</span>
        <span className={`pill ${isLive ? "pill-blue" : "pill-amber"}`}>
          {isLive ? "LIVE" : "REPLAY"}
        </span>
        {!isEnabled && <span className="pill pill-disabled">已停用</span>}
        <span style={{ color: "var(--text-secondary)", fontWeight: 500, fontSize: 11 }}>
          {(topo.config.bitrate / 1000).toFixed(0)}k
          {topo.config.is_fd ? `/${(topo.config.data_bitrate / 1_000_000).toFixed(0)}M FD` : ""} ·{" "}
          {topo.config.dbc_files.length} DBC
        </span>
      </div>
    </div>
  );
});

/**
 * Compact Antigravity-style Card for non-bus modules.
 */
const CanxModuleNode: React.FC<NodeProps> = React.memo(({ data, selected }) => {
  const { topo, running, onDoubleClick, onRunAuto } = data as unknown as CanxFlowData;
  const isEnabled = isTopoNodeEnabled(topo);

  const meta = (() => {
    switch (topo.kind) {
      case "can_channel":
        return {
          icon: <Cable size={14} color="#1a73e8" />,
          badge: topo.config.mapping.is_virtual ? "Virtual" : "Real HW",
          badgeCls: topo.config.mapping.is_virtual ? "pill-blue" : "pill-green",
        };
      case "ecu_node": {
        const rt = topo.config.runtime;
        const isRhai =
          rt === "rhai" ||
          (rt !== "python" && topo.config.script_path.trim().toLowerCase().endsWith(".rhai"));
        return {
          icon: <Cpu size={14} color={isRhai ? "#167936" : "#7c3aed"} />,
          badge: "ECU",
          badgeCls: "pill-purple",
          isRhai,
        };
      }
      case "automation_script":
        return {
          icon: <FlaskConical size={14} color="#d93025" />,
          badge: "Test",
          badgeCls: "pill-rose",
        };
      case "trace":
        return {
          icon: <ListTree size={14} color="#1a73e8" />,
          badge: "Trace",
          badgeCls: "pill-blue",
        };
      case "oscilloscope":
        return {
          icon: <Activity size={14} color="#188038" />,
          badge: "Scope",
          badgeCls: "pill-green",
        };
      case "log_replay":
        return {
          icon: <Disc3 size={14} color="#d97706" />,
          badge: "Replay",
          badgeCls: "pill-amber",
        };
      case "xcp_master":
        return {
          icon: <Gauge size={14} color="#0f766e" />,
          badge: "XCP",
          badgeCls: "pill-green",
        };
      default:
        return { icon: null, badge: "", badgeCls: "pill-slate" };
    }
  })();

  return (
    <div
      className={`canx-node ${selected ? "selected" : ""} ${!isEnabled ? "canx-node-disabled" : ""}`}
      onDoubleClick={(e) => {
        e.stopPropagation();
        onDoubleClick(topo);
      }}
      title="双击打开独立窗口 / IDE；拖线到总线任意位置自动连接；Space 停用/启用；右键菜单"
    >
      <Handle id="top" type="source" position={Position.Top} />
      <Handle id="bottom" type="source" position={Position.Bottom} />
      <Handle id="left" type="source" position={Position.Left} />
      <Handle id="right" type="source" position={Position.Right} />

      <div className="canx-node-hdr">
        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
          {meta.icon}
          <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
            {topo.name}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
          {!isEnabled && <span className="pill pill-disabled">已停用</span>}
          {meta.isRhai && (
            <span className="pill pill-green" title="Rhai 无 GC 实时引擎节点">
              RT
            </span>
          )}
          <span className={`pill ${meta.badgeCls}`}>{meta.badge}</span>
        </div>
      </div>

      <div className="canx-node-body">
        {topo.kind === "can_channel" && (
          <>
            <div style={{ fontFamily: "var(--font-mono)", fontSize: 11, color: "var(--text-primary)" }}>
              {topo.config.mapping.device_serial} · CH{topo.config.mapping.hardware_channel}
            </div>
            {(topo.config.silent || topo.config.self_ack || topo.config.fault_bus_off) && (
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 4 }}>
                {topo.config.silent && (
                  <span className="pill pill-amber" title="只听模式 (Silent Mode)：禁止发包与总线应答">
                    Silent
                  </span>
                )}
                {!topo.config.silent && topo.config.self_ack && (
                  <span className="pill pill-green" title="自应答模式 (Self-ACK) 已启用">
                    Self-ACK
                  </span>
                )}
                {topo.config.fault_bus_off && (
                  <span className="pill pill-rose">
                    Bus-Off
                  </span>
                )}
              </div>
            )}
          </>
        )}

        {(topo.kind === "ecu_node" || topo.kind === "automation_script") && (
          <>
            <div
              style={{
                fontFamily: "var(--font-mono)",
                fontSize: 11,
                color: "var(--text-secondary)",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {topo.config.script_path}
            </div>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginTop: 3 }}>
              <span
                style={{
                  fontSize: 11,
                  color: !isEnabled
                    ? "var(--text-muted)"
                    : running
                    ? "#188038"
                    : "var(--text-muted)",
                  fontWeight: 500,
                }}
              >
                ● {!isEnabled ? "已停用" : running ? "运行中" : "空闲"}
              </span>
              <div style={{ display: "flex", gap: 4 }}>
                {topo.kind === "automation_script" && (
                  <button
                    className="btn btn-sm btn-run nodrag"
                    disabled={!running}
                    title={running ? "运行此测试模块" : "请先启动仿真测量后再运行测试模块"}
                    onClick={(e) => {
                      e.stopPropagation();
                      onRunAuto(topo.id);
                    }}
                  >
                    <Play size={10} /> 运行
                  </button>
                )}
                <button
                  className="btn btn-sm nodrag"
                  onClick={(e) => {
                    e.stopPropagation();
                    onDoubleClick(topo);
                  }}
                >
                  <ExternalLink size={10} /> {topo.kind === "automation_script" ? "测试器" : "IDE"}
                </button>
              </div>
            </div>
          </>
        )}

        {topo.kind === "log_replay" && (
          <div style={{ fontFamily: "var(--font-mono)", fontSize: 11 }}>
            {topo.config.log_path || "(未选择日志)"} · {topo.config.speed}x
          </div>
        )}

        {topo.kind === "trace" && <div style={{ fontSize: 11 }}>双击打开独立 Trace 窗口</div>}

        {topo.kind === "oscilloscope" && (
          <div style={{ fontSize: 11 }}>
            {topo.config.signals.length} 个监控信号 · 窗口 {topo.config.time_window_sec}s
          </div>
        )}

        {topo.kind === "xcp_master" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <div
              style={{
                fontFamily: "var(--font-mono)",
                fontSize: 10.5,
                color: "var(--text-secondary)",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
              title={topo.config.a2l_path || "未加载 A2L"}
            >
              A2L: {topo.config.a2l_path ? topo.config.a2l_path.split(/[\\/]/).pop() : "未加载"}
            </div>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 4 }}>
              <span style={{ fontFamily: "var(--font-mono)", fontSize: 10.5, color: "var(--text-muted)" }}>
                0x{topo.config.protocol.master_can_id.toString(16).toUpperCase()}→0x
                {topo.config.protocol.slave_can_id.toString(16).toUpperCase()}
              </span>
              <button
                className="btn btn-sm nodrag"
                style={{ padding: "2px 6px", fontSize: 10.5 }}
                onClick={(e) => {
                  e.stopPropagation();
                  useCanxStore.getState().openXcpExperimentWindow(topo);
                }}
              >
                <LayoutGrid size={10} /> 实验面板
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
});

/**
 * Custom Multi-Port Module Node:
 * Unified CANoe-style industrial card matching standard CanxModuleNode aesthetics,
 * with non-overlapping dedicated connector rails (Top / Bottom) and dual-column port rows (Left / Right),
 * semantic protocol badges (CAN / SIG / EVT / JSON), physically oriented flow arrows, and unclipped pins.
 */
const CustomModuleFlowNode: React.FC<NodeProps> = React.memo(({ id, data, selected }) => {
  const { topo, running, onDoubleClick } = data as unknown as CanxFlowData;
  const updateNodeInternals = useUpdateNodeInternals();

  const ports = topo.kind === "custom_module" ? topo.config.ports : [];
  const portSig = ports.map((p) => `${p.id}:${p.side}:${p.kind}:${p.direction}:${p.name}`).join("|");

  useEffect(() => {
    updateNodeInternals(id);
  }, [id, portSig, updateNodeInternals]);

  if (topo.kind !== "custom_module") return null;
  const isEnabled = isTopoNodeEnabled(topo);

  const leftPorts = ports.filter((p) => p.side === "left");
  const rightPorts = ports.filter((p) => p.side === "right");
  const topPorts = ports.filter((p) => p.side === "top");
  const bottomPorts = ports.filter((p) => p.side === "bottom");

  const maxLeftChars = leftPorts.reduce((m, p) => Math.max(m, p.name.length), 0);
  const maxRightChars = rightPorts.reduce((m, p) => Math.max(m, p.name.length), 0);
  const lrWidth =
    leftPorts.length > 0 && rightPorts.length > 0
      ? Math.min(368, Math.max(244, (maxLeftChars + maxRightChars) * 6.5 + 114))
      : leftPorts.length > 0 || rightPorts.length > 0
      ? Math.min(286, Math.max(212, Math.max(maxLeftChars, maxRightChars) * 6.8 + 104))
      : 212;
  const tbWidth = Math.max(topPorts.length, bottomPorts.length) * 116 + 24;
  const minW = Math.max(212, lrWidth, tbWidth);

  const buildPinStyle = (
    side: "top" | "bottom" | "left" | "right",
    kind: string,
    direction: string
  ): React.CSSProperties => {
    const meta = PORT_KIND_META[kind] ?? PORT_KIND_META.can_bus;
    const isBidirOrBus = kind === "can_bus" || direction === "in_out";
    const isInput = direction === "input" && !isBidirOrBus;

    const base: React.CSSProperties = {
      width: 10,
      height: 10,
      borderRadius: isBidirOrBus ? 2 : "50%",
      background: isInput ? "#ffffff" : meta.color,
      border: isInput ? `2px solid ${meta.color}` : "2px solid #ffffff",
      boxShadow: isInput ? "0 0 0 1px #ffffff" : `0 0 0 1.5px ${meta.color}`,
      zIndex: 6,
    };

    if (side === "top") {
      return { ...base, top: -1, left: "50%", transform: "translate(-50%, -50%)" };
    }
    if (side === "bottom") {
      return { ...base, bottom: -1, left: "50%", transform: "translate(-50%, 50%)" };
    }
    if (side === "left") {
      return { ...base, left: -1, top: "50%", transform: "translate(-50%, -50%)" };
    }
    return { ...base, right: -1, top: "50%", transform: "translate(50%, -50%)" };
  };

  const portTitle = (p: (typeof ports)[number]) => {
    const meta = PORT_KIND_META[p.kind] ?? PORT_KIND_META.can_bus;
    const unitPart = p.unit ? ` · 单位: ${p.unit}` : "";
    const roPart = p.kind === "can_bus" && p.read_only ? " · 只读" : "";
    return `${p.name} [${meta.tag}] · ${portDirectionLabel(p.direction)}${unitPart}${roPart}`;
  };

  return (
    <div
      className={`canx-node canx-custom-node ${selected ? "selected" : ""} ${
        !isEnabled ? "canx-node-disabled" : ""
      }`}
      style={{ minWidth: minW }}
      onDoubleClick={(e) => {
        e.stopPropagation();
        onDoubleClick(topo);
      }}
      title="双击打开自定义模组（运行视图 / 拖拽设计器 / HTML 源码 / 接口配置）"
    >
      {/* Top Connector Rail */}
      {topPorts.length > 0 && (
        <div className="cm-port-rail cm-port-rail-top">
          {topPorts.map((p) => {
            const meta = PORT_KIND_META[p.kind] ?? PORT_KIND_META.can_bus;
            return (
              <div key={p.id} className="cm-port-rail-cell" title={portTitle(p)}>
                <Handle
                  id={p.id}
                  type="source"
                  position={Position.Top}
                  className="cm-node-handle"
                  style={buildPinStyle("top", p.kind, p.direction)}
                  title={portTitle(p)}
                />
                <div className="cm-port-chip">
                  <span
                    className="cm-port-tag"
                    style={{ background: meta.bg, color: meta.color, borderColor: meta.border }}
                  >
                    {meta.tag}
                  </span>
                  <span className="cm-port-name">{p.name}</span>
                  <span className="cm-port-dir" style={{ color: meta.color }}>
                    {portDirArrow("top", p.direction)}
                  </span>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Unified Industrial Header (matches CanxModuleNode exactly) */}
      <div className="canx-node-hdr">
        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
          <Blocks size={14} color="#005fb8" style={{ flexShrink: 0 }} />
          <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
            {topo.name}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
          {!isEnabled && <span className="pill pill-disabled">已停用</span>}
          <span className={`pill ${topo.config.ui_mode === "html" ? "pill-purple" : "pill-blue"}`}>
            Custom
          </span>
        </div>
      </div>

      {/* Main Port Matrix (Left / Right) or Empty Hint */}
      {ports.length === 0 ? (
        <div className="canx-node-body" style={{ padding: "8px 10px" }}>
          <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
            空模组 · 双击配置端口与界面
          </div>
        </div>
      ) : leftPorts.length > 0 || rightPorts.length > 0 ? (
        <div className="cm-ports-grid">
          <div className="cm-port-col cm-port-col-left">
            {leftPorts.map((p) => {
              const meta = PORT_KIND_META[p.kind] ?? PORT_KIND_META.can_bus;
              return (
                <div key={p.id} className="cm-port-row cm-port-row-left" title={portTitle(p)}>
                  <Handle
                    id={p.id}
                    type="source"
                    position={Position.Left}
                    className="cm-node-handle"
                    style={buildPinStyle("left", p.kind, p.direction)}
                    title={portTitle(p)}
                  />
                  <span className="cm-port-dir" style={{ color: meta.color }}>
                    {portDirArrow("left", p.direction)}
                  </span>
                  <span
                    className="cm-port-tag"
                    style={{ background: meta.bg, color: meta.color, borderColor: meta.border }}
                  >
                    {meta.tag}
                  </span>
                  <span className="cm-port-name">{p.name}</span>
                </div>
              );
            })}
          </div>

          <div className="cm-port-col cm-port-col-right">
            {rightPorts.map((p) => {
              const meta = PORT_KIND_META[p.kind] ?? PORT_KIND_META.can_bus;
              return (
                <div key={p.id} className="cm-port-row cm-port-row-right" title={portTitle(p)}>
                  <span className="cm-port-name">{p.name}</span>
                  <span
                    className="cm-port-tag"
                    style={{ background: meta.bg, color: meta.color, borderColor: meta.border }}
                  >
                    {meta.tag}
                  </span>
                  <span className="cm-port-dir" style={{ color: meta.color }}>
                    {portDirArrow("right", p.direction)}
                  </span>
                  <Handle
                    id={p.id}
                    type="source"
                    position={Position.Right}
                    className="cm-node-handle"
                    style={buildPinStyle("right", p.kind, p.direction)}
                    title={portTitle(p)}
                  />
                </div>
              );
            })}
          </div>
        </div>
      ) : null}

      {/* Unified Footer Status & Action Row (matches ECU / Test Module style) */}
      <div className="cm-node-footer">
        <div className="cm-footer-status">
          <span
            style={{
              color:
                isEnabled && topo.config.enable_python && running
                  ? "#188038"
                  : "var(--text-muted)",
              fontWeight: 500,
            }}
          >
            ●{" "}
            {!isEnabled
              ? "已停用"
              : topo.config.enable_python
              ? running
                ? "运行中"
                : "空闲"
              : "纯UI"}
          </span>
          <span className="cm-footer-sep">·</span>
          <span className="cm-footer-meta">
            {topo.config.ui_mode === "html"
              ? "HTML"
              : `Panel (${topo.config.panel_widgets.length})`}
          </span>
        </div>
        <button
          className="btn btn-sm nodrag"
          style={{ height: 20, padding: "1px 6px", fontSize: 10.5 }}
          onClick={(e) => {
            e.stopPropagation();
            onDoubleClick(topo);
          }}
        >
          <ExternalLink size={10} /> 打开
        </button>
      </div>

      {/* Bottom Connector Rail */}
      {bottomPorts.length > 0 && (
        <div className="cm-port-rail cm-port-rail-bottom">
          {bottomPorts.map((p) => {
            const meta = PORT_KIND_META[p.kind] ?? PORT_KIND_META.can_bus;
            return (
              <div key={p.id} className="cm-port-rail-cell" title={portTitle(p)}>
                <div className="cm-port-chip">
                  <span
                    className="cm-port-tag"
                    style={{ background: meta.bg, color: meta.color, borderColor: meta.border }}
                  >
                    {meta.tag}
                  </span>
                  <span className="cm-port-name">{p.name}</span>
                  <span className="cm-port-dir" style={{ color: meta.color }}>
                    {portDirArrow("bottom", p.direction)}
                  </span>
                </div>
                  <Handle
                    id={p.id}
                    type="source"
                    position={Position.Bottom}
                    className="cm-node-handle"
                    style={buildPinStyle("bottom", p.kind, p.direction)}
                    title={portTitle(p)}
                  />
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
});

const nodeTypes = {
  canBusRail: CanBusRailNode,
  canxModule: CanxModuleNode,
  customModule: CustomModuleFlowNode,
};

const edgeTypes = {
  busPerp: CanBusPerpendicularEdge,
};

interface ContextMenuState {
  x: number;
  y: number;
  type: "edge" | "node";
  id: string;
  label: string;
  node?: TopologyNode;
}

/**
 * Automatic Schematic Topology Optimizer:
 * Arranges horizontal Live & Replay buses in clean swimlanes, sizes bus lengths to fit all attached
 * modules, aligns channels/replays on the left, ECUs/Tests neatly above, Trace/Scope cleanly below,
 * places unconnected modules neatly in the upper-left area, and clears manual tap offsets so every
 * wire is 100% straight and perpendicular!
 */
function computeAutoLayout(project: CanxProject): CanxProject {
  const nodes = project.nodes.map((n) => ({
    ...n,
    position: { ...n.position },
    config: { ...n.config } as any,
  })) as TopologyNode[];
  const edges = project.edges.map((e) => ({ ...e, bus_tap_ratio: null }));

  const buses = nodes.filter((n) => n.kind === "can_bus");
  const liveBuses = buses.filter((b) => b.kind === "can_bus" && b.config.mode === "live");
  const replayBuses = buses.filter((b) => b.kind === "can_bus" && b.config.mode === "replay");
  const orderedBuses = [...liveBuses, ...replayBuses];

  const connectedPeers = (busId: string) => {
    const peerIds = new Set<string>();
    for (const e of edges) {
      if (e.source === busId) peerIds.add(e.target);
      else if (e.target === busId) peerIds.add(e.source);
    }
    return nodes.filter((n) => peerIds.has(n.id));
  };

  // Pre-compute which nodes belong to connected bus swimlanes so unconnected modules can be
  // positioned cleanly in the upper-left staging zone without overlapping any bus or left peer.
  const busAssignedIds = new Set<string>();
  let hasAnyLeftPeer = false;
  for (const bus of orderedBuses) {
    busAssignedIds.add(bus.id);
    for (const p of connectedPeers(bus.id)) {
      if (!busAssignedIds.has(p.id)) {
        if (p.kind === "can_channel" || p.kind === "log_replay") {
          hasAnyLeftPeer = true;
        }
        busAssignedIds.add(p.id);
      }
    }
  }

  const orphans = nodes.filter((n) => !busAssignedIds.has(n.id));
  const placed = new Set<string>();

  // Place unconnected modules neatly in the upper-left area (left side, top half)
  const ORPHAN_START_X = 30;
  const ORPHAN_START_Y = 30;
  const ORPHAN_COL_GAP = 230;
  const ORPHAN_ROW_GAP = 116;
  const orphanCols = orphans.length === 0 ? 0 : orphans.length <= 2 ? 1 : 2;

  orphans.forEach((n, idx) => {
    const col = idx % orphanCols;
    const row = Math.floor(idx / orphanCols);
    n.position = {
      x: ORPHAN_START_X + col * ORPHAN_COL_GAP,
      y: ORPHAN_START_Y + row * ORPHAN_ROW_GAP,
    };
    placed.add(n.id);
  });

  const MAIN_LEFT_X = orphanCols > 0 ? ORPHAN_START_X + orphanCols * ORPHAN_COL_GAP + 50 : 40;
  const BUS_START_X = MAIN_LEFT_X + (hasAnyLeftPeer ? 250 : 0);
  let currentY = 175;

  for (let bi = 0; bi < orderedBuses.length; bi++) {
    const bus = orderedBuses[bi];
    if (bus.kind !== "can_bus") continue;
    const peers = connectedPeers(bus.id);

    const leftPeers = peers.filter(
      (p) => (p.kind === "can_channel" || p.kind === "log_replay") && !placed.has(p.id)
    );
    const topPeers = peers.filter(
      (p) => (p.kind === "ecu_node" || p.kind === "automation_script") && !placed.has(p.id)
    );
    const bottomPeers = peers.filter(
      (p) => (p.kind === "trace" || p.kind === "oscilloscope" || p.kind === "custom_module") && !placed.has(p.id)
    );

    const maxCols = Math.max(topPeers.length, bottomPeers.length, 2);
    const hasCustomBottom = bottomPeers.some((p) => p.kind === "custom_module");
    const busLen = Math.max(540, maxCols * (hasCustomBottom ? 265 : 225) + 60);

    bus.position = { x: BUS_START_X, y: currentY };
    bus.config.length = busLen;
    placed.add(bus.id);

    // Inline left (CAN Channel / Log Replay)
    leftPeers.forEach((p, idx) => {
      p.position = { x: MAIN_LEFT_X, y: currentY - 12 + idx * 96 };
      placed.add(p.id);
    });

    // Evenly spaced row above bus (ECUs & Test Scripts)
    topPeers.forEach((p, idx) => {
      const spacing = busLen / (topPeers.length + 1);
      p.position = { x: Math.round(BUS_START_X + spacing * (idx + 1) - 92), y: currentY - 145 };
      placed.add(p.id);
    });

    // Evenly spaced row below bus (Trace, Scope & Custom Modules)
    bottomPeers.forEach((p, idx) => {
      const spacing = busLen / (bottomPeers.length + 1);
      const halfW = p.kind === "custom_module" ? 136 : 92;
      p.position = { x: Math.round(BUS_START_X + spacing * (idx + 1) - halfW), y: currentY + 115 };
      placed.add(p.id);
    });

    currentY += 320;
  }

  return { ...project, nodes, edges };
}

const TopologyCanvasInner: React.FC = () => {
  const project = useCanxStore((s) => s.project);
  const measurementState = useCanxStore((s) => s.measurementState);
  const selectedNodeIds = useCanxStore((s) => s.selectedNodeIds);
  const selectNode = useCanxStore((s) => s.selectNode);
  const selectNodes = useCanxStore((s) => s.selectNodes);
  const openNodeWindow = useCanxStore((s) => s.openNodeWindow);
  const moveNodes = useCanxStore((s) => s.moveNodes);
  const setNodesEnabled = useCanxStore((s) => s.setNodesEnabled);
  const resizeBus = useCanxStore((s) => s.resizeBus);
  const applyAutoLayout = useCanxStore((s) => s.applyAutoLayout);
  const updateEdgeTap = useCanxStore((s) => s.updateEdgeTap);
  const deleteNodes = useCanxStore((s) => s.deleteNodes);
  const connectNodes = useCanxStore((s) => s.connectNodes);
  const disconnectEdge = useCanxStore((s) => s.disconnectEdge);
  const runAutomationNode = useCanxStore((s) => s.runAutomationNode);

  const { screenToFlowPosition, fitView } = useReactFlow();
  const [rfNodes, setRfNodes] = useState<Node[]>([]);
  const rfNodesRef = useRef<Node[]>([]);
  rfNodesRef.current = rfNodes;
  const selectedNodeIdsRef = useRef<string[]>(selectedNodeIds);
  selectedNodeIdsRef.current = selectedNodeIds;
  const [selectedEdgeId, setSelectedEdgeId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const [ctxMenuPos, setCtxMenuPos] = useState<{ left: number; top: number } | null>(null);
  const ctxMenuRef = useRef<HTMLDivElement | null>(null);
  const [hintDismissed, setHintDismissed] = useState(false);
  const draggingNodeIdsRef = useRef<Set<string>>(new Set());

  useLayoutEffect(() => {
    if (!ctxMenu) {
      setCtxMenuPos(null);
      return;
    }
    const el = ctxMenuRef.current;
    const w = el?.offsetWidth || 190;
    const h = el?.offsetHeight || 110;
    const left = Math.max(8, Math.min(ctxMenu.x, window.innerWidth - w - 8));
    const top = Math.max(8, Math.min(ctxMenu.y, window.innerHeight - h - 8));
    setCtxMenuPos({ left, top });
  }, [ctxMenu]);

  useEffect(() => {
    const close = () => setCtxMenu(null);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable ||
          target.closest(".xterm") ||
          target.closest(".modal-backdrop"))
      ) {
        return;
      }

      if (e.code === "Space" || e.key === " ") {
        e.preventDefault();
        if (e.repeat) return;
        const rfSelectedIds = rfNodesRef.current.filter((n) => n.selected).map((n) => n.id);
        const targetIds =
          selectedNodeIdsRef.current.length > 0 ? selectedNodeIdsRef.current : rfSelectedIds;
        if (targetIds.length > 0 && project) {
          const targetIdSet = new Set(targetIds);
          const targetNodes = project.nodes.filter((n) => targetIdSet.has(n.id));
          if (targetNodes.length > 0) {
            const anyEnabled = targetNodes.some((n) => isTopoNodeEnabled(n));
            void setNodesEnabled(
              targetNodes.map((n) => n.id),
              !anyEnabled
            );
            setCtxMenu(null);
          }
        }
        return;
      }

      if (e.key !== "Delete" && e.key !== "Backspace") {
        return;
      }
      if (selectedEdgeId) {
        e.preventDefault();
        disconnectEdge(selectedEdgeId);
        setSelectedEdgeId(null);
        setCtxMenu(null);
        return;
      }
      const rfSelectedIds = rfNodesRef.current.filter((n) => n.selected).map((n) => n.id);
      const toDelete =
        selectedNodeIdsRef.current.length > 0 ? selectedNodeIdsRef.current : rfSelectedIds;
      if (toDelete.length > 0) {
        e.preventDefault();
        void deleteNodes(toDelete);
        setCtxMenu(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [project, selectedEdgeId, disconnectEdge, deleteNodes, setNodesEnabled]);

  const handleBusResizePreview = useCallback((busId: string, x: number, length: number) => {
    setRfNodes((prev) =>
      prev.map((n) =>
        n.id === busId
          ? {
              ...n,
              position: { ...n.position, x },
              data: { ...n.data, busLength: length },
            }
          : n
      )
    );
  }, []);

  const handleBusResizeCommit = useCallback(
    (busId: string, x: number, length: number) => {
      resizeBus(busId, x, length);
    },
    [resizeBus]
  );

  // Sync project nodes -> local React Flow state (ZERO circular dependencies, preserves node.data identity!)
  useEffect(() => {
    if (!project) return;
    const nextRunning = measurementState === "running";
    const selectedIdSet = new Set(selectedNodeIds);
    setRfNodes((prev) => {
      const prevMap = new Map(prev.map((n) => [n.id, n]));
      let anyChanged = prev.length !== project.nodes.length;
      const nextNodes = project.nodes.map((n) => {
        const existing = prevMap.get(n.id);
        const keepPos =
          existing && draggingNodeIdsRef.current.has(n.id) ? existing.position : n.position;
        const nextType =
          n.kind === "can_bus"
            ? "canBusRail"
            : n.kind === "custom_module"
            ? "customModule"
            : "canxModule";
        const nextSelected = selectedIdSet.has(n.id);
        const nextBusLength =
          n.kind === "can_bus" ? n.config.length ?? DEFAULT_BUS_LENGTH : undefined;

        const prevData = existing?.data as unknown as CanxFlowData | undefined;
        const dataSame =
          prevData !== undefined &&
          prevData.topo === n &&
          prevData.running === nextRunning &&
          prevData.busLength === nextBusLength &&
          prevData.onDoubleClick === openNodeWindow &&
          prevData.onRunAuto === runAutomationNode &&
          prevData.onBusResizePreview === handleBusResizePreview &&
          prevData.onBusResizeCommit === handleBusResizeCommit;

        const nextData: CanxFlowData = dataSame
          ? prevData
          : {
              topo: n,
              running: nextRunning,
              busLength: nextBusLength,
              onDoubleClick: openNodeWindow,
              onRunAuto: runAutomationNode,
              onBusResizePreview: handleBusResizePreview,
              onBusResizeCommit: handleBusResizeCommit,
            };

        if (
          existing &&
          dataSame &&
          existing.type === nextType &&
          Boolean(existing.selected) === nextSelected &&
          existing.position.x === keepPos.x &&
          existing.position.y === keepPos.y
        ) {
          return existing;
        }
        anyChanged = true;
        return {
          id: n.id,
          type: nextType,
          position: keepPos,
          selected: nextSelected,
          data: nextData,
        };
      });
      return anyChanged ? nextNodes : prev;
    });
  }, [
    project,
    measurementState,
    selectedNodeIds,
    openNodeWindow,
    runAutomationNode,
    handleBusResizePreview,
    handleBusResizeCommit,
  ]);

  const handleTapCommit = useCallback(
    (edgeId: string, ratio: number | null) => {
      updateEdgeTap(edgeId, ratio);
    },
    [updateEdgeTap]
  );

  const flowEdges: Edge[] = useMemo(() => {
    if (!project) return [];
    const nodeMap = new Map(project.nodes.map((n) => [n.id, n]));

    // Count edges per bus so L-bend lanes never overlap
    const busEdgeLists = new Map<string, string[]>();
    for (const e of project.edges) {
      const s = nodeMap.get(e.source);
      const t = nodeMap.get(e.target);
      const bid = s?.kind === "can_bus" ? s.id : t?.kind === "can_bus" ? t.id : null;
      if (bid) {
        const arr = busEdgeLists.get(bid) ?? [];
        arr.push(e.id);
        busEdgeLists.set(bid, arr);
      }
    }

    return project.edges.map((e) => {
      const srcNode = nodeMap.get(e.source);
      const dstNode = nodeMap.get(e.target);
      const isReplay =
        (srcNode?.kind === "can_bus" && srcNode.config.mode === "replay") ||
        (dstNode?.kind === "can_bus" && dstNode.config.mode === "replay");
      const isSelected = e.id === selectedEdgeId;

      const bid =
        srcNode?.kind === "can_bus"
          ? srcNode.id
          : dstNode?.kind === "can_bus"
          ? dstNode.id
          : null;
      const laneArr = bid ? busEdgeLists.get(bid) ?? [] : [];
      const laneIndex = Math.max(0, laneArr.indexOf(e.id));

      const isPeerCustom =
        srcNode?.kind === "custom_module" && dstNode?.kind === "custom_module";
      let peerLabel: string | undefined;
      let peerColor: string | undefined;
      if (isPeerCustom) {
        const sp = srcNode.config.ports.find(
          (p) => p.id === e.source_handle || p.name === e.source_handle
        );
        const tp = dstNode.config.ports.find(
          (p) => p.id === e.target_handle || p.name === e.target_handle
        );
        if (sp && tp) {
          peerLabel = `${sp.name} → ${tp.name}`;
          peerColor = PORT_KIND_COLOR[sp.kind] ?? "#0f7b3e";
        }
      }

      return {
        id: e.id,
        source: e.source,
        sourceHandle: e.source_handle ?? undefined,
        target: e.target,
        targetHandle: e.target_handle ?? undefined,
        type: "busPerp",
        className: isReplay
          ? "canx-edge-replay"
          : isPeerCustom
          ? "canx-edge-peer"
          : "canx-edge-live",
        selected: isSelected,
        focusable: true,
        selectable: true,
        animated: false,
        style: {
          stroke: isSelected
            ? "#005fb8"
            : isPeerCustom
            ? peerColor ?? "#0f7b3e"
            : isReplay
            ? "#d97706"
            : measurementState === "running"
            ? "#005fb8"
            : "#64748b",
          strokeWidth: isSelected
            ? 3.2
            : measurementState === "running" && !isReplay && !isPeerCustom
            ? 2.2
            : 2,
        },
        data: {
          isReplay,
          busTapRatio: e.bus_tap_ratio ?? null,
          laneIndex,
          laneCount: laneArr.length,
          peerLabel,
          peerColor,
          onTapCommit: handleTapCommit,
        } satisfies BusEdgeData,
      };
    });
  }, [project, measurementState, selectedEdgeId, handleTapCommit]);

  const onNodesChange = useCallback((changes: NodeChange[]) => {
    for (const ch of changes) {
      if (ch.type === "position") {
        if (ch.dragging) draggingNodeIdsRef.current.add(ch.id);
        else draggingNodeIdsRef.current.delete(ch.id);
      }
    }
    setRfNodes((nds) => applyNodeChanges(changes, nds));
  }, []);

  const beginDragNodes = useCallback(
    (draggedNodes: Node[]) => {
      const draggedIds = new Set<string>();
      for (const dn of draggedNodes) {
        draggingNodeIdsRef.current.add(dn.id);
        if (dn.type !== "canBusRail") {
          draggedIds.add(dn.id);
        }
      }
      if (!project || draggedIds.size === 0) return;
      for (const e of project.edges) {
        if ((draggedIds.has(e.source) || draggedIds.has(e.target)) && e.bus_tap_ratio != null) {
          updateEdgeTap(e.id, null);
        }
      }
    },
    [project, updateEdgeTap]
  );

  const commitMovedNodes = useCallback(
    (draggedNodes: Node[]) => {
      const moveMap = new Map<string, { id: string; x: number; y: number }>();
      for (const dn of draggedNodes) {
        draggingNodeIdsRef.current.delete(dn.id);
        moveMap.set(dn.id, {
          id: dn.id,
          x: Math.round(dn.position.x),
          y: Math.round(dn.position.y),
        });
      }

      if (project) {
        const projPosMap = new Map(project.nodes.map((n) => [n.id, n.position]));
        for (const rfn of rfNodesRef.current) {
          draggingNodeIdsRef.current.delete(rfn.id);
          if (moveMap.has(rfn.id)) continue;
          const orig = projPosMap.get(rfn.id);
          const rx = Math.round(rfn.position.x);
          const ry = Math.round(rfn.position.y);
          if (rfn.selected && orig && (orig.x !== rx || orig.y !== ry)) {
            moveMap.set(rfn.id, { id: rfn.id, x: rx, y: ry });
          }
        }
      }

      if (moveMap.size > 0) {
        void moveNodes(Array.from(moveMap.values()));
      }
    },
    [project, moveNodes]
  );

  const onNodeDragStart = useCallback(
    (_: unknown, node: Node, nodes?: Node[]) => {
      beginDragNodes(nodes && nodes.length > 0 ? nodes : [node]);
    },
    [beginDragNodes]
  );

  const onNodeDragStop = useCallback(
    (_: unknown, node: Node, nodes?: Node[]) => {
      commitMovedNodes(nodes && nodes.length > 0 ? nodes : [node]);
    },
    [commitMovedNodes]
  );

  const onSelectionDragStart = useCallback(
    (_: unknown, nodes: Node[]) => {
      beginDragNodes(nodes);
    },
    [beginDragNodes]
  );

  const onSelectionDragStop = useCallback(
    (_: unknown, nodes: Node[]) => {
      commitMovedNodes(nodes);
    },
    [commitMovedNodes]
  );

  const onSelectionChange = useCallback(
    ({ nodes: selNodes, edges: selEdges }: { nodes: Node[]; edges: Edge[] }) => {
      const nextIds = selNodes.map((n) => n.id);
      const prevIds = selectedNodeIdsRef.current;
      const sameNodes =
        nextIds.length === prevIds.length && nextIds.every((id, idx) => id === prevIds[idx]);
      if (!sameNodes) {
        selectNodes(nextIds);
      }
      if (selEdges.length > 0 && nextIds.length === 0) {
        setSelectedEdgeId(selEdges[0].id);
      } else if (selEdges.length === 0) {
        setSelectedEdgeId((cur) => (cur !== null ? null : cur));
      }
    },
    [selectNodes]
  );

  const onConnect = useCallback(
    (conn: Connection) => {
      if (!conn.source || !conn.target) return;
      const cleanHandle = (h?: string | null) =>
        !h || h.startsWith("bus-snap-") || ["top", "bottom", "left", "right"].includes(h)
          ? null
          : h;
      connectNodes({
        id: `e_${conn.source}_${conn.target}_${Date.now()}`,
        source: conn.source,
        source_handle: cleanHandle(conn.sourceHandle),
        target: conn.target,
        target_handle: cleanHandle(conn.targetHandle),
        bus_tap_ratio: null,
      });
    },
    [connectNodes]
  );

  // Guaranteed magnetic drop onto ANYWHERE along ANY horizontal CAN Bus rail!
  const onConnectEnd = useCallback(
    (event: MouseEvent | TouchEvent, connectionState: FinalConnectionState) => {
      if (connectionState.isValid || !connectionState.fromNode || !project) return;

      const clientX =
        "changedTouches" in event ? event.changedTouches[0]?.clientX ?? 0 : event.clientX;
      const clientY =
        "changedTouches" in event ? event.changedTouches[0]?.clientY ?? 0 : event.clientY;
      const dropPt = screenToFlowPosition({ x: clientX, y: clientY });
      const fromId = connectionState.fromNode.id;
      const rawFromHandle = connectionState.fromHandle?.id ?? null;
      const cleanFromHandle =
        !rawFromHandle ||
        rawFromHandle.startsWith("bus-snap-") ||
        ["top", "bottom", "left", "right"].includes(rawFromHandle)
          ? null
          : rawFromHandle;

      // Find any CAN Bus rail whose horizontal bounding box contains the drop point (with generous 44px margin)
      for (const n of rfNodes) {
        if (n.id === fromId) continue;
        const topo = (n.data as unknown as CanxFlowData)?.topo;
        if (!topo) continue;

        if (topo.kind === "can_bus") {
          const busLen =
            (n.data as unknown as CanxFlowData)?.busLength ??
            topo.config.length ??
            DEFAULT_BUS_LENGTH;
          const left = n.position.x - 28;
          const right = n.position.x + busLen + 28;
          const centerY = n.position.y + BUS_RAIL_HEIGHT / 2;

          if (dropPt.x >= left && dropPt.x <= right && Math.abs(dropPt.y - centerY) <= 44) {
            connectNodes({
              id: `e_${fromId}_${n.id}_${Date.now()}`,
              source: fromId,
              source_handle: cleanFromHandle,
              target: n.id,
              target_handle: null,
              bus_tap_ratio: null,
            });
            return;
          }
        }
      }
    },
    [project, rfNodes, screenToFlowPosition, connectNodes]
  );

  const handleAutoLayout = async () => {
    if (!project) return;
    const optimized = computeAutoLayout(project);
    await applyAutoLayout(optimized);
    setTimeout(() => fitView({ padding: 0.14, duration: 280 }), 60);
  };

  return (
    <div style={{ width: "100%", height: "100%", display: "flex", flexDirection: "column" }}>
      <div style={{ flex: 1, minHeight: 0, position: "relative" }}>
        <ReactFlow
          nodes={rfNodes}
          edges={flowEdges}
          nodeTypes={nodeTypes}
          edgeTypes={edgeTypes}
          connectionMode={ConnectionMode.Loose}
          connectionRadius={44}
          panActivationKeyCode={null}
          multiSelectionKeyCode={["Meta", "Control"]}
          selectionKeyCode="Shift"
          onNodesChange={onNodesChange}
          onNodeDragStart={onNodeDragStart}
          onNodeDragStop={onNodeDragStop}
          onSelectionDragStart={onSelectionDragStart}
          onSelectionDragStop={onSelectionDragStop}
          onSelectionChange={onSelectionChange}
          onConnect={onConnect}
          onConnectEnd={onConnectEnd}
          onNodeClick={(ev, node) => {
            if (!ev.ctrlKey && !ev.metaKey && !ev.shiftKey) {
              selectNode(node.id);
              setSelectedEdgeId(null);
            }
          }}
          onEdgeClick={(_, edge) => {
            setSelectedEdgeId(edge.id);
            selectNodes([]);
          }}
          onPaneClick={() => {
            setSelectedEdgeId(null);
            selectNodes([]);
            setCtxMenu(null);
          }}
          onEdgeContextMenu={(ev, edge) => {
            ev.preventDefault();
            setSelectedEdgeId(edge.id);
            setCtxMenu({
              x: ev.clientX,
              y: ev.clientY,
              type: "edge",
              id: edge.id,
              label: `${edge.source} ↔ ${edge.target}`,
            });
          }}
          onNodeContextMenu={(ev, node) => {
            ev.preventDefault();
            const topo = (node.data as unknown as CanxFlowData)?.topo;
            if (!topo) return;
            const inMultiSelection = selectedNodeIdsRef.current.includes(node.id);
            if (!inMultiSelection) {
              selectNode(node.id);
              setSelectedEdgeId(null);
            }
            const activeCount = inMultiSelection ? selectedNodeIdsRef.current.length : 1;
            setCtxMenu({
              x: ev.clientX,
              y: ev.clientY,
              type: "node",
              id: node.id,
              label: activeCount > 1 ? `已选中 ${activeCount} 个模组` : topo.name,
              node: topo,
            });
          }}
          deleteKeyCode={null}
          fitView
          fitViewOptions={{ padding: 0.14 }}
          proOptions={{ hideAttribution: true }}
        >
          <Background variant={BackgroundVariant.Dots} gap={20} size={1.1} color="#d5dce6" />
          <Controls showInteractive={false} />
          <MiniMap
            style={{
              background: "#ffffff",
              border: "1px solid #e5e7eb",
              borderRadius: 8,
            }}
            maskColor="rgba(241, 243, 244, 0.72)"
            nodeColor={(n) => {
              const topo = (n.data as unknown as CanxFlowData)?.topo;
              if (!topo) return "#94a3b8";
              if (topo.kind === "can_bus") return topo.config.mode === "live" ? "#1a73e8" : "#d97706";
              if (topo.kind === "can_channel") return "#60a5fa";
              if (topo.kind === "log_replay") return "#f59e0b";
              if (topo.kind === "custom_module") return "#005fb8";
              return "#8b5cf6";
            }}
          />
        </ReactFlow>

        {/* Top-Right Floating Auto-Layout Optimizer Button (+ compact ? hint restore) */}
        <div style={{ position: "absolute", top: 10, right: 12, zIndex: 15, display: "flex", gap: 4 }}>
          {hintDismissed && (
            <button
              className="btn btn-icon"
              style={{ boxShadow: "var(--shadow-sm)" }}
              onClick={() => setHintDismissed(false)}
              title="显示画布操作提示条"
            >
              <HelpCircle size={13} color="#4a5565" />
            </button>
          )}
          <button
            className="btn"
            style={{ boxShadow: "var(--shadow-sm)" }}
            onClick={handleAutoLayout}
            title="自动优化总线长度、模块排布和垂直连线"
          >
            <Sparkles size={12} color="#005fb8" /> 自动优化拓扑
          </button>
        </div>
      </div>

      {/* Dedicated Non-Overlapping 24px Footer Hint Strip (below ReactFlow, never covers Controls/MiniMap) */}
      {!hintDismissed && (
        <div className="canvas-hint-strip">
          <span
            className="canvas-hint-text"
            title="拖线至总线任意位置自动吸附 · Ctrl+点击/Shift+框选多选拖动 · Space 停用/启用 · 双击打开独立窗口 · Del 或右键删除"
          >
            拖线至总线任意位置自动吸附 · <b>Ctrl+点击 / Shift+框选</b>多选拖动 · 按 <b>Space</b> 停用/启用 · 双击打开独立窗口 · <b>Del</b> 或右键删除
          </span>
          <button
            type="button"
            className="canvas-hint-close"
            title="隐藏操作提示条"
            onClick={() => setHintDismissed(true)}
          >
            <X size={12} />
          </button>
        </div>
      )}

      {/* Viewport-Clamped Right-Click Context Menu */}
      {ctxMenu && (() => {
        const targetIds =
          ctxMenu.type === "node"
            ? selectedNodeIds.includes(ctxMenu.id) && selectedNodeIds.length > 1
              ? selectedNodeIds
              : [ctxMenu.id]
            : [];
        const targetIdSet = new Set(targetIds);
        const targetNodes =
          ctxMenu.type === "node" && project
            ? project.nodes.filter((n) => targetIdSet.has(n.id))
            : ctxMenu.node
            ? [ctxMenu.node]
            : [];
        const anyEnabled = targetNodes.some((n) => isTopoNodeEnabled(n));

        return (
          <div
            ref={ctxMenuRef}
            className="context-menu"
            style={{
              left: ctxMenuPos?.left ?? Math.max(8, Math.min(ctxMenu.x, window.innerWidth - 200)),
              top: ctxMenuPos?.top ?? Math.max(8, Math.min(ctxMenu.y, window.innerHeight - 120)),
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <div
              style={{
                padding: "4px 10px 6px",
                fontSize: 11,
                color: "var(--text-muted)",
                borderBottom: "1px solid var(--border)",
                marginBottom: 4,
              }}
            >
              {ctxMenu.label}
            </div>
            {ctxMenu.type === "edge" ? (
              <button
                className="context-menu-item danger"
                onClick={() => {
                  disconnectEdge(ctxMenu.id);
                  setSelectedEdgeId(null);
                  setCtxMenu(null);
                }}
              >
                <Trash2 size={13} /> 删除连线 (Delete)
              </button>
            ) : (
              <>
                {targetIds.length <= 1 && (
                  <button
                    className="context-menu-item"
                    onClick={() => {
                      if (ctxMenu.node) openNodeWindow(ctxMenu.node);
                      setCtxMenu(null);
                    }}
                  >
                    <ExternalLink size={13} /> 打开独立窗口 / IDE
                  </button>
                )}
                <button
                  className="context-menu-item"
                  onClick={() => {
                    void setNodesEnabled(targetIds, !anyEnabled);
                    setCtxMenu(null);
                  }}
                >
                  {anyEnabled ? <PowerOff size={13} /> : <Power size={13} />}
                  {anyEnabled ? "停用模组 (Space)" : "启用模组 (Space)"}
                </button>
                <button
                  className="context-menu-item danger"
                  onClick={() => {
                    void deleteNodes(targetIds);
                    setCtxMenu(null);
                  }}
                >
                  <Trash2 size={13} />{" "}
                  {targetIds.length > 1 ? `删除 ${targetIds.length} 个模组 (Del)` : "删除模组 (Del)"}
                </button>
              </>
            )}
          </div>
        );
      })()}
    </div>
  );
};

export const TopologyCanvas: React.FC = () => (
  <ReactFlowProvider>
    <TopologyCanvasInner />
  </ReactFlowProvider>
);
