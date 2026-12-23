use super::*;

/// The gate compares canonical forms, not raw strings -- fixtures below
/// always canonicalize their own root so a hand-written (possibly
/// non-canonical) SMILES literal never trips a spurious `RootMismatch`.
fn canon(smiles: &str) -> String {
    to_canonical(&mol_from_smiles(smiles).unwrap())
}

fn step(target: &str, precursors: &[&str]) -> ReactionStep {
    ReactionStep {
        rule: "test_rule".to_string(),
        template_id: "rule:test_rule".to_string(),
        target: target.to_string(),
        precursors: precursors.iter().map(|s| s.to_string()).collect(),
        conditions: None,
        atom_economy: None,
        atom_economy_raw_percent: None,
        atom_economy_status: AtomEconomyStatus::NotEvaluable,
        step_confidence: 1.0,
        procedure_hint: None,
        reaction_family: None,
        metadata_source: None,
        metadata_scope: None,
        evidence: None,
    }
}

fn route(steps: Vec<ReactionStep>) -> Route {
    Route {
        steps,
        depth: 1,
        score: 0.0,
        building_blocks: vec![],
        confidence: 1.0,
        convergency: 1.0,
        success_probability: 1.0,
        route_cost: 1.0,
    }
}

#[test]
fn clean_route_has_no_defects() {
    // Ester hydrolysis, same fixture as
    // `synthesizability::element_accounting`'s own clean case: root
    // matches, both fragments parse, no cycle, both precursors are
    // unreachable-as-a-step-target (leaves), every heavy element is
    // accounted for.
    let root = canon("CC(=O)Oc1ccccc1");
    let r = route(vec![step(&root, &["CC(=O)O", "Oc1ccccc1"])]);
    let defects = route_integrity_defects(&r, &root);
    assert!(defects.is_empty(), "expected no defects, got {defects:?}");
}

#[test]
fn empty_steps_is_depth_zero_and_always_passes() {
    let r = route(vec![]);
    assert!(route_integrity_defects(&r, &canon("CC(=O)O")).is_empty());
}

#[test]
fn flags_root_mismatch() {
    // The route's first step decomposes a molecule that isn't the
    // searched-for target at all.
    let r = route(vec![step("CCO", &["CC=O"])]);
    let defects = route_integrity_defects(&r, &canon("c1ccccc1"));
    assert!(defects.contains(&RouteIntegrityDefect::RootMismatch));
}

#[test]
fn flags_unparseable_target_smiles() {
    // Unclosed bracket -- guaranteed parser rejection, same convention
    // as `element_accounting`'s own tests.
    let r = route(vec![step("[C(", &["CCO"])]);
    let defects = route_integrity_defects(&r, "[C(");
    assert!(defects.contains(&RouteIntegrityDefect::UnparseableSmiles));
}

#[test]
fn flags_unparseable_precursor_smiles() {
    let root = canon("CC(=O)O");
    let r = route(vec![step(&root, &["[C(", "O"])]);
    let defects = route_integrity_defects(&r, &root);
    assert!(defects.contains(&RouteIntegrityDefect::UnparseableSmiles));
}

#[test]
fn flags_parseable_precursor_with_open_aromatic_chain() {
    // Issue #237 / L4444: chematic parses this, but the aromatic carbons
    // before the valid phenyl ring do not lie on any graph cycle.  The
    // acceptance boundary must fail closed even if a future generation
    // path bypasses split_fragments' identical guard.
    let root = canon("O=C1Cc2cc(-c3ccccc3)ccc2N1");
    let r = route(vec![step(&root, &["ccc(ccCC(O)=O)-c1ccccc1"])]);
    let defects = route_integrity_defects(&r, &root);
    assert!(defects.contains(&RouteIntegrityDefect::UnparseableSmiles));
}

#[test]
fn flags_empty_precursor_list() {
    let root = canon("CC(=O)O");
    let r = route(vec![step(&root, &[])]);
    let defects = route_integrity_defects(&r, &root);
    assert!(defects.contains(&RouteIntegrityDefect::EmptyPrecursorList));
}

