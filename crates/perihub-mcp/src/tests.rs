use std::io::Cursor;
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::fake::FakeDevice;
use crate::protocol::handle_jsonrpc;
use crate::transport::{serve_http, serve_streams};

fn call(device: &FakeDevice, name: &str, arguments: Value) -> (Value, bool) {
    let message = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    });
    let response = handle_jsonrpc(device, &message).expect("a response to a request");
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().expect("text content");
    (serde_json::from_str(text).expect("JSON payload"), result["isError"] == true)
}

#[test]
fn initialize_negotiates_a_supported_version_and_reports_tools() {
    let device = FakeDevice::new();
    let message = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2024-11-05" }
    });
    let response = handle_jsonrpc(&device, &message).unwrap();
    assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(response["result"]["serverInfo"]["name"], "MonoHub");
    let message = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list"
    });
    let response = handle_jsonrpc(&device, &message).unwrap();
    let names: Vec<&str> =
        response["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "get_status",
            "get_battery",
            "get_active_profile",
            "switch_profile",
            "get_dpi",
            "set_dpi",
            "list_profiles"
        ]
    );
}

#[test]
fn get_status_reports_the_active_profile_and_the_sync_state() {
    let device = FakeDevice::new();
    let (status, error) = call(&device, "get_status", json!({}));
    assert!(!error);
    assert_eq!(status["backend"], "fake");
    assert_eq!(status["active_profile"], "normal");
    assert_eq!(status["sync_state"], "verified");
    assert_eq!(status["mode_loss_count"], 0);
    assert_eq!(status["applied_verified"], true);
    assert_eq!(status["current_dpi"], 800);
}

#[test]
fn notifications_get_no_response() {
    let device = FakeDevice::new();
    let message = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert!(handle_jsonrpc(&device, &message).is_none());
}

#[test]
fn battery_reads_return_the_device_value_and_the_cache_flag() {
    let device = FakeDevice::new();
    let (cached, error) = call(&device, "get_battery", json!({}));
    assert!(!error);
    assert_eq!(cached["percent"], 80);
    assert_eq!(cached["from_cache"], true);
    let (fresh, error) = call(&device, "get_battery", json!({ "refresh": true }));
    assert!(!error);
    assert_eq!(fresh["from_cache"], false);
}

#[test]
fn active_profile_list_and_switch_round_trip() {
    let device = FakeDevice::new();
    let (active, error) = call(&device, "get_active_profile", json!({}));
    assert!(!error);
    assert_eq!(active["profile"]["id"], "normal");
    assert_eq!(active["current_dpi"], 800);
    assert_eq!(active["sync_state"], "verified");

    let (profiles, error) = call(&device, "list_profiles", json!({}));
    assert!(!error);
    assert_eq!(profiles["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(profiles["profiles"][1]["id"], "lol");

    let (switched, error) = call(&device, "switch_profile", json!({ "profile": "lol" }));
    assert!(!error);
    assert_eq!(switched["from_profile"], "normal");
    assert_eq!(switched["to_profile"], "lol");
    assert_eq!(switched["verified"], true);
    assert_eq!(device.active(), "lol");
    let (active, _) = call(&device, "get_active_profile", json!({}));
    assert_eq!(active["profile"]["id"], "lol");
}

#[test]
fn set_dpi_without_persist_previews_the_active_profile_and_keeps_a_backup() {
    let device = FakeDevice::new();
    let (result, error) = call(&device, "set_dpi", json!({ "dpi": 1600 }));
    assert!(!error);
    assert_eq!(result["persisted"], false);
    assert_eq!(result["scope"], "active_profile_preview");
    assert_eq!(result["profile"], "normal");
    assert_eq!(result["previous_dpi"], 800);
    assert_eq!(result["dpi"], 1600);
    assert_eq!(result["backup"], "active dpi 800");
    assert_eq!(result["active_profile_untouched"], false);
    let (dpi, _) = call(&device, "get_dpi", json!({}));
    assert_eq!(dpi["current_dpi"], 1600);
    // A preview of another profile is refused: only an active profile can be previewed.
    let (_, error) = call(&device, "set_dpi", json!({ "dpi": 1600, "profile": "lol" }));
    assert!(error);
}

#[test]
fn a_persistent_dpi_write_prefers_an_inactive_profile_and_backs_up_before_writing() {
    let device = FakeDevice::new();
    let (result, error) = call(&device, "set_dpi", json!({ "dpi": 1600, "persist": true }));
    assert!(!error);
    assert_eq!(result["profile"], "lol", "the inactive profile is preferred");
    assert_eq!(result["persisted"], true);
    assert_eq!(result["active_profile"], "normal");
    assert_eq!(result["active_profile_untouched"], true);
    assert!(result["backup"].as_str().unwrap().contains("\"dpi\":800"));
    assert_eq!(device.active(), "normal");
    assert_eq!(device.profile_dpi("lol"), Some(1600));
    assert_eq!(device.profile_dpi("normal"), Some(800));
}

#[test]
fn a_readback_mismatch_restores_the_backup_and_reports_the_failure() {
    let device = FakeDevice::new();
    device.fail_next_readback();
    let (payload, error) = call(&device, "set_dpi", json!({ "dpi": 1600, "profile": "lol", "persist": true }));
    assert!(error);
    assert!(payload["error"].as_str().unwrap().contains("restored"));
    assert_eq!(device.profile_dpi("lol"), Some(800));
    assert_eq!(device.active(), "normal");
}

#[test]
fn invalid_dpi_and_unknown_tools_are_tool_errors_not_panics() {
    let device = FakeDevice::new();
    let (payload, error) = call(&device, "set_dpi", json!({ "dpi": 50 }));
    assert!(error);
    assert!(payload["error"].as_str().unwrap().contains("outside the valid range"));
    let (payload, error) = call(&device, "no_such_tool", json!({}));
    assert!(error);
    assert!(payload["error"].as_str().unwrap().contains("unknown tool"));
    let (payload, error) = call(&device, "switch_profile", json!({}));
    assert!(error);
    assert!(payload["error"].as_str().unwrap().contains("profile"));
}

#[test]
fn the_stdio_loop_answers_lines_and_ignores_notifications() {
    let device = FakeDevice::new();
    let input = format!(
        "{}\n{}\n",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    );
    let mut output = Vec::new();
    serve_streams(&device, Cursor::new(input), &mut output).unwrap();
    let output = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), 1, "a notification gets no response: {output}");
    let response: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(response["id"], 1);
    assert_eq!(response["result"], json!({}));
}

