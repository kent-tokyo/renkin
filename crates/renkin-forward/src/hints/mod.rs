//! Static, partner-free forward-template analysis: which template slots a
//! known reactant can occupy, and what the remaining (missing) slots
//! require -- without inventing partner molecules or calling
//! `chematic::rxn::run_reactants`. Backs `renkin-forward hints`, a
//! retrieval-hint mode distinct from `predict` (all reactants known,
//! concrete products) and `enumerate` (one missing partner, filled from an
//! explicit library, concrete products).
//!
//! Unlike `enumerate`'s `contributing_lhs_slots` (which operates on
//! `chematic::rxn::Reaction`'s plain `Molecule`s from `parse_reaction`),
//! every type here is built from `chematic::smarts::parse_smarts`, so a
//! slot's `QueryAtom::atom_map` is always available -- `hints` never
//! depends on `parse_reaction` for slot splitting or matching.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context;
use chematic::core::{AtomIdx, Element, Molecule};
use chematic::smarts::{
    self, AtomPrimitive, AtomQuery, BondPrimitive, BondQuery, MatchConfig, QueryMolecule,
};
use chematic::smiles::canonical_smiles;
use renkin::chem_env::{RetroRule, mol_from_smiles};
use rustc_hash::FxHashMap;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::hash_string_sequence;

mod features;
mod generate;
mod matching;
mod template;
mod types;

use features::*;
pub use generate::*;
pub(crate) use matching::*;
pub(crate) use template::*;
pub use types::*;

#[cfg(test)]
mod tests {
    use super::*;
    use renkin::chem_env::mol_from_smiles;

    fn default_config() -> HintMatchConfig {
        HintMatchConfig {
            max_matches_per_slot: 50,
            max_assignments_per_template: 100,
        }
    }

    fn rule(name: &str, smirks: &str) -> RetroRule {
        RetroRule {
            name: name.to_string(),
            template_id: format!("rule:{name}"),
            smirks: smirks.to_string(),
            weight: 1.0,
            required_elements: 0,
        }
    }

    #[test]
    fn split_top_level_components_respects_brackets_and_parens() {
        assert_eq!(
            split_top_level_components("[c:1][Br].[N:2]"),
            vec!["[c:1][Br]".to_string(), "[N:2]".to_string()]
        );
        // A '.' can never legally appear inside `[...]` bracket-atom syntax,
        // but the scanner must not be fooled by brackets containing other
        // punctuation-like characters either.
        assert_eq!(
            split_top_level_components("[c:1]1ccccc1.[NH2:2]CC"),
            vec!["[c:1]1ccccc1".to_string(), "[NH2:2]CC".to_string()]
        );
    }

    // --- Test 1: known aryl electrophile + missing nitrogen partner ---
    #[test]
    fn known_aryl_electrophile_matches_one_slot_leaves_nitrogen_slot_missing() {
        // Retro: aryl amine decomposes into an aryl bromide + an amine.
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let template = parse_hint_template(&r).unwrap();
        assert_eq!(template.lhs_slots.len(), 2);

        let bromobenzene = mol_from_smiles("Brc1ccccc1").unwrap();
        let (assignments, truncated) =
            enumerate_slot_assignments(&template, &[bromobenzene], &default_config());
        assert!(!truncated);
        assert_eq!(assignments.len(), 1, "aryl-Br slot must match exactly once");
        let a = &assignments[0];
        assert_eq!(a.matches.len(), 1);
        assert_eq!(a.matches[0].known_reactant_index, 0);
        assert_eq!(
            a.missing_slot_indices.len(),
            1,
            "the amine slot must be missing"
        );
    }

    // --- Test 2: known amine + missing carbon electrophile ---
    #[test]
    fn known_amine_matches_nitrogen_slot_leaves_carbon_slot_missing() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let template = parse_hint_template(&r).unwrap();

