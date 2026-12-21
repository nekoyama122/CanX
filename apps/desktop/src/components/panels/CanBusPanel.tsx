import React, { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Database, FolderOpen, Plus, Radio, Trash2 } from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { BusMode, TopologyNode } from "../../types/canx";

interface CanBusPanelProps {
  nodeId?: string;
}

export const CanBusPanel: React.FC<CanBusPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const pushToast = useCanxStore((s) => s.pushToast);

  const busNodes = (project?.nodes ?? []).filter((n) => n.kind === "can_bus");
  const activeBus = (nodeId ? busNodes.find((n) => n.id === nodeId) : busNodes[0]) ?? null;

  const [newDbcPath, setNewDbcPath] = useState("databases/demo_pt.dbc");
  const [dbcMessages, setDbcMessages] = useState<any[]>([]);

  useEffect(() => {
    if (!activeBus) return;
    api.getDbcSummary(activeBus.id).then((summary) => {
      setDbcMessages(summary[activeBus.id] ?? []);
    });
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

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14, height: "100%", overflow: "auto" }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <Radio size={17} color={cfg.mode === "live" ? "#1a73e8" : "#d97706"} />
        <h3 style={{ fontSize: 15, fontWeight: 600 }}>
          CAN 总线与数据库配置 — <span style={{ color: "#1a73e8" }}>{activeBus.name}</span>
        </h3>
        <span className={`pill ${cfg.mode === "live" ? "pill-blue" : "pill-amber"}`}>
          {cfg.mode === "live" ? "LIVE 实时总线" : "REPLAY 独立回放总线"}
        </span>
      </div>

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

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10, flex: 1, minHeight: 200 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Database size={15} color="#1a73e8" />
          <b>已挂载 DBC 数据库（{cfg.dbc_files.length}）</b>
          <input
            className="input"
            style={{ flex: 1, marginLeft: 10, fontFamily: "var(--font-mono)" }}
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
              if (!newDbcPath.trim() || cfg.dbc_files.includes(newDbcPath.trim())) return;
              updateCfg({ dbc_files: [...cfg.dbc_files, newDbcPath.trim()] });
            }}
          >
            <Plus size={12} /> 挂载 DBC
          </button>
        </div>

        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          {cfg.dbc_files.map((file) => (
            <span
              key={file}
              className="pill pill-blue"
              style={{ gap: 6, padding: "4px 10px", fontFamily: "var(--font-mono)" }}
            >
              {file}
              <Trash2
                size={11}
                style={{ cursor: "pointer" }}
                onClick={() =>
                  updateCfg({ dbc_files: cfg.dbc_files.filter((f) => f !== file) })
                }
              />
            </span>
          ))}
        </div>

        {dbcMessages.length > 0 && (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>Message</th>
                  <th>DLC</th>
                  <th>Cycle (ms)</th>
                  <th>Signals</th>
                </tr>
              </thead>
              <tbody>
                {dbcMessages.map((m) => (
                  <tr key={m.id}>
                    <td style={{ fontWeight: 600 }}>{m.id_hex}</td>
                    <td style={{ color: "#188038", fontWeight: 600 }}>{m.name}</td>
                    <td>{m.dlc}</td>
                    <td>{m.cycle_time_ms ?? "—"}</td>
                    <td style={{ color: "var(--text-secondary)" }}>
                      {(m.signals ?? []).map((s: any) => `${s.name}(${s.unit || "raw"})`).join(", ")}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
};
