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

const MAX_STANDARD_TIMEOUT_SECS: u64 = 3_600;

/// Deterministic search-budget arguments shared by the planning tools
/// (issue #296, item 2).
///
/// The native CLI and the Python binding have carried these budgets for
/// several releases (`--beam-width`, `--max-expansions`, `--max-tree-size`,
/// `--max-branching`, `--exclude-target-from-stock`, `--time-limit-secs`);
/// the MCP surface accepted only `depth` and `max_routes`, so an agent had
/// no way to bound a search except by depth. Parsing lives here once so
/// every tool rejects the same values with the same message, and so the
/// bounds advertised in `tools/list` have exactly one enforcement path.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SearchBudget {
    /// `0` = unlimited frontier (A*), the default.
    beam_width: usize,
    max_expansions: Option<u64>,
    max_tree_size: Option<u64>,
    max_branching: Option<usize>,
    exclude_target_from_stock: bool,
    timeout_secs: Option<u64>,
}

/// Reject a `Some(0)`: these budgets are "unlimited when absent", and a zero
/// would otherwise mean "stop before doing anything", which no caller wants
/// and which the CLI rejects too.
fn positive_u64_arg(args: &Value, name: &str) -> Result<Option<u64>, String> {
    match args.get(name).and_then(Value::as_u64) {
        None => Ok(None),
        Some(0) => Err(format!("{name} must be a positive integer")),
        Some(value) => Ok(Some(value)),
    }
}

impl SearchBudget {
    fn from_args(args: &Value) -> Result<Self, String> {
        let beam_width = bounded_usize_arg(args, "beam_width", 0)?;
        let max_branching = match positive_u64_arg(args, "max_branching")? {
            None => None,
            Some(value) => Some(
                usize::try_from(value)
                    .map_err(|_| "resource_exhausted: max_branching exceeds platform size range")?,
            ),
        };
        let timeout_secs = match positive_u64_arg(args, "timeout_secs")? {
            Some(seconds) if seconds > MAX_STANDARD_TIMEOUT_SECS => {
                return Err(format!(
                    "resource_exhausted: timeout_secs exceeds {MAX_STANDARD_TIMEOUT_SECS}"
                ));
            }
            other => other,
        };
        Ok(Self {
            beam_width,
            max_expansions: positive_u64_arg(args, "max_expansions")?,
            max_tree_size: positive_u64_arg(args, "max_tree_size")?,
            max_branching,
            exclude_target_from_stock: args["exclude_target_from_stock"].as_bool().unwrap_or(false),
            timeout_secs,
        })
    }

    /// The budgets as applied, for a structured response's
    /// `search.applied` section. Absent budgets are `null` (unlimited).
    fn to_json(self) -> Value {
        json!({
            "beam_width": self.beam_width,
            "max_expansions": self.max_expansions,
            "max_tree_size": self.max_tree_size,
            "max_branching": self.max_branching,
            "exclude_target_from_stock": self.exclude_target_from_stock,
            "timeout_secs": self.timeout_secs,
        })
    }

    /// Everything except the wall-clock budget, which is a `SearchControl`
    /// rather than a `SearchConfig` field.
    fn apply(&self, config: &mut SearchConfig) {
        config.beam_width = self.beam_width;
        config.max_expansions = self.max_expansions;
        config.max_tree_size = self.max_tree_size;
        config.max_branching = self.max_branching;
        config.exclude_target_from_stock = self.exclude_target_from_stock;
    }

    /// `true` when any budget other than the timeout was requested -- used to
    /// refuse them where the search path cannot honor them (coverage mode).
    fn has_config_budget(&self) -> bool {
        self.beam_width != 0
            || self.max_expansions.is_some()
            || self.max_tree_size.is_some()
            || self.max_branching.is_some()
            || self.exclude_target_from_stock
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn control(&self) -> search::SearchControl {
        match self.timeout_secs {
            Some(seconds) => {
                search::SearchControl::with_timeout(std::time::Duration::from_secs(seconds))
            }
            None => search::SearchControl::unlimited(),
        }
    }
}

/// One search call that honors a [`SearchBudget`]'s wall-clock part too.
/// Returns the routes, the stats, and the termination reason, so a caller can
/// report what stopped the search without knowing whether a control was used.
fn run_search(
    engine: &crate::search::SearchEngine,
    smiles: &str,
    config: &SearchConfig,
    budget: &SearchBudget,
) -> Result<
    (
        Vec<search::Route>,
        search::SearchStats,
        search::SearchTermination,
    ),
    String,
> {
    note_search();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let result = engine
            .find_routes_with_control(smiles, config, &budget.control())
            .map_err(|error| format!("search error: {error}"))?;
        Ok((result.routes, result.stats, result.termination))
    }
    #[cfg(target_arch = "wasm32")]
    {
        if budget.timeout_secs.is_some() {
            return Err("timeout_secs is unavailable on wasm32".to_string());
        }
        let (routes, stats) = engine
            .find_routes(smiles, config)
            .map_err(|error| format!("search error: {error}"))?;
        Ok((routes, stats, search::SearchTermination::Completed))
    }
}

/// Which budgets, if any, ended the search.
fn budget_stop_reasons(
    stats: &search::SearchStats,
    termination: search::SearchTermination,
) -> Vec<&'static str> {
    let mut reasons: Vec<&'static str> = Vec::new();
    if termination == search::SearchTermination::DeadlineExceeded {
        reasons.push("timeout_secs");
    }
    if stats.expansion_limit_reached {
        reasons.push("max_expansions");
    }
    if stats.tree_size_limit_reached {
        reasons.push("max_tree_size");
    }
    reasons
}

/// Which budget, if any, ended the search -- so an agent can tell a complete
/// answer from a truncated one and knows which knob to raise.
fn budget_summary(stats: &search::SearchStats, termination: search::SearchTermination) -> String {
    let reasons = budget_stop_reasons(stats, termination);
    if reasons.is_empty() {
        String::new()
    } else {
        format!("Search stopped by budget: {}\n\n", reasons.join(", "))
    }
}

// ── Structured route results (outputSchema / structuredContent) ──────────

fn structured_step(index: usize, step: &search::ReactionStep) -> Value {
    json!({
        "index": index,
        "target": step.target,
        "precursors": step.precursors,
        "rule": step.rule,
        "template_id": step.template_id,
        "reaction_family": step.reaction_family,
        "step_confidence": step.step_confidence,
    })
}

/// One route as returned in `structuredContent`. `route_id` is `null` only
/// when the route was too large to keep in the session store.
fn structured_route(
    rank: usize,
    route_id: Option<&str>,
    route_hash: &str,
    target: &str,
    route: &Route,
) -> Value {
    json!({
        "rank": rank,
        "route_id": route_id,
        "route_hash": route_hash,
        "target": target,
        "num_steps": route.steps.len(),
        "target_in_stock": route.steps.is_empty(),
        "depth": route.depth,
        "score": route.score,
        "route_cost": route.route_cost,
        "confidence": route.confidence,
        "success_probability": route.success_probability,
        "starting_materials": route.building_blocks,
        "steps": route
            .steps
            .iter()
            .enumerate()
            .map(|(i, step)| structured_step(i + 1, step))
            .collect::<Vec<_>>(),
    })
}

fn structured_stored_route(rank: usize, stored: &StoredRoute) -> Value {
    structured_route(
        rank,
        Some(&stored.route_id),
        &stored.route_hash,
        &stored.target,
        &stored.route,
    )
}

/// Stores each route in the session and returns (structured route objects,
/// text lines naming each route's id, in the same order).
fn store_routes<'a>(
    store: &mut RouteStore,
    target: &str,
    tool: &'static str,
    routes: impl IntoIterator<Item = (usize, &'a Route)>,
) -> (Vec<Value>, Vec<String>) {
    let mut structured = Vec::new();
    let mut lines = Vec::new();
    for (rank, route) in routes {
        let (route_id, hash) = store.insert(target, tool, route);
        lines.push(match &route_id {
            Some(id) => format!("  route_id: {id}\n"),
            None => "  route_id: (not kept: route exceeds the session store size)\n".to_string(),
        });
        structured.push(structured_route(
            rank,
            route_id.as_deref(),
            &hash,
            target,
            route,
        ));
    }
    (structured, lines)
}

