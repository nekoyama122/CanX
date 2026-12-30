use crate::bridge::RtHostBridge;
use crate::clock::{monotonic_ns, RtWakeHandle};
use crate::e2e::{crc16_ccitt_false, crc8_autosar_2f, crc8_sae_j1850, xor_checksum};
use canx_codec::{extract_raw_bits, insert_raw_bits, ByteOrder};
use canx_core::{CanFrame, SysVarValue};
use crossbeam_channel::{bounded, Receiver, Sender};
use parking_lot::Mutex;
use rhai::{Array, Blob, CallFnOptions, Dynamic, Engine, EvalAltResult, ImmutableString, Map, Scope, AST};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::thread::JoinHandle;

const RHAI_LOG_QUEUE_CAP: usize = 4096;
const DEFAULT_MAX_OPERATIONS: u64 = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RhaiNodeSpec {
    pub node_id: String,
    pub bus_ids: Vec<String>,
    pub script_path: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RhaiNodeStatus {
    pub node_id: String,
    pub script_path: String,
    pub bus_ids: Vec<String>,
    pub active_timers: usize,
    pub tripped: bool,
    pub last_error: Option<String>,
    pub call_count: u64,
}

#[derive(Debug, Clone)]
struct RtLogEntry {
    node_id: String,
    level: String,
    message: String,
}

#[derive(Debug, Clone)]
struct RhaiTimerEntry {
    node_id: String,
    fn_name: String,
    period_ns: u64,
    next_due_ns: u64,
}

pub(crate) struct RhaiTimerRegistry {
    timers: Mutex<HashMap<String, RhaiTimerEntry>>,
}

impl RhaiTimerRegistry {
    fn new() -> Self {
        Self {
            timers: Mutex::new(HashMap::new()),
        }
    }

    fn set_timer(&self, node_id: &str, timer_name: &str, period_ms: f64, fn_name: &str) {
        let period_ns = if !period_ms.is_finite() || period_ms <= 0.1 {
            100_000
        } else {
            (period_ms * 1_000_000.0).round() as u64
        };
        let key = format!("{}::{}", node_id, timer_name);
        let now = monotonic_ns();
        self.timers.lock().insert(
            key,
            RhaiTimerEntry {
                node_id: node_id.to_string(),
                fn_name: fn_name.to_string(),
                period_ns,
                next_due_ns: now.saturating_add(period_ns),
            },
        );
    }

    fn cancel_timer(&self, node_id: &str, timer_name: &str) {
        let key = format!("{}::{}", node_id, timer_name);
        self.timers.lock().remove(&key);
    }

    fn remove_node(&self, node_id: &str) {
        self.timers.lock().retain(|_, t| t.node_id != node_id);
    }

    fn clear(&self) {
        self.timers.lock().clear();
    }

    fn count_for_node(&self, node_id: &str) -> usize {
        self.timers
            .lock()
            .values()
            .filter(|t| t.node_id == node_id)
            .count()
    }

    fn next_deadline_ns(&self) -> Option<u64> {
        self.timers.lock().values().map(|t| t.next_due_ns).min()
    }

    fn collect_due(&self, now_ns: u64) -> Vec<(String, String)> {
        let mut due = Vec::new();
        let mut guard = self.timers.lock();
        for t in guard.values_mut() {
            if t.next_due_ns <= now_ns {
                let next = t.next_due_ns.saturating_add(t.period_ns);
                t.next_due_ns = if now_ns.saturating_sub(t.next_due_ns) > t.period_ns.saturating_mul(2) {
                    now_ns.saturating_add(t.period_ns)
                } else {
                    next
                };
                due.push((t.node_id.clone(), t.fn_name.clone()));
            }
        }
        due
    }
}

#[derive(Clone)]
struct RhaiExecCtx {
    node_id: String,
    owner_id: String,
    bridge: Arc<dyn RtHostBridge>,
    timers: Arc<RhaiTimerRegistry>,
    wake: RtWakeHandle,
    log_tx: Sender<RtLogEntry>,
}

thread_local! {
    static CURRENT_RHAI_CTX: RefCell<Vec<RhaiExecCtx>> = const { RefCell::new(Vec::new()) };
}

struct RhaiCtxGuard;

impl RhaiCtxGuard {
    fn push(ctx: RhaiExecCtx) -> Self {
        CURRENT_RHAI_CTX.with(|cell| cell.borrow_mut().push(ctx));
        Self
    }
}

impl Drop for RhaiCtxGuard {
    fn drop(&mut self) {
        CURRENT_RHAI_CTX.with(|cell| {
            cell.borrow_mut().pop();
        });
    }
}

fn with_ctx<R>(f: impl FnOnce(&RhaiExecCtx) -> R) -> Option<R> {
    let ctx = CURRENT_RHAI_CTX.with(|cell| cell.borrow().last().cloned())?;
    Some(f(&ctx))
}

fn is_node_active_on_current_thread(node_id: &str) -> bool {
    CURRENT_RHAI_CTX.with(|cell| cell.borrow().iter().any(|ctx| ctx.node_id == node_id))
}

fn push_async_log(level: &str, message: String) {
    let _ = with_ctx(|ctx| {
        let _ = ctx.log_tx.try_send(RtLogEntry {
            node_id: ctx.node_id.clone(),
            level: level.to_string(),
            message,
        });
    });
}

fn dynamic_to_bytes(val: &Dynamic) -> Result<Vec<u8>, String> {
    if let Some(blob) = val.clone().try_cast::<Blob>() {
        return Ok(blob);
    }
    if let Some(arr) = val.clone().try_cast::<Array>() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let n = item
                .as_int()
                .map_err(|_| "Byte array must contain integers".to_string())?;
            out.push((n & 0xFF) as u8);
        }
        return Ok(out);
    }
    Err("Expected Array or Blob of bytes".to_string())
}

