#![recursion_limit = "256"]
use axum::{
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use tower_http::cors::CorsLayer;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Backend trait implemented by the central CanX Engine so the MCP server can inspect & control
/// topology, DBCs, SysVars, virtual/real hardware, Trace, Oscilloscope, Log Replay, and Scripts.
pub trait McpBackend: Send + Sync + 'static {
    fn get_topology_json(&self) -> Value;
    fn get_dbc_summary(&self, bus_id: Option<&str>) -> Value;
    fn reload_dbcs(&self, _bus_id: Option<&str>) -> Result<Value, String> {
        Err("reload_dbcs not implemented".to_string())
    }
    fn get_sysvars_json(&self) -> Value;
    fn set_sysvar(&self, name: &str, value: Value) -> Result<Value, String>;
    fn define_sysvar(&self, args: Value) -> Result<Value, String>;
    fn remove_sysvar(&self, name: &str) -> Result<Value, String>;
    fn add_topology_node(&self, args: Value) -> Result<Value, String>;
    fn update_topology_node(&self, args: Value) -> Result<Value, String>;
    fn delete_topology_node(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>>;
    fn connect_topology_nodes(&self, args: Value) -> Result<Value, String>;
    fn disconnect_topology_edge(&self, args: Value) -> Result<Value, String>;
    fn control_measurement(&self, action: &str) -> BoxFuture<'_, Result<Value, String>>;
    fn send_frame(
        &self,
        bus_id: &str,
        id: u32,
        data: Vec<u8>,
        is_fd: bool,
        allow_real_hw: bool,
    ) -> Result<Value, String>;
    fn send_signal(
        &self,
        bus_id: &str,
        message: &str,
        signals: Value,
        allow_real_hw: bool,
    ) -> Result<Value, String>;
    fn query_trace(
        &self,
        bus_id: Option<&str>,
        id_hex: Option<&str>,
        text: Option<&str>,
        limit: usize,
    ) -> Value;
    fn get_scope_stats(&self, signal_key: &str, last_sec: Option<f64>) -> Value;
    fn control_replay(&self, node_id: &str, action: &str, value: Option<f64>) -> Result<Value, String>;
    fn list_automation_cases(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>>;
    fn run_automation(
        &self,
        node_id: &str,
        case_ids: Option<Vec<String>>,
        stop_on_fail: Option<bool>,
    ) -> BoxFuture<'_, Result<Value, String>>;
    fn export_test_report(
        &self,
        _node_id: &str,
        _format: &str,
        _output_path: Option<&str>,
    ) -> Result<Value, String> {
        Err("export_test_report not implemented".to_string())
    }
    fn is_safe_mode_unlocked(&self) -> bool;

    // --- XCP Calibration & Experiment Panel MCP Interface ---
    fn xcp_list_sessions(&self) -> Value {
        json!([])
    }
    fn xcp_dispatch(
        &self,
        _tool_name: &str,
        _args: Value,
        _allow_real_hw: bool,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("XCP MCP backend not implemented".to_string()) })
    }

    // --- Real-Time Engine (`canx-rt`) MCP Interface ---
    fn rt_get_status(&self) -> Value {
        json!({})
    }
    fn rt_dispatch(
        &self,
        _tool_name: &str,
        _args: Value,
        _allow_real_hw: bool,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("RT MCP backend not implemented".to_string()) })
    }
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

struct McpState {
    backend: Arc<dyn McpBackend>,
}

/// Start the built-in MCP HTTP JSON-RPC server on 127.0.0.1:0 (or specified port) and return the bound URL.
pub async fn start_mcp_server(
    backend: Arc<dyn McpBackend>,
    preferred_port: u16,
) -> anyhow::Result<String> {
    let state = Arc::new(McpState { backend });
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({ "status": "ok", "server": "canx-mcp" })) }))
        .route("/mcp", post(handle_mcp_rpc))
        .layer(CorsLayer::permissive())
        .with_state(state);

    let bind_addr = SocketAddr::from(([127, 0, 0, 1], preferred_port));
    let listener = match tokio::net::TcpListener::bind(bind_addr).await {
        Ok(l) => l,
        Err(_) => tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?,
    };
    let actual_addr = listener.local_addr()?;
    let url = format!("http://{}/mcp", actual_addr);

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!("MCP server error: {}", e);
        }
    });

    tracing::info!("CanX built-in MCP server listening at {}", url);
    Ok(url)
}