/// The `search` section of a structured planning result: what was applied,
/// why the search stopped, and an outcome label that separates the four
/// cases an agent must not confuse.
fn structured_search(
    routes: &[Route],
    stop_reasons: &[&str],
    max_routes: usize,
    nodes_expanded: u64,
    applied: Value,
) -> Value {
    let outcome = if routes.iter().any(|route| route.steps.is_empty()) {
        "target_in_stock"
    } else if !routes.is_empty() {
        "routes_found"
    } else if stop_reasons.is_empty() {
        "no_route_search_exhausted"
    } else {
        "no_route_budget_exhausted"
    };
    let stop_reason = if !stop_reasons.is_empty() {
        "budget"
    } else if max_routes > 0 && routes.len() >= max_routes {
        "max_routes_reached"
    } else {
        "search_exhausted"
    };
    json!({
        "outcome": outcome,
        "stop_reason": stop_reason,
        "stopped_by_budget": stop_reasons,
        "truncated_by_budget": !stop_reasons.is_empty(),
        "routes_returned": routes.len(),
        "nodes_expanded": nodes_expanded,
        "applied": applied,
    })
}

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

fn search_engine() -> &'static SearchEngine {
    static ENGINE: OnceLock<SearchEngine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let env = crate::default_stock::load_default().0;
        let mut rules = chem_env::default_rules();
        // Load whichever template file is available (prefer larger set).
        for path in &[
            "data/templates_extracted_50000.smi",
            "data/templates_extracted_5000.smi",
        ] {
            if std::path::Path::new(path).is_file() {
                rules.extend(chem_env::load_rules_from_file(path));
                break;
            }
        }
        SearchEngine::new(env, rules)
    })
}

fn handle_find_routes(smiles: &str, args: &Value, store: &mut RouteStore) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let avoid = args["avoid_elements"].as_str().unwrap_or("");
    let require = args["require_elements"].as_str().unwrap_or("");
    if let Err(error) = chem_env::validate_element_symbols("avoid_elements", avoid)
        .and_then(|_| chem_env::validate_element_symbols("require_elements", require))
    {
        return ToolOutcome::error(error.to_string());
    }
    let search_mode = args["search_mode"].as_str().unwrap_or("standard");
    if search_mode != "standard" && search_mode != "coverage" {
        return ToolOutcome::error("invalid search_mode (expected standard or coverage)");
    }
    let coverage_path = args["coverage_templates"].as_str();
    let candidate_trace_limit = match bounded_usize_arg(args, "candidate_trace_limit", 0) {
        Ok(0) => None,
        Ok(limit) => Some(limit),
        Err(error) => return ToolOutcome::error(error),
    };
    let coverage_timeout = match args["coverage_timeout_secs"].as_u64() {
        Some(0) => {
            return ToolOutcome::error("coverage_timeout_secs must be a positive integer");
        }
        Some(seconds) => Some(std::time::Duration::from_secs(seconds)),
        None => None,
    };
    let budget = match SearchBudget::from_args(args) {
        Ok(budget) => budget,
        Err(error) => return ToolOutcome::error(error),
    };
    let timeout = budget.timeout_secs.map(std::time::Duration::from_secs);
    if search_mode == "coverage" && timeout.is_some() {
        return ToolOutcome::error(
            "timeout_secs requires search_mode=standard; use coverage_timeout_secs for coverage",
        );
    }
    // Coverage mode runs two staged searches of its own; the deterministic
    // budgets below are a standard-search contract, so refuse them here
    // rather than accept them and silently not apply them.
    if search_mode == "coverage" && budget.has_config_budget() {
        return ToolOutcome::error(
            "beam_width, max_expansions, max_tree_size, max_branching and \
             exclude_target_from_stock require search_mode=standard",
        );
    }
    if search_mode == "standard" && (coverage_path.is_some() || coverage_timeout.is_some()) {
        return ToolOutcome::error(
            "coverage_templates and coverage_timeout_secs require search_mode=coverage",
        );
    }
    let coverage_path = match (search_mode, coverage_path) {
        ("coverage", Some(path)) => path,
        ("coverage", None) => {
            return ToolOutcome::error("search_mode=coverage requires coverage_templates");
        }
        _ => "",
    };

    let engine = search_engine();
    let mut config = SearchConfig {
        max_depth: depth,
        max_routes,
        forbidden_elements: elem_symbols_to_mask(avoid),
        required_element_present: elem_symbols_to_mask(require),
        candidate_trace_cap: candidate_trace_limit,
        ..Default::default()
    };
    budget.apply(&mut config);

    #[cfg(target_arch = "wasm32")]
    let _ = coverage_path;

    note_search();
    let (routes, stats, coverage_summary, stop_reasons) = if search_mode == "coverage" {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let coverage_rules = match coverage_mode::load_coverage_rules(coverage_path) {
                Ok(rules) => rules,
                Err(e) => return ToolOutcome::error(format!("coverage template error: {e}")),
            };
            let result = match coverage_mode::run_coverage_mode(
                smiles,
                engine.env(),
                engine.rules(),
                &config,
                &coverage_rules,
                coverage_timeout,
            ) {
                Ok(result) => result,
                Err(e) => return ToolOutcome::error(format!("coverage search error: {e}")),
            };
            let summary = format!(
                "Search mode: coverage\nSelected stage: {:?}\nStage 2 invoked: {}\nStage 1 timeout: {}\nStage 2 timeout: {}\nStage 1 elapsed: {:.1} ms\nStage 2 elapsed: {}\nTotal elapsed: {:.1} ms\n\n",
                result.selected_stage,
                result.stage2_invoked,
                result.stage1_timeout,
                result.stage2_timeout,
                result.stage1_elapsed_ms,
                result
                    .stage2_elapsed_ms
                    .map(|elapsed| format!("{elapsed:.1} ms"))
                    .unwrap_or_else(|| "not_run".to_string()),
                result.total_elapsed_ms,
            );
            let stop_reasons = if result.stage1_timeout || result.stage2_timeout {
                vec!["coverage_timeout_secs"]
            } else {
                Vec::new()
            };
            (result.routes, result.stats, Some(summary), stop_reasons)
        }
        #[cfg(target_arch = "wasm32")]
        {
            return ToolOutcome::error("coverage search is unavailable on wasm32");
        }
    } else {
        match timeout {
            Some(timeout) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let result = match engine.find_routes_with_control(
                        smiles,
                        &config,
                        &search::SearchControl::with_timeout(timeout),
                    ) {
                        Ok(result) => result,
                        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
                    };
                    let summary = budget_summary(&result.stats, result.termination);
                    let summary = (!summary.is_empty()).then_some(summary);
                    let reasons = budget_stop_reasons(&result.stats, result.termination);
                    (result.routes, result.stats, summary, reasons)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = timeout;
                    return ToolOutcome::error("timeout_secs is unavailable on wasm32");
                }
            }
            None => {
                // Counted once above, before the mode branch.
                let result = match engine.find_routes(smiles, &config) {
                    Ok(r) => r,
                    Err(e) => return ToolOutcome::error(format!("search error: {e}")),
                };
                let summary = budget_summary(&result.1, search::SearchTermination::Completed);
                let reasons = budget_stop_reasons(&result.1, search::SearchTermination::Completed);
                (
                    result.0,
                    result.1,
                    (!summary.is_empty()).then_some(summary),
                    reasons,
                )
            }
        }
    };

    let (structured_routes, id_lines) = store_routes(
        store,
        smiles,
        "find_routes",
        routes.iter().enumerate().map(|(i, r)| (i + 1, r)),
    );
    let mut text = coverage_summary.unwrap_or_default();
    text.push_str(&format!(
        "Target: {smiles}\nRoutes found: {}\n\n",
        routes.len()
    ));
    if routes.is_empty() {
        text.push_str(&format!(
            "No routes found (nodes expanded: {}). Try increasing depth, or remove element constraints if set.",
            stats.nodes_expanded
        ));
    } else {
        for (i, route) in routes.iter().enumerate() {
            text.push_str(&format_route_tree(route, smiles, i + 1));
            text.push_str(&id_lines[i]);
            text.push_str(&format!(
                "  Building blocks: {}\n\n",
                route.building_blocks.join(", ")
            ));
        }
    }
    let mut applied = budget.to_json();
    applied["depth"] = json!(depth);
    applied["max_routes"] = json!(max_routes);
    applied["search_mode"] = json!(search_mode);
    applied["avoid_elements"] = json!(avoid);
    applied["require_elements"] = json!(require);
    if search_mode == "coverage" {
        applied["coverage_templates"] = json!(coverage_path);
        applied["coverage_timeout_secs"] = json!(coverage_timeout.map(|d| d.as_secs()));
    }
    let structured = json!({
        "target": smiles,
        "routes": structured_routes,
        "search": structured_search(&routes, &stop_reasons, max_routes, stats.nodes_expanded, applied),
    });
    if let Some(limit) = candidate_trace_limit {
        text.push_str(&format!(
            "\nCandidate trace ({} records, limit={}):\n",
            stats.crowd_out.candidate_trace.len(),
            limit
        ));
        for record in &stats.crowd_out.candidate_trace {
            let rank = record
                .rank_before_prune
                .map(|rank| rank.to_string())
                .unwrap_or_else(|| "n/a".to_string());
            text.push_str(&format!(
                "  depth={} template={} provenance={:?} rank={} survived={} later_reached_stock={}\n",
                record.depth,
                record.template_id,
                record.provenance,
                rank,
                record.survived_beam,
                record.later_reached_stock,
            ));
        }
    }
    ToolOutcome::ok_structured(text, structured)
}