fn bytes_to_rhai_array(bytes: &[u8]) -> Array {
    bytes.iter().map(|&b| Dynamic::from(b as i64)).collect()
}

fn sysvar_to_dynamic(val: &SysVarValue) -> Dynamic {
    match val {
        SysVarValue::Int(i) => Dynamic::from(*i),
        SysVarValue::Float(f) => Dynamic::from(*f),
        SysVarValue::Bool(b) => Dynamic::from(*b),
        SysVarValue::String(s) => Dynamic::from(ImmutableString::from(s.as_str())),
        SysVarValue::Bytes(b) => Dynamic::from(bytes_to_rhai_array(b)),
        SysVarValue::Struct(fields) => {
            let mut m = Map::new();
            for (k, v) in fields {
                m.insert(k.as_str().into(), sysvar_to_dynamic(v));
            }
            Dynamic::from_map(m)
        }
    }
}

fn dynamic_to_sysvar(val: Dynamic) -> SysVarValue {
    if val.is_bool() {
        return SysVarValue::Bool(val.as_bool().unwrap_or(false));
    }
    if val.is_int() {
        return SysVarValue::Int(val.as_int().unwrap_or(0));
    }
    if val.is_float() {
        return SysVarValue::Float(val.as_float().unwrap_or(0.0));
    }
    if val.is_string() {
        return SysVarValue::String(val.into_string().unwrap_or_default());
    }
    if let Some(blob) = val.clone().try_cast::<Blob>() {
        return SysVarValue::Bytes(blob);
    }
    if let Some(arr) = val.clone().try_cast::<Array>() {
        let bytes = arr
            .into_iter()
            .filter_map(|v| v.as_int().ok().map(|n| (n & 0xFF) as u8))
            .collect();
        return SysVarValue::Bytes(bytes);
    }
    if let Some(map) = val.clone().try_cast::<Map>() {
        let mut st = BTreeMap::new();
        for (k, v) in map {
            st.insert(k.to_string(), dynamic_to_sysvar(v));
        }
        return SysVarValue::Struct(st);
    }
    SysVarValue::String(val.to_string())
}

