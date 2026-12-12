//! MCP route selection: an agent searches once, picks one route from the
//! structured result, and validates and explains *that* route by `route_id`
//! without the server searching again. This is the release scenario for the
//! MCP surface ("constrained search -> pick the 2nd route -> validate ->
//! explain"), run in-process (to count search-engine calls) and through the
//! real binary over stdio (to prove the wire contract).

use renkin::mcp::jsonrpc;
use renkin::mcp::protocol::McpServer;
use renkin::mcp::tools::search_calls_on_this_thread;
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

const TARGET: &str = "CC(=O)Oc1ccccc1C(=O)O";

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

fn call(server: &mut McpServer, id: i64, tool: &str, arguments: Value) -> Value {
    let line = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": tool, "arguments": arguments, "_meta": modern_meta()},
    })
    .to_string();
    let msg = jsonrpc::parse(&line).expect("valid request");
    let response = server.handle(&msg).expect("requests get a response");
    assert!(response.get("error").is_none(), "{response}");
    response["result"].clone()
}

fn structured(result: &Value) -> &Value {
    assert_ne!(result["isError"], true, "{result}");
    &result["structuredContent"]
}

fn step_sequence(route: &Value) -> Vec<(String, Vec<String>)> {
    route["steps"]
        .as_array()
        .expect("steps array")
        .iter()
        .map(|step| {
            (
                step["target"].as_str().unwrap().to_string(),
                serde_json::from_value(step["precursors"].clone()).unwrap(),
            )
        })
        .collect()
}

fn find_routes_outcome(server: &mut McpServer, arguments: Value) -> Value {
    structured(&call(server, 1, "find_routes", arguments)).clone()
}

#[test]
fn constrained_search_then_validate_and_explain_the_second_route_without_searching_again() {
    let mut server = McpServer::new();
    let before = search_calls_on_this_thread();

    let search = call(
        &mut server,
        1,
        "plan_with_constraints",
        json!({"smiles": TARGET, "max_steps": 2, "max_routes": 5}),
    );
    let search = structured(&search);
    assert_eq!(search["search"]["applied"]["constraints"]["max_steps"], 2);
    let routes = search["routes"].as_array().expect("routes");
    assert!(
        routes.len() >= 2,
        "need two routes to pick the second: {search}"
    );
    let chosen = &routes[1];
    let route_id = chosen["route_id"].as_str().expect("route_id");
    let route_hash = chosen["route_hash"].as_str().expect("route_hash");

    let validated = call(
        &mut server,
        2,
        "validate_route",
        json!({"route_id": route_id}),
    );
    let validated = structured(&validated);
    assert_eq!(validated["source"], "route_id");
    assert_eq!(validated["route"]["route_id"], route_id);
    assert_eq!(validated["route"]["route_hash"], route_hash);
    assert_eq!(step_sequence(&validated["route"]), step_sequence(chosen));
    // The verdict names what was checked and what was not.
    let performed: Vec<&str> = validated["checks_performed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for check in [
        "smiles_parse",
        "root_matches_target",
        "step_connectivity",
        "atom_balance",
        "starting_materials_in_stock",
    ] {
        assert!(performed.contains(&check), "{check} missing: {performed:?}");
    }
    assert!(
        validated["not_evaluated"]
            .as_array()
            .unwrap()
            .contains(&json!("forward_reaction_feasibility"))
    );

    let explained = call(
        &mut server,
        3,
        "explain_route",
        json!({"route_id": route_id}),
    );
    let explained = structured(&explained);
    assert_eq!(explained["source"], "route_id");
    let explained_route = &explained["routes"][0];
    assert_eq!(explained_route["route_hash"], route_hash);
    assert_eq!(step_sequence(explained_route), step_sequence(chosen));
    assert!(explained_route["explanation"].as_str().unwrap().len() > 10);

    assert_eq!(
        search_calls_on_this_thread() - before,
        1,
        "search, validate and explain together must search exactly once"
    );
}

