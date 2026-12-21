import React from "react";
import { ScrollText } from "lucide-react";
import { useCanxStore } from "../../store/useCanxStore";

export const LogsPanel: React.FC = () => {
  const logs = useCanxStore((s) => s.logs);

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", gap: 10 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <ScrollText size={16} color="#7c3aed" />
        <b style={{ fontSize: 14 }}>运行时与 Python 脚本控制台（{logs.length}）</b>
      </div>
      <div
        style={{
          flex: 1,
          overflow: "auto",
          background: "#ffffff",
          border: "1px solid var(--border)",
          borderRadius: 10,
          padding: 12,
          fontFamily: "var(--font-mono)",
          fontSize: 12,
          lineHeight: 1.6,
        }}
      >
        {logs.length === 0 ? (
          <div style={{ color: "var(--text-muted)" }}>
            暂无日志。点击主窗口的 <b>开始测量</b> 启动 Python ECU 节点，或在测试脚本上点击 <b>运行</b>。
          </div>
        ) : (
          logs.map((l, idx) => (
            <div key={idx} style={{ display: "flex", gap: 10 }}>
              <span style={{ color: "var(--text-muted)" }}>
                [{(l.timestamp_us / 1_000_000).toFixed(3)}s]
              </span>
              <span style={{ color: "#1a73e8", fontWeight: 600, minWidth: 100 }}>
                {l.node_id}
              </span>
              <span
                style={{
                  color:
                    l.level === "error"
                      ? "#d93025"
                      : l.level === "warn"
                      ? "#b45309"
                      : "#1f2937",
                  whiteSpace: "pre-wrap",
                }}
              >
                {l.message}
              </span>
            </div>
          ))
        )}
      </div>
    </div>
  );
};
