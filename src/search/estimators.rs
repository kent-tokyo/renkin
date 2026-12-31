//! Value estimators, reaction priors and heuristics.

use super::*;

/// Pluggable molecule value estimator for the A* heuristic (Retro*-style).
///
/// Returns the estimated synthesis cost for a SMILES string (≥ 0.0; higher = harder).
/// The default implementation uses SA Score. Implement this trait to plug in a neural
/// value function without changing the search algorithm.
///
/// An estimate must depend only on the SMILES it is given. The search folds
/// `h` incrementally -- the contribution of the frontier molecules a child
/// inherits unchanged is computed once per expansion batch, not once per
/// child -- so an estimator whose answer for the same SMILES varies with how
/// often it has been called would make `h` depend on expansion order. Caching
/// inside an implementation is fine; returning a different value for the same
/// input is not.
pub trait MoleculeValueEstimator: Send + Sync {
    fn estimate_cost(&self, smiles: &str) -> f64;

    /// Fail-closed boundary for model-backed estimators. Non-finite and
    /// negative outputs are treated as abstention so one bad model response
    /// cannot poison A* ordering or its resource behaviour. Implementations
    /// that need richer abstention/resource diagnostics can override this
    /// method while keeping the legacy scalar method intact.
    fn estimate_cost_checked(&self, smiles: &str) -> Option<f64> {
        let value = self.estimate_cost(smiles);
        (value.is_finite() && value >= 0.0).then_some(value)
    }
}

/// Structured value-model result. `confidence` and `abstained` are metadata
/// for future calibration/OOD gates; the search consumes only `value` after
/// the fail-closed checks in [`MoleculeValueEstimator::estimate_cost_checked`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, serde::Deserialize)]
pub struct ValueEstimate {
    pub value: f64,
    pub confidence: Option<f64>,
    pub abstained: bool,
}

/// Structured learned-value boundary. Models must estimate remaining search
/// cost, not route success; route validation remains outside this interface.
pub trait ValueModel: Send + Sync {
    fn estimate(&self, smiles: &str) -> ValueEstimate;
}

/// Adapter that lets a structured [`ValueModel`] use the existing A* value
/// estimator slot. Abstention and invalid confidence become a non-finite
/// scalar, which the checked estimator path rejects and replaces with the
/// safe SA heuristic.
pub struct ValueModelEstimatorAdapter {
    pub(super) model: std::sync::Arc<dyn ValueModel>,
}

impl ValueModelEstimatorAdapter {
    pub fn new(model: std::sync::Arc<dyn ValueModel>) -> Self {
        Self { model }
    }
}

impl MoleculeValueEstimator for ValueModelEstimatorAdapter {
    fn estimate_cost(&self, smiles: &str) -> f64 {
        let estimate = self.model.estimate(smiles);
        if estimate.abstained
            || estimate.confidence.is_some_and(|confidence| {
                !confidence.is_finite() || !(0.0..=1.0).contains(&confidence)
            })
        {
            f64::NAN
        } else {
            estimate.value
        }
    }
}

/// Default estimator: SA Score-based heuristic (h in [1.0, 1.5] per unsolved
/// molecule). An ordering heuristic, **not** admissible: a molecule one step
/// from stock costs about 1.0, below its h. See [`crate::score::heuristic`].
pub struct SaScoreEstimator;

impl MoleculeValueEstimator for SaScoreEstimator {
    fn estimate_cost(&self, smiles: &str) -> f64 {
        let v = mol_from_smiles(smiles)
            .map(|m| sa_score(&m).clamp(1.0, 10.0))
            .unwrap_or(5.5);
        1.0 + 0.5 * (v - 1.0) / 9.0
    }
}

/// Pluggable template prior for A* expansion scoring (Retro*-style).
///
/// Returns a bonus ≥ 0.0: how relevant `template_name` is for expanding `target_smiles`.
/// Higher bonus → smaller effective step cost → template is tried earlier in A\* search.
/// The default implementation (`FrequencyPrior`) uses log-frequency from training data.
pub trait ReactionPrior: Send + Sync {
    fn prior(&self, template_name: &str, target_smiles: &str) -> f64;

    /// ID-aware extension point. The default delegates to the legacy
    /// name-based method so existing callers and custom priors keep their
    /// exact behavior. Model-backed adapters should override this method to
    /// avoid ambiguity when rule names are not unique.
    fn prior_for_template(
        &self,
        template_id: &str,
        template_name: &str,
        target_smiles: &str,
    ) -> f64 {
        let _ = template_id;
        self.prior(template_name, target_smiles)
    }
}

/// Stable, model-facing description of one template. The model adapter sees
/// IDs and names only; it never receives mutable search state or molecule
/// objects that would couple the adapter to the search implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateInfo {
    pub template_id: String,
    pub template_name: String,
}

/// One model relevance output. Higher scores mean that a template should be
/// tried earlier. The adapter normalizes valid scores into RENKIN's existing
/// `[0.0, 0.2]` prior bonus range.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplatePolicyScore {
    pub template_id: String,
    pub score: f64,
}

