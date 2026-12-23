use super::*;
use crate::chem_env::default_rules;
use crate::search::ElementAccountingGatePolicy;

fn rule(name: &str, smirks: &str) -> RetroRule {
    RetroRule {
        name: name.to_string(),
        template_id: format!("rule:{name}"),
        smirks: smirks.to_string(),
        weight: 1.0,
        required_elements: 0,
    }
}

fn extracted_rule(idx: usize, smirks: &str, weight: f64) -> RetroRule {
    RetroRule {
        name: format!("extracted_{idx}"),
        template_id: format!("smirks-sha256:fake{idx}"),
        smirks: smirks.to_string(),
        weight,
        required_elements: 0,
    }
}

// ---- ProposalMode / selection ----

fn scorer_input(scores: Vec<(usize, f32, usize)>, rules_offset: usize) -> ScorerConditionedInput {
    ScorerConditionedInput {
        scores,
        status: UpstreamScoreStatus::Available,
        rules_offset,
        scorer_identity: "test-scorer".to_string(),
        scorer_model_sha256: "sha256:test".to_string(),
    }
}

// ---- CandidateProposalContext (BondIndexed index reuse) ----

#[test]
fn bond_index_is_built_once_and_reused_across_two_targets() {
    let rules = default_rules();
    let ctx = CandidateProposalContext::new(&rules, true);
    let index_ptr_before = ctx
        .bond_index
        .as_ref()
        .map(|idx| idx as *const TemplateBondIndex);
    assert!(
        index_ptr_before.is_some(),
        "prepare_bond_index: true must build the index up front"
    );

    let config = ProposalConfig {
        mode: ProposalMode::BondIndexed { top_k: 0 },
    };
    let _pool_a = ctx.propose_one_step("g1", "CCO", &config).unwrap();
    let _pool_b = ctx.propose_one_step("g2", "c1ccccc1", &config).unwrap();

    // `propose_one_step` takes `&self` (never `&mut self`) and
    // `TemplateBondIndex` has no interior mutability, so this pointer
    // comparison is a real proof the SAME instance served both calls,
    // not merely that the two calls happened to produce equal indices.
    let index_ptr_after = ctx
        .bond_index
        .as_ref()
        .map(|idx| idx as *const TemplateBondIndex);
    assert_eq!(
        index_ptr_before, index_ptr_after,
        "the same TemplateBondIndex instance must persist across both targets"
    );
}

#[test]
fn bond_indexed_mode_without_a_prepared_index_is_a_hard_error() {
    // Never a silent fallback to Exhaustive -- a caller that requests
    // BondIndexed on a context built with prepare_bond_index: false
    // must get an error naming the fix, not a quietly-different
    // (Exhaustive) candidate set.
    let rules = default_rules();
    let ctx = CandidateProposalContext::new(&rules, false);
    assert!(ctx.bond_index.is_none());
    let config = ProposalConfig {
        mode: ProposalMode::BondIndexed { top_k: 0 },
    };
    assert!(ctx.propose_one_step("g1", "CCO", &config).is_err());
}

#[test]
fn exhaustive_mode_does_not_need_a_bond_index() {
    let rules = default_rules();
    let ctx = CandidateProposalContext::new(&rules, false);
    assert!(ctx.bond_index.is_none());
    let pool = ctx
        .propose_one_step("g1", "CCO", &ProposalConfig::default())
        .unwrap();
    assert!(!pool.candidates.is_empty());
}

#[test]
fn candidate_pool_stats_make_raw_and_dedup_counts_explicit() {
    let rules = default_rules();
    let pool = propose_one_step("g1", "CCO", &rules, &ProposalConfig::default()).unwrap();

    assert_eq!(pool.stats.rules_considered, rules.len());
    assert_eq!(pool.stats.rules_available, rules.len());
    assert_eq!(pool.stats.rules_filtered_out, 0);
    assert_eq!(
        pool.stats.rules_element_filtered_out + pool.stats.rules_attempted,
        pool.stats.rules_considered
    );
    assert_eq!(
        pool.stats.rules_producing_candidates + pool.stats.rules_without_candidates,
        pool.stats.rules_attempted
    );
    assert!(pool.stats.raw_candidates_generated >= pool.stats.unique_candidates);
    assert_eq!(pool.stats.unique_candidates, pool.candidates.len());
    assert_eq!(
        pool.stats.unique_candidates + pool.stats.duplicate_candidates,
        pool.stats.raw_candidates_generated
    );
    assert!(pool.stats.raw_candidates_generated > 0);
    assert_eq!(pool.rule_stats.len(), pool.stats.rules_considered);
    assert_eq!(
        pool.rule_stats
            .iter()
            .filter(|rule| rule.element_eligible)
            .count(),
        pool.stats.rules_attempted
    );
}

#[test]
fn candidate_pool_stats_separate_mode_and_element_filtering() {
    let mut rules = vec![
        rule("carbon", "[C:1][C:2]>>[C:1].[C:2]"),
        rule("nitrogen-no-match", "[N:1][N:2]>>[N:1].[N:2]"),
    ];
    rules.push(RetroRule {
        name: "nitrogen-only".to_string(),
        template_id: "rule:nitrogen-only".to_string(),
        smirks: "[C:1][C:2]>>[C:1].[C:2]".to_string(),
        weight: 1.0,
        required_elements: 1u64 << 7,
    });

    let pool = propose_one_step("g1", "CCCC", &rules, &ProposalConfig::default()).unwrap();

    assert_eq!(pool.stats.rules_available, 3);
    assert_eq!(pool.stats.rules_considered, 3);
    assert_eq!(pool.stats.rules_filtered_out, 0);
    assert_eq!(pool.stats.rules_element_filtered_out, 1);
    assert_eq!(pool.stats.rules_attempted, 2);
    assert_eq!(pool.stats.rules_producing_candidates, 1);
    assert_eq!(pool.stats.rules_without_candidates, 1);
    assert!(pool.stats.duplicate_candidates > 0);
    assert_eq!(pool.rule_stats.len(), 3);
    assert_eq!(pool.rule_stats[0].source_rank, 0);
    assert!(pool.rule_stats[0].element_eligible);
    assert_eq!(
        pool.rule_stats[0].raw_candidates_generated,
        pool.stats.raw_candidates_generated
    );
    assert!(pool.rule_stats[0].raw_candidates_generated > 0);
    assert_eq!(pool.rule_stats[1].source_rank, 1);
    assert!(pool.rule_stats[1].element_eligible);
    assert_eq!(pool.rule_stats[1].raw_candidates_generated, 0);
    assert_eq!(pool.rule_stats[2].source_rank, 2);
    assert!(!pool.rule_stats[2].element_eligible);
    assert_eq!(pool.rule_stats[2].raw_candidates_generated, 0);
}

#[test]
fn scorer_conditioned_mode_is_unaffected_by_context_index_preparation() {
    // Whether or not the context happens to have a bond index prepared
    // must not change ScorerConditioned's own selection logic (it never
    // reads `bond_index` at all).
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    let config = ProposalConfig {
        mode: ProposalMode::ScorerConditioned {
            input: scorer_input(vec![(n_handcrafted, 0.9, 0)], n_handcrafted),
            top_k: 1,
        },
    };

    let without_index = CandidateProposalContext::new(&rules, false)
        .propose_one_step("g1", "CCCC", &config)
        .unwrap();
    let with_index = CandidateProposalContext::new(&rules, true)
        .propose_one_step("g1", "CCCC", &config)
        .unwrap();

    let mut without_ids: Vec<&str> = without_index
        .candidates
        .iter()
        .map(|c| c.candidate_id.as_str())
        .collect();
    let mut with_ids: Vec<&str> = with_index
        .candidates
        .iter()
        .map(|c| c.candidate_id.as_str())
        .collect();
    without_ids.sort();
    with_ids.sort();
    assert_eq!(without_ids, with_ids);
}

fn assert_context_api_matches_legacy_api(
    rules: &[RetroRule],
    target: &str,
    config: &ProposalConfig,
) {
    let legacy_pool = propose_one_step("g1", target, rules, config).unwrap();
    let context_pool = CandidateProposalContext::new(rules, true)
        .propose_one_step("g1", target, config)
        .unwrap();

    let summarize = |pool: &CandidatePool| {
        let mut summary: Vec<(String, Vec<String>)> = pool
            .candidates
            .iter()
            .map(|c| {
                let mut rule_names: Vec<String> =
                    c.sources.iter().map(|s| s.rule_name.clone()).collect();
                rule_names.sort();
                (c.candidate_id.clone(), rule_names)
            })
            .collect();
        summary.sort_by(|a, b| a.0.cmp(&b.0));
        summary
    };
    assert_eq!(
        summarize(&legacy_pool),
        summarize(&context_pool),
        "the legacy single-call API and the context-reuse API must produce \
             identical candidate IDs and source provenance for the same input"
    );
    assert_eq!(legacy_pool.stats, context_pool.stats);
    assert_eq!(legacy_pool.rule_stats, context_pool.rule_stats);
}

