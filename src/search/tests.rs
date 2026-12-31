use super::*;
use crate::chem_env::apply_retro;
use crate::chem_env::{ChemEnv, default_rules};

fn aspirin_env() -> ChemEnv {
    ChemEnv::load("data/building_blocks.smi").unwrap_or_else(|_| {
        ChemEnv::in_memory(&["CC(=O)O", "Oc1ccccc1C(=O)O", "c1ccccc1C(=O)O", "C", "O"])
    })
}

fn cfg(depth: u32) -> SearchConfig {
    SearchConfig {
        max_depth: depth,
        max_routes: 5,
        beam_width: 0,
        ..Default::default()
    }
}

#[test]
fn invalid_value_estimate_abstains_to_safe_default() {
    struct InvalidEstimator;
    impl MoleculeValueEstimator for InvalidEstimator {
        fn estimate_cost(&self, _smiles: &str) -> f64 {
            f64::NAN
        }
    }

    let env = ChemEnv::in_memory(&["CC"]);
    let molecule = mol_from_smiles("CCO").unwrap();
    let entry = FEntry {
        smiles: Arc::from("CCO"),
        mol: Arc::new(molecule),
    };
    let mut sa_cache = FxHashMap::default();
    let mut bb_cache = FxHashMap::default();
    let fallback = compute_h(
        &[entry],
        &env,
        &mut sa_cache,
        &mut bb_cache,
        &mut StockLookupDiagnostics::default(),
        None,
    );
    let mut sa_cache = FxHashMap::default();
    let mut bb_cache = FxHashMap::default();
    let estimator: Arc<dyn MoleculeValueEstimator> = Arc::new(InvalidEstimator);
    let checked = compute_h(
        &[FEntry {
            smiles: Arc::from("CCO"),
            mol: Arc::new(mol_from_smiles("CCO").unwrap()),
        }],
        &env,
        &mut sa_cache,
        &mut bb_cache,
        &mut StockLookupDiagnostics::default(),
        Some(&estimator),
    );
    assert_eq!(checked, fallback);
    assert!(checked.is_finite());
    assert!(checked >= 0.0);
}

#[test]
fn incremental_default_heuristic_is_bit_exact_with_full_frontier_fold() {
    let env = ChemEnv::in_memory(&["CC"]);
    let make_entry = |smiles: &str| FEntry {
        smiles: Arc::from(smiles),
        mol: Arc::new(mol_from_smiles(smiles).unwrap()),
    };
    let retained = [make_entry("CCO"), make_entry("CC"), make_entry("CCC")];
    let precursors = [make_entry("CCN"), make_entry("c1ccccc1")];
    let full: Vec<FEntry> = retained.iter().chain(precursors.iter()).cloned().collect();

    let mut full_sa_cache = FxHashMap::default();
    let mut full_bb_cache = FxHashMap::default();
    let full_h = compute_h(
        &full,
        &env,
        &mut full_sa_cache,
        &mut full_bb_cache,
        &mut StockLookupDiagnostics::default(),
        None,
    );

    let mut incremental_sa_cache = FxHashMap::default();
    let mut incremental_bb_cache = FxHashMap::default();
    let retained_h = accumulate_h(
        retained
            .iter()
            .map(|entry| (entry.smiles.as_ref(), entry.mol.as_ref())),
        0.0,
        &env,
        &mut incremental_sa_cache,
        &mut incremental_bb_cache,
        &mut StockLookupDiagnostics::default(),
        None,
    );
    let incremental_h = accumulate_h(
        precursors
            .iter()
            .map(|entry| (entry.smiles.as_ref(), entry.mol.as_ref())),
        retained_h,
        &env,
        &mut incremental_sa_cache,
        &mut incremental_bb_cache,
        &mut StockLookupDiagnostics::default(),
        None,
    );

    assert_eq!(incremental_h.to_bits(), full_h.to_bits());
    assert_eq!(incremental_sa_cache, full_sa_cache);
    assert_eq!(incremental_bb_cache, full_bb_cache);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn parallel_sa_precompute_matches_direct_scores_and_skips_stock() {
    let env = ChemEnv::in_memory(&["CC"]);
    let smiles = [
        "CC", "CCO", "CCN", "CCC", "CCCC", "CCOC", "CCCl", "CC(=O)O", "c1ccccc1",
    ];
    let mut molecule_cache = FxHashMap::default();
    let mut entries = Vec::new();
    for (index, smiles) in smiles.iter().enumerate() {
        let key: Arc<str> = Arc::from(*smiles);
        molecule_cache.insert(Arc::clone(&key), Arc::new(mol_from_smiles(smiles).unwrap()));
        entries.push(RetroEntry {
            rule_name: format!("rule-{index}"),
            template_id: format!("rule:{index}"),
            step_cost: 1.0,
            precursor_smiles: vec![key],
        });
    }

    let mut sa_cache = FxHashMap::default();
    let mut bb_cache = FxHashMap::default();
    precompute_default_sa_scores(
        &entries,
        &molecule_cache,
        &env,
        &mut sa_cache,
        &mut bb_cache,
        &mut StockLookupDiagnostics::default(),
    );

    assert!(
        !sa_cache.contains_key("CC"),
        "stock must not need an SA score"
    );
    for smiles in &smiles[1..] {
        let expected = sa_score(molecule_cache.get(*smiles).unwrap()).clamp(1.0, 10.0);
        assert_eq!(sa_cache.get(*smiles), Some(&expected));
    }
}

#[test]
fn structured_value_model_adapter_preserves_valid_values_and_abstains() {
    struct FixedModel {
        estimate: ValueEstimate,
    }
    impl ValueModel for FixedModel {
        fn estimate(&self, _smiles: &str) -> ValueEstimate {
            self.estimate
        }
    }

    let valid = ValueModelEstimatorAdapter::new(Arc::new(FixedModel {
        estimate: ValueEstimate {
            value: 2.5,
            confidence: Some(0.9),
            abstained: false,
        },
    }));
    assert_eq!(valid.estimate_cost_checked("CCO"), Some(2.5));

    let abstained = ValueModelEstimatorAdapter::new(Arc::new(FixedModel {
        estimate: ValueEstimate {
            value: 2.5,
            confidence: Some(0.9),
            abstained: true,
        },
    }));
    assert_eq!(abstained.estimate_cost_checked("CCO"), None);
}

#[test]
fn structured_value_model_adapter_rejects_invalid_value_and_confidence() {
    struct FixedModel(ValueEstimate);
    impl ValueModel for FixedModel {
        fn estimate(&self, _smiles: &str) -> ValueEstimate {
            self.0
        }
    }

    for estimate in [
        ValueEstimate {
            value: -1.0,
            confidence: Some(0.9),
            abstained: false,
        },
        ValueEstimate {
            value: f64::NAN,
            confidence: Some(0.9),
            abstained: false,
        },
        ValueEstimate {
            value: 1.0,
            confidence: Some(f64::INFINITY),
            abstained: false,
        },
    ] {
        let adapter = ValueModelEstimatorAdapter::new(Arc::new(FixedModel(estimate)));
        assert_eq!(adapter.estimate_cost_checked("CCO"), None);
    }
}

#[test]
fn shared_search_budget_rejects_oversized_target_before_parsing() {
    let env = aspirin_env();
    let rules = default_rules();
    let target = "C".repeat(MAX_TARGET_SMILES_BYTES + 1);
    let error = find_routes(&target, &env, &rules, &SearchConfig::default())
        .expect_err("oversized target must be rejected");
    assert!(error.to_string().contains("resource_exhausted"));
}

#[test]
fn shared_search_budget_rejects_excessive_search_limits() {
    let env = aspirin_env();
    let rules = default_rules();
    for config in [
        SearchConfig {
            max_depth: MAX_SEARCH_DEPTH + 1,
            ..Default::default()
        },
        SearchConfig {
            max_routes: MAX_ROUTES + 1,
            ..Default::default()
        },
        SearchConfig {
            beam_width: MAX_BEAM_WIDTH + 1,
            ..Default::default()
        },
        SearchConfig {
            candidate_trace_cap: Some(MAX_CANDIDATE_TRACE + 1),
            ..Default::default()
        },
    ] {
        let error = find_routes("CCO", &env, &rules, &config)
            .expect_err("excessive search budget must be rejected");
        assert!(error.to_string().contains("resource_exhausted"));
    }
}

#[test]
fn shared_search_boundary_rejects_non_finite_or_negative_rule_weights() {
    let env = aspirin_env();
    for weight in [f64::NAN, f64::INFINITY, -0.01] {
        let rules = vec![RetroRule {
            name: "invalid_weight".to_string(),
            template_id: "rule:invalid_weight".to_string(),
            smirks: "[C:1]>>[C:1]".to_string(),
            weight,
            required_elements: 0,
        }];
        let error = find_routes("CCO", &env, &rules, &SearchConfig::default())
            .expect_err("invalid rule weight must be rejected before search");
        assert!(error.to_string().contains("invalid frequency weight"));
    }
}

#[test]
fn aspirin_finds_route_depth1() {
    let env = aspirin_env();
    let rules = default_rules();
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3))
        .unwrap()
        .0;
    assert!(
        !routes.is_empty(),
        "must find at least one route for aspirin"
    );
    assert!(
        routes.iter().any(|r| r.depth <= 2),
        "must find a route with depth ≤ 2"
    );
}

#[test]
fn building_block_target_returns_depth0() {
    let env = aspirin_env();
    let rules = default_rules();
    // Acetic acid is a building block → expect a depth-0 route (empty steps).
    let routes = find_routes("CC(=O)O", &env, &rules, &cfg(2)).unwrap().0;
    assert!(
        routes.iter().any(|r| r.depth == 0),
        "building block must return depth-0 route"
    );
}

#[test]
fn cap_branching_keeps_cheapest_distinct_sets_with_all_sources() {
    let entry = |template: &str, cost: f64, precursors: &[&str]| RetroEntry {
        rule_name: template.to_owned(),
        template_id: template.to_owned(),
        step_cost: cost,
        precursor_smiles: precursors.iter().map(|p| Arc::from(*p)).collect(),
    };
    let mut entries = vec![
        entry("t1", 3.0, &["A", "B"]),
        entry("t2", 1.0, &["C"]),
        entry("t3", 2.0, &["B", "A"]), // same set as t1, cheaper
        entry("t4", 1.0, &["D"]),
        entry("t5", 5.0, &["E"]),
    ];
    cap_branching(&mut entries, 2);
    let kept: Vec<&str> = entries.iter().map(|e| e.template_id.as_str()).collect();
    // Cheapest two distinct sets are {C} and {D} (cost 1.0, proposal order).
    assert_eq!(kept, vec!["t2", "t4"]);

    let mut entries = vec![
        entry("t1", 3.0, &["A", "B"]),
        entry("t2", 1.0, &["C"]),
        entry("t3", 2.0, &["B", "A"]),
        entry("t5", 5.0, &["E"]),
    ];
    cap_branching(&mut entries, 2);
    let kept: Vec<&str> = entries.iter().map(|e| e.template_id.as_str()).collect();
    // {C} then {A,B}; both sources of {A,B} survive in original order.
    assert_eq!(kept, vec!["t1", "t2", "t3"]);
}

#[test]
fn max_branching_prunes_search_and_generous_cap_is_identity() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let (baseline, baseline_stats) = find_routes(aspirin, &env, &rules, &cfg(3)).unwrap();
    assert_eq!(baseline_stats.branching_pruned_candidates, 0);

    let generous = SearchConfig {
        max_branching: Some(usize::MAX),
        ..cfg(3)
    };
    let (same, _) = find_routes(aspirin, &env, &rules, &generous).unwrap();
    assert_eq!(
        serde_json::to_string(&same).unwrap(),
        serde_json::to_string(&baseline).unwrap()
    );

    let narrow = SearchConfig {
        max_branching: Some(1),
        ..cfg(3)
    };
    let (_, stats) = find_routes(aspirin, &env, &rules, &narrow).unwrap();
    assert!(stats.branching_pruned_candidates > 0);
    assert!(stats.nodes_expanded <= baseline_stats.nodes_expanded);
}

#[test]
fn promote_priority_entries_matches_ids_or_names_and_only_lowers() {
    let entry = |template: &str, name: &str, cost: f64| RetroEntry {
        rule_name: name.to_owned(),
        template_id: template.to_owned(),
        step_cost: cost,
        precursor_smiles: vec![Arc::from("C")],
    };
    let mut entries = vec![
        entry("rule:a", "a", 1.0),
        entry("rule:b", "b", 3.0),
        entry("smirks-sha256:x", "c", 2.5),
        entry("rule:d", "d", 4.0),
    ];
    let priority: std::collections::HashSet<String> =
        ["rule:b".to_owned(), "c".to_owned(), "rule:a".to_owned()].into();
    assert_eq!(promote_priority_entries(&mut entries, &priority), 2);
    let costs: Vec<f64> = entries.iter().map(|e| e.step_cost).collect();
    assert_eq!(costs, vec![1.0, 1.0, 1.0, 4.0]);
    assert_eq!(promote_priority_entries(&mut [], &priority), 0);
}

#[test]
fn priority_templates_promote_candidates_in_search() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let (baseline, _) = find_routes(aspirin, &env, &rules, &cfg(2)).unwrap();
    // Promote a rule that does not already produce the top route.
    let top_rule = baseline[0].steps[0].template_id.clone();
    let other = baseline
        .iter()
        .flat_map(|r| r.steps.iter())
        .map(|s| s.template_id.clone())
        .find(|id| *id != top_rule)
        .expect("fixture yields at least two distinct first-step rules");
    let config = SearchConfig {
        priority_templates: Some(std::sync::Arc::new([other.clone()].into())),
        ..cfg(2)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(stats.priority_candidates_promoted > 0);
    assert!(!routes.is_empty());
}

#[test]
fn max_tree_size_bounds_generated_nodes_deterministically() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let (_, unlimited) = find_routes(
        aspirin,
        &env,
        &rules,
        &SearchConfig {
            max_routes: 50,
            ..cfg(4)
        },
    )
    .unwrap();
    assert!(unlimited.nodes_generated > 10);
    assert!(!unlimited.tree_size_limit_reached);

    let limited = SearchConfig {
        max_routes: 50,
        max_tree_size: Some(10),
        ..cfg(4)
    };
    let (a_routes, a) = find_routes(aspirin, &env, &rules, &limited).unwrap();
    let (b_routes, b) = find_routes(aspirin, &env, &rules, &limited).unwrap();
    assert!(a.tree_size_limit_reached);
    assert_eq!(a.nodes_generated, 10);
    assert_eq!(
        serde_json::to_string(&a_routes).unwrap(),
        serde_json::to_string(&b_routes).unwrap()
    );
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
}