fn http_request(stream: &mut TcpStream, request: &str) -> String {
    use std::io::{Read, Write};
    stream.write_all(request.as_bytes()).unwrap();
    stream.flush().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    String::from_utf8(response).unwrap()
}

fn http_body(response: &str) -> &str {
    response.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("")
}

#[test]
fn the_loopback_http_server_answers_health_and_mcp_calls() {
    let device = FakeDevice::new();
    let mut server = serve_http(device, "127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = server.local_addr();
    let mut stream = TcpStream::connect(addr).unwrap();
    let health = http_request(&mut stream, "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
    let body: Value = serde_json::from_str(http_body(&health)).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["server"], "MonoHub");
    assert_eq!(body["status"]["active_profile"], "normal");
    assert_eq!(body["status"]["sync_state"], "verified");
    assert_eq!(body["status"]["mode_loss_count"], 0);

    let message = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": { "name": "get_battery", "arguments": { "refresh": true } }
    });
    let body = message.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = TcpStream::connect(addr).unwrap();
    let response = http_request(&mut stream, &request);
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    let rpc: Value = serde_json::from_str(http_body(&response)).unwrap();
    assert_eq!(rpc["id"], 7);
    let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
    let payload: Value = serde_json::from_str(text).unwrap();
    assert_eq!(payload["percent"], 80);
    assert_eq!(payload["from_cache"], false);
    server.shutdown();
}

#[test]
fn the_http_server_refuses_a_non_loopback_bind_address() {
    let result = serve_http(FakeDevice::new(), "0.0.0.0:0".parse().unwrap());
    assert!(result.is_err());
}

#[test]
fn the_server_keeps_listening_after_its_handle_is_dropped() {
    // MonoHub's setup logs the listening address and lets the returned handle go. The accept
    // loop and its listener must live for the rest of the process, not stop with the handle.
    let addr = {
        let server = serve_http(FakeDevice::new(), "127.0.0.1:17677".parse().unwrap()).unwrap();
        assert_eq!(server.local_addr().to_string(), "127.0.0.1:17677");
        let addr = server.local_addr();
        drop(server);
        addr
    };
    // Leave time for an accept loop that stops on drop (the old behaviour) to finish.
    thread::sleep(Duration::from_millis(200));

    let mut stream = TcpStream::connect(addr).expect("the MCP server stopped after its handle was dropped");
    let health = http_request(&mut stream, "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
    let body: Value = serde_json::from_str(http_body(&health)).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["server"], "MonoHub");

    let message = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2024-11-05" }
    });
    let body = message.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = TcpStream::connect(addr).expect("the MCP server stopped after its handle was dropped");
    let response = http_request(&mut stream, &request);
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    let rpc: Value = serde_json::from_str(http_body(&response)).unwrap();
    assert_eq!(rpc["result"]["serverInfo"]["name"], "MonoHub");
}
