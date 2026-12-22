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
    fn get_sysvars_json(&self) -> Value;
    fn set_sysvar(&self, name: &str, value: Value) -> Result<Value, String>;
    fn define_sysvar(&self, args: Value) -> Result<Value, String>;
    fn remove_sysvar(&self, name: &str) -> Result<Value, String>;
    fn add_topology_node(&self, args: Value) -> Result<Value, String>;
    fn update_topology_node(&self, args: Value) -> Result<Value, String>;
    fn delete_topology_node(&self, node_id: &str) -> Result<Value, String>;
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
    fn is_safe_mode_unlocked(&self) -> bool;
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
                }
            ]
        })),
        "resources/read" => {
            let uri = req.params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            let content = match uri {
                "canx://project/topology" => backend.get_topology_json(),
                "canx://project/dbc" => backend.get_dbc_summary(None),
                "canx://runtime/sysvars" => backend.get_sysvars_json(),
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
            backend.delete_topology_node(node_id)
        }
        "topology_connect" => backend.connect_topology_nodes(args),
        "topology_disconnect" => backend.disconnect_topology_edge(args),
        "dbc_inspect" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str());
            Ok(backend.get_dbc_summary(bus_id))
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
                        "enum": ["ecu_node", "automation_script", "custom_module", "can_bus", "can_channel", "trace", "oscilloscope", "log_replay"]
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
        }
    ])
}
