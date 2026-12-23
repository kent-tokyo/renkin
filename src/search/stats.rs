//! Search statistics and diagnostics.

use super::*;

/// Statistics returned alongside routes from [`find_routes`].
#[derive(Debug, Default, Serialize)]
pub struct SearchStats {
    pub nodes_expanded: u64,
    pub max_depth_reached: bool,
    pub beam_limit_hit: bool,
    /// Total template-molecule matches across all expansions.
    pub matched_templates: u64,
    /// Total building-block hits seen in node frontiers.
    pub stock_hits: u64,
    /// Stock-membership lookup accounting for the per-search memoization.
    /// This is diagnostic-only and does not affect search ordering.
    pub stock_lookup_diagnostics: StockLookupDiagnostics,
    /// retro_cache hits (same intermediate seen before → O(1) reuse).
    pub retro_cache_hits: u64,
    /// retro_cache misses (new intermediate → full apply_retro run).
    pub retro_cache_misses: u64,
    /// Ring-context safety guard counters (Issue #72), accumulated across
    /// every extracted-template application in this search. All-zero
    /// unless `SearchConfig::ring_context_policy` is not `Disabled`.
    pub ring_context_diagnostics: crate::ring_context::RingContextDiagnostics,
    /// Acceptance-boundary rejections of structurally invalid completed
    /// routes (RENKIN Bridge PR1). Always accumulated, independent of
    /// `--search-diagnostics`.
    pub route_integrity: RouteIntegrityDiagnostics,
    /// Beam/crowd-out diagnostics (Issue #101). Always accumulated (the
    /// bookkeeping cost is a handful of integer ops at points the search
    /// loop already visits); the CLI only *surfaces* this behind
    /// `--search-diagnostics` so default JSON output is unchanged.
    pub crowd_out: CrowdOutDiagnostics,
    /// Issue #101 Task 35: number of expansions where the configured
    /// reranker failed (model/table already loaded, but `score_pool`
    /// erred on this pool) and this search fell back to legacy ordering
    /// for the remainder of the run. Always `0` when `SearchConfig::reranker`
    /// is `None`. Expected to be `0` even when a reranker is configured --
    /// a nonzero value means a mixed-mode run (part reranked, part legacy)
    /// happened and should be investigated, not silently accepted.
    pub reranker_failures: u64,
    /// First-route receipt (Syntheseus "calls to first solution" parity):
    /// frontier expansions performed before the first route passed the
    /// acceptance boundary. `None` when no route was accepted. Deterministic
    /// for identical inputs. Later post-search filters (element constraints,
    /// CLI constraint files) can still drop that route; this records the
    /// search-time event, not the final output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_route_nodes_expanded: Option<u64>,
    /// Retro-expansion calls (retro-cache misses: one rule-set application
    /// per unique intermediate, the analogue of Syntheseus's reaction-model
    /// calls) made before the first accepted route. `None` when no route
    /// was accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_route_expansion_calls: Option<u64>,
    /// Wall-clock microseconds from search start to the first accepted
    /// route (native targets only; always `None` on wasm32). Never
    /// serialized with the stats, so stats JSON stays deterministic;
    /// callers surface it explicitly.
    #[serde(skip)]
    pub first_route_elapsed_us: Option<u64>,
    /// Raw one-step candidates removed because a precursor is in
    /// `SearchConfig::banned_molecules` (counted once per unique expanded
    /// intermediate). Always `0` without a ban list.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub banned_precursor_candidates: u64,
    /// Expansion entries dropped by `SearchConfig::max_branching` (counted
    /// once per unique expanded intermediate). Always `0` without a cap.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub branching_pruned_candidates: u64,
    /// `true` when the search stopped because `SearchConfig::max_expansions`
    /// was exhausted (another expansion was about to start). Deterministic.
    /// Reported here rather than as a new [`SearchTermination`] variant so
    /// that public enum stays unchanged for downstream exhaustive matches;
    /// `termination` remains `Completed` in this case.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub expansion_limit_reached: bool,
    /// `true` when the search stopped because `SearchConfig::max_tree_size`
    /// search nodes had been generated. Deterministic; `termination`
    /// remains `Completed`, as for `expansion_limit_reached`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tree_size_limit_reached: bool,
    /// Search nodes generated (root plus every child pushed onto the
    /// frontier). Not serialized with the stats, so existing stats JSON is
    /// unchanged; surfaced explicitly by callers that report tree size.
    #[serde(skip)]
    pub nodes_generated: u64,
    /// Expansion entries whose cost was lowered by
    /// `SearchConfig::priority_templates` (once per unique intermediate).
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub priority_candidates_promoted: u64,
    /// Complete, structurally valid routes the in-search route-constraint
    /// gate rejected (issue #296). All-zero -- and omitted from JSON --
    /// without constraints. A nonzero count with an empty route set is how
    /// a caller tells "no eligible route within this budget" apart from
    /// "no route exists at all".
    #[serde(skip_serializing_if = "RouteConstraintDiagnostics::is_empty")]
    pub route_constraints: RouteConstraintDiagnostics,
}