#[test]
fn route_constraints_default_is_a_no_op() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let (routes, stats) = find_routes(aspirin, &env, &rules, &cfg(4)).unwrap();
    assert!(!routes.is_empty());
    assert!(stats.route_constraints.is_empty());
    // Nothing is serialized for an unconstrained run, so existing stats
    // JSON consumers see no new field.
    let json = serde_json::to_string(&stats).unwrap();
    assert!(!json.contains("route_constraints"), "{json}");
}

/// Issue #296: the gate must cost the caller search effort, not routes.
/// A clause that rejects the route the unconstrained search would have
/// returned first has to be answered by continued search, not by an
/// empty result -- which is exactly what post-search filtering did.
#[test]
fn rejected_route_does_not_consume_a_max_routes_slot() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let one_route = SearchConfig {
        max_routes: 1,
        ..cfg(4)
    };
    let (baseline, _) = find_routes(aspirin, &env, &rules, &one_route).unwrap();
    let first = baseline.first().expect("aspirin has at least one route");
    let banned = first.building_blocks[0].clone();

    let constrained = SearchConfig {
        max_routes: 1,
        route_constraints: crate::constraints::RouteConstraints {
            avoid_building_blocks: vec![banned.clone()],
            ..Default::default()
        },
        ..cfg(4)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &constrained).unwrap();
    // The search saw the baseline route, rejected it, and kept going.
    assert!(stats.route_constraints.rejected >= 1);
    assert_eq!(
        stats
            .route_constraints
            .by_clause
            .get("avoid_building_blocks")
            .copied(),
        Some(stats.route_constraints.rejected)
    );
    assert_eq!(routes.len(), 1, "a different eligible route was available");
    assert!(!routes[0].building_blocks.contains(&banned));
}

#[test]
fn unsatisfiable_constraint_is_reported_rather_than_silent() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let config = SearchConfig {
        route_constraints: crate::constraints::RouteConstraints {
            require_building_blocks: vec!["Clc1ccccc1Cl".to_string()],
            ..Default::default()
        },
        ..cfg(4)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(routes.is_empty());
    assert!(
        stats.route_constraints.rejected > 0,
        "a caller must be able to tell 'nothing eligible' from 'nothing found'"
    );
}

#[test]
fn derived_metric_constraints_are_evaluated_in_search() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let config = SearchConfig {
        route_constraints: crate::constraints::RouteConstraints {
            // Unreachable: route_cost is a positive SA-score sum.
            max_route_cost: Some(0.0),
            ..Default::default()
        },
        ..cfg(4)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(routes.is_empty());
    assert_eq!(
        stats
            .route_constraints
            .by_clause
            .get("max_route_cost")
            .copied(),
        Some(stats.route_constraints.rejected)
    );
}

#[test]
fn element_masks_are_gated_in_search_and_counted() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    // No aspirin route supplies iodine, so every complete route is
    // rejected by the required-element clause at the acceptance
    // boundary -- the same verdict `apply_route_element_constraints`
    // used to reach afterwards, now counted and reached in-search.
    // (`forbidden_elements` is not exercised here: it additionally has
    // a candidate-time prune above the acceptance boundary, so a banned
    // element usually stops routes from forming at all.)
    let config = SearchConfig {
        required_element_present: crate::chem_env::elem_symbols_to_mask("I"),
        ..cfg(4)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(routes.is_empty());
    assert_eq!(
        stats
            .route_constraints
            .by_clause
            .get("required_elements")
            .copied(),
        Some(stats.route_constraints.rejected)
    );
    assert!(stats.route_constraints.rejected > 0);
}

#[test]
fn route_constraint_diagnostics_are_deterministic_across_repeated_runs() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let config = SearchConfig {
        max_routes: 3,
        route_constraints: crate::constraints::RouteConstraints {
            max_steps: Some(1),
            ..Default::default()
        },
        ..cfg(4)
    };
    let (a_routes, a) = find_routes(aspirin, &env, &rules, &config).unwrap();
    let (b_routes, b) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(a_routes.iter().all(|route| route.steps.len() <= 1));
    assert_eq!(
        serde_json::to_string(&a_routes).unwrap(),
        serde_json::to_string(&b_routes).unwrap()
    );
    assert_eq!(
        serde_json::to_string(&a.route_constraints).unwrap(),
        serde_json::to_string(&b.route_constraints).unwrap()
    );
}

#[test]
fn max_expansions_is_a_deterministic_budget() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let unlimited = find_routes_with_control(
        aspirin,
        &env,
        &rules,
        &SearchConfig {
            max_routes: 50,
            ..cfg(4)
        },
        &SearchControl::unlimited(),
    )
    .unwrap();
    assert!(unlimited.stats.nodes_expanded > 3);

    let limited_cfg = SearchConfig {
        max_routes: 50,
        max_expansions: Some(3),
        ..cfg(4)
    };
    let a = find_routes_with_control(
        aspirin,
        &env,
        &rules,
        &limited_cfg,
        &SearchControl::unlimited(),
    )
    .unwrap();
    let b = find_routes_with_control(
        aspirin,
        &env,
        &rules,
        &limited_cfg,
        &SearchControl::unlimited(),
    )
    .unwrap();
    assert_eq!(a.termination, SearchTermination::Completed);
    assert!(a.stats.expansion_limit_reached);
    assert!(!unlimited.stats.expansion_limit_reached);
    assert_eq!(a.stats.nodes_expanded, 3);
    assert_eq!(
        serde_json::to_string(&a.routes).unwrap(),
        serde_json::to_string(&b.routes).unwrap()
    );
    assert_eq!(
        serde_json::to_string(&a.stats).unwrap(),
        serde_json::to_string(&b.stats).unwrap()
    );

    // A budget the search never reaches leaves the result unchanged.
    let generous = find_routes_with_control(
        aspirin,
        &env,
        &rules,
        &SearchConfig {
            max_routes: 50,
            max_expansions: Some(u64::MAX),
            ..cfg(4)
        },
        &SearchControl::unlimited(),
    )
    .unwrap();
    assert_eq!(generous.termination, SearchTermination::Completed);
    assert!(!generous.stats.expansion_limit_reached);
    assert_eq!(
        serde_json::to_string(&generous.routes).unwrap(),
        serde_json::to_string(&unlimited.routes).unwrap()
    );
}

#[test]
fn first_route_receipt_is_recorded_and_deterministic() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let (routes, stats) = find_routes(aspirin, &env, &rules, &cfg(3)).unwrap();
    assert!(!routes.is_empty());
    let first = stats.first_route_nodes_expanded.expect("route found");
    assert!(first <= stats.nodes_expanded);
    let calls = stats.first_route_expansion_calls.expect("route found");
    assert!(calls <= stats.retro_cache_misses);
    assert!(stats.first_route_elapsed_us.is_some());
    let json = serde_json::to_value(&stats).unwrap();
    assert_eq!(json["first_route_nodes_expanded"], first);
    assert!(json.get("first_route_elapsed_us").is_none());

    let (_, again) = find_routes(aspirin, &env, &rules, &cfg(3)).unwrap();
    assert_eq!(again.first_route_nodes_expanded, Some(first));
    assert_eq!(again.first_route_expansion_calls, Some(calls));

    let empty = ChemEnv::in_memory(&["[Xe]"]);
    let (none_routes, none_stats) = find_routes(aspirin, &empty, &rules, &cfg(1)).unwrap();
    assert!(none_routes.is_empty());
    assert_eq!(none_stats.first_route_nodes_expanded, None);
    assert_eq!(none_stats.first_route_expansion_calls, None);
    assert_eq!(none_stats.first_route_elapsed_us, None);
}

#[test]
fn banned_molecules_never_appear_in_any_route() {
    let env = aspirin_env();
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";
    let salicylic = banned_molecule_set(["Oc1ccccc1C(O)=O"]).unwrap();
    let salicylic_key = salicylic.iter().next().unwrap().clone();

    let (baseline, _) = find_routes(aspirin, &env, &rules, &cfg(3)).unwrap();
    assert!(
        baseline.iter().any(|r| r
            .steps
            .iter()
            .any(|s| s.precursors.contains(&salicylic_key))),
        "fixture must use salicylic acid without a ban"
    );

    let config = SearchConfig {
        banned_molecules: Some(std::sync::Arc::new(salicylic)),
        ..cfg(3)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(stats.banned_precursor_candidates > 0);
    for route in &routes {
        assert!(!route.building_blocks.contains(&salicylic_key));
        for step in &route.steps {
            assert!(!step.precursors.contains(&salicylic_key));
        }
    }
}

#[test]
fn banned_molecule_set_uses_stock_identity_and_rejects_bad_smiles() {
    let set = banned_molecule_set([
        "# comment",
        "",
        "OC(=O)c1ccccc1O salicylic acid",
        "Oc1ccccc1C(O)=O",
    ])
    .unwrap();
    assert_eq!(set.len(), 1, "two spellings of one molecule share a key");
    assert!(banned_molecule_set(["not((smiles"]).is_err());
}

#[test]
fn exclude_target_from_stock_forces_a_synthesis_route() {
    // Aspirin itself is declared as stock alongside its precursors.
    let env = ChemEnv::in_memory(&["CC(=O)Oc1ccccc1C(=O)O", "CC(=O)O", "Oc1ccccc1C(=O)O"]);
    let rules = default_rules();
    let aspirin = "CC(=O)Oc1ccccc1C(=O)O";

    let default_routes = find_routes(aspirin, &env, &rules, &cfg(2)).unwrap().0;
    assert!(
        default_routes.iter().any(|r| r.depth == 0),
        "default policy keeps the historical depth-0 buy route"
    );

    let config = SearchConfig {
        exclude_target_from_stock: true,
        ..cfg(2)
    };
    let (routes, stats) = find_routes(aspirin, &env, &rules, &config).unwrap();
    assert!(!routes.is_empty(), "aspirin must still be synthesizable");
    assert!(
        routes.iter().all(|r| r.depth > 0 && !r.steps.is_empty()),
        "an excluded target must never be returned as a depth-0 terminal"
    );
    assert!(
        routes
            .iter()
            .all(|r| !r.building_blocks.iter().any(|bb| bb == aspirin)),
        "the excluded target must not reappear as a building block"
    );
    assert!(stats.nodes_expanded > 0);
}

#[test]
fn anthranilic_acid_recognized_as_bb() {
    let env = aspirin_env();
    let rules = default_rules();
    let routes = find_routes("c1ccc(N)cc1C(=O)O", &env, &rules, &cfg(3))
        .unwrap()
        .0;
    assert!(
        routes.iter().any(|r| r.depth == 0),
        "anthranilic acid is in building blocks"
    );
}

#[test]
fn beam_width_limits_does_not_panic() {
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_beam = SearchConfig {
        max_depth: 3,
        max_routes: 3,
        beam_width: 10,
        ..Default::default()
    };
    // With a very tight beam, search may find fewer routes but must not panic.
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam);
    assert!(routes.is_ok());
}

#[test]
fn no_routes_for_unknown_target_within_depth() {
    let env = ChemEnv::in_memory(&["O"]); // only water as BB
    let rules = default_rules();
    // Aspirin with depth=1 and only water as BB: unlikely to fully solve.
    // At minimum should return the trivially solved (depth=0) only if aspirin IS water (it isn't).
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(1))
        .unwrap()
        .0;
    // depth=0 not possible (aspirin ≠ water); we just check it doesn't panic.
    let _ = routes;
}

// ── Layer 3: search behaviour tests ──────────────────────────────────────

#[test]
fn invalid_smiles_returns_err() {
    let env = aspirin_env();
    let rules = default_rules();
    // Unclosed bracket is guaranteed to be rejected by SMILES parsers.
    let result = find_routes("[C(", &env, &rules, &cfg(3));
    assert!(result.is_err(), "invalid SMILES must return Err");
}

#[test]
fn max_depth_one_caps_all_routes() {
    let env = aspirin_env();
    let rules = default_rules();
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(1))
        .unwrap()
        .0;
    // No route should exceed depth=1 when max_depth=1.
    for r in &routes {
        assert!(
            r.depth <= 1,
            "route with depth {} exceeds max_depth=1",
            r.depth
        );
    }
}

#[test]
fn beam_width_one_does_not_exceed_unrestricted() {
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_beam = SearchConfig {
        max_depth: 3,
        max_routes: 10,
        beam_width: 1,
        ..Default::default()
    };
    let cfg_full = SearchConfig {
        max_depth: 3,
        max_routes: 10,
        beam_width: 0,
        ..Default::default()
    };
    let routes_beam = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam)
        .unwrap()
        .0;
    let routes_full = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_full)
        .unwrap()
        .0;
    assert!(
        routes_beam.len() <= routes_full.len(),
        "beam=1 ({}) should find ≤ routes than beam=0 ({})",
        routes_beam.len(),
        routes_full.len()
    );
}

// ── Crowd-out diagnostics tests (Issue #101) ─────────────────────────────

fn frontier_entry(smiles: &str) -> FEntry {
    FEntry {
        smiles: Arc::from(smiles),
        mol: Arc::new(mol_from_smiles(smiles).unwrap()),
    }
}

fn retro_precursors(smiles: &[&str]) -> Vec<Arc<str>> {
    smiles.iter().map(|smiles| Arc::from(*smiles)).collect()
}

fn node(f: f64) -> Node {
    Node {
        frontier: smallvec![frontier_entry("C")],
        path: None,
        depth: 0,
        g: f,
        h: 0.0,
        trace_id: None,
        family_key: None,
    }
}

fn traced_node(f: f64, trace_id: u64) -> Node {
    Node {
        trace_id: Some(trace_id),
        ..node(f)
    }
}

fn family_node(f: f64, family: &str) -> Node {
    Node {
        family_key: Some(family.to_string()),
        ..node(f)
    }
}

