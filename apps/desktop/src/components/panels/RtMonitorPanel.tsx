import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Cpu,
  ExternalLink,
  Gauge,
  Pause,
  Play,
  RefreshCw,
  ShieldAlert,
  Square,
  Timer,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type {
  CyclicFault,
  CyclicTaskStats,
  RtStatusSnapshot,
} from "../../types/canx";

type RtTab = "all" | "cyclic" | "trigger" | "monitor" | "rhai" | "isotp";
type FaultPreset = "none" | "drop_3" | "drop_all" | "stop" | "bad_crc" | "freeze_counter" | "jump_5";

interface RtMonitorPanelProps {
  standalone?: boolean;
  onClose?: () => void;
}

function formatCanIdHex(id: number, isExtended?: boolean): string {
  const hex = id.toString(16).toUpperCase();
  return `0x${isExtended ? hex.padStart(8, "0") : hex.padStart(3, "0")}`;
}

function formatPeriod(periodUs: number): string {
  if (periodUs >= 1000 && periodUs % 1000 === 0) {
    return `${periodUs / 1000} ms`;
  }
  if (periodUs >= 1000) {
    return `${(periodUs / 1000).toFixed(2)} ms`;
  }
  return `${periodUs} μs`;
}

function formatFaultBadge(fault: CyclicFault): { label: string; cls: string } {
  switch (fault.kind) {
    case "none":
      return { label: "正常", cls: "pill-green" };
    case "drop":
      return {
        label: fault.count != null ? `丢帧(${fault.count})` : "持续丢帧",
        cls: "pill-amber",
      };
    case "stop":
      return { label: "停发", cls: "pill-rose" };
    case "bad_crc":
      return { label: "错CRC", cls: "pill-rose" };
    case "freeze_counter":
      return { label: "冻Counter", cls: "pill-amber" };
    case "jump_counter":
      return { label: `跳Counter(${fault.delta >= 0 ? `+${fault.delta}` : fault.delta})`, cls: "pill-amber" };
    default:
      return { label: "未知", cls: "pill-slate" };
  }
}

function presetToFault(preset: FaultPreset): CyclicFault {
  switch (preset) {
    case "none":
      return { kind: "none" };
    case "drop_3":
      return { kind: "drop", count: 3 };
    case "drop_all":
      return { kind: "drop", count: null };
    case "stop":
      return { kind: "stop" };
    case "bad_crc":
      return { kind: "bad_crc", xor_mask: 0xff };
    case "freeze_counter":
      return { kind: "freeze_counter" };
    case "jump_5":
      return { kind: "jump_counter", delta: 5 };
  }
}

const EMPTY_SNAPSHOT: RtStatusSnapshot = {
  running: false,
  timer_thread_active: false,
  timer_wakeup_count: 0,
  cyclic_tasks: [],
  triggers: [],
  cycle_monitors: [],
  latency_monitors: [],
  rhai_nodes: [],
  isotp_sessions: [],
};

