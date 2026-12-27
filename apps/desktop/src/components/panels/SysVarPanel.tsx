import React, { useCallback, useMemo, useState } from "react";
import {
  Braces,
  Check,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderPlus,
  Pencil,
  Plus,
  RotateCcw,
  Search,
  Trash2,
  Variable,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { SysVarDef, SysVarFieldDef, SysVarValue } from "../../types/canx";
import { useModuleUiState } from "../../utils/useModuleUiState";
import { matchesWildcardTargets } from "../../utils/wildcardSearch";

type ScalarTypeTag = "float" | "int" | "bool" | "string";
type VarTypeTag = ScalarTypeTag | "struct";

interface StructFieldDraft {
  name: string;
  vType: ScalarTypeTag;
  valueStr: string;
  initialStr: string;
  unit: string;
  minStr: string;
  maxStr: string;
  description: string;
}

interface EditDraft {
  oldName: string | null;
  group: string;
  name: string;
  vType: VarTypeTag;
  valueStr: string;
  initialStr: string;
  unit: string;
  minStr: string;
  maxStr: string;
  description: string;
  structFields: StructFieldDraft[];
}

function effectiveGroup(sv: SysVarDef): string {
  const g = (sv.group ?? "").trim();
  if (g) return g;
  if (sv.name.includes("::")) return sv.name.split("::")[0].trim() || "General";
  return "General";
}

function parseScalar(vType: ScalarTypeTag, raw: string): SysVarValue {
  if (vType === "bool") {
    return {
      type: "bool",
      value: raw.trim().toLowerCase() === "true" || raw.trim() === "1",
    };
  }
  if (vType === "int") return { type: "int", value: parseInt(raw, 10) || 0 };
  if (vType === "float") return { type: "float", value: parseFloat(raw) || 0 };
  return { type: "string", value: raw };
}

function valToStr(v: SysVarValue): string {
  if (v.type === "bytes") return v.value.join(" ");
  if (v.type === "struct") {
    const keys = Object.keys(v.value);
    return `{ ${keys.length} fields }`;
  }
  return String(v.value);
}

const emptyField = (idx: number): StructFieldDraft => ({
  name: `field_${idx}`,
  vType: "float",
  valueStr: "0",
  initialStr: "0",
  unit: "",
  minStr: "",
  maxStr: "",
  description: "",
});

const emptyDraft = (defaultGroup = "General", defaultType: VarTypeTag = "float"): EditDraft => ({
  oldName: null,
  group: defaultGroup,
  name: `${defaultGroup}::NewVar`,
  vType: defaultType,
  valueStr: "0",
  initialStr: "0",
  unit: "",
  minStr: "",
  maxStr: "",
  description: "",
  structFields:
    defaultType === "struct"
      ? [
          { name: "value", vType: "float", valueStr: "0", initialStr: "0", unit: "", minStr: "0", maxStr: "100", description: "" },
          { name: "enabled", vType: "bool", valueStr: "false", initialStr: "false", unit: "", minStr: "", maxStr: "", description: "" },
        ]
      : [],
});

interface SysVarUiState {
  selectedGroup: string;
  search: string;
  expandedStructs: Record<string, boolean>;
}

const DEFAULT_SYSVAR_UI_STATE: SysVarUiState = {
  selectedGroup: "__ALL__",
  search: "",
  expandedStructs: {},
};

export const SysVarPanel: React.FC = () => {
  const sysvars = useCanxStore((s) => s.sysvars);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [uiState, setUiState] = useModuleUiState<SysVarUiState>(
    "panel::sysvar",
    DEFAULT_SYSVAR_UI_STATE
  );
  const { selectedGroup, search, expandedStructs } = uiState;

  const setSelectedGroup = useCallback(
    (v: string) => setUiState((prev) => (prev.selectedGroup === v ? prev : { ...prev, selectedGroup: v })),
    [setUiState]
  );
  const setSearch = useCallback(
    (v: string) => setUiState((prev) => (prev.search === v ? prev : { ...prev, search: v })),
    [setUiState]
  );
  const setExpandedStructs = useCallback(
    (
      v:
        | Record<string, boolean>
        | ((prev: Record<string, boolean>) => Record<string, boolean>)
    ) =>
      setUiState((prev) => ({
        ...prev,
        expandedStructs: typeof v === "function" ? v(prev.expandedStructs) : v,
      })),
    [setUiState]
  );

  const [draft, setDraft] = useState<EditDraft | null>(null);
  const [newGroupInput, setNewGroupInput] = useState("");
  const [addingGroup, setAddingGroup] = useState(false);

  const groups = useMemo(() => {
    const counts = new Map<string, number>();
    for (const sv of sysvars) {
      const g = effectiveGroup(sv);
      counts.set(g, (counts.get(g) ?? 0) + 1);
    }
    return Array.from(counts.entries()).sort((a, b) => a[0].localeCompare(b[0]));
  }, [sysvars]);

  const filteredVars = useMemo(() => {
    const q = search.trim();
    return sysvars.filter((sv) => {
      if (selectedGroup !== "__ALL__" && effectiveGroup(sv) !== selectedGroup) return false;
      if (!q) return true;
      const targets = [sv.name, sv.description ?? "", effectiveGroup(sv)];
      if (sv.value.type === "struct") {
        for (const k of Object.keys(sv.value.value)) {
          targets.push(k, `${sv.name}.${k}`);
        }
      }
      return matchesWildcardTargets(targets, q);
    });
  }, [sysvars, selectedGroup, search]);

  const startCreate = (type: VarTypeTag = "float", forceGroup?: string) => {
    const g = forceGroup ?? (selectedGroup === "__ALL__" ? "General" : selectedGroup);
    setDraft(emptyDraft(g, type));
  };

  const startEdit = (sv: SysVarDef) => {
    const grp = effectiveGroup(sv);
    if (sv.value.type === "struct") {
      const initMap = sv.initial_value.type === "struct" ? sv.initial_value.value : {};
      const metaMap = new Map((sv.fields ?? []).map((f) => [f.name, f]));
      const structFields: StructFieldDraft[] = Object.entries(sv.value.value).map(([k, v]) => {
        const meta = metaMap.get(k);
        const initV = initMap[k] ?? v;
        const t: ScalarTypeTag =
          v.type === "int" || v.type === "float" || v.type === "bool" || v.type === "string"
            ? v.type
            : "string";
        return {
          name: k,
          vType: t,
          valueStr: valToStr(v),
          initialStr: valToStr(initV),
          unit: meta?.unit ?? "",
          minStr: meta?.min != null ? String(meta.min) : "",
          maxStr: meta?.max != null ? String(meta.max) : "",
          description: meta?.description ?? "",
        };
      });
      setDraft({
        oldName: sv.name,
        group: grp,
        name: sv.name,
        vType: "struct",
        valueStr: "",
        initialStr: "",
        unit: sv.unit ?? "",
        minStr: "",
        maxStr: "",
        description: sv.description ?? "",
        structFields,
      });
    } else {
      const t: ScalarTypeTag = sv.value.type === "bytes" ? "string" : sv.value.type;
      setDraft({
        oldName: sv.name,
        group: grp,
        name: sv.name,
        vType: t,
        valueStr: valToStr(sv.value),
        initialStr: valToStr(sv.initial_value),
        unit: sv.unit ?? "",
        minStr: sv.min != null ? String(sv.min) : "",
        maxStr: sv.max != null ? String(sv.max) : "",
        description: sv.description ?? "",
        structFields: [],
      });
    }
  };

  const saveDraft = async () => {
    if (!draft || !draft.name.trim()) return;
    const grp = draft.group.trim() || "General";

    let value: SysVarValue;
    let initial_value: SysVarValue;
    let fields: SysVarFieldDef[] = [];

    if (draft.vType === "struct") {
      const curObj: Record<string, SysVarValue> = {};
      const initObj: Record<string, SysVarValue> = {};
      for (const f of draft.structFields) {
        const fname = f.name.trim();
        if (!fname) continue;
        curObj[fname] = parseScalar(f.vType, f.valueStr);
        initObj[fname] = parseScalar(f.vType, f.initialStr);
        fields.push({
          name: fname,
          unit: f.unit.trim(),
          description: f.description.trim(),
          min: f.minStr.trim() === "" ? null : Number(f.minStr),
          max: f.maxStr.trim() === "" ? null : Number(f.maxStr),
        });
      }
      value = { type: "struct", value: curObj };
      initial_value = { type: "struct", value: initObj };
    } else {
      value = parseScalar(draft.vType, draft.valueStr);
      initial_value = parseScalar(draft.vType, draft.initialStr);
    }

    const def: SysVarDef = {
      name: draft.name.trim(),
      group: grp,
      value,
      initial_value,
      unit: draft.unit.trim(),
      description: draft.description.trim(),
      min: draft.vType === "struct" || draft.minStr.trim() === "" ? null : Number(draft.minStr),
      max: draft.vType === "struct" || draft.maxStr.trim() === "" ? null : Number(draft.maxStr),
      fields,
    };

    try {
      if (draft.oldName) {
        await api.updateSysvarDef(draft.oldName, def);
        pushToast("success", `已更新系统变量 ${def.name}`);
      } else {
        await api.defineSysvar(def);
        pushToast("success", `已新建系统变量 ${def.name}`);
      }
      if (def.value.type === "struct") {
        setExpandedStructs((prev) => ({ ...prev, [def.name]: true }));
      }
      setDraft(null);
    } catch (e) {
      pushToast("error", String(e));
    }
  };

  const updateLiveVal = async (path: string, next: SysVarValue) => {
    await api.setSysvar(path, next);
  };

  const renderScalarControl = (
    path: string,
    val: SysVarValue,
    min?: number | null,
    max?: number | null
  ) => {
    if (val.type === "bool") {
      return (
        <button
          className={`btn btn-sm ${val.value ? "btn-run" : ""}`}
          onClick={() => updateLiveVal(path, { type: "bool", value: !val.value })}
        >
          {val.value ? "TRUE" : "FALSE"}
        </button>
      );
    }
    if (val.type === "float" || val.type === "int") {
      return (
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          {min != null && max != null && (
            <input
              type="range"
              min={min}
              max={max}
              step={val.type === "int" ? 1 : 0.5}
              value={val.value}
              onChange={(e) =>
                updateLiveVal(path, {
                  type: val.type,
                  value: Number(e.target.value),
                })
              }
              style={{ width: 100, accentColor: "#005fb8" }}
            />
          )}
          <input
            className="input"
            type="number"
            style={{ width: 84, fontFamily: "var(--font-mono)" }}
            value={val.value}
            onChange={(e) =>
              updateLiveVal(path, {
                type: val.type,
                value: Number(e.target.value),
              })
            }
          />
        </div>
      );
    }
    if (val.type === "string") {
      return (
        <input
          className="input"
          value={val.value}
          onChange={(e) => updateLiveVal(path, { type: "string", value: e.target.value })}
        />
      );
    }
    return <span style={{ color: "var(--text-muted)" }}>{valToStr(val)}</span>;
  };

  return (
    <div className="panel-shell" style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      {/* Industrial Toolbar */}
      <div className="panel-header" style={{ justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Variable size={15} color="#005fb8" />
          <b style={{ fontSize: 13 }}>全局系统变量（System Variables — 支持分组与结构体）</b>
          <span className="pill pill-blue">{sysvars.length} 变量 · {groups.length} 分组</span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <div style={{ position: "relative", display: "flex", alignItems: "center" }}>
            <Search
              size={12}
              color="#64748b"
              style={{ position: "absolute", left: 7, pointerEvents: "none" }}
            />
            <input
              className="input"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索变量 / 结构体成员..."
              style={{ paddingLeft: 24, width: 180 }}
            />
          </div>
          <button
            className="btn btn-sm"
            onClick={async () => {
              await api.resetSysvars();
              pushToast("info", "所有系统变量已重置为初始值");
            }}
          >
            <RotateCcw size={12} /> 重置初始值
          </button>
          <button className="btn btn-sm" onClick={() => startCreate("struct")}>
            <Braces size={12} color="#6d28d9" /> 新建结构体
          </button>
          <button className="btn btn-primary btn-sm" onClick={() => startCreate("float")}>
            <Plus size={12} /> 新建变量
          </button>
        </div>
      </div>

      {/* Main Split: Left Groups Tree + Right Table & Editor */}
      <div style={{ flex: 1, minHeight: 0, display: "flex" }}>
        {/* Left Group Tree */}
        <div
          style={{
            width: 196,
            background: "#f4f6f9",
            borderRight: "1px solid var(--border-strong)",
            display: "flex",
            flexDirection: "column",
            padding: 8,
            gap: 4,
            overflowY: "auto",
            flexShrink: 0,
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 4 }}>
            <span style={{ fontSize: 11, fontWeight: 700, color: "var(--text-secondary)" }}>变量分组 (Groups)</span>
            <button
              className="btn btn-sm btn-icon btn-ghost"
              title="新建分组并添加变量"
              onClick={() => setAddingGroup((v) => !v)}
            >
              <FolderPlus size={13} color="#005fb8" />
            </button>
          </div>

          {addingGroup && (
            <div style={{ display: "flex", gap: 4, marginBottom: 4 }}>
              <input
                className="input"
                value={newGroupInput}
                onChange={(e) => setNewGroupInput(e.target.value)}
                placeholder="分组名如 BMS"
                style={{ flex: 1, minWidth: 0 }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && newGroupInput.trim()) {
                    const g = newGroupInput.trim();
                    setAddingGroup(false);
                    setNewGroupInput("");
                    setSelectedGroup(g);
                    startCreate("float", g);
                  }
                }}
              />
              <button
                className="btn btn-sm btn-primary"
                onClick={() => {
                  if (!newGroupInput.trim()) return;
                  const g = newGroupInput.trim();
                  setAddingGroup(false);
                  setNewGroupInput("");
                  setSelectedGroup(g);
                  startCreate("float", g);
                }}
              >
                <Check size={11} />
              </button>
            </div>
          )}

          <button
            className={`btn btn-sm ${selectedGroup === "__ALL__" ? "btn-primary" : "btn-ghost"}`}
            style={{ justifyContent: "space-between", width: "100%" }}
            onClick={() => setSelectedGroup("__ALL__")}
          >
            <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              <Folder size={12} /> 全部变量
            </span>
            <span style={{ fontSize: 10.5, opacity: 0.8 }}>{sysvars.length}</span>
          </button>

          {groups.map(([grp, cnt]) => (
            <button
              key={grp}
              className={`btn btn-sm ${selectedGroup === grp ? "btn-primary" : "btn-ghost"}`}
              style={{ justifyContent: "space-between", width: "100%" }}
              onClick={() => setSelectedGroup(grp)}
            >
              <span style={{ display: "inline-flex", alignItems: "center", gap: 5, overflow: "hidden", textOverflow: "ellipsis" }}>
                <Folder size={12} /> {grp}
              </span>
              <span style={{ fontSize: 10.5, opacity: 0.8 }}>{cnt}</span>
            </button>
          ))}

          <div
            style={{
              marginTop: "auto",
              paddingTop: 8,
              borderTop: "1px solid var(--border)",
              fontSize: 10.5,
              color: "var(--text-muted)",
              lineHeight: 1.5,
            }}
          >
            Python / 示波器 / 自定义模组 / MCP 均支持按路径访问：
            <br />
            <code>ctx.sysvar.get("A::S.field")</code>
          </div>
        </div>

        {/* Right Workspace */}
        <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", padding: 10, gap: 10, overflow: "hidden" }}>
          {/* Inline Create / Edit Card */}
          {draft && (
            <div className="card" style={{ borderColor: "#8cb8e8", background: "#f8fbff", maxHeight: 340, overflowY: "auto", flexShrink: 0 }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 8 }}>
                <b style={{ fontSize: 12.5, color: "#005fb8" }}>
                  {draft.oldName ? `编辑系统变量：${draft.oldName}` : "新建全局系统变量"}
                </b>
                <button className="btn btn-sm btn-ghost" onClick={() => setDraft(null)}>
                  <X size={13} />
                </button>
              </div>

              <div className="form-grid">
                <div className="field">
                  <label>所属分组 (Group)</label>
                  <input
                    className="input"
                    list="canx-sysvar-groups"
                    value={draft.group}
                    onChange={(e) => setDraft({ ...draft, group: e.target.value })}
                    placeholder="如 Vehicle / Powertrain / Test"
                  />
                  <datalist id="canx-sysvar-groups">
                    {groups.map(([g]) => (
                      <option key={g} value={g} />
                    ))}
                  </datalist>
                </div>
                <div className="field">
                  <label>变量全名 (Namespace::Name)</label>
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
                    onChange={(e) => {
                      const nextType = e.target.value as VarTypeTag;
                      setDraft({
                        ...draft,
                        vType: nextType,
                        structFields:
                          nextType === "struct" && draft.structFields.length === 0
                            ? [emptyField(1)]
                            : draft.structFields,
                      });
                    }}
                  >
                    <option value="float">float (浮点)</option>
                    <option value="int">int (整数)</option>
                    <option value="bool">bool (开关)</option>
                    <option value="string">string (字符串)</option>
                    <option value="struct">struct (结构体)</option>
                  </select>
                </div>
                <div className="field">
                  <label>说明 (Description)</label>
                  <input
                    className="input"
                    value={draft.description}
                    onChange={(e) => setDraft({ ...draft, description: e.target.value })}
                  />
                </div>

                {draft.vType !== "struct" && (
                  <>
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
                      <label>范围 [Min, Max]（可选滑块）</label>
                      <div style={{ display: "flex", gap: 4 }}>
                        <input
                          className="input"
                          type="number"
                          value={draft.minStr}
                          onChange={(e) => setDraft({ ...draft, minStr: e.target.value })}
                          placeholder="Min"
                          style={{ width: "50%" }}
                        />
                        <input
                          className="input"
                          type="number"
                          value={draft.maxStr}
                          onChange={(e) => setDraft({ ...draft, maxStr: e.target.value })}
                          placeholder="Max"
                          style={{ width: "50%" }}
                        />
                      </div>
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
                  </>
                )}
              </div>

              {/* Struct Fields Sub-Editor */}
              {draft.vType === "struct" && (
                <div style={{ marginTop: 10 }}>
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 5 }}>
                    <b style={{ fontSize: 11.5, color: "#6d28d9" }}>结构体成员字段 (Struct Fields)</b>
                    <button
                      className="btn btn-sm"
                      onClick={() =>
                        setDraft({
                          ...draft,
                          structFields: [...draft.structFields, emptyField(draft.structFields.length + 1)],
                        })
                      }
                    >
                      <Plus size={11} /> 添加字段
                    </button>
                  </div>
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>字段名</th>
                        <th>类型</th>
                        <th>初始值</th>
                        <th>当前值</th>
                        <th>Min</th>
                        <th>Max</th>
                        <th>单位</th>
                        <th style={{ width: 40 }} />
                      </tr>
                    </thead>
                    <tbody>
                      {draft.structFields.map((f, idx) => (
                        <tr key={idx}>
                          <td>
                            <input
                              className="input"
                              style={{ fontFamily: "var(--font-mono)", width: "100%" }}
                              value={f.name}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, name: e.target.value };
                                setDraft({ ...draft, structFields: next });
                              }}
                            />
                          </td>
                          <td>
                            <select
                              className="select"
                              value={f.vType}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, vType: e.target.value as ScalarTypeTag };
                                setDraft({ ...draft, structFields: next });
                              }}
                            >
                              <option value="float">float</option>
                              <option value="int">int</option>
                              <option value="bool">bool</option>
                              <option value="string">string</option>
                            </select>
                          </td>
                          <td>
                            <input
                              className="input"
                              style={{ width: 72 }}
                              value={f.initialStr}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, initialStr: e.target.value };
                                setDraft({ ...draft, structFields: next });
                              }}
                            />
                          </td>
                          <td>
                            <input
                              className="input"
                              style={{ width: 72 }}
                              value={f.valueStr}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, valueStr: e.target.value };
                                setDraft({ ...draft, structFields: next });
                              }}
                            />
                          </td>
                          <td>
                            <input
                              className="input"
                              type="number"
                              style={{ width: 62 }}
                              value={f.minStr}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, minStr: e.target.value };
                                setDraft({ ...draft, structFields: next });
                              }}
                            />
                          </td>
                          <td>
                            <input
                              className="input"
                              type="number"
                              style={{ width: 62 }}
                              value={f.maxStr}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, maxStr: e.target.value };
                                setDraft({ ...draft, structFields: next });
                              }}
                            />
                          </td>
                          <td>
                            <input
                              className="input"
                              style={{ width: 58 }}
                              value={f.unit}
                              onChange={(e) => {
                                const next = [...draft.structFields];
                                next[idx] = { ...f, unit: e.target.value };
                                setDraft({ ...draft, structFields: next });
                              }}
                            />
                          </td>
                          <td>
                            <button
                              className="btn btn-sm btn-icon btn-stop"
                              onClick={() =>
                                setDraft({
                                  ...draft,
                                  structFields: draft.structFields.filter((_, i) => i !== idx),
                                })
                              }
                            >
                              <Trash2 size={11} />
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}

              <div style={{ display: "flex", justifyContent: "flex-end", gap: 6, marginTop: 10 }}>
                <button className="btn btn-sm" onClick={() => setDraft(null)}>
                  取消
                </button>
                <button className="btn btn-primary btn-sm" onClick={saveDraft}>
                  <Check size={12} /> 保存变量
                </button>
              </div>
            </div>
          )}

          {/* Industrial Hierarchical SysVar Table (with expandable Struct children) */}
          <div className="table-wrap" style={{ flex: 1, minHeight: 0, overflow: "auto" }}>
            <table className="data-table">
              <thead>
                <tr>
                  <th style={{ width: 92 }}>分组</th>
                  <th>变量名 / 结构体成员</th>
                  <th style={{ width: 70 }}>类型</th>
                  <th>实时值 / 交互控制</th>
                  <th style={{ width: 84 }}>初始值</th>
                  <th style={{ width: 62 }}>单位</th>
                  <th>说明</th>
                  <th style={{ width: 72 }}>操作</th>
                </tr>
              </thead>
              <tbody>
                {filteredVars.map((sv) => {
                  const isStruct = sv.value.type === "struct";
                  const isExpanded = Boolean(expandedStructs[sv.name]);
                  const metaMap = new Map((sv.fields ?? []).map((f) => [f.name, f]));
                  const initStructMap =
                    sv.initial_value.type === "struct" ? sv.initial_value.value : {};

                  return (
                    <React.Fragment key={sv.name}>
                      <tr onDoubleClick={() => startEdit(sv)}>
                        <td>
                          <span className="pill pill-slate">{effectiveGroup(sv)}</span>
                        </td>
                        <td style={{ fontFamily: "var(--font-mono)", fontWeight: 600, color: isStruct ? "#6d28d9" : "#005fb8" }}>
                          <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                            {isStruct && (
                              <button
                                className="btn btn-sm btn-icon btn-ghost"
                                style={{ height: 18, minWidth: 18, padding: 0 }}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  setExpandedStructs((prev) => ({ ...prev, [sv.name]: !prev[sv.name] }));
                                }}
                              >
                                {isExpanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                              </button>
                            )}
                            <span>{sv.name}</span>
                          </div>
                        </td>
                        <td>
                          <span className={`pill ${isStruct ? "pill-purple" : "pill-slate"}`}>
                            {sv.value.type}
                          </span>
                        </td>
                        <td>
                          {isStruct ? (
                            <span
                              style={{ fontSize: 11, color: "#6d28d9", cursor: "pointer" }}
                              onClick={() =>
                                setExpandedStructs((prev) => ({ ...prev, [sv.name]: !prev[sv.name] }))
                              }
                            >
                              {valToStr(sv.value)}（点击展开编辑成员）
                            </span>
                          ) : (
                            renderScalarControl(sv.name, sv.value, sv.min, sv.max)
                          )}
                        </td>
                        <td style={{ color: "var(--text-secondary)", fontFamily: "var(--font-mono)" }}>
                          {valToStr(sv.initial_value)}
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
                              }}
                            >
                              <Trash2 size={12} />
                            </button>
                          </div>
                        </td>
                      </tr>

                      {isStruct &&
                        isExpanded &&
                        sv.value.type === "struct" &&
                        Object.entries(sv.value.value).map(([fname, fval]) => {
                          const fpath = `${sv.name}.${fname}`;
                          const fmeta = metaMap.get(fname);
                          const finit = initStructMap[fname];
                          return (
                            <tr key={fpath} style={{ background: "#fafbfe" }}>
                              <td style={{ color: "var(--text-muted)", fontSize: 10.5, textAlign: "right" }}>└─</td>
                              <td style={{ fontFamily: "var(--font-mono)", paddingLeft: 22, color: "#1e293b" }}>
                                <span style={{ color: "#94a3b8" }}>.</span>
                                <b>{fname}</b>
                              </td>
                              <td>
                                <span className="pill pill-slate">{fval.type}</span>
                              </td>
                              <td>{renderScalarControl(fpath, fval, fmeta?.min, fmeta?.max)}</td>
                              <td style={{ color: "var(--text-secondary)", fontFamily: "var(--font-mono)" }}>
                                {finit ? valToStr(finit) : "—"}
                              </td>
                              <td>{fmeta?.unit || "—"}</td>
                              <td style={{ color: "var(--text-secondary)" }}>
                                {fmeta?.description || fpath}
                              </td>
                              <td />
                            </tr>
                          );
                        })}
                    </React.Fragment>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      </div>
    </div>
  );
};