fn traced_family_node(f: f64, family: &str, trace_id: u64) -> Node {
    Node {
        family_key: Some(family.to_string()),
        trace_id: Some(trace_id),
        ..node(f)
    }
}

fn direct_generator_node(f: f64) -> Node {
    let expansions = Arc::new(vec![RetroEntry {
        rule_name: "direct_generator".to_owned(),
        template_id: "generator:fixture:1".to_owned(),
        step_cost: f,
        precursor_smiles: retro_precursors(&["CC"]),
    }]);
    Node {
        g: f,
        path: Some(Arc::new(PathNode {
            target: "CCO".to_owned(),
            expansions,
            entry_index: 0,
            prev: None,
        })),
        ..node(f)
    }
}

#[test]
fn direct_generator_reservation_keeps_native_beam_and_adds_extra_slot() {
    let mut heap: BinaryHeap<Node> =
        vec![node(1.0), node(2.0), node(3.0), direct_generator_node(0.1)]
            .into_iter()
            .collect();

    let (_, _, _) =
        beam_prune_with_direct_reservation(&mut heap, 2, BeamDiversityPolicy::Off, 0, 1);
    let mut scores: Vec<f64> = heap.iter().map(Node::f).collect();
    scores.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(scores, vec![0.1, 1.0, 2.0]);
    assert!(
        heap.iter().any(node_is_direct_generator),
        "the direct candidate should use only the reserved extra slot"
    );
}

// ── select_beam_survivors tests (diversity-reserved beam, rollout
//    stage 2 -- see docs/design/diversity-reserved-beam-v0.md) ─────────

#[test]
fn select_beam_survivors_off_matches_pure_top_k_regardless_of_family() {
    // 3 nodes all family "A" (best scores) + 1 node family "B" (worst) --
    // Off must return exactly the top 3 by score, ignoring family
    // entirely, exactly like beam_prune does today.
    let nodes = vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        family_node(3.0, "A"),
        family_node(4.0, "B"),
    ];
    let (survivors, stats) = select_beam_survivors(nodes, 3, 1, BeamDiversityPolicy::Off);
    let mut fs: Vec<f64> = survivors.iter().map(Node::f).collect();
    fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(fs, vec![1.0, 2.0, 3.0]);
    assert_eq!(stats, DiversityReservationStats::default());
}

#[test]
fn select_beam_survivors_diagnostics_only_never_changes_selection() {
    // Same contrived case as the rescue test below, but DiagnosticsOnly
    // must return byte-for-byte the same survivor set as Off, even
    // though a rescue is clearly available.
    let nodes = vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        family_node(3.0, "A"),
        family_node(4.0, "B"),
    ];
    let (off_survivors, _) = select_beam_survivors(nodes.clone(), 3, 1, BeamDiversityPolicy::Off);
    let (diag_survivors, diag_stats) =
        select_beam_survivors(nodes, 3, 1, BeamDiversityPolicy::DiagnosticsOnly);
    let mut off_fs: Vec<f64> = off_survivors.iter().map(Node::f).collect();
    let mut diag_fs: Vec<f64> = diag_survivors.iter().map(Node::f).collect();
    off_fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    diag_fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        off_fs, diag_fs,
        "DiagnosticsOnly must never change selection"
    );
    // But it must still have computed what a rescue WOULD do.
    assert_eq!(diag_stats.families_rescued_by_reservation, 1);
}

#[test]
fn select_beam_survivors_adaptive_reserves_only_under_family_pressure() {
    let concentrated = vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        family_node(3.0, "A"),
        family_node(4.0, "A"),
        family_node(5.0, "A"),
        family_node(6.0, "B"),
    ];
    let (survivors, stats) =
        select_beam_survivors(concentrated, 5, 3, BeamDiversityPolicy::Adaptive);
    assert!(
        survivors
            .iter()
            .any(|node| node.family_key.as_deref() == Some("B"))
    );
    assert_eq!(stats.families_rescued_by_reservation, 1);

    let already_diverse = vec![
        family_node(1.0, "A"),
        family_node(2.0, "B"),
        family_node(3.0, "C"),
        family_node(4.0, "D"),
        family_node(5.0, "A"),
        family_node(6.0, "E"),
    ];
    let (survivors, stats) =
        select_beam_survivors(already_diverse, 5, 3, BeamDiversityPolicy::Adaptive);
    assert_eq!(survivors.len(), 5);
    assert_eq!(stats.families_rescued_by_reservation, 0);
}

#[test]
fn select_beam_survivors_active_rescues_underrepresented_family() {
    // beam_width=3, diversity_slots=1 -> score_slots=2. Pure score
    // would keep the 2 best (family A, f=1.0/2.0), fully excluding
    // family B (f=4.0) and the 3rd-best family A (f=3.0). Active must
    // reserve 1 slot for the best-scoring not-yet-represented family,
    // which is B (f=4.0) -- not the weaker 3rd-place A, even though
    // it's a better score, because A is already represented.
    let nodes = vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        family_node(3.0, "A"),
        family_node(4.0, "B"),
    ];
    let (survivors, stats) = select_beam_survivors(nodes, 3, 1, BeamDiversityPolicy::Active);
    let mut fs: Vec<f64> = survivors.iter().map(Node::f).collect();
    fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(fs, vec![1.0, 2.0, 4.0], "family B must be rescued");
    assert_eq!(stats.families_represented_by_score_alone, 1);
    assert_eq!(stats.families_rescued_by_reservation, 1);
}

#[test]
fn select_beam_survivors_nodes_without_family_key_never_diversity_selected() {
    // The remainder pool's only candidate has no family_key (e.g. a
    // root-shaped node) -- it must never be picked for a diversity
    // slot, even though it would technically be "underrepresented".
    // The unused reservation is nevertheless backfilled by the next
    // best score, so Active does not shrink the beam from 2 nodes to 1.
    let nodes = vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        node(3.0), // family_key: None
    ];
    let (survivors, stats) = select_beam_survivors(nodes, 2, 1, BeamDiversityPolicy::Active);
    let mut fs: Vec<f64> = survivors.iter().map(Node::f).collect();
    fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(fs, vec![1.0, 2.0]);
    assert_eq!(stats.families_rescued_by_reservation, 0);
}

#[test]
fn select_beam_survivors_backfills_unused_slots_for_one_family() {
    // beam_width=3, diversity_slots=2 -> score_slots=1. With only one
    // family available there is nothing to rescue, so both unused
    // reservation slots must revert to the next two score-ranked nodes.
    let nodes = vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        family_node(3.0, "A"),
        family_node(4.0, "A"),
    ];
    let (survivors, stats) = select_beam_survivors(nodes, 3, 2, BeamDiversityPolicy::Active);
    let mut fs: Vec<f64> = survivors.iter().map(Node::f).collect();
    fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(fs, vec![1.0, 2.0, 3.0]);
    assert_eq!(stats.families_rescued_by_reservation, 0);
}

#[test]
fn select_beam_survivors_diversity_slots_clamped_to_beam_width() {
    // diversity_slots > beam_width must not panic or under-flow
    // (beam_width - diversity_slots).
    let nodes = vec![family_node(1.0, "A"), family_node(2.0, "B")];
    let (survivors, _) = select_beam_survivors(nodes, 1, 5, BeamDiversityPolicy::Active);
    assert_eq!(survivors.len(), 1);
}

#[test]
fn select_beam_survivors_fewer_nodes_than_beam_width_returns_all() {
    let nodes = vec![family_node(1.0, "A"), family_node(2.0, "B")];
    for policy in [
        BeamDiversityPolicy::Off,
        BeamDiversityPolicy::DiagnosticsOnly,
        BeamDiversityPolicy::Active,
    ] {
        let (survivors, _) = select_beam_survivors(nodes.clone(), 10, 2, policy);
        assert_eq!(survivors.len(), 2, "{policy:?}");
    }
}

#[test]
fn select_beam_survivors_rescued_node_trace_ids_only_covers_traced_nodes() {
    // beam_width=2, diversity_slots=1 -> score_slots=1: family "A"
    // (f=1.0) already fills the one score slot, leaving the traced "B"
    // node (f=2.0) as the only, and therefore rescued, remainder
    // candidate.
    let nodes = vec![family_node(1.0, "A"), traced_family_node(2.0, "B", 42)];
    let (survivors, stats) = select_beam_survivors(nodes, 2, 1, BeamDiversityPolicy::Active);
    assert_eq!(survivors.len(), 2);
    assert_eq!(stats.rescued_node_trace_ids, vec![42]);
}

#[test]
fn beam_prune_returns_none_when_beam_width_zero() {
    let mut heap: BinaryHeap<Node> = (0..5).map(|i| node(i as f64)).collect();
    let (stats, trace_ranks, _) = beam_prune(&mut heap, 0, BeamDiversityPolicy::Off, 0);
    assert_eq!(stats, None);
    assert!(trace_ranks.is_empty());
    assert_eq!(heap.len(), 5, "beam_width=0 must not truncate");
}

#[test]
fn beam_prune_returns_none_when_heap_within_beam_width() {
    let mut heap: BinaryHeap<Node> = (0..3).map(|i| node(i as f64)).collect();
    let (stats, trace_ranks, _) = beam_prune(&mut heap, 10, BeamDiversityPolicy::Off, 0);
    assert_eq!(stats, None);
    assert!(trace_ranks.is_empty());
    assert_eq!(heap.len(), 3);
}

#[test]
fn beam_prune_reports_exact_eviction_stats() {
    // f = 0.0, 1.0, 2.0, 3.0, 4.0 -- keep the best 2 (lowest f).
    let mut heap: BinaryHeap<Node> = (0..5).map(|i| node(i as f64)).collect();
    let (evicted_n, evicted_min, evicted_max, boundary) =
        beam_prune(&mut heap, 2, BeamDiversityPolicy::Off, 0)
            .0
            .unwrap();
    assert_eq!(evicted_n, 3, "5 nodes - beam_width 2 = 3 evicted");
    assert_eq!(evicted_min, 2.0, "lowest f among the evicted (f=2,3,4)");
    assert_eq!(evicted_max, 4.0, "highest f among the evicted");
    assert_eq!(boundary, 1.0, "f of the worst *retained* node (f=0,1)");
    assert_eq!(heap.len(), 2);
    // Retained nodes must indeed be the two lowest-f ones.
    let mut retained: Vec<f64> = heap.iter().map(Node::f).collect();
    retained.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(retained, vec![0.0, 1.0]);
}

#[test]
fn beam_prune_reports_survived_and_evicted_trace_ranks() {
    // f = 0,1,2,3,4; beam_width=2 keeps rank 0,1 (f=0,1), evicts rank 2,3,4.
    let mut heap: BinaryHeap<Node> = vec![
        traced_node(0.0, 100),
        traced_node(2.0, 101),
        node(1.0),
        node(3.0),
        node(4.0),
    ]
    .into_iter()
    .collect();
    let (_, trace_ranks, _) = beam_prune(&mut heap, 2, BeamDiversityPolicy::Off, 0);
    let mut by_id: FxHashMap<u64, (usize, bool)> = trace_ranks
        .into_iter()
        .map(|(id, rank, survived)| (id, (rank, survived)))
        .collect();
    assert_eq!(by_id.remove(&100), Some((0, true)), "f=0.0 -> rank 0, kept");
    assert_eq!(
        by_id.remove(&101),
        Some((2, false)),
        "f=2.0 -> rank 2, evicted (beam_width=2)"
    );
}

#[test]
fn beam_prune_reports_no_trace_ranks_when_nothing_evicted() {
    // No truncation means no sort, so there is no real rank to report --
    // a traced node here must keep its as-created default rather than
    // being reported as a fabricated rank 0.
    let mut heap: BinaryHeap<Node> = vec![traced_node(0.0, 7), node(1.0)].into_iter().collect();
    let (stats, trace_ranks, _) = beam_prune(&mut heap, 10, BeamDiversityPolicy::Off, 0);
    assert_eq!(stats, None, "heap smaller than beam_width -> no eviction");
    assert!(trace_ranks.is_empty());
}

// ── beam_prune integration tests for BeamDiversityPolicy (rollout
//    stage 3 -- wiring select_beam_survivors into beam_prune itself) ──

fn crowded_family_heap() -> BinaryHeap<Node> {
    // 3 nodes family "A" (best scores) + 1 node family "B" (worst) --
    // pure top-3 excludes B entirely; a diversity slot should rescue it.
    vec![
        family_node(1.0, "A"),
        family_node(2.0, "A"),
        family_node(3.0, "A"),
        family_node(4.0, "B"),
    ]
    .into_iter()
    .collect()
}

#[test]
fn beam_prune_diagnostics_only_matches_off_survivor_set_exactly() {
    let mut off_heap = crowded_family_heap();
    let (off_stats, _, off_diversity) = beam_prune(&mut off_heap, 3, BeamDiversityPolicy::Off, 1);

    let mut diag_heap = crowded_family_heap();
    let (diag_stats, _, diag_diversity) =
        beam_prune(&mut diag_heap, 3, BeamDiversityPolicy::DiagnosticsOnly, 1);

    let mut off_fs: Vec<f64> = off_heap.iter().map(Node::f).collect();
    let mut diag_fs: Vec<f64> = diag_heap.iter().map(Node::f).collect();
    off_fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    diag_fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        off_fs, diag_fs,
        "DiagnosticsOnly must never change beam_prune's actual survivors"
    );
    assert_eq!(
        off_stats, diag_stats,
        "eviction bookkeeping stays identical too"
    );
    assert_eq!(off_diversity, DiversityReservationStats::default());
    assert_eq!(diag_diversity.families_rescued_by_reservation, 1);
}

#[test]
fn beam_prune_active_rescues_underrepresented_family() {
    let mut heap = crowded_family_heap();
    let (_, _, diversity) = beam_prune(&mut heap, 3, BeamDiversityPolicy::Active, 1);
    let mut fs: Vec<f64> = heap.iter().map(Node::f).collect();
    fs.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(fs, vec![1.0, 2.0, 4.0], "family B (f=4.0) must be rescued");
    assert_eq!(diversity.families_rescued_by_reservation, 1);
}