/// Resolves the `route_id` argument of `validate_route` / `explain_route`.
/// `Ok(None)` means the caller passed `smiles` instead (search mode).
fn resolve_route_id(
    smiles: &str,
    args: &Value,
    store: &RouteStore,
) -> Result<Option<StoredRoute>, ToolOutcome> {
    let route_id = args.get("route_id").and_then(Value::as_str);
    let smiles = Some(smiles).filter(|s| !s.is_empty());
    match (route_id, smiles) {
        (Some(_), Some(_)) => Err(ToolOutcome::error(
            "pass either smiles (search, then use the top route) or route_id (a route returned earlier in this session), not both",
        )),
        (None, None) => Err(ToolOutcome::error(
            "missing required argument: smiles or route_id",
        )),
        (None, Some(_)) => Ok(None),
        (Some(id), None) => {
            for search_only in ["depth", "max_routes"] {
                if args.get(search_only).is_some() {
                    return Err(ToolOutcome::error(format!(
                        "{search_only} applies only with smiles; a route_id names an already-found route"
                    )));
                }
            }
            match store.get(id) {
                Lookup::Found(stored) => Ok(Some(stored.clone())),
                Lookup::Expired => Err(ToolOutcome::error(format!(
                    "route_id expired: {id} was evicted (this session keeps at most {} routes / {} bytes); run the search again",
                    store.max_routes(),
                    store.max_bytes()
                ))),
                Lookup::Unknown => Err(ToolOutcome::error(format!(
                    "unknown route_id: {id} (route ids are valid only in the MCP session that returned them)"
                ))),
            }
        }
    }
}

fn handle_explain_route(smiles: &str, args: &Value, store: &mut RouteStore) -> ToolOutcome {
    let selected = match resolve_route_id(smiles, args, store) {
        Ok(selected) => selected,
        Err(error) => return error,
    };
    if let Some(stored) = selected {
        let text = explain_route(&stored.route, &stored.target, 1);
        let mut route = structured_stored_route(1, &stored);
        route["explanation"] = json!(text);
        return ToolOutcome::ok_structured(
            format!(
                "route_id: {}\nroute_hash: {}\n\n{text}",
                stored.route_id, stored.route_hash
            ),
            json!({"target": stored.target, "source": "route_id", "routes": [route]}),
        );
    }
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 1) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let engine = search_engine();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        ..Default::default()
    };
    note_search();
    let (routes, _) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };
    if routes.is_empty() {
        return ToolOutcome::ok_structured(
            format!("No routes found for {smiles}."),
            json!({"target": smiles, "source": "search", "routes": []}),
        );
    }
    let (mut structured_routes, id_lines) = store_routes(
        store,
        smiles,
        "explain_route",
        routes.iter().enumerate().map(|(i, r)| (i + 1, r)),
    );
    let mut text = String::new();
    for (i, r) in routes.iter().enumerate() {
        let explanation = explain_route(r, smiles, i + 1);
        structured_routes[i]["explanation"] = json!(explanation);
        text.push_str(&id_lines[i]);
        text.push_str(&explanation);
    }
    ToolOutcome::ok_structured(
        text,
        json!({"target": smiles, "source": "search", "routes": structured_routes}),
    )
}

fn comma_list(args: &Value, key: &str) -> Vec<String> {
    args[key]
        .as_str()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn handle_plan_with_constraints(smiles: &str, args: &Value, store: &mut RouteStore) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let avoid = args["avoid_elements"].as_str().unwrap_or("");
    let require = args["require_elements"].as_str().unwrap_or("");
    if let Err(error) = chem_env::validate_element_symbols("avoid_elements", avoid)
        .and_then(|_| chem_env::validate_element_symbols("require_elements", require))
    {
        return ToolOutcome::error(error.to_string());
    }
    let max_steps = match bounded_usize_arg(args, "max_steps", 0) {
        Ok(0) => None,
        Ok(value) => Some(value),
        Err(error) => return ToolOutcome::error(error),
    };
    let max_route_cost = args["max_route_cost"].as_f64();
    let min_confidence = args["min_confidence"].as_f64();
    let min_success_prob = args["min_success_probability"].as_f64();
    if let Err(message) = crate::constraints::validate_route_thresholds(
        max_route_cost,
        min_confidence,
        min_success_prob,
    ) {
        return ToolOutcome::error(message);
    }
    let prefer_fams = comma_list(args, "prefer_reaction_families");

    // Issue #296: every clause below is handed to the search itself rather
    // than applied to its result. The search therefore keeps looking until
    // it has `max_routes` *eligible* routes (or a budget stops it), instead
    // of stopping at `max_routes` unconstrained routes and then discarding
    // the ones that do not qualify -- which silently dropped eligible routes
    // that lay just outside the unconstrained budget.
    let avoid_bbs = comma_list(args, "avoid_building_blocks");
    let require_bbs = comma_list(args, "require_building_blocks");
    let require_fams = comma_list(args, "require_reaction_families");
    let avoid_fams = comma_list(args, "avoid_reaction_families");
    let applied_constraints = json!({
        "max_steps": max_steps,
        "max_route_cost": max_route_cost,
        "min_confidence": min_confidence,
        "min_success_probability": min_success_prob,
        "avoid_building_blocks": avoid_bbs,
        "require_building_blocks": require_bbs,
        "require_reaction_families": require_fams,
        "avoid_reaction_families": avoid_fams,
        "prefer_reaction_families": prefer_fams,
        "avoid_elements": avoid,
        "require_elements": require,
    });
    let route_constraints = crate::constraints::RouteConstraints {
        max_steps,
        max_route_cost,
        min_confidence,
        min_success_probability: min_success_prob,
        avoid_building_blocks: avoid_bbs,
        require_building_blocks: require_bbs,
        require_reaction_families: require_fams,
        avoid_reaction_families: avoid_fams,
        forbidden_elements: 0,
        required_elements: 0,
    };

    let budget = match SearchBudget::from_args(args) {
        Ok(budget) => budget,
        Err(error) => return ToolOutcome::error(error),
    };

    let engine = search_engine();
    let mut config = SearchConfig {
        max_depth: depth,
        max_routes,
        forbidden_elements: elem_symbols_to_mask(avoid),
        required_element_present: elem_symbols_to_mask(require),
        route_constraints,
        ..Default::default()
    };
    budget.apply(&mut config);
    let (mut routes, stats, termination) = match run_search(engine, smiles, &config, &budget) {
        Ok(result) => result,
        Err(error) => return ToolOutcome::error(error),
    };

    // Ordering-only preference, the one clause that is not an eligibility
    // test: it reorders the eligible set and never removes a route.
    if !prefer_fams.is_empty() {
        routes.sort_by_key(|route| {
            let has = route.steps.iter().any(|step| {
                step.reaction_family
                    .as_deref()
                    .is_some_and(|family| prefer_fams.iter().any(|preferred| preferred == family))
            });
            u8::from(!has) // preferred first (0), others after (1)
        });
    }

    let budget_note = budget_summary(&stats, termination);
    let stop_reasons = budget_stop_reasons(&stats, termination);
    let (structured_routes, id_lines) = store_routes(
        store,
        smiles,
        "plan_with_constraints",
        routes.iter().enumerate().map(|(i, r)| (i + 1, r)),
    );
    let mut applied = budget.to_json();
    applied["depth"] = json!(depth);
    applied["max_routes"] = json!(max_routes);
    applied["constraints"] = applied_constraints;
    let mut search_json = structured_search(
        &routes,
        &stop_reasons,
        max_routes,
        stats.nodes_expanded,
        applied,
    );
    search_json["constraint_rejections"] = json!({
        "rejected": stats.route_constraints.rejected,
        "by_clause": stats
            .route_constraints
            .by_clause
            .iter()
            .map(|(clause, count)| (clause.to_string(), json!(count)))
            .collect::<serde_json::Map<String, Value>>(),
    });
    let structured = json!({
        "target": smiles,
        "routes": structured_routes,
        "search": search_json,
    });
    if routes.is_empty() {
        let rejected = stats.route_constraints.rejected;
        if rejected > 0 {
            let clauses = stats
                .route_constraints
                .by_clause
                .iter()
                .map(|(clause, count)| format!("{clause}={count}"))
                .collect::<Vec<_>>()
                .join(", ");
            return ToolOutcome::ok_structured(
                format!(
                    "{budget_note}No routes found for {smiles} matching the given constraints. \
                     {rejected} complete route(s) were found and rejected by the \
                     constraints ({clauses}); the search was not cut short by them."
                ),
                structured,
            );
        }
        return ToolOutcome::ok_structured(
            format!("{budget_note}No routes found for {smiles} matching the given constraints."),
            structured,
        );
    }
    let mut text = format!(
        "{budget_note}Target: {smiles}\nRoutes after constraints: {}\n\n",
        routes.len()
    );
    for (i, route) in routes.iter().enumerate() {
        text.push_str(&format_route_tree(route, smiles, i + 1));
        text.push_str(&id_lines[i]);
        text.push_str(&format!(
            "  confidence={:.2}  success_P={:.2}  cost={:.2}  BBs: {}\n\n",
            route.confidence,
            route.success_probability,
            route.route_cost,
            route.building_blocks.join(", ")
        ));
    }
    if stats.route_constraints.rejected > 0 {
        text.push_str(&format!(
            "Rejected by constraints during search: {}\n",
            stats.route_constraints.rejected
        ));
    }
    ToolOutcome::ok_structured(text, structured)
}

