import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  Check,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  ExternalLink,
  FileCode2,
  FileJson,
  FileText,
  Folder,
  FolderOpen,
  FolderSearch,
  HelpCircle,
  History,
  Loader2,
  Pause,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Settings,
  Square,
  SquareCheckBig,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import { useModuleUiState } from "../../utils/useModuleUiState";
import { matchesWildcardTargets } from "../../utils/wildcardSearch";
import type {
  ReportBlock,
  SavedReportEntry,
  ScriptNodeConfig,
  TestCaseRuntime,
  TestCaseVerdict,
  TestReportConfig,
  TestRunSnapshot,
  TestSuiteDiscovery,
  TestTreeNode,
  TopologyNode,
} from "../../types/canx";

const DEFAULT_REPORT_CONFIG: TestReportConfig = {
  theme: "industrial_classic",
  language: "en",
  report_title: null,
  logo_path: null,
  header_text: null,
  footer_text: null,
  custom_css_path: null,
  custom_template_path: null,
  include_environment_info: true,
  embed_images: true,
  auto_capture_trace_on_fail: true,
  auto_capture_trace_count: 20,
  auto_save_enabled: false,
  auto_save_dir: null,
  auto_save_formats: ["html"],
  default_sut_info: [],
  default_engineer_info: [],
  default_setup_info: [],
};

function normalizeReportTheme(
  theme: TestReportConfig["theme"] | undefined | null
): "industrial_classic" | "industrial_compact" | "modern_light" {
  if (theme === "canoe_compact" || theme === "industrial_compact") {
    return "industrial_compact";
  }
  if (theme === "modern_light") {
    return "modern_light";
  }
  return "industrial_classic";
}