async fn handle_mcp_rpc(
    State(state): State<Arc<McpState>>,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    let id = req.id.clone().unwrap_or(Value::Null);
    let backend = &state.backend;

    let result: Result<Value, (i32, String)> = match req.method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false }
            },
            "serverInfo": {
                "name": "canx-mcp",
                "version": "0.1.0"
            }
        })),
        "notifications/initialized" | "ping" => Ok(json!({})),
        "resources/list" => Ok(json!({
            "resources": [
                {
                    "uri": "canx://project/topology",
                    "name": "Project Topology Graph",
                    "mimeType": "application/json",
                    "description": "All CAN channels, buses (Live & Replay), ECU scripts, Trace, Oscilloscope, and wiring edges"
                },
                {
                    "uri": "canx://project/dbc",
                    "name": "Loaded DBC Databases",
                    "mimeType": "application/json",
                    "description": "All messages, signals, scaling, units, and value tables attached to CAN buses"
                },
                {
                    "uri": "canx://runtime/sysvars",
                    "name": "Global System Variables",
                    "mimeType": "application/json",
                    "description": "Live global SysVars shared across all nodes and scripts"
                },
                {
                    "uri": "canx://xcp/sessions",
                    "name": "XCP Master Sessions",
                    "mimeType": "application/json",
                    "description": "Active XCP Master nodes, connection status, A2L/HEX info, load telemetry, HEX/ECU consistency state, and MDF4 recording status"
                },
                {
                    "uri": "canx://rt/status",
                    "name": "Real-Time Engine Status",
                    "mimeType": "application/json",
                    "description": "Active canx-rt OS timer thread status, CyclicTx + E2E tasks, TriggerEngine rules, TimingMonitors, Rhai nodes, and ISO-TP sessions"
                }
            ]
        })),
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            let content = match uri {
                "canx://project/topology" => backend.get_topology_json(),
                "canx://project/dbc" => backend.get_dbc_summary(None),
                "canx://runtime/sysvars" => backend.get_sysvars_json(),
                "canx://xcp/sessions" => backend.xcp_list_sessions(),
                "canx://rt/status" => backend.rt_get_status(),
                _ => return (
                    StatusCode::OK,
                    Json(JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(json!({ "code": -32602, "message": format!("Unknown resource URI: {}", uri) })),
                    }),
                ),
            };
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": serde_json::to_string_pretty(&content).unwrap_or_default()
                }]
            }))
        }
        "tools/list" => Ok(json!({ "tools": mcp_tool_definitions() })),
        "tools/call" => {
            let name = req.params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = req.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            dispatch_tool_call(backend.as_ref(), name, args).await
        }
        other => Err((-32601, format!("Method not found: {}", other))),
    };

    match result {
        Ok(val) => (
            StatusCode::OK,
            Json(JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(val),
                error: None,
            }),
        ),
        Err((code, msg)) => (
            StatusCode::OK,
            Json(JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(json!({ "code": code, "message": msg })),
            }),
        ),
    }
}