fn handle_find_pareto_routes(smiles: &str, args: &Value, store: &mut RouteStore) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 10) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let obj_spec = args["objectives"]
        .as_str()
        .unwrap_or("cost:min,success_probability:max,steps:min");

    let budget = match SearchBudget::from_args(args) {
        Ok(budget) => budget,
        Err(error) => return ToolOutcome::error(error),
    };

    let engine = search_engine();
    let mut config = SearchConfig {
        max_depth: depth,
        max_routes,
        ..Default::default()
    };
    budget.apply(&mut config);
    let (routes, stats, termination) = match run_search(engine, smiles, &config, &budget) {
        Ok(result) => result,
        Err(error) => return ToolOutcome::error(error),
    };
    let budget_note = budget_summary(&stats, termination);
    let stop_reasons = budget_stop_reasons(&stats, termination);
    let mut applied = budget.to_json();
    applied["depth"] = json!(depth);
    applied["max_routes"] = json!(max_routes);
    applied["objectives"] = json!(obj_spec);
    let mut search_json = structured_search(
        &routes,
        &stop_reasons,
        max_routes,
        stats.nodes_expanded,
        applied,
    );
    if routes.is_empty() {
        search_json["pareto_front_size"] = json!(0);
        return ToolOutcome::ok_structured(
            format!("{budget_note}No routes found for {smiles}."),
            json!({"target": smiles, "routes": [], "search": search_json}),
        );
    }

    // ponytail: duplicated from main.rs — lift to lib if a 3rd caller appears.
    let objs = mcp_parse_objectives(obj_spec);
    let front = mcp_pareto_front(&routes, &objs);
    search_json["pareto_front_size"] = json!(front.len());

    let (mut structured_routes, id_lines) = store_routes(
        store,
        smiles,
        "find_pareto_routes",
        front
            .iter()
            .enumerate()
            .map(|(rank, &idx)| (rank + 1, &routes[idx])),
    );
    let mut text = format!(
        "{budget_note}Target: {smiles}\nSearched: {} routes  Pareto front: {} routes\nObjectives: {}\n\n",
        routes.len(),
        front.len(),
        obj_spec
    );
    for (rank, &idx) in front.iter().enumerate() {
        let r = &routes[idx];
        let label = mcp_tradeoff_label(idx, &front, &routes, &objs);
        structured_routes[rank]["overall_rank"] = json!(idx + 1);
        structured_routes[rank]["tradeoff"] = json!(label);
        text.push_str(&format!(
            "Route {} (#{} overall){}\n  cost={:.2}  success_P={:.2}  steps={}  confidence={:.2}\n  BBs: {}\n{}\n",
            rank + 1, idx + 1,
            label.map(|l| format!("  [{l}]")).unwrap_or_default(),
            r.route_cost, r.success_probability, r.steps.len(), r.confidence,
            r.building_blocks.join(", "),
            id_lines[rank],
        ));
    }
    ToolOutcome::ok_structured(
        text,
        json!({"target": smiles, "routes": structured_routes, "search": search_json}),
    )
}

// Pareto helpers (duplicated from main.rs — see ponytail comment above)
fn mcp_parse_objectives(spec: &str) -> Vec<(u8, bool)> {
    // Encoding: field as u8 index, direction as bool (true=min)
    // 0=cost 1=success_prob 2=steps 3=depth 4=confidence 5=convergency 6=atom_economy
    spec.split(',')
        .filter_map(|part| {
            let (f, d) = part.trim().split_once(':')?;
            let field = match f.trim() {
                "cost" => 0u8,
                "success_probability" | "success" => 1,
                "steps" => 2,
                "depth" => 3,
                "confidence" => 4,
                "convergency" => 5,
                "atom_economy" => 6,
                _ => return None,
            };
            let minimize = d.trim() == "min";
            Some((field, minimize))
        })
        .collect()
}

/// Route-level atom-economy objective: `None` (not evaluable) as soon as any
/// step isn't `Normal`, rather than silently averaging over only the
/// evaluable steps and hiding the rest (Issue #79 review round 2; mirrors
/// main.rs's `atom_economy_objective`, ported from `src/bin/mcp.rs`'s
/// pre-refactor fix in `de7e6d7` -- this module didn't exist yet when that
/// fix landed on `master`).
fn mcp_atom_economy_objective(r: &search::Route) -> Option<f64> {
    if r.steps.is_empty()
        || r.steps
            .iter()
            .any(|s| s.atom_economy_status != search::AtomEconomyStatus::Normal)
    {
        return None;
    }
    let sum: f64 = r
        .steps
        .iter()
        .map(|s| s.atom_economy.expect("Normal must carry a value"))
        .sum();
    Some(sum / r.steps.len() as f64)
}

/// `None` for every field means "not evaluable"; only atom_economy (field 6)
/// can currently produce one. Every other field is always `Some`.
fn mcp_obj_val(r: &search::Route, field: u8) -> Option<f64> {
    match field {
        0 => Some(r.route_cost),
        1 => Some(r.success_probability),
        2 => Some(r.steps.len() as f64),
        3 => Some(r.depth as f64),
        4 => Some(r.confidence),
        5 => Some(r.convergency),
        _ => mcp_atom_economy_objective(r),
    }
}

/// Compares `b`'s value against `a`'s, returning `(b_is_better, b_is_worse)`.
/// A `None` (not-evaluable) value is always worse than any `Some` value,
/// regardless of direction -- evaluable beats non-evaluable, never
/// converted to 0 or ±infinity. Two `None`s tie.
fn mcp_obj_compare(minimize: bool, a: Option<f64>, b: Option<f64>) -> (bool, bool) {
    match (a, b) {
        (None, None) => (false, false),
        (Some(_), None) => (false, true),
        (None, Some(_)) => (true, false),
        (Some(va), Some(vb)) => {
            if minimize {
                (vb < va, vb > va)
            } else {
                (vb > va, vb < va)
            }
        }
    }
}

fn mcp_pareto_front(routes: &[search::Route], objs: &[(u8, bool)]) -> Vec<usize> {
    (0..routes.len())
        .filter(|&i| {
            !(0..routes.len()).any(|j| {
                if j == i {
                    return false;
                }
                let mut all_no_worse = true;
                let mut any_better = false;
                for &(f, minimize) in objs {
                    let va = mcp_obj_val(&routes[i], f);
                    let vb = mcp_obj_val(&routes[j], f);
                    let (b_better, b_worse) = mcp_obj_compare(minimize, va, vb);
                    if b_worse {
                        all_no_worse = false;
                    }
                    if b_better {
                        any_better = true;
                    }
                }
                all_no_worse && any_better
            })
        })
        .collect()
}

fn mcp_tradeoff_label(
    idx: usize,
    front: &[usize],
    routes: &[search::Route],
    objs: &[(u8, bool)],
) -> Option<String> {
    let names = [
        "cheapest",
        "most_reliable",
        "shortest",
        "shallowest",
        "highest_confidence",
        "most_convergent",
        "best_atom_economy",
    ];
    let mut labels = Vec::new();
    for &(f, minimize) in objs {
        let my = mcp_obj_val(&routes[idx], f);
        // A route whose own value on this objective isn't evaluable is
        // never the unique best on it, even on a singleton front.
        if my.is_none() {
            continue;
        }
        if front.iter().filter(|&&j| j != idx).all(|&j| {
            let o = mcp_obj_val(&routes[j], f);
            mcp_obj_compare(minimize, o, my).0
        }) && let Some(name) = names.get(f as usize)
        {
            labels.push(*name);
        }
    }
    if labels.is_empty() {
        None
    } else {
        Some(labels.join("_and_"))
    }
}

