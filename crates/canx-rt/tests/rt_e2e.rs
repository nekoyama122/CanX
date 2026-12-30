use canx_codec::DbcDatabase;
use canx_core::{CanFrame, FrameDirection, SysVarValue};
use canx_hal::{CanDriver, ChannelBitTiming, VirtualVn1630Driver};
use canx_rt::bridge::testing::MockRtHostBridge;
use canx_rt::{
    monotonic_ns, verify_e2e, ByteMaskMatch, CompareOp, CycleMonitorConfig, CyclicFault,
    CyclicPayload, CyclicTaskConfig, CyclicTaskUpdate, E2eConfig, E2eDataIdMode, E2eProfile,
    IsoTpConfig, LatencyMonitorConfig, RealtimeManager, RhaiNodeSpec, RtHostBridge,
    SignalPredicate, TriggerAction, TriggerCondition, TriggerRuleConfig,
};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const TEST_DBC: &str = r#"
VERSION "1.0"
BU_: BMS VCU MCU

BO_ 256 BMS_Status: 8 BMS
 SG_ PackSOC : 0|10@1+ (0.1,0) [0|100] "%" VCU
 SG_ PackCurrent : 23|16@0- (0.1,-500) [-500|500] "A" VCU
 SG_ FaultLevel : 32|2@1+ (1,0) [0|3] "" VCU

BO_ 512 VCU_Cmd: 8 VCU
 SG_ TargetTorque : 0|16@1- (0.1,0) [-1000|1000] "Nm" MCU
 SG_ EnableDrive : 16|1@1+ (1,0) [0|1] "" MCU
"#;

/// Virtual VN1630A-backed synchronous RtHostBridge simulating a real 2-channel loopback harness.
struct VirtualVn1630RtBridge {
    driver: Arc<VirtualVn1630Driver>,
    bus_to_ch: HashMap<String, u8>,
    ch_to_bus: HashMap<u8, String>,
    dbc: RwLock<HashMap<String, DbcDatabase>>,
    sysvars: RwLock<HashMap<String, SysVarValue>>,
    logs: Mutex<Vec<(String, String, String)>>,
    rx_frames: Mutex<Vec<CanFrame>>,
    rt_manager: RwLock<Weak<RealtimeManager>>,
    start_ns: u64,
}

impl VirtualVn1630RtBridge {
    fn new(driver: Arc<VirtualVn1630Driver>) -> Self {
        let mut bus_to_ch = HashMap::new();
        bus_to_ch.insert("bus_tx".to_string(), 1);
        bus_to_ch.insert("bus_rx".to_string(), 2);
        let mut ch_to_bus = HashMap::new();
        ch_to_bus.insert(1, "bus_tx".to_string());
        ch_to_bus.insert(2, "bus_rx".to_string());
        Self {
            driver,
            bus_to_ch,
            ch_to_bus,
            dbc: RwLock::new(HashMap::new()),
            sysvars: RwLock::new(HashMap::new()),
            logs: Mutex::new(Vec::new()),
            rx_frames: Mutex::new(Vec::new()),
            rt_manager: RwLock::new(Weak::new()),
            start_ns: monotonic_ns(),
        }
    }

    fn attach_manager(&self, mgr: &Arc<RealtimeManager>) {
        *self.rt_manager.write() = Arc::downgrade(mgr);
    }

    fn set_dbc(&self, bus_id: &str, db: DbcDatabase) {
        self.dbc.write().insert(bus_id.to_string(), db);
    }

    fn drain_hal_rx(&self) -> usize {
        let mut total = 0;
        let mgr_opt = self.rt_manager.read().upgrade();
        for (&ch, bus_id) in &self.ch_to_bus {
            if let Ok(frames) = self.driver.poll_rx(ch) {
                for mut f in frames {
                    f.bus_id = bus_id.clone();
                    f.direction = FrameDirection::Rx;
                    self.rx_frames.lock().push(f.clone());
                    if let Some(ref mgr) = mgr_opt {
                        let dec = self.decode_frame(&f.bus_id, f.id, &f.data);
                        if let Some((ref name, ref sigs)) = dec {
                            mgr.on_can_frame(&f, Some((name.as_str(), sigs)));
                        } else {
                            mgr.on_can_frame(&f, None);
                        }
                    }
                    total += 1;
                }
            }
        }
        total
    }
}

impl RtHostBridge for VirtualVn1630RtBridge {
    fn send_frame(&self, mut frame: CanFrame) -> Result<(), String> {
        let ch = *self
            .bus_to_ch
            .get(&frame.bus_id)
            .ok_or_else(|| format!("Unknown bus '{}'", frame.bus_id))?;
        if frame.timestamp_us == 0 {
            frame.timestamp_us = self.now_us();
        }
        if frame.hw_timestamp_ns.is_none() {
            frame.hw_timestamp_ns = Some(monotonic_ns());
        }
        let ack_frames = self
            .driver
            .transmit(ch, frame)
            .map_err(|e| e.to_string())?;
        // Also process any immediate self-ack if enabled
        if let Some(mgr) = self.rt_manager.read().upgrade() {
            for f in ack_frames {
                let dec = self.decode_frame(&f.bus_id, f.id, &f.data);
                if let Some((ref name, ref sigs)) = dec {
                    mgr.on_can_frame(&f, Some((name.as_str(), sigs)));
                } else {
                    mgr.on_can_frame(&f, None);
                }
            }
        }
        Ok(())
    }