/// Counts of complete routes rejected by
/// [`SearchConfig::route_constraints`], per clause. Pure counts, so this is
/// deterministic for identical inputs like every other diagnostic here.
#[derive(Debug, Default, Serialize)]
pub struct RouteConstraintDiagnostics {
    /// Total complete routes rejected by the gate.
    pub rejected: u64,
    /// Rejections keyed by the clause that was binding
    /// ([`crate::constraints::RouteConstraintRejection::as_str`]). Sorted,
    /// so the serialized form is stable.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub by_clause: std::collections::BTreeMap<&'static str, u64>,
}

impl RouteConstraintDiagnostics {
    /// `true` when the gate never rejected anything (including when no
    /// constraints were configured at all).
    pub fn is_empty(&self) -> bool {
        self.rejected == 0 && self.by_clause.is_empty()
    }

    pub(super) fn record(&mut self, clause: crate::constraints::RouteConstraintRejection) {
        self.rejected += 1;
        *self.by_clause.entry(clause.as_str()).or_insert(0) += 1;
    }
}

pub(super) fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// Counts stock-membership lookups and memoization reuse within one search.
#[derive(Debug, Default, Serialize)]
pub struct StockLookupDiagnostics {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub positive_results: u64,
    pub negative_results: u64,
}

/// Stable component contract for exploration experiments (ROADMAP Phase 3A).
///
/// This is descriptive metadata only: it does not alter proposal generation,
/// inventory membership, search ordering, scoring, or trace collection. A
/// benchmark can persist this contract alongside its metrics so A*, beam, and
/// future coverage runs are compared only when they used the same component
/// boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ExplorationContract {
    pub schema_version: u32,
    pub proposer: &'static str,
    pub inventory: &'static str,
    pub search: &'static str,
    pub scorer: &'static str,
    pub trace: &'static str,
}

/// Current schema version for [`ExplorationContract`].
pub const EXPLORATION_CONTRACT_SCHEMA_VERSION: u32 = 1;

/// Return the component boundaries used by the current exploration engine.
pub const fn exploration_contract() -> ExplorationContract {
    ExplorationContract {
        schema_version: EXPLORATION_CONTRACT_SCHEMA_VERSION,
        proposer: "candidate::raw_propose",
        inventory: "chem_env::ChemEnv",
        search: "search::find_routes",
        scorer: "search::route_cost + reaction_prior",
        trace: "SearchStats::crowd_out.candidate_trace",
    }
}

