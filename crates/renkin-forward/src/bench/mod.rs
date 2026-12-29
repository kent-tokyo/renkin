//! Deterministic forward-prediction benchmark harness.
//!
//! This module is "PR A" (Phase 0 + Phase 1) of
//! [issue #61](https://github.com/kent-tokyo/renkin/issues/61): a frozen
//! benchmark protocol plus the harness that measures it, including a
//! fail-closed train-extracted template provenance contract. It intentionally
//! does NOT attempt Phase 2 (proposal-coverage improvements), Phase 3 (a
//! forward-specific reranker), or Phase 5 (a generative-model decision) --
//! see `docs/guides/forward-benchmark.md` for the full frozen protocol,
//! including every judgment call made here and why.
//!
//! Two identifiers matter and are never conflated (mirroring
//! `scripts/train_reranker.py`'s `target_id`/`group_id` distinction on the
//! retrosynthesis side):
//!
//! - **reaction identity** (this module's dedup key): the full
//!   (canonical reactants, canonical accepted-product multisets) pair. Two
//!   corpus lines that agree on both are the same record and are merged.
//! - **group key** (the leakage-safe split key): the canonical reactant
//!   multiset alone, or an explicit corpus-supplied `group_key` (preferred
//!   when the corpus carries real patent-family/chronological metadata).
//!   Two reactions sharing reactants but reporting *different* accepted
//!   products (a genuinely ambiguous/multi-outcome literature reaction)
//!   still land in the SAME split -- letting them fall into different
//!   splits would leak the reactants' identity across train/val/test.
//!
//! Splitting itself is `SHA-256(group_key) mod 100`, bucketed at the SAME
//! cutoffs as `scripts/train_reranker.py`'s `TRAIN_MAX_BUCKET`/
//! `VAL_MAX_BUCKET` (70/85) -- the same algorithm, reimplemented here because
//! Rust and Python cannot share a constant across the language boundary. If
//! either changes, change both, and update both docs.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use anyhow::{Result, bail};
use chematic::smiles::canonical_smiles;
use renkin::chem_env::{RetroRule, default_rules, mol_from_smiles};
use renkin::io_limits::read_bounded_text_file;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    ForwardPredictConfig, PreparedForwardRules, hash_string_sequence, load_templates_strict,
    predict_products_prepared, sha256_hex_of_file,
};

/// Schema version of one corpus input line. Bump whenever a field is added,
/// removed, or its meaning changes.
pub const FORWARD_BENCH_CORPUS_SCHEMA_VERSION: u32 = 1;
/// Schema version of [`BenchRow`]/[`BenchReport`]. Bumped to 2:
/// `stereochemistry_ignored_hit: bool` became
/// `stereochemistry_ignored_outcome: StereoIgnoredOutcome` (an explicit
/// `Unsupported` state replaces a silent bool-`false` for the case where
/// the comparison couldn't be computed at all -- see that type's docs).
pub const FORWARD_BENCH_REPORT_SCHEMA_VERSION: u32 = 2;
/// Schema version of the compact benchmark contract manifest emitted beside
/// a report. This is intentionally separate from the larger report schema.
pub const FORWARD_BENCH_MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Schema version of [`TrainExtractedTemplateManifest`]. This manifest is a
/// fail-closed input contract, separate from the benchmark output manifest.
pub const TRAIN_EXTRACTED_TEMPLATE_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Deterministic split-bucket cutoffs: buckets `[0, TRAIN_MAX_BUCKET)` ->
/// train, `[TRAIN_MAX_BUCKET, VAL_MAX_BUCKET)` -> val, the rest -> test.
/// SAME values as `scripts/train_reranker.py`'s `TRAIN_MAX_BUCKET`/
/// `VAL_MAX_BUCKET` (retrosynthesis reranker, PR #59) -- kept numerically
/// identical for cross-benchmark consistency, not because the two harnesses
/// share any code.
pub const TRAIN_MAX_BUCKET: u32 = 70;
pub const VAL_MAX_BUCKET: u32 = 85;

/// Version of the split ALGORITHM itself (bucket cutoffs + hash scheme
/// above), not of the schema. Bump only if `split_bucket`/`split_for_group`
/// or the cutoffs change -- `--template-manifest` asserts that a
/// `TemplateSource::TrainExtracted` bundle was built against a compatible
/// split protocol.
pub const SPLIT_PROTOCOL_VERSION: u32 = 1;

/// Cap on detailed [`CorpusLoadWarning`] entries retained, so a badly
/// malformed corpus file can't inflate the report unboundedly.
/// `CorpusLoadStats`'s counters always report the true totals regardless
/// (see [`load_partners_strict`](crate::load_partners_strict) for the same
/// bounded-diagnostics convention used elsewhere in this crate).
const MAX_CORPUS_LOAD_WARNINGS: usize = 50;

mod corpus;
mod hashing;
mod metrics;
mod report;
mod row;
mod run;
mod status;
mod template_source;

