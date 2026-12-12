use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

fn run_mcp(input: &str) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_renkin-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("renkin-mcp must spawn");
    child
        .stdin
        .take()
        .expect("stdin must be available")
        .write_all(input.as_bytes())
        .expect("request input must be written");
    let output = child.wait_with_output().expect("server must exit");
    assert!(
        output.status.success(),
        "server failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("stdout must be UTF-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("each response must be JSON"))
        .collect()
}

fn run_legacy(input: &str) -> Vec<Value> {
    let session = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"test\",\"version\":\"1\"}}}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}}\n{input}"
    );
    let mut responses = run_mcp(&session);
    assert_eq!(responses[0]["id"], 0);
    assert_eq!(responses[0]["result"]["protocolVersion"], "2024-11-05");
    responses.remove(0);
    responses
}

#[test]
fn invalid_json_rpc_envelope_is_rejected_before_dispatch_and_next_frame_survives() {
    let responses = run_legacy(
        "{\"id\":1,\"method\":\"tools/list\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n",
    );
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["error"]["code"], -32600);
    assert_eq!(responses[0]["id"], Value::Null);
    assert_eq!(responses[1]["id"], 2);
    assert!(responses[1]["result"]["tools"].is_array());
}

#[test]
fn ordinary_notification_emits_no_response_and_does_not_break_session() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"method\":\"tools/list\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n",
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["id"], 1);
    assert!(responses[0]["result"]["tools"].is_array());
}

#[test]
fn unknown_tool_argument_is_rejected_before_search() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"deph\":2}}}\n",
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["isError"], true);
    assert!(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .expect("error text")
            .contains("unknown argument")
    );
}

#[test]
fn overflowing_search_budget_is_rejected_before_search() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"depth\":18446744073709551615}}}\n",
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["result"]["isError"], true);
    assert!(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .expect("error text")
            .contains("resource_exhausted")
    );
}

#[test]
fn overflowing_route_count_cannot_wrap_into_a_small_request() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"max_routes\":18446744073709551615}}}\n",
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["result"]["isError"], true);
    assert!(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .expect("error text")
            .contains("resource_exhausted")
    );
}

#[test]
fn malformed_element_filters_are_rejected_before_search() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"avoid_elements\":\"C,,N\"}}}\n",
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["result"]["isError"], true);
    let text = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("error text");
    assert!(text.contains("invalid_input"));
    assert!(text.contains("avoid_elements"));
}

#[test]
fn standard_search_accepts_a_cooperative_timeout() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"timeout_secs\":1}}}\n",
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["result"]["isError"], Value::Null);
    let text = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("result text");
    assert!(text.contains("Target: CCO"));
}

#[test]
fn repeated_rejections_do_not_poison_a_following_request() {
    let responses = run_legacy(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"deph\":2}}}\n\
         {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"find_routes\",\"arguments\":{\"smiles\":\"CCO\",\"depth\":18446744073709551615}}}\n\
         {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\"}\n",
    );
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["isError"], true);
    assert_eq!(responses[1]["id"], 2);
    assert_eq!(responses[1]["result"]["isError"], true);
    assert_eq!(responses[2]["id"], 3);
    assert!(responses[2]["result"]["tools"].is_array());

    let first_error = responses[0]["result"]["content"][0]["text"]
        .as_str()
        .expect("first error text");
    assert!(!first_error.contains("CCO"));
}

#[test]
fn malformed_json_does_not_echo_input_and_next_frame_survives() {
    let secret_like_input = "malformed-secret-smiles-CCN-token";
    let responses = run_legacy(&format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{{\"note\":\"{secret_like_input}}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}}\n"
    ));
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[0]["id"], Value::Null);
    assert_eq!(responses[1]["id"], 2);
    assert!(responses[1]["result"]["tools"].is_array());

    let serialized_error = responses[0].to_string();
    assert!(!serialized_error.contains(secret_like_input));
}

#[test]
fn version_flag_prints_version_and_exits_without_reading_stdin() {
    let output = Command::new(env!("CARGO_BIN_EXE_renkin-mcp"))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .expect("renkin-mcp --version must run");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with(&format!("renkin-mcp {}\n", env!("CARGO_PKG_VERSION"))));
    assert!(stdout.contains("2024-11-05"));
    assert!(stdout.contains("2026-07-28"));
}

#[test]
fn unknown_argument_fails_fast_with_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_renkin-mcp"))
        .arg("--bogus")
        .stdin(Stdio::null())
        .output()
        .expect("renkin-mcp must run");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn newer_initialize_revision_is_echoed_and_ping_works_over_stdio() {
    let responses = run_mcp(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1\"}}}\n\
         {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n\
         {\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/list\"}\n",
    );
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"], serde_json::json!({}));
    assert_eq!(responses[1]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(responses[2]["result"], serde_json::json!({}));
    assert!(responses[3]["result"]["tools"].is_array());
}

/// Extracts the JSONL block that follows `<!-- mcp-session: <name> -->` in
/// the MCP guide, so the documented sessions are executed verbatim.
fn guide_session(name: &str) -> String {
    let guide = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/guides/mcp.md"))
        .expect("MCP guide must be readable");
    let marker = format!("<!-- mcp-session: {name} -->");
    let after = &guide[guide.find(&marker).expect("session marker must exist") + marker.len()..];
    let body = &after[after.find("```jsonl\n").expect("jsonl fence") + "```jsonl\n".len()..];
    body[..body.find("```").expect("closing fence")].to_string()
}

fn assert_session_lists_and_calls(responses: &[Value]) {
    let tools = responses
        .iter()
        .find(|r| r["id"] == 2)
        .expect("tools/list response");
    assert!(
        tools["result"]["tools"]
            .as_array()
            .is_some_and(|t| t.iter().any(|t| t["name"] == "find_routes")),
        "{tools}"
    );
    let call = responses
        .iter()
        .find(|r| r["id"] == 3)
        .expect("tools/call response");
    assert!(call.get("error").is_none(), "{call}");
    assert_ne!(call["result"]["isError"], true, "{call}");
    let text = call["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Routes found:"), "{text}");
}

#[test]
fn guide_handshake_session_runs_verbatim() {
    let responses = run_mcp(&guide_session("handshake"));
    assert_eq!(
        responses.len(),
        3,
        "one response per request, none for the notification"
    );
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
    assert_session_lists_and_calls(&responses);
}

#[test]
fn guide_modern_session_runs_verbatim() {
    let responses = run_mcp(&guide_session("modern"));
    assert_eq!(responses.len(), 3);
    assert_eq!(
        responses[0]["result"]["supportedVersions"],
        serde_json::json!(["2026-07-28"])
    );
    assert_session_lists_and_calls(&responses);
}

/// Every revision the server claims to support must get from start-up
/// through `tools/list` to one successful `tools/call`.
#[test]
fn every_advertised_initialize_revision_lists_and_calls_a_tool() {
    for version in renkin::mcp::protocol::INITIALIZE_PROTOCOL_VERSIONS {
        let session = guide_session("handshake").replace("2025-11-25", version);
        let responses = run_mcp(&session);
        assert_eq!(responses[0]["result"]["protocolVersion"], *version);
        assert_session_lists_and_calls(&responses);
    }
}
