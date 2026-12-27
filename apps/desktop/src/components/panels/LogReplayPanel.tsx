import React, { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, Disc3, FolderOpen, Pause, Play, Repeat, Square } from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { TopologyNode } from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";

interface LogReplayPanelProps {
  nodeId?: string;
}

interface LogReplayUiState {
  pathDraft: string | null;
}

const DEFAULT_LOG_REPLAY_UI_STATE: LogReplayUiState = {
  pathDraft: null,
};

export const LogReplayPanel: React.FC<LogReplayPanelProps> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const replays = useCanxStore((s) => s.replays);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const refreshWindowData = useCanxStore((s) => s.refreshWindowData);
  const pushToast = useCanxStore((s) => s.pushToast);

  const replayNodes = (project?.nodes ?? []).filter((n) => n.kind === "log_replay");
  const activeNode =
    (nodeId ? replayNodes.find((n) => n.id === nodeId) : replayNodes[0]) ?? null;

  const uiKey = activeNode ? `panel::${activeNode.id}` : nodeId ? `panel::${nodeId}` : "";
  const [uiState, setUiState] = useModuleUiState<LogReplayUiState>(
    uiKey,
    DEFAULT_LOG_REPLAY_UI_STATE
  );
  const setPathDraftUi = useCallback(
    (v: string | null) => setUiState((prev) => (prev.pathDraft === v ? prev : { ...prev, pathDraft: v })),
    [setUiState]
  );

  const activeLogPath = activeNode && activeNode.kind === "log_replay" ? activeNode.config.log_path : "";
  const pathDraft = uiState.pathDraft ?? activeLogPath;
  const [scrubSec, setScrubSec] = useState<number | null>(null);

  useEffect(() => {
    if (uiState.pathDraft !== null && uiState.pathDraft === activeLogPath) {
      setPathDraftUi(null);
    }
  }, [activeLogPath, uiState.pathDraft, setPathDraftUi]);

  if (!activeNode || activeNode.kind !== "log_replay") {
    return <div className="empty-state">未找到对应的 Log Replay 模块。</div>;
  }

  const cfg = activeNode.config;
  const isDisabled = cfg.enabled === false;
  const status = replays.find((r) => r.node_id === activeNode.id);

  const updateCfg = async (patch: Partial<typeof cfg>) => {
    const next: TopologyNode = {
      ...activeNode,
      config: { ...cfg, ...patch },
    };
    await upsertNode(next);
  };

  const commitPath = async () => {
    const trimmed = pathDraft.trim();
    if (trimmed !== cfg.log_path) {
      await updateCfg({ log_path: trimmed });
    }
    setPathDraftUi(null);
  };

  const cmd = async (action: string, value?: number) => {
    try {
      await commitPath();
      await api.controlReplay(activeNode.id, action, value);
      await refreshWindowData("replay");
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const curSec = (status?.current_us ?? 0) / 1_000_000;
  const durSec = Math.max(0.01, (status?.duration_us ?? 1) / 1_000_000);
  const displayedSec = Math.min(scrubSec ?? curSec, durSec);

  const commitScrub = () => {
    if (scrubSec === null) return;
    const target = scrubSec;
    setScrubSec(null);
    cmd("seek_sec", target);
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <Disc3 size={17} color="#d97706" />
        <h3 style={{ fontSize: 15, fontWeight: 600 }}>
          独立日志回放 — <span style={{ color: "#b45309" }}>{activeNode.name}</span>
        </h3>
        <span className="pill pill-amber">
          回放总线：{status?.bus_id || "未连接"}
        </span>
        {status && (
          <span className="pill pill-blue">
            {status.state.toUpperCase()} · {status.current_index} / {status.total_frames} 帧
          </span>
        )}
      </div>

      {isDisabled && (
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
          <span>模组已停用 — 日志回放已暂停且无法启动播放，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div className="field">
          <label>日志文件路径（.asc / .csv）</label>
          <div style={{ display: "flex", gap: 6 }}>
            <input
              className="input"
              style={{ flex: 1, fontFamily: "var(--font-mono)" }}
              value={pathDraft}
              onChange={(e) => setPathDraftUi(e.target.value)}
              onBlur={() => {
                void commitPath();
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.currentTarget.blur();
                }
              }}
            />
            <button
              className="btn btn-sm"
              onClick={async () => {
                const picked = await open({
                  directory: false,
                  multiple: false,
                  title: "选择 CAN 日志文件（外部文件将自动复制到工程 logs/ 目录）",
                  defaultPath: projectRoot || undefined,
                  filters: [{ name: "CAN Log (*.asc, *.csv)", extensions: ["asc", "csv"] }],
                });
                if (typeof picked === "string" && picked) {
                  try {
                    const rel = await api.importProjectAsset(picked, "log", true);
                    setPathDraftUi(null);
                    await updateCfg({ log_path: rel });
                    pushToast("success", `已加载回放日志：${rel}`);
                  } catch (e) {
                    pushToast("error", String(e));
                  }
                }
              }}
            >
              <FolderOpen size={12} /> 浏览日志...
            </button>
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <button
            className="btn btn-run btn-sm"
            disabled={isDisabled}
            title={isDisabled ? "模组已停用 — 请先在主画布启用后再播放" : undefined}
            onClick={() => cmd("play")}
          >
            <Play size={12} /> 播放
          </button>
          <button className="btn btn-sm" onClick={() => cmd("pause")}>
            <Pause size={12} /> 暂停
          </button>
          <button className="btn btn-sm" onClick={() => cmd("stop")}>
            <Square size={12} /> 停止
          </button>

          <select
            className="select"
            value={cfg.speed}
            onChange={async (e) => {
              const spd = Number(e.target.value);
              await commitPath();
              await updateCfg({ speed: spd });
              await cmd("set_speed", spd);
            }}
          >
            <option value={0.25}>0.25x 倍速</option>
            <option value={0.5}>0.5x 倍速</option>
            <option value={1.0}>1.0x 实时</option>
            <option value={2.0}>2.0x 快速</option>
            <option value={5.0}>5.0x 极速</option>
          </select>

          <button
            className={`btn btn-sm ${cfg.loop_playback ? "btn-primary" : ""}`}
            onClick={async () => {
              const next = !cfg.loop_playback;
              await commitPath();
              await updateCfg({ loop_playback: next });
              await cmd("set_loop", next ? 1 : 0);
            }}
          >
            <Repeat size={12} /> 循环：{cfg.loop_playback ? "开" : "关"}
          </button>
        </div>

        {/* Timeline Scrubber (local draft while dragging; commits seek_sec on release) */}
        <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
          <span style={{ fontFamily: "var(--font-mono)", fontSize: 12, minWidth: 60 }}>
            {displayedSec.toFixed(2)}s
          </span>
          <input
            type="range"
            min={0}
            max={durSec}
            step={0.02}
            value={displayedSec}
            onChange={(e) => setScrubSec(Number(e.target.value))}
            onPointerUp={commitScrub}
            onKeyUp={commitScrub}
            onBlur={commitScrub}
            style={{ flex: 1, accentColor: "#d97706" }}
          />
          <span style={{ fontFamily: "var(--font-mono)", fontSize: 12, minWidth: 60 }}>
            {durSec.toFixed(2)}s
          </span>
        </div>

        <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
          零冲突隔离：日志回放仅注入其连接的独立 <b>Replay 总线</b>，不会与实时总线的 ECU 节点或自动化测试脚本冲突。
        </div>
      </div>
    </div>
  );
};