function renderReportBlockPreview(block: ReportBlock): React.ReactNode {
  switch (block.kind) {
    case "table":
      return (
        <div className="tm-blk-card">
          <div className="tm-blk-title">{block.title}</div>
          <div className="tm-blk-scroll">
            <table className="tm-blk-table">
              <thead>
                <tr>
                  {block.headers.map((h, i) => (
                    <th key={i}>{h}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.slice(0, 12).map((row, ri) => (
                  <tr key={ri}>
                    {row.map((cell, ci) => {
                      const st = block.cell_styles?.[`${ri},${ci}`];
                      return (
                        <td key={ci} className={st ? `tm-cell-${st}` : undefined}>
                          {cell}
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
            {block.rows.length > 12 && (
              <div className="tm-blk-more">… 还有 {block.rows.length - 12} 行（导出报告查看全部）</div>
            )}
          </div>
        </div>
      );
    case "kv_table":
      return (
        <div className="tm-blk-card">
          <div className="tm-blk-title">{block.title}</div>
          <table className="tm-blk-table">
            <tbody>
              {block.items.map((kv, i) => (
                <tr key={i}>
                  <th style={{ width: "36%" }}>{kv.key}</th>
                  <td className="tm-mono">{kv.value}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "check_table":
      return (
        <div className="tm-blk-card">
          <div className="tm-blk-title">{block.title}</div>
          <table className="tm-blk-table">
            <thead>
              <tr>
                <th>Parameter</th>
                <th>Expected</th>
                <th>Actual</th>
                <th>Result</th>
              </tr>
            </thead>
            <tbody>
              {block.rows.map((r, i) => (
                <tr key={i}>
                  <td>{r.name}</td>
                  <td className="tm-mono">
                    {r.expected} {r.unit ?? ""}
                  </td>
                  <td className="tm-mono">
                    {r.actual} {r.unit ?? ""}
                  </td>
                  <td>
                    <span className={`tm-lvl-badge tm-lvl-${r.verdict.toLowerCase()}`}>
                      {r.verdict.toUpperCase()}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "image":
      return (
        <div className="tm-blk-card">
          {block.data_uri ? (
            <img
              src={block.data_uri}
              alt={block.caption}
              className="tm-blk-img"
            />
          ) : (
            <span className="tm-blk-chip">🖼 {block.caption || block.path || "Image"}</span>
          )}
          {block.caption && block.data_uri && (
            <div className="tm-blk-more">{block.caption}</div>
          )}
        </div>
      );
    case "chart": {
      const ptCount = block.series.reduce((sum, s) => sum + s.points.length, 0);
      return (
        <div className="tm-blk-chip">
          📈 <strong>{block.title}</strong> — {block.series.length} 条曲线 / {ptCount} 采样点（导出 HTML 查看矢量波形）
        </div>
      );
    }
    case "trace_snippet":
      return (
        <details className="tm-blk-card">
          <summary className="tm-blk-title" style={{ cursor: "pointer" }}>
            {block.title} ({block.frames.length} frames)
          </summary>
          <div className="tm-blk-scroll">
            <table className="tm-blk-table">
              <thead>
                <tr>
                  <th>Time</th>
                  <th>Bus</th>
                  <th>ID</th>
                  <th>Data</th>
                  <th>Message / Signals</th>
                </tr>
              </thead>
              <tbody>
                {block.frames.slice(0, 20).map((f, i) => (
                  <tr key={i}>
                    <td className="tm-mono">{f.timestamp_sec.toFixed(3)}s</td>
                    <td>{f.bus_id}</td>
                    <td className="tm-mono">0x{f.id.toString(16).toUpperCase()}</td>
                    <td className="tm-mono">{f.data_hex}</td>
                    <td>
                      {f.message_name ? <strong>{f.message_name} </strong> : null}
                      {f.signals_summary}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </details>
      );
    case "hex_dump":
      return (
        <div className="tm-blk-chip tm-mono">
          HEX: {block.title} ({block.data.length} bytes) {block.annotation ? `— ${block.annotation}` : ""}
        </div>
      );
    case "code":
      return (
        <div className="tm-blk-card">
          <div className="tm-blk-title">
            {block.title} ({block.lang || "text"})
          </div>
          <pre className="tm-obs-detail" style={{ margin: 0, border: 0 }}>
            {block.content}
          </pre>
        </div>
      );
    case "comment":
      return <div className="tm-blk-comment">{block.text}</div>;
    case "external_ref":
      return (
        <div className="tm-blk-chip">
          🔗 <strong>{block.title}</strong> ({block.url})
        </div>
      );
    case "html":
      return (
        <div className="tm-blk-chip">
          🧩 HTML Block: {block.title || "Custom Fragment"}（导出报告查看渲染效果）
        </div>
      );
    default:
      return null;
  }
}

interface Props {
  nodeId?: string;
}

type ActiveTab = "cases" | "observer";

interface ContextMenuState {
  x: number;
  y: number;
  node: TestTreeNode;
  isRoot?: boolean;
}

function collectCaseIds(nodes: TestTreeNode[]): string[] {
  const ids: string[] = [];
  for (const n of nodes) {
    if (n.kind === "case") {
      ids.push(n.id);
    } else if (n.children?.length) {
      ids.push(...collectCaseIds(n.children));
    }
  }
  return ids;
}

function collectGroupIds(nodes: TestTreeNode[]): string[] {
  const ids: string[] = [];
  for (const n of nodes) {
    if (n.kind === "group") {
      ids.push(n.id);
      if (n.children?.length) {
        ids.push(...collectGroupIds(n.children));
      }
    }
  }
  return ids;
}

function formatRuntimeSec(ms: number | undefined): string {
  const val = Math.max(0, ms ?? 0) / 1000;
  return `${val.toFixed(3)} s`;
}

function formatClock(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function formatTimestamp(ms: number): string {
  const d = new Date(ms);
  return (
    `${String(d.getHours()).padStart(2, "0")}:` +
    `${String(d.getMinutes()).padStart(2, "0")}:` +
    `${String(d.getSeconds()).padStart(2, "0")}.` +
    `${String(d.getMilliseconds()).padStart(3, "0")}`
  );
}

interface RollupStats {
  verdict: TestCaseVerdict;
  failedCount: number;
  passedCount: number;
  runningCount: number;
  abortedCount: number;
  executedCount: number;
  runtimeMs: number;
}

function computeRollup(
  caseIds: string[],
  casesMap: Record<string, TestCaseRuntime> | undefined,
  nowMs: number
): RollupStats {
  let failedCount = 0;
  let passedCount = 0;
  let runningCount = 0;
  let abortedCount = 0;
  let executedCount = 0;
  let runtimeMs = 0;

  for (const cid of caseIds) {
    const rt = casesMap?.[cid];
    if (!rt) continue;
    if (rt.verdict === "running") {
      runningCount += 1;
      if (rt.started_at_ms) {
        runtimeMs += Math.max(0, nowMs - rt.started_at_ms);
      }
    } else if (rt.verdict === "failed") {
      failedCount += 1;
      executedCount += 1;
      runtimeMs += rt.runtime_ms;
    } else if (rt.verdict === "passed") {
      passedCount += 1;
      executedCount += 1;
      runtimeMs += rt.runtime_ms;
    } else if (rt.verdict === "aborted") {
      abortedCount += 1;
      executedCount += 1;
      runtimeMs += rt.runtime_ms;
    } else if (rt.verdict === "skipped") {
      executedCount += 1;
    }
  }

  let verdict: TestCaseVerdict = "not_run";
  if (runningCount > 0) verdict = "running";
  else if (failedCount > 0) verdict = "failed";
  else if (abortedCount > 0) verdict = "aborted";
  else if (passedCount > 0) verdict = "passed";

  return {
    verdict,
    failedCount,
    passedCount,
    runningCount,
    abortedCount,
    executedCount,
    runtimeMs,
  };
}

const TriCheckbox: React.FC<{
  checked: boolean;
  indeterminate?: boolean;
  disabled?: boolean;
  onChange: () => void;
}> = ({ checked, indeterminate, disabled, onChange }) => {
  const ref = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (ref.current) {
      ref.current.indeterminate = Boolean(indeterminate && !checked);
    }
  }, [indeterminate, checked]);
  return (
    <input
      ref={ref}
      type="checkbox"
      className="tm-checkbox"
      checked={checked}
      disabled={disabled}
      onChange={(e) => {
        e.stopPropagation();
        onChange();
      }}
      onClick={(e) => e.stopPropagation()}
    />
  );
};

const VerdictGlyph: React.FC<{ verdict: TestCaseVerdict; failedCount?: number }> = ({
  verdict,
  failedCount,
}) => {
  switch (verdict) {
    case "passed":
      return (
        <span className="tm-verdict tm-verdict-pass" title="Passed">
          <Check size={14} strokeWidth={3} />
        </span>
      );
    case "failed":
      return (
        <span className="tm-verdict tm-verdict-fail" title="Failed">
          <X size={14} strokeWidth={3} />
          {failedCount !== undefined && failedCount > 0 && (
            <span className="tm-fail-cnt">({failedCount})</span>
          )}
        </span>
      );
    case "running":
      return (
        <span className="tm-verdict tm-verdict-run" title="Running">
          <Loader2 size={13} className="tm-spin" />
        </span>
      );
    case "aborted":
      return (
        <span className="tm-verdict tm-verdict-abort" title="Aborted / Stopped">
          <AlertTriangle size={13} />
        </span>
      );
    case "skipped":
      return (
        <span className="tm-verdict tm-verdict-skip" title="Skipped">
          –
        </span>
      );
    default:
      return (
        <span className="tm-verdict tm-verdict-none" title="Not executed">
          <HelpCircle size={13} strokeWidth={2.5} />
        </span>
      );
  }
};

interface TestModuleUiState {
  activeTab: ActiveTab;
  collapsedIds: Record<string, boolean>;
  selectedRowId: string | null;
  obsCaseFilter: string;
  obsLevelFilter: string;
  obsSearch: string;
  obsAutoScroll: boolean;
}

const DEFAULT_TEST_MODULE_UI_STATE: TestModuleUiState = {
  activeTab: "cases",
  collapsedIds: {},
  selectedRowId: "__root__",
  obsCaseFilter: "__all__",
  obsLevelFilter: "all",
  obsSearch: "",
  obsAutoScroll: true,
};

export const TestModulePanel: React.FC<Props> = ({ nodeId }) => {
  const project = useCanxStore((s) => s.project);
  const measurementState = useCanxStore((s) => s.measurementState);
  const upsertNode = useCanxStore((s) => s.upsertNode);
  const pushToast = useCanxStore((s) => s.pushToast);
  const isSimRunning = measurementState === "running";

  const node = useMemo(() => {
    if (!project || !nodeId) return null;
    const found = project.nodes.find((n) => n.id === nodeId);
    return found && found.kind === "automation_script" ? found : null;
  }, [project, nodeId]);

  const isDisabled = node?.config.enabled === false;
  const uiKey = node ? `panel::${node.id}` : nodeId ? `panel::${nodeId}` : "";
  const [uiState, setUiState] = useModuleUiState<TestModuleUiState>(
    uiKey,
    DEFAULT_TEST_MODULE_UI_STATE
  );

  const {
    activeTab,
    collapsedIds,
    selectedRowId,
    obsCaseFilter,
    obsLevelFilter,
    obsSearch,
    obsAutoScroll,
  } = uiState;

  const setUiField = useCallback(
    <K extends keyof TestModuleUiState>(
      field: K,
      valOrFn: TestModuleUiState[K] | ((prev: TestModuleUiState[K]) => TestModuleUiState[K])
    ) => {
      setUiState((prev) => {
        const nextVal =
          typeof valOrFn === "function"
            ? (valOrFn as (p: TestModuleUiState[K]) => TestModuleUiState[K])(prev[field])
            : valOrFn;
        if (Object.is(prev[field], nextVal)) return prev;
        return { ...prev, [field]: nextVal };
      });
    },
    [setUiState]
  );

  const setActiveTab = useCallback((v: ActiveTab) => setUiField("activeTab", v), [setUiField]);
  const setCollapsedIds = useCallback(
    (v: Record<string, boolean> | ((p: Record<string, boolean>) => Record<string, boolean>)) =>
      setUiField("collapsedIds", v),
    [setUiField]
  );
  const setSelectedRowId = useCallback((v: string | null) => setUiField("selectedRowId", v), [setUiField]);
  const setObsCaseFilter = useCallback((v: string) => setUiField("obsCaseFilter", v), [setUiField]);
  const setObsLevelFilter = useCallback((v: string) => setUiField("obsLevelFilter", v), [setUiField]);
  const setObsSearch = useCallback((v: string) => setUiField("obsSearch", v), [setUiField]);
  const setObsAutoScroll = useCallback((v: boolean) => setUiField("obsAutoScroll", v), [setUiField]);

  const connectedBuses = useMemo(() => {
    if (!project || !nodeId) return [] as string[];
    const busNames: string[] = [];
    for (const e of project.edges) {
      const peerId = e.source === nodeId ? e.target : e.target === nodeId ? e.source : null;
      if (!peerId) continue;
      const peer = project.nodes.find((n) => n.id === peerId);
      if (peer && peer.kind === "can_bus") busNames.push(peer.name);
    }
    return busNames;
  }, [project, nodeId]);

  const [discovery, setDiscovery] = useState<TestSuiteDiscovery | null>(null);
  const [discovering, setDiscovering] = useState(false);
  const [snapshot, setSnapshot] = useState<TestRunSnapshot | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const [ctxMenuPos, setCtxMenuPos] = useState<{ left: number; top: number } | null>(null);
  const ctxMenuRef = useRef<HTMLDivElement | null>(null);
  const [reportCfgOpen, setReportCfgOpen] = useState(false);
  const [reportDraft, setReportDraft] = useState<TestReportConfig>(DEFAULT_REPORT_CONFIG);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [savedReports, setSavedReports] = useState<SavedReportEntry[]>([]);

  // Observer lightweight virtualization state (>200 steps)
  const obsEndRef = useRef<HTMLDivElement | null>(null);
  const obsWrapRef = useRef<HTMLDivElement | null>(null);
  const obsScrollRafRef = useRef<number | null>(null);
  const [obsScrollTop, setObsScrollTop] = useState(0);
  const [obsViewportH, setObsViewportH] = useState(420);

  const scriptPath = node?.config.script_path ?? "";
  const disabledSet = useMemo(
    () => new Set(node?.config.disabled_case_ids ?? []),
    [node?.config.disabled_case_ids]
  );
  const stopOnFail = Boolean(node?.config.stop_on_fail);

  const refreshDiscovery = useCallback(async () => {
    if (!nodeId) return;
    setDiscovering(true);
    try {
      const res = await api.discoverTestSuite(nodeId);
      setDiscovery(res);
    } catch (e) {
      pushToast("error", `发现测试用例失败: ${e}`);
    } finally {
      setDiscovering(false);
    }
  }, [nodeId, pushToast]);

  // Initial discovery + snapshot load when nodeId or script_path changes
  useEffect(() => {
    if (!nodeId) return;
    refreshDiscovery();
    api
      .getTestRunSnapshot(nodeId)
      .then((snap) => {
        if (snap) setSnapshot(snap);
      })
      .catch(() => {});
  }, [nodeId, scriptPath, refreshDiscovery]);

  // Subscribe to real-time test run updates from Rust engine
  useEffect(() => {
    if (!nodeId) return;
    let unlisten: (() => void) | undefined;
    listen<TestRunSnapshot>("test-run-updated", (ev) => {
      if (ev.payload.node_id === nodeId) {
        setSnapshot(ev.payload);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [nodeId]);

  const isRunning = snapshot?.status === "running";
  const isPaused = snapshot?.status === "paused";
  const isBusy = isRunning || isPaused;

  // Live timer tick while suite is executing
  useEffect(() => {
    if (!isRunning) return;
    const timer = setInterval(() => setNowMs(Date.now()), 200);
    return () => clearInterval(timer);
  }, [isRunning]);

  // Auto-scroll Test Observer
  useEffect(() => {
    if (activeTab === "observer" && obsAutoScroll) {
      obsEndRef.current?.scrollIntoView({ block: "end" });
    }
  }, [activeTab, obsAutoScroll, snapshot?.steps.length]);

  // Close context menu on global click & clamp inside viewport bounds
  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("contextmenu", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("contextmenu", close);
    };
  }, [ctxMenu]);

  useLayoutEffect(() => {
    if (!ctxMenu) {
      setCtxMenuPos(null);
      return;
    }
    const el = ctxMenuRef.current;
    const w = el?.offsetWidth || 195;
    const h = el?.offsetHeight || 100;
    const left = Math.max(8, Math.min(ctxMenu.x, window.innerWidth - w - 8));
    const top = Math.max(8, Math.min(ctxMenu.y, window.innerHeight - h - 8));
    setCtxMenuPos({ left, top });
  }, [ctxMenu]);

  useEffect(() => {
    if (activeTab !== "observer") return;
    const el = obsWrapRef.current;
    if (!el) return;
    const syncH = () => {
      const h = Math.max(160, el.clientHeight);
      setObsViewportH((prev) => (prev === h ? prev : h));
    };
    syncH();
    const ro = new ResizeObserver(syncH);
    ro.observe(el);
    return () => {
      ro.disconnect();
      if (obsScrollRafRef.current !== null) {
        cancelAnimationFrame(obsScrollRafRef.current);
        obsScrollRafRef.current = null;
      }
    };
  }, [activeTab]);

  const allCaseIds = useMemo(
    () => (discovery ? collectCaseIds(discovery.tree) : []),
    [discovery]
  );

  const checkedCaseIds = useMemo(
    () => allCaseIds.filter((id) => !disabledSet.has(id)),
    [allCaseIds, disabledSet]
  );

  const persistScriptConfig = useCallback(
    async (patch: Partial<ScriptNodeConfig>) => {
      if (!node) return;
      const updated: TopologyNode = {
        ...node,
        config: {
          ...node.config,
          ...patch,
        },
      };
      await upsertNode(updated);
    },
    [node, upsertNode]
  );

  const setCasesChecked = useCallback(
    async (targetIds: string[], checked: boolean) => {
      const next = new Set(disabledSet);
      for (const id of targetIds) {
        if (checked) next.delete(id);
        else next.add(id);
      }
      await persistScriptConfig({ disabled_case_ids: Array.from(next) });
    },
    [disabledSet, persistScriptConfig]
  );

  const selectOnlyCases = useCallback(
    async (targetIds: string[]) => {
      const keep = new Set(targetIds);
      const nextDisabled = allCaseIds.filter((id) => !keep.has(id));
      await persistScriptConfig({ disabled_case_ids: nextDisabled });
    },
    [allCaseIds, persistScriptConfig]
  );

  const handleSelectFailed = useCallback(async () => {
    const failedIds = allCaseIds.filter(
      (id) => snapshot?.cases?.[id]?.verdict === "failed"
    );
    if (failedIds.length === 0) {
      pushToast("info", "当前没有失败的用例");
      return;
    }
    await selectOnlyCases(failedIds);
    pushToast("info", `已仅勾选 ${failedIds.length} 条失败用例`);
  }, [allCaseIds, snapshot, selectOnlyCases, pushToast]);

  const handleRunCases = useCallback(
    async (caseIdsToRun: string[]) => {
      if (!nodeId) return;
      if (isDisabled) {
        pushToast("error", "模组已停用 — 请先在主画布启用后再运行测试");
        return;
      }
      if (!isSimRunning) {
        pushToast("error", "仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试");
        return;
      }
      if (caseIdsToRun.length === 0) {
        pushToast("error", "请至少勾选一条测试用例再运行");
        return;
      }
      try {
        await api.startAutomationSuite(nodeId, caseIdsToRun, stopOnFail);
      } catch (e) {
        pushToast("error", String(e));
      }
    },
    [nodeId, isDisabled, isSimRunning, stopOnFail, pushToast]
  );

  const handlePlayOrResume = useCallback(async () => {
    if (!nodeId) return;
    if (isDisabled) {
      pushToast("error", "模组已停用 — 请先在主画布启用后再运行测试");
      return;
    }
    if (!isSimRunning) {
      pushToast("error", "仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试");
      return;
    }
    if (isPaused) {
      try {
        await api.resumeAutomation(nodeId);
      } catch (e) {
        pushToast("error", String(e));
      }
      return;
    }
    // Re-discover latest script structure before starting so UI tree stays in sync with hot-reloaded Python
    await refreshDiscovery();
    await handleRunCases(checkedCaseIds);
  }, [nodeId, isSimRunning, isPaused, refreshDiscovery, handleRunCases, checkedCaseIds, pushToast]);

  const handlePause = useCallback(async () => {
    if (!nodeId || !isRunning) return;
    try {
      await api.pauseAutomation(nodeId);
      pushToast("info", "将在当前用例完成后暂停执行");
    } catch (e) {
      pushToast("error", String(e));
    }
  }, [nodeId, isRunning, pushToast]);

  const handleStop = useCallback(async () => {
    if (!nodeId || !isBusy) return;
    try {
      await api.stopAutomation(nodeId);
      pushToast("info", "已请求停止测试执行");
    } catch (e) {
      pushToast("error", String(e));
    }
  }, [nodeId, isBusy, pushToast]);

  const handleReset = useCallback(async () => {
    if (!nodeId || isBusy) return;
    try {
      const fresh = await api.resetTestRun(nodeId);
      setSnapshot(fresh);
    } catch (e) {
      pushToast("error", String(e));
    }
  }, [nodeId, isBusy, pushToast]);

  const handleOpenInIde = useCallback(async () => {
    if (!scriptPath) return;
    try {
      const msg = await api.openInIde(scriptPath);
      pushToast("success", msg);
    } catch (e) {
      pushToast("error", String(e));
    }
  }, [scriptPath, pushToast]);

  const handleBrowseScript = useCallback(async () => {
    if (!node) return;
    try {
      const picked = await openDialog({
        title: "选择主测试脚本 (.py)",
        multiple: false,
        filters: [{ name: "Python Test Suite", extensions: ["py"] }],
      });
      if (!picked || Array.isArray(picked)) return;
      const relPath = await api.importProjectAsset(picked, "test", true);
      await persistScriptConfig({
        script_path: relPath,
        disabled_case_ids: [],
      });
      pushToast("success", `已切换主测试脚本: ${relPath}`);
    } catch (e) {
      pushToast("error", `切换脚本失败: ${e}`);
    }
  }, [node, persistScriptConfig, pushToast]);

  const openReportSettings = useCallback(() => {
    const cur = node?.config.report_config;
    setReportDraft({
      ...DEFAULT_REPORT_CONFIG,
      ...(cur ?? {}),
      theme: normalizeReportTheme(cur?.theme),
      auto_save_formats: cur?.auto_save_formats?.length ? [...cur.auto_save_formats] : ["html"],
      default_sut_info: cur?.default_sut_info ? cur.default_sut_info.map((p) => [p[0], p[1]]) : [],
      default_engineer_info: cur?.default_engineer_info
        ? cur.default_engineer_info.map((p) => [p[0], p[1]])
        : [],
      default_setup_info: cur?.default_setup_info
        ? cur.default_setup_info.map((p) => [p[0], p[1]])
        : [],
    });
    setReportCfgOpen(true);
  }, [node?.config.report_config]);

  const saveReportSettings = useCallback(async () => {
    try {
      await persistScriptConfig({ report_config: reportDraft });
      setReportCfgOpen(false);
      pushToast("success", "报告配置已保存");
    } catch (e) {
      pushToast("error", `保存报告配置失败: ${e}`);
    }
  }, [persistScriptConfig, reportDraft, pushToast]);

  const refreshSavedReports = useCallback(async () => {
    if (!nodeId) return;
    try {
      const list = await api.listTestReports(nodeId);
      setSavedReports(list);
    } catch (e) {
      pushToast("error", `读取历史报告失败: ${e}`);
    }
  }, [nodeId, pushToast]);

  const handleExportReport = useCallback(
    async (format: "html" | "json" | "junit_xml") => {
      if (!nodeId || !snapshot) {
        pushToast("info", "暂无执行结果可导出，请先运行测试");
        return;
      }
      try {
        const defaultExt = format === "html" ? "html" : format === "junit_xml" ? "xml" : "json";
        const safeName = (discovery?.suite_name || node?.name || "test_report").replace(
          /[^0-9A-Za-z_-]+/g,
          "_"
        );
        const title =
          format === "html"
            ? "导出工业风格 HTML 测试报告"
            : format === "junit_xml"
            ? "导出 JUnit XML 测试报告"
            : "导出 JSON 测试结果";
        const target = await saveDialog({
          title,
          defaultPath: `${safeName}_report.${defaultExt}`,
          filters: [
            {
              name:
                format === "html"
                  ? "HTML Test Report"
                  : format === "junit_xml"
                  ? "JUnit XML Report"
                  : "JSON Report",
              extensions: [defaultExt],
            },
          ],
        });
        if (!target) return;
        const written = await api.exportTestReport(nodeId, format, target);
        pushToast("success", `报告已导出: ${written}`);
        if (format === "html") {
          try {
            await api.openReportInBrowser(written);
          } catch {
            // Non-fatal if browser open fails
          }
        }
      } catch (e) {
        pushToast("error", `导出失败: ${e}`);
      }
    },
    [nodeId, snapshot, discovery, node, pushToast]
  );

  const pickReportAsset = useCallback(
    async (field: "logo_path" | "custom_css_path" | "custom_template_path", title: string, exts: string[]) => {
      const picked = await openDialog({
        title,
        multiple: false,
        filters: [{ name: title, extensions: exts }],
      });
      if (!picked || Array.isArray(picked)) return;
      setReportDraft((prev) => ({ ...prev, [field]: picked }));
    },
    []
  );

  const toggleExpandAll = useCallback(
    (collapse: boolean) => {
      if (!discovery) return;
      if (!collapse) {
        setCollapsedIds({});
      } else {
        const next: Record<string, boolean> = {};
        for (const gid of collectGroupIds(discovery.tree)) {
          next[gid] = true;
        }
        setCollapsedIds(next);
      }
    },
    [discovery]
  );

  const rootRollup = useMemo(
    () => computeRollup(allCaseIds, snapshot?.cases, nowMs),
    [allCaseIds, snapshot?.cases, nowMs]
  );

  const liveElapsedMs = useMemo(() => {
    if (!snapshot) return 0;
    if (snapshot.status === "running" && snapshot.started_at_ms) {
      return Math.max(snapshot.elapsed_ms, nowMs - snapshot.started_at_ms);
    }
    return snapshot.elapsed_ms;
  }, [snapshot, nowMs]);

  const totalToShow =
    snapshot && snapshot.total_selected > 0
      ? snapshot.total_selected
      : checkedCaseIds.length;
  const executedCount = snapshot?.executed_count ?? 0;
  const progressPct =
    totalToShow > 0 ? Math.min(100, Math.round((executedCount / totalToShow) * 100)) : 0;

  // Distinct cases present in observer steps (plus discovered cases)
  const observerCaseOptions = useMemo(() => {
    const map = new Map<string, string>();
    const walk = (nodes: TestTreeNode[]) => {
      for (const n of nodes) {
        if (n.kind === "case") map.set(n.id, n.name);
        else walk(n.children);
      }
    };
    if (discovery) walk(discovery.tree);
    for (const st of snapshot?.steps ?? []) {
      if (st.case_id && !map.has(st.case_id)) {
        map.set(st.case_id, st.case_name || st.case_id);
      }
    }
    return Array.from(map.entries());
  }, [discovery, snapshot?.steps]);

  const filteredSteps = useMemo(() => {
    const steps = snapshot?.steps ?? [];
    const q = obsSearch.trim();
    return steps.filter((s) => {
      if (obsCaseFilter !== "__all__" && s.case_id !== obsCaseFilter) return false;
      if (obsLevelFilter !== "all") {
        if (obsLevelFilter === "fail") {
          if (s.level !== "fail" && s.level !== "error") return false;
        } else if (s.level !== obsLevelFilter) {
          return false;
        }
      }
      if (q) {
        if (!matchesWildcardTargets([s.case_name, s.message, s.detail ?? "", s.level], q)) {
          return false;
        }
      }
      return true;
    });
  }, [snapshot?.steps, obsCaseFilter, obsLevelFilter, obsSearch]);

  const useObsVirtual = filteredSteps.length > 200;
  const obsOffsets = useMemo(() => {
    if (!useObsVirtual) return null;
    const arr = new Int32Array(filteredSteps.length + 1);
    let acc = 0;
    for (let i = 0; i < filteredSteps.length; i++) {
      arr[i] = acc;
      const st = filteredSteps[i];
      let est = st.detail ? Math.min(220, 42 + st.detail.split("\n").length * 16) : 26;
      if (st.block) {
        if (st.block.kind === "table" || st.block.kind === "check_table") {
          est += Math.min(260, 36 + st.block.rows.length * 22);
        } else if (st.block.kind === "kv_table") {
          est += Math.min(220, 32 + st.block.items.length * 22);
        } else if (st.block.kind === "image") {
          est += st.block.data_uri ? 120 : 28;
        } else {
          est += 42;
        }
      }
      acc += est;
    }
    arr[filteredSteps.length] = acc;
    return arr;
  }, [useObsVirtual, filteredSteps]);

  const obsVirtWindow = useMemo(() => {
    if (!useObsVirtual || !obsOffsets) {
      return { start: 0, end: filteredSteps.length, topPad: 0, bottomPad: 0 };
    }
    const n = filteredSteps.length;
    const findIdx = (targetY: number) => {
      let lo = 0;
      let hi = n;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (obsOffsets[mid + 1] <= targetY) lo = mid + 1;
        else hi = mid;
      }
      return lo;
    };
    const overscan = 14;
    const start = Math.max(0, findIdx(obsScrollTop) - overscan);
    const end = Math.min(n, findIdx(obsScrollTop + obsViewportH) + 1 + overscan);
    return {
      start,
      end,
      topPad: obsOffsets[start],
      bottomPad: Math.max(0, obsOffsets[n] - obsOffsets[end]),
    };
  }, [useObsVirtual, obsOffsets, filteredSteps.length, obsScrollTop, obsViewportH]);

  const visibleObsSteps = useObsVirtual
    ? filteredSteps.slice(obsVirtWindow.start, obsVirtWindow.end)
    : filteredSteps;

  const jumpToObserver = useCallback((caseId: string) => {
    setObsCaseFilter(caseId);
    setActiveTab("observer");
  }, []);

  const renderTreeRows = (nodes: TestTreeNode[], depth: number): React.ReactNode[] => {
    const rows: React.ReactNode[] = [];
    for (const item of nodes) {
      if (item.kind === "group") {
        const groupCases = collectCaseIds(item.children);
        const checkedInGroup = groupCases.filter((id) => !disabledSet.has(id)).length;
        const allChecked = groupCases.length > 0 && checkedInGroup === groupCases.length;
        const someChecked = checkedInGroup > 0 && checkedInGroup < groupCases.length;
        const collapsed = Boolean(collapsedIds[item.id]);
        const rollup = computeRollup(groupCases, snapshot?.cases, nowMs);

        rows.push(
          <div
            key={item.id}
            className={`tm-row tm-row-group ${selectedRowId === item.id ? "selected" : ""}`}
            onClick={() => setSelectedRowId(item.id)}
            onContextMenu={(e) => {
              e.preventDefault();
              setSelectedRowId(item.id);
              setCtxMenu({ x: e.clientX, y: e.clientY, node: item });
            }}
          >
            <div className="tm-cell-name" style={{ paddingLeft: depth * 18 + 6 }}>
              <button
                className="tm-exp-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  setCollapsedIds((prev) => ({ ...prev, [item.id]: !prev[item.id] }));
                }}
                title={collapsed ? "展开分组" : "折叠分组"}
              >
                {collapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
              </button>
              <TriCheckbox
                checked={allChecked}
                indeterminate={someChecked}
                disabled={isBusy || groupCases.length === 0}
                onChange={() => setCasesChecked(groupCases, !allChecked)}
              />
              {collapsed ? (
                <Folder size={14} className="tm-ico-folder" />
              ) : (
                <FolderOpen size={14} className="tm-ico-folder" />
              )}
              <span className="tm-name-text tm-group-label" title={item.description || item.name}>
                {item.name}
              </span>
              <span className="tm-count-tag">
                {checkedInGroup}/{groupCases.length}
              </span>
              {!isBusy && groupCases.length > 0 && (
                <button
                  className="tm-inline-run"
                  disabled={!isSimRunning}
                  title={isSimRunning ? "仅运行此分组下已勾选的用例" : "仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试"}
                  onClick={(e) => {
                    e.stopPropagation();
                    const toRun = groupCases.filter((id) => !disabledSet.has(id));
                    handleRunCases(toRun.length > 0 ? toRun : groupCases);
                  }}
                >
                  <Play size={10} />
                </button>
              )}
            </div>
            <div className="tm-cell-verdict">
              <VerdictGlyph verdict={rollup.verdict} failedCount={rollup.failedCount} />
            </div>
            <div className="tm-cell-runtime">
              {rollup.executedCount > 0 || rollup.runningCount > 0
                ? formatRuntimeSec(rollup.runtimeMs)
                : ""}
            </div>
          </div>
        );

        if (!collapsed) {
          rows.push(...renderTreeRows(item.children, depth + 1));
        }
      } else {
        const checked = !disabledSet.has(item.id);
        const rt = snapshot?.cases?.[item.id];
        const verdict: TestCaseVerdict = rt?.verdict ?? "not_run";
        const isCurrent = snapshot?.current_case_id === item.id;
        const caseRuntimeMs =
          verdict === "running" && rt?.started_at_ms
            ? Math.max(0, nowMs - rt.started_at_ms)
            : rt?.runtime_ms;

        rows.push(
          <div
            key={item.id}
            className={`tm-row tm-row-case ${selectedRowId === item.id ? "selected" : ""} ${
              isCurrent ? "running-now" : ""
            } ${verdict === "failed" ? "row-failed" : ""}`}
            onClick={() => setSelectedRowId(item.id)}
            onDoubleClick={() => jumpToObserver(item.id)}
            onContextMenu={(e) => {
              e.preventDefault();
              setSelectedRowId(item.id);
              setCtxMenu({ x: e.clientX, y: e.clientY, node: item });
            }}
            title={rt?.summary ? `${item.name}\n${rt.summary}` : item.description || item.name}
          >
            <div className="tm-cell-name" style={{ paddingLeft: depth * 18 + 24 }}>
              <TriCheckbox
                checked={checked}
                disabled={isBusy}
                onChange={() => setCasesChecked([item.id], !checked)}
              />
              <FileText size={13} className="tm-ico-case" />
              <span className="tm-name-text">{item.name}</span>
              {item.timeout_sec != null && (
                <span className="tm-timeout-tag" title={`单用例超时限制: ${item.timeout_sec}s`}>
                  ⏱ {item.timeout_sec}s
                </span>
              )}
              {!isBusy && (
                <button
                  className="tm-inline-run"
                  disabled={!isSimRunning}
                  title={isSimRunning ? "单独运行此用例" : "仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试"}
                  onClick={(e) => {
                    e.stopPropagation();
                    handleRunCases([item.id]);
                  }}
                >
                  <Play size={10} />
                </button>
              )}
            </div>
            <div className="tm-cell-verdict">
              <VerdictGlyph verdict={verdict} />
            </div>
            <div className="tm-cell-runtime">
              {verdict !== "not_run" ? formatRuntimeSec(caseRuntimeMs) : ""}
            </div>
          </div>
        );
      }
    }
    return rows;
  };

  if (!node) {
    return (
      <div className="panel" style={{ padding: 16 }}>
        <div className="empty-state">未找到自动化测试模块 ({nodeId})</div>
      </div>
    );
  }

  const rootAllChecked = allCaseIds.length > 0 && checkedCaseIds.length === allCaseIds.length;
  const rootSomeChecked = checkedCaseIds.length > 0 && checkedCaseIds.length < allCaseIds.length;
  const rootCollapsed = Boolean(collapsedIds["__root__"]);

  const overallBadge = (() => {
    if (isPaused) return { cls: "tm-badge-warn", text: "Paused" };
    if (isRunning) return { cls: "tm-badge-run", text: "Running..." };
    if (snapshot?.status === "stopped") {
      return { cls: "tm-badge-warn", text: `Stopped (${snapshot.aborted_count || 1})` };
    }
    if ((snapshot?.failed_count ?? 0) > 0) {
      return { cls: "tm-badge-fail", text: `Failed: ${snapshot!.failed_count}` };
    }
    if ((snapshot?.passed_count ?? 0) > 0) {
      return { cls: "tm-badge-pass", text: `Passed: ${snapshot!.passed_count}` };
    }
    if (snapshot?.status === "error") {
      return { cls: "tm-badge-fail", text: "Error" };
    }
    return { cls: "tm-badge-idle", text: "Ready" };
  })();

  const failStepCount = (snapshot?.steps ?? []).filter(
    (s) => s.level === "fail" || s.level === "error"
  ).length;

  return (
    <div className="tm-shell">
      {/* Top Industrial Toolbar */}
      <div className="ind-toolbar" style={{ justifyContent: "space-between" }}>
        <div className="toolbar-group" style={{ minWidth: 0, flex: 1 }}>
          <strong style={{ fontSize: 12.5 }}>{node.name}</strong>
          <span
            className="pill pill-slate"
            style={{
              fontFamily: "var(--font-mono)",
              maxWidth: 260,
              overflow: "hidden",
              textOverflow: "ellipsis",
            }}
            title={scriptPath}
          >
            {scriptPath}
          </span>
          {connectedBuses.length > 0 ? (
            <span className="pill pill-blue" title="已连接 Live CAN 总线">
              BUS: {connectedBuses.join(", ")}
            </span>
          ) : (
            <span className="pill pill-amber" title="未连接 CAN 总线（仍可操作 SysVars）">
              未连 CAN 总线
            </span>
          )}
          {discovery?.is_legacy_single && (
            <span className="pill pill-slate" title="兼容旧版 async def run(ctx) 单脚本模式">
              Legacy run()
            </span>
          )}
        </div>

        <div className="toolbar-group">
          <label
            className="tm-stopfail-toggle"
            title="开启后，任意一条用例失败将立即停止执行后续勾选的用例"
          >
            <input
              type="checkbox"
              checked={stopOnFail}
              disabled={isBusy}
              onChange={(e) => persistScriptConfig({ stop_on_fail: e.target.checked })}
            />
            <span>遇错即停</span>
          </label>

          <button
            className="btn"
            onClick={refreshDiscovery}
            disabled={discovering || isBusy}
            title="重新解析主测试脚本并刷新用例树"
          >
            <RefreshCw size={12} className={discovering ? "tm-spin" : ""} /> 刷新用例
          </button>
          <button
            className="btn"
            onClick={handleBrowseScript}
            disabled={isBusy}
            title="选择或导入其他 Python 测试套主脚本"
          >
            <FolderSearch size={12} /> 更换脚本
          </button>
          <button
            className="btn"
            onClick={openReportSettings}
            title="配置工业风格 HTML 报告主题、语言、Logo、默认元信息、自动归档与模板"
          >
            <Settings size={12} /> 报告设置
          </button>
          <button className="btn" onClick={handleOpenInIde} title="在外部 IDE 中编辑主脚本">
            <FileCode2 size={12} /> IDE 编辑
          </button>
        </div>
      </div>

      {/* Disabled Module & Simulation State Guard Banners */}
      {isDisabled && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "5px 10px",
            background: "#fef3c7",
            borderBottom: "1px solid #f59e0b",
            color: "#92400e",
            fontSize: 11.5,
            fontWeight: 600,
            flexShrink: 0,
          }}
        >
          <AlertTriangle size={14} color="#d97706" style={{ flexShrink: 0 }} />
          <span>模组已停用 — 测试执行已暂停，可在主画布选中后按 Space 或右键启用。</span>
        </div>
      )}
      {!isSimRunning && (
        <div className="tm-sim-guard-banner">
          <AlertTriangle size={14} color="#b45309" style={{ flexShrink: 0 }} />
          <span>仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试</span>
        </div>
      )}

      {/* Tab Strip */}
      <div className="tm-tabbar">
        <button
          className={`tm-tab ${activeTab === "cases" ? "active" : ""}`}
          onClick={() => setActiveTab("cases")}
        >
          Test Cases
          <span className="tm-tab-pill">
            {checkedCaseIds.length}/{allCaseIds.length}
          </span>
        </button>
        <button
          className={`tm-tab ${activeTab === "observer" ? "active" : ""}`}
          onClick={() => setActiveTab("observer")}
        >
          Test Observer
          {(snapshot?.steps.length ?? 0) > 0 && (
            <span className={`tm-tab-pill ${failStepCount > 0 ? "danger" : ""}`}>
              {snapshot?.steps.length}
            </span>
          )}
        </button>

        <div style={{ flex: 1 }} />
        {snapshot?.summary && (
          <span className="tm-header-summary" title={snapshot.summary}>
            {snapshot.summary}
          </span>
        )}
      </div>

      {/* Main Content Area */}
      <div className="tm-body">
        {activeTab === "cases" ? (
          <div className="tm-tree-wrap">
            {/* Table Column Header */}
            <div className="tm-tree-hdr">
              <div className="tm-cell-name" style={{ paddingLeft: 10 }}>
                Test Case Name
              </div>
              <div className="tm-cell-verdict">Verdict</div>
              <div className="tm-cell-runtime">Runtime</div>
            </div>

            {/* Discovery Error Banner */}
            {discovery?.error && (
              <div className="tm-error-banner">
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 6 }}>
                  <strong style={{ display: "flex", alignItems: "center", gap: 6, color: "#991b1b" }}>
                    <XCircle size={14} /> 脚本解析失败（请检查 Python 语法或 TestSuite 定义）
                  </strong>
                  <div style={{ display: "flex", gap: 6 }}>
                    <button className="btn btn-sm" onClick={handleOpenInIde}>
                      <ExternalLink size={11} /> 在 IDE 打开修复
                    </button>
                    <button className="btn btn-sm" onClick={refreshDiscovery}>
                      <RefreshCw size={11} /> 重试
                    </button>
                  </div>
                </div>
                <pre className="tm-error-pre">{discovery.error}</pre>
              </div>
            )}

            {/* Tree Rows */}
            <div className="tm-tree-scroll">
              {discovering && !discovery ? (
                <div className="empty-state">正在扫描主脚本中的 TestSuite 与 TestCases...</div>
              ) : discovery && !discovery.error ? (
                <>
                  {/* Root Module Row */}
                  <div
                    className={`tm-row tm-row-root ${selectedRowId === "__root__" ? "selected" : ""}`}
                    onClick={() => setSelectedRowId("__root__")}
                  >
                    <div className="tm-cell-name" style={{ paddingLeft: 6 }}>
                      <button
                        className="tm-exp-btn"
                        onClick={(e) => {
                          e.stopPropagation();
                          setCollapsedIds((prev) => ({ ...prev, __root__: !prev.__root__ }));
                        }}
                      >
                        {rootCollapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
                      </button>
                      <TriCheckbox
                        checked={rootAllChecked}
                        indeterminate={rootSomeChecked}
                        disabled={isBusy || allCaseIds.length === 0}
                        onChange={() => setCasesChecked(allCaseIds, !rootAllChecked)}
                      />
                      <SquareCheckBig size={14} color="#005fb8" style={{ flexShrink: 0 }} />
                      <span className="tm-name-text tm-root-label">
                        {discovery.suite_name || node.name}
                      </span>
                    </div>
                    <div className="tm-cell-verdict">
                      <VerdictGlyph
                        verdict={rootRollup.verdict}
                        failedCount={rootRollup.failedCount}
                      />
                    </div>
                    <div className="tm-cell-runtime">
                      {rootRollup.executedCount > 0 || rootRollup.runningCount > 0
                        ? formatRuntimeSec(rootRollup.runtimeMs)
                        : ""}
                    </div>
                  </div>

                  {!rootCollapsed && renderTreeRows(discovery.tree, 1)}

                  {allCaseIds.length === 0 && (
                    <div className="empty-state" style={{ padding: 24 }}>
                      当前主脚本未注册任何 TestCase。请点击右上角「IDE 编辑」使用{" "}
                      <code>@suite.testcase(...)</code> 添加用例后点击「刷新用例」。
                    </div>
                  )}
                </>
              ) : null}
            </div>
          </div>
        ) : (
          /* Test Observer Tab */
          <div className="tm-observer-wrap">
            <div className="tm-observer-bar">
              <select
                className="input"
                style={{ width: 250 }}
                value={obsCaseFilter}
                onChange={(e) => setObsCaseFilter(e.target.value)}
              >
                <option value="__all__">全部用例 ({snapshot?.steps.length ?? 0} 条记录)</option>
                {observerCaseOptions.map(([cid, cname]) => (
                  <option key={cid} value={cid}>
                    {cname}
                  </option>
                ))}
              </select>

              <div className="toolbar-group">
                {(["all", "step", "pass", "fail", "warn", "info"] as const).map((lvl) => (
                  <button
                    key={lvl}
                    className={`btn btn-sm ${obsLevelFilter === lvl ? "btn-primary" : ""}`}
                    onClick={() => setObsLevelFilter(lvl)}
                  >
                    {lvl.toUpperCase()}
                  </button>
                ))}
              </div>

              <div style={{ position: "relative", flex: 1, minWidth: 140 }}>
                <Search
                  size={12}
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
                  style={{ width: "100%", paddingLeft: 24 }}
                  placeholder="搜索步骤 / 断言 / 错误详情..."
                  value={obsSearch}
                  onChange={(e) => setObsSearch(e.target.value)}
                />
              </div>

              <label className="tm-stopfail-toggle">
                <input
                  type="checkbox"
                  checked={obsAutoScroll}
                  onChange={(e) => setObsAutoScroll(e.target.checked)}
                />
                <span>自动滚动</span>
              </label>
            </div>

            <div
              ref={obsWrapRef}
              className="tm-observer-table-wrap"
              onScroll={(ev) => {
                const el = ev.currentTarget;
                if (obsScrollRafRef.current === null) {
                  obsScrollRafRef.current = requestAnimationFrame(() => {
                    obsScrollRafRef.current = null;
                    setObsScrollTop(el.scrollTop);
                  });
                }
              }}
            >
              <table className="tm-observer-table">
                <thead>
                  <tr>
                    <th style={{ width: 88 }}>Time</th>
                    <th style={{ width: 72 }}>Elapsed</th>
                    <th style={{ width: 220 }}>Test Case</th>
                    <th style={{ width: 64 }}>Level</th>
                    <th>Message / Details</th>
                  </tr>
                </thead>
                <tbody>
                  {filteredSteps.length === 0 ? (
                    <tr>
                      <td colSpan={5} style={{ textAlign: "center", padding: 24, color: "var(--text-muted)" }}>
                        暂无符合条件的执行步骤或日志。点击底部 ▶ 运行测试后将在此实时展示。
                      </td>
                    </tr>
                  ) : (
                    <>
                      {obsVirtWindow.topPad > 0 && (
                        <tr aria-hidden="true" style={{ height: obsVirtWindow.topPad }}>
                          <td colSpan={5} style={{ padding: 0, border: 0 }} />
                        </tr>
                      )}
                      {visibleObsSteps.map((st, localIdx) => {
                        const idx = obsVirtWindow.start + localIdx;
                        return (
                          <tr key={idx} className={`tm-obs-row tm-obs-${st.level}`}>
                            <td className="tm-mono">{formatTimestamp(st.timestamp_ms)}</td>
                            <td className="tm-mono">{(st.elapsed_ms / 1000).toFixed(3)}s</td>
                            <td className="tm-obs-case" title={st.case_name}>
                              {st.case_name || "—"}
                            </td>
                            <td>
                              <span className={`tm-lvl-badge tm-lvl-${st.level}`}>
                                {st.level.toUpperCase()}
                              </span>
                            </td>
                            <td>
                              <div style={{ paddingLeft: Math.min(6, st.indent ?? 0) * 14 }}>
                                {st.phase && st.phase !== "body" && (
                                  <span className="tm-phase-chip">{st.phase}</span>
                                )}
                                {st.ident && (
                                  <span className="tm-ident-chip">{st.ident}</span>
                                )}
                                <span>{st.block?.kind === "comment" ? "" : st.message}</span>
                                {st.detail && <pre className="tm-obs-detail">{st.detail}</pre>}
                                {st.block && renderReportBlockPreview(st.block)}
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                      {obsVirtWindow.bottomPad > 0 && (
                        <tr aria-hidden="true" style={{ height: obsVirtWindow.bottomPad }}>
                          <td colSpan={5} style={{ padding: 0, border: 0 }} />
                        </tr>
                      )}
                    </>
                  )}
                </tbody>
              </table>
              <div ref={obsEndRef} />
            </div>
          </div>
        )}
      </div>

      {/* Bottom Action & Transport Bar */}
      <div className="tm-bottom-strip">
        <div className="tm-bottom-icons">
          <button
            className="tm-icon-btn"
            disabled={isBusy || allCaseIds.length === 0}
            onClick={() => setCasesChecked(allCaseIds, true)}
            title="全选用例 (Select All)"
          >
            <CheckSquare size={14} />
          </button>
          <button
            className="tm-icon-btn"
            disabled={isBusy || allCaseIds.length === 0}
            onClick={() => setCasesChecked(allCaseIds, false)}
            title="全不选 (Deselect All)"
          >
            <Square size={14} />
          </button>
          <button
            className="tm-icon-btn"
            disabled={isBusy}
            onClick={handleSelectFailed}
            title="仅勾选失败用例 (Select Failed Only)"
          >
            <XCircle size={14} color="#c62828" />
          </button>
          <span className="tm-sep" />
          <button
            className="tm-icon-btn"
            onClick={() => toggleExpandAll(false)}
            title="全部展开"
          >
            <ChevronsUpDown size={14} />
          </button>
          <button
            className="tm-icon-btn"
            onClick={() => toggleExpandAll(true)}
            title="全部折叠"
          >
            <ChevronsDownUp size={14} />
          </button>
          <span className="tm-sep" />
          <button
            className="tm-icon-btn"
            disabled={isBusy}
            onClick={handleReset}
            title="清空所有 Verdict 与日志 (Reset Verdicts)"
          >
            <RotateCcw size={14} />
          </button>
          <button
            className="tm-icon-btn"
            disabled={!snapshot}
            onClick={() => handleExportReport("html")}
            title="导出工业风格独立 HTML 测试报告（导出后自动在浏览器打开）"
          >
            <FileText size={14} color="#005fb8" />
          </button>
          <button
            className="tm-icon-btn"
            disabled={!snapshot}
            onClick={() => handleExportReport("junit_xml")}
            title="导出 JUnit XML 测试报告（CI/CD）"
          >
            <FileCode2 size={14} color="#7c3aed" />
          </button>
          <button
            className="tm-icon-btn"
            disabled={!snapshot}
            onClick={() => handleExportReport("json")}
            title="导出 JSON 测试结果"
          >
            <FileJson size={14} color="#4a5565" />
          </button>
          <button
            className="tm-icon-btn"
            onClick={() => {
              const next = !historyOpen;
              setHistoryOpen(next);
              if (next) refreshSavedReports();
            }}
            title="查看历史自动归档报告"
          >
            <History size={14} color="#1f4e79" />
          </button>
        </div>

        {/* Execution Progress Bar + Clock + Overall Verdict + Play/Pause/Stop */}
        <div className="tm-bottom-runbar">
          <div className="tm-progress-track">
            <div
              className={`tm-progress-fill ${
                (snapshot?.failed_count ?? 0) > 0
                  ? "has-fail"
                  : isPaused
                  ? "is-paused"
                  : ""
              }`}
              style={{ width: `${progressPct}%` }}
            />
            <span className="tm-progress-text">
              executed: {executedCount} of {totalToShow}
            </span>
          </div>

          <div className="tm-clock" title="本次运行累计耗时">
            {formatClock(liveElapsedMs)}
          </div>

          <div className={`tm-overall-badge ${overallBadge.cls}`}>
            {overallBadge.text}
          </div>

          <div className="tm-transport">
            <button
              className="tm-transport-btn play"
              disabled={isDisabled || !isSimRunning || isRunning || (!isPaused && checkedCaseIds.length === 0)}
              onClick={handlePlayOrResume}
              title={
                isDisabled
                  ? "模组已停用 — 请先在主画布启用后再运行测试"
                  : !isSimRunning
                  ? "仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试"
                  : isPaused
                  ? "恢复执行 (Resume)"
                  : "按列表顺序运行已勾选用例 (Start)"
              }
            >
              <Play size={14} fill="currentColor" />
            </button>
            <button
              className="tm-transport-btn pause"
              disabled={!isRunning}
              onClick={handlePause}
              title="在当前用例结束后暂停 (Pause)"
            >
              <Pause size={14} fill="currentColor" />
            </button>
            <button
              className="tm-transport-btn stop"
              disabled={!isBusy}
              onClick={handleStop}
              title="立即停止并触发清理钩子 (Stop)"
            >
              <Square size={12} fill="currentColor" />
            </button>
          </div>
        </div>
      </div>

      {/* Viewport-Clamped Right-Click Context Menu */}
      {ctxMenu && (
        <div
          ref={ctxMenuRef}
          className="tm-ctx-menu"
          style={{
            left: ctxMenuPos?.left ?? Math.max(8, Math.min(ctxMenu.x, window.innerWidth - 205)),
            top: ctxMenuPos?.top ?? Math.max(8, Math.min(ctxMenu.y, window.innerHeight - 110)),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            className="tm-ctx-item"
            disabled={isDisabled || !isSimRunning || isBusy}
            title={
              isDisabled
                ? "模组已停用 — 请先在主画布启用后再运行测试"
                : !isSimRunning
                ? "仿真未运行 — 请先在主窗口点击「开始测量」后再运行测试"
                : undefined
            }
            onClick={() => {
              const ids =
                ctxMenu.node.kind === "case"
                  ? [ctxMenu.node.id]
                  : collectCaseIds(ctxMenu.node.children);
              setCtxMenu(null);
              handleRunCases(ids);
            }}
          >
            <Play size={12} color="#167936" /> 运行此{ctxMenu.node.kind === "case" ? "用例" : "分组"}
          </button>
          <button
            className="tm-ctx-item"
            disabled={isBusy}
            onClick={() => {
              const ids =
                ctxMenu.node.kind === "case"
                  ? [ctxMenu.node.id]
                  : collectCaseIds(ctxMenu.node.children);
              setCtxMenu(null);
              selectOnlyCases(ids);
            }}
          >
            <CheckSquare size={12} color="#005fb8" /> 仅勾选此{ctxMenu.node.kind === "case" ? "用例" : "分组"}
          </button>
          {ctxMenu.node.kind === "case" && (
            <button
              className="tm-ctx-item"
              onClick={() => {
                const cid = ctxMenu.node.id;
                setCtxMenu(null);
                jumpToObserver(cid);
              }}
            >
              <Search size={12} /> 在 Test Observer 中查看日志
            </button>
          )}
        </div>
      )}

      {/* History Saved Reports Drawer */}
      {historyOpen && (
        <div className="tm-modal-backdrop" onClick={() => setHistoryOpen(false)}>
          <div className="tm-modal" style={{ width: 520 }} onClick={(e) => e.stopPropagation()}>
            <div className="tm-modal-hdr">
              <strong>历史归档报告</strong>
              <div style={{ display: "flex", gap: 6 }}>
                <button className="btn btn-sm" onClick={refreshSavedReports}>
                  <RefreshCw size={11} /> 刷新
                </button>
                <button className="tm-icon-btn" onClick={() => setHistoryOpen(false)}>
                  <X size={14} />
                </button>
              </div>
            </div>
            <div className="tm-modal-body">
              {savedReports.length === 0 ? (
                <div className="empty-state" style={{ padding: 20 }}>
                  暂无自动归档报告。可在「报告设置」中开启「测试结束后自动归档」。
                </div>
              ) : (
                <table className="tm-blk-table">
                  <thead>
                    <tr>
                      <th>文件名</th>
                      <th style={{ width: 70 }}>格式</th>
                      <th style={{ width: 75 }}>大小</th>
                      <th style={{ width: 68 }}>操作</th>
                    </tr>
                  </thead>
                  <tbody>
                    {savedReports.map((r) => (
                      <tr key={r.path}>
                        <td className="tm-mono" title={r.path}>
                          {r.file_name}
                        </td>
                        <td>{r.format.toUpperCase()}</td>
                        <td className="tm-mono">{(r.size_bytes / 1024).toFixed(1)} KB</td>
                        <td>
                          <button
                            className="btn btn-sm"
                            onClick={() => api.openReportInBrowser(r.path).catch((e) => pushToast("error", String(e)))}
                          >
                            打开
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Report Settings Modal */}
      {reportCfgOpen && (
        <div className="tm-modal-backdrop" onClick={() => setReportCfgOpen(false)}>
          <div className="tm-modal" style={{ width: 640 }} onClick={(e) => e.stopPropagation()}>
            <div className="tm-modal-hdr">
              <strong>工业风格 HTML 测试报告设置</strong>
              <button className="tm-icon-btn" onClick={() => setReportCfgOpen(false)}>
                <X size={14} />
              </button>
            </div>
            <div className="tm-modal-body tm-cfg-grid">
              <label className="tm-cfg-field">
                <span>报告主题 (Theme)</span>
                <select
                  className="input"
                  value={normalizeReportTheme(reportDraft.theme)}
                  onChange={(e) =>
                    setReportDraft((p) => ({
                      ...p,
                      theme: e.target.value as TestReportConfig["theme"],
                    }))
                  }
                >
                  <option value="industrial_classic">Industrial Classic（经典蓝灰双栏）</option>
                  <option value="industrial_compact">Industrial Compact（紧凑工程视图）</option>
                  <option value="modern_light">Modern Light（现代亮色）</option>
                </select>
              </label>

              <label className="tm-cfg-field">
                <span>报告语言 (Language)</span>
                <select
                  className="input"
                  value={reportDraft.language}
                  onChange={(e) =>
                    setReportDraft((p) => ({
                      ...p,
                      language: e.target.value as TestReportConfig["language"],
                    }))
                  }
                >
                  <option value="en">English (Standard)</option>
                  <option value="zh">中文（工程报告）</option>
                </select>
              </label>

              <label className="tm-cfg-field tm-cfg-full">
                <span>自定义标题 (留空则使用 TestSuite 名称)</span>
                <input
                  className="input"
                  value={reportDraft.report_title ?? ""}
                  onChange={(e) =>
                    setReportDraft((p) => ({ ...p, report_title: e.target.value || null }))
                  }
                  placeholder="例如：Powertrain ECU HIL Validation Report"
                />
              </label>

              <label className="tm-cfg-field">
                <span>页眉附注 (Header Text)</span>
                <input
                  className="input"
                  value={reportDraft.header_text ?? ""}
                  onChange={(e) =>
                    setReportDraft((p) => ({ ...p, header_text: e.target.value || null }))
                  }
                  placeholder="CONFIDENTIAL / Bench #1"
                />
              </label>

              <label className="tm-cfg-field">
                <span>页脚文字 (Footer Text)</span>
                <input
                  className="input"
                  value={reportDraft.footer_text ?? ""}
                  onChange={(e) =>
                    setReportDraft((p) => ({ ...p, footer_text: e.target.value || null }))
                  }
                  placeholder="Internal Validation Team"
                />
              </label>

              <div className="tm-cfg-field tm-cfg-full">
                <span>品牌 Logo 图片路径</span>
                <div style={{ display: "flex", gap: 6 }}>
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={reportDraft.logo_path ?? ""}
                    onChange={(e) =>
                      setReportDraft((p) => ({ ...p, logo_path: e.target.value || null }))
                    }
                    placeholder="可选：PNG/SVG/JPEG 文件路径"
                  />
                  <button
                    className="btn btn-sm"
                    onClick={() =>
                      pickReportAsset("logo_path", "选择 Logo 图片", ["png", "svg", "jpg", "jpeg", "webp"])
                    }
                  >
                    浏览
                  </button>
                </div>
              </div>

              <div className="tm-cfg-field">
                <span>自定义 CSS 文件路径</span>
                <div style={{ display: "flex", gap: 6 }}>
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={reportDraft.custom_css_path ?? ""}
                    onChange={(e) =>
                      setReportDraft((p) => ({ ...p, custom_css_path: e.target.value || null }))
                    }
                    placeholder="可选：.css"
                  />
                  <button
                    className="btn btn-sm"
                    onClick={() => pickReportAsset("custom_css_path", "选择自定义 CSS", ["css"])}
                  >
                    浏览
                  </button>
                </div>
              </div>

              <div className="tm-cfg-field">
                <span>自定义 HTML 模板路径</span>
                <div style={{ display: "flex", gap: 6 }}>
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={reportDraft.custom_template_path ?? ""}
                    onChange={(e) =>
                      setReportDraft((p) => ({
                        ...p,
                        custom_template_path: e.target.value || null,
                      }))
                    }
                    placeholder="可选：.html"
                  />
                  <button
                    className="btn btn-sm"
                    onClick={() => pickReportAsset("custom_template_path", "选择自定义模板", ["html", "htm"])}
                  >
                    浏览
                  </button>
                </div>
              </div>

              <div className="tm-cfg-checks tm-cfg-full">
                <label className="tm-stopfail-toggle">
                  <input
                    type="checkbox"
                    checked={reportDraft.include_environment_info}
                    onChange={(e) =>
                      setReportDraft((p) => ({ ...p, include_environment_info: e.target.checked }))
                    }
                  />
                  <span>自动采集 CAN 总线 / DBC / 硬件通道环境信息</span>
                </label>
                <label className="tm-stopfail-toggle">
                  <input
                    type="checkbox"
                    checked={reportDraft.embed_images}
                    onChange={(e) =>
                      setReportDraft((p) => ({ ...p, embed_images: e.target.checked }))
                    }
                  />
                  <span>Base64 内嵌图片为单文件 HTML</span>
                </label>
                <label className="tm-stopfail-toggle">
                  <input
                    type="checkbox"
                    checked={reportDraft.auto_capture_trace_on_fail}
                    onChange={(e) =>
                      setReportDraft((p) => ({
                        ...p,
                        auto_capture_trace_on_fail: e.target.checked,
                      }))
                    }
                  />
                  <span>用例失败时自动抓取最近</span>
                </label>
                <input
                  type="number"
                  className="input"
                  style={{ width: 64 }}
                  min={1}
                  max={200}
                  value={reportDraft.auto_capture_trace_count}
                  onChange={(e) =>
                    setReportDraft((p) => ({
                      ...p,
                      auto_capture_trace_count: Math.max(1, Math.min(200, Number(e.target.value) || 20)),
                    }))
                  }
                />
                <span style={{ fontSize: 11.5 }}>帧报文</span>
              </div>

              <div className="tm-cfg-field tm-cfg-full tm-cfg-autosave">
                <label className="tm-stopfail-toggle">
                  <input
                    type="checkbox"
                    checked={reportDraft.auto_save_enabled}
                    onChange={(e) =>
                      setReportDraft((p) => ({ ...p, auto_save_enabled: e.target.checked }))
                    }
                  />
                  <strong>测试结束后自动归档保存报告</strong>
                </label>
                <div style={{ display: "flex", gap: 8, alignItems: "center", marginTop: 6 }}>
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={reportDraft.auto_save_dir ?? ""}
                    onChange={(e) =>
                      setReportDraft((p) => ({ ...p, auto_save_dir: e.target.value || null }))
                    }
                    placeholder="默认：reports/<模块名>"
                  />
                  {(["html", "json", "junit_xml"] as const).map((fmt) => {
                    const checked = reportDraft.auto_save_formats.includes(fmt);
                    return (
                      <label key={fmt} className="tm-stopfail-toggle">
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={(e) =>
                            setReportDraft((p) => {
                              const set = new Set(p.auto_save_formats);
                              if (e.target.checked) set.add(fmt);
                              else set.delete(fmt);
                              return { ...p, auto_save_formats: Array.from(set) };
                            })
                          }
                        />
                        <span>{fmt.toUpperCase()}</span>
                      </label>
                    );
                  })}
                </div>
              </div>

              {(
                [
                  ["default_sut_info", "默认 SUT 信息（被测 ECU）"],
                  ["default_engineer_info", "默认测试工程师信息"],
                  ["default_setup_info", "默认测试台架/环境信息"],
                ] as const
              ).map(([field, title]) => (
                <div key={field} className="tm-cfg-field tm-cfg-full">
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                    <span>{title}</span>
                    <button
                      className="btn btn-sm"
                      onClick={() =>
                        setReportDraft((p) => ({
                          ...p,
                          [field]: [...p[field], ["", ""]],
                        }))
                      }
                    >
                      <Plus size={11} /> 添加
                    </button>
                  </div>
                  {reportDraft[field].map(([k, v], idx) => (
                    <div key={idx} style={{ display: "flex", gap: 6, marginTop: 4 }}>
                      <input
                        className="input"
                        style={{ width: "36%" }}
                        placeholder="Key"
                        value={k}
                        onChange={(e) =>
                          setReportDraft((p) => {
                            const next = p[field].map((row, i) =>
                              i === idx ? ([e.target.value, row[1]] as [string, string]) : row
                            );
                            return { ...p, [field]: next };
                          })
                        }
                      />
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        placeholder="Value"
                        value={v}
                        onChange={(e) =>
                          setReportDraft((p) => {
                            const next = p[field].map((row, i) =>
                              i === idx ? ([row[0], e.target.value] as [string, string]) : row
                            );
                            return { ...p, [field]: next };
                          })
                        }
                      />
                      <button
                        className="tm-icon-btn"
                        onClick={() =>
                          setReportDraft((p) => ({
                            ...p,
                            [field]: p[field].filter((_, i) => i !== idx),
                          }))
                        }
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              ))}
            </div>
            <div className="tm-modal-ftr">
              <button className="btn" onClick={() => setReportCfgOpen(false)}>
                取消
              </button>
              <button className="btn btn-primary" onClick={saveReportSettings}>
                保存配置
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
