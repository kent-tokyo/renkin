//! Structured route results (`outputSchema` / `structuredContent`).

use super::*;

pub(super) fn structured_step(index: usize, step: &search::ReactionStep) -> Value {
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
pub(super) fn structured_route(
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

pub(super) fn structured_stored_route(rank: usize, stored: &StoredRoute) -> Value {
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
pub(super) fn store_routes<'a>(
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
pub(super) fn structured_search(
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
