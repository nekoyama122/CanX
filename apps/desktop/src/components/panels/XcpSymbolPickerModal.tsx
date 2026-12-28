import React, { useCallback, useEffect, useMemo, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Check, Plus, RefreshCw, Search, X } from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { A2lSymbolSummary, TopologyNode } from "../../types/canx";
import { matchesWildcardTargets, normalizeWildcardPattern } from "../../utils/wildcardSearch";

function normalizeSearchQuery(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  return trimmed
    .split(/\s+/)
    .filter(Boolean)
    .map((tok) => (tok.includes("*") || tok.includes("?") ? normalizeWildcardPattern(tok) : tok))
    .join(" ");
}

interface XcpSymbolPickerWindowProps {
  nodeId?: string;
  winId?: string;
  kind?: "measurement" | "characteristic";
  winTitle?: string;
}

/**
 * Standalone native Tauri window for searching and adding A2L Measurements / Characteristics
 * into a target XCP Experiment Panel sub-window.
 */
export const XcpSymbolPickerWindow: React.FC<XcpSymbolPickerWindowProps> = ({
  nodeId,
  winId,
  kind = "measurement",
  winTitle,
}) => {
  const project = useCanxStore((s) => s.project);
  const pushToast = useCanxStore((s) => s.pushToast);

  const node = useMemo(
    () =>
      project?.nodes.find((n) => n.id === nodeId && n.kind === "xcp_master") as
        | Extract<TopologyNode, { kind: "xcp_master" }>
        | undefined,
    [project, nodeId]
  );

  const targetWin = useMemo(
    () => node?.config.panel.windows.find((w) => w.id === winId),
    [node, winId]
  );

  const existingSymbols = useMemo(
    () => new Set(targetWin?.items.map((i) => i.symbol) ?? []),
    [targetWin]
  );

  const [query, setQuery] = useState("");
  const [group, setGroup] = useState("");
  const [groups, setGroups] = useState<string[]>([]);
  const [items, setItems] = useState<A2lSymbolSummary[]>([]);
  const [total, setTotal] = useState(0);
  const [offset, setOffset] = useState(0);
  const [selectedSet, setSelectedSet] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [closeAfterAdd, setCloseAfterAdd] = useState(false);
  const [a2lLoaded, setA2lLoaded] = useState(true);

  const pageSize = 100;
  const isCal = kind === "characteristic";
  const actionLabel = isCal ? "添加标定量" : "添加观测量";

  const loadMeta = useCallback(() => {
    if (!nodeId) return;
    api
      .xcpGetStatus(nodeId)
      .then((st) => {
        setA2lLoaded(Boolean(st.a2l));
        setGroups(st.a2l?.groups ?? []);
      })
      .catch(() => {});
  }, [nodeId]);

  useEffect(() => {
    loadMeta();
  }, [loadMeta, project]);

  const runSearch = useCallback(() => {
    if (!nodeId) return;
    setLoading(true);
    const normalized = normalizeSearchQuery(query);
    api
      .xcpSearchSymbols(nodeId, normalized, kind, group || undefined, offset, pageSize)
      .then((res) => {
        if (!query.trim()) {
          setItems(res.items);
          setTotal(res.total);
        } else {
          const filtered = res.items.filter((it) =>
            matchesWildcardTargets([it.name, it.description, it.address_hex, it.unit], query)
          );
          setItems(filtered);
          setTotal(filtered.length === res.items.length ? res.total : filtered.length);
        }
      })
      .catch(() => {})
      .finally(() => setLoading(false));
  }, [nodeId, query, kind, group, offset]);

  useEffect(() => {
    const timer = window.setTimeout(runSearch, 100);
    return () => window.clearTimeout(timer);
  }, [runSearch]);

  const toggleSymbol = (name: string) => {
    if (existingSymbols.has(name)) return;
    setSelectedSet((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const commitSymbols = async (symbols: string[]) => {
    if (!nodeId || !winId || symbols.length === 0 || submitting) return;
    setSubmitting(true);
    try {
      await api.xcpEditPanel(nodeId, {
        action: "add_item",
        window_id: winId,
        symbols,
      });
      setSelectedSet((prev) => {
        const next = new Set(prev);
        symbols.forEach((s) => next.delete(s));
        return next;
      });
      pushToast(
        "success",
        `已向 ${targetWin?.title ?? winTitle ?? "目标窗口"} 添加 ${symbols.length} 个${
          isCal ? "标定量" : "观测量"
        }`
      );
      if (closeAfterAdd) {
        getCurrentWindow().close().catch(() => {});
      }
    } catch (e) {
      pushToast("error", `添加失败: ${String(e)}`);
    } finally {
      setSubmitting(false);
    }
  };

  if (!nodeId || !winId) {
    return <div className="empty-state">未指定目标 XCP 节点或窗口。</div>;
  }

  if (project && !node) {
    return (
      <div className="empty-state">
        未找到对应的 XCP 模块节点（{nodeId}），该模组可能已被删除。
      </div>
    );
  }

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", gap: 6 }}>
      {/* Industrial Top Toolbar */}
      <div className="ind-toolbar" style={{ justifyContent: "space-between", padding: "5px 8px" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <strong style={{ fontSize: 12.5 }}>{actionLabel}</strong>
          <span className={`pill ${isCal ? "pill-amber" : "pill-blue"}`}>
            {isCal ? "CHARACTERISTIC" : "MEASUREMENT"}
          </span>
          <span style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
            目标窗口：<b>{targetWin?.title ?? winTitle ?? winId}</b>（已含 {existingSymbols.size} 项）
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              fontSize: 11,
              color: "var(--text-secondary)",
              cursor: "pointer",
            }}
          >
            <input
              type="checkbox"
              checked={closeAfterAdd}
              onChange={(e) => setCloseAfterAdd(e.target.checked)}
            />
            添加后关闭窗口
          </label>
          <button
            className="btn btn-sm btn-primary"
            disabled={selectedSet.size === 0 || submitting}
            onClick={() => commitSymbols(Array.from(selectedSet))}
          >
            <Plus size={12} /> {actionLabel} ({selectedSet.size})
          </button>
        </div>
      </div>

      {node?.config.enabled === false && (
        <div
          style={{
            padding: "5px 8px",
            background: "#fff8eb",
            border: "1px solid #f59e0b",
            borderRadius: 2,
            color: "#92400e",
            fontSize: 11.5,
          }}
        >
          提示：所属 XCP 模组当前处于停用（Disabled）状态，仍可预先编排观测/标定变量列表。
        </div>
      )}

      {/* Search & Filter Row */}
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
            style={{
              width: "100%",
              paddingLeft: 25,
              paddingRight: 24,
              fontFamily: "var(--font-mono)",
            }}
            placeholder="支持 * / ? 通配符模糊搜索（如 *tqEm 或 *tqEm*、DFES_*、*_C，空格分隔多条件；双击行直接添加）..."
            value={query}
            autoFocus
            onChange={(e) => {
              setQuery(e.target.value);
              setOffset(0);
            }}
          />
          {query && (
            <button
              className="xcp-icon-btn"
              style={{ position: "absolute", right: 3, top: 2 }}
              onClick={() => {
                setQuery("");
                setOffset(0);
              }}
              title="清空搜索"
            >
              <X size={11} />
            </button>
          )}
        </div>

        <select
          className="select"
          style={{ width: 200 }}
          value={group}
          onChange={(e) => {
            setGroup(e.target.value);
            setOffset(0);
          }}
        >
          <option value="">全部分组 ({groups.length})</option>
          {groups.map((g) => (
            <option key={g} value={g}>
              {g}
            </option>
          ))}
        </select>

        <button className="btn btn-sm" onClick={runSearch} title="刷新列表">
          <RefreshCw size={12} /> 刷新
        </button>
      </div>

      {/* High-Density Industrial Table */}
      <div className="table-wrap">
        <table className="data-table">
          <thead>
            <tr>
              <th style={{ width: 32, textAlign: "center" }}>选</th>
              <th>变量名称</th>
              <th style={{ width: 96 }}>数据类型</th>
              <th style={{ width: 96 }}>ECU 地址</th>
              <th style={{ width: 68 }}>单位</th>
              <th style={{ width: 130 }}>范围 [Min, Max]</th>
              <th>描述</th>
              <th style={{ width: 64, textAlign: "center" }}>操作</th>
            </tr>
          </thead>
          <tbody>
            {!a2lLoaded ? (
              <tr>
                <td
                  colSpan={8}
                  style={{
                    textAlign: "center",
                    padding: 32,
                    color: "var(--text-muted)",
                    fontFamily: "var(--font-ui)",
                  }}
                >
                  当前 XCP 模块尚未加载 A2L 文件，请先在 XCP 参数配置窗口加载 A2L 文件。
                </td>
              </tr>
            ) : items.length === 0 ? (
              <tr>
                <td
                  colSpan={8}
                  style={{
                    textAlign: "center",
                    padding: 32,
                    color: "var(--text-muted)",
                    fontFamily: "var(--font-ui)",
                  }}
                >
                  {loading ? "正在检索符号表..." : "未找到匹配的变量"}
                </td>
              </tr>
            ) : (
              items.map((item) => {
                const already = existingSymbols.has(item.name);
                const checked = selectedSet.has(item.name);
                return (
                  <tr
                    key={item.name}
                    onClick={() => toggleSymbol(item.name)}
                    onDoubleClick={() => {
                      if (!already) commitSymbols([item.name]);
                    }}
                    style={{
                      cursor: already ? "default" : "pointer",
                      opacity: already ? 0.56 : 1,
                      background: checked ? "#dceafa" : undefined,
                    }}
                  >
                    <td style={{ textAlign: "center" }}>
                      {already ? (
                        <Check size={12} color="#167936" />
                      ) : (
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleSymbol(item.name)}
                          onClick={(e) => e.stopPropagation()}
                        />
                      )}
                    </td>
                    <td style={{ fontWeight: 600 }}>{item.name}</td>
                    <td>
                      <span className={`pill ${isCal ? "pill-amber" : "pill-blue"}`}>
                        {item.char_type ?? item.datatype ?? "-"}
                      </span>
                    </td>
                    <td>{item.address_hex}</td>
                    <td>{item.unit || "[-]"}</td>
                    <td>
                      [{item.lower_limit}, {item.upper_limit}]
                    </td>
                    <td
                      style={{
                        fontFamily: "var(--font-ui)",
                        color: "var(--text-secondary)",
                        maxWidth: 240,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                      }}
                      title={item.description}
                    >
                      {item.description || "-"}
                    </td>
                    <td style={{ textAlign: "center" }}>
                      {already ? (
                        <span className="pill pill-green">已添加</span>
                      ) : (
                        <button
                          className="btn btn-xs"
                          disabled={submitting}
                          onClick={(e) => {
                            e.stopPropagation();
                            commitSymbols([item.name]);
                          }}
                        >
                          <Plus size={10} /> 添加
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>

      {/* Industrial Status & Pagination Bar */}
      <div className="ind-statusbar" style={{ border: "1px solid var(--border)" }}>
        <span>
          共 <b>{total}</b> 项（显示 {items.length > 0 ? offset + 1 : 0} - {offset + items.length}）
          {selectedSet.size > 0 ? ` · 已勾选 ${selectedSet.size} 项` : ""}
        </span>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <button
            className="btn btn-xs"
            disabled={offset === 0}
            onClick={() => setOffset(Math.max(0, offset - pageSize))}
          >
            上一页
          </button>
          <button
            className="btn btn-xs"
            disabled={offset + pageSize >= total}
            onClick={() => setOffset(offset + pageSize)}
          >
            下一页
          </button>
          <button
            className="btn btn-xs"
            onClick={() => getCurrentWindow().close().catch(() => {})}
          >
            关闭
          </button>
        </div>
      </div>
    </div>
  );
};
