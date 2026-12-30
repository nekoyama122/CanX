"""
CanX Python SDK — Write CANoe-style ECU Network Nodes, Custom Modules, and
Multi-Case Automation Test Suites in pure Python.
"""
from __future__ import annotations

import asyncio
import base64
from contextlib import contextmanager
import inspect
from pathlib import Path
import re
import time
from dataclasses import dataclass, field
from typing import Any, Awaitable, Callable, Dict, Iterator, List, Optional, Sequence, Tuple, Union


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
    hw_timestamp_ns: Optional[int] = None

    def sig(self, name: str, default: float = 0.0) -> float:
        return self.signals.get(name, default)


class BusHandle:
    def __init__(self, ctx: "Context", bus_id: str, connected: bool = True):
        self._ctx = ctx
        self.bus_id = bus_id
        self._connected = bool(connected)

    def _is_tx_allowed(self) -> bool:
        if not self._connected:
            return False
        if not getattr(self._ctx, "_enabled", True):
            return False
        return self.bus_id in self._ctx.buses

    async def _warn_blocked_tx(self) -> None:
        if not getattr(self._ctx, "_enabled", True):
            reason = "module is disabled"
        else:
            reason = "module is not connected to CAN bus"
        await self._ctx._send_rpc({
            "type": "log",
            "node_id": self._ctx.node_id,
            "level": "warn",
            "message": f"[disconnected] ignored TX on {self.bus_id}: {reason}",
        })

    async def send_frame(
        self,
        can_id: int,
        data: List[int] | bytes,
        is_extended: bool = False,
        is_fd: bool = False,
    ) -> None:
        if not self._is_tx_allowed():
            await self._warn_blocked_tx()
            return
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
        if not self._is_tx_allowed():
            await self._warn_blocked_tx()
            return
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


class RtCyclicClient:
    """Real-time engine cyclic TX + E2E + fault-injection client (`ctx.rt.cyclic`)."""

    def __init__(self, client: "RtClient"):
        self._client = client

    async def start(
        self,
        bus_id: str,
        can_id: int,
        data: Optional[Union[List[int], bytes, bytearray]] = None,
        *,
        message: Optional[str] = None,
        signals: Optional[Dict[str, float]] = None,
        period_ms: Optional[float] = None,
        period_us: Optional[int] = None,
        is_extended: bool = False,
        is_fd: bool = False,
        brs: bool = False,
        e2e: Optional[Dict[str, Any]] = None,
        max_count: Optional[int] = None,
        id: Optional[str] = None,
    ) -> str:
        if period_us is not None:
            resolved_period_us = max(1, int(period_us))
        elif period_ms is not None:
            resolved_period_us = max(1, int(round(float(period_ms) * 1000.0)))
        else:
            resolved_period_us = 10_000

        if message is not None and signals is not None:
            payload: Dict[str, Any] = {
                "kind": "signals",
                "message": str(message),
                "signals": {str(k): float(v) for k, v in signals.items()},
            }
        else:
            payload = {
                "kind": "raw",
                "data": [int(b) & 0xFF for b in (data or [])],
            }

        params: Dict[str, Any] = {
            "bus_id": str(bus_id),
            "can_id": int(can_id),
            "is_extended": bool(is_extended),
            "is_fd": bool(is_fd),
            "brs": bool(brs),
            "period_us": resolved_period_us,
            "payload": payload,
        }
        if id is not None:
            params["id"] = str(id)
        if e2e is not None:
            params["e2e"] = e2e
        if max_count is not None:
            params["max_count"] = int(max_count)

        res = await self._client._call("cyclic.start", params)
        return str(res.get("task_id") or res.get("id") or "")

    async def update(
        self,
        task_id: str,
        *,
        data: Optional[Union[List[int], bytes, bytearray]] = None,
        signals: Optional[Dict[str, float]] = None,
        period_ms: Optional[float] = None,
        period_us: Optional[int] = None,
    ) -> None:
        params: Dict[str, Any] = {"task_id": str(task_id)}
        if data is not None:
            params["data"] = [int(b) & 0xFF for b in data]
        if signals is not None:
            params["signals"] = {str(k): float(v) for k, v in signals.items()}
        if period_us is not None:
            params["period_us"] = max(1, int(period_us))
        elif period_ms is not None:
            params["period_us"] = max(1, int(round(float(period_ms) * 1000.0)))
        await self._client._call("cyclic.update", params)

    async def inject_fault(
        self,
        task_id: str,
        kind: str = "none",
        *,
        count: Optional[int] = None,
        xor_mask: Optional[int] = None,
        delta: Optional[int] = None,
    ) -> None:
        fault: Dict[str, Any] = {"kind": str(kind)}
        if count is not None:
            fault["count"] = int(count)
        if xor_mask is not None:
            fault["xor_mask"] = int(xor_mask) & 0xFF
        if delta is not None:
            fault["delta"] = int(delta)
        await self._client._call("cyclic.inject_fault", {"task_id": str(task_id), "fault": fault})

    async def pause(self, task_id: str) -> None:
        await self._client._call("cyclic.pause", {"task_id": str(task_id)})

    async def resume(self, task_id: str) -> None:
        await self._client._call("cyclic.resume", {"task_id": str(task_id)})

    async def stop(self, task_id: str) -> None:
        await self._client._call("cyclic.stop", {"task_id": str(task_id)})


class RtTriggerClient:
    """Real-time zero-IPC TriggerEngine client (`ctx.rt.trigger`)."""

    def __init__(self, client: "RtClient"):
        self._client = client

    async def add(
        self,
        condition: Dict[str, Any],
        action: Dict[str, Any],
        *,
        delay_us: int = 0,
        delay_ms: Optional[float] = None,
        one_shot: bool = False,
        cooldown_us: int = 0,
        enabled: bool = True,
        name: Optional[str] = None,
        id: Optional[str] = None,
    ) -> str:
        resolved_delay_us = int(round(float(delay_ms) * 1000.0)) if delay_ms is not None else int(delay_us)
        params: Dict[str, Any] = {
            "condition": condition,
            "action": action,
            "delay_us": max(0, resolved_delay_us),
            "one_shot": bool(one_shot),
            "cooldown_us": max(0, int(cooldown_us)),
            "enabled": bool(enabled),
        }
        if id is not None:
            params["id"] = str(id)
        if name is not None:
            params["name"] = str(name)
        res = await self._client._call("trigger.add", params)
        return str(res.get("trigger_id") or res.get("id") or "")

    async def stats(self, trigger_id: str) -> Dict[str, Any]:
        return await self._client._call("trigger.stats", {"trigger_id": str(trigger_id)})

    async def remove(self, trigger_id: str) -> None:
        await self._client._call("trigger.remove", {"trigger_id": str(trigger_id)})


