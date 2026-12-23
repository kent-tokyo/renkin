use super::*;
use crate::chem_env::{ChemEnv, default_rules};

fn env() -> ChemEnv {
    ChemEnv::load("data/building_blocks.smi").unwrap_or_else(|_| {
        ChemEnv::in_memory(&["CC(=O)O", "Oc1ccccc1C(=O)O", "c1ccccc1C(=O)O", "C", "O"])
    })
}

fn cfg(beam_width: usize) -> SearchConfig {
    SearchConfig {
        max_depth: 5,
        max_routes: 5,
        beam_width,
        ..Default::default()
    }
}

const TARGET: &str = "CC(=O)Oc1ccccc1C(=O)O";

/// Requirement 1: the pre-existing `find_routes` wrapper and
/// `find_routes_with_control(.., &SearchControl::unlimited())` must
/// produce byte-identical routes and stats -- there is exactly one
/// search implementation, not two.
#[test]
fn wrapper_matches_unlimited_control_exactly() {
    let env = env();
    let rules = default_rules();
    for beam_width in [0, 10, 100] {
        let config = cfg(beam_width);
        let (wrapper_routes, wrapper_stats) = find_routes(TARGET, &env, &rules, &config).unwrap();
        let controlled =
            find_routes_with_control(TARGET, &env, &rules, &config, &SearchControl::unlimited())
                .unwrap();

        assert_eq!(controlled.termination, SearchTermination::Completed);
        assert_eq!(
            serde_json::to_string(&wrapper_routes).unwrap(),
            serde_json::to_string(&controlled.routes).unwrap(),
            "wrapper vs. find_routes_with_control(unlimited) routes diverged at beam_width={beam_width}"
        );
        assert_eq!(
            serde_json::to_string(&wrapper_stats).unwrap(),
            serde_json::to_string(&controlled.stats).unwrap(),
            "wrapper vs. find_routes_with_control(unlimited) stats diverged at beam_width={beam_width}"
        );
    }
}

#[test]
fn reusable_engine_matches_one_off_search_across_repeated_queries() {
    let env = env();
    let rules = default_rules();
    let config = cfg(10);
    let (expected_routes, expected_stats) = find_routes(TARGET, &env, &rules, &config).unwrap();
    let engine = SearchEngine::new(env, rules);

    for _ in 0..2 {
        let (routes, stats) = engine.find_routes(TARGET, &config).unwrap();
        assert_eq!(
            serde_json::to_string(&routes).unwrap(),
            serde_json::to_string(&expected_routes).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&stats).unwrap(),
            serde_json::to_string(&expected_stats).unwrap()
        );
    }
}

/// Requirement 2: this file's pre-existing test suite (53 tests, none
/// modified by this change) is the golden/default-behavior regression
/// suite -- run alongside these as `cargo test --lib search::`. This
/// test adds one more direct check: unlimited-control search on a
/// known target reproduces a fixed expectation independent of how
/// `SearchControl` is threaded through.
#[test]
fn unlimited_control_reproduces_known_golden_result() {
    let env = env();
    let rules = default_rules();
    let result =
        find_routes_with_control(TARGET, &env, &rules, &cfg(0), &SearchControl::unlimited())
            .unwrap();
    assert_eq!(result.termination, SearchTermination::Completed);
    assert!(
        !result.routes.is_empty(),
        "aspirin must find at least one route"
    );
    assert!(
        result.routes.iter().any(|r| r.depth <= 2),
        "must find a route with depth <= 2, same as aspirin_finds_route_depth1"
    );
}

/// Requirement 3 + 4: a deadline already in the past trips immediately
/// (deterministic regardless of machine speed -- any nonzero code
/// execution between capturing `Instant::now()` and the first
/// checkpoint's own `Instant::now()` call strictly advances a
/// monotonic clock) and the call returns `Ok` rather than panicking.
#[test]
fn already_past_deadline_returns_deadline_exceeded_without_panicking() {
    let env = env();
    let rules = default_rules();
    let control = SearchControl::with_deadline(std::time::Instant::now());
    let result = find_routes_with_control(TARGET, &env, &rules, &cfg(0), &control);
    assert!(
        result.is_ok(),
        "must not panic or error, even with zero budget"
    );
    let result = result.unwrap();
    assert_eq!(result.termination, SearchTermination::DeadlineExceeded);
}

/// Isolates checkpoint 1 specifically: `max_depth: 0` means every
/// popped node hits the `node.depth >= config.max_depth` `continue`
/// path immediately -- expansion (and therefore checkpoints 2 and 3)
/// is never reached at all, for any node, for the whole search.
/// Checkpoint 1 is the *only* thing that can observe the deadline
/// here. If it were removed, this search would run to natural
/// completion (the heap empties after the one no-op root iteration)
/// and report `Completed` instead -- i.e. this test is expected to
/// fail under exactly that mutation, not just under "delete
/// everything."
#[test]
fn checkpoint_one_alone_catches_a_deadline_no_expansion_ever_reaches() {
    let env = env();
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: 0,
        ..cfg(0)
    };
    let control = SearchControl::with_deadline(std::time::Instant::now());
    let result = find_routes_with_control(TARGET, &env, &rules, &config, &control).unwrap();
    assert_eq!(result.termination, SearchTermination::DeadlineExceeded);
}