fn build_rhai_engine(
    node_id: String,
    log_tx: Sender<RtLogEntry>,
) -> Engine {
    let mut engine = Engine::new();
    // Security & determinism hardening: no eval, no file/network/process IO, bounded ops & depth
    engine.disable_symbol("eval");
    engine.set_max_operations(DEFAULT_MAX_OPERATIONS);
    engine.set_max_expr_depths(32, 32);
    engine.set_max_call_levels(32);
    engine.set_max_string_size(16_384);
    engine.set_max_array_size(4096);
    engine.set_max_map_size(1024);

    let log_print_tx = log_tx.clone();
    let nid_print = node_id.clone();
    engine.on_print(move |s| {
        let _ = log_print_tx.try_send(RtLogEntry {
            node_id: nid_print.clone(),
            level: "info".to_string(),
            message: s.to_string(),
        });
    });

    let log_dbg_tx = log_tx;
    let nid_dbg = node_id;
    engine.on_debug(move |s, src, pos| {
        let _ = log_dbg_tx.try_send(RtLogEntry {
            node_id: nid_dbg.clone(),
            level: "info".to_string(),
            message: format!("[debug {:?} @ {}] {}", src, pos, s),
        });
    });

    // rt_tx_frame(bus_id, can_id, data)
    engine.register_fn("rt_tx_frame", |bus_id: &str, can_id: i64, data: Dynamic| -> bool {
        tx_frame_impl(bus_id, can_id, data, false, false)
    });
    // rt_tx_frame(bus_id, can_id, data, is_extended, is_fd)
    engine.register_fn(
        "rt_tx_frame",
        |bus_id: &str, can_id: i64, data: Dynamic, is_extended: bool, is_fd: bool| -> bool {
            tx_frame_impl(bus_id, can_id, data, is_extended, is_fd)
        },
    );

    // rt_tx_signal(bus_id, message, signals_map)
    engine.register_fn("rt_tx_signal", |bus_id: &str, message: &str, signals: Map| -> bool {
        let mut sigs = HashMap::with_capacity(signals.len());
        for (k, v) in signals {
            if let Ok(f) = v.as_float() {
                sigs.insert(k.to_string(), f);
            } else if let Ok(i) = v.as_int() {
                sigs.insert(k.to_string(), i as f64);
            } else if let Ok(b) = v.as_bool() {
                sigs.insert(k.to_string(), if b { 1.0 } else { 0.0 });
            }
        }
        with_ctx(|ctx| {
            if let Err(err) = ctx.bridge.validate_owner_bus(&ctx.owner_id, bus_id) {
                push_async_log("warn", format!("rt_tx_signal blocked: {}", err));
                return false;
            }
            match ctx.bridge.encode_signal(bus_id, message, &sigs) {
                Ok((can_id, is_ext, is_fd, data)) => {
                    let mut frame = CanFrame::new_data(bus_id, can_id, data, is_ext, is_fd, &ctx.node_id);
                    let now_ns = ctx.bridge.now_ns();
                    frame.timestamp_us = now_ns / 1000;
                    frame.hw_timestamp_ns = Some(monotonic_ns());
                    if let Err(err) = ctx.bridge.send_frame(frame) {
                        push_async_log("warn", format!("rt_tx_signal send failed: {}", err));
                        false
                    } else {
                        true
                    }
                }
                Err(err) => {
                    push_async_log("error", format!("rt_tx_signal encode failed: {}", err));
                    false
                }
            }
        })
        .unwrap_or(false)
    });

    // rt_pack(data_or_len, start_bit, length, is_motorola, raw_val) -> Array
    engine.register_fn(
        "rt_pack",
        |data_or_len: Dynamic, start_bit: i64, length: i64, is_motorola: bool, raw_val: i64| -> Array {
            let mut buf = if let Ok(len) = data_or_len.as_int() {
                vec![0u8; len.clamp(0, 64) as usize]
            } else {
                dynamic_to_bytes(&data_or_len).unwrap_or_default()
            };
            if start_bit >= 0 && length > 0 && length <= 64 {
                let order = if is_motorola {
                    ByteOrder::Motorola
                } else {
                    ByteOrder::Intel
                };
                insert_raw_bits(&mut buf, start_bit as u16, length as u16, order, raw_val as u64);
            }
            bytes_to_rhai_array(&buf)
        },
    );

    // rt_unpack_sig(data, start_bit, length, is_motorola, is_signed) -> i64
    engine.register_fn(
        "rt_unpack_sig",
        |data: Dynamic, start_bit: i64, length: i64, is_motorola: bool, is_signed: bool| -> i64 {
            let Ok(bytes) = dynamic_to_bytes(&data) else {
                return 0;
            };
            if start_bit < 0 || length <= 0 || length > 64 {
                return 0;
            }
            let order = if is_motorola {
                ByteOrder::Motorola
            } else {
                ByteOrder::Intel
            };
            let raw_u = extract_raw_bits(&bytes, start_bit as u16, length as u16, order);
            if is_signed && (length as u16) < 64 {
                let sign_bit = 1u64 << ((length as u16) - 1);
                if (raw_u & sign_bit) != 0 {
                    let mask = !((1u64 << (length as u16)) - 1);
                    return (raw_u | mask) as i64;
                }
            }
            raw_u as i64
        },
    );

    // CRC / Checksum primitives
    engine.register_fn("rt_crc8_sae_j1850", |data: Dynamic| -> i64 {
        dynamic_to_bytes(&data)
            .map(|b| crc8_sae_j1850(&b) as i64)
            .unwrap_or(0)
    });
    engine.register_fn("rt_crc8_autosar_2f", |data: Dynamic| -> i64 {
        dynamic_to_bytes(&data)
            .map(|b| crc8_autosar_2f(&b) as i64)
            .unwrap_or(0)
    });
    engine.register_fn("rt_crc16_ccitt", |data: Dynamic| -> i64 {
        dynamic_to_bytes(&data)
            .map(|b| crc16_ccitt_false(&b) as i64)
            .unwrap_or(0)
    });
    engine.register_fn("rt_xor_checksum", |data: Dynamic| -> i64 {
        dynamic_to_bytes(&data)
            .map(|b| xor_checksum(&b) as i64)
            .unwrap_or(0)
    });

    // rt_set_bits / rt_get_bits (both integer and byte-array overloads)
    engine.register_fn(
        "rt_set_bits",
        |val: i64, start_bit: i64, len: i64, bits: i64| -> i64 {
            if start_bit < 0 || len <= 0 || len > 64 || start_bit >= 64 {
                return val;
            }
            let mask = if len == 64 {
                u64::MAX
            } else {
                (1u64 << (len as u32)) - 1
            };
            let shifted_mask = mask.checked_shl(start_bit as u32).unwrap_or(0);
            let shifted_bits = ((bits as u64) & mask)
                .checked_shl(start_bit as u32)
                .unwrap_or(0);
            (((val as u64) & !shifted_mask) | shifted_bits) as i64
        },
    );
    engine.register_fn(
        "rt_set_bits",
        |data: Array, start_bit: i64, len: i64, bits: i64| -> Array {
            let mut buf = dynamic_to_bytes(&Dynamic::from_array(data)).unwrap_or_default();
            if start_bit >= 0 && len > 0 && len <= 64 {
                insert_raw_bits(
                    &mut buf,
                    start_bit as u16,
                    len as u16,
                    ByteOrder::Intel,
                    bits as u64,
                );
            }
            bytes_to_rhai_array(&buf)
        },
    );
    engine.register_fn("rt_get_bits", |val: i64, start_bit: i64, len: i64| -> i64 {
        if start_bit < 0 || len <= 0 || len > 64 || start_bit >= 64 {
            return 0;
        }
        let mask = if len == 64 {
            u64::MAX
        } else {
            (1u64 << (len as u32)) - 1
        };
        (((val as u64) >> (start_bit as u32)) & mask) as i64
    });
    engine.register_fn("rt_get_bits", |data: Array, start_bit: i64, len: i64| -> i64 {
        let buf = dynamic_to_bytes(&Dynamic::from_array(data)).unwrap_or_default();
        if start_bit < 0 || len <= 0 || len > 64 {
            return 0;
        }
        extract_raw_bits(&buf, start_bit as u16, len as u16, ByteOrder::Intel) as i64
    });

    // Timers
    engine.register_fn("rt_set_timer", |name: &str, period_ms: i64, fn_name: &str| {
        let _ = with_ctx(|ctx| {
            ctx.timers
                .set_timer(&ctx.node_id, name, period_ms as f64, fn_name);
            ctx.wake.wake();
        });
    });
    engine.register_fn("rt_set_timer", |name: &str, period_ms: f64, fn_name: &str| {
        let _ = with_ctx(|ctx| {
            ctx.timers.set_timer(&ctx.node_id, name, period_ms, fn_name);
            ctx.wake.wake();
        });
    });
    engine.register_fn("rt_cancel_timer", |name: &str| {
        let _ = with_ctx(|ctx| {
            ctx.timers.cancel_timer(&ctx.node_id, name);
        });
    });

    // Time & SysVars & Logging
    engine.register_fn("rt_now_us", || -> i64 {
        with_ctx(|ctx| ctx.bridge.now_us() as i64).unwrap_or(0)
    });
    engine.register_fn("rt_sysvar_get", |name: &str| -> Dynamic {
        with_ctx(|ctx| {
            ctx.bridge
                .sysvar_get(name)
                .map(|v| sysvar_to_dynamic(&v))
                .unwrap_or(Dynamic::UNIT)
        })
        .unwrap_or(Dynamic::UNIT)
    });
    engine.register_fn("rt_sysvar_set", |name: &str, value: Dynamic| {
        let _ = with_ctx(|ctx| {
            ctx.bridge
                .sysvar_set(name, dynamic_to_sysvar(value), &ctx.node_id);
        });
    });
    engine.register_fn("rt_log_info", |msg: &str| {
        push_async_log("info", msg.to_string());
    });
    engine.register_fn("rt_log_warn", |msg: &str| {
        push_async_log("warn", msg.to_string());
    });
    engine.register_fn("rt_log_error", |msg: &str| {
        push_async_log("error", msg.to_string());
    });

    engine
}