/// What `validate_route` does *not* judge, listed in every result so an
/// agent never reads a structural PASS as experimental feasibility.
const VALIDATION_NOT_EVALUATED: &[&str] = &[
    "forward_reaction_feasibility",
    "reaction_conditions",
    "regio_and_stereo_selectivity",
    "yield",
    "safety_and_hazards",
    "price_and_lead_time",
];

fn canonical_or_none(smiles: &str) -> Option<String> {
    chem_env::mol_from_smiles(smiles)
        .ok()
        .map(|mol| chem_env::to_canonical(&mol))
}

/// Structural checks on one concrete route. Every check listed here is
/// actually run; anything else is in [`VALIDATION_NOT_EVALUATED`].
fn validate_concrete_route(
    target: &str,
    route: &Route,
    env: &chem_env::ChemEnv,
) -> (String, Value) {
    let mut checks: Vec<Value> = Vec::new();
    let mut check = |name: &str, passed: bool, detail: String| {
        checks.push(json!({"name": name, "passed": passed, "detail": detail}));
        passed
    };

    let unparseable: Vec<&str> = route
        .steps
        .iter()
        .flat_map(|step| {
            std::iter::once(step.target.as_str()).chain(step.precursors.iter().map(String::as_str))
        })
        .chain(std::iter::once(target))
        .filter(|smiles| canonical_or_none(smiles).is_none())
        .collect();
    let parse_ok = check(
        "smiles_parse",
        unparseable.is_empty(),
        if unparseable.is_empty() {
            "every step SMILES parses".to_string()
        } else {
            format!("unparseable: {}", unparseable.join(", "))
        },
    );

    let target_canon = canonical_or_none(target);
    let root_ok = match route.steps.first() {
        None => true,
        Some(root) => target_canon.is_some() && canonical_or_none(&root.target) == target_canon,
    };
    check(
        "root_matches_target",
        root_ok,
        if root_ok {
            "the first step makes the requested target".to_string()
        } else {
            "the first step's product is not the requested target".to_string()
        },
    );

    // Every non-root step must make a precursor of an earlier step.
    let mut dangling = Vec::new();
    for (i, step) in route.steps.iter().enumerate().skip(1) {
        let made = canonical_or_none(&step.target);
        let used = route.steps[..i].iter().any(|earlier| {
            earlier
                .precursors
                .iter()
                .any(|p| made.is_some() && canonical_or_none(p) == made)
        });
        if !used {
            dangling.push(format!("step {}", i + 1));
        }
    }
    check(
        "step_connectivity",
        dangling.is_empty(),
        if dangling.is_empty() {
            "every intermediate is consumed by an earlier step".to_string()
        } else {
            format!("not consumed by any earlier step: {}", dangling.join(", "))
        },
    );

    let mut steps_json = Vec::with_capacity(route.steps.len());
    let mut all_balanced = true;
    for (i, step) in route.steps.iter().enumerate() {
        let ok = step_balanced(&step.target, &step.precursors);
        all_balanced &= ok;
        steps_json.push(json!({
            "step": i + 1,
            "target": step.target,
            "precursors": step.precursors,
            "atom_balanced": ok,
        }));
    }
    check(
        "atom_balance",
        all_balanced,
        "per step: product molecular weight <= sum of precursor molecular weights".to_string(),
    );

    let leaves: Vec<&str> = if route.steps.is_empty() {
        vec![target]
    } else {
        route.building_blocks.iter().map(String::as_str).collect()
    };
    let not_in_stock: Vec<&str> = leaves
        .iter()
        .copied()
        .filter(|smiles| {
            !chem_env::mol_from_smiles(smiles).is_ok_and(|mol| env.is_building_block(&mol))
        })
        .collect();
    check(
        "starting_materials_in_stock",
        not_in_stock.is_empty(),
        if not_in_stock.is_empty() {
            format!(
                "all {} starting material(s) are in the loaded stock",
                leaves.len()
            )
        } else {
            format!("not in the loaded stock: {}", not_in_stock.join(", "))
        },
    );

    let passed = parse_ok && checks.iter().all(|c| c["passed"] == true);
    let mut text = format!(
        "Target: {target}\nValidating route ({} step(s)):\n\n",
        route.steps.len()
    );
    for step in &steps_json {
        text.push_str(&format!(
            "Step {}: {} → [{}]  atom_balance={}\n",
            step["step"],
            step["target"].as_str().unwrap_or_default(),
            step["precursors"]
                .as_array()
                .map(|p| p
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default(),
            if step["atom_balanced"] == true {
                "✓"
            } else {
                "✗ FAIL"
            },
        ));
    }
    text.push_str("\nChecks performed:\n");
    for c in &checks {
        text.push_str(&format!(
            "  {} {}: {}\n",
            if c["passed"] == true { "✓" } else { "✗" },
            c["name"].as_str().unwrap_or_default(),
            c["detail"].as_str().unwrap_or_default()
        ));
    }
    text.push_str(&format!(
        "Not evaluated: {}\n\nOverall: {}  confidence={:.2}  success_probability={:.2}",
        VALIDATION_NOT_EVALUATED.join(", "),
        if passed {
            "PASS ✓ (structural checks only)"
        } else {
            "FAIL ✗"
        },
        route.confidence,
        route.success_probability,
    ));
    let structured = json!({
        "verdict": if passed { "pass" } else { "fail" },
        "all_atom_balanced": all_balanced,
        "confidence": route.confidence,
        "success_probability": route.success_probability,
        "steps": steps_json,
        "checks": checks,
        "checks_performed": checks.iter().map(|c| c["name"].clone()).collect::<Vec<_>>(),
        "not_evaluated": VALIDATION_NOT_EVALUATED,
    });
    (text, structured)
}

fn handle_validate_route(smiles: &str, args: &Value, store: &mut RouteStore) -> ToolOutcome {
    let selected = match resolve_route_id(smiles, args, store) {
        Ok(selected) => selected,
        Err(error) => return error,
    };
    let engine = search_engine();
    if let Some(stored) = selected {
        let (text, mut structured) =
            validate_concrete_route(&stored.target, &stored.route, engine.env());
        structured["routes_found"] = json!(1);
        structured["source"] = json!("route_id");
        structured["route"] = structured_stored_route(1, &stored);
        return ToolOutcome::ok_structured(
            format!(
                "route_id: {}\nroute_hash: {}\n{text}",
                stored.route_id, stored.route_hash
            ),
            structured,
        );
    }
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let config = SearchConfig {
        max_depth: depth,
        max_routes: 1,
        ..Default::default()
    };
    note_search();
    let (routes, _) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };
    let Some(route) = routes.first() else {
        return ToolOutcome::ok_structured(
            format!("No routes found for {smiles}."),
            json!({"routes_found": 0, "source": "search"}),
        );
    };
    let (structured_routes, id_lines) =
        store_routes(store, smiles, "validate_route", std::iter::once((1, route)));
    let (text, mut structured) = validate_concrete_route(smiles, route, engine.env());
    structured["routes_found"] = json!(routes.len());
    structured["source"] = json!("search");
    structured["route"] = structured_routes[0].clone();
    ToolOutcome::ok_structured(format!("{}{text}", id_lines[0]), structured)
}

/// `audit_route`: audits an externally produced route export, passed inline.
///
/// Deliberately separate from the route store: an audited route is never
/// stored, so `route_id`-based tools keep operating only on routes this
/// session produced itself. No filesystem access and no default stock: the
/// stock is exactly what the caller supplies, so an absent stock is reported
/// as `StockNotProvided` rather than silently checked against a built-in set.
fn handle_audit_route(_smiles: &str, args: &Value, _store: &mut RouteStore) -> ToolOutcome {
    let Some(route) = args["route"].as_str() else {
        return ToolOutcome::error("missing required argument: route");
    };
    let format = args["format"].as_str().unwrap_or("auto");
    let policy_name = args["policy"].as_str().unwrap_or("standard");
    let stock_text = args["stock"].as_str().unwrap_or("");
    if let Err(e) = crate::bridge::validate_audit_text_inputs(route, stock_text) {
        return ToolOutcome::error(format!("{e:#}"));
    }
    let policy = match policy_name.parse::<crate::bridge::AuditPolicy>() {
        Ok(policy) => policy,
        Err(e) => return ToolOutcome::error(e),
    };
    let stock =
        (!stock_text.trim().is_empty()).then(|| crate::bridge::parse_stock_text(stock_text));
    let rules = chem_env::default_rules();
    let report = match crate::bridge::build_audit_route_report_with_policy(
        route,
        format,
        stock.as_ref(),
        &rules,
        policy,
    ) {
        Ok(report) => report,
        Err(e) => return ToolOutcome::error(format!("{e:#}")),
    };
    let structured = match serde_json::to_value(&report) {
        Ok(value) => value,
        Err(e) => return ToolOutcome::error(format!("could not serialize audit report: {e}")),
    };
    let summary = &report.summary;
    let mut text = format!(
        "{} routes audited ({} policy): {} pass, {} fail, {} partial",
        summary.routes_total, policy_name, summary.pass, summary.fail, summary.partial
    );
    if stock.is_none() {
        text.push_str("\nNo stock supplied: the stock check was not evaluated.");
    }
    text.push_str(
        "\nAn audit verdict is not a claim that the synthesis will work in the laboratory.",
    );
    ToolOutcome::ok_structured(text, structured)
}

