//! Legacy (2024-11-05) input schemas. Wire envelopes stay compatible, while
//! additive RENKIN capabilities are advertised here as they are added. Any
//! edit must be re-verified against the legacy transcript fixture.

use super::*;

pub(super) fn legacy_schema_find_routes() -> Value {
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

pub(super) fn legacy_schema_validate_route() -> Value {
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

pub(super) fn legacy_schema_explain_route() -> Value {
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

pub(super) fn legacy_schema_find_pareto_routes() -> Value {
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

pub(super) fn legacy_schema_plan_with_constraints() -> Value {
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

pub(super) fn legacy_schema_estimate_diversity() -> Value {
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

pub(super) fn legacy_schema_diagnose_failure() -> Value {
    json!({
        "type": "object",
        "properties": {
            "smiles": {"type": "string", "description": "Target molecule SMILES"},
            "depth": {"type": "integer", "description": "Max search depth (default: 5)"}
        },
        "required": ["smiles"]
    })
}