/// Requirement 4 (panic-safety) again, on a config that guarantees
/// several loop iterations run before the deadline check fires
/// (`beam_width` unrestricted at `max_depth=5`) -- exercises more of
/// the loop body, including the post-loop confidence/atom-economy/
/// convergency pass running over a partial or empty `routes`.
#[test]
fn microsecond_timeout_on_a_real_search_does_not_panic() {
    let env = env();
    let rules = default_rules();
    let control = SearchControl::with_timeout(std::time::Duration::from_micros(1));
    let result = find_routes_with_control(TARGET, &env, &rules, &cfg(0), &control);
    assert!(result.is_ok());
}

/// Requirement 5: routes found before the deadline are never discarded.
/// Deliberately does not depend on hitting one exact wall-clock window
/// -- machine speed varies (this whole program has direct, repeated
/// evidence of that: load average swinging 4-22 on the same 10-core
/// box within a single session). Instead: sample several fractions of
/// a freshly-measured per-attempt baseline elapsed time, assert the
/// core invariant (never more routes than the full baseline, every
/// returned route genuinely exists in the baseline -- no fabrication)
/// unconditionally on every sample, and additionally require that at
/// least one sampled fraction actually caught a nonempty partial
/// result under `DeadlineExceeded` -- so the property this test exists
/// to check is positively exercised, not just vacuously not-violated.
#[test]
fn valid_routes_found_before_deadline_are_not_discarded() {
    let env = env();
    let rules = default_rules();
    let config = cfg(0);

    let baseline =
        find_routes_with_control(TARGET, &env, &rules, &config, &SearchControl::unlimited())
            .unwrap();
    assert_eq!(baseline.termination, SearchTermination::Completed);
    assert!(
        !baseline.routes.is_empty(),
        "fixture must find at least one route to be a meaningful test"
    );

    // Percent-of-baseline fractions, deliberately dense in the 50-90%
    // band: empirically, that's where a nonempty `DeadlineExceeded`
    // partial actually lands for this fixture -- below ~50% nothing has
    // been found yet (empty partial, doesn't count), above ~90% the
    // search has usually already finished (`Completed`, also doesn't
    // count). More samples in the productive band raises the odds that
    // at least one lands there in any single sweep.
    //
    // Still a wall-clock race in the end (this whole test's premise is
    // timing-based), so under heavy scheduling contention a single
    // sweep can still miss the window entirely -- confirmed empirically
    // under this project's own repeated runs (Issue #130). Retrying the
    // whole sweep with a fresh baseline measurement, rather than
    // widening the fraction set further, directly targets that failure
    // mode: an unlucky sweep coinciding with a contention spike, not a
    // logic error in the search or the deadline mechanism itself.
    const FRACTIONS: [u32; 11] = [30, 40, 50, 55, 60, 65, 70, 75, 80, 85, 90];
    const MAX_SWEEPS: u32 = 3;
    let mut saw_nonempty_partial = false;
    for _sweep in 0..MAX_SWEEPS {
        for frac in FRACTIONS {
            let t0 = std::time::Instant::now();
            let _ = find_routes_with_control(
                TARGET,
                &env,
                &rules,
                &config,
                &SearchControl::unlimited(),
            )
            .unwrap();
            let baseline_elapsed = t0.elapsed();

            let partial = find_routes_with_control(
                TARGET,
                &env,
                &rules,
                &config,
                &SearchControl::with_timeout(baseline_elapsed * frac / 100),
            )
            .unwrap();

            assert!(
                partial.routes.len() <= baseline.routes.len(),
                "must never return more routes than the full search finds (frac={frac})"
            );
            for r in &partial.routes {
                assert!(
                    baseline.routes.iter().any(|br| br.depth == r.depth
                        && br.steps.len() == r.steps.len()
                        && (br.score - r.score).abs() < 1e-9),
                    "a route present in the deadline-cut result must also exist in the \
                         unlimited baseline (no fabrication/corruption), frac={frac}"
                );
            }
            if partial.termination == SearchTermination::DeadlineExceeded
                && !partial.routes.is_empty()
            {
                saw_nonempty_partial = true;
            }
        }
        if saw_nonempty_partial {
            break;
        }
    }
    assert!(
        saw_nonempty_partial,
        "expected at least one sampled deadline fraction, across up to {MAX_SWEEPS} sweeps, \
             to catch a nonempty partial route set before full completion -- if this ever \
             flakes, the sampled fraction set may need widening for the machine it's running on"
    );
}

