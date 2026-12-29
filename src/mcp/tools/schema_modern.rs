//! Modern (2026-07-28) input/output schemas: JSON Schema 2020-12,
//! `additionalProperties: false`, numeric bounds matched by
//! `validate_modern_args` (called before every modern `tools/call`).
//! Bounds are only added where the codebase already documents them.

use super::*;

pub(super) const SCHEMA_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

pub(super) fn depth_prop(default: u64) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": 20, "default": default, "description": format!("Max search depth (default: {default})")})
}

pub(super) fn max_routes_prop(default: u64, description: &str) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": 100, "default": default, "description": description})
}

pub(super) fn smiles_prop() -> Value {
    json!({"type": "string", "description": "Target molecule SMILES"})
}

pub(super) fn modern_schema_find_routes() -> Value {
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

pub(super) fn route_id_prop() -> Value {
    json!({"route_id": {"type": "string", "description": "A route_id returned earlier in this session by find_routes, plan_with_constraints, find_pareto_routes, validate_route or explain_route. Works on that exact route without searching again; use instead of smiles."}})["route_id"].clone()
}

pub(super) fn modern_schema_validate_route() -> Value {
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

pub(super) fn route_object_schema() -> Value {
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

pub(super) fn search_section_schema() -> Value {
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
pub(super) fn output_schema_route_search() -> Value {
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

pub(super) fn output_schema_explain_route() -> Value {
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

pub(super) fn output_schema_validate_route() -> Value {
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

pub(super) fn modern_schema_explain_route() -> Value {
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

pub(super) fn modern_schema_find_pareto_routes() -> Value {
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

pub(super) fn modern_schema_plan_with_constraints() -> Value {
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

pub(super) fn modern_schema_estimate_diversity() -> Value {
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

pub(super) fn output_schema_estimate_diversity() -> Value {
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

pub(super) fn modern_schema_diagnose_failure() -> Value {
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

pub(super) fn output_schema_diagnose_failure() -> Value {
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
