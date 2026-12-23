//! Phase timing and the one-step proposal API.

use super::*;

#[cfg(feature = "perf-instrumentation")]
pub(super) static PHASE_SELECT_NANOS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "perf-instrumentation")]
pub(super) static PHASE_RAW_PROPOSE_NANOS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "perf-instrumentation")]
pub(super) static PHASE_MERGE_NANOS: AtomicU64 = AtomicU64::new(0);

/// Coarse per-phase wall-clock breakdown of [`CandidateProposalContext::propose_one_step`]
/// (and its free-standing [`propose_one_step`] wrapper), summed across every
/// call since the last [`reset_propose_phase_nanos`]. Only tracked when the
/// `perf-instrumentation` feature is enabled (off by default, same as
/// `chem_env::apply_retro_call_count` -- no shared-atomic contention on the
/// hot path in production).
///
/// `select` is rule selection ([`select_active_rules`] -- `Exhaustive`'s own
/// filter, or `BondIndexed`'s [`TemplateBondIndex::retrieve`]).
/// `raw_propose` is [`raw_propose`]'s parallel per-rule SMARTS-match +
/// reaction-application work (chematic's `apply_retro_with_policy`, entered
/// once per active rule); RENKIN does not instrument match vs. application
/// separately inside that chematic call, so this bucket is the two
/// combined, not two further-split numbers. `merge` is
/// [`merge_into_candidates`]'s canonicalize/dedup pass. Each field is wall
/// clock for that phase's call (parallel sections are timed as one wall-clock
/// span, not summed per-thread), not CPU time.
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct ProposePhaseNanos {
    pub select: u64,
    pub raw_propose: u64,
    pub merge: u64,
}

#[cfg(feature = "perf-instrumentation")]
pub fn propose_phase_nanos() -> ProposePhaseNanos {
    ProposePhaseNanos {
        select: PHASE_SELECT_NANOS.load(Ordering::Relaxed),
        raw_propose: PHASE_RAW_PROPOSE_NANOS.load(Ordering::Relaxed),
        merge: PHASE_MERGE_NANOS.load(Ordering::Relaxed),
    }
}

#[cfg(not(feature = "perf-instrumentation"))]
pub fn propose_phase_nanos() -> ProposePhaseNanos {
    ProposePhaseNanos::default()
}

/// Reset the counters above (e.g. between template-set arms in a profiling run).
#[cfg(feature = "perf-instrumentation")]
pub fn reset_propose_phase_nanos() {
    PHASE_SELECT_NANOS.store(0, Ordering::Relaxed);
    PHASE_RAW_PROPOSE_NANOS.store(0, Ordering::Relaxed);
    PHASE_MERGE_NANOS.store(0, Ordering::Relaxed);
}

#[cfg(not(feature = "perf-instrumentation"))]
pub fn reset_propose_phase_nanos() {}

/// Reusable context for repeated one-step candidate proposal against one
/// fixed `rules` set across many targets. Exists because
/// `ProposalMode::BondIndexed`'s `TemplateBondIndex` is a pure function of
/// `rules` alone (never of the target molecule) -- building it fresh for
/// every target in a multi-target pool-generation run is pure repeated
/// work. A real pool exporter/driver should construct one
/// `CandidateProposalContext` per rule set and call
/// [`Self::propose_one_step`] once per target, instead of calling the
/// free-standing [`propose_one_step`] function (which is now a
/// single-call compatibility wrapper around exactly this context) in a
/// loop.
pub struct CandidateProposalContext<'a> {
    pub(super) rules: &'a [RetroRule],
    pub(super) bond_index: Option<TemplateBondIndex>,
    pub(super) prepared_rules: crate::chem_env::PreparedRuleSet,
}

impl<'a> CandidateProposalContext<'a> {
    /// `prepare_bond_index: true` builds a `TemplateBondIndex` once, up
    /// front, for reuse across every subsequent [`Self::propose_one_step`]
    /// call -- pass `true` whenever any call against this context will use
    /// `ProposalMode::BondIndexed`. Pass `false` for `Exhaustive`/
    /// `ScorerConditioned`-only usage, so those modes never pay for an
    /// index they'll never use. There is no lazy/implicit index-building
    /// path: a context built with `false` that is then asked to run
    /// `BondIndexed` proposal returns `Err` (see
    /// [`Self::propose_one_step`]), never a silent fallback to
    /// `Exhaustive`.
    pub fn new(rules: &'a [RetroRule], prepare_bond_index: bool) -> Self {
        Self {
            rules,
            bond_index: prepare_bond_index.then(|| TemplateBondIndex::build(rules)),
            prepared_rules: crate::chem_env::PreparedRuleSet::new(rules),
        }
    }