fn tx_frame_impl(
    bus_id: &str,
    can_id: i64,
    data: Dynamic,
    is_extended: bool,
    is_fd: bool,
) -> bool {
    let Ok(bytes) = dynamic_to_bytes(&data) else {
        push_async_log("error", "rt_tx_frame: invalid byte array".to_string());
        return false;
    };
    with_ctx(|ctx| {
        if let Err(err) = ctx.bridge.validate_owner_bus(&ctx.owner_id, bus_id) {
            push_async_log("warn", format!("rt_tx_frame blocked: {}", err));
            return false;
        }
        let mut frame = CanFrame::new_data(
            bus_id,
            can_id.max(0) as u32,
            bytes,
            is_extended,
            is_fd,
            &ctx.node_id,
        );
        let now_ns = ctx.bridge.now_ns();
        frame.timestamp_us = now_ns / 1000;
        frame.hw_timestamp_ns = Some(monotonic_ns());
        if let Err(err) = ctx.bridge.send_frame(frame) {
            push_async_log("warn", format!("rt_tx_frame failed: {}", err));
            false
        } else {
            true
        }
    })
    .unwrap_or(false)
}

pub(crate) struct RhaiNodeInstance {
    pub spec: RhaiNodeSpec,
    engine: Engine,
    ast: AST,
    scope: Scope<'static>,
    has_on_start: bool,
    has_on_stop: bool,
    has_on_message: bool,
    has_on_sysvar_change: bool,
    tripped: bool,
    last_error: Option<String>,
    call_count: u64,
}

