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
    fn run_automation(&self, node_id: &str) -> BoxFuture<'_, Result<Value, String>>;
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
        "dbc_inspect" => {
            let bus_id = args.get("bus_id").and_then(|v| v.as_str());
            Ok(backend.get_dbc_summary(bus_id))
        }
        "sysvar_list" => Ok(backend.get_sysvars_json()),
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
        "automation_run" => {
            let node_id = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
            backend.run_automation(node_id).await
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
            "description": "Get the full CanX visual topology (CAN Channels, Live/Replay CAN Buses, ECU Scripts, Automation Scripts, Trace, Scope, LogReplay).",
            "inputSchema": { "type": "object", "properties": {} }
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
            "description": "List all global System Variables (SysVars) and their live values.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "sysvar_set",
            "description": "Update a global System Variable value (notifies Python nodes, Scope, and UI).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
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
            "name": "automation_run",
            "description": "Run a Python automation test script node and wait for structured result.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" }
                },
                "required": ["node_id"]
            }
        }
    ])
}