#[test]
fn context_api_matches_legacy_api_for_bond_indexed_top_k_zero() {
    let rules = default_rules();
    let config = ProposalConfig {
        mode: ProposalMode::BondIndexed { top_k: 0 },
    };
    assert_context_api_matches_legacy_api(&rules, "CC(=O)c1ccccc1", &config);
}

#[test]
fn context_api_matches_legacy_api_for_bond_indexed_top_k_positive() {
    let rules = default_rules();
    let config = ProposalConfig {
        mode: ProposalMode::BondIndexed { top_k: 2 },
    };
    assert_context_api_matches_legacy_api(&rules, "CC(=O)c1ccccc1", &config);
}

#[test]
fn exhaustive_mode_tries_all_rules() {
    let rules = default_rules();
    let target = "CC(=O)c1ccccc1";
    let target_mol = mol_from_smiles(target).unwrap();
    let active = select_active_rules(&target_mol, &rules, &ProposalMode::Exhaustive, None).unwrap();
    assert_eq!(active.len(), rules.len());
    for r in &active {
        assert_eq!(r.upstream_score_status, UpstreamScoreStatus::NotApplicable);
        assert!(r.upstream_score.is_none());
    }
}

#[test]
fn scorer_conditioned_mode_tries_only_top_k_file_templates() {
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 3.0));
    rules.push(extracted_rule(1, "[C:1][C:2]>>[C:1].[C:2]", 2.0));
    rules.push(extracted_rule(2, "[C:1][C:2]>>[C:1].[C:2]", 1.0));

    // Only file template index (n_handcrafted) scores highest; top_k=1.
    let scores = vec![
        (n_handcrafted, 0.9, 0),
        (n_handcrafted + 1, 0.5, 1),
        (n_handcrafted + 2, 0.1, 2),
    ];
    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(scores, n_handcrafted),
        top_k: 1,
    };
    let target = "CCCC";
    let target_mol = mol_from_smiles(target).unwrap();
    let active = select_active_rules(&target_mol, &rules, &mode, None).unwrap();

    // All hand-crafted rules + exactly 1 file template.
    assert_eq!(active.len(), n_handcrafted + 1);
    let extracted_in_active: Vec<&ScoredRuleRef> = active
        .iter()
        .filter(|r| is_extracted_template(&r.rule.name))
        .collect();
    assert_eq!(extracted_in_active.len(), 1);
    assert_eq!(extracted_in_active[0].rule.name, "extracted_0");
    assert_eq!(extracted_in_active[0].upstream_score, Some(0.9));
    assert_eq!(
        extracted_in_active[0].upstream_score_status,
        UpstreamScoreStatus::Available
    );
}

#[test]
fn handcrafted_rules_always_included_regardless_of_scorer() {
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));

    let mode_zero_k = ProposalMode::ScorerConditioned {
        input: scorer_input(vec![(n_handcrafted, 0.9, 0)], n_handcrafted),
        top_k: 0, // no file templates selected at all
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    let active = select_active_rules(&target_mol, &rules, &mode_zero_k, None).unwrap();
    assert_eq!(
        active.len(),
        n_handcrafted,
        "hand-crafted rules must all still be present"
    );
    assert!(active.iter().all(|r| !is_extracted_template(&r.rule.name)));
}

#[test]
fn scorer_conditioned_classifies_by_rules_offset_position_not_name_prefix() {
    // A "handcrafted-looking" rule name placed AFTER rules_offset must
    // be treated as a scoreable file template (position rules), and a
    // rule without the extracted_ prefix placed BEFORE rules_offset
    // must still be treated as always-included hand-crafted -- name
    // prefix must play no role in the classification.
    let handcrafted = rule("totally_handcrafted", "[C:1][C:2]>>[C:1].[C:2]");
    let file_template_with_plain_name = rule("not_prefixed_at_all", "[C:1][C:2]>>[C:1].[C:2]");
    let rules = vec![handcrafted, file_template_with_plain_name];
    let rules_offset = 1; // only index 0 is hand-crafted by position

    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(vec![(1, 0.5, 0)], rules_offset),
        top_k: 1,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    let active = select_active_rules(&target_mol, &rules, &mode, None).unwrap();
    assert_eq!(
        active.len(),
        2,
        "handcrafted-by-position + 1 scored file template"
    );
    let scored: Vec<&ScoredRuleRef> = active
        .iter()
        .filter(|r| r.upstream_score_status == UpstreamScoreStatus::Available)
        .collect();
    assert_eq!(scored.len(), 1);
    assert_eq!(scored[0].rule.name, "not_prefixed_at_all");
}

#[test]
fn exhaustive_and_scorer_conditioned_candidate_sets_can_differ() {
    // Not just order -- an actual set difference, per the corrected
    // module-doc claim.
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    rules.push(extracted_rule(1, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    let target = "CCCC";
    let target_mol = mol_from_smiles(target).unwrap();

    let exhaustive =
        select_active_rules(&target_mol, &rules, &ProposalMode::Exhaustive, None).unwrap();
    let conditioned = select_active_rules(
        &target_mol,
        &rules,
        &ProposalMode::ScorerConditioned {
            input: scorer_input(
                vec![(n_handcrafted, 0.9, 0), (n_handcrafted + 1, 0.1, 1)],
                n_handcrafted,
            ),
            top_k: 1,
        },
        None,
    )
    .unwrap();
    assert!(
        conditioned.len() < exhaustive.len(),
        "scorer-conditioned selection must be a strict subset here, not just reordered"
    );
}

#[test]
fn original_rank_matches_within_mode_rank() {
    let rules = default_rules();
    let target_mol = mol_from_smiles("CC(=O)c1ccccc1").unwrap();
    let active = select_active_rules(&target_mol, &rules, &ProposalMode::Exhaustive, None).unwrap();
    for (i, r) in active.iter().enumerate() {
        assert_eq!(r.source_rank, i);
    }
}

#[test]
fn scorer_failure_status_is_not_applicable_not_frequency() {
    // A rule selected without any scorer involvement (Exhaustive) must
    // report NotApplicable, and must never carry a frequency-derived
    // value in upstream_score -- upstream_score stays None.
    let rules = default_rules();
    let target_mol = mol_from_smiles("CC(=O)c1ccccc1").unwrap();
    let active = select_active_rules(&target_mol, &rules, &ProposalMode::Exhaustive, None).unwrap();
    for r in &active {
        assert!(r.upstream_score.is_none());
        assert_eq!(r.upstream_score_status, UpstreamScoreStatus::NotApplicable);
    }
}

#[test]
fn scorer_conditioned_with_empty_scores_but_available_status_selects_only_handcrafted() {
    // A scorer that legitimately succeeded (status: Available) but
    // found zero relevant file templates must select exactly the
    // hand-crafted rules -- distinct from the failure case below, which
    // must be a hard error rather than looking the same as this.
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 3.0));
    rules.push(extracted_rule(1, "[C:1][C:2]>>[C:1].[C:2]", 2.0));

    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(Vec::new(), n_handcrafted),
        top_k: 10,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    let active = select_active_rules(&target_mol, &rules, &mode, None).unwrap();

    assert_eq!(
        active.len(),
        n_handcrafted,
        "must select only hand-crafted rules, zero file templates"
    );
    assert!(active.iter().all(|r| !is_extracted_template(&r.rule.name)));
    assert!(
        active.iter().all(|r| r.upstream_score.is_none()),
        "no frequency-derived value may appear in upstream_score when the scorer produced no scores"
    );
}

#[test]
fn scorer_conditioned_fails_closed_when_status_is_not_available() {
    // A scorer FAILURE must never be silently indistinguishable from
    // "the scorer succeeded and found nothing relevant" -- it must fail
    // the whole proposal call instead of quietly narrowing to zero file
    // templates as if that were a normal, successful outcome.
    let rules = default_rules();
    let n_handcrafted = rules.len();
    for status in [
        UpstreamScoreStatus::ModelNotConfigured,
        UpstreamScoreStatus::TargetParseFailed,
        UpstreamScoreStatus::InferenceFailed,
        UpstreamScoreStatus::OutputShapeMismatch,
    ] {
        let mode = ProposalMode::ScorerConditioned {
            input: ScorerConditionedInput {
                scores: Vec::new(),
                status,
                rules_offset: n_handcrafted,
                scorer_identity: "test-scorer".to_string(),
                scorer_model_sha256: "sha256:test".to_string(),
            },
            top_k: 10,
        };
        let target_mol = mol_from_smiles("CCCC").unwrap();
        assert!(
            select_active_rules(&target_mol, &rules, &mode, None).is_err(),
            "status {status:?} must fail closed, not silently succeed with zero file templates"
        );
    }
}

#[test]
fn scorer_conditioned_rejects_out_of_bounds_rule_index() {
    let rules = default_rules();
    let n_handcrafted = rules.len();
    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(vec![(rules.len() + 5, 0.5, 0)], n_handcrafted),
        top_k: 10,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    assert!(select_active_rules(&target_mol, &rules, &mode, None).is_err());
}

