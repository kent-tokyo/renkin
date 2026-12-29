//! Process-level tests for `renkin-mcp`: spawns the actual built binary and
//! drives it over real stdin/stdout pipes, the same way a real MCP client
//! would. Unit tests inside `src/mcp/*` exercise the protocol logic
//! in-process; these exist because that logic is only actually a
//! stdio-transport guarantee (§11: one message per line, stdout carries
//! only JSON-RPC, stderr separation, clean EOF shutdown) if the real
//! binary honors it too.

use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

const LEGACY_INPUT: &str = include_str!("fixtures/mcp/2024-11-05/legacy_transcript_input.jsonl");
const LEGACY_GOLDEN_OUTPUT: &str =
    include_str!("fixtures/mcp/2024-11-05/legacy_transcript_output.jsonl");

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_renkin-mcp"));
    // Keep process-level protocol tests independent of optional, ignored
    // template bundles that may happen to exist in a developer checkout.
    // The binary's compiled-in stock and rules are the reproducible baseline.
    cmd.current_dir(std::env::temp_dir());
    cmd
}

/// Runs `input` through the binary and returns (stdout, stderr, exit success).
/// Closes stdin after writing so the read loop hits EOF and the process
/// exits on its own, rather than needing to be killed.
fn run(input: &str) -> (String, String, bool) {
    let mut child = bin()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn renkin-mcp");

    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .expect("failed to write to child stdin");
    // stdin is dropped (closed) here, signalling EOF to the child.

    let output = child
        .wait_with_output()
        .expect("failed to wait for renkin-mcp");
    (
        String::from_utf8(output.stdout).expect("stdout was not valid UTF-8"),
        String::from_utf8(output.stderr).expect("stderr was not valid UTF-8"),
        output.status.success(),
    )
}

fn lines_as_json(s: &str) -> Vec<Value> {
    s.lines()
        .map(|l| {
            serde_json::from_str(l).unwrap_or_else(|e| panic!("non-JSON stdout line {l:?}: {e}"))
        })
        .collect()
}

