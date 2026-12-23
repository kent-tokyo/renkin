//! Frontier strategy and beam pruning.

use super::*;

/// Prune the heap to at most `beam_width` nodes (keep the best).
/// Uses sort_unstable_by (lower constant than sort_by) for deterministic ordering.
///
/// `(evicted_count, evicted_f_min, evicted_f_max, boundary_f)`, present only
/// when a truncation actually happened.
pub(super) type BeamEvictionStats = (usize, f64, f64, f64);

/// `(trace_id, rank, survived)` for one traced node -- see [`beam_prune`].
pub(super) type TraceRank = (u64, usize, bool);

/// What the search expands next.
///
/// The frontier is the one part of this search that a different algorithm
/// (Retro\*, MCTS) genuinely replaces: proposal generation, deduplication,
/// stock semantics, route integrity, the route-constraint gate and every
/// budget are shared and stay in [`find_routes_with_control_prepared`]. This
/// trait is that seam and nothing more -- it is deliberately not a plugin
/// interface for scoring, which already has its own traits
/// ([`MoleculeValueEstimator`], [`ReactionPrior`],
/// [`crate::candidate::CandidateReranker`]).
///
/// Introduced as a pure refactor (issue #296, item 4, step 1):
/// [`BestFirstStrategy`] is today's `BinaryHeap` plus `beam_prune`, moved
/// behind this trait with its behavior unchanged byte-for-byte. A strategy
/// must be deterministic for identical inputs; one that needs randomness
/// takes an explicit seed, because this crate asserts byte-identical
/// diagnostics JSON across repeated runs.
pub(super) trait SearchStrategy {
    /// Add a generated node to the frontier.
    fn push(&mut self, node: Node);

    /// Take the node to expand next, or `None` when the frontier is empty.
    fn pop(&mut self) -> Option<Node>;

    /// Called once per expansion, after that node's children were pushed.
    /// A strategy that bounds its frontier does it here and reports what it
    /// dropped; one that does not returns [`FrontierPrune::default`].
    fn after_expansion(&mut self, config: &SearchConfig) -> FrontierPrune;
}

/// What a strategy's own frontier bookkeeping did during one
/// [`SearchStrategy::after_expansion`] call. Exactly the values the search
/// loop folds into `SearchStats`/`CrowdOutDiagnostics`.
#[derive(Debug, Default)]
pub(super) struct FrontierPrune {
    /// `true` once the frontier has exceeded the configured beam width --
    /// recorded even when the prune itself keeps every node.
    pub(super) limit_hit: bool,
    pub(super) eviction: Option<BeamEvictionStats>,
    pub(super) trace_ranks: Vec<TraceRank>,
    pub(super) diversity: DiversityReservationStats,
}

/// Today's strategy: a min-heap on `f = g + h` (A\* when `beam_width` is 0),
/// pruned to the beam width after each expansion.
pub(super) struct BestFirstStrategy {
    pub(super) heap: BinaryHeap<Node>,
}

impl BestFirstStrategy {
    pub(super) fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
        }
    }
}

impl SearchStrategy for BestFirstStrategy {
    fn push(&mut self, node: Node) {
        self.heap.push(node);
    }

    fn pop(&mut self) -> Option<Node> {
        self.heap.pop()
    }

    fn after_expansion(&mut self, config: &SearchConfig) -> FrontierPrune {
        let limit_hit = config.beam_width > 0 && self.heap.len() > config.beam_width;
        // Unchanged from the pre-refactor loop, including the two call
        // shapes: the reservation variant is only reached when direct
        // generator slots are configured, so a native-only run keeps
        // calling `beam_prune` exactly as before.
        let (eviction, trace_ranks, diversity) = if config.retro_generator_slots == 0 {
            beam_prune(
                &mut self.heap,
                config.beam_width,
                config.beam_diversity_policy,
                config.beam_diversity_slots,
            )
        } else {
            beam_prune_with_direct_reservation(
                &mut self.heap,
                config.beam_width,
                config.beam_diversity_policy,
                config.beam_diversity_slots,
                config.retro_generator_slots,
            )
        };
        FrontierPrune {
            limit_hit,
            eviction,
            trace_ranks,
            diversity,
        }
    }
}