class RtMonitorClient:
    """Real-time hardware-timestamp TimingMonitor client (`ctx.rt.monitor`)."""

    def __init__(self, client: "RtClient"):
        self._client = client

    async def cycle(
        self,
        bus_id: str,
        can_id: int,
        expected_period_ms: Optional[float] = None,
        *,
        expected_period_us: Optional[int] = None,
        tolerance_pct: float = 10.0,
        id: Optional[str] = None,
    ) -> str:
        if expected_period_us is not None:
            resolved_period_us = max(1, int(expected_period_us))
        elif expected_period_ms is not None:
            resolved_period_us = max(1, int(round(float(expected_period_ms) * 1000.0)))
        else:
            resolved_period_us = 10_000
        params: Dict[str, Any] = {
            "bus_id": str(bus_id),
            "can_id": int(can_id),
            "expected_period_us": resolved_period_us,
            "tolerance_pct": float(tolerance_pct),
        }
        if id is not None:
            params["id"] = str(id)
        res = await self._client._call("monitor.cycle", params)
        return str(res.get("monitor_id") or res.get("id") or "")

    async def cycle_stats(self, monitor_id: str) -> Dict[str, Any]:
        return await self._client._call("monitor.cycle_stats", {"monitor_id": str(monitor_id)})

    async def latency(
        self,
        req_bus_id: str,
        req_id: int,
        resp_bus_id: str,
        resp_id: int,
        *,
        timeout_ms: float = 1000.0,
        timeout_us: Optional[int] = None,
        req_byte_filter: Optional[Dict[str, Any]] = None,
        resp_byte_filter: Optional[Dict[str, Any]] = None,
        id: Optional[str] = None,
    ) -> str:
        resolved_timeout_us = (
            max(1, int(timeout_us))
            if timeout_us is not None
            else max(1, int(round(float(timeout_ms) * 1000.0)))
        )
        params: Dict[str, Any] = {
            "req_bus_id": str(req_bus_id),
            "req_id": int(req_id),
            "resp_bus_id": str(resp_bus_id),
            "resp_id": int(resp_id),
            "timeout_us": resolved_timeout_us,
        }
        if req_byte_filter is not None:
            params["req_byte_filter"] = req_byte_filter
        if resp_byte_filter is not None:
            params["resp_byte_filter"] = resp_byte_filter
        if id is not None:
            params["id"] = str(id)
        res = await self._client._call("monitor.latency", params)
        return str(res.get("monitor_id") or res.get("id") or "")

    async def latency_stats(self, monitor_id: str) -> Dict[str, Any]:
        return await self._client._call("monitor.latency_stats", {"monitor_id": str(monitor_id)})

    async def remove(self, monitor_id: str) -> None:
        await self._client._call("monitor.remove", {"monitor_id": str(monitor_id)})


class RtIsoTpClient:
    """Real-time ISO 15765-2 (ISO-TP) transport client (`ctx.rt.isotp`)."""

    def __init__(self, client: "RtClient"):
        self._client = client

    async def send(
        self,
        bus_id: str,
        tx_id: int,
        rx_id: int,
        data: Union[bytes, bytearray, Sequence[int]],
        *,
        is_extended: bool = False,
        is_fd: bool = False,
        brs: bool = False,
        stmin_ms: float = 0.0,
        bs: int = 0,
        padding_byte: Optional[int] = 0xAA,
        n_bs_timeout_ms: int = 1000,
        n_cr_timeout_ms: int = 1000,
    ) -> None:
        params: Dict[str, Any] = {
            "bus_id": str(bus_id),
            "tx_id": int(tx_id),
            "rx_id": int(rx_id),
            "data": [int(b) & 0xFF for b in data],
            "is_extended": bool(is_extended),
            "is_fd": bool(is_fd),
            "brs": bool(brs),
            "stmin_ms": float(stmin_ms),
            "bs": int(bs),
            "padding_byte": (int(padding_byte) & 0xFF) if padding_byte is not None else None,
            "n_bs_timeout_ms": int(n_bs_timeout_ms),
            "n_cr_timeout_ms": int(n_cr_timeout_ms),
        }
        await self._client._call("isotp.send", params)

    async def request(
        self,
        bus_id: str,
        tx_id: int,
        rx_id: int,
        data: Union[bytes, bytearray, Sequence[int]],
        *,
        timeout_ms: float = 2000.0,
        is_extended: bool = False,
        is_fd: bool = False,
        brs: bool = False,
        stmin_ms: float = 0.0,
        bs: int = 0,
        padding_byte: Optional[int] = 0xAA,
        n_bs_timeout_ms: int = 1000,
        n_cr_timeout_ms: int = 1000,
    ) -> bytes:
        params: Dict[str, Any] = {
            "bus_id": str(bus_id),
            "tx_id": int(tx_id),
            "rx_id": int(rx_id),
            "data": [int(b) & 0xFF for b in data],
            "timeout_ms": max(1, int(round(float(timeout_ms)))),
            "is_extended": bool(is_extended),
            "is_fd": bool(is_fd),
            "brs": bool(brs),
            "stmin_ms": float(stmin_ms),
            "bs": int(bs),
            "padding_byte": (int(padding_byte) & 0xFF) if padding_byte is not None else None,
            "n_bs_timeout_ms": int(n_bs_timeout_ms),
            "n_cr_timeout_ms": int(n_cr_timeout_ms),
        }
        res = await self._client._call("isotp.request", params)
        payload = res.get("payload", [])
        if isinstance(payload, (bytes, bytearray)):
            return bytes(payload)
        return bytes(int(b) & 0xFF for b in payload)


class RtClient:
    """Real-time engine facade (`ctx.rt`) bound to an owner lifecycle (`node:<id>` or `auto:<run_id>`)."""

    def __init__(
        self,
        owner_id: str,
        rt_cb: Optional[Callable[[str, str, Dict[str, Any]], Awaitable[Dict[str, Any]]]] = None,
    ):
        self.owner_id = owner_id
        self._rt_cb = rt_cb
        self.cyclic = RtCyclicClient(self)
        self.trigger = RtTriggerClient(self)
        self.monitor = RtMonitorClient(self)
        self.isotp = RtIsoTpClient(self)

    async def _call(self, op: str, params: Optional[Dict[str, Any]] = None) -> Dict[str, Any]:
        if self._rt_cb is None:
            raise RuntimeError("Real-time engine client (ctx.rt) is not available in this execution context")
        res = await self._rt_cb(self.owner_id, op, params or {})
        return res if isinstance(res, dict) else {}