    fn encode_signal(
        &self,
        bus_id: &str,
        message: &str,
        signals: &HashMap<String, f64>,
    ) -> Result<(u32, bool, bool, Vec<u8>), String> {
        let guard = self.dbc.read();
        let db = guard
            .get(bus_id)
            .ok_or_else(|| format!("No DBC for '{}'", bus_id))?;
        db.encode_frame(message, signals).map_err(|e| e.to_string())
    }

    fn decode_frame(
        &self,
        bus_id: &str,
        id: u32,
        data: &[u8],
    ) -> Option<(String, HashMap<String, f64>)> {
        let guard = self.dbc.read();
        let db = guard.get(bus_id)?;
        let dec = db.decode_frame(id, data)?;
        let map = dec
            .signals
            .into_iter()
            .map(|s| (s.name, s.physical_value))
            .collect();
        Some((dec.message_name, map))
    }

    fn sysvar_get(&self, name: &str) -> Option<SysVarValue> {
        self.sysvars.read().get(name).cloned()
    }

    fn sysvar_set(&self, name: &str, value: SysVarValue, _source: &str) {
        self.sysvars.write().insert(name.to_string(), value);
    }

    fn now_us(&self) -> u64 {
        self.now_ns() / 1000
    }

    fn now_ns(&self) -> u64 {
        monotonic_ns().saturating_sub(self.start_ns)
    }

    fn push_log(&self, node_id: &str, level: &str, message: String) {
        self.logs
            .lock()
            .push((node_id.to_string(), level.to_string(), message));
    }

    fn is_bus_real_hardware(&self, _bus_id: &str) -> bool {
        false
    }

    fn is_safe_mode_unlocked(&self) -> bool {
        true
    }

    fn validate_owner_bus(&self, _owner_id: &str, bus_id: &str) -> Result<(), String> {
        if self.bus_to_ch.contains_key(bus_id) {
            Ok(())
        } else {
            Err(format!("Invalid bus '{}'", bus_id))
        }
    }
}

fn setup_virtual_harness() -> (Arc<VirtualVn1630Driver>, Arc<VirtualVn1630RtBridge>, Arc<RealtimeManager>) {
    let driver = Arc::new(VirtualVn1630Driver::new("VN1630-RT-E2E"));
    let timing = ChannelBitTiming {
        is_fd: true,
        bitrate: 500_000,
        data_bitrate: 2_000_000,
        sample_point: 80.0,
        data_sample_point: 75.0,
        sjw: 1,
    };
    driver.configure_channel(1, timing.clone()).unwrap();
    driver.configure_channel(2, timing).unwrap();
    driver.set_loopback_partner(1, Some(2)).unwrap();
    driver.set_loopback_partner(2, Some(1)).unwrap();
    driver.start_channel(1).unwrap();
    driver.start_channel(2).unwrap();

    let bridge = Arc::new(VirtualVn1630RtBridge::new(Arc::clone(&driver)));
    let dbc = DbcDatabase::parse(TEST_DBC).unwrap();
    bridge.set_dbc("bus_tx", dbc.clone());
    bridge.set_dbc("bus_rx", dbc);

    let mgr = RealtimeManager::new(bridge.clone());
    bridge.attach_manager(&mgr);
    (driver, bridge, mgr)
}

