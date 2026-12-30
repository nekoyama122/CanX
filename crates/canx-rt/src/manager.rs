use crate::bridge::RtHostBridge;
use crate::clock::{monotonic_ns, RtWakeHandle, WinTimerPeriodGuard};
use crate::cyclic::{
    CyclicFault, CyclicTaskConfig, CyclicTaskStats, CyclicTaskTable, CyclicTaskUpdate,
};
use crate::isotp::{IsoTpConfig, IsoTpManager, IsoTpSession, IsoTpSessionStats};
use crate::monitor::{
    CycleMonitorConfig, CycleMonitorStats, LatencyMonitorConfig, LatencyMonitorStats,
    TimingMonitorRegistry,
};
use crate::rhai_runtime::{RhaiNodeSpec, RhaiNodeStatus, RhaiRuntime};
use crate::trigger::{TriggerEngine, TriggerRuleConfig, TriggerStats};
use canx_core::{CanFrame, SysVarValue};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

const MAX_RT_FRAME_DEPTH: u8 = 4;

thread_local! {
    static RT_FRAME_DEPTH: Cell<u8> = const { Cell::new(0) };
}

struct FrameDepthGuard;

impl FrameDepthGuard {
    fn try_enter() -> Option<Self> {
        RT_FRAME_DEPTH.with(|d| {
            let cur = d.get();
            if cur >= MAX_RT_FRAME_DEPTH {
                None
            } else {
                d.set(cur + 1);
                Some(Self)
            }
        })
    }
}

