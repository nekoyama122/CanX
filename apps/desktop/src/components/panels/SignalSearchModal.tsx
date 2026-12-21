import React, { useEffect, useMemo, useRef, useState } from "react";
import { Check, CheckSquare, Database, Plus, Search, Square, Variable, X } from "lucide-react";
import { api } from "../../api/client";
import type { DbcMessageSummary, SysVarDef } from "../../types/canx";

export interface SignalCandidate {
  key: string;
  source: "dbc" | "sysvar";
  busId?: string;
  busName?: string;
  busMode?: "live" | "replay";
  messageName?: string;
  messageIdHex?: string;
  cycleTimeMs?: number | null;
  signalName: string;
  unit: string;
  min?: number | null;
  max?: number | null;
  valueTable?: Record<string, string>;
  defaultLabel: string;
}

export interface ConnectedBusRef {
  id: string;
  name: string;
  mode: "live" | "replay";
}

interface SignalSearchModalProps {
  open: boolean;
  onClose: () => void;
  connectedBuses: ConnectedBusRef[];
  existingKeys: Set<string>;
  onAddSignals: (items: SignalCandidate[]) => void;
}

function escapeRegExpChar(ch: string): string {
  return ch.replace(/[.+^${}()|[\]\\]/g, "\\$&");
}

function globToAnchoredRegex(pattern: string): RegExp {
  let expr = "^";
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i];
    if (ch === "*") expr += ".*";
    else if (ch === "?") expr += ".";
    else expr += escapeRegExpChar(ch);
  }
  expr += "$";
  return new RegExp(expr, "i");
}

/**
 * Matches a candidate against a search string supporting `*` and `?` wildcards.
 * - Tokens separated by whitespace are combined with AND.
 * - Tokens containing `*` or `?` perform anchored glob matching against signal name,
 *   message name, `Message.Signal`, `Bus::Message.Signal`, CAN ID hex, and full key.
 * - Plain tokens (no wildcards) perform case-insensitive substring matching.
 */
export function matchesWildcardQuery(query: string, item: SignalCandidate): boolean {
  const trimmed = query.trim();
  if (!trimmed) return true;

  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const msgSig = item.messageName ? `${item.messageName}.${item.signalName}` : item.signalName;
  const busMsgSig = item.busName ? `${item.busName}::${msgSig}` : item.key;

  const targets = [
    item.signalName,
    item.messageName ?? "",
    msgSig,
    busMsgSig,
    item.key,
    item.messageIdHex ?? "",
    item.busName ?? "",
    item.unit ?? "",
  ];

  const haystack = targets.join(" ").toLowerCase();

  for (const tok of tokens) {
    if (tok.includes("*") || tok.includes("?")) {
      const re = globToAnchoredRegex(tok);
      const matched = targets.some((t) => t.length > 0 && re.test(t));
      if (!matched) return false;
    } else {
      if (!haystack.includes(tok.toLowerCase())) return false;
    }
  }
  return true;
}

