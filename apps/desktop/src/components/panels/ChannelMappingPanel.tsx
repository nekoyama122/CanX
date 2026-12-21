import React from "react";
import { AlertTriangle, Cable, RefreshCw } from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { TopologyNode } from "../../types/canx";

interface ChannelMappingPanelProps {
  nodeId?: string;
}

export const ChannelMappingPanel: React.FC<ChannelMappingPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const devices = useCanxStore((s) => s.devices);
  const virtualStats = useCanxStore((s) => s.virtualStats);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const pushToast = useCanxStore((s) => s.pushToast);

  const channelNodes = (project?.nodes ?? []).filter((n) => n.kind === "can_channel");
  const activeNode =
    (nodeId ? channelNodes.find((n) => n.id === nodeId) : channelNodes[0]) ?? null;

  if (!activeNode || activeNode.kind !== "can_channel") {
    return <div className="empty-state">未找到对应的 CAN 通道模块。</div>;
  }

  const cfg = activeNode.config;
  const connectedEdge = project?.edges.find(
    (e) => e.source === activeNode.id || e.target === activeNode.id
  );
  const connectedBusId = connectedEdge
    ? connectedEdge.source === activeNode.id
      ? connectedEdge.target
      : connectedEdge.source
    : undefined;

  const updateCfg = (patch: Partial<typeof cfg>, name?: string) => {
    const next: TopologyNode = {
      ...activeNode,
      name: name ?? activeNode.name,
      config: { ...cfg, ...patch },
    };
    upsertNode(next);
  };

  const handleDeviceChange = (serial: string) => {
    const dev = devices.find((d) => d.serial === serial);
    if (!dev) return;
    updateCfg({
      mapping: {
        driver_kind: dev.kind,
        device_serial: dev.serial,
        hardware_channel: 1,
        is_virtual: dev.is_virtual,
      },
    });
    pushToast("success", `已将 ${activeNode.name} 映射到 ${dev.model}`);
  };

  const currentDevice = devices.find((d) => d.serial === cfg.mapping.device_serial) ?? devices[0];
  const stats = cfg.mapping.is_virtual
    ? virtualStats.find((s) => s.channel_index === cfg.mapping.hardware_channel)
    : undefined;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14, height: "100%", overflow: "auto" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Cable size={17} color="#1a73e8" />
          <h3 style={{ fontSize: 15, fontWeight: 600 }}>
            CAN 通道映射 — <span style={{ color: "#1a73e8" }}>{activeNode.name}</span>
          </h3>
          <span className={`pill ${cfg.mapping.is_virtual ? "pill-blue" : "pill-green"}`}>
            {cfg.mapping.is_virtual ? "虚拟通道" : "真实硬件"}
          </span>
        </div>
        <button
          className="btn btn-sm"
          onClick={async () => {
            await useCanxStore.getState().init();
            pushToast("info", "已重新扫描可用硬件（Virtual VN1630 + Vector XL）");
          }}
        >
          <RefreshCw size={12} /> 扫描硬件
        </button>
      </div>

      <div className="card">
        <div className="form-grid">
          <div className="field">
            <label>通道模块名称</label>
            <input
              className="input"
              value={activeNode.name}
              onChange={(e) => updateCfg({}, e.target.value)}
            />
          </div>
          <div className="field">
            <label>逻辑通道号 (Logical CH)</label>
            <input
              className="input"
              type="number"
              min={1}
              max={16}
              value={cfg.logical_channel}
              onChange={(e) => updateCfg({ logical_channel: Number(e.target.value) || 1 })}
            />
          </div>
          <div className="field">
            <label>映射设备（虚拟 / 物理硬件）</label>
            <select
              className="select"
              value={cfg.mapping.device_serial}
              onChange={(e) => handleDeviceChange(e.target.value)}
            >
              {devices.map((d) => (
                <option key={d.serial} value={d.serial}>
                  {d.model} [{d.serial}]
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <label>目标硬件通道</label>
            <select
              className="select"
              value={cfg.mapping.hardware_channel}
              onChange={(e) =>
                updateCfg({
                  mapping: { ...cfg.mapping, hardware_channel: Number(e.target.value) },
                })
              }
            >
              {(currentDevice?.channels ?? [1, 2, 3, 4].map((i) => ({ channel_index: i, label: `CH${i}` }))).map(
                (ch) => (
                  <option key={ch.channel_index} value={ch.channel_index}>
                    {ch.label}
                  </option>
                )
              )}
            </select>
          </div>
        </div>
        <div style={{ marginTop: 10, display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 10 }}>
          <label style={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12, cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={cfg.silent}
              onChange={(e) => updateCfg({ silent: e.target.checked })}
            />
            <span><b>只听模式 (Silent Mode)</b> — 仅监听总线报文，禁止向物理总线发包（实车联调推荐先开启）</span>
          </label>
          <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
            切换虚拟/真实硬件仅改此处映射，画布连线与脚本无需改动
          </span>
        </div>
      </div>

      {!cfg.mapping.is_virtual && (
        <div className="card" style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.6 }}>
          <b style={{ color: "#167936" }}>真实 Vector XL 硬件通道（{cfg.mapping.device_serial} · CH{cfg.mapping.hardware_channel}）</b>
          <div style={{ marginTop: 4 }}>
            点击顶栏 <b>「开始测量」</b> 后将通过 <code>vxlapi64.dll</code> 按所连 CAN 总线的波特率/采样点（支持 Classic CAN 与 CAN-FD）打开通道并实时收发；停止测量时自动释放硬件端口。
          </div>
        </div>
      )}

      {cfg.mapping.is_virtual && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <b style={{ fontSize: 13, color: "#1a73e8" }}>
              Virtual VN1630 状态与故障注入（CH{cfg.mapping.hardware_channel}）
            </b>
            {stats && (
              <div style={{ display: "flex", gap: 14, fontFamily: "var(--font-mono)", fontSize: 12 }}>
                <span>TX: <b>{stats.tx_count}</b></span>
                <span>RX: <b>{stats.rx_count}</b></span>
                <span>ERR: <b style={{ color: stats.error_count > 0 ? "#d93025" : "#188038" }}>{stats.error_count}</b></span>
                <span>负载: <b style={{ color: "#1a73e8" }}>{stats.bus_load_pct.toFixed(1)}%</b></span>
              </div>
            )}
          </div>

          <div className="form-grid">
            <div className="field">
              <label>虚拟线束跨通道短接</label>
              <select
                className="select"
                value={cfg.virtual_loopback_to ?? ""}
                onChange={(e) =>
                  updateCfg({
                    virtual_loopback_to: e.target.value ? Number(e.target.value) : null,
                  })
                }
              >
                <option value="">不短接（标准总线模式）</option>
                {[1, 2, 3, 4]
                  .filter((i) => i !== cfg.mapping.hardware_channel)
                  .map((i) => (
                    <option key={i} value={i}>
                      短接到 Virtual CH{i}
                    </option>
                  ))}
              </select>
            </div>
            <div className="field">
              <label>模拟丢包率 (%)</label>
              <input
                className="input"
                type="number"
                min={0}
                max={100}
                step={1}
                value={cfg.fault_drop_rate_pct}
                onChange={(e) => updateCfg({ fault_drop_rate_pct: Number(e.target.value) || 0 })}
              />
            </div>
            <div className="field">
              <label>模拟通信延迟 (us)</label>
              <input
                className="input"
                type="number"
                min={0}
                max={50000}
                step={100}
                value={cfg.fault_latency_us}
                onChange={(e) => updateCfg({ fault_latency_us: Number(e.target.value) || 0 })}
              />
            </div>
            <div className="field" style={{ justifyContent: "flex-end" }}>
              <div style={{ display: "flex", gap: 6 }}>
                <button
                  className={`btn btn-sm ${cfg.fault_bus_off ? "btn-stop" : ""}`}
                  onClick={() => updateCfg({ fault_bus_off: !cfg.fault_bus_off })}
                >
                  <AlertTriangle size={12} /> {cfg.fault_bus_off ? "恢复 Bus-Off" : "注入 Bus-Off"}
                </button>
                {connectedBusId && (
                  <button
                    className="btn btn-sm"
                    onClick={async () => {
                      await api.injectVirtualError(cfg.mapping.hardware_channel, connectedBusId);
                      pushToast("info", "已注入模拟 CAN 错误帧");
                    }}
                  >
                    注入错误帧
                  </button>
                )}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