/// Ordering-only decision returned by a template policy.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplatePolicyDecision {
    pub scores: Vec<TemplatePolicyScore>,
    pub abstained: bool,
}

/// Pluggable template-ranking boundary for learned policies.
///
/// Implementations must not add or remove candidates. A policy may return a
/// partial decision or abstain; the adapter then uses the configured
/// fallback prior for missing/invalid outputs.
pub trait TemplatePolicy: Send + Sync {
    fn rank_templates(&self, target: &str, templates: &[TemplateInfo]) -> TemplatePolicyDecision;
}

/// Bridges a [`TemplatePolicy`] into the existing [`ReactionPrior`] seam.
///
/// Decisions are cached per target, so a model is called at most once for a
/// target during a search. The fallback remains active for abstentions,
/// unknown IDs, duplicate IDs, and non-finite scores. This is intentionally
/// ordering-only: candidate generation, validation, stock checks, and route
/// selection stay in the existing pipeline.
pub struct TemplatePolicyPrior {
    pub(super) policy: std::sync::Arc<dyn TemplatePolicy>,
    pub(super) templates: Vec<TemplateInfo>,
    pub(super) fallback: FrequencyPrior,
    /// 1.0 keeps model-only ordering; 0.0 keeps legacy frequency ordering.
    pub(super) model_weight: f64,
    pub(super) cache:
        std::sync::Mutex<std::collections::HashMap<String, std::collections::HashMap<String, f64>>>,
}

impl TemplatePolicyPrior {
    pub fn new(policy: std::sync::Arc<dyn TemplatePolicy>, rules: &[RetroRule]) -> Self {
        Self::with_model_weight(policy, rules, 1.0)
    }

