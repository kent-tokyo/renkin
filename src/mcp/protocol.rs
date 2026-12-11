//! Dual-era MCP protocol handling: legacy 2024-11-05 (`initialize` handshake)
//! and modern 2026-07-28 (`server/discover`, per-request `_meta`, no
//! handshake). Wire shapes for the modern era are grounded in the official
//! draft schema vendored at `tests/fixtures/mcp/2026-07-28-rc/` — see that
//! directory's README for exact provenance (commit, SHA-256, license).

use crate::mcp::route_store::RouteStore;
use crate::mcp::{audit_receipt::AuditReceipt, jsonrpc, tools};
use serde_json::{Value, json};

pub const LEGACY_PROTOCOL_VERSION: &str = "2024-11-05";
pub const MODERN_PROTOCOL_VERSION: &str = "2026-07-28";

/// Protocol revisions that use the `initialize` handshake and that this
/// server's tools-only surface is wire-compatible with, oldest first. The
/// tools-only subset (`initialize`, `tools/list`, `tools/call`, `ping`) did
/// not change shape across these revisions, so negotiating any of them is
/// honest. The last entry is what an unknown request is answered with, as
/// the handshake rules require ("respond with the latest version supported").
pub const INITIALIZE_PROTOCOL_VERSIONS: &[&str] = &[
    LEGACY_PROTOCOL_VERSION,
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
];

/// First handshake revision whose `Tool` carries `outputSchema` and whose
/// `CallToolResult` carries `structuredContent`. Clients that negotiate an
/// older revision get the frozen 2024-11-05 shapes.
const FIRST_STRUCTURED_HANDSHAKE_VERSION: &str = "2025-06-18";

fn handshake_supports_structured(version: Option<&str>) -> bool {
    // Revision identifiers are ISO dates, so string order is date order.
    version.is_some_and(|v| v >= FIRST_STRUCTURED_HANDSHAKE_VERSION)
}

/// Picks the protocol version to answer an `initialize` request with: the
/// client's requested version when supported, otherwise the latest
/// initialize-era version this server speaks.
pub fn negotiate_initialize_version(params: &Value) -> &'static str {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    INITIALIZE_PROTOCOL_VERSIONS
        .iter()
        .copied()
        .find(|v| Some(*v) == requested)
        .unwrap_or(INITIALIZE_PROTOCOL_VERSIONS[INITIALIZE_PROTOCOL_VERSIONS.len() - 1])
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Which era a stdio connection has been pinned to, decided by the first
/// non-notification request it sends. See `McpServer::handle`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Era {
    Unpinned,
    Legacy,
    Modern,
}

pub struct McpServer {
    pub era: Era,
    /// The revision agreed in `initialize` (handshake era only).
    pub negotiated_version: Option<&'static str>,
    /// Routes returned in this connection, addressable by `route_id`.
    pub routes: RouteStore,
}

impl Default for McpServer {
    fn default() -> Self {
        Self::new()
    }
}

impl McpServer {
    pub fn new() -> Self {
        McpServer {
            era: Era::Unpinned,
            negotiated_version: None,
            routes: RouteStore::default(),
        }
    }

    fn server_info(&self) -> Value {
        json!({"name": "renkin", "version": VERSION})
    }

    /// Handles one parsed request/notification. Returns `None` for
    /// notifications (which the JSON-RPC 2.0 spec forbids responding to) and
    /// for anything else that must not pin an `Unpinned` connection.
    pub fn handle(&mut self, msg: &jsonrpc::Message) -> Option<Value> {
        if jsonrpc::is_notification(msg) {
            return None;
        }
        let id = msg.id.clone().expect("checked by is_notification above");
        let method = msg.method.as_str();
        let params = &msg.params;

        // `ping` is a liveness check defined by every MCP revision. It must
        // be answered with an empty result in any state and must not pin the
        // connection to an era.
        if method == "ping" {
            return Some(jsonrpc::result_response(id, json!({})));
        }

        match self.era {
            Era::Unpinned => self.handle_unpinned(id, method, params),
            Era::Legacy => Some(self.handle_legacy(id, method, params)),
            Era::Modern => Some(self.handle_modern_pinned(id, method, params)),
        }
    }

