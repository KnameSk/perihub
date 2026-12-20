use serde_json::{Value, json};

use crate::backend::{DeviceBackend, SetDpiRequest};
use crate::{SERVER_NAME, SERVER_VERSION};

/// The MCP protocol versions the server can speak, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
const DPI_MIN: u64 = 100;
const DPI_MAX: u64 = 26_000;

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_status",
            "description": "Get the current backend state: the active profile name, DPI, connection kind, and (for the Corsair Ironclaw) software-mode verification state: sync_state, mode_loss_count, observed mode/DPI, last readback and reapply errors.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "get_battery",
            "description": "Read the battery percentage and charging state of the mouse MonoHub controls. `refresh` bypasses the cached reading.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "refresh": {
                        "type": "boolean",
                        "description": "If true, read the device now instead of using MonoHub's cached battery value."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_active_profile",
            "description": "Get the mouse's active profile, its DPI information, and (when the backend maintains one) its software-mode sync state.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "switch_profile",
            "description": "Switch the mouse to another profile and read the active profile back to verify it. A profile switch changes RAM only, not the mouse's memory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "profile": {
                        "type": "string",
                        "description": "Profile id from list_profiles, for example \"2\" for a Logitech onboard profile."
                    }
                },
                "required": ["profile"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_dpi",
            "description": "Get the current DPI, active DPI level index, and the DPI levels of the active profile.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "set_dpi",
            "description": "Change DPI. Without `persist`, it previews the value on the active profile in RAM. With `persist` and no profile, it prefers an enabled inactive profile, backs up the old value, writes the profile's default DPI level, and reads it back; on a read-back mismatch the backup is restored.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dpi": {
                        "type": "integer",
                        "minimum": DPI_MIN,
                        "maximum": DPI_MAX,
                        "description": "DPI from 100 to 26000. The device's own DPI range is checked by the backend."
                    },
                    "profile": {
                        "type": "string",
                        "description": "Target profile id from list_profiles. For a RAM preview it must be the active profile."
                    },
                    "persist": {
                        "type": "boolean",
                        "description": "If true, write the profile's default DPI level to memory (active profiles are avoided when no profile is given). False previews the active profile in RAM."
                    }
                },
                "required": ["dpi"],
                "additionalProperties": false
            }
        },
        {
            "name": "list_profiles",
            "description": "List the mouse's profiles with their ids, enabled state and DPI levels.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }
    ])
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn jsonrpc_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

fn tool_result(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

fn error_result(message: impl Into<String>) -> Value {
    tool_result(json!({ "error": message.into() }), true)
}

fn string_arg(args: &Value, name: &str) -> Result<String, String> {
    match args.get(name) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Number(n)) => Ok(n.to_string()),
        Some(_) => Err(format!("parameter '{name}' must be a string")),
        None => Err(format!("missing required parameter '{name}'")),
    }
}

fn optional_string_arg(args: &Value, name: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Number(n)) => Ok(Some(n.to_string())),
        Some(Value::Null) | None => Ok(None),
        Some(_) => Err(format!("parameter '{name}' must be a string")),
    }
}

/// Processes one JSON-RPC message. Returns `None` for notifications (a message without an id).
pub fn handle_jsonrpc<B: DeviceBackend>(backend: &B, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = match message.get("method").and_then(Value::as_str) {
        Some(method) => method,
        None => return id.map(|id| jsonrpc_err(id, -32600, "Invalid Request: missing method")),
    };
    let id = id?;
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let requested =
                params.get("protocolVersion").and_then(Value::as_str).unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0]);
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                SUPPORTED_PROTOCOL_VERSIONS[0]
            };
            Some(jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION
                    }
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(jsonrpc_err(id, -32602, "Invalid params: missing tool 'name'"));
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            Some(jsonrpc_ok(id, dispatch_tool(backend, name, &args)))
        }
        other => Some(jsonrpc_err(id, -32601, format!("Method not found: {other}"))),
    }
}

fn dispatch_tool<B: DeviceBackend>(backend: &B, name: &str, args: &Value) -> Value {
    match name {
        "get_status" => match backend.get_status() {
            Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
            Err(error) => error_result(error),
        },
        "get_battery" => {
            let refresh = args.get("refresh").and_then(Value::as_bool).unwrap_or(false);
            match backend.get_battery(refresh) {
                Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
                Err(error) => error_result(error),
            }
        }
        "get_active_profile" => match backend.get_active_profile() {
            Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
            Err(error) => error_result(error),
        },
        "list_profiles" => match backend.list_profiles() {
            Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
            Err(error) => error_result(error),
        },
        "switch_profile" => {
            let profile = match string_arg(args, "profile") {
                Ok(profile) => profile,
                Err(error) => return error_result(error),
            };
            match backend.switch_profile(&profile) {
                Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
                Err(error) => error_result(error),
            }
        }
        "get_dpi" => match backend.get_dpi() {
            Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
            Err(error) => error_result(error),
        },
        "set_dpi" => {
            let dpi = match args.get("dpi").and_then(Value::as_u64) {
                Some(dpi) if (DPI_MIN..=DPI_MAX).contains(&dpi) => dpi as u16,
                Some(dpi) => {
                    return error_result(format!("DPI {dpi} is outside the valid range ({DPI_MIN}..={DPI_MAX})"));
                }
                None => return error_result("missing required integer parameter 'dpi'"),
            };
            let profile = match optional_string_arg(args, "profile") {
                Ok(profile) => profile,
                Err(error) => return error_result(error),
            };
            let persist = args.get("persist").and_then(Value::as_bool).unwrap_or(false);
            match backend.set_dpi(SetDpiRequest { dpi, profile, persist }) {
                Ok(value) => tool_result(serde_json::to_value(value).unwrap_or(Value::Null), false),
                Err(error) => error_result(error),
            }
        }
        other => error_result(format!("unknown tool '{other}'")),
    }
}