/// Requirement 6: no thread/task survives past the call returning.
/// This design has no threading at all in the cancellation path itself
/// (a single blocking call per loop iteration, checked cooperatively
/// between calls -- never a spawned/detached thread), so there is
/// structurally nothing to leak. What's actually observable from a
/// test is that the call returns promptly once the deadline passes,
/// rather than continuing to block on unrelated background work: the
/// wall-clock time actually spent inside the call must not appreciably
/// outlive one worst-case checkpoint interval.
#[test]
fn call_returns_promptly_after_deadline_leaves_nothing_running() {
    let env = env();
    let rules = default_rules();
    let control = SearchControl::with_timeout(std::time::Duration::from_micros(1));
    let t0 = std::time::Instant::now();
    let result = find_routes_with_control(TARGET, &env, &rules, &cfg(0), &control).unwrap();
    let call_elapsed = t0.elapsed();
    assert_eq!(result.termination, SearchTermination::DeadlineExceeded);
    // Generous bound (this specific fixture's full unlimited search is
    // on the order of tens of milliseconds, not seconds) -- this is a
    // smoke check against "hung waiting on something," not a tight
    // performance assertion.
    assert!(
        call_elapsed < std::time::Duration::from_secs(5),
        "call took {call_elapsed:?} after an immediate deadline -- looks like it's \
             blocking on something instead of returning promptly"
    );
}

/// Minimal local reranker test double -- deliberately not reusing
/// `tests::DeterministicReranker` (private to its own module); this one
/// only needs to exercise the reranker-active code path, not match any
/// particular scoring behavior.
struct StubReranker;
impl crate::candidate::CandidateReranker for StubReranker {
    fn score_pool(
        &self,
        _target: &str,
        candidates: &mut [crate::candidate::ReactionCandidate],
    ) -> anyhow::Result<()> {
        for c in candidates.iter_mut() {
            c.reranker_score = Some(c.precursor_smiles.join(".").len() as f64);
        }
        Ok(())
    }
}

/// Requirement 7: safe (no panic, sensible termination) both with and
/// without a reranker configured.
#[test]
fn safe_with_and_without_reranker() {
    let env = env();
    let rules = default_rules();

    let no_reranker = cfg(0);
    let with_reranker = SearchConfig {
        reranker: Some(std::sync::Arc::new(StubReranker)),
        ..cfg(0)
    };

    for config in [&no_reranker, &with_reranker] {
        let unlimited =
            find_routes_with_control(TARGET, &env, &rules, config, &SearchControl::unlimited())
                .unwrap();
        assert_eq!(unlimited.termination, SearchTermination::Completed);
        assert_eq!(unlimited.stats.reranker_failures, 0);

        let timed_out = find_routes_with_control(
            TARGET,
            &env,
            &rules,
            config,
            &SearchControl::with_deadline(std::time::Instant::now()),
        )
        .unwrap();
        assert_eq!(timed_out.termination, SearchTermination::DeadlineExceeded);
    }
}

/// Requirement 8: both beam-limited and unlimited (A*) search modes.
#[test]
fn safe_with_beam_width_zero_and_nonzero() {
    let env = env();
    let rules = default_rules();
    for beam_width in [0usize, 10, 100] {
        let config = cfg(beam_width);
        let unlimited =
            find_routes_with_control(TARGET, &env, &rules, &config, &SearchControl::unlimited())
                .unwrap();
        assert_eq!(unlimited.termination, SearchTermination::Completed);

        let timed_out = find_routes_with_control(
            TARGET,
            &env,
            &rules,
            &config,
            &SearchControl::with_deadline(std::time::Instant::now()),
        )
        .unwrap();
        assert_eq!(timed_out.termination, SearchTermination::DeadlineExceeded);
    }
}

/// Requirement (Finding 4): `max_routes` completion is classified
/// `Completed`, never `DeadlineExceeded`, even when the deadline has
/// also already passed by the time that's checked. Deterministic --
/// `max_routes: 0` means `routes.len() >= config.max_routes` is `true`
/// from the very first loop iteration, before any expansion, so this
/// doesn't depend on racing real search progress against a timing
/// window. Runs through the actual `find_routes_with_control` control
/// flow, not an extracted ordering-only helper.
#[test]
fn max_routes_completion_wins_over_an_already_expired_deadline() {
    let env = env();
    let rules = default_rules();
    let config = SearchConfig {
        max_routes: 0,
        ..cfg(0)
    };
    // Already past by the time the loop's first iteration checks it --
    // same deterministic reasoning as
    // `already_past_deadline_returns_deadline_exceeded_without_panicking`.
    let control = SearchControl::with_deadline(std::time::Instant::now());
    let result = find_routes_with_control(TARGET, &env, &rules, &config, &control).unwrap();
    assert_eq!(
        result.termination,
        SearchTermination::Completed,
        "max_routes was already satisfied (trivially, at 0) -- must report Completed \
             even though the deadline had also already passed"
    );
    assert!(result.routes.is_empty());
}