/// Human-readable "why no route was found" diagnosis for a zero-route
/// search: likely causes plus actionable suggestions, derived from
/// `stats`/`max_depth`. Shared by the `renkin` CLI and the `find_routes`
/// Python binding's empty-route JSON output -- moved here (from the CLI
/// binary, where it originated) so both can call it, since `src/python.rs`
/// is part of this library crate and cannot reach a function defined only
/// in the `renkin` binary crate.
pub fn diagnose(stats: &SearchStats, max_depth: u32) -> (Vec<&'static str>, Vec<String>) {
    let mut causes: Vec<&'static str> = Vec::new();
    let mut suggestions: Vec<String> = Vec::new();
    if stats.stock_hits == 0 {
        causes.push("no matching building block in stock");
        suggestions.push("add a custom stock file with --building-blocks".to_string());
    }
    if stats.max_depth_reached {
        causes.push("search depth exhausted");
        suggestions.push(format!("try --depth {}", max_depth + 2));
    }
    if stats.beam_limit_hit {
        causes.push("beam width too narrow — candidates were pruned");
        suggestions.push("try --beam-width 200".to_string());
    }
    if stats.matched_templates < 5 {
        causes.push("few or no templates matched the target");
        suggestions.push("try --templates data/templates_extracted_50000.smi".to_string());
    }
    if stats.route_integrity.routes_rejected > 0 {
        causes.push(
            "completed candidate route(s) failed the structural-integrity check and were discarded",
        );
        suggestions.push(format!(
            "{} candidate route(s) were rejected (unaccounted_target_element={}, cycle={}, disconnected={}, unparseable_smiles={}, empty_precursor_list={}, root_mismatch={})",
            stats.route_integrity.routes_rejected,
            stats.route_integrity.unaccounted_target_element,
            stats.route_integrity.cycle,
            stats.route_integrity.disconnected,
            stats.route_integrity.unparseable_smiles,
            stats.route_integrity.empty_precursor_list,
            stats.route_integrity.root_mismatch,
        ));
    }
    (causes, suggestions)
}