class Context:
    """Execution context injected into every ECU node, Custom module, and Automation script."""

    def __init__(
        self,
        node_id: str,
        buses: List[str],
        sysvars: Dict[str, Any],
        send_rpc: Callable[[Dict[str, Any]], Awaitable[None]],
        sysvar_groups: Optional[Dict[str, str]] = None,
        enabled: bool = True,
        rt_cb: Optional[Callable[[str, str, Dict[str, Any]], Awaitable[Dict[str, Any]]]] = None,
        filter_cb: Optional[Callable[[str], Awaitable[None]]] = None,
    ):
        self.node_id = node_id
        self.buses = list(buses)
        self._enabled = bool(enabled)
        self._sysvars = sysvars
        self._sysvar_groups = sysvar_groups if sysvar_groups is not None else {}
        self._port_values: Dict[str, Any] = {}
        self._send_rpc = send_rpc
        self._rt_cb = rt_cb
        self._filter_cb = filter_cb
        self.sysvar = SysVarClient(self)
        self.log = LoggerClient(self)
        self.port = PortClient(self)
        self.ui = UiClient(self)
        self.rt = RtClient(f"node:{node_id}", rt_cb)
        self._frame_waiters: List[Tuple[Callable[[ReceivedFrame], Tuple[bool, Any]], asyncio.Future[Any]]] = []

    def bus(self, bus_id: Optional[str] = None) -> BusHandle:
        if not self._enabled:
            target = bus_id if bus_id is not None else (self.buses[0] if self.buses else "<unconnected>")
            return BusHandle(self, target, connected=False)
        if bus_id is None:
            if not self.buses:
                return BusHandle(self, "<unconnected>", connected=False)
            return BusHandle(self, self.buses[0], connected=True)
        if bus_id not in self.buses:
            return BusHandle(self, bus_id, connected=False)
        return BusHandle(self, bus_id, connected=True)

    async def sleep_ms(self, ms: float) -> None:
        await asyncio.sleep(ms / 1000.0)

    def _notify_frame(self, frame: ReceivedFrame) -> None:
        if not getattr(self, "_enabled", True):
            return
        if frame.bus_id not in self.buses:
            return
        if not self._frame_waiters:
            return
        remaining: List[Tuple[Callable[[ReceivedFrame], Tuple[bool, Any]], asyncio.Future[Any]]] = []
        for matcher, fut in self._frame_waiters:
            if fut.done():
                continue
            try:
                matched, result = matcher(frame)
            except Exception as exc:
                fut.set_exception(exc)
                continue
            if matched:
                fut.set_result(result)
            else:
                remaining.append((matcher, fut))
        self._frame_waiters = remaining

    async def wait_for_signal(
        self,
        message: str,
        signal: str,
        predicate: Callable[[float], bool],
        timeout_sec: float = 5.0,
        bus_id: Optional[str] = None,
    ) -> float:
        loop = asyncio.get_running_loop()
        fut: asyncio.Future[float] = loop.create_future()

        def _matcher(frame: ReceivedFrame) -> Tuple[bool, Any]:
            if not getattr(self, "_enabled", True):
                return False, None
            if frame.bus_id not in self.buses:
                return False, None
            if bus_id and frame.bus_id != bus_id:
                return False, None
            if frame.message_name == message and signal in frame.signals:
                val = frame.signals[signal]
                if predicate(val):
                    return True, val
            return False, None

        entry = (_matcher, fut)
        self._frame_waiters.append(entry)
        if self._filter_cb is not None:
            await self._filter_cb(self.node_id)
        try:
            return await asyncio.wait_for(fut, timeout=timeout_sec)
        except asyncio.TimeoutError:
            raise TimeoutError(f"Timed out waiting for {message}.{signal}") from None
        finally:
            if entry in self._frame_waiters:
                self._frame_waiters.remove(entry)
            if self._filter_cb is not None:
                try:
                    await asyncio.shield(self._filter_cb(self.node_id))
                except (asyncio.CancelledError, Exception):
                    pass


# --- CANoe-style Test Suite & TestContext API ---

class TestAssertionError(AssertionError):
    """Raised when a fatal test expectation or ctx.fail() fails."""
    pass


class _TestLoggerClient(LoggerClient):
    """Forwards ctx.log.* calls to both global Console Logs and the Test Observer timeline."""
    def __init__(self, ctx: "TestContext"):
        super().__init__(ctx)
        self._tctx = ctx

    def info(self, msg: str) -> None:
        super().info(msg)
        self._tctx._record_step("info", str(msg))

    def warn(self, msg: str) -> None:
        super().warn(msg)
        self._tctx._record_step("warn", str(msg))

    def error(self, msg: str) -> None:
        super().error(msg)
        self._tctx._record_step("error", str(msg))


class SuiteReportRecorder:
    """Collects suite-level report metadata (SUT, Engineer, Setup, External Refs, Title) before run starts."""

    def __init__(self) -> None:
        self._meta_calls: List[Dict[str, Any]] = []

    def set_title(self, title: str) -> None:
        self._meta_calls.append({"action": "title", "key": "", "value": str(title), "extra": None})

    def add_sut_info(self, key: str, value: Any) -> None:
        self._meta_calls.append({"action": "sut_info", "key": str(key), "value": str(value), "extra": None})

    def add_engineer_info(self, key: str, value: Any) -> None:
        self._meta_calls.append({"action": "engineer_info", "key": str(key), "value": str(value), "extra": None})

    def add_setup_info(self, key: str, value: Any) -> None:
        self._meta_calls.append({"action": "setup_info", "key": str(key), "value": str(value), "extra": None})

    def add_external_ref(self, title: str, url: str, description: str = "") -> None:
        self._meta_calls.append({
            "action": "external_ref",
            "key": str(title),
            "value": str(url),
            "extra": str(description) if description else None,
        })