#[test]
fn dedup_counts_ignores_same_template_repeats_for_cross_template_duplicates() {
    let entries = [
        RetroEntry {
            rule_name: "extracted_1".to_string(),
            template_id: "smirks-sha256:aaa".to_string(),
            step_cost: 1.0,
            precursor_smiles: retro_precursors(&["CC", "O"]),
        },
        RetroEntry {
            rule_name: "extracted_1".to_string(),
            template_id: "smirks-sha256:aaa".to_string(),
            step_cost: 1.0,
            precursor_smiles: retro_precursors(&["O", "CC"]),
        },
    ];
    let (cross_dup, after_same_template, after_cross_template) = dedup_counts(&entries);
    assert_eq!(
        cross_dup, 0,
        "identical signature from the SAME template is not cross-template duplication"
    );
    assert_eq!(
        after_same_template, 1,
        "both entries collapse to one (template_id, signature) pair"
    );
    assert_eq!(after_cross_template, 1);
}

#[test]
fn dedup_counts_detects_cross_template_collision() {
    let entries = vec![
        RetroEntry {
            rule_name: "extracted_1".to_string(),
            template_id: "smirks-sha256:aaa".to_string(),
            step_cost: 1.0,
            precursor_smiles: retro_precursors(&["CC", "O"]),
        },
        RetroEntry {
            rule_name: "extracted_2".to_string(),
            template_id: "smirks-sha256:bbb".to_string(),
            // Same multiset, different order -- must still collide (sorted signature).
            precursor_smiles: retro_precursors(&["O", "CC"]),
            step_cost: 1.0,
        },
        RetroEntry {
            rule_name: "extracted_3".to_string(),
            template_id: "smirks-sha256:ccc".to_string(),
            precursor_smiles: retro_precursors(&["N"]),
            step_cost: 1.0,
        },
    ];
    let (cross_dup, after_same_template, after_cross_template) = dedup_counts(&entries);
    assert_eq!(
        cross_dup, 1,
        "extracted_2 duplicates extracted_1's signature; extracted_3 is distinct"
    );
    assert_eq!(
        after_same_template, 3,
        "all 3 have distinct (template_id, signature) pairs"
    );
    assert_eq!(
        after_cross_template, 2,
        "extracted_1/extracted_2 share one signature; extracted_3 is the second"
    );
}

#[test]
fn hot_loop_dedup_preserves_cross_template_provenance() {
    let entries = [
        RetroEntry {
            rule_name: "extracted_1".to_string(),
            template_id: "smirks-sha256:aaa".to_string(),
            step_cost: 1.0,
            precursor_smiles: retro_precursors(&["CC", "O"]),
        },
        RetroEntry {
            rule_name: "extracted_1".to_string(),
            template_id: "smirks-sha256:aaa".to_string(),
            step_cost: 1.0,
            precursor_smiles: retro_precursors(&["O", "CC"]),
        },
        RetroEntry {
            rule_name: "extracted_2".to_string(),
            template_id: "smirks-sha256:bbb".to_string(),
            step_cost: 1.0,
            precursor_smiles: retro_precursors(&["CC", "O"]),
        },
    ];
    let mut seen = FxHashSet::default();
    assert!(insert_same_template_signature(&mut seen, &entries[0]));
    assert!(!insert_same_template_signature(&mut seen, &entries[1]));
    assert!(insert_same_template_signature(&mut seen, &entries[2]));
    assert_eq!(seen.len(), 2);
}

#[test]
fn classify_provenance_distinguishes_handcrafted_file_backed_and_hash_atom() {
    assert_eq!(
        classify_provenance("rule:esterification", "[C:1](=O)O.[O:2]>>..."),
        CandidateProvenance::Handcrafted
    );
    assert_eq!(
        classify_provenance("smirks-sha256:abc", "[C:1](=O)O.[O:2]>>..."),
        CandidateProvenance::FileBacked
    );
    assert_eq!(
        classify_provenance("smirks-sha256:abc", "[#7:2]:[c:1]>>..."),
        CandidateProvenance::HashAtom
    );
}

#[test]
fn crowd_out_diagnostics_default_off_when_beam_unlimited() {
    let env = aspirin_env();
    let rules = default_rules();
    let (_, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).unwrap();
    assert_eq!(stats.crowd_out.beam_prune_invocations, 0);
    assert_eq!(stats.crowd_out.candidates_evicted_total, 0);
    assert_eq!(stats.crowd_out.evicted_f_min, None);
    assert_eq!(stats.crowd_out.evicted_f_max, None);
    assert_eq!(stats.crowd_out.final_beam_boundary_f, None);
}

#[test]
fn crowd_out_diagnostics_records_eviction_under_tight_beam() {
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_beam = SearchConfig {
        max_depth: 3,
        max_routes: 3,
        beam_width: 1,
        ..Default::default()
    };
    let (_, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam).unwrap();
    assert!(
        stats.crowd_out.beam_prune_invocations > 0,
        "beam_width=1 on a multi-rule target must trigger at least one prune"
    );
    assert!(stats.crowd_out.candidates_evicted_total > 0);
    // evicted_f_min/max are running aggregates across every beam_prune
    // invocation in the search (g grows with depth, so an early, cheap
    // prune's evicted_min can legitimately be lower than a later, deeper
    // prune's boundary -- these are not from the same invocation, so
    // only self-consistency is checked here; see
    // `beam_prune_reports_exact_eviction_stats` for the single-invocation
    // ordering guarantee).
    let evicted_min = stats.crowd_out.evicted_f_min.expect("must be Some");
    let evicted_max = stats.crowd_out.evicted_f_max.expect("must be Some");
    assert!(evicted_min <= evicted_max);
    assert!(stats.crowd_out.final_beam_boundary_f.is_some());
}

#[test]
fn crowd_out_diagnostics_stock_and_non_stock_candidates_are_counted() {
    let env = aspirin_env();
    let rules = default_rules();
    let (_, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).unwrap();
    assert!(
        stats.crowd_out.stock_terminal_candidates > 0,
        "aspirin's search must encounter stock hits (acetic/salicylic acid)"
    );
    assert!(stats.crowd_out.stock_terminal_candidates + stats.crowd_out.non_stock_candidates > 0);
    assert!(stats.crowd_out.rules_attempted_total > 0);
}

#[test]
fn crowd_out_diagnostics_records_bond_index_element_filter_counts() {
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_bond_index = SearchConfig {
        max_depth: 2,
        max_routes: 2,
        bond_index: true,
        ..Default::default()
    };
    let (_, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_bond_index).unwrap();
    assert!(stats.crowd_out.bond_index_candidates_before_element_filter > 0);
    assert!(
        stats.crowd_out.bond_index_candidates_after_element_filter > 0,
        "the aspirin search must retain at least one eligible indexed rule"
    );
    assert!(
        stats.crowd_out.bond_index_candidates_after_element_filter
            <= stats.crowd_out.bond_index_candidates_before_element_filter
    );
}

#[test]
fn bond_index_empty_result_falls_back_to_full_rule_set() {
    let env = ChemEnv::in_memory(&["O"]);
    let rules = vec![RetroRule {
        name: "carbon_bond_probe".to_owned(),
        template_id: "rule:carbon_bond_probe".to_owned(),
        smirks: "[C:1][C:2]>>[C:1].[C:2]".to_owned(),
        weight: 1.0,
        required_elements: 0,
    }];
    let config = SearchConfig {
        max_depth: 1,
        max_routes: 1,
        bond_index: true,
        ..Default::default()
    };
    let (_, stats) = find_routes("O", &env, &rules, &config).unwrap();
    assert_eq!(stats.crowd_out.bond_index_empty_fallbacks, 1);
}

#[test]
fn crowd_out_diagnostics_branching_by_depth_sums_match_top_level_stats() {
    let env = aspirin_env();
    let rules = default_rules();
    let (_, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).unwrap();
    assert!(!stats.crowd_out.branching_by_depth.is_empty());
    let sum_expanded: u64 = stats
        .crowd_out
        .branching_by_depth
        .values()
        .map(|d| d.nodes_expanded)
        .sum();
    let sum_children: u64 = stats
        .crowd_out
        .branching_by_depth
        .values()
        .map(|d| d.children_produced)
        .sum();
    assert_eq!(
        sum_expanded, stats.nodes_expanded,
        "per-depth nodes_expanded must sum to the top-level total"
    );
    assert_eq!(
        sum_children, stats.matched_templates,
        "per-depth children_produced must sum to matched_templates \
             (both are bumped at the same call site)"
    );
}

#[test]
fn crowd_out_diagnostics_are_deterministic_across_repeated_runs() {
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_beam = SearchConfig {
        max_depth: 3,
        max_routes: 3,
        beam_width: 2,
        ..Default::default()
    };
    let (_, stats1) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam).unwrap();
    let (_, stats2) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam).unwrap();
    let j1 = serde_json::to_string(&stats1.crowd_out).unwrap();
    let j2 = serde_json::to_string(&stats2.crowd_out).unwrap();
    assert_eq!(
        j1, j2,
        "identical inputs must yield byte-identical diagnostics"
    );
}

#[test]
fn timing_diagnostics_defaults_to_zero() {
    let env = aspirin_env();
    let rules = default_rules();
    let (_, stats) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).expect("search runs");
    assert_eq!(
        stats.crowd_out.retro_expansion_wall_time_us, 0,
        "must stay 0 -- and therefore deterministic across repeated runs -- unless \
             SearchConfig::timing_diagnostics is explicitly opted into"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn timing_diagnostics_opt_in_records_real_time() {
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_timed = SearchConfig {
        timing_diagnostics: true,
        ..cfg(3)
    };
    let (_, stats) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_timed).expect("search runs");
    assert!(
        stats.retro_cache_misses > 0,
        "sanity check: this target must produce at least one retro-cache-miss \
             expansion for this test to be meaningful"
    );
    assert!(
        stats.crowd_out.retro_expansion_wall_time_us > 0,
        "opted into timing_diagnostics with a real cache-miss expansion, so real \
             elapsed time must have been recorded: {:?}",
        stats.crowd_out
    );
}

#[test]
fn spectator_bond_policy_off_by_default_produces_empty() {
    let env = aspirin_env();
    let rules = default_rules();
    let (_, stats) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).expect("search runs");
    assert!(
        stats.crowd_out.spectator_bond_loss_findings.is_empty(),
        "must stay empty unless SearchConfig::spectator_bond_policy is explicitly opted \
             into: {:?}",
        stats.crowd_out.spectator_bond_loss_findings
    );
    assert!(stats.crowd_out.spectator_bond_gated_out.is_empty());
}

#[test]
fn spectator_bond_policy_diagnostics_only_runs_without_error_on_default_rules() {
    // default_rules() are hand-crafted and not expected to exhibit
    // spectator bond loss themselves (real positive controls are all
    // extracted templates, covered end-to-end by candidate.rs's
    // raw_propose_spectator_bond_policy_diagnostics_only_detects_known_positive_control).
    // This test only confirms the opt-in policy is wired all the way
    // through find_routes without panicking or changing route output.
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_diag = SearchConfig {
        spectator_bond_policy: SpectatorBondPolicy::DiagnosticsOnly,
        ..cfg(3)
    };
    let (routes_on, stats_on) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_diag).expect("search runs");
    let (routes_off, _) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).expect("search runs");
    assert_eq!(
        routes_on.len(),
        routes_off.len(),
        "opting into spectator_bond_policy: DiagnosticsOnly must never change which routes \
             are found"
    );
    assert!(stats_on.crowd_out.spectator_bond_loss_findings.is_empty());
    assert!(stats_on.crowd_out.spectator_bond_gated_out.is_empty());
}

#[test]
fn spectator_bond_policy_gated_runs_without_error_on_default_rules() {
    // Same rationale as the DiagnosticsOnly test above: default_rules()
    // exhibit no known spectator-bond defect on this target, so Gated
    // must be a pure no-op here too -- this only confirms the policy is
    // wired through without panicking or changing route output when
    // there is nothing to gate. Gated's actual exclusion behavior is
    // covered end-to-end by candidate.rs's
    // raw_propose_spectator_bond_policy_gated_excludes_known_positive_control.
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_gated = SearchConfig {
        spectator_bond_policy: SpectatorBondPolicy::Gated,
        ..cfg(3)
    };
    let (routes_gated, stats_gated) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_gated).expect("search runs");
    let (routes_off, _) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).expect("search runs");
    assert_eq!(
        routes_gated.len(),
        routes_off.len(),
        "Gated must never change route output when nothing it can evaluate is defective"
    );
    assert!(stats_gated.crowd_out.spectator_bond_gated_out.is_empty());
}

#[test]
fn route_steps_are_populated() {
    // Non-BB target must produce routes whose steps are non-empty.
    let env = aspirin_env();
    let rules = default_rules();
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3))
        .unwrap()
        .0;
    let non_zero: Vec<_> = routes.iter().filter(|r| r.depth > 0).collect();
    assert!(
        !non_zero.is_empty(),
        "must find at least one multi-step route"
    );
    for r in non_zero {
        assert!(
            !r.steps.is_empty(),
            "route with depth>0 must have non-empty steps"
        );
        for step in &r.steps {
            assert!(!step.rule.is_empty(), "step.rule must be non-empty");
            assert!(!step.target.is_empty(), "step.target must be non-empty");
            assert!(
                !step.precursors.is_empty(),
                "step.precursors must be non-empty"
            );
        }
    }
}

#[test]
fn is_extracted_template_detects_name_prefix_only() {
    assert!(is_extracted_template("extracted_0"));
    assert!(is_extracted_template("extracted_1234"));
    assert!(!is_extracted_template("suzuki_retro"));
    assert!(!is_extracted_template("cc_single_cleavage"));
}

#[test]
fn absent_metadata_fields_are_omitted_from_json() {
    // An extracted-template-shaped step (metadata_source/scope both None) must
    // serialize with neither key present, so pre-existing JSON consumers see no
    // change from before these fields were added.
    let step = ReactionStep {
        rule: "extracted_0".to_string(),
        template_id: "smirks-sha256:deadbeef".to_string(),
        target: "CC(=O)O".to_string(),
        precursors: vec!["C".to_string(), "O=C=O".to_string()],
        conditions: None,
        atom_economy: None,
        atom_economy_raw_percent: None,
        atom_economy_status: AtomEconomyStatus::NotEvaluable,
        step_confidence: 0.5,
        procedure_hint: None,
        reaction_family: None,
        metadata_source: None,
        metadata_scope: None,
        evidence: None,
    };
    let json = serde_json::to_string(&step).unwrap();
    assert!(
        !json.contains("metadata_source")
            && !json.contains("metadata_scope")
            && !json.contains("evidence"),
        "absent metadata fields must be omitted from JSON, got: {json}"
    );
}