pub(super) fn node_score_cmp(a: &Node, b: &Node) -> std::cmp::Ordering {
    a.f().total_cmp(&b.f())
}

/// Returns `(eviction_stats, trace_ranks, diversity_stats)`.
/// `eviction_stats` is `Some((evicted_count, evicted_f_min, evicted_f_max,
/// boundary_f))` when a truncation actually happened (diagnostics-only
/// bookkeeping over the sort this function already performs -- does not
/// change which nodes are kept), `None` when nothing was pruned. These
/// three stats are always computed over the pure top-`beam_width`-by-score
/// cutoff, *even under* `BeamDiversityPolicy::Active` (where the actual
/// survivor set can differ from that cutoff) -- this keeps their meaning
/// stable and comparable across every policy; `diversity_stats`
/// (`DiversityReservationStats::default()` unless `diversity_policy` is
/// `DiagnosticsOnly`/`Active`) is the correct place to look for what the
/// diversity mechanism itself did. `trace_ranks` is `(trace_id, rank,
/// survived)` for every node with `Node::trace_id == Some(_)`; `rank` is
/// always the pure-score rank, but `survived` reflects true final-survivor
/// membership (which can differ from `rank < beam_width` under `Active`).
/// Both stats vecs are empty/default when nothing is truncated
/// (`heap.len() <= beam_width`): the heap isn't sorted in that branch, so
/// there is no real rank to report, and a traced node's
/// `CandidateTraceRecord` simply keeps its as-created
/// `rank_before_prune: None, survived_beam: true` rather than being
/// overwritten with a fabricated rank.
pub(super) fn beam_prune(
    heap: &mut BinaryHeap<Node>,
    beam_width: usize,
    diversity_policy: BeamDiversityPolicy,
    diversity_slots: usize,
) -> (
    Option<BeamEvictionStats>,
    Vec<TraceRank>,
    DiversityReservationStats,
) {
    beam_prune_with_direct_reservation(heap, beam_width, diversity_policy, diversity_slots, 0)
}

