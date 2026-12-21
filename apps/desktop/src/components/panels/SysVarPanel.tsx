import React, { useState } from "react";
import { Check, Pencil, Plus, RotateCcw, Trash2, Variable, X } from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { SysVarDef, SysVarValue } from "../../types/canx";

type VarTypeTag = "float" | "int" | "bool" | "string";

interface EditDraft {
  oldName: string | null; // null => creating new
  name: string;
  vType: VarTypeTag;
  valueStr: string;
  initialStr: string;
  unit: string;
  minStr: string;
  maxStr: string;
  description: string;
}

const emptyDraft = (): EditDraft => ({
  oldName: null,
  name: "Test::NewVar",
  vType: "float",
  valueStr: "0",
  initialStr: "0",
  unit: "",
  minStr: "",
  maxStr: "",
  description: "",
});

function parseVal(vType: VarTypeTag, raw: string): SysVarValue {
  if (vType === "bool") return { type: "bool", value: raw.trim().toLowerCase() === "true" || raw.trim() === "1" };
  if (vType === "int") return { type: "int", value: parseInt(raw, 10) || 0 };
  if (vType === "float") return { type: "float", value: parseFloat(raw) || 0 };
  return { type: "string", value: raw };
}

function valToStr(v: SysVarValue): string {
  if (v.type === "bytes") return v.value.join(" ");
  return String(v.value);
}

