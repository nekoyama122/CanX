import React, { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Database,
  ExternalLink,
  FolderOpen,
  Layers,
  Plus,
  Radio,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { BusDbcFileInfo, BusMode, TopologyNode } from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";

interface CanBusPanelProps {
  nodeId?: string;
}

interface CanBusUiState {
  newDbcPath: string;
  selectedDbcPath: string | null;
}

const DEFAULT_CAN_BUS_UI_STATE: CanBusUiState = {
  newDbcPath: "databases/demo_pt.dbc",
  selectedDbcPath: null,
};

export const CanBusPanel: React.FC<CanBusPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const openDbcViewerWindow = useCanxStore((s) => s.openDbcViewerWindow);
  const pushToast = useCanxStore((s) => s.pushToast);

  const busNodes = (project?.nodes ?? []).filter((n) => n.kind === "can_bus");
  const activeBus = (nodeId ? busNodes.find((n) => n.id === nodeId) : busNodes[0]) ?? null;

  const uiKey = activeBus ? `panel::${activeBus.id}` : nodeId ? `panel::${nodeId}` : "";
  const [uiState, setUiState] = useModuleUiState<CanBusUiState>(
    uiKey,
    DEFAULT_CAN_BUS_UI_STATE
  );
  const { newDbcPath, selectedDbcPath } = uiState;

  const setNewDbcPath = useCallback(
    (v: string) => setUiState((prev) => (prev.newDbcPath === v ? prev : { ...prev, newDbcPath: v })),
    [setUiState]
  );
  const setSelectedDbcPath = useCallback(
    (v: string | null) =>
      setUiState((prev) => (prev.selectedDbcPath === v ? prev : { ...prev, selectedDbcPath: v })),
    [setUiState]
  );

  const [dbcFilesInfo, setDbcFilesInfo] = useState<BusDbcFileInfo[]>([]);
  const [reloadingDbc, setReloadingDbc] = useState(false);

  const refreshDbcFiles = useCallback(async () => {
    if (!activeBus) {
      setDbcFilesInfo([]);
      return;
    }
    try {
      const list = await api.listBusDbcFiles(activeBus.id);
      setDbcFilesInfo(list);
    } catch {
      setDbcFilesInfo([]);
    }
  }, [activeBus?.id]);

  useEffect(() => {
    if (!activeBus) return;
    let cancelled = false;
    api
      .listBusDbcFiles(activeBus.id)
      .then((list) => {
        if (!cancelled) setDbcFilesInfo(list);
      })
      .catch(() => {
        if (!cancelled) setDbcFilesInfo([]);
      });
    return () => {
      cancelled = true;
    };
  }, [activeBus?.id, project]);

  if (!activeBus || activeBus.kind !== "can_bus") {
    return <div className="empty-state">未找到对应的 CAN 总线模块。</div>;
  }

  const cfg = activeBus.config;
  const updateCfg = (patch: Partial<typeof cfg>, name?: string) => {
    const next: TopologyNode = {
      ...activeBus,
      name: name ?? activeBus.name,
      config: { ...cfg, ...patch },
    };
    upsertNode(next);
  };

  const infoByPath = new Map(dbcFilesInfo.map((d) => [d.path, d]));

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12, height: "100%", overflow: "auto" }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <Radio size={17} color={cfg.mode === "live" ? "#1a73e8" : "#d97706"} />
        <h3 style={{ fontSize: 15, fontWeight: 600 }}>
          CAN 总线与数据库配置 — <span style={{ color: "#1a73e8" }}>{activeBus.name}</span>
        </h3>
        <span className={`pill ${cfg.mode === "live" ? "pill-blue" : "pill-amber"}`}>
          {cfg.mode === "live" ? "LIVE 实时总线" : "REPLAY 独立回放总线"}
        </span>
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
          <span>模组已停用 — 该 CAN 总线已停用，报文收发将被拦截，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}

      <div className="card">
        <div className="form-grid">
          <div className="field">
            <label>总线名称</label>
            <input
              className="input"
              value={activeBus.name}
              onChange={(e) => updateCfg({}, e.target.value)}
            />
          </div>
          <div className="field">
            <label>总线模式</label>
            <select
              className="select"
              value={cfg.mode}
              onChange={(e) => updateCfg({ mode: e.target.value as BusMode })}
            >
              <option value="live">Live（实时通道 + ECU + 脚本）</option>
              <option value="replay">Replay（独立回放，零冲突隔离）</option>
            </select>
          </div>
          <div className="field">
            <label>协议类型</label>
            <select
              className="select"
              value={cfg.is_fd ? "fd" : "can2"}
              onChange={(e) => updateCfg({ is_fd: e.target.value === "fd" })}
            >
              <option value="fd">CAN-FD (ISO)</option>
              <option value="can2">Classical CAN 2.0B</option>
            </select>
          </div>
          <div className="field">
            <label>仲裁段波特率</label>
            <select
              className="select"
              value={cfg.bitrate}
              onChange={(e) => updateCfg({ bitrate: Number(e.target.value) })}
            >
              <option value={125000}>125 kbps</option>
              <option value={250000}>250 kbps</option>
              <option value={500000}>500 kbps</option>
              <option value={1000000}>1 Mbps</option>
            </select>
          </div>
          {cfg.is_fd && (
            <div className="field">
              <label>数据段波特率 (CAN-FD)</label>
              <select
                className="select"
                value={cfg.data_bitrate}
                onChange={(e) => updateCfg({ data_bitrate: Number(e.target.value) })}
              >
                <option value={1000000}>1 Mbps</option>
                <option value={2000000}>2 Mbps</option>
                <option value={4000000}>4 Mbps</option>
                <option value={5000000}>5 Mbps</option>
              </select>
            </div>
          )}
          <div className="field">
            <label>仲裁段采样点 (%)</label>
            <input
              className="input"
              type="number"
              min={50}
              max={95}
              step={0.5}
              value={cfg.sample_point}
              onChange={(e) => updateCfg({ sample_point: Number(e.target.value) || 80 })}
            />
          </div>
          {cfg.is_fd && (
            <div className="field">
              <label>数据段采样点 (%)</label>
              <input
                className="input"
                type="number"
                min={50}
                max={95}
                step={0.5}
                value={cfg.data_sample_point}
                onChange={(e) => updateCfg({ data_sample_point: Number(e.target.value) || 75 })}
              />
            </div>
          )}
          <div className="field">
            <label>SJW (同步跳转宽度)</label>
            <input
              className="input"
              type="number"
              min={1}
              max={16}
              value={cfg.sjw}
              onChange={(e) => updateCfg({ sjw: Number(e.target.value) || 1 })}
            />
          </div>
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10, flex: 1, minHeight: 220 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <Database size={15} color="#005fb8" />
            <b>已挂载 DBC 数据库（{cfg.dbc_files.length}）</b>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <button
              className="btn btn-sm"
              disabled={cfg.dbc_files.length === 0 || reloadingDbc}
              onClick={async () => {
                setReloadingDbc(true);
                try {
                  await api.reloadBusDbcs(activeBus.id);
                  await refreshDbcFiles();
                  pushToast("success", `已重新加载总线 ${activeBus.name} 的 DBC 文件`);
                } catch (e) {
                  pushToast("error", `重新加载 DBC 失败: ${String(e)}`);
                } finally {
                  setReloadingDbc(false);
                }
              }}
              title="从磁盘强制重新解析并刷新当前总线的 DBC 内存缓存"
            >
              <RefreshCw size={12} /> {reloadingDbc ? "重新加载中..." : "重新加载 DBC"}
            </button>

            {cfg.dbc_files.length > 0 && (
              <button
                className="btn btn-primary btn-sm"
                onClick={() =>
                  openDbcViewerWindow(
                    activeBus.id,
                    activeBus.name,
                    cfg.dbc_files.length === 1 ? cfg.dbc_files[0] : undefined
                  )
                }
                title="在独立窗口中以 Vector CANdb++ 风格查看解析后的节点、报文与信号"
              >
                {cfg.dbc_files.length > 1 ? <Layers size={12} /> : <ExternalLink size={12} />}
                {cfg.dbc_files.length > 1 ? "打开总线合并 DBC 视图" : "打开 DBC 解析窗口"}
              </button>
            )}
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <input
            className="input"
            style={{ flex: 1, fontFamily: "var(--font-mono)" }}
            value={newDbcPath}
            onChange={(e) => setNewDbcPath(e.target.value)}
            placeholder="输入相对工程目录或绝对路径 .dbc 文件"
          />
          <button
            className="btn btn-sm"
            onClick={async () => {
              const picked = await open({
                directory: false,
                multiple: false,
                title: "选择 DBC 数据库文件（外部文件将自动复制到工程 databases/ 目录）",
                defaultPath: projectRoot || undefined,
                filters: [{ name: "CAN Database (*.dbc)", extensions: ["dbc"] }],
              });
              if (typeof picked === "string" && picked) {
                try {
                  const rel = await api.importProjectAsset(picked, "dbc", true);
                  setNewDbcPath(rel);
                  if (!cfg.dbc_files.includes(rel)) {
                    updateCfg({ dbc_files: [...cfg.dbc_files, rel] });
                    pushToast("success", `已挂载 DBC：${rel}`);
                  }
                } catch (e) {
                  pushToast("error", String(e));
                }
              }
            }}
          >
            <FolderOpen size={12} /> 浏览 DBC...
          </button>
          <button
            className="btn btn-primary btn-sm"
            onClick={() => {
              const trimmed = newDbcPath.trim();
              if (!trimmed || cfg.dbc_files.includes(trimmed)) return;
              updateCfg({ dbc_files: [...cfg.dbc_files, trimmed] });
            }}
          >
            <Plus size={12} /> 挂载 DBC
          </button>
        </div>

        {cfg.dbc_files.length === 0 ? (
          <div
            style={{
              flex: 1,
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              justifyContent: "center",
              gap: 6,
              color: "var(--text-muted)",
              border: "1px dashed var(--border)",
              borderRadius: "var(--radius-sm)",
              padding: 20,
            }}
          >
            <Database size={22} opacity={0.45} />
            <span>当前总线尚未挂载任何 DBC 文件，点击上方「浏览 DBC...」即可导入。</span>
          </div>
        ) : (
          <div className="dbc-mounted-list">
            {cfg.dbc_files.map((file) => {
              const info = infoByPath.get(file);
              const fileName = info?.file_name || file.split(/[\\/]/).pop() || file;
              const loaded = info ? info.loaded : true;
              return (
                <div
                  key={file}
                  className="dbc-mounted-item"
                  style={
                    selectedDbcPath === file
                      ? { borderColor: "#005fb8", background: "#f0f7ff" }
                      : undefined
                  }
                  onClick={() => setSelectedDbcPath(file)}
                  onDoubleClick={() => openDbcViewerWindow(activeBus.id, activeBus.name, file)}
                  title="双击打开独立 DBC 解析窗口 (CANdb++ Overall View)"
                >
                  <div className="dbc-mounted-meta">
                    <div className="dbc-mounted-title">
                      {loaded ? (
                        <CheckCircle2 size={14} color="#167936" />
                      ) : (
                        <AlertTriangle size={14} color="#c62828" />
                      )}
                      <span>{fileName}</span>
                      {info?.bus_type && <span className="pill pill-purple">{info.bus_type}</span>}
                      {loaded && info && (
                        <>
                          <span className="pill pill-slate">{info.node_count} Nodes</span>
                          <span className="pill pill-blue">{info.message_count} Messages</span>
                          <span className="pill pill-green">{info.signal_count} Signals</span>
                        </>
                      )}
                    </div>
                    <div className="dbc-mounted-path" title={info?.resolved_path || file}>
                      {file}
                    </div>
                    {!loaded && info?.error && (
                      <div style={{ fontSize: 11, color: "#c62828" }}>{info.error}</div>
                    )}
                  </div>

                  <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    <button
                      className="btn btn-sm"
                      onClick={(e) => {
                        e.stopPropagation();
                        openDbcViewerWindow(activeBus.id, activeBus.name, file);
                      }}
                      title="打开独立 DBC 解析窗口（CANdb++ 风格）"
                    >
                      <ExternalLink size={12} color="#005fb8" /> 解析视图
                    </button>
                    <button
                      className="btn btn-sm"
                      onClick={(e) => {
                        e.stopPropagation();
                        updateCfg({ dbc_files: cfg.dbc_files.filter((f) => f !== file) });
                      }}
                      title="从当前总线移除此 DBC"
                    >
                      <Trash2 size={12} color="#c62828" />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
          提示：双击已挂载的 DBC 条目或点击「解析视图」，将在独立窗口中打开 Vector CANdb++ 风格的整体视图（左侧节点/报文树 + 右侧信号属性表 + 位布局）。
        </div>
      </div>
    </div>
  );
};