class ReportClient:
    """Rich CANoe-style reporting client attached to `ctx.report`."""

    def __init__(self, ctx: "TestContext"):
        self._ctx = ctx

    def _emit_meta(
        self,
        action: str,
        key: str = "",
        value: str = "",
        extra: Optional[str] = None,
        *,
        case_scoped: bool = False,
    ) -> None:
        payload: Dict[str, Any] = {
            "type": "test_report_meta",
            "run_id": self._ctx.run_id,
            "node_id": self._ctx.node_id,
            "case_id": self._ctx.case_id if case_scoped and self._ctx.case_id else None,
            "action": action,
            "key": str(key),
            "value": str(value),
            "extra": str(extra) if extra is not None else None,
        }
        self._ctx._schedule_rpc(payload)

    def set_title(self, title: str) -> None:
        """Override the report main title."""
        self._emit_meta("title", value=str(title))

    def add_sut_info(self, key: str, value: Any) -> None:
        """Add System Under Test (ECU) metadata row (like CAPL TestReportAddSUTInfo)."""
        self._emit_meta("sut_info", key=str(key), value=str(value))

    def add_engineer_info(self, key: str, value: Any) -> None:
        """Add Test Engineer metadata row (like CAPL TestReportAddEngineerInfo)."""
        self._emit_meta("engineer_info", key=str(key), value=str(value))

    def add_setup_info(self, key: str, value: Any) -> None:
        """Add Test Setup / Bench metadata row (like CAPL TestReportAddSetupInfo)."""
        self._emit_meta("setup_info", key=str(key), value=str(value))

    def add_external_ref(self, title: str, url: str, description: str = "", *, ident: Optional[str] = None) -> None:
        """Add external requirement/document hyperlink to overview and current step timeline."""
        self._emit_meta("external_ref", key=str(title), value=str(url), extra=str(description) if description else None)
        if self._ctx.case_id:
            self._ctx._record_step(
                "info",
                f"External Ref: {title}",
                detail=url,
                ident=ident,
                block={"kind": "external_ref", "title": str(title), "url": str(url), "description": str(description)},
            )

    def set_case_description(self, text: str) -> None:
        """Dynamically set or update the current testcase description."""
        self._emit_meta("case_description", value=str(text), case_scoped=True)

    def add_requirement(self, req_id: str, title: str = "", url: Optional[str] = None) -> None:
        """Associate a requirement reference with the current testcase."""
        self._emit_meta("case_requirement", key=str(req_id), value=str(title), extra=url, case_scoped=True)

    def add_comment(self, text: str, *, ident: Optional[str] = None) -> None:
        """Add a highlighted comment callout inside the current testcase (like CAPL TestCaseComment)."""
        self._emit_meta("case_comment", value=str(text), case_scoped=True)
        self._ctx._record_step(
            "info",
            str(text),
            ident=ident,
            block={"kind": "comment", "text": str(text)},
        )

    def add_table(
        self,
        title: str,
        headers: Sequence[str],
        rows: Sequence[Sequence[Any]],
        *,
        cell_styles: Optional[Dict[str, str]] = None,
        status: Optional[str] = None,
        ident: Optional[str] = None,
    ) -> None:
        """Embed a CANoe-style gridded data table (like CAPL TestInfoTable)."""
        block = {
            "kind": "table",
            "title": str(title),
            "headers": [str(h) for h in headers],
            "rows": [[str(c) for c in r] for r in rows],
            "cell_styles": {str(k): str(v) for k, v in (cell_styles or {}).items()},
            "status": str(status) if status else None,
        }
        lvl = status if status in ("pass", "fail", "warn", "info") else "info"
        self._ctx._record_step(lvl, str(title), ident=ident, block=block)

    def add_kv_table(
        self,
        title: str,
        data: Union[Dict[str, Any], Sequence[Tuple[str, Any]]],
        *,
        ident: Optional[str] = None,
    ) -> None:
        """Embed a compact two-column key-value parameter table."""
        items_iter = data.items() if isinstance(data, dict) else data
        items = [{"key": str(k), "value": str(v)} for k, v in items_iter]
        self._ctx._record_step(
            "info",
            str(title),
            ident=ident,
            block={"kind": "kv_table", "title": str(title), "items": items},
        )

    def add_check_table(
        self,
        title: str,
        rows: Sequence[Union[Dict[str, Any], Sequence[Any]]],
        *,
        ident: Optional[str] = None,
        fail_case: bool = False,
    ) -> bool:
        """Embed a Parameter / Expected / Actual / Tolerance / Result verification matrix."""
        norm_rows: List[Dict[str, Any]] = []
        any_fail = False
        all_pass = bool(rows)
        for r in rows:
            if isinstance(r, dict):
                name = str(r.get("name", ""))
                expected = str(r.get("expected", ""))
                actual = str(r.get("actual", ""))
                tol = r.get("tolerance")
                unit = str(r.get("unit", ""))
                verdict = str(r.get("verdict", "info")).lower()
            else:
                seq = list(r)
                name = str(seq[0]) if len(seq) > 0 else ""
                expected = str(seq[1]) if len(seq) > 1 else ""
                actual = str(seq[2]) if len(seq) > 2 else ""
                if len(seq) >= 6:
                    tol = seq[3]
                    unit = str(seq[4])
                    verdict = str(seq[5]).lower()
                elif len(seq) == 5:
                    tol = seq[3]
                    unit = ""
                    verdict = str(seq[4]).lower()
                elif len(seq) == 4:
                    tol = None
                    unit = ""
                    verdict = str(seq[3]).lower()
                else:
                    tol = None
                    unit = ""
                    verdict = "info"
            if verdict == "fail":
                any_fail = True
                all_pass = False
            elif verdict != "pass":
                all_pass = False
            norm_rows.append({
                "name": name,
                "expected": expected,
                "actual": actual,
                "tolerance": str(tol) if tol is not None else None,
                "unit": unit,
                "verdict": verdict,
            })

        lvl = "fail" if any_fail else ("pass" if all_pass else "info")
        block = {"kind": "check_table", "title": str(title), "rows": norm_rows}
        if any_fail and fail_case:
            self._ctx._has_soft_fail = True
            self._ctx._fail_messages.append(str(title))
        self._ctx._record_step(lvl, str(title), ident=ident, block=block)
        return not any_fail

    def add_image(
        self,
        path_or_bytes: Union[str, Path, bytes, bytearray, memoryview],
        caption: str = "",
        *,
        width: Optional[str] = None,
        height: Optional[str] = None,
        mime_type: str = "image/png",
        ident: Optional[str] = None,
    ) -> None:
        """Embed an image file path or raw PNG/JPEG bytes (like CAPL TestReportAddImage)."""
        path_val: Optional[str] = None
        data_uri: Optional[str] = None
        if isinstance(path_or_bytes, (bytes, bytearray, memoryview)):
            b64 = base64.b64encode(bytes(path_or_bytes)).decode("ascii")
            data_uri = f"data:{mime_type};base64,{b64}"
        else:
            path_val = str(path_or_bytes)
        block = {
            "kind": "image",
            "caption": str(caption),
            "path": path_val,
            "data_uri": data_uri,
            "width": str(width) if width else None,
            "height": str(height) if height else None,
        }
        self._ctx._record_step("info", caption or (path_val or "Image"), ident=ident, block=block)

    def add_chart(
        self,
        title: str,
        series: Sequence[Dict[str, Any]],
        *,
        x_label: str = "Time (s)",
        y_label: str = "",
        thresholds: Optional[Sequence[Dict[str, Any]]] = None,
        ident: Optional[str] = None,
    ) -> None:
        """Render custom (x, y) series as an inline vector SVG waveform plot."""
        norm_series = []
        for s in series:
            pts = [[float(p[0]), float(p[1])] for p in s.get("points", [])]
            norm_series.append({
                "name": str(s.get("name", "Series")),
                "unit": str(s.get("unit", "")),
                "color": s.get("color"),
                "points": pts,
            })
        norm_thresholds = [
            {
                "value": float(th["value"]),
                "label": str(th.get("label", "")),
                "color": th.get("color"),
            }
            for th in (thresholds or [])
        ]
        block = {
            "kind": "chart",
            "title": str(title),
            "x_label": str(x_label),
            "y_label": str(y_label),
            "series": norm_series,
            "thresholds": norm_thresholds,
        }
        self._ctx._record_step("info", str(title), ident=ident, block=block)

    def add_hex_dump(
        self,
        title: str,
        data: Union[bytes, bytearray, Sequence[int]],
        *,
        annotation: str = "",
        ident: Optional[str] = None,
    ) -> None:
        """Embed a classic 16-byte-per-row Hex + ASCII dump block."""
        raw = [int(b) & 0xFF for b in data]
        block = {
            "kind": "hex_dump",
            "title": str(title),
            "data": raw,
            "annotation": str(annotation),
        }
        self._ctx._record_step("info", str(title), ident=ident, block=block)

    def add_code(
        self,
        title: str,
        content: str,
        *,
        lang: str = "text",
        ident: Optional[str] = None,
    ) -> None:
        """Embed a monospace code/JSON/log snapshot block."""
        block = {
            "kind": "code",
            "title": str(title),
            "content": str(content),
            "lang": str(lang),
        }
        self._ctx._record_step("info", str(title), ident=ident, block=block)

    def add_html(self, html: str, *, title: str = "", ident: Optional[str] = None) -> None:
        """Embed a sanitized HTML fragment (like CAPL TestReportAddExtendedInfo)."""
        block = {
            "kind": "html",
            "title": str(title),
            "html": str(html),
        }
        self._ctx._record_step("info", title or "HTML Content", ident=ident, block=block)

    async def capture_scope(
        self,
        signals: Sequence[str],
        *,
        window_sec: float = 5.0,
        title: str = "",
        max_points: int = 400,
        thresholds: Optional[Sequence[Dict[str, Any]]] = None,
        ident: Optional[str] = None,
    ) -> Dict[str, Any]:
        """Pull live waveform data from CanX ScopeBuffer and embed an SVG chart in the report."""
        params = {
            "signals": [str(s) for s in signals],
            "window_sec": float(window_sec),
            "max_points": int(max_points),
        }
        data = await self._ctx._request_capture("scope", params)
        series = data.get("series", []) if isinstance(data, dict) else []
        chart_title = title or f"Scope Capture ({', '.join(str(s) for s in signals)})"
        self.add_chart(
            chart_title,
            series,
            x_label="Time (s)",
            y_label="",
            thresholds=thresholds,
            ident=ident,
        )
        return data if isinstance(data, dict) else {"series": series}

    async def capture_trace(
        self,
        *,
        bus_id: Optional[str] = None,
        can_ids: Optional[Sequence[int]] = None,
        messages: Optional[Sequence[str]] = None,
        last_n: int = 30,
        window_sec: Optional[float] = None,
        title: str = "",
        ident: Optional[str] = None,
    ) -> List[Dict[str, Any]]:
        """Pull recent DBC-decoded CAN/CAN-FD frames from CanX TraceBuffer into the report."""
        params: Dict[str, Any] = {
            "bus_id": str(bus_id) if bus_id else None,
            "can_ids": [int(c) for c in can_ids] if can_ids is not None else None,
            "messages": [str(m) for m in messages] if messages is not None else None,
            "last_n": int(last_n),
            "window_sec": float(window_sec) if window_sec is not None else None,
        }
        data = await self._ctx._request_capture("trace", params)
        frames = data.get("frames", []) if isinstance(data, dict) else []
        snippet_title = title or f"CAN Trace Capture ({len(frames)} frames)"
        block = {"kind": "trace_snippet", "title": snippet_title, "frames": frames}
        self._ctx._record_step("info", snippet_title, ident=ident, block=block)
        return frames