#[test]
fn scorer_conditioned_rejects_rule_index_inside_handcrafted_prefix() {
    let rules = default_rules();
    let n_handcrafted = rules.len();
    assert!(n_handcrafted > 0, "fixture assumption");
    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(vec![(0, 0.5, 0)], n_handcrafted),
        top_k: 10,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    assert!(
        select_active_rules(&target_mol, &rules, &mode, None).is_err(),
        "a scored rule_index inside [0, rules_offset) must be rejected"
    );
}

#[test]
fn scorer_conditioned_rejects_duplicate_rule_index() {
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(
            vec![(n_handcrafted, 0.5, 0), (n_handcrafted, 0.6, 1)],
            n_handcrafted,
        ),
        top_k: 10,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    assert!(select_active_rules(&target_mol, &rules, &mode, None).is_err());
}

#[test]
fn scorer_conditioned_rejects_duplicate_rank() {
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    rules.push(extracted_rule(1, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(
            vec![(n_handcrafted, 0.5, 0), (n_handcrafted + 1, 0.6, 0)],
            n_handcrafted,
        ),
        top_k: 10,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    assert!(select_active_rules(&target_mol, &rules, &mode, None).is_err());
}

#[test]
fn scorer_conditioned_rejects_non_finite_raw_logit() {
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mode = ProposalMode::ScorerConditioned {
            input: scorer_input(vec![(n_handcrafted, bad, 0)], n_handcrafted),
            top_k: 10,
        };
        let target_mol = mol_from_smiles("CCCC").unwrap();
        assert!(
            select_active_rules(&target_mol, &rules, &mode, None).is_err(),
            "raw_logit {bad} must be rejected"
        );
    }
}

#[test]
fn scorer_conditioned_tie_break_is_rank_ascending() {
    let mut rules = default_rules();
    let n_handcrafted = rules.len();
    rules.push(extracted_rule(0, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    rules.push(extracted_rule(1, "[C:1][C:2]>>[C:1].[C:2]", 1.0));
    let mode = ProposalMode::ScorerConditioned {
        input: scorer_input(
            vec![(n_handcrafted + 1, 0.1, 1), (n_handcrafted, 0.9, 0)],
            n_handcrafted,
        ),
        top_k: 1,
    };
    let target_mol = mol_from_smiles("CCCC").unwrap();
    let active = select_active_rules(&target_mol, &rules, &mode, None).unwrap();
    let scored: Vec<&ScoredRuleRef> = active
        .iter()
        .filter(|r| r.upstream_score_status == UpstreamScoreStatus::Available)
        .collect();
    assert_eq!(scored.len(), 1);
    assert_eq!(
        scored[0].upstream_score,
        Some(0.9),
        "rank 0 (lowest rank) must be selected by top_k=1, not insertion order"
    );
}

// ---- raw_propose / golden equivalence ----

#[test]
fn raw_propose_matches_independent_reference_filter() {
    let rules = default_rules();
    let target = "CC(=O)c1ccccc1"; // acetophenone
    let target_mol = mol_from_smiles(target).unwrap();
    let canon_target = to_canonical(&target_mol);
    let target_elem_mask = crate::search::elem_mask_from_smiles(&canon_target);

    let mut reference: Vec<(String, Vec<String>)> = Vec::new();
    for rule in &rules {
        if !(rule.required_elements == 0
            || (target_elem_mask & rule.required_elements == rule.required_elements))
        {
            continue;
        }
        for precs in apply_retro(&target_mol, rule) {
            if precs.is_empty() || precs.iter().any(|p| p.smiles == canon_target) {
                continue;
            }
            reference.push((
                rule.name.clone(),
                precs.iter().map(|p| p.smiles.clone()).collect(),
            ));
        }
    }

    let active_rules =
        select_active_rules(&target_mol, &rules, &ProposalMode::Exhaustive, None).unwrap();
    let prepared_rules = crate::chem_env::PreparedRuleSet::new(&rules);
    let (got, _ring_diag, _sbl_findings, _gated_out, _element_accounting_gated_out) = raw_propose(
        &target_mol,
        &canon_target,
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    let (got_prepared, _, _, _, _) = raw_propose(
        &target_mol,
        &canon_target,
        &active_rules,
        Some(&prepared_rules),
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    let mut got_pairs: Vec<(String, Vec<String>)> = got
        .into_iter()
        .map(|p| {
            (
                p.rule_name,
                p.precursors.iter().map(|pm| pm.smiles.clone()).collect(),
            )
        })
        .collect();
    let mut got_prepared_pairs: Vec<(String, Vec<String>)> = got_prepared
        .into_iter()
        .map(|p| {
            (
                p.rule_name,
                p.precursors.iter().map(|pm| pm.smiles.clone()).collect(),
            )
        })
        .collect();

    let mut reference_sorted = reference;
    reference_sorted.sort();
    got_pairs.sort();
    got_prepared_pairs.sort();
    assert_eq!(got_pairs, reference_sorted);
    assert_eq!(got_prepared_pairs, reference_sorted);
    assert!(
        !got_pairs.is_empty(),
        "expected at least one match for acetophenone"
    );
}

// ---- spectator-bond diagnostics wiring ----

fn scored_rule_ref(rule: &RetroRule) -> ScoredRuleRef<'_> {
    ScoredRuleRef {
        rule,
        source_rank: 0,
        upstream_score: None,
        upstream_score_status: UpstreamScoreStatus::NotApplicable,
    }
}

fn extracted_824_rule() -> RetroRule {
    RetroRule {
        name: "extracted_824".to_string(),
        template_id: "rule:extracted_824".to_string(),
        smirks: "[C:5]-[O:6]-[C:3](=[O:4])-[NH:2]-[C:1]>>[C:1]-[N:2]=[C:3]=[O:4].[C:5]-[OH:6]"
            .to_string(),
        ..Default::default()
    }
}

#[test]
fn raw_propose_spectator_bond_policy_off_by_default_produces_none() {
    // Real Finding #4 positive control (extracted_824, PR #183) -- the
    // detector itself is proven against this exact pair in
    // spectator_bond.rs's own tests; this test is about the *wiring*
    // only: with policy Off, raw_propose must never call the detectors
    // at all.
    let target_mol = mol_from_smiles("O=C2NCC(O2)Cc1ccccc1").unwrap();
    let rule = extracted_824_rule();
    let active_rules = [scored_rule_ref(&rule)];
    let (_raw, _ring_diag, sbl_findings, gated_out, _element_accounting_gated_out) = raw_propose(
        &target_mol,
        "O=C2NCC(O2)Cc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    assert!(
        sbl_findings.is_empty(),
        "policy Off must produce zero findings, even for a rule/target pair the detector \
             would flag if enabled: {sbl_findings:?}"
    );
    assert!(gated_out.is_empty());
}

#[test]
fn raw_propose_spectator_bond_policy_diagnostics_only_detects_known_positive_control() {
    let target_mol = mol_from_smiles("O=C2NCC(O2)Cc1ccccc1").unwrap();
    let rule = extracted_824_rule();
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, sbl_findings, gated_out, _element_accounting_gated_out) = raw_propose(
        &target_mol,
        "O=C2NCC(O2)Cc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    assert!(
        !sbl_findings.is_empty(),
        "policy DiagnosticsOnly must surface the real extracted_824 finding through \
             raw_propose's own wiring, not just the detector functions directly"
    );
    assert_eq!(
        sbl_findings[0].rule_name, "extracted_824",
        "finding must be attributed to the rule that produced it"
    );
    assert!(
        !raw.is_empty(),
        "DiagnosticsOnly must never exclude a candidate"
    );
    assert!(gated_out.is_empty(), "DiagnosticsOnly must never gate");
}

#[test]
fn raw_propose_spectator_bond_policy_diagnostics_only_stays_empty_for_clean_rule() {
    // Negative-control sanity check on the wiring itself: a rule with
    // no spectator-bond defect must still produce zero findings even
    // with the policy on.
    let target_mol = mol_from_smiles("CC(=O)NC").unwrap();
    let rule = RetroRule {
        name: "amide_formation_retro".to_string(),
        template_id: "rule:amide_formation_retro".to_string(),
        smirks: "[C:1](=[O:2])-[N:3]>>[C:1](=[O:2])[OH].[N:3]".to_string(),
        ..Default::default()
    };
    let active_rules = [scored_rule_ref(&rule)];
    let (_raw, _ring_diag, sbl_findings, gated_out, _element_accounting_gated_out) = raw_propose(
        &target_mol,
        "CC(=O)NC",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    assert!(sbl_findings.is_empty());
    assert!(gated_out.is_empty());
}

#[test]
fn raw_propose_spectator_bond_policy_gated_excludes_known_positive_control() {
    let target_mol = mol_from_smiles("O=C2NCC(O2)Cc1ccccc1").unwrap();
    let rule = extracted_824_rule();
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, sbl_findings, gated_out, _element_accounting_gated_out) = raw_propose(
        &target_mol,
        "O=C2NCC(O2)Cc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Gated,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    assert!(
        raw.iter().all(|c| c.rule_name != "extracted_824"),
        "Gated must exclude the known-defective extracted_824 candidate, not just report it: \
             {:?}",
        raw.iter().map(|c| &c.rule_name).collect::<Vec<_>>()
    );
    assert!(
        !sbl_findings.is_empty(),
        "Gated must still record the finding -- policy changes the verdict, never the \
             finding set"
    );
    assert_eq!(
        gated_out.len(),
        1,
        "exactly one candidate excluded: {gated_out:?}"
    );
    assert_eq!(gated_out[0].rule_name, "extracted_824");
    assert!(!gated_out[0].findings.is_empty());
}

#[test]
fn raw_propose_spectator_bond_policy_gated_keeps_clean_rule() {
    let target_mol = mol_from_smiles("CC(=O)NC").unwrap();
    let rule = RetroRule {
        name: "amide_formation_retro".to_string(),
        template_id: "rule:amide_formation_retro".to_string(),
        smirks: "[C:1](=[O:2])-[N:3]>>[C:1](=[O:2])[OH].[N:3]".to_string(),
        ..Default::default()
    };
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, _sbl_findings, gated_out, _element_accounting_gated_out) = raw_propose(
        &target_mol,
        "CC(=O)NC",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Gated,
        crate::search::ElementAccountingGatePolicy::Off,
    );
    assert!(
        !raw.is_empty(),
        "an ordinary, non-defective disconnection must survive Gated policy"
    );
    assert!(gated_out.is_empty());
}

// ---- element-accounting gate wiring (raw_propose stage 3) ----
//
// Unlike `assert_per_step_verdicts_agree_with_route_level` above (which
// computes both sides from one hand-authored `ReactionStep` and can
// only pin `From<Option<bool>>`'s mapping, not catch a real
// divergence), these exercise the gate through actual rule application
// (`apply_retro`/`ring_context`), same discipline as the
// spectator-bond wiring tests just above.

/// Deliberately defective retro rule for test purposes only (same
/// spirit as `element_accounting.rs`'s own `clear_violation_is_unaccounted`
/// fixture, now exercised through real rule application instead of a
/// hand-built `ReactionStep`): drops the target's bromine entirely
/// instead of carrying it into a precursor fragment, a genuine
/// target-element loss `step_element_accounting` must catch.
fn debromination_retro_rule() -> RetroRule {
    RetroRule {
        name: "test_element_loss_debromination".to_string(),
        template_id: "rule:test_element_loss_debromination".to_string(),
        smirks: "[c:1]-[Br]>>[c:1]".to_string(),
        ..Default::default()
    }
}

#[test]
fn raw_propose_element_accounting_policy_off_never_evaluates() {
    let target_mol = mol_from_smiles("Brc1ccccc1").unwrap();
    let rule = debromination_retro_rule();
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, _sbl_findings, _gated_out, element_accounting_gated_out) = raw_propose(
        &target_mol,
        "Brc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        ElementAccountingGatePolicy::Off,
    );
    assert!(
        !raw.is_empty(),
        "fixture rule must actually produce a candidate"
    );
    assert!(
        raw.iter()
            .all(|c| c.element_accounting_gate == ElementAccountingGateVerdict::NotEvaluable),
        "Off must never compute a real verdict, even for a genuinely defective candidate"
    );
    assert!(element_accounting_gated_out.is_empty());
}

#[test]
fn raw_propose_element_accounting_policy_diagnostics_only_detects_positive_control() {
    let target_mol = mol_from_smiles("Brc1ccccc1").unwrap();
    let rule = debromination_retro_rule();
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, _sbl_findings, _gated_out, element_accounting_gated_out) = raw_propose(
        &target_mol,
        "Brc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        ElementAccountingGatePolicy::DiagnosticsOnly,
    );
    assert!(
        !raw.is_empty(),
        "DiagnosticsOnly must never exclude a candidate"
    );
    assert!(
        raw.iter()
            .any(|c| c.element_accounting_gate == ElementAccountingGateVerdict::Rejected),
        "the debromination fixture must be caught as a genuine element loss"
    );
    assert!(
        element_accounting_gated_out.is_empty(),
        "DiagnosticsOnly must never gate"
    );
}