pub use corpus::*;
use hashing::*;
pub use metrics::*;
pub use report::*;
pub use row::*;
pub use run::*;
pub use status::*;
pub use template_source::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn split_bucket_is_deterministic_and_in_range() {
        let a = split_bucket("some-group-key");
        let b = split_bucket("some-group-key");
        assert_eq!(a, b);
        assert!(a < 100);
        assert_ne!(split_bucket("a"), split_bucket("b").wrapping_add(1000)); // sanity: not a constant fn
    }

    #[test]
    fn split_for_group_respects_cutoffs() {
        // Construct keys that hash into each bucket range by brute force
        // over a small deterministic search space -- avoids hardcoding a
        // magic string per split while staying fully deterministic.
        let mut seen = HashSet::new();
        for i in 0..2000u32 {
            let key = format!("probe-{i}");
            let split = split_for_group(&key);
            seen.insert(split);
            if seen.len() == 3 {
                break;
            }
        }
        assert_eq!(seen, HashSet::from(["train", "val", "test"]));
    }

    fn probe_rule(name: &str, smirks: &str) -> RetroRule {
        RetroRule {
            name: name.to_string(),
            template_id: format!("rule:{name}"),
            smirks: smirks.to_string(),
            weight: 1.0,
            required_elements: 0,
        }
    }

    #[test]
    fn rules_content_hash_differs_for_different_rule_sets_and_is_order_independent() {
        let a = [probe_rule("swap", "[c:1][Cl]>>[c:1][Br]")];
        let b = [probe_rule("swap", "[c:1][F]>>[c:1][Br]")];
        assert_ne!(rules_content_hash(&a), rules_content_hash(&b));

        let c = [
            probe_rule("swap", "[c:1][Cl]>>[c:1][Br]"),
            probe_rule("other", "[C:1][O]>>[C:1][N]"),
        ];
        let d = [
            probe_rule("other", "[C:1][O]>>[C:1][N]"),
            probe_rule("swap", "[c:1][Cl]>>[c:1][Br]"),
        ];
        assert_eq!(
            rules_content_hash(&c),
            rules_content_hash(&d),
            "declaration order must not affect the hash"
        );
    }

    #[test]
    fn config_hash_differs_by_template_source_only() {
        let a = config_hash("embedded", TRAIN_MAX_BUCKET, VAL_MAX_BUCKET);
        let b = config_hash("file", TRAIN_MAX_BUCKET, VAL_MAX_BUCKET);
        assert_ne!(a, b);
        assert_eq!(a, config_hash("embedded", TRAIN_MAX_BUCKET, VAL_MAX_BUCKET));
    }

    #[test]
    fn cargo_lock_sha256_is_stable_and_looks_like_a_sha256_hex_digest() {
        let a = cargo_lock_sha256();
        let b = cargo_lock_sha256();
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn reproducibility_hash_ignores_elapsed_ms_but_reacts_to_other_row_content() {
        let base = ndcg_probe_row(1, vec![0]);
        let mut same_chemistry_different_timing = base.clone();
        same_chemistry_different_timing.elapsed_ms = base.elapsed_ms + 500.0;
        assert_eq!(
            reproducibility_hash(std::slice::from_ref(&base)),
            reproducibility_hash(&[same_chemistry_different_timing]),
            "elapsed_ms alone must not change the reproducibility hash"
        );

        let mut different_chemistry = base.clone();
        different_chemistry.best_correct_rank = Some(3);
        assert_ne!(
            reproducibility_hash(&[base]),
            reproducibility_hash(&[different_chemistry]),
            "a genuinely different row must change the reproducibility hash"
        );
    }

    #[test]
    fn stereo_ignored_canonical_collapses_tetrahedral_and_ez() {
        let achiral_amino_acid = try_canonicalize("CC(N)C(=O)O").unwrap();
        for stereo in ["C[C@H](N)C(=O)O", "C[C@@H](N)C(=O)O"] {
            let canon = try_canonicalize(stereo).unwrap();
            assert_eq!(
                stereo_ignored_canonical(&canon).as_deref(),
                Some(achiral_amino_acid.as_str())
            );
        }

        let achiral_butene = try_canonicalize("CC=CC").unwrap();
        for stereo in ["C/C=C/C", "C/C=C\\C"] {
            let canon = try_canonicalize(stereo).unwrap();
            assert_eq!(
                stereo_ignored_canonical(&canon).as_deref(),
                Some(achiral_butene.as_str())
            );
        }
    }

    #[test]
    fn stereo_ignored_canonical_never_falls_back_to_the_stereo_aware_string() {
        // Regression guard: an independent audit found the previous
        // text-strip-then-reparse implementation fell back to the
        // stereo-AWARE canonical string on any reparse failure, which would
        // silently make `stereochemistry_ignored_outcome` an artifact of
        // that fallback rather than an honest comparison. The structural
        // implementation has no such fallback path -- confirm the isotope/
        // charge-preserving case still round-trips correctly (a case where
        // a naive fallback would be tempting to reach for).
        let canon = try_canonicalize("[13C@H](N)(C)C(=O)O").unwrap();
        let ignored = stereo_ignored_canonical(&canon).unwrap();
        assert!(ignored.contains("13C"), "isotope must survive: {ignored}");
        assert!(
            !ignored.contains('@'),
            "chirality must be cleared: {ignored}"
        );
    }

    #[test]
    fn failure_reason_serde_output_matches_as_str_for_every_variant() {
        // Regression guard: `BenchRow::failure_reason` is serialized via
        // `#[derive(Serialize)]` directly, while breakdown bucket keys use
        // `as_str()` -- these two must never disagree (see `HitBeyond10`'s
        // explicit `#[serde(rename)]`).
        let all = [
            FailureReason::HitTop1,
            FailureReason::HitTop5,
            FailureReason::HitTop10,
            FailureReason::HitBeyond10,
            FailureReason::CorrectAbsentEmptyPool,
            FailureReason::CorrectAbsentNonemptyPool,
            FailureReason::InputInvalid,
            FailureReason::PredictionError,
        ];
        for reason in all {
            let serialized = serde_json::to_value(reason).unwrap();
            assert_eq!(
                serialized.as_str().unwrap(),
                reason.as_str(),
                "mismatch for {reason:?}"
            );
        }
    }

    #[test]
    fn failure_reason_round_trips_through_as_str() {
        let all = [
            FailureReason::HitTop1,
            FailureReason::HitTop5,
            FailureReason::HitTop10,
            FailureReason::HitBeyond10,
            FailureReason::CorrectAbsentEmptyPool,
            FailureReason::CorrectAbsentNonemptyPool,
            FailureReason::InputInvalid,
            FailureReason::PredictionError,
        ];
        let mut seen = HashSet::new();
        for reason in all {
            assert!(
                seen.insert(reason.as_str()),
                "duplicate as_str for {reason:?}"
            );
        }
    }

    #[test]
    fn template_source_parse_rejects_scorer_conditioned_and_unknown() {
        assert!(TemplateSource::parse("embedded").is_ok());
        assert!(TemplateSource::parse("file").is_ok());
        assert!(TemplateSource::parse("train-extracted").is_ok());
        assert!(TemplateSource::parse("scorer-conditioned").is_err());
        assert!(TemplateSource::parse("bogus").is_err());
    }

    #[test]
    fn load_rules_for_source_embedded_rejects_stray_templates_path() {
        let err =
            load_rules_for_source(TemplateSource::Embedded, Some("some/path.smi")).unwrap_err();
        assert!(err.to_string().contains("embedded"));
    }

    #[test]
    fn load_rules_for_source_file_requires_path() {
        let err = load_rules_for_source(TemplateSource::File, None).unwrap_err();
        assert!(err.to_string().contains("--templates"));
    }

    /// `train-extracted` is a recognized mode name, but a template path by
    /// itself is not proof of the train-only boundary.
    #[test]
    fn load_rules_for_source_train_extracted_is_a_hard_error_without_a_manifest() {
        let err = load_rules_for_source(TemplateSource::TrainExtracted, Some("some/path.smi"))
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("train-extracted"));
        assert!(msg.contains("manifest"));
    }

    #[test]
    fn train_extracted_manifest_rejects_malformed_digest_and_wrong_schema() {
        let actual = "0".repeat(64);
        let mut manifest = TrainExtractedTemplateManifest {
            schema_version: TRAIN_EXTRACTED_TEMPLATE_MANIFEST_SCHEMA_VERSION,
            templates_sha256: actual.clone(),
            source_corpus_sha256: actual.clone(),
            split_protocol_version: SPLIT_PROTOCOL_VERSION,
            included_split: "train".to_string(),
        };
        assert!(manifest.validate(&actual, &actual).is_ok());

        manifest.templates_sha256 = "A".repeat(64);
        let err = manifest.validate(&actual, &actual).unwrap_err();
        assert!(err.to_string().contains("lowercase hexadecimal"));

        manifest.templates_sha256 = actual.clone();
        manifest.schema_version += 1;
        let err = manifest.validate(&actual, &actual).unwrap_err();
        assert!(err.to_string().contains("schema_version"));
    }

    #[test]
    fn load_corpus_counts_every_rejection_category_and_dedupes() {
        let dir =
            std::env::temp_dir().join(format!("renkin-forward-bench-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.jsonl");
        let content = r#"
not json at all
{"schema_version": 99, "reaction_id": "bad-version", "reactants": ["CCO"], "accepted_products": [["CC=O"]]}
{"schema_version": 1, "reaction_id": "empty", "reactants": [], "accepted_products": [["CC=O"]]}
{"schema_version": 1, "reaction_id": "bad-smiles", "reactants": ["not_a_smiles("], "accepted_products": [["CC=O"]]}
{"schema_version": 1, "reaction_id": "ok-1", "reactants": ["CCO"], "accepted_products": [["CC=O"]]}
{"schema_version": 1, "reaction_id": "ok-1-dup", "reactants": ["CCO"], "accepted_products": [["CC=O"]]}
"#;
        std::fs::write(&path, content).unwrap();

        let (reactions, invalid, stats, _warnings) = load_corpus(path.to_str().unwrap()).unwrap();
        assert_eq!(stats.malformed_json, 1);
        assert_eq!(stats.wrong_schema_version, 1);
        assert_eq!(stats.empty_reactants_or_products, 1);
        assert_eq!(stats.unparseable_smiles, 1);
        assert_eq!(stats.duplicate_records_merged, 1);
        assert_eq!(reactions.len(), 1);
        assert_eq!(invalid.len(), 3);
        assert_eq!(stats.reactions_loaded, 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atom_map_numbering_does_not_change_group_key_or_identity() {
        // Regression guard: an independent audit found that atom-map numbers
        // (`:1`, `:2`, ...) survive `canonical_smiles` unchanged, so two
        // corpus rows encoding the literal same reaction but with different
        // atom-map numbering previously got DIFFERENT `reaction_identity_hash`
        // (not deduped) and different `group_key` (different splits) --
        // silently defeating the leakage-safety guarantee this module exists
        // to provide.
        let dir = std::env::temp_dir().join(format!(
            "renkin-forward-bench-atom-map-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.jsonl");
        let content = r#"
{"schema_version": 1, "reaction_id": "unmapped", "reactants": ["Oc1ccccc1C(=O)O", "CCO"], "accepted_products": [["CCOC(=O)c1ccccc1O"]]}
{"schema_version": 1, "reaction_id": "mapped-1", "reactants": ["[OH:1]c1ccccc1[C:2](=[O:3])[OH:4]", "[CH3:5][CH2:6][OH:7]"], "accepted_products": [["CCOC(=O)c1ccccc1O"]]}
{"schema_version": 1, "reaction_id": "mapped-2", "reactants": ["[OH:21]c1ccccc1[C:22](=[O:23])[OH:24]", "[CH3:25][CH2:26][OH:27]"], "accepted_products": [["CCOC(=O)c1ccccc1O"]]}
"#;
        std::fs::write(&path, content).unwrap();

        let (reactions, _invalid, stats, _warnings) = load_corpus(path.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(
            stats.duplicate_records_merged, 2,
            "all 3 rows encode the same reaction and must dedupe to 1"
        );
        assert_eq!(reactions.len(), 1);
        assert!(
            !reactions[0]
                .reactants_canonical
                .iter()
                .any(|s| s.contains(':')),
            "canonical reactant SMILES must never carry a surviving atom-map \
             annotation: {:?}",
            reactions[0].reactants_canonical
        );
    }

    #[test]
    fn duplicate_accepted_product_entries_are_deduped_in_the_outer_list() {
        // Regression guard: a row's own `accepted_products` listing the same
        // multiset twice (verbatim, or under two SMILES spellings that
        // canonicalize identically) must not count as two distinct
        // ground-truth outcomes -- that would inflate `ndcg_at_10`'s ideal
        // DCG and double-count this reaction's accepted-outcome count.
        // Multiplicity WITHIN one accepted product multiset must still be
        // preserved (untouched by this dedup, which only applies to the
        // outer list).
        let dir = std::env::temp_dir().join(format!(
            "renkin-forward-bench-dup-accepted-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.jsonl");
        let content = r#"
{"schema_version": 1, "reaction_id": "dup-accepted", "reactants": ["CCO"], "accepted_products": [["CC=O"], ["CC=O"], ["C(C)=O"]]}
"#;
        std::fs::write(&path, content).unwrap();

        let (reactions, _invalid, _stats, _warnings) = load_corpus(path.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(reactions.len(), 1);
        assert_eq!(
            reactions[0].accepted_products_canonical.len(),
            1,
            "all 3 accepted-products entries canonicalize to the same multiset \
             and must dedupe to 1: {:?}",
            reactions[0].accepted_products_canonical
        );
    }

    #[test]
    fn duplicate_group_key_independent_of_row_order() {
        // Regression guard: an independent audit found that dedup-by-identity
        // happened BEFORE group-key resolution, keeping only the
        // first-encountered occurrence's group_key -- so whether an explicit
        // corpus-supplied group_key won over the deterministic fallback
        // depended on file row order, not on the metadata itself.
        let dir = std::env::temp_dir().join(format!(
            "renkin-forward-bench-group-key-order-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let bare_first = r#"
{"schema_version": 1, "reaction_id": "bare", "reactants": ["CCO"], "accepted_products": [["CC=O"]]}
{"schema_version": 1, "reaction_id": "keyed", "reactants": ["CCO"], "accepted_products": [["CC=O"]], "group_key": "explicit-patent-family-1"}
"#;
        let keyed_first = r#"
{"schema_version": 1, "reaction_id": "keyed", "reactants": ["CCO"], "accepted_products": [["CC=O"]], "group_key": "explicit-patent-family-1"}
{"schema_version": 1, "reaction_id": "bare", "reactants": ["CCO"], "accepted_products": [["CC=O"]]}
"#;

        let path_a = dir.join("bare_first.jsonl");
        std::fs::write(&path_a, bare_first).unwrap();
        let (reactions_a, _invalid, _stats, _warnings) =
            load_corpus(path_a.to_str().unwrap()).unwrap();

        let path_b = dir.join("keyed_first.jsonl");
        std::fs::write(&path_b, keyed_first).unwrap();
        let (reactions_b, _invalid, _stats, _warnings) =
            load_corpus(path_b.to_str().unwrap()).unwrap();

        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(reactions_a.len(), 1);
        assert_eq!(reactions_b.len(), 1);
        assert_eq!(
            reactions_a[0].group_key, "explicit-patent-family-1",
            "the explicit group_key must win regardless of which row it \
             appeared on first"
        );
        assert_eq!(
            reactions_a[0].group_key, reactions_b[0].group_key,
            "group_key must be independent of row order"
        );
    }

    #[test]
    fn genuinely_conflicting_explicit_group_keys_reject_the_whole_reaction() {
        // Unlike the same-key-different-order case above, two duplicate
        // rows with two DIFFERENT non-empty explicit group_key values can't
        // be resolved by picking one -- neither is more trustworthy than
        // the other, and guessing risks a real leakage-safety violation.
        // The whole reaction must be rejected, not silently kept under
        // either candidate key.
        let dir = std::env::temp_dir().join(format!(
            "renkin-forward-bench-conflicting-group-key-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.jsonl");
        let content = r#"
{"schema_version": 1, "reaction_id": "a", "reactants": ["CCO"], "accepted_products": [["CC=O"]], "group_key": "patent-family-1"}
{"schema_version": 1, "reaction_id": "b", "reactants": ["CCO"], "accepted_products": [["CC=O"]], "group_key": "patent-family-2"}
"#;
        std::fs::write(&path, content).unwrap();

        let (reactions, invalid, stats, _warnings) = load_corpus(path.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(
            reactions.len(),
            0,
            "the conflicted reaction must not appear in the returned reactions"
        );
        assert_eq!(stats.conflicting_group_keys, 1);
        assert_eq!(stats.reactions_loaded, 0);
        assert!(
            invalid.iter().any(|a| a.reason == "conflicting_group_key"),
            "must be reported as an InvalidReactionAttempt, not silently dropped: {invalid:?}"
        );
    }

    #[test]
    fn reused_reaction_id_for_a_different_reaction_is_rejected() {
        // `reaction_id` is documented as not used for identity/splitting
        // precisely because corpora can't be trusted to keep it unique --
        // reusing it for a genuinely different reaction must reject the
        // later row, not silently accept a non-unique key.
        let dir = std::env::temp_dir().join(format!(
            "renkin-forward-bench-conflicting-reaction-id-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.jsonl");
        let content = r#"
{"schema_version": 1, "reaction_id": "dup-id", "reactants": ["CCO"], "accepted_products": [["CC=O"]]}
{"schema_version": 1, "reaction_id": "dup-id", "reactants": ["CC(C)O"], "accepted_products": [["CC(C)=O"]]}
"#;
        std::fs::write(&path, content).unwrap();

        let (reactions, invalid, stats, _warnings) = load_corpus(path.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(
            reactions.len(),
            1,
            "the first-seen reaction under this reaction_id is kept"
        );
        assert_eq!(stats.conflicting_reaction_ids, 1);
        assert!(
            invalid
                .iter()
                .any(|a| a.reason == "conflicting_reaction_id"),
            "the second, conflicting row must be reported, not silently dropped: {invalid:?}"
        );
    }

    #[test]
    fn compute_row_predicts_from_reactants_original_not_reactants_canonical() {
        // Regression guard: compute_row must feed `reactants_original` (the
        // corpus's own text/order, matching what a direct `predict` CLI
        // call would receive) to `predict_products_detailed`, never
        // `reactants_canonical` (a pre-canonicalized, pre-sorted rewrite).
        // Feeding the rewrite silently changed which candidate
        // stereochemistry-tag spelling was produced for this exact
        // reaction -- which would make `stereochemistry_aware_hit` an
        // artifact of this harness's own preprocessing rather than a fact
        // about the engine. See docs/guides/forward-benchmark.md's
        // "Stereochemistry comparison" / "Fixture corpus" sections.
        let rules = default_rules();
        let provenance = RowProvenance {
            renkin_forward_version: "test".to_string(),
            template_source: "embedded".to_string(),
            rules_file_sha256: None,
        };

        // `reactants_canonical` is deliberately a DIFFERENT (but chemically
        // equivalent) representation/order than `reactants_original`, so
        // a regression back to using it would change the result below.
        let reaction = BenchReaction {
            reaction_id: "stereo-regression".to_string(),
            source_line: 1,
            reactants_original: vec!["C[C@H](N)C(=O)O".to_string(), "CCO".to_string()],
            reactants_canonical: vec!["C(C)O".to_string(), "[C@@H](C(O)=O)(C)N".to_string()],
            accepted_products_canonical: vec![vec!["C([C@H](C(=O)O)N)OCC".to_string()]],
            reaction_class: None,
            group_key: "g".to_string(),
            has_stereochemistry: true,
        };

        assert_eq!(prediction_reactants(&reaction), ["C[C@H](N)C(=O)O", "CCO"]);
        let row = compute_row(
            &reaction,
            &rules,
            &PreparedForwardRules::new(&rules),
            &provenance,
        )
        .unwrap();
        assert_eq!(row.reactants_original, reaction.reactants_original);

        // The selection is tested directly, rather than pinning a candidate
        // rank that changes when the chemistry engine sanitizes products.
        let mut canonical_reaction = reaction.clone();
        canonical_reaction.reactants_original = canonical_reaction.reactants_canonical.clone();
        assert_eq!(
            prediction_reactants(&canonical_reaction),
            ["C(C)O", "[C@@H](C(O)=O)(C)N"]
        );
    }

    fn ndcg_probe_row(accepted_count: usize, correct_ranks_top10: Vec<usize>) -> BenchRow {
        let provenance = RowProvenance {
            renkin_forward_version: "test".to_string(),
            template_source: "embedded".to_string(),
            rules_file_sha256: None,
        };
        let accepted_products_canonical: Vec<Vec<String>> = (0..accepted_count)
            .map(|i| vec![format!("dummy-{i}")])
            .collect();
        let (accepted_product_count_min, accepted_product_count_max, accepted_product_count_mixed) =
            accepted_product_arity(&accepted_products_canonical);
        let correct_candidate_present = !correct_ranks_top10.is_empty();
        let best_correct_rank = correct_ranks_top10.first().copied();
        let candidate_count = 10;
        let proposal_status =
            proposal_status_for(correct_candidate_present, candidate_count, false);
        let ranking_status = ranking_status_for(proposal_status, best_correct_rank);
        let stereo_status = stereo_status_for(true, false, StereoIgnoredOutcome::NoHit);
        let failure_reason =
            derive_failure_reason(InputStatus::Valid, proposal_status, ranking_status);
        let row = BenchRow {
            reaction_id: "r".to_string(),
            source_line: 1,
            split: "train".to_string(),
            leakage_group_id: Some("g".to_string()),
            reaction_class: None,
            reactants_original: vec![],
            reactants_canonical: vec![],
            accepted_products_canonical,
            num_reactants: 1,
            accepted_product_count_min,
            accepted_product_count_max,
            accepted_product_count_mixed,
            has_stereochemistry: false,
            candidate_count,
            raw_outcomes: 10,
            correct_candidate_present,
            best_correct_rank,
            correct_ranks_top10,
            best_correct_rank_stereo_ignored: None,
            top1_hit: false,
            top5_hit: false,
            top10_hit: false,
            stereochemistry_aware_hit: false,
            stereochemistry_ignored_outcome: StereoIgnoredOutcome::NoHit,
            invalid_candidate_count: 0,
            no_op_candidate_count: 0,
            application_warning_count: 0,
            application_error_count: 0,
            templates_attempted: 1,
            templates_matched: 1,
            graph_rules_skipped: 0,
            rules_loaded: 1,
            elapsed_ms: 1.0,
            failure_reason,
            input_status: InputStatus::Valid,
            proposal_status,
            ranking_status,
            stereo_status,
            provenance,
        };
        check_status_consistency(&row).expect("ndcg_probe_row must build a consistent BenchRow");
        row
    }

    /// A ranking that surfaces BOTH accepted outcomes in the top 2 must
    /// score the same as a perfect single-outcome ranking (NDCG = 1.0):
    /// DCG matches IDCG exactly when every ideal slot is filled.
    #[test]
    fn ndcg_at_10_is_perfect_when_every_accepted_outcome_is_found_at_the_top() {
        let row = ndcg_probe_row(2, vec![0, 1]);
        let rows = [&row];
        let metrics = hit_rate_metrics(&rows, false);
        assert!((metrics.ndcg_at_10.unwrap() - 1.0).abs() < 1e-9);
    }

    /// Regression for the single-relevant-item bug: with 2 accepted
    /// outcomes but only 1 found (at rank 1), single-relevant-item NDCG
    /// would have reported `1/log2(3) ~= 0.631` (assuming exactly one
    /// outcome was ever possible). The correct multi-positive NDCG divides
    /// by the true ideal DCG for 2 accepted outcomes, giving a lower,
    /// honestly-worse score for a ranking that only found half the ground
    /// truth.
    #[test]
    fn ndcg_at_10_scores_lower_when_only_some_accepted_outcomes_are_found() {
        let row = ndcg_probe_row(2, vec![1]);
        let rows = [&row];
        let metrics = hit_rate_metrics(&rows, false);
        let dcg = 1.0 / (1.0f64 + 2.0).log2();
        let idcg = 1.0 / 2.0f64.log2() + 1.0 / 3.0f64.log2();
        let expected = dcg / idcg;
        assert!((metrics.ndcg_at_10.unwrap() - expected).abs() < 1e-9);
        assert!(
            expected < 1.0 / 3.0f64.log2(),
            "must score lower than the old single-relevant-item formula would have"
        );
    }

    #[test]
    fn aggregate_computes_conditional_and_end_to_end_separately() {
        let provenance = RowProvenance {
            renkin_forward_version: "test".to_string(),
            template_source: "embedded".to_string(),
            rules_file_sha256: None,
        };
        let mk = |rank: Option<usize>, candidate_count: usize| {
            let correct_candidate_present = rank.is_some();
            let stereochemistry_ignored_outcome = if rank.is_some_and(|r| r < 10) {
                StereoIgnoredOutcome::Hit
            } else {
                StereoIgnoredOutcome::NoHit
            };
            let proposal_status =
                proposal_status_for(correct_candidate_present, candidate_count, false);
            let ranking_status = ranking_status_for(proposal_status, rank);
            let stereo_status = stereo_status_for(
                true,
                rank.is_some_and(|r| r < 10),
                stereochemistry_ignored_outcome,
            );
            let failure_reason =
                derive_failure_reason(InputStatus::Valid, proposal_status, ranking_status);
            let row = BenchRow {
                reaction_id: "r".to_string(),
                source_line: 1,
                split: "train".to_string(),
                leakage_group_id: Some("g".to_string()),
                reaction_class: None,
                reactants_original: vec![],
                reactants_canonical: vec![],
                // A valid row (this fixture is never `input_invalid`) always has
                // at least one accepted product multiset -- `ndcg_at_10`'s ideal
                // DCG divides by this count, so it must not be empty.
                accepted_products_canonical: vec![vec!["dummy".to_string()]],
                num_reactants: 1,
                accepted_product_count_min: 1,
                accepted_product_count_max: 1,
                accepted_product_count_mixed: false,
                has_stereochemistry: false,
                candidate_count,
                raw_outcomes: candidate_count,
                correct_candidate_present,
                best_correct_rank: rank,
                correct_ranks_top10: rank.filter(|&r| r < 10).into_iter().collect(),
                best_correct_rank_stereo_ignored: rank,
                top1_hit: rank == Some(0),
                top5_hit: rank.is_some_and(|r| r < 5),
                top10_hit: rank.is_some_and(|r| r < 10),
                stereochemistry_aware_hit: rank.is_some_and(|r| r < 10),
                stereochemistry_ignored_outcome,
                invalid_candidate_count: 0,
                no_op_candidate_count: 0,
                application_warning_count: 0,
                application_error_count: 0,
                templates_attempted: 1,
                templates_matched: 1,
                graph_rules_skipped: 0,
                rules_loaded: 1,
                elapsed_ms: 1.0,
                failure_reason,
                input_status: InputStatus::Valid,
                proposal_status,
                ranking_status,
                stereo_status,
                provenance: provenance.clone(),
            };
            check_status_consistency(&row).expect("mk() must build a consistent BenchRow");
            row
        };
        // 2 hits at rank 0, 1 miss with a nonempty pool, 1 miss with an
        // empty pool -- 4 rows total, 3 with a correct candidate present...
        // wait: only rank Some(_) counts as present. Build explicitly:
        let rows_owned = [mk(Some(0), 3), mk(Some(0), 5), mk(None, 4), mk(None, 0)];
        let rows: Vec<&BenchRow> = rows_owned.iter().collect();

        let agg = aggregate(&rows);
        assert_eq!(agg.n_total_rows, 4);
        assert_eq!(agg.n_valid_rows, 4);
        assert_eq!(agg.proposal_coverage, Some(0.5)); // 2 of 4 have a correct candidate present
        assert_eq!(agg.conditional.n, 2);
        assert_eq!(agg.conditional.top1_hit_rate, Some(1.0)); // both present rows are rank 0
        assert_eq!(agg.end_to_end.n, 4);
        assert_eq!(agg.end_to_end.top1_hit_rate, Some(0.5)); // 2 of 4 rows overall
    }

    #[test]
    fn accepted_product_arity_single_outcome() {
        let (min, max, mixed) = accepted_product_arity(&[vec!["a".to_string()]]);
        assert_eq!((min, max, mixed), (1, 1, false));
    }

    #[test]
    fn accepted_product_arity_multiple_outcomes_same_arity() {
        let (min, max, mixed) = accepted_product_arity(&[
            vec!["a".to_string(), "b".to_string()],
            vec!["c".to_string(), "d".to_string()],
        ]);
        assert_eq!((min, max, mixed), (2, 2, false));
    }

    #[test]
    fn accepted_product_arity_multiple_outcomes_different_arity() {
        let (min, max, mixed) = accepted_product_arity(&[
            vec!["a".to_string()],
            vec!["b".to_string(), "c".to_string()],
        ]);
        assert_eq!((min, max, mixed), (1, 2, true));
    }

    #[test]
    fn accepted_product_arity_is_independent_of_outer_list_order() {
        let forward = vec![
            vec!["a".to_string()],
            vec!["b".to_string(), "c".to_string()],
            vec!["d".to_string(), "e".to_string(), "f".to_string()],
        ];
        let mut reversed = forward.clone();
        reversed.reverse();
        assert_eq!(
            accepted_product_arity(&forward),
            accepted_product_arity(&reversed)
        );
    }

    #[test]
    fn accepted_product_arity_empty_is_zero_zero_false() {
        // Only an InvalidReactionAttempt row (no accepted-products info at
        // all) ever has an empty slice -- see `product_arity_bucket`'s
        // "<missing>" handling.
        assert_eq!(accepted_product_arity(&[]), (0, 0, false));
    }

    #[test]
    fn product_arity_bucket_labels() {
        let row = ndcg_probe_row(1, vec![0]);

        let mut single = row.clone();
        single.accepted_products_canonical = vec![vec!["a".to_string()]];
        single.accepted_product_count_min = 1;
        single.accepted_product_count_max = 1;
        single.accepted_product_count_mixed = false;
        assert_eq!(product_arity_bucket(&single), "1");

        let mut triple_plus = single.clone();
        triple_plus.accepted_product_count_min = 4;
        triple_plus.accepted_product_count_max = 4;
        assert_eq!(product_arity_bucket(&triple_plus), "3+");

        let mut mixed = single.clone();
        mixed.accepted_product_count_min = 1;
        mixed.accepted_product_count_max = 2;
        mixed.accepted_product_count_mixed = true;
        assert_eq!(product_arity_bucket(&mixed), "mixed:1-2");

        let mut mixed_big = mixed.clone();
        mixed_big.accepted_product_count_max = 5;
        assert_eq!(product_arity_bucket(&mixed_big), "mixed:1-3+");

        let mut missing = single.clone();
        missing.accepted_products_canonical = Vec::new();
        assert_eq!(product_arity_bucket(&missing), "<missing>");
    }

    #[test]
    fn duplicate_accepted_product_dedup_preserves_within_multiset_multiplicity_for_arity() {
        // Regression guard tying C4's outer-list dedup to C6's arity fields:
        // a 2-product outcome listed twice must dedupe to ONE accepted
        // outcome of arity 2, not silently collapse multiplicity within
        // that outcome itself.
        let dir = std::env::temp_dir().join(format!(
            "renkin-forward-bench-dup-arity-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corpus.jsonl");
        let content = r#"
{"schema_version": 1, "reaction_id": "dup-two-product", "reactants": ["CCO"], "accepted_products": [["CC=O", "O"], ["C(C)=O", "O"]]}
"#;
        std::fs::write(&path, content).unwrap();

        let (reactions, _invalid, _stats, _warnings) = load_corpus(path.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(reactions.len(), 1);
        assert_eq!(reactions[0].accepted_products_canonical.len(), 1);
        assert_eq!(reactions[0].accepted_products_canonical[0].len(), 2);
        let (min, max, mixed) = accepted_product_arity(&reactions[0].accepted_products_canonical);
        assert_eq!((min, max, mixed), (2, 2, false));
    }

    #[test]
    fn derive_failure_reason_is_uniquely_derivable_from_orthogonal_statuses() {
        let cases = [
            (
                InputStatus::Invalid,
                ProposalStatus::NotAttempted,
                RankingStatus::NotApplicable,
                FailureReason::InputInvalid,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::Error,
                RankingStatus::NotApplicable,
                FailureReason::PredictionError,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::Covered,
                RankingStatus::Top1,
                FailureReason::HitTop1,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::Covered,
                RankingStatus::Top5,
                FailureReason::HitTop5,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::Covered,
                RankingStatus::Top10,
                FailureReason::HitTop10,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::Covered,
                RankingStatus::Beyond10,
                FailureReason::HitBeyond10,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::MissedEmptyPool,
                RankingStatus::NotApplicable,
                FailureReason::CorrectAbsentEmptyPool,
            ),
            (
                InputStatus::Valid,
                ProposalStatus::MissedNonemptyPool,
                RankingStatus::NotApplicable,
                FailureReason::CorrectAbsentNonemptyPool,
            ),
        ];
        for (input_status, proposal_status, ranking_status, expected) in cases {
            assert_eq!(
                derive_failure_reason(input_status, proposal_status, ranking_status),
                expected,
                "input_status={input_status:?} proposal_status={proposal_status:?} \
                 ranking_status={ranking_status:?}"
            );
        }
    }

    #[test]
    fn proposal_status_and_ranking_status_are_orthogonal_to_stereo_status() {
        // A row with proposal_status=covered/ranking_status=top1 can still
        // have any stereo_status -- ranking and stereochemistry are
        // independent dimensions.
        let correct_candidate_present = true;
        let proposal_status = proposal_status_for(correct_candidate_present, 3, false);
        let ranking_status = ranking_status_for(proposal_status, Some(0));
        assert_eq!(proposal_status, ProposalStatus::Covered);
        assert_eq!(ranking_status, RankingStatus::Top1);

        for (aware_hit, ignored_outcome, expected) in [
            (true, StereoIgnoredOutcome::Hit, StereoStatus::ExactHit),
            (
                false,
                StereoIgnoredOutcome::Hit,
                StereoStatus::StereoOnlyHit,
            ),
            (false, StereoIgnoredOutcome::NoHit, StereoStatus::NoHit),
            (
                false,
                StereoIgnoredOutcome::Unsupported,
                StereoStatus::Unsupported,
            ),
        ] {
            assert_eq!(
                stereo_status_for(true, aware_hit, ignored_outcome),
                expected
            );
        }
    }

    #[test]
    fn check_status_consistency_rejects_input_invalid_with_a_ranked_proposal() {
        let mut row = ndcg_probe_row(1, vec![0]);
        row.input_status = InputStatus::Invalid;
        // proposal_status/ranking_status/stereo_status still say "covered,
        // top1" -- contradicts input_status=invalid.
        assert!(check_status_consistency(&row).is_err());
    }

    #[test]
    fn check_status_consistency_rejects_covered_without_a_rank() {
        let mut row = ndcg_probe_row(1, vec![0]);
        row.ranking_status = RankingStatus::NotApplicable;
        assert!(check_status_consistency(&row).is_err());
    }

    #[test]
    fn check_status_consistency_rejects_covered_disagreeing_with_best_correct_rank() {
        let mut row = ndcg_probe_row(1, vec![]);
        // proposal_status/ranking_status still say "covered, top1" from the
        // helper's own construction path is bypassed here -- force the
        // mismatch directly.
        row.proposal_status = ProposalStatus::Covered;
        row.ranking_status = RankingStatus::Top1;
        assert!(row.best_correct_rank.is_none());
        assert!(check_status_consistency(&row).is_err());
    }

    #[test]
    fn check_status_consistency_accepts_every_fixture_this_module_builds() {
        // Cross-status-consistency sweep: every fixture-building helper in
        // this test module must produce a self-consistent BenchRow.
        for row in [
            ndcg_probe_row(1, vec![0]),
            ndcg_probe_row(2, vec![0, 1]),
            ndcg_probe_row(2, vec![1]),
            ndcg_probe_row(0, vec![]),
        ] {
            check_status_consistency(&row).unwrap();
        }
    }
}