/// Beam pruning with optional generator-only augmentation slots.
///
/// `direct_generator_slots` is deliberately separate from `beam_width`: when
/// nonzero, the pure-score native survivors (the same top `beam_width` that a
/// native-only run would retain) are kept first, and up to this many direct
/// generator nodes are appended as additional capacity. Thus a direct
/// proposal can never evict a native proposal that would have survived the
/// corresponding native-only beam. The extra capacity is opt-in and is used
/// only by the staged retry orchestration; the default path remains byte-for-
/// byte identical through `beam_prune` above.
pub(super) fn beam_prune_with_direct_reservation(
    heap: &mut BinaryHeap<Node>,
    beam_width: usize,
    diversity_policy: BeamDiversityPolicy,
    diversity_slots: usize,
    direct_generator_slots: usize,
) -> (
    Option<BeamEvictionStats>,
    Vec<TraceRank>,
    DiversityReservationStats,
) {
    if beam_width == 0 || heap.len() <= beam_width {
        return (None, Vec::new(), DiversityReservationStats::default());
    }
    let mut nodes: Vec<Node> = heap.drain().collect();

    nodes.sort_unstable_by(node_score_cmp);

    if direct_generator_slots > 0 && diversity_policy == BeamDiversityPolicy::Off {
        let native: Vec<Node> = nodes
            .iter()
            .filter(|node| !node_is_direct_generator(node))
            .cloned()
            .collect();
        let direct: Vec<Node> = nodes
            .iter()
            .filter(|node| node_is_direct_generator(node))
            .cloned()
            .collect();
        let native_keep = native.len().min(beam_width);
        let direct_keep = direct.len().min(direct_generator_slots);
        let effective_capacity = native_keep + direct_keep;
        if effective_capacity >= nodes.len() {
            *heap = nodes.into_iter().collect();
            return (None, Vec::new(), DiversityReservationStats::default());
        }
        let trace_ranks: Vec<TraceRank> = nodes
            .iter()
            .enumerate()
            .filter_map(|(rank, node)| {
                node.trace_id
                    .map(|id| (id, rank, node_is_direct_generator(node)))
            })
            .map(|(id, rank, is_direct)| {
                let survived = if is_direct {
                    rank < direct.len()
                        && direct[..direct_keep]
                            .iter()
                            .any(|node| node.trace_id == Some(id))
                } else {
                    rank < native.len()
                        && native[..native_keep]
                            .iter()
                            .any(|node| node.trace_id == Some(id))
                };
                (id, rank, survived)
            })
            .collect();
        let evicted = nodes.len().saturating_sub(effective_capacity);
        let evicted_f_min = nodes
            .iter()
            .skip(effective_capacity)
            .map(Node::f)
            .fold(f64::INFINITY, f64::min);
        let evicted_f_max = nodes
            .iter()
            .skip(effective_capacity)
            .map(Node::f)
            .fold(f64::NEG_INFINITY, f64::max);
        let boundary_f = nodes
            .get(effective_capacity.saturating_sub(1))
            .map(Node::f)
            .unwrap_or(f64::INFINITY);

        let direct_survivors: Vec<Node> = direct.into_iter().take(direct_keep).collect();
        let mut survivors: Vec<Node> = native.into_iter().take(native_keep).collect();
        survivors.extend(direct_survivors);
        *heap = survivors.into_iter().collect();
        return (
            Some((evicted, evicted_f_min, evicted_f_max, boundary_f)),
            trace_ranks,
            DiversityReservationStats::default(),
        );
    }

    if diversity_policy == BeamDiversityPolicy::Off {
        // Exact pre-existing behavior, byte-for-byte, zero extra cost --
        // no call into select_beam_survivors at all.
        let trace_ranks: Vec<TraceRank> = nodes
            .iter()
            .enumerate()
            .filter_map(|(rank, n)| n.trace_id.map(|id| (id, rank, rank < beam_width)))
            .collect();
        let evicted = &nodes[beam_width..];
        let evicted_f_min = evicted.iter().map(Node::f).fold(f64::INFINITY, f64::min);
        let evicted_f_max = evicted
            .iter()
            .map(Node::f)
            .fold(f64::NEG_INFINITY, f64::max);
        let boundary_f = nodes[beam_width - 1].f();
        let evicted_count = evicted.len();
        nodes.truncate(beam_width);
        *heap = nodes.into_iter().collect();
        return (
            Some((evicted_count, evicted_f_min, evicted_f_max, boundary_f)),
            trace_ranks,
            DiversityReservationStats::default(),
        );
    }

    let trace_ranks_by_rank: Vec<(u64, usize)> = nodes
        .iter()
        .enumerate()
        .filter_map(|(rank, n)| n.trace_id.map(|id| (id, rank)))
        .collect();
    let evicted = &nodes[beam_width..];
    let evicted_f_min = evicted.iter().map(Node::f).fold(f64::INFINITY, f64::min);
    let evicted_f_max = evicted
        .iter()
        .map(Node::f)
        .fold(f64::NEG_INFINITY, f64::max);
    let boundary_f = nodes[beam_width - 1].f();
    let evicted_count = evicted.len();

    let (survivors, diversity_stats) =
        select_beam_survivors(nodes, beam_width, diversity_slots, diversity_policy);
    let survivor_trace_ids: FxHashSet<u64> = survivors.iter().filter_map(|n| n.trace_id).collect();
    let trace_ranks: Vec<TraceRank> = trace_ranks_by_rank
        .into_iter()
        .map(|(id, rank)| (id, rank, survivor_trace_ids.contains(&id)))
        .collect();
    *heap = survivors.into_iter().collect();

    (
        Some((evicted_count, evicted_f_min, evicted_f_max, boundary_f)),
        trace_ranks,
        diversity_stats,
    )
}

/// How much target-element-accounting gate work `raw_propose` does for one
/// search or candidate-generation call
/// (`docs/design/candidate-time-element-accounting-gate-v0.md` §5). Same
/// shape as [`SpectatorBondPolicy`], added as its own [`SearchConfig`]
/// field rather than folded into `SpectatorBondPolicy` -- the two are
/// independent, separately-toggleable defect classes. Wired into
/// `raw_propose` (rollout stage 3) -- see
/// [`SearchConfig::element_accounting_policy`]'s own doc for the exact
/// per-variant behavior. CLI/Python/WASM parity is stage 4, not yet done
/// -- `DiagnosticsOnly`/`Gated` are reachable only by constructing a
/// `SearchConfig` directly (Rust callers/tests), not from any shipped
/// external surface yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementAccountingGatePolicy {
    /// No detection at all -- zero cost, matches today's absent behavior.
    #[default]
    Off,
    /// Compute and record the verdict for every candidate; never excludes
    /// one.
    DiagnosticsOnly,
    /// Additionally exclude candidates whose verdict is
    /// [`crate::candidate::ElementAccountingGateVerdict::Rejected`].
    Gated,
}

