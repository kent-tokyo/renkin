//! RENKIN tool definitions and business logic for the MCP server.
//!
//! Nothing in this module knows about JSON-RPC framing or protocol eras
//! (legacy 2024-11-05 vs. modern 2026-07-28) — handlers take `(smiles, args)`
//! and return a [`ToolOutcome`]; [`crate::mcp::protocol`] renders that into
//! the era-appropriate wire shape.

use crate::DEFAULT_BUILDING_BLOCKS;
use crate::chem_env::{self, elem_symbols_to_mask};
#[cfg(not(target_arch = "wasm32"))]
use crate::coverage_mode;
use crate::display::{explain_route, format_route_tree};
use crate::search::{self, Route, SearchConfig, SearchEngine};
use crate::validation::step_balanced;
use serde_json::{Value, json};
use std::sync::OnceLock;

/// The result of running a RENKIN tool, independent of wire era.
pub struct ToolOutcome {
    pub text: String,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl ToolOutcome {
    fn ok(text: String) -> Self {
        ToolOutcome {
            text,
            structured: None,
            is_error: false,
        }
    }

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

type ToolHandler = fn(smiles: &str, args: &Value) -> ToolOutcome;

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

/// Which budget, if any, ended the search -- so an agent can tell a complete
/// answer from a truncated one and knows which knob to raise.
fn budget_summary(stats: &search::SearchStats, termination: search::SearchTermination) -> String {
    let mut reasons: Vec<&str> = Vec::new();
    if termination == search::SearchTermination::DeadlineExceeded {
        reasons.push("timeout_secs");
    }
    if stats.expansion_limit_reached {
        reasons.push("max_expansions");
    }
    if stats.tree_size_limit_reached {
        reasons.push("max_tree_size");
    }
    if reasons.is_empty() {
        String::new()
    } else {
        format!("Search stopped by budget: {}\n\n", reasons.join(", "))
    }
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
        modern_output_schema: None,
        handler: handle_find_routes,
    },
    ToolDefinition {
        name: "validate_route",
        title: "Validate a retrosynthetic route",
        description: "Find the best retrosynthetic route for a target molecule and validate it: check atom balance of each step (target_MW ≤ Σ precursor_MW) and report confidence/probability scores.",
        legacy_input_schema: legacy_schema_validate_route,
        modern_input_schema: modern_schema_validate_route,
        modern_output_schema: Some(output_schema_validate_route),
        handler: handle_validate_route,
    },
    ToolDefinition {
        name: "explain_route",
        title: "Explain a retrosynthetic route",
        description: "Find retrosynthetic routes for a target and return a human-readable explanation of the top route(s): strengths, weaknesses, and per-step details derived from confidence, success_probability, atom_economy, and reaction_family.",
        legacy_input_schema: legacy_schema_explain_route,
        modern_input_schema: modern_schema_explain_route,
        modern_output_schema: None,
        handler: handle_explain_route,
    },
    ToolDefinition {
        name: "find_pareto_routes",
        title: "Find Pareto-optimal routes",
        description: "Find retrosynthetic routes for a target and return the Pareto-optimal subset across multiple objectives (route_cost, success_probability, steps, etc.). Each Pareto route is non-dominated — no other route is better on all objectives simultaneously.",
        legacy_input_schema: legacy_schema_find_pareto_routes,
        modern_input_schema: modern_schema_find_pareto_routes,
        modern_output_schema: None,
        handler: handle_find_pareto_routes,
    },
    ToolDefinition {
        name: "plan_with_constraints",
        title: "Plan a route under constraints",
        description: "Find retrosynthetic routes applying explicit constraints over elements, building blocks, route cost, step count, confidence, success probability, and required, avoided, or preferred reaction families. Designed for LLM-driven synthesis planning (Project Ariadne style).",
        legacy_input_schema: legacy_schema_plan_with_constraints,
        modern_input_schema: modern_schema_plan_with_constraints,
        modern_output_schema: None,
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
        "filesystem": {
            "reads_caller_paths": true,
            "writes": false,
        },
        "discovery": {
            "tool_schemas": "tools/list",
            "supported_tools": tool_names,
            "arbitrary_external_route_import": false,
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
pub fn dispatch_legacy(msg_params: &Value) -> ToolOutcome {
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
        None => return ToolOutcome::error("missing required argument: smiles"),
    };
    (definition.handler)(smiles, args)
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
        let env = chem_env::ChemEnv::load("data/building_blocks.smi")
            .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS));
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

fn handle_find_routes(smiles: &str, args: &Value) -> ToolOutcome {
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

    let (routes, stats, coverage_summary) = if search_mode == "coverage" {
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
            (result.routes, result.stats, Some(summary))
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
                    (result.routes, result.stats, summary)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = timeout;
                    return ToolOutcome::error("timeout_secs is unavailable on wasm32");
                }
            }
            None => {
                let result = match engine.find_routes(smiles, &config) {
                    Ok(r) => r,
                    Err(e) => return ToolOutcome::error(format!("search error: {e}")),
                };
                let summary = budget_summary(&result.1, search::SearchTermination::Completed);
                (result.0, result.1, (!summary.is_empty()).then_some(summary))
            }
        }
    };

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
            text.push_str(&format!(
                "  Building blocks: {}\n\n",
                route.building_blocks.join(", ")
            ));
        }
    }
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
    ToolOutcome::ok(text)
}