#[test]
fn legacy_transcript_stdout_matches_golden_fixture_structurally() {
    let (stdout, stderr, ok) = run(LEGACY_INPUT);
    assert!(ok, "process did not exit cleanly; stderr: {stderr}");
    assert!(
        stderr.is_empty(),
        "expected no stderr output, got: {stderr}"
    );

    let got = lines_as_json(&stdout);
    let want = lines_as_json(LEGACY_GOLDEN_OUTPUT);
    assert_eq!(got.len(), want.len(), "response count changed");
    for (i, (g, w)) in got.iter().zip(want.iter()).enumerate() {
        // Deliberately normalized, not a structural deviation: the golden
        // fixture was captured against the pre-refactor binary at v0.18.0;
        // every release since (v0.19.0/v0.20.0/v0.21.0) legitimately moves
        // `serverInfo.version` (initialize, response #1) forward. Comparing
        // it verbatim would make this test fail at every future release
        // for a reason unrelated to protocol structure.
        if i == 0 {
            let mut g2 = g.clone();
            let mut w2 = w.clone();
            g2["result"]["serverInfo"]["version"] = Value::Null;
            w2["result"]["serverInfo"]["version"] = Value::Null;
            assert_eq!(
                g2,
                w2,
                "response #{} (minus serverInfo.version) diverged from the legacy golden transcript",
                i + 1
            );
            continue;
        }
        // Documented additive post-capture tool changes (tools/list,
        // response #2). Dedicated parity tests cover these fields; remove
        // them here so the older fixture remains an oracle for the legacy
        // wire envelope and every unchanged field.
        if i == 1 {
            let mut g2 = g.clone();
            let mut w2 = w.clone();
            // `audit_route` was appended after the original seven tools
            // (additive; no existing tool moved). Drop exactly that entry and
            // require it to be the last one.
            let tools = g2["result"]["tools"].as_array_mut().unwrap();
            let last = tools.pop().expect("tools/list is not empty");
            assert_eq!(last["name"], "audit_route");
            for tool_index in [0, 4, 5] {
                g2["result"]["tools"][tool_index]["description"] = Value::Null;
                w2["result"]["tools"][tool_index]["description"] = Value::Null;
            }
            let find_properties = g2["result"]["tools"][0]["inputSchema"]["properties"]
                .as_object_mut()
                .expect("find_routes properties must be an object");
            for key in [
                "search_mode",
                "coverage_templates",
                "coverage_timeout_secs",
                "candidate_trace_limit",
                "timeout_secs",
                "beam_width",
                "max_expansions",
                "max_tree_size",
                "max_branching",
                "exclude_target_from_stock",
            ] {
                assert!(find_properties.remove(key).is_some(), "missing {key}");
            }
            // Issue #296 item 2: the deterministic search budgets and the
            // wall-clock budget are additive arguments on the planning
            // tools, post-capture like the ones above.
            let pareto_properties = g2["result"]["tools"][3]["inputSchema"]["properties"]
                .as_object_mut()
                .expect("find_pareto_routes properties must be an object");
            for key in [
                "timeout_secs",
                "beam_width",
                "max_expansions",
                "max_tree_size",
                "max_branching",
                "exclude_target_from_stock",
            ] {
                assert!(pareto_properties.remove(key).is_some(), "missing {key}");
            }
            let plan_properties = g2["result"]["tools"][4]["inputSchema"]["properties"]
                .as_object_mut()
                .expect("plan_with_constraints properties must be an object");
            for key in [
                "avoid_building_blocks",
                "require_building_blocks",
                "max_route_cost",
                "require_reaction_families",
                "avoid_reaction_families",
                "timeout_secs",
                "beam_width",
                "max_expansions",
                "max_tree_size",
                "max_branching",
                "exclude_target_from_stock",
            ] {
                assert!(plan_properties.remove(key).is_some(), "missing {key}");
            }
            // validate_route / explain_route accept a session `route_id` as
            // an alternative to `smiles` (MCP route selection, stage 3):
            // the schema gains `route_id`, and `required: ["smiles"]`
            // becomes `oneOf` over smiles / route_id. Undo exactly that.
            for tool_index in [1, 2] {
                g2["result"]["tools"][tool_index]["description"] = Value::Null;
                w2["result"]["tools"][tool_index]["description"] = Value::Null;
                let schema = &mut g2["result"]["tools"][tool_index]["inputSchema"];
                assert_eq!(
                    schema["oneOf"],
                    serde_json::json!([{"required": ["smiles"]}, {"required": ["route_id"]}])
                );
                let schema = schema.as_object_mut().unwrap();
                schema.remove("oneOf");
                schema.insert("required".into(), serde_json::json!(["smiles"]));
                let props = schema["properties"].as_object_mut().unwrap();
                assert!(props.remove("route_id").is_some(), "missing route_id");
                props["smiles"]["description"] = serde_json::json!("Target molecule SMILES");
            }
            assert_eq!(
                g2,
                w2,
                "response #{} (minus documented additive tool fields) diverged from the legacy golden transcript",
                i + 1
            );
            continue;
        }
        // Chemistry output legitimately evolves with the built-in stock and
        // rule set. Keep the captured requests as process-level smoke tests,
        // but compare their legacy result envelope rather than exact routes.
        if i == 2 || i == 3 {
            let mut g2 = g.clone();
            let mut w2 = w.clone();
            g2["result"]["content"][0]["text"] = Value::Null;
            w2["result"]["content"][0]["text"] = Value::Null;
            assert_eq!(
                g2,
                w2,
                "response #{} legacy result envelope diverged",
                i + 1
            );
            continue;
        }
        // v1 made unknown tools fail closed. The old fixture captured the
        // former accidental fallback to find_routes, so assert the corrected
        // contract directly instead of treating that unsafe behavior as ABI.
        if i == 5 {
            assert_eq!(g["result"]["isError"], true);
            assert!(
                g["result"]["content"][0]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("unknown tool"))
            );
            continue;
        }
        assert_eq!(
            g,
            w,
            "response #{} diverged from the legacy golden transcript",
            i + 1
        );
    }
}

#[test]
fn legacy_transcript_every_stdout_line_is_standalone_valid_json() {
    let (stdout, _stderr, _ok) = run(LEGACY_INPUT);
    assert!(!stdout.is_empty());
    for line in stdout.lines() {
        serde_json::from_str::<Value>(line)
            .unwrap_or_else(|e| panic!("line failed to parse as JSON: {line:?}: {e}"));
    }
}

