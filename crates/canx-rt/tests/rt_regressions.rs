use canx_core::{CanFrame, SysVarValue};
use canx_rt::bridge::testing::MockRtHostBridge;
use canx_rt::{
    apply_e2e, verify_e2e, CyclicPayload, CyclicTaskConfig, E2eConfig, E2eDataIdMode, E2eFault,
    E2eProfile, E2eState, IsoTpConfig, RealtimeManager, RhaiNodeSpec,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Regression test for E2E CRC/Counter overlap & silent corruption:
/// When `crc_byte_offset` and `counter_bit_offset` overlap (including via serde defaults
/// for multi-byte CRC profiles like Profile4/Profile5/Profile6 where `crc_byte_offset = 0`
/// spans bytes 0..2 or 0..4 and `counter_bit_offset` defaults to 8), `apply_e2e` must
/// reject the overlapping configuration instead of silently overwriting the AliveCounter
/// with CRC bytes and letting `verify_e2e` return `Ok((true, <corrupted_crc_byte>))`.
#[test]
fn regression_e2e_rejects_crc_counter_overlap_and_never_corrupts_counter() {
    // 1. Default Profile5 via JSON: crc_byte_offset=0 (2 bytes: 0..2), default counter_bit_offset=8 (byte 1)
    let cfg_p5_default: E2eConfig =
        serde_json::from_str(r#"{"profile":"profile5","data_id":4660}"#).unwrap();
    let mut state = E2eState::default();
    let mut payload = vec![0x11u8; 8];
    let res = apply_e2e(&cfg_p5_default, &mut state, &mut payload, &E2eFault::None);
    assert!(
        res.is_err(),
        "Profile5 with overlapping CRC (0..2) and counter (bit 8..16) must return Err, but got Ok and verify={:?}",
        verify_e2e(&cfg_p5_default, &payload)
    );

    // 2. Explicit overlap on Profile1: crc_byte_offset=1, counter_bit_offset=8
    let cfg_p1_overlap = E2eConfig {
        profile: E2eProfile::Profile1,
        data_id: 0x1234,
        data_id_list: vec![],
        data_id_mode: E2eDataIdMode::All16Bit,
        crc_byte_offset: 1,
        counter_bit_offset: 8,
        counter_max: None,
        custom_crc_algo: None,
    };
    let mut state1 = E2eState::default();
    let mut payload1 = vec![0x22u8; 8];
    assert!(
        apply_e2e(&cfg_p1_overlap, &mut state1, &mut payload1, &E2eFault::None).is_err(),
        "Overlapping CRC byte 1 and counter bit 8..12 must be rejected"
    );
}

#[test]
fn regression_cyclic_rejects_overlapping_e2e() {
    let bridge = Arc::new(MockRtHostBridge::new());
    let mgr = RealtimeManager::new(bridge);
    mgr.start_session(vec![]).unwrap();

    let bad_cfg: E2eConfig = serde_json::from_str(r#"{"profile":"profile4","data_id":1}"#).unwrap();
    let res = mgr.start_cyclic(CyclicTaskConfig {
        id: None,
        owner_id: "auto:reg".into(),
        bus_id: "bus0".into(),
        can_id: 0x123,
        is_extended: false,
        is_fd: true,
        brs: true,
        period_us: 10_000,
        payload: CyclicPayload::Raw { data: vec![0; 12] },
        e2e: Some(bad_cfg),
        max_count: None,
    });
    assert!(res.is_err(), "CyclicTaskTable::add must reject overlapping E2E config");
    mgr.stop_session();
}

#[test]
fn regression_rhai_multithreaded_no_abba_deadlock() {
    let bridge = Arc::new(MockRtHostBridge::new());
    let mgr = RealtimeManager::new(bridge.clone());

    let mgr_weak = Arc::downgrade(&mgr);
    bridge.set_tx_hook(Arc::new(move |frame| {
        if let Some(m) = mgr_weak.upgrade() {
            m.on_can_frame(frame, None);
        }
    }));

    let node_a = RhaiNodeSpec {
        node_id: "mt_a".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "mt_a.rhai".into(),
        source: r#"
            fn on_start() {
                rt_set_timer("fast", 1, "on_tick");
            }
            fn on_tick() {
                rt_tx_frame("bus0", 0x301, [0x01, 0x02]);
            }
            fn on_message(frame) {
                if frame.id == 0x302 {
                    rt_tx_frame("bus0", 0x303, [0x03]);
                }
            }
            fn on_sysvar_change(name, value) {
                if name == "MT::Ping" {
                    rt_tx_frame("bus0", 0x304, [0x04]);
                }
            }
        "#
        .into(),
    };

    let node_b = RhaiNodeSpec {
        node_id: "mt_b".into(),
        bus_ids: vec!["bus0".into()],
        script_path: "mt_b.rhai".into(),
        source: r#"
            fn on_message(frame) {
                if frame.id == 0x301 {
                    rt_tx_frame("bus0", 0x305, [0x05]);
                }
            }
            fn on_sysvar_change(name, value) {
                if name == "MT::Ping" {
                    rt_sysvar_set("MT::Ack", value);
                }
            }
        "#
        .into(),
    };

    mgr.start_session(vec![node_a, node_b]).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_b = Arc::clone(&stop);
    let mgr_b = Arc::clone(&mgr);
    let thread_b = std::thread::spawn(move || {
        let mut i = 0i64;
        while !stop_b.load(Ordering::Acquire) {
            let f = CanFrame::new_data("bus0", 0x302, vec![i as u8], false, false, "ext");
            mgr_b.on_can_frame(&f, None);
            mgr_b.on_sysvar_change("MT::Ping", &SysVarValue::Int(i));
            i += 1;
        }
    });

    // Run concurrent Thread A timer + Thread B frame/sysvar flood for 100ms
    std::thread::sleep(Duration::from_millis(100));
    stop.store(true, Ordering::Release);
    thread_b.join().unwrap();

    assert!(bridge.sent_count() > 0);
    mgr.stop_session();
}

#[test]
fn regression_isotp_malformed_ff_huge_len_no_oom_sends_ovflw() {
    let bridge = Arc::new(MockRtHostBridge::new());
    let mgr = RealtimeManager::new(bridge.clone());
    mgr.start_session(vec![]).unwrap();

    let sess = mgr.isotp_register(IsoTpConfig {
        owner_id: "auto:ovflw".into(),
        bus_id: "bus0".into(),
        tx_id: 0x7E8,
        rx_id: 0x7E0,
        is_extended: false,
        is_fd: false,
        brs: false,
        stmin_ms: 0.0,
        bs: 0,
        padding_byte: Some(0xAA),
        n_bs_timeout_ms: 500,
        n_cr_timeout_ms: 100,
    });

    // Malformed 4-byte FF claiming 0xFFFF_FFFF (~4 GiB) length
    let malformed_ff = CanFrame::new_data(
        "bus0",
        0x7E0,
        vec![0x10, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xAA, 0xAA],
        false,
        false,
        "fuzzer",
    );
    mgr.on_can_frame(&malformed_ff, None);

    let sent = bridge.take_sent_frames();
    assert_eq!(sent.len(), 1, "Expected OVFLW FC frame to be sent");
    assert_eq!(sent[0].id, 0x7E8);
    assert_eq!(sent[0].data[0], 0x32, "Expected FC OVFLW (0x32)");

    // Subsequent valid Single Frame still works cleanly
    let valid_sf = CanFrame::new_data(
        "bus0",
        0x7E0,
        vec![0x02, 0x10, 0x01, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA],
        false,
        false,
        "tester",
    );
    mgr.on_can_frame(&valid_sf, None);
    let pdu = sess.receive_pdu(200).unwrap();
    assert_eq!(pdu, vec![0x10, 0x01]);

    // Verify N_Cr timeout triggers promptly (< 200ms) even when receive_pdu timeout_ms is 1000ms
    let stalled_ff = CanFrame::new_data(
        "bus0",
        0x7E0,
        vec![0x10, 0x14, 1, 2, 3, 4, 5, 6],
        false,
        false,
        "tester",
    );
    mgr.on_can_frame(&stalled_ff, None);
    let t0 = Instant::now();
    let err = sess.receive_pdu(1000).unwrap_err();
    assert!(err.contains("N_Cr"), "Expected N_Cr timeout error, got: {}", err);
    assert!(t0.elapsed() < Duration::from_millis(500));

    mgr.stop_session();
}