#[test]
fn structured_outcome_separates_stock_exhausted_budget_and_partial_results() {
    let mut server = McpServer::new();

    // Zero-step route: the target is itself a stock building block.
    let stock = find_routes_outcome(&mut server, json!({"smiles": "CC(=O)O"}));
    assert_eq!(stock["search"]["outcome"], "target_in_stock");
    assert_eq!(stock["routes"][0]["num_steps"], 0);
    assert_eq!(stock["routes"][0]["target_in_stock"], true);

    // The search ran to completion and found nothing.
    let exhausted = find_routes_outcome(
        &mut server,
        json!({"smiles": TARGET, "depth": 1, "avoid_elements": "O"}),
    );
    assert_eq!(exhausted["search"]["outcome"], "no_route_search_exhausted");
    assert_eq!(exhausted["search"]["truncated_by_budget"], false);
    assert_eq!(exhausted["routes"], json!([]));

    // A budget stopped the search before any route was found.
    let budget = find_routes_outcome(
        &mut server,
        json!({"smiles": "C1CC2CCC1C2", "max_expansions": 1}),
    );
    assert_eq!(budget["search"]["outcome"], "no_route_budget_exhausted");
    assert_eq!(
        budget["search"]["stopped_by_budget"],
        json!(["max_expansions"])
    );
    assert_eq!(budget["routes"], json!([]));

    // Routes were found before the budget stopped the search.
    let partial = find_routes_outcome(&mut server, json!({"smiles": TARGET, "max_expansions": 1}));
    assert_eq!(partial["search"]["outcome"], "routes_found");
    assert_eq!(partial["search"]["truncated_by_budget"], true);
    assert!(!partial["routes"].as_array().unwrap().is_empty());
    assert_eq!(partial["search"]["applied"]["max_expansions"], 1);
}

#[test]
fn unknown_and_expired_route_ids_are_explicit_tool_errors() {
    let mut server = McpServer::new();
    server.routes = renkin::mcp::route_store::RouteStore::with_limits(1, usize::MAX);
    let first = find_routes_outcome(&mut server, json!({"smiles": TARGET, "max_routes": 2}));
    let first_id = first["routes"][0]["route_id"].as_str().unwrap().to_string();
    // With a one-route store, the second route evicts the first.
    assert!(first["routes"].as_array().unwrap().len() >= 2, "{first}");

    let expired = call(
        &mut server,
        2,
        "validate_route",
        json!({"route_id": first_id}),
    );
    assert_eq!(expired["isError"], true);
    assert!(
        expired["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("route_id expired"),
        "{expired}"
    );

    let unknown = call(
        &mut server,
        3,
        "explain_route",
        json!({"route_id": "rt-999-abcdefabcdef"}),
    );
    assert_eq!(unknown["isError"], true);
    assert!(
        unknown["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("unknown route_id"),
        "{unknown}"
    );

    let both = call(
        &mut server,
        4,
        "validate_route",
        json!({"route_id": first_id, "smiles": TARGET}),
    );
    assert_eq!(both["isError"], true);
}

/// The same scenario through the real binary, as a stdio client would run
/// it: one process, one session, ids carried from one response to the next.
#[test]
fn route_selection_works_over_stdio_with_a_handshake_client() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_renkin-mcp"))
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("renkin-mcp must spawn");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut send = |line: Value| -> Option<Value> {
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        // Notifications get no response line.
        line.get("id")?;
        let mut response = String::new();
        std::io::BufRead::read_line(&mut stdout, &mut response).unwrap();
        Some(serde_json::from_str(&response).unwrap())
    };

    let init = send(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}})).unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let tools = send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    let find = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "plan_with_constraints")
        .unwrap();
    assert!(
        find["outputSchema"].is_object(),
        "2025-06-18+ clients get outputSchema"
    );

    let search = send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "plan_with_constraints", "arguments": {"smiles": TARGET, "max_steps": 2, "max_routes": 5}}})).unwrap();
    let chosen = search["result"]["structuredContent"]["routes"][1].clone();
    let route_id = chosen["route_id"].as_str().unwrap();
    assert!(
        search["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&format!("route_id: {route_id}")),
        "text-only clients see the id too"
    );

    let validated = send(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "validate_route", "arguments": {"route_id": route_id}}})).unwrap();
    let explained = send(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "explain_route", "arguments": {"route_id": route_id}}})).unwrap();
    let v = &validated["result"]["structuredContent"]["route"];
    let e = &explained["result"]["structuredContent"]["routes"][0];
    assert_eq!(v["route_hash"], chosen["route_hash"]);
    assert_eq!(e["route_hash"], chosen["route_hash"]);
    assert_eq!(step_sequence(v), step_sequence(&chosen));
    assert_eq!(step_sequence(e), step_sequence(&chosen));

    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn legacy_2024_11_05_clients_keep_the_text_only_shape() {
    let mut server = McpServer::new();
    let init = jsonrpc::parse(
        &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}).to_string(),
    )
    .unwrap();
    server.handle(&init);
    let list =
        jsonrpc::parse(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string())
            .unwrap();
    let tools = server.handle(&list).unwrap();
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.get("outputSchema").is_none())
    );
    let call = jsonrpc::parse(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "find_routes", "arguments": {"smiles": TARGET}}}).to_string(),
    )
    .unwrap();
    let result = server.handle(&call).unwrap();
    assert!(result["result"].get("structuredContent").is_none());
    assert!(
        result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("route_id: rt-")
    );
}
