//! One benchmark row per reaction.

use super::*;

/// Per-row provenance -- deliberately duplicated onto every row (not just
/// the report header) so a single row, taken out of context, still fully
/// describes what produced it. Exact chematic-version/rule-set provenance
/// beyond this is carried by the committed `Cargo.lock` (`renkin_forward_version`
/// pins the whole dependency tree transitively) plus `rules_file_sha256`.
#[derive(Debug, Clone, Serialize)]
pub struct RowProvenance {
    pub renkin_forward_version: String,
    pub template_source: String,
    pub rules_file_sha256: Option<String>,
}

/// One benchmark output row -- one per reaction, including reactions whose
/// input was invalid (see [`FailureReason::InputInvalid`]). See
/// `docs/guides/forward-benchmark.md` for the full field-by-field contract.
#[derive(Debug, Clone, Serialize)]
pub struct BenchRow {
    pub reaction_id: String,
    /// 1-based physical line number in the corpus file.
    pub source_line: usize,
    pub split: String,
    /// The group key `split` was derived from (see [`split_for_group`]) --
    /// `None` only for [`InvalidReactionAttempt`] rows, where no group key
    /// could ever be computed (see `split`'s own `"unknown"` sentinel).
    /// Carried onto every row (not just used internally to compute `split`)
    /// so the leakage-safety guarantee is auditable from `rows.jsonl` alone,
    /// without cross-referencing the raw corpus file.
    pub leakage_group_id: Option<String>,
    pub reaction_class: Option<String>,
    /// The corpus's own reactant text/order -- what was actually passed to
    /// `predict_products_detailed` (see [`BenchReaction::reactants_original`]).
    pub reactants_original: Vec<String>,
    pub reactants_canonical: Vec<String>,
    pub accepted_products_canonical: Vec<Vec<String>>,
    pub num_reactants: usize,
    /// Smallest accepted-product count across every entry in
    /// `accepted_products_canonical` -- see [`accepted_product_arity`].
    pub accepted_product_count_min: usize,
    /// Largest accepted-product count across every entry in
    /// `accepted_products_canonical`.
    pub accepted_product_count_max: usize,
    /// `accepted_product_count_min != accepted_product_count_max` -- true
    /// when this reaction's accepted outcomes don't all have the same
    /// product count (e.g. a 1-product outcome and a 2-product outcome both
    /// accepted). Independent of `accepted_products_canonical`'s outer-list
    /// order (min/max don't care about order) and independent of the C4
    /// outer-list dedup already applied when this reaction was loaded.
    pub accepted_product_count_mixed: bool,
    pub has_stereochemistry: bool,
    pub candidate_count: usize,
    /// Total raw `run_reactants` outcomes attempted for this reaction
    /// (before validity/no-op filtering or merging) -- the denominator
    /// `invalid_product_rate`/`no_op_rate` are computed against.
    pub raw_outcomes: usize,
    pub correct_candidate_present: bool,
    pub best_correct_rank: Option<usize>,
    /// Every rank (0-based, ascending, `< 10`) whose candidate matches ANY
    /// entry in `accepted_products_canonical` -- not just the best one.
    /// `accepted_products_canonical` allows more than one correct outcome
    /// (e.g. competing literature reports), so a ranking that surfaces two
    /// of three accepted outcomes in the top 10 deserves more NDCG@10
    /// credit than one that surfaces only one; `best_correct_rank` alone
    /// can't express that. Used only for `ndcg_at_10`'s multi-positive
    /// binary-relevance computation -- `best_correct_rank`/`top1_hit`/
    /// `top5_hit`/`top10_hit`/mean/median rank are unaffected and still
    /// derived from the single best rank.
    pub correct_ranks_top10: Vec<usize>,
    /// Best rank under the stereochemistry-ignored comparison (see
    /// [`stereo_ignored_canonical`]) -- always `<= best_correct_rank` when
    /// both are present, since the ignored comparison is strictly looser.
    pub best_correct_rank_stereo_ignored: Option<usize>,
    pub top1_hit: bool,
    pub top5_hit: bool,
    pub top10_hit: bool,
    /// `best_correct_rank < 10` under the exact (stereochemistry-aware)
    /// comparison -- identical to `top10_hit`, reported under its own name
    /// so it sits directly next to `stereochemistry_ignored_outcome` for a
    /// same-row before/after comparison.
    pub stereochemistry_aware_hit: bool,
    /// `Hit` while `stereochemistry_aware_hit` is `false` is the diagnostic
    /// signal for "constitution right, stereochemistry wrong". See
    /// [`StereoIgnoredOutcome`] for why this isn't a plain `bool`.
    pub stereochemistry_ignored_outcome: StereoIgnoredOutcome,
    pub invalid_candidate_count: usize,
    pub no_op_candidate_count: usize,
    pub application_warning_count: usize,
    pub application_error_count: usize,
    pub templates_attempted: usize,
    /// From the underlying `ForwardStats` -- templates that had at least one
    /// slot match against a reactant (a subset of `templates_attempted`).
    pub templates_matched: usize,
    /// From the underlying `ForwardStats` -- graph-based rules (empty
    /// `smirks`) skipped, never counted as a parse failure.
    pub graph_rules_skipped: usize,
    pub rules_loaded: usize,
    /// Wall-clock time for the one `predict_products_detailed` call this row
    /// required. NOT part of this harness's determinism guarantee -- see
    /// `docs/guides/forward-benchmark.md`'s determinism section for exactly
    /// which fields (this one, plus every `latency_ms` aggregate block) are
    /// expected to vary between otherwise-identical runs.
    pub elapsed_ms: f64,
    pub failure_reason: FailureReason,
    /// Whether this row's input canonicalized at all -- see [`InputStatus`].
    pub input_status: InputStatus,
    /// Whether a correct candidate was present in the pool -- see
    /// [`ProposalStatus`]. Orthogonal to `ranking_status`.
    pub proposal_status: ProposalStatus,
    /// Where the best correct candidate ranked -- see [`RankingStatus`].
    /// `NotApplicable` iff `proposal_status != Covered`.
    pub ranking_status: RankingStatus,
    /// Stereochemistry comparison outcome -- see [`StereoStatus`].
    /// `NotApplicable` iff prediction was never attempted.
    pub stereo_status: StereoStatus,
    pub provenance: RowProvenance,
}