impl Drop for FrameDepthGuard {
    fn drop(&mut self) {
        RT_FRAME_DEPTH.with(|d| {
            d.set(d.get().saturating_sub(1));
        });
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RtStatusSnapshot {
    pub running: bool,
    pub timer_thread_active: bool,
    pub timer_wakeup_count: u64,
    pub cyclic_tasks: Vec<CyclicTaskStats>,
    pub triggers: Vec<TriggerStats>,
    pub cycle_monitors: Vec<CycleMonitorStats>,
    pub latency_monitors: Vec<LatencyMonitorStats>,
    pub rhai_nodes: Vec<RhaiNodeStatus>,
    pub isotp_sessions: Vec<IsoTpSessionStats>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RtCleanupReport {
    pub owner_id: String,
    pub cyclic_removed: usize,
    pub triggers_removed: usize,
    pub monitors_removed: usize,
    pub isotp_removed: usize,
    pub rhai_removed: usize,
}

struct RtSharedState {
    bridge: Arc<dyn RtHostBridge>,
    wake: RtWakeHandle,
    cyclic: CyclicTaskTable,
    triggers: TriggerEngine,
    monitors: TimingMonitorRegistry,
    isotp: IsoTpManager,
    rhai: RhaiRuntime,
    running: AtomicBool,
    stop_thread: AtomicBool,
    timer_thread_active: AtomicBool,
    timer_wakeup_count: AtomicU64,
}

pub struct RealtimeManager {
    state: Arc<RtSharedState>,
    timer_thread: Mutex<Option<JoinHandle<()>>>,
}

impl RealtimeManager {
    pub fn new(bridge: Arc<dyn RtHostBridge>) -> Arc<Self> {
        let wake = RtWakeHandle::new();
        let rhai = RhaiRuntime::new(Arc::clone(&bridge));
        let state = Arc::new(RtSharedState {
            bridge,
            wake,
            cyclic: CyclicTaskTable::new(),
            triggers: TriggerEngine::new(),
            monitors: TimingMonitorRegistry::new(),
            isotp: IsoTpManager::new(),
            rhai,
            running: AtomicBool::new(false),
            stop_thread: AtomicBool::new(false),
            timer_thread_active: AtomicBool::new(false),
            timer_wakeup_count: AtomicU64::new(0),
        });

        let thread_state = Arc::clone(&state);
        let handle = std::thread::Builder::new()
            .name("canx-rt-timer".into())
            .spawn(move || Self::timer_loop(thread_state))
            .ok();

        Arc::new(Self {
            state,
            timer_thread: Mutex::new(handle),
        })
    }

    fn timer_loop(state: Arc<RtSharedState>) {
        state.timer_thread_active.store(true, Ordering::Release);
        let waiter = state.wake.waiter();
        let mut timer_period_guard: Option<WinTimerPeriodGuard> = None;

        while !state.stop_thread.load(Ordering::Acquire) {
            // CRITICAL: Reset wake event BEFORE scanning deadlines/queues
            waiter.reset_before_scan();

            let next_cyclic = state.cyclic.next_deadline_ns();
            let next_trig = state.triggers.next_deadline_ns();
            let next_rhai = state.rhai.next_deadline_ns();
            let next_lat = state.monitors.next_wall_timeout_ns();

            let earliest = [next_cyclic, next_trig, next_rhai, next_lat]
                .into_iter()
                .flatten()
                .min();

            let Some(deadline_ns) = earliest else {
                // Idle: drop 1ms timer guard and block with 0 CPU wakeups
                timer_period_guard.take();
                waiter.wait_idle(&state.stop_thread);
                continue;
            };

            if timer_period_guard.is_none() {
                timer_period_guard = Some(WinTimerPeriodGuard::acquire());
            }

            waiter.wait_until_ns(deadline_ns, &state.stop_thread);
            if state.stop_thread.load(Ordering::Acquire) {
                break;
            }
            state.timer_wakeup_count.fetch_add(1, Ordering::Relaxed);

            let now_ns = monotonic_ns();

            // 1. Due cyclic tasks (collect under lock, release lock, then transmit)
            let due_cyclic = state.cyclic.collect_due(now_ns);
            if !due_cyclic.is_empty() {
                state
                    .cyclic
                    .execute_prepared(due_cyclic, state.bridge.as_ref());
            }

            // 2. Due delayed triggers
            let due_triggers = state.triggers.collect_due_delayed(now_ns);
            for exec in due_triggers {
                state
                    .triggers
                    .execute_prepared(exec, state.bridge.as_ref(), &state.cyclic);
            }

            // 3. Due Rhai timers
            state
                .rhai
                .run_due_timers(now_ns, &state.bridge, &state.wake);

            // 4. Live latency timeouts
            state.monitors.check_wall_timeouts(now_ns);
        }

        drop(timer_period_guard);
        state.timer_thread_active.store(false, Ordering::Release);
    }

    pub fn bridge(&self) -> &Arc<dyn RtHostBridge> {
        &self.state.bridge
    }

    pub fn start_session(&self, rhai_nodes: Vec<RhaiNodeSpec>) -> Result<(), String> {
        self.stop_session();
        self.state.running.store(true, Ordering::Release);
        if !rhai_nodes.is_empty() {
            if let Err(err) =
                self.state
                    .rhai
                    .start_nodes(rhai_nodes, &self.state.bridge, &self.state.wake)
            {
                self.state.running.store(false, Ordering::Release);
                self.state
                    .rhai
                    .stop_all(&self.state.bridge, &self.state.wake);
                return Err(err);
            }
        }
        self.state.wake.wake();
        Ok(())
    }

    pub fn stop_session(&self) {
        self.state.running.store(false, Ordering::Release);
        self.state
            .rhai
            .stop_all(&self.state.bridge, &self.state.wake);
        self.state.cyclic.clear();
        self.state.triggers.clear();
        self.state.monitors.clear();
        self.state.isotp.clear();
        self.state.wake.wake();
    }

    pub fn cleanup_owner(&self, owner_id: &str) -> RtCleanupReport {
        let cyclic_removed = self.state.cyclic.stop_by_owner(owner_id);
        let triggers_removed = self.state.triggers.remove_by_owner(owner_id);
        let monitors_removed = self.state.monitors.remove_by_owner(owner_id);
        let isotp_removed = self.state.isotp.cleanup_owner(owner_id);
        let rhai_removed = if let Some(node_id) = owner_id.strip_prefix("node:") {
            usize::from(
                self.state
                    .rhai
                    .remove_node(node_id, &self.state.bridge, &self.state.wake),
            )
        } else {
            0
        };
        self.state.wake.wake();
        RtCleanupReport {
            owner_id: owner_id.to_string(),
            cyclic_removed,
            triggers_removed,
            monitors_removed,
            isotp_removed,
            rhai_removed,
        }
    }

    /// Hot-path synchronous CAN frame ingress.
    ///
    /// Enforces unified `RT_FRAME_DEPTH <= 4` re-entrancy guard across both
    /// TriggerEngine and Rhai `on_message`.
    pub fn on_can_frame(
        &self,
        frame: &CanFrame,
        decoded: Option<(&str, &HashMap<String, f64>)>,
    ) {
        let Some(_depth) = FrameDepthGuard::try_enter() else {
            return;
        };

        self.state.monitors.on_frame(frame);
        self.state
            .isotp
            .on_frame(frame, self.state.bridge.as_ref());

        let wake_for_trigger = self.state.triggers.on_frame(
            frame,
            decoded,
            self.state.bridge.as_ref(),
            &self.state.cyclic,
        );
        if wake_for_trigger {
            self.state.wake.wake();
        }

        self.state
            .rhai
            .on_frame(frame, decoded, &self.state.bridge, &self.state.wake);
    }

    pub fn on_sysvar_change(&self, name: &str, value: &SysVarValue) {
        self.state
            .rhai
            .on_sysvar_change(name, value, &self.state.bridge, &self.state.wake);
    }

    // ---- Cyclic TX ----

    pub fn start_cyclic(&self, config: CyclicTaskConfig) -> Result<String, String> {
        self.state
            .bridge
            .validate_owner_bus(&config.owner_id, &config.bus_id)?;
        let id = self.state.cyclic.add(config, monotonic_ns())?;
        self.state.wake.wake();
        Ok(id)
    }

    pub fn update_cyclic(&self, task_id: &str, upd: CyclicTaskUpdate) -> Result<(), String> {
        let res = self.state.cyclic.update(task_id, upd);
        if res.is_ok() {
            self.state.wake.wake();
        }
        res
    }

    pub fn inject_cyclic_fault(&self, task_id: &str, fault: CyclicFault) -> Result<(), String> {
        self.state.cyclic.inject_fault(task_id, fault)
    }

    pub fn pause_cyclic(&self, task_id: &str) -> Result<(), String> {
        self.state.cyclic.pause(task_id)
    }

    pub fn resume_cyclic(&self, task_id: &str) -> Result<(), String> {
        let res = self.state.cyclic.resume(task_id, monotonic_ns());
        if res.is_ok() {
            self.state.wake.wake();
        }
        res
    }

    pub fn stop_cyclic(&self, task_id: &str) -> bool {
        self.state.cyclic.stop(task_id)
    }

    // ---- Triggers ----

    pub fn add_trigger(&self, rule: TriggerRuleConfig) -> Result<String, String> {
        if let Some(ref b) = rule.condition.bus_id {
            self.state.bridge.validate_owner_bus(&rule.owner_id, b)?;
        }
        Ok(self.state.triggers.add(rule))
    }

    pub fn remove_trigger(&self, rule_id: &str) -> bool {
        self.state.triggers.remove(rule_id)
    }

    pub fn trigger_stats(&self) -> Vec<TriggerStats> {
        self.state.triggers.stats()
    }

    // ---- Timing Monitors ----

    pub fn add_cycle_monitor(&self, cfg: CycleMonitorConfig) -> Result<String, String> {
        self.state.monitors.add_cycle(cfg)
    }

    pub fn add_latency_monitor(&self, cfg: LatencyMonitorConfig) -> Result<String, String> {
        self.state.monitors.add_latency(cfg)
    }

    pub fn remove_monitor(&self, monitor_id: &str) -> bool {
        self.state.monitors.remove(monitor_id)
    }

    pub fn cycle_monitor_stats(&self) -> Vec<CycleMonitorStats> {
        self.state.monitors.cycle_stats()
    }

    pub fn latency_monitor_stats(&self) -> Vec<LatencyMonitorStats> {
        self.state.monitors.latency_stats(Some(monotonic_ns()))
    }

    // ---- ISO-TP ----

    pub fn isotp_register(&self, cfg: IsoTpConfig) -> Arc<IsoTpSession> {
        self.state.isotp.register_session(cfg)
    }

    pub fn isotp_send(&self, cfg: IsoTpConfig, pdu: &[u8]) -> Result<(), String> {
        let sess = self.state.isotp.get_or_create_session(cfg);
        sess.send_pdu(pdu, self.state.bridge.as_ref())
    }

    pub fn isotp_request(
        &self,
        cfg: IsoTpConfig,
        pdu: &[u8],
        timeout_ms: u64,
    ) -> Result<Vec<u8>, String> {
        let sess = self.state.isotp.get_or_create_session(cfg);
        sess.request(pdu, timeout_ms, self.state.bridge.as_ref())
    }

    pub fn status_snapshot(&self) -> RtStatusSnapshot {
        RtStatusSnapshot {
            running: self.state.running.load(Ordering::Acquire),
            timer_thread_active: self.state.timer_thread_active.load(Ordering::Acquire),
            timer_wakeup_count: self.state.timer_wakeup_count.load(Ordering::Relaxed),
            cyclic_tasks: self.state.cyclic.stats(),
            triggers: self.state.triggers.stats(),
            cycle_monitors: self.state.monitors.cycle_stats(),
            latency_monitors: self.state.monitors.latency_stats(Some(monotonic_ns())),
            rhai_nodes: self.state.rhai.statuses(),
            isotp_sessions: self.state.isotp.stats(),
        }
    }

    pub fn shutdown(&self) {
        self.stop_session();
        self.state.stop_thread.store(true, Ordering::Release);
        self.state.wake.wake();
        if let Some(handle) = self.timer_thread.lock().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RealtimeManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::testing::MockRtHostBridge;

    #[test]
    fn test_realtime_manager_depth_guard_and_cleanup() {
        let bridge = Arc::new(MockRtHostBridge::new());
        let mgr = RealtimeManager::new(bridge.clone());

        // Wire bridge TX back into mgr.on_can_frame synchronously to test RT_FRAME_DEPTH <= 4
        let mgr_weak = Arc::downgrade(&mgr);
        bridge.set_tx_hook(Arc::new(move |frame| {
            if let Some(m) = mgr_weak.upgrade() {
                m.on_can_frame(frame, None);
            }
        }));

        mgr.start_session(vec![]).unwrap();

        // Two mutually-triggering 0ms rules (0x100 -> 0x101, 0x101 -> 0x100)
        mgr.add_trigger(TriggerRuleConfig {
            id: Some("ping".into()),
            owner_id: "auto:depth".into(),
            name: None,
            condition: crate::trigger::TriggerCondition {
                can_id: Some(0x100),
                ..Default::default()
            },
            action: crate::trigger::TriggerAction::SendFrame {
                bus_id: None,
                can_id: 0x101,
                data: vec![1],
                is_extended: false,
                is_fd: false,
                brs: false,
            },
            delay_us: 0,
            one_shot: false,
            cooldown_us: 0,
            enabled: true,
        })
        .unwrap();

        mgr.add_trigger(TriggerRuleConfig {
            id: Some("pong".into()),
            owner_id: "auto:depth".into(),
            name: None,
            condition: crate::trigger::TriggerCondition {
                can_id: Some(0x101),
                ..Default::default()
            },
            action: crate::trigger::TriggerAction::SendFrame {
                bus_id: None,
                can_id: 0x100,
                data: vec![2],
                is_extended: false,
                is_fd: false,
                brs: false,
            },
            delay_us: 0,
            one_shot: false,
            cooldown_us: 0,
            enabled: true,
        })
        .unwrap();

        let seed = CanFrame::new_data("bus0", 0x100, vec![0], false, false, "ext");
        mgr.on_can_frame(&seed, None);

        // Must terminate cleanly without stack overflow, bounded by MAX_RT_FRAME_DEPTH=4
        let sent = bridge.take_sent_frames();
        assert!(!sent.is_empty());
        assert!(sent.len() <= 4, "sent {} frames, expected <= 4", sent.len());

        let report = mgr.cleanup_owner("auto:depth");
        assert_eq!(report.triggers_removed, 2);
        assert!(mgr.trigger_stats().is_empty());
    }
}
