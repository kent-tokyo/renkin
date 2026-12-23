//! Candidate-pool types and the reranker trait.

use super::*;

/// Why a `ScoredRuleRef`'s `upstream_score` is `Some`/`None`. Distinct from
/// `TemplateScoreStatus` (a whole-scoring-call status): this is attached to
/// *each rule*, since `Exhaustive`/`BondIndexed` modes and hand-crafted rules
/// within `ScorerConditioned` mode never go through a scorer at all --
/// that's a different situation from a scorer being configured and failing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamScoreStatus {
    /// A real scorer output is attached.
    Available,
    /// This proposal mode does not use a scorer (`Exhaustive`, `BondIndexed`,
    /// or a hand-crafted rule that a scorer never scores in the first place).
    NotApplicable,
    ModelNotConfigured,
    TargetParseFailed,
    InferenceFailed,
    OutputShapeMismatch,
}

/// One active rule selected for proposal, with its upstream scoring
/// provenance intact (never collapsed to just an index or just an order).
pub struct ScoredRuleRef<'a> {
    pub rule: &'a RetroRule,
    /// This rule's position within *this proposal mode's* selection order
    /// (0 = first considered). Defined per-mode, not globally -- see
    /// `ProposalMode` doc.
    pub source_rank: usize,
    pub upstream_score: Option<f32>,
    pub upstream_score_status: UpstreamScoreStatus,
}

/// Rule-selection mode for one-step proposal generation. `original_rank` on
/// the resulting candidates is always "rank within this mode's own
/// selection", not a global rank -- comparing `original_rank` across two
/// pools generated under different modes is not meaningful.
pub enum ProposalMode {
    /// Every rule is tried. Offline-only: maximum-coverage pool for
    /// evaluating a reranker's own selection ability, independent of
    /// whatever the runtime search's active retrieval narrows to.
    Exhaustive,
    /// Mirrors `--bond-index`: `TemplateBondIndex::retrieve` selects active
    /// rules for this target molecule. `top_k` is forwarded to `retrieve`
    /// unchanged (0 = no truncation, matching `find_routes`' own usage).
    BondIndexed { top_k: usize },
    /// Mirrors an active NN template scorer. `input` must be pre-computed
    /// by the caller (e.g. from `TemplateScorer::score_templates`'s output)
    /// -- this module never owns a scorer, so it can't silently fail to
    /// configure one. Hand-crafted rules ([0, `input.rules_offset`)) are
    /// always included regardless of `input.scores`, matching
    /// `TemplateScorer`'s own `rules_offset` convention exactly --
    /// classification is by POSITION in `rules`, never by rule-name prefix.
    ScorerConditioned {
        input: ScorerConditionedInput,
        top_k: usize,
    },
}

/// Caller-supplied scorer output for [`ProposalMode::ScorerConditioned`].
/// Deliberately NOT gated behind the `nn-scoring` feature -- this module
/// never owns a `TemplateScorer` (see module doc), so it only needs the
/// *shape* of a scorer's output, not the scorer implementation itself. A
/// caller with a real `TemplateScorer` (behind `nn-scoring`) converts its
/// `TemplateScoreOutput` into this shape. Keeping one ungated shape (rather
/// than the previous `#[cfg(...)]`-duplicated `scores` field) also means
/// this mode's selection logic and its tests exercise exactly one code
/// path regardless of which features are compiled in, instead of leaving
/// whichever branch isn't the default-build's silently untested.
#[derive(Debug, Clone)]
pub struct ScorerConditionedInput {
    /// (rule_index, raw_logit, rank) per scored file template. `rule_index`
    /// is an absolute index into the `rules` slice passed to
    /// `propose_one_step`. Empty unless `status ==
    /// UpstreamScoreStatus::Available`.
    pub scores: Vec<(usize, f32, usize)>,
    /// Never `NotApplicable` here -- that variant means "no scorer was used
    /// at all" (`Exhaustive`/`BondIndexed`), which does not describe a
    /// caller that explicitly chose `ScorerConditioned` mode. A `status`
    /// other than `Available` makes `propose_one_step` fail closed (return
    /// `Err`) rather than silently narrowing to zero file templates as if
    /// the scorer had succeeded with nothing relevant to offer.
    pub status: UpstreamScoreStatus,
    /// Count of rules at the start of `rules` that are hand-crafted and
    /// always included, mirroring `TemplateScorer::rules_offset` exactly.
    pub rules_offset: usize,
    /// Free-form identity for the scorer that produced `scores` (e.g. a
    /// model file path or name), so a pool manifest can tell two
    /// scorer-conditioned pools apart even when both have `status:
    /// Available`.
    pub scorer_identity: String,
    /// SHA-256 of the scorer model file's bytes, so a manifest can detect a
    /// silently-swapped model between training and evaluation.
    pub scorer_model_sha256: String,
}