impl RhaiNodeInstance {
    fn compile(spec: RhaiNodeSpec, log_tx: Sender<RtLogEntry>) -> Result<Self, String> {
        let engine = build_rhai_engine(spec.node_id.clone(), log_tx);
        let ast = engine
            .compile(&spec.source)
            .map_err(|e| format!("Rhai compile error in '{}': {}", spec.script_path, e))?;

        let mut has_on_start = false;
        let mut has_on_stop = false;
        let mut has_on_message = false;
        let mut has_on_sysvar_change = false;
        for f in ast.iter_functions() {
            match (f.name, f.params.len()) {
                ("on_start", 0) => has_on_start = true,
                ("on_stop", 0) => has_on_stop = true,
                ("on_message", 1) => has_on_message = true,
                ("on_sysvar_change", 2) => has_on_sysvar_change = true,
                _ => {}
            }
        }

        Ok(Self {
            spec,
            engine,
            ast,
            scope: Scope::new(),
            has_on_start,
            has_on_stop,
            has_on_message,
            has_on_sysvar_change,
            tripped: false,
            last_error: None,
            call_count: 0,
        })
    }

    fn make_ctx(
        &self,
        bridge: &Arc<dyn RtHostBridge>,
        timers: &Arc<RhaiTimerRegistry>,
        wake: &RtWakeHandle,
        log_tx: &Sender<RtLogEntry>,
    ) -> RhaiExecCtx {
        RhaiExecCtx {
            node_id: self.spec.node_id.clone(),
            owner_id: format!("node:{}", self.spec.node_id),
            bridge: Arc::clone(bridge),
            timers: Arc::clone(timers),
            wake: wake.clone(),
            log_tx: log_tx.clone(),
        }
    }

    fn handle_eval_result(&mut self, res: Result<Dynamic, Box<EvalAltResult>>, log_tx: &Sender<RtLogEntry>) {
        if let Err(err) = res {
            let is_ops = matches!(*err, EvalAltResult::ErrorTooManyOperations(_));
            let msg = if is_ops {
                self.tripped = true;
                format!(
                    "Rhai node '{}' tripped max_operations circuit breaker: {}",
                    self.spec.node_id, err
                )
            } else {
                format!("Rhai node '{}' error: {}", self.spec.node_id, err)
            };
            self.last_error = Some(msg.clone());
            let _ = log_tx.try_send(RtLogEntry {
                node_id: self.spec.node_id.clone(),
                level: "error".to_string(),
                message: msg,
            });
        }
    }

    fn call_on_start(
        &mut self,
        bridge: &Arc<dyn RtHostBridge>,
        timers: &Arc<RhaiTimerRegistry>,
        wake: &RtWakeHandle,
        log_tx: &Sender<RtLogEntry>,
    ) {
        if self.tripped {
            return;
        }
        let _guard = RhaiCtxGuard::push(self.make_ctx(bridge, timers, wake, log_tx));
        self.call_count += 1;
        // Run top-level statements into isolated Scope without rewinding
        if let Err(err) = self.engine.run_ast_with_scope(&mut self.scope, &self.ast) {
            self.handle_eval_result(Err(err), log_tx);
            return;
        }
        if self.has_on_start {
            let opts = CallFnOptions::new().eval_ast(false).rewind_scope(false);
            let res = self
                .engine
                .call_fn_with_options(opts, &mut self.scope, &self.ast, "on_start", ());
            self.handle_eval_result(res, log_tx);
        }
    }

    fn call_on_stop(
        &mut self,
        bridge: &Arc<dyn RtHostBridge>,
        timers: &Arc<RhaiTimerRegistry>,
        wake: &RtWakeHandle,
        log_tx: &Sender<RtLogEntry>,
    ) {
        if !self.has_on_stop || self.tripped {
            return;
        }
        let _guard = RhaiCtxGuard::push(self.make_ctx(bridge, timers, wake, log_tx));
        self.call_count += 1;
        let opts = CallFnOptions::new().eval_ast(false).rewind_scope(false);
        let res = self
            .engine
            .call_fn_with_options(opts, &mut self.scope, &self.ast, "on_stop", ());
        self.handle_eval_result(res, log_tx);
    }

    fn call_on_message(
        &mut self,
        frame_map: Map,
        bridge: &Arc<dyn RtHostBridge>,
        timers: &Arc<RhaiTimerRegistry>,
        wake: &RtWakeHandle,
        log_tx: &Sender<RtLogEntry>,
    ) {
        if !self.has_on_message || self.tripped {
            return;
        }
        let _guard = RhaiCtxGuard::push(self.make_ctx(bridge, timers, wake, log_tx));
        self.call_count += 1;
        let opts = CallFnOptions::new().eval_ast(false).rewind_scope(false);
        let res = self.engine.call_fn_with_options(
            opts,
            &mut self.scope,
            &self.ast,
            "on_message",
            (frame_map,),
        );
        self.handle_eval_result(res, log_tx);
    }

    fn call_on_sysvar_change(
        &mut self,
        name: &str,
        val: Dynamic,
        bridge: &Arc<dyn RtHostBridge>,
        timers: &Arc<RhaiTimerRegistry>,
        wake: &RtWakeHandle,
        log_tx: &Sender<RtLogEntry>,
    ) {
        if !self.has_on_sysvar_change || self.tripped {
            return;
        }
        let _guard = RhaiCtxGuard::push(self.make_ctx(bridge, timers, wake, log_tx));
        self.call_count += 1;
        let opts = CallFnOptions::new().eval_ast(false).rewind_scope(false);
        let res = self.engine.call_fn_with_options(
            opts,
            &mut self.scope,
            &self.ast,
            "on_sysvar_change",
            (ImmutableString::from(name), val),
        );
        self.handle_eval_result(res, log_tx);
    }

