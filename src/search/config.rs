//! `SearchConfig`, input limits and budget validation.

use super::*;

/// Upper bounds applied at the shared search entry point. They are deliberately
/// generous for normal chemistry workloads, but prevent an API caller from
/// turning a single request into an unbounded allocation or search budget.
pub const MAX_TARGET_SMILES_BYTES: usize = 64 * 1024;

pub const MAX_SEARCH_DEPTH: u32 = 64;

pub const MAX_ROUTES: usize = 10_000;

pub const MAX_BEAM_WIDTH: usize = 1_000_000;

pub const MAX_CANDIDATE_TRACE: usize = 1_000_000;

pub const MAX_DIRECT_GENERATOR_PROPOSALS: usize = 1_000;

pub(super) fn validate_search_budget(target_smiles: &str, config: &SearchConfig) -> Result<()> {
    if target_smiles.len() > MAX_TARGET_SMILES_BYTES {
        bail!(
            "resource_exhausted: target SMILES exceeds {} bytes",
            MAX_TARGET_SMILES_BYTES
        );
    }
    if config.max_depth > MAX_SEARCH_DEPTH {
        bail!("resource_exhausted: max_depth exceeds {}", MAX_SEARCH_DEPTH);
    }
    if config.max_routes > MAX_ROUTES {
        bail!("resource_exhausted: max_routes exceeds {}", MAX_ROUTES);
    }
    if config.beam_width > MAX_BEAM_WIDTH {
        bail!("resource_exhausted: beam_width exceeds {}", MAX_BEAM_WIDTH);
    }
    if config.retro_generator_slots > MAX_DIRECT_GENERATOR_PROPOSALS {
        bail!(
            "resource_exhausted: retro_generator_slots exceeds {}",
            MAX_DIRECT_GENERATOR_PROPOSALS
        );
    }
    if config
        .candidate_trace_cap
        .is_some_and(|cap| cap > MAX_CANDIDATE_TRACE)
    {
        bail!(
            "resource_exhausted: candidate_trace_limit exceeds {}",
            MAX_CANDIDATE_TRACE
        );
    }
    Ok(())
}

