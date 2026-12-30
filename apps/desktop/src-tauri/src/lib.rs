mod engine;
mod ide;
mod pty;
mod rt_engine;
mod test_report;
mod xcp_engine;

use canx_core::{
    CanFrame, CanxProject, MeasurementState, NodeLogEvent, ReplayStatusEvent, SysVarDef,
    SysVarValue, TopologyEdge, TopologyNode, XcpCompareMode, XcpExperimentPanelConfig,
    XcpSymbolKind, XcpSysVarBinding,
};
use canx_rt::{
    CycleMonitorConfig, CyclicFault, CyclicTaskConfig, CyclicTaskUpdate, IsoTpConfig,
    LatencyMonitorConfig, RtCleanupReport, TriggerRuleConfig,
};
use canx_xcp::{
    A2lSummary, CharacteristicValue, SeedKeyDllInfo, XcpLiveValue, XcpRecordingStatus,
    XcpSessionStatus,
};
use canx_hal::{ChannelRuntimeStats, DetectedDevice, HardwareScanResult};
use canx_mcp::start_mcp_server;
use canx_storage::{FixedTraceRow, ScopeSeriesWindow, TracePage, TraceQuery, TraceStatRow};
use engine::{
    load_recent_projects_file, AutomationResult, CanxEngine, EngineMcpAdapter,
    ExternalCustomModuleCandidate, ImportCustomModuleResult, NodeMoveInput, RecentProjectEntry,
};
use pty::{PtyManager, PtySessionInfo, SharedPtyManager};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::broadcast::error::RecvError;

struct AppState {
    engine: Arc<CanxEngine>,
    pty: SharedPtyManager,
}

fn sanitize_window_label(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        s = "module_win".to_string();
    }
    s
}

fn close_windows_for_node_ids(app: &AppHandle, node_ids: &[String]) {
    if node_ids.is_empty() {
        return;
    }
    let mut exact_labels: Vec<String> = Vec::new();
    let mut prefixes: Vec<String> = Vec::new();
    for id in node_ids {
        let san = sanitize_window_label(id);
        for prefix in [
            "win_channel_",
            "win_bus_",
            "win_trace_",
            "win_scope_",
            "win_replay_",
            "win_test_",
            "win_custom_",
            "win_xcp_cfg_",
            "win_xcp_panel_",
        ] {
            exact_labels.push(format!("{}{}", prefix, san));
        }
        prefixes.push(format!("win_xcp_picker_{}_", san));
        prefixes.push(format!("win_dbc_{}_", san));
    }

    for (label, win) in app.webview_windows() {
        if exact_labels.iter().any(|l| l == &label)
            || prefixes.iter().any(|p| label.starts_with(p))
        {
            let _ = win.close();
        }
    }
}

#[tauri::command]
async fn open_module_window(
    app: AppHandle,
    state: State<'_, AppState>,
    label: String,
    title: String,
    query: String,
    width: Option<f64>,
    height: Option<f64>,
) -> Result<(), String> {
    let safe_label = sanitize_window_label(&label);
    if let Some(existing) = app.get_webview_window(&safe_label) {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    let url_str = if query.is_empty() {
        "index.html".to_string()
    } else {
        format!("index.html?{}", query.trim_start_matches('?'))
    };

    let win_key = format!("window::{}", safe_label);
    let saved_geom = state.engine.get_module_ui_state(&win_key);
    let saved_w = saved_geom
        .get("width")
        .and_then(|v| v.as_f64())
        .filter(|&w| (240.0..=8192.0).contains(&w));
    let saved_h = saved_geom
        .get("height")
        .and_then(|v| v.as_f64())
        .filter(|&h| (180.0..=8192.0).contains(&h));
    let saved_pos = match (
        saved_geom.get("x").and_then(|v| v.as_f64()),
        saved_geom.get("y").and_then(|v| v.as_f64()),
    ) {
        (Some(x), Some(y)) if x > -10000.0 && y > -10000.0 && x < 16384.0 && y < 16384.0 => {
            Some((x, y))
        }
        _ => None,
    };

    let mut builder =
        WebviewWindowBuilder::new(&app, &safe_label, WebviewUrl::App(PathBuf::from(url_str)))
            .title(&title)
            .inner_size(
                saved_w.unwrap_or_else(|| width.unwrap_or(920.0)),
                saved_h.unwrap_or_else(|| height.unwrap_or(620.0)),
            )
            .min_inner_size(520.0, 360.0)
            .resizable(true);

    if let Some((x, y)) = saved_pos {
        builder = builder.position(x, y);
    }

    let win = builder
        .build()
        .map_err(|e| format!("Failed to open window '{}': {}", title, e))?;

    let win_for_ev = win.clone();
    let eng_for_ev = state.engine.clone();
    win.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::CloseRequested { .. }
        ) {
            if win_for_ev.is_minimized().unwrap_or(false) {
                return;
            }
            let Ok(pos) = win_for_ev.outer_position() else {
                return;
            };
            let Ok(size) = win_for_ev.inner_size() else {
                return;
            };
            let scale = win_for_ev.scale_factor().unwrap_or(1.0).max(0.5);
            let x = (pos.x as f64 / scale).round() as i32;
            let y = (pos.y as f64 / scale).round() as i32;
            let w = (size.width as f64 / scale).round() as u32;
            let h = (size.height as f64 / scale).round() as u32;
            if x <= -10000 || y <= -10000 || w < 240 || h < 180 {
                return;
            }
            let eng = eng_for_ev.clone();
            let key = win_key.clone();
            tauri::async_runtime::spawn(async move {
                eng.set_module_ui_state(
                    &key,
                    json!({ "x": x, "y": y, "width": w, "height": h }),
                );
            });
        }
    });

    Ok(())
}

