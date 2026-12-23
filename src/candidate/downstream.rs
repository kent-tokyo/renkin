//! Downstream-reachability reranker.

use super::*;

/// Ordering-only selector that prefers candidates whose entire precursor set
/// is already in stock or has a bounded one-step route to stock.
///
/// This is deliberately a reranker, not a candidate filter: every candidate
/// passed to [`CandidateReranker::score_pool`] receives a score and remains
/// available to the search. The selector is therefore safe to compare with a
/// legacy run without silently turning a reachability heuristic into a
/// correctness gate. A child is considered resolved only when *all* of its
/// precursors are exact stock identities; one stock child in an otherwise
/// unresolved AND branch is not enough.
///
/// The selector is opt-in because the one-step lookahead applies reaction
/// rules at runtime and can cost more than a learned ordering model. Results
/// are cached by the standardized canonical precursor identity, and the
/// cache is private to this selector instance so stock/rule configurations
/// cannot contaminate one another.
pub struct DownstreamReachabilityReranker {
    pub(super) stock: Arc<ChemEnv>,
    pub(super) rules: Arc<Vec<RetroRule>>,
    pub(super) bond_index: TemplateBondIndex,
    pub(super) cache: Mutex<HashMap<String, bool>>,
    pub(super) remaining_lookaheads: AtomicUsize,
}

impl DownstreamReachabilityReranker {
    /// Hard cap on expensive one-step lookahead applications per search run.
    /// Direct stock checks remain unlimited and do not consume this budget.
    /// The selector is a bounded ordering hint, never an unbounded second
    /// search hidden inside every candidate-pool call.
    pub(super) const MAX_LOOKAHEAD_EVALUATIONS: usize = 16;

    pub fn new(stock: Arc<ChemEnv>, rules: Arc<Vec<RetroRule>>) -> Self {
        Self {
            stock,
            bond_index: TemplateBondIndex::build(&rules),
            rules,
            cache: Mutex::new(HashMap::new()),
            remaining_lookaheads: AtomicUsize::new(Self::MAX_LOOKAHEAD_EVALUATIONS),
        }
    }

    pub(super) fn one_step_stock_terminal(&self, smiles: &str) -> bool {
        if self.stock.is_search_terminal_smiles(smiles) {
            return true;
        }
        if let Ok(cache) = self.cache.lock()
            && let Some(&resolved) = cache.get(smiles)
        {
            return resolved;
        }

        // Once the bounded budget is exhausted, fail closed to "not known
        // reachable". This preserves the legacy candidate ordering tie-break
        // instead of allowing the optional selector to dominate runtime.
        // A CAS loop keeps the budget exact under concurrent calls without
        // relying on AtomicUsize::try_update (newer than our Rust 1.85 floor).
        let mut remaining = self.remaining_lookaheads.load(Ordering::Relaxed);
        loop {
            if remaining == 0 {
                return false;
            }
            match self.remaining_lookaheads.compare_exchange_weak(
                remaining,
                remaining - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => remaining = actual,
            }
        }

        let resolved = mol_from_smiles(smiles).is_ok_and(|mol| {
            self.bond_index
                // Keep the lookahead bounded independently of the search's
                // own template budget. Graph-based rules remain included by
                // the index; only the highest-weight matching SMIRKS rules
                // are considered here.
                .retrieve(&mol, 32, self.rules.as_slice())
                .into_iter()
                .any(|rule_index| {
                    apply_retro(&mol, &self.rules[rule_index])
                        .into_iter()
                        .any(|precursors| {
                            !precursors.is_empty()
                                && precursors.iter().all(|precursor| {
                                    precursor.smiles != smiles
                                        && self.stock.is_search_terminal_smiles(&precursor.smiles)
                                })
                        })
                })
        });
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(smiles.to_owned(), resolved);
        }
        resolved
    }

    pub(super) fn candidate_score(&self, candidate: &ReactionCandidate) -> f64 {
        self.candidate_score_with_lookup(candidate, None)
    }

    pub(super) fn candidate_score_with_lookup(
        &self,
        candidate: &ReactionCandidate,
        lookup: Option<&OneStepStockTerminalLookup<'_>>,
    ) -> f64 {
        if candidate.precursor_smiles.is_empty() {
            return 0.0;
        }
        let resolved = candidate
            .precursor_smiles
            .iter()
            .filter(|smiles| {
                if self.stock.is_search_terminal_smiles(smiles) {
                    return true;
                }
                match lookup {
                    Some(lookup) => lookup(smiles).unwrap_or(false),
                    None => self.one_step_stock_terminal(smiles),
                }
            })
            .count();
        let fraction = resolved as f64 / candidate.precursor_smiles.len() as f64;
        let all_resolved = f64::from(resolved == candidate.precursor_smiles.len());
        // Keep a small deterministic chemistry-cost tie-break without making
        // stock proximity the sole meaning of the score.
        let cost_tiebreak = 1.0 / (1.0 + candidate.min_base_step_cost.max(0.0));
        (0.70 * fraction + 0.25 * all_resolved + 0.05 * cost_tiebreak).clamp(0.0, 1.0)
    }
}

impl CandidateReranker for DownstreamReachabilityReranker {
    fn score_pool(
        &self,
        _target: &str,
        candidates: &mut [ReactionCandidate],
    ) -> anyhow::Result<()> {
        for candidate in candidates {
            candidate.reranker_score = Some(self.candidate_score(candidate));
        }
        Ok(())
    }

    fn score_pool_with_context(
        &self,
        _target: &str,
        candidates: &mut [ReactionCandidate],
        context: &CandidateRankingContext<'_>,
    ) -> anyhow::Result<()> {
        for candidate in candidates {
            candidate.reranker_score =
                Some(self.candidate_score_with_lookup(candidate, context.one_step_stock_terminal));
        }
        Ok(())
    }
}
