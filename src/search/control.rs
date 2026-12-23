//! Cancellation and run-result types.

use super::*;

/// Cooperative cancellation budget for [`find_routes_with_control`]. Additive
/// API (v0.24 coverage-mode foundation) -- deliberately a separate type
/// rather than a new [`SearchConfig`] field, so existing struct-literal
/// callers of `SearchConfig` (this crate's own and any external consumer's)
/// never need to change, and [`find_routes`]'s signature and behaviour stay
/// byte-identical to before this existed.
///
/// `Instant`-based deadlines only work where a monotonic clock is available.
/// On `wasm32` (no safe `Instant::now()` in this crate's supported wasm
/// targets -- see `find_routes`' own pre-existing `#[cfg(not(target_arch =
/// "wasm32"))]`-gated timing locals), [`SearchControl::with_timeout`] and
/// [`SearchControl::with_deadline`] are simply not compiled in: nothing on
/// the wasm-facing surface (`src/wasm.rs`) ever needs cooperative
/// cancellation, and silently accepting a timeout request there without
/// ever honoring it would be a worse footgun than a compile error.
#[derive(Debug, Clone, Copy)]
pub struct SearchControl {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) deadline: Option<std::time::Instant>,
}

impl SearchControl {
    /// No deadline -- [`find_routes_with_control`] behaves identically to a
    /// search with cooperative cancellation checks that never trip.
    pub fn unlimited() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            deadline: None,
        }
    }

    /// Deadline `timeout` from now (monotonic clock, native targets only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_timeout(timeout: std::time::Duration) -> Self {
        Self {
            deadline: std::time::Instant::now().checked_add(timeout),
        }
    }

    /// Explicit absolute deadline (native targets only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_deadline(deadline: std::time::Instant) -> Self {
        Self {
            deadline: Some(deadline),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_expired(&self) -> bool {
        self.deadline
            .is_some_and(|d| std::time::Instant::now() >= d)
    }
    #[cfg(target_arch = "wasm32")]
    pub(super) fn is_expired(&self) -> bool {
        false
    }
}

/// Why [`find_routes_with_control`] stopped popping frontier nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchTermination {
    /// The frontier heap emptied or `max_routes` was reached -- same
    /// stopping conditions [`find_routes`] has always had -- or the opt-in
    /// deterministic `SearchConfig::max_expansions` budget was exhausted
    /// (distinguished by [`SearchStats::expansion_limit_reached`]).
    Completed,
    /// [`SearchControl`]'s deadline passed at one of the search's
    /// cooperative-cancellation checkpoints. **A soft, cooperative
    /// deadline -- not a hard real-time bound.** Between any two
    /// checkpoints, the search can run an unbounded (though normally
    /// small) amount of synchronous, uninterruptible work depending on
    /// `SearchConfig`: template application (`raw_propose`), NN template
    /// scoring (`nn_rank`, `nn-scoring` feature), an active reranker's
    /// `CandidateReranker::score_pool` (an arbitrary trait-object
    /// implementation this crate does not control the runtime of),
    /// dedup/diagnostics bookkeeping (`dedup_counts` and related
    /// `crowd_out` updates), and the per-candidate cost/heuristic
    /// computation each proposal goes through before being pushed onto
    /// the frontier. None of these are individually interruptible
    /// mid-call, so the true worst-case overshoot is "however long the
    /// slowest stretch of synchronous work between two checkpoints
    /// takes" for the configuration actually in use -- not a single
    /// fixed operation, and not something this type can bound for a
    /// reranker implementation it doesn't own. Whatever valid routes
    /// were found before the deadline are still returned, never
    /// discarded.
    DeadlineExceeded,
}

/// Return type of [`find_routes_with_control`] -- adds [`SearchTermination`]
/// alongside the same `routes`/`stats` [`find_routes`] has always returned.
#[derive(Debug)]
pub struct SearchRunResult {
    pub routes: Vec<Route>,
    pub stats: SearchStats,
    pub termination: SearchTermination,
}

/// Result of the opt-in, two-pass integrity recovery search.
///
/// The first pass uses the normal zero-overhead element-accounting policy.
/// A second, strict-gated pass is run only when the first pass finds no valid
/// route after rejecting at least one completed route for an unaccounted
/// target element. Keeping the initial run makes the retry auditable without
/// changing [`SearchStats`] or the behavior of the established search APIs.
#[derive(Debug)]
pub struct ElementAccountingRetryRunResult {
    /// The run selected for the caller: the retry when invoked, otherwise the
    /// original search.
    pub selected: SearchRunResult,
    /// The original zero-overhead run when a retry was invoked.
    pub initial: Option<SearchRunResult>,
}

/// Result of the opt-in, two-pass beam-diversity recovery search.
///
/// Score-only search always runs first. The diversity-active result can only
/// replace an unsuccessful run that actually reached a beam cutoff, so an
/// existing score-only success is never displaced by this orchestration.
#[derive(Debug)]
pub struct BeamDiversityRetryRunResult {
    /// The run selected for the caller: the retry when invoked, otherwise the
    /// original score-only search.
    pub selected: SearchRunResult,
    /// The original score-only run when a retry was invoked.
    pub initial: Option<SearchRunResult>,
}

/// Result of the opt-in, staged direct-generator search. The native proposer
/// always runs first; direct-generator proposals are admitted only for a
/// completed run with no route, so an external generator cannot displace an
/// established native success.
#[derive(Debug)]
pub struct RetroGeneratorRetryRunResult {
    pub selected: SearchRunResult,
    pub initial: Option<SearchRunResult>,
}