pub(super) fn invalid_row(
    attempt: &InvalidReactionAttempt,
    provenance: &RowProvenance,
) -> Result<BenchRow> {
    let row = BenchRow {
        reaction_id: attempt.reaction_id.clone(),
        source_line: attempt.source_line,
        // A group key (and therefore a split) cannot be computed reliably
        // once the reactants themselves failed to canonicalize -- "unknown"
        // is excluded from every split-based aggregate (see `aggregate`).
        split: "unknown".to_string(),
        leakage_group_id: None,
        reaction_class: None,
        reactants_original: Vec::new(),
        reactants_canonical: Vec::new(),
        accepted_products_canonical: Vec::new(),
        num_reactants: 0,
        accepted_product_count_min: 0,
        accepted_product_count_max: 0,
        accepted_product_count_mixed: false,
        has_stereochemistry: false,
        candidate_count: 0,
        raw_outcomes: 0,
        correct_candidate_present: false,
        best_correct_rank: None,
        correct_ranks_top10: Vec::new(),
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
        templates_attempted: 0,
        templates_matched: 0,
        graph_rules_skipped: 0,
        rules_loaded: 0,
        elapsed_ms: 0.0,
        failure_reason: FailureReason::InputInvalid,
        input_status: InputStatus::Invalid,
        proposal_status: ProposalStatus::NotAttempted,
        ranking_status: RankingStatus::NotApplicable,
        stereo_status: StereoStatus::NotApplicable,
        provenance: provenance.clone(),
    };
    check_status_consistency(&row)?;
    Ok(row)
}