fn route_diversity(routes: &[Route]) -> f64 {
    if routes.len() < 2 {
        return 0.0;
    }
    let mut total_sim = 0.0;
    let mut count = 0usize;
    for i in 0..routes.len() {
        for j in (i + 1)..routes.len() {
            let a: std::collections::HashSet<&str> = routes[i]
                .building_blocks
                .iter()
                .map(|s| s.as_str())
                .collect();
            let b: std::collections::HashSet<&str> = routes[j]
                .building_blocks
                .iter()
                .map(|s| s.as_str())
                .collect();
            let inter = a.intersection(&b).count();
            let union = a.len() + b.len() - inter;
            total_sim += if union == 0 {
                1.0
            } else {
                inter as f64 / union as f64
            };
            count += 1;
        }
    }
    1.0 - (total_sim / count as f64)
}

fn handle_estimate_diversity(smiles: &str, args: &Value, _store: &mut RouteStore) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let engine = search_engine();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        ..Default::default()
    };

    note_search();
    let (routes, _) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };

    if routes.is_empty() {
        return ToolOutcome::ok_structured(
            format!("No routes found for {smiles}."),
            json!({"routes_found": 0}),
        );
    }
    let diversity = route_diversity(&routes);
    let chemical_idea_cds = crate::diversity::template_disconnection_cds(&routes);
    let mut text = format!(
        "Target: {smiles}\nRoutes found: {}  Route diversity: {:.3}\nChemical-idea CDS (template proxy): {:.3}\n\n",
        routes.len(),
        diversity,
        chemical_idea_cds
    );
    text.push_str(if diversity > 0.5 {
        "High diversity — multiple distinct synthetic strategies available.\n"
    } else if diversity > 0.0 {
        "Moderate diversity — routes share some building blocks.\n"
    } else {
        "Low diversity — all routes use the same building blocks.\n"
    });
    text.push_str("\nBuilding block sets per route:\n");
    let mut bb_sets = Vec::with_capacity(routes.len());
    for (i, route) in routes.iter().enumerate() {
        text.push_str(&format!(
            "  Route {}: [{}]\n",
            i + 1,
            route.building_blocks.join(", ")
        ));
        bb_sets.push(route.building_blocks.clone());
    }
    ToolOutcome::ok_structured(
        text,
        json!({
            "routes_found": routes.len(),
            "diversity": diversity,
            "chemical_idea_cds": chemical_idea_cds,
            "building_block_sets": bb_sets,
        }),
    )
}

fn handle_diagnose_failure(smiles: &str, args: &Value, _store: &mut RouteStore) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let engine = search_engine();
    let config = SearchConfig {
        max_depth: depth,
        max_routes: 1,
        ..Default::default()
    };
    note_search();
    let (routes, stats) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };

    if !routes.is_empty() {
        return ToolOutcome::ok_structured(
            format!(
                "Routes found for {smiles} — no failure to diagnose. Use find_routes to see them."
            ),
            json!({"routes_found": routes.len()}),
        );
    }

    let mut causes: Vec<&str> = Vec::new();
    let mut suggestions: Vec<String> = Vec::new();

    if stats.stock_hits == 0 {
        causes.push("no building block in the default stock matched any search node");
        suggestions
            .push("provide a larger stock file via the building_blocks server config".to_string());
    }
    if stats.max_depth_reached {
        causes.push("search depth exhausted before reaching building blocks");
        suggestions.push(format!("retry with depth={}", depth + 2));
    }
    if stats.beam_limit_hit {
        causes.push("beam width was too narrow — promising nodes were pruned");
        suggestions.push("retry find_routes with a larger beam_width (e.g. 200)".to_string());
    }
    if stats.matched_templates < 5 {
        causes.push("very few templates matched the target structure");
        suggestions.push(
            "the target may contain unusual functional groups not covered by current templates"
                .to_string(),
        );
    }
    if causes.is_empty() {
        causes.push("unknown — search exhausted without finding a route");
        suggestions.push("try increasing depth, or check whether the SMILES is valid".to_string());
    }

    let text = format!(
        "Diagnosis for: {smiles}\nSearch stats: nodes_expanded={}, matched_templates={}, stock_hits={}\n\nLikely causes:\n{}\n\nSuggestions:\n{}",
        stats.nodes_expanded,
        stats.matched_templates,
        stats.stock_hits,
        causes
            .iter()
            .map(|c| format!("  • {c}"))
            .collect::<Vec<_>>()
            .join("\n"),
        suggestions
            .iter()
            .enumerate()
            .map(|(i, s)| format!("  {}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    ToolOutcome::ok_structured(
        text,
        json!({
            "routes_found": 0,
            "nodes_expanded": stats.nodes_expanded,
            "matched_templates": stats.matched_templates,
            "stock_hits": stats.stock_hits,
            "causes": causes,
            "suggestions": suggestions,
        }),
    )
}

// ---------------------------------------------------------------------
// Legacy (2024-11-05) input schemas. Wire envelopes stay compatible, while
// additive RENKIN capabilities are advertised here as they are added. Any
// edit must be re-verified against the legacy transcript fixture.
// ---------------------------------------------------------------------

fn legacy_schema_find_routes() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max retrosynthesis depth (default: 5)"},
            "max_routes": {"type": "integer", "description": "Routes to return (default: 5)"},
            "avoid_elements": {"type": "string", "description": "Comma-separated elements to exclude from BBs (e.g. \"Br,I\")"},
            "require_elements": {"type": "string", "description": "Elements that must appear in ≥1 building block (e.g. \"B\")"},
            "search_mode": {"type": "string", "enum": ["standard", "coverage"], "description": "Search mode (default: standard). Coverage runs Stage 2 only when Stage 1 finds no route."},
            "coverage_templates": {"type": "string", "description": "Stage-2 template file; required when search_mode is coverage. Invalid or empty files fail loudly."},
            "coverage_timeout_secs": {"type": "integer", "minimum": 1, "description": "Optional cooperative Stage-2 timeout in seconds."},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Optional cooperative timeout for standard search, in seconds."},
            "candidate_trace_limit": {"type": "integer", "minimum": 0, "description": "Optional maximum number of candidate-level crowd-out trace records; adds a diagnostic section to the response."},
            "beam_width": {"type": "integer", "description": "Beam search width; 0 (default) is the unlimited A* frontier"},
            "max_expansions": {"type": "integer", "minimum": 1, "description": "Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout"},
            "max_tree_size": {"type": "integer", "minimum": 1, "description": "Stop once this many search nodes exist (SynPlanner max_tree_size); a deterministic memory bound"},
            "max_branching": {"type": "integer", "minimum": 1, "description": "Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)"},
            "exclude_target_from_stock": {"type": "boolean", "description": "Never treat the target itself as stock, so an in-stock target still gets synthesis routes"}
        },
        "required": ["smiles"]
    })
}

fn legacy_schema_validate_route() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES (searches, then validates the top route)"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"},
            "route_id": {"type": "string", "description": "A route_id returned earlier in this session by find_routes, plan_with_constraints, find_pareto_routes, validate_route or explain_route. Works on that exact route without searching again; use instead of smiles."}
        },
        "oneOf": [{"required": ["smiles"]}, {"required": ["route_id"]}]
    })
}

fn legacy_schema_audit_route() -> Value {
    json!({
        "type": "object",
        "properties": {
            "route": {"type": "string", "description": "Route-export JSON text from RENKIN, AiZynthFinder, Syntheseus or SynPlanner (not a file path; gzip is not accepted)"},
            "format": {"type": "string", "description": "auto (default), renkin, interchange, aizynthfinder, syntheseus or synplanner"},
            "policy": {"type": "string", "description": "informational, standard (default) or strict"},
            "stock": {"type": "string", "description": "Optional stock as text, one SMILES per line (an optional name may follow). Without it the stock check is not evaluated."}
        },
        "required": ["route"]
    })
}

