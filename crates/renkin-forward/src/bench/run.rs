//! Benchmark execution.

use super::*;

/// Runs the full Phase 1 harness end to end: load + canonicalize + dedupe
/// the corpus, load exactly one rule set for `template_source`, predict and
/// score every reaction, then aggregate. Never panics on malformed corpus
/// content -- only a missing/unreadable corpus file, a missing/invalid
/// `--templates` file, an invalid `template_source` name, or (when `strict`)
/// one of the conditions named in [`run_benchmark`]'s `strict` parameter doc
/// is a hard error.
///
/// `strict`: when true, promotes every one of the following from a
/// counted-and-continued data-quality issue to a whole-run hard error:
/// malformed corpus JSON, wrong corpus schema version, an unparseable
/// reactant/product, empty reactants/accepted products, a conflicting
/// explicit `group_key` or reused `reaction_id`, a per-row prediction
/// failure, `proposal_status = capped_unknown`, or a missing
/// `binary_sha256` (incomplete reproducibility provenance). Template load/
/// manifest/provenance failure is already an unconditional hard error (see
/// [`load_rules_for_source_with_manifest`]) -- `strict` doesn't change that. Deliberately
/// does NOT fail on a legitimate proposal miss, ranking miss, stereo
/// mismatch, or a genuinely empty candidate pool -- those are real
/// benchmark outcomes, not data-quality problems. In non-strict mode (the
/// default), every one of these still lands in `corpus_stats`/
/// `corpus_warnings`/`diagnostics`/per-row fields -- nothing is ever
/// silently dropped regardless of `strict`.
/// Backward-compatible benchmark entry point. This supports `embedded` and
/// `file`; callers selecting `train-extracted` must use
/// [`run_benchmark_with_template_manifest`] so the required attestation can
/// be supplied.
pub fn run_benchmark(
    corpus_path: &str,
    template_source: TemplateSource,
    templates_path: Option<&str>,
    strict: bool,
) -> Result<BenchOutcome> {
    run_benchmark_with_template_manifest(corpus_path, template_source, templates_path, None, strict)
}

