//! `find_pareto_routes`.

use super::*;

pub(super) fn handle_find_pareto_routes(
    smiles: &str,
    args: &Value,
    store: &mut RouteStore,
) -> ToolOutcome {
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
pub(super) fn mcp_parse_objectives(spec: &str) -> Vec<(u8, bool)> {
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
pub(super) fn mcp_atom_economy_objective(r: &search::Route) -> Option<f64> {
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
pub(super) fn mcp_obj_val(r: &search::Route, field: u8) -> Option<f64> {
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
pub(super) fn mcp_obj_compare(minimize: bool, a: Option<f64>, b: Option<f64>) -> (bool, bool) {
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

pub(super) fn mcp_pareto_front(routes: &[search::Route], objs: &[(u8, bool)]) -> Vec<usize> {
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

pub(super) fn mcp_tradeoff_label(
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