    pub fn with_model_weight(
        policy: std::sync::Arc<dyn TemplatePolicy>,
        rules: &[RetroRule],
        model_weight: f64,
    ) -> Self {
        Self {
            policy,
            templates: rules
                .iter()
                .map(|rule| TemplateInfo {
                    template_id: rule.template_id.clone(),
                    template_name: rule.name.clone(),
                })
                .collect(),
            fallback: FrequencyPrior::from_rules(rules),
            model_weight: model_weight.clamp(0.0, 1.0),
            cache: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub(super) fn blended_bonus(
        &self,
        template_name: &str,
        target_smiles: &str,
        score: Option<f64>,
        scores: &std::collections::HashMap<String, f64>,
    ) -> f64 {
        let Some(score) = score else {
            return self.fallback.prior(template_name, target_smiles);
        };
        let max_score = scores.values().copied().fold(f64::NEG_INFINITY, f64::max);
        let min_score = scores.values().copied().fold(f64::INFINITY, f64::min);
        let normalized = if max_score > min_score {
            (score - min_score) / (max_score - min_score)
        } else {
            0.0
        };
        let model_bonus = (normalized * 0.2).clamp(0.0, 0.2);
        let fallback_bonus = self.fallback.prior(template_name, target_smiles);
        (self.model_weight * model_bonus + (1.0 - self.model_weight) * fallback_bonus)
            .clamp(0.0, 0.2)
    }

    pub(super) fn scores_for(&self, target: &str) -> std::collections::HashMap<String, f64> {
        // Cache equivalent SMILES under the same standardized canonical key;
        // formatting differences must not trigger duplicate model calls.
        let cache_key =
            canonical_stock_identity_from_smiles(target).unwrap_or_else(|_| target.to_owned());
        if let Ok(cache) = self.cache.lock()
            && let Some(scores) = cache.get(&cache_key)
        {
            return scores.clone();
        }
        // The manifest contract is canonical-smiles-v1. Use the same
        // standardized canonical key for the model call and the cache so
        // equivalent input spellings cannot produce different orderings.
        let decision = self.policy.rank_templates(&cache_key, &self.templates);
        let known: std::collections::HashSet<&str> = self
            .templates
            .iter()
            .map(|template| template.template_id.as_str())
            .collect();
        let mut scores = std::collections::HashMap::new();
        for score in decision.scores {
            if !decision.abstained
                && known.contains(score.template_id.as_str())
                && score.score.is_finite()
            {
                scores
                    .entry(score.template_id)
                    .and_modify(|current| *current = f64::max(*current, score.score))
                    .or_insert(score.score);
            }
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(cache_key, scores.clone());
        }
        scores
    }
}

impl ReactionPrior for TemplatePolicyPrior {
    fn prior(&self, template_name: &str, target_smiles: &str) -> f64 {
        let Some(template) = self
            .templates
            .iter()
            .find(|template| template.template_name == template_name)
        else {
            return self.fallback.prior(template_name, target_smiles);
        };
        let scores = self.scores_for(target_smiles);
        self.blended_bonus(
            template_name,
            target_smiles,
            scores.get(&template.template_id).copied(),
            &scores,
        )
    }

    fn prior_for_template(
        &self,
        template_id: &str,
        template_name: &str,
        target_smiles: &str,
    ) -> f64 {
        let scores = self.scores_for(target_smiles);
        self.blended_bonus(
            template_name,
            target_smiles,
            scores.get(template_id).copied(),
            &scores,
        )
    }
}

/// Default prior: log-frequency weight from USPTO training data (same as pre-v0.9 behavior).
///
/// `weight = ln(count + 1)` for extracted templates; hand-crafted rules use `weight = 1.0`.
/// The bonus is `template_bonus(weight, max_weight)` ∈ [0.0, 0.2].
pub struct FrequencyPrior {
    pub rule_weights: std::collections::HashMap<String, f64>,
    pub max_weight: f64,
}

impl FrequencyPrior {
    pub fn from_rules(rules: &[RetroRule]) -> Self {
        let max_weight = rules.iter().map(|r| r.weight).fold(1.0_f64, f64::max);
        let rule_weights = rules.iter().map(|r| (r.name.clone(), r.weight)).collect();
        Self {
            rule_weights,
            max_weight,
        }
    }
}

impl ReactionPrior for FrequencyPrior {
    fn prior(&self, template_name: &str, _target_smiles: &str) -> f64 {
        let w = self.rule_weights.get(template_name).copied().unwrap_or(1.0);
        template_bonus(w, self.max_weight)
    }
}

pub(super) fn accumulate_h<'a>(
    entries: impl Iterator<Item = (&'a str, &'a Molecule)>,
    initial: f64,
    env: &ChemEnv,
    sa_cache: &mut FxHashMap<String, f64>,
    bb_cache: &mut FxHashMap<String, bool>,
    stock_lookup_diagnostics: &mut StockLookupDiagnostics,
    estimator: Option<&std::sync::Arc<dyn MoleculeValueEstimator>>,
) -> f64 {
    let mut total = initial;
    for (smiles, molecule) in entries {
        if is_bb_cached(smiles, env, bb_cache, stock_lookup_diagnostics) {
            continue;
        }
        let value = if let Some(est) = estimator
            && let Some(value) = est.estimate_cost_checked(smiles)
        {
            value
        } else {
            // Default: SA Score (cached)
            let score = if let Some(&score) = sa_cache.get(smiles) {
                score
            } else {
                let score = sa_score(molecule).clamp(1.0, 10.0);
                sa_cache.insert(smiles.to_owned(), score);
                score
            };
            1.0 + 0.5 * (score - 1.0) / 9.0
        };
        total += value;
    }
    total
}

pub(super) fn compute_h(
    frontier: &[FEntry],
    env: &ChemEnv,
    sa_cache: &mut FxHashMap<String, f64>,
    bb_cache: &mut FxHashMap<String, bool>,
    stock_lookup_diagnostics: &mut StockLookupDiagnostics,
    estimator: Option<&std::sync::Arc<dyn MoleculeValueEstimator>>,
) -> f64 {
    accumulate_h(
        frontier
            .iter()
            .map(|entry| (entry.smiles.as_ref(), entry.mol.as_ref())),
        0.0,
        env,
        sa_cache,
        bb_cache,
        stock_lookup_diagnostics,
        estimator,
    )
}

/// Precompute expensive default SA scores in parallel before the serial child
/// materialization loop. The loop otherwise discovers new precursor molecules
/// one at a time and runs ring perception on the main thread, even though each
/// molecule's score is independent. Stock checks remain serial and use the
/// same cache as [`compute_h`]; only genuinely unseen, non-stock molecules are
/// submitted to Rayon.
///
/// Small batches stay on the established on-demand path because Rayon setup
/// costs more than it saves there. Timed searches and custom value estimators
/// deliberately do not call this helper: eager batch work would weaken their
/// cancellation/call-count contracts.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn precompute_default_sa_scores(
    entries: &[RetroEntry],
    molecule_cache: &FxHashMap<Arc<str>, Arc<Molecule>>,
    env: &ChemEnv,
    sa_cache: &mut FxHashMap<String, f64>,
    bb_cache: &mut FxHashMap<String, bool>,
    stock_lookup_diagnostics: &mut StockLookupDiagnostics,
) -> usize {
    const PARALLEL_SA_THRESHOLD: usize = 8;

    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let mut pending: Vec<(Arc<str>, Arc<Molecule>)> = Vec::new();
    for smiles in entries
        .iter()
        .flat_map(|entry| entry.precursor_smiles.iter())
    {
        let smiles_ref = smiles.as_ref();
        if !seen.insert(smiles_ref)
            || sa_cache.contains_key(smiles_ref)
            || is_bb_cached(smiles_ref, env, bb_cache, stock_lookup_diagnostics)
        {
            continue;
        }
        let molecule = molecule_cache
            .get(smiles)
            .expect("every generated precursor must be interned before SA precomputation");
        pending.push((Arc::clone(smiles), Arc::clone(molecule)));
    }
    if pending.len() < PARALLEL_SA_THRESHOLD {
        return pending.len();
    }

    let scores: Vec<(Arc<str>, f64)> = pending
        .par_iter()
        .map(|(smiles, molecule)| (Arc::clone(smiles), sa_score(molecule).clamp(1.0, 10.0)))
        .collect();
    for (smiles, score) in scores {
        sa_cache.insert(smiles.to_string(), score);
    }
    pending.len()
}