/// Reject rule weights that would make heap ordering or confidence output
/// non-deterministic. File-backed rules are validated at their parsing
/// boundary too, but `RetroRule` is a public Rust type, so the search entry
/// point must keep the same invariant for programmatic callers.
pub(super) fn validate_rule_weights(rules: &[RetroRule]) -> Result<()> {
    for rule in rules {
        if !rule.weight.is_finite() || rule.weight < 0.0 {
            bail!(
                "invalid_input: template {:?} has invalid frequency weight {} (expected a finite non-negative value)",
                rule.template_id,
                rule.weight
            );
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct SearchConfig {
    pub max_depth: u32,
    pub max_routes: usize,
    /// 0 = unlimited (pure A*). N > 0 = beam search, keep top-N nodes.
    pub beam_width: usize,
    /// Element bitmask (same format as `RetroRule::required_elements`).
    /// Routes whose leaf building blocks contain any forbidden element are dropped.
    /// 0 = no constraint.
    pub forbidden_elements: u64,
    /// Routes are kept only when the union of all leaf BB element masks covers this mask.
    /// 0 = no constraint.
    pub required_element_present: u64,
    /// Print search statistics (nodes expanded, elapsed time) to stderr after search.
    pub verbose: bool,
    /// Bond-center template index (RetroKNN-inspired).
    /// When true, only templates whose SMIRKS bond pairs match bonds present in
    /// the target molecule are tried. Graph-based and fallback rules are always included.
    /// Typically gives ~24% speedup over the full template set with no accuracy loss.
    pub bond_index: bool,
    /// Optional building block price map: canonical SMILES → price per gram.
    /// When Some, route_cost uses these prices; unmatched BBs fall back to SA Score.
    /// When None, route_cost uses SA Score for all BBs.
    pub bb_price_map: Option<std::collections::HashMap<String, f64>>,
    /// Custom molecule value estimator for the A* heuristic.
    /// None = use `SaScoreEstimator` (default SA Score-based behaviour).
    pub value_estimator: Option<std::sync::Arc<dyn MoleculeValueEstimator>>,
    /// Custom reaction prior for template scoring.
    /// None = use `FrequencyPrior` (log-frequency weighting, same as pre-v0.9 behaviour).
    pub reaction_prior: Option<std::sync::Arc<dyn ReactionPrior>>,
    /// Optional direct precursor generator. Its checked proposals are merged
    /// into the normal frontier only when this is explicitly configured;
    /// native rule proposals, validation, and stock semantics remain intact.
    pub retro_generator: Option<std::sync::Arc<dyn RetroGenerator>>,
    /// Extra beam capacity for direct-generator candidates in staged retry.
    /// Native top-beam candidates are retained first, so generator output
    /// cannot evict an established native candidate when this is nonzero.
    /// Zero preserves the ordinary mixed-beam behavior.
    pub retro_generator_slots: usize,
    /// Optional template metadata sidecar (`--template-metadata` / Python
    /// `template_metadata_path`), keyed by `RetroRule::template_id`. When Some,
    /// matching steps get `evidence` populated in post-processing; unmatched
    /// templates are left as `None` -- nothing is fabricated. `None` (the
    /// default) reproduces pre-existing search behaviour exactly.
    pub template_metadata: Option<std::collections::HashMap<String, TemplateMetadataEntry>>,
    /// Phase B: ONNX template relevance scorer (CLI/Python only, not WASM).
    /// When Some, pre-filters rules to top-K most relevant before SMARTS matching.
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    pub nn_scorer: Option<std::sync::Arc<crate::scorer::nn::TemplateScorer>>,
    /// Ring-context safety guard configuration (Issue #72). `Disabled` (the
    /// default) reproduces pre-existing behaviour exactly -- extracted
    /// templates are applied via the unmodified legacy `apply_retro` path,
    /// no sidecar is required. `Guarded` always carries a loaded guard
    /// alongside its enforcement policy; "enforce without a guard" is not a
    /// state this type can represent.
    pub ring_context: crate::ring_context::RingContextConfig,
    /// Competitive-diagnostics program, Phase 1B: when `Some(cap)`, collect
    /// up to `cap` per-candidate trace records (`CrowdOutDiagnostics::candidate_trace`)
    /// across the whole search, in first-generated (deterministic) order.
    /// `None` (the default) collects nothing -- zero extra allocation or
    /// bookkeeping beyond the always-on aggregate counters. Offline
    /// diagnostic use only (CLI `--candidate-trace-limit`); does not affect
    /// which candidates are expanded, scored, kept, or in what order.
    pub candidate_trace_cap: Option<usize>,
    /// Ordering-only LightGBM candidate reranker (Issue #101 Task 35).
    /// `None` (the default) reproduces this crate's legacy
    /// `template_bonus`/`reaction_prior` ordering byte-for-byte -- see
    /// `reranker_rank_bonuses`' doc for exactly how a `Some` value changes
    /// step-cost bonuses. "Ordering-only" is precise at the single-
    /// expansion level: for one node, the reranker never adds, drops, or
    /// merges a `RetroEntry` -- the same raw proposals become the same set
    /// of children either way, just under different `step_cost`s. It is
    /// NOT a claim that the whole search explores the identical candidate
    /// set end to end under a nonzero `beam_width`: a changed `step_cost`
    /// changes `f() = g + h`, which changes which open nodes `beam_prune`
    /// evicts, which changes which of THEIR children ever get proposed at
    /// all deeper in the tree. That's the intended mechanism (it's how a
    /// reranker can fix beam-width crowd-out), not a bug -- just don't
    /// read "ordering-only" as "identical search tree regardless of beam
    /// width," which it isn't and was never meant to be.
    pub reranker: Option<std::sync::Arc<dyn crate::candidate::CandidateReranker>>,
    /// Issue #128 diagnostic instrument: when `true`, accumulate
    /// [`CrowdOutDiagnostics::retro_expansion_wall_time_us`] on every
    /// retro-cache-miss expansion. `false` (the default) leaves that field
    /// at `0` -- wall-clock timing is inherently non-deterministic across
    /// repeated runs (unlike every other `CrowdOutDiagnostics` field, which
    /// is a pure count), so it must stay opt-in: `crowd_out_diagnostics_
    /// are_deterministic_across_repeated_runs` and
    /// `wrapper_matches_unlimited_control_exactly` both assert
    /// byte-identical `CrowdOutDiagnostics` JSON for identical inputs, and
    /// neither opts in, so both stay unaffected. Offline diagnostic use
    /// only (no CLI flag yet -- construct `SearchConfig` directly); never
    /// changes which candidates are expanded, scored, kept, or in what
    /// order. No-op on `wasm32` (`std::time::Instant::now()` is
    /// unavailable there) -- the field stays `0` regardless of this flag on
    /// that target.
    pub timing_diagnostics: bool,
    /// Opt-in (default [`SpectatorBondPolicy::Off`]), same rationale as
    /// [`Self::timing_diagnostics`] but for cost rather than
    /// non-determinism: `spectator_bond::detect_case_a`/`detect_case_b`
    /// run real SMARTS matching (and, for Case B, a BFS) per
    /// `(target, rule)` pair on every retro-cache-miss expansion -- real
    /// work, not a free counter increment, so it must stay opt-in like the
    /// existing `CrowdOutDiagnostics` fields that aren't pure counts.
    /// `DiagnosticsOnly` appends every finding either detector returns to
    /// [`CrowdOutDiagnostics::spectator_bond_loss_findings`] verbatim,
    /// never filtering which candidates the search itself considers.
    /// `Gated` additionally excludes candidates
    /// [`crate::spectator_bond::gate_candidates`] resolves with confidence
    /// (v1 scope: `#`-free rules only -- see
    /// `docs/design/spectator-bond-fail-closed-gating-v0.md`), recording
    /// each exclusion in
    /// [`CrowdOutDiagnostics::spectator_bond_gated_out`]. `Off` (the
    /// default) reproduces this field's own pre-existing empty-`Vec`
    /// behavior exactly, byte-for-byte, matching `timing_diagnostics`'s
    /// own determinism-test precedent.
    pub spectator_bond_policy: SpectatorBondPolicy,
    /// Opt-in (default [`ElementAccountingGatePolicy::Off`]), an
    /// independent axis from `spectator_bond_policy` above -- never folded
    /// together, same "never one label for two orthogonal axes" rule this
    /// codebase already applies to `ring_context_policy` vs.
    /// `spectator_bond_policy` (`docs/design/candidate-time-element-
    /// accounting-gate-v0.md` §5). `Off` (the default) reproduces
    /// pre-existing behavior exactly, byte-for-byte -- every candidate's
    /// `element_accounting_gate` is set to `NotEvaluable` without ever
    /// calling `step_element_accounting`, so no parse cost is paid on the
    /// default path. `DiagnosticsOnly` computes and attaches the real
    /// verdict to every candidate but never excludes one. `Gated`
    /// additionally excludes candidates
    /// [`crate::candidate::ElementAccountingGateVerdict::Rejected`],
    /// recording each exclusion in
    /// [`CrowdOutDiagnostics::element_accounting_gated_out`]. Evaluated
    /// after `spectator_bond_policy`'s own gating, so that mechanism's
    /// candidate set and diagnostics are unaffected by this one existing.
    /// Exposed by the native CLI, Python, and WASM base-policy surfaces. The
    /// native CLI additionally offers integrity-triggered two-pass
    /// orchestration without changing this enum.
    pub element_accounting_policy: ElementAccountingGatePolicy,
    /// Diversity-reserved beam (ROADMAP Item 4, issue #101,
    /// `docs/design/diversity-reserved-beam-v0.md`) -- an independent
    /// axis from `spectator_bond_policy` above, never combined into one
    /// label (same "orthogonal policies" rule this codebase already
    /// applies to `ring_context`). `Off` (the default) reproduces
    /// `beam_prune`'s pre-existing pure-top-K-by-score behavior exactly,
    /// byte-for-byte, with zero extra computation. `DiagnosticsOnly`
    /// computes what `Active` would additionally keep
    /// (`CrowdOutDiagnostics::beam_diversity_stats`) but never changes
    /// which nodes survive pruning. `Active` reserves
    /// `beam_diversity_slots` beam slots for family diversity instead of
    /// pure score. Not yet exposed on any CLI/Python/WASM surface
    /// and exposed by the native CLI, Python, and WASM base-policy surfaces.
    /// The native CLI additionally offers score-first, beam-exhaustion retry
    /// orchestration without changing this enum.
    pub beam_diversity_policy: BeamDiversityPolicy,
    /// Beam slots reserved for family diversity under `DiagnosticsOnly`/
    /// `Active` (design doc §6); ignored under `Off`. Clamped to
    /// `beam_width` inside `select_beam_survivors` -- never panics if set
    /// larger.
    pub beam_diversity_slots: usize,
    /// Opt-in same-parent cross-template deduplication. Default false
    /// preserves provenance-rich historical behavior.
    pub cross_template_dedup: bool,
    /// AiZynthFinder `exclude_target_from_stock` parity (opt-in, default
    /// `false`). When `true`, the root target is never treated as a stock
    /// terminal, even when its standardized canonical SMILES is in the
    /// stock: the search therefore never returns the depth-0 "buy it"
    /// route and every returned route synthesizes the target. Precursor
    /// stock identity is unchanged. `false` reproduces the historical
    /// behavior byte-for-byte.
    pub exclude_target_from_stock: bool,
    /// Deterministic expansion budget (Syntheseus `limit_iterations` /
    /// AiZynthFinder `iteration_limit` parity). When `Some(n)`, the search
    /// stops before its `n + 1`-th frontier expansion with
    /// [`SearchStats::expansion_limit_reached`] set (termination stays
    /// [`SearchTermination::Completed`] so the public enum is unchanged);
    /// routes accepted so far are returned. Unlike a wall-clock deadline this is reproducible
    /// across machines and load. `None` (default) is unlimited.
    pub max_expansions: Option<u64>,
    /// ASKCOS "banned chemicals" parity: molecules (standardized canonical
    /// SMILES, i.e. the stock-identity policy -- build with
    /// [`banned_molecule_set`]) that may never appear as a precursor
    /// anywhere in a route. Candidates containing one are removed at
    /// proposal time, before scoring, so they neither enter the frontier
    /// nor consume beam slots. `None` (default) bans nothing.
    pub banned_molecules: Option<std::sync::Arc<std::collections::HashSet<String>>>,
    /// ASKCOS `max_branching` / AiZynthFinder `cutoff_number` parity: keep
    /// at most this many distinct precursor sets per expanded molecule,
    /// choosing the lowest search step cost (ties: proposal order). Every
    /// source template of a kept precursor set is retained, so provenance is
    /// never split. Applied once per unique intermediate, before the child
    /// loop. `None` (default) keeps every proposal.
    pub max_branching: Option<usize>,
    /// SynPlanner `max_tree_size` parity: stop once this many search nodes
    /// (root plus every generated child) exist, bounding frontier memory
    /// deterministically. The limit is never exceeded; routes accepted so
    /// far are returned and [`SearchStats::tree_size_limit_reached`] is set.
    /// `None` (default) is unlimited.
    pub max_tree_size: Option<u64>,
    /// SynPlanner `use_priority` parity: template IDs or rule names whose
    /// proposals are tried ahead of their siblings. In each expansion, a
    /// matching candidate's step cost is lowered to the cheapest sibling's
    /// step cost, so it is never ordered behind a sibling and survives
    /// `max_branching`/beam pruning as well as the cheapest one does. This
    /// changes route `score` for promoted steps (like any ordering prior);
    /// it never adds candidates. SynPlanner's repeated application to a
    /// fixpoint (`priority_rule_multiapplication`) is not implemented.
    /// `None` (default) promotes nothing.
    pub priority_templates: Option<std::sync::Arc<std::collections::HashSet<String>>>,
    /// Route-level eligibility policy, evaluated inside the search at its
    /// route-acceptance boundary rather than by the caller afterwards
    /// (issue #296, item 1). A rejected complete route does not consume one
    /// of the `max_routes` slots: the search keeps exploring until it has
    /// `max_routes` *eligible* routes or a budget stops it, so a constraint
    /// no longer silently costs the caller routes the search would have
    /// found next. [`crate::constraints::RouteConstraints::default()`] (the
    /// default) accepts every route and reproduces pre-existing behavior
    /// exactly, byte-for-byte -- the gate is skipped entirely.
    ///
    /// `forbidden_elements`/`required_elements` here are merged with this
    /// config's own `forbidden_elements`/`required_element_present` masks
    /// (see [`SearchConfig::effective_route_constraints`]), so the element
    /// policy benefits from in-search evaluation without any caller change.
    pub route_constraints: crate::constraints::RouteConstraints,
}

/// Build a [`SearchConfig::banned_molecules`] set from SMILES, applying the
/// exact stock-identity policy (standardize, then canonicalize) so a ban
/// matches the same molecule a stock lookup would. Blank lines and `#`
/// comments are ignored; the first whitespace-separated token of a line is
/// the SMILES. Any unparseable SMILES is an error rather than a silently
/// ineffective ban.
pub fn banned_molecule_set<'a>(
    smiles: impl IntoIterator<Item = &'a str>,
) -> Result<std::collections::HashSet<String>> {
    let mut set = std::collections::HashSet::new();
    for line in smiles {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let token = line.split_whitespace().next().unwrap_or(line);
        let key = crate::chem_env::canonical_stock_identity_from_smiles(token)
            .with_context(|| format!("invalid banned molecule {token:?}"))?;
        set.insert(key);
    }
    Ok(set)
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            max_depth: 5,
            max_routes: 5,
            beam_width: 0,
            forbidden_elements: 0,
            required_element_present: 0,
            verbose: false,
            bond_index: false,
            bb_price_map: None,
            value_estimator: None,
            reaction_prior: None,
            retro_generator: None,
            retro_generator_slots: 0,
            template_metadata: None,
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            nn_scorer: None,
            ring_context: crate::ring_context::RingContextConfig::Disabled,
            candidate_trace_cap: None,
            reranker: None,
            timing_diagnostics: false,
            spectator_bond_policy: SpectatorBondPolicy::Off,
            element_accounting_policy: ElementAccountingGatePolicy::Off,
            beam_diversity_policy: BeamDiversityPolicy::Off,
            beam_diversity_slots: 0,
            cross_template_dedup: false,
            exclude_target_from_stock: false,
            max_expansions: None,
            banned_molecules: None,
            max_branching: None,
            max_tree_size: None,
            priority_templates: None,
            route_constraints: crate::constraints::RouteConstraints::default(),
        }
    }
}