/// Record a prediction-engine failure as an explicit non-attempt. This must
/// not be represented as an empty candidate pool: the latter is a measured
/// chemistry result, whereas this state means the harness could not obtain a
/// result at all and must be excluded from pool, latency, and accuracy
/// aggregates.
pub(super) fn prediction_error_row(
    reaction: &BenchReaction,
    provenance: &RowProvenance,
    elapsed_ms: f64,
    rules_loaded: usize,
) -> Result<BenchRow> {
    let (accepted_product_count_min, accepted_product_count_max, accepted_product_count_mixed) =
        accepted_product_arity(&reaction.accepted_products_canonical);
    let row = BenchRow {
        reaction_id: reaction.reaction_id.clone(),
        source_line: reaction.source_line,
        split: split_for_group(&reaction.group_key).to_string(),
        leakage_group_id: Some(reaction.group_key.clone()),
        reaction_class: reaction.reaction_class.clone(),
        reactants_original: reaction.reactants_original.clone(),
        reactants_canonical: reaction.reactants_canonical.clone(),
        accepted_products_canonical: reaction.accepted_products_canonical.clone(),
        num_reactants: reaction.reactants_canonical.len(),
        accepted_product_count_min,
        accepted_product_count_max,
        accepted_product_count_mixed,
        has_stereochemistry: reaction.has_stereochemistry,
        candidate_count: 0,
        raw_outcomes: 0,
        correct_candidate_present: false,
        best_correct_rank: None,
        correct_ranks_top10: Vec::new(),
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
        templates_attempted: 0,
        templates_matched: 0,
        graph_rules_skipped: 0,
        rules_loaded,
        elapsed_ms,
        failure_reason: FailureReason::PredictionError,
        input_status: InputStatus::Valid,
        proposal_status: ProposalStatus::Error,
        ranking_status: RankingStatus::NotApplicable,
        stereo_status: StereoStatus::NotApplicable,
        provenance: provenance.clone(),
    };
    check_status_consistency(&row)?;
    Ok(row)
}

pub(super) fn prediction_reactants(reaction: &BenchReaction) -> Vec<&str> {
    reaction
        .reactants_original
        .iter()
        .map(String::as_str)
        .collect()
}