/// Diagnostics-only counters (Issue #101): computing these does not change
/// which candidates are expanded, scored, kept, or in what order --- only
/// bookkeeping is added at points [`find_routes`] already visits. Not used
/// by ranking or pruning itself.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CrowdOutDiagnostics {
    /// Direct-generator proposals and the reasons they did not enter the
    /// candidate frontier. These counters are diagnostics-only and never
    /// change admission or ordering.
    pub direct_generator_proposals: u64,
    pub direct_generator_admitted: u64,
    pub direct_generator_integrity_rejected: u64,
    pub direct_generator_parse_rejected: u64,
    pub direct_generator_same_target_rejected: u64,
    /// Number of times [`beam_prune`] actually truncated the open-node heap.
    pub beam_prune_invocations: u64,
    /// Total nodes evicted across all `beam_prune` invocations.
    pub candidates_evicted_total: u64,
    /// Lowest f() = g + h (best/most-promising, since lower is better)
    /// among all ever-evicted nodes, aggregated across every `beam_prune`
    /// call in this search. `None` if nothing was ever evicted. Because g
    /// grows with depth, this running minimum usually comes from an early
    /// (shallow, cheap) prune -- it is *not* comparable to
    /// `final_beam_boundary_f` (a single later invocation) to judge "how
    /// close" a miss was; use `beam_prune`'s per-call return value for that
    /// within one invocation.
    pub evicted_f_min: Option<f64>,
    /// Highest (worst) f() among all ever-evicted nodes, same
    /// cross-invocation aggregation as `evicted_f_min`.
    pub evicted_f_max: Option<f64>,
    /// f() of the worst node still retained after the *final* `beam_prune`
    /// call in this search -- the beam's closing cutoff score, one number
    /// from one invocation (not an aggregate).
    pub final_beam_boundary_f: Option<f64>,
    /// Sum of `active_rules.len()` across every retro-cache-miss expansion
    /// (unique intermediates only -- a cache hit reuses a prior expansion's
    /// proposals without re-attempting any rule). Counts *RetroRule entries
    /// attempted*, not concrete SMIRKS applications: a single hash-atom
    /// `RetroRule` can internally try several `[#N]`-variant SMIRKS strings
    /// inside `apply_retro` (see `chem_env::expand_hash_atom_variants`), so
    /// this is a lower bound on raw SMIRKS-match attempts, and must not be
    /// read as a logical-template count (already-expanded variants are
    /// separate `RetroRule` entries in `rules`, same as `matched_templates`).
    pub rules_attempted_total: u64,
    /// Number of unique bond-index candidates collected before the required
    /// element filter, summed across cache-miss expansions.
    pub bond_index_candidates_before_element_filter: u64,
    /// Number of unique bond-index candidates remaining after the required
    /// element filter, summed across cache-miss expansions.
    pub bond_index_candidates_after_element_filter: u64,
    /// Number of cache-miss expansions where bond-index retrieval returned
    /// no rules and the search retried against the complete rule set. This
    /// is a coverage fallback only; non-empty indexed retrieval is unchanged.
    pub bond_index_empty_fallbacks: u64,
    /// Number of cache-miss expansions where the indexed rule set produced
    /// zero or one proposal and the complete rule set was retried. The field
    /// name is retained for diagnostics-schema compatibility.
    pub bond_index_no_proposal_fallbacks: u64,
    /// Cumulative wall-clock microseconds spent inside the retro-cache-miss
    /// expansion block (rule matching/candidate generation via
    /// `candidate::raw_propose`, plus its NN-reranking and dedup-counting
    /// overhead) -- i.e. the same "unique intermediates only" population as
    /// [`Self::rules_attempted_total`], but timed instead of counted.
    /// Diagnostic instrument for Issue #128 (search dramatically slower
    /// per-node than the Phase 31 baseline, root cause unconfirmed): that
    /// issue's own bisection plan needed a wall-clock-noise-resistant signal
    /// -- comparing two full runs' total elapsed time on a shared,
    /// non-dedicated machine was already tried and found too noisy to
    /// isolate a cause (see the issue's own comment). This field instead
    /// answers "what fraction of one run's own total time is spent in
    /// rule-matching/candidate-generation" from a *single* run, which
    /// doesn't depend on comparing absolute durations across runs. `0`
    /// unless [`SearchConfig::timing_diagnostics`] is `true` -- see that
    /// field's own doc for why this one specific field must stay opt-in
    /// (wall-clock timing is inherently non-deterministic, unlike every
    /// other field here). Also always `0` on `wasm32` regardless of that
    /// flag (`std::time::Instant::now()` is unavailable there, matching
    /// this function's own existing `#[cfg(not(target_arch = "wasm32"))]`
    /// `t0`/`nodes_popped` timing, which has the same restriction).
    pub retro_expansion_wall_time_us: u64,
    /// Wall-clock microseconds spent inside `candidate::raw_propose`, kept
    /// separate from the surrounding expansion block. Opt-in with
    /// `SearchConfig::timing_diagnostics`.
    pub retro_proposal_wall_time_us: u64,
    /// Wall-clock microseconds spent materializing, scoring, and counting
    /// the proposal pool after `raw_propose`. Opt-in with
    /// `SearchConfig::timing_diagnostics`.
    pub candidate_postprocess_wall_time_us: u64,
    /// Wall-clock microseconds spent converting raw proposals into retained
    /// entries. Opt-in with `SearchConfig::timing_diagnostics`.
    pub candidate_materialization_wall_time_us: u64,
    /// Wall-clock microseconds spent in the parallel default SA precompute.
    /// Opt-in with `SearchConfig::timing_diagnostics`.
    pub candidate_precompute_wall_time_us: u64,
    /// Number of unique non-stock precursor molecules submitted to the
    /// parallel default SA precompute. Diagnostic-only.
    pub sa_precompute_molecules: u64,
    /// Wall-clock microseconds spent calculating candidate dedup counts.
    /// Opt-in with `SearchConfig::timing_diagnostics`.
    pub candidate_dedup_wall_time_us: u64,
    /// Every [`crate::spectator_bond::SpectatorBondLossFinding`] detected
    /// across every retro-cache-miss expansion in this search -- always
    /// empty unless [`SearchConfig::spectator_bond_policy`] is
    /// `DiagnosticsOnly` or `Gated` (see that field's own doc for why this
    /// one, like `retro_expansion_wall_time_us`, must stay opt-in rather
    /// than unconditional like this struct's pure-count fields). Recorded
    /// identically under both policies -- policy only changes whether a
    /// confident finding also excludes its candidate (see
    /// [`Self::spectator_bond_gated_out`]), never which findings are
    /// detected.
    pub spectator_bond_loss_findings: Vec<crate::spectator_bond::SpectatorBondLossFinding>,
    /// Every candidate [`SearchConfig::spectator_bond_policy`]'s `Gated`
    /// setting actually excluded from the search, with the finding(s) that
    /// justified it -- always empty unless the policy is `Gated`. An
    /// exclusion is never silent: this is its trail even though the
    /// candidate itself no longer appears anywhere else in this run.
    pub spectator_bond_gated_out: Vec<crate::spectator_bond::GatedCandidateRecord>,
    /// Every candidate [`SearchConfig::element_accounting_policy`]'s
    /// `Gated` setting actually excluded from the search, with the target/
    /// precursor SMILES that justified it -- always empty unless the
    /// policy is `Gated`. An independent axis from
    /// `spectator_bond_gated_out` above, never conflated with it (same
    /// "never one label for two orthogonal axes" rule this codebase
    /// already applies to `ring_context_policy` vs. `spectator_bond_policy`).
    pub element_accounting_gated_out: Vec<crate::candidate::ElementAccountingGatedCandidateRecord>,
    /// Diversity-reserved beam (Issue #101,
    /// `docs/design/diversity-reserved-beam-v0.md`), accumulated across
    /// every `beam_prune` call in this search -- always default/empty
    /// unless [`SearchConfig::beam_diversity_policy`] is `DiagnosticsOnly`
    /// or `Active`. An independent axis from `spectator_bond_gated_out`
    /// above, never conflated with it.
    pub beam_diversity_stats: DiversityReservationStats,
    /// Same-parent proposals from *different* templates whose precursor
    /// SMILES multiset (sorted) is identical -- these push distinct heap
    /// nodes that would collapse to the same downstream synthesis state.
    /// Diagnostics-only: this count does not merge or drop any node.
    pub cross_template_duplicate_precursor_signatures: u64,
    /// Frontier entries confirmed in stock, counted the same way as
    /// [`SearchStats::stock_hits`] (kept alongside `non_stock_candidates`
    /// so the terminal/open ratio doesn't need re-deriving elsewhere).
    pub stock_terminal_candidates: u64,
    /// Frontier entries NOT in stock -- still-open synthesis lines.
    pub non_stock_candidates: u64,
    /// Depth → (nodes expanded at that depth, children produced from them).
    /// `children_produced / nodes_expanded` at a given depth is that
    /// depth's mean branching factor. `BTreeMap` for deterministic
    /// (depth-ordered) JSON output.
    pub branching_by_depth: std::collections::BTreeMap<u32, DepthBranching>,
    /// Sum of raw proposals across every expansion, before any collapsing
    /// by precursor-set identity. Equal to [`SearchStats::matched_templates`]
    /// (same underlying count, named here for self-containment within this
    /// diagnostics block) -- included so a reader doesn't have to
    /// cross-reference the parent struct to get the "before" side of the
    /// two dedup counts below.
    pub candidates_generated_before_dedup: u64,
    /// Sum, across every expansion, of the number of *distinct*
    /// `(template_id, sorted precursor multiset)` pairs among that
    /// expansion's proposals -- i.e. what would remain if only exact
    /// same-template repeats (e.g. a symmetric template matching two
    /// equivalent sites and re-deriving the same precursor set) collapsed.
    /// Diagnostics-only: nothing is actually collapsed; `find_routes` still
    /// pushes one heap node per raw proposal.
    pub candidates_after_same_template_dedup: u64,
    /// Sum, across every expansion, of the number of *distinct* sorted
    /// precursor multisets among that expansion's proposals, regardless of
    /// which template produced them -- what would remain under a
    /// same-parent cross-template dedup (Phase 1E candidate #1). Always
    /// `<= candidates_after_same_template_dedup`. Diagnostics-only.
    pub candidates_after_cross_template_dedup: u64,
    /// Per-candidate trace records (competitive-diagnostics program, Phase
    /// 1B), collected only when [`SearchConfig::candidate_trace_cap`] is
    /// `Some` -- empty by default, zero collection cost when the cap is
    /// `None`. Bounded by that cap, filled in first-generated order
    /// (deterministic, not sampled).
    pub candidate_trace: Vec<CandidateTraceRecord>,
}