async fn dispatch_tool_call(
    backend: &dyn McpBackend,
    name: &str,
    args: Value,
) -> Result<Value, (i32, String)> {
    let allow_real = backend.is_safe_mode_unlocked();
    let tool_res: Result<Value, String> = match name {
        "topology_get" => Ok(backend.get_topology_json()),
        "topology_add_node" => backend.add_topology_node(args),
        "topology_update_node" => backend.update_topology_node(args),
        "topology_delete_node" => {
            let node_id = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
            backend.delete_topology_node(node_id).await
        }
        "topology_connect" => backend.connect_topology_nodes(args),
        "topology_disconnect" => backend.disconnect_topology_edge(args),
        "dbc_inspect" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str());
            Ok(backend.get_dbc_summary(bus_id))
        }
        "dbc_reload" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str());
            backend.reload_dbcs(bus_id)
        }
        "sysvar_list" => {
            let filter_group = args.get("group").and_then(|v| v.as_str());
            let all = backend.get_sysvars_json();
            if let Some(grp) = filter_group {
                if let Some(arr) = all.as_array() {
                    let filtered: Vec<Value> = arr
                        .iter()
                        .filter(|v| v.get("group").and_then(|g| g.as_str()) == Some(grp))
                        .cloned()
                        .collect();
                    Ok(json!({ "group": grp, "sysvars": filtered }))
                } else {
                    Ok(all)
                }
            } else {
                Ok(all)
            }
        }
        "sysvar_define" => backend.define_sysvar(args),
        "sysvar_remove" => {
            let var_name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            backend.remove_sysvar(var_name)
        }
        "sysvar_set" => {
            let var_name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let val = args.get("value").cloned().unwrap_or(Value::Null);
            backend.set_sysvar(var_name, val)
        }
        "measurement_control" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("start");
            backend.control_measurement(action).await
        }
        "bus_send_frame" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str()).unwrap_or("");
            let id = args.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let is_fd = args.get("is_fd").and_then(|v| v.as_bool()).unwrap_or(false);
            let data: Vec<u8> = args
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_u64().map(|n| n as u8)).collect())
                .unwrap_or_default();
            backend.send_frame(bus_id, id, data, is_fd, allow_real)
        }
        "bus_send_signal" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str()).unwrap_or("");
            let message = args.get("message").and_then(|v| v.as_str()).unwrap_or("");
            let signals = args.get("signals").cloned().unwrap_or_else(|| json!({}));
            backend.send_signal(bus_id, message, signals, allow_real)
        }
        "trace_query" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str());
            let id_hex = args.get("id_hex").and_then(|v| v.as_str());
            let text = args.get("text").and_then(|v| v.as_str());
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
            Ok(backend.query_trace(bus_id, id_hex, text, limit))
        }
        "scope_get_stats" => {
            let key = args.get("signal_key").and_then(|v| v.as_str()).unwrap_or("");
            let last_sec = args.get("last_sec").and_then(|v| v.as_f64());
            Ok(backend.get_scope_stats(key, last_sec))
        }
        "replay_control" => {
            let node_id = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("play");
            let value = args.get("value").and_then(|v| v.as_f64());
            backend.control_replay(node_id, action, value)
        }
        "automation_list_cases" => {
            let node_id = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
            backend.list_automation_cases(node_id).await
        }
        "automation_run" => {
            let node_id = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
            let case_ids = args
                .get("case_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect::<Vec<_>>()
                });
            let stop_on_fail = args.get("stop_on_fail").and_then(|v| v.as_bool());
            backend.run_automation(node_id, case_ids, stop_on_fail).await
        }
        "automation_export_report" => {
            let node_id = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
            let format = args.get("format").and_then(|v| v.as_str()).unwrap_or("html");
            let output_path = args.get("output_path").and_then(|v| v.as_str());
            backend.export_test_report(node_id, format, output_path)
        }
        xcp_tool if xcp_tool.starts_with("xcp_") => {
            backend.xcp_dispatch(xcp_tool, args, allow_real).await
        }
        "rt_status" => Ok(backend.rt_get_status()),
        rt_tool if rt_tool.starts_with("rt_") => {
            backend.rt_dispatch(rt_tool, args, allow_real).await
        }
        _ => Err(format!("Unknown tool: {}", name)),
    };

    match tool_res {
        Ok(v) => Ok(json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&v).unwrap_or_default()
            }]
        })),
        Err(err) => Ok(json!({
            "isError": true,
            "content": [{ "type": "text", "text": err }]
        })),
    }
}

fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "topology_get",
            "description": "Get the full CanX visual topology (CAN Channels, Live/Replay CAN Buses, ECU Scripts, Automation Scripts, Trace, Scope, LogReplay, Custom Modules, and edges).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "topology_add_node",
            "description": "Create a new module on the live CanX canvas (ECU Network Node, Automation Testcase, Custom Module, CAN Bus, CAN Channel, Trace, Oscilloscope, Log Replay). Optionally write Python/HTML code and connect it to a CAN bus in one call; updates the UI immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["ecu_node", "automation_script", "custom_module", "can_bus", "can_channel", "trace", "oscilloscope", "log_replay", "xcp_master"]
                    },
                    "name": { "type": "string", "description": "Display name of the module (e.g. 'OBC_Sim', 'Test_OverTemp')" },
                    "id": { "type": "string", "description": "Optional unique node ID (auto-generated if omitted)" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "config": { "type": "object", "description": "Optional kind-specific config overrides (script_path, ports, panel_widgets, ui_mode, bitrate, mode, etc.)" },
                    "script_code": { "type": "string", "description": "Optional Python source code to write to the module's script_path (for ecu_node, automation_script, custom_module)" },
                    "html_code": { "type": "string", "description": "Optional HTML/CSS/JS source code to write to a custom_module's ui/index.html" },
                    "connect_to_bus": { "type": "string", "description": "Optional CAN bus node_id to connect this new module to immediately" }
                },
                "required": ["kind", "name"]
            }
        },
        {
            "name": "topology_update_node",
            "description": "Update an existing module's name, position, config (e.g. DBCs, bitrate, custom module ports/widgets, enabled), and optionally overwrite its script_code or html_code. Updates the live UI immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "name": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "config": { "type": "object" },
                    "script_code": { "type": "string" },
                    "html_code": { "type": "string" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "topology_delete_node",
            "description": "Delete a module and all edges connected to it from the live topology.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "topology_connect",
            "description": "Connect two modules (module <-> CAN Bus or CustomModule <-> CustomModule peer ports). Enforces Replay Bus anti-conflict & port compatibility rules.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string" },
                    "target": { "type": "string" },
                    "source_handle": { "type": "string", "description": "Optional custom module port id or name" },
                    "target_handle": { "type": "string", "description": "Optional custom module port id or name" }
                },
                "required": ["source", "target"]
            }
        },
        {
            "name": "topology_disconnect",
            "description": "Remove a wire/edge from the topology by edge_id or by (source, target) pair.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "edge_id": { "type": "string" },
                    "source": { "type": "string" },
                    "target": { "type": "string" }
                }
            }
        },
        {
            "name": "dbc_inspect",
            "description": "Inspect DBC messages, signals, scaling, units, and value tables loaded on CAN buses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bus_id": { "type": "string", "description": "Optional bus_id to filter" }
                }
            }
        },
        {
            "name": "dbc_reload",
            "description": "Force reload DBC files from disk for a CAN bus (or all buses if bus_id is omitted), refreshing the in-memory decode cache and Python stubs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bus_id": { "type": "string", "description": "Optional bus_id; omit to reload all CAN buses" }
                }
            }
        },
        {
            "name": "sysvar_list",
            "description": "List all global System Variables (including groups and struct fields) and their live values.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "Optional group name filter" }
                }
            }
        },
        {
            "name": "sysvar_define",
            "description": "Create or edit a global System Variable (supports groups and nested struct types). Immediately syncs to all modules, Python stubs, and UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old_name": { "type": "string", "description": "Optional existing variable name when renaming/editing" },
                    "name": { "type": "string", "description": "Variable name, e.g. 'Powertrain::MotorState' or 'Test::TargetSpeed'" },
                    "group": { "type": "string", "description": "Logical group name, e.g. 'Powertrain', 'Vehicle', 'FaultInjection'" },
                    "type": { "type": "string", "enum": ["int", "float", "bool", "string", "bytes", "struct"] },
                    "value": { "description": "Current value (scalar or JSON object for struct)" },
                    "initial_value": { "description": "Optional initial value (defaults to value)" },
                    "unit": { "type": "string" },
                    "description": { "type": "string" },
                    "min": { "type": "number" },
                    "max": { "type": "number" },
                    "fields": {
                        "type": "array",
                        "description": "Optional metadata for struct fields: [{ name, unit, description, min, max }]",
                        "items": { "type": "object" }
                    }
                },
                "required": ["name", "value"]
            }
        },
        {
            "name": "sysvar_remove",
            "description": "Delete a global System Variable by name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "sysvar_set",
            "description": "Update a global System Variable value or a single struct member via dot-path (e.g. 'Powertrain::MotorState.rpm'). Notifies all Python nodes, Scope, Custom Modules, and UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "SysVar name or struct dot-path (e.g. 'Powertrain::MotorState.rpm')" },
                    "value": {}
                },
                "required": ["name", "value"]
            }
        },
        {
            "name": "measurement_control",
            "description": "Start or stop CanX real-time simulation measurement.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "stop"] }
                },
                "required": ["action"]
            }
        },
        {
            "name": "bus_send_frame",
            "description": "Inject a raw CAN / CAN-FD frame onto a Live CAN bus (protected by Safe Mode if real hardware is mapped).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bus_id": { "type": "string" },
                    "id": { "type": "integer" },
                    "data": { "type": "array", "items": { "type": "integer" } },
                    "is_fd": { "type": "boolean" }
                },
                "required": ["bus_id", "id", "data"]
            }
        },
        {
            "name": "bus_send_signal",
            "description": "Encode DBC signals into a CAN frame and transmit onto a Live CAN bus.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bus_id": { "type": "string" },
                    "message": { "type": "string" },
                    "signals": { "type": "object" }
                },
                "required": ["bus_id", "message", "signals"]
            }
        },
        {
            "name": "trace_query",
            "description": "Query recent CAN Trace frames with DBC decoded signal values.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bus_id": { "type": "string" },
                    "id_hex": { "type": "string" },
                    "text": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "scope_get_stats",
            "description": "Get min/max/avg/last statistics of a signal recorded by the Oscilloscope buffer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "signal_key": { "type": "string", "description": "e.g. bus_pt::BMS_Status.PackSOC or sysvar::Vehicle::Ignition" },
                    "last_sec": { "type": "number" }
                },
                "required": ["signal_key"]
            }
        },
        {
            "name": "replay_control",
            "description": "Control an Isolated Log Replay module (play, pause, stop, seek_sec, set_speed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["play", "pause", "stop", "seek_sec", "set_speed"] },
                    "value": { "type": "number" }
                },
                "required": ["node_id", "action"]
            }
        },
        {
            "name": "automation_list_cases",
            "description": "Discover and list all TestGroups and TestCases defined in an Automation Test Module's master Python script.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "ID of the automation_script node" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "automation_run",
            "description": "Run a Python Automation Test Module (all enabled cases or specific case_ids) and wait for structured per-case verdicts and runtimes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "ID of the automation_script node" },
                    "case_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of specific testcase IDs to execute in suite order. If omitted, runs all enabled testcases."
                    },
                    "stop_on_fail": {
                        "type": "boolean",
                        "description": "Optional override: halt remaining testcases on first failure."
                    }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "automation_export_report",
            "description": "Export the latest test run snapshot of an Automation Test Module to an industrial-style HTML report, JSON snapshot, or JUnit XML file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "ID of the automation_script node" },
                    "format": {
                        "type": "string",
                        "enum": ["html", "json", "junit_xml"],
                        "description": "Report output format (default: html)"
                    },
                    "output_path": {
                        "type": "string",
                        "description": "Optional output file path. If omitted, saves inside the module's configured reports directory."
                    }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_get_status",
            "description": "Get XCP Master session status (connection state, A2L/HEX info, Seed&Key DLL arch, real-time XCP bus load, HEX vs ECU consistency/diff list, calibration lock state, MDF4 recording status).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Optional XCP Master node_id; if omitted returns all XCP sessions." }
                }
            }
        },
        {
            "name": "xcp_configure",
            "description": "Configure an XCP Master node: load A2L, HEX, Seed&Key DLL (x64 or x86), and/or override XCP protocol parameters (CAN IDs, CAN-FD, CTO/DTO, byte order, DAQ/polling, compare mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "a2l_path": { "type": "string" },
                    "hex_path": { "type": "string" },
                    "seed_key_dll_path": { "type": "string" },
                    "protocol": { "type": "object", "description": "Partial XcpProtocolConfig overrides" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_search_symbols",
            "description": "Search A2L measurements and characteristics by substring/type/group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "query": { "type": "string" },
                    "kind": { "type": "string", "enum": ["all", "measurement", "characteristic"] },
                    "group": { "type": "string" },
                    "offset": { "type": "integer" },
                    "limit": { "type": "integer" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_connect",
            "description": "Connect, disconnect, unlock Seed&Key, or switch WP/RP page on an XCP Master node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["connect", "disconnect", "unlock", "switch_page"] },
                    "resource": { "type": "integer", "description": "Resource mask for unlock (1=CAL_PAG, 4=DAQ)" },
                    "page": { "type": "string", "enum": ["wp", "rp"] }
                },
                "required": ["node_id", "action"]
            }
        },
        {
            "name": "xcp_daq_control",
            "description": "Start or stop XCP DAQ/Polling acquisition for panel measurements (or explicit symbol list).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["start", "stop"] },
                    "symbols": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["node_id", "action"]
            }
        },
        {
            "name": "xcp_read_measurement",
            "description": "Read live physical/raw/enum values of one or more XCP measurements (or on-demand upload if not running DAQ).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "symbols": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_read_characteristic",
            "description": "Read a calibration characteristic (VALUE, VAL_BLK, CURVE, MAP, ASCII) from ECU or Working/Reference HEX.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "symbol": { "type": "string" }
                },
                "required": ["node_id", "symbol"]
            }
        },
        {
            "name": "xcp_write_characteristic",
            "description": "Online calibrate a characteristic (VALUE scalar, VAL_BLK array, CURVE, MAP, ASCII). Enforces HEX/ECU consistency lock and Safe Mode on real HW.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "symbol": { "type": "string" },
                    "value": { "description": "Scalar number OR structured CharacteristicValue JSON ({kind:'scalar'|'array'|'curve'|'map'|'ascii', ...})" }
                },
                "required": ["node_id", "symbol", "value"]
            }
        },
        {
            "name": "xcp_check_consistency",
            "description": "Compare Working Page HEX calibration data against live ECU memory; locks calibration if any diff is found.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "mode": { "type": "string", "enum": ["panel_vars", "full_segment", "hybrid"] }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_sync_calibration",
            "description": "Synchronize calibration data between HEX and ECU ('hex_to_ecu' or 'ecu_to_panel') to unlock calibration, or 'save_hex' to export modified Working Page HEX.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "direction": { "type": "string", "enum": ["hex_to_ecu", "ecu_to_panel", "save_hex"] },
                    "output_path": { "type": "string", "description": "Required for save_hex" }
                },
                "required": ["node_id", "direction"]
            }
        },
        {
            "name": "xcp_raw_cto",
            "description": "Send raw XCP Master CTO command bytes and return the ECU slave response bytes and RTT (ms) for low-level debugging.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "bytes": { "type": "array", "items": { "type": "integer" } }
                },
                "required": ["node_id", "bytes"]
            }
        },
        {
            "name": "xcp_recording_control",
            "description": "Start or stop XCP MDF4 (.mf4) measurement recording.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["start", "stop"] },
                    "output_path": { "type": "string" },
                    "symbols": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["node_id", "action"]
            }
        },
        {
            "name": "xcp_panel_get",
            "description": "Inspect the XCP Experiment Panel layout (Measure, Calibration, and YT Oscilloscope sub-windows and their signals).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_panel_edit",
            "description": "Edit the XCP Experiment Panel: add/update/delete Measure, Calibration, or YT Oscilloscope sub-windows, add/remove variables in windows, or auto-optimize all window sizes and layout. Immediately updates open UI windows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["add_window", "update_window", "remove_window", "add_item", "update_item", "remove_item", "auto_layout", "replace_panel"] },
                    "window_id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["measure", "calibration", "oscilloscope"] },
                    "title": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "w": { "type": "number" },
                    "h": { "type": "number" },
                    "minimized": { "type": "boolean" },
                    "symbol": { "type": "string" },
                    "symbols": { "type": "array", "items": { "type": "string" } },
                    "acq_mode": { "type": "string", "enum": ["auto", "daq", "polling"] },
                    "event_channel": { "type": "integer" },
                    "prescaler": { "type": "integer" },
                    "polling_period_ms": { "type": "integer" },
                    "show_slider": { "type": "boolean" },
                    "panel": { "type": "object", "description": "Full XcpExperimentPanelConfig when action is replace_panel" }
                },
                "required": ["node_id", "action"]
            }
        },
        {
            "name": "xcp_sysvar_bind",
            "description": "Create a global System Variable linked to an XCP measurement (read-only live sync) or characteristic (bidirectional calibration sync).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "symbol": { "type": "string" },
                    "symbol_kind": { "type": "string", "enum": ["measurement", "characteristic"] },
                    "sysvar_name": { "type": "string", "description": "Optional custom SysVar name; defaults to 'XCP::<NodeName>::<Symbol>'" },
                    "group": { "type": "string", "description": "Optional group; defaults to 'XCP/<NodeName>'" }
                },
                "required": ["node_id", "symbol"]
            }
        },
        {
            "name": "xcp_sysvar_unbind",
            "description": "Delete an existing XCP-created global System Variable and remove its XCP binding.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "symbol": { "type": "string" },
                    "sysvar_name": { "type": "string" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_sysvar_list",
            "description": "List all global System Variables bound to an XCP Master node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" }
                },
                "required": ["node_id"]
            }
        },
        {
            "name": "xcp_config_export",
            "description": "Export XCP variable list, Experiment Panel layout, protocol settings, and SysVar bindings to a JSON file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "output_path": { "type": "string" }
                },
                "required": ["node_id", "output_path"]
            }
        },
        {
            "name": "xcp_config_import",
            "description": "Import XCP variable & panel configuration from a JSON/YAML file (mode: 'replace' or 'merge').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "input_path": { "type": "string" },
                    "mode": { "type": "string", "enum": ["replace", "merge"] }
                },
                "required": ["node_id", "input_path"]
            }
        },
        {
            "name": "rt_status",
            "description": "Get the Phase 1-3 Real-Time Engine (canx-rt) status snapshot: OS timer thread status, CyclicTx + E2E tasks, TriggerEngine rules, Cycle/Latency TimingMonitors, Rhai nodes, and ISO-TP sessions.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "rt_cyclic_control",
            "description": "Control real-time CyclicTx + E2E frame transmission tasks and fault injection (protected by Safe Mode on real hardware buses).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["start", "update", "inject_fault", "pause", "resume", "stop", "cleanup_owner"]
                    },
                    "task_id": { "type": "string" },
                    "owner_id": { "type": "string", "description": "Lifecycle owner tag (defaults to 'mcp')" },
                    "bus_id": { "type": "string" },
                    "can_id": { "type": "integer" },
                    "is_extended": { "type": "boolean" },
                    "is_fd": { "type": "boolean" },
                    "brs": { "type": "boolean" },
                    "period_us": { "type": "integer" },
                    "period_ms": { "type": "number" },
                    "data": { "type": "array", "items": { "type": "integer" } },
                    "message": { "type": "string" },
                    "signals": { "type": "object" },
                    "payload": { "type": "object" },
                    "e2e": { "type": "object" },
                    "max_count": { "type": "integer" },
                    "fault": { "type": "object" },
                    "id": { "type": "string" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "rt_trigger_control",
            "description": "Add, remove, or inspect zero-IPC real-time TriggerEngine rules (protected by Safe Mode when action transmits on a real hardware bus).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "remove", "stats"] },
                    "trigger_id": { "type": "string" },
                    "owner_id": { "type": "string" },
                    "name": { "type": "string" },
                    "id": { "type": "string" },
                    "condition": { "type": "object" },
                    "trigger_action": { "type": "object" },
                    "rule": { "type": "object", "description": "Optional full TriggerRuleConfig object" },
                    "delay_us": { "type": "integer" },
                    "delay_ms": { "type": "number" },
                    "one_shot": { "type": "boolean" },
                    "cooldown_us": { "type": "integer" },
                    "enabled": { "type": "boolean" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "rt_monitor_control",
            "description": "Create, remove, or query hardware-timestamp CycleMonitor and LatencyMonitor instances.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add_cycle", "add_latency", "remove", "stats"] },
                    "monitor_id": { "type": "string" },
                    "owner_id": { "type": "string" },
                    "bus_id": { "type": "string" },
                    "can_id": { "type": "integer" },
                    "expected_period_us": { "type": "integer" },
                    "expected_period_ms": { "type": "number" },
                    "tolerance_pct": { "type": "number" },
                    "req_bus_id": { "type": "string" },
                    "req_id": { "type": "integer" },
                    "resp_bus_id": { "type": "string" },
                    "resp_id": { "type": "integer" },
                    "timeout_us": { "type": "integer" },
                    "timeout_ms": { "type": "number" },
                    "req_byte_filter": { "type": "object" },
                    "resp_byte_filter": { "type": "object" },
                    "id": { "type": "string" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "rt_isotp_transfer",
            "description": "Send or request/response a multi-frame ISO-TP (ISO 15765-2) PDU on a Live CAN/CAN-FD bus (protected by Safe Mode on real hardware buses).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["send", "request"] },
                    "owner_id": { "type": "string" },
                    "bus_id": { "type": "string" },
                    "tx_id": { "type": "integer" },
                    "rx_id": { "type": "integer" },
                    "data": { "type": "array", "items": { "type": "integer" } },
                    "timeout_ms": { "type": "integer" },
                    "is_extended": { "type": "boolean" },
                    "is_fd": { "type": "boolean" },
                    "brs": { "type": "boolean" },
                    "stmin_ms": { "type": "number" },
                    "bs": { "type": "integer" },
                    "padding_byte": { "type": "integer" },
                    "n_bs_timeout_ms": { "type": "integer" },
                    "n_cr_timeout_ms": { "type": "integer" }
                },
                "required": ["action", "bus_id", "tx_id", "rx_id", "data"]
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct MockBackend {
        unlocked: AtomicBool,
    }

    impl McpBackend for MockBackend {
        fn get_topology_json(&self) -> Value { json!({}) }
        fn get_dbc_summary(&self, _bus_id: Option<&str>) -> Value { json!({}) }
        fn reload_dbcs(&self, bus_id: Option<&str>) -> Result<Value, String> {
            Ok(json!({ "reloaded": true, "bus_id": bus_id }))
        }
        fn get_sysvars_json(&self) -> Value { json!([]) }
        fn set_sysvar(&self, name: &str, _value: Value) -> Result<Value, String> {
            if !self.is_safe_mode_unlocked() && name == "Real::Cal" {
                Err("MCP 锁已锁定（Safe Mode）：请先解锁 MCP 锁".into())
            } else {
                Ok(json!({ "name": name }))
            }
        }
        fn define_sysvar(&self, _args: Value) -> Result<Value, String> { Ok(json!({})) }
        fn remove_sysvar(&self, _name: &str) -> Result<Value, String> { Ok(json!({})) }
        fn add_topology_node(&self, _args: Value) -> Result<Value, String> { Ok(json!({})) }
        fn update_topology_node(&self, _args: Value) -> Result<Value, String> { Ok(json!({})) }
        fn delete_topology_node(&self, _node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }
        fn connect_topology_nodes(&self, _args: Value) -> Result<Value, String> { Ok(json!({})) }
        fn disconnect_topology_edge(&self, _args: Value) -> Result<Value, String> { Ok(json!({})) }
        fn control_measurement(&self, _action: &str) -> BoxFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }
        fn send_frame(&self, _bus_id: &str, _id: u32, _data: Vec<u8>, _is_fd: bool, allow_real_hw: bool) -> Result<Value, String> {
            if !allow_real_hw {
                Err("MCP 锁已锁定（Safe Mode）：请先解锁 MCP 锁".into())
            } else {
                Ok(json!({ "sent": true }))
            }
        }
        fn send_signal(&self, _bus_id: &str, _message: &str, _signals: Value, allow_real_hw: bool) -> Result<Value, String> {
            if !allow_real_hw {
                Err("MCP 锁已锁定（Safe Mode）：请先解锁 MCP 锁".into())
            } else {
                Ok(json!({ "sent": true }))
            }
        }
        fn query_trace(&self, _bus_id: Option<&str>, _id_hex: Option<&str>, _text: Option<&str>, _limit: usize) -> Value { json!({}) }
        fn get_scope_stats(&self, _signal_key: &str, _last_sec: Option<f64>) -> Value { json!({}) }
        fn control_replay(&self, _node_id: &str, _action: &str, _value: Option<f64>) -> Result<Value, String> { Ok(json!({})) }
        fn list_automation_cases(&self, _node_id: &str) -> BoxFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }
        fn run_automation(&self, _node_id: &str, _case_ids: Option<Vec<String>>, _stop_on_fail: Option<bool>) -> BoxFuture<'_, Result<Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }
        fn is_safe_mode_unlocked(&self) -> bool {
            self.unlocked.load(Ordering::Relaxed)
        }
        fn xcp_dispatch(&self, tool_name: &str, _args: Value, allow_real_hw: bool) -> BoxFuture<'_, Result<Value, String>> {
            let t = tool_name.to_string();
            Box::pin(async move {
                if !allow_real_hw && (t == "xcp_write_characteristic" || t == "xcp_raw_cto") {
                    Err("MCP 锁已锁定（Safe Mode）：请先解锁 MCP 锁".into())
                } else {
                    Ok(json!({ "ok": true }))
                }
            })
        }
        fn rt_get_status(&self) -> Value {
            json!({ "running": true, "cyclic_tasks": [] })
        }
        fn rt_dispatch(&self, tool_name: &str, _args: Value, allow_real_hw: bool) -> BoxFuture<'_, Result<Value, String>> {
            let t = tool_name.to_string();
            Box::pin(async move {
                if !allow_real_hw && (t == "rt_cyclic_control" || t == "rt_isotp_transfer") {
                    Err("MCP 锁已锁定（Safe Mode）：请先解锁 MCP 锁".into())
                } else {
                    Ok(json!({ "ok": true, "tool": t }))
                }
            })
        }
    }

    #[tokio::test]
    async fn test_mcp_tool_defs_dbc_reload_and_lock_is_error() {
        let defs = mcp_tool_definitions();
        let arr = defs.as_array().unwrap();
        assert!(arr.iter().any(|t| t["name"] == "dbc_reload"));
        for rt_name in [
            "rt_status",
            "rt_cyclic_control",
            "rt_trigger_control",
            "rt_monitor_control",
            "rt_isotp_transfer",
        ] {
            assert!(
                arr.iter().any(|t| t["name"] == rt_name),
                "missing MCP tool {}",
                rt_name
            );
        }

        let backend = MockBackend { unlocked: AtomicBool::new(false) };

        let rt_status_res = dispatch_tool_call(&backend, "rt_status", json!({})).await.unwrap();
        assert!(rt_status_res.get("isError").is_none());
        assert!(rt_status_res["content"][0]["text"].as_str().unwrap().contains("running"));

        let reload_res = dispatch_tool_call(&backend, "dbc_reload", json!({ "bus_id": "bus_1" })).await.unwrap();
        assert!(reload_res.get("isError").is_none());
        assert!(reload_res["content"][0]["text"].as_str().unwrap().contains("bus_1"));

        for (tool, args) in [
            ("bus_send_frame", json!({ "bus_id": "b", "id": 1, "data": [1] })),
            ("bus_send_signal", json!({ "bus_id": "b", "message": "M", "signals": {} })),
            ("sysvar_set", json!({ "name": "Real::Cal", "value": 1 })),
            ("xcp_write_characteristic", json!({ "node_id": "x", "symbol": "s", "value": 1 })),
            ("xcp_raw_cto", json!({ "node_id": "x", "bytes": [253] })),
            ("rt_cyclic_control", json!({ "action": "start", "bus_id": "b", "can_id": 1, "data": [1] })),
            ("rt_isotp_transfer", json!({ "action": "send", "bus_id": "b", "tx_id": 0x7E0, "rx_id": 0x7E8, "data": [1] })),
        ] {
            let res = dispatch_tool_call(&backend, tool, args).await.unwrap();
            assert_eq!(res["isError"], json!(true), "expected isError=true for locked {}", tool);
            assert!(res["content"][0]["text"].as_str().unwrap().contains("解锁 MCP 锁"));
        }

        backend.unlocked.store(true, Ordering::Relaxed);
        let ok_res = dispatch_tool_call(&backend, "bus_send_frame", json!({ "bus_id": "b", "id": 1, "data": [1] })).await.unwrap();
        assert!(ok_res.get("isError").is_none());
        let ok_rt = dispatch_tool_call(&backend, "rt_cyclic_control", json!({ "action": "start" })).await.unwrap();
        assert!(ok_rt.get("isError").is_none());
    }
}