#[tauri::command]
fn get_workspace_info(state: State<AppState>) -> Value {
    json!({
        "project_root": state.engine.project_root.read().to_string_lossy(),
        "project": state.engine.project_snapshot(),
        "dirty": state.engine.is_dirty(),
        "recent_projects": state.engine.list_recent_projects(),
        "state": *state.engine.state.read(),
        "mcp_url": state.engine.mcp_url.read().clone(),
        "safe_mode_unlocked": state.engine.safe_mode_unlocked.load(Ordering::Relaxed),
    })
}

#[tauri::command]
async fn create_project(
    app: AppHandle,
    state: State<'_, AppState>,
    parent_dir: String,
    name: String,
    description: String,
    template: String,
) -> Result<CanxProject, String> {
    let proj = state
        .engine
        .create_project(PathBuf::from(parent_dir), name, description, template)
        .await?;
    let _ = app.emit("measurement-state", *state.engine.state.read());
    Ok(proj)
}

#[tauri::command]
async fn load_project_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    dir: String,
) -> Result<CanxProject, String> {
    let proj = state.engine.open_project(PathBuf::from(dir)).await?;
    let _ = app.emit("measurement-state", *state.engine.state.read());
    Ok(proj)
}

/// Update in-memory project topology (e.g. Auto-Layout or IDE preference) and mark dirty until manual Save.
/// Broadcast is already handled by `engine.project_events`.
#[tauri::command]
fn save_project(state: State<AppState>, project: CanxProject) -> Result<(), String> {
    state.engine.update_project(project)
}

/// Explicit manual save (`Ctrl+S` / Save button): persists `project.canx.yaml` and `sysvars.yaml` to disk.
#[tauri::command]
fn save_project_disk(state: State<AppState>) -> Result<(), String> {
    state.engine.save_project()
}

#[tauri::command]
async fn save_project_as(
    app: AppHandle,
    state: State<'_, AppState>,
    target_dir: String,
    new_name: Option<String>,
) -> Result<CanxProject, String> {
    let proj = state
        .engine
        .save_project_as(PathBuf::from(target_dir), new_name)
        .await?;
    let _ = app.emit("measurement-state", *state.engine.state.read());
    Ok(proj)
}

#[tauri::command]
fn list_recent_projects(state: State<AppState>) -> Vec<RecentProjectEntry> {
    state.engine.list_recent_projects()
}

#[tauri::command]
fn import_project_asset(
    state: State<AppState>,
    source_path: String,
    category: String,
    copy_into_project: bool,
) -> Result<String, String> {
    state
        .engine
        .import_project_asset(&source_path, &category, copy_into_project)
}

