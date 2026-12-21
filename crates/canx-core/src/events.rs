use serde::{Deserialize, Serialize};
use crate::{CanFrame, SysVarChangedEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementState {
    Idle,
    Running,
    Paused,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeLogEvent {
    pub timestamp_us: u64,
    pub node_id: String,
    pub level: String, // "info" | "warn" | "error" | "debug"
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusStatsEvent {
    pub bus_id: String,
    pub frames_per_sec: f64,
    pub bus_load_pct: f32,
    pub tx_total: u64,
    pub rx_total: u64,
    pub error_total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayPlaybackState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayStatusEvent {
    pub node_id: String,
    pub bus_id: String,
    pub state: ReplayPlaybackState,
    pub current_us: u64,
    pub duration_us: u64,
    pub total_frames: usize,
    pub current_index: usize,
    pub speed: f64,
    pub loop_playback: bool,
    pub log_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum RuntimeEvent {
    Frame(CanFrame),
    SysVarChanged(SysVarChangedEvent),
    NodeLog(NodeLogEvent),
    BusStats(BusStatsEvent),
    MeasurementState(MeasurementState),
    ReplayStatus(ReplayStatusEvent),
}