export const RtMonitorPanel: React.FC<RtMonitorPanelProps> = ({
  standalone = false,
  onClose,
}) => {
  const measurementState = useCanxStore((s) => s.measurementState);
  const rtStatus = useCanxStore((s) => s.rtStatus);
  const refreshRtStatus = useCanxStore((s) => s.refreshRtStatus);
  const openRtMonitorWindow = useCanxStore((s) => s.openRtMonitorWindow);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [activeTab, setActiveTab] = useState<RtTab>("all");
  const [faultSelection, setFaultSelection] = useState<Record<string, FaultPreset>>({});
  const [busyActionId, setBusyActionId] = useState<string | null>(null);

  const snap = rtStatus ?? EMPTY_SNAPSHOT;

  // REDLINE: 0 polling when idle!
  // - When measurementState !== "running": NO setInterval; refresh only on mount,
  //   measurement-state change, rt-updated (store listener), and visibilitychange.
  // - When measurementState === "running": refresh via rt-updated + visible-only 500ms interval.
  useEffect(() => {
    if (document.visibilityState === "visible") {
      void refreshRtStatus();
    }

    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        void refreshRtStatus();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    const timer =
      measurementState === "running"
        ? window.setInterval(() => {
            if (document.visibilityState === "visible") {
              void refreshRtStatus();
            }
          }, 500)
        : null;

    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      if (timer !== null) {
        window.clearInterval(timer);
      }
    };
  }, [measurementState, refreshRtStatus]);

  const runAction = useCallback(
    async (actionKey: string, fn: () => Promise<unknown>, successMsg?: string) => {
      setBusyActionId(actionKey);
      try {
        await fn();
        await refreshRtStatus();
        if (successMsg) {
          pushToast("success", successMsg);
        }
      } catch (e) {
        pushToast("error", `RT 操作失败: ${String(e)}`);
      } finally {
        setBusyActionId(null);
      }
    },
    [refreshRtStatus, pushToast]
  );

  const handleToggleCyclicPause = (task: CyclicTaskStats) => {
    if (task.paused) {
      void runAction(`pause_${task.id}`, () => api.rtResumeCyclic(task.id), `已恢复周期任务 ${task.id}`);
    } else {
      void runAction(`pause_${task.id}`, () => api.rtPauseCyclic(task.id), `已暂停周期任务 ${task.id}`);
    }
  };

  const handleStopCyclic = (taskId: string) => {
    void runAction(`stop_${taskId}`, () => api.rtStopCyclic(taskId), `已停止周期任务 ${taskId}`);
  };

  const handleApplyFault = (taskId: string) => {
    const preset = faultSelection[taskId] ?? "none";
    const fault = presetToFault(preset);
    void runAction(
      `fault_${taskId}`,
      () => api.rtInjectCyclicFault(taskId, fault),
      preset === "none" ? `已清除任务 ${taskId} 故障注入` : `已注入故障 (${preset}) 到 ${taskId}`
    );
  };

  const handleRemoveTrigger = (triggerId: string) => {
    void runAction(`trg_${triggerId}`, () => api.rtRemoveTrigger(triggerId), `已移除触发规则 ${triggerId}`);
  };

  const handleRemoveMonitor = (monitorId: string) => {
    void runAction(`mon_${monitorId}`, () => api.rtRemoveMonitor(monitorId), `已移除监控 ${monitorId}`);
  };

  const summary = useMemo(() => {
    const activeCyclic = snap.cyclic_tasks.filter((t) => !t.paused).length;
    const totalHits = snap.triggers.reduce((acc, t) => acc + t.hit_count, 0);
    const totalViolations = snap.cycle_monitors.reduce((acc, m) => acc + m.violations, 0);
    const totalTimeouts = snap.latency_monitors.reduce((acc, m) => acc + m.timeouts, 0);
    const trippedRhai = snap.rhai_nodes.filter((n) => n.tripped).length;
    const activeIsoTp = snap.isotp_sessions.filter((s) => s.active).length;
    return {
      activeCyclic,
      totalHits,
      totalViolations,
      totalTimeouts,
      trippedRhai,
      activeIsoTp,
    };
  }, [snap]);

  const showCyclic = activeTab === "all" || activeTab === "cyclic";
  const showTrigger = activeTab === "all" || activeTab === "trigger";
  const showMonitor = activeTab === "all" || activeTab === "monitor";
  const showRhai = activeTab === "all" || activeTab === "rhai";
  const showIsoTp = activeTab === "all" || activeTab === "isotp";

  return (
    <div className="rt-monitor-root">
      {/* Toolbar Header */}
      <div className="ind-toolbar" style={{ justifyContent: "space-between" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
          <Gauge size={14} color="#167936" />
          <span style={{ fontWeight: 700, fontSize: 12 }}>RT 实时引擎监控（Phase 1–3）</span>
          <span className={`pill ${snap.running ? "pill-green" : "pill-slate"}`}>
            {snap.running ? "RUNNING" : "IDLE"}
          </span>
          <span
            className={`pill ${snap.timer_thread_active ? "pill-blue" : "pill-slate"}`}
            title="canx-rt 专用高精度 OS 定时线程状态"
          >
            OS Timer: {snap.timer_thread_active ? "Active" : "Idle"}
          </span>
          <span style={{ fontSize: 11, color: "var(--text-secondary)", fontFamily: "var(--font-mono)" }}>
            Wakeups: {snap.timer_wakeup_count}
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
          <button
            className="btn btn-sm"
            onClick={() => void refreshRtStatus()}
            title="立即刷新 RT 状态快照"
          >
            <RefreshCw size={11} /> 刷新
          </button>
          {!standalone && (
            <button
              className="btn btn-sm"
              onClick={() => void openRtMonitorWindow()}
              title="在独立窗口中打开 RT 实时监控"
            >
              <ExternalLink size={11} /> 独立窗口
            </button>
          )}
          {onClose && (
            <button
              className="btn btn-icon"
              onClick={onClose}
              title="关闭 RT 监控面板"
            >
              <X size={13} />
            </button>
          )}
        </div>
      </div>

      {/* KPI Bar */}
      <div className="rt-kpi-bar">
        <div className="rt-kpi-cell">
          <div className="xcp-kpi-label">
            <Timer size={11} color="#005fb8" /> OS 定时线程
          </div>
          <div className="xcp-kpi-val">
            {snap.timer_thread_active ? "Active (1ms+Spin)" : "Idle (0% Wake)"}{" "}
            <span style={{ color: "var(--text-muted)", fontWeight: 500 }}>
              · {snap.timer_wakeup_count}
            </span>
          </div>
        </div>
        <div className="rt-kpi-cell">
          <div className="xcp-kpi-label">
            <Activity size={11} color="#167936" /> CyclicTx 任务
          </div>
          <div className="xcp-kpi-val">
            {summary.activeCyclic} / {snap.cyclic_tasks.length} 活跃
          </div>
        </div>
        <div className="rt-kpi-cell">
          <div className="xcp-kpi-label">
            <Zap size={11} color="#b86200" /> TriggerEngine
          </div>
          <div className="xcp-kpi-val">
            {snap.triggers.length} 规则 · {summary.totalHits} 命中
          </div>
        </div>
        <div className="rt-kpi-cell">
          <div className="xcp-kpi-label">
            <Gauge size={11} color="#5e35b1" /> TimingMonitor
          </div>
          <div className="xcp-kpi-val">
            {snap.cycle_monitors.length} Cycle / {snap.latency_monitors.length} Lat
            {(summary.totalViolations > 0 || summary.totalTimeouts > 0) && (
              <span style={{ color: "#c62828", marginLeft: 6 }}>
                ({summary.totalViolations}V/{summary.totalTimeouts}T)
              </span>
            )}
          </div>
        </div>
        <div className="rt-kpi-cell">
          <div className="xcp-kpi-label">
            <Cpu size={11} color="#167936" /> Rhai RT / ISO-TP
          </div>
          <div className="xcp-kpi-val">
            {snap.rhai_nodes.length} 节点
            {summary.trippedRhai > 0 && (
              <span style={{ color: "#c62828", marginLeft: 4 }}>
                ({summary.trippedRhai} 熔断)
              </span>
            )}{" "}
            · {summary.activeIsoTp}/{snap.isotp_sessions.length} ISO-TP
          </div>
        </div>
      </div>

      {/* Category Tabs */}
      <div className="xcp-ind-tabs">
        <button
          className={`xcp-ind-tab ${activeTab === "all" ? "active" : ""}`}
          onClick={() => setActiveTab("all")}
        >
          全部总览
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "cyclic" ? "active" : ""}`}
          onClick={() => setActiveTab("cyclic")}
        >
          CyclicTx + E2E ({snap.cyclic_tasks.length})
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "trigger" ? "active" : ""}`}
          onClick={() => setActiveTab("trigger")}
        >
          TriggerEngine ({snap.triggers.length})
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "monitor" ? "active" : ""}`}
          onClick={() => setActiveTab("monitor")}
        >
          TimingMonitor ({snap.cycle_monitors.length + snap.latency_monitors.length})
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "rhai" ? "active" : ""}`}
          onClick={() => setActiveTab("rhai")}
        >
          Rhai RT 节点 ({snap.rhai_nodes.length})
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "isotp" ? "active" : ""}`}
          onClick={() => setActiveTab("isotp")}
        >
          ISO-TP 会话 ({snap.isotp_sessions.length})
        </button>
      </div>

      {/* Scrollable Sections */}
      <div className="rt-scroll-body">
        {/* 1. CyclicTx + E2E */}
        {showCyclic && (
          <section className="rt-section">
            <div className="rt-section-hdr">
              <span>CyclicTx 周期发送与 E2E 故障注入 ({snap.cyclic_tasks.length})</span>
            </div>
            {snap.cyclic_tasks.length === 0 ? (
              <div className="rt-empty">暂无活跃 CyclicTx 任务</div>
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>Task ID</th>
                      <th>Owner</th>
                      <th>Bus</th>
                      <th>CAN ID</th>
                      <th>周期</th>
                      <th>状态</th>
                      <th>E2E / 故障</th>
                      <th>TX / Drop / Err</th>
                      <th>Jitter (Last / Max)</th>
                      <th>控制与故障注入</th>
                    </tr>
                  </thead>
                  <tbody>
                    {snap.cyclic_tasks.map((task) => {
                      const faultMeta = formatFaultBadge(task.fault);
                      const selectedPreset = faultSelection[task.id] ?? "none";
                      return (
                        <tr key={task.id}>
                          <td>{task.id}</td>
                          <td>{task.owner_id}</td>
                          <td>{task.bus_id}</td>
                          <td>
                            {formatCanIdHex(task.can_id, task.is_extended)}{" "}
                            {task.is_fd && <span className="pill pill-blue">FD</span>}
                          </td>
                          <td>{formatPeriod(task.period_us)}</td>
                          <td>
                            <span className={`pill ${task.paused ? "pill-amber" : "pill-green"}`}>
                              {task.paused ? "已暂停" : "发送中"}
                            </span>
                          </td>
                          <td>
                            <span className={`pill ${faultMeta.cls}`}>{faultMeta.label}</span>
                          </td>
                          <td>
                            {task.tx_count} / {task.dropped_count} /{" "}
                            <span style={{ color: task.error_count > 0 ? "#c62828" : undefined }}>
                              {task.error_count}
                            </span>
                          </td>
                          <td>
                            {task.last_jitter_us} μs / {task.max_abs_jitter_us} μs
                          </td>
                          <td>
                            <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                              <button
                                className="btn btn-xs"
                                disabled={busyActionId === `pause_${task.id}`}
                                onClick={() => handleToggleCyclicPause(task)}
                                title={task.paused ? "恢复任务" : "暂停任务"}
                              >
                                {task.paused ? <Play size={10} /> : <Pause size={10} />}
                                {task.paused ? "恢复" : "暂停"}
                              </button>
                              <button
                                className="btn btn-xs btn-danger"
                                disabled={busyActionId === `stop_${task.id}`}
                                onClick={() => handleStopCyclic(task.id)}
                                title="停止并移除周期任务"
                              >
                                <Square size={10} /> 停止
                              </button>
                              <select
                                className="xcp-cell-select"
                                value={selectedPreset}
                                onChange={(e) =>
                                  setFaultSelection((prev) => ({
                                    ...prev,
                                    [task.id]: e.target.value as FaultPreset,
                                  }))
                                }
                              >
                                <option value="none">正常 (清除故障)</option>
                                <option value="drop_3">丢帧 3 次</option>
                                <option value="drop_all">持续丢帧</option>
                                <option value="stop">停发 (Stop)</option>
                                <option value="bad_crc">错 CRC (BadCRC)</option>
                                <option value="freeze_counter">冻 Counter</option>
                                <option value="jump_5">跳 Counter (+5)</option>
                              </select>
                              <button
                                className="btn btn-xs"
                                disabled={busyActionId === `fault_${task.id}`}
                                onClick={() => handleApplyFault(task.id)}
                                title="应用所选故障注入到 CyclicTx 任务"
                              >
                                <ShieldAlert size={10} /> 注入
                              </button>
                            </div>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        )}

        {/* 2. TriggerEngine */}
        {showTrigger && (
          <section className="rt-section">
            <div className="rt-section-hdr">
              <span>TriggerEngine 零 IPC 触发应答规则 ({snap.triggers.length})</span>
            </div>
            {snap.triggers.length === 0 ? (
              <div className="rt-empty">暂无 TriggerEngine 触发规则</div>
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>Rule ID</th>
                      <th>名称</th>
                      <th>Owner</th>
                      <th>延迟</th>
                      <th>模式</th>
                      <th>状态</th>
                      <th>命中 / 动作次数</th>
                      <th>末次执行耗时</th>
                      <th>操作</th>
                    </tr>
                  </thead>
                  <tbody>
                    {snap.triggers.map((trg) => (
                      <tr key={trg.id}>
                        <td>{trg.id}</td>
                        <td>{trg.name || "—"}</td>
                        <td>{trg.owner_id}</td>
                        <td>{trg.delay_us === 0 ? "0 μs (立即)" : `${trg.delay_us} μs`}</td>
                        <td>
                          <span className="pill pill-slate">
                            {trg.one_shot ? "One-Shot" : "连续"}
                          </span>
                        </td>
                        <td>
                          <span className={`pill ${trg.enabled ? "pill-green" : "pill-disabled"}`}>
                            {trg.enabled ? "启用" : "已禁用"}
                          </span>
                        </td>
                        <td>
                          {trg.hit_count} / {trg.action_count}
                        </td>
                        <td>
                          {trg.last_exec_latency_us != null
                            ? `${trg.last_exec_latency_us} μs`
                            : "—"}
                        </td>
                        <td>
                          <button
                            className="btn btn-xs btn-danger"
                            disabled={busyActionId === `trg_${trg.id}`}
                            onClick={() => handleRemoveTrigger(trg.id)}
                          >
                            <Trash2 size={10} /> 移除
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        )}

        {/* 3. Phase 3 TimingMonitor (CycleMonitor + LatencyMonitor) */}
        {showMonitor && (
          <section className="rt-section">
            <div className="rt-section-hdr">
              <span>
                TimingMonitor 周期与延迟监控 — Phase 3 ({snap.cycle_monitors.length} Cycle /{" "}
                {snap.latency_monitors.length} Latency)
              </span>
            </div>

            {snap.cycle_monitors.length === 0 && snap.latency_monitors.length === 0 ? (
              <div className="rt-empty">暂无 CycleMonitor 或 LatencyMonitor 实例</div>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                {snap.cycle_monitors.length > 0 && (
                  <div className="table-wrap">
                    <table className="data-table">
                      <thead>
                        <tr>
                          <th>Cycle ID</th>
                          <th>Owner</th>
                          <th>Bus</th>
                          <th>CAN ID</th>
                          <th>期望周期 (±容差)</th>
                          <th>样本 / 间隔</th>
                          <th>Min / Avg / Max (μs)</th>
                          <th>Jitter / P2P (μs)</th>
                          <th>Violations</th>
                          <th>Dropped Est</th>
                          <th>时间戳源</th>
                          <th>操作</th>
                        </tr>
                      </thead>
                      <tbody>
                        {snap.cycle_monitors.map((cm) => (
                          <tr key={cm.id}>
                            <td>{cm.id}</td>
                            <td>{cm.owner_id}</td>
                            <td>{cm.bus_id}</td>
                            <td>{formatCanIdHex(cm.can_id)}</td>
                            <td>
                              {cm.expected_period_us} μs (±{cm.tolerance_pct}%)
                            </td>
                            <td>
                              {cm.sample_count} / {cm.delta_count}
                            </td>
                            <td>
                              {cm.min_us ?? "—"} / {cm.avg_us.toFixed(1)} / {cm.max_us ?? "—"}
                            </td>
                            <td>
                              {cm.jitter_us.toFixed(1)} / {cm.peak_to_peak_jitter_us}
                            </td>
                            <td>
                              <span
                                className={`pill ${
                                  cm.violations > 0 ? "pill-rose" : "pill-green"
                                }`}
                              >
                                {cm.violations}
                              </span>
                            </td>
                            <td>
                              <span
                                className={`pill ${
                                  cm.dropped_est > 0 ? "pill-amber" : "pill-slate"
                                }`}
                              >
                                {cm.dropped_est}
                              </span>
                            </td>
                            <td>
                              <span
                                className={`pill ${
                                  cm.uses_hw_timestamp ? "pill-green" : "pill-slate"
                                }`}
                              >
                                {cm.uses_hw_timestamp ? "HW TS" : "SW TS"}
                              </span>
                            </td>
                            <td>
                              <button
                                className="btn btn-xs btn-danger"
                                disabled={busyActionId === `mon_${cm.id}`}
                                onClick={() => handleRemoveMonitor(cm.id)}
                              >
                                <Trash2 size={10} /> 移除
                              </button>
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}

                {snap.latency_monitors.length > 0 && (
                  <div className="table-wrap">
                    <table className="data-table">
                      <thead>
                        <tr>
                          <th>Latency ID</th>
                          <th>Owner</th>
                          <th>Req → Resp ID</th>
                          <th>超时阈值</th>
                          <th>样本数</th>
                          <th>Min / Avg / P99 / Max (μs)</th>
                          <th>Timeouts</th>
                          <th>操作</th>
                        </tr>
                      </thead>
                      <tbody>
                        {snap.latency_monitors.map((lm) => (
                          <tr key={lm.id}>
                            <td>{lm.id}</td>
                            <td>{lm.owner_id}</td>
                            <td>
                              {formatCanIdHex(lm.req_id)} → {formatCanIdHex(lm.resp_id)}
                            </td>
                            <td>{lm.timeout_us} μs</td>
                            <td>{lm.sample_count}</td>
                            <td>
                              {lm.min_us ?? "—"} / {lm.avg_us.toFixed(1)} / {lm.p99_us ?? "—"} /{" "}
                              {lm.max_us ?? "—"}
                            </td>
                            <td>
                              <span
                                className={`pill ${
                                  lm.timeouts > 0 ? "pill-rose" : "pill-green"
                                }`}
                              >
                                {lm.timeouts}
                              </span>
                            </td>
                            <td>
                              <button
                                className="btn btn-xs btn-danger"
                                disabled={busyActionId === `mon_${lm.id}`}
                                onClick={() => handleRemoveMonitor(lm.id)}
                              >
                                <Trash2 size={10} /> 移除
                              </button>
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </div>
            )}
          </section>
        )}

        {/* 4. Rhai RT Nodes */}
        {showRhai && (
          <section className="rt-section">
            <div className="rt-section-hdr">
              <span>Rhai 无 GC 实时节点宿主 ({snap.rhai_nodes.length})</span>
            </div>
            {snap.rhai_nodes.length === 0 ? (
              <div className="rt-empty">暂无已加载的 Rhai 实时 ECU 节点</div>
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>节点 ID</th>
                      <th>脚本路径</th>
                      <th>调用 / Op 次数</th>
                      <th>活跃定时器数</th>
                      <th>熔断状态</th>
                      <th>备注 / 末次错误</th>
                    </tr>
                  </thead>
                  <tbody>
                    {snap.rhai_nodes.map((node) => (
                      <tr key={node.node_id}>
                        <td>{node.name || node.node_id}</td>
                        <td>{node.script_path}</td>
                        <td>{node.call_count ?? node.op_count ?? 0}</td>
                        <td>{node.active_timers ?? node.timer_count ?? 0}</td>
                        <td>
                          {node.tripped ? (
                            <span className="pill pill-rose" title="触发 max_operations 步数熔断">
                              <AlertTriangle size={10} /> TRIPPED (已熔断)
                            </span>
                          ) : (
                            <span className="pill pill-green">
                              <CheckCircle2 size={10} /> 正常
                            </span>
                          )}
                        </td>
                        <td style={{ color: node.last_error ? "#c62828" : "var(--text-muted)" }}>
                          {node.last_error || "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        )}

        {/* 5. ISO-TP Sessions */}
        {showIsoTp && (
          <section className="rt-section">
            <div className="rt-section-hdr">
              <span>ISO-TP (ISO 15765-2) 会话 ({snap.isotp_sessions.length})</span>
            </div>
            {snap.isotp_sessions.length === 0 ? (
              <div className="rt-empty">暂无活跃 ISO-TP 会话</div>
            ) : (
              <div className="table-wrap">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>Session ID</th>
                      <th>Owner</th>
                      <th>Bus</th>
                      <th>TX → RX ID</th>
                      <th>TX PDUs</th>
                      <th>RX PDUs</th>
                      <th>状态</th>
                    </tr>
                  </thead>
                  <tbody>
                    {snap.isotp_sessions.map((s) => (
                      <tr key={s.session_id}>
                        <td>{s.session_id}</td>
                        <td>{s.owner_id}</td>
                        <td>{s.bus_id}</td>
                        <td>
                          {formatCanIdHex(s.tx_id)} → {formatCanIdHex(s.rx_id)}
                        </td>
                        <td>{s.tx_pdus}</td>
                        <td>{s.rx_pdus}</td>
                        <td>
                          <span className={`pill ${s.active ? "pill-green" : "pill-slate"}`}>
                            {s.active ? "Active" : "Idle"}
                          </span>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        )}
      </div>
    </div>
  );
};