#[test]
fn raw_propose_element_accounting_policy_gated_excludes_positive_control() {
    let target_mol = mol_from_smiles("Brc1ccccc1").unwrap();
    let rule = debromination_retro_rule();
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, _sbl_findings, _gated_out, element_accounting_gated_out) = raw_propose(
        &target_mol,
        "Brc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        ElementAccountingGatePolicy::Gated,
    );
    assert!(
        raw.iter()
            .all(|c| c.rule_name != "test_element_loss_debromination"),
        "Gated must exclude the known-defective candidate, not just report it: {:?}",
        raw.iter().map(|c| &c.rule_name).collect::<Vec<_>>()
    );
    assert_eq!(
        element_accounting_gated_out.len(),
        1,
        "exactly one candidate excluded: {element_accounting_gated_out:?}"
    );
    assert_eq!(
        element_accounting_gated_out[0].rule_name,
        "test_element_loss_debromination"
    );
    assert_eq!(element_accounting_gated_out[0].target_smiles, "Brc1ccccc1");
    assert_eq!(
        element_accounting_gated_out[0].precursor_smiles,
        vec!["c1ccccc1".to_string()]
    );
}

#[test]
fn raw_propose_element_accounting_policy_gated_keeps_negative_control() {
    // Negative control (design doc §7): aspirin's own ester-cleavage
    // disconnection -- every heavy atom the target needs is covered by
    // the two precursor fragments -- must never be rejected.
    let target_mol = mol_from_smiles("CC(=O)Oc1ccccc1").unwrap();
    let rule = RetroRule {
        name: "ester_cleavage_retro".to_string(),
        template_id: "rule:ester_cleavage_retro".to_string(),
        smirks: "[C:1](=[O:2])-[O:3]-[c:4]>>[C:1](=[O:2])[OH].[OH:3][c:4]".to_string(),
        ..Default::default()
    };
    let active_rules = [scored_rule_ref(&rule)];
    let (raw, _ring_diag, _sbl_findings, _gated_out, element_accounting_gated_out) = raw_propose(
        &target_mol,
        "CC(=O)Oc1ccccc1",
        &active_rules,
        None,
        crate::ring_context::RingContextArgs::default(),
        crate::spectator_bond::SpectatorBondPolicy::Off,
        ElementAccountingGatePolicy::Gated,
    );
    assert!(
        !raw.is_empty(),
        "ordinary clean disconnection must survive Gated policy"
    );
    assert!(
        raw.iter()
            .all(|c| c.element_accounting_gate == ElementAccountingGateVerdict::Accepted),
        "clean disconnection must never be rejected: {:?}",
        raw.iter()
            .map(|c| c.element_accounting_gate)
            .collect::<Vec<_>>()
    );
    assert!(element_accounting_gated_out.is_empty());
}

// ---- merge / provenance ----

fn precs(smi: &str) -> PrecursorMol {
    PrecursorMol {
        smiles: smi.to_string(),
        mol: mol_from_smiles(smi).unwrap(),
    }
}

#[test]
fn candidate_id_join_ambiguity_is_resolved() {
    // A naive `.join(".")` would make these two DIFFERENT precursor
    // sequences collide: ["C.C", "N"].join(".") == "C.C.N"
    //                    ["C", "C.N"].join(".") == "C.C.N"
    let id_a = candidate_id_for("target", &["C.C".to_string(), "N".to_string()]);
    let id_b = candidate_id_for("target", &["C".to_string(), "C.N".to_string()]);
    assert_ne!(id_a, id_b, "join ambiguity must not collide");
}

#[test]
fn candidate_id_is_stable_sha256_prefixed() {
    let id = candidate_id_for("target", &["CC".to_string()]);
    assert!(id.starts_with("sha256:"));
    assert_eq!(candidate_id_for("target", &["CC".to_string()]), id);
}

#[test]
fn duplicate_precursor_fragment_within_one_split_is_not_collapsed() {
    // A symmetric target splitting into two copies of the same fragment
    // is real stoichiometry (two equivalents needed to reconstitute the
    // target), not noise -- merge_into_candidates must not silently
    // collapse it to one.
    let raw = vec![RawCandidate {
        rule_name: "symmetric_split".to_string(),
        template_id: "rule:symmetric_split".to_string(),
        rule_weight: 1.0,
        original_rank: 0,
        upstream_score: None,
        upstream_score_status: UpstreamScoreStatus::NotApplicable,
        precursors: vec![precs("CC"), precs("CC")],
        element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
    }];
    let merged = merge_into_candidates("target", &raw).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].precursor_smiles,
        vec!["CC".to_string(), "CC".to_string()],
        "duplicate precursor fragment multiplicity must be preserved, not deduplicated"
    );
}

