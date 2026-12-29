//! Public report and configuration types of forward prediction.

use super::*;

/// A predicted forward reaction outcome.
///
/// Legacy shape, kept for backward compatibility -- see
/// [`predict_products_detailed`] for the recommended detailed API.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardPrediction {
    /// Rule name that produced this prediction.
    pub template: String,
    /// Predicted product SMILES (may be multiple per reaction outcome).
    pub products: Vec<String>,
    /// Template frequency weight (higher = more common in training data).
    pub weight: f64,
}

/// Forward-validation result for one step of a retrosynthetic route.
#[derive(Debug, Serialize)]
pub struct StepValidation {
    pub step_index: usize,
    /// The expected product (the step's target in the retro route).
    pub target: String,
    /// Whether the forward prediction reproduced the target (canonical SMILES match).
    pub verified: bool,
    /// Top forward predictions for this step's precursors.
    pub top_predictions: Vec<ForwardPrediction>,
}

/// A canonicalized input reactant, in the order the caller supplied it.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardReactant {
    pub input_smiles: String,
    pub canonical_smiles: String,
    pub input_index: usize,
}

/// One rule application that contributed to a [`ForwardCandidate`].
#[derive(Debug, Clone, Serialize)]
pub struct ForwardCandidateSource {
    pub template_id: String,
    pub rule_name: String,
    pub template_weight: f64,
    /// 0-based index of this rule within the caller-supplied `rules` slice.
    /// A provenance/audit field (which input position produced this source),
    /// not a ranking metric.
    pub source_rank: usize,
}

/// A merged forward-prediction candidate: one canonical product multiset,
/// with every contributing template retained (see
/// [`predict_products_detailed`] for the merge rule).
#[derive(Debug, Clone, Serialize)]
pub struct ForwardCandidate {
    /// `sha256:<hex>` of the sorted canonical reactants and the sorted
    /// canonical product multiset -- stable across runs and process restarts.
    pub candidate_id: String,
    /// Canonical product SMILES, sorted, WITH multiplicity (a multiset, not
    /// a set -- `["CO", "CO"]` and `["CO"]` are different candidates).
    pub products: Vec<String>,
    /// 0-based rank within the final, truncated, deterministically-ordered
    /// candidate list.
    pub rank: usize,
    /// Ranking signal only -- the maximum contributing source's template
    /// weight. This is NOT a calibrated probability of reaction success.
    pub proposal_score: f64,
    /// Every contributing template, sorted deterministically (template
    /// weight descending, then template_id, then rule_name).
    pub sources: Vec<ForwardCandidateSource>,
}

/// Structured, deterministic accounting of one [`predict_products_detailed`]
/// call. Every count is independently incremented at the point in the
/// pipeline it describes (none are derived from the others after the fact),
/// so the invariants asserted in this crate's tests are genuine cross-checks:
///
/// `raw_outcomes == accepted_outcomes_before_merge + invalid_outcomes_rejected + no_op_outcomes_rejected`
/// `accepted_outcomes_before_merge - duplicate_candidates_merged == candidates_before_limit`
#[derive(Debug, Clone, Default, Serialize)]
pub struct ForwardStats {
    pub rules_loaded: usize,
    pub smirks_rules: usize,
    pub graph_rules_skipped: usize,
    pub templates_attempted: usize,
    pub templates_matched: usize,
    pub template_application_errors: usize,
    pub raw_outcomes: usize,
    pub accepted_outcomes_before_merge: usize,
    pub invalid_outcomes_rejected: usize,
    pub no_op_outcomes_rejected: usize,
    pub duplicate_candidates_merged: usize,
    pub candidates_before_limit: usize,
    pub candidates_returned: usize,
    pub truncated: bool,
}

/// A non-fatal diagnostic recorded during prediction. Never implies a
/// candidate/outcome was silently dropped without also being reflected in
/// [`ForwardStats`]'s counters where applicable.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardWarning {
    pub code: String,
    pub template_id: Option<String>,
    pub rule_name: Option<String>,
    pub message: String,
}

/// Configuration for [`predict_products_detailed`].
#[derive(Debug, Clone)]
pub struct ForwardPredictConfig {
    pub max_results: usize,
    /// If true, the first template parse/application error aborts the whole
    /// call. If false (default), template-level failures are reported as
    /// [`ForwardWarning`]s and processing continues with the remaining rules.
    pub strict_template_errors: bool,
    /// If true (default), reject an outcome whose canonical product
    /// multiset equals the canonical reactant multiset.
    pub reject_no_op: bool,
}

impl Default for ForwardPredictConfig {
    fn default() -> Self {
        Self {
            max_results: 5,
            strict_template_errors: false,
            reject_no_op: true,
        }
    }
}

/// A versioned, fully-detailed forward-prediction result.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardPredictionReport {
    pub schema_version: u32,
    pub reactants: Vec<ForwardReactant>,
    pub candidates: Vec<ForwardCandidate>,
    pub stats: ForwardStats,
    pub warnings: Vec<ForwardWarning>,
}
