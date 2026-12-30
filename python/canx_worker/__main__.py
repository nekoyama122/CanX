"""
CanX Python Worker Host — runs isolated ECU simulation nodes, Custom Modules,
and multi-case CANoe-style Automation Test Suites, communicating with the Rust
Core Engine over local TCP JSON-Lines.

Also supports `--discover <script_path>` for lightweight one-shot TestSuite tree
discovery without starting hardware measurement.
"""
from __future__ import annotations

import argparse
import asyncio
import importlib
import importlib.util
import inspect
import json
import os
import sys
import time
import traceback
import uuid
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

from canx_sdk import (
    Context,
    EcuNode,
    ReceivedFrame,
    TestAssertionError,
    TestCaseDef,
    TestContext,
    TestGroup,
    TestSuite,
    _apply_local_sysvar,
    decode_sysvar,
)


class RunningNode:
    def __init__(self, node_id: str, instance: EcuNode, ctx: Context, enabled: bool = True):
        self.node_id = node_id
        self.instance = instance
        self.ctx = ctx
        self.hooks = instance.collect_hooks()
        self.tasks: List[asyncio.Task[Any]] = []
        self.enabled = bool(enabled)
        self.started = False


class ActiveAutomationRun:
    def __init__(self, run_id: str, node_id: str):
        self.run_id = run_id
        self.node_id = node_id
        self.pause_event = asyncio.Event()
        self.pause_event.set()
        self.paused = False
        self.stop_requested = False
        self.current_case_task: Optional[asyncio.Task[Any]] = None
        self.runner_task: Optional[asyncio.Task[Any]] = None


def _resolve_script_path(project_dir: Path, script_path: str) -> Path:
    p = Path(script_path)
    if not p.is_absolute():
        p = project_dir / p
    return p.resolve()


def _extract_test_suite(module: Any, script_path: str) -> Tuple[TestSuite, bool]:
    """
    Locate a TestSuite instance in a loaded test module, or wrap a legacy
    `async def run(ctx)` / `def main(ctx)` function as a single-case TestSuite.
    Returns `(suite, is_legacy_single)`.
    """
    preferred = getattr(module, "suite", None)
    if isinstance(preferred, TestSuite):
        return preferred, False

    for _, obj in inspect.getmembers(module):
        if isinstance(obj, TestSuite):
            return obj, False

    entry = getattr(module, "run", None) or getattr(module, "main", None)
    if callable(entry):
        stem = Path(script_path).stem
        legacy = TestSuite(stem)
        legacy.add_case(name=stem, fn=entry, id="default_run")
        return legacy, True

    raise RuntimeError(
        f"Test module '{script_path}' must define a `TestSuite` instance (e.g. `suite = TestSuite(...)`) "
        f"or a legacy `async def run(ctx)` function."
    )


