import React, { useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  Blocks,
  CheckCircle2,
  FileCode2,
  FolderOpen,
  Search,
  X,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import type { ExternalCustomModuleCandidate } from "../../types/canx";

interface ImportCustomModuleDialogProps {
  onClose: () => void;
}

export const ImportCustomModuleDialog: React.FC<ImportCustomModuleDialogProps> = ({
  onClose,
}) => {
  const project = useCanxStore((s) => s.project);
  const projectRoot = useCanxStore((s) => s.projectRoot);
  const importCustomModule = useCanxStore((s) => s.importCustomModule);
  const pushToast = useCanxStore((s) => s.pushToast);

  const [sourcePath, setSourcePath] = useState("");
  const [candidates, setCandidates] = useState<ExternalCustomModuleCandidate[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [hasInspected, setHasInspected] = useState(false);

  const existingIds = useMemo(
    () => new Set((project?.nodes ?? []).map((n) => n.id)),
    [project?.nodes]
  );
  const existingNames = useMemo(
    () => new Set((project?.nodes ?? []).map((n) => n.name)),
    [project?.nodes]
  );

  const inspectSource = async (rawPath: string) => {
    const trimmed = rawPath.trim();
    if (!trimmed) {
      setErrorText("请先选择或输入外部 CanX 工程目录、自定义模组目录或配置文件路径。");
      setCandidates([]);
      setSelectedId(null);
      setHasInspected(false);
      return;
    }

    setInspecting(true);
    setErrorText(null);
    setHasInspected(true);
    try {
      const found = await api.inspectExternalCustomModules(trimmed);
      setCandidates(found);
      setSelectedId(found.length > 0 ? found[0].id : null);
    } catch (e) {
      setCandidates([]);
      setSelectedId(null);
      setErrorText(String(e));
    } finally {
      setInspecting(false);
    }
  };

  const browseDirectory = async () => {
    const parentGuess = projectRoot ? projectRoot.replace(/[\\/][^\\/]+$/, "") : undefined;
    const picked = await open({
      directory: true,
      multiple: false,
      title: "选择其他 CanX 工程目录或自定义模组目录",
      defaultPath: parentGuess || undefined,
    });
    if (typeof picked === "string" && picked) {
      setSourcePath(picked);
      await inspectSource(picked);
    }
  };

  const browseYamlFile = async () => {
    const parentGuess = projectRoot ? projectRoot.replace(/[\\/][^\\/]+$/, "") : undefined;
    const picked = await open({
      directory: false,
      multiple: false,
      title: "选择工程配置 (project.canx.yaml) 或模组配置 (module.yaml)",
      defaultPath: parentGuess || undefined,
      filters: [{ name: "CanX YAML (*.yaml, *.yml)", extensions: ["yaml", "yml"] }],
    });
    if (typeof picked === "string" && picked) {
      setSourcePath(picked);
      await inspectSource(picked);
    }
  };

  const selectedCandidate =
    candidates.find((c) => c.id === selectedId) ?? (candidates.length === 1 ? candidates[0] : null);

  const handleImport = async () => {
    if (!sourcePath.trim() || !selectedCandidate || importing || inspecting) return;
    setImporting(true);
    setErrorText(null);
    try {
      const res = await importCustomModule(sourcePath.trim(), selectedCandidate.id);
      const renameNotes: string[] = [];
      if (res.id_renamed) {
        renameNotes.push(`ID: ${res.original_id} → ${res.imported_node.id}`);
      }
      if (res.name_renamed) {
        renameNotes.push(`名称: ${res.original_name} → ${res.imported_node.name}`);
      }
      const msg =
        renameNotes.length > 0
          ? `已导入自定义模组「${res.imported_node.name}」（检测到冲突并自动重命名：${renameNotes.join("，")}）`
          : `已导入自定义模组「${res.imported_node.name}」(${res.imported_node.id})`;
      pushToast("success", msg);
      onClose();
    } catch (e) {
      setErrorText(String(e));
    } finally {
      setImporting(false);
    }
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
      <div
        onClick={(e) => e.stopPropagation()}
        style={{
          width: 640,
          maxWidth: "95vw",
          maxHeight: "86vh",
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
            <Blocks size={14} color="#005fb8" />
            <b style={{ fontSize: 13 }}>导入其他工程的自定义模组</b>
          </div>
          <button type="button" className="btn btn-sm btn-icon btn-ghost" onClick={onClose}>
            <X size={13} />
          </button>
        </div>

        <div
          style={{
            padding: 14,
            display: "flex",
            flexDirection: "column",
            gap: 10,
            overflow: "auto",
            flex: 1,
          }}
        >
          <div className="form-field">
            <span>源路径（支持外部 CanX 工程目录、modules/&lt;id&gt; 模组目录、project.canx.yaml 或 module.yaml）</span>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              <input
                className="input"
                style={{ flex: 1, minWidth: 220, fontFamily: "var(--font-mono)" }}
                value={sourcePath}
                onChange={(e) => setSourcePath(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    inspectSource(sourcePath);
                  }
                }}
                placeholder="例如：F:\Projects\OtherBench 或 ...\modules\my_mod"
                autoFocus
              />
              <button
                type="button"
                className="btn btn-sm"
                onClick={browseDirectory}
                disabled={inspecting || importing}
              >
                <FolderOpen size={12} /> 浏览目录...
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={browseYamlFile}
                disabled={inspecting || importing}
              >
                <FileCode2 size={12} /> 选择 YAML...
              </button>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={() => inspectSource(sourcePath)}
                disabled={inspecting || importing || !sourcePath.trim()}
              >
                <Search size={12} /> {inspecting ? "扫描中..." : "扫描模组"}
              </button>
            </div>
          </div>

          <div
            style={{
              fontSize: 11,
              color: "var(--text-secondary)",
              background: "#f5f7fa",
              border: "1px solid var(--border)",
              borderRadius: 2,
              padding: "6px 9px",
              lineHeight: 1.45,
            }}
          >
            说明：导入过程将把模组文件（<code>module.yaml</code>、<code>panel.json</code>、<code>logic.py</code>、<code>ui/</code> 等）完整复制到当前工程 <code>modules/</code> 目录作为独立模组，源工程保持只读不变。
          </div>

          {errorText && (
            <div
              style={{
                display: "flex",
                alignItems: "flex-start",
                gap: 7,
                padding: "8px 10px",
                background: "#fef2f2",
                border: "1px solid #ef4444",
                borderRadius: 2,
                color: "#991b1b",
                fontSize: 11.5,
                lineHeight: 1.4,
              }}
            >
              <AlertTriangle size={14} color="#dc2626" style={{ flexShrink: 0, marginTop: 1 }} />
              <span>{errorText}</span>
            </div>
          )}

          <div className="form-field" style={{ flex: 1, minHeight: 180 }}>
            <span>可导入的自定义模组（{candidates.length}）</span>
            {candidates.length === 0 ? (
              <div
                style={{
                  flex: 1,
                  minHeight: 160,
                  display: "flex",
                  flexDirection: "column",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 6,
                  border: "1px dashed var(--border)",
                  borderRadius: 2,
                  color: "var(--text-muted)",
                  padding: 20,
                  textAlign: "center",
                }}
              >
                <Blocks size={22} opacity={0.45} />
                <span>
                  {inspecting
                    ? "正在扫描源目录中的自定义模组..."
                    : hasInspected
                    ? "未在指定路径中发现可用的自定义模组。"
                    : "请选择外部工程目录或模组目录，然后点击「扫描模组」。"}
                </span>
              </div>
            ) : (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                  maxHeight: 280,
                  overflowY: "auto",
                  paddingRight: 2,
                }}
              >
                {candidates.map((cand) => {
                  const isSelected = selectedCandidate?.id === cand.id;
                  const idConflict = existingIds.has(cand.id);
                  const nameConflict = existingNames.has(cand.name);
                  const hasConflict = idConflict || nameConflict;

                  return (
                    <div
                      key={cand.id}
                      onClick={() => setSelectedId(cand.id)}
                      style={{
                        padding: "9px 11px",
                        border: `1.5px solid ${isSelected ? "#005fb8" : "var(--border-strong)"}`,
                        background: isSelected ? "#eef5fd" : "#fafbfd",
                        borderRadius: 2,
                        cursor: "pointer",
                        display: "flex",
                        flexDirection: "column",
                        gap: 5,
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                          flexWrap: "wrap",
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                          {isSelected && <CheckCircle2 size={14} color="#005fb8" />}
                          <b style={{ fontSize: 12.5, color: isSelected ? "#004c94" : "#161c24" }}>
                            {cand.name}
                          </b>
                          <span
                            className="pill pill-slate"
                            style={{ fontFamily: "var(--font-mono)" }}
                          >
                            {cand.id}
                          </span>
                          <span
                            className={`pill ${cand.ui_mode === "html" ? "pill-purple" : "pill-blue"}`}
                          >
                            {cand.ui_mode === "html" ? "HTML/JS 沙箱" : "Panel 面板"}
                          </span>
                          {cand.enable_python && <span className="pill pill-green">Python</span>}
                          <span className="pill pill-slate">{cand.port_count} Ports</span>
                          <span className="pill pill-slate">{cand.widget_count} Widgets</span>
                        </div>

                        {hasConflict && (
                          <span
                            className="pill pill-amber"
                            title="当前工程已存在同 ID 或同名节点，导入时将自动重命名，不会覆盖现有模组"
                            style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
                          >
                            <AlertTriangle size={11} />
                            {idConflict && nameConflict
                              ? "ID 与名称冲突（将自动重命名）"
                              : idConflict
                              ? "ID 冲突（将自动重命名）"
                              : "名称冲突（将自动重命名）"}
                          </span>
                        )}
                      </div>

                      {cand.description && (
                        <div style={{ fontSize: 11, color: "var(--text-secondary)", lineHeight: 1.4 }}>
                          {cand.description}
                        </div>
                      )}

                      <div
                        style={{
                          fontSize: 10.5,
                          color: "var(--text-muted)",
                          fontFamily: "var(--font-mono)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={cand.source_module_dir}
                      >
                        源目录: {cand.source_module_dir}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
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
            gap: 8,
          }}
        >
          <span
            style={{
              fontSize: 11,
              color: "var(--text-secondary)",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {selectedCandidate
              ? `已选定: ${selectedCandidate.name} (${selectedCandidate.id})`
              : "请选择要导入的自定义模组"}
          </span>
          <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
            <button type="button" className="btn btn-sm" onClick={onClose} disabled={importing}>
              取消
            </button>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              onClick={handleImport}
              disabled={!selectedCandidate || importing || inspecting}
            >
              {importing ? "导入中..." : "导入到当前工程"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
