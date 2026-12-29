//! RENKIN tool definitions and business logic for the MCP server.
//!
//! Nothing in this module knows about JSON-RPC framing or protocol eras
//! (legacy 2024-11-05 vs. modern 2026-07-28) — handlers take `(smiles, args)`
//! and return a [`ToolOutcome`]; [`crate::mcp::protocol`] renders that into
//! the era-appropriate wire shape.

use crate::chem_env::{self, elem_symbols_to_mask};
#[cfg(not(target_arch = "wasm32"))]
use crate::coverage_mode;
use crate::display::{explain_route, format_route_tree};
use crate::mcp::route_store::{Lookup, RouteStore, StoredRoute};
use crate::search::{self, Route, SearchConfig, SearchEngine};
use crate::validation::step_balanced;
use serde_json::{Value, json};
use std::sync::OnceLock;

thread_local! {
    static SEARCH_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one search-engine invocation on the current thread. Tool handlers
/// run synchronously on the thread that handles the request, so a test can
/// read the counter around a sequence of calls to prove that, e.g.,
/// `validate_route` by `route_id` did not search again.
fn note_search() {
    SEARCH_CALLS.with(|calls| calls.set(calls.get() + 1));
}

/// Number of search-engine invocations made by MCP tool handlers on this
/// thread so far. Test instrumentation; not part of the protocol.
#[doc(hidden)]
pub fn search_calls_on_this_thread() -> u64 {
    SEARCH_CALLS.with(std::cell::Cell::get)
}

/// The result of running a RENKIN tool, independent of wire era.
pub struct ToolOutcome {
    pub text: String,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl ToolOutcome {
    fn ok_structured(text: String, structured: Value) -> Self {
        ToolOutcome {
            text,
            structured: Some(structured),
            is_error: false,
        }
    }

    pub(crate) fn error(text: impl Into<String>) -> Self {
        ToolOutcome {
            text: text.into(),
            structured: None,
            is_error: true,
        }
    }

    /// Legacy 2024-11-05 `tools/call` result shape — unchanged from the
    /// pre-refactor implementation (see `tests/fixtures/mcp/2024-11-05/`).
    pub fn to_legacy_value(&self) -> Value {
        let mut v = json!({"content": [{"type": "text", "text": self.text}]});
        if self.is_error {
            v["isError"] = json!(true);
        }
        v
    }

    /// Modern 2026-07-28 `tools/call` result shape (pre-envelope: the
    /// `resultType` / `_meta.serverInfo` wrapping happens in `protocol.rs`).
    pub fn to_modern_value(&self) -> Value {
        let mut v = json!({"content": [{"type": "text", "text": self.text}]});
        if let Some(s) = &self.structured {
            v["structuredContent"] = s.clone();
        }
        if self.is_error {
            v["isError"] = json!(true);
        }
        v
    }
}

fn bounded_u32_arg(args: &Value, name: &str, default: u32) -> Result<u32, String> {
    match args.get(name).and_then(Value::as_u64) {
        None => Ok(default),
        Some(value) => u32::try_from(value)
            .map_err(|_| format!("resource_exhausted: {name} exceeds u32 range")),
    }
}

fn bounded_usize_arg(args: &Value, name: &str, default: usize) -> Result<usize, String> {
    match args.get(name).and_then(Value::as_u64) {
        None => Ok(default),
        Some(value) => usize::try_from(value)
            .map_err(|_| format!("resource_exhausted: {name} exceeds platform size range")),
    }
}

type ToolHandler = fn(smiles: &str, args: &Value, routes: &mut RouteStore) -> ToolOutcome;

mod analysis;
mod audit;
mod budget;
mod explain;
mod find_routes;
mod pareto;
mod plan;
mod schema_legacy;
mod schema_modern;
mod structured;
mod validate;

use analysis::*;
use audit::*;
use budget::*;
use explain::*;
use find_routes::*;
use pareto::*;
use plan::*;
use schema_legacy::*;
use schema_modern::*;
use structured::*;
use validate::*;

pub struct ToolDefinition {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// Schema exposed to 2024-11-05 clients — frozen; do not add constraints
    /// here without a paired legacy-transcript regression check.
    pub legacy_input_schema: fn() -> Value,
    /// Schema exposed to 2026-07-28 clients: JSON Schema 2020-12,
    /// `additionalProperties: false`, and numeric bounds. Every bound here
    /// must have a matching rejection path in `validate_modern_args`.
    pub modern_input_schema: fn() -> Value,
    pub modern_output_schema: Option<fn() -> Value>,
    pub handler: ToolHandler,
}

/// Declaration order is the wire order for `tools/list` in both eras (tested
/// by `tools_list_order_is_deterministic`) — this matches the pre-refactor
/// binary's order exactly, which the legacy golden transcript pins down.
pub static TOOLS: &[ToolDefinition] = &[
    ToolDefinition {
        name: "find_routes",
        title: "Find retrosynthetic routes",
        description: "Find retrosynthetic routes for a target molecule back to commercially available building blocks. Uses deterministic A* / AND-OR tree search with SMIRKS templates; supports standard search and opt-in progressive coverage search.",
        legacy_input_schema: legacy_schema_find_routes,
        modern_input_schema: modern_schema_find_routes,
        modern_output_schema: Some(output_schema_route_search),
        handler: handle_find_routes,
    },
    ToolDefinition {
        name: "validate_route",
        title: "Validate a retrosynthetic route",
        description: "Validate one retrosynthetic route: pass a route_id from an earlier search in this session to check that exact route, or a smiles to search and check the top route. Runs structural checks (SMILES parse, root matches target, step connectivity, per-step atom balance, starting materials in stock) and lists what it does not evaluate.",
        legacy_input_schema: legacy_schema_validate_route,
        modern_input_schema: modern_schema_validate_route,
        modern_output_schema: Some(output_schema_validate_route),
        handler: handle_validate_route,
    },
    ToolDefinition {
        name: "explain_route",
        title: "Explain a retrosynthetic route",
        description: "Explain retrosynthetic routes: pass a route_id from an earlier search in this session to explain that exact route, or a smiles to search and explain the top route(s). Covers strengths, weaknesses, and per-step details derived from confidence, success_probability, atom_economy, and reaction_family.",
        legacy_input_schema: legacy_schema_explain_route,
        modern_input_schema: modern_schema_explain_route,
        modern_output_schema: Some(output_schema_explain_route),
        handler: handle_explain_route,
    },
    ToolDefinition {
        name: "find_pareto_routes",
        title: "Find Pareto-optimal routes",
        description: "Find retrosynthetic routes for a target and return the Pareto-optimal subset across multiple objectives (route_cost, success_probability, steps, etc.). Each Pareto route is non-dominated — no other route is better on all objectives simultaneously.",
        legacy_input_schema: legacy_schema_find_pareto_routes,
        modern_input_schema: modern_schema_find_pareto_routes,
        modern_output_schema: Some(output_schema_route_search),
        handler: handle_find_pareto_routes,
    },
    ToolDefinition {
        name: "plan_with_constraints",
        title: "Plan a route under constraints",
        description: "Find retrosynthetic routes applying explicit constraints over elements, building blocks, route cost, step count, confidence, success probability, and required, avoided, or preferred reaction families. Designed for LLM-driven synthesis planning (Project Ariadne style).",
        legacy_input_schema: legacy_schema_plan_with_constraints,
        modern_input_schema: modern_schema_plan_with_constraints,
        modern_output_schema: Some(output_schema_route_search),
        handler: handle_plan_with_constraints,
    },
    ToolDefinition {
        name: "estimate_diversity",
        title: "Estimate route diversity",
        description: "Find multiple retrosynthetic routes and report both building-block-set diversity and a deterministic template-disconnection chemical-idea diversity proxy. Higher values mean more distinct options under the corresponding metric.",
        legacy_input_schema: legacy_schema_estimate_diversity,
        modern_input_schema: modern_schema_estimate_diversity,
        modern_output_schema: Some(output_schema_estimate_diversity),
        handler: handle_estimate_diversity,
    },
    ToolDefinition {
        name: "diagnose_failure",
        title: "Diagnose a search failure",
        description: "Diagnose why no retrosynthetic route was found for a target molecule. Runs the search and analyses SearchStats to identify likely causes (depth exhausted, no matching templates, beam too narrow, no building block matches) and returns actionable suggestions.",
        legacy_input_schema: legacy_schema_diagnose_failure,
        modern_input_schema: modern_schema_diagnose_failure,
        modern_output_schema: Some(output_schema_diagnose_failure),
        handler: handle_diagnose_failure,
    },
    ToolDefinition {
        name: "audit_route",
        title: "Audit a route from any supported planner",
        description: "Audit route-export JSON from RENKIN, AiZynthFinder, Syntheseus or SynPlanner with the same deterministic checks: route structure, leaves against the stock you supply, and forward replay where the export carries atom-mapped reactions. Input is passed inline (no file access, no gzip). Without a stock the stock check is reported as not evaluated, never as passed. A verdict is not a claim that the synthesis works in the laboratory.",
        legacy_input_schema: legacy_schema_audit_route,
        modern_input_schema: modern_schema_audit_route,
        modern_output_schema: Some(output_schema_audit_route),
        handler: handle_audit_route,
    },
];

pub fn find(name: &str) -> Option<&'static ToolDefinition> {
    TOOLS.iter().find(|t| t.name == name)
}

/// Machine-readable capability and limit contract for the MCP surface.
///
/// This deliberately describes only limits that the MCP server itself
/// enforces.  Detailed, per-tool JSON Schemas remain in `tools/list`; the
/// contract points clients there instead of copying schemas and risking
/// drift.  It is advertised to modern clients from `server/discover` under
/// MCP's extension namespace and never changes the legacy wire envelope.
pub fn capability_contract() -> Value {
    let tool_names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();
    json!({
        "schema_version": 1,
        "surface": "mcp",
        "version": env!("CARGO_PKG_VERSION"),
        "stability": "stable",
        "transport": "stdio",
        "network": "never",
        "default_stock": crate::default_stock::describe_default(),
        "filesystem": {
            "reads_caller_paths": true,
            "writes": false,
        },
        "discovery": {
            "tool_schemas": "tools/list",
            "supported_tools": tool_names,
            "arbitrary_external_route_import": false,
            "external_route_audit": {
                "tool": "audit_route",
                "input": "inline_text",
                "reads_caller_paths": false,
                "gzip_input": false,
                "accepted_formats": ["auto", "renkin", "interchange", "aizynthfinder", "syntheseus", "synplanner"],
                "policies": ["informational", "standard", "strict"],
                "max_route_text_bytes": crate::bridge::audit_route::MAX_AUDIT_ROUTE_TEXT_BYTES,
                "max_stock_text_bytes": crate::bridge::audit_route::MAX_AUDIT_STOCK_TEXT_BYTES,
            },
        },
        "search": {
            "stability": "stable",
            "max_target_smiles_bytes": search::MAX_TARGET_SMILES_BYTES,
            "max_depth": 20,
            "max_routes": 100,
            "max_candidate_trace": search::MAX_CANDIDATE_TRACE,
            "search_modes": ["standard", "coverage"],
            "search_strategies": ["a_star", "beam"],
            "standard_timeout_secs": {"minimum": 1, "maximum": MAX_STANDARD_TIMEOUT_SECS},
            "coverage_stage2_timeout": true,
            "budgets": [
                "beam_width",
                "max_expansions",
                "max_tree_size",
                "max_branching",
                "exclude_target_from_stock",
                "timeout_secs",
            ],
            "budget_tools": ["find_routes", "find_pareto_routes", "plan_with_constraints"],
            "in_search_route_constraints": true,
            "request_cancel": "not_supported",
        },
        "refusals": {
            "invalid_arguments": "jsonrpc_invalid_params",
            "resource_limit": "resource_exhausted",
            "handler_failure": "tool_error_receipt",
        },
    })
}

/// Legacy 2024-11-05 `tools/call` dispatch. The wire result shape remains
/// legacy-compatible, while malformed calls retain RENKIN's v1.0 fail-closed
/// contract: unknown tools and arguments are rejected before search.
pub fn dispatch_legacy(msg_params: &Value, store: &mut RouteStore) -> ToolOutcome {
    let Some(params) = msg_params.as_object() else {
        return ToolOutcome::error("tools/call params must be an object");
    };
    let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
        return ToolOutcome::error("tools/call name must be a string");
    };
    let Some(definition) = find(tool_name) else {
        return ToolOutcome::error(format!("unknown tool: {tool_name}"));
    };
    let args = params.get("arguments").unwrap_or(&Value::Null);
    if let Err(message) = validate_modern_args(&(definition.modern_input_schema)(), args) {
        return ToolOutcome::error(message);
    }
    let smiles = match args["smiles"].as_str() {
        Some(s) => s,
        // validate_route / explain_route take a route_id instead.
        None if args.get("route_id").is_some() || args.get("route").is_some() => "",
        None => return ToolOutcome::error("missing required argument: smiles"),
    };
    (definition.handler)(smiles, args, store)
}

