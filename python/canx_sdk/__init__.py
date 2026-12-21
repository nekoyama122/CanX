"""
CanX Python SDK — Write CANoe-style ECU Network Nodes and Automation Scripts in pure Python.
"""
from __future__ import annotations

import asyncio
import inspect
from dataclasses import dataclass, field
from typing import Any, Awaitable, Callable, Dict, List, Optional


# --- Decorators (CAPL-inspired, modern async Python) ---

def on_start(fn: Callable[..., Any]) -> Callable[..., Any]:
    setattr(fn, "_canx_hook", ("on_start", {}))
    return fn


def on_stop(fn: Callable[..., Any]) -> Callable[..., Any]:
    setattr(fn, "_canx_hook", ("on_stop", {}))
    return fn


def on_timer(period_ms: float, name: Optional[str] = None) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        setattr(fn, "_canx_hook", ("on_timer", {"period_ms": float(period_ms), "name": name or fn.__name__}))
        return fn
    return decorator


def on_message(
    bus: Optional[str] = None,
    message: Optional[str] = None,
    can_id: Optional[int] = None,
) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        setattr(
            fn,
            "_canx_hook",
            ("on_message", {"bus": bus, "message": message, "can_id": can_id}),
        )
        return fn
    return decorator


def on_sysvar_change(name: str) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        setattr(fn, "_canx_hook", ("on_sysvar_change", {"name": name}))
        return fn
    return decorator


def on_port(port: str) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Triggered when a connected upstream module emits data into this module's input port."""
    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        setattr(fn, "_canx_hook", ("on_port", {"port": port}))
        return fn
    return decorator


def on_ui_action(action: str) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Triggered when this module's custom HTML/Panel UI dispatches a named action."""
    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        setattr(fn, "_canx_hook", ("on_ui_action", {"action": action}))
        return fn
    return decorator


@dataclass
class ReceivedFrame:
    timestamp_us: int
    bus_id: str
    channel: int
    id: int
    is_extended: bool
    is_fd: bool
    dlc: int
    data: List[int]
    message_name: Optional[str] = None
    signals: Dict[str, float] = field(default_factory=dict)

    def sig(self, name: str, default: float = 0.0) -> float:
        return self.signals.get(name, default)


class BusHandle:
    def __init__(self, ctx: "Context", bus_id: str):
        self._ctx = ctx
        self.bus_id = bus_id

    async def send_frame(
        self,
        can_id: int,
        data: List[int] | bytes,
        is_extended: bool = False,
        is_fd: bool = False,
    ) -> None:
        raw = list(data)
        await self._ctx._send_rpc({
            "type": "send_frame",
            "node_id": self._ctx.node_id,
            "bus_id": self.bus_id,
            "id": int(can_id),
            "data": raw,
            "is_extended": bool(is_extended),
            "is_fd": bool(is_fd),
        })

    async def send_signal(self, message: str, **signals: float) -> None:
        await self._ctx._send_rpc({
            "type": "send_signal",
            "node_id": self._ctx.node_id,
            "bus_id": self.bus_id,
            "message": message,
            "signals": {k: float(v) for k, v in signals.items()},
        })


class SysVarClient:
    """Global System Variable client supporting scalar values, nested structs, dot-paths, and groups."""
    def __init__(self, ctx: "Context"):
        self._ctx = ctx

    def get(self, name: str, default: Any = None) -> Any:
        if name in self._ctx._sysvars:
            return self._ctx._sysvars[name]
        # Support dot-path lookup into struct SysVars, e.g. "Powertrain::MotorState.rpm"
        if "." in name:
            root, rest = name.split(".", 1)
            cur = self._ctx._sysvars.get(root)
            for part in rest.split("."):
                if isinstance(cur, dict) and part in cur:
                    cur = cur[part]
                else:
                    return default
            return cur
        return default

    def all(self) -> Dict[str, Any]:
        return dict(self._ctx._sysvars)

    def group(self, group_name: str) -> Dict[str, Any]:
        prefix = f"{group_name}::"
        return {
            k: v
            for k, v in self._ctx._sysvars.items()
            if self._ctx._sysvar_groups.get(k) == group_name or k.startswith(prefix)
        }

    async def set(self, name: str, value: Any) -> None:
        _apply_local_sysvar(self._ctx._sysvars, name, value)
        encoded = _encode_sysvar(value)
        await self._ctx._send_rpc({
            "type": "set_sysvar",
            "node_id": self._ctx.node_id,
            "name": name,
            "value": encoded,
        })


class LoggerClient:
    def __init__(self, ctx: "Context"):
        self._ctx = ctx

    async def _emit(self, level: str, msg: str) -> None:
        await self._ctx._send_rpc({
            "type": "log",
            "node_id": self._ctx.node_id,
            "level": level,
            "message": str(msg),
        })

    def info(self, msg: str) -> None:
        asyncio.create_task(self._emit("info", msg))

    def warn(self, msg: str) -> None:
        asyncio.create_task(self._emit("warn", msg))

    def error(self, msg: str) -> None:
        asyncio.create_task(self._emit("error", msg))