    fn call_timer_fn(
        &mut self,
        fn_name: &str,
        bridge: &Arc<dyn RtHostBridge>,
        timers: &Arc<RhaiTimerRegistry>,
        wake: &RtWakeHandle,
        log_tx: &Sender<RtLogEntry>,
    ) {
        if self.tripped {
            return;
        }
        let _guard = RhaiCtxGuard::push(self.make_ctx(bridge, timers, wake, log_tx));
        self.call_count += 1;
        let opts = CallFnOptions::new().eval_ast(false).rewind_scope(false);
        let res = self
            .engine
            .call_fn_with_options(opts, &mut self.scope, &self.ast, fn_name, ());
        self.handle_eval_result(res, log_tx);
    }
}

pub(crate) struct RhaiRuntime {
    nodes: Mutex<HashMap<String, Arc<Mutex<RhaiNodeInstance>>>>,
    timers: Arc<RhaiTimerRegistry>,
    log_tx: Option<Sender<RtLogEntry>>,
    log_worker: Option<JoinHandle<()>>,
}

impl RhaiRuntime {
    pub fn new(bridge: Arc<dyn RtHostBridge>) -> Self {
        let (log_tx, log_rx): (Sender<RtLogEntry>, Receiver<RtLogEntry>) =
            bounded(RHAI_LOG_QUEUE_CAP);
        let worker_bridge = Arc::clone(&bridge);
        let handle = std::thread::Builder::new()
            .name("canx-rt-rhai-log".into())
            .spawn(move || {
                while let Ok(entry) = log_rx.recv() {
                    worker_bridge.push_log(&entry.node_id, &entry.level, entry.message);
                }
            })
            .ok();

        Self {
            nodes: Mutex::new(HashMap::new()),
            timers: Arc::new(RhaiTimerRegistry::new()),
            log_tx: Some(log_tx),
            log_worker: handle,
        }
    }

    fn log_sender(&self) -> Sender<RtLogEntry> {
        self.log_tx
            .as_ref()
            .expect("RhaiRuntime log_tx active before Drop")
            .clone()
    }

    pub fn start_nodes(
        &self,
        specs: Vec<RhaiNodeSpec>,
        bridge: &Arc<dyn RtHostBridge>,
        wake: &RtWakeHandle,
    ) -> Result<(), String> {
        self.timers.clear();
        let tx = self.log_sender();
        let mut compiled = HashMap::new();
        for spec in specs {
            let id = spec.node_id.clone();
            let inst = RhaiNodeInstance::compile(spec, tx.clone())?;
            compiled.insert(id, Arc::new(Mutex::new(inst)));
        }

        let ordered: Vec<Arc<Mutex<RhaiNodeInstance>>> = compiled.values().cloned().collect();
        *self.nodes.lock() = compiled;

        for node_arc in ordered {
            let mut node = node_arc.lock();
            node.call_on_start(bridge, &self.timers, wake, &tx);
        }
        Ok(())
    }

    pub fn stop_all(&self, bridge: &Arc<dyn RtHostBridge>, wake: &RtWakeHandle) {
        self.timers.clear();
        let tx = self.log_sender();
        let nodes: Vec<Arc<Mutex<RhaiNodeInstance>>> = {
            let mut guard = self.nodes.lock();
            guard.drain().map(|(_, v)| v).collect()
        };
        for node_arc in nodes {
            let mut node = node_arc.lock();
            node.call_on_stop(bridge, &self.timers, wake, &tx);
        }
    }

    pub fn remove_node(
        &self,
        node_id: &str,
        bridge: &Arc<dyn RtHostBridge>,
        wake: &RtWakeHandle,
    ) -> bool {
        self.timers.remove_node(node_id);
        let removed = self.nodes.lock().remove(node_id);
        if let Some(node_arc) = removed {
            let tx = self.log_sender();
            let mut node = node_arc.lock();
            node.call_on_stop(bridge, &self.timers, wake, &tx);
            true
        } else {
            false
        }
    }