pub struct ProposalConfig {
    pub mode: ProposalMode,
}

impl Default for ProposalConfig {
    fn default() -> Self {
        Self {
            mode: ProposalMode::Exhaustive,
        }
    }
}

/// Extracted, structured candidate features (see `feature_schema` module,
/// added in a later commit). Order is fixed by `FeatureSchema`; `missing[i]`
/// is true when `values[i]` could not be computed and must be treated as
/// missing (not zero) by any consumer, including the reranker.
#[derive(Debug, Clone, Default)]
pub struct CandidateFeatures {
    pub values: Vec<f32>,
    pub missing: Vec<bool>,
}

/// One rule application's provenance, retained in full even after its
/// precursor set is merged with other applications that produced the same
/// canonical outcome. `base_step_cost` is the plain chemistry-only step cost
/// (`crate::score::step_cost`, no `reaction_prior`/`template_bonus` applied)
/// -- an intrinsic property of the precursor set, not of whatever prior a
/// particular search run happened to configure.
#[derive(Debug, Clone)]
pub struct CandidateSource {
    pub template_id: String,
    pub rule_name: String,
    pub original_rank: usize,
    pub upstream_score: Option<f32>,
    /// Why `upstream_score` is `Some`/`None` -- kept alongside the score
    /// itself (not just on `ScoredRuleRef`, which is consumed before this
    /// struct is built) so exported provenance can distinguish "no scorer
    /// involved" from "a scorer was involved and produced this score".
    pub upstream_score_status: UpstreamScoreStatus,
    /// `RetroRule.weight` (`ln(count+1)` for extracted templates, 1.0 for
    /// hand-crafted rules), named `_raw` because it is NOT train-split-frozen
    /// yet -- that requires split-aware recomputation, added with the full
    /// feature schema/training-pipeline commit. Do not treat this as a
    /// leakage-safe feature on its own.
    pub template_log_frequency_raw: Option<f32>,
    pub base_step_cost: f64,
}

/// A merged candidate: all rule applications that produced the same
/// canonical precursor set for the same target, collapsed into one entry
/// with full source provenance retained (see `merge_into_candidates`).
/// `sources` is sorted deterministically (upstream score descending, then
/// base step cost ascending, then original rank ascending, then template_id
/// lexicographic) -- `sources[0]` after this sort is "the" representative
/// source when exactly one must be picked (e.g. for display), so which
/// source was chosen is never ambiguous.
#[derive(Debug, Clone)]
pub struct ReactionCandidate {
    pub candidate_id: String,
    pub target_smiles: String,
    pub precursor_smiles: Vec<String>,

    pub sources: Vec<CandidateSource>,
    pub source_template_count: usize,
    pub best_upstream_score: Option<f32>,
    pub best_upstream_rank: usize,
    pub min_base_step_cost: f64,
    pub max_template_frequency: Option<f32>,
    pub mean_template_frequency: Option<f32>,

    pub features: CandidateFeatures,
    pub reranker_score: Option<f64>,
}