class PortClient:
    """Emit values to output ports or read the latest value received on an input port."""
    def __init__(self, ctx: "Context"):
        self._ctx = ctx

    def get(self, port: str, default: Any = None) -> Any:
        return self._ctx._port_values.get(port, default)

    async def emit(self, port: str, value: Any) -> None:
        self._ctx._port_values[port] = value
        await self._ctx._send_rpc({
            "type": "emit_port",
            "node_id": self._ctx.node_id,
            "port": port,
            "value": value,
        })


class UiClient:
    """Push arbitrary JSON state snapshots to this module's custom UI window."""
    def __init__(self, ctx: "Context"):
        self._ctx = ctx

    async def push(self, state: Any) -> None:
        await self._ctx._send_rpc({
            "type": "push_ui_state",
            "node_id": self._ctx.node_id,
            "state": state,
        })


class Context:
    """Execution context injected into every ECU node, Custom module, and Automation script."""

    def __init__(
        self,
        node_id: str,
        buses: List[str],
        sysvars: Dict[str, Any],
        send_rpc: Callable[[Dict[str, Any]], Awaitable[None]],
        sysvar_groups: Optional[Dict[str, str]] = None,
    ):
        self.node_id = node_id
        self.buses = buses
        self._sysvars = sysvars
        self._sysvar_groups = sysvar_groups if sysvar_groups is not None else {}
        self._port_values: Dict[str, Any] = {}
        self._send_rpc = send_rpc
        self.sysvar = SysVarClient(self)
        self.log = LoggerClient(self)
        self.port = PortClient(self)
        self.ui = UiClient(self)
        self._frame_waiters: List[asyncio.Future[ReceivedFrame]] = []

    def bus(self, bus_id: Optional[str] = None) -> BusHandle:
        target = bus_id or (self.buses[0] if self.buses else "bus_live_1")
        return BusHandle(self, target)

    async def sleep_ms(self, ms: float) -> None:
        await asyncio.sleep(ms / 1000.0)

    def _notify_frame(self, frame: ReceivedFrame) -> None:
        pending = []
        for fut in self._frame_waiters:
            if not fut.done():
                fut.set_result(frame)
            else:
                pending.append(fut)
        self._frame_waiters = [f for f in self._frame_waiters if not f.done()]

    async def wait_for_signal(
        self,
        message: str,
        signal: str,
        predicate: Callable[[float], bool],
        timeout_sec: float = 5.0,
        bus_id: Optional[str] = None,
    ) -> float:
        loop = asyncio.get_running_loop()
        deadline = loop.time() + timeout_sec
        while True:
            remaining = deadline - loop.time()
            if remaining <= 0:
                raise TimeoutError(f"Timed out waiting for {message}.{signal}")
            fut: asyncio.Future[ReceivedFrame] = loop.create_future()
            self._frame_waiters.append(fut)
            frame = await asyncio.wait_for(fut, timeout=remaining)
            if bus_id and frame.bus_id != bus_id:
                continue
            if frame.message_name == message and signal in frame.signals:
                val = frame.signals[signal]
                if predicate(val):
                    return val


class EcuNode:
    """Base class for CanX Python ECU Network Nodes and Custom Modules."""

    def collect_hooks(self) -> Dict[str, List[tuple[Callable[..., Any], Dict[str, Any]]]]:
        hooks: Dict[str, List[tuple[Callable[..., Any], Dict[str, Any]]]] = {
            "on_start": [],
            "on_stop": [],
            "on_timer": [],
            "on_message": [],
            "on_sysvar_change": [],
            "on_port": [],
            "on_ui_action": [],
        }
        for _, member in inspect.getmembers(self, predicate=inspect.ismethod):
            meta = getattr(member, "_canx_hook", None)
            if meta:
                kind, opts = meta
                hooks[kind].append((member, opts))
        return hooks


class CustomNode(EcuNode):
    """Alias base class for CanX Custom Modules with custom ports and custom UI."""
    pass


def _apply_local_sysvar(store: Dict[str, Any], name: str, value: Any) -> None:
    if "." in name and name not in store:
        root, rest = name.split(".", 1)
        cur = store.get(root)
        if isinstance(cur, dict):
            parts = rest.split(".")
            for part in parts[:-1]:
                nxt = cur.get(part)
                if not isinstance(nxt, dict):
                    nxt = {}
                    cur[part] = nxt
                cur = nxt
            cur[parts[-1]] = value
            return
    store[name] = value


def _encode_sysvar(value: Any) -> Dict[str, Any]:
    if isinstance(value, bool):
        return {"type": "bool", "value": value}
    if isinstance(value, int):
        return {"type": "int", "value": value}
    if isinstance(value, float):
        return {"type": "float", "value": value}
    if isinstance(value, (bytes, bytearray)):
        return {"type": "bytes", "value": list(value)}
    if isinstance(value, dict):
        return {"type": "struct", "value": {str(k): _encode_sysvar(v) for k, v in value.items()}}
    return {"type": "string", "value": str(value)}


def decode_sysvar(payload: Dict[str, Any]) -> Any:
    t = payload.get("type")
    v = payload.get("value")
    if t == "bytes" and isinstance(v, list):
        return bytes(v)
    if t == "struct" and isinstance(v, dict):
        return {k: decode_sysvar(fv) for k, fv in v.items()}
    return v