class TestContext(Context):
    """Extended execution context for Automation Test Modules with structured steps and assertions."""

    def __init__(
        self,
        node_id: str,
        buses: List[str],
        sysvars: Dict[str, Any],
        send_rpc: Callable[[Dict[str, Any]], Awaitable[None]],
        *,
        run_id: str = "",
        suite_name: str = "",
        case_id: str = "",
        case_name: str = "",
        suite_start_mono: Optional[float] = None,
        sysvar_groups: Optional[Dict[str, str]] = None,
        capture_cb: Optional[Callable[[str, str, str, Dict[str, Any]], Awaitable[Dict[str, Any]]]] = None,
        rt_cb: Optional[Callable[[str, str, Dict[str, Any]], Awaitable[Dict[str, Any]]]] = None,
        filter_cb: Optional[Callable[[str], Awaitable[None]]] = None,
    ):
        super().__init__(
            node_id,
            buses,
            sysvars,
            send_rpc,
            sysvar_groups=sysvar_groups,
            rt_cb=rt_cb,
            filter_cb=filter_cb,
        )
        self.run_id = run_id
        self.suite_name = suite_name
        self.case_id = case_id
        self.case_name = case_name
        self._suite_start_mono = suite_start_mono if suite_start_mono is not None else time.monotonic()
        self._has_soft_fail = False
        self._fail_messages: List[str] = []
        self._pending_step_tasks: List[asyncio.Task[Any]] = []
        self._phase: str = "body"
        self._indent: int = 0
        self._capture_cb = capture_cb
        self.log = _TestLoggerClient(self)
        self.report = ReportClient(self)
        owner_id = f"auto:{run_id}" if run_id else f"node:{node_id}"
        self.rt = RtClient(owner_id, rt_cb)

    def _set_active_case(self, case_id: str, case_name: str) -> None:
        self.case_id = case_id
        self.case_name = case_name
        self._has_soft_fail = False
        self._fail_messages = []
        self._indent = 0
        self._phase = "body"

    def _schedule_rpc(self, payload: Dict[str, Any]) -> None:
        try:
            loop = asyncio.get_running_loop()
            task = loop.create_task(self._send_rpc(payload))
            self._pending_step_tasks.append(task)
            self._pending_step_tasks = [t for t in self._pending_step_tasks if not t.done()]
        except RuntimeError:
            pass

    async def _request_capture(self, kind: str, params: Dict[str, Any]) -> Dict[str, Any]:
        if self._capture_cb is None:
            raise RuntimeError("Report capture is not available in this execution context")
        return await self._capture_cb(self.run_id, self.node_id, kind, params)

    def _record_step(
        self,
        level: str,
        message: str,
        detail: Optional[str] = None,
        *,
        ident: Optional[str] = None,
        phase: Optional[str] = None,
        indent: Optional[int] = None,
        block: Optional[Dict[str, Any]] = None,
    ) -> None:
        now_ms = int(time.time() * 1000)
        elapsed_ms = max(0, int((time.monotonic() - self._suite_start_mono) * 1000))
        payload = {
            "type": "test_step",
            "run_id": self.run_id,
            "node_id": self.node_id,
            "step": {
                "timestamp_ms": now_ms,
                "elapsed_ms": elapsed_ms,
                "case_id": self.case_id,
                "case_name": self.case_name,
                "level": level,
                "message": str(message),
                "detail": str(detail) if detail is not None else None,
                "ident": str(ident) if ident is not None else None,
                "phase": phase if phase is not None else self._phase,
                "indent": int(indent if indent is not None else self._indent),
                "block": block,
            },
        }
        self._schedule_rpc(payload)

    async def _flush_steps(self) -> None:
        if self._pending_step_tasks:
            tasks = list(self._pending_step_tasks)
            self._pending_step_tasks.clear()
            await asyncio.gather(*tasks, return_exceptions=True)

    @contextmanager
    def sub_step(self, message: str, *, ident: Optional[str] = None) -> Iterator[None]:
        """Group nested steps visually with increased indentation in Test Observer and HTML report."""
        self._record_step("step", message, ident=ident)
        self._indent = min(6, self._indent + 1)
        try:
            yield
        finally:
            self._indent = max(0, self._indent - 1)

    def step(self, message: str, detail: Optional[str] = None, *, ident: Optional[str] = None) -> None:
        """Log an informational test step in Test Observer."""
        self._record_step("step", message, detail, ident=ident)

    def pass_step(self, message: str, detail: Optional[str] = None, *, ident: Optional[str] = None) -> None:
        """Record a passed verification step in Test Observer."""
        self._record_step("pass", message, detail, ident=ident)

    def warn_step(self, message: str, detail: Optional[str] = None, *, ident: Optional[str] = None) -> None:
        """Record a warning step in Test Observer (does not fail the testcase)."""
        self._record_step("warn", message, detail, ident=ident)

    def fail_step(
        self,
        message: str,
        detail: Optional[str] = None,
        *,
        abort: bool = False,
        ident: Optional[str] = None,
    ) -> None:
        """Record a failed verification step. Marks the testcase Failed; aborts immediately if abort=True."""
        self._has_soft_fail = True
        self._fail_messages.append(str(message))
        self._record_step("fail", message, detail, ident=ident)
        if abort:
            raise TestAssertionError(message)

    def fail(self, message: str, detail: Optional[str] = None, *, ident: Optional[str] = None) -> None:
        """Fail and immediately abort the current testcase."""
        self.fail_step(message, detail=detail, abort=True, ident=ident)

    def expect(
        self,
        condition: bool,
        message: str,
        *,
        detail: Optional[str] = None,
        fatal: bool = True,
        ident: Optional[str] = None,
    ) -> bool:
        """Verify a boolean condition and record PASS/FAIL in Test Observer."""
        ok = bool(condition)
        if ok:
            self.pass_step(message, detail=detail, ident=ident)
        else:
            self.fail_step(message, detail=detail, abort=fatal, ident=ident)
        return ok

    def expect_eq(
        self,
        actual: Any,
        expected: Any,
        message: str = "",
        *,
        tol: Optional[float] = None,
        fatal: bool = True,
        ident: Optional[str] = None,
    ) -> bool:
        """Verify actual == expected (or within optional numeric tolerance `tol`)."""
        if tol is not None:
            try:
                ok = abs(float(actual) - float(expected)) <= float(tol)
            except (TypeError, ValueError):
                ok = False
            detail = f"actual={actual}, expected={expected} (±{tol})"
        else:
            ok = actual == expected
            detail = f"actual={actual}, expected={expected}"
        label = message or f"Expected {expected}, got {actual}"
        return self.expect(ok, label, detail=detail, fatal=fatal, ident=ident)

    def expect_range(
        self,
        actual: float,
        low: float,
        high: float,
        message: str = "",
        *,
        fatal: bool = True,
        ident: Optional[str] = None,
    ) -> bool:
        """Verify low <= actual <= high and record actual/range in Test Observer."""
        try:
            val = float(actual)
            ok = float(low) <= val <= float(high)
        except (TypeError, ValueError):
            ok = False
        detail = f"actual={actual}, range=[{low}, {high}]"
        label = message or f"Expected value in [{low}, {high}], got {actual}"
        return self.expect(ok, label, detail=detail, fatal=fatal, ident=ident)

    async def assert_cycle_timing(
        self,
        monitor_id: str,
        *,
        max_jitter_ms: Optional[float] = None,
        max_violations: int = 0,
        min_samples: int = 1,
        max_dropped: Optional[int] = None,
        message: str = "",
        fatal: bool = True,
        ident: Optional[str] = None,
    ) -> Dict[str, Any]:
        """Verify CycleMonitor timing metrics, record a CANoe check table, and assert verdict."""
        stats = await self.rt.monitor.cycle_stats(monitor_id)
        sample_count = int(stats.get("sample_count", 0))
        delta_count = int(stats.get("delta_count", 0))
        jitter_ms = float(stats.get("jitter_us", 0.0)) / 1000.0
        avg_ms = float(stats.get("avg_us", 0.0)) / 1000.0
        expected_ms = float(stats.get("expected_period_us", 0)) / 1000.0
        min_ms = (float(stats["min_us"]) / 1000.0) if stats.get("min_us") is not None else None
        max_ms = (float(stats["max_us"]) / 1000.0) if stats.get("max_us") is not None else None
        violations = int(stats.get("violations", 0))
        dropped_est = int(stats.get("dropped_est", 0))

        rows: List[Dict[str, Any]] = []
        all_ok = True

        samples_ok = sample_count >= int(min_samples)
        all_ok = all_ok and samples_ok
        rows.append({
            "name": "Sample Count",
            "expected": f">= {int(min_samples)}",
            "actual": str(sample_count),
            "unit": "frames",
            "verdict": "pass" if samples_ok else "fail",
        })

        need_deltas = (max_jitter_ms is not None) or (max_violations is not None)
        if need_deltas:
            delta_ok = delta_count >= 1
            all_ok = all_ok and delta_ok
            rows.append({
                "name": "Interval Delta Count",
                "expected": ">= 1",
                "actual": str(delta_count),
                "unit": "intervals",
                "verdict": "pass" if delta_ok else "fail",
            })

        if max_jitter_ms is not None:
            jitter_ok = delta_count >= 1 and jitter_ms <= float(max_jitter_ms)
            all_ok = all_ok and jitter_ok
            rows.append({
                "name": "Max Jitter",
                "expected": f"<= {float(max_jitter_ms):.3f}",
                "actual": f"{jitter_ms:.3f}",
                "unit": "ms",
                "verdict": "pass" if jitter_ok else "fail",
            })

        if max_violations is not None:
            viol_ok = delta_count >= 1 and violations <= int(max_violations)
            all_ok = all_ok and viol_ok
            rows.append({
                "name": "Timing Violations",
                "expected": f"<= {int(max_violations)}",
                "actual": str(violations),
                "unit": "count",
                "verdict": "pass" if viol_ok else "fail",
            })

        if max_dropped is not None:
            drop_ok = dropped_est <= int(max_dropped)
            all_ok = all_ok and drop_ok
            rows.append({
                "name": "Estimated Dropped",
                "expected": f"<= {int(max_dropped)}",
                "actual": str(dropped_est),
                "unit": "frames",
                "verdict": "pass" if drop_ok else "fail",
            })

        table_title = message or f"Cycle Timing Check ({monitor_id})"
        self.report.add_check_table(table_title, rows, ident=ident)

        min_str = f"{min_ms:.3f}" if min_ms is not None else "n/a"
        max_str = f"{max_ms:.3f}" if max_ms is not None else "n/a"
        detail = (
            f"samples={sample_count}, deltas={delta_count}, expected={expected_ms:.3f}ms, "
            f"min={min_str}ms, avg={avg_ms:.3f}ms, max={max_str}ms, "
            f"jitter={jitter_ms:.3f}ms, violations={violations}, dropped_est={dropped_est}"
        )
        self.expect(all_ok, table_title, detail=detail, fatal=fatal, ident=ident)
        return stats

    async def assert_latency(
        self,
        monitor_id: str,
        *,
        max_p99_ms: Optional[float] = None,
        max_avg_ms: Optional[float] = None,
        max_max_ms: Optional[float] = None,
        max_timeouts: int = 0,
        min_samples: int = 1,
        message: str = "",
        fatal: bool = True,
        ident: Optional[str] = None,
    ) -> Dict[str, Any]:
        """Verify LatencyMonitor RTT metrics, record a CANoe check table, and assert verdict."""
        stats = await self.rt.monitor.latency_stats(monitor_id)
        sample_count = int(stats.get("sample_count", 0))
        timeouts = int(stats.get("timeouts", 0))
        avg_ms = float(stats.get("avg_us", 0.0)) / 1000.0
        min_ms = (float(stats["min_us"]) / 1000.0) if stats.get("min_us") is not None else None
        max_ms = (float(stats["max_us"]) / 1000.0) if stats.get("max_us") is not None else None
        p99_ms = (float(stats["p99_us"]) / 1000.0) if stats.get("p99_us") is not None else None

        rows: List[Dict[str, Any]] = []
        all_ok = True

        samples_ok = sample_count >= int(min_samples)
        all_ok = all_ok and samples_ok
        rows.append({
            "name": "Sample Count",
            "expected": f">= {int(min_samples)}",
            "actual": str(sample_count),
            "unit": "pairs",
            "verdict": "pass" if samples_ok else "fail",
        })

        if max_p99_ms is not None:
            p99_ok = sample_count >= 1 and p99_ms is not None and p99_ms <= float(max_p99_ms)
            all_ok = all_ok and p99_ok
            rows.append({
                "name": "P99 Latency",
                "expected": f"<= {float(max_p99_ms):.3f}",
                "actual": f"{p99_ms:.3f}" if p99_ms is not None else "n/a",
                "unit": "ms",
                "verdict": "pass" if p99_ok else "fail",
            })

        if max_avg_ms is not None:
            avg_ok = sample_count >= 1 and avg_ms <= float(max_avg_ms)
            all_ok = all_ok and avg_ok
            rows.append({
                "name": "Avg Latency",
                "expected": f"<= {float(max_avg_ms):.3f}",
                "actual": f"{avg_ms:.3f}" if sample_count >= 1 else "n/a",
                "unit": "ms",
                "verdict": "pass" if avg_ok else "fail",
            })

        if max_max_ms is not None:
            max_ok = sample_count >= 1 and max_ms is not None and max_ms <= float(max_max_ms)
            all_ok = all_ok and max_ok
            rows.append({
                "name": "Max Latency",
                "expected": f"<= {float(max_max_ms):.3f}",
                "actual": f"{max_ms:.3f}" if max_ms is not None else "n/a",
                "unit": "ms",
                "verdict": "pass" if max_ok else "fail",
            })

        if max_timeouts is not None:
            to_ok = timeouts <= int(max_timeouts)
            all_ok = all_ok and to_ok
            rows.append({
                "name": "Timeouts",
                "expected": f"<= {int(max_timeouts)}",
                "actual": str(timeouts),
                "unit": "count",
                "verdict": "pass" if to_ok else "fail",
            })

        table_title = message or f"Latency Check ({monitor_id})"
        self.report.add_check_table(table_title, rows, ident=ident)

        min_str = f"{min_ms:.3f}" if min_ms is not None else "n/a"
        max_str = f"{max_ms:.3f}" if max_ms is not None else "n/a"
        p99_str = f"{p99_ms:.3f}" if p99_ms is not None else "n/a"
        detail = (
            f"samples={sample_count}, min={min_str}ms, avg={avg_ms:.3f}ms, "
            f"p99={p99_str}ms, max={max_str}ms, timeouts={timeouts}"
        )
        self.expect(all_ok, table_title, detail=detail, fatal=fatal, ident=ident)
        return stats


