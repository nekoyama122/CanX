"""
CanX Python Worker Host — runs isolated ECU simulation nodes and automation test scripts,
communicating with the Rust Core Engine over local TCP JSON-Lines.
"""
from __future__ import annotations

import argparse
import asyncio
import importlib.util
import inspect
import json
import os
import sys
import traceback
from pathlib import Path
from typing import Any, Dict, List

from canx_sdk import Context, EcuNode, ReceivedFrame, _apply_local_sysvar, decode_sysvar


class RunningNode:
    def __init__(self, node_id: str, instance: EcuNode, ctx: Context):
        self.node_id = node_id
        self.instance = instance
        self.ctx = ctx
        self.hooks = instance.collect_hooks()
        self.tasks: List[asyncio.Task[Any]] = []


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

    async def send_rpc(self, payload: Dict[str, Any]) -> None:
        if self.writer is None:
            return
        line = (json.dumps(payload) + "\n").encode("utf-8")
        async with self.write_lock:
            self.writer.write(line)
            await self.writer.drain()

    async def run(self) -> None:
        self.reader, self.writer = await asyncio.open_connection("127.0.0.1", self.port)
        await self.send_rpc({"type": "ready"})

        assert self.reader is not None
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

        await self.stop_all()

    async def handle_message(self, msg: Dict[str, Any]) -> None:
        mtype = msg.get("type")
        if mtype == "start_nodes":
            await self.stop_all()
            raw_svs = msg.get("sysvars", {})
            self.sysvars = {k: decode_sysvar(v) for k, v in raw_svs.items()}
            for desc in msg.get("nodes", []):
                await self.start_ecu_node(desc)
        elif mtype == "stop_all":
            await self.stop_all()
        elif mtype == "frame_rx":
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
            )
            await self.dispatch_frame(rf)
        elif mtype == "sysvar_changed":
            name = msg["name"]
            val = decode_sysvar(msg["value"])
            _apply_local_sysvar(self.sysvars, name, val)
            await self.dispatch_sysvar(name, val)
        elif mtype == "run_automation":
            asyncio.create_task(self.run_automation_script(msg))
        elif mtype == "port_rx":
            await self.dispatch_port_rx(msg["node_id"], msg["port"], msg.get("value"))
        elif mtype == "ui_action":
            await self.dispatch_ui_action(msg["node_id"], msg["action"], msg.get("payload"))

    def _load_module(self, script_path: str, mod_tag: str) -> Any:
        p = Path(script_path)
        if not p.is_absolute():
            p = self.project_dir / p
        spec = importlib.util.spec_from_file_location(f"canx_user_{mod_tag}", str(p))
        if spec is None or spec.loader is None:
            raise ImportError(f"Cannot load script: {p}")
        module = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = module
        spec.loader.exec_module(module)
        return module

    async def start_ecu_node(self, desc: Dict[str, Any]) -> None:
        node_id = desc["node_id"]
        script_path = desc["script_path"]
        buses = desc.get("buses", [])
        try:
            module = self._load_module(script_path, node_id)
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
            ctx = Context(node_id=node_id, buses=buses, sysvars=self.sysvars, send_rpc=self.send_rpc)
            rn = RunningNode(node_id=node_id, instance=instance, ctx=ctx)
            self.nodes[node_id] = rn

            for fn, _ in rn.hooks["on_start"]:
                res = fn(ctx)
                if inspect.isawaitable(res):
                    await res

            for fn, opts in rn.hooks["on_timer"]:
                period_sec = max(0.002, opts["period_ms"] / 1000.0)
                rn.tasks.append(asyncio.create_task(self._timer_loop(node_id, fn, ctx, period_sec)))

        except Exception:
            await self.send_rpc({
                "type": "log",
                "node_id": node_id,
                "level": "error",
                "message": f"Failed to start node {script_path}:\n{traceback.format_exc()}",
            })

    async def _timer_loop(self, node_id: str, fn: Any, ctx: Context, period_sec: float) -> None:
        try:
            while True:
                res = fn(ctx)
                if inspect.isawaitable(res):
                    await res
                await asyncio.sleep(period_sec)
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
            if rn.ctx.buses and rf.bus_id not in rn.ctx.buses:
                continue
            rn.ctx._notify_frame(rf)
            for fn, opts in rn.hooks["on_message"]:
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
            ctx._notify_frame(rf)

    async def dispatch_sysvar(self, name: str, val: Any) -> None:
        for rn in list(self.nodes.values()):
            for fn, opts in rn.hooks["on_sysvar_change"]:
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
        if rn is None:
            return
        rn.ctx._port_values[port] = value
        for fn, opts in rn.hooks["on_port"]:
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
        if rn is None:
            return
        for fn, opts in rn.hooks["on_ui_action"]:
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

    async def run_automation_script(self, msg: Dict[str, Any]) -> None:
        run_id = msg["run_id"]
        node_id = msg["node_id"]
        script_path = msg["script_path"]
        buses = msg.get("buses", [])
        ctx = Context(node_id=node_id, buses=buses, sysvars=self.sysvars, send_rpc=self.send_rpc)
        self.auto_contexts[run_id] = ctx
        try:
            module = self._load_module(script_path, f"auto_{run_id}")
            entry = getattr(module, "run", None) or getattr(module, "main", None)
            if entry is None:
                raise RuntimeError(f"Automation script {script_path} must define `async def run(ctx)` or `def run(ctx)`")
            res = entry(ctx)
            if inspect.isawaitable(res):
                res = await res
            summary = str(res) if res is not None else "PASS: Automation script completed without errors"
            await self.send_rpc({
                "type": "automation_finished",
                "run_id": run_id,
                "node_id": node_id,
                "passed": True,
                "summary": summary,
            })
        except Exception as exc:
            await self.send_rpc({
                "type": "log",
                "node_id": node_id,
                "level": "error",
                "message": traceback.format_exc(),
            })
            await self.send_rpc({
                "type": "automation_finished",
                "run_id": run_id,
                "node_id": node_id,
                "passed": False,
                "summary": f"FAIL: {exc}",
            })
        finally:
            self.auto_contexts.pop(run_id, None)

    async def stop_all(self) -> None:
        for rn in list(self.nodes.values()):
            for t in rn.tasks:
                t.cancel()
            for fn, _ in rn.hooks["on_stop"]:
                try:
                    res = fn(rn.ctx)
                    if inspect.isawaitable(res):
                        await res
                except Exception:
                    pass
        self.nodes.clear()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--project", type=str, required=True)
    args = parser.parse_args()

    project_dir = Path(args.project).resolve()
    os.chdir(project_dir)
    if str(project_dir) not in sys.path:
        sys.path.insert(0, str(project_dir))

    worker = CanxWorker(port=args.port, project_dir=project_dir)
    asyncio.run(worker.run())


if __name__ == "__main__":
    main()