// ── Issue #79: atom_economy must never silently clamp ──────────────

#[test]
fn classify_atom_economy_normal_case_unchanged() {
    let (status, display) = classify_atom_economy(Some(87.5));
    assert_eq!(status, AtomEconomyStatus::Normal);
    assert_eq!(display, Some(87.5));
}

#[test]
fn classify_atom_economy_exactly_100_is_normal() {
    let (status, display) = classify_atom_economy(Some(100.0));
    assert_eq!(status, AtomEconomyStatus::Normal);
    assert_eq!(display, Some(100.0));
}

#[test]
fn classify_atom_economy_above_range_is_never_clamped_into_display() {
    // The historical bug: (raw).min(100.0) silently turned 183.4 into
    // 100.0, making a route with an unrepresented mass gap look like a
    // perfect one.
    let (status, display) = classify_atom_economy(Some(183.4));
    assert_eq!(status, AtomEconomyStatus::AboveExpectedRange);
    assert_eq!(
        display, None,
        "a ratio above the expected range must never be reported as a display value, clamped or otherwise"
    );
}

#[test]
fn classify_atom_economy_not_evaluable_when_no_raw_ratio() {
    let (status, display) = classify_atom_economy(None);
    assert_eq!(status, AtomEconomyStatus::NotEvaluable);
    assert_eq!(display, None);
}

#[test]
fn classify_atom_economy_nan_is_not_evaluable() {
    let (status, display) = classify_atom_economy(Some(f64::NAN));
    assert_eq!(status, AtomEconomyStatus::NotEvaluable);
    assert_eq!(display, None);
}

#[test]
fn classify_atom_economy_positive_infinity_is_not_evaluable() {
    let (status, display) = classify_atom_economy(Some(f64::INFINITY));
    assert_eq!(status, AtomEconomyStatus::NotEvaluable);
    assert_eq!(display, None);
}

#[test]
fn classify_atom_economy_negative_infinity_is_not_evaluable() {
    let (status, display) = classify_atom_economy(Some(f64::NEG_INFINITY));
    assert_eq!(status, AtomEconomyStatus::NotEvaluable);
    assert_eq!(display, None);
}

// ── compute_atom_economy_raw: the all-or-nothing denominator ────────

#[test]
fn compute_raw_one_unparseable_precursor_is_not_evaluable() {
    // Must not silently drop the malformed entry and compute a ratio
    // over just the remaining (valid) precursor -- that would inflate
    // the ratio exactly the way the historical clamp did.
    let raw = compute_atom_economy_raw("CCO", &["not_a_smiles(((".to_string(), "C".to_string()]);
    assert_eq!(raw, None);
}

#[test]
fn compute_raw_unparseable_target_is_not_evaluable() {
    let raw = compute_atom_economy_raw("not_a_smiles(((", &["CCO".to_string()]);
    assert_eq!(raw, None);
}

#[test]
fn compute_raw_empty_precursors_is_not_evaluable() {
    // Also exercises the zero-denominator path: an empty precursor list
    // sums to a weight of exactly 0.0.
    let raw = compute_atom_economy_raw("CCO", &[]);
    assert_eq!(raw, None);
}

#[test]
fn compute_raw_normal_case_matches_direct_molecular_weight_ratio() {
    let target_w = molecular_weight(&mol_from_smiles("CCO").unwrap());
    let precursor_w = molecular_weight(&mol_from_smiles("CC=O").unwrap());
    let raw = compute_atom_economy_raw("CCO", &["CC=O".to_string()]).unwrap();
    assert!((raw - target_w / precursor_w * 100.0).abs() < 1e-9);
}

#[test]
fn compute_raw_reagent_omission_lands_above_expected_range() {
    // Retro step: target = cyclohexane, precursor = benzene (H2 omitted
    // from the precursor list, as a common reagent never is tracked).
    // Every heavy (carbon) atom the target needs is supplied, but the
    // precursor list is lighter than the target -- this must classify
    // as AboveExpectedRange, not silently pass as Normal or crash.
    let raw = compute_atom_economy_raw("C1CCCCC1", &["c1ccccc1".to_string()]).unwrap();
    assert!(raw > 100.0, "expected > 100%, got {raw}");
    let (status, display) = classify_atom_economy(Some(raw));
    assert_eq!(status, AtomEconomyStatus::AboveExpectedRange);
    assert_eq!(display, None);
}

#[test]
fn above_range_step_omits_atom_economy_but_keeps_raw_and_status_in_json() {
    let raw = 183.4;
    let (status, display) = classify_atom_economy(Some(raw));
    let step = ReactionStep {
        rule: "extracted_0".to_string(),
        template_id: "smirks-sha256:deadbeef".to_string(),
        target: "CC(=O)O".to_string(),
        precursors: vec!["C".to_string()],
        conditions: None,
        atom_economy: display,
        atom_economy_raw_percent: Some(raw),
        atom_economy_status: status,
        step_confidence: 0.5,
        procedure_hint: None,
        reaction_family: None,
        metadata_source: None,
        metadata_scope: None,
        evidence: None,
    };
    let json = serde_json::to_string(&step).unwrap();
    assert!(
        !json.contains("\"atom_economy\":"),
        "atom_economy must be absent (never a clamped 100.0), got: {json}"
    );
    assert!(
        json.contains("\"atom_economy_raw_percent\":183.4"),
        "the honest raw ratio must still be reported, got: {json}"
    );
    assert!(
        json.contains("\"atom_economy_status\":\"above_expected_range\""),
        "got: {json}"
    );
}

#[test]
fn compute_raw_precursor_excess_is_normal_well_under_100() {
    // Opposite direction: precursors heavier than the target (a leaving
    // group is dropped) is the ordinary, expected case, not a status of
    // its own.
    let raw = compute_atom_economy_raw("c1ccccc1", &["C1CCCCC1".to_string()]).unwrap();
    assert!(raw < 100.0, "expected < 100%, got {raw}");
    let (status, _) = classify_atom_economy(Some(raw));
    assert_eq!(status, AtomEconomyStatus::Normal);
}

#[test]
fn atom_economy_fields_json_round_trip_by_status() {
    fn step_with(
        status: AtomEconomyStatus,
        display: Option<f64>,
        raw: Option<f64>,
    ) -> ReactionStep {
        ReactionStep {
            rule: "extracted_0".to_string(),
            template_id: "smirks-sha256:deadbeef".to_string(),
            target: "CC(=O)O".to_string(),
            precursors: vec!["C".to_string()],
            conditions: None,
            atom_economy: display,
            atom_economy_raw_percent: raw,
            atom_economy_status: status,
            step_confidence: 0.5,
            procedure_hint: None,
            reaction_family: None,
            metadata_source: None,
            metadata_scope: None,
            evidence: None,
        }
    }

    let normal = step_with(AtomEconomyStatus::Normal, Some(87.5), Some(87.5));
    let v: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&normal).unwrap()).unwrap();
    assert_eq!(v["atom_economy"], serde_json::json!(87.5));
    assert_eq!(v["atom_economy_raw_percent"], serde_json::json!(87.5));
    assert_eq!(v["atom_economy_status"], serde_json::json!("normal"));

    let above = step_with(AtomEconomyStatus::AboveExpectedRange, None, Some(183.4));
    let v: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&above).unwrap()).unwrap();
    assert!(v.get("atom_economy").is_none());
    assert_eq!(v["atom_economy_raw_percent"], serde_json::json!(183.4));
    assert_eq!(
        v["atom_economy_status"],
        serde_json::json!("above_expected_range")
    );

    let not_evaluable = step_with(AtomEconomyStatus::NotEvaluable, None, None);
    let v: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&not_evaluable).unwrap()).unwrap();
    assert!(v.get("atom_economy").is_none());
    assert!(v.get("atom_economy_raw_percent").is_none());
    assert_eq!(v["atom_economy_status"], serde_json::json!("not_evaluable"));
}

#[test]
fn handcrafted_rule_step_is_tagged() {
    // default_rules() contains only hand-crafted rules (no extracted templates
    // loaded), so every step of every route found here must be hand-crafted.
    let env = aspirin_env();
    let rules = default_rules();
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3))
        .unwrap()
        .0;
    let non_zero: Vec<_> = routes.iter().filter(|r| r.depth > 0).collect();
    assert!(
        !non_zero.is_empty(),
        "must find at least one multi-step route"
    );
    for r in non_zero {
        for step in &r.steps {
            assert_eq!(
                step.metadata_source,
                Some(MetadataSource::HandcraftedDefault),
                "step using hand-crafted rule {:?} must be tagged HandcraftedDefault",
                step.rule
            );
            assert_eq!(
                step.metadata_scope,
                Some(EvidenceScope::ReactionFamily),
                "step using hand-crafted rule {:?} must be scoped ReactionFamily",
                step.rule
            );
        }
    }
}

#[test]
fn no_metadata_configured_means_no_evidence() {
    // config.template_metadata defaults to None -- every step.evidence must be
    // None, reproducing pre-existing (pre-evidence-sidecar) behavior exactly.
    let env = aspirin_env();
    let rules = default_rules();
    let routes = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3))
        .unwrap()
        .0;
    assert!(!routes.is_empty());
    for route in &routes {
        for step in &route.steps {
            assert!(
                step.evidence.is_none(),
                "no metadata sidecar configured -- step.evidence must stay None"
            );
            assert!(
                !step.template_id.is_empty(),
                "template_id must always be populated"
            );
        }
    }
}

#[test]
fn evidence_attached_only_to_matching_template_id() {
    let env = aspirin_env();
    let rules = default_rules();
    let target_template_id = rules
        .iter()
        .find(|r| r.name == "ester_cleavage")
        .unwrap()
        .template_id
        .clone();

    let mut templates = std::collections::HashMap::new();
    templates.insert(
        target_template_id.clone(),
        crate::evidence::TemplateMetadataEntry {
            warnings: vec![crate::evidence::ReactionWarning {
                code: "test_code".to_string(),
                severity: crate::evidence::WarningSeverity::Low,
                message: "test warning".to_string(),
                source: MetadataSource::Literature,
                scope: EvidenceScope::Template,
                reference_ids: vec![],
            }],
            ..Default::default()
        },
    );
    let config = SearchConfig {
        template_metadata: Some(templates),
        ..cfg(3)
    };
    let routes = find_routes("CCOC(=O)CC(=O)c1ccccc1", &env, &rules, &config)
        .unwrap()
        .0;

    let mut saw_match = false;
    let mut saw_non_match = false;
    for route in &routes {
        for step in &route.steps {
            if step.template_id == target_template_id {
                assert!(
                    step.evidence.is_some(),
                    "step using the metadata-matched template must get evidence"
                );
                saw_match = true;
            } else {
                assert!(
                    step.evidence.is_none(),
                    "step using a non-matched template must not get evidence"
                );
                saw_non_match = true;
            }
        }
    }
    assert!(saw_match, "expected at least one step using ester_cleavage");
    assert!(
        saw_non_match,
        "expected at least one step using a different rule"
    );
}

#[test]
fn symmetric_biaryl_routes_deduplicated() {
    // Biphenyl is symmetric: both orientations of Suzuki retro yield the same
    // precursor set {Brc1ccccc1, OB(O)c1ccccc1}. The search must dedup to ≤ 1 route.
    let env = ChemEnv::in_memory(&["Brc1ccccc1", "OB(O)c1ccccc1"]);
    let rules = default_rules();
    let cfg = SearchConfig {
        max_depth: 2,
        max_routes: 10,
        beam_width: 0,
        ..Default::default()
    };
    let routes = find_routes("c1ccc(-c2ccccc2)cc1", &env, &rules, &cfg)
        .unwrap()
        .0;
    // Both orientations resolve to identical BB sets — expect exactly 1 unique route.
    assert_eq!(
        routes.len(),
        1,
        "symmetric biphenyl should produce exactly 1 deduplicated route; got {}",
        routes.len()
    );
}

#[test]
fn confidence_is_between_zero_and_one() {
    let env = aspirin_env();
    let rules = default_rules();
    let (routes, _) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).unwrap();
    assert!(!routes.is_empty(), "must find at least one route");
    for route in &routes {
        assert!(
            (0.0..=1.0).contains(&route.confidence),
            "confidence {} out of [0,1]",
            route.confidence
        );
    }
}

#[test]
fn search_stats_nodes_expanded_nonzero() {
    let env = ChemEnv::in_memory(&["O"]); // only water — aspirin unsolvable
    let rules = default_rules();
    let (routes, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(2)).unwrap();
    assert!(
        routes.is_empty(),
        "aspirin should be unsolvable with only water as BB"
    );
    assert!(
        stats.nodes_expanded > 0,
        "nodes_expanded must be > 0 even for failed search"
    );
}

#[test]
fn avoid_elements_removes_forbidden_bbs() {
    let env = aspirin_env();
    let rules = default_rules();
    let config = SearchConfig {
        forbidden_elements: crate::chem_env::elem_symbols_to_mask("Cl"),
        ..cfg(3)
    };
    let (routes, _) = find_routes("CCOC(=O)CC(=O)c1ccccc1", &env, &rules, &config).unwrap();
    for route in &routes {
        for bb in &route.building_blocks {
            assert!(!bb.contains("Cl"), "BB {bb} contains forbidden element Cl");
        }
    }
}

#[test]
fn find_routes_returns_stats_tuple() {
    let env = aspirin_env();
    let rules = default_rules();
    // Just verify the return type is a tuple and stats has a reasonable value.
    let (routes, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg(3)).unwrap();
    assert!(!routes.is_empty());
    assert!(stats.nodes_expanded >= routes.len() as u64);
}

struct FixedTemplatePolicy {
    calls: std::sync::atomic::AtomicUsize,
}

impl TemplatePolicy for FixedTemplatePolicy {
    fn rank_templates(&self, _target: &str, templates: &[TemplateInfo]) -> TemplatePolicyDecision {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        TemplatePolicyDecision {
            scores: templates
                .iter()
                .take(2)
                .enumerate()
                .map(|(index, template)| TemplatePolicyScore {
                    template_id: template.template_id.clone(),
                    score: if index == 0 { 2.0 } else { 1.0 },
                })
                .collect(),
            abstained: false,
        }
    }
}

