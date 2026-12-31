import React, { useCallback, useEffect, useRef, useState } from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, Cable, CheckCircle2, FolderOpen, RefreshCw, RotateCcw, XCircle } from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { HardwareScanResult, TopologyNode } from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";

interface ChannelMappingPanelProps {
  nodeId?: string;
}

interface ChannelMappingUiState {
  diagnosticsOpen: boolean;
}

const DEFAULT_CHANNEL_UI_STATE: ChannelMappingUiState = {
  diagnosticsOpen: false,
};

export const ChannelMappingPanel: React.FC<ChannelMappingPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const devices = useCanxStore((s) => s.devices);
  const hardwareDiagnostics = useCanxStore((s) => s.hardwareDiagnostics);
  const virtualStats = useCanxStore((s) => s.virtualStats);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const scanHardware = useCanxStore((s) => s.scanHardware);
  const setVxlapiDllPath = useCanxStore((s) => s.setVxlapiDllPath);
  const pushToast = useCanxStore((s) => s.pushToast);
  const [scanning, setScanning] = useState(false);
  const didAutoScanRef = useRef(false);

  // Scan hardware lazily on first ChannelMappingPanel mount (never blocks startup or Trace/Scope windows!)
  useEffect(() => {
    if (didAutoScanRef.current || hardwareDiagnostics !== null) return;
    didAutoScanRef.current = true;
    setScanning(true);
    scanHardware().finally(() => setScanning(false));
  }, [hardwareDiagnostics, scanHardware]);

  const channelNodes = (project?.nodes ?? []).filter((n) => n.kind === "can_channel");
  const activeNode =
    (nodeId ? channelNodes.find((n) => n.id === nodeId) : channelNodes[0]) ?? null;

  const uiKey = activeNode ? `panel::${activeNode.id}` : nodeId ? `panel::${nodeId}` : "";
  const [uiState, setUiState] = useModuleUiState<ChannelMappingUiState>(
    uiKey,
    DEFAULT_CHANNEL_UI_STATE
  );
  const setDiagnosticsOpen = useCallback(
    (v: boolean) =>
      setUiState((prev) => (prev.diagnosticsOpen === v ? prev : { ...prev, diagnosticsOpen: v })),
    [setUiState]
  );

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

  const reportScanToast = (res: HardwareScanResult | null) => {
    if (!res) return;
    const xl = res.vector_xl;
    if (xl.driver_loaded && xl.real_device_count > 0) {
      pushToast(
        "success",
        `扫描完成：检测到 ${xl.real_device_count} 台真实 Vector 硬件（${xl.total_xl_channels} 通道），驱动 ${xl.dll_version ?? "vxlapi64.dll"}`
      );
    } else if (xl.driver_loaded) {
      pushToast(
        "info",
        `已加载 ${xl.dll_version ?? "vxlapi64.dll"}，未检测到已连接的物理设备（仅 CanX Virtual CAN 可用）`
      );
    } else {
      pushToast(
        "error",
        xl.error ?? "未检测到 Vector XL 驱动 (vxlapi64.dll)，当前仅 CanX Virtual CAN 可用"
      );
    }
  };

  const handleScanHardware = async () => {
    setScanning(true);
    try {
      const res = await scanHardware();
      reportScanToast(res);
    } finally {
      setScanning(false);
    }
  };

  const handleBrowseVxlapiDll = async () => {
    try {
      const picked = await openFileDialog({
        title: "选择 Vector XL 64 位驱动库 (vxlapi64.dll)",
        multiple: false,
        directory: false,
        filters: [{ name: "Vector XL Driver (vxlapi64.dll)", extensions: ["dll"] }],
      });
      if (!picked || Array.isArray(picked)) return;
      setScanning(true);
      const res = await setVxlapiDllPath(picked);
      reportScanToast(res);
    } catch (e) {
      pushToast("error", `打开文件选择框失败: ${String(e)}`);
    } finally {
      setScanning(false);
    }
  };

  const handleResetVxlapiDll = async () => {
    setScanning(true);
    try {
      const res = await setVxlapiDllPath(null);
      reportScanToast(res);
    } finally {
      setScanning(false);
    }
  };

  const handleDeviceChange = (serial: string) => {
    const dev = devices.find((d) => d.serial === serial);
    if (!dev) return;
    const firstCh = dev.channels[0]?.channel_index ?? 1;
    updateCfg({
      mapping: {
        driver_kind: dev.kind,
        device_serial: dev.serial,
        hardware_channel: firstCh,
        is_virtual: dev.is_virtual,
      },
    });
    pushToast("success", `已将 ${activeNode.name} 映射到 ${dev.model} [${dev.serial}]`);
  };

  const matchedDevice = devices.find(
    (d) => d.serial === cfg.mapping.device_serial || (cfg.mapping.is_virtual && d.is_virtual)
  );
  const channelCapDevice = matchedDevice ?? devices[0];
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
        <button className="btn btn-sm" disabled={scanning} onClick={handleScanHardware}>
          <RefreshCw size={12} /> {scanning ? "扫描中..." : "扫描硬件"}
        </button>
      </div>

      {cfg.enabled === false && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "6px 10px",
            background: "#fef3c7",
            border: "1px solid #f59e0b",
            borderRadius: "var(--radius-sm)",
            color: "#92400e",
            fontSize: 11.5,
            fontWeight: 600,
          }}
        >
          <AlertTriangle size={14} color="#d97706" style={{ flexShrink: 0 }} />
          <span>模组已停用 — 测量时将跳过此 CAN 通道，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}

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
              value={matchedDevice?.serial ?? cfg.mapping.device_serial}
              onChange={(e) => handleDeviceChange(e.target.value)}
            >
              {!cfg.mapping.is_virtual && !matchedDevice && (
                <option value={cfg.mapping.device_serial} disabled>
                  {cfg.mapping.device_serial} (未连接 / 已保存配置)
                </option>
              )}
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
              {(channelCapDevice?.channels ?? [1, 2, 3, 4].map((i) => ({ channel_index: i, label: `CH${i}` }))).map(
                (ch) => (
                  <option key={ch.channel_index} value={ch.channel_index}>
                    {ch.label}
                  </option>
                )
              )}
            </select>
          </div>
        </div>
        <div style={{ marginTop: 10, display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 10 }}>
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
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              fontSize: 12,
              cursor: cfg.silent ? "not-allowed" : "pointer",
              opacity: cfg.silent ? 0.6 : 1,
            }}
            title={
              cfg.silent
                ? "Silent Mode 已启用，Self-ACK 在运行期会被抑制"
                : "虚拟通道模拟单节点自应答并回显发送帧到 Trace RX；Vector XL 硬件开启 TX-ACK 回执 (TX_OK/TX_COMPLETED)，物理总线应答仍取决于硬件/收发器配置"
            }
          >
            <input
              type="checkbox"
              checked={Boolean(cfg.self_ack)}
              disabled={cfg.silent}
              onChange={(e) => updateCfg({ self_ack: e.target.checked })}
            />
            <span>
              <b>自应答模式 (Self-ACK)</b> — 虚拟通道模拟单节点自应答并将 TX 帧回显至 Trace RX；Vector XL 硬件启用 TX-ACK 回执（<code>TX_OK</code>/<code>TX_COMPLETED</code>，物理单节点应答依赖硬件/收发器配置；Silent 模式下自动抑制）
            </span>
          </label>
        </div>
      </div>

      {/* Vector XL Driver Status & Diagnostics (visible even in no-console portable builds) */}
      {hardwareDiagnostics && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 12 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              {hardwareDiagnostics.driver_loaded ? (
                <CheckCircle2 size={14} color="#167936" />
              ) : (
                <XCircle size={14} color="#c5221f" />
              )}
              <b>Vector XL 驱动状态</b>
              <span
                className={`pill ${
                  hardwareDiagnostics.driver_loaded && hardwareDiagnostics.real_device_count > 0
                    ? "pill-green"
                    : hardwareDiagnostics.driver_loaded
                    ? "pill-blue"
                    : ""
                }`}
                style={
                  !hardwareDiagnostics.driver_loaded
                    ? { background: "#fce8e6", color: "#c5221f", borderColor: "#f6aea9" }
                    : undefined
                }
              >
                {hardwareDiagnostics.driver_loaded
                  ? hardwareDiagnostics.real_device_count > 0
                    ? `已就绪 · ${hardwareDiagnostics.real_device_count} 台硬件 / ${hardwareDiagnostics.total_xl_channels} 通道`
                    : "驱动已加载 · 未发现物理设备"
                  : "未加载 vxlapi64.dll"}
              </span>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <button className="btn btn-sm" disabled={scanning} onClick={handleBrowseVxlapiDll}>
                <FolderOpen size={12} /> 指定 vxlapi64.dll...
              </button>
              {hardwareDiagnostics.custom_dll_path && (
                <button className="btn btn-sm" disabled={scanning} onClick={handleResetVxlapiDll}>
                  <RotateCcw size={12} /> 恢复自动搜索
                </button>
              )}
            </div>
          </div>

          {hardwareDiagnostics.dll_path && (
            <div style={{ fontFamily: "var(--font-mono)", fontSize: 11, color: "var(--text-secondary)", wordBreak: "break-all" }}>
              驱动路径: <b style={{ color: "var(--text-primary)" }}>{hardwareDiagnostics.dll_path}</b>
              {hardwareDiagnostics.dll_version ? ` (${hardwareDiagnostics.dll_version})` : ""}
            </div>
          )}

          {hardwareDiagnostics.error && (
            <div
              style={{
                background: "#fce8e6",
                border: "1px solid #f6aea9",
                color: "#a50e0e",
                borderRadius: 3,
                padding: "6px 8px",
                fontSize: 11.5,
                lineHeight: 1.5,
              }}
            >
              {hardwareDiagnostics.error}
            </div>
          )}

          <details
            open={uiState.diagnosticsOpen}
            onToggle={(e) => setDiagnosticsOpen(e.currentTarget.open)}
            style={{ fontSize: 11, color: "var(--text-secondary)" }}
          >
            <summary style={{ cursor: "pointer", userSelect: "none" }}>
              查看驱动搜索与诊断详情（已检查 {hardwareDiagnostics.tried_paths.length} 项）
            </summary>
            <div
              style={{
                marginTop: 6,
                maxHeight: 140,
                overflowY: "auto",
                background: "#f7f8fa",
                border: "1px solid var(--border-subtle)",
                borderRadius: 3,
                padding: "6px 8px",
                fontFamily: "var(--font-mono)",
                fontSize: 10.5,
                lineHeight: 1.5,
              }}
            >
              {hardwareDiagnostics.tried_paths.map((line, i) => (
                <div key={i} style={{ wordBreak: "break-all" }}>
                  {line}
                </div>
              ))}
            </div>
          </details>
        </div>
      )}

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
              CanX Virtual CAN 状态与故障注入（CH{cfg.mapping.hardware_channel}）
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