#[test]
fn modern_transcript_discover_then_tools_list_then_tools_call() {
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":"d1","method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"test-client","version":"1.0.0"},"io.modelcontextprotocol/clientCapabilities":{}}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":"t1","method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":"c1","method":"tools/call","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.renkin/parentTaskId":"agent-1","io.renkin/model":"test-model"},"name":"find_routes","arguments":{"smiles":"CCO","depth":2,"max_routes":1}}}"#,
        "\n",
    );
    let (stdout, stderr, ok) = run(input);
    assert!(ok, "process did not exit cleanly; stderr: {stderr}");
    assert!(
        stderr.is_empty(),
        "expected no stderr output, got: {stderr}"
    );

    let resp = lines_as_json(&stdout);
    assert_eq!(resp.len(), 3);

    let discover = &resp[0];
    assert_eq!(discover["id"], "d1");
    assert_eq!(discover["result"]["resultType"], "complete");
    assert_eq!(
        discover["result"]["supportedVersions"],
        serde_json::json!(["2026-07-28"])
    );
    assert_eq!(
        discover["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "renkin"
    );

    let tools_list = &resp[1];
    assert_eq!(tools_list["id"], "t1");
    assert_eq!(tools_list["result"]["resultType"], "complete");
    assert!(tools_list["result"]["ttlMs"].as_u64().unwrap() > 0);
    assert_eq!(tools_list["result"]["cacheScope"], "public");
    assert!(tools_list["result"]["tools"].as_array().unwrap().len() >= 7);

    let tools_call = &resp[2];
    assert_eq!(tools_call["id"], "c1");
    assert_eq!(tools_call["result"]["resultType"], "complete");
    assert!(tools_call["result"]["content"].is_array());
    let receipt = &tools_call["result"]["_meta"]["io.renkin/auditReceipt"];
    assert_eq!(receipt["schemaVersion"], 1);
    assert_eq!(receipt["taskId"], "c1");
    assert_eq!(receipt["parentTaskId"], "agent-1");
    assert_eq!(receipt["model"], "test-model");
    assert_eq!(receipt["status"], "success");
    assert!(
        receipt["receiptId"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert!(!receipt.to_string().contains("CCO"));
}

#[test]
fn malformed_json_gets_a_parse_error_response_not_silence() {
    let (stdout, _stderr, ok) = run("{not json\n");
    assert!(ok);
    let resp = lines_as_json(&stdout);
    assert_eq!(resp.len(), 1);
    assert_eq!(resp[0]["error"]["code"], -32700);
    assert_eq!(resp[0]["id"], Value::Null);
}

#[test]
fn unknown_method_on_a_fresh_connection_is_method_not_found_and_does_not_pin() {
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"totally/unknown\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"c\",\"version\":\"1\"}}}\n",
    );
    let (stdout, _stderr, ok) = run(input);
    assert!(ok);
    let resp = lines_as_json(&stdout);
    assert_eq!(resp.len(), 2);
    assert_eq!(resp[0]["error"]["code"], -32601);
    // A still-Unpinned connection must accept a later `initialize`.
    assert_eq!(resp[1]["result"]["protocolVersion"], "2024-11-05");
}

#[test]
fn notifications_produce_no_output_at_all() {
    let input = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
    let (stdout, stderr, ok) = run(input);
    assert!(ok);
    assert!(stdout.is_empty());
    assert!(stderr.is_empty());
}

#[test]
fn clean_eof_shutdown_within_a_reasonable_time() {
    let start = std::time::Instant::now();
    let (_stdout, _stderr, ok) = run("");
    assert!(ok);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "process took too long to exit on EOF with no input"
    );
}

/// `audit_route` over the real stdio binary in the modern era: a real captured
/// AiZynthFinder export is audited inline, the result is structured, and the
/// original tools are still listed first and in their original order.
#[test]
fn modern_audit_route_audits_a_real_external_export_over_stdio() {
    let route = include_str!("fixtures/aizynthfinder/v4.4.1/single_trees.json");
    let meta = serde_json::json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let list =
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta": meta}});
    let call = serde_json::json!({
        "jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"_meta": meta, "name":"audit_route",
                  "arguments":{"route": route, "format":"aizynthfinder"}}
    });
    let (stdout, stderr, ok) = run(&format!("{list}\n{call}\n"));
    assert!(ok && stderr.is_empty(), "stderr: {stderr}");
    let resp = lines_as_json(&stdout);

    let names: Vec<&str> = resp[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 8);
    assert_eq!(names[0], "find_routes");
    assert_eq!(names[6], "diagnose_failure");
    assert_eq!(names[7], "audit_route");

    let result = &resp[1]["result"];
    assert_ne!(result["isError"], true, "{result}");
    let report = &result["structuredContent"];
    assert_eq!(report["summary"]["routes_total"], 3);
    // No stock was supplied, so nothing may come back as a pass.
    assert_eq!(report["summary"]["pass"], 0);
    assert_eq!(report["summary"]["partial"], 3);
}
