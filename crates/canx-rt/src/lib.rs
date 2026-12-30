pub mod bridge;
pub mod clock;
pub mod cyclic;
pub mod e2e;
pub mod isotp;
pub mod manager;
pub mod monitor;
pub mod rhai_runtime;
pub mod trigger;

pub use bridge::{NoopRtHostBridge, RtHostBridge};
pub use clock::{monotonic_ns, precise_sleep_ns, HighResWaiter, RtWakeHandle, WinTimerPeriodGuard};
pub use cyclic::{
    CyclicFault, CyclicPayload, CyclicTaskConfig, CyclicTaskStats, CyclicTaskTable,
    CyclicTaskUpdate,
};
pub use e2e::{
    apply_e2e, crc16_ccitt_false, crc32_p4, crc8_autosar_2f, crc8_sae_j1850, validate_e2e_config,
    verify_e2e, xor_checksum, E2eConfig, E2eDataIdMode, E2eFault, E2eProfile, E2eState,
};
pub use isotp::{
    decode_stmin_ns, encode_stmin, IsoTpConfig, IsoTpManager, IsoTpSession, IsoTpSessionStats,
    MAX_ISOTP_PDU_LEN,
};
pub use manager::{RealtimeManager, RtCleanupReport, RtStatusSnapshot};
pub use monitor::{
    effective_frame_ns, CycleMonitorConfig, CycleMonitorStats, LatencyMonitorConfig,
    LatencyMonitorStats, TimingMonitorRegistry,
};
pub use rhai_runtime::{RhaiNodeSpec, RhaiNodeStatus};
pub use trigger::{
    ByteMaskMatch, CompareOp, SignalPredicate, TriggerAction, TriggerCondition, TriggerEngine,
    TriggerRuleConfig, TriggerStats,
};