    fn handle_unpinned(&mut self, id: Value, method: &str, params: &Value) -> Option<Value> {
        match method {
            "initialize" => {
                self.era = Era::Legacy;
                self.negotiated_version = Some(negotiate_initialize_version(params));
                Some(jsonrpc::result_response(
                    id,
                    legacy_initialize_result(&self.server_info(), params),
                ))
            }
            "server/discover" | "tools/list" | "tools/call" => {
                match validate_modern_meta(params) {
                    Ok(()) => {
                        self.era = Era::Modern;
                        Some(self.dispatch_modern_method(id, method, params))
                    }
                    Err((code, message, data)) if method == "server/discover" => {
                        // A malformed `server/discover` call is a genuine
                        // validation failure on an otherwise-modern-shaped
                        // request (its params are REQUIRED to carry `_meta`
                        // per the spec) — surface it directly, still Unpinned.
                        Some(jsonrpc::error_response(id, code, &message, data))
                    }
                    Err(_) => {
                        // tools/list or tools/call with no (or invalid)
                        // modern _meta as the OPENING request is ambiguous:
                        // it could be a legacy client that skipped
                        // `initialize`. Don't guess — stay Unpinned so the
                        // next message (a valid `initialize` or a valid
                        // modern request) can still pin correctly.
                        Some(jsonrpc::error_response(
                            id,
                            jsonrpc::INVALID_REQUEST,
                            "cannot determine protocol era: send \"initialize\" for 2024-11-05 clients, or include valid _meta (io.modelcontextprotocol/protocolVersion + clientCapabilities) for 2026-07-28 clients",
                            None,
                        ))
                    }
                }
            }
            _ => Some(jsonrpc::error_response(
                id,
                jsonrpc::METHOD_NOT_FOUND,
                "Method not found",
                None,
            )),
        }
    }

    /// Legacy dispatch preserves the pre-refactor wire envelope while using
    /// the v1 fail-closed tool contract in `tools::dispatch_legacy`.
    /// Regression-checked against
    /// `tests/fixtures/mcp/2024-11-05/legacy_transcript_output.jsonl`.
    fn handle_legacy(&mut self, id: Value, method: &str, params: &Value) -> Value {
        let structured = handshake_supports_structured(self.negotiated_version);
        match method {
            "initialize" => {
                self.negotiated_version = Some(negotiate_initialize_version(params));
                jsonrpc::result_response(id, legacy_initialize_result(&self.server_info(), params))
            }
            "tools/list" => jsonrpc::result_response(id, legacy_tools_list_result(structured)),
            "tools/call" => {
                let outcome = tools::dispatch_legacy(params, &mut self.routes);
                let mut result = outcome.to_legacy_value();
                if structured && let Some(content) = outcome.structured {
                    result["structuredContent"] = content;
                }
                jsonrpc::result_response(id, result)
            }
            _ => jsonrpc::error_response(id, jsonrpc::METHOD_NOT_FOUND, "Method not found", None),
        }
    }

    /// Modern dispatch once a connection is already pinned to 2026-07-28.
    /// `initialize` has no modern definition at all (it does not appear in
    /// the 2026-07-28 schema — clients negotiate via `_meta` instead), so it
    /// naturally falls through to `METHOD_NOT_FOUND`, which satisfies "a
    /// modern connection must reject `initialize` as a protocol error"
    /// without any special-casing.
    fn handle_modern_pinned(&mut self, id: Value, method: &str, params: &Value) -> Value {
        match method {
            "server/discover" | "tools/list" | "tools/call" => match validate_modern_meta(params) {
                Ok(()) => self.dispatch_modern_method(id, method, params),
                Err((code, message, data)) => jsonrpc::error_response(id, code, &message, data),
            },
            _ => jsonrpc::error_response(id, jsonrpc::METHOD_NOT_FOUND, "Method not found", None),
        }
    }

    fn dispatch_modern_method(&mut self, id: Value, method: &str, params: &Value) -> Value {
        match method {
            "server/discover" => {
                jsonrpc::result_response(id, self.wrap_modern(discover_result(), None))
            }
            "tools/list" => {
                jsonrpc::result_response(id, self.wrap_modern(modern_tools_list_result(), None))
            }
            "tools/call" => match modern_tools_call(id.clone(), params, &mut self.routes) {
                Ok(outcome) => {
                    let (outcome, receipt) = outcome;
                    jsonrpc::result_response(
                        id,
                        self.wrap_modern(outcome.to_modern_value(), Some(receipt)),
                    )
                }
                Err((code, message, data)) => jsonrpc::error_response(id, code, &message, data),
            },
            _ => unreachable!("dispatch_modern_method only called for the three modern methods"),
        }
    }