/// One depth's branching-factor accumulator; see
/// [`CrowdOutDiagnostics::branching_by_depth`].
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct DepthBranching {
    pub nodes_expanded: u64,
    pub children_produced: u64,
}

/// Where a template originated (competitive-diagnostics program, Phase 1B).
/// Derived read-only from `RetroRule::template_id`/`smirks`; does not
/// require any change to rule loading or application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateProvenance {
    /// `template_id` starts with `rule:` -- a hand-crafted rule.
    Handcrafted,
    /// Extracted template (`smirks-sha256:` id) whose SMIRKS contains no
    /// bare atomic-number (`[#N]`) primitive -- applied directly, no
    /// variant expansion needed.
    FileBacked,
    /// Extracted template whose SMIRKS contains a bare atomic-number
    /// primitive (`[#N]`) -- applied via `chem_env::application_smirks_variants`
    /// (Issue #88/#89/#91 hash-atom fix).
    HashAtom,
}

/// One candidate node's trace record (competitive-diagnostics program,
/// Phase 1B): what it was, where it ranked at each beam-prune it was
/// subject to, and whether it ultimately contributed to a returned route.
/// Collected only under [`SearchConfig::candidate_trace_cap`]; never
/// affects which candidates are expanded, scored, kept, or in what order.
#[derive(Debug, Clone, Serialize)]
pub struct CandidateTraceRecord {
    /// Depth this candidate sits at (its parent node's depth + 1).
    pub depth: u32,
    /// Canonical SMILES of the intermediate this candidate was proposed from.
    pub parent_smiles: String,
    pub template_id: String,
    pub rule_name: String,
    pub provenance: CandidateProvenance,
    /// Sorted precursor SMILES multiset -- the identity used for the dedup
    /// counts above and for `later_reached_stock` matching.
    pub precursor_signature: Vec<String>,
    /// f() = g + h at creation -- the score `beam_prune` ranks on.
    pub f_score: f64,
    /// This candidate's 0-based rank (ascending f()) at the last
    /// `beam_prune` call that actually truncated the heap while this
    /// candidate was present. `None` if `beam_width == 0`, the search ended
    /// before any `beam_prune` call processed it, or every `beam_prune`
    /// call it was subject to found the heap already within `beam_width`
    /// (no sort happens in that case, so there is no real rank to report).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank_before_prune: Option<usize>,
    /// `true` unless a `beam_prune` call evicted this candidate (i.e. its
    /// rank at that call was >= the beam width). Starts `true` at creation.
    pub survived_beam: bool,
    /// Set in post-processing: `true` iff this exact
    /// `(parent_smiles, template_id, precursor_signature)` step appears in
    /// one of the routes this search ultimately returned.
    pub later_reached_stock: bool,
}