#[test]
fn duplicate_precursor_set_from_two_rules_merges_with_provenance_retained() {
    let raw = vec![
        RawCandidate {
            rule_name: "rule_a".to_string(),
            template_id: "rule:rule_a".to_string(),
            rule_weight: 1.0,
            original_rank: 0,
            upstream_score: None,
            upstream_score_status: UpstreamScoreStatus::NotApplicable,
            precursors: vec![precs("CC"), precs("O")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
        RawCandidate {
            rule_name: "rule_b".to_string(),
            template_id: "rule:rule_b".to_string(),
            rule_weight: 1.0,
            original_rank: 5,
            upstream_score: None,
            upstream_score_status: UpstreamScoreStatus::NotApplicable,
            precursors: vec![precs("O"), precs("CC")], // same set, different order
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
    ];
    let merged = merge_into_candidates("target", &raw).unwrap();
    assert_eq!(
        merged.len(),
        1,
        "identical precursor sets must merge into one candidate"
    );
    let c = &merged[0];
    assert_eq!(c.source_template_count, 2);
    assert_eq!(c.sources.len(), 2);
    assert_eq!(
        c.best_upstream_rank, 0,
        "must keep the best (lowest) original_rank"
    );
    let names: Vec<&str> = c.sources.iter().map(|s| s.rule_name.as_str()).collect();
    assert!(names.contains(&"rule_a"));
    assert!(names.contains(&"rule_b"));
}

#[test]
fn duplicate_same_template_outcomes_do_not_inflate_source_count() {
    // The SAME (template_id, rule_name) reaching the same merged
    // candidate twice (e.g. a symmetric rule matching two equivalent
    // sites that happen to produce the identical sorted precursor set)
    // must collapse into one source, not two -- `source_template_count`
    // counts distinct contributing rules, not raw applications.
    let raw = vec![
        RawCandidate {
            rule_name: "symmetric_rule".to_string(),
            template_id: "rule:symmetric_rule".to_string(),
            rule_weight: 1.0,
            original_rank: 3,
            upstream_score: Some(0.4),
            upstream_score_status: UpstreamScoreStatus::Available,
            precursors: vec![precs("CC"), precs("O")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
        RawCandidate {
            rule_name: "symmetric_rule".to_string(),
            template_id: "rule:symmetric_rule".to_string(),
            rule_weight: 1.0,
            original_rank: 1,
            upstream_score: Some(0.4),
            upstream_score_status: UpstreamScoreStatus::Available,
            precursors: vec![precs("O"), precs("CC")], // same set, different match site
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
    ];
    let merged = merge_into_candidates("target", &raw).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].source_template_count, 1,
        "two applications of the same rule must merge into one source"
    );
    assert_eq!(merged[0].sources.len(), 1);
    assert_eq!(
        merged[0].sources[0].original_rank, 1,
        "merged source must keep the min original_rank across duplicates"
    );
}

#[test]
fn duplicate_same_template_outcomes_reject_inconsistent_frequency() {
    // Two applications of what claims to be the same (template_id,
    // rule_name) but with different rule_weight (hence different
    // template_log_frequency_raw) is an internally inconsistent input --
    // a hard error, not a silent pick of one value.
    let raw = vec![
        RawCandidate {
            rule_name: "r".to_string(),
            template_id: "rule:r".to_string(),
            rule_weight: 1.0,
            original_rank: 0,
            upstream_score: None,
            upstream_score_status: UpstreamScoreStatus::NotApplicable,
            precursors: vec![precs("CC")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
        RawCandidate {
            rule_name: "r".to_string(),
            template_id: "rule:r".to_string(),
            rule_weight: 2.0, // inconsistent with the first
            original_rank: 1,
            upstream_score: None,
            upstream_score_status: UpstreamScoreStatus::NotApplicable,
            precursors: vec![precs("CC")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
    ];
    assert!(merge_into_candidates("target", &raw).is_err());
}

#[test]
fn best_upstream_score_and_min_cost_retained_on_merge() {
    let mut a = RawCandidate {
        rule_name: "rule_a".to_string(),
        template_id: "rule:rule_a".to_string(),
        rule_weight: 1.0,
        original_rank: 3,
        upstream_score: Some(0.2),
        upstream_score_status: UpstreamScoreStatus::Available,
        precursors: vec![precs("CC")],
        element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
    };
    let mut b = RawCandidate {
        rule_name: "rule_b".to_string(),
        template_id: "rule:rule_b".to_string(),
        rule_weight: 1.0,
        original_rank: 1,
        upstream_score: Some(0.9),
        upstream_score_status: UpstreamScoreStatus::Available,
        precursors: vec![precs("CC")],
        element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
    };
    // Distinguish base_step_cost between the two sources by giving them
    // different (but same-canonical-set) precursor lists is not
    // possible without changing the merge key, so just check via the
    // raw fields directly after merge instead.
    a.precursors = vec![precs("CC")];
    b.precursors = vec![precs("CC")];

    let merged = merge_into_candidates("target", &[a, b]).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].best_upstream_score,
        Some(0.9),
        "must keep the best (max) upstream score"
    );
    assert_eq!(
        merged[0].best_upstream_rank, 1,
        "must keep the best (min) original_rank"
    );
    assert!(merged[0].min_base_step_cost.is_finite());
}

#[test]
fn best_upstream_rank_is_the_best_scoring_sources_rank_not_the_global_minimum() {
    // rule_low_rank has the lowest original_rank (0) but a mediocre
    // score; rule_best_score has a worse (higher) rank but the best
    // score. best_upstream_rank must report rule_best_score's rank (2),
    // NOT the global minimum rank (0) which belongs to a different,
    // lower-scoring source.
    let raw = vec![
        RawCandidate {
            rule_name: "rule_low_rank".to_string(),
            template_id: "rule:rule_low_rank".to_string(),
            rule_weight: 1.0,
            original_rank: 0,
            upstream_score: Some(0.1),
            upstream_score_status: UpstreamScoreStatus::Available,
            precursors: vec![precs("CC")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
        RawCandidate {
            rule_name: "rule_best_score".to_string(),
            template_id: "rule:rule_best_score".to_string(),
            rule_weight: 1.0,
            original_rank: 2,
            upstream_score: Some(0.9),
            upstream_score_status: UpstreamScoreStatus::Available,
            precursors: vec![precs("CC")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
    ];
    let merged = merge_into_candidates("target", &raw).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].best_upstream_score, Some(0.9));
    assert_eq!(
        merged[0].best_upstream_rank, 2,
        "must be the rank of the source that achieved best_upstream_score, not the global minimum rank (0)"
    );
}

#[test]
fn sources_sorted_deterministically_representative_unambiguous() {
    let raw = vec![
        RawCandidate {
            rule_name: "z_rule".to_string(),
            template_id: "z".to_string(),
            rule_weight: 1.0,
            original_rank: 0,
            upstream_score: Some(0.5),
            upstream_score_status: UpstreamScoreStatus::Available,
            precursors: vec![precs("CC")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
        RawCandidate {
            rule_name: "a_rule".to_string(),
            template_id: "a".to_string(),
            rule_weight: 1.0,
            original_rank: 0,
            upstream_score: Some(0.5),
            upstream_score_status: UpstreamScoreStatus::Available,
            precursors: vec![precs("CC")],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        },
    ];
    let merged = merge_into_candidates("target", &raw).unwrap();
    assert_eq!(merged.len(), 1);
    // Tied on upstream_score and base_step_cost and original_rank -->
    // tie-break by template_id lexicographic: "a" before "z".
    assert_eq!(merged[0].sources[0].template_id, "a");
}

#[test]
fn merge_into_candidates_output_is_independent_of_input_order() {
    // candidate_id/grouping is keyed by canonical target + sorted
    // precursors (order-independent by construction), and every
    // aggregated field (best_upstream_score/rank, min_base_step_cost,
    // frequencies, sources' own sort) is computed via commutative
    // min/max/fold/sort -- never "whichever RawCandidate arrived
    // first/last". The only order-DEPENDENT thing is the returned
    // Vec's overall position (first-seen insertion order), which a
    // caller must sort by candidate_id before comparing (exactly as
    // `pool_export`'s exporter already does).
    fn one(rule_name: &str, template_id: &str, rank: usize, precursor: &str) -> RawCandidate {
        RawCandidate {
            rule_name: rule_name.to_string(),
            template_id: template_id.to_string(),
            rule_weight: 1.0,
            original_rank: rank,
            upstream_score: None,
            upstream_score_status: UpstreamScoreStatus::NotApplicable,
            precursors: vec![precs(precursor)],
            element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
        }
    }
    fn summarize(candidates: Vec<ReactionCandidate>) -> Vec<(String, Vec<String>)> {
        let mut summary: Vec<(String, Vec<String>)> = candidates
            .into_iter()
            .map(|c| {
                let mut rule_names: Vec<String> =
                    c.sources.iter().map(|s| s.rule_name.clone()).collect();
                rule_names.sort();
                (c.candidate_id, rule_names)
            })
            .collect();
        summary.sort_by(|a, b| a.0.cmp(&b.0));
        summary
    }

    // rule_a and rule_c both propose the same precursor ("CC") -> merge
    // into one candidate with two sources; rule_b proposes a distinct
    // precursor ("CCO") -> its own separate candidate.
    let forward = vec![
        one("rule_a", "rule:a", 0, "CC"),
        one("rule_b", "rule:b", 1, "CCO"),
        one("rule_c", "rule:c", 2, "CC"),
    ];
    let reversed = vec![
        one("rule_c", "rule:c", 2, "CC"),
        one("rule_b", "rule:b", 1, "CCO"),
        one("rule_a", "rule:a", 0, "CC"),
    ];

    let forward_summary = summarize(merge_into_candidates("target", &forward).unwrap());
    let reversed_summary = summarize(merge_into_candidates("target", &reversed).unwrap());
    assert_eq!(
        forward_summary, reversed_summary,
        "merged candidate set/content must not depend on RawCandidate input order"
    );
    assert_eq!(
        forward_summary.len(),
        2,
        "CC merges rule_a+rule_c; CCO stays separate"
    );
}

#[test]
fn no_precursors_produces_no_self_loop_candidate() {
    let target = "CCO";
    let rules = vec![rule("noop", "[C:1]>>[C:1]")];
    let config = ProposalConfig::default();
    let pool = propose_one_step("group:1", target, &rules, &config).unwrap();
    for c in &pool.candidates {
        assert_ne!(c.precursor_smiles, vec![pool.target_smiles.clone()]);
    }
}

#[test]
fn same_target_different_group_shares_target_id_not_group_id() {
    // Two dataset examples (e.g. two different literature reactions)
    // producing the same product molecule must share `target_id` (the
    // leakage-safe split key) while keeping distinct `group_id`s (each
    // its own LightGBM ranking group) -- this module never conflates
    // "same molecule" with "same example".
    let rules = default_rules();
    let target = "CC(=O)c1ccccc1";
    let config = ProposalConfig::default();
    let pool_a = propose_one_step("rxn-example-001", target, &rules, &config).unwrap();
    let pool_b = propose_one_step("rxn-example-002", target, &rules, &config).unwrap();

    assert_eq!(pool_a.target_id, pool_b.target_id);
    assert_ne!(pool_a.group_id, pool_b.group_id);
    assert_eq!(pool_a.group_id, "rxn-example-001");
    assert_eq!(pool_b.group_id, "rxn-example-002");
}

// ---- template transformation features ----

#[test]
fn graph_based_rule_reaction_center_is_missing() {
    let graph_rule = rule("cbz_deprotection_retro", "");
    let f = template_transformation_features(&graph_rule);
    assert!(!f.extractable);
    assert_eq!(f.reaction_center_atom_count, 0);
}

#[test]
fn mapped_smirks_reaction_center_is_deterministic() {
    // Ester hydrolysis: the ester O:3 keeps its mapping (becomes the
    // acid's -OH), the alkyl C:4 keeps its mapping (becomes an alcohol),
    // and a fresh (unmapped) OH is introduced on the alcohol side --
    // C:4's bond to O:3 is broken (deleted_bond_count == 1).
    let mapped_rule = rule(
        "ester_hydrolysis_retro",
        "[C:1](=[O:2])-[O:3]-[C:4]>>[C:1](=[O:2])-[OH:3].[OH]-[C:4]",
    );
    let a = template_transformation_features(&mapped_rule);
    let b = template_transformation_features(&mapped_rule);
    assert_eq!(a.mapped_atom_count, b.mapped_atom_count);
    assert_eq!(a.deleted_bond_count, b.deleted_bond_count);
    assert_eq!(a.extractable, b.extractable);
    assert!(
        a.extractable,
        "a properly atom-mapped SMIRKS must be extractable"
    );
    assert_eq!(a.mapped_atom_count, 4, "C:1, O:2, O:3, C:4");
    assert_eq!(a.deleted_bond_count, 1, "the O:3-C:4 ester bond is broken");
    assert!(a.reaction_center_atom_count > 0);
}

#[test]
fn unmapped_smirks_reaction_center_is_missing_not_guessed() {
    // No atom-map annotations at all -- must not fabricate a value.
    let unmapped_rule = rule("fake_unmapped", "CC>>C.C");
    let f = template_transformation_features(&unmapped_rule);
    assert!(!f.extractable);
}

#[test]
fn partially_mapped_smirks_is_extractable_over_the_mapped_atoms_only() {
    // Only atom map 1 is annotated; the rest of both sides are
    // unmapped. This is NOT the same code path as fully-unmapped
    // (`by_map.is_empty()`): `by_map` is non-empty and has no
    // duplicates, so this must be `extractable: true`, with the
    // reaction-center diff computed only over the mapped
    // intersection -- never guessed for the unmapped atoms, and never
    // downgraded to "missing" just because most atoms lack a map.
    let partial_rule = rule("partial_map", "[C:1]CC>>[C:1]C.C");
    let f = template_transformation_features(&partial_rule);
    assert!(
        f.extractable,
        "a partially-mapped SMIRKS (>=1 mapped atom, no duplicates) must still be extractable"
    );
    assert_eq!(
        f.mapped_atom_count, 1,
        "only atom map 1 is annotated on either side"
    );
}

#[test]
fn changed_bond_order_is_detected_without_adding_or_deleting_a_bond() {
    // The C:1-O:2 bond survives (same two mapped atoms bonded on both
    // sides) but its order changes (double -> single) -- this must hit
    // the `changed_bond_order_count` branch specifically, not be
    // miscounted as a deleted+added bond pair.
    let bond_order_change_rule = rule("retro_reduction", "[C:1]=[O:2]>>[C:1][O:2]");
    let f = template_transformation_features(&bond_order_change_rule);
    assert!(f.extractable);
    assert_eq!(f.deleted_bond_count, 0, "the C:1-O:2 bond is never deleted");
    assert_eq!(
        f.added_bond_count, 0,
        "the C:1-O:2 bond is never newly formed"
    );
    assert_eq!(
        f.changed_bond_order_count, 1,
        "the C:1-O:2 bond order changes from double to single"
    );
    assert!(f.reaction_center_atom_count > 0);
}

#[test]
fn multi_component_reaction_center_does_not_collide_on_local_atom_idx() {
    // Two reactant molecules (map1-map2 bonded, map3-map4 bonded) become
    // two DIFFERENT product molecules (map1-map3 newly bonded,
    // map2-map4 newly bonded). Each product molecule's newly-formed
    // bond sits at the same LOCAL AtomIdx pair (0, 1) as the other --
    // pooling raw AtomIdx values across molecules (the previous
    // implementation) would collapse these 4 distinct atoms down to 2.
    // Keying by atom_map number must keep all 4 distinct.
    let cross_rule = rule(
        "synthetic_cross_metathesis",
        "[C:1][C:2].[C:3][C:4]>>[C:1][C:3].[C:2][C:4]",
    );
    let f = template_transformation_features(&cross_rule);
    assert!(f.extractable);
    assert_eq!(f.deleted_bond_count, 2, "both original bonds are broken");
    assert_eq!(f.added_bond_count, 2, "both new cross-bonds are formed");
    assert_eq!(
        f.reaction_center_atom_count, 4,
        "all four atoms (map1..map4) participate in the reaction center -- \
             a raw-AtomIdx collision would undercount this to 2"
    );
}

#[test]
fn duplicate_atom_map_within_one_side_is_not_extractable() {
    // The same atom_map number (1) appears on two different atoms on
    // the reactant side -- an ambiguous mapping that must never be
    // silently resolved to whichever occurrence was inserted last.
    let ambiguous_rule = rule("ambiguous_duplicate_map", "[C:1][C:1]>>[C:1].[C:1]");
    let f = template_transformation_features(&ambiguous_rule);
    assert!(
        !f.extractable,
        "a duplicate atom_map number on one side must not be extractable"
    );
}

#[test]
fn transformation_cache_does_not_collide_on_reused_template_id_with_different_smirks() {
    // Two RetroRules sharing the same template_id but with different
    // SMIRKS must never read back each other's cached features -- the
    // cache key includes a SMIRKS hash precisely to prevent this.
    let mut a = rule("shared_id", "[C:1][C:2]>>[C:1].[C:2]");
    a.template_id = "rule:shared_id".to_string();
    let mut b = rule("shared_id", "[C:1][C:2][C:3]>>[C:1].[C:2].[C:3]");
    b.template_id = "rule:shared_id".to_string();

    let fa = template_transformation_features(&a);
    let fb = template_transformation_features(&b);
    assert!(fa.extractable);
    assert!(fb.extractable);
    assert_ne!(
        fa.mapped_atom_count, fb.mapped_atom_count,
        "these two SMIRKS have a different mapped atom count -- if the cache \
             collided on template_id alone, one of these would incorrectly read \
             back the other's cached result"
    );
}

#[test]
fn index_rules_by_template_id_rejects_conflicting_duplicate() {
    let mut a = rule("dup", "[C:1]>>[C:1]");
    a.template_id = "rule:dup".to_string();
    let mut b = rule("dup", "[N:1]>>[N:1]"); // different smirks, same id
    b.template_id = "rule:dup".to_string();
    assert!(index_rules_by_template_id(&[a, b]).is_err());
}

#[test]
fn index_rules_by_template_id_succeeds_on_real_extracted_corpus() {
    // Regression for the hash-atom-wildcard fix (Issue #88): the fix
    // must preserve one-logical-template-per-line semantics. If it
    // instead flat_maps a template into several independent RetroRules
    // sharing one template_id (as an earlier draft of that fix did),
    // this indexer -- used by candidate-pool export for the retro
    // reranker -- hard-errors on the very first such template.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/templates_extracted.smi");
    let rules = crate::chem_env::load_rules_from_file(path);
    assert_eq!(
        rules.len(),
        500,
        "load_rules_from_file must return exactly one RetroRule per raw template line"
    );
    index_rules_by_template_id(&rules)
        .expect("candidate-pool export must not hard-error on the real extracted corpus");
}

#[test]
fn index_rules_by_template_id_tolerates_exact_duplicate() {
    let mut a = rule("dup", "[C:1]>>[C:1]");
    a.template_id = "rule:dup".to_string();
    let b = a.clone();
    let rules = [a, b];
    let index = index_rules_by_template_id(&rules).unwrap();
    assert_eq!(index.len(), 1);
}

#[test]
fn aggregate_transformation_features_no_nan_or_inf() {
    let features = vec![
        TemplateTransformationFeatures {
            extractable: true,
            reaction_center_atom_count: 4,
            ..Default::default()
        },
        TemplateTransformationFeatures {
            extractable: false,
            ..Default::default()
        },
    ];
    let agg = aggregate_transformation_features(&features);
    assert!(agg.reaction_center_atom_count_mean.is_finite());
    assert!(agg.reaction_center_extractable_fraction.is_finite());
    assert!(!agg.reaction_center_atom_count_mean.is_nan());

    let empty_agg = aggregate_transformation_features(&[]);
    assert!(!empty_agg.reaction_center_atom_count_mean.is_nan());
}

// ---- feature schema v1 / extract_features ----

#[test]
fn feature_schema_v1_names_and_group_boundary_are_consistent() {
    assert_eq!(FEATURE_NAMES_V1.len(), 18);
    assert!(FEATURE_GROUP1_LEN < FEATURE_NAMES_V1.len());
    assert_eq!(
        FEATURE_NAMES_V1[FEATURE_GROUP1_LEN],
        "fraction_precursors_in_stock"
    );
    assert_eq!(
        feature_index("num_precursors"),
        Some(0),
        "feature_index must find a real schema-v1 name"
    );
    assert_eq!(
        feature_index("not_a_real_feature"),
        None,
        "feature_index must return None for an unknown name"
    );
}

#[test]
fn feature_schema_hash_is_stable_and_pinned_for_cross_language_verification() {
    let a = feature_schema_hash();
    let b = feature_schema_hash();
    assert_eq!(a, b, "the hash must be deterministic across calls");
    assert!(a.starts_with("sha256:"));
    // Pinned literal: `scripts/train_reranker.py` mirrors FEATURE_NAMES_V1
    // and this exact hashing algorithm in Python (it has no way to
    // import this crate). This fixed value was computed from the
    // current FEATURE_NAMES_V1/FEATURE_SCHEMA_VERSION and cross-checked
    // against the Python mirror at commit time -- if this assertion
    // ever fails after an intentional feature-schema change, the
    // pinned literal in scripts/tests/test_reranker_schema.py's
    // FeatureSchemaHashPinTests must be updated to match, not just
    // this one.
    assert_eq!(
        a,
        "sha256:756404c59bbee9a65e194f92df3530e1b801028f333e01c67214917977061df1"
    );
}

fn candidate_for(target: &str, rules: &[RetroRule], mode: ProposalMode) -> ReactionCandidate {
    let pool = propose_one_step("group:1", target, rules, &ProposalConfig { mode }).unwrap();
    pool.candidates
        .into_iter()
        .next()
        .expect("expected at least one candidate for this fixture")
}

fn synthetic_candidate(target: &str, precursors: &[&str]) -> ReactionCandidate {
    ReactionCandidate {
        candidate_id: format!("candidate:{target}:{precursors:?}"),
        target_smiles: target.to_owned(),
        precursor_smiles: precursors.iter().map(|s| (*s).to_owned()).collect(),
        sources: vec![],
        source_template_count: 0,
        best_upstream_score: None,
        best_upstream_rank: 0,
        min_base_step_cost: 1.0,
        max_template_frequency: None,
        mean_template_frequency: None,
        features: CandidateFeatures::default(),
        reranker_score: None,
    }
}

#[test]
fn downstream_selector_prefers_exact_stock_and_preserves_candidates() {
    let ethanol = crate::chem_env::canonical_stock_identity_from_smiles("CCO").unwrap();
    let stock = Arc::new(ChemEnv::in_memory(&["CCO"]));
    let reranker = DownstreamReachabilityReranker::new(stock, Arc::new(vec![]));
    let mut candidates = vec![
        synthetic_candidate("CCCO", &[&ethanol]),
        synthetic_candidate("CCCO", &["CCCC"]),
    ];

    reranker.score_pool("CCCO", &mut candidates).unwrap();

    assert_eq!(
        candidates.len(),
        2,
        "ordering-only must not filter candidates"
    );
    assert!(
        candidates[0].reranker_score.unwrap() > candidates[1].reranker_score.unwrap(),
        "scores: {:?} > {:?}",
        candidates[0].reranker_score,
        candidates[1].reranker_score
    );
}

#[test]
fn downstream_selector_requires_all_precursors_for_a_child_route() {
    let stock = Arc::new(ChemEnv::in_memory(&["CC(=O)O", "CO"]));
    let rules = Arc::new(vec![rule("ester_cleavage", "")]);
    let reranker = DownstreamReachabilityReranker::new(stock, rules);
    let mut candidates = vec![synthetic_candidate("CC(=O)OC", &["CC(=O)OC"])];

    reranker.score_pool("CC(=O)OC", &mut candidates).unwrap();

    assert!(
        candidates[0].reranker_score.unwrap() > 0.25,
        "a one-step all-stock child should be treated as resolved"
    );
}

#[test]
fn downstream_selector_uses_shared_context_without_extra_lookahead() {
    let stock = Arc::new(ChemEnv::in_memory(&["CCO"]));
    let reranker = DownstreamReachabilityReranker::new(stock, Arc::new(vec![]));
    let mut candidates = vec![synthetic_candidate("CCCO", &["CCCC"])];
    let shared = |smiles: &str| (smiles == "CCCC").then_some(true);
    let context = CandidateRankingContext {
        one_step_stock_terminal: Some(&shared),
    };

    reranker
        .score_pool_with_context("CCCO", &mut candidates, &context)
        .unwrap();

    assert_eq!(reranker.remaining_lookaheads.load(Ordering::Relaxed), 16);
    assert!(candidates[0].reranker_score.unwrap() > 0.25);
}

#[test]
fn extract_features_group2_missing_without_stock() {
    let rules = default_rules();
    let target = "CC(=O)c1ccccc1";
    let target_mol = mol_from_smiles(target).unwrap();
    let candidate = candidate_for(target, &rules, ProposalMode::Exhaustive);
    let templates_by_id = index_rules_by_template_id(&rules).unwrap();

    let features = extract_features(&candidate, &target_mol, &templates_by_id, None);
    assert_eq!(features.values.len(), FEATURE_NAMES_V1.len());
    assert_eq!(features.missing.len(), FEATURE_NAMES_V1.len());

    for name in ["fraction_precursors_in_stock", "all_precursors_in_stock"] {
        let i = feature_index(name).unwrap();
        assert!(
            features.missing[i],
            "{name} must be missing without a stock"
        );
    }
    for name in ["max_template_log_frequency", "mean_template_log_frequency"] {
        let i = feature_index(name).unwrap();
        assert!(
            features.missing[i],
            "{name} must always be missing until split-aware recomputation lands"
        );
    }
    let best_upstream_i = feature_index("best_upstream_score").unwrap();
    for (i, name) in FEATURE_NAMES_V1.iter().enumerate().take(FEATURE_GROUP1_LEN) {
        if i == best_upstream_i {
            // Exhaustive mode never attaches an upstream score (no
            // scorer is used at all -- see UpstreamScoreStatus::
            // NotApplicable), so this is genuinely absent, not a
            // computation failure. Still group 1: its missingness has
            // nothing to do with corpus/train-split leakage, unlike the
            // stock/frequency features below.
            assert!(
                features.missing[i],
                "best_upstream_score must be missing under Exhaustive mode (no scorer involved)"
            );
            continue;
        }
        assert!(
            !features.missing[i],
            "group-1 feature {i} ({name}) must be computed for a normal candidate"
        );
    }
}

#[test]
fn extract_features_availability_reflects_stock_membership() {
    use crate::chem_env::ChemEnv;

    let rules = default_rules();
    let target = "CC(=O)c1ccccc1";
    let target_mol = mol_from_smiles(target).unwrap();
    let candidate = candidate_for(target, &rules, ProposalMode::Exhaustive);
    let templates_by_id = index_rules_by_template_id(&rules).unwrap();

    // Every precursor of this candidate is in the stock.
    let full_stock = ChemEnv::in_memory(
        &candidate
            .precursor_smiles
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>(),
    );
    let f_full = extract_features(&candidate, &target_mol, &templates_by_id, Some(&full_stock));
    let all_i = feature_index("all_precursors_in_stock").unwrap();
    let frac_i = feature_index("fraction_precursors_in_stock").unwrap();
    assert!(!f_full.missing[all_i]);
    assert_eq!(f_full.values[all_i], 1.0);
    assert_eq!(f_full.values[frac_i], 1.0);

    // An empty stock: nothing is available.
    let empty_stock = ChemEnv::in_memory(&[]);
    let f_empty = extract_features(
        &candidate,
        &target_mol,
        &templates_by_id,
        Some(&empty_stock),
    );
    assert!(!f_empty.missing[all_i]);
    assert_eq!(f_empty.values[all_i], 0.0);
    assert_eq!(f_empty.values[frac_i], 0.0);
}

#[test]
fn extract_features_no_heavy_atom_gain_and_charge_balance_hold_for_real_reaction() {
    let rules = default_rules();
    let target = "CC(=O)c1ccccc1";
    let target_mol = mol_from_smiles(target).unwrap();
    let candidate = candidate_for(target, &rules, ProposalMode::Exhaustive);
    let templates_by_id = index_rules_by_template_id(&rules).unwrap();

    let features = extract_features(&candidate, &target_mol, &templates_by_id, None);
    let no_gain_i = feature_index("no_heavy_atom_gain").unwrap();
    let charge_i = feature_index("net_charge_balanced").unwrap();
    assert_eq!(
        features.values[no_gain_i], 1.0,
        "a real retro disconnection must never gain heavy atoms in the target"
    );
    assert_eq!(
        features.values[charge_i], 1.0,
        "a real retro disconnection on a neutral target/precursors must be charge-balanced"
    );
}

#[test]
fn extract_features_num_precursors_survives_reparse_failure() {
    // A hand-built candidate with an unparseable precursor SMILES:
    // num_precursors is computable from the string list alone, but every
    // other structural/chemistry-integrity feature must be missing
    // rather than silently computed over only the precursors that
    // happened to re-parse.
    let target = "CCO";
    let target_mol = mol_from_smiles(target).unwrap();
    let candidate = ReactionCandidate {
        candidate_id: "sha256:fake".to_string(),
        target_smiles: target.to_string(),
        precursor_smiles: vec!["CC".to_string(), "not-a-valid-smiles(((".to_string()],
        sources: vec![],
        source_template_count: 0,
        best_upstream_score: None,
        best_upstream_rank: 0,
        min_base_step_cost: 0.0,
        max_template_frequency: None,
        mean_template_frequency: None,
        features: CandidateFeatures::default(),
        reranker_score: None,
    };
    let templates_by_id: HashMap<String, &RetroRule> = HashMap::new();
    let features = extract_features(&candidate, &target_mol, &templates_by_id, None);

    let num_i = feature_index("num_precursors").unwrap();
    assert!(!features.missing[num_i]);
    assert_eq!(features.values[num_i], 2.0);

    for name in [
        "target_heavy_atom_count",
        "precursor_heavy_atom_count_sum",
        "precursor_heavy_atom_count_max",
        "heavy_atom_retention_ratio",
        "net_charge_balanced",
        "no_heavy_atom_gain",
    ] {
        let i = feature_index(name).unwrap();
        assert!(
            features.missing[i],
            "{name} must be missing on reparse failure"
        );
    }
}

#[test]
fn extract_features_is_deterministic_across_two_calls() {
    let rules = default_rules();
    let target = "CC(=O)c1ccccc1";
    let target_mol = mol_from_smiles(target).unwrap();
    let candidate = candidate_for(target, &rules, ProposalMode::Exhaustive);
    let templates_by_id = index_rules_by_template_id(&rules).unwrap();

    let a = extract_features(&candidate, &target_mol, &templates_by_id, None);
    let b = extract_features(&candidate, &target_mol, &templates_by_id, None);
    assert_eq!(a.values, b.values);
    assert_eq!(a.missing, b.missing);
}

// ---- ElementAccountingGateVerdict: consistency with route_integrity_defects ----
//
// `docs/design/candidate-time-element-accounting-gate-v0.md` §7:
// per-step `Gated` verdicts must agree with `route_integrity_defects()`'s
// own `UnaccountedTargetElement` determination for the same steps.
// `route_integrity_defects` (private to `search.rs`) determines that via
// `compute_element_accounting(route).status`, which in turn calls
// `step_element_accounting` per step -- the exact function
// `ElementAccountingGateVerdict::from` also converts. Testing against
// `compute_element_accounting` directly exercises the identical
// dependency `route_integrity_defects` itself relies on.

fn element_accounting_step(target: &str, precursors: &[&str]) -> crate::search::ReactionStep {
    crate::search::ReactionStep {
        rule: "test_rule".to_string(),
        template_id: "rule:test_rule".to_string(),
        target: target.to_string(),
        precursors: precursors.iter().map(|s| s.to_string()).collect(),
        conditions: None,
        atom_economy: None,
        atom_economy_raw_percent: None,
        atom_economy_status: crate::search::AtomEconomyStatus::NotEvaluable,
        step_confidence: 1.0,
        procedure_hint: None,
        reaction_family: None,
        metadata_source: None,
        metadata_scope: None,
        evidence: None,
    }
}

fn element_accounting_route(steps: Vec<crate::search::ReactionStep>) -> crate::search::Route {
    crate::search::Route {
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

/// Per-step verdicts, via the exact `From<Option<bool>>` conversion
/// `raw_propose` will use in stage 3, agree with `compute_element_
/// accounting`'s own `failing_step_indices` for every step in `route`.
fn assert_per_step_verdicts_agree_with_route_level(route: &crate::search::Route) {
    let route_level = crate::synthesizability::compute_element_accounting(route);
    for (idx, step) in route.steps.iter().enumerate() {
        let verdict: ElementAccountingGateVerdict =
            crate::synthesizability::step_element_accounting(&step.target, &step.precursors).into();
        let is_failing = route_level.failing_step_indices.contains(&idx);
        assert_eq!(
            verdict == ElementAccountingGateVerdict::Rejected,
            is_failing,
            "step {idx} verdict {verdict:?} disagrees with route_level.failing_step_indices={:?}",
            route_level.failing_step_indices
        );
    }
    // Route-level UnaccountedTargetElement iff at least one step's own
    // verdict is Rejected -- the same either-direction implication
    // route_integrity_defects relies on via compute_element_accounting.
    let any_rejected = route.steps.iter().any(|step| {
        crate::synthesizability::step_element_accounting(&step.target, &step.precursors)
            == Some(false)
    });
    assert_eq!(
        route_level.status
            == crate::synthesizability::ElementAccountingStatus::UnaccountedTargetElement,
        any_rejected,
        "route-level status {:?} disagrees with any-step-Rejected={any_rejected}",
        route_level.status
    );
}

#[test]
fn gate_verdict_agrees_with_route_level_clean_case() {
    // Same fixture as element_accounting.rs's clean_case_is_accounted.
    let r = element_accounting_route(vec![element_accounting_step(
        "CC(=O)Oc1ccccc1",
        &["CC(=O)O", "Oc1ccccc1"],
    )]);
    assert_per_step_verdicts_agree_with_route_level(&r);
    assert_eq!(
        ElementAccountingGateVerdict::from(crate::synthesizability::step_element_accounting(
            &r.steps[0].target,
            &r.steps[0].precursors
        )),
        ElementAccountingGateVerdict::Accepted
    );
}

#[test]
fn gate_verdict_agrees_with_route_level_positive_control() {
    // Same fixture as element_accounting.rs's clear_violation_is_unaccounted.
    let r = element_accounting_route(vec![element_accounting_step("Brc1ccccc1", &["c1ccccc1"])]);
    assert_per_step_verdicts_agree_with_route_level(&r);
    assert_eq!(
        ElementAccountingGateVerdict::from(crate::synthesizability::step_element_accounting(
            &r.steps[0].target,
            &r.steps[0].precursors
        )),
        ElementAccountingGateVerdict::Rejected
    );
}

#[test]
fn gate_verdict_agrees_with_route_level_unparseable_step_is_not_evaluable() {
    let r = element_accounting_route(vec![element_accounting_step("[C(", &["CCO"])]);
    assert_per_step_verdicts_agree_with_route_level(&r);
    assert_eq!(
        ElementAccountingGateVerdict::from(crate::synthesizability::step_element_accounting(
            &r.steps[0].target,
            &r.steps[0].precursors
        )),
        ElementAccountingGateVerdict::NotEvaluable
    );
}

#[test]
fn gate_verdict_agrees_with_route_level_mixed_route() {
    // Same fixture as element_accounting.rs's
    // unparseable_target_makes_step_not_evaluable_but_other_steps_still_count:
    // step 0 is not evaluable, step 1 is a genuine violation -- the
    // route-level status must still be UnaccountedTargetElement.
    let r = element_accounting_route(vec![
        element_accounting_step("[C(", &["CCO"]),
        element_accounting_step("Brc1ccccc1", &["c1ccccc1"]),
    ]);
    assert_per_step_verdicts_agree_with_route_level(&r);
    let route_level = crate::synthesizability::compute_element_accounting(&r);
    assert_eq!(
        route_level.status,
        crate::synthesizability::ElementAccountingStatus::UnaccountedTargetElement
    );
    assert_eq!(route_level.failing_step_indices, vec![1]);
}
