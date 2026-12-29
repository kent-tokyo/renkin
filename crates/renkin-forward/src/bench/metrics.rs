//! Aggregate metrics and breakdowns.

use super::*;

/// Min/max/mixed accepted-product arity across every entry in
/// `accepted_products_canonical` -- independent of the outer list's order
/// (min/max over a multiset don't care about order), and independent of
/// outer-list dedup (already applied in `load_corpus` -- see C4). `(0, 0,
/// false)` for an empty slice (only [`InvalidReactionAttempt`] rows ever
/// have one; see [`product_arity_bucket`]'s `"<missing>"` handling).
pub(super) fn accepted_product_arity(
    accepted_products_canonical: &[Vec<String>],
) -> (usize, usize, bool) {
    let lens = accepted_products_canonical.iter().map(Vec::len);
    let min = lens.clone().min().unwrap_or(0);
    let max = lens.max().unwrap_or(0);
    (min, max, min != max)
}

pub(super) fn arity_bucket_label(n: usize) -> String {
    match n {
        1 => "1".to_string(),
        2 => "2".to_string(),
        _ => "3+".to_string(),
    }
}

/// Breakdown bucket key for a row's accepted-product arity: `"1"`/`"2"`/
/// `"3+"` when every accepted outcome has the same product count, `"mixed:
/// {min}-{max}"` (each end bucketed the same way) when they differ, and
/// `"<missing>"` for a row with no accepted-products info at all (an
/// [`InvalidReactionAttempt`] row).
pub(super) fn product_arity_bucket(row: &BenchRow) -> String {
    if row.accepted_products_canonical.is_empty() {
        return "<missing>".to_string();
    }
    if row.accepted_product_count_mixed {
        format!(
            "mixed:{}-{}",
            arity_bucket_label(row.accepted_product_count_min),
            arity_bucket_label(row.accepted_product_count_max)
        )
    } else {
        arity_bucket_label(row.accepted_product_count_max)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PercentileStats {
    pub min: f64,
    pub p50: f64,
    pub p90: f64,
    pub p95: f64,
    pub max: f64,
    pub mean: f64,
}

/// Nearest-rank percentile over `values` (mutated in place to sort it).
/// `p` is in `[0, 100]`. `None` for an empty input.
pub(super) fn percentile_stats(mut values: Vec<f64>) -> Option<PercentileStats> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let n = values.len();
    let pct = |p: f64| -> f64 {
        let idx = ((p / 100.0) * (n as f64 - 1.0)).round() as usize;
        values[idx.min(n - 1)]
    };
    let mean = values.iter().sum::<f64>() / n as f64;
    Some(PercentileStats {
        min: values[0],
        p50: pct(50.0),
        p90: pct(90.0),
        p95: pct(95.0),
        max: values[n - 1],
        mean,
    })
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HitRateMetrics {
    pub n: usize,
    pub top1_hit_rate: Option<f64>,
    pub top5_hit_rate: Option<f64>,
    pub top10_hit_rate: Option<f64>,
    pub mrr: Option<f64>,
    /// Multi-positive, binary-relevance NDCG@10: every candidate (up to
    /// rank 9) matching ANY entry in `accepted_products_canonical` counts
    /// as relevant, not just the single best-ranked one -- the schema
    /// allows more than one accepted outcome (e.g. competing literature
    /// reports), so a ranking surfacing two of three accepted outcomes in
    /// the top 10 gets more credit than one surfacing only one. Ideal DCG
    /// is computed against `min(10, accepted_products_canonical.len())`,
    /// i.e. the true number of distinct accepted outcomes for that row
    /// (after outer-list dedup), not assumed to always be exactly 1.
    pub ndcg_at_10: Option<f64>,
    pub mean_best_correct_rank: Option<f64>,
    pub median_best_correct_rank: Option<f64>,
}

pub(super) fn hit_rate_metrics(rows: &[&BenchRow], with_rank_summary: bool) -> HitRateMetrics {
    let n = rows.len();
    if n == 0 {
        return HitRateMetrics::default();
    }
    let n_f = n as f64;
    let top1_hit_rate = rows.iter().filter(|r| r.top1_hit).count() as f64 / n_f;
    let top5_hit_rate = rows.iter().filter(|r| r.top5_hit).count() as f64 / n_f;
    let top10_hit_rate = rows.iter().filter(|r| r.top10_hit).count() as f64 / n_f;
    let mrr = rows
        .iter()
        .map(|r| {
            r.best_correct_rank
                .map_or(0.0, |rank| 1.0 / (rank as f64 + 1.0))
        })
        .sum::<f64>()
        / n_f;
    let ndcg_at_10 = rows
        .iter()
        .map(|r| {
            let ideal_count = r.accepted_products_canonical.len().min(10);
            if ideal_count == 0 {
                // Never true for a row that reached `hit_rate_metrics`
                // (only valid, successfully-predicted rows do, and those
                // always carry >= 1 accepted product) -- guarded anyway
                // rather than dividing by zero if that invariant ever
                // breaks.
                return 0.0;
            }
            let dcg: f64 = r
                .correct_ranks_top10
                .iter()
                .map(|&rank| 1.0 / (rank as f64 + 2.0).log2())
                .sum();
            let idcg: f64 = (0..ideal_count)
                .map(|i| 1.0 / (i as f64 + 2.0).log2())
                .sum();
            dcg / idcg
        })
        .sum::<f64>()
        / n_f;

    let (mean_best_correct_rank, median_best_correct_rank) = if with_rank_summary {
        let mut ranks: Vec<f64> = rows
            .iter()
            .filter_map(|r| r.best_correct_rank)
            .map(|r| r as f64)
            .collect();
        if ranks.is_empty() {
            (None, None)
        } else {
            ranks.sort_by(|a, b| a.total_cmp(b));
            let mean = ranks.iter().sum::<f64>() / ranks.len() as f64;
            let mid = ranks.len() / 2;
            let median = if ranks.len().is_multiple_of(2) {
                (ranks[mid - 1] + ranks[mid]) / 2.0
            } else {
                ranks[mid]
            };
            (Some(mean), Some(median))
        }
    } else {
        (None, None)
    };

    HitRateMetrics {
        n,
        top1_hit_rate: Some(top1_hit_rate),
        top5_hit_rate: Some(top5_hit_rate),
        top10_hit_rate: Some(top10_hit_rate),
        mrr: Some(mrr),
        ndcg_at_10: Some(ndcg_at_10),
        mean_best_correct_rank,
        median_best_correct_rank,
    }
}

/// Two denominators over the SAME rows, per Phase 1: "Conditional and
/// end-to-end metrics must never be conflated."
///
/// - `conditional`: only rows with a correct candidate somewhere in their
///   own pool -- "given that ranking is possible at all, how good is it".
/// - `end_to_end`: every row that received a real candidate pool (excludes
///   [`FailureReason::InputInvalid`]/[`FailureReason::PredictionError`]
///   non-attempts, which `valid_input_rate` already accounts for
///   separately); a coverage miss contributes 0, it is never excluded.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BenchAggregate {
    pub n_total_rows: usize,
    pub n_valid_rows: usize,
    pub valid_input_rate: Option<f64>,
    pub proposal_coverage: Option<f64>,
    pub conditional: HitRateMetrics,
    pub end_to_end: HitRateMetrics,
    /// `sum(raw_outcomes)` over valid rows -- the explicit denominator for
    /// `invalid_product_rate`/`no_op_rate` below, so a reader never has to
    /// re-derive it from `rows.jsonl` to know what either rate is "out of".
    pub n_raw_outcomes: usize,
    /// `sum(invalid_candidate_count)` over valid rows -- the raw count behind
    /// `invalid_product_rate` below (the top-level report's
    /// `DiagnosticCounts` transcribes this value rather than re-summing rows
    /// independently).
    pub invalid_outcomes_rejected: usize,
    /// `sum(no_op_candidate_count)` over valid rows -- see
    /// `invalid_outcomes_rejected`.
    pub no_op_outcomes_rejected: usize,
    /// `invalid_outcomes_rejected / n_raw_outcomes` over valid rows.
    pub invalid_product_rate: Option<f64>,
    /// `no_op_outcomes_rejected / n_raw_outcomes` over valid rows.
    pub no_op_rate: Option<f64>,
    pub candidate_count_distribution: Option<PercentileStats>,
    pub latency_ms: Option<PercentileStats>,
}

pub(super) fn aggregate(rows: &[&BenchRow]) -> BenchAggregate {
    let n_total_rows = rows.len();
    let valid_rows: Vec<&BenchRow> = rows
        .iter()
        .copied()
        .filter(|r| !r.failure_reason.is_non_attempt())
        .collect();
    let n_valid_rows = valid_rows.len();
    let valid_input_rate = (n_total_rows > 0).then_some(n_valid_rows as f64 / n_total_rows as f64);

    let with_positive: Vec<&BenchRow> = valid_rows
        .iter()
        .copied()
        .filter(|r| r.correct_candidate_present)
        .collect();
    let proposal_coverage =
        (n_valid_rows > 0).then_some(with_positive.len() as f64 / n_valid_rows as f64);

    let conditional = hit_rate_metrics(&with_positive, true);
    let end_to_end = hit_rate_metrics(&valid_rows, false);

    let raw_outcomes_total: usize = valid_rows.iter().map(|r| r.raw_outcomes).sum();
    let invalid_total: usize = valid_rows.iter().map(|r| r.invalid_candidate_count).sum();
    let no_op_total: usize = valid_rows.iter().map(|r| r.no_op_candidate_count).sum();
    let invalid_product_rate =
        (raw_outcomes_total > 0).then_some(invalid_total as f64 / raw_outcomes_total as f64);
    let no_op_rate =
        (raw_outcomes_total > 0).then_some(no_op_total as f64 / raw_outcomes_total as f64);

    let candidate_count_distribution = percentile_stats(
        valid_rows
            .iter()
            .map(|r| r.candidate_count as f64)
            .collect(),
    );
    let latency_ms = percentile_stats(valid_rows.iter().map(|r| r.elapsed_ms).collect());

    BenchAggregate {
        n_total_rows,
        n_valid_rows,
        valid_input_rate,
        proposal_coverage,
        conditional,
        end_to_end,
        n_raw_outcomes: raw_outcomes_total,
        invalid_outcomes_rejected: invalid_total,
        no_op_outcomes_rejected: no_op_total,
        invalid_product_rate,
        no_op_rate,
        candidate_count_distribution,
        latency_ms,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchBreakdownBucket {
    pub bucket: String,
    pub aggregate: BenchAggregate,
}

pub(super) fn breakdown_by<'a>(
    rows: impl Iterator<Item = &'a BenchRow>,
    key_fn: impl Fn(&BenchRow) -> String,
) -> Vec<BenchBreakdownBucket> {
    let mut groups: BTreeMap<String, Vec<&BenchRow>> = BTreeMap::new();
    for row in rows {
        groups.entry(key_fn(row)).or_default().push(row);
    }
    groups
        .into_iter()
        .map(|(bucket, rows)| BenchBreakdownBucket {
            aggregate: aggregate(&rows),
            bucket,
        })
        .collect()
}

pub(super) fn pool_size_bucket(n: usize) -> String {
    match n {
        0 => "0",
        1..=5 => "1-5",
        6..=20 => "6-20",
        21..=50 => "21-50",
        _ => "51+",
    }
    .to_string()
}
