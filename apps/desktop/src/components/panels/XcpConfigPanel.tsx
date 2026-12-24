import React, { useCallback, useEffect, useMemo, useState } from "react";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Circle,
  Download,
  ExternalLink,
  FileCode2,
  FolderOpen,
  Gauge,
  KeyRound,
  LayoutGrid,
  Link2,
  Lock,
  Play,
  RefreshCw,
  Save,
  Search,
  Settings2,
  Square,
  Terminal,
  Trash2,
  Unlink,
  Upload,
  Variable,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type {
  A2lSymbolSummary,
  TopologyNode,
  XcpMasterConfig,
  XcpProtocolConfig,
  XcpSessionStatus,
} from "../../types/canx";

interface XcpConfigPanelProps {
  nodeId?: string;
}

export const XcpConfigPanel: React.FC<XcpConfigPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const openXcpExperimentWindow = useCanxStore((s) => s.openXcpExperimentWindow);
  const pushToast = useCanxStore((s) => s.pushToast);

  const node = useMemo(
    () =>
      project?.nodes.find((n) => n.id === nodeId && n.kind === "xcp_master") as
        | Extract<TopologyNode, { kind: "xcp_master" }>
        | undefined,
    [project, nodeId]
  );

  const [status, setStatus] = useState<XcpSessionStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<"config" | "symbols" | "diff" | "console">("config");
  const [symQuery, setSymQuery] = useState("");
  const [symKind, setSymKind] = useState<"all" | "measurement" | "characteristic">("all");
  const [symResults, setSymResults] = useState<{ total: number; items: A2lSymbolSummary[] }>({
    total: 0,
    items: [],
  });
  const [rawCtoHex, setRawCtoHex] = useState("FF 00");
  const [rawCtoLog, setRawCtoLog] = useState<string[]>([]);

  const fetchStatus = useCallback(async () => {
    if (!nodeId) return;
    try {
      const st = await api.xcpGetStatus(nodeId);
      setStatus(st);
    } catch {
      // ignore transient startup
    }
  }, [nodeId]);

  useEffect(() => {
    fetchStatus();
    let unlisten: (() => void) | undefined;
    listen<string>("xcp-updated", (ev) => {
      if (!ev.payload || ev.payload === nodeId) {
        fetchStatus();
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [nodeId, fetchStatus]);

  useEffect(() => {
    if (!status) return;
    const isActive = status.state === "measuring" || status.recording.active;
    if (!isActive) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") fetchStatus();
    }, 500);
    return () => window.clearInterval(timer);
  }, [status?.state, status?.recording.active, fetchStatus]);

  useEffect(() => {
    if (activeTab !== "symbols" || !nodeId) return;
    const timer = window.setTimeout(() => {
      api
        .xcpSearchSymbols(nodeId, symQuery, symKind, undefined, 0, 150)
        .then(setSymResults)
        .catch(() => {});
    }, 120);
    return () => window.clearTimeout(timer);
  }, [activeTab, nodeId, symQuery, symKind, status?.a2l?.source_path]);

  if (!node) {
    return <div className="empty-state">未找到对应的 XCP 模块节点（{nodeId ?? "未知"}）。</div>;
  }

  const cfg: XcpMasterConfig = node.config;
  const proto: XcpProtocolConfig = cfg.protocol;

  const updateConfig = async (patch: Partial<XcpMasterConfig>, newName?: string) => {
    await upsertNode({
      ...node,
      name: newName ?? node.name,
      config: { ...cfg, ...patch },
    });
  };

  const updateProto = async (patch: Partial<XcpProtocolConfig>) => {
    await updateConfig({ protocol: { ...proto, ...patch } });
  };

  const handleBrowseA2l = async () => {
    const selected = await openDialog({
      title: "选择 A2L 描述文件",
      defaultPath: projectRoot || undefined,
      filters: [{ name: "ASAM A2L (*.a2l)", extensions: ["a2l", "A2L"] }],
    });
    if (!selected || typeof selected !== "string") return;
    setBusy("正在解析 A2L...");
    try {
      const rel = await api.importProjectAsset(selected, "a2l", true);
      const summary = await api.xcpLoadA2l(node.id, rel, true);
      pushToast(
        "success",
        `已加载 A2L：${summary.measurement_count} 个观测量，${summary.characteristic_count} 个标定量`
      );
      await fetchStatus();
    } catch (e) {
      pushToast("error", `加载 A2L 失败: ${String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleBrowseHex = async () => {
    const selected = await openDialog({
      title: "选择 HEX / S19 标定数据文件",
      defaultPath: projectRoot || undefined,
      filters: [{ name: "HEX / SREC", extensions: ["hex", "ihex", "s19", "srec", "mot"] }],
    });
    if (!selected || typeof selected !== "string") return;
    setBusy("正在加载 HEX...");
    try {
      const rel = await api.importProjectAsset(selected, "hex", true);
      const st = await api.xcpLoadHex(node.id, rel);
      setStatus(st);
      pushToast("success", `已加载 HEX (${st.hex_bytes.toLocaleString()} bytes)`);
    } catch (e) {
      pushToast("error", `加载 HEX 失败: ${String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleSaveHex = async () => {
    const target = await saveDialog({
      title: "另存修改后的 Working Page HEX",
      defaultPath: "calibrated_output.hex",
      filters: [{ name: "Intel HEX (*.hex)", extensions: ["hex"] }],
    });
    if (!target) return;
    setBusy("正在导出 HEX...");
    try {
      const bytes = await api.xcpSaveHex(node.id, target);
      pushToast("success", `已保存 HEX 至 ${target} (${bytes.toLocaleString()} bytes)`);
      await fetchStatus();
    } catch (e) {
      pushToast("error", `保存 HEX 失败: ${String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleBrowseDll = async () => {
    const selected = await openDialog({
      title: "选择 XCP Seed&Key DLL（兼容 64 位与 32 位）",
      defaultPath: projectRoot || undefined,
      filters: [{ name: "Seed&Key DLL (*.dll)", extensions: ["dll", "DLL"] }],
    });
    if (!selected || typeof selected !== "string") return;
    setBusy("正在检测 DLL...");
    try {
      const rel = await api.importProjectAsset(selected, "dll", true);
      const info = await api.xcpInspectSeedkeyDll(node.id, rel);
      if (info.valid) {
        pushToast(
          "success",
          `已加载 ${info.arch.toUpperCase()} Seed&Key DLL (${info.export_symbol})`
        );
      } else {
        pushToast("error", `DLL 检测失败: ${info.error ?? "未知错误"}`);
      }
      await fetchStatus();
    } catch (e) {
      pushToast("error", `加载 DLL 失败: ${String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleConnectToggle = async () => {
    const connected = status?.state === "connected" || status?.state === "measuring";
    setBusy(connected ? "正在断开..." : "正在连接 ECU...");
    try {
      const st = connected ? await api.xcpDisconnect(node.id) : await api.xcpConnect(node.id);
      setStatus(st);
      pushToast("success", connected ? "已断开 XCP 连接" : "XCP ECU 连接成功");
    } catch (e) {
      pushToast("error", String(e));
      await fetchStatus();
    } finally {
      setBusy(null);
    }
  };

  const handleDaqToggle = async () => {
    const measuring = status?.state === "measuring";
    setBusy(measuring ? "正在停止采集..." : "正在启动 DAQ...");
    try {
      const st = measuring ? await api.xcpStopDaq(node.id) : await api.xcpStartDaq(node.id);
      setStatus(st);
    } catch (e) {
      pushToast("error", String(e));
    } finally {
      setBusy(null);
    }
  };

  const handleRecordingToggle = async () => {
    try {
      if (status?.recording.active) {
        const res = await api.xcpStopRecording(node.id);
        pushToast("success", `MDF4 录制已保存 (${res.sample_count} 样本): ${res.file_path}`);
      } else {
        const res = await api.xcpStartRecording(node.id);
        pushToast("info", `已开始录制 MDF4 (${res.channel_count} 通道): ${res.file_path}`);
      }
      await fetchStatus();
    } catch (e) {
      pushToast("error", `录制操作失败: ${String(e)}`);
    }
  };

  const handleSync = async (dir: "hex_to_ecu" | "ecu_to_panel") => {
    setBusy(dir === "hex_to_ecu" ? "正在同步 HEX → ECU..." : "正在同步 ECU → 面板...");
    try {
      const st =
        dir === "hex_to_ecu"
          ? await api.xcpSyncHexToEcu(node.id)
          : await api.xcpSyncEcuToPanel(node.id);
      setStatus(st);
      pushToast(
        "success",
        dir === "hex_to_ecu" ? "HEX 已同步至 ECU，标定已解锁" : "ECU 数据已同步至面板，标定已解锁"
      );
    } catch (e) {
      pushToast("error", `同步失败: ${String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleExportConfig = async () => {
    const out = await saveDialog({
      title: "导出 XCP 变量与面板配置",
      defaultPath: `${node.name}.xcpcfg.json`,
      filters: [{ name: "XCP Config", extensions: ["json", "yaml"] }],
    });
    if (!out) return;
    try {
      await api.xcpExportConfig(node.id, out);
      pushToast("success", `已导出 XCP 配置至 ${out}`);
    } catch (e) {
      pushToast("error", `导出失败: ${String(e)}`);
    }
  };

  const handleImportConfig = async () => {
    const inp = await openDialog({
      title: "导入 XCP 变量与面板配置",
      filters: [{ name: "XCP Config", extensions: ["json", "yaml", "yml"] }],
    });
    if (!inp || typeof inp !== "string") return;
    try {
      const res = await api.xcpImportConfig(node.id, inp, "replace");
      const warn =
        res.missing_symbols.length > 0
          ? `（警告：${res.missing_symbols.length} 个符号在当前 A2L 中不存在）`
          : "";
      pushToast(
        "success",
        `已导入 ${res.imported_windows} 个子窗口与 ${res.imported_sysvars} 个 XCP 系统变量${warn}`
      );
      await fetchStatus();
    } catch (e) {
      pushToast("error", `导入失败: ${String(e)}`);
    }
  };

  const handleSendRawCto = async () => {
    const bytes = rawCtoHex
      .trim()
      .split(/[\s,]+/)
      .filter(Boolean)
      .map((s) => parseInt(s.replace(/^0x/i, ""), 16))
      .filter((n) => !Number.isNaN(n) && n >= 0 && n <= 255);
    if (bytes.length === 0) return;
    try {
      const res = await api.xcpRawCto(node.id, bytes);
      const txStr = bytes.map((b) => b.toString(16).toUpperCase().padStart(2, "0")).join(" ");
      const rxStr = res.response.map((b) => b.toString(16).toUpperCase().padStart(2, "0")).join(" ");
      setRawCtoLog((prev) => [
        `TX [${txStr}]  -->  RX [${rxStr}]  (${res.rtt_ms.toFixed(2)} ms)`,
        ...prev.slice(0, 79),
      ]);
      await fetchStatus();
    } catch (e) {
      setRawCtoLog((prev) => [`ERR: ${String(e)}`, ...prev.slice(0, 79)]);
    }
  };

  const isConnected = status?.state === "connected" || status?.state === "measuring";
  const isMeasuring = status?.state === "measuring";
  const load = status?.load;
  const totalSymbols =
    (status?.a2l?.measurement_count ?? 0) + (status?.a2l?.characteristic_count ?? 0);

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", gap: 6, overflow: "hidden" }}>
      {/* Row 1: Unified CanX Industrial Header + Action Bar */}
      <div className="ind-toolbar" style={{ justifyContent: "space-between", padding: "5px 8px" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Gauge size={16} color="#005fb8" />
          <span style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-primary)" }}>
            XCP 标定与测量 — <span style={{ color: "#005fb8" }}>{node.name}</span>
          </span>
          <span
            className={`pill ${
              isMeasuring
                ? "pill-green"
                : isConnected
                ? "pill-blue"
                : status?.state === "error"
                ? "pill-rose"
                : "pill-slate"
            }`}
          >
            {status?.state?.toUpperCase() ?? "DISCONNECTED"}
          </span>
          {status?.bus_id ? (
            <span className="pill pill-slate">CAN Bus: {status.bus_id}</span>
          ) : (
            <span className="pill pill-amber">未连接 CAN 总线</span>
          )}
        </div>

        <div className="toolbar-group" style={{ flexWrap: "wrap" }}>
          <button
            className={`btn btn-sm ${isConnected ? "btn-stop" : "btn-run"}`}
            disabled={Boolean(busy)}
            onClick={handleConnectToggle}
          >
            {isConnected ? <Unlink size={12} /> : <Link2 size={12} />}
            {isConnected ? "断开 ECU" : "连接 ECU"}
          </button>

          <button
            className="btn btn-sm"
            disabled={!isConnected || Boolean(busy)}
            onClick={handleDaqToggle}
          >
            {isMeasuring ? <Square size={11} /> : <Play size={11} />}
            {isMeasuring ? "停止 DAQ" : "启动 DAQ"}
          </button>

          <button
            className={`btn btn-sm ${status?.recording.active ? "btn-stop" : ""}`}
            onClick={handleRecordingToggle}
            title="录制 XCP 观测量至 MDF4 (.mf4)，与实验面板实时同步"
          >
            <Circle
              size={10}
              fill={status?.recording.active ? "#ffffff" : "#c62828"}
              color={status?.recording.active ? "#ffffff" : "#c62828"}
            />
            {status?.recording.active
              ? `停止录制 (${status.recording.elapsed_sec.toFixed(1)}s)`
              : "录制 MDF4"}
          </button>

          <div className="divider-v" />

          <button
            className="btn btn-sm btn-primary"
            onClick={() => openXcpExperimentWindow(node)}
          >
            <LayoutGrid size={12} /> 打开实验面板 <ExternalLink size={11} />
          </button>

          <button className="btn btn-sm" onClick={handleImportConfig} title="导入 XCP 变量与面板配置">
            <Upload size={11} /> 导入配置
          </button>
          <button className="btn btn-sm" onClick={handleExportConfig} title="导出 XCP 变量与面板配置">
            <Download size={11} /> 导出配置
          </button>
        </div>
      </div>

      {/* Consistency Lock Banner (when HEX != ECU) */}
      {status?.calibration_locked && (
        <div className="xcp-lock-banner" style={{ border: "1px solid #e8a8a8", borderRadius: 2 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <AlertTriangle size={14} color="#b91c1c" />
            <span>
              <b>标定已锁定（Diff: {status.diff_count}）：</b>
              {status.calibration_lock_reason}
            </span>
          </div>
          <div className="toolbar-group">
            <button
              className="btn btn-sm btn-primary"
              disabled={Boolean(busy)}
              onClick={() => handleSync("hex_to_ecu")}
            >
              HEX → ECU 同步
            </button>
            <button
              className="btn btn-sm"
              disabled={Boolean(busy)}
              onClick={() => handleSync("ecu_to_panel")}
            >
              ECU → 面板同步
            </button>
          </div>
        </div>
      )}

      {/* Row 2: Ruled Industrial Real-Time Telemetry Bar */}
      <div className="xcp-kpi-bar">
        <div className="xcp-kpi-cell">
          <div className="xcp-kpi-label">
            <Activity size={11} /> XCP 总线负载
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span className="xcp-kpi-val">{(load?.bus_load_pct ?? 0).toFixed(2)}%</span>
            <div className="xcp-load-bar">
              <div
                className="xcp-load-bar-fill"
                style={{
                  width: `${Math.min(100, load?.bus_load_pct ?? 0)}%`,
                  background:
                    (load?.bus_load_pct ?? 0) > 70
                      ? "#c62828"
                      : (load?.bus_load_pct ?? 0) > 40
                      ? "#b86200"
                      : "#005fb8",
                }}
              />
            </div>
          </div>
        </div>

        <div className="xcp-kpi-cell">
          <div className="xcp-kpi-label">帧率 (TX / RX / DTO)</div>
          <div className="xcp-kpi-val">
            {(load?.tx_fps ?? 0).toFixed(0)} / {(load?.rx_fps ?? 0).toFixed(0)} /{" "}
            {(load?.dto_fps ?? 0).toFixed(0)} fps
          </div>
        </div>

        <div className="xcp-kpi-cell">
          <div className="xcp-kpi-label">吞吐量 / CTO RTT</div>
          <div className="xcp-kpi-val">
            {((load?.bytes_per_sec ?? 0) / 1024).toFixed(2)} KB/s · {(load?.cto_rtt_ms ?? 0).toFixed(2)} ms
          </div>
        </div>

        <div className="xcp-kpi-cell">
          <div className="xcp-kpi-label">DAQ / ODT 占用</div>
          <div className="xcp-kpi-val">
            {load?.daq_lists_active ?? 0} Lists · {load?.odt_allocated ?? 0}/{load?.odt_max_capacity || 252} ODT ·{" "}
            {load?.odt_entries_allocated ?? 0} Ent
          </div>
        </div>

        <div className="xcp-kpi-cell">
          <div className="xcp-kpi-label">HEX / ECU 一致性</div>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
            {status?.consistency === "consistent" ? (
              <span style={{ color: "#13612b", fontWeight: 700, fontSize: 11.5, display: "inline-flex", alignItems: "center", gap: 4 }}>
                <CheckCircle2 size={12} /> Diff: 0 (已解锁)
              </span>
            ) : status?.consistency === "mismatch" ? (
              <span style={{ color: "#a61c1c", fontWeight: 700, fontSize: 11.5, display: "inline-flex", alignItems: "center", gap: 4 }}>
                <Lock size={12} /> Diff: {status.diff_count} (已锁定)
              </span>
            ) : (
              <span style={{ color: "var(--text-muted)", fontSize: 11.5 }}>尚未校验</span>
            )}
            <button
              className="btn btn-xs"
              disabled={!isConnected || Boolean(busy)}
              onClick={() =>
                api
                  .xcpCheckConsistency(node.id)
                  .then((st) => setStatus(st))
                  .catch((e) => pushToast("error", String(e)))
              }
              title="立即执行一致性校验"
            >
              <RefreshCw size={10} /> 校验
            </button>
          </div>
        </div>
      </div>

      {/* Row 3: Industrial Folder Tabs */}
      <div className="xcp-ind-tabs">
        <button
          className={`xcp-ind-tab ${activeTab === "config" ? "active" : ""}`}
          onClick={() => setActiveTab("config")}
        >
          <Settings2 size={12} /> 参数与文件配置
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "symbols" ? "active" : ""}`}
          onClick={() => setActiveTab("symbols")}
        >
          <Search size={12} /> A2L 符号浏览器 ({totalSymbols})
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "diff" ? "active" : ""}`}
          onClick={() => setActiveTab("diff")}
        >
          <RefreshCw size={12} /> 一致性与同步 ({status?.diff_count ?? 0})
        </button>
        <button
          className={`xcp-ind-tab ${activeTab === "console" ? "active" : ""}`}
          onClick={() => setActiveTab("console")}
        >
          <Terminal size={12} /> 原始 CTO 调试台
        </button>
        {busy && (
          <span style={{ marginLeft: "auto", fontSize: 11, color: "#005fb8", fontWeight: 600, paddingRight: 6 }}>
            {busy}
          </span>
        )}
      </div>

      {/* Row 4: Tab Content Workspace */}
      <div className="xcp-tab-body">
        {activeTab === "config" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {/* Section 1: Files & Seed&Key DLL */}
            <div className="card">
              <div className="xcp-sec-title">
                <FileCode2 size={14} color="#005fb8" />
                <span>A2L / HEX 数据集与 Seed & Key 安全解锁库</span>
              </div>

              <div className="xcp-file-grid">
                {/* A2L */}
                <div className="xcp-file-label">A2L 描述文件</div>
                <div className="xcp-file-control">
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="input"
                      style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                      readOnly
                      value={cfg.a2l_path || ""}
                      placeholder="尚未加载 .a2l 文件"
                    />
                    <button className="btn btn-sm btn-primary" onClick={handleBrowseA2l}>
                      <FolderOpen size={12} /> 加载 A2L
                    </button>
                  </div>
                  {status?.a2l && (
                    <div className="xcp-file-meta">
                      <span className="pill pill-blue">模块: {status.a2l.module_name || "-"}</span>
                      <span className="pill pill-slate">观测量: {status.a2l.measurement_count}</span>
                      <span className="pill pill-slate">标定量: {status.a2l.characteristic_count}</span>
                      <span className="pill pill-slate">
                        字节序: {status.a2l.byte_order === "motorola" ? "Motorola" : "Intel"}
                      </span>
                      {status.a2l.epk && <span className="pill pill-purple">EPK: {status.a2l.epk}</span>}
                    </div>
                  )}
                </div>

                {/* HEX */}
                <div className="xcp-file-label">HEX / S19 数据集</div>
                <div className="xcp-file-control">
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="input"
                      style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                      readOnly
                      value={cfg.hex_path || ""}
                      placeholder="尚未加载 .hex / .s19 文件"
                    />
                    <button className="btn btn-sm" onClick={handleBrowseHex}>
                      <FolderOpen size={12} /> 加载 HEX
                    </button>
                    <button
                      className="btn btn-sm"
                      disabled={!status?.hex_loaded}
                      onClick={handleSaveHex}
                      title="将修改后的 Working Page 导出保存为新 Intel HEX 文件"
                    >
                      <Save size={12} /> 另存 HEX
                    </button>
                  </div>
                  {status?.hex_loaded && (
                    <div className="xcp-file-meta">
                      <span className="pill pill-green">已加载 {status.hex_bytes.toLocaleString()} bytes</span>
                      <span className="pill pill-blue">当前页: {status.active_page.toUpperCase()}</span>
                      {status.hex_dirty && <span className="pill pill-amber">Working Page 已修改未另存</span>}
                    </div>
                  )}
                </div>

                {/* Seed & Key DLL */}
                <div className="xcp-file-label">Seed & Key DLL</div>
                <div className="xcp-file-control">
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="input"
                      style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                      readOnly
                      value={cfg.seed_key_dll_path || ""}
                      placeholder="可选：加载 64 位或 32 位 XCP_ComputeKeyFromSeed DLL"
                    />
                    <button className="btn btn-sm" onClick={handleBrowseDll}>
                      <KeyRound size={12} /> 加载 DLL
                    </button>
                    <button
                      className="btn btn-sm"
                      disabled={!isConnected || !cfg.seed_key_dll_path}
                      onClick={() =>
                        api
                          .xcpUnlock(node.id, 0x01)
                          .then((st) => {
                            setStatus(st);
                            pushToast("success", "CAL/PAG 解锁成功");
                          })
                          .catch((e) => pushToast("error", String(e)))
                      }
                    >
                      手动解锁
                    </button>
                  </div>
                  {status?.seed_key_dll && (
                    <div className="xcp-file-meta">
                      {status.seed_key_dll.valid ? (
                        <>
                          <span className="pill pill-green">
                            {status.seed_key_dll.arch.toUpperCase()} 就绪
                          </span>
                          <span className="pill pill-slate">
                            导出函数: {status.seed_key_dll.export_symbol}
                          </span>
                        </>
                      ) : (
                        <span className="pill pill-rose">{status.seed_key_dll.error}</span>
                      )}
                    </div>
                  )}
                </div>
              </div>
            </div>

            {/* Section 2: XCP Protocol Parameters */}
            <div className="card">
              <div className="xcp-sec-title">
                <Settings2 size={14} color="#005fb8" />
                <span>XCP on CAN / CAN-FD 协议参数</span>
              </div>

              <div className="xcp-proto-grid">
                <div className="field">
                  <label>模块名称</label>
                  <input
                    className="input"
                    value={node.name}
                    onChange={(e) => updateConfig({}, e.target.value)}
                  />
                </div>
                <div className="field">
                  <label>Master CAN ID (CRO / TX)</label>
                  <input
                    className="input"
                    style={{ fontFamily: "var(--font-mono)" }}
                    value={`0x${proto.master_can_id.toString(16).toUpperCase()}`}
                    onChange={(e) => {
                      const v = parseInt(e.target.value.replace(/^0x/i, ""), 16);
                      if (!Number.isNaN(v)) updateProto({ master_can_id: v });
                    }}
                  />
                </div>
                <div className="field">
                  <label>Slave CAN ID (DTO / RX)</label>
                  <input
                    className="input"
                    style={{ fontFamily: "var(--font-mono)" }}
                    value={`0x${proto.slave_can_id.toString(16).toUpperCase()}`}
                    onChange={(e) => {
                      const v = parseInt(e.target.value.replace(/^0x/i, ""), 16);
                      if (!Number.isNaN(v)) updateProto({ slave_can_id: v });
                    }}
                  />
                </div>
                <div className="field">
                  <label>字节序 (Byte Order)</label>
                  <select
                    className="select"
                    value={proto.byte_order}
                    onChange={(e) =>
                      updateProto({ byte_order: e.target.value as "intel" | "motorola" })
                    }
                  >
                    <option value="intel">Intel (LSB First / 小端)</option>
                    <option value="motorola">Motorola (MSB First / 大端)</option>
                  </select>
                </div>

                <div className="field">
                  <label>Max CTO / Max DTO (Bytes)</label>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={8}
                      max={64}
                      value={proto.max_cto}
                      onChange={(e) => updateProto({ max_cto: Number(e.target.value) || 8 })}
                      title="Max CTO"
                    />
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={8}
                      max={64}
                      value={proto.max_dto}
                      onChange={(e) => updateProto({ max_dto: Number(e.target.value) || 8 })}
                      title="Max DTO"
                    />
                  </div>
                </div>

                <div className="field">
                  <label>采集模式 (Acquisition)</label>
                  <select
                    className="select"
                    value={proto.acquisition_mode}
                    onChange={(e) =>
                      updateProto({ acquisition_mode: e.target.value as "auto" | "daq" | "polling" })
                    }
                  >
                    <option value="auto">Auto（优先 DAQ，回退 Polling）</option>
                    <option value="daq">仅 DAQ 动态分配</option>
                    <option value="polling">Polling 轮询采集</option>
                  </select>
                </div>

                <div className="field">
                  <label>默认 DAQ Event / Polling (ms)</label>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={0}
                      value={proto.default_event_channel}
                      onChange={(e) =>
                        updateProto({ default_event_channel: Number(e.target.value) || 0 })
                      }
                      title="Default Event Channel"
                    />
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={10}
                      value={proto.polling_period_ms}
                      onChange={(e) =>
                        updateProto({ polling_period_ms: Number(e.target.value) || 50 })
                      }
                      title="Polling Period (ms)"
                    />
                  </div>
                </div>

                <div className="field">
                  <label>一致性校验策略</label>
                  <select
                    className="select"
                    value={proto.compare_mode}
                    onChange={(e) =>
                      updateProto({
                        compare_mode: e.target.value as "panel_vars" | "full_segment" | "hybrid",
                      })
                    }
                  >
                    <option value="hybrid">混合校验（面板变量 + 段级 CRC）</option>
                    <option value="panel_vars">仅对比当前面板标定量</option>
                    <option value="full_segment">全段 MEMORY_SEGMENT 校验</option>
                  </select>
                </div>

                <div className="field">
                  <label>应答超时 (ms) / 最大重试</label>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={100}
                      value={proto.timeout_ms}
                      onChange={(e) => updateProto({ timeout_ms: Number(e.target.value) || 1000 })}
                    />
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={0}
                      max={10}
                      value={proto.max_retries}
                      onChange={(e) => updateProto({ max_retries: Number(e.target.value) || 0 })}
                    />
                  </div>
                </div>

                <div className="field">
                  <label>标定段 / WP 页 / RP 页</label>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 5 }}>
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={0}
                      value={proto.cal_segment}
                      onChange={(e) => updateProto({ cal_segment: Number(e.target.value) || 0 })}
                      title="Segment"
                    />
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={0}
                      value={proto.wp_page}
                      onChange={(e) => updateProto({ wp_page: Number(e.target.value) || 0 })}
                      title="Working Page"
                    />
                    <input
                      className="input"
                      style={{ fontFamily: "var(--font-mono)" }}
                      type="number"
                      min={0}
                      value={proto.rp_page}
                      onChange={(e) => updateProto({ rp_page: Number(e.target.value) || 0 })}
                      title="Reference Page"
                    />
                  </div>
                </div>

                <div className="field">
                  <label>MDF4 录制输出目录</label>
                  <input
                    className="input"
                    style={{ fontFamily: "var(--font-mono)" }}
                    value={cfg.recording.output_dir}
                    onChange={(e) =>
                      updateConfig({ recording: { ...cfg.recording, output_dir: e.target.value } })
                    }
                    placeholder="logs/xcp"
                  />
                </div>

                <div className="field">
                  <label>MDF4 录制文件前缀</label>
                  <input
                    className="input"
                    style={{ fontFamily: "var(--font-mono)" }}
                    value={cfg.recording.file_prefix}
                    onChange={(e) =>
                      updateConfig({ recording: { ...cfg.recording, file_prefix: e.target.value } })
                    }
                    placeholder="xcp_rec"
                  />
                </div>
              </div>

              <div className="xcp-check-row">
                <label className="xcp-check-item">
                  <input
                    type="checkbox"
                    checked={proto.is_extended}
                    onChange={(e) => updateProto({ is_extended: e.target.checked })}
                  />
                  29-bit 扩展帧
                </label>
                <label className="xcp-check-item">
                  <input
                    type="checkbox"
                    checked={proto.is_fd}
                    onChange={(e) => updateProto({ is_fd: e.target.checked })}
                  />
                  CAN-FD 传输
                </label>
                <label className="xcp-check-item">
                  <input
                    type="checkbox"
                    checked={proto.max_dlc_required}
                    onChange={(e) => updateProto({ max_dlc_required: e.target.checked })}
                  />
                  固定填充 MAX_DLC
                </label>
                <label className="xcp-check-item">
                  <input
                    type="checkbox"
                    checked={proto.auto_unlock_on_connect}
                    onChange={(e) => updateProto({ auto_unlock_on_connect: e.target.checked })}
                  />
                  连接时自动 Seed&Key 解锁
                </label>
                <label className="xcp-check-item">
                  <input
                    type="checkbox"
                    checked={proto.auto_check_consistency_on_connect}
                    onChange={(e) =>
                      updateProto({ auto_check_consistency_on_connect: e.target.checked })
                    }
                  />
                  连接时自动校验 HEX/ECU 一致性
                </label>
              </div>
            </div>

            {/* Section 3: Bound XCP SysVars */}
            <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div className="xcp-sec-title" style={{ marginBottom: 0 }}>
                <Variable size={14} color="#005fb8" />
                <span>已创建的 XCP 系统变量（{cfg.sysvar_bindings.length}）</span>
                <span style={{ marginLeft: "auto", fontSize: 11, fontWeight: 400, color: "var(--text-muted)" }}>
                  可在实验面板的观测/标定窗口行内一键创建或删除，供 Python / CustomModule / Scope 调用
                </span>
              </div>

              {cfg.sysvar_bindings.length === 0 ? (
                <div
                  style={{
                    padding: "14px 12px",
                    textAlign: "center",
                    color: "var(--text-muted)",
                    border: "1px dashed var(--border)",
                    borderRadius: 2,
                    fontSize: 11.5,
                  }}
                >
                  当前尚未创建任何 XCP 系统变量
                </div>
              ) : (
                <div className="table-wrap" style={{ maxHeight: 190 }}>
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>A2L 变量名</th>
                        <th style={{ width: 120 }}>联动方向</th>
                        <th>全局系统变量名</th>
                        <th style={{ width: 150 }}>分组</th>
                        <th style={{ width: 68, textAlign: "center" }}>操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {cfg.sysvar_bindings.map((b) => (
                        <tr key={b.sysvar_name}>
                          <td style={{ fontWeight: 600 }}>{b.symbol_name}</td>
                          <td>
                            <span
                              className={`pill ${
                                b.symbol_kind === "measurement" ? "pill-blue" : "pill-amber"
                              }`}
                            >
                              {b.symbol_kind === "measurement" ? "观测量 → 只读" : "标定量 ↔ 双向"}
                            </span>
                          </td>
                          <td>{b.sysvar_name}</td>
                          <td style={{ fontFamily: "var(--font-ui)" }}>{b.group}</td>
                          <td style={{ textAlign: "center" }}>
                            <button
                              className="btn btn-xs btn-danger"
                              onClick={() =>
                                api
                                  .xcpUnbindSysvar(node.id, b.symbol_name, b.sysvar_name)
                                  .then(() => pushToast("info", `已删除系统变量 ${b.sysvar_name}`))
                                  .catch((e) => pushToast("error", String(e)))
                              }
                            >
                              <Trash2 size={10} /> 删除
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </div>
          </div>
        )}

        {activeTab === "symbols" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 6, height: "100%" }}>
            <div className="ind-toolbar" style={{ padding: "4px 8px", gap: 6 }}>
              <div style={{ position: "relative", flex: 1 }}>
                <Search
                  size={13}
                  style={{
                    position: "absolute",
                    left: 7,
                    top: 6,
                    color: "var(--text-muted)",
                    pointerEvents: "none",
                  }}
                />
                <input
                  className="input"
                  style={{ width: "100%", paddingLeft: 25, fontFamily: "var(--font-mono)" }}
                  placeholder="支持 * / ? 通配符模糊搜索（如 *tqEm*、DFES_*、*_C，空格分隔多条件）..."
                  value={symQuery}
                  onChange={(e) => setSymQuery(e.target.value)}
                />
              </div>
              <select
                className="select"
                value={symKind}
                onChange={(e) =>
                  setSymKind(e.target.value as "all" | "measurement" | "characteristic")
                }
              >
                <option value="all">全部符号</option>
                <option value="measurement">仅观测量 (MEASUREMENT)</option>
                <option value="characteristic">仅标定量 (CHARACTERISTIC)</option>
              </select>
              <span style={{ fontSize: 11.5, color: "var(--text-secondary)", padding: "0 4px" }}>
                匹配 <b>{symResults.total}</b> 项
              </span>
            </div>

            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>变量名称</th>
                    <th style={{ width: 98 }}>类型</th>
                    <th style={{ width: 96 }}>ECU 地址</th>
                    <th style={{ width: 68 }}>单位</th>
                    <th style={{ width: 136 }}>范围</th>
                    <th>描述</th>
                  </tr>
                </thead>
                <tbody>
                  {symResults.items.length === 0 ? (
                    <tr>
                      <td
                        colSpan={6}
                        style={{
                          textAlign: "center",
                          padding: 28,
                          color: "var(--text-muted)",
                          fontFamily: "var(--font-ui)",
                        }}
                      >
                        {status?.a2l ? "未匹配到符号" : "请先在「参数与文件配置」加载 A2L 文件"}
                      </td>
                    </tr>
                  ) : (
                    symResults.items.map((it) => (
                      <tr key={`${it.kind}:${it.name}`}>
                        <td style={{ fontWeight: 600 }}>{it.name}</td>
                        <td>
                          <span
                            className={`pill ${
                              it.kind === "measurement" ? "pill-blue" : "pill-amber"
                            }`}
                          >
                            {it.char_type ?? it.datatype}
                          </span>
                        </td>
                        <td>{it.address_hex}</td>
                        <td>{it.unit || "[-]"}</td>
                        <td>
                          [{it.lower_limit}, {it.upper_limit}]
                        </td>
                        <td style={{ fontFamily: "var(--font-ui)", color: "var(--text-secondary)" }}>
                          {it.description || "-"}
                        </td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </div>
        )}

        {activeTab === "diff" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 6, height: "100%" }}>
            <div className="ind-toolbar" style={{ padding: "4px 8px", gap: 6 }}>
              <button
                className="btn btn-sm"
                disabled={!isConnected || Boolean(busy)}
                onClick={() =>
                  api
                    .xcpCheckConsistency(node.id)
                    .then((st) => setStatus(st))
                    .catch((e) => pushToast("error", String(e)))
                }
              >
                <RefreshCw size={12} /> 立即重新校验
              </button>
              <button
                className="btn btn-sm btn-primary"
                disabled={!isConnected || Boolean(busy)}
                onClick={() => handleSync("hex_to_ecu")}
              >
                HEX 数据同步给 ECU
              </button>
              <button
                className="btn btn-sm"
                disabled={!isConnected || Boolean(busy)}
                onClick={() => handleSync("ecu_to_panel")}
              >
                ECU 数据同步给面板
              </button>
              <span style={{ marginLeft: "auto", fontSize: 11.5, color: "var(--text-secondary)" }}>
                差异数：<b>{status?.diff_count ?? 0}</b>
              </span>
            </div>

            <div className="table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>标定量名称</th>
                    <th style={{ width: 110 }}>ECU 地址</th>
                    <th style={{ width: 180 }}>面板 HEX 数据</th>
                    <th style={{ width: 180 }}>ECU 实际数据</th>
                    <th style={{ width: 72 }}>字节数</th>
                  </tr>
                </thead>
                <tbody>
                  {(status?.diffs.length ?? 0) === 0 ? (
                    <tr>
                      <td
                        colSpan={5}
                        style={{
                          textAlign: "center",
                          padding: 28,
                          color: "var(--text-muted)",
                          fontFamily: "var(--font-ui)",
                        }}
                      >
                        当前无标定差异项（Diff: 0）
                      </td>
                    </tr>
                  ) : (
                    status?.diffs.map((d) => (
                      <tr key={d.symbol}>
                        <td style={{ fontWeight: 600 }}>{d.symbol}</td>
                        <td>{d.address_hex}</td>
                        <td style={{ color: "#005fb8", fontWeight: 600 }}>{d.hex_value}</td>
                        <td style={{ color: "#c62828", fontWeight: 600 }}>{d.ecu_value}</td>
                        <td>{d.byte_len}</td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </div>
        )}

        {activeTab === "console" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 6, height: "100%" }}>
            <div className="ind-toolbar" style={{ padding: "4px 8px", gap: 6 }}>
              <input
                className="input"
                style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                value={rawCtoHex}
                onChange={(e) => setRawCtoHex(e.target.value)}
                placeholder="输入原始 CTO 十六进制字节，如: FF 00 (CONNECT) 或 FD (GET_STATUS)"
                onKeyDown={(e) => e.key === "Enter" && handleSendRawCto()}
              />
              <button className="btn btn-sm btn-primary" onClick={handleSendRawCto}>
                发送 CTO
              </button>
              <button className="btn btn-sm" onClick={() => setRawCtoLog([])}>
                清空
              </button>
            </div>
            <div
              style={{
                flex: 1,
                overflow: "auto",
                background: "#0f172a",
                color: "#e2e8f0",
                border: "1px solid var(--border-strong)",
                padding: 10,
                fontFamily: "var(--font-mono)",
                fontSize: 11.5,
                lineHeight: 1.6,
              }}
            >
              {rawCtoLog.length === 0
                ? "// 常用命令示例:\n//   FF 00                        -> CONNECT (Normal)\n//   FD                           -> GET_STATUS\n//   FB                           -> GET_COMM_MODE_INFO\n//   F4 04 00 00 00 10 00 70      -> SHORT_UPLOAD 4 bytes @ 0x70001000"
                : rawCtoLog.map((l, i) => <div key={i}>{l}</div>)}
            </div>
          </div>
        )}
      </div>

      {/* Bottom Industrial Status Strip */}
      <div className="ind-statusbar" style={{ border: "1px solid var(--border)" }}>
        <span>
          {status?.recording.active
            ? `正在录制 MDF4: ${status.recording.file_path} (${status.recording.sample_count} 样本)`
            : status?.recording.file_path
            ? `最近录制: ${status.recording.file_path}`
            : "就绪"}
        </span>
        <span style={{ fontFamily: "var(--font-mono)" }}>
          CRO 0x{proto.master_can_id.toString(16).toUpperCase()} / DTO 0x
          {proto.slave_can_id.toString(16).toUpperCase()} ·{" "}
          {proto.is_fd ? "CAN-FD" : "CAN 2.0"} · {proto.byte_order.toUpperCase()}
        </span>
      </div>
    </div>
  );
};