#[tauri::command]
async fn inspect_external_custom_modules(
    state: State<'_, AppState>,
    source_path: String,
) -> Result<Vec<ExternalCustomModuleCandidate>, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.inspect_external_custom_modules(&source_path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn import_custom_module(
    state: State<'_, AppState>,
    source_path: String,
    source_module_id: Option<String>,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<ImportCustomModuleResult, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        eng.import_custom_module(&source_path, source_module_id.as_deref(), x, y)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn upsert_node(state: State<AppState>, node: TopologyNode) -> Result<CanxProject, String> {
    state.engine.update_node(node)
}

#[tauri::command]
async fn delete_node(
    app: AppHandle,
    state: State<'_, AppState>,
    node_id: String,
) -> Result<CanxProject, String> {
    let proj = state.engine.remove_node(&node_id).await?;
    close_windows_for_node_ids(&app, &[node_id]);
    Ok(proj)
}

#[tauri::command]
async fn delete_nodes(
    app: AppHandle,
    state: State<'_, AppState>,
    node_ids: Vec<String>,
) -> Result<CanxProject, String> {
    let proj = state.engine.remove_nodes(&node_ids).await?;
    close_windows_for_node_ids(&app, &node_ids);
    Ok(proj)
}

#[tauri::command]
fn connect_nodes(state: State<AppState>, edge: TopologyEdge) -> Result<CanxProject, String> {
    state.engine.add_edge(edge)
}

#[tauri::command]
fn disconnect_edge(state: State<AppState>, edge_id: String) -> Result<CanxProject, String> {
    state.engine.remove_edge(&edge_id)
}

#[tauri::command]
fn move_node(
    app: AppHandle,
    state: State<AppState>,
    node_id: String,
    x: f64,
    y: f64,
) -> Result<CanxProject, String> {
    let proj = state.engine.move_node(&node_id, x, y)?;
    let _ = app.emit("project-updated", &proj);
    Ok(proj)
}

#[tauri::command]
fn move_nodes(state: State<AppState>, moves: Vec<NodeMoveInput>) -> Result<(), String> {
    state.engine.move_nodes(&moves)?;
    Ok(())
}

#[tauri::command]
async fn set_nodes_enabled(
    state: State<'_, AppState>,
    ids: Vec<String>,
    enabled: bool,
) -> Result<(), String> {
    state.engine.set_nodes_enabled(&ids, enabled).await
}

#[tauri::command]
async fn get_module_ui_state(state: State<'_, AppState>, key: String) -> Result<Value, String> {
    Ok(state.engine.get_module_ui_state(&key))
}

#[tauri::command]
async fn set_module_ui_state(
    state: State<'_, AppState>,
    key: String,
    ui_state: Value,
) -> Result<(), String> {
    state.engine.set_module_ui_state(&key, ui_state);
    Ok(())
}

#[tauri::command]
fn resize_bus(
    app: AppHandle,
    state: State<AppState>,
    node_id: String,
    x: f64,
    length: f64,
) -> Result<CanxProject, String> {
    let proj = state.engine.resize_bus(&node_id, x, length)?;
    let _ = app.emit("project-updated", &proj);
    Ok(proj)
}

#[tauri::command]
fn update_edge_tap(
    app: AppHandle,
    state: State<AppState>,
    edge_id: String,
    bus_tap_ratio: Option<f64>,
) -> Result<CanxProject, String> {
    let proj = state.engine.update_edge_tap(&edge_id, bus_tap_ratio)?;
    let _ = app.emit("project-updated", &proj);
    Ok(proj)
}

#[tauri::command]
async fn start_measurement(app: AppHandle, state: State<'_, AppState>) -> Result<MeasurementState, String> {
    state.engine.start_measurement().await?;
    let st = *state.engine.state.read();
    let _ = app.emit("measurement-state", st);
    Ok(st)
}

#[tauri::command]
async fn stop_measurement(app: AppHandle, state: State<'_, AppState>) -> Result<MeasurementState, String> {
    state.engine.stop_measurement().await?;
    let st = *state.engine.state.read();
    let _ = app.emit("measurement-state", st);
    Ok(st)
}

#[tauri::command]
async fn list_hardware_devices(state: State<'_, AppState>) -> Result<Vec<DetectedDevice>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.list_hardware_devices())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn scan_hardware_devices(state: State<'_, AppState>) -> Result<HardwareScanResult, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.scan_hardware_devices())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_vxlapi_dll_path(
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<HardwareScanResult, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.set_vxlapi_dll_path(path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_virtual_channel_stats(state: State<AppState>) -> Vec<ChannelRuntimeStats> {
    state.engine.virtual_channel_stats()
}

#[tauri::command]
fn inject_virtual_error(state: State<AppState>, hw_channel: u8, bus_id: String) -> Result<(), String> {
    state.engine.inject_virtual_error(hw_channel, &bus_id)
}

#[tauri::command]
async fn send_manual_frame(
    state: State<'_, AppState>,
    bus_id: String,
    id: u32,
    data: Vec<u8>,
    is_extended: bool,
    is_fd: bool,
) -> Result<(), String> {
    let mut f = CanFrame::new_data(&bus_id, id, data, is_extended, is_fd, "manual_tx");
    f.timestamp_us = state.engine.now_us();
    state.engine.route_live_frame(f, None).await?;
    let _ = state.engine.trace_events.send(());
    Ok(())
}

#[tauri::command]
async fn send_manual_signal(
    state: State<'_, AppState>,
    bus_id: String,
    message: String,
    signals: HashMap<String, f64>,
) -> Result<(), String> {
    let (id, is_ext, is_fd, data) = {
        let dbcs = state.engine.bus_dbcs.read();
        let db = dbcs
            .get(&bus_id)
            .ok_or_else(|| format!("No DBC loaded on bus '{}'", bus_id))?;
        db.encode_frame(&message, &signals).map_err(|e| e.to_string())?
    };
    let mut f = CanFrame::new_data(&bus_id, id, data, is_ext, is_fd, "manual_tx");
    f.timestamp_us = state.engine.now_us();
    state.engine.route_live_frame(f, None).await?;
    let _ = state.engine.trace_events.send(());
    Ok(())
}

#[tauri::command]
async fn query_trace(state: State<'_, AppState>, query: TraceQuery) -> Result<TracePage, String> {
    Ok(state.engine.query_trace(&query))
}

#[tauri::command]
async fn query_trace_fixed(state: State<'_, AppState>, bus_ids: Vec<String>) -> Result<Vec<FixedTraceRow>, String> {
    Ok(state.engine.query_trace_fixed(&bus_ids))
}

#[tauri::command]
async fn query_trace_statistics(state: State<'_, AppState>, bus_ids: Vec<String>) -> Result<Vec<TraceStatRow>, String> {
    Ok(state.engine.query_trace_statistics(&bus_ids))
}

#[tauri::command]
fn reset_trace_statistics(state: State<AppState>, bus_id: Option<String>) {
    state.engine.reset_trace_statistics(bus_id.as_deref());
}

#[tauri::command]
fn clear_trace(state: State<AppState>, bus_id: Option<String>) {
    if let Some(b) = bus_id {
        state.engine.trace.clear_bus(&b);
    } else {
        state.engine.trace.clear();
    }
    let _ = state.engine.trace_events.send(());
}

#[tauri::command]
fn export_trace_asc(state: State<AppState>, path: String, bus_id: Option<String>) -> Result<usize, String> {
    state.engine.export_trace_asc(&path, bus_id.as_deref())
}

#[tauri::command]
async fn query_scope(
    state: State<'_, AppState>,
    keys: Vec<String>,
    t_start: Option<f64>,
    t_end: Option<f64>,
    max_points: Option<usize>,
) -> Result<Vec<ScopeSeriesWindow>, String> {
    Ok(state
        .engine
        .query_scope(&keys, t_start, t_end, max_points.unwrap_or(800)))
}

#[tauri::command]
fn list_available_signals(state: State<AppState>) -> Vec<String> {
    state.engine.list_all_signal_keys()
}

#[tauri::command]
fn get_dbc_summary(state: State<AppState>, bus_id: Option<String>) -> Value {
    use canx_mcp::McpBackend;
    state.engine.get_dbc_summary(bus_id.as_deref())
}

#[tauri::command]
fn list_bus_dbc_files(state: State<AppState>, bus_id: String) -> Vec<Value> {
    state.engine.list_bus_dbc_files(&bus_id)
}

#[tauri::command]
fn inspect_dbc_detail(
    state: State<AppState>,
    bus_id: Option<String>,
    dbc_path: Option<String>,
) -> Result<Value, String> {
    state
        .engine
        .inspect_dbc_detail(bus_id.as_deref(), dbc_path.as_deref())
}

#[tauri::command]
async fn reload_bus_dbcs(
    state: State<'_, AppState>,
    bus_id: Option<String>,
) -> Result<Value, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.reload_bus_dbcs(bus_id.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn list_sysvars(state: State<AppState>) -> Vec<SysVarDef> {
    state.engine.sysvars.list()
}

#[tauri::command]
fn define_sysvar(app: AppHandle, state: State<AppState>, def: SysVarDef) -> Result<(), String> {
    state.engine.sysvars.define(def);
    state.engine.sync_stubs();
    state.engine.mark_dirty();
    let _ = app.emit("sysvars-updated", ());
    Ok(())
}

#[tauri::command]
fn update_sysvar_def(
    app: AppHandle,
    state: State<AppState>,
    old_name: String,
    def: SysVarDef,
) -> Result<(), String> {
    state
        .engine
        .sysvars
        .update_def(&old_name, def, state.engine.now_us());
    state.engine.sync_stubs();
    state.engine.mark_dirty();
    let _ = app.emit("sysvars-updated", ());
    Ok(())
}

#[tauri::command]
fn reset_sysvars(app: AppHandle, state: State<AppState>) -> Result<(), String> {
    state.engine.sysvars.reset_all();
    state.engine.mark_dirty();
    let _ = app.emit("sysvars-updated", ());
    Ok(())
}

#[tauri::command]
fn set_sysvar(state: State<AppState>, name: String, value: SysVarValue) -> Result<(), String> {
    state
        .engine
        .sysvars
        .set(&name, value, state.engine.now_us(), "ui");
    Ok(())
}

#[tauri::command]
fn remove_sysvar(app: AppHandle, state: State<AppState>, name: String) -> Result<(), String> {
    state.engine.sysvars.remove(&name);
    state.engine.sync_stubs();
    state.engine.mark_dirty();
    let _ = app.emit("sysvars-updated", ());
    Ok(())
}

#[tauri::command]
fn control_replay(
    state: State<AppState>,
    node_id: String,
    action: String,
    value: Option<f64>,
) -> Result<ReplayStatusEvent, String> {
    state.engine.control_replay(&node_id, &action, value)
}

#[tauri::command]
fn list_replay_statuses(state: State<AppState>) -> Vec<ReplayStatusEvent> {
    state.engine.list_replay_statuses()
}

#[tauri::command]
async fn run_automation(
    state: State<'_, AppState>,
    node_id: String,
    case_ids: Option<Vec<String>>,
    stop_on_fail: Option<bool>,
) -> Result<AutomationResult, String> {
    state
        .engine
        .run_automation_script_with_options(&node_id, case_ids, stop_on_fail)
        .await
}

#[tauri::command]
async fn discover_test_suite(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<canx_pybridge::TestSuiteDiscovery, String> {
    state.engine.discover_test_suite(&node_id).await
}

#[tauri::command]
fn get_test_run_snapshot(
    state: State<AppState>,
    node_id: String,
) -> Option<canx_pybridge::TestRunSnapshot> {
    state.engine.get_test_run_snapshot(&node_id)
}

#[tauri::command]
fn reset_test_run(
    state: State<AppState>,
    node_id: String,
) -> Result<canx_pybridge::TestRunSnapshot, String> {
    state.engine.reset_test_run(&node_id)
}

#[tauri::command]
async fn start_automation_suite(
    state: State<'_, AppState>,
    node_id: String,
    case_ids: Option<Vec<String>>,
    stop_on_fail: Option<bool>,
) -> Result<String, String> {
    state
        .engine
        .start_automation_suite(&node_id, case_ids, stop_on_fail)
        .await
}

#[tauri::command]
async fn pause_automation(state: State<'_, AppState>, node_id: String) -> Result<(), String> {
    state.engine.pause_automation(&node_id).await
}

#[tauri::command]
async fn resume_automation(state: State<'_, AppState>, node_id: String) -> Result<(), String> {
    state.engine.resume_automation(&node_id).await
}

#[tauri::command]
async fn stop_automation(state: State<'_, AppState>, node_id: String) -> Result<(), String> {
    state.engine.stop_automation(&node_id).await
}

#[tauri::command]
fn export_test_report(
    state: State<AppState>,
    node_id: String,
    format: String,
    output_path: String,
) -> Result<String, String> {
    state
        .engine
        .export_test_report(&node_id, &format, &output_path)
}

#[tauri::command]
fn list_test_reports(
    state: State<AppState>,
    node_id: String,
) -> Result<Vec<test_report::SavedReportEntry>, String> {
    state.engine.list_test_reports(&node_id)
}

#[tauri::command]
fn open_report_in_browser(state: State<AppState>, path: String) -> Result<(), String> {
    state.engine.open_file_in_os(&path)
}

#[tauri::command]
fn get_node_logs(state: State<AppState>, limit: Option<usize>) -> Vec<NodeLogEvent> {
    state.engine.recent_logs(limit.unwrap_or(200))
}

#[tauri::command]
async fn open_in_ide(state: State<'_, AppState>, script_path: String) -> Result<String, String> {
    let root = state.engine.project_root.read().clone();
    let ide_cfg = state.engine.project.read().ide.clone();
    tokio::task::spawn_blocking(move || ide::open_script_in_ide(&root, &script_path, &ide_cfg))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn set_safe_mode_unlocked(state: State<AppState>, unlocked: bool) {
    state.engine.safe_mode_unlocked.store(unlocked, Ordering::Relaxed);
}

#[tauri::command]
async fn emit_custom_port(
    state: State<'_, AppState>,
    node_id: String,
    port: String,
    value: Value,
) -> Result<(), String> {
    state.engine.emit_port_value(&node_id, &port, value).await;
    Ok(())
}

#[tauri::command]
async fn send_custom_ui_action(
    state: State<'_, AppState>,
    node_id: String,
    action: String,
    payload: Value,
) -> Result<(), String> {
    state
        .engine
        .dispatch_custom_ui_action(&node_id, &action, payload)
        .await;
    Ok(())
}

#[tauri::command]
fn read_custom_html(state: State<AppState>, node_id: String) -> Result<String, String> {
    state.engine.read_custom_html(&node_id)
}

#[tauri::command]
fn write_custom_html(
    state: State<AppState>,
    node_id: String,
    content: String,
) -> Result<(), String> {
    state.engine.write_custom_html(&node_id, &content)
}

#[tauri::command]
async fn get_custom_runtime(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<Value, String> {
    Ok(state.engine.get_custom_runtime_snapshot(&node_id))
}

#[tauri::command]
async fn pty_create(
    app: AppHandle,
    state: State<'_, AppState>,
    title: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<PtySessionInfo, String> {
    let cwd = state.engine.project_root.read().clone();
    let mcp_url = state.engine.mcp_url.read().clone();
    let pty = state.pty.clone();
    let app_for_pty = app.clone();
    let info = tokio::task::spawn_blocking(move || {
        pty.create(app_for_pty, &cwd, &mcp_url, title, cols, rows)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let _ = app.emit("pty-changed", ());
    Ok(info)
}

#[tauri::command]
fn pty_list(state: State<AppState>) -> Vec<PtySessionInfo> {
    state.pty.list()
}

#[tauri::command]
fn pty_history(state: State<AppState>, session_id: String) -> String {
    state.pty.history(&session_id)
}

#[tauri::command]
async fn pty_write(
    state: State<'_, AppState>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    let pty = state.pty.clone();
    tokio::task::spawn_blocking(move || pty.write(&session_id, &data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pty_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let pty = state.pty.clone();
    tokio::task::spawn_blocking(move || pty.resize(&session_id, cols, rows))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pty_close(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let pty = state.pty.clone();
    tokio::task::spawn_blocking(move || pty.close(&session_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let _ = app.emit("pty-changed", ());
    Ok(())
}

// =========================================================================
// XCP Calibration & Experiment Panel Commands (all async for non-blocking UI)
// =========================================================================

#[tauri::command]
async fn xcp_load_a2l(
    state: State<'_, AppState>,
    node_id: String,
    path: String,
    apply_xcp_params: Option<bool>,
) -> Result<A2lSummary, String> {
    let eng = state.engine.clone();
    let apply = apply_xcp_params.unwrap_or(true);
    tokio::task::spawn_blocking(move || eng.xcp_load_a2l(&node_id, &path, apply))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn xcp_select_a2l_variant(
    state: State<'_, AppState>,
    node_id: String,
    variant_index: usize,
) -> Result<XcpSessionStatus, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.xcp_select_a2l_variant(&node_id, variant_index))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn xcp_load_hex(
    state: State<'_, AppState>,
    node_id: String,
    path: String,
) -> Result<XcpSessionStatus, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.xcp_load_hex(&node_id, &path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn xcp_save_hex(
    state: State<'_, AppState>,
    node_id: String,
    path: String,
) -> Result<usize, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.xcp_save_hex(&node_id, &path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn xcp_inspect_seedkey_dll(
    state: State<'_, AppState>,
    node_id: String,
    path: String,
) -> Result<SeedKeyDllInfo, String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.xcp_inspect_seedkey_dll(&node_id, &path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn xcp_get_status(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_get_status(&node_id)
}

#[tauri::command]
async fn xcp_list_statuses(state: State<'_, AppState>) -> Result<Vec<XcpSessionStatus>, String> {
    Ok(state.engine.xcp_list_statuses())
}

#[tauri::command]
async fn xcp_search_symbols(
    state: State<'_, AppState>,
    node_id: String,
    query: String,
    kind: Option<String>,
    group: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let (total, items) = state.engine.xcp_search_symbols(
        &node_id,
        &query,
        kind.as_deref(),
        group.as_deref(),
        offset.unwrap_or(0),
        limit.unwrap_or(80),
    )?;
    Ok(json!({ "total": total, "items": items }))
}

#[tauri::command]
async fn xcp_get_live_values(
    state: State<'_, AppState>,
    node_id: String,
    symbols: Option<Vec<String>>,
) -> Result<Vec<XcpLiveValue>, String> {
    state.engine.xcp_get_live_values(&node_id, symbols)
}

#[tauri::command]
async fn xcp_query_scope(
    state: State<'_, AppState>,
    node_id: String,
    symbols: Vec<String>,
    t_start: Option<f64>,
    t_end: Option<f64>,
    max_points: Option<usize>,
) -> Result<Vec<ScopeSeriesWindow>, String> {
    state
        .engine
        .xcp_query_scope(&node_id, &symbols, t_start, t_end, max_points.unwrap_or(800))
}

#[tauri::command]
async fn xcp_connect(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_connect(&node_id).await
}

#[tauri::command]
async fn xcp_disconnect(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_disconnect(&node_id).await
}

#[tauri::command]
async fn xcp_unlock(
    state: State<'_, AppState>,
    node_id: String,
    resource: u8,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_unlock(&node_id, resource).await
}

#[tauri::command]
async fn xcp_switch_page(
    state: State<'_, AppState>,
    node_id: String,
    page: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_switch_page(&node_id, &page).await
}

#[tauri::command]
async fn xcp_start_daq(
    state: State<'_, AppState>,
    node_id: String,
    symbols: Option<Vec<String>>,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_start_daq(&node_id, symbols).await
}

#[tauri::command]
async fn xcp_stop_daq(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_stop_daq(&node_id).await
}

#[tauri::command]
async fn xcp_read_characteristic(
    state: State<'_, AppState>,
    node_id: String,
    symbol: String,
) -> Result<CharacteristicValue, String> {
    state.engine.xcp_read_characteristic(&node_id, &symbol).await
}

#[tauri::command]
async fn xcp_write_characteristic(
    state: State<'_, AppState>,
    node_id: String,
    symbol: String,
    value: CharacteristicValue,
) -> Result<CharacteristicValue, String> {
    state
        .engine
        .xcp_write_characteristic(&node_id, &symbol, value)
        .await
}

#[tauri::command]
async fn xcp_check_consistency(
    state: State<'_, AppState>,
    node_id: String,
    mode: Option<XcpCompareMode>,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_check_consistency(&node_id, mode).await
}

#[tauri::command]
async fn xcp_sync_hex_to_ecu(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_sync_hex_to_ecu(&node_id).await
}

#[tauri::command]
async fn xcp_sync_ecu_to_panel(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpSessionStatus, String> {
    state.engine.xcp_sync_ecu_to_panel(&node_id).await
}

#[tauri::command]
async fn xcp_raw_cto(
    state: State<'_, AppState>,
    node_id: String,
    bytes: Vec<u8>,
) -> Result<Value, String> {
    let (resp, rtt_ms) = state.engine.xcp_raw_cto(&node_id, bytes).await?;
    Ok(json!({ "response": resp, "rtt_ms": rtt_ms }))
}

#[tauri::command]
async fn xcp_start_recording(
    state: State<'_, AppState>,
    node_id: String,
    output_path: Option<String>,
    symbols: Option<Vec<String>>,
) -> Result<XcpRecordingStatus, String> {
    state.engine.xcp_start_recording(&node_id, output_path, symbols)
}

#[tauri::command]
async fn xcp_stop_recording(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<XcpRecordingStatus, String> {
    state.engine.xcp_stop_recording(&node_id)
}

#[tauri::command]
async fn xcp_bind_sysvar(
    state: State<'_, AppState>,
    node_id: String,
    symbol: String,
    symbol_kind: Option<XcpSymbolKind>,
    sysvar_name: Option<String>,
    group: Option<String>,
) -> Result<XcpSysVarBinding, String> {
    state
        .engine
        .xcp_bind_sysvar(&node_id, &symbol, symbol_kind, sysvar_name, group)
}

#[tauri::command]
async fn xcp_unbind_sysvar(
    state: State<'_, AppState>,
    node_id: String,
    symbol: Option<String>,
    sysvar_name: Option<String>,
) -> Result<Vec<String>, String> {
    state
        .engine
        .xcp_unbind_sysvar(&node_id, symbol.as_deref(), sysvar_name.as_deref())
}

#[tauri::command]
async fn xcp_edit_panel(
    state: State<'_, AppState>,
    node_id: String,
    args: Value,
) -> Result<XcpExperimentPanelConfig, String> {
    state.engine.xcp_edit_panel_async(&node_id, args).await
}

#[tauri::command]
async fn xcp_export_config(
    state: State<'_, AppState>,
    node_id: String,
    output_path: String,
) -> Result<String, String> {
    state.engine.xcp_export_config(&node_id, &output_path)
}

#[tauri::command]
async fn xcp_import_config(
    state: State<'_, AppState>,
    node_id: String,
    input_path: String,
    mode: Option<String>,
) -> Result<Value, String> {
    state
        .engine
        .xcp_import_config(&node_id, &input_path, mode.as_deref().unwrap_or("replace"))
}

// =========================================================================
// Phase 1-3 Real-Time Engine (`canx-rt`) Commands (all async)
// =========================================================================

#[tauri::command]
async fn rt_get_status(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(state.engine.rt_get_status_json())
}

#[tauri::command]
async fn rt_start_cyclic(
    state: State<'_, AppState>,
    config: CyclicTaskConfig,
) -> Result<String, String> {
    state.engine.rt_start_cyclic(config)
}

#[tauri::command]
async fn rt_update_cyclic(
    state: State<'_, AppState>,
    task_id: String,
    update: CyclicTaskUpdate,
) -> Result<(), String> {
    state.engine.rt_update_cyclic(&task_id, update)
}

#[tauri::command]
async fn rt_inject_cyclic_fault(
    state: State<'_, AppState>,
    task_id: String,
    fault: CyclicFault,
) -> Result<(), String> {
    state.engine.rt_inject_cyclic_fault(&task_id, fault)
}

#[tauri::command]
async fn rt_pause_cyclic(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.engine.rt_pause_cyclic(&task_id)
}

#[tauri::command]
async fn rt_resume_cyclic(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.engine.rt_resume_cyclic(&task_id)
}

#[tauri::command]
async fn rt_stop_cyclic(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state.engine.rt_stop_cyclic(&task_id)
}

#[tauri::command]
async fn rt_add_trigger(
    state: State<'_, AppState>,
    rule: TriggerRuleConfig,
) -> Result<String, String> {
    state.engine.rt_add_trigger(rule)
}

#[tauri::command]
async fn rt_remove_trigger(state: State<'_, AppState>, trigger_id: String) -> Result<(), String> {
    state.engine.rt_remove_trigger(&trigger_id)
}

#[tauri::command]
async fn rt_add_cycle_monitor(
    state: State<'_, AppState>,
    config: CycleMonitorConfig,
) -> Result<String, String> {
    state.engine.rt_add_cycle_monitor(config)
}

#[tauri::command]
async fn rt_add_latency_monitor(
    state: State<'_, AppState>,
    config: LatencyMonitorConfig,
) -> Result<String, String> {
    state.engine.rt_add_latency_monitor(config)
}

#[tauri::command]
async fn rt_remove_monitor(state: State<'_, AppState>, monitor_id: String) -> Result<(), String> {
    state.engine.rt_remove_monitor(&monitor_id)
}

#[tauri::command]
async fn rt_isotp_send(
    state: State<'_, AppState>,
    config: IsoTpConfig,
    data: Vec<u8>,
) -> Result<(), String> {
    let eng = state.engine.clone();
    tokio::task::spawn_blocking(move || eng.rt_isotp_send(config, data))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn rt_isotp_request(
    state: State<'_, AppState>,
    config: IsoTpConfig,
    data: Vec<u8>,
    timeout_ms: Option<u64>,
) -> Result<Vec<u8>, String> {
    let eng = state.engine.clone();
    let timeout = timeout_ms.unwrap_or(2000);
    tokio::task::spawn_blocking(move || eng.rt_isotp_request(config, data, timeout))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn rt_cleanup_owner(
    state: State<'_, AppState>,
    owner_id: String,
) -> Result<RtCleanupReport, String> {
    Ok(state.engine.rt_cleanup_owner(&owner_id))
}

fn locate_repo_paths() -> (PathBuf, PathBuf) {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }

    for start in &roots {
        let mut cur = Some(start.as_path());
        while let Some(dir) = cur {
            let sdk = dir.join("python");
            let demo = dir.join("examples").join("demo_vehicle");
            if sdk.join("canx_sdk").exists() && demo.exists() {
                return (demo, sdk);
            }
            cur = dir.parent();
        }
    }

    let fallback = roots
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("."));
    (
        fallback.join("examples").join("demo_vehicle"),
        fallback.join("python"),
    )
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let (demo_dir, sdk_dir) = locate_repo_paths();
            // Restore last opened project if it still exists on disk; otherwise default to bundled demo_vehicle
            let initial_dir = load_recent_projects_file()
                .into_iter()
                .map(|e| PathBuf::from(e.path))
                .find(|p| p.join("project.canx.yaml").exists())
                .unwrap_or_else(|| demo_dir.clone());

            let engine = tauri::async_runtime::block_on(async {
                let eng = CanxEngine::new(initial_dir.clone(), sdk_dir);
                *eng.demo_template_dir.write() = demo_dir;
                let proj_name = eng.project.read().name.clone();
                eng.record_recent_project(&proj_name, &initial_dir);
                let adapter = Arc::new(EngineMcpAdapter(eng.clone()));
                if let Ok(url) = start_mcp_server(adapter, 18765).await {
                    eng.write_mcp_config(&url);
                }
                eng
            });

            let state = AppState {
                engine: engine.clone(),
                pty: Arc::new(PtyManager::new()),
            };
            app.manage(state);

            // Forward CustomModule port/UI events, Topology updates, SysVar updates, Replay updates,
            // Workspace changes, and TestRun snapshots to all native windows.
            // Every loop explicitly recovers from `RecvError::Lagged(n)` so high-frequency bursts never kill event delivery!
            let app_handle = app.handle().clone();
            let mut rx = engine.custom_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = app_handle.emit("custom-module-event", &ev);
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("custom-module-event broadcast lagged by {} msg(s); continuing", n);
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let app_handle_proj = app.handle().clone();
            let eng_proj = engine.clone();
            let mut rx_proj = engine.project_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_proj.recv().await {
                        Ok(proj) => {
                            let _ = app_handle_proj.emit("project-updated", &proj);
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("project-updated broadcast lagged by {} msg(s); re-emitting latest snapshot", n);
                            let latest = eng_proj.project.read().clone();
                            let _ = app_handle_proj.emit("project-updated", &latest);
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            // Coalesce bursty SysVar updates (80ms trailing window) so high-rate Python SysVar writes don't flood all windows
            let app_handle_sv = app.handle().clone();
            let mut rx_sv = engine.sysvar_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_sv.recv().await {
                        Ok(()) => {
                            let _ = app_handle_sv.emit("sysvars-updated", ());
                            tokio::time::sleep(Duration::from_millis(80)).await;
                            let mut drained = false;
                            loop {
                                match rx_sv.try_recv() {
                                    Ok(()) => drained = true,
                                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => drained = true,
                                    Err(_) => break,
                                }
                            }
                            if drained {
                                let _ = app_handle_sv.emit("sysvars-updated", ());
                            }
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("sysvars-updated broadcast lagged by {} msg(s); emitting catch-up", n);
                            let _ = app_handle_sv.emit("sysvars-updated", ());
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let app_handle_ws = app.handle().clone();
            let mut rx_ws = engine.workspace_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_ws.recv().await {
                        Ok(()) => {
                            let _ = app_handle_ws.emit("workspace-changed", ());
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("workspace-changed broadcast lagged by {} msg(s); emitting catch-up", n);
                            let _ = app_handle_ws.emit("workspace-changed", ());
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let app_handle_rep = app.handle().clone();
            let mut rx_rep = engine.replay_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_rep.recv().await {
                        Ok(()) => {
                            let _ = app_handle_rep.emit("replays-updated", ());
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("replays-updated broadcast lagged by {} msg(s); emitting catch-up", n);
                            let _ = app_handle_rep.emit("replays-updated", ());
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let app_handle_trace = app.handle().clone();
            let mut rx_trace = engine.trace_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_trace.recv().await {
                        Ok(()) => {
                            let _ = app_handle_trace.emit("trace-updated", ());
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("trace-updated broadcast lagged by {} msg(s); emitting catch-up", n);
                            let _ = app_handle_trace.emit("trace-updated", ());
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let app_handle_meas = app.handle().clone();
            let eng_meas = engine.clone();
            let mut rx_meas = engine.measurement_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_meas.recv().await {
                        Ok(st) => {
                            let _ = app_handle_meas.emit("measurement-state", st);
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("measurement-state broadcast lagged by {} msg(s); re-emitting latest state", n);
                            let latest = *eng_meas.state.read();
                            let _ = app_handle_meas.emit("measurement-state", latest);
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            // Coalesce bursty TestStep events per node_id over a 60ms trailing window,
            // flushing immediately whenever status or current_case_id changes.
            let app_handle_test = app.handle().clone();
            let eng_test = engine.clone();
            let mut rx_test = engine.test_run_events.subscribe();
            tauri::async_runtime::spawn(async move {
                let mut pending: HashMap<String, canx_pybridge::TestRunSnapshot> = HashMap::new();
                let mut last_meta: HashMap<String, (canx_pybridge::TestRunStatus, Option<String>)> =
                    HashMap::new();
                let sleep = tokio::time::sleep(Duration::from_millis(60));
                tokio::pin!(sleep);
                let mut timer_active = false;
                loop {
                    tokio::select! {
                        res = rx_test.recv() => {
                            match res {
                                Ok(snap) => {
                                    let meta = (snap.status, snap.current_case_id.clone());
                                    let changed = last_meta.get(&snap.node_id) != Some(&meta);
                                    if changed {
                                        pending.remove(&snap.node_id);
                                        last_meta.insert(snap.node_id.clone(), meta);
                                        let _ = app_handle_test.emit("test-run-updated", &snap);
                                    } else {
                                        pending.insert(snap.node_id.clone(), snap);
                                        if !timer_active {
                                            sleep
                                                .as_mut()
                                                .reset(tokio::time::Instant::now() + Duration::from_millis(60));
                                            timer_active = true;
                                        }
                                    }
                                }
                                Err(RecvError::Lagged(n)) => {
                                    tracing::warn!("test-run-updated broadcast lagged by {} msg(s); re-emitting latest snapshots", n);
                                    pending.clear();
                                    timer_active = false;
                                    let snaps: Vec<_> = eng_test.test_runs.read().values().cloned().collect();
                                    for snap in snaps {
                                        last_meta.insert(
                                            snap.node_id.clone(),
                                            (snap.status, snap.current_case_id.clone()),
                                        );
                                        let _ = app_handle_test.emit("test-run-updated", &snap);
                                    }
                                }
                                Err(RecvError::Closed) => {
                                    for (_, snap) in pending.drain() {
                                        let _ = app_handle_test.emit("test-run-updated", &snap);
                                    }
                                    break;
                                }
                            }
                        }
                        _ = &mut sleep, if timer_active => {
                            timer_active = false;
                            for (_, snap) in pending.drain() {
                                last_meta.insert(
                                    snap.node_id.clone(),
                                    (snap.status, snap.current_case_id.clone()),
                                );
                                let _ = app_handle_test.emit("test-run-updated", &snap);
                            }
                        }
                    }
                }
            });

            // Coalesce bursty XCP status updates (60ms trailing window) across config & experiment windows
            let app_handle_xcp = app.handle().clone();
            let mut rx_xcp = engine.xcp_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_xcp.recv().await {
                        Ok(nid) => {
                            let _ = app_handle_xcp.emit("xcp-updated", &nid);
                            tokio::time::sleep(Duration::from_millis(60)).await;
                            let mut last_nid: Option<String> = None;
                            loop {
                                match rx_xcp.try_recv() {
                                    Ok(n) => last_nid = Some(n),
                                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                                        last_nid = Some(String::new());
                                    }
                                    Err(_) => break,
                                }
                            }
                            if let Some(n) = last_nid {
                                let _ = app_handle_xcp.emit("xcp-updated", &n);
                            }
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("xcp-updated broadcast lagged by {} msg(s); emitting catch-up", n);
                            let _ = app_handle_xcp.emit("xcp-updated", "");
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            // Coalesce bursty RT engine updates (80ms trailing window) across main & RT monitor windows
            let app_handle_rt = app.handle().clone();
            let mut rx_rt = engine.rt_events.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx_rt.recv().await {
                        Ok(()) => {
                            let _ = app_handle_rt.emit("rt-updated", ());
                            tokio::time::sleep(Duration::from_millis(80)).await;
                            let mut drained = false;
                            loop {
                                match rx_rt.try_recv() {
                                    Ok(()) => drained = true,
                                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                                        drained = true;
                                    }
                                    Err(_) => break,
                                }
                            }
                            if drained {
                                let _ = app_handle_rt.emit("rt-updated", ());
                            }
                        }
                        Err(RecvError::Lagged(n)) => {
                            tracing::warn!("rt-updated broadcast lagged by {} msg(s); emitting catch-up", n);
                            let _ = app_handle_rt.emit("rt-updated", ());
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_module_window,
            get_workspace_info,
            create_project,
            load_project_dir,
            save_project,
            save_project_disk,
            save_project_as,
            list_recent_projects,
            import_project_asset,
            inspect_external_custom_modules,
            import_custom_module,
            upsert_node,
            delete_node,
            delete_nodes,
            connect_nodes,
            disconnect_edge,
            move_node,
            move_nodes,
            set_nodes_enabled,
            get_module_ui_state,
            set_module_ui_state,
            resize_bus,
            update_edge_tap,
            start_measurement,
            stop_measurement,
            list_hardware_devices,
            scan_hardware_devices,
            set_vxlapi_dll_path,
            get_virtual_channel_stats,
            inject_virtual_error,
            send_manual_frame,
            send_manual_signal,
            query_trace,
            query_trace_fixed,
            query_trace_statistics,
            reset_trace_statistics,
            clear_trace,
            export_trace_asc,
            query_scope,
            list_available_signals,
            get_dbc_summary,
            list_bus_dbc_files,
            inspect_dbc_detail,
            reload_bus_dbcs,
            list_sysvars,
            define_sysvar,
            update_sysvar_def,
            reset_sysvars,
            set_sysvar,
            remove_sysvar,
            control_replay,
            list_replay_statuses,
            run_automation,
            discover_test_suite,
            get_test_run_snapshot,
            reset_test_run,
            start_automation_suite,
            pause_automation,
            resume_automation,
            stop_automation,
            export_test_report,
            list_test_reports,
            open_report_in_browser,
            get_node_logs,
            open_in_ide,
            set_safe_mode_unlocked,
            emit_custom_port,
            send_custom_ui_action,
            read_custom_html,
            write_custom_html,
            get_custom_runtime,
            pty_create,
            pty_list,
            pty_history,
            pty_write,
            pty_resize,
            pty_close,
            xcp_load_a2l,
            xcp_select_a2l_variant,
            xcp_load_hex,
            xcp_save_hex,
            xcp_inspect_seedkey_dll,
            xcp_get_status,
            xcp_list_statuses,
            xcp_search_symbols,
            xcp_get_live_values,
            xcp_query_scope,
            xcp_connect,
            xcp_disconnect,
            xcp_unlock,
            xcp_switch_page,
            xcp_start_daq,
            xcp_stop_daq,
            xcp_read_characteristic,
            xcp_write_characteristic,
            xcp_check_consistency,
            xcp_sync_hex_to_ecu,
            xcp_sync_ecu_to_panel,
            xcp_raw_cto,
            xcp_start_recording,
            xcp_stop_recording,
            xcp_bind_sysvar,
            xcp_unbind_sysvar,
            xcp_edit_panel,
            xcp_export_config,
            xcp_import_config,
            rt_get_status,
            rt_start_cyclic,
            rt_update_cyclic,
            rt_inject_cyclic_fault,
            rt_pause_cyclic,
            rt_resume_cyclic,
            rt_stop_cyclic,
            rt_add_trigger,
            rt_remove_trigger,
            rt_add_cycle_monitor,
            rt_add_latency_monitor,
            rt_remove_monitor,
            rt_isotp_send,
            rt_isotp_request,
            rt_cleanup_owner,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CanX application");
}