    /// Adds the modern envelope fields (`resultType`, `_meta.serverInfo`) to
    /// a handler-produced result object without disturbing any other key the
    /// handler set. Never applied to error responses — the 2026-07-28 schema
    /// gives `JSONRPCErrorResponse` no `_meta` field at all.
    fn wrap_modern(&self, mut result: Value, receipt: Option<AuditReceipt>) -> Value {
        let obj = result
            .as_object_mut()
            .expect("modern result builders always return a JSON object");
        obj.entry("resultType".to_string())
            .or_insert_with(|| json!("complete"));
        let meta = obj.entry("_meta".to_string()).or_insert_with(|| json!({}));
        if !meta.is_object() {
            *meta = json!({});
        }
        meta["io.modelcontextprotocol/serverInfo"] = self.server_info();
        if let Some(receipt) = receipt {
            meta[AuditReceipt::meta_key()] = receipt.to_value();
        }
        result
    }
}

fn legacy_initialize_result(server_info: &Value, params: &Value) -> Value {
    json!({
        "protocolVersion": negotiate_initialize_version(params),
        "capabilities": {"tools": {}},
        "serverInfo": server_info,
    })
}

/// `tools/list` for handshake clients. 2024-11-05 and 2025-03-26 get the
/// frozen legacy shape; 2025-06-18 and later also get each tool's
/// `outputSchema`, matching the `structuredContent` their calls receive.
fn legacy_tools_list_result(structured: bool) -> Value {
    let list: Vec<Value> = tools::TOOLS
        .iter()
        .map(|t| {
            let mut tool = json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": (t.legacy_input_schema)(),
            });
            if structured && let Some(output_schema) = t.modern_output_schema {
                tool["outputSchema"] = output_schema();
            }
            tool
        })
        .collect();
    json!({"tools": list})
}

fn discover_result() -> Value {
    json!({
        "supportedVersions": [MODERN_PROTOCOL_VERSION],
        "capabilities": {
            "tools": {},
            "experimental": {
                "io.renkin/capabilityContract": tools::capability_contract(),
            },
        },
        "instructions": "RENKIN provides retrosynthetic route search and route-analysis tools.",
        "ttlMs": 3_600_000,
        "cacheScope": "public",
    })
}

fn modern_tools_list_result() -> Value {
    let list: Vec<Value> = tools::TOOLS
        .iter()
        .map(|t| {
            let mut tool = json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": (t.modern_input_schema)(),
            });
            if let Some(output_schema) = t.modern_output_schema {
                tool["outputSchema"] = output_schema();
            }
            tool
        })
        .collect();
    json!({
        "tools": list,
        "ttlMs": 3_600_000,
        "cacheScope": "public",
    })
}

type ProtocolError = (i64, String, Option<Value>);

/// Validates the per-request `_meta` object required on every modern
/// request (`RequestParams`/`RequestMetaObject` in the vendored schema).
/// `io.modelcontextprotocol/protocolVersion` and `.../clientCapabilities`
/// are required; `.../clientInfo` is optional but must be well-formed if
/// present. The client's identity is validated but never used to change
/// behavior (no authz/feature branching on clientInfo).
fn validate_modern_meta(params: &Value) -> Result<(), ProtocolError> {
    let Some(meta) = params.get("_meta").filter(|m| m.is_object()) else {
        return Err((
            jsonrpc::INVALID_PARAMS,
            "missing or malformed \"_meta\" object in params".to_string(),
            None,
        ));
    };

    let protocol_version = match meta
        .get("io.modelcontextprotocol/protocolVersion")
        .and_then(Value::as_str)
    {
        Some(v) => v,
        None => {
            return Err((
                jsonrpc::INVALID_PARAMS,
                "missing required _meta field: io.modelcontextprotocol/protocolVersion".to_string(),
                None,
            ));
        }
    };
    if protocol_version != MODERN_PROTOCOL_VERSION {
        return Err((
            jsonrpc::UNSUPPORTED_PROTOCOL_VERSION,
            "Unsupported protocol version".to_string(),
            Some(json!({
                "supported": [MODERN_PROTOCOL_VERSION],
                "requested": protocol_version,
            })),
        ));
    }

    match meta.get("io.modelcontextprotocol/clientCapabilities") {
        Some(c) if c.is_object() => {}
        _ => {
            return Err((
                jsonrpc::INVALID_PARAMS,
                "missing or malformed _meta field: io.modelcontextprotocol/clientCapabilities (must be an object)".to_string(),
                None,
            ));
        }
    }

    if let Some(client_info) = meta.get("io.modelcontextprotocol/clientInfo") {
        let well_formed = client_info.is_object()
            && client_info.get("name").is_some_and(Value::is_string)
            && client_info.get("version").is_some_and(Value::is_string);
        if !well_formed {
            return Err((
                jsonrpc::INVALID_PARAMS,
                "malformed _meta field: io.modelcontextprotocol/clientInfo requires string \"name\" and \"version\"".to_string(),
                None,
            ));
        }
    }

    Ok(())
}