/// `docs/design/diversity-reserved-beam-v0.md` §5. Wired into `beam_prune`
/// via [`SearchConfig::beam_diversity_policy`] (rollout stage 3) -- `Off`
/// (the default) reproduces pre-existing behavior exactly, byte-for-byte,
/// zero extra cost. CLI/Python/WASM exposure is complete (rollout stage 4);
/// measured evidence remains insufficient to change the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeamDiversityPolicy {
    /// Default: identical to today's `beam_prune` (pure top-`beam_width`
    /// by score). No diversity computation happens at all.
    Off,
    /// Computes what `Active` would additionally keep, for measurement,
    /// but returns the exact same survivor set as `Off` -- never changes
    /// which nodes actually continue the search.
    DiagnosticsOnly,
    /// Actually reserves `diversity_slots` beam slots for family diversity
    /// (design doc §6).
    Active,
    /// Reserves a small number of slots only when the pure score beam is
    /// concentrated in too few families and alternatives are available.
    /// The requested `diversity_slots` acts as an upper bound; this keeps the
    /// opt-in policy from paying the full reservation cost on uncongested
    /// frontiers.
    Adaptive,
}

/// See [`BeamDiversityPolicy::Active`]. `families_rescued_by_reservation`
/// counts distinct families given a beam slot that pure top-`score_slots`
/// selection (`beam_width - diversity_slots`) would not have included --
/// this is deliberately relative to the score-only cutoff, not to
/// `Off`'s own full-`beam_width` survivor set, since a handful of
/// diversity picks may coincidentally already rank inside the top
/// `beam_width` anyway; the design doc's own §7 "diversity yield" metric
/// (rescued / diversity_slots) is meant to answer "are the reserved slots
/// doing anything," which this counts correctly either way. Accumulated
/// across every `beam_prune` call in a search via
/// [`CrowdOutDiagnostics::beam_diversity_stats`].
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct DiversityReservationStats {
    pub families_represented_by_score_alone: usize,
    pub families_rescued_by_reservation: usize,
    /// Only traced nodes (`Node::trace_id.is_some()`) are identifiable
    /// here -- matches `beam_prune`'s own `TraceRank` opt-in convention.
    pub rescued_node_trace_ids: Vec<u64>,
}

impl std::ops::AddAssign for DiversityReservationStats {
    fn add_assign(&mut self, other: Self) {
        self.families_represented_by_score_alone += other.families_represented_by_score_alone;
        self.families_rescued_by_reservation += other.families_rescued_by_reservation;
        self.rescued_node_trace_ids
            .extend(other.rescued_node_trace_ids);
    }
}