def _load_fresh_module(project_dir: Path, script_path: str, mod_name: str, purge_project_modules: bool) -> Any:
    p = _resolve_script_path(project_dir, script_path)
    if not p.exists():
        raise FileNotFoundError(f"Script not found: {p}")

    if purge_project_modules:
        importlib.invalidate_caches()
        proj_resolved = project_dir.resolve()
        to_remove: List[str] = []
        for name, mod in list(sys.modules.items()):
            if name.startswith("canx_user_ecu_"):
                continue
            if name == "canx_sdk" or name.startswith("canx_sdk.") or name == "canx_worker" or name.startswith("canx_worker."):
                continue
            if name.startswith("canx_user_auto_"):
                to_remove.append(name)
                continue
            mod_file = getattr(mod, "__file__", None)
            if mod_file:
                try:
                    mp = Path(mod_file).resolve()
                    if mp == proj_resolved or proj_resolved in mp.parents:
                        to_remove.append(name)
                except Exception:
                    pass
        for name in to_remove:
            sys.modules.pop(name, None)

    parent_dir = str(p.parent)
    if parent_dir not in sys.path:
        sys.path.insert(0, parent_dir)

    spec = importlib.util.spec_from_file_location(mod_name, str(p))
    if spec is None or spec.loader is None:
        raise ImportError(f"Cannot load script: {p}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def run_discovery_cli(project_dir: Path, script_path: str, node_id: str) -> None:
    try:
        module = _load_fresh_module(project_dir, script_path, f"canx_discover_{node_id}", purge_project_modules=False)
        suite, is_legacy = _extract_test_suite(module, script_path)
        cases = suite.iter_cases()
        result = {
            "node_id": node_id,
            "script_path": script_path,
            "suite_name": suite.name,
            "is_legacy_single": is_legacy,
            "tree": suite.to_tree_list(),
            "total_cases": len(cases),
            "error": None,
        }
    except Exception:
        result = {
            "node_id": node_id,
            "script_path": script_path,
            "suite_name": Path(script_path).stem or node_id,
            "is_legacy_single": False,
            "tree": [],
            "total_cases": 0,
            "error": traceback.format_exc(),
        }
    print(json.dumps(result, ensure_ascii=False), flush=True)


async def _invoke_maybe_async(fn: Any, *args: Any) -> Any:
    res = fn(*args)
    if inspect.isawaitable(res):
        return await res
    return res


class CanxWorker:
    def __init__(self, port: int, project_dir: Path):
        self.port = port
        self.project_dir = project_dir
        self.reader: asyncio.StreamReader | None = None
        self.writer: asyncio.StreamWriter | None = None
        self.write_lock = asyncio.Lock()
        self.sysvars: Dict[str, Any] = {}
        self.nodes: Dict[str, RunningNode] = {}
        self.auto_contexts: Dict[str, Context] = {}
        self.active_runs: Dict[str, ActiveAutomationRun] = {}
        self._capture_waiters: Dict[str, asyncio.Future[Dict[str, Any]]] = {}
        self._rt_waiters: Dict[str, asyncio.Future[Dict[str, Any]]] = {}
        self._lifecycle_queue: asyncio.Queue[Optional[Dict[str, Any]]] = asyncio.Queue()
        self._lifecycle_task: Optional[asyncio.Task[Any]] = None
        self._queued_run_ids: set[str] = set()
        self._pending_run_flags: Dict[str, Dict[str, bool]] = {}
        self._nodes_ready = asyncio.Event()
        self._nodes_ready.set()
        self._pending_start_nodes: int = 0
        self._pending_rx_events: List[Tuple[str, Any]] = []
        self._closed: bool = False

    def _fail_pending_waiters(self, reason: str) -> None:
        self._closed = True
        for waiters in (self._rt_waiters, self._capture_waiters):
            for fut in list(waiters.values()):
                if not fut.done():
                    fut.set_exception(RuntimeError(reason))
            waiters.clear()

    async def send_rt_command(
        self,
        owner_id: str,
        op: str,
        params: Dict[str, Any],
        timeout_sec: float = 10.0,
    ) -> Dict[str, Any]:
        if self._closed or self.writer is None or self.writer.is_closing():
            raise RuntimeError("Python worker connection closed")
        req_id = str(uuid.uuid4())
        loop = asyncio.get_running_loop()
        fut: asyncio.Future[Dict[str, Any]] = loop.create_future()
        self._rt_waiters[req_id] = fut
        try:
            await self.send_rpc({
                "type": "rt_command",
                "req_id": req_id,
                "owner_id": owner_id,
                "op": op,
                "params": params,
            })
            return await asyncio.wait_for(fut, timeout=timeout_sec)
        finally:
            self._rt_waiters.pop(req_id, None)

    def _compute_frame_filter(self, node_id: str) -> Tuple[List[str], List[int]]:
        rn = self.nodes.get(node_id)
        auto_ctxs = [
            c
            for c in self.auto_contexts.values()
            if c.node_id == node_id and getattr(c, "_enabled", True)
        ]

        bus_ids: List[str] = []
        wildcard = False
        can_id_set: set[int] = set()

        if rn is not None and rn.enabled:
            target_buses = [b for b in rn.ctx.buses if b]
            if target_buses:
                if rn.ctx._frame_waiters:
                    for b in target_buses:
                        if b not in bus_ids:
                            bus_ids.append(b)
                    wildcard = True
                elif rn.hooks["on_message"]:
                    for b in target_buses:
                        if b not in bus_ids:
                            bus_ids.append(b)
                    for _, opts in rn.hooks["on_message"]:
                        cid = opts.get("can_id")
                        if cid is None:
                            wildcard = True
                            break
                        can_id_set.add(int(cid))

        for ctx in auto_ctxs:
            if ctx._frame_waiters:
                for b in ctx.buses:
                    if b and b not in bus_ids:
                        bus_ids.append(b)
                wildcard = True

        if not bus_ids:
            return [], []
        if wildcard:
            return bus_ids, []
        return bus_ids, sorted(can_id_set)

    async def update_frame_filter(self, node_id: str) -> None:
        bus_ids, can_ids = self._compute_frame_filter(node_id)
        await self.send_rpc({
            "type": "update_frame_filter",
            "node_id": node_id,
            "bus_ids": bus_ids,
            "can_ids": can_ids,
        })

    async def request_report_capture(
        self,
        run_id: str,
        node_id: str,
        kind: str,
        params: Dict[str, Any],
    ) -> Dict[str, Any]:
        if self._closed or self.writer is None or self.writer.is_closing():
            raise RuntimeError("Python worker connection closed")
        req_id = str(uuid.uuid4())
        loop = asyncio.get_running_loop()
        fut: asyncio.Future[Dict[str, Any]] = loop.create_future()
        self._capture_waiters[req_id] = fut
        try:
            await self.send_rpc({
                "type": "request_report_capture",
                "run_id": run_id,
                "node_id": node_id,
                "req_id": req_id,
                "kind": kind,
                "params": params,
            })
            return await asyncio.wait_for(fut, timeout=5.0)
        finally:
            self._capture_waiters.pop(req_id, None)

    async def send_rpc(self, payload: Dict[str, Any]) -> None:
        if self.writer is None or self.writer.is_closing():
            return
        line = (json.dumps(payload, ensure_ascii=False) + "\n").encode("utf-8")
        try:
            async with self.write_lock:
                if self.writer is None or self.writer.is_closing():
                    return
                self.writer.write(line)
                await self.writer.drain()
        except (ConnectionError, BrokenPipeError, OSError):
            pass

    async def _lifecycle_worker(self) -> None:
        while True:
            msg = await self._lifecycle_queue.get()
            if msg is None:
                self._lifecycle_queue.task_done()
                break
            try:
                await self._handle_lifecycle_message(msg)
            except Exception:
                await self.send_rpc({
                    "type": "log",
                    "node_id": "python_worker",
                    "level": "error",
                    "message": traceback.format_exc(),
                })
            finally:
                self._lifecycle_queue.task_done()

    async def _handle_lifecycle_message(self, msg: Dict[str, Any]) -> None:
        mtype = msg.get("type")
        if mtype == "start_nodes":
            try:
                await self.stop_all()
                raw_svs = msg.get("sysvars", {})
                self.sysvars = {k: decode_sysvar(v) for k, v in raw_svs.items()}
                for desc in msg.get("nodes", []):
                    await self.start_ecu_node(desc)
            finally:
                self._pending_start_nodes = max(0, self._pending_start_nodes - 1)
                if self._pending_start_nodes == 0:
                    while self._pending_rx_events:
                        pending = list(self._pending_rx_events)
                        self._pending_rx_events.clear()
                        for kind, payload in pending:
                            if kind == "frame_rx":
                                await self.dispatch_frame(payload)
                            elif kind == "sysvar_changed":
                                sv_name, sv_val = payload
                                _apply_local_sysvar(self.sysvars, sv_name, sv_val)
                                await self.dispatch_sysvar(sv_name, sv_val)
                    self._nodes_ready.set()
        elif mtype == "stop_all":
            await self.stop_all()
        elif mtype == "port_rx":
            await self.dispatch_port_rx(msg["node_id"], msg["port"], msg.get("value"))
        elif mtype == "ui_action":
            await self.dispatch_ui_action(msg["node_id"], msg["action"], msg.get("payload"))
        elif mtype == "set_node_enabled":
            await self.set_node_enabled(msg["node_id"], bool(msg.get("enabled", True)))
        elif mtype == "update_node_buses":
            await self.update_node_buses(msg["node_id"], list(msg.get("buses", [])))
        elif mtype == "run_automation":
            run_id = msg["run_id"]
            node_id = msg["node_id"]
            self._queued_run_ids.discard(run_id)
            flags = self._pending_run_flags.pop(run_id, {})
            ctrl = ActiveAutomationRun(run_id=run_id, node_id=node_id)
            if flags.get("stop"):
                ctrl.stop_requested = True
            elif flags.get("paused"):
                ctrl.paused = True
                ctrl.pause_event.clear()
            self.active_runs[run_id] = ctrl
            ctrl.runner_task = asyncio.create_task(self.run_automation_script(msg, ctrl))

    async def run(self) -> None:
        self.reader, self.writer = await asyncio.open_connection(
            "127.0.0.1",
            self.port,
            limit=16 * 1024 * 1024,
        )
        await self.send_rpc({"type": "ready"})

        self._lifecycle_task = asyncio.create_task(self._lifecycle_worker())
        assert self.reader is not None
        try:
            while True:
                raw = await self.reader.readline()
                if not raw:
                    break
                try:
                    msg = json.loads(raw.decode("utf-8"))
                    await self.handle_message(msg)
                except Exception:
                    await self.send_rpc({
                        "type": "log",
                        "node_id": "python_worker",
                        "level": "error",
                        "message": traceback.format_exc(),
                    })
        finally:
            self._fail_pending_waiters("Python worker connection closed")
            self._pending_start_nodes = 0
            self._pending_rx_events.clear()
            self._nodes_ready.set()
            await self._lifecycle_queue.put(None)
            if self._lifecycle_task is not None:
                await self._lifecycle_task
            await self.stop_all()

    async def handle_message(self, msg: Dict[str, Any]) -> None:
        mtype = msg.get("type")
        if mtype == "start_nodes":
            self._pending_start_nodes += 1
            self._nodes_ready.clear()
            await self._lifecycle_queue.put(msg)
            return
        if mtype in (
            "stop_all",
            "port_rx",
            "ui_action",
            "set_node_enabled",
            "update_node_buses",
        ):
            await self._lifecycle_queue.put(msg)
            return
        if mtype == "frame_rx":
            f = msg["frame"]
            rf = ReceivedFrame(
                timestamp_us=f["timestamp_us"],
                bus_id=f["bus_id"],
                channel=f["channel"],
                id=f["id"],
                is_extended=f["is_extended"],
                is_fd=f["is_fd"],
                dlc=f["dlc"],
                data=f["data"],
                message_name=msg.get("message_name"),
                signals=msg.get("signals", {}),
                hw_timestamp_ns=f.get("hw_timestamp_ns"),
            )
            if not self._nodes_ready.is_set():
                if len(self._pending_rx_events) < 4096:
                    self._pending_rx_events.append(("frame_rx", rf))
            else:
                await self.dispatch_frame(rf)
        elif mtype == "sysvar_changed":
            name = msg["name"]
            val = decode_sysvar(msg["value"])
            _apply_local_sysvar(self.sysvars, name, val)
            if not self._nodes_ready.is_set():
                if len(self._pending_rx_events) < 4096:
                    self._pending_rx_events.append(("sysvar_changed", (name, val)))
            else:
                await self.dispatch_sysvar(name, val)
        elif mtype == "run_automation":
            run_id = msg["run_id"]
            self._queued_run_ids.add(run_id)
            await self._lifecycle_queue.put(msg)
        elif mtype == "pause_automation":
            run_id = msg.get("run_id", "")
            ctrl = self.active_runs.get(run_id)
            if ctrl and not ctrl.stop_requested:
                ctrl.paused = True
                ctrl.pause_event.clear()
            elif run_id in self._queued_run_ids:
                flags = self._pending_run_flags.setdefault(run_id, {})
                if not flags.get("stop"):
                    flags["paused"] = True
        elif mtype == "resume_automation":
            run_id = msg.get("run_id", "")
            ctrl = self.active_runs.get(run_id)
            if ctrl and not ctrl.stop_requested:
                ctrl.paused = False
                ctrl.pause_event.set()
            elif run_id in self._queued_run_ids:
                flags = self._pending_run_flags.setdefault(run_id, {})
                if not flags.get("stop"):
                    flags["paused"] = False
        elif mtype == "stop_automation":
            run_id = msg.get("run_id", "")
            ctrl = self.active_runs.get(run_id)
            if ctrl:
                ctrl.stop_requested = True
                ctrl.paused = False
                ctrl.pause_event.set()
                if ctrl.current_case_task and not ctrl.current_case_task.done():
                    ctrl.current_case_task.cancel()
            elif run_id in self._queued_run_ids:
                flags = self._pending_run_flags.setdefault(run_id, {})
                flags["stop"] = True
                flags["paused"] = False
        elif mtype == "report_capture_response":
            req_id = msg.get("req_id", "")
            fut = self._capture_waiters.get(req_id)
            if fut and not fut.done():
                if msg.get("ok"):
                    fut.set_result(msg.get("data") or {})
                else:
                    fut.set_exception(RuntimeError(msg.get("error") or "Report capture failed"))
        elif mtype == "rt_response":
            req_id = msg.get("req_id", "")
            fut = self._rt_waiters.get(req_id)
            if fut and not fut.done():
                if msg.get("ok"):
                    fut.set_result(msg.get("data") or {})
                else:
                    fut.set_exception(RuntimeError(msg.get("error") or "RT command failed"))

    async def _activate_node(self, rn: RunningNode) -> None:
        rn.enabled = True
        rn.ctx._enabled = True
        await self.update_frame_filter(rn.node_id)
        if not rn.started:
            for fn, _ in rn.hooks["on_start"]:
                if not rn.enabled:
                    return
                res = fn(rn.ctx)
                if inspect.isawaitable(res):
                    await res
            if not rn.enabled:
                return
            rn.started = True

        if not rn.tasks:
            for fn, opts in rn.hooks["on_timer"]:
                period_sec = max(0.002, opts["period_ms"] / 1000.0)
                rn.tasks.append(asyncio.create_task(self._timer_loop(rn.node_id, fn, rn.ctx, period_sec)))

    async def _deactivate_node(self, rn: RunningNode) -> None:
        rn.enabled = False
        rn.ctx._enabled = False
        await self.update_frame_filter(rn.node_id)
        tasks = list(rn.tasks)
        rn.tasks.clear()
        for t in tasks:
            t.cancel()
        if tasks:
            await asyncio.gather(*tasks, return_exceptions=True)
        if rn.started:
            for fn, _ in rn.hooks["on_stop"]:
                try:
                    res = fn(rn.ctx)
                    if inspect.isawaitable(res):
                        await res
                except Exception:
                    await self.send_rpc({
                        "type": "log",
                        "node_id": rn.node_id,
                        "level": "error",
                        "message": f"on_stop error:\n{traceback.format_exc()}",
                    })
            rn.started = False

    async def set_node_enabled(self, node_id: str, enabled: bool) -> None:
        rn = self.nodes.get(node_id)
        if rn is None:
            return
        if enabled:
            if rn.enabled and rn.started:
                return
            try:
                await self._activate_node(rn)
            except Exception:
                await self.send_rpc({
                    "type": "log",
                    "node_id": node_id,
                    "level": "error",
                    "message": f"Failed to enable node {node_id}:\n{traceback.format_exc()}",
                })
        else:
            if not rn.enabled and not rn.tasks and not rn.started:
                return
            await self._deactivate_node(rn)

    async def update_node_buses(self, node_id: str, buses: List[str]) -> None:
        clean_buses = list(buses)
        rn = self.nodes.get(node_id)
        if rn is not None:
            rn.ctx.buses = clean_buses
        for ctx in self.auto_contexts.values():
            if ctx.node_id == node_id:
                ctx.buses = list(clean_buses)
        await self.update_frame_filter(node_id)

    async def start_ecu_node(self, desc: Dict[str, Any]) -> None:
        node_id = desc["node_id"]
        script_path = desc["script_path"]
        runtime = str(desc.get("runtime", "")).lower()
        if runtime == "rhai" or script_path.strip().lower().endswith(".rhai"):
            return
        buses = list(desc.get("buses", []))
        enabled = bool(desc.get("enabled", True))
        try:
            module = _load_fresh_module(
                self.project_dir,
                script_path,
                f"canx_user_ecu_{node_id}",
                purge_project_modules=False,
            )
            ecu_cls = None
            for _, obj in inspect.getmembers(module, inspect.isclass):
                if issubclass(obj, EcuNode) and obj is not EcuNode and obj.__name__ != "CustomNode":
                    ecu_cls = obj
                    break
            if ecu_cls is None:
                await self.send_rpc({
                    "type": "log",
                    "node_id": node_id,
                    "level": "warn",
                    "message": f"No EcuNode subclass found in {script_path}",
                })
                return

            instance = ecu_cls()
            ctx = Context(
                node_id=node_id,
                buses=buses,
                sysvars=self.sysvars,
                send_rpc=self.send_rpc,
                enabled=enabled,
                rt_cb=self.send_rt_command,
                filter_cb=self.update_frame_filter,
            )
            rn = RunningNode(node_id=node_id, instance=instance, ctx=ctx, enabled=enabled)
            self.nodes[node_id] = rn

            if enabled:
                await self._activate_node(rn)
            else:
                await self.update_frame_filter(node_id)

        except Exception:
            await self.send_rpc({
                "type": "log",
                "node_id": node_id,
                "level": "error",
                "message": f"Failed to start node {script_path}:\n{traceback.format_exc()}",
            })

    async def _timer_loop(self, node_id: str, fn: Any, ctx: Context, period_sec: float) -> None:
        try:
            loop = asyncio.get_running_loop()
            next_due = loop.time()
            while getattr(ctx, "_enabled", True):
                res = fn(ctx)
                if inspect.isawaitable(res):
                    await res
                if not getattr(ctx, "_enabled", True):
                    break
                next_due += period_sec
                now = loop.time()
                delay = next_due - now
                if delay > 0:
                    await asyncio.sleep(delay)
                else:
                    # If fallen behind by more than 2 periods, snap forward to avoid catch-up burst storms
                    if delay < -period_sec * 2.0:
                        next_due = now
                    await asyncio.sleep(0)
        except asyncio.CancelledError:
            pass
        except Exception:
            await self.send_rpc({
                "type": "log",
                "node_id": node_id,
                "level": "error",
                "message": f"Timer error:\n{traceback.format_exc()}",
            })

    async def dispatch_frame(self, rf: ReceivedFrame) -> None:
        for rn in list(self.nodes.values()):
            if not rn.enabled:
                continue
            if rf.bus_id not in rn.ctx.buses:
                continue
            rn.ctx._notify_frame(rf)
            for fn, opts in rn.hooks["on_message"]:
                if not rn.enabled:
                    break
                if opts.get("bus") and opts["bus"] != rf.bus_id:
                    continue
                if opts.get("message") and opts["message"] != rf.message_name:
                    continue
                if opts.get("can_id") is not None and opts["can_id"] != rf.id:
                    continue
                try:
                    res = fn(rn.ctx, rf)
                    if inspect.isawaitable(res):
                        asyncio.create_task(res)
                except Exception:
                    await self.send_rpc({
                        "type": "log",
                        "node_id": rn.node_id,
                        "level": "error",
                        "message": traceback.format_exc(),
                    })

        for ctx in list(self.auto_contexts.values()):
            if not getattr(ctx, "_enabled", True):
                continue
            if rf.bus_id not in ctx.buses:
                continue
            ctx._notify_frame(rf)

    async def dispatch_sysvar(self, name: str, val: Any) -> None:
        for rn in list(self.nodes.values()):
            if not rn.enabled:
                continue
            for fn, opts in rn.hooks["on_sysvar_change"]:
                if not rn.enabled:
                    break
                if opts.get("name") == name:
                    try:
                        res = fn(rn.ctx, val)
                        if inspect.isawaitable(res):
                            asyncio.create_task(res)
                    except Exception:
                        await self.send_rpc({
                            "type": "log",
                            "node_id": rn.node_id,
                            "level": "error",
                            "message": traceback.format_exc(),
                        })

    async def dispatch_port_rx(self, node_id: str, port: str, value: Any) -> None:
        rn = self.nodes.get(node_id)
        if rn is None or not rn.enabled:
            return
        rn.ctx._port_values[port] = value
        for fn, opts in rn.hooks["on_port"]:
            if not rn.enabled:
                break
            target_port = opts.get("port")
            if target_port == port or target_port == "*":
                try:
                    sig = inspect.signature(fn)
                    if len(sig.parameters) >= 3:
                        res = fn(rn.ctx, port, value)
                    else:
                        res = fn(rn.ctx, value)
                    if inspect.isawaitable(res):
                        asyncio.create_task(res)
                except Exception:
                    await self.send_rpc({
                        "type": "log",
                        "node_id": rn.node_id,
                        "level": "error",
                        "message": traceback.format_exc(),
                    })

    async def dispatch_ui_action(self, node_id: str, action: str, payload: Any) -> None:
        rn = self.nodes.get(node_id)
        if rn is None or not rn.enabled:
            return
        for fn, opts in rn.hooks["on_ui_action"]:
            if not rn.enabled:
                break
            target_act = opts.get("action")
            if target_act == action or target_act == "*":
                try:
                    sig = inspect.signature(fn)
                    if len(sig.parameters) >= 3:
                        res = fn(rn.ctx, action, payload)
                    else:
                        res = fn(rn.ctx, payload)
                    if inspect.isawaitable(res):
                        asyncio.create_task(res)
                except Exception:
                    await self.send_rpc({
                        "type": "log",
                        "node_id": rn.node_id,
                        "level": "error",
                        "message": traceback.format_exc(),
                    })

    async def run_automation_script(self, msg: Dict[str, Any], ctrl: ActiveAutomationRun) -> None:
        run_id = msg["run_id"]
        node_id = msg["node_id"]
        script_path = msg["script_path"]
        buses = msg.get("buses", [])
        requested_case_ids = msg.get("case_ids")
        stop_on_fail = bool(msg.get("stop_on_fail", False))

        suite_start_mono = time.monotonic()
        ctx = TestContext(
            node_id=node_id,
            buses=buses,
            sysvars=self.sysvars,
            send_rpc=self.send_rpc,
            run_id=run_id,
            suite_name=Path(script_path).stem,
            suite_start_mono=suite_start_mono,
            capture_cb=self.request_report_capture,
            rt_cb=self.send_rt_command,
            filter_cb=self.update_frame_filter,
        )
        self.auto_contexts[run_id] = ctx
        await self.update_frame_filter(node_id)

        passed_count = 0
        failed_count = 0
        aborted_count = 0
        executed_count = 0
        active_groups: List[TestGroup] = []

        async def _exit_groups_down_to(target_len: int) -> None:
            while len(active_groups) > target_len:
                grp = active_groups.pop()
                prev_phase = ctx._phase
                ctx._phase = "after_all"
                for hook in reversed(grp.after_all_hooks):
                    try:
                        await _invoke_maybe_async(hook, ctx)
                    except Exception:
                        ctx._record_step(
                            "error",
                            f"after_all hook failed in group '{grp.name}'",
                            traceback.format_exc(),
                            phase="after_all",
                        )
                ctx._phase = prev_phase

        try:
            # Hot-reload the test suite and its project helper modules on every run
            module = _load_fresh_module(
                self.project_dir,
                script_path,
                f"canx_user_auto_{run_id.replace('-', '_')}",
                purge_project_modules=True,
            )
            suite, is_legacy = _extract_test_suite(module, script_path)
            ctx.suite_name = suite.name

            all_cases = suite.iter_cases()
            if requested_case_ids is not None:
                wanted = set(requested_case_ids)
                selected_cases = [c for c in all_cases if c.id in wanted]
            else:
                selected_cases = list(all_cases)

            await self.send_rpc({
                "type": "test_suite_started",
                "run_id": run_id,
                "node_id": node_id,
                "suite_name": suite.name,
                "total_cases": len(selected_cases),
                "case_order": [c.id for c in selected_cases],
                "tree": suite.to_tree_list(),
            })

            # Flush any suite-level report metadata (suite.report.add_sut_info / etc.)
            for meta in getattr(getattr(suite, "report", None), "_meta_calls", []):
                await self.send_rpc({
                    "type": "test_report_meta",
                    "run_id": run_id,
                    "node_id": node_id,
                    "case_id": None,
                    "action": meta["action"],
                    "key": meta.get("key", ""),
                    "value": meta.get("value", ""),
                    "extra": meta.get("extra"),
                })

            if not selected_cases:
                await self.send_rpc({
                    "type": "automation_finished",
                    "run_id": run_id,
                    "node_id": node_id,
                    "passed": True,
                    "summary": "No test cases selected to execute.",
                    "stopped": False,
                    "total_cases": 0,
                    "passed_count": 0,
                    "failed_count": 0,
                    "aborted_count": 0,
                    "runtime_ms": 0,
                })
                return

            last_legacy_summary: Optional[str] = None

            for tc in selected_cases:
                if ctrl.stop_requested:
                    break

                # Cooperative case-boundary Pause / Resume
                if not ctrl.pause_event.is_set():
                    await self.send_rpc({
                        "type": "test_run_paused",
                        "run_id": run_id,
                        "node_id": node_id,
                        "paused": True,
                    })
                    await ctrl.pause_event.wait()
                    if ctrl.stop_requested:
                        break
                    await self.send_rpc({
                        "type": "test_run_paused",
                        "run_id": run_id,
                        "node_id": node_id,
                        "paused": False,
                    })

                ctx._set_active_case(tc.id, tc.name)
                case_start_mono = time.monotonic()
                case_start_ts = int(time.time() * 1000)

                await self.send_rpc({
                    "type": "test_case_started",
                    "run_id": run_id,
                    "node_id": node_id,
                    "case_id": tc.id,
                    "name": tc.name,
                    "group_path": tc.group_path,
                    "timestamp_ms": case_start_ts,
                    "description": tc.description,
                    "req_ids": list(tc.req_ids),
                    "tags": list(tc.tags),
                })

                verdict = "passed"
                case_summary = ""
                case_error: Optional[str] = None

                # Transition group lifecycle hooks (after_all for left groups, before_all for entered groups)
                target_chain = tc.group.ancestor_chain()
                common = 0
                while (
                    common < len(active_groups)
                    and common < len(target_chain)
                    and active_groups[common] is target_chain[common]
                ):
                    common += 1

                await _exit_groups_down_to(common)

                setup_failed = False
                for grp in target_chain[common:]:
                    active_groups.append(grp)
                    ctx._phase = "before_all"
                    for hook in grp.before_all_hooks:
                        try:
                            await _invoke_maybe_async(hook, ctx)
                        except Exception as exc:
                            setup_failed = True
                            verdict = "failed"
                            case_error = traceback.format_exc()
                            case_summary = f"FAIL (before_all in {grp.name}): {exc}"
                            ctx._record_step("fail", case_summary, case_error, phase="before_all")
                            break
                    if setup_failed:
                        break

                async def _execute_single_case(case_def: TestCaseDef) -> Any:
                    ctx._phase = "before_each"
                    for grp in target_chain:
                        for hook in grp.before_each_hooks:
                            await _invoke_maybe_async(hook, ctx)
                    try:
                        ctx._phase = "body"
                        if case_def.timeout_sec is not None and case_def.timeout_sec > 0:
                            return await asyncio.wait_for(
                                _invoke_maybe_async(case_def.fn, ctx),
                                timeout=case_def.timeout_sec,
                            )
                        return await _invoke_maybe_async(case_def.fn, ctx)
                    finally:
                        ctx._phase = "after_each"
                        for grp in reversed(target_chain):
                            for hook in reversed(grp.after_each_hooks):
                                try:
                                    await _invoke_maybe_async(hook, ctx)
                                except Exception:
                                    ctx._record_step(
                                        "error",
                                        f"after_each hook failed in group '{grp.name}'",
                                        traceback.format_exc(),
                                        phase="after_each",
                                    )
                        ctx._phase = "body"

                if not setup_failed:
                    case_task = asyncio.create_task(_execute_single_case(tc))
                    ctrl.current_case_task = case_task
                    try:
                        res = await case_task
                        if ctx._has_soft_fail:
                            verdict = "failed"
                            case_summary = f"FAIL: {'; '.join(ctx._fail_messages)}"
                            case_error = "\n".join(ctx._fail_messages)
                        else:
                            verdict = "passed"
                            case_summary = str(res) if res is not None else "PASS"
                            if is_legacy and res is not None:
                                last_legacy_summary = str(res)
                    except asyncio.CancelledError:
                        verdict = "aborted"
                        case_summary = "ABORTED: Stopped by user"
                        ctx._record_step("warn", case_summary)
                    except asyncio.TimeoutError:
                        verdict = "failed"
                        case_summary = f"FAIL: Testcase timed out after {tc.timeout_sec}s"
                        case_error = case_summary
                        ctx._record_step("fail", case_summary)
                    except TestAssertionError as exc:
                        verdict = "failed"
                        case_summary = f"FAIL: {exc}"
                        case_error = str(exc)
                    except AssertionError as exc:
                        verdict = "failed"
                        case_summary = f"FAIL: AssertionError: {exc}" if str(exc) else "FAIL: AssertionError"
                        case_error = traceback.format_exc()
                        ctx._record_step("fail", case_summary, case_error)
                    except Exception as exc:
                        verdict = "failed"
                        case_summary = f"FAIL: {exc}"
                        case_error = traceback.format_exc()
                        ctx._record_step("fail", case_summary, case_error)
                    finally:
                        ctrl.current_case_task = None

                await ctx._flush_steps()
                case_runtime_ms = max(0, int((time.monotonic() - case_start_mono) * 1000))
                executed_count += 1
                if verdict == "passed":
                    passed_count += 1
                elif verdict == "failed":
                    failed_count += 1
                elif verdict == "aborted":
                    aborted_count += 1

                await self.send_rpc({
                    "type": "test_case_finished",
                    "run_id": run_id,
                    "node_id": node_id,
                    "case_id": tc.id,
                    "name": tc.name,
                    "group_path": tc.group_path,
                    "verdict": verdict,
                    "runtime_ms": case_runtime_ms,
                    "summary": case_summary,
                    "error": case_error,
                    "timestamp_ms": int(time.time() * 1000),
                })

                if ctrl.stop_requested:
                    break
                if verdict == "failed" and stop_on_fail:
                    ctx._record_step("warn", "Stop on Fail active — halting remaining test cases.")
                    await ctx._flush_steps()
                    break

            await _exit_groups_down_to(0)
            await ctx._flush_steps()

            total_runtime_ms = max(0, int((time.monotonic() - suite_start_mono) * 1000))
            overall_passed = (failed_count == 0 and aborted_count == 0 and not ctrl.stop_requested)
            if is_legacy and last_legacy_summary and overall_passed:
                summary = last_legacy_summary
            elif ctrl.stop_requested:
                summary = (
                    f"STOPPED: {executed_count}/{len(selected_cases)} executed "
                    f"({passed_count} passed, {failed_count} failed, {aborted_count} aborted)"
                )
            elif overall_passed:
                summary = f"PASS: {passed_count}/{len(selected_cases)} test cases passed ({total_runtime_ms / 1000.0:.3f}s)"
            else:
                summary = (
                    f"FAIL: {failed_count} failed, {passed_count} passed out of "
                    f"{len(selected_cases)} selected ({total_runtime_ms / 1000.0:.3f}s)"
                )

            await self.send_rpc({
                "type": "automation_finished",
                "run_id": run_id,
                "node_id": node_id,
                "passed": overall_passed,
                "summary": summary,
                "stopped": ctrl.stop_requested,
                "total_cases": len(selected_cases),
                "passed_count": passed_count,
                "failed_count": failed_count,
                "aborted_count": aborted_count,
                "runtime_ms": total_runtime_ms,
            })
        except Exception as exc:
            await _exit_groups_down_to(0)
            tb = traceback.format_exc()
            ctx._record_step("error", f"Suite execution error: {exc}", tb)
            await ctx._flush_steps()
            await self.send_rpc({
                "type": "log",
                "node_id": node_id,
                "level": "error",
                "message": tb,
            })
            await self.send_rpc({
                "type": "automation_finished",
                "run_id": run_id,
                "node_id": node_id,
                "passed": False,
                "summary": f"FAIL: {exc}",
                "stopped": False,
                "total_cases": 0,
                "passed_count": passed_count,
                "failed_count": failed_count + 1,
                "aborted_count": aborted_count,
                "runtime_ms": max(0, int((time.monotonic() - suite_start_mono) * 1000)),
            })
        finally:
            self.auto_contexts.pop(run_id, None)
            self.active_runs.pop(run_id, None)
            await self.update_frame_filter(node_id)

    async def stop_all(self) -> None:
        # Cancel active automation suites cleanly
        for ctrl in list(self.active_runs.values()):
            ctrl.stop_requested = True
            ctrl.paused = False
            ctrl.pause_event.set()
            if ctrl.current_case_task and not ctrl.current_case_task.done():
                ctrl.current_case_task.cancel()
        for rn in list(self.nodes.values()):
            await self._deactivate_node(rn)
        self.nodes.clear()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=False)
    parser.add_argument("--project", type=str, required=True)
    parser.add_argument("--discover", type=str, required=False)
    parser.add_argument("--node-id", type=str, default="test_module")
    args = parser.parse_args()

    project_dir = Path(args.project).resolve()
    os.chdir(project_dir)
    if str(project_dir) not in sys.path:
        sys.path.insert(0, str(project_dir))

    if args.discover:
        run_discovery_cli(project_dir, args.discover, args.node_id)
        return

    if args.port is None:
        parser.error("--port is required unless --discover is specified")

    worker = CanxWorker(port=args.port, project_dir=project_dir)
    asyncio.run(worker.run())


if __name__ == "__main__":
    main()