    /// Deterministic one-step candidate proposal: parse `target_smiles`,
    /// select active rules per `config.mode`, apply every active rule, then
    /// canonicalize+merge duplicate precursor-set outcomes. See the module
    /// doc for the important caveat that different `ProposalMode`s produce
    /// different candidate *sets*, not just different orderings.
    ///
    /// `group_id` is stamped onto the returned pool unchanged (see
    /// [`CandidatePool`]'s doc for why it's kept distinct from `target_id`)
    /// -- this function never derives or validates it, since a dataset's
    /// grouping scheme is entirely the caller's concern.
    ///
    /// Returns `Err` if `config.mode` is `ProposalMode::BondIndexed` but
    /// this context was constructed with `prepare_bond_index: false` --
    /// this never silently falls back to `Exhaustive` (a caller that wants
    /// `BondIndexed` and forgot to request the index gets a hard error
    /// naming the fix, not a quietly-different candidate set).
    pub fn propose_one_step(
        &self,
        group_id: &str,
        target_smiles: &str,
        config: &ProposalConfig,
    ) -> anyhow::Result<CandidatePool> {
        let target_mol = mol_from_smiles(target_smiles)?;
        let canonical_target = to_canonical(&target_mol);

        #[cfg(feature = "perf-instrumentation")]
        let t0 = Instant::now();
        let active_rules = select_active_rules(
            &target_mol,
            self.rules,
            &config.mode,
            self.bond_index.as_ref(),
        )?;
        let target_elem_mask = crate::search::elem_mask_from_smiles(&canonical_target);
        let rules_element_filtered_out = active_rules
            .iter()
            .filter(|r| {
                r.rule.required_elements != 0
                    && (target_elem_mask & r.rule.required_elements != r.rule.required_elements)
            })
            .count();
        let rules_attempted = active_rules.len() - rules_element_filtered_out;
        #[cfg(feature = "perf-instrumentation")]
        PHASE_SELECT_NANOS.fetch_add(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);

        #[cfg(feature = "perf-instrumentation")]
        let t1 = Instant::now();
        // Offline candidate-pool generation deliberately doesn't collect
        // spectator-bond or element-accounting diagnostics/gating -- those
        // are search-time (SearchConfig) concerns; this batch API has no
        // equivalent config surface yet.
        let (raw, _ring_diag, _sbl_findings, _gated_out, _element_accounting_gated_out) =
            raw_propose(
                &target_mol,
                &canonical_target,
                &active_rules,
                Some(&self.prepared_rules),
                crate::ring_context::RingContextArgs::default(),
                crate::spectator_bond::SpectatorBondPolicy::Off,
                crate::search::ElementAccountingGatePolicy::Off,
            );
        #[cfg(feature = "perf-instrumentation")]
        PHASE_RAW_PROPOSE_NANOS.fetch_add(t1.elapsed().as_nanos() as u64, Ordering::Relaxed);

        #[cfg(feature = "perf-instrumentation")]
        let t2 = Instant::now();
        let candidates = merge_into_candidates(&canonical_target, &raw)?;
        let duplicate_candidates = raw.len().saturating_sub(candidates.len());
        let raw_counts_by_rank: HashMap<usize, usize> =
            raw.iter().fold(HashMap::new(), |mut counts, candidate| {
                *counts.entry(candidate.original_rank).or_default() += 1;
                counts
            });
        let rule_stats: Vec<RuleCandidateStats> = active_rules
            .iter()
            .enumerate()
            .map(|(source_rank, rule)| {
                let element_eligible = rule.rule.required_elements == 0
                    || (target_elem_mask & rule.rule.required_elements
                        == rule.rule.required_elements);
                RuleCandidateStats {
                    source_rank,
                    rule_name: rule.rule.name.clone(),
                    template_id: rule.rule.template_id.clone(),
                    element_eligible,
                    raw_candidates_generated: raw_counts_by_rank
                        .get(&source_rank)
                        .copied()
                        .unwrap_or(0),
                }
            })
            .collect();
        let producing_rule_ranks: std::collections::HashSet<usize> = rule_stats
            .iter()
            .filter(|rule| rule.raw_candidates_generated > 0)
            .map(|rule| rule.source_rank)
            .collect();
        let rules_producing_candidates = producing_rule_ranks.len();
        let rules_without_candidates = rules_attempted - rules_producing_candidates;
        #[cfg(feature = "perf-instrumentation")]
        PHASE_MERGE_NANOS.fetch_add(t2.elapsed().as_nanos() as u64, Ordering::Relaxed);

        Ok(CandidatePool {
            group_id: group_id.to_string(),
            target_id: canonical_target.clone(),
            target_smiles: canonical_target,
            rule_stats,
            stats: CandidatePoolStats {
                rules_available: self.rules.len(),
                rules_considered: active_rules.len(),
                rules_filtered_out: self.rules.len().saturating_sub(active_rules.len()),
                rules_element_filtered_out,
                rules_attempted,
                rules_producing_candidates,
                rules_without_candidates,
                raw_candidates_generated: raw.len(),
                unique_candidates: candidates.len(),
                duplicate_candidates,
            },
            candidates,
        })
    }
}

/// Single-call compatibility wrapper around [`CandidateProposalContext`]:
/// builds a context sized for exactly this one call (preparing a
/// `TemplateBondIndex` iff `config.mode` is `BondIndexed`) and immediately
/// uses it once. Existing single-target call sites need no changes. A
/// caller proposing candidates for **many** targets against the same
/// `rules` set should build one [`CandidateProposalContext`] instead and
/// call [`CandidateProposalContext::propose_one_step`] per target, so the
/// (target-independent) `TemplateBondIndex` is built once, not once per
/// target.
pub fn propose_one_step(
    group_id: &str,
    target_smiles: &str,
    rules: &[RetroRule],
    config: &ProposalConfig,
) -> anyhow::Result<CandidatePool> {
    let prepare_bond_index = matches!(config.mode, ProposalMode::BondIndexed { .. });
    CandidateProposalContext::new(rules, prepare_bond_index).propose_one_step(
        group_id,
        target_smiles,
        config,
    )
}