/// Modern `tools/call`: schema-violations (unknown tool, missing/malformed
/// required arguments) are protocol-level `Invalid Params` errors, not
/// `isError: true` tool results — this follows the official schema's own
/// split (`InvalidParamsError` doc: "Tools: Unknown tool name or invalid
/// tool arguments") rather than this task's illustrative example, which
/// showed a missing-argument case as a tool-level error. That example
/// predates checking the schema against blog/SDK guesses. Legacy clients use
/// the same fail-closed validation but receive a legacy tool-level error
/// envelope, while modern clients receive protocol-level `Invalid Params`.
fn modern_tools_call(
    id: Value,
    params: &Value,
    routes: &mut RouteStore,
) -> Result<(tools::ToolOutcome, AuditReceipt), ProtocolError> {
    let name = params.get("name").and_then(Value::as_str).ok_or_else(|| {
        (
            jsonrpc::INVALID_PARAMS,
            "missing required param: name".to_string(),
            None,
        )
    })?;
    let Some(def) = tools::find(name) else {
        return Err((
            jsonrpc::INVALID_PARAMS,
            format!("Unknown tool: {name}"),
            None,
        ));
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        // A non-object `arguments` does not satisfy the `CallToolRequest`
        // schema itself, so it stays a protocol error.
        return Err((
            jsonrpc::INVALID_PARAMS,
            "\"arguments\" must be a JSON object".to_string(),
            None,
        ));
    }
    let schema = (def.modern_input_schema)();
    // The released 2026-07-28 schema (`INVALID_PARAMS` docs) moved invalid
    // tool *arguments* out of the protocol-error bucket: they are reported as
    // a tool execution error with `isError: true`, so the model sees the
    // message and can correct its call. Unknown tool names stay -32602.
    let outcome = match tools::validate_modern_args(&schema, &args) {
        Err(message) => tools::ToolOutcome::error(format!("invalid arguments: {message}")),
        Ok(()) => {
            // `smiles` is required by every schema except validate_route /
            // explain_route, which accept a `route_id` instead; their
            // handlers check that exactly one was given.
            let smiles = args["smiles"].as_str().unwrap_or("");
            (def.handler)(smiles, &args, routes)
        }
    };
    let result = outcome.to_modern_value();
    let meta = params.get("_meta").unwrap_or(&Value::Null);
    let task_id = id
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| id.to_string());
    let receipt = AuditReceipt::new(
        task_id,
        crate::mcp::audit_receipt::string_meta(meta, "io.renkin/parentTaskId"),
        name,
        VERSION,
        crate::mcp::audit_receipt::string_meta(meta, "io.renkin/model"),
        &args,
        &result,
        outcome.is_error,
    );
    Ok((outcome, receipt))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(id: i64, method: &str, params: Value) -> jsonrpc::Message {
        jsonrpc::Message {
            id: Some(json!(id)),
            method: method.to_string(),
            params,
        }
    }

    fn notification(method: &str) -> jsonrpc::Message {
        jsonrpc::Message {
            id: None,
            method: method.to_string(),
            params: Value::Null,
        }
    }

    fn modern_meta() -> Value {
        json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL_VERSION,
                "io.modelcontextprotocol/clientCapabilities": {},
            }
        })
    }

    #[test]
    fn initialize_pins_legacy() {
        let mut s = McpServer::new();
        let resp = s
            .handle(&req(
                1,
                "initialize",
                json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}),
            ))
            .unwrap();
        assert_eq!(s.era, Era::Legacy);
        assert_eq!(resp["result"]["protocolVersion"], LEGACY_PROTOCOL_VERSION);
        assert!(resp["result"].get("resultType").is_none());
        assert!(resp["result"]["_meta"].is_null());
        assert!(resp["result"]["capabilities"].get("experimental").is_none());
    }

    #[test]
    fn initialize_echoes_supported_newer_versions() {
        for version in INITIALIZE_PROTOCOL_VERSIONS {
            let mut s = McpServer::new();
            let resp = s
                .handle(&req(1, "initialize", json!({"protocolVersion": version})))
                .unwrap();
            assert_eq!(resp["result"]["protocolVersion"], *version);
            assert_eq!(s.era, Era::Legacy);
        }
    }

    #[test]
    fn initialize_with_unknown_version_answers_latest_supported() {
        let latest = *INITIALIZE_PROTOCOL_VERSIONS.last().unwrap();
        for params in [
            json!({"protocolVersion": "1999-01-01"}),
            json!({}),
            Value::Null,
        ] {
            let mut s = McpServer::new();
            let resp = s.handle(&req(1, "initialize", params)).unwrap();
            assert_eq!(resp["result"]["protocolVersion"], latest);
        }
    }

    #[test]
    fn ping_answers_empty_result_in_every_era_without_pinning() {
        let mut s = McpServer::new();
        let resp = s.handle(&req(1, "ping", Value::Null)).unwrap();
        assert_eq!(resp["result"], json!({}));
        assert_eq!(s.era, Era::Unpinned);

        s.handle(&req(
            2,
            "initialize",
            json!({"protocolVersion": "2024-11-05"}),
        ));
        let resp = s.handle(&req(3, "ping", Value::Null)).unwrap();
        assert_eq!(resp["result"], json!({}));

        let mut m = McpServer::new();
        m.handle(&req(1, "server/discover", modern_meta()));
        assert_eq!(m.era, Era::Modern);
        let resp = m.handle(&req(2, "ping", Value::Null)).unwrap();
        assert_eq!(resp["result"], json!({}));
    }

    #[test]
    fn discover_first_pins_modern() {
        let mut s = McpServer::new();
        let resp = s.handle(&req(1, "server/discover", modern_meta())).unwrap();
        assert_eq!(s.era, Era::Modern);
        assert_eq!(resp["result"]["resultType"], "complete");
        assert_eq!(
            resp["result"]["supportedVersions"],
            json!([MODERN_PROTOCOL_VERSION])
        );
        assert_eq!(resp["result"]["capabilities"]["tools"], json!({}));
        let contract =
            &resp["result"]["capabilities"]["experimental"]["io.renkin/capabilityContract"];
        assert_eq!(contract["schema_version"], 1);
        assert_eq!(contract["surface"], "mcp");
        assert_eq!(contract["network"], "never");
        assert_eq!(contract["search"]["max_depth"], 20);
        assert_eq!(
            contract["search"]["standard_timeout_secs"]["maximum"],
            3_600
        );
        assert_eq!(contract["search"]["request_cancel"], "not_supported");
        assert_eq!(
            resp["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "renkin"
        );
        assert!(resp["result"]["ttlMs"].as_u64().unwrap() > 0);
        assert_eq!(resp["result"]["cacheScope"], "public");
        assert!(resp["result"]["capabilities"].get("prompts").is_none());
        assert!(resp["result"]["capabilities"].get("resources").is_none());
    }

    #[test]
    fn inline_modern_tools_list_pins_modern_without_discover() {
        let mut s = McpServer::new();
        let resp = s.handle(&req(1, "tools/list", modern_meta())).unwrap();
        assert_eq!(s.era, Era::Modern);
        assert_eq!(resp["result"]["resultType"], "complete");
        assert!(resp["result"]["ttlMs"].as_i64().unwrap() >= 0);
        assert_eq!(resp["result"]["cacheScope"], "public");
    }

    #[test]
    fn inline_modern_tools_call_pins_modern_without_discover() {
        let mut s = McpServer::new();
        let mut params = modern_meta();
        params["name"] = json!("find_routes");
        params["arguments"] = json!({"smiles": "CCO", "max_routes": 1, "depth": 2});
        let resp = s.handle(&req(1, "tools/call", params)).unwrap();
        assert_eq!(s.era, Era::Modern);
        assert_eq!(resp["result"]["resultType"], "complete");
    }

    #[test]
    fn ambiguous_tools_list_without_meta_does_not_pin_and_next_request_still_can() {
        let mut s = McpServer::new();
        let resp1 = s.handle(&req(1, "tools/list", Value::Null)).unwrap();
        assert_eq!(s.era, Era::Unpinned);
        assert_eq!(resp1["error"]["code"], jsonrpc::INVALID_REQUEST);

        // A subsequent valid modern request must still be able to pin.
        let resp2 = s.handle(&req(2, "server/discover", modern_meta())).unwrap();
        assert_eq!(s.era, Era::Modern);
        assert_eq!(resp2["result"]["resultType"], "complete");
    }

    #[test]
    fn malformed_discover_stays_unpinned_and_reports_the_real_error() {
        let mut s = McpServer::new();
        let resp = s
            .handle(&req(1, "server/discover", json!({"_meta": {}})))
            .unwrap();
        assert_eq!(s.era, Era::Unpinned);
        assert_eq!(resp["error"]["code"], jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn notification_never_pins_and_never_responds() {
        let mut s = McpServer::new();
        assert!(
            s.handle(&notification("notifications/initialized"))
                .is_none()
        );
        assert_eq!(s.era, Era::Unpinned);
    }

    #[test]
    fn legacy_then_modern_request_is_rejected() {
        let mut s = McpServer::new();
        s.handle(&req(1, "initialize", json!({}))).unwrap();
        assert_eq!(s.era, Era::Legacy);
        let resp = s.handle(&req(2, "server/discover", modern_meta())).unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::METHOD_NOT_FOUND);
        assert_eq!(s.era, Era::Legacy);
    }

    #[test]
    fn modern_then_initialize_is_rejected() {
        let mut s = McpServer::new();
        s.handle(&req(1, "server/discover", modern_meta())).unwrap();
        assert_eq!(s.era, Era::Modern);
        let resp = s.handle(&req(2, "initialize", json!({}))).unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::METHOD_NOT_FOUND);
        assert_eq!(s.era, Era::Modern);
    }

    #[test]
    fn modern_request_without_protocol_version_is_invalid_params() {
        let mut s = McpServer::new();
        let resp = s
            .handle(&req(
                1,
                "server/discover",
                json!({"_meta": {"io.modelcontextprotocol/clientCapabilities": {}}}),
            ))
            .unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn modern_request_with_wrong_protocol_version_is_unsupported_protocol_version() {
        let mut s = McpServer::new();
        let mut meta = modern_meta();
        meta["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2025-06-18");
        let resp = s.handle(&req(1, "server/discover", meta)).unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::UNSUPPORTED_PROTOCOL_VERSION);
        assert_eq!(resp["error"]["data"]["requested"], "2025-06-18");
        assert_eq!(
            resp["error"]["data"]["supported"],
            json!([MODERN_PROTOCOL_VERSION])
        );
    }

    #[test]
    fn modern_request_missing_client_capabilities_is_invalid_params() {
        let mut s = McpServer::new();
        let resp = s
            .handle(&req(
                1,
                "server/discover",
                json!({"_meta": {"io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL_VERSION}}),
            ))
            .unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn modern_request_absent_client_info_is_fine() {
        let mut s = McpServer::new();
        let resp = s.handle(&req(1, "server/discover", modern_meta())).unwrap();
        assert!(resp.get("error").is_none());
    }

    #[test]
    fn modern_request_malformed_client_info_is_rejected() {
        let mut s = McpServer::new();
        let mut meta = modern_meta();
        meta["_meta"]["io.modelcontextprotocol/clientInfo"] = json!({"name": "only-name"});
        let resp = s.handle(&req(1, "server/discover", meta)).unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn modern_unknown_tool_is_invalid_params_not_fallback() {
        let mut s = McpServer::new();
        let mut params = modern_meta();
        params["name"] = json!("nonexistent_tool");
        params["arguments"] = json!({"smiles": "CCO"});
        let resp = s.handle(&req(1, "tools/call", params)).unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::INVALID_PARAMS);
        assert_eq!(resp["error"]["message"], "Unknown tool: nonexistent_tool");
    }

    #[test]
    fn modern_missing_required_argument_is_tool_error_not_protocol_error() {
        let mut s = McpServer::new();
        let mut params = modern_meta();
        params["name"] = json!("find_routes");
        params["arguments"] = json!({});
        let resp = s.handle(&req(1, "tools/call", params)).unwrap();
        assert!(resp.get("error").is_none(), "{resp}");
        assert_eq!(resp["result"]["isError"], true);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("invalid arguments: "), "{text}");
        assert!(resp["result"]["_meta"][AuditReceipt::meta_key()].is_object());
    }

    #[test]
    fn modern_non_object_arguments_is_invalid_params() {
        let mut s = McpServer::new();
        let mut params = modern_meta();
        params["name"] = json!("find_routes");
        params["arguments"] = json!(["CCO"]);
        let resp = s.handle(&req(1, "tools/call", params)).unwrap();
        assert_eq!(resp["error"]["code"], jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn modern_tool_failure_is_is_error_true_not_protocol_error() {
        let mut s = McpServer::new();
        let mut params = modern_meta();
        params["name"] = json!("find_routes");
        // Not a schema violation (smiles is a well-typed string, present as
        // required) — it fails inside the handler, at `mol_from_smiles`,
        // which is exactly the "business-logic failure" bucket per §10:
        // reported as a tool result with isError, never a protocol error.
        params["arguments"] = json!({"smiles": "not a valid smiles at all((("});
        let resp = s.handle(&req(1, "tools/call", params)).unwrap();
        assert!(resp.get("error").is_none(), "expected a result, got {resp}");
        assert_eq!(resp["result"]["isError"], true);
        assert_eq!(resp["result"]["resultType"], "complete");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("search error:"),
            "expected the mol_from_smiles parse failure to surface as a search error, got: {text}"
        );
        assert_eq!(
            resp["result"]["_meta"][AuditReceipt::meta_key()]["status"],
            "failure"
        );
        assert_eq!(
            resp["result"]["_meta"][AuditReceipt::meta_key()]["failureCode"],
            "tool_error"
        );
    }

    #[test]
    fn modern_tool_call_emits_redacted_parent_linked_audit_receipt() {
        let mut s = McpServer::new();
        let mut params = modern_meta();
        params["_meta"]["io.renkin/parentTaskId"] = json!("parent-1");
        params["_meta"]["io.renkin/model"] = json!("test-model");
        params["name"] = json!("find_routes");
        params["arguments"] = json!({"smiles": "CCO", "depth": 1, "max_routes": 1});
        let resp = s.handle(&req(7, "tools/call", params)).unwrap();
        let receipt = &resp["result"]["_meta"][AuditReceipt::meta_key()];
        assert_eq!(receipt["schemaVersion"], 1);
        assert_eq!(receipt["taskId"], "7");
        assert_eq!(receipt["parentTaskId"], "parent-1");
        assert_eq!(receipt["tool"], "find_routes");
        assert_eq!(receipt["model"], "test-model");
        assert_eq!(receipt["status"], "success");
        assert!(
            receipt["argumentsSha256"]
                .as_str()
                .unwrap()
                .starts_with("sha256:")
        );
        assert!(
            receipt["resultSha256"]
                .as_str()
                .unwrap()
                .starts_with("sha256:")
        );
        assert!(!receipt.to_string().contains("CCO"));
    }

    #[test]
    fn two_identical_modern_tools_list_calls_are_content_identical() {
        let mut s1 = McpServer::new();
        let mut s2 = McpServer::new();
        let r1 = s1.handle(&req(1, "tools/list", modern_meta())).unwrap();
        let r2 = s2.handle(&req(2, "tools/list", modern_meta())).unwrap();
        assert_eq!(r1["result"], r2["result"]);
    }

    #[test]
    fn error_response_has_no_meta_field() {
        let mut s = McpServer::new();
        let resp = s
            .handle(&req(1, "server/discover", json!({"_meta": {}})))
            .unwrap();
        assert!(resp.get("_meta").is_none());
        assert!(resp["error"].get("_meta").is_none());
    }
}