/// Computes which of `nodes` survive beam pruning under `policy`, given
/// `beam_width` total slots and `diversity_slots` of those reserved for
/// family diversity (design doc §6's survivor-selection algorithm). `nodes` need not
/// be pre-sorted. Returns the selected survivors (unsorted relative to
/// score -- caller's responsibility to re-sort if needed, matching how
/// `beam_prune` itself rebuilds the heap from an unordered `Vec` today)
/// plus diagnostics. `diversity_slots` is clamped to `beam_width`. When
/// fewer distinct families are available than reserved slots, the unused
/// reservation is filled by the next best score-ranked candidates so
/// `Active` never shrinks the beam merely because diversity is unavailable.
///
/// `Off` and `DiagnosticsOnly` both return byte-for-byte the same survivor
/// set as pure top-`beam_width`-by-score -- `Off` skips all diversity
/// computation entirely (zero cost), `DiagnosticsOnly` still computes it
/// (for `DiversityReservationStats`) but discards its effect on selection.
/// Only `Active` actually changes which nodes survive. Called from
/// `beam_prune` only when `policy != Off` (that case is handled inline
/// there instead, to guarantee zero extra cost for the default policy).
pub(super) fn select_beam_survivors(
    nodes: Vec<Node>,
    beam_width: usize,
    diversity_slots: usize,
    policy: BeamDiversityPolicy,
) -> (Vec<Node>, DiversityReservationStats) {
    let mut sorted = nodes;
    sorted.sort_unstable_by(node_score_cmp);

    if policy == BeamDiversityPolicy::Off {
        sorted.truncate(beam_width);
        return (sorted, DiversityReservationStats::default());
    }

    // `off_survivors` is what both Off and DiagnosticsOnly must return --
    // computed up front so DiagnosticsOnly can hand it back unmodified
    // regardless of what the diversity computation below finds.
    let mut off_survivors = sorted.clone();
    off_survivors.truncate(beam_width);

    let diversity_slots = match policy {
        BeamDiversityPolicy::Adaptive => {
            adaptive_diversity_slots(&sorted, beam_width, diversity_slots)
        }
        _ => diversity_slots.min(beam_width),
    };
    let score_slots = beam_width - diversity_slots;
    let remainder = if sorted.len() <= score_slots {
        Vec::new()
    } else {
        sorted.split_off(score_slots)
    };
    let score_selected = sorted; // now len() <= score_slots

    let mut represented: std::collections::HashSet<String> = score_selected
        .iter()
        .filter_map(|n| n.family_key.clone())
        .collect();
    let families_represented_by_score_alone = represented.len();

    let mut diversity_selected: Vec<Node> = Vec::new();
    let mut score_backfill: Vec<Node> = Vec::new();
    let mut rescued_node_trace_ids = Vec::new();
    for node in remainder {
        let family_to_rescue = if diversity_selected.len() < diversity_slots {
            node.family_key
                .as_ref()
                .filter(|key| !represented.contains(*key))
                .cloned()
        } else {
            None
        };
        if let Some(key) = family_to_rescue {
            represented.insert(key);
            if let Some(id) = node.trace_id {
                rescued_node_trace_ids.push(id);
            }
            diversity_selected.push(node);
        } else {
            // Repeated-family and no-family nodes cannot consume a diversity
            // reservation, but they remain eligible to fill any reservation
            // slots that could not be used. Preserve this score-sorted order.
            score_backfill.push(node);
        }
    }

    let stats = DiversityReservationStats {
        families_represented_by_score_alone,
        families_rescued_by_reservation: diversity_selected.len(),
        rescued_node_trace_ids,
    };

    match policy {
        BeamDiversityPolicy::Off => unreachable!("handled above"),
        BeamDiversityPolicy::DiagnosticsOnly => (off_survivors, stats),
        BeamDiversityPolicy::Active => {
            let mut survivors = score_selected;
            survivors.extend(diversity_selected);
            let unfilled = beam_width.saturating_sub(survivors.len());
            survivors.extend(score_backfill.into_iter().take(unfilled));
            (survivors, stats)
        }
        BeamDiversityPolicy::Adaptive => {
            let mut survivors = score_selected;
            survivors.extend(diversity_selected);
            let unfilled = beam_width.saturating_sub(survivors.len());
            survivors.extend(score_backfill.into_iter().take(unfilled));
            (survivors, stats)
        }
    }
}

/// Selects adaptive reservation capacity from the current frontier. A
/// reservation is useful only when the pure top-beam is concentrated in one
/// or a few families while lower-scoring alternatives exist. The cap is
/// conservative (at most 20% of the beam, and never above the caller's
/// requested slot limit) so the policy remains a bounded opt-in experiment.
pub(super) fn adaptive_diversity_slots(
    nodes: &[Node],
    beam_width: usize,
    requested: usize,
) -> usize {
    if requested == 0 || beam_width == 0 || nodes.len() <= beam_width {
        return 0;
    }
    let pure = &nodes[..beam_width];
    let top_families: std::collections::HashSet<&str> = pure
        .iter()
        .filter_map(|node| node.family_key.as_deref())
        .collect();
    let all_families: std::collections::HashSet<&str> = nodes
        .iter()
        .filter_map(|node| node.family_key.as_deref())
        .collect();
    let missing = all_families.len().saturating_sub(top_families.len());
    if missing == 0 || top_families.len() >= 4 {
        return 0;
    }
    let cap = (beam_width / 5).max(1).min(beam_width);
    requested.min(cap).min(missing)
}