fn modern_schema_audit_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "route": {"type": "string", "description": "Route-export JSON text from RENKIN, AiZynthFinder, Syntheseus or SynPlanner (not a file path; gzip is not accepted)"},
            "format": {"type": "string", "enum": ["auto", "renkin", "interchange", "aizynthfinder", "syntheseus", "synplanner"], "description": "Default auto"},
            "policy": {"type": "string", "enum": ["informational", "standard", "strict"], "description": "Default standard; policy never hides a finding, it only changes how the verdict is derived"},
            "stock": {"type": "string", "description": "Optional stock as text, one SMILES per line (an optional name may follow). Without it the stock check is not evaluated."}
        },
        "required": ["route"],
        "additionalProperties": false
    })
}

fn output_schema_audit_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "summary": {
                "type": "object",
                "properties": {
                    "routes_total": {"type": "integer"},
                    "pass": {"type": "integer"},
                    "fail": {"type": "integer"},
                    "partial": {"type": "integer"}
                },
                "required": ["routes_total", "pass", "fail", "partial"]
            },
            "routes": {"type": "array", "items": {"type": "object"}},
            "audit_manifest": {"type": "object"}
        },
        "required": ["summary", "routes", "audit_manifest"]
    })
}

fn legacy_schema_explain_route() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES (searches, then explains the top route(s))"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"},
            "max_routes": {"type": "integer", "description": "Routes to explain (default: 1)"},
            "route_id": {"type": "string", "description": "A route_id returned earlier in this session by find_routes, plan_with_constraints, find_pareto_routes, validate_route or explain_route. Works on that exact route without searching again; use instead of smiles."}
        },
        "oneOf": [{"required": ["smiles"]}, {"required": ["route_id"]}]
    })
}

fn legacy_schema_find_pareto_routes() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"},
            "max_routes": {"type": "integer", "description": "Routes to search before computing Pareto front (default: 10)"},
            "objectives": {"type": "string", "description": "Comma-separated objectives, e.g. \"cost:min,success_probability:max,steps:min\" (default)"},
            "beam_width": {"type": "integer", "description": "Beam search width; 0 (default) is the unlimited A* frontier"},
            "max_expansions": {"type": "integer", "minimum": 1, "description": "Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout"},
            "max_tree_size": {"type": "integer", "minimum": 1, "description": "Stop once this many search nodes exist (SynPlanner max_tree_size); a deterministic memory bound"},
            "max_branching": {"type": "integer", "minimum": 1, "description": "Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)"},
            "exclude_target_from_stock": {"type": "boolean", "description": "Never treat the target itself as stock, so an in-stock target still gets synthesis routes"},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Optional cooperative wall-clock budget in seconds; routes found before the deadline are returned"}
        },
        "required": ["smiles"]
    })
}

fn legacy_schema_plan_with_constraints() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"},
            "max_routes": {"type": "integer", "description": "Max routes to return (default: 5)"},
            "avoid_elements": {"type": "string", "description": "Comma-separated elements to ban from BBs (e.g. \"Br,I\")"},
            "require_elements": {"type": "string", "description": "Elements that must appear in ≥1 BB (e.g. \"B\")"},
            "avoid_building_blocks": {"type": "string", "description": "Comma-separated canonical building-block SMILES to exclude from route leaves"},
            "require_building_blocks": {"type": "string", "description": "Comma-separated canonical building-block SMILES; each route must contain at least one"},
            "max_steps": {"type": "integer", "description": "Maximum number of synthesis steps per route"},
            "max_route_cost": {"type": "number", "description": "Maximum computed route cost (inclusive)"},
            "min_confidence": {"type": "number", "description": "Minimum template confidence [0,1]"},
            "min_success_probability": {"type": "number", "description": "Minimum route success probability [0,1]"},
            "require_reaction_families": {"type": "string", "description": "Comma-separated reaction families; at least one must occur in each returned route"},
            "avoid_reaction_families": {"type": "string", "description": "Comma-separated reaction families; routes containing any are excluded"},
            "prefer_reaction_families": {"type": "string", "description": "Comma-separated reaction families to rank first (e.g. \"amide_coupling,suzuki_retro\")"},
            "beam_width": {"type": "integer", "description": "Beam search width; 0 (default) is the unlimited A* frontier"},
            "max_expansions": {"type": "integer", "minimum": 1, "description": "Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout"},
            "max_tree_size": {"type": "integer", "minimum": 1, "description": "Stop once this many search nodes exist (SynPlanner max_tree_size); a deterministic memory bound"},
            "max_branching": {"type": "integer", "minimum": 1, "description": "Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)"},
            "exclude_target_from_stock": {"type": "boolean", "description": "Never treat the target itself as stock, so an in-stock target still gets synthesis routes"},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Optional cooperative wall-clock budget in seconds; routes found before the deadline are returned"}
        },
        "required": ["smiles"]
    })
}

fn legacy_schema_estimate_diversity() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "max_routes": {"type": "integer", "description": "Number of routes to compare (default: 5)"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"}
        },
        "required": ["smiles"]
    })
}

fn legacy_schema_diagnose_failure() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"}
        },
        "required": ["smiles"]
    })
}

// ---------------------------------------------------------------------
// Modern (2026-07-28) input/output schemas — JSON Schema 2020-12,
// additionalProperties: false, numeric bounds matched by
// `validate_modern_args` (called before every modern tools/call).
// Bounds are only added where the codebase already documents them
// (depth, max_routes per this PR's spec; min_confidence /
// min_success_probability from their pre-existing "[0,1]" docstrings).
// ---------------------------------------------------------------------

const SCHEMA_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

fn depth_prop(default: u64) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": 20, "default": default, "description": format!("Max search depth (default: {default})")})
}

fn max_routes_prop(default: u64, description: &str) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": 100, "default": default, "description": description})
}

fn smiles_prop() -> Value {
    json!({"type": "string", "description": "Target molecule SMILES"})
}

fn modern_schema_find_routes() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5),
            "max_routes": max_routes_prop(5, "Routes to return (default: 5)"),
            "avoid_elements": {"type": "string", "description": "Comma-separated elements to exclude from BBs (e.g. \"Br,I\")"},
            "require_elements": {"type": "string", "description": "Elements that must appear in ≥1 building block (e.g. \"B\")"},
            "search_mode": {"type": "string", "enum": ["standard", "coverage"], "description": "Search mode (default: standard). Coverage runs Stage 2 only when Stage 1 finds no route."},
            "coverage_templates": {"type": "string", "description": "Stage-2 template file; required when search_mode is coverage. Invalid or empty files fail loudly."},
            "coverage_timeout_secs": {"type": "integer", "minimum": 1, "description": "Optional cooperative Stage-2 timeout in seconds."},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Optional cooperative timeout for standard search, in seconds."},
            "candidate_trace_limit": {"type": "integer", "minimum": 0, "maximum": search::MAX_CANDIDATE_TRACE, "description": "Optional maximum number of candidate-level crowd-out trace records; adds a diagnostic section to the response."},
            "beam_width": {"type": "integer", "description": "Beam search width; 0 (default) is the unlimited A* frontier"},
            "max_expansions": {"type": "integer", "minimum": 1, "description": "Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout"},
            "max_tree_size": {"type": "integer", "minimum": 1, "description": "Stop once this many search nodes exist (SynPlanner max_tree_size); a deterministic memory bound"},
            "max_branching": {"type": "integer", "minimum": 1, "description": "Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)"},
            "exclude_target_from_stock": {"type": "boolean", "description": "Never treat the target itself as stock, so an in-stock target still gets synthesis routes"}
        },
        "required": ["smiles"],
        "additionalProperties": false
    })
}

fn route_id_prop() -> Value {
    json!({"route_id": {"type": "string", "description": "A route_id returned earlier in this session by find_routes, plan_with_constraints, find_pareto_routes, validate_route or explain_route. Works on that exact route without searching again; use instead of smiles."}})["route_id"].clone()
}

fn modern_schema_validate_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5),
            "route_id": route_id_prop()
        },
        "oneOf": [{"required": ["smiles"]}, {"required": ["route_id"]}],
        "additionalProperties": false
    })
}

