import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import {
  Bot,
  ExternalLink,
  PanelBottom,
  PanelLeft,
  PanelRight,
  Plus,
  Sparkles,
  Terminal as TerminalIcon,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";

interface PtySessionInfo {
  id: string;
  title: string;
  alive: boolean;
}

interface PtyOutputPayload {
  session_id: string;
  data: string;
}

interface PtyExitPayload {
  session_id: string;
}

interface TerminalInstanceProps {
  sessionId: string;
  active: boolean;
  visible: boolean;
}

/**
 * Single persistent xterm.js view bound to one backend PTY session.
 * Stays mounted when switching tabs or hiding the dock so scrollback & running CLIs are never lost!
 */
const TerminalInstance: React.FC<TerminalInstanceProps> = ({ sessionId, active, visible }) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const activeRef = useRef(active);
  const visibleRef = useRef(visible);

  activeRef.current = active;
  visibleRef.current = visible;

  const doFit = useCallback(() => {
    const term = termRef.current;
    const fit = fitRef.current;
    const el = containerRef.current;
    if (!term || !fit || !el || !activeRef.current || !visibleRef.current) return;
    if (el.clientWidth < 40 || el.clientHeight < 40) return;
    try {
      fit.fit();
      if (term.cols && term.rows) {
        api.ptyResize(sessionId, term.cols, term.rows).catch(() => {});
      }
    } catch {
      // ignore layout race
    }
  }, [sessionId]);

  useEffect(() => {
    if (!containerRef.current) return;
    const term = new Terminal({
      fontFamily: '"JetBrains Mono", "Cascadia Code", Consolas, monospace',
      fontSize: 12.5,
      scrollback: 5000,
      theme: {
        background: "#f8f9fb",
        foreground: "#1f2937",
        cursor: "#005fb8",
        selectionBackground: "#cde2fa",
        black: "#1f2937",
        red: "#d93025",
        green: "#188038",
        yellow: "#b45309",
        blue: "#005fb8",
        magenta: "#7c3aed",
        cyan: "#0891b2",
        white: "#5f6368",
      },
      cursorBlink: activeRef.current && visibleRef.current && document.visibilityState === "visible",
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(containerRef.current);

    termRef.current = term;
    fitRef.current = fit;

    let disposed = false;
    let historyLoaded = false;
    const bufferedChunks: string[] = [];

    const dataDisp = term.onData((data) => {
      api.ptyWrite(sessionId, data).catch(() => {});
    });

    const unlistenPromise = listen<PtyOutputPayload>("pty-output", (ev) => {
      if (disposed || ev.payload.session_id !== sessionId) return;
      if (!historyLoaded) {
        bufferedChunks.push(ev.payload.data);
      } else {
        term.write(ev.payload.data);
      }
    });

    // Hydrate existing output history (e.g. when popping out to a standalone window)
    api
      .ptyHistory(sessionId)
      .then((hist) => {
        if (disposed) return;
        if (hist) {
          term.write(hist);
        }
        historyLoaded = true;
        if (bufferedChunks.length > 0) {
          for (const chunk of bufferedChunks) {
            if (!hist.endsWith(chunk)) {
              term.write(chunk);
            }
          }
          bufferedChunks.length = 0;
        }
        doFit();
      })
      .catch(() => {
        historyLoaded = true;
        doFit();
      });

    const ro = new ResizeObserver(() => {
      doFit();
    });
    ro.observe(containerRef.current);

    const syncBlink = () => {
      if (termRef.current) {
        termRef.current.options.cursorBlink =
          activeRef.current && visibleRef.current && document.visibilityState === "visible";
      }
    };
    document.addEventListener("visibilitychange", syncBlink);

    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", syncBlink);
      dataDisp.dispose();
      ro.disconnect();
      unlistenPromise.then((u) => u());
      term.dispose();
      termRef.current = null;
      fitRef.current = null;
    };
  }, [sessionId, doFit]);

  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.cursorBlink =
        active && visible && document.visibilityState === "visible";
    }
    if (active && visible) {
      const id = requestAnimationFrame(() => {
        doFit();
        termRef.current?.focus();
      });
      return () => cancelAnimationFrame(id);
    }
  }, [active, visible, doFit]);

  return (
    <div
      ref={containerRef}
      style={{
        display: active ? "block" : "none",
        width: "100%",
        height: "100%",
        overflow: "hidden",
      }}
    />
  );
};

interface TerminalPanelProps {
  standalone?: boolean;
  visible?: boolean;
}