export const SysVarPanel: React.FC = () => {
  const sysvars = useCanxStore((s) => s.sysvars);
  const refreshRuntime = useCanxStore((s) => s.refreshRuntime);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [draft, setDraft] = useState<EditDraft | null>(null);

  const startCreate = () => setDraft(emptyDraft());

  const startEdit = (sv: SysVarDef) => {
    const t: VarTypeTag = sv.value.type === "bytes" ? "string" : sv.value.type;
    setDraft({
      oldName: sv.name,
      name: sv.name,
      vType: t,
      valueStr: valToStr(sv.value),
      initialStr: valToStr(sv.initial_value),
      unit: sv.unit ?? "",
      minStr: sv.min != null ? String(sv.min) : "",
      maxStr: sv.max != null ? String(sv.max) : "",
      description: sv.description ?? "",
    });
  };

  const saveDraft = async () => {
    if (!draft || !draft.name.trim()) return;
    const def: SysVarDef = {
      name: draft.name.trim(),
      value: parseVal(draft.vType, draft.valueStr),
      initial_value: parseVal(draft.vType, draft.initialStr),
      unit: draft.unit.trim(),
      description: draft.description.trim(),
      min: draft.minStr.trim() === "" ? null : Number(draft.minStr),
      max: draft.maxStr.trim() === "" ? null : Number(draft.maxStr),
    };
    try {
      if (draft.oldName) {
        await api.updateSysvarDef(draft.oldName, def);
        pushToast("success", `已更新系统变量 ${def.name}`);
      } else {
        await api.defineSysvar(def);
        pushToast("success", `已新建系统变量 ${def.name}`);
      }
      setDraft(null);
      await refreshRuntime();
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const updateLiveVal = async (sv: SysVarDef, next: SysVarValue) => {
    await api.setSysvar(sv.name, next);
    await refreshRuntime();
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12, height: "100%" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Variable size={16} color="#1a73e8" />
          <b style={{ fontSize: 14 }}>全局系统变量（System Variables）</b>
          <span className="pill pill-blue">{sysvars.length} 个变量</span>
        </div>
        <div style={{ display: "flex", gap: 6 }}>
          <button
            className="btn btn-sm"
            onClick={async () => {
              await api.resetSysvars();
              await refreshRuntime();
              pushToast("info", "所有系统变量已重置为初始值");
            }}
          >
            <RotateCcw size={12} /> 重置初始值
          </button>
          <button className="btn btn-primary btn-sm" onClick={startCreate}>
            <Plus size={12} /> 新建变量
          </button>
        </div>
      </div>

      {/* Inline Editor Card (Create or Edit Existing SysVar) */}
      {draft && (
        <div className="card" style={{ borderColor: "#93c5fd", background: "#f8fbff" }}>
          <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 10 }}>
            <b style={{ fontSize: 13, color: "#1a73e8" }}>
              {draft.oldName ? `编辑系统变量：${draft.oldName}` : "新建全局系统变量"}
            </b>
            <button className="btn btn-sm btn-ghost" onClick={() => setDraft(null)}>
              <X size={13} />
            </button>
          </div>
          <div className="form-grid">
            <div className="field">
              <label>命名空间 :: 变量名</label>
              <input
                className="input"
                style={{ fontFamily: "var(--font-mono)" }}
                value={draft.name}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              />
            </div>
            <div className="field">
              <label>数据类型</label>
              <select
                className="select"
                value={draft.vType}
                onChange={(e) => setDraft({ ...draft, vType: e.target.value as VarTypeTag })}
              >
                <option value="float">float (浮点)</option>
                <option value="int">int (整数)</option>
                <option value="bool">bool (开关)</option>
                <option value="string">string (字符串)</option>
              </select>
            </div>
            <div className="field">
              <label>初始值 (Initial)</label>
              <input
                className="input"
                value={draft.initialStr}
                onChange={(e) => setDraft({ ...draft, initialStr: e.target.value })}
              />
            </div>
            <div className="field">
              <label>当前值 (Current)</label>
              <input
                className="input"
                value={draft.valueStr}
                onChange={(e) => setDraft({ ...draft, valueStr: e.target.value })}
              />
            </div>
            <div className="field">
              <label>最小值 (可选，启用滑块)</label>
              <input
                className="input"
                type="number"
                value={draft.minStr}
                onChange={(e) => setDraft({ ...draft, minStr: e.target.value })}
                placeholder="如 0"
              />
            </div>
            <div className="field">
              <label>最大值 (可选，启用滑块)</label>
              <input
                className="input"
                type="number"
                value={draft.maxStr}
                onChange={(e) => setDraft({ ...draft, maxStr: e.target.value })}
                placeholder="如 100"
              />
            </div>
            <div className="field">
              <label>单位 (Unit)</label>
              <input
                className="input"
                value={draft.unit}
                onChange={(e) => setDraft({ ...draft, unit: e.target.value })}
                placeholder="如 % / rpm / V"
              />
            </div>
            <div className="field">
              <label>说明 (Description)</label>
              <input
                className="input"
                value={draft.description}
                onChange={(e) => setDraft({ ...draft, description: e.target.value })}
              />
            </div>
          </div>
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 12 }}>
            <button className="btn btn-sm" onClick={() => setDraft(null)}>
              取消
            </button>
            <button className="btn btn-primary btn-sm" onClick={saveDraft}>
              <Check size={12} /> 保存变量
            </button>
          </div>
        </div>
      )}

      {/* Live SysVar Table */}
      <div className="table-wrap">
        <table className="data-table">
          <thead>
            <tr>
              <th>Namespace :: Name</th>
              <th>Type</th>
              <th>实时值 / 交互控制</th>
              <th>初始值</th>
              <th>范围</th>
              <th>单位</th>
              <th>说明</th>
              <th style={{ width: 92 }}>操作</th>
            </tr>
          </thead>
          <tbody>
            {sysvars.map((sv) => (
              <tr key={sv.name} onDoubleClick={() => startEdit(sv)}>
                <td style={{ color: "#1a73e8", fontWeight: 600 }}>{sv.name}</td>
                <td>
                  <span className="pill pill-slate">{sv.value.type}</span>
                </td>
                <td>
                  {sv.value.type === "bool" ? (
                    <button
                      className={`btn btn-sm ${sv.value.value ? "btn-run" : ""}`}
                      onClick={() =>
                        updateLiveVal(sv, { type: "bool", value: !sv.value.value })
                      }
                    >
                      {sv.value.value ? "TRUE" : "FALSE"}
                    </button>
                  ) : sv.value.type === "float" || sv.value.type === "int" ? (
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      {sv.min != null && sv.max != null && (
                        <input
                          type="range"
                          min={sv.min}
                          max={sv.max}
                          step={sv.value.type === "int" ? 1 : 0.5}
                          value={sv.value.value}
                          onChange={(e) =>
                            updateLiveVal(sv, {
                              type: sv.value.type as "float" | "int",
                              value: Number(e.target.value),
                            })
                          }
                          style={{ width: 110, accentColor: "#1a73e8" }}
                        />
                      )}
                      <input
                        className="input"
                        type="number"
                        style={{ width: 88 }}
                        value={sv.value.value}
                        onChange={(e) =>
                          updateLiveVal(sv, {
                            type: sv.value.type as "float" | "int",
                            value: Number(e.target.value),
                          })
                        }
                      />
                    </div>
                  ) : sv.value.type === "string" ? (
                    <input
                      className="input"
                      value={sv.value.value}
                      onChange={(e) =>
                        updateLiveVal(sv, { type: "string", value: e.target.value })
                      }
                    />
                  ) : (
                    <span>bytes</span>
                  )}
                </td>
                <td style={{ color: "var(--text-secondary)" }}>{valToStr(sv.initial_value)}</td>
                <td style={{ color: "var(--text-secondary)" }}>
                  {sv.min != null || sv.max != null ? `[${sv.min ?? "-∞"}, ${sv.max ?? "+∞"}]` : "—"}
                </td>
                <td>{sv.unit || "—"}</td>
                <td style={{ color: "var(--text-secondary)" }}>{sv.description || "—"}</td>
                <td>
                  <div style={{ display: "flex", gap: 4 }}>
                    <button
                      className="btn btn-sm btn-icon"
                      title="编辑变量属性"
                      onClick={() => startEdit(sv)}
                    >
                      <Pencil size={12} />
                    </button>
                    <button
                      className="btn btn-sm btn-icon"
                      title="删除变量"
                      onClick={async () => {
                        await api.removeSysvar(sv.name);
                        await refreshRuntime();
                      }}
                    >
                      <Trash2 size={12} />
                    </button>
                  </div>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
};