/// Runs the benchmark with an optional train-extracted template manifest.
pub fn run_benchmark_with_template_manifest(
    corpus_path: &str,
    template_source: TemplateSource,
    templates_path: Option<&str>,
    template_manifest_path: Option<&str>,
    strict: bool,
) -> Result<BenchOutcome> {
    let (reactions, invalid_attempts, corpus_stats, corpus_warnings) = load_corpus(corpus_path)?;
    let corpus_sha256 = sha256_hex_of_file(corpus_path)?;
    let (rules, rules_file_sha256) = load_rules_for_source_with_manifest(
        template_source,
        templates_path,
        template_manifest_path,
        &corpus_sha256,
    )?;

    let row_provenance = RowProvenance {
        renkin_forward_version: env!("CARGO_PKG_VERSION").to_string(),
        template_source: template_source.as_str().to_string(),
        rules_file_sha256: rules_file_sha256.clone(),
    };

    // Compiled once, outside the per-row timer: a rule set larger than
    // chematic's 2,048-entry shared cache would otherwise be recompiled on
    // every row. `elapsed_ms` therefore measures prediction, not rule loading.
    let prepared_rules = PreparedForwardRules::new(&rules);

    let mut rows: Vec<BenchRow> = Vec::with_capacity(reactions.len() + invalid_attempts.len());
    for reaction in &reactions {
        rows.push(compute_row(
            reaction,
            &rules,
            &prepared_rules,
            &row_provenance,
        )?);
    }
    for attempt in &invalid_attempts {
        rows.push(invalid_row(attempt, &row_provenance)?);
    }
    // Deterministic row order independent of the two loops above: by
    // source_line, so output never depends on internal push order.
    rows.sort_by_key(|r| r.source_line);

    let run_provenance = RunProvenance {
        renkin_forward_version: env!("CARGO_PKG_VERSION").to_string(),
        template_source: template_source.as_str().to_string(),
        rules_file_sha256,
        rules_content_sha256: rules_content_hash(&rules),
        rules_loaded: rules.len(),
        corpus_path: corpus_path.to_string(),
        corpus_sha256,
        train_max_bucket: TRAIN_MAX_BUCKET,
        val_max_bucket: VAL_MAX_BUCKET,
        split_protocol_version: SPLIT_PROTOCOL_VERSION,
        binary_sha256: binary_sha256(),
        cargo_lock_sha256: cargo_lock_sha256(),
        config_sha256: config_hash(template_source.as_str(), TRAIN_MAX_BUCKET, VAL_MAX_BUCKET),
        reproducibility_sha256: reproducibility_hash(&rows),
        reproducibility_excludes: REPRODUCIBILITY_EXCLUDES
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };

    let all_refs: Vec<&BenchRow> = rows.iter().collect();
    let overall = aggregate(&all_refs);

    let mut by_split: BTreeMap<String, BenchAggregate> = BTreeMap::new();
    for split in ["train", "val", "test"] {
        let split_rows: Vec<&BenchRow> = rows.iter().filter(|r| r.split == split).collect();
        by_split.insert(split.to_string(), aggregate(&split_rows));
    }

    let mut breakdowns: BTreeMap<String, Vec<BenchBreakdownBucket>> = BTreeMap::new();
    breakdowns.insert(
        "reaction_class".to_string(),
        breakdown_by(rows.iter(), |r| {
            // "<missing>" (not "unknown") -- a real corpus-supplied
            // reaction_class value of literally "unknown" must not collide
            // with "no reaction_class was given at all".
            r.reaction_class
                .clone()
                .unwrap_or_else(|| "<missing>".to_string())
        }),
    );
    breakdowns.insert(
        "num_reactants".to_string(),
        breakdown_by(rows.iter(), |r| r.num_reactants.to_string()),
    );
    breakdowns.insert(
        "accepted_product_arity".to_string(),
        breakdown_by(rows.iter(), product_arity_bucket),
    );
    breakdowns.insert(
        "stereochemistry_presence".to_string(),
        breakdown_by(rows.iter(), |r| {
            if r.has_stereochemistry {
                "present"
            } else {
                "absent"
            }
            .to_string()
        }),
    );
    breakdowns.insert(
        "template_source".to_string(),
        breakdown_by(rows.iter(), |r| r.provenance.template_source.clone()),
    );
    breakdowns.insert(
        "failure_reason".to_string(),
        breakdown_by(rows.iter(), |r| r.failure_reason.as_str().to_string()),
    );
    breakdowns.insert(
        "candidate_pool_size".to_string(),
        breakdown_by(
            rows.iter().filter(|r| !r.failure_reason.is_non_attempt()),
            |r| pool_size_bucket(r.candidate_count),
        ),
    );
    breakdowns.insert(
        "input_status".to_string(),
        breakdown_by(rows.iter(), |r| r.input_status.as_str().to_string()),
    );
    breakdowns.insert(
        "proposal_status".to_string(),
        breakdown_by(rows.iter(), |r| r.proposal_status.as_str().to_string()),
    );
    breakdowns.insert(
        "ranking_status".to_string(),
        breakdown_by(rows.iter(), |r| r.ranking_status.as_str().to_string()),
    );
    breakdowns.insert(
        "stereo_status".to_string(),
        breakdown_by(rows.iter(), |r| r.stereo_status.as_str().to_string()),
    );

    let diagnostics = diagnostic_counts(&rows, &corpus_warnings, &overall);

    if strict {
        let mut violations: Vec<String> = Vec::new();
        if corpus_stats.malformed_json > 0 {
            violations.push(format!(
                "{} corpus line(s) with malformed JSON",
                corpus_stats.malformed_json
            ));
        }
        if corpus_stats.wrong_schema_version > 0 {
            violations.push(format!(
                "{} corpus line(s) with the wrong schema_version",
                corpus_stats.wrong_schema_version
            ));
        }
        if corpus_stats.unparseable_smiles > 0 {
            violations.push(format!(
                "{} corpus line(s) with an unparseable reactant/product SMILES",
                corpus_stats.unparseable_smiles
            ));
        }
        if corpus_stats.empty_reactants_or_products > 0 {
            violations.push(format!(
                "{} corpus line(s) with empty reactants/accepted products",
                corpus_stats.empty_reactants_or_products
            ));
        }
        if corpus_stats.conflicting_group_keys > 0 {
            violations.push(format!(
                "{} reaction(s) with a conflicting explicit group_key",
                corpus_stats.conflicting_group_keys
            ));
        }
        if corpus_stats.conflicting_reaction_ids > 0 {
            violations.push(format!(
                "{} reaction(s) with a reused reaction_id for different chemistry",
                corpus_stats.conflicting_reaction_ids
            ));
        }
        let prediction_errors = rows
            .iter()
            .filter(|r| r.proposal_status == ProposalStatus::Error)
            .count();
        if prediction_errors > 0 {
            violations.push(format!(
                "{prediction_errors} row(s) where prediction itself failed"
            ));
        }
        let capped_unknown = rows
            .iter()
            .filter(|r| r.proposal_status == ProposalStatus::CappedUnknown)
            .count();
        if capped_unknown > 0 {
            violations.push(format!(
                "{capped_unknown} row(s) where the candidate cap left correctness unknown"
            ));
        }
        if run_provenance.binary_sha256.is_none() {
            violations.push(
                "binary_sha256 could not be computed (incomplete reproducibility provenance)"
                    .to_string(),
            );
        }
        if !violations.is_empty() {
            bail!(
                "--strict: benchmark run failed {} check(s):\n- {}",
                violations.len(),
                violations.join("\n- ")
            );
        }
    }

    let report = BenchReport {
        schema_version: FORWARD_BENCH_REPORT_SCHEMA_VERSION,
        provenance: run_provenance,
        corpus_stats,
        corpus_warnings,
        diagnostics,
        overall,
        by_split,
        breakdowns,
    };

    Ok(BenchOutcome { rows, report })
}
