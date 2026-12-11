# Arm L-W: the warm-worker measurement protocol

This document defines the warm-worker arm that
[`four-tool-protocol.md`](four-tool-protocol.md) requires before any speed
claim. It is a measurement protocol, not a result: it says what starts and
stops the clock, what counts as initialization, how an arm proves it was
warm, and when the resulting numbers may be read across arms at all.

Implementation: [`scripts/warm_arm_protocol.py`](https://github.com/kent-tokyo/renkin/blob/main/scripts/warm_arm_protocol.py)
(contract and gates), plus one runner per arm —
[`warm_arm_renkin.py`](https://github.com/kent-tokyo/renkin/blob/main/scripts/warm_arm_renkin.py),
[`warm_arm_syntheseus.py`](https://github.com/kent-tokyo/renkin/blob/main/scripts/warm_arm_syntheseus.py),
[`warm_arm_aizynthfinder.py`](https://github.com/kent-tokyo/renkin/blob/main/scripts/warm_arm_aizynthfinder.py),
[`warm_arm_synplanner.py`](https://github.com/kent-tokyo/renkin/blob/main/scripts/warm_arm_synplanner.py).

## Why this arm has to exist

Every formal four-tool adapter runs one process per target. That is symmetric
and therefore fair, but it means all four arms pay their initialization once
per target: the Python arms load a torch model 500 times. Per-target
`total_elapsed_ms` is consequently a genuine measurement of deployment cost,
and the protocol already forbids narrating deployment cost as inference speed.

A speed claim needs the opposite shape: initialize once, plan many targets,
and time only the planner. That is this arm.

## What is measured

Three numbers per warm run, and nothing is allowed to migrate between them.

| Field | Bracket |
|---|---|
| `init_elapsed_ms` | process start to immediately before the **first** planner call: interpreter start, imports, model/template load, stock load, engine or inventory construction |
| `planning_elapsed_ms` | one planner call: the search, plus extraction of the rank-1 route where the tool separates those steps. Nothing else |
| `process_wall_clock_ms` | the launching harness's view of the whole process |

`planning_elapsed_ms` excludes, for every arm: process start, imports, model
and stock load, per-target search-object construction, route export, artifact
writes, the common post-hoc audit, and any statistics object that has to walk
the finished search tree.

Initialization is reported **once per run**, at worker level. It is never
divided across targets: a warm arm has no per-target cold start, and inventing
one would reintroduce the number this arm exists to remove.
`cold_start_elapsed_ms` is therefore left unset on warm rows, and
`amortized_init_per_target_ms` is reported separately as context, clearly
labelled as a division rather than a measurement.

The single legal bracket name is `warm_planner_call_only`. An arm declares it
in `tool_specific.<tool>.timing_bracket`, exactly as PR #300 requires of the
cold arms, and `compare_arms` refuses a table whose arms declare different
brackets.

## How an arm proves it was warm

Declaring warmth is not evidence. Five checks, applied identically to all four
arms including RENKIN:

1. **One initialization.** `process_count` must be 1. An arm that restarts
   between targets is a cold arm with a warm label.
2. **Initialization did not leak into the cells.** The per-target times plus
   `init_elapsed_ms` must not exceed `process_wall_clock_ms` (2% + 1 ms
   tolerance). A per-target timer that quietly contains a model load fails
   this.
3. **Warm-up excluded.** The first `WARMUP_TARGETS` (3) planner calls of a
   process are excluded from statistics — lazy initialization, allocator
   growth and first-call model-graph capture land there. The count is fixed by
   the protocol; an arm may not choose its own.
4. **Timer resolution adequate to the magnitude.** An arm's declared
   `timer_resolution_ms` must be at most 5% of its own measured median. A
   0.1 s timer cannot resolve a 300 ms warm target, and such an arm is
   `not_measured` rather than rounded into the table.
5. **Cross-target state evidenced by replay.** The same target list is planned
   twice in one process. If the second pass is more than 5% faster, the arm
   reuses work across targets, which makes its per-target number a throughput
   figure rather than a latency one; it is then declared `accumulating` and
   `compare_arms` refuses to read it as latency. Where a tool's output format
   collapses duplicate targets, the replay is unavailable and the arm declares
   `undetermined` — not `init_only`. The comparison needs at least 10 paired
   targets (`MIN_PAIRED_REPLAY`); below that the medians cannot separate cache
   accumulation from scheduling jitter, and the state stays `undetermined`
   rather than being declared either way on a handful of samples.

Check 5 is deliberately not RENKIN-friendly. RENKIN's warm process holds one
`SearchEngine` built at init, and its documented caches (`retro_cache`, the
stock-lookup memo) are per-search. If that ever stops being true, RENKIN's own
arm is the one that fails this gate.

## Symmetry requirements

* Every arm plans the same frozen target IDs, in the same order, with the same
  number of passes. `compare_arms` compares the sets and the orders rather than
  trusting the runners.
* Every arm's timer is owned by the harness or by an inner timer the harness
  can see, never by the tool's self-report. AiZynthFinder's `search_time` and
  RENKIN's `search_stats.search_elapsed_ms` are tool-defined lifecycles; they
  stay in `tool_specific` for cross-checking, exactly as the cold protocol
  already requires.
* RENKIN receives no facility the competitor arms lack. Its warm path is the
  existing `renkin-bench` batch binary, which loads templates and stock once
  and reports `BenchResult.time_ms` per target from an in-process timer around
  the planner call, plus `BenchReport.init_elapsed_ms` added for this arm.
  Nothing in the harness gives RENKIN a longer-lived process, a larger cache,
  or a different bracket.
* The resource ceiling, thread count, stock, timeout and grace policy of the
  cold arms carry over unchanged, and the enforcement method is recorded per
  arm.

## Arm readiness, 2026-12-09

| Arm | Warm path | Timer | Replay | Status |
|---|---|---|---|---|
| RENKIN | `renkin-bench` one process, N targets | in-process, ~µs | yes (duplicate the list; results are positional) | ready |
| Syntheseus | in-process: one `LocalRetroModel`, per-target `RetroStarSearch` | harness timer around `run_from_mol` + rank-1 extraction | yes | ready in code; arm remains `not_measured` while `renkin[syntheseus]` is capped at `<=0.8.0` |
| AiZynthFinder | in-process `AiZynthFinder` Python API | harness timer around `tree_search` + `build_routes` | yes | ready in code; needs the container recipe used by the cold arm |
| SynPlanner | in-process: resources loaded once, per-target `Tree` | harness timer around `Tree.run()` | yes | ready in code (`--mode in-process`) |
| SynPlanner (public CLI) | `synplan planning`, one process per batch | `tree_search_stats.csv` `search_time`, 0.1 s resolution | no (export keyed by SMILES collapses duplicates) | `not_measured` by the resolution gate; kept as the arm a user reproduces from the CLI |

SynPlanner's CLI could not join the table: `Tree.to_stats_dict` writes
`search_time` as `round(curr_time, 1)`, and its route export is keyed by target
SMILES so a replay collapses. `warm_arm_synplanner.py --mode in-process`
therefore loads SynPlanner's resources through its own public helpers —
mirroring `synplan.interfaces.cli.planning_cli`'s configuration handling, so
the arm stays a documented public configuration — and times `Tree.run()` with
the harness's timer. The CLI path is kept as `--mode cli`, where the gates
leave its latency `not_measured` rather than rounding it into the table.

A target that is already a building block is not searched by SynPlanner at all.
The in-process arm records it as a measured, unsolved target rather than
dropping it, because every arm must report the same target set.

## Reporting

`scripts/four_tool_report.py` keeps the warm arms in a table of their own: a
warm cell and a cold cell are different quantities — one excludes the
initialization the other mostly consists of — so they never share a column
however alike the headings look. A row is warm when it carries
`tool_specific.<tool>.warm_worker`, and the report re-checks from the rows what
the protocol checked from the run artifacts: one process per arm, a measured
`init_only` cross-target state, a timer fine enough for the arm's own median,
and no cold arm declaring the warm bracket. Any failure prints above the table
and sets `warm_arm_comparability.comparable_across_arms` to false.

## What a passing warm table licenses

With all arms admissible, the same cohort, the same stock, the same budget and
one declared bracket, the arm supports a paired per-target warm planning-time
comparison between named configurations.

It still does not license an unconditional "fastest" claim:

* A tool that solves few targets is timed only on the targets it solves. Warm
  latency has to be reported either on the common solved set, with its size
  stated, or as a distribution over all targets with unsolved outcomes counted
  explicitly.
* Warm latency and deployment cost are different claims. "Plans a target in
  X ms once warm" and "costs Y ms per target from cold" are both true and
  neither implies the other.
* A warm arm says nothing about route quality. The strict shared-stock
  endpoint remains the primary outcome; a fast arm that returns fewer
  auditable routes has not won anything.
