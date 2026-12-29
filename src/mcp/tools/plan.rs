//! `plan_with_constraints`.

use super::*;

pub(super) fn comma_list(args: &Value, key: &str) -> Vec<String> {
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

pub(super) fn handle_plan_with_constraints(
    smiles: &str,
    args: &Value,
    store: &mut RouteStore,
) -> ToolOutcome {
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