fn handle_explain_route(smiles: &str, args: &Value) -> ToolOutcome {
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
    let (routes, _) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };
    if routes.is_empty() {
        return ToolOutcome::ok(format!("No routes found for {smiles}."));
    }
    let text: String = routes
        .iter()
        .enumerate()
        .map(|(i, r)| explain_route(r, smiles, i + 1))
        .collect();
    ToolOutcome::ok(text)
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

fn handle_plan_with_constraints(smiles: &str, args: &Value) -> ToolOutcome {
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
    let route_constraints = crate::constraints::RouteConstraints {
        max_steps,
        max_route_cost,
        min_confidence,
        min_success_probability: min_success_prob,
        avoid_building_blocks: comma_list(args, "avoid_building_blocks"),
        require_building_blocks: comma_list(args, "require_building_blocks"),
        require_reaction_families: comma_list(args, "require_reaction_families"),
        avoid_reaction_families: comma_list(args, "avoid_reaction_families"),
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
            return ToolOutcome::ok(format!(
                "{budget_note}No routes found for {smiles} matching the given constraints. \
                 {rejected} complete route(s) were found and rejected by the \
                 constraints ({clauses}); the search was not cut short by them."
            ));
        }
        return ToolOutcome::ok(format!(
            "{budget_note}No routes found for {smiles} matching the given constraints."
        ));
    }
    let mut text = format!(
        "{budget_note}Target: {smiles}\nRoutes after constraints: {}\n\n",
        routes.len()
    );
    for (i, route) in routes.iter().enumerate() {
        text.push_str(&format_route_tree(route, smiles, i + 1));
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
    ToolOutcome::ok(text)
}

fn handle_find_pareto_routes(smiles: &str, args: &Value) -> ToolOutcome {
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
    if routes.is_empty() {
        return ToolOutcome::ok(format!("{budget_note}No routes found for {smiles}."));
    }

    // ponytail: duplicated from main.rs — lift to lib if a 3rd caller appears.
    let objs = mcp_parse_objectives(obj_spec);
    let front = mcp_pareto_front(&routes, &objs);

    let mut text = format!(
        "{budget_note}Target: {smiles}\nSearched: {} routes  Pareto front: {} routes\nObjectives: {}\n\n",
        routes.len(),
        front.len(),
        obj_spec
    );
    for (rank, &idx) in front.iter().enumerate() {
        let r = &routes[idx];
        let label = mcp_tradeoff_label(idx, &front, &routes, &objs);
        text.push_str(&format!(
            "Route {} (#{} overall){}\n  cost={:.2}  success_P={:.2}  steps={}  confidence={:.2}\n  BBs: {}\n\n",
            rank + 1, idx + 1,
            label.map(|l| format!("  [{l}]")).unwrap_or_default(),
            r.route_cost, r.success_probability, r.steps.len(), r.confidence,
            r.building_blocks.join(", ")
        ));
    }
    ToolOutcome::ok(text)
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

fn handle_validate_route(smiles: &str, args: &Value) -> ToolOutcome {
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
    let route = &routes[0];
    let mut text = format!(
        "Target: {smiles}\nValidating best route ({} step(s)):\n\n",
        route.steps.len()
    );
    let mut all_ok = true;
    let mut steps_json = Vec::with_capacity(route.steps.len());
    for (i, step) in route.steps.iter().enumerate() {
        let ok = step_balanced(&step.target, &step.precursors);
        if !ok {
            all_ok = false;
        }
        text.push_str(&format!(
            "Step {}: {} → [{}]  atom_balance={}\n",
            i + 1,
            step.target,
            step.precursors.join(", "),
            if ok { "✓" } else { "✗ FAIL" },
        ));
        steps_json.push(json!({
            "step": i + 1,
            "target": step.target,
            "precursors": step.precursors,
            "atom_balanced": ok,
        }));
    }
    text.push_str(&format!(
        "\nOverall: {}  confidence={:.2}  success_probability={:.2}",
        if all_ok {
            "PASS ✓"
        } else {
            "FAIL ✗ (atom imbalance detected)"
        },
        route.confidence,
        route.success_probability,
    ));
    ToolOutcome::ok_structured(
        text,
        json!({
            "routes_found": routes.len(),
            "all_atom_balanced": all_ok,
            "confidence": route.confidence,
            "success_probability": route.success_probability,
            "steps": steps_json,
        }),
    )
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

fn handle_estimate_diversity(smiles: &str, args: &Value) -> ToolOutcome {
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

fn handle_diagnose_failure(smiles: &str, args: &Value) -> ToolOutcome {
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
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"}
        },
        "required": ["smiles"]
    })
}

fn legacy_schema_explain_route() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"},
            "max_routes": {"type": "integer", "description": "Routes to explain (default: 1)"}
        },
        "required": ["smiles"]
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

fn modern_schema_validate_route() -> Value {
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

fn output_schema_validate_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "routes_found": {"type": "integer"},
            "all_atom_balanced": {"type": "boolean"},
            "confidence": {"type": "number"},
            "success_probability": {"type": "number"},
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
        "required": ["routes_found"]
    })
}

fn modern_schema_explain_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "smiles": smiles_prop(),
            "depth": depth_prop(5),
            "max_routes": max_routes_prop(1, "Routes to explain (default: 1)")
        },
        "required": ["smiles"],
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
            ]
        );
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
        for schema_fn in [
            output_schema_validate_route,
            output_schema_estimate_diversity,
        ] {
            let schema = schema_fn();
            let required: Vec<&str> = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(required, vec!["routes_found"]);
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
            let outcome = (find(name).unwrap().handler)("CCO", &args);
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
            let outcome = (find(name).unwrap().handler)(TARGET, &args);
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