/// Minimal JSON Schema 2020-12 subset check covering exactly the vocabulary
/// RENKIN's own tool schemas use (`type`, `required`, `minimum`, `maximum`,
/// `additionalProperties`). Not a general-purpose validator.
pub fn validate_modern_args(schema: &Value, args: &Value) -> Result<(), String> {
    let Some(args_obj) = args.as_object() else {
        return Err("arguments must be an object".to_string());
    };
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required.iter().filter_map(Value::as_str) {
            if !args_obj.contains_key(name) {
                return Err(format!("missing required argument: {name}"));
            }
        }
    }
    let props = schema.get("properties").and_then(Value::as_object);
    let additional_properties_allowed =
        schema.get("additionalProperties") != Some(&Value::Bool(false));
    for (key, value) in args_obj {
        let Some(prop_schema) = props.and_then(|p| p.get(key)) else {
            if !additional_properties_allowed {
                return Err(format!("unknown argument: {key}"));
            }
            continue;
        };
        let ty = prop_schema.get("type").and_then(Value::as_str);
        let type_ok = match ty {
            Some("string") => value.is_string(),
            Some("integer") => value.is_i64() || value.is_u64(),
            Some("number") => value.is_number(),
            Some("boolean") => value.is_boolean(),
            _ => true,
        };
        if !type_ok {
            return Err(format!(
                "argument {key} has the wrong type (expected {})",
                ty.unwrap_or("unknown")
            ));
        }
        if let Some(n) = value.as_f64() {
            if let Some(min) = prop_schema.get("minimum").and_then(Value::as_f64)
                && n < min
            {
                return Err(format!("argument {key}={n} is below minimum {min}"));
            }
            if let Some(max) = prop_schema.get("maximum").and_then(Value::as_f64)
                && n > max
            {
                return Err(format!(
                    "resource_exhausted: {key} exceeds configured maximum {max}"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Handlers take a session route store; these tests each use a fresh one.
    fn handle_find_routes(smiles: &str, args: &Value) -> ToolOutcome {
        super::handle_find_routes(smiles, args, &mut RouteStore::default())
    }
    fn handle_plan_with_constraints(smiles: &str, args: &Value) -> ToolOutcome {
        super::handle_plan_with_constraints(smiles, args, &mut RouteStore::default())
    }
    fn handle_find_pareto_routes(smiles: &str, args: &Value) -> ToolOutcome {
        super::handle_find_pareto_routes(smiles, args, &mut RouteStore::default())
    }
    fn dispatch_legacy(params: &Value) -> ToolOutcome {
        super::dispatch_legacy(params, &mut RouteStore::default())
    }

    #[test]
    fn tools_list_order_is_deterministic_and_matches_legacy_transcript() {
        let names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            vec![
                "find_routes",
                "validate_route",
                "explain_route",
                "find_pareto_routes",
                "plan_with_constraints",
                "estimate_diversity",
                "diagnose_failure",
                // Appended after the original seven so their positions (and
                // the legacy transcript's indexes) are unchanged.
                "audit_route",
            ]
        );
    }

    const AIZYNTH_FIXTURE: &str =
        include_str!("../../../tests/fixtures/aizynthfinder/v4.4.1/single_trees.json");

    fn audit_args(extra: Value) -> Value {
        let mut args = json!({"route": AIZYNTH_FIXTURE, "format": "aizynthfinder"});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    }

    #[test]
    fn audit_route_without_stock_reports_not_evaluated_never_pass() {
        let out =
            dispatch_legacy(&json!({"name": "audit_route", "arguments": audit_args(json!({}))}));
        assert!(!out.is_error, "{}", out.text);
        let s = out.structured.expect("structured report");
        assert_eq!(s["summary"]["routes_total"], 3);
        assert_eq!(s["summary"]["pass"], 0);
        assert_eq!(s["summary"]["partial"], 3);
        assert!(out.text.contains("not evaluated"));
    }

    #[test]
    fn audit_route_with_stock_matches_the_cli_demo_verdicts() {
        let stock = include_str!("../../../data/building_blocks.smi");
        let out = dispatch_legacy(
            &json!({"name": "audit_route", "arguments": audit_args(json!({"stock": stock}))}),
        );
        assert!(!out.is_error, "{}", out.text);
        let s = out.structured.unwrap();
        // docs/guides/aizynthfinder-audit-demo.md, Step 2.
        assert_eq!(
            (s["summary"]["pass"].as_u64(), s["summary"]["fail"].as_u64()),
            (Some(1), Some(2))
        );
    }

    #[test]
    fn audit_route_rejects_bad_input_without_reading_files() {
        for args in [
            json!({"route": "/etc/passwd", "format": "auto"}),
            json!({"route": "{\"not\": \"a route\"}", "format": "auto"}),
            audit_args(json!({"policy": "lenient"})),
            audit_args(json!({"format": "nope"})),
        ] {
            let out = dispatch_legacy(&json!({"name": "audit_route", "arguments": args}));
            assert!(out.is_error, "expected an error for {args}");
        }
        // Unknown arguments fail closed, as for every other tool.
        let out = dispatch_legacy(&json!({
            "name": "audit_route",
            "arguments": audit_args(json!({"path": "/tmp/x"}))
        }));
        assert!(out.is_error);
        // `route` is required.
        let out = dispatch_legacy(&json!({"name": "audit_route", "arguments": {}}));
        assert!(out.is_error);
    }

    #[test]
    fn audit_route_does_not_touch_the_route_store() {
        let mut store = RouteStore::default();
        let out = super::dispatch_legacy(
            &json!({"name": "audit_route", "arguments": audit_args(json!({}))}),
            &mut store,
        );
        assert!(!out.is_error);
        let lookup = super::handle_validate_route("", &json!({"route_id": "r1"}), &mut store);
        assert!(lookup.is_error, "audited routes must not become route_ids");
    }

    #[test]
    fn capability_contract_is_derived_from_the_mcp_tool_surface() {
        let contract = capability_contract();
        let advertised = contract["discovery"]["supported_tools"]
            .as_array()
            .expect("tool names must be an array")
            .iter()
            .map(|name| name.as_str().expect("tool name must be a string"))
            .collect::<Vec<_>>();
        let declared = TOOLS.iter().map(|tool| tool.name).collect::<Vec<_>>();
        assert_eq!(advertised, declared);

        let schema = modern_schema_find_routes();
        assert_eq!(
            contract["search"]["max_depth"],
            schema["properties"]["depth"]["maximum"]
        );
        assert_eq!(
            contract["search"]["max_routes"],
            schema["properties"]["max_routes"]["maximum"]
        );
        assert_eq!(
            contract["search"]["standard_timeout_secs"]["maximum"],
            schema["properties"]["timeout_secs"]["maximum"]
        );
        assert_eq!(
            contract["search"]["max_target_smiles_bytes"],
            search::MAX_TARGET_SMILES_BYTES
        );
    }

    #[test]
    fn every_modern_schema_is_object_rooted_and_2020_12() {
        for t in TOOLS {
            let s = (t.modern_input_schema)();
            assert_eq!(s["type"], "object");
            assert_eq!(s["$schema"], SCHEMA_2020_12);
            assert_eq!(s["additionalProperties"], false);
        }
    }

    #[test]
    fn legacy_schemas_have_no_modern_only_fields() {
        for t in TOOLS {
            let s = (t.legacy_input_schema)();
            assert!(s.get("$schema").is_none());
            assert!(s.get("additionalProperties").is_none());
        }
    }

    #[test]
    fn find_routes_description_has_no_stale_fixed_count() {
        let def = find("find_routes").unwrap();
        assert!(!def.description.contains("509"));
    }

    #[test]
    fn find_routes_schemas_advertise_coverage_mode() {
        for schema in [legacy_schema_find_routes(), modern_schema_find_routes()] {
            let properties = &schema["properties"];
            assert_eq!(
                properties["search_mode"]["enum"],
                json!(["standard", "coverage"])
            );
            assert!(properties["coverage_templates"].is_object());
            assert!(properties["coverage_timeout_secs"].is_object());
            assert!(properties["candidate_trace_limit"].is_object());
            assert!(properties["timeout_secs"].is_object());
        }
    }

    #[test]
    fn plan_schemas_advertise_all_route_constraints() {
        const FIELDS: [&str; 5] = [
            "avoid_building_blocks",
            "require_building_blocks",
            "max_route_cost",
            "require_reaction_families",
            "avoid_reaction_families",
        ];
        for schema in [
            legacy_schema_plan_with_constraints(),
            modern_schema_plan_with_constraints(),
        ] {
            for field in FIELDS {
                assert!(schema["properties"][field].is_object(), "missing {field}");
            }
        }
    }

    #[test]
    fn planning_schemas_advertise_every_search_budget() {
        // Issue #296 item 2: an agent can only bound a search by what
        // `tools/list` advertises, in both protocol eras.
        const BUDGETS: [&str; 6] = [
            "beam_width",
            "max_expansions",
            "max_tree_size",
            "max_branching",
            "exclude_target_from_stock",
            "timeout_secs",
        ];
        for schema in [
            legacy_schema_find_routes(),
            modern_schema_find_routes(),
            legacy_schema_find_pareto_routes(),
            modern_schema_find_pareto_routes(),
            legacy_schema_plan_with_constraints(),
            modern_schema_plan_with_constraints(),
        ] {
            for budget in BUDGETS {
                assert!(
                    schema["properties"][budget].is_object(),
                    "missing {budget} in {schema}"
                );
            }
        }
    }

    #[test]
    fn budget_args_reject_zero_and_out_of_range_values() {
        for (name, value) in [
            ("max_expansions", json!(0)),
            ("max_tree_size", json!(0)),
            ("max_branching", json!(0)),
        ] {
            let error = SearchBudget::from_args(&json!({name.to_string(): value}))
                .expect_err("zero must be refused, not read as 'stop immediately'");
            assert!(error.contains(name), "{error}");
        }
        let error = SearchBudget::from_args(&json!({"timeout_secs": 3_601}))
            .expect_err("over the advertised maximum");
        assert!(error.starts_with("resource_exhausted"), "{error}");
        assert_eq!(
            SearchBudget::from_args(&json!({})).unwrap(),
            SearchBudget::default(),
            "absent budgets must stay unlimited"
        );
    }

    #[test]
    fn deterministic_budget_truncates_the_search_and_says_so() {
        let outcome = handle_find_routes(
            "CC(=O)Oc1ccccc1C(=O)O",
            &json!({"depth": 4, "max_routes": 50, "max_expansions": 1}),
        );
        assert!(!outcome.is_error, "{}", outcome.text);
        assert!(
            outcome
                .text
                .contains("Search stopped by budget: max_expansions"),
            "{}",
            outcome.text
        );
    }

    #[test]
    fn deterministic_budget_reaches_plan_and_pareto_tools_too() {
        for outcome in [
            handle_plan_with_constraints(
                "CC(=O)Oc1ccccc1C(=O)O",
                &json!({"depth": 4, "max_routes": 50, "max_tree_size": 2}),
            ),
            handle_find_pareto_routes(
                "CC(=O)Oc1ccccc1C(=O)O",
                &json!({"depth": 4, "max_routes": 50, "max_tree_size": 2}),
            ),
        ] {
            assert!(!outcome.is_error, "{}", outcome.text);
            assert!(
                outcome
                    .text
                    .contains("Search stopped by budget: max_tree_size"),
                "{}",
                outcome.text
            );
        }
    }

    #[test]
    fn unbudgeted_search_reports_no_budget_stop() {
        let outcome = handle_find_routes("CC(=O)Oc1ccccc1C(=O)O", &json!({"depth": 4}));
        assert!(!outcome.is_error, "{}", outcome.text);
        assert!(
            !outcome.text.contains("Search stopped by budget"),
            "{}",
            outcome.text
        );
    }

    #[test]
    fn coverage_mode_refuses_standard_only_budgets() {
        let outcome = handle_find_routes(
            "CC(=O)Oc1ccccc1C(=O)O",
            &json!({"search_mode": "coverage", "coverage_templates": "x", "beam_width": 10}),
        );
        assert!(outcome.is_error);
        assert!(
            outcome.text.contains("require search_mode=standard"),
            "{}",
            outcome.text
        );
    }

    #[test]
    fn capabilities_advertise_the_budget_contract() {
        let capabilities = capability_contract();
        let budgets = capabilities["search"]["budgets"]
            .as_array()
            .expect("budgets must be advertised");
        assert!(budgets.iter().any(|value| value == "max_expansions"));
        assert_eq!(
            capabilities["search"]["in_search_route_constraints"],
            json!(true)
        );
    }

    #[test]
    fn diversity_output_advertises_chemical_idea_proxy() {
        assert!(output_schema_estimate_diversity()["properties"]["chemical_idea_cds"].is_object());
    }

    #[test]
    fn legacy_dispatch_rejects_unknown_tools_and_arguments() {
        let unknown_tool = dispatch_legacy(&json!({
            "name": "not_a_tool",
            "arguments": {"smiles": "CCO"}
        }));
        assert!(unknown_tool.is_error);
        assert!(unknown_tool.text.contains("unknown tool"));

        let unknown_argument = dispatch_legacy(&json!({
            "name": "find_routes",
            "arguments": {"smiles": "CCO", "bogus": true}
        }));
        assert!(unknown_argument.is_error);
        assert!(unknown_argument.text.contains("unknown argument"));
    }

    #[test]
    fn coverage_mode_requires_template_path() {
        let outcome = handle_find_routes("CCO", &json!({"search_mode": "coverage"}));
        assert!(outcome.is_error);
        assert!(outcome.text.contains("requires coverage_templates"));
    }

    #[test]
    fn standard_timeout_is_not_combined_with_coverage_timeout() {
        let outcome = handle_find_routes(
            "CCO",
            &json!({
                "search_mode": "coverage",
                "coverage_templates": "unused",
                "timeout_secs": 1,
            }),
        );
        assert!(outcome.is_error);
        assert!(outcome.text.contains("timeout_secs"));
        assert!(outcome.text.contains("coverage_timeout_secs"));
    }

    #[test]
    fn standard_timeout_above_public_limit_is_rejected() {
        let outcome = handle_find_routes(
            "CCO",
            &json!({ "timeout_secs": MAX_STANDARD_TIMEOUT_SECS + 1 }),
        );
        assert!(outcome.is_error);
        assert!(outcome.text.contains("resource_exhausted"));
        assert!(outcome.text.contains("timeout_secs"));
    }

    #[test]
    fn validate_modern_args_enforces_depth_bounds() {
        let schema = modern_schema_find_routes();
        assert!(validate_modern_args(&schema, &json!({"smiles": "CCO", "depth": 5})).is_ok());
        assert!(validate_modern_args(&schema, &json!({"smiles": "CCO", "depth": 21})).is_err());
        assert!(validate_modern_args(&schema, &json!({"smiles": "CCO", "depth": 0})).is_err());
    }

    #[test]
    fn validate_modern_args_rejects_missing_required() {
        let schema = modern_schema_find_routes();
        assert!(validate_modern_args(&schema, &json!({})).is_err());
    }

    #[test]
    fn validate_modern_args_rejects_additional_properties() {
        let schema = modern_schema_find_routes();
        assert!(validate_modern_args(&schema, &json!({"smiles": "CCO", "bogus": 1})).is_err());
    }

    #[test]
    fn no_route_branches_still_conform_to_declared_output_schema() {
        // routes_found is the only required field in each of the three
        // output schemas below; the "no routes found" branch must still
        // emit it (see handle_validate_route / handle_estimate_diversity).
        for (schema_fn, expected) in [
            (
                output_schema_validate_route as fn() -> Value,
                vec!["source", "routes_found"],
            ),
            (output_schema_estimate_diversity, vec!["routes_found"]),
        ] {
            let schema = schema_fn();
            let required: Vec<&str> = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(required, expected);
        }
    }

    #[test]
    fn analytical_tools_report_a_stock_route_without_expanding_it() {
        let args = json!({"depth": 0, "max_routes": 1});
        for name in [
            "explain_route",
            "find_pareto_routes",
            "plan_with_constraints",
            "validate_route",
            "estimate_diversity",
            "diagnose_failure",
        ] {
            let outcome = (find(name).unwrap().handler)("CCO", &args, &mut RouteStore::default());
            assert!(!outcome.is_error, "{name}: {}", outcome.text);
            assert!(!outcome.text.contains("No routes found"), "{name}");
            if matches!(
                name,
                "validate_route" | "estimate_diversity" | "diagnose_failure"
            ) {
                assert_eq!(outcome.structured.unwrap()["routes_found"], 1, "{name}");
            }
        }
    }

    #[test]
    fn analytical_tools_report_no_route_at_zero_depth() {
        const TARGET: &str = "CC(=O)Oc1ccccc1C(=O)O";
        let args = json!({"depth": 0, "max_routes": 1});
        for name in [
            "explain_route",
            "find_pareto_routes",
            "plan_with_constraints",
            "validate_route",
            "estimate_diversity",
            "diagnose_failure",
        ] {
            let outcome = (find(name).unwrap().handler)(TARGET, &args, &mut RouteStore::default());
            assert!(!outcome.is_error, "{name}: {}", outcome.text);
            if name == "diagnose_failure" {
                assert!(outcome.text.contains("Diagnosis for:"));
                assert_eq!(outcome.structured.unwrap()["routes_found"], 0);
            } else {
                assert!(outcome.text.contains("No routes found"), "{name}");
                if matches!(name, "validate_route" | "estimate_diversity") {
                    assert_eq!(outcome.structured.unwrap()["routes_found"], 0);
                }
            }
        }
    }

    #[test]
    fn constrained_planning_distinguishes_allowed_and_blocked_stock() {
        const TARGET: &str = "CC(=O)OC";
        let (routes, _) = search_engine()
            .find_routes(
                TARGET,
                &SearchConfig {
                    max_depth: 2,
                    max_routes: 1,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(routes.len(), 1, "fixture must have a synthesis route");
        assert!(!routes[0].building_blocks.is_empty());
        let building_block = &routes[0].building_blocks[0];
        let allowed = handle_plan_with_constraints(
            TARGET,
            &json!({
                "depth": 2,
                "max_routes": 1,
                "max_steps": 1,
                "max_route_cost": 100.0,
                "min_confidence": 0.0,
                "min_success_probability": 0.0,
                "avoid_building_blocks": "never-present",
                "require_building_blocks": building_block,
                "avoid_reaction_families": "never-present",
                "prefer_reaction_families": "never-present"
            }),
        );
        assert!(!allowed.is_error, "{}", allowed.text);
        assert!(allowed.text.contains("Routes after constraints: 1"));

        // Issue #296: banning the one building block of the route the
        // unconstrained search returns first no longer empties the result.
        // The constraint is enforced inside the search, so the rejected
        // route does not consume the single `max_routes` slot and an
        // eligible alternative is returned instead. Only when no eligible
        // route exists at all is "No routes found" the honest answer, and it
        // then says how many complete routes the constraints rejected.
        let blocked = handle_plan_with_constraints(
            TARGET,
            &json!({"depth": 2, "max_routes": 1, "avoid_building_blocks": building_block}),
        );
        assert!(!blocked.is_error);
        if blocked.text.contains("No routes found") {
            assert!(
                blocked.text.contains("rejected by the constraints"),
                "{}",
                blocked.text
            );
        } else {
            assert!(blocked.text.contains("Routes after constraints: 1"));
            assert!(
                !blocked.text.contains(building_block.as_str()),
                "{}",
                blocked.text
            );
        }

        let missing_family = handle_plan_with_constraints(
            TARGET,
            &json!({"depth": 2, "max_routes": 1, "require_reaction_families": "never-present"}),
        );
        assert!(!missing_family.is_error);
        assert!(missing_family.text.contains("No routes found"));
    }

    #[test]
    fn diversity_and_pareto_helpers_keep_distinct_route_semantics() {
        let (routes, _) = search_engine()
            .find_routes(
                "CCO",
                &SearchConfig {
                    max_depth: 0,
                    max_routes: 1,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut alternative = routes[0].clone();
        alternative.building_blocks = vec!["CO".to_string()];
        alternative.route_cost += 1.0;
        let pair = vec![routes[0].clone(), alternative];
        assert_eq!(route_diversity(&pair), 1.0);
        assert_eq!(mcp_pareto_front(&pair, &[(0, true)]), vec![0]);
        assert_eq!(mcp_obj_compare(true, None, Some(1.0)), (true, false));
        assert_eq!(mcp_obj_compare(false, Some(1.0), None), (false, true));
        assert_eq!(mcp_obj_compare(true, None, None), (false, false));
        assert_eq!(
            mcp_parse_objectives("cost:min,success:max,atom_economy:max"),
            vec![(0, true), (1, false), (6, false)]
        );
    }
}