fn route_object_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "rank": {"type": "integer", "description": "1-based position in this response"},
            "route_id": {"type": ["string", "null"], "description": "Session-scoped id for validate_route / explain_route; null only if the route exceeded the session store size"},
            "route_hash": {"type": "string", "description": "sha256 over the route's canonical JSON; identical wherever this route is returned"},
            "target": {"type": "string"},
            "num_steps": {"type": "integer"},
            "target_in_stock": {"type": "boolean", "description": "true for the zero-step route: the target itself is a stock building block"},
            "depth": {"type": "integer"},
            "score": {"type": "number"},
            "route_cost": {"type": "number"},
            "confidence": {"type": "number"},
            "success_probability": {"type": "number"},
            "starting_materials": {"type": "array", "items": {"type": "string"}},
            "steps": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "index": {"type": "integer"},
                        "target": {"type": "string"},
                        "precursors": {"type": "array", "items": {"type": "string"}},
                        "rule": {"type": "string"},
                        "template_id": {"type": "string"},
                        "reaction_family": {"type": ["string", "null"]},
                        "step_confidence": {"type": "number"}
                    },
                    "required": ["index", "target", "precursors", "template_id"]
                }
            }
        },
        "required": ["rank", "route_id", "route_hash", "target", "num_steps", "target_in_stock", "starting_materials", "steps"]
    })
}

fn search_section_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "outcome": {
                "type": "string",
                "enum": ["target_in_stock", "routes_found", "no_route_search_exhausted", "no_route_budget_exhausted"],
                "description": "target_in_stock: a zero-step route is included. no_route_search_exhausted: the search finished without a route. no_route_budget_exhausted: a budget stopped it first."
            },
            "stop_reason": {"type": "string", "enum": ["budget", "max_routes_reached", "search_exhausted"]},
            "stopped_by_budget": {"type": "array", "items": {"type": "string"}, "description": "Which budgets ended the search (timeout_secs, max_expansions, max_tree_size, coverage_timeout_secs)"},
            "truncated_by_budget": {"type": "boolean"},
            "routes_returned": {"type": "integer"},
            "nodes_expanded": {"type": "integer"},
            "applied": {"type": "object", "description": "The search settings actually used; null budgets are unlimited"},
            "constraint_rejections": {"type": "object"},
            "pareto_front_size": {"type": "integer"}
        },
        "required": ["outcome", "stop_reason", "stopped_by_budget", "truncated_by_budget", "routes_returned", "applied"]
    })
}

/// Shared by find_routes, plan_with_constraints and find_pareto_routes.
fn output_schema_route_search() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "target": {"type": "string"},
            "routes": {"type": "array", "items": route_object_schema()},
            "search": search_section_schema()
        },
        "required": ["target", "routes", "search"]
    })
}

fn output_schema_explain_route() -> Value {
    let mut route = route_object_schema();
    route["properties"]["explanation"] = json!({"type": "string"});
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "target": {"type": "string"},
            "source": {"type": "string", "enum": ["route_id", "search"]},
            "routes": {"type": "array", "items": route}
        },
        "required": ["target", "source", "routes"]
    })
}

fn output_schema_validate_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "source": {"type": "string", "enum": ["route_id", "search"]},
            "routes_found": {"type": "integer"},
            "verdict": {"type": "string", "enum": ["pass", "fail"], "description": "Structural verdict over checks_performed only"},
            "route": route_object_schema(),
            "all_atom_balanced": {"type": "boolean"},
            "confidence": {"type": "number"},
            "success_probability": {"type": "number"},
            "checks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "passed": {"type": "boolean"},
                        "detail": {"type": "string"}
                    },
                    "required": ["name", "passed", "detail"]
                }
            },
            "checks_performed": {"type": "array", "items": {"type": "string"}},
            "not_evaluated": {"type": "array", "items": {"type": "string"}, "description": "Aspects this tool does not judge; a pass says nothing about them"},
            "steps": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "step": {"type": "integer"},
                        "target": {"type": "string"},
                        "precursors": {"type": "array", "items": {"type": "string"}},
                        "atom_balanced": {"type": "boolean"}
                    },
                    "required": ["step", "target", "precursors", "atom_balanced"]
                }
            }
        },
        "required": ["source", "routes_found"]
    })
}

fn modern_schema_explain_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5),
            "max_routes": max_routes_prop(1, "Routes to explain (default: 1)"),
            "route_id": route_id_prop()
        },
        "oneOf": [{"required": ["smiles"]}, {"required": ["route_id"]}],
        "additionalProperties": false
    })
}

fn modern_schema_find_pareto_routes() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5),
            "max_routes": max_routes_prop(10, "Routes to search before computing Pareto front (default: 10)"),
            "objectives": {"type": "string", "description": "Comma-separated objectives, e.g. \"cost:min,success_probability:max,steps:min\" (default)"},
            "beam_width": {"type": "integer", "description": "Beam search width; 0 (default) is the unlimited A* frontier"},
            "max_expansions": {"type": "integer", "minimum": 1, "description": "Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout"},
            "max_tree_size": {"type": "integer", "minimum": 1, "description": "Stop once this many search nodes exist (SynPlanner max_tree_size); a deterministic memory bound"},
            "max_branching": {"type": "integer", "minimum": 1, "description": "Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)"},
            "exclude_target_from_stock": {"type": "boolean", "description": "Never treat the target itself as stock, so an in-stock target still gets synthesis routes"},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Optional cooperative wall-clock budget in seconds; routes found before the deadline are returned"}
        },
        "required": ["smiles"],
        "additionalProperties": false
    })
}

fn modern_schema_plan_with_constraints() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5),
            "max_routes": max_routes_prop(5, "Max routes to return (default: 5)"),
            "avoid_elements": {"type": "string", "description": "Comma-separated elements to ban from BBs (e.g. \"Br,I\")"},
            "require_elements": {"type": "string", "description": "Elements that must appear in ≥1 BB (e.g. \"B\")"},
            "avoid_building_blocks": {"type": "string", "description": "Comma-separated canonical building-block SMILES to exclude from route leaves"},
            "require_building_blocks": {"type": "string", "description": "Comma-separated canonical building-block SMILES; each route must contain at least one"},
            "max_steps": {"type": "integer", "minimum": 1, "description": "Maximum number of synthesis steps per route"},
            "max_route_cost": {"type": "number", "minimum": 0, "description": "Maximum computed route cost (inclusive)"},
            "min_confidence": {"type": "number", "minimum": 0, "maximum": 1, "description": "Minimum template confidence [0,1]"},
            "min_success_probability": {"type": "number", "minimum": 0, "maximum": 1, "description": "Minimum route success probability [0,1]"},
            "require_reaction_families": {"type": "string", "description": "Comma-separated reaction families; at least one must occur in each returned route"},
            "avoid_reaction_families": {"type": "string", "description": "Comma-separated reaction families; routes containing any are excluded"},
            "prefer_reaction_families": {"type": "string", "description": "Comma-separated reaction families to rank first (e.g. \"amide_coupling,suzuki_retro\")"},
            "beam_width": {"type": "integer", "description": "Beam search width; 0 (default) is the unlimited A* frontier"},
            "max_expansions": {"type": "integer", "minimum": 1, "description": "Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout"},
            "max_tree_size": {"type": "integer", "minimum": 1, "description": "Stop once this many search nodes exist (SynPlanner max_tree_size); a deterministic memory bound"},
            "max_branching": {"type": "integer", "minimum": 1, "description": "Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)"},
            "exclude_target_from_stock": {"type": "boolean", "description": "Never treat the target itself as stock, so an in-stock target still gets synthesis routes"},
            "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Optional cooperative wall-clock budget in seconds; routes found before the deadline are returned"}
        },
        "required": ["smiles"],
        "additionalProperties": false
    })
}

fn modern_schema_estimate_diversity() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "max_routes": max_routes_prop(5, "Number of routes to compare (default: 5)"),
            "depth": depth_prop(5)
        },
        "required": ["smiles"],
        "additionalProperties": false
    })
}

fn output_schema_estimate_diversity() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "routes_found": {"type": "integer"},
            "diversity": {"type": "number"},
            "chemical_idea_cds": {"type": "number"},
            "building_block_sets": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}}
        },
        "required": ["routes_found"]
    })
}

fn modern_schema_diagnose_failure() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5)
        },
        "required": ["smiles"],
        "additionalProperties": false
    })
}

fn output_schema_diagnose_failure() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "routes_found": {"type": "integer"},
            "nodes_expanded": {"type": "integer"},
            "matched_templates": {"type": "integer"},
            "stock_hits": {"type": "integer"},
            "causes": {"type": "array", "items": {"type": "string"}},
            "suggestions": {"type": "array", "items": {"type": "string"}}
        },
        "required": ["routes_found"]
    })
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
        include_str!("../../tests/fixtures/aizynthfinder/v4.4.1/single_trees.json");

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
        let stock = include_str!("../../data/building_blocks.smi");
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
