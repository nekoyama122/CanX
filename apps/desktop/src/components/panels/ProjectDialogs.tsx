import React, { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderOpen, FolderPlus, SaveAll, X } from "lucide-react";
import { useCanxStore } from "../../store/useCanxStore";

const PROJECT_TEMPLATES = [
  {
    id: "single_canfd",
    title: "单路 CAN-FD 标准模板（推荐）",
    desc: "预置 CAN Channel 1 + Live CAN-FD 总线 (500k/2M) + Trace + 示波器并已连线",
  },
  {
    id: "dual_live_replay",
    title: "双路实时 + 独立回放模板",
    desc: "同时包含 Live 总线与零冲突 Isolated Replay 回放总线，适合实车对比分析",
  },
  {
    id: "copy_demo",
    title: "复制官方动力总成 Demo",
    desc: "包含完整 DBC、BMS/MCU Python ECU 节点、自动化烟雾测试与示例行车日志",
  },
  {
    id: "blank",
    title: "空白工程",
    desc: "仅创建标准目录结构（databases / nodes / tests / logs / modules）与空画布",
  },
];

interface NewProjectDialogProps {
  defaultParentDir: string;
  onClose: () => void;
}

export const NewProjectDialog: React.FC<NewProjectDialogProps> = ({
  defaultParentDir,
  onClose,
}) => {
  const createProject = useCanxStore((s) => s.createProject);
  const [name, setName] = useState("MyVehicleBench");
  const [parentDir, setParentDir] = useState(defaultParentDir);
  const [description, setDescription] = useState("");
  const [template, setTemplate] = useState("single_canfd");
  const [busy, setBusy] = useState(false);

  const browseParent = async () => {
    const picked = await open({
      directory: true,
      multiple: false,
      title: "选择新工程的存放父目录",
      defaultPath: parentDir || undefined,
    });
    if (typeof picked === "string" && picked) {
      setParentDir(picked);
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !parentDir.trim()) return;
    setBusy(true);
    const ok = await createProject(parentDir.trim(), name.trim(), description.trim(), template);
    setBusy(false);
    if (ok) onClose();
  };

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 9500,
        background: "rgba(15, 23, 42, 0.36)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
      }}
      onClick={onClose}
    >
      <form
        onSubmit={handleSubmit}
        onClick={(e) => e.stopPropagation()}
        style={{
          width: 540,
          maxWidth: "94vw",
          background: "#ffffff",
          border: "1px solid var(--border-strong)",
          borderRadius: 3,
          boxShadow: "0 12px 32px rgba(15, 23, 42, 0.22)",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <div className="panel-header" style={{ justifyContent: "space-between" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <FolderPlus size={14} color="#005fb8" />
            <b style={{ fontSize: 13 }}>新建 CanX 工程</b>
          </div>
          <button type="button" className="btn btn-sm btn-icon btn-ghost" onClick={onClose}>
            <X size={13} />
          </button>
        </div>

        <div style={{ padding: 14, display: "flex", flexDirection: "column", gap: 10 }}>
          <label className="form-field">
            <span>工程名称</span>
            <input
              className="input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="例如：EV_Powertrain_HIL"
              autoFocus
            />
          </label>

          <label className="form-field">
            <span>存放父目录（将在该目录下自动创建工程同名文件夹）</span>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="input"
                style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                value={parentDir}
                onChange={(e) => setParentDir(e.target.value)}
                placeholder="例如：F:\CanXProjects"
              />
              <button type="button" className="btn btn-sm" onClick={browseParent}>
                <FolderOpen size={12} /> 浏览...
              </button>
            </div>
          </label>

          <label className="form-field">
            <span>工程描述（可选）</span>
            <input
              className="input"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder="例如：整车动力域 CAN-FD 仿真与自动化测试台架"
            />
          </label>

          <div className="form-field">
            <span>选择工程模板</span>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6, marginTop: 2 }}>
              {PROJECT_TEMPLATES.map((t) => {
                const active = template === t.id;
                return (
                  <div
                    key={t.id}
                    onClick={() => setTemplate(t.id)}
                    style={{
                      padding: "8px 10px",
                      border: `1.5px solid ${active ? "#005fb8" : "var(--border-strong)"}`,
                      background: active ? "#eef5fd" : "#fafbfd",
                      borderRadius: 2,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ fontWeight: 700, fontSize: 11.5, color: active ? "#005fb8" : "#161c24" }}>
                      {t.title}
                    </div>
                    <div style={{ fontSize: 10.5, color: "var(--text-secondary)", marginTop: 3, lineHeight: 1.4 }}>
                      {t.desc}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>

        <div
          style={{
            padding: "8px 14px",
            background: "#edf0f5",
            borderTop: "1px solid var(--border-strong)",
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <span style={{ fontSize: 11, color: "var(--text-muted)", fontFamily: "var(--font-mono)" }}>
            {parentDir && name.trim() ? `${parentDir.replace(/[\\/]$/, "")}\\${name.trim()}` : ""}
          </span>
          <div style={{ display: "flex", gap: 6 }}>
            <button type="button" className="btn btn-sm" onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="btn btn-sm btn-primary"
              disabled={busy || !name.trim() || !parentDir.trim()}
            >
              {busy ? "创建中..." : "创建并打开工程"}
            </button>
          </div>
        </div>
      </form>
    </div>
  );
};

interface SaveAsDialogProps {
  currentName: string;
  currentRoot: string;
  onClose: () => void;
}

export const SaveAsDialog: React.FC<SaveAsDialogProps> = ({
  currentName,
  currentRoot,
  onClose,
}) => {
  const saveProjectAs = useCanxStore((s) => s.saveProjectAs);
  const parentGuess = currentRoot.replace(/[\\/][^\\/]+$/, "");
  const [newName, setNewName] = useState(`${currentName}_Copy`);
  const [parentDir, setParentDir] = useState(parentGuess);
  const [busy, setBusy] = useState(false);

  const browseParent = async () => {
    const picked = await open({
      directory: true,
      multiple: false,
      title: "选择另存为的目标父目录",
      defaultPath: parentDir || undefined,
    });
    if (typeof picked === "string" && picked) {
      setParentDir(picked);
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim() || !parentDir.trim()) return;
    const slug = newName.trim().replace(/[<>:"/\\|?*]/g, "_");
    const targetDir = `${parentDir.replace(/[\\/]$/, "")}\\${slug}`;
    setBusy(true);
    const ok = await saveProjectAs(targetDir, newName.trim());
    setBusy(false);
    if (ok) onClose();
  };

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 9500,
        background: "rgba(15, 23, 42, 0.36)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
      }}
      onClick={onClose}
    >
      <form
        onSubmit={handleSubmit}
        onClick={(e) => e.stopPropagation()}
        style={{
          width: 480,
          maxWidth: "94vw",
          background: "#ffffff",
          border: "1px solid var(--border-strong)",
          borderRadius: 3,
          boxShadow: "0 12px 32px rgba(15, 23, 42, 0.22)",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <div className="panel-header" style={{ justifyContent: "space-between" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <SaveAll size={14} color="#005fb8" />
            <b style={{ fontSize: 13 }}>工程另存为（完整拷贝脚本 / DBC / 自定义模组）</b>
          </div>
          <button type="button" className="btn btn-sm btn-icon btn-ghost" onClick={onClose}>
            <X size={13} />
          </button>
        </div>

        <div style={{ padding: 14, display: "flex", flexDirection: "column", gap: 10 }}>
          <label className="form-field">
            <span>新工程名称</span>
            <input
              className="input"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              autoFocus
            />
          </label>
          <label className="form-field">
            <span>目标父目录</span>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="input"
                style={{ flex: 1, fontFamily: "var(--font-mono)" }}
                value={parentDir}
                onChange={(e) => setParentDir(e.target.value)}
              />
              <button type="button" className="btn btn-sm" onClick={browseParent}>
                <FolderOpen size={12} /> 浏览...
              </button>
            </div>
          </label>
          <div style={{ fontSize: 11, color: "var(--text-secondary)", lineHeight: 1.5 }}>
            将把当前工程的 <code>databases/</code>、<code>nodes/</code>、<code>tests/</code>、<code>logs/</code>、<code>modules/</code> 与最新拓扑及系统变量完整复制到新目录并切换过去。
          </div>
        </div>

        <div
          style={{
            padding: "8px 14px",
            background: "#edf0f5",
            borderTop: "1px solid var(--border-strong)",
            display: "flex",
            justifyContent: "flex-end",
            gap: 6,
          }}
        >
          <button type="button" className="btn btn-sm" onClick={onClose}>
            取消
          </button>
          <button
            type="submit"
            className="btn btn-sm btn-primary"
            disabled={busy || !newName.trim() || !parentDir.trim()}
          >
            {busy ? "复制保存中..." : "确定另存为"}
          </button>
        </div>
      </form>
    </div>
  );
};