impl SearchConfig {
    /// The route policy the search actually enforces: `route_constraints`
    /// with this config's own element masks folded in. Keeping the merge
    /// here means the element policy is evaluated at the same acceptance
    /// boundary as every other clause, and that a caller which only sets
    /// `forbidden_elements`/`required_element_present` (the CLI's
    /// `--avoid-elements`/`--require-elements`, the MCP tool's
    /// `avoid_elements`/`require_elements`) gets in-search evaluation for
    /// free.
    pub fn effective_route_constraints(&self) -> crate::constraints::RouteConstraints {
        let mut constraints = self.route_constraints.clone();
        constraints.forbidden_elements |= self.forbidden_elements;
        constraints.required_elements |= self.required_element_present;
        constraints
    }

    /// Stable label for the search strategy selected by `beam_width`.
    /// `a_star` is the unlimited frontier; a positive width selects `beam`.
    pub const fn strategy_name(&self) -> &'static str {
        if self.beam_width == 0 {
            "a_star"
        } else {
            "beam"
        }
    }

    /// What this configuration guarantees about route cost, as a stable label.
    ///
    /// Currently always `"none"`: neither strategy guarantees that the first
    /// route (or the best of the returned routes) has the lowest `score`.
    /// `a_star` explores without a beam but its default heuristic is not a
    /// lower bound on remaining cost (see [`crate::score::heuristic`]);
    /// `beam` additionally prunes. `strategy_name()` says how the frontier is
    /// managed, this says what that buys, so they are separate. A future mode
    /// with a proven lower-bound heuristic would return a different label
    /// here rather than reuse `"none"`.
    pub const fn optimality(&self) -> &'static str {
        "none"
    }
}

/// Per-node NN template ranking (Phase D). `None` when no scorer is configured,
/// and always `None` on WASM / without the `nn-scoring` feature — callers must
/// fall back to `ranked_rules`/`bond_idx`, preserving the existing WASM
/// frequency/bond-index-only retrieval path unchanged.
#[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
pub(super) fn nn_rank<'a>(
    config: &SearchConfig,
    rules: &'a [RetroRule],
    smiles: &str,
) -> Option<Vec<&'a RetroRule>> {
    config.nn_scorer.as_ref().map(|sc| {
        sc.top_k_indices(smiles, rules.len())
            .into_iter()
            .filter_map(|i| rules.get(i))
            .collect()
    })
}

#[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
pub(super) fn nn_rank<'a>(
    _config: &SearchConfig,
    _rules: &'a [RetroRule],
    _smiles: &str,
) -> Option<Vec<&'a RetroRule>> {
    None
}