export const TerminalPanel: React.FC<TerminalPanelProps> = ({
  standalone = false,
  visible = true,
}) => {
  const mcpUrl = useCanxStore((s) => s.mcpUrl);
  const terminalDock = useCanxStore((s) => s.terminalDock);
  const setTerminalDock = useCanxStore((s) => s.setTerminalDock);
  const openTerminalWindow = useCanxStore((s) => s.openTerminalWindow);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [sessions, setSessions] = useState<PtySessionInfo[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const creatingRef = useRef(false);

  const createNewTerminal = useCallback(async () => {
    if (creatingRef.current) return;
    creatingRef.current = true;
    try {
      const info = await api.ptyCreate(88, 24);
      setSessions((prev) => (prev.some((s) => s.id === info.id) ? prev : [...prev, info]));
      setActiveId(info.id);
    } catch (e) {
      pushToast("error", `创建终端失败: ${String(e)}`);
    } finally {
      creatingRef.current = false;
    }
  }, [pushToast]);

  const closeTerminal = useCallback(
    async (sessionId: string, e?: React.MouseEvent) => {
      if (e) e.stopPropagation();
      try {
        await api.ptyClose(sessionId);
      } catch {
        // ignore
      }
      setSessions((prev) => {
        const next = prev.filter((s) => s.id !== sessionId);
        setActiveId((cur) => {
          if (cur !== sessionId) return cur;
          return next.length > 0 ? next[next.length - 1].id : null;
        });
        return next;
      });
    },
    []
  );

  // Sync existing backend PTY sessions on mount (never kill running sessions!)
  useEffect(() => {
    let cancelled = false;
    api
      .ptyList()
      .then(async (existing) => {
        if (cancelled) return;
        if (existing.length > 0) {
          setSessions(existing);
          setActiveId((cur) => (cur && existing.some((s) => s.id === cur) ? cur : existing[0].id));
        } else {
          await createNewTerminal();
        }
      })
      .catch(() => {
        if (!cancelled) createNewTerminal();
      });

    const unlistenExit = listen<PtyExitPayload>("pty-exit", (ev) => {
      setSessions((prev) =>
        prev.map((s) => (s.id === ev.payload.session_id ? { ...s, alive: false } : s))
      );
    });

    return () => {
      cancelled = true;
      unlistenExit.then((u) => u());
    };
  }, [createNewTerminal]);

  // Sync session list via `"pty-changed"` event + visibility/focus refresh (zero 2.5s polling!)
  useEffect(() => {
    if (!visible) return;
    let cancelled = false;
    const syncList = () => {
      api
        .ptyList()
        .then((list) => {
          if (cancelled) return;
          setSessions(list);
          setActiveId((cur) => {
            if (cur && list.some((s) => s.id === cur)) return cur;
            return list[0]?.id ?? null;
          });
        })
        .catch(() => {});
    };

    syncList();

    let unlistenChanged: (() => void) | undefined;
    listen("pty-changed", () => {
      if (!cancelled) syncList();
    }).then((u) => {
      if (cancelled) u();
      else unlistenChanged = u;
    });

    const onVisibility = () => {
      if (document.visibilityState === "visible") syncList();
    };
    const onFocus = () => syncList();

    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);
    return () => {
      cancelled = true;
      if (unlistenChanged) unlistenChanged();
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
    };
  }, [visible]);

  const sendCommand = (cmd: string) => {
    if (!activeId) return;
    api.ptyWrite(activeId, cmd + "\r\n").catch(() => {});
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", gap: 6 }}>
      {/* Clean Header with Dock Position Switcher */}
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6, flexWrap: "wrap" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <Bot size={15} color="#005fb8" />
          <b style={{ fontSize: 13 }}>AI 终端</b>
          <span className="pill pill-blue" style={{ fontFamily: "var(--font-mono)", fontSize: 10 }}>
            MCP
          </span>
        </div>

        {/* Reposition Controls (Left / Bottom / Right / Pop-out / Hide without killing sessions) */}
        {!standalone && (
          <div style={{ display: "flex", alignItems: "center", gap: 3 }}>
            <button
              className={`btn btn-sm btn-icon ${terminalDock === "left" ? "btn-primary" : "btn-ghost"}`}
              title="停靠在左侧"
              onClick={() => setTerminalDock("left")}
            >
              <PanelLeft size={13} />
            </button>
            <button
              className={`btn btn-sm btn-icon ${terminalDock === "bottom" ? "btn-primary" : "btn-ghost"}`}
              title="停靠在底部"
              onClick={() => setTerminalDock("bottom")}
            >
              <PanelBottom size={13} />
            </button>
            <button
              className={`btn btn-sm btn-icon ${terminalDock === "right" ? "btn-primary" : "btn-ghost"}`}
              title="停靠在右侧 (默认)"
              onClick={() => setTerminalDock("right")}
            >
              <PanelRight size={13} />
            </button>
            <button
              className="btn btn-sm btn-icon btn-ghost"
              title="弹出为独立窗口（共享全部终端会话）"
              onClick={openTerminalWindow}
            >
              <ExternalLink size={13} />
            </button>
            <button
              className="btn btn-sm btn-icon btn-ghost"
              title="折叠隐藏终端（后台保持运行不关闭）"
              onClick={() => setTerminalDock("hidden")}
            >
              <X size={13} />
            </button>
          </div>
        )}
      </div>

      {/* Multi-Terminal Tabs Bar */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: 3,
          overflowX: "auto",
          paddingBottom: 2,
          borderBottom: "1px solid var(--border)",
        }}
      >
        {sessions.map((s) => {
          const isActive = s.id === activeId;
          return (
            <div
              key={s.id}
              onClick={() => setActiveId(s.id)}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                padding: "3px 7px",
                fontSize: 11,
                borderRadius: "2px 2px 0 0",
                cursor: "pointer",
                whiteSpace: "nowrap",
                border: `1px solid ${isActive ? "#005fb8" : "var(--border)"}`,
                background: isActive ? "#ffffff" : "#e8ecf2",
                color: isActive ? "#005fb8" : "var(--text-secondary)",
                fontWeight: isActive ? 600 : 500,
              }}
            >
              <TerminalIcon size={11} color={s.alive ? (isActive ? "#005fb8" : "#4a5565") : "#b71c1c"} />
              <span>{s.title}</span>
              {!s.alive && <span style={{ fontSize: 9.5, color: "#b71c1c" }}>(已退出)</span>}
              <button
                onClick={(e) => closeTerminal(s.id, e)}
                title="关闭此终端"
                style={{
                  border: "none",
                  background: "transparent",
                  padding: 0,
                  marginLeft: 2,
                  cursor: "pointer",
                  display: "inline-flex",
                  color: "var(--text-muted)",
                }}
              >
                <X size={11} />
              </button>
            </div>
          );
        })}

        <button
          className="btn btn-sm btn-ghost"
          onClick={createNewTerminal}
          title="新建终端标签页"
          style={{ padding: "2px 6px", height: 22 }}
        >
          <Plus size={12} color="#005fb8" /> 新建
        </button>
      </div>

      {/* Quick CLI Agent Launchers + MCP Endpoint */}
      <div style={{ display: "flex", alignItems: "center", gap: 5, flexWrap: "wrap" }}>
        <button className="btn btn-sm" onClick={() => sendCommand("agy")} disabled={!activeId}>
          <Sparkles size={11} color="#005fb8" /> agy
        </button>
        <button className="btn btn-sm" onClick={() => sendCommand("claude")} disabled={!activeId}>
          <Sparkles size={11} color="#005fb8" /> claude
        </button>
        <button className="btn btn-sm" onClick={() => sendCommand("codex")} disabled={!activeId}>
          <Sparkles size={11} color="#005fb8" /> codex
        </button>
        {mcpUrl && (
          <span
            style={{
              marginLeft: "auto",
              fontSize: 10.5,
              color: "var(--text-muted)",
              fontFamily: "var(--font-mono)",
            }}
            title="已自动写入 .mcp.json"
          >
            {mcpUrl.replace("http://", "")}
          </span>
        )}
      </div>

      {/* Industrial Light Multi-Session xterm.js Stage */}
      <div
        style={{
          flex: 1,
          minHeight: 140,
          background: "#f8f9fb",
          border: "1px solid var(--border-strong)",
          borderRadius: 2,
          padding: 4,
          overflow: "hidden",
          position: "relative",
        }}
      >
        {sessions.length === 0 ? (
          <div
            style={{
              height: "100%",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              justifyContent: "center",
              gap: 8,
              color: "var(--text-muted)",
              fontSize: 12,
            }}
          >
            <span>当前无打开的终端</span>
            <button className="btn btn-sm btn-primary" onClick={createNewTerminal}>
              <Plus size={12} /> 新建终端
            </button>
          </div>
        ) : (
          sessions.map((s) => (
            <TerminalInstance
              key={s.id}
              sessionId={s.id}
              active={s.id === activeId}
              visible={visible}
            />
          ))
        )}
      </div>
    </div>
  );
};