pub(super) fn compute_row(
    reaction: &BenchReaction,
    rules: &[RetroRule],
    prepared: &PreparedForwardRules,
    provenance: &RowProvenance,
) -> Result<BenchRow> {
    // The corpus's own reactant text, in the corpus's own order -- NOT
    // `reactants_canonical` (see that field's docs on `BenchReaction`: a
    // pre-canonicalized, pre-sorted rewrite can change candidate
    // stereochemistry spelling even though the underlying molecule is
    // identical, which would make this harness measure its own
    // preprocessing rather than the engine a real `predict` caller invokes).
    let reactant_refs = prediction_reactants(reaction);
    let config = ForwardPredictConfig {
        max_results: usize::MAX,
        ..Default::default()
    };

    let start = std::time::Instant::now();
    let predict_result = predict_products_prepared(&reactant_refs, rules, prepared, &config);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    let report = match predict_result {
        Ok(r) => r,
        Err(_) => return prediction_error_row(reaction, provenance, elapsed_ms, rules.len()),
    };

    let num_reactants = reaction.reactants_canonical.len();
    let (accepted_product_count_min, accepted_product_count_max, accepted_product_count_mixed) =
        accepted_product_arity(&reaction.accepted_products_canonical);
    let split = split_for_group(&reaction.group_key).to_string();

    // `None` (not a silent fallback) if any accepted product fails to
    // convert -- the whole ignored-comparison dimension becomes
    // `Unsupported` rather than mis-measuring against a partial ground
    // truth.
    let accepted_ignored: Option<Vec<Vec<String>>> = reaction
        .accepted_products_canonical
        .iter()
        .map(|set| stereo_ignored_set(set))
        .collect();
    let mut stereo_ignored_unsupported = accepted_ignored.is_none();

    let mut best_aware_rank: Option<usize> = None;
    let mut best_ignored_rank: Option<usize> = None;
    let mut correct_ranks_top10: Vec<usize> = Vec::new();
    for candidate in &report.candidates {
        if reaction
            .accepted_products_canonical
            .contains(&candidate.products)
        {
            if best_aware_rank.is_none() {
                best_aware_rank = Some(candidate.rank);
            }
            if candidate.rank < 10 {
                correct_ranks_top10.push(candidate.rank);
            }
        }
        if !stereo_ignored_unsupported && best_ignored_rank.is_none() {
            match stereo_ignored_set(&candidate.products) {
                Some(candidate_ignored) => {
                    if accepted_ignored
                        .as_ref()
                        .is_some_and(|sets| sets.contains(&candidate_ignored))
                    {
                        best_ignored_rank = Some(candidate.rank);
                    }
                }
                None => stereo_ignored_unsupported = true,
            }
        }
        // Candidates are already rank-ordered ascending. Once past rank 9,
        // no further candidate can add to `correct_ranks_top10`; safe to
        // stop once both the aware and ignored dimensions are also
        // resolved (nothing later can improve either).
        if candidate.rank >= 10
            && best_aware_rank.is_some()
            && (best_ignored_rank.is_some() || stereo_ignored_unsupported)
        {
            break;
        }
    }

    let candidate_count = report.candidates.len();
    let correct_candidate_present = best_aware_rank.is_some();
    let top1_hit = best_aware_rank == Some(0);
    let top5_hit = best_aware_rank.is_some_and(|r| r < 5);
    let top10_hit = best_aware_rank.is_some_and(|r| r < 10);
    let stereochemistry_ignored_outcome = if stereo_ignored_unsupported {
        StereoIgnoredOutcome::Unsupported
    } else if best_ignored_rank.is_some_and(|r| r < 10) {
        StereoIgnoredOutcome::Hit
    } else {
        StereoIgnoredOutcome::NoHit
    };

    let proposal_status = proposal_status_for(
        correct_candidate_present,
        candidate_count,
        report.stats.truncated,
    );
    let ranking_status = ranking_status_for(proposal_status, best_aware_rank);
    let stereo_status = stereo_status_for(true, top10_hit, stereochemistry_ignored_outcome);
    let failure_reason = derive_failure_reason(InputStatus::Valid, proposal_status, ranking_status);

    let row = BenchRow {
        reaction_id: reaction.reaction_id.clone(),
        source_line: reaction.source_line,
        split,
        leakage_group_id: Some(reaction.group_key.clone()),
        reaction_class: reaction.reaction_class.clone(),
        reactants_original: reaction.reactants_original.clone(),
        reactants_canonical: reaction.reactants_canonical.clone(),
        accepted_products_canonical: reaction.accepted_products_canonical.clone(),
        num_reactants,
        accepted_product_count_min,
        accepted_product_count_max,
        accepted_product_count_mixed,
        has_stereochemistry: reaction.has_stereochemistry,
        candidate_count,
        raw_outcomes: report.stats.raw_outcomes,
        correct_candidate_present,
        best_correct_rank: best_aware_rank,
        correct_ranks_top10,
        best_correct_rank_stereo_ignored: best_ignored_rank,
        top1_hit,
        top5_hit,
        top10_hit,
        stereochemistry_aware_hit: top10_hit,
        stereochemistry_ignored_outcome,
        invalid_candidate_count: report.stats.invalid_outcomes_rejected,
        no_op_candidate_count: report.stats.no_op_outcomes_rejected,
        application_warning_count: report.warnings.len(),
        application_error_count: report.stats.template_application_errors,
        templates_attempted: report.stats.templates_attempted,
        templates_matched: report.stats.templates_matched,
        graph_rules_skipped: report.stats.graph_rules_skipped,
        rules_loaded: report.stats.rules_loaded,
        elapsed_ms,
        failure_reason,
        input_status: InputStatus::Valid,
        proposal_status,
        ranking_status,
        stereo_status,
        provenance: provenance.clone(),
    };
    check_status_consistency(&row)?;
    Ok(row)
}