#[test]
fn e2e_cyclic_tx_timing_cadence_all_e2e_profiles_and_faults() {
    let (_drv, bridge, mgr) = setup_virtual_harness();
    mgr.start_session(vec![]).unwrap();

    // Register a CycleMonitor on bus_rx for 0x100 @ 10ms (tolerance 40% for Windows CI/dev jitter)
    let mon_id = mgr
        .add_cycle_monitor(CycleMonitorConfig {
            id: Some("cmon_100".into()),
            owner_id: "auto:cyc".into(),
            bus_id: "bus_rx".into(),
            can_id: 0x100,
            expected_period_us: 10_000,
            tolerance_pct: 50.0,
        })
        .unwrap();

    let e2e_p1 = E2eConfig {
        profile: E2eProfile::Profile1,
        data_id: 0x0123,
        data_id_list: vec![],
        data_id_mode: E2eDataIdMode::All16Bit,
        crc_byte_offset: 0,
        counter_bit_offset: 8,
        counter_max: Some(14),
        custom_crc_algo: None,
    };

    let task_id = mgr
        .start_cyclic(CyclicTaskConfig {
            id: Some("cyc_p1".into()),
            owner_id: "auto:cyc".into(),
            bus_id: "bus_tx".into(),
            can_id: 0x100,
            is_extended: false,
            is_fd: false,
            brs: false,
            period_us: 10_000,
            payload: CyclicPayload::Raw {
                data: vec![0, 0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
            },
            e2e: Some(e2e_p1.clone()),
            max_count: None,
        })
        .unwrap();

    // Run for ~130ms, draining virtual loopback frames into RealtimeManager
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(135) {
        bridge.drain_hal_rx();
        std::thread::sleep(Duration::from_millis(2));
    }
    bridge.drain_hal_rx();

    let rx_p1: Vec<CanFrame> = bridge
        .rx_frames
        .lock()
        .iter()
        .filter(|f| f.bus_id == "bus_rx" && f.id == 0x100)
        .cloned()
        .collect();
    assert!(rx_p1.len() >= 10, "Expected >=10 cyclic frames, got {}", rx_p1.len());
    for (idx, f) in rx_p1.iter().enumerate() {
        let (ok, cnt) = verify_e2e(&e2e_p1, &f.data).unwrap();
        assert!(ok, "E2E Profile 1 CRC mismatch at frame {}", idx);
        assert_eq!(cnt, (idx as u32) % 15);
    }

    let cstats = mgr
        .cycle_monitor_stats()
        .into_iter()
        .find(|s| s.id == mon_id)
        .unwrap();
    assert!(cstats.uses_hw_timestamp);
    assert!(cstats.delta_count >= 9);
    assert!(
        cstats.avg_us > 6_000.0 && cstats.avg_us < 15_000.0,
        "Unexpected avg period: {}us",
        cstats.avg_us
    );

    // Pause, update payload & period, resume
    mgr.pause_cyclic(&task_id).unwrap();
    let count_paused = bridge.rx_frames.lock().len();
    std::thread::sleep(Duration::from_millis(35));
    bridge.drain_hal_rx();
    assert_eq!(bridge.rx_frames.lock().len(), count_paused);

    mgr.update_cyclic(
        &task_id,
        CyclicTaskUpdate {
            data: Some(vec![0, 0, 0x99, 0x88, 0x77, 0x66, 0x55, 0x44]),
            signals: None,
            period_us: Some(5_000),
        },
    )
    .unwrap();
    mgr.resume_cyclic(&task_id).unwrap();
    std::thread::sleep(Duration::from_millis(35));
    bridge.drain_hal_rx();
    assert!(bridge.rx_frames.lock().len() > count_paused);

    // Inject BadCrc, FreezeCounter, JumpCounter, Drop, Stop
    mgr.inject_cyclic_fault(&task_id, CyclicFault::BadCrc { xor_mask: Some(0xFF) })
        .unwrap();
    std::thread::sleep(Duration::from_millis(20));
    bridge.drain_hal_rx();
    let last_bad = bridge.rx_frames.lock().last().unwrap().clone();
    assert!(!verify_e2e(&e2e_p1, &last_bad.data).unwrap().0);

    mgr.inject_cyclic_fault(&task_id, CyclicFault::Stop).unwrap();
    std::thread::sleep(Duration::from_millis(10));
    bridge.drain_hal_rx();
    let at_stop = bridge.rx_frames.lock().len();
    std::thread::sleep(Duration::from_millis(30));
    bridge.drain_hal_rx();
    assert_eq!(bridge.rx_frames.lock().len(), at_stop);

    // Verify all remaining AUTOSAR E2E profiles (Profile 2, 4, 5, 6, 11, CustomCrc) on CAN/CAN-FD
    mgr.stop_cyclic(&task_id);
    for (idx, (prof, is_fd, len, crc_off, cnt_bit)) in [
        (E2eProfile::Profile2, false, 8, 0, 8),
        (E2eProfile::Profile4, true, 12, 0, 32),
        (E2eProfile::Profile5, false, 8, 0, 16),
        (E2eProfile::Profile6, true, 12, 0, 16),
        (E2eProfile::Profile11, false, 8, 0, 8),
        (E2eProfile::CustomCrc, false, 8, 0, 16),
    ]
    .into_iter()
    .enumerate()
    {
        let cfg = E2eConfig {
            profile: prof,
            data_id: 0x0500 + idx as u32,
            data_id_list: (0..16).map(|i| 0xB0 + i).collect(),
            data_id_mode: E2eDataIdMode::All16Bit,
            crc_byte_offset: crc_off,
            counter_bit_offset: cnt_bit,
            counter_max: None,
            custom_crc_algo: Some("crc16_ccitt".into()),
        };
        let can_id = 0x200 + idx as u32;
        mgr.start_cyclic(CyclicTaskConfig {
            id: None,
            owner_id: "auto:prof".into(),
            bus_id: "bus_tx".into(),
            can_id,
            is_extended: false,
            is_fd,
            brs: is_fd,
            period_us: 5_000,
            payload: CyclicPayload::Raw {
                data: vec![0x33u8; len],
            },
            e2e: Some(cfg.clone()),
            max_count: Some(2),
        })
        .unwrap();

        std::thread::sleep(Duration::from_millis(25));
        bridge.drain_hal_rx();
        let got: Vec<CanFrame> = bridge
            .rx_frames
            .lock()
            .iter()
            .filter(|f| f.id == can_id)
            .cloned()
            .collect();
        assert_eq!(got.len(), 2, "Profile {:?} expected 2 frames", prof);
        assert_eq!(verify_e2e(&cfg, &got[0].data).unwrap(), (true, 0));
        assert_eq!(verify_e2e(&cfg, &got[1].data).unwrap(), (true, 1));
    }

    mgr.stop_session();
}

#[test]
fn e2e_trigger_engine_zero_us_ms_delay_dbc_signal_sysvar_and_stop_cyclic() {
    let bridge = Arc::new(MockRtHostBridge::new());
    bridge.set_dbc("bus0", DbcDatabase::parse(TEST_DBC).unwrap());
    let mgr = RealtimeManager::new(bridge.clone());
    mgr.start_session(vec![]).unwrap();

    // Start a cyclic task that a trigger will later stop
    let cyc_id = mgr
        .start_cyclic(CyclicTaskConfig {
            id: Some("cyc_victim".into()),
            owner_id: "auto:trig".into(),
            bus_id: "bus0".into(),
            can_id: 0x333,
            is_extended: false,
            is_fd: false,
            brs: false,
            period_us: 20_000,
            payload: CyclicPayload::Raw { data: vec![1, 2, 3] },
            e2e: None,
            max_count: None,
        })
        .unwrap();

    // 1. 0ms immediate SendSignal triggered by DBC signal PackSOC < 15%
    mgr.add_trigger(TriggerRuleConfig {
        id: Some("trg_0ms_sig".into()),
        owner_id: "auto:trig".into(),
        name: None,
        condition: TriggerCondition {
            bus_id: Some("bus0".into()),
            can_id: Some(256),
            id_mask: None,
            byte_matches: vec![],
            signal_matches: vec![SignalPredicate {
                message: Some("BMS_Status".into()),
                signal: "PackSOC".into(),
                op: CompareOp::Lt,
                value: 15.0,
            }],
        },
        action: TriggerAction::SendSignal {
            bus_id: Some("bus0".into()),
            message: "VCU_Cmd".into(),
            signals: HashMap::from([
                ("TargetTorque".to_string(), 0.0),
                ("EnableDrive".to_string(), 0.0),
            ]),
        },
        delay_us: 0,
        one_shot: false,
        cooldown_us: 0,
        enabled: true,
    })
    .unwrap();

    // 2. 800us delayed SendFrame triggered by ID mask + byte match
    mgr.add_trigger(TriggerRuleConfig {
        id: Some("trg_800us".into()),
        owner_id: "auto:trig".into(),
        name: None,
        condition: TriggerCondition {
            bus_id: Some("bus0".into()),
            can_id: Some(0x400),
            id_mask: Some(0x7F0),
            byte_matches: vec![ByteMaskMatch {
                offset: 0,
                mask: 0xFF,
                value: 0xA5,
            }],
            signal_matches: vec![],
        },
        action: TriggerAction::SendFrame {
            bus_id: None,
            can_id: 0x408,
            data: vec![0xDE, 0xAD],
            is_extended: false,
            is_fd: false,
            brs: false,
        },
        delay_us: 800,
        one_shot: true,
        cooldown_us: 0,
        enabled: true,
    })
    .unwrap();

    // 3. 15ms delayed SetSysVar + immediate StopCyclicTask on 0x7FF
    mgr.add_trigger(TriggerRuleConfig {
        id: Some("trg_15ms_var".into()),
        owner_id: "auto:trig".into(),
        name: None,
        condition: TriggerCondition {
            can_id: Some(0x500),
            ..Default::default()
        },
        action: TriggerAction::SetSysVar {
            name: "Trigger::Delayed".into(),
            value: SysVarValue::Int(777),
        },
        delay_us: 15_000,
        one_shot: true,
        cooldown_us: 0,
        enabled: true,
    })
    .unwrap();

    mgr.add_trigger(TriggerRuleConfig {
        id: Some("trg_stop_cyc".into()),
        owner_id: "auto:trig".into(),
        name: None,
        condition: TriggerCondition {
            can_id: Some(0x7FF),
            ..Default::default()
        },
        action: TriggerAction::StopCyclicTask {
            task_id: cyc_id.clone(),
        },
        delay_us: 0,
        one_shot: true,
        cooldown_us: 0,
        enabled: true,
    })
    .unwrap();

    bridge.take_sent_frames();

    // Fire 0ms DBC signal trigger
    let (_, _, _, soc_low_bytes) = bridge
        .encode_signal(
            "bus0",
            "BMS_Status",
            &HashMap::from([("PackSOC".to_string(), 10.0)]),
        )
        .unwrap();
    mgr.on_can_frame(
        &CanFrame::new_data("bus0", 256, soc_low_bytes, false, false, "ext"),
        None,
    );
    let sent_0ms = bridge.take_sent_frames();
    assert_eq!(sent_0ms.len(), 1);
    assert_eq!(sent_0ms[0].id, 512);

    // Fire 800us and 15ms triggers
    let t_fire = Instant::now();
    mgr.on_can_frame(
        &CanFrame::new_data("bus0", 0x403, vec![0xA5, 0x01], false, false, "ext"),
        None,
    );
    mgr.on_can_frame(
        &CanFrame::new_data("bus0", 0x500, vec![0x01], false, false, "ext"),
        None,
    );
    // Stop cyclic task via trigger
    mgr.on_can_frame(
        &CanFrame::new_data("bus0", 0x7FF, vec![], false, false, "ext"),
        None,
    );
    assert!(mgr.status_snapshot().cyclic_tasks.is_empty());

    // Wait for delayed triggers
    let mut got_408 = false;
    let mut got_var = false;
    while t_fire.elapsed() < Duration::from_millis(200) {
        if bridge
            .sent_frames
            .lock()
            .iter()
            .any(|f| f.id == 0x408 && f.data == vec![0xDE, 0xAD])
        {
            got_408 = true;
        }
        if bridge.sysvar_get("Trigger::Delayed") == Some(SysVarValue::Int(777)) {
            got_var = true;
        }
        if got_408 && got_var {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(got_408, "800us delayed trigger frame did not fire");
    assert!(got_var, "15ms delayed SetSysVar trigger did not fire");
    assert!(t_fire.elapsed() >= Duration::from_millis(12));

    mgr.stop_session();
}

#[test]
fn e2e_rhai_runtime_timers_isolation_natives_and_circuit_breaker() {
    let bridge = Arc::new(MockRtHostBridge::new());
    bridge.set_dbc("bus0", DbcDatabase::parse(TEST_DBC).unwrap());
    let mgr = RealtimeManager::new(bridge.clone());

    let node_a = RhaiNodeSpec {
        node_id: "rhai_a".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "nodes/rhai_a.rhai".into(),
        source: r#"
            fn on_start() {
                rt_sysvar_set("Rhai::A_Start", true);
                rt_set_timer("t1", 10, "on_tick");
                rt_log_info("node A started");
            }
            fn on_tick() {
                let cnt = rt_sysvar_get("Rhai::A_Ticks");
                let next = if cnt == () { 1 } else { cnt + 1 };
                rt_sysvar_set("Rhai::A_Ticks", next);
                if next >= 3 {
                    rt_cancel_timer("t1");
                }
                let raw = rt_pack(8, 0, 10, false, 500);
                let val = rt_unpack_sig(raw, 0, 10, false, false);
                rt_tx_frame("bus0", 0x310, [val & 0xFF, (val >> 8) & 0xFF]);
            }
            fn on_message(frame) {
                if frame.id == 256 && frame.message_name == "BMS_Status" {
                    let soc = frame.signals["PackSOC"];
                    if soc > 50.0 {
                        rt_tx_signal("bus0", "VCU_Cmd", #{ TargetTorque: 120.0, EnableDrive: 1 });
                    }
                }
            }
            fn on_sysvar_change(name, value) {
                if name == "Test::Wake" && value == 99 {
                    rt_sysvar_set("Rhai::A_SysVarAck", rt_now_us() >= 0);
                }
            }
            fn on_stop() {
                rt_sysvar_set("Rhai::A_Stopped", true);
            }
        "#
        .into(),
    };

    let node_b_runaway = RhaiNodeSpec {
        node_id: "rhai_runaway".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "nodes/runaway.rhai".into(),
        source: r#"
            fn on_start() {
                loop {
                    let a = 1 + 1;
                }
            }
        "#
        .into(),
    };

    mgr.start_session(vec![node_a, node_b_runaway]).unwrap();
    assert_eq!(bridge.sysvar_get("Rhai::A_Start"), Some(SysVarValue::Bool(true)));

    // Wait for dynamic timer t1 to fire at least 3 times and self-cancel
    let wait_start = Instant::now();
    while wait_start.elapsed() < Duration::from_millis(300) {
        if bridge.sysvar_get("Rhai::A_Ticks") == Some(SysVarValue::Int(3)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(bridge.sysvar_get("Rhai::A_Ticks"), Some(SysVarValue::Int(3)));

    // Verify DBC-decoded frame triggers rt_tx_signal in Rhai on_message
    let (_, _, _, soc_bytes) = bridge
        .encode_signal(
            "bus0",
            "BMS_Status",
            &HashMap::from([("PackSOC".to_string(), 80.0)]),
        )
        .unwrap();
    let f_rx = CanFrame::new_data("bus0", 256, soc_bytes, false, false, "ext");
    let (_, dec_map) = bridge.decode_frame("bus0", 256, &f_rx.data).unwrap();
    mgr.on_can_frame(&f_rx, Some(("BMS_Status", &dec_map)));

    let sent = bridge.take_sent_frames();
    assert!(sent.iter().any(|f| f.id == 512));
    assert!(sent.iter().any(|f| f.id == 0x310));

    // Verify on_sysvar_change hook
    mgr.on_sysvar_change("Test::Wake", &SysVarValue::Int(99));
    assert_eq!(
        bridge.sysvar_get("Rhai::A_SysVarAck"),
        Some(SysVarValue::Bool(true))
    );

    // Verify runaway node tripped circuit breaker while node_a remained healthy
    let snap = mgr.status_snapshot();
    let st_a = snap.rhai_nodes.iter().find(|n| n.node_id == "rhai_a").unwrap();
    let st_b = snap
        .rhai_nodes
        .iter()
        .find(|n| n.node_id == "rhai_runaway")
        .unwrap();
    assert!(!st_a.tripped);
    assert!(st_b.tripped);

    mgr.stop_session();
    assert_eq!(
        bridge.sysvar_get("Rhai::A_Stopped"),
        Some(SysVarValue::Bool(true))
    );
    // Allow async log worker brief drain
    std::thread::sleep(Duration::from_millis(20));
    assert!(bridge
        .logs_snapshot()
        .iter()
        .any(|(nid, lvl, msg)| nid == "rhai_a" && lvl == "info" && msg.contains("started")));
}

#[test]
fn e2e_isotp_stmin_0_and_1ms_classic_and_fd_plus_cleanup_owner() {
    let (_drv, bridge, mgr) = setup_virtual_harness();
    mgr.start_session(vec![]).unwrap();

    // Background polling thread simulating HAL RX pump
    let stop_pump = Arc::new(AtomicBool::new(false));
    let pump_stop = Arc::clone(&stop_pump);
    let pump_bridge = Arc::clone(&bridge);
    let pump = std::thread::spawn(move || {
        while !pump_stop.load(Ordering::Acquire) {
            pump_bridge.drain_hal_rx();
            std::thread::sleep(Duration::from_micros(250));
        }
    });

    // 1. Classic CAN multi-frame with STmin = 1ms
    let rx_classic = mgr.isotp_register(IsoTpConfig {
        owner_id: "node:ecu_resp".into(),
        bus_id: "bus_rx".into(),
        tx_id: 0x7E8,
        rx_id: 0x7E0,
        is_extended: false,
        is_fd: false,
        brs: false,
        stmin_ms: 1.0,
        bs: 4,
        padding_byte: Some(0xAA),
        n_bs_timeout_ms: 1000,
        n_cr_timeout_ms: 1000,
    });

    let tx_classic_cfg = IsoTpConfig {
        owner_id: "auto:diag_1".into(),
        bus_id: "bus_tx".into(),
        tx_id: 0x7E0,
        rx_id: 0x7E8,
        is_extended: false,
        is_fd: false,
        brs: false,
        stmin_ms: 1.0,
        bs: 4,
        padding_byte: Some(0xAA),
        n_bs_timeout_ms: 1000,
        n_cr_timeout_ms: 1000,
    };

    let pdu_classic: Vec<u8> = (0..50u8).collect();
    let t0 = Instant::now();
    mgr.isotp_send(tx_classic_cfg.clone(), &pdu_classic).unwrap();
    let elapsed_1ms = t0.elapsed();
    let got_classic = rx_classic.receive_pdu(1000).unwrap();
    assert_eq!(got_classic, pdu_classic);
    // 50 bytes -> FF (6B) + 7 CFs (44B) => 7 STmin intervals of 1ms => >= ~6ms
    assert!(
        elapsed_1ms >= Duration::from_millis(5),
        "STmin=1ms elapsed only {:?}",
        elapsed_1ms
    );

    // 2. CAN-FD multi-frame with STmin = 0ms + request/response
    let rx_fd = mgr.isotp_register(IsoTpConfig {
        owner_id: "node:ecu_fd".into(),
        bus_id: "bus_rx".into(),
        tx_id: 0x7E9,
        rx_id: 0x7E1,
        is_extended: false,
        is_fd: true,
        brs: true,
        stmin_ms: 0.0,
        bs: 0,
        padding_byte: Some(0xCC),
        n_bs_timeout_ms: 1000,
        n_cr_timeout_ms: 1000,
    });
    let mgr_resp = Arc::clone(&mgr);
    let resp_handle = std::thread::spawn(move || {
        let req = rx_fd.receive_pdu(1000).unwrap();
        let mut resp = vec![req[0] + 0x40];
        resp.extend_from_slice(&req[1..]);
        mgr_resp
            .isotp_send(
                IsoTpConfig {
                    owner_id: "node:ecu_fd".into(),
                    bus_id: "bus_rx".into(),
                    tx_id: 0x7E9,
                    rx_id: 0x7E1,
                    is_extended: false,
                    is_fd: true,
                    brs: true,
                    stmin_ms: 0.0,
                    bs: 0,
                    padding_byte: Some(0xCC),
                    n_bs_timeout_ms: 1000,
                    n_cr_timeout_ms: 1000,
                },
                &resp,
            )
            .unwrap();
    });

    let fd_req: Vec<u8> = (0x10..0x96).collect(); // 134 bytes (multi-frame even on 64B CAN-FD)
    let fd_resp = mgr
        .isotp_request(
            IsoTpConfig {
                owner_id: "auto:diag_1".into(),
                bus_id: "bus_tx".into(),
                tx_id: 0x7E1,
                rx_id: 0x7E9,
                is_extended: false,
                is_fd: true,
                brs: true,
                stmin_ms: 0.0,
                bs: 0,
                padding_byte: Some(0xCC),
                n_bs_timeout_ms: 1000,
                n_cr_timeout_ms: 1000,
            },
            &fd_req,
            1500,
        )
        .unwrap();
    resp_handle.join().unwrap();
    assert_eq!(fd_resp.len(), fd_req.len());
    assert_eq!(fd_resp[0], fd_req[0] + 0x40);
    assert_eq!(&fd_resp[1..], &fd_req[1..]);

    // 3. Verify cleanup_owner removes all resources for auto:diag_1 and prevents ghost TX
    mgr.start_cyclic(CyclicTaskConfig {
        id: None,
        owner_id: "auto:diag_1".into(),
        bus_id: "bus_tx".into(),
        can_id: 0x321,
        is_extended: false,
        is_fd: false,
        brs: false,
        period_us: 10_000,
        payload: CyclicPayload::Raw { data: vec![1] },
        e2e: None,
        max_count: None,
    })
    .unwrap();
    mgr.add_cycle_monitor(CycleMonitorConfig {
        id: None,
        owner_id: "auto:diag_1".into(),
        bus_id: "bus_rx".into(),
        can_id: 0x321,
        expected_period_us: 10_000,
        tolerance_pct: 20.0,
    })
    .unwrap();
    mgr.add_latency_monitor(LatencyMonitorConfig {
        id: None,
        owner_id: "auto:diag_1".into(),
        req_bus_id: "bus_tx".into(),
        req_id: 0x7E0,
        resp_bus_id: "bus_rx".into(),
        resp_id: 0x7E8,
        timeout_us: 50_000,
        req_byte_filter: None,
        resp_byte_filter: None,
    })
    .unwrap();
    mgr.add_trigger(TriggerRuleConfig {
        id: None,
        owner_id: "auto:diag_1".into(),
        name: None,
        condition: TriggerCondition {
            can_id: Some(0x600),
            ..Default::default()
        },
        action: TriggerAction::SetSysVar {
            name: "Ghost".into(),
            value: SysVarValue::Bool(true),
        },
        delay_us: 0,
        one_shot: false,
        cooldown_us: 0,
        enabled: true,
    })
    .unwrap();

    let report = mgr.cleanup_owner("auto:diag_1");
    assert_eq!(report.cyclic_removed, 1);
    assert_eq!(report.triggers_removed, 1);
    assert_eq!(report.monitors_removed, 2);
    assert_eq!(report.isotp_removed, 2);

    // Allow in-flight frame sent before cleanup_owner to be drained by HAL RX pump
    std::thread::sleep(Duration::from_millis(5));
    let count_before_wait = bridge.rx_frames.lock().len();
    std::thread::sleep(Duration::from_millis(35));
    assert_eq!(
        bridge.rx_frames.lock().len(),
        count_before_wait,
        "No ghost frames allowed after cleanup_owner"
    );

    stop_pump.store(true, Ordering::Release);
    pump.join().unwrap();
    mgr.stop_session();
}

#[test]
fn e2e_latency_monitor_p99_timeouts_and_owner_bus_gating() {
    let (_drv, bridge, mgr) = setup_virtual_harness();
    mgr.start_session(vec![]).unwrap();

    // Register LatencyMonitor pairing 0x700 -> 0x708 on bus_rx with byte mask filter
    let lat_id = mgr
        .add_latency_monitor(LatencyMonitorConfig {
            id: Some("lmon_diag".into()),
            owner_id: "auto:lat".into(),
            req_bus_id: "bus_rx".into(),
            req_id: 0x700,
            resp_bus_id: "bus_rx".into(),
            resp_id: 0x708,
            timeout_us: 10_000,
            req_byte_filter: Some(ByteMaskMatch {
                offset: 0,
                mask: 0xFF,
                value: 0x22,
            }),
            resp_byte_filter: Some(ByteMaskMatch {
                offset: 0,
                mask: 0xFF,
                value: 0x62,
            }),
        })
        .unwrap();

    // Simulate 10 request/response pairs using hw_timestamp_ns
    for i in 1..=10u64 {
        let req_ns = i * 50_000_000;
        let resp_ns = req_ns + i * 500_000; // 500us .. 5000us
        mgr.on_can_frame(
            &CanFrame::new_data("bus_rx", 0x700, vec![0x22, 0xF1, 0x90], false, false, "tester")
                .with_hw_timestamp_ns(Some(req_ns)),
            None,
        );
        mgr.on_can_frame(
            &CanFrame::new_data("bus_rx", 0x708, vec![0x62, 0xF1, 0x90], false, false, "ecu")
                .with_hw_timestamp_ns(Some(resp_ns)),
            None,
        );
    }

    // One request that times out (> 10_000us)
    mgr.on_can_frame(
        &CanFrame::new_data("bus_rx", 0x700, vec![0x22, 0x00], false, false, "tester")
            .with_hw_timestamp_ns(Some(1_000_000_000)),
        None,
    );
    mgr.on_can_frame(
        &CanFrame::new_data("bus_rx", 0x708, vec![0x62, 0x00], false, false, "ecu")
            .with_hw_timestamp_ns(Some(1_025_000_000)), // 25ms > 10ms timeout
        None,
    );

    let lstats = mgr
        .latency_monitor_stats()
        .into_iter()
        .find(|s| s.id == lat_id)
        .unwrap();
    assert_eq!(lstats.sample_count, 10);
    assert_eq!(lstats.min_us, Some(500));
    assert_eq!(lstats.max_us, Some(5000));
    assert_eq!(lstats.p99_us, Some(5000));
    assert_eq!(lstats.timeouts, 1);

    // Verify validate_owner_bus blocks unknown/Replay bus
    let err = mgr.start_cyclic(CyclicTaskConfig {
        id: None,
        owner_id: "auto:lat".into(),
        bus_id: "replay_bus_invalid".into(),
        can_id: 0x123,
        is_extended: false,
        is_fd: false,
        brs: false,
        period_us: 10_000,
        payload: CyclicPayload::Raw { data: vec![1] },
        e2e: None,
        max_count: None,
    });
    assert!(err.is_err());

    let _ = bridge;
    mgr.stop_session();
}

#[test]
fn e2e_rhai_isolated_scopes_and_all_byte_bit_natives() {
    let bridge = Arc::new(MockRtHostBridge::new());
    let mgr = RealtimeManager::new(bridge.clone());

    let n1 = RhaiNodeSpec {
        node_id: "node_1".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "n1.rhai".into(),
        source: r#"
            const SHARED_NAME = 111;
            fn on_start() {
                let buf = [0, 0, 0, 0];
                buf = rt_set_bits(buf, 4, 8, 0xAB);
                let got = rt_get_bits(buf, 4, 8);
                rt_sysvar_set("Iso::N1Bits", got);
                rt_sysvar_set("Iso::N1Crc8J", rt_crc8_sae_j1850([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]));
                rt_sysvar_set("Iso::N1Crc8H", rt_crc8_autosar_2f([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]));
                rt_sysvar_set("Iso::N1Crc16", rt_crc16_ccitt([0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39]));
                rt_sysvar_set("Iso::N1Xor", rt_xor_checksum([0x10, 0x20, 0x05]));
                rt_log_warn("warn test");
                rt_log_error("error test");
            }
            fn on_message(frame) {
                rt_sysvar_set("Iso::N1Saw", SHARED_NAME);
            }
        "#
        .into(),
    };

    let n2 = RhaiNodeSpec {
        node_id: "node_2".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "n2.rhai".into(),
        source: r#"
            const SHARED_NAME = 222;
            fn on_message(frame) {
                rt_sysvar_set("Iso::N2Saw", SHARED_NAME);
            }
        "#
        .into(),
    };

    mgr.start_session(vec![n1, n2]).unwrap();
    assert_eq!(bridge.sysvar_get("Iso::N1Bits"), Some(SysVarValue::Int(0xAB)));
    assert_eq!(bridge.sysvar_get("Iso::N1Crc8J"), Some(SysVarValue::Int(0x4B)));
    assert_eq!(bridge.sysvar_get("Iso::N1Crc8H"), Some(SysVarValue::Int(0xDF)));
    assert_eq!(bridge.sysvar_get("Iso::N1Crc16"), Some(SysVarValue::Int(0x29B1)));
    assert_eq!(bridge.sysvar_get("Iso::N1Xor"), Some(SysVarValue::Int(0x35)));

    mgr.on_can_frame(
        &CanFrame::new_data("bus0", 0x100, vec![1], false, false, "ext"),
        None,
    );
    assert_eq!(bridge.sysvar_get("Iso::N1Saw"), Some(SysVarValue::Int(111)));
    assert_eq!(bridge.sysvar_get("Iso::N2Saw"), Some(SysVarValue::Int(222)));
    mgr.stop_session();
}

#[test]
fn e2e_rhai_sync_loopback_no_self_or_mutual_deadlock() {
    let bridge = Arc::new(MockRtHostBridge::new());
    let mgr = RealtimeManager::new(bridge.clone());

    // Wire synchronous TX -> RX loopback on the exact same thread (like route_live_frame_sync)
    let mgr_weak = Arc::downgrade(&mgr);
    bridge.set_tx_hook(Arc::new(move |frame| {
        if let Some(m) = mgr_weak.upgrade() {
            m.on_can_frame(frame, None);
        }
    }));

    let node_a = RhaiNodeSpec {
        node_id: "rhai_loop_a".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "loop_a.rhai".into(),
        source: r#"
            fn on_start() {
                // Triggers synchronous on_can_frame while rhai_loop_a mutex is held
                rt_tx_frame("bus0", 0x100, [0x01]);
                rt_set_timer("tick", 5, "on_tick");
            }
            fn on_tick() {
                rt_tx_frame("bus0", 0x102, [0x02]);
                rt_cancel_timer("tick");
                rt_sysvar_set("Loop::TickTxDone", true);
            }
            fn on_message(frame) {
                if frame.id == 0x200 {
                    rt_tx_frame("bus0", 0x103, [0x03]);
                }
            }
        "#
        .into(),
    };

    let node_b = RhaiNodeSpec {
        node_id: "rhai_loop_b".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "loop_b.rhai".into(),
        source: r#"
            fn on_message(frame) {
                if frame.id == 0x100 {
                    // Mutual echo back to 0x200 while both B and A mutexes are held on stack
                    rt_sysvar_set("Loop::BSawStart", true);
                    rt_tx_frame("bus0", 0x200, [0x99]);
                }
            }
        "#
        .into(),
    };

    mgr.start_session(vec![node_a, node_b]).unwrap();

    // Wait for timer tick
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        if bridge.sysvar_get("Loop::TickTxDone") == Some(SysVarValue::Bool(true)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    assert_eq!(
        bridge.sysvar_get("Loop::BSawStart"),
        Some(SysVarValue::Bool(true))
    );
    assert_eq!(
        bridge.sysvar_get("Loop::TickTxDone"),
        Some(SysVarValue::Bool(true))
    );
    let sent = bridge.take_sent_frames();
    assert!(sent.iter().any(|f| f.id == 0x100));
    assert!(sent.iter().any(|f| f.id == 0x200));
    assert!(sent.iter().any(|f| f.id == 0x102));

    mgr.stop_session();
}