    pub fn on_frame(
        &self,
        frame: &CanFrame,
        decoded: Option<(&str, &HashMap<String, f64>)>,
        bridge: &Arc<dyn RtHostBridge>,
        wake: &RtWakeHandle,
    ) {
        // Snapshot Arcs under `self.nodes` lock and DROP `self.nodes` lock BEFORE
        // locking any individual `RhaiNodeInstance` to prevent AB-BA lock-order inversion.
        let snapshot: Vec<(String, Arc<Mutex<RhaiNodeInstance>>)> = {
            let guard = self.nodes.lock();
            guard
                .iter()
                .map(|(node_id, n)| (node_id.clone(), Arc::clone(n)))
                .collect()
        };

        let mut targets = Vec::new();
        for (node_id, node_arc) in snapshot {
            if is_node_active_on_current_thread(&node_id) {
                continue;
            }
            let g = node_arc.lock();
            if g.tripped || !g.has_on_message {
                continue;
            }
            // Self-echo guard: skip delivering Tx frame to the exact node that emitted it
            if frame.direction == canx_core::FrameDirection::Tx
                && frame.source == g.spec.node_id
            {
                continue;
            }
            if g.spec.bus_ids.is_empty() || g.spec.bus_ids.iter().any(|b| b == &frame.bus_id) {
                drop(g);
                targets.push(node_arc);
            }
        }

        if targets.is_empty() {
            return;
        }

        let mut frame_map = Map::new();
        frame_map.insert("id".into(), Dynamic::from(frame.id as i64));
        frame_map.insert(
            "bus_id".into(),
            Dynamic::from(ImmutableString::from(frame.bus_id.as_str())),
        );
        frame_map.insert("channel".into(), Dynamic::from(frame.channel as i64));
        frame_map.insert("is_extended".into(), Dynamic::from(frame.is_extended));
        frame_map.insert("is_fd".into(), Dynamic::from(frame.is_fd));
        frame_map.insert("brs".into(), Dynamic::from(frame.brs));
        frame_map.insert("dlc".into(), Dynamic::from(frame.dlc as i64));
        frame_map.insert("data".into(), Dynamic::from(bytes_to_rhai_array(&frame.data)));
        frame_map.insert(
            "timestamp_us".into(),
            Dynamic::from(frame.timestamp_us as i64),
        );
        frame_map.insert(
            "hw_timestamp_ns".into(),
            Dynamic::from(frame.hw_timestamp_ns.map(|n| n as i64).unwrap_or(-1)),
        );
        if let Some((msg_name, sig_map)) = decoded {
            frame_map.insert(
                "message_name".into(),
                Dynamic::from(ImmutableString::from(msg_name)),
            );
            let mut s_map = Map::new();
            for (k, &v) in sig_map {
                s_map.insert(k.as_str().into(), Dynamic::from(v));
            }
            frame_map.insert("signals".into(), Dynamic::from_map(s_map));
        } else {
            frame_map.insert("message_name".into(), Dynamic::from(ImmutableString::new()));
            frame_map.insert("signals".into(), Dynamic::from_map(Map::new()));
        }

        let tx = self.log_sender();
        for node_arc in targets {
            let mut node = node_arc.lock();
            node.call_on_message(
                frame_map.clone(),
                bridge,
                &self.timers,
                wake,
                &tx,
            );
        }
    }

    pub fn on_sysvar_change(
        &self,
        name: &str,
        value: &SysVarValue,
        bridge: &Arc<dyn RtHostBridge>,
        wake: &RtWakeHandle,
    ) {
        let snapshot: Vec<(String, Arc<Mutex<RhaiNodeInstance>>)> = {
            let guard = self.nodes.lock();
            guard
                .iter()
                .map(|(node_id, n)| (node_id.clone(), Arc::clone(n)))
                .collect()
        };

        let mut targets = Vec::new();
        for (node_id, node_arc) in snapshot {
            if is_node_active_on_current_thread(&node_id) {
                continue;
            }
            let g = node_arc.lock();
            if !g.tripped && g.has_on_sysvar_change {
                drop(g);
                targets.push(node_arc);
            }
        }
        if targets.is_empty() {
            return;
        }
        let dyn_val = sysvar_to_dynamic(value);
        let tx = self.log_sender();
        for node_arc in targets {
            let mut node = node_arc.lock();
            node.call_on_sysvar_change(
                name,
                dyn_val.clone(),
                bridge,
                &self.timers,
                wake,
                &tx,
            );
        }
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        self.timers.next_deadline_ns()
    }

    pub fn run_due_timers(
        &self,
        now_ns: u64,
        bridge: &Arc<dyn RtHostBridge>,
        wake: &RtWakeHandle,
    ) {
        let due = self.timers.collect_due(now_ns);
        if due.is_empty() {
            return;
        }
        let tx = self.log_sender();
        for (node_id, fn_name) in due {
            if is_node_active_on_current_thread(&node_id) {
                continue;
            }
            let node_arc = { self.nodes.lock().get(&node_id).cloned() };
            if let Some(arc) = node_arc {
                let mut node = arc.lock();
                node.call_timer_fn(&fn_name, bridge, &self.timers, wake, &tx);
            }
        }
    }

    pub fn statuses(&self) -> Vec<RhaiNodeStatus> {
        let nodes: Vec<Arc<Mutex<RhaiNodeInstance>>> =
            self.nodes.lock().values().cloned().collect();
        let mut out: Vec<RhaiNodeStatus> = nodes
            .into_iter()
            .map(|n| {
                let g = n.lock();
                RhaiNodeStatus {
                    node_id: g.spec.node_id.clone(),
                    script_path: g.spec.script_path.clone(),
                    bus_ids: g.spec.bus_ids.clone(),
                    active_timers: self.timers.count_for_node(&g.spec.node_id),
                    tripped: g.tripped,
                    last_error: g.last_error.clone(),
                    call_count: g.call_count,
                }
            })
            .collect();
        out.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        out
    }
}