        let amine = mol_from_smiles("NCC").unwrap();
        let (assignments, _) = enumerate_slot_assignments(&template, &[amine], &default_config());
        assert_eq!(assignments.len(), 1);
        assert_eq!(assignments[0].matches[0].slot_index, 1);
        assert_eq!(assignments[0].missing_slot_indices, vec![0]);
    }

    // --- Test 3: unary transformation with zero missing partners ---
    #[test]
    fn unary_transformation_has_zero_missing_partners() {
        let r = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let template = parse_hint_template(&r).unwrap();
        assert_eq!(template.lhs_slots.len(), 1);

        let bromobenzene = mol_from_smiles("Brc1ccccc1").unwrap();
        let (assignments, _) =
            enumerate_slot_assignments(&template, &[bromobenzene], &default_config());
        assert_eq!(assignments.len(), 1);
        assert!(assignments[0].missing_slot_indices.is_empty());
    }

    // --- Test 4: arity-3 template with two missing partners ---
    #[test]
    fn arity_3_template_reports_two_missing_partners() {
        let r = rule(
            "triple_coupling",
            "[C:1][C:2][C:3]>>[C:1][Br].[C:2][Cl].[C:3][I]",
        );
        let template = parse_hint_template(&r).unwrap();
        assert_eq!(template.lhs_slots.len(), 3);

        let bromomethane = mol_from_smiles("CBr").unwrap();
        let (assignments, _) =
            enumerate_slot_assignments(&template, &[bromomethane], &default_config());
        assert_eq!(assignments.len(), 1);
        assert_eq!(assignments[0].missing_slot_indices.len(), 2);
    }

    // --- Test 5: spectator-only slot rejection ---
    #[test]
    fn spectator_only_slot_never_produces_an_assignment() {
        // Forward product atom-maps {8,9} share zero overlap with the
        // single forward reactant slot's atom-maps {1,2} -- same shape as
        // enumerate's synthetic_disconnected_rule fixture.
        let r = rule("disconnected", "[C:9]=[O:8]>>[C:1][Cl:2]");
        let template = parse_hint_template(&r).unwrap();
        assert_eq!(contributing_slot_indices(&template), Vec::<usize>::new());

        let known = mol_from_smiles("CCl").unwrap();
        let (assignments, _) = enumerate_slot_assignments(&template, &[known], &default_config());
        assert!(
            assignments.is_empty(),
            "a structural spectator must never be assigned"
        );
    }

    // --- Test 6: two functional-group match sites on one known molecule ---
    #[test]
    fn two_match_sites_on_one_known_molecule_are_both_reported() {
        let r = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let template = parse_hint_template(&r).unwrap();
        // Two bromines on the same ring -> two distinct embeddings of the
        // single-atom aromatic-Br slot query.
        let dibromobenzene = mol_from_smiles("Brc1ccc(Br)cc1").unwrap();
        let (assignments, _) =
            enumerate_slot_assignments(&template, &[dibromobenzene], &default_config());
        assert_eq!(assignments.len(), 1);
        assert_eq!(
            assignments[0].matches[0].match_sites.len(),
            2,
            "both aromatic bromine sites must be reported"
        );
    }

    // --- Test 7: two known reactants assigned to distinct slots ---
    #[test]
    fn two_known_reactants_assign_to_distinct_slots() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let template = parse_hint_template(&r).unwrap();
        let bromobenzene = mol_from_smiles("Brc1ccccc1").unwrap();
        let amine = mol_from_smiles("NCC").unwrap();
        let (assignments, truncated) =
            enumerate_slot_assignments(&template, &[bromobenzene, amine], &default_config());
        assert!(!truncated);
        assert_eq!(assignments.len(), 1);
        let a = &assignments[0];
        assert!(a.missing_slot_indices.is_empty());
        assert_eq!(a.matches.len(), 2);
        let slot_for = |reactant_idx: usize| {
            a.matches
                .iter()
                .find(|m| m.known_reactant_index == reactant_idx)
                .unwrap()
                .slot_index
        };
        assert_eq!(
            slot_for(0),
            0,
            "the bromobenzene must land in the aryl slot"
        );
        assert_eq!(slot_for(1), 1, "the amine must land in the amine slot");
    }

    #[test]
    fn more_known_reactants_than_contributing_slots_yields_no_assignment() {
        let r = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let template = parse_hint_template(&r).unwrap();
        let a = mol_from_smiles("Brc1ccccc1").unwrap();
        let b = mol_from_smiles("Brc1ccc(Br)cc1").unwrap();
        let (assignments, _) = enumerate_slot_assignments(&template, &[a, b], &default_config());
        assert!(assignments.is_empty());
    }

    #[test]
    fn max_matches_per_slot_caps_and_flags_truncation() {
        let r = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let template = parse_hint_template(&r).unwrap();
        let tribromobenzene = mol_from_smiles("Brc1cc(Br)cc(Br)c1").unwrap();
        let capped = HintMatchConfig {
            max_matches_per_slot: 2,
            max_assignments_per_template: 100,
        };
        let (assignments, _) = enumerate_slot_assignments(&template, &[tribromobenzene], &capped);
        assert_eq!(assignments.len(), 1);
        assert_eq!(assignments[0].matches[0].match_sites.len(), 2);
        assert!(assignments[0].matches[0].match_sites_truncated);
    }

    #[test]
    fn parse_hint_template_reports_reversal_failure_not_a_panic() {
        let r = rule("bad", "not a valid smirks");
        let err = parse_hint_template(&r).unwrap_err();
        assert!(matches!(err, TemplateParseError::ReversalFailed(_)));
    }

    fn default_report_config() -> HintGenerationConfig {
        HintGenerationConfig {
            max_hints: 50,
            max_matches_per_slot: 50,
            max_assignments_per_template: 100,
        }
    }

    #[test]
    fn end_to_end_aryl_amination_reports_one_hint_with_missing_nitrogen_partner() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let report =
            generate_retrieval_hints(&["Brc1ccccc1"], &[r], &default_report_config()).unwrap();

        assert_eq!(
            report.schema_version,
            FORWARD_RETRIEVAL_HINT_REPORT_SCHEMA_VERSION
        );
        assert_eq!(report.known_reactants.len(), 1);
        assert_eq!(report.known_reactants[0].input_index, 0);
        assert_eq!(report.hints.len(), 1);

        let hint = &report.hints[0];
        assert_eq!(hint.known_assignments.len(), 1);
        assert_eq!(hint.known_assignments[0].slot_index, 0);
        assert_eq!(hint.missing_partners.len(), 1);
        let missing = &hint.missing_partners[0];
        assert_eq!(missing.slot_index, 1);
        assert_eq!(missing.query_smarts, "[N;H1,H2:2]");
        assert_eq!(
            missing.required_features.required_elements,
            vec!["N".to_string()]
        );
        assert_eq!(
            missing.required_features.hydrogen_constraints,
            vec!["H1 or H2".to_string()]
        );
        assert!(missing.required_features.summary_complete);
        assert_eq!(
            hint.product_query_smarts,
            vec!["[c:1][N;H1,H2:2]".to_string()]
        );
        assert_eq!(hint.sources.len(), 1);
        assert_eq!(hint.sources[0].template_id, "rule:aryl_amination");
        assert_eq!(report.stats.hints_returned, 1);
        assert_eq!(report.stats.hints_before_merge, 1);
        assert_eq!(report.stats.duplicate_hints_merged, 0);
        assert!(!report.stats.hints_capped);
    }

    #[test]
    fn two_templates_with_the_same_retrieval_signature_merge_into_one_hint() {
        // Two differently-named rules that reverse to the exact same
        // forward slots/bond-delta/product must merge, keeping both as
        // distinct provenance sources.
        let r1 = rule("halide_swap_v1", "[c:1][Cl]>>[c:1][Br]");
        let r2 = rule("halide_swap_v2", "[c:1][Cl]>>[c:1][Br]");
        let report =
            generate_retrieval_hints(&["Brc1ccccc1"], &[r1, r2], &default_report_config()).unwrap();

        assert_eq!(report.hints.len(), 1);
        assert_eq!(report.stats.hints_before_merge, 2);
        assert_eq!(report.stats.duplicate_hints_merged, 1);
        let mut template_ids: Vec<&str> = report.hints[0]
            .sources
            .iter()
            .map(|s| s.template_id.as_str())
            .collect();
        template_ids.sort_unstable();
        assert_eq!(
            template_ids,
            vec!["rule:halide_swap_v1", "rule:halide_swap_v2"]
        );
        // A c-Cl bond breaking AND a c-Br bond forming (a substitution, not
        // a single isolated bond change) falls back to rule_name-basis
        // labeling -- the two differently-named rules disagree, so this
        // must be reported as ambiguous, not silently the first-seen name.
        assert_eq!(
            report.hints[0].reaction_family.basis,
            "ambiguous_across_sources"
        );
        assert_eq!(report.hints[0].reaction_family.label, "mixed");
        // search_terms is the union of both sources' terms, not just the
        // first-inserted source's.
        assert!(
            report.hints[0]
                .search_terms
                .contains(&"halide swap v1".to_string())
        );
        assert!(
            report.hints[0]
                .search_terms
                .contains(&"halide swap v2".to_string())
        );
    }

    #[test]
    fn no_matching_template_produces_an_empty_but_valid_report() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let report = generate_retrieval_hints(&["CCO"], &[r], &default_report_config()).unwrap();
        assert!(report.hints.is_empty());
        assert_eq!(report.stats.hints_before_merge, 0);
        assert_eq!(report.stats.templates_inspected, 1);
        assert_eq!(report.stats.template_parse_failed, 0);
    }

    #[test]
    fn malformed_template_is_counted_and_skipped_not_a_hard_error() {
        let good = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let bad = rule("bad", "not a valid smirks");
        let report =
            generate_retrieval_hints(&["Brc1ccccc1"], &[good, bad], &default_report_config())
                .unwrap();
        assert_eq!(report.stats.templates_inspected, 2);
        assert_eq!(report.stats.template_parse_failed, 1);
        assert_eq!(
            report.hints.len(),
            1,
            "the good template must still produce a hint"
        );
    }

    #[test]
    fn graph_based_rule_is_skipped_and_counted_not_as_a_parse_failure() {
        let graph_rule = rule("graph_rule", "");
        let good = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let report = generate_retrieval_hints(
            &["Brc1ccccc1"],
            &[graph_rule, good],
            &default_report_config(),
        )
        .unwrap();
        assert_eq!(report.stats.templates_inspected, 2);
        assert_eq!(report.stats.graph_rules_skipped, 1);
        assert_eq!(report.stats.template_parse_failed, 0);
        assert_eq!(report.hints.len(), 1);
    }

    // Regression audit companion to lib.rs's
    // `reverse_smirks_validated_still_rejects_*` fixtures: `hints` deliberately
    // ACCEPTS what `predict`/`enumerate` reject, via its own shape-only
    // reversal + `parse_smarts`-per-component validation. `reverse_smirks_shape_only`
    // itself only checks `>>` structure, so it also accepts things that fail
    // later at the per-component `parse_smarts` stage (unbalanced bracket,
    // invalid atom-map token) -- both stages are exercised here.
    #[test]
    fn reverse_smirks_shape_only_accepts_multi_condition_smarts() {
        assert!(reverse_smirks_shape_only("[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]").is_ok());
    }

    #[test]
    fn parse_hint_template_accepts_multi_condition_smarts() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        assert!(parse_hint_template(&r).is_ok());
    }

    #[test]
    fn parse_hint_template_accepts_recursive_smarts() {
        let r = rule("recursive_probe", "[c:1][C:2]>>[c:1][Br].[C;$(C=O):2]");
        assert!(parse_hint_template(&r).is_ok());
    }

    #[test]
    fn parse_hint_template_rejects_unbalanced_bracket_at_component_stage() {
        // reverse_smirks_shape_only accepts the `>>` shape; the failure
        // surfaces one stage later, at per-component parse_smarts.
        let r = rule("bad_bracket", "[c:1][N:2>>[c:1].[N:2]");
        assert!(reverse_smirks_shape_only(&r.smirks).is_ok());
        let err = parse_hint_template(&r).unwrap_err();
        assert!(matches!(
            err,
            TemplateParseError::RhsComponentUnparseable { .. }
        ));
    }

    #[test]
    fn parse_hint_template_rejects_invalid_atom_map_token_at_component_stage() {
        let r = rule("bad_atom_map", "[c:1][N:xyz]>>[c:1].[N:xyz]");
        assert!(reverse_smirks_shape_only(&r.smirks).is_ok());
        let err = parse_hint_template(&r).unwrap_err();
        assert!(matches!(
            err,
            TemplateParseError::LhsComponentUnparseable { .. }
        ));
    }

    #[test]
    fn parse_hint_template_rejects_malformed_arrow_and_empty_sides() {
        assert!(matches!(
            parse_hint_template(&rule("zero_arrows", "[C:1][C:2]")).unwrap_err(),
            TemplateParseError::ReversalFailed(_)
        ));
        assert!(matches!(
            parse_hint_template(&rule("multi_arrows", "[C:1]>>[C:2]>>[C:3]")).unwrap_err(),
            TemplateParseError::ReversalFailed(_)
        ));
        assert!(matches!(
            parse_hint_template(&rule("empty_lhs", ">>[C:1]")).unwrap_err(),
            TemplateParseError::ReversalFailed(_)
        ));
        assert!(matches!(
            parse_hint_template(&rule("empty_rhs", "[C:1]>>")).unwrap_err(),
            TemplateParseError::ReversalFailed(_)
        ));
    }

    /// Snapshot-style regression guard mirroring lib.rs's
    /// `reverse_smirks_validated_default_rules_accept_reject_partition_is_stable`:
    /// locks in hints' own (more permissive) accept/reject partition over
    /// the real embedded default-rule corpus, so a future change to either
    /// validator's strictness is caught rather than silently drifting.
    #[test]
    fn parse_hint_template_default_rules_accept_reject_partition_is_stable() {
        let rules = renkin::chem_env::default_rules();
        let mut smirks_based = 0usize;
        let mut graph_based = 0usize;
        let mut accepted = 0usize;
        let mut rejected = 0usize;
        for rule in &rules {
            if rule.smirks.is_empty() {
                graph_based += 1;
                continue;
            }
            smirks_based += 1;
            match parse_hint_template(rule) {
                Ok(_) => accepted += 1,
                Err(_) => rejected += 1,
            }
        }
        assert_eq!(graph_based, 11);
        assert_eq!(smirks_based, rules.len() - 11);
        assert_eq!(
            rejected, 0,
            "every SMIRKS-backed default rule must be statically parseable by hints \
             (it accepts everything predict/enumerate does, plus more)"
        );
        assert_eq!(accepted, smirks_based);
    }

    /// Extracted-corpus companion to
    /// `parse_hint_template_default_rules_accept_reject_partition_is_stable`
    /// (and lib.rs's `reverse_smirks_validated_extracted_templates_...`
    /// audit): every one of the ~500 USPTO-derived extracted templates must
    /// be statically analyzable by `hints`, since it validates via
    /// `parse_smarts` (the correct grammar), a strict superset of what
    /// `predict`/`enumerate`'s `parse_reaction`-based check accepts.
    #[test]
    fn parse_hint_template_extracted_templates_accept_reject_partition_is_stable() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/templates_extracted.smi"
        );
        let rules = renkin::chem_env::load_rules_from_file(path);
        // `load_rules_from_file` returns exactly one RetroRule per raw
        // line, unchanged by the Issue #88 hash-atom fix (which operates
        // only at apply time -- see
        // lib.rs::reverse_smirks_validated_extracted_templates_accept_reject_partition_is_stable
        // for the full explanation). `hints` was never affected by `[#N]`
        // in the first place: it uses `chematic::smarts::parse_smarts`
        // (SMARTS-capable), not `chematic::rxn::parse_reaction`, so this
        // assertion is just the raw corpus size.
        assert_eq!(
            rules.len(),
            500,
            "extracted corpus size changed -- reconcile with the matching \
             lib.rs::reverse_smirks_validated_extracted_templates_accept_reject_partition_is_stable \
             assertion before changing this number"
        );
        let mut rejected = 0usize;
        for rule in &rules {
            if parse_hint_template(rule).is_err() {
                rejected += 1;
            }
        }
        assert_eq!(
            rejected, 0,
            "every extracted template must be statically parseable by hints"
        );
    }

    #[test]
    fn repeated_run_produces_byte_identical_report_json() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let rules = std::slice::from_ref(&r);
        let a = generate_retrieval_hints(&["Brc1ccccc1"], rules, &default_report_config()).unwrap();
        let b = generate_retrieval_hints(&["Brc1ccccc1"], rules, &default_report_config()).unwrap();
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
    }

    #[test]
    fn reactant_input_order_converges_to_the_same_merged_hint() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let a = generate_retrieval_hints(
            &["Brc1ccccc1", "NCC"],
            std::slice::from_ref(&r),
            &default_report_config(),
        )
        .unwrap();
        let b = generate_retrieval_hints(
            &["NCC", "Brc1ccccc1"],
            std::slice::from_ref(&r),
            &default_report_config(),
        )
        .unwrap();
        assert_eq!(a.hints.len(), 1);
        assert_eq!(b.hints.len(), 1);
        assert_eq!(
            a.hints[0].hint_id, b.hints[0].hint_id,
            "the same underlying assignment must converge to the same hint_id \
             regardless of which order the known reactants were supplied in"
        );
    }

    #[test]
    fn input_index_provenance_tracks_this_calls_own_argument_order() {
        let r = rule("aryl_amination", "[c:1][N;H1,H2:2]>>[c:1][Br].[N;H1,H2:2]");
        let forward = generate_retrieval_hints(
            &["Brc1ccccc1", "NCC"],
            std::slice::from_ref(&r),
            &default_report_config(),
        )
        .unwrap();
        let known_assignments = &forward.hints[0].known_assignments;
        let aryl_input_index = known_assignments
            .iter()
            .find(|ka| ka.slot_index == 0)
            .unwrap()
            .input_index;
        let amine_input_index = known_assignments
            .iter()
            .find(|ka| ka.slot_index == 1)
            .unwrap()
            .input_index;
        assert_eq!(
            aryl_input_index, 0,
            "Brc1ccccc1 was argument 0 in this call"
        );
        assert_eq!(amine_input_index, 1, "NCC was argument 1 in this call");

        let reversed =
            generate_retrieval_hints(&["NCC", "Brc1ccccc1"], &[r], &default_report_config())
                .unwrap();
        let known_assignments_reversed = &reversed.hints[0].known_assignments;
        let amine_input_index_reversed = known_assignments_reversed
            .iter()
            .find(|ka| ka.slot_index == 1)
            .unwrap()
            .input_index;
        assert_eq!(
            amine_input_index_reversed, 0,
            "NCC was argument 0 in this second call -- input_index reflects THIS call's order"
        );
    }

    #[test]
    fn duplicate_smiles_known_reactants_are_assigned_injectively_to_distinct_slots() {
        // Two rows of the identical SMILES are still two distinct known
        // reactants (distinct input_index) and must land on two distinct
        // slots, never both on the same one.
        let r = rule("symmetric_binary", "[C:1][C:2]>>[C:1][Br].[C:2][Br]");
        let report =
            generate_retrieval_hints(&["CCBr", "CCBr"], &[r], &default_report_config()).unwrap();
        assert_eq!(report.hints.len(), 1);
        let assignments = &report.hints[0].known_assignments;
        assert_eq!(assignments.len(), 2);
        let slots: BTreeSet<usize> = assignments.iter().map(|a| a.slot_index).collect();
        assert_eq!(
            slots.len(),
            2,
            "both duplicate-SMILES known reactants must occupy distinct slots, got {assignments:?}"
        );
        let input_indices: BTreeSet<usize> = assignments.iter().map(|a| a.input_index).collect();
        assert_eq!(input_indices, BTreeSet::from([0, 1]));
    }

    #[test]
    fn assignment_cap_is_deterministic_across_repeated_runs() {
        let r = rule("symmetric_binary", "[C:1][C:2]>>[C:1][Br].[C:2][Br]");
        let capped_config = HintGenerationConfig {
            max_hints: 50,
            max_matches_per_slot: 50,
            max_assignments_per_template: 1,
        };
        let a =
            generate_retrieval_hints(&["CCBr", "CBr"], std::slice::from_ref(&r), &capped_config)
                .unwrap();
        let b =
            generate_retrieval_hints(&["CCBr", "CBr"], std::slice::from_ref(&r), &capped_config)
                .unwrap();
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap(),
            "an assignment-capped run must still be byte-identical across repeats"
        );
    }

    #[test]
    fn hitting_max_assignments_per_template_is_flagged_not_silently_treated_as_no_match() {
        let r = rule("symmetric_binary", "[C:1][C:2]>>[C:1][Br].[C:2][Br]");
        let capped_config = HintGenerationConfig {
            max_hints: 50,
            max_matches_per_slot: 50,
            max_assignments_per_template: 1,
        };
        let report = generate_retrieval_hints(&["CCBr", "CBr"], &[r], &capped_config).unwrap();
        assert!(
            !report.hints.is_empty(),
            "a capped assignment enumeration must still return the assignments found \
             before the cap, never silently zero"
        );
        assert!(
            report.stats.templates_with_assignments_truncated >= 1,
            "the cap must be explicitly flagged in stats, not silently absorbed"
        );
    }

    #[test]
    fn match_sites_order_is_stable_across_repeated_runs() {
        let r = rule("halide_swap", "[c:1][Cl]>>[c:1][Br]");
        let known = "Brc1cc(Br)cc(Br)c1"; // three symmetric bromine sites
        let a =
            generate_retrieval_hints(&[known], std::slice::from_ref(&r), &default_report_config())
                .unwrap();
        let b =
            generate_retrieval_hints(&[known], std::slice::from_ref(&r), &default_report_config())
                .unwrap();
        let sites_a = &a.hints[0].known_assignments[0].match_sites;
        let sites_b = &b.hints[0].known_assignments[0].match_sites;
        assert_eq!(sites_a.len(), 3);
        for (site_a, site_b) in sites_a.iter().zip(sites_b.iter()) {
            assert_eq!(
                site_a.target_atom_indices, site_b.target_atom_indices,
                "match_sites must appear in the same order across repeated runs, \
                 not merely contain the same set"
            );
        }
    }

    #[test]
    fn max_hints_is_applied_after_merge_not_before() {
        // Two differently-named templates converge on the same retrieval
        // signature (same merged hint). With max_hints=1, this must NOT be
        // reported as capped -- there is exactly one hint after merging,
        // even though there were two hints before merging.
        let r1 = rule("halide_swap_v1", "[c:1][Cl]>>[c:1][Br]");
        let r2 = rule("halide_swap_v2", "[c:1][Cl]>>[c:1][Br]");
        let config = HintGenerationConfig {
            max_hints: 1,
            max_matches_per_slot: 50,
            max_assignments_per_template: 100,
        };
        let report = generate_retrieval_hints(&["Brc1ccccc1"], &[r1, r2], &config).unwrap();
        assert_eq!(report.stats.hints_before_merge, 2);
        assert_eq!(report.stats.duplicate_hints_merged, 1);
        assert_eq!(report.hints.len(), 1);
        assert!(
            !report.stats.hints_capped,
            "max_hints must be applied to the post-merge count, not the pre-merge count"
        );
    }

    #[test]
    fn isotope_and_charge_constraints_are_retained_in_required_features() {
        let r = rule("isotope_charge_probe", "[c:1][C:2]>>[c:1][Br].[13C;+1:2]");
        let template = parse_hint_template(&r).unwrap();
        let missing_slot = &template.lhs_slots[1];
        let features = extract_required_features(&missing_slot.query);
        assert_eq!(features.isotope, Some(13));
        assert_eq!(features.charge, Some(1));
        assert!(features.summary_complete);
    }

    /// Two DIFFERENT atoms in the same multi-atom missing-partner slot each
    /// independently constraining the same scalar dimension to different
    /// values (here: charge +1 on one atom, -1 on the other) is not the same
    /// situation as an `OR`'s alternative branches -- it's two simultaneous
    /// requirements on distinct atoms that cannot be honestly collapsed into
    /// one field value. Regression for a bug where cross-atom merging used
    /// `Option::or`, so the first atom's value silently won and
    /// `summary_complete` stayed `true`.
    #[test]
    fn cross_atom_disagreement_on_a_scalar_field_clears_it_and_flags_incomplete() {
        let r = rule(
            "conflicting_charge_probe",
            "[c:1][C:2]>>[c:1][Br].[C;+1:2][N;-1:3]",
        );
        let template = parse_hint_template(&r).unwrap();
        let missing_slot = &template.lhs_slots[1];
        assert_eq!(
            missing_slot.query.atoms.len(),
            2,
            "fixture must have 2 atoms"
        );
        let features = extract_required_features(&missing_slot.query);
        assert_eq!(
            features.charge, None,
            "atoms 2 and 3 disagree on charge (+1 vs -1); must not arbitrarily pick one"
        );
        assert!(!features.summary_complete);
        // Non-conflicting fields (elements from each distinct atom) still
        // union safely -- only the disagreeing scalar dimension is cleared.
        assert_eq!(
            features.required_elements,
            vec!["C".to_string(), "N".to_string()]
        );
    }

    /// A 2-atom, 1-bond missing-partner slot where every scalar field
    /// agrees across the two atoms (no `merge_cross_atom_scalar` conflict)
    /// must STILL be `summary_complete = false` -- distinct from the
    /// disagreement case above. The flat field summary cannot tell a
    /// reader that this is two bonded atoms (`[N:2][O:3]`, N-O bonded) and
    /// not, say, a single N-or-O atom -- that structural information is
    /// not captured by any field here, so claiming completeness would
    /// overclaim regardless of whether the fields happen to agree.
    #[test]
    fn multi_atom_slot_with_no_field_conflict_is_still_summary_incomplete() {
        let r = rule("bonded_partner_probe", "[c:1][C:2]>>[c:1][Br].[N:2][O:3]");
        let template = parse_hint_template(&r).unwrap();
        let missing_slot = &template.lhs_slots[1];
        assert_eq!(
            missing_slot.query.atoms.len(),
            2,
            "fixture must have 2 atoms"
        );
        assert!(
            !missing_slot.query.bonds.is_empty(),
            "fixture must have a bond between the 2 atoms"
        );
        let features = extract_required_features(&missing_slot.query);
        assert_eq!(
            features.charge, None,
            "neither atom constrains charge -- no conflict on this field"
        );
        assert_eq!(
            features.required_elements,
            vec!["N".to_string(), "O".to_string()],
            "each atom's own element requirement still unions safely"
        );
        assert!(
            !features.summary_complete,
            "topology (2 bonded atoms) is lost by the flat summary even with zero field conflicts"
        );
    }

    /// A genuinely single-atom slot (no multi-atom topology to lose) with
    /// zero field conflicts remains `summary_complete = true` -- the new
    /// multi-atom guard must not over-fire on the common single-atom case.
    #[test]
    fn single_atom_slot_remains_summary_complete() {
        let r = rule("single_atom_probe", "[c:1][C:2]>>[c:1][Br].[N:2]");
        let template = parse_hint_template(&r).unwrap();
        let missing_slot = &template.lhs_slots[1];
        assert_eq!(missing_slot.query.atoms.len(), 1);
        assert!(missing_slot.query.bonds.is_empty());
        let features = extract_required_features(&missing_slot.query);
        assert!(features.summary_complete);
    }

    /// Parses a single-atom SMARTS fragment and extracts features from its
    /// one atom, for concise feature-extraction fixture tests.
    fn features_of(atom_smarts: &str) -> HintRequiredFeatures {
        let query = smarts::parse_smarts(atom_smarts).unwrap();
        assert_eq!(
            query.atoms.len(),
            1,
            "fixture must be a single-atom SMARTS: {atom_smarts:?}"
        );
        extract_required_features(&query)
    }

    #[test]
    fn same_family_element_or_flattens_to_required_elements() {
        let f = features_of("[N,O]");
        assert_eq!(f.required_elements, vec!["N".to_string(), "O".to_string()]);
        assert!(f.summary_complete);
    }

    #[test]
    fn same_family_hcount_or_under_and_flattens_cleanly() {
        let f = features_of("[N;H1,H2]");
        assert_eq!(f.required_elements, vec!["N".to_string()]);
        assert_eq!(f.hydrogen_constraints, vec!["H1 or H2".to_string()]);
        assert!(f.summary_complete);
    }

    #[test]
    fn not_over_single_element_becomes_explicit_exclusion() {
        let f = features_of("[!#6]");
        assert!(f.required_elements.is_empty());
        assert_eq!(f.excluded_elements, vec!["C".to_string()]);
        assert!(
            f.summary_complete,
            "a clean single-element NOT is fully captured by excluded_elements"
        );
    }

    #[test]
    fn chirality_constraint_is_retained_in_required_features() {
        let f = features_of("[C@H]");
        assert_eq!(f.required_elements, vec!["C".to_string()]);
        assert_eq!(f.chirality, Some(1), "`@` is CCW, encoded as chirality 1");
        assert!(f.summary_complete);

        let f2 = features_of("[C@@H]");
        assert_eq!(f2.chirality, Some(2), "`@@` is CW, encoded as chirality 2");
        assert!(f2.summary_complete);
    }

    #[test]
    fn mixed_family_recursive_or_is_not_flattened() {
        // Two entirely different candidate interpretations of the atom
        // (N-with-H1 vs. negatively-charged-O) wrapped in recursive SMARTS
        // on each OR branch -- must not fabricate a combined
        // required_elements/hydrogen_constraints/charge summary.
        let f = features_of("[$([N;H1]),$([O-])]");
        assert!(f.required_elements.is_empty());
        assert!(f.excluded_elements.is_empty());
        assert!(f.hydrogen_constraints.is_empty());
        assert_eq!(f.charge, None);
        assert!(!f.summary_complete);
    }

    #[test]
    fn and_of_element_or_and_ring_constraint_flattens_cleanly() {
        // AND(OR(C, N), R0): "(C or N) and belongs to zero SSSR rings" --
        // R0 parses as RingCount(0) (empirically verified), not
        // RingMembership -- element OR is same-family (safe), combined via
        // AND with an unrelated ring-count constraint (also safe); both
        // fields can be populated together.
        let f = features_of("[C,N;R0]");
        assert_eq!(f.required_elements, vec!["C".to_string(), "N".to_string()]);
        assert_eq!(f.ring_count, Some(0));
        assert!(f.summary_complete);
    }

    #[test]
    fn aromatic_aliphatic_or_is_not_flattened_into_a_single_aromatic_value() {
        // [c,C]: aromatic-C OR aliphatic-C. Both branches agree on element
        // (C) but disagree on aromaticity -- a mixed-family OR (element +
        // aromatic families both present). Must not arbitrarily commit to
        // aromatic=true or aromatic=false, since either is a valid
        // interpretation depending on which OR-branch matches.
        let f = features_of("[c,C]");
        assert_eq!(
            f.aromatic, None,
            "aromaticity must stay unconstrained, not arbitrarily pick one OR-branch's value"
        );
        assert!(!f.summary_complete);
    }

    #[test]
    fn nested_not_plus_recursive_smarts_stays_incomplete() {
        let f = features_of("[!$(C=O)]");
        assert!(f.required_elements.is_empty());
        assert!(f.excluded_elements.is_empty());
        assert!(!f.summary_complete);
    }

    #[test]
    fn new_neighbor_count_primitives_are_not_silently_summarized() {
        for smarts in ["[z2]", "[Z2]", "[d2]"] {
            let f = features_of(smarts);
            assert!(
                !f.summary_complete,
                "{smarts} is not represented by a hint field"
            );
        }
    }

    #[test]
    fn bond_or_and_any_bond_are_never_misrepresented_as_a_single_type() {
        // Any-bond (`~`) and a compound bond OR/AND/NOT must never be
        // described as one of the concrete single/double/triple/aromatic
        // labels -- that would silently narrow an ambiguous constraint.
        assert_eq!(describe_bond_order(&BondQuery::Any), "any");
        let compound = BondQuery::Or(
            Box::new(BondQuery::Primitive(BondPrimitive::Single)),
            Box::new(BondQuery::Primitive(BondPrimitive::Double)),
        );
        assert_eq!(describe_bond_order(&compound), "complex");
    }

    #[test]
    fn new_bond_primitives_keep_their_distinct_labels() {
        for (bond, expected) in [
            (BondPrimitive::Quadruple, "quadruple"),
            (BondPrimitive::DativeForward, "dative_forward"),
            (BondPrimitive::DativeBackward, "dative_backward"),
        ] {
            assert_eq!(describe_bond_order(&BondQuery::Primitive(bond)), expected);
        }
    }

    #[test]
    fn dative_bond_direction_fails_closed_after_atom_map_sort() {
        let swapped = smarts::parse_smarts("[N:2]->[Fe:1]").unwrap();
        let sig = mapped_bond_signature(&[QuerySlot {
            index: 0,
            source_smarts: String::new(),
            query: swapped,
        }]);
        let (q, trusted) = sig.get(&(1, 2)).expect("mapped dative bond");
        assert!(!trusted);
        assert_eq!(
            describe_bond_order_for_hint(q, *trusted),
            "directional_unspecified"
        );
    }

    /// Real directional-SMARTS fixture (confirmed via the chematic-smarts
    /// parser: `/` -> `BondPrimitive::Up`, `\` -> `BondPrimitive::Down`).
    /// When the atom carrying the *larger* atom-map number is written
    /// first, `mapped_bond_signature`'s low-to-high key sort swaps
    /// atom1/atom2 relative to how the bond was written, so the direction
    /// can no longer be trusted; `describe_bond_order_for_hint` must fail
    /// closed to `"directional_unspecified"` rather than emit a possibly-
    /// wrong `"up"`/`"down"`.
    #[test]
    fn directional_bond_fails_closed_when_atom_map_order_is_swapped_by_sort() {
        let swapped = smarts::parse_smarts("[C:2]/[CH:1]").unwrap();
        let sig = mapped_bond_signature(&[QuerySlot {
            index: 0,
            source_smarts: String::new(),
            query: swapped,
        }]);
        let (q, trusted) = sig.get(&(1, 2)).expect("bond between maps 1 and 2");
        assert!(
            !trusted,
            "atom map 2 written before atom map 1 -- sort swapped the pair"
        );
        assert_eq!(
            describe_bond_order_for_hint(q, *trusted),
            "directional_unspecified"
        );

        let not_swapped = smarts::parse_smarts("[CH:1]/[C:2]").unwrap();
        let sig2 = mapped_bond_signature(&[QuerySlot {
            index: 0,
            source_smarts: String::new(),
            query: not_swapped,
        }]);
        let (q2, trusted2) = sig2.get(&(1, 2)).expect("bond between maps 1 and 2");
        assert!(
            *trusted2,
            "atom map 1 written before atom map 2 -- no swap, direction is trustworthy"
        );
        assert_eq!(describe_bond_order_for_hint(q2, *trusted2), "up");
    }

    #[test]
    fn recursive_smarts_sets_summary_incomplete() {
        let r = rule("recursive_probe", "[c:1][C:2]>>[c:1][Br].[C;$(C=O):2]");
        let template = parse_hint_template(&r).unwrap();
        let missing_slot = &template.lhs_slots[1];
        let features = extract_required_features(&missing_slot.query);
        assert!(
            !features.summary_complete,
            "a recursive $(...) condition must not be silently summarized as complete"
        );
    }
}
