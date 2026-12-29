//! `validate_route`.

use super::*;

/// What `validate_route` does *not* judge, listed in every result so an
/// agent never reads a structural PASS as experimental feasibility.
pub(super) const VALIDATION_NOT_EVALUATED: &[&str] = &[
    "forward_reaction_feasibility",
    "reaction_conditions",
    "regio_and_stereo_selectivity",
    "yield",
    "safety_and_hazards",
    "price_and_lead_time",
];

pub(super) fn canonical_or_none(smiles: &str) -> Option<String> {
    chem_env::mol_from_smiles(smiles)
        .ok()
        .map(|mol| chem_env::to_canonical(&mol))
}

/// Structural checks on one concrete route. Every check listed here is
/// actually run; anything else is in [`VALIDATION_NOT_EVALUATED`].
pub(super) fn validate_concrete_route(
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

pub(super) fn handle_validate_route(
    smiles: &str,
    args: &Value,
    store: &mut RouteStore,
) -> ToolOutcome {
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
