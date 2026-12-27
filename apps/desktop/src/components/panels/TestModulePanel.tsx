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
  Loader2,
  Pause,
  Play,
  RefreshCw,
  RotateCcw,
  Search,
  Square,
  SquareCheckBig,
  X,
  XCircle,
} from "lucide-react";
import { api } from "../../api/client";
import { useCanxStore } from "../../store/useCanxStore";
import { useModuleUiState } from "../../utils/useModuleUiState";
import { matchesWildcardTargets } from "../../utils/wildcardSearch";
import type {
  ScriptNodeConfig,
  TestCaseRuntime,
  TestCaseVerdict,
  TestRunSnapshot,
  TestSuiteDiscovery,
  TestTreeNode,
  TopologyNode,
} from "../../types/canx";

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

  const handleExportReport = useCallback(
    async (format: "html" | "json") => {
      if (!nodeId || !snapshot) {
        pushToast("info", "暂无执行结果可导出，请先运行测试");
        return;
      }
      try {
        const defaultExt = format === "html" ? "html" : "json";
        const safeName = (discovery?.suite_name || node?.name || "test_report").replace(
          /[^0-9A-Za-z_-]+/g,
          "_"
        );
        const target = await saveDialog({
          title: format === "html" ? "导出 CANoe 风格 HTML 测试报告" : "导出 JSON 测试结果",
          defaultPath: `${safeName}_report.${defaultExt}`,
          filters: [
            {
              name: format === "html" ? "HTML Test Report" : "JSON Report",
              extensions: [defaultExt],
            },
          ],
        });
        if (!target) return;
        const written = await api.exportTestReport(nodeId, format, target);
        pushToast("success", `报告已导出: ${written}`);
      } catch (e) {
        pushToast("error", `导出失败: ${e}`);
      }
    },
    [nodeId, snapshot, discovery, node, pushToast]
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
      acc += st.detail ? Math.min(220, 42 + st.detail.split("\n").length * 16) : 26;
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

      {/* CANoe-style Tab Strip */}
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
                              <div>{st.message}</div>
                              {st.detail && <pre className="tm-obs-detail">{st.detail}</pre>}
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

      {/* CANoe-style Bottom Action & Transport Bar */}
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
            title="导出 CANoe 风格独立 HTML 测试报告"
          >
            <FileText size={14} color="#005fb8" />
          </button>
          <button
            className="tm-icon-btn"
            disabled={!snapshot}
            onClick={() => handleExportReport("json")}
            title="导出 JSON 测试结果"
          >
            <FileJson size={14} color="#4a5565" />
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
    </div>
  );
};