#[test]
fn template_policy_prior_is_ordering_only_and_cached_per_target() {
    let rules = default_rules();
    let policy = std::sync::Arc::new(FixedTemplatePolicy {
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let prior = TemplatePolicyPrior::new(policy.clone(), &rules);
    let first = prior.prior(&rules[0].name, "CCO");
    let second = prior.prior(&rules[1].name, "CCO");
    assert!(first > second);
    assert_eq!(
        prior.prior_for_template(&rules[0].template_id, &rules[0].name, "CCO"),
        first
    );
    assert_eq!(prior.prior(&rules[1].name, "C(C)O"), second);
    assert_eq!(policy.calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn template_policy_prior_falls_back_on_abstain() {
    struct AbstainingPolicy;
    impl TemplatePolicy for AbstainingPolicy {
        fn rank_templates(
            &self,
            _target: &str,
            _templates: &[TemplateInfo],
        ) -> TemplatePolicyDecision {
            TemplatePolicyDecision {
                scores: Vec::new(),
                abstained: true,
            }
        }
    }
    let rules = default_rules();
    let expected = FrequencyPrior::from_rules(&rules).prior(&rules[0].name, "CCO");
    let prior = TemplatePolicyPrior::new(std::sync::Arc::new(AbstainingPolicy), &rules);
    assert_eq!(prior.prior(&rules[0].name, "CCO"), expected);
}

#[test]
fn template_policy_receives_standardized_canonical_target() {
    struct RecordingPolicy {
        targets: std::sync::Mutex<Vec<String>>,
    }

    impl TemplatePolicy for RecordingPolicy {
        fn rank_templates(
            &self,
            target: &str,
            _templates: &[TemplateInfo],
        ) -> TemplatePolicyDecision {
            self.targets.lock().unwrap().push(target.to_owned());
            TemplatePolicyDecision::default()
        }
    }

    let rules = default_rules();
    let policy = std::sync::Arc::new(RecordingPolicy {
        targets: std::sync::Mutex::new(Vec::new()),
    });
    let prior = TemplatePolicyPrior::new(policy.clone(), &rules);
    let _ = prior.prior(&rules[0].name, "OCC");
    let expected = canonical_stock_identity_from_smiles("OCC").unwrap();

    assert_eq!(policy.targets.lock().unwrap().as_slice(), [expected]);
}

#[test]
fn direct_generator_entries_keep_checked_proposals_in_search_shape() {
    struct FixtureGenerator;
    impl crate::retro_generator::RetroGenerator for FixtureGenerator {
        fn propose(
            &self,
            target: &str,
            _context: &crate::retro_generator::RetroGenerationContext,
        ) -> crate::retro_generator::RetroGeneratorDecision {
            crate::retro_generator::RetroGeneratorDecision {
                proposals: vec![crate::retro_generator::RetroProposal {
                    candidate_id: "fixture-1".to_owned(),
                    target: target.to_owned(),
                    precursors: vec!["CC".to_owned(), "O".to_owned()],
                    atom_mapping: None,
                    provenance: crate::retro_generator::GeneratorProvenance {
                        generator_id: "fixture".to_owned(),
                        generator_version: "1".to_owned(),
                        artifact_sha256: "sha256:fixture".to_owned(),
                        source_rank: 0,
                        model_confidence: Some(0.5),
                    },
                }],
                abstained: false,
            }
        }
    }

    let target = to_canonical(&mol_from_smiles("CCO").unwrap());
    let mut molecule_cache = FxHashMap::default();
    let (entries, diagnostics) =
        direct_generator_entries(&FixtureGenerator, &target, 0, &mut molecule_cache);
    assert_eq!(diagnostics.proposals, 1);
    assert_eq!(diagnostics.admitted, 1);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].rule_name, "direct_generator");
    assert_eq!(entries[0].template_id, "generator:fixture:fixture-1");
    assert_eq!(
        entries[0].precursor_smiles,
        vec![Arc::<str>::from("CC"), Arc::<str>::from("O")]
    );
    assert!(molecule_cache.contains_key("CC"));
}

#[test]
fn direct_generator_entries_drop_integrity_impossible_proposals() {
    struct InvalidGenerator;
    impl crate::retro_generator::RetroGenerator for InvalidGenerator {
        fn propose(
            &self,
            target: &str,
            _context: &crate::retro_generator::RetroGenerationContext,
        ) -> crate::retro_generator::RetroGeneratorDecision {
            crate::retro_generator::RetroGeneratorDecision {
                proposals: vec![crate::retro_generator::RetroProposal {
                    candidate_id: "missing-oxygen".to_owned(),
                    target: target.to_owned(),
                    precursors: vec!["CC".to_owned()],
                    atom_mapping: None,
                    provenance: crate::retro_generator::GeneratorProvenance {
                        generator_id: "invalid-fixture".to_owned(),
                        generator_version: "1".to_owned(),
                        artifact_sha256: "sha256:fixture".to_owned(),
                        source_rank: 0,
                        model_confidence: None,
                    },
                }],
                abstained: false,
            }
        }
    }

    let mut molecule_cache = FxHashMap::default();
    let (entries, diagnostics) =
        direct_generator_entries(&InvalidGenerator, "CCO", 0, &mut molecule_cache);
    assert!(entries.is_empty());
    assert_eq!(diagnostics.integrity_rejected, 1);
    assert!(molecule_cache.is_empty());
}

#[test]
fn direct_generator_rank_is_an_ordering_only_bonus() {
    struct RankedGenerator;
    impl crate::retro_generator::RetroGenerator for RankedGenerator {
        fn propose(
            &self,
            target: &str,
            _context: &crate::retro_generator::RetroGenerationContext,
        ) -> crate::retro_generator::RetroGeneratorDecision {
            let provenance = |rank| crate::retro_generator::GeneratorProvenance {
                generator_id: "ranked-fixture".to_owned(),
                generator_version: "1".to_owned(),
                artifact_sha256: "sha256:fixture".to_owned(),
                source_rank: rank,
                model_confidence: None,
            };
            crate::retro_generator::RetroGeneratorDecision {
                proposals: vec![
                    crate::retro_generator::RetroProposal {
                        candidate_id: "top".to_owned(),
                        target: target.to_owned(),
                        precursors: vec!["CC".to_owned(), "O".to_owned()],
                        atom_mapping: None,
                        provenance: provenance(0),
                    },
                    crate::retro_generator::RetroProposal {
                        candidate_id: "lower".to_owned(),
                        target: target.to_owned(),
                        precursors: vec!["CC".to_owned(), "O".to_owned()],
                        atom_mapping: None,
                        provenance: provenance(10),
                    },
                ],
                abstained: false,
            }
        }
    }

    let target = to_canonical(&mol_from_smiles("CCO").unwrap());
    let mut molecule_cache = FxHashMap::default();
    let (entries, diagnostics) =
        direct_generator_entries(&RankedGenerator, &target, 0, &mut molecule_cache);
    assert_eq!(entries.len(), 2);
    assert_eq!(diagnostics.admitted, 2);
    assert!(entries[0].step_cost < entries[1].step_cost);
    assert!((entries[0].step_cost - entries[1].step_cost).abs() < 0.021);
}

#[test]
fn staged_generator_retry_returns_native_success_without_running_generator_arm() {
    struct AdversarialGenerator;
    impl crate::retro_generator::RetroGenerator for AdversarialGenerator {
        fn propose(
            &self,
            target: &str,
            _context: &crate::retro_generator::RetroGenerationContext,
        ) -> crate::retro_generator::RetroGeneratorDecision {
            crate::retro_generator::RetroGeneratorDecision {
                proposals: vec![crate::retro_generator::RetroProposal {
                    candidate_id: "would-displace-native".to_owned(),
                    target: target.to_owned(),
                    precursors: vec!["CC".to_owned()],
                    atom_mapping: None,
                    provenance: crate::retro_generator::GeneratorProvenance {
                        generator_id: "adversarial-fixture".to_owned(),
                        generator_version: "1".to_owned(),
                        artifact_sha256: "sha256:fixture".to_owned(),
                        source_rank: 0,
                        model_confidence: Some(1.0),
                    },
                }],
                abstained: false,
            }
        }
    }

    let config = SearchConfig {
        max_depth: 3,
        max_routes: 1,
        beam_width: 10,
        retro_generator: Some(Arc::new(AdversarialGenerator)),
        ..Default::default()
    };
    let env = aspirin_env();
    let result = find_routes_with_retro_generator_retry(
        "CC(=O)Oc1ccccc1C(=O)O",
        &env,
        &default_rules(),
        &config,
        &SearchControl::unlimited(),
    )
    .unwrap();

    assert!(result.initial.is_none(), "native success must not retry");
    assert!(!result.selected.routes.is_empty());
    assert!(
        result
            .selected
            .routes
            .iter()
            .flat_map(|route| route.steps.iter())
            .all(|step| step.rule != "direct_generator")
    );
}

#[test]
fn generated_stock_miss_does_not_restandardize_canonical_smiles() {
    let env = ChemEnv::in_memory(&["CCO"]);
    let mut cache = FxHashMap::default();
    let mut diagnostics = StockLookupDiagnostics::default();
    let ethane = canonical_stock_identity_from_smiles("CC").unwrap();
    let ethanol = canonical_stock_identity_from_smiles("CCO").unwrap();

    assert!(!is_bb_cached(&ethane, &env, &mut cache, &mut diagnostics));
    assert_eq!(cache.get(&ethane), Some(&false));
    assert!(is_bb_cached(&ethanol, &env, &mut cache, &mut diagnostics));
    assert_eq!(cache.get(&ethanol), Some(&true));
    assert!(is_bb_cached(&ethanol, &env, &mut cache, &mut diagnostics));
    assert_eq!(diagnostics.cache_misses, 2);
    assert_eq!(diagnostics.cache_hits, 1);
    assert_eq!(diagnostics.positive_results, 1);
    assert_eq!(diagnostics.negative_results, 1);
}

#[test]
fn template_policy_prior_can_blend_back_to_legacy_frequency_ordering() {
    let rules = default_rules();
    let policy = std::sync::Arc::new(FixedTemplatePolicy {
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let hybrid = TemplatePolicyPrior::with_model_weight(policy, &rules, 0.0);
    let legacy = FrequencyPrior::from_rules(&rules);
    for rule in rules.iter().take(4) {
        assert_eq!(
            hybrid.prior_for_template(&rule.template_id, &rule.name, "CCO"),
            legacy.prior(&rule.name, "CCO")
        );
    }
}

#[test]
fn frontier_key_is_exact_order_independent_and_reopens_only_for_lower_g() {
    fn entry(smiles: &str) -> FEntry {
        FEntry {
            smiles: Arc::from(smiles),
            mol: Arc::new(mol_from_smiles(smiles).unwrap()),
        }
    }

    let a = entry("CCO");
    let b = entry("CCN");
    let c = entry("CCC");
    assert_eq!(
        frontier_key(&[a.clone(), b.clone()]),
        frontier_key(&[b.clone(), a.clone()])
    );
    assert_ne!(
        frontier_key(&[a.clone(), b.clone()]),
        frontier_key(&[a.clone(), c])
    );
    assert_ne!(
        frontier_key(&[a.clone(), b.clone()]),
        frontier_key(&[a.clone(), a.clone()])
    );

    let mut best = FxHashMap::default();
    assert!(should_expand_frontier(
        &[a.clone(), b.clone()],
        2.0,
        &mut best
    ));
    assert!(!should_expand_frontier(
        &[b.clone(), a.clone()],
        2.0,
        &mut best
    ));
    assert!(!should_expand_frontier(
        &[a.clone(), b.clone()],
        3.0,
        &mut best
    ));
    assert!(should_expand_frontier(&[b, a], 1.0, &mut best));
}

// ── E2 closed-set reopen regression ────────────────────────────────────
//
// This uses real `find_routes` and chematic SMIRKS application with a
// deliberately non-consistent prior/estimator. It forces a higher-cost
// arrival at M to be expanded before a later, cheaper arrival. The latter
// must reopen M; model hooks are public API and cannot rely on the A*
// consistency assumption that would make a boolean closed set sound.
//
//   T (ClCCI) --r_direct (bonus 0)--------------> M (BrCCBr)
//   T (ClCCI) --r_step1  (bonus 5)--> Y (BrCCI)
//                 Y      --r_step2  (bonus 5)--> M (BrCCBr)
//   M --r_final--------------------------------> Z (FCCF, the only BB)
//
#[test]
fn lower_cost_rearrival_reopens_the_same_frontier() {
    fn rr(name: &str, smirks: &str) -> RetroRule {
        RetroRule {
            name: name.to_string(),
            template_id: format!("rule:{name}"),
            smirks: smirks.to_string(),
            weight: 1.0,
            required_elements: 0,
        }
    }

    // Each halogen swap explicitly tracks its displaced halogen as a
    // second output fragment (bare "Cl"/"Br"/"I" -- implicit-H SMILES
    // for HCl/HBr/HI) so every step is heavy-atom-conserving: RENKIN
    // Bridge PR1's completed-route integrity gate rejects any candidate
    // where `synthesizability::compute_element_accounting` finds a step
    // whose target needs a heavy element its precursors don't jointly
    // supply, and the original single-fragment "just relabel the
    // halogen" rules below tripped exactly that (correctly -- see PR1).
    let rules = vec![
        rr("r_direct", "[Cl][C:1][C:2][I]>>[Br][C:1][C:2][Br].Cl.I"),
        rr("r_step1", "[Cl][C:1][C:2][I]>>[Br][C:1][C:2][I].Cl"),
        rr("r_step2", "[Br][C:1][C:2][I]>>[Br][C:1][C:2][Br].I"),
        rr("r_final", "[Br][C:1][C:2][Br]>>[F][C:1][C:2][F].Br.Br"),
    ];

    // Discover Y's canonical SMILES dynamically — don't hardcode a
    // chematic-version-dependent canonical string (chematic has already
    // moved 0.4.25 -> 0.4.30 once in this repo's history).
    let t_mol = mol_from_smiles("ClCCI").unwrap();
    let y_smiles = apply_retro(&t_mol, &rules[1])[0][0].smiles.clone();

    // FCCF is the target chain's terminal building block; Cl/Br/I
    // (HCl/HBr/HI) are the displaced-halogen byproducts every step now
    // emits -- trivially depth-0 stock hits, same as FCCF.
    let env = ChemEnv::in_memory(&["FCCF", "Cl", "Br", "I"]);

    struct FixedPrior;
    impl ReactionPrior for FixedPrior {
        fn prior(&self, template_name: &str, _target_smiles: &str) -> f64 {
            match template_name {
                "r_step1" | "r_step2" => 5.0,
                _ => 0.0,
            }
        }
    }

    struct FixedEstimator {
        y_smiles: String,
    }
    impl MoleculeValueEstimator for FixedEstimator {
        fn estimate_cost(&self, smiles: &str) -> f64 {
            if smiles == self.y_smiles { 100.0 } else { 0.0 }
        }
    }

    let config = SearchConfig {
        max_depth: 5,
        max_routes: 10,
        beam_width: 0,
        reaction_prior: Some(std::sync::Arc::new(FixedPrior)),
        value_estimator: Some(std::sync::Arc::new(FixedEstimator {
            y_smiles: y_smiles.clone(),
        })),
        ..Default::default()
    };

    let (routes, _stats) = find_routes("ClCCI", &env, &rules, &config).unwrap();

    assert!(!routes.is_empty(), "must find at least the direct route");
    let best_score = routes.iter().map(|r| r.score).fold(f64::INFINITY, f64::min);

    // The cheaper T->Y->M->Z route carries both 5.0 template bonuses.
    // Its exact score is chemistry-version-sensitive, but it must remain
    // materially below the direct T->M->Z route (about 2.29).
    assert!(
        best_score < -1.0,
        "the lower-cost re-arrival must reopen M; got best_score={best_score}"
    );
}

// ---- Issue #101 Task 35: runtime reranker integration ----

/// A `CandidateReranker` test double: no LightGBM model involved --
/// `RuntimeReranker`'s own bit-exactness against `lightgbm.Booster` is
/// already covered by `reranker.rs`'s tests and a 3000-row real-data
/// check (see that module's tests + `scripts/reranker_golden_fixture.py`
/// on the sibling reranker-real-data-gate branch). What THIS reranker
/// double isolates is search.rs's own new glue: does
/// `reranker_rank_bonuses` merge/featurize/score/rank raw proposals
/// exactly the same way calling those same shared primitives directly,
/// in the textbook order, would? Its score is a deterministic function
/// of candidate identity alone (sorted precursor SMILES joined length),
/// independently recomputable by the test without re-deriving anything
/// `reranker_rank_bonuses` itself computed.
struct DeterministicReranker;
impl crate::candidate::CandidateReranker for DeterministicReranker {
    fn score_pool(
        &self,
        _target: &str,
        candidates: &mut [crate::candidate::ReactionCandidate],
    ) -> anyhow::Result<()> {
        for c in candidates.iter_mut() {
            c.reranker_score = Some(c.precursor_smiles.join(".").len() as f64);
        }
        Ok(())
    }
}

fn deterministic_score(precursor_smiles: &[String]) -> f64 {
    let mut sorted = precursor_smiles.to_vec();
    sorted.sort_unstable();
    sorted.join(".").len() as f64
}

#[test]
fn reranker_rank_bonuses_matches_the_canonical_merge_extract_score_pipeline() {
    let rules = default_rules();
    let target_smi = "CC(=O)Oc1ccccc1C(=O)O"; // aspirin: multiple rules apply
    let target_mol = mol_from_smiles(target_smi).unwrap();
    let scored_active_rules: Vec<crate::candidate::ScoredRuleRef<'_>> = rules
        .iter()
        .enumerate()
        .map(|(rank, rule)| crate::candidate::ScoredRuleRef {
            rule,
            source_rank: rank,
            upstream_score: None,
            upstream_score_status: crate::candidate::UpstreamScoreStatus::NotApplicable,
        })
        .collect();
    let (raw_proposals, _diag, _sbl_findings, _gated_out, _element_accounting_gated_out) =
        crate::candidate::raw_propose(
            &target_mol,
            target_smi,
            &scored_active_rules,
            None,
            crate::ring_context::RingContextArgs {
                config: crate::ring_context::RingContextConfig::Disabled,
            },
            SpectatorBondPolicy::Off,
            ElementAccountingGatePolicy::Off,
        );
    assert!(
        raw_proposals.len() >= 2,
        "fixture must exercise a multi-candidate pool, got {}",
        raw_proposals.len()
    );

    let templates_by_id = crate::candidate::index_rules_by_template_id(&rules).unwrap();

    // Path A: exactly what search.rs's hot loop calls.
    let via_search_rs = reranker_rank_bonuses(
        &DeterministicReranker,
        target_smi,
        &target_mol,
        &raw_proposals,
        &templates_by_id,
        &crate::candidate::CandidateRankingContext {
            one_step_stock_terminal: None,
        },
    )
    .unwrap();

    // Path B: the same primitives, called directly in the textbook
    // (offline-pool-export-equivalent) order, independently of
    // `reranker_rank_bonuses`.
    let mut candidates =
        crate::candidate::merge_into_candidates(target_smi, &raw_proposals).unwrap();
    for c in candidates.iter_mut() {
        c.features = crate::candidate::extract_features(c, &target_mol, &templates_by_id, None);
    }
    assert!(
        candidates.len() >= 2,
        "merge must still produce a multi-candidate pool, got {}",
        candidates.len()
    );
    candidates.sort_by(|a, b| {
        deterministic_score(&b.precursor_smiles)
            .partial_cmp(&deterministic_score(&a.precursor_smiles))
            .unwrap()
            .then_with(|| a.candidate_id.cmp(&b.candidate_id))
    });
    let n = candidates.len();
    let via_direct: FxHashMap<String, f64> = candidates
        .into_iter()
        .enumerate()
        .map(|(rank, c)| (c.candidate_id, crate::score::rank_bonus(rank, n)))
        .collect();

    assert_eq!(
        via_search_rs.len(),
        via_direct.len(),
        "same candidate_id set expected from both paths"
    );
    for (id, direct_bonus) in &via_direct {
        let search_bonus = via_search_rs
            .get(id)
            .unwrap_or_else(|| panic!("candidate_id {id} missing from search.rs's map"));
        assert!(
            (search_bonus - direct_bonus).abs() < 1e-12,
            "bonus mismatch for {id}: search.rs={search_bonus}, direct={direct_bonus}"
        );
    }
    // Bonus values must actually span the scale, not all collapse to 0 --
    // otherwise this test would pass trivially without exercising rank.
    let distinct: std::collections::BTreeSet<u64> =
        via_direct.values().map(|v| v.to_bits()).collect();
    assert!(
        distinct.len() >= 2,
        "fixture must produce differentiated ranks, got {distinct:?}"
    );
}

#[test]
fn reranker_changes_ordering_only_not_the_candidate_set() {
    let env = aspirin_env();
    let rules = default_rules();
    let target_smi = "CC(=O)Oc1ccccc1C(=O)O";

    let legacy_cfg = cfg(2);
    let (_routes_legacy, stats_legacy) =
        find_routes(target_smi, &env, &rules, &legacy_cfg).unwrap();

    let reranked_cfg = SearchConfig {
        reranker: Some(std::sync::Arc::new(DeterministicReranker)),
        ..cfg(2)
    };
    let (_routes_reranked, stats_reranked) =
        find_routes(target_smi, &env, &rules, &reranked_cfg).unwrap();

    assert_eq!(
        stats_reranked.reranker_failures, 0,
        "the deterministic test double must never fail"
    );
    // Ordering-only at the unbounded (beam_width: 0, via cfg()) search
    // this fixture uses: the reranker must never change how many
    // templates matched or how many nodes got expanded here, only
    // which f() they're explored under. This is NOT a claim that a
    // beam-limited search explores the identical tree regardless of
    // beam width -- see SearchConfig::reranker's doc for why a
    // reordering-induced difference in beam_prune's eviction choices
    // under a real beam width is the intended mechanism, not something
    // this test (or "ordering-only" generally) rules out.
    assert_eq!(
        stats_legacy.matched_templates,
        stats_reranked.matched_templates
    );
    assert_eq!(stats_legacy.nodes_expanded, stats_reranked.nodes_expanded);
}

#[test]
fn reranker_under_tight_beam_prunes_safely_and_stays_deterministic() {
    // The tests above all use cfg()'s beam_width: 0 (unlimited A*),
    // where beam_prune is a no-op -- they can't exercise the actual
    // reranker/beam-pruning interaction (reordering changing which
    // nodes survive beam_prune, hence which candidates ever get
    // proposed deeper in the tree) that is the real mechanism behind
    // this PR's L1541 result. Mirrors
    // crowd_out_diagnostics_records_eviction_under_tight_beam's
    // fixture (same target/beam_width=1, known to trigger real
    // evictions) but with a reranker configured, to prove that
    // combination doesn't panic, doesn't fail, and stays deterministic
    // -- not to assert a specific behavioral divergence from legacy
    // ordering, which would be fixture-dependent and flaky to pin down
    // at this small a scale.
    let env = aspirin_env();
    let rules = default_rules();
    let cfg_beam = SearchConfig {
        max_depth: 3,
        max_routes: 3,
        beam_width: 1,
        reranker: Some(std::sync::Arc::new(DeterministicReranker)),
        ..Default::default()
    };
    let (routes_a, stats_a) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam).unwrap();
    assert_eq!(stats_a.reranker_failures, 0);
    assert!(
        stats_a.crowd_out.beam_prune_invocations > 0,
        "fixture must actually exercise beam pruning, or this test isn't testing anything \
             the beam_width=0 tests don't already cover"
    );
    let (routes_b, stats_b) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &cfg_beam).unwrap();
    assert_eq!(
        serde_json::to_string(&routes_a).unwrap(),
        serde_json::to_string(&routes_b).unwrap(),
        "reranker + tight beam must still be deterministic"
    );
    assert_eq!(stats_b.reranker_failures, 0);
}

#[test]
fn reranker_none_is_byte_identical_to_pre_reranker_ordering() {
    let env = aspirin_env();
    let rules = default_rules();
    let target_smi = "CC(=O)Oc1ccccc1C(=O)O";
    let (routes_a, stats_a) = find_routes(target_smi, &env, &rules, &cfg(3)).unwrap();
    let (routes_b, stats_b) = find_routes(target_smi, &env, &rules, &cfg(3)).unwrap();
    assert_eq!(
        serde_json::to_string(&routes_a).unwrap(),
        serde_json::to_string(&routes_b).unwrap(),
        "reranker: None must be fully deterministic (a stand-in for byte-diffing \
             against the pre-wiring binary's output on the same input)"
    );
    assert_eq!(stats_a.reranker_failures, 0);
    assert_eq!(stats_b.reranker_failures, 0);
}

#[test]
fn reranker_some_is_also_fully_deterministic_across_repeated_runs() {
    // Covers the "determinism" line item for the paired route-search
    // gate without needing a second full external 100-target run:
    // raw_propose's rayon par_iter().map().collect() preserves
    // active_rules' input order regardless of completion order (same
    // guarantee the legacy, already-deterministic path relies on), and
    // reranker_rank_bonuses' sort key is a total, content-based order
    // (score desc, candidate_id asc) with no dependency on iteration/
    // hashmap order -- so a reranker-configured run should be exactly
    // as deterministic as the legacy path.
    let env = aspirin_env();
    let rules = default_rules();
    let target_smi = "CC(=O)Oc1ccccc1C(=O)O";
    let reranked_cfg = SearchConfig {
        reranker: Some(std::sync::Arc::new(DeterministicReranker)),
        ..cfg(3)
    };
    let (routes_a, stats_a) = find_routes(target_smi, &env, &rules, &reranked_cfg).unwrap();
    let (routes_b, stats_b) = find_routes(target_smi, &env, &rules, &reranked_cfg).unwrap();
    assert_eq!(
        serde_json::to_string(&routes_a).unwrap(),
        serde_json::to_string(&routes_b).unwrap(),
        "reranker: Some(..) must be just as deterministic as the legacy path"
    );
    assert_eq!(stats_a.reranker_failures, 0);
    assert_eq!(stats_b.reranker_failures, 0);
}

// ── reaction_family_for_rule regression coverage ─────────────────────
//
// docs/design/reaction-family-mislabel-regression-v0.md (ROADMAP Item 5,
// rollout stage 1): nothing previously pinned this match table's output.
// Both the issue-#77 rule removals and the v0.36.0 rule-safety census
// edited this exact table and deleted arms from it -- a real, already-
// twice-occurred regression risk (a stale arm mapping a removed rule
// name, or a live rule silently losing its family on the next edit)
// this table test guards against directly.

#[test]
fn reaction_family_for_rule_matches_every_active_rule() {
    // Expected family per currently-active default_rules() name, mirrored
    // from the real match table in reaction_family_for_rule (search.rs)
    // -- kept as a literal table (not re-derived) so a future edit to
    // either side must update both, the same way the rule's own removal
    // comments already require touching every table it appears in.
    let expected: &[(&str, Option<&str>)] = &[
        ("ester_cleavage", Some("esterification")),
        ("amide_cleavage", Some("amide_coupling")),
        (
            "friedel_crafts_acylation_retro",
            Some("friedel_crafts_acylation"),
        ),
        ("aryl_carboxylation_retro", Some("decarboxylation")),
        ("aryl_ether_retro", Some("ullmann_ether")),
        ("aryl_chloride_to_bromide", Some("halogen_exchange")),
        ("suzuki_retro", Some("suzuki_coupling")),
        // heck_retro (not heck_retro_terminal) was removed 2026-08-29 --
        // see the "removed" test below and its default_rules() comment.
        ("heck_retro_terminal", Some("heck_reaction")),
        ("wittig_retro", Some("wittig_reaction")),
        ("reductive_amination_retro", Some("reductive_amination")),
        ("sonogashira_retro", Some("sonogashira_coupling")),
        ("sulfonamide_retro", Some("sulfonamide_formation")),
        ("diaryl_sulfone_retro", Some("friedel_crafts_sulfonylation")),
        ("carbamate_cleavage", Some("carbamate_formation")),
        ("urea_cleavage", Some("urea_formation")),
        ("boc_deprotection_retro", Some("boc_deprotection")),
        ("boc_protection_retro", Some("boc_protection")),
        ("cbz_deprotection_retro", Some("cbz_deprotection")),
        ("claisen_retro", Some("claisen_condensation")),
        ("acyl_chloride_from_acid", Some("acyl_chloride_formation")),
        ("alcohol_oxidation_retro", Some("carbonyl_reduction")),
        // Legitimately generic hand-crafted cleavages -- no named
        // reaction to assert, `None` is the correct, intentional value.
        ("cc_single_cleavage", None),
        ("cn_aliphatic_cleavage", None),
        ("co_aliphatic_cleavage", None),
    ];

    let active: std::collections::HashSet<String> =
        default_rules().into_iter().map(|r| r.name).collect();
    assert_eq!(
        active.len(),
        expected.len(),
        "default_rules() active-rule count drifted from this table -- a rule \
             was added or removed without updating reaction_family_for_rule's \
             own regression coverage"
    );
    for (rule_name, expected_family) in expected {
        assert!(
            active.contains(*rule_name),
            "{rule_name} is in this table but not in default_rules() -- update \
                 the table, this rule was removed"
        );
        assert_eq!(
            reaction_family_for_rule(rule_name),
            *expected_family,
            "reaction_family_for_rule({rule_name:?}) drifted from its \
                 expected family"
        );
    }
}

#[test]
fn reaction_family_for_rule_stays_none_for_removed_rules() {
    // Every rule name deleted so far across the issue-#77 removals and
    // the v0.36.0 rule-safety census (chem_env.rs's own removal
    // comments in default_rules() are the source of truth for this
    // list). Their reaction_family_for_rule arms were deleted along
    // with the rules -- confirms a stale arm was never left behind
    // mapping a name that no longer exists in default_rules().
    let removed = [
        "aryl_amine_retro",
        "buchwald_hartwig_retro",
        "aryl_chloride_retro",
        "aryl_iodide_retro",
        "aryl_fluoride_snAr_retro",
        "negishi_retro",
        "n_benzylation_retro",
        "grignard_addition_retro",
        "michael_retro",
        "heck_retro",
    ];
    let active: std::collections::HashSet<String> =
        default_rules().into_iter().map(|r| r.name).collect();
    for rule_name in removed {
        assert!(
            !active.contains(rule_name),
            "{rule_name} is marked removed in this test but is still in \
                 default_rules() -- it was re-added without updating this list"
        );
        assert_eq!(
            reaction_family_for_rule(rule_name),
            None,
            "reaction_family_for_rule({rule_name:?}) must stay None -- this \
                 rule was removed, its arm must not resurrect a family label"
        );
    }
}

#[test]
fn exploration_contract_is_stable_and_strategy_is_explicit() {
    let contract = exploration_contract();
    assert_eq!(contract.schema_version, EXPLORATION_CONTRACT_SCHEMA_VERSION);
    assert_eq!(contract.proposer, "candidate::raw_propose");
    assert_eq!(contract.inventory, "chem_env::ChemEnv");
    assert_eq!(contract.search, "search::find_routes");
    assert_eq!(contract.scorer, "search::route_cost + reaction_prior");
    assert_eq!(contract.trace, "SearchStats::crowd_out.candidate_trace");
    assert_eq!(
        SearchConfig {
            beam_width: 0,
            ..Default::default()
        }
        .strategy_name(),
        "a_star"
    );
    assert_eq!(
        SearchConfig {
            beam_width: 25,
            ..Default::default()
        }
        .strategy_name(),
        "beam"
    );
}

/// End-to-end fixtures for the reaction-family metadata attached to real
/// search steps.  The mapping-table tests above catch stale arms, while
/// these fixtures catch a broader rule claiming a family on the wrong
/// substrate (the aryl-ether/ester regression that motivated this suite).
#[test]
fn reaction_family_fixtures_preserve_suzuki_and_ester_boundaries() {
    let biaryl_env = ChemEnv::in_memory(&["Brc1ccccc1", "OB(O)c1ccccc1"]);
    let biaryl_config = SearchConfig {
        max_depth: 2,
        max_routes: 10,
        beam_width: 0,
        ..Default::default()
    };
    let biaryl_routes = find_routes(
        "c1ccc(-c2ccccc2)cc1",
        &biaryl_env,
        &default_rules(),
        &biaryl_config,
    )
    .unwrap()
    .0;
    let suzuki_steps: Vec<_> = biaryl_routes
        .iter()
        .flat_map(|route| route.steps.iter())
        .filter(|step| step.rule == "suzuki_retro")
        .collect();
    assert!(
        !suzuki_steps.is_empty(),
        "biphenyl must exercise suzuki_retro"
    );
    assert!(
        suzuki_steps
            .iter()
            .all(|step| { step.reaction_family.as_deref() == Some("suzuki_coupling") })
    );

    let aspirin_routes = find_routes(
        "CC(=O)Oc1ccccc1C(=O)O",
        &aspirin_env(),
        &default_rules(),
        &cfg(3),
    )
    .unwrap()
    .0;
    assert!(
        !aspirin_routes.is_empty(),
        "aspirin must exercise the boundary fixture"
    );
    assert!(
        aspirin_routes
            .iter()
            .flat_map(|route| route.steps.iter())
            .filter(|step| step.rule == "ester_cleavage")
            .all(|step| step.reaction_family.as_deref() == Some("esterification")),
        "ester cleavage must retain esterification metadata"
    );
    assert!(
        aspirin_routes
            .iter()
            .flat_map(|route| route.steps.iter())
            .filter(|step| step.target == "CC(=O)Oc1ccccc1C(=O)O")
            .all(|step| step.rule != "aryl_ether_retro"),
        "the ester oxygen must never be mislabeled as an Ullmann ether disconnection"
    );
}

/// Per-molecule constant estimator. With `ConstH(1.0)` h counts one step per
/// unsolved molecule, a lower bound whenever no step bonus applies.
struct ConstH(f64);
impl MoleculeValueEstimator for ConstH {
    fn estimate_cost(&self, _smiles: &str) -> f64 {
        self.0
    }
}

/// Cost of the cheapest route within the depth cap, found by running to
/// exhaustion (the frontier empties before any budget stops it).
fn exhaustive_best_score(target: &str, env: &ChemEnv, rules: &[RetroRule]) -> Option<f64> {
    let config = SearchConfig {
        max_depth: 3,
        max_routes: 5_000,
        beam_width: 0,
        max_expansions: Some(20_000),
        ..Default::default()
    };
    let (routes, stats) = find_routes(target, env, rules, &config).unwrap();
    assert!(
        !stats.expansion_limit_reached && routes.len() < config.max_routes,
        "{target}: search was not exhaustive, so its minimum proves nothing"
    );
    routes.iter().map(|r| r.score).reduce(f64::min)
}

fn first_route_score(
    target: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    estimator: Option<f64>,
) -> Option<f64> {
    let config = SearchConfig {
        max_depth: 3,
        max_routes: 1,
        beam_width: 0,
        value_estimator: estimator.map(|c| Arc::new(ConstH(c)) as Arc<dyn MoleculeValueEstimator>),
        ..Default::default()
    };
    find_routes(target, env, rules, &config)
        .unwrap()
        .0
        .first()
        .map(|r| r.score)
}

/// Small targets against the shipped rules and stock. Two of them
/// (`COc1ccc(CCN)cc1`, `CCOC(=O)CC(=O)c1ccccc1`) have a cheaper route than the
/// one default A* returns first; the rest agree.
const OPTIMALITY_TARGETS: [&str; 8] = [
    "CC(=O)Oc1ccccc1C(=O)O",
    "CC(=O)Nc1ccc(O)cc1",
    "COc1ccc(CCN)cc1",
    "CC(=O)Nc1ccc(OC)cc1",
    "CCOC(=O)c1ccc(N)cc1",
    "CC(=O)OCC",
    "CN(C)C(=O)c1ccccc1",
    "CCOC(=O)CC(=O)c1ccccc1",
];

/// The default heuristic is not admissible (`score::heuristic`), so the first
/// route A* returns is not always the cheapest. This pins the documented
/// limitation: if it ever starts passing for these targets, the claim in
/// `SearchConfig::optimality` should be revisited, not silently relied on.
#[test]
fn first_route_is_not_always_the_cheapest() {
    let env = aspirin_env();
    let rules = default_rules();
    let mut worse = 0;
    for target in OPTIMALITY_TARGETS {
        let best = exhaustive_best_score(target, &env, &rules).expect("solvable");
        let first = first_route_score(target, &env, &rules, None).expect("solvable");
        assert!(
            first >= best - 1e-9,
            "{target}: first {first} < best {best}"
        );
        if first > best + 1e-9 {
            worse += 1;
        }
    }
    assert!(worse >= 2, "expected the known suboptimal first routes");
    assert_eq!(SearchConfig::default().optimality(), "none");
}

/// With h = 1.0 per unsolved molecule (a lower bound for these rules, which
/// carry no step bonus) the first route is the exhaustive optimum.
#[test]
fn lower_bound_heuristic_matches_exhaustive_search() {
    let env = aspirin_env();
    let rules = default_rules();
    for target in OPTIMALITY_TARGETS {
        let best = exhaustive_best_score(target, &env, &rules).expect("solvable");
        let first = first_route_score(target, &env, &rules, Some(1.0)).expect("solvable");
        assert!(
            (first - best).abs() < 1e-9,
            "{target}: first {first} vs exhaustive {best}"
        );
    }
}

#[test]
fn optimality_label_is_independent_of_strategy() {
    for beam_width in [0, 50] {
        let config = SearchConfig {
            beam_width,
            ..Default::default()
        };
        assert_eq!(config.optimality(), "none");
    }
}

// ---- custom value estimators are folded incrementally, like the default ----

/// Counts calls and reports the same per-molecule value for the same SMILES.
struct CountingEstimator {
    calls: std::sync::atomic::AtomicUsize,
}

impl MoleculeValueEstimator for CountingEstimator {
    fn estimate_cost(&self, smiles: &str) -> f64 {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        1.0 + (smiles.len() % 7) as f64 / 10.0
    }
}

fn routes_with_estimator(
    estimator: Option<Arc<dyn MoleculeValueEstimator>>,
) -> Vec<(f64, Vec<String>)> {
    let env = aspirin_env();
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: 4,
        max_routes: 5,
        beam_width: 0,
        value_estimator: estimator,
        ..Default::default()
    };
    let (routes, _stats) =
        find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &config).expect("search runs");
    routes
        .iter()
        .map(|route| {
            (
                route.score,
                route
                    .steps
                    .iter()
                    .map(|step| format!("{}:{}", step.rule, step.target))
                    .collect(),
            )
        })
        .collect()
}

