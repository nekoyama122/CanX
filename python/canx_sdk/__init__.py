"""
CanX Python SDK — Write CANoe-style ECU Network Nodes, Custom Modules, and
Multi-Case Automation Test Suites in pure Python.
"""
from __future__ import annotations

import asyncio
import inspect
import re
import time
from dataclasses import dataclass, field
from typing import Any, Awaitable, Callable, Dict, List, Optional, Tuple, Union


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
    ):
        self.node_id = node_id
        self.buses = list(buses)
        self._enabled = bool(enabled)
        self._sysvars = sysvars
        self._sysvar_groups = sysvar_groups if sysvar_groups is not None else {}
        self._port_values: Dict[str, Any] = {}
        self._send_rpc = send_rpc
        self.sysvar = SysVarClient(self)
        self.log = LoggerClient(self)
        self.port = PortClient(self)
        self.ui = UiClient(self)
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
        try:
            return await asyncio.wait_for(fut, timeout=timeout_sec)
        except asyncio.TimeoutError:
            raise TimeoutError(f"Timed out waiting for {message}.{signal}") from None
        finally:
            if entry in self._frame_waiters:
                self._frame_waiters.remove(entry)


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
    ):
        super().__init__(node_id, buses, sysvars, send_rpc, sysvar_groups=sysvar_groups)
        self.run_id = run_id
        self.suite_name = suite_name
        self.case_id = case_id
        self.case_name = case_name
        self._suite_start_mono = suite_start_mono if suite_start_mono is not None else time.monotonic()
        self._has_soft_fail = False
        self._fail_messages: List[str] = []
        self._pending_step_tasks: List[asyncio.Task[Any]] = []
        self.log = _TestLoggerClient(self)

    def _set_active_case(self, case_id: str, case_name: str) -> None:
        self.case_id = case_id
        self.case_name = case_name
        self._has_soft_fail = False
        self._fail_messages = []

    def _record_step(self, level: str, message: str, detail: Optional[str] = None) -> None:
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
            },
        }
        try:
            loop = asyncio.get_running_loop()
            task = loop.create_task(self._send_rpc(payload))
            self._pending_step_tasks.append(task)
            self._pending_step_tasks = [t for t in self._pending_step_tasks if not t.done()]
        except RuntimeError:
            pass

    async def _flush_steps(self) -> None:
        if self._pending_step_tasks:
            tasks = list(self._pending_step_tasks)
            self._pending_step_tasks.clear()
            await asyncio.gather(*tasks, return_exceptions=True)

    def step(self, message: str, detail: Optional[str] = None) -> None:
        """Log an informational test step in Test Observer."""
        self._record_step("step", message, detail)

    def pass_step(self, message: str, detail: Optional[str] = None) -> None:
        """Record a passed verification step in Test Observer."""
        self._record_step("pass", message, detail)

    def warn_step(self, message: str, detail: Optional[str] = None) -> None:
        """Record a warning step in Test Observer (does not fail the testcase)."""
        self._record_step("warn", message, detail)

    def fail_step(self, message: str, detail: Optional[str] = None, *, abort: bool = False) -> None:
        """Record a failed verification step. Marks the testcase Failed; aborts immediately if abort=True."""
        self._has_soft_fail = True
        self._fail_messages.append(str(message))
        self._record_step("fail", message, detail)
        if abort:
            raise TestAssertionError(message)

    def fail(self, message: str, detail: Optional[str] = None) -> None:
        """Fail and immediately abort the current testcase."""
        self.fail_step(message, detail=detail, abort=True)

    def expect(
        self,
        condition: bool,
        message: str,
        *,
        detail: Optional[str] = None,
        fatal: bool = True,
    ) -> bool:
        """Verify a boolean condition and record PASS/FAIL in Test Observer."""
        ok = bool(condition)
        if ok:
            self.pass_step(message, detail=detail)
        else:
            self.fail_step(message, detail=detail, abort=fatal)
        return ok

    def expect_eq(
        self,
        actual: Any,
        expected: Any,
        message: str = "",
        *,
        tol: Optional[float] = None,
        fatal: bool = True,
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
        return self.expect(ok, label, detail=detail, fatal=fatal)

    def expect_range(
        self,
        actual: float,
        low: float,
        high: float,
        message: str = "",
        *,
        fatal: bool = True,
    ) -> bool:
        """Verify low <= actual <= high and record actual/range in Test Observer."""
        try:
            val = float(actual)
            ok = float(low) <= val <= float(high)
        except (TypeError, ValueError):
            ok = False
        detail = f"actual={actual}, range=[{low}, {high}]"
        label = message or f"Expected value in [{low}, {high}], got {actual}"
        return self.expect(ok, label, detail=detail, fatal=fatal)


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

    def to_tree_dict(self) -> Dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "kind": "case",
            "description": self.description,
            "timeout_sec": self.timeout_sec,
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
    ) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
        def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
            self.add_case(
                name=name or fn.__name__,
                fn=fn,
                id=id,
                description=description,
                timeout_sec=timeout_sec,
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
    ) -> TestCaseDef:
        return self.current_group.add_case(
            name=name,
            fn=fn,
            id=id,
            description=description,
            timeout_sec=timeout_sec,
        )

    def testcase(
        self,
        name: Optional[str] = None,
        *,
        id: Optional[str] = None,
        description: str = "",
        timeout_sec: Optional[float] = None,
    ) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
        return self.current_group.testcase(
            name=name,
            id=id,
            description=description,
            timeout_sec=timeout_sec,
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