impl Drop for RhaiRuntime {
    fn drop(&mut self) {
        self.nodes.lock().clear();
        self.log_tx.take();
        if let Some(handle) = self.log_worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::testing::MockRtHostBridge;

    #[test]
    fn test_rhai_hooks_natives_pack_unpack_and_circuit_breaker() {
        let bridge: Arc<dyn RtHostBridge> = Arc::new(MockRtHostBridge::new());
        let mock = Arc::new(MockRtHostBridge::new());
        let rt_bridge: Arc<dyn RtHostBridge> = mock.clone();
        let wake = RtWakeHandle::new();
        let runtime = RhaiRuntime::new(Arc::clone(&rt_bridge));

        let script = r#"
            fn on_start() {
                rt_sysvar_set("Init::Done", true);
                let packed = rt_pack(8, 0, 10, false, 825);
                let unpacked = rt_unpack_sig(packed, 0, 10, false, false);
                rt_sysvar_set("Test::IntelUnpack", unpacked);

                let moto = rt_pack(8, 23, 16, true, -1254);
                let moto_u = rt_unpack_sig(moto, 23, 16, true, true);
                rt_sysvar_set("Test::MotoUnpack", moto_u);

                let c1 = rt_crc8_sae_j1850([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]);
                let c2 = rt_crc8_autosar_2f([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]);
                let c3 = rt_crc16_ccitt([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]);
                let xr = rt_xor_checksum([0x12, 0x34, 0x56]);
                rt_sysvar_set("Test::CRC", c1 * 1000000 + c2 * 1000 + xr);
                rt_sysvar_set("Test::CRC16", c3);

                let bits = rt_set_bits(0, 4, 4, 0xA);
                rt_sysvar_set("Test::Bits", rt_get_bits(bits, 4, 4));
                rt_log_info("started rhai node");
            }

            fn on_message(frame) {
                if frame.id == 0x100 {
                    rt_tx_frame(frame.bus_id, 0x101, [0xAA, frame.data[0]]);
                }
            }

            fn on_sysvar_change(name, value) {
                if name == "Cmd::Go" && value == 1 {
                    rt_sysvar_set("Cmd::Ack", 42);
                }
            }
        "#;

        runtime
            .start_nodes(
                vec![RhaiNodeSpec {
                    node_id: "ecu_rhai_1".into(),
                    bus_ids: vec!["bus0".into()],
                    script_path: "nodes/ecu_rhai_1.rhai".into(),
                    source: script.into(),
                }],
                &rt_bridge,
                &wake,
            )
            .unwrap();

        assert_eq!(mock.sysvar_get("Init::Done"), Some(SysVarValue::Bool(true)));
        assert_eq!(mock.sysvar_get("Test::IntelUnpack"), Some(SysVarValue::Int(825)));
        assert_eq!(mock.sysvar_get("Test::MotoUnpack"), Some(SysVarValue::Int(-1254)));
        assert_eq!(mock.sysvar_get("Test::CRC16"), Some(SysVarValue::Int(0x29B1)));
        assert_eq!(mock.sysvar_get("Test::Bits"), Some(SysVarValue::Int(0xA)));
        assert_eq!(
            mock.sysvar_get("Test::CRC"),
            Some(SysVarValue::Int(
                (0x4B * 1_000_000) + (0xDF * 1_000) + (0x12 ^ 0x34 ^ 0x56)
            ))
        );

        let rx = CanFrame::new_data("bus0", 0x100, vec![0x55, 0x00], false, false, "tester");
        runtime.on_frame(&rx, None, &rt_bridge, &wake);
        let sent = mock.take_sent_frames();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id, 0x101);
        assert_eq!(sent[0].data, vec![0xAA, 0x55]);

        runtime.on_sysvar_change("Cmd::Go", &SysVarValue::Int(1), &rt_bridge, &wake);
        assert_eq!(mock.sysvar_get("Cmd::Ack"), Some(SysVarValue::Int(42)));

        // Circuit breaker & disabled eval
        let _ = bridge;
        let bad_compile = RhaiNodeInstance::compile(
            RhaiNodeSpec {
                node_id: "evil".into(),
                bus_ids: vec![],
                script_path: "evil.rhai".into(),
                source: r#"fn on_start() { eval("1 + 1"); }"#.into(),
            },
            runtime.log_sender(),
        );
        // `eval` is disabled -> compile or runtime fails
        if let Ok(mut inst) = bad_compile {
            inst.call_on_start(&rt_bridge, &runtime.timers, &wake, &runtime.log_sender());
            assert!(inst.last_error.is_some());
        }

        // Infinite loop trips max_operations
        runtime
            .start_nodes(
                vec![RhaiNodeSpec {
                    node_id: "loop_node".into(),
                    bus_ids: vec![],
                    script_path: "loop.rhai".into(),
                    source: "fn on_start() { loop { let x = 1; } }".into(),
                }],
                &rt_bridge,
                &wake,
            )
            .unwrap();
        let st = runtime.statuses();
        assert!(st[0].tripped, "infinite loop must trip max_operations");
    }
}