/// The incremental fold must reproduce the full-frontier sum exactly, not
/// just closely: `SaScoreEstimator` is the default heuristic expressed
/// through the custom-estimator path, so both paths must agree bit for bit.
#[test]
fn explicit_sa_estimator_matches_the_default_heuristic_path() {
    let default_path = routes_with_estimator(None);
    let estimator_path = routes_with_estimator(Some(Arc::new(SaScoreEstimator)));
    assert!(!default_path.is_empty(), "the target must be solvable");
    assert_eq!(default_path.len(), estimator_path.len());
    for (default_route, estimator_route) in default_path.iter().zip(estimator_path.iter()) {
        assert_eq!(
            default_route.0.to_bits(),
            estimator_route.0.to_bits(),
            "scores must be bit-identical: {default_route:?} vs {estimator_route:?}"
        );
        assert_eq!(default_route.1, estimator_route.1);
    }
}

/// A frontier that holds a second, unsolved molecule while the first one is
/// expanded many ways. The retained molecule's estimate is invariant across
/// that whole batch, so the estimator must see it once per expansion, not
/// once per child.
///
/// `ClCCI` splits into `BrCCBr` plus a long dichloroalkane that no rule here
/// touches and no stock entry covers; every halogen-swap rule below then
/// expands `BrCCBr` into a distinct pair of precursors.
#[test]
fn custom_estimator_is_not_called_once_per_child_per_frontier_molecule() {
    fn rr(name: &str, smirks: &str) -> RetroRule {
        RetroRule {
            name: name.to_string(),
            template_id: format!("rule:{name}"),
            smirks: smirks.to_string(),
            weight: 1.0,
            required_elements: 0,
        }
    }

    let mut rules = vec![rr(
        "r_split",
        "[Cl][C:1][C:2][I]>>[Br][C:1][C:2][Br].ClCCCCCCCl",
    )];
    for (name, halogen) in [
        ("r_f", "F"),
        ("r_cl", "Cl"),
        ("r_i", "I"),
        ("r_o", "O"),
        ("r_n", "N"),
        ("r_s", "S"),
    ] {
        rules.push(rr(
            name,
            &format!("[Br][C:1][C:2][Br]>>[{halogen}][C:1][C:2][{halogen}].Br.Br"),
        ));
    }

    // Deliberately no stock entry for the retained `ClCCCCCCCl` fragment:
    // it must stay unsolved so that it keeps contributing to `h`.
    let env = ChemEnv::in_memory(&["FCCF", "Cl", "Br", "I", "OCCO", "NCCN", "SCCS", "ClCCCl"]);

    let estimator = Arc::new(CountingEstimator {
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let config = SearchConfig {
        max_depth: 4,
        max_routes: 50,
        beam_width: 0,
        max_expansions: Some(200),
        value_estimator: Some(estimator.clone()),
        ..Default::default()
    };
    let (_routes, stats) = find_routes("ClCCI", &env, &rules, &config).expect("search runs");
    assert!(
        stats.nodes_expanded > 1,
        "the search must get past the root for this to mean anything"
    );

    let calls = estimator.calls.load(std::sync::atomic::Ordering::Relaxed);
    assert!(
        calls <= CALL_BUDGET,
        "estimator called {calls} times (budget {CALL_BUDGET}); \
         the per-child full-frontier path is back"
    );
}

/// Measured on this fixture: 6 calls after the incremental fold was extended
/// to custom estimators, 10 before it (the retained fragment was re-estimated
/// once per child). The budget sits between the two, so the test fails if the
/// per-child recomputation returns, without pinning an exact count that
/// chematic's canonicalization could shift.
const CALL_BUDGET: usize = 8;