export const SignalSearchModal: React.FC<SignalSearchModalProps> = ({
  open,
  onClose,
  connectedBuses,
  existingKeys,
  onAddSignals,
}) => {
  const [query, setQuery] = useState("");
  const [sourceFilter, setSourceFilter] = useState<string>("all"); // "all" | "sysvar" | busId
  const [loading, setLoading] = useState(false);
  const [candidates, setCandidates] = useState<SignalCandidate[]>([]);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(() => new Set());
  const [activeIndex, setActiveIndex] = useState(0);

  const inputRef = useRef<HTMLInputElement | null>(null);
  const multiBus = connectedBuses.length > 1;

  useEffect(() => {
    if (!open) return;
    setSelectedKeys(new Set());
    setActiveIndex(0);
    setLoading(true);

    let cancelled = false;
    const load = async () => {
      try {
        const [dbcMap, sysvars] = await Promise.all([
          api.getDbcSummary().catch(() => ({} as Record<string, DbcMessageSummary[]>)),
          api.listSysvars().catch(() => [] as SysVarDef[]),
        ]);
        if (cancelled) return;

        const list: SignalCandidate[] = [];
        for (const bus of connectedBuses) {
          const msgs = dbcMap[bus.id] ?? [];
          for (const msg of msgs) {
            for (const sig of msg.signals) {
              const key = `${bus.id}::${msg.name}.${sig.name}`;
              const labelPrefix = multiBus ? `[${bus.name}] ` : "";
              list.push({
                key,
                source: "dbc",
                busId: bus.id,
                busName: bus.name,
                busMode: bus.mode,
                messageName: msg.name,
                messageIdHex: msg.id_hex,
                cycleTimeMs: msg.cycle_time_ms ?? null,
                signalName: sig.name,
                unit: sig.unit || "",
                min: sig.min,
                max: sig.max,
                valueTable: sig.value_table,
                defaultLabel: `${labelPrefix}${msg.name}.${sig.name}`,
              });
            }
          }
        }

        for (const sv of sysvars) {
          const isNumeric =
            sv.value.type === "int" || sv.value.type === "float" || sv.value.type === "bool";
          if (!isNumeric) continue;
          const key = `sysvar::${sv.name}`;
          list.push({
            key,
            source: "sysvar",
            signalName: sv.name,
            unit: sv.unit || "",
            min: sv.min ?? null,
            max: sv.max ?? null,
            defaultLabel: `SysVar::${sv.name}`,
          });
        }

        list.sort((a, b) => {
          if (a.source !== b.source) return a.source === "dbc" ? -1 : 1;
          return a.key.localeCompare(b.key);
        });
        setCandidates(list);
      } finally {
        if (!cancelled) setLoading(false);
      }
    };

    load();
    const t = setTimeout(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    }, 20);

    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [open, connectedBuses, multiBus]);

  const filtered = useMemo(() => {
    return candidates.filter((c) => {
      if (sourceFilter === "sysvar" && c.source !== "sysvar") return false;
      if (sourceFilter !== "all" && sourceFilter !== "sysvar" && c.busId !== sourceFilter) {
        return false;
      }
      return matchesWildcardQuery(query, c);
    });
  }, [candidates, query, sourceFilter]);

  useEffect(() => {
    setActiveIndex(0);
  }, [query, sourceFilter]);

  if (!open) return null;

  const toggleSelect = (key: string) => {
    if (existingKeys.has(key)) return;
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const addableFiltered = filtered.filter((c) => !existingKeys.has(c.key));
  const allFilteredSelected =
    addableFiltered.length > 0 && addableFiltered.every((c) => selectedKeys.has(c.key));

  const toggleSelectAllFiltered = () => {
    if (allFilteredSelected) {
      setSelectedKeys((prev) => {
        const next = new Set(prev);
        for (const c of addableFiltered) next.delete(c.key);
        return next;
      });
    } else {
      setSelectedKeys((prev) => {
        const next = new Set(prev);
        for (const c of addableFiltered) next.add(c.key);
        return next;
      });
    }
  };

  const handleConfirmAdd = () => {
    let toAdd = candidates.filter((c) => selectedKeys.has(c.key) && !existingKeys.has(c.key));
    if (toAdd.length === 0 && filtered[activeIndex] && !existingKeys.has(filtered[activeIndex].key)) {
      toAdd = [filtered[activeIndex]];
    }
    if (toAdd.length > 0) {
      onAddSignals(toAdd);
    }
    onClose();
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIndex((i) => Math.min(Math.max(0, filtered.length - 1), i + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIndex((i) => Math.max(0, i - 1));
    } else if (e.key === "Enter") {
      e.preventDefault();
      handleConfirmAdd();
    }
  };

  return (
    <div
      className="scope-modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onKeyDown={handleKeyDown}
    >
      <div className="scope-modal" onMouseDown={(e) => e.stopPropagation()}>
        {/* Header */}
        <div className="scope-modal-hdr">
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <Database size={14} color="#005fb8" />
            <span>从 DBC 添加信号 (Signal Selector)</span>
            <span className="pill pill-slate" style={{ fontWeight: 500 }}>
              {filtered.length} / {candidates.length}
            </span>
          </div>
          <button className="btn btn-icon btn-ghost" onClick={onClose} title="关闭 (Esc)">
            <X size={14} />
          </button>
        </div>

        {/* Search & Source Filter Bar */}
        <div className="scope-modal-search">
          <div className="scope-search-input-wrap">
            <Search size={13} color="#4a5565" />
            <input
              ref={inputRef}
              className="scope-search-input"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="输入信号名/报文名/CAN ID 搜索，支持 * 和 ? 模糊匹配 (如 *SOC*, BMS*Temp, Pack*, 0x100*)..."
            />
            {query && (
              <button
                className="btn btn-icon btn-ghost"
                style={{ height: 20, minWidth: 20 }}
                onClick={() => setQuery("")}
                title="清空搜索"
              >
                <X size={12} />
              </button>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6, flexWrap: "wrap" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 4, flexWrap: "wrap" }}>
              <button
                className={`btn btn-sm ${sourceFilter === "all" ? "btn-active" : "btn-ghost"}`}
                onClick={() => setSourceFilter("all")}
              >
                全部 ({candidates.length})
              </button>
              {connectedBuses.map((bus) => {
                const cnt = candidates.filter((c) => c.busId === bus.id).length;
                return (
                  <button
                    key={bus.id}
                    className={`btn btn-sm ${sourceFilter === bus.id ? "btn-active" : "btn-ghost"}`}
                    onClick={() => setSourceFilter(bus.id)}
                  >
                    <span
                      className={`pill ${bus.mode === "replay" ? "pill-amber" : "pill-blue"}`}
                      style={{ padding: "0 4px" }}
                    >
                      {bus.mode === "replay" ? "Replay" : "Live"}
                    </span>
                    {bus.name} ({cnt})
                  </button>
                );
              })}
              <button
                className={`btn btn-sm ${sourceFilter === "sysvar" ? "btn-active" : "btn-ghost"}`}
                onClick={() => setSourceFilter("sysvar")}
              >
                <Variable size={11} color="#5e35b1" />
                SysVar ({candidates.filter((c) => c.source === "sysvar").length})
              </button>
            </div>

            <button
              className="btn btn-sm btn-ghost"
              onClick={toggleSelectAllFiltered}
              disabled={addableFiltered.length === 0}
              title="勾选/取消当前筛选结果中的所有未添加信号"
            >
              {allFilteredSelected ? <CheckSquare size={12} /> : <Square size={12} />}
              {allFilteredSelected ? "取消全选" : `全选筛选 (${addableFiltered.length})`}
            </button>
          </div>
        </div>

        {/* Signal Results Table */}
        <div className="table-wrap" style={{ borderLeft: "none", borderRight: "none", flex: 1, minHeight: 240 }}>
          {loading ? (
            <div style={{ padding: 28, textAlign: "center", color: "var(--text-muted)" }}>
              正在读取已连接总线的 DBC 信号列表...
            </div>
          ) : connectedBuses.length === 0 && filtered.length === 0 ? (
            <div style={{ padding: 28, textAlign: "center", color: "var(--text-muted)" }}>
              当前示波器未连接到任何 CAN 总线，请在拓扑画布中将其连接到 CAN Bus 后重试。
            </div>
          ) : filtered.length === 0 ? (
            <div style={{ padding: 28, textAlign: "center", color: "var(--text-muted)" }}>
              未找到匹配 <b>{query}</b> 的信号。提示：可使用 <code>*</code> 通配符（如 <code>*Temp*</code>、<code>BMS*SOC</code>）。
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th style={{ width: 28, textAlign: "center" }}></th>
                  <th>Signal</th>
                  <th>Message / Source</th>
                  <th style={{ width: 110 }}>Bus</th>
                  <th style={{ width: 64 }}>Unit</th>
                  <th style={{ width: 108, textAlign: "right" }}>DBC Range</th>
                  <th style={{ width: 62, textAlign: "center" }}>状态</th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((item, idx) => {
                  const alreadyAdded = existingKeys.has(item.key);
                  const checked = selectedKeys.has(item.key);
                  const isActive = idx === activeIndex;
                  const rangeText =
                    item.min != null && item.max != null && (item.min !== 0 || item.max !== 0)
                      ? `${item.min} .. ${item.max}`
                      : "—";

                  return (
                    <tr
                      key={item.key}
                      className={isActive ? "row-selected" : ""}
                      style={{
                        cursor: alreadyAdded ? "default" : "pointer",
                        opacity: alreadyAdded ? 0.62 : 1,
                      }}
                      onClick={() => {
                        setActiveIndex(idx);
                        if (!alreadyAdded) toggleSelect(item.key);
                      }}
                      onDoubleClick={() => {
                        if (!alreadyAdded) {
                          onAddSignals([item]);
                        }
                      }}
                    >
                      <td style={{ textAlign: "center" }}>
                        {alreadyAdded ? (
                          <Check size={12} color={isActive ? "#ffffff" : "#167936"} />
                        ) : (
                          <input
                            type="checkbox"
                            checked={checked}
                            onClick={(e) => e.stopPropagation()}
                            onChange={() => {
                              setActiveIndex(idx);
                              toggleSelect(item.key);
                            }}
                          />
                        )}
                      </td>
                      <td style={{ fontWeight: 600 }}>{item.signalName}</td>
                      <td>
                        {item.source === "dbc" ? (
                          <span>
                            <span style={{ opacity: 0.72, marginRight: 5 }}>{item.messageIdHex}</span>
                            {item.messageName}
                          </span>
                        ) : (
                          <span style={{ opacity: 0.8 }}>System Variable</span>
                        )}
                      </td>
                      <td>
                        {item.source === "dbc" ? (
                          <span
                            className={`pill ${
                              item.busMode === "replay" ? "pill-amber" : "pill-blue"
                            }`}
                          >
                            {item.busName}
                          </span>
                        ) : (
                          <span className="pill pill-purple">SysVar</span>
                        )}
                      </td>
                      <td>{item.unit || "—"}</td>
                      <td style={{ textAlign: "right" }}>{rangeText}</td>
                      <td style={{ textAlign: "center" }}>
                        {alreadyAdded ? (
                          <span className="pill pill-green">已添加</span>
                        ) : checked ? (
                          <span className="pill pill-blue">待添加</span>
                        ) : (
                          <span style={{ opacity: 0.45 }}>—</span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        {/* Footer */}
        <div className="scope-modal-ftr">
          <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>
            支持 <code>*</code> 任意字符 / <code>?</code> 单字符模糊搜索 · 双击快速添加 · Enter 确认
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span style={{ fontSize: 11, color: "var(--text-secondary)" }}>
              已选 <b>{selectedKeys.size}</b> 项
            </span>
            <button className="btn btn-sm" onClick={onClose}>
              取消
            </button>
            <button
              className="btn btn-primary btn-sm"
              onClick={handleConfirmAdd}
              disabled={
                selectedKeys.size === 0 &&
                !(filtered[activeIndex] && !existingKeys.has(filtered[activeIndex].key))
              }
            >
              <Plus size={12} />
              {selectedKeys.size > 0 ? `添加 ${selectedKeys.size} 个信号` : "添加高亮信号"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