#[test]
fn flags_cycle() {
    // A (target) decomposes to B, and B is later (mis)decomposed back
    // to A -- a molecule reappearing as its own descendant's
    // precursor. Not prevented by construction (see
    // `RouteIntegrityDefect::Cycle`'s doc comment) and would otherwise
    // infinite-loop `display::build_tree`'s unguarded recursion.
    let a = canon("CCO");
    let b = canon("CC=O");
    let r = route(vec![step(&a, &[b.as_str()]), step(&b, &[a.as_str()])]);
    let defects = route_integrity_defects(&r, &a);
    assert!(defects.contains(&RouteIntegrityDefect::Cycle));
}

#[test]
fn flags_disconnected_step() {
    // Second step's target ("c1ccccc1") is never referenced as any
    // ancestor's precursor -- unreachable from the root by the same
    // target/precursor string-matching walk `extract_building_blocks`
    // and `display::build_tree` already rely on.
    let root = canon("CC(=O)Oc1ccccc1");
    let orphan = canon("c1ccccc1");
    let r = route(vec![
        step(&root, &["CC(=O)O", "Oc1ccccc1"]),
        step(&orphan, &["C1=CC=CC=C1"]),
    ]);
    let defects = route_integrity_defects(&r, &root);
    assert!(defects.contains(&RouteIntegrityDefect::Disconnected));
}

#[test]
fn flags_unaccounted_target_element() {
    // Same "clear violation" fixture as
    // `synthesizability::element_accounting`'s own test: target
    // carries a bromine no precursor supplies.
    let root = canon("Brc1ccccc1");
    let r = route(vec![step(&root, &["c1ccccc1"])]);
    let defects = route_integrity_defects(&r, &root);
    assert!(defects.contains(&RouteIntegrityDefect::UnaccountedTargetElement));
}

/// End-to-end regression for Issue #72/L984 (`uspto50k_test#L984`,
/// the isoindolinone ring-disconnection case): reproduced live
/// against the real 500-template corpus with the default
/// `ring_context_policy = Disabled` (Issue #72's match-level guard
/// is opt-in, not on by default), confirming this is not a
/// hypothetical failure mode. Before this gate existed, this target
/// returned 5 routes, top-ranked by `extracted_9` --
/// "N-methylisoindolin-1-one" -> "benzoic acid" alone, silently
/// dropping the target's nitrogen and its whole ring-fused CH2
/// extension. Every one of the 5 candidates this corpus finds at
/// this depth/beam has the same defect, so the gate correctly
/// abstains (`routes_found: 0`) rather than surface any of them.
#[test]
fn isoindolinone_ring_disconnection_is_rejected_not_returned() {
    let env = ChemEnv::load("data/building_blocks.smi").unwrap_or_else(|_| {
        ChemEnv::in_memory(&["CC(=O)O", "Oc1ccccc1C(=O)O", "c1ccccc1C(=O)O", "C", "O"])
    });
    let rules = crate::chem_env::load_rules_from_file("data/templates_extracted_500.smi");
    assert!(
        !rules.is_empty(),
        "requires the committed 500-template corpus"
    );
    let config = SearchConfig {
        max_depth: 2,
        max_routes: 5,
        beam_width: 50,
        ..Default::default()
    };
    let (routes, stats) = find_routes("O=C1N(C)Cc2ccccc21", &env, &rules, &config).unwrap();
    assert!(
        routes.is_empty(),
        "every candidate at this depth/beam is known to drop the \
                 target's nitrogen -- the gate must reject all of them, \
                 got {} routes",
        routes.len()
    );
    if stats.route_integrity.unaccounted_target_element == 0 {
        let rule = rules.iter().find(|r| r.name == "extracted_9").unwrap();
        let target = crate::chem_env::mol_from_smiles("O=C1N(C)Cc2ccccc21").unwrap();
        assert_eq!(
            crate::chem_env::assert_native_rejection(
                &rule.smirks,
                &target,
                chematic::rxn::ProductRejectionReason::Aromaticity,
            ),
            2
        );
    } else {
        assert!(stats.route_integrity.unaccounted_target_element > 0);
    }
}