def _slugify(text: str) -> str:
    s = re.sub(r"[^0-9A-Za-z_]+", "_", text.strip())
    s = re.sub(r"_+", "_", s).strip("_")
    return s or "item"


@dataclass
class TestCaseDef:
    id: str
    name: str
    fn: Callable[..., Any]
    group_path: List[str]
    group: "TestGroup"
    description: str = ""
    timeout_sec: Optional[float] = None
    req_ids: List[str] = field(default_factory=list)
    tags: List[str] = field(default_factory=list)

    def to_tree_dict(self) -> Dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "kind": "case",
            "description": self.description,
            "timeout_sec": self.timeout_sec,
            "req_ids": list(self.req_ids),
            "tags": list(self.tags),
            "children": [],
        }


class TestGroup:
    """Hierarchical container of TestCases and nested sub-groups (with optional setup/teardown hooks)."""

    def __init__(
        self,
        suite: "TestSuite",
        id: str,
        name: str,
        description: str = "",
        parent: Optional["TestGroup"] = None,
    ):
        self._suite = suite
        self.id = id
        self.name = name
        self.description = description
        self.parent = parent
        self.children: List[Union["TestGroup", TestCaseDef]] = []
        self.before_all_hooks: List[Callable[..., Any]] = []
        self.after_all_hooks: List[Callable[..., Any]] = []
        self.before_each_hooks: List[Callable[..., Any]] = []
        self.after_each_hooks: List[Callable[..., Any]] = []

    def path_names(self) -> List[str]:
        parts: List[str] = []
        cur: Optional[TestGroup] = self
        while cur is not None and cur.parent is not None:
            parts.append(cur.name)
            cur = cur.parent
        parts.reverse()
        return parts

    def ancestor_chain(self) -> List["TestGroup"]:
        """Returns [suite.root, ..., self] from outermost to innermost."""
        chain: List[TestGroup] = []
        cur: Optional[TestGroup] = self
        while cur is not None:
            chain.append(cur)
            cur = cur.parent
        chain.reverse()
        return chain

    def __enter__(self) -> "TestGroup":
        self._suite._group_stack.append(self)
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        if self._suite._group_stack and self._suite._group_stack[-1] is self:
            self._suite._group_stack.pop()

    def group(self, name: str, *, id: Optional[str] = None, description: str = "") -> "TestGroup":
        gid = self._suite._alloc_id(id, prefix="grp", scope=self.path_names() + [name])
        sub = TestGroup(self._suite, id=gid, name=name, description=description, parent=self)
        self.children.append(sub)
        return sub

    def add_case(
        self,
        name: str,
        fn: Callable[..., Any],
        *,
        id: Optional[str] = None,
        description: str = "",
        timeout_sec: Optional[float] = None,
        req_ids: Optional[List[str]] = None,
        tags: Optional[List[str]] = None,
    ) -> TestCaseDef:
        cid = self._suite._alloc_id(
            id,
            prefix="tc",
            scope=self.path_names() + [getattr(fn, "__name__", ""), name],
        )
        tc = TestCaseDef(
            id=cid,
            name=name,
            fn=fn,
            group_path=self.path_names(),
            group=self,
            description=description or (inspect.getdoc(fn) or ""),
            timeout_sec=float(timeout_sec) if timeout_sec is not None else None,
            req_ids=[str(r) for r in (req_ids or [])],
            tags=[str(t) for t in (tags or [])],
        )
        self.children.append(tc)
        return tc

    def testcase(
        self,
        name: Optional[str] = None,
        *,
        id: Optional[str] = None,
        description: str = "",
        timeout_sec: Optional[float] = None,
        req_ids: Optional[List[str]] = None,
        tags: Optional[List[str]] = None,
    ) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
        def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
            self.add_case(
                name=name or fn.__name__,
                fn=fn,
                id=id,
                description=description,
                timeout_sec=timeout_sec,
                req_ids=req_ids,
                tags=tags,
            )
            return fn
        return decorator

    def before_all(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        self.before_all_hooks.append(fn)
        return fn

    def after_all(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        self.after_all_hooks.append(fn)
        return fn

    def before_each(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        self.before_each_hooks.append(fn)
        return fn

    def after_each(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        self.after_each_hooks.append(fn)
        return fn

    def to_tree_dict(self) -> Dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "kind": "group",
            "description": self.description,
            "timeout_sec": None,
            "req_ids": [],
            "tags": [],
            "children": [c.to_tree_dict() for c in self.children],
        }

    def iter_cases(self) -> List[TestCaseDef]:
        out: List[TestCaseDef] = []
        for child in self.children:
            if isinstance(child, TestCaseDef):
                out.append(child)
            else:
                out.extend(child.iter_cases())
        return out


class TestSuite:
    """
    CANoe-style Automation Test Suite defined in a single master Python test module.

    Example:
        suite = TestSuite("Powertrain_Test_Module")

        with suite.group("BMS Diagnostics"):
            @suite.testcase("TC_001 - Low SOC Fault", id="tc_001")
            async def test_low_soc(ctx: TestContext):
                ctx.step("Inject low SOC")
                await ctx.sysvar.set("Test::OverrideSOC", 12.0)
                fault = await ctx.wait_for_signal("BMS_Status", "FaultLevel", lambda v: v >= 2, timeout_sec=3.0)
                ctx.expect(fault >= 2, "BMS entered Critical FaultLevel")
    """

    def __init__(self, name: str, description: str = ""):
        self.name = name
        self.description = description
        self._used_ids: set[str] = set()
        self.root = TestGroup(self, id="suite_root", name=name, description=description, parent=None)
        self._group_stack: List[TestGroup] = [self.root]
        self.report = SuiteReportRecorder()

    @property
    def current_group(self) -> TestGroup:
        return self._group_stack[-1] if self._group_stack else self.root

    def _alloc_id(self, explicit_id: Optional[str], prefix: str, scope: List[str]) -> str:
        if explicit_id and explicit_id.strip():
            base = explicit_id.strip()
        else:
            joined = "_".join(_slugify(p) for p in scope if p)
            base = f"{prefix}_{joined}"[:80] if joined else prefix
        cand = base
        idx = 2
        while cand in self._used_ids:
            cand = f"{base}_{idx}"
            idx += 1
        self._used_ids.add(cand)
        return cand

    def group(self, name: str, *, id: Optional[str] = None, description: str = "") -> TestGroup:
        return self.current_group.group(name, id=id, description=description)

    def add_case(
        self,
        name: str,
        fn: Callable[..., Any],
        *,
        id: Optional[str] = None,
        description: str = "",
        timeout_sec: Optional[float] = None,
        req_ids: Optional[List[str]] = None,
        tags: Optional[List[str]] = None,
    ) -> TestCaseDef:
        return self.current_group.add_case(
            name=name,
            fn=fn,
            id=id,
            description=description,
            timeout_sec=timeout_sec,
            req_ids=req_ids,
            tags=tags,
        )

    def testcase(
        self,
        name: Optional[str] = None,
        *,
        id: Optional[str] = None,
        description: str = "",
        timeout_sec: Optional[float] = None,
        req_ids: Optional[List[str]] = None,
        tags: Optional[List[str]] = None,
    ) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
        return self.current_group.testcase(
            name=name,
            id=id,
            description=description,
            timeout_sec=timeout_sec,
            req_ids=req_ids,
            tags=tags,
        )

    def before_all(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        return self.current_group.before_all(fn)

    def after_all(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        return self.current_group.after_all(fn)

    def before_each(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        return self.current_group.before_each(fn)

    def after_each(self, fn: Callable[..., Any]) -> Callable[..., Any]:
        return self.current_group.after_each(fn)

    def to_tree_list(self) -> List[Dict[str, Any]]:
        return [c.to_tree_dict() for c in self.root.children]

    def iter_cases(self) -> List[TestCaseDef]:
        return self.root.iter_cases()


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