/// `group_id` is the caller-supplied dataset reaction/example identifier --
/// one LightGBM ranking group. `target_id` is the canonical target
/// structure, used only as the leakage-safe train/val/test split key. The
/// same target structure can appear in multiple dataset examples (e.g. two
/// different literature reactions producing the same product): those share
/// `target_id` (same split) but must each get their own `group_id` (separate
/// ranking groups) -- this struct keeps the two deliberately distinct so a
/// caller can never conflate "the same molecule" with "the same example".
pub struct CandidatePool {
    pub group_id: String,
    pub target_id: String,
    pub target_smiles: String,
    /// Deterministic per-rule accounting for this proposal call. Entries are
    /// in the proposal mode's selection order and retain rules that were
    /// filtered by target elements, so a zero-contribution rule is never
    /// invisible in coverage diagnostics.
    pub rule_stats: Vec<RuleCandidateStats>,
    /// Counts from this proposal call, kept separate from the candidate list
    /// so coverage and deduplication can be measured without re-deriving
    /// them from provenance.
    pub stats: CandidatePoolStats,
    pub candidates: Vec<ReactionCandidate>,
}

/// Per-rule one-step proposal accounting for a [`CandidatePool`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleCandidateStats {
    /// Position in the proposal mode's selected-rule order.
    pub source_rank: usize,
    /// Human-readable rule name, retained alongside the stable template ID.
    pub rule_name: String,
    /// Stable rule/template identity used for provenance joins.
    pub template_id: String,
    /// Whether the target contains every element required by this rule.
    pub element_eligible: bool,
    /// Raw candidates generated by this rule before precursor-set merging.
    pub raw_candidates_generated: usize,
}

/// Deterministic one-step proposal counts for a [`CandidatePool`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CandidatePoolStats {
    /// Rules available in the caller-provided rule set.
    pub rules_available: usize,
    /// Rules selected by the configured proposal mode and actually attempted.
    pub rules_considered: usize,
    /// Rules available but excluded by the configured proposal mode.
    pub rules_filtered_out: usize,
    /// Selected rules that were excluded because the target does not contain
    /// all elements required by the rule. This is separate from
    /// `rules_filtered_out`: the former is target eligibility, while the
    /// latter is proposal-mode selection.
    pub rules_element_filtered_out: usize,
    /// Selected rules that passed target-element eligibility and were
    /// actually applied by the raw proposer.
    pub rules_attempted: usize,
    /// Selected and element-eligible rules that produced at least one raw
    /// candidate before precursor-set merging.
    pub rules_producing_candidates: usize,
    /// Selected and element-eligible rules that produced no raw candidates.
    pub rules_without_candidates: usize,
    /// Raw rule-application outcomes before precursor-set merging.
    pub raw_candidates_generated: usize,
    /// Distinct canonical precursor sets after merging source provenance.
    pub unique_candidates: usize,
    /// Raw outcomes removed by precursor-set merging.
    pub duplicate_candidates: usize,
}

/// Optional facts already known by the surrounding search when a candidate
/// pool is scored. A callback returning `None` means that the molecule has
/// not been expanded yet; callers must not interpret that as a chemical
/// failure or trigger an unbounded second search implicitly.
pub type OneStepStockTerminalLookup<'a> = dyn Fn(&str) -> Option<bool> + 'a;

pub struct CandidateRankingContext<'a> {
    pub one_step_stock_terminal: Option<&'a OneStepStockTerminalLookup<'a>>,
}

pub trait CandidateReranker: Send + Sync {
    fn score_pool(&self, target: &str, candidates: &mut [ReactionCandidate]) -> anyhow::Result<()>;

    /// Score with facts shared by the active search. Existing implementations
    /// remain source-compatible because the default delegates to
    /// [`Self::score_pool`].
    fn score_pool_with_context(
        &self,
        target: &str,
        candidates: &mut [ReactionCandidate],
        _context: &CandidateRankingContext<'_>,
    ) -> anyhow::Result<()> {
        self.score_pool(target, candidates)
    }
}
