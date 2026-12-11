# Four-tool retrosynthesis benchmark protocol

Issue: [#241](https://github.com/kent-tokyo/renkin/issues/241)

This document is the pre-registration boundary for a technical report comparing
RENKIN, AiZynthFinder, one explicitly pinned Syntheseus configuration, and
SynPlanner. It defines what may be measured and reported before the formal
target results are inspected.

## Research question

Under the same frozen target cohort, execution environment, resource budget,
and independent route-audit policy, how do the four publicly reproducible
retrosynthesis configurations differ in route generation, route-to-stock
completion, structural audit outcomes, failures, and deployment cost?

The unit of comparison is a named tool configuration, not a project name. A
configuration includes the exact source revision, model or template bundle,
stock, search algorithm, search parameters, wrapper, and container image.

## What “same conditions” means

The following are common across measured arms:

- frozen target IDs, canonical target SMILES, and target order;
- the same per-target wall-clock deadline and termination grace period;
- the same CPU and memory ceiling, host, container policy, and measurement method;
- the same output-row schema and status taxonomy;
- the same post-hoc route parser, stock identity procedure, and common audit;
- the same paired-statistics implementation and confidence-interval seed.

The following remain native to each configuration and are reported explicitly:

- reaction model or template source;
- search algorithm and search hyperparameters;
- native stock representation and lookup semantics;
- atom-mapping and route-export behavior;
- random seed behavior and determinism guarantees.

An arm is not admitted to the formal table merely because its process accepts
the same numeric limits. The runner must enforce the CPU and memory ceiling
and record the enforcement method. The current Syntheseus and SynPlanner
host-Python paths are feasibility implementations; the formal path is their
Linux bounded container recipe. Until that image is built, digest-pinned, and
smoke-tested, their resource-sensitive results remain
`candidate`/`not_measured` rather than evidence for a same-resource claim.

Giving every tool the same reaction model or template list is not required for
this end-to-end comparison and would not represent how the tools are actually
used. An engine-only comparison is a separate experiment.

## Arms

### Arm N: native public configuration

Each project is run with a documented, publicly obtainable configuration that
is fixed before the formal run. This arm answers what a user can reproduce
from the project's public distribution. It is not an engine-only comparison.

### Arm S: shared-stock configuration

Where the tool supports a controlled stock, each arm receives the same frozen
compound identity set. The stock is converted using the tool's documented
runtime representation, and the conversion is independently checked against
the source identity set. If a tool cannot consume the common stock without
changing its planner semantics, its Arm S cell is `not measured` with the
reason recorded in the manifest.

The primary common endpoint is not a tool's native `solved` flag. It is the
independently verified `strict_route_to_shared_stock` outcome: a complete,
parseable route whose leaves satisfy the declared shared-stock identity policy
and whose route structure passes the common structural checks. Tool-native
success is retained as a separate secondary field.

### Arm L: latency and deployment cost

Cold-start and warm-worker measurements are separate arms. A cold-start
measurement includes process or container initialization and model/stock load.
A warm measurement must report initialization separately from planning time.

If one tool uses a combinatorial search budget and another uses a temporal
budget, all-target elapsed time is reported as deployment cost only; it is not
narrated as a cross-tool inference-speed claim without a matched latency
protocol.

## Target population

The formal population is a frozen, hash-addressed test corpus. The current
candidate is the repository's USPTO-50K test-derived population, but the exact
source revision, row count, filtering, canonicalization, and target-list hash
must be recorded in the frozen manifest before formal execution.

The run proceeds in gates:

1. 50 targets: adapter, export, stock, timeout, and validator smoke test;
2. 200 targets: pilot and failure-taxonomy review;
3. 500 targets: formal paired benchmark;
4. full population: optional extension only after the 500-target gate passes.

The 50- and 200-target gates are not formal superiority tests. Results are
descriptive until the protocol declares otherwise.

## Configuration feasibility gate

Before a tool is admitted to a formal arm, the following must be available:

- exact version and source commit;
- license and provenance for model, template, stock, and container assets;
- a scripted batch invocation for every target;
- complete route output or an explicit failure record;
- a wrapper-enforced timeout and resource limit;
- a stable route export that the common adapter can parse;
- a reproducible stock conversion or a documented reason for exclusion;
- a manifest containing hashes for every input and executable artifact.

Syntheseus is a framework that combines search algorithms and reaction models,
so “Syntheseus” alone is not a valid experimental arm. The report must name
the exact Syntheseus version, search algorithm, reaction model, model/data
bundle, stock, and parameters. SynPlanner must likewise name the exact export
surface and version. A missing or incomparable condition is recorded as
`not_measured`; published numbers from another protocol are never substituted.

## Per-target output contract

Every arm writes exactly one row per target ID. A row contains at least:

- target ID, canonical SMILES, sample rank;
- tool configuration ID and artifact hashes;
- `run_status`: `completed`, `timeout`, `crash`, `setup_error`, or `parse_error`;
- native `route_found` and native route metadata;
- common parseability and `strict_route_to_shared_stock`;
- structural-audit statuses and directional element-accounting status;
- route hash where a route is available;
- cold-start, planning, and total elapsed milliseconds where measurable;
- peak RSS and the measurement method where measurable;
- failure reason and diagnostic details.

Missing output rows, duplicate target IDs, malformed JSONL, unexplained
timeouts, and input-hash changes fail the arm integrity gate.

## Statistics and reporting

All tool comparisons use the same target IDs and are paired by target ID.
Report both raw numerators and denominators, paired discordant counts, absolute
differences, 95% paired bootstrap confidence intervals, and exact McNemar
results where applicable. `scripts/four_tool_report.py` is the canonical
implementation: its JSON output contains `paired_comparisons`, and its
Markdown output contains one row for every arm pair. The bootstrap uses a
fixed seed and percentile interval; the exact McNemar test is two-sided.
Do not calculate each tool's confidence interval independently and subtract it.

The report must show native and strict common-audit outcomes in separate
tables. It must also show setup errors, timeouts, crashes, and not-evaluable
routes rather than silently removing them from the denominator.

No metric in this protocol establishes experimental yield, chemical correctness
without human review, or universal superiority of any planner.

## Technical report structure

1. Motivation and evaluation question
2. Tool configurations and provenance
3. Dataset and target-freezing procedure
4. Common execution and audit protocol
5. Statistical analysis plan
6. Results by arm and tool configuration
7. Failure and disagreement analysis
8. Reproduction instructions and artifact hashes
9. Limitations and non-claims
10. Conclusions restricted to the measured protocol

The release artifact must contain the report source, rendered report, frozen
manifests, per-target JSONL, aggregate tables, reproduction scripts, container
or environment specification, image identities, and a citation file. The
integrated runner copies the verified image identities and their hash into its
run manifest. The formal report is not
ready for publication until an independent clean checkout reproduces the
aggregate results from the tagged artifact.

## 2026-12 revision: version pins and the speed question

This section amends the protocol for the re-run requested after the
2026-09-16 r2 result (`phase55-r2-result-20260916.md`), which covered only
RENKIN `1.0.7` and AiZynthFinder `4.4.1` and predates three RENKIN releases.

### Candidate version pins

| Arm | Pin | Admission status |
|---|---|---|
| RENKIN | current `main` at the measured commit, with PR #299 and PR #302 included | preconditions met; #298, #299, #300, #302 merged |
| AiZynthFinder | `4.4.1` (unchanged; still the latest release) | image recipe already built and digest-pinned |
| Syntheseus | `0.9.0` | **not admissible yet** — see below |
| SynPlanner | `1.7.0` | arm IDs in `scripts/*` still say `1.6.0`; needs a re-pin and an export-surface re-check |

Resolver check run 2026-12-09 in a clean venv: `syntheseus==0.9.0` and
`synplanner==1.7.0` both resolve with no conflicts (`syntheseus 0.9.0` pulls
rdkit 2026.9.3, numpy 2.5.5, networkx 3.7, omegaconf 2.4.0).

`syntheseus 0.9.0` is outside the interval `renkin[syntheseus]` declares and
verifies (`>=0.7.2,<=0.8.0`, deliberately capped — see the comment in
`pyproject.toml` and `docs/design/syntheseus-0.8-compatibility-spike.md`).
Running it as a formal arm requires a 0.9 compatibility spike and an exact-version
CI entry first. Until then its cells are `not_measured`; "verified" and "probably
still works" are not the same claim.

### RENKIN configuration must be pinned explicitly

PR #298 (merged) makes the ring-context guard default to `conservative` for the
shipped template corpora. The archived 2026-09 numbers were measured with no guard,
because the adapter passed no policy at all. Both arms therefore state the
policy on the command line:

- Arm N (native public configuration): `--ring-context-policy conservative`,
  which is what a user of the shipped binary now reproduces.
- Secondary ablation: `--ring-context-policy disabled`, reported separately.

The #66 500-target ablation found no significant difference between them
(−0.8 pt, 95% CI [−1.6, −0.2], p=0.125), so this is a reproducibility
requirement, not an expected gain.

### What a speed metric can and cannot say here

Per-target metrics recorded under both the shared stock (Arm S) and each
tool's own default stock (Arm N): solve rate, planning p50/p95, peak RSS with
its measurement method, and timeouts. `scripts/four_tool_report.py` already
emits all four.

Time to first route is **not** currently a cross-tool metric. No competitor
arm instruments it, and a batch wrapper can only observe per-target wall clock
from process start to exit. Reporting it for RENKIN alone, or inferring it from
total elapsed time, would be exactly the substitution this protocol's Arm L
section forbids. It is reported as a RENKIN-internal receipt, with the other
three arms recorded as `not_measured`, unless and until each tool's runner is
instrumented to emit it.

Consequently the strongest speed statement this protocol can support is a
paired per-target planning-time comparison restricted to the targets a given
pair of tools both solve, under one named configuration, cohort, stock and
budget. It cannot support an unconditional "fastest" claim, because a tool
that solves few targets is only timed on the easy ones it does solve — the
2026-09 latency figure (−4,990 ms) was conditional on 32 of 690 targets.
A whole-cohort speed ranking needs a matched latency protocol that this
document does not yet define.

### Methodology choices a competitor would attack

Recorded in the manifest and stated in the report body, not defended in a
footnote:

1. **Stock definition.** RENKIN's shared stock is its own frozen identity set.
   Converting it into each tool's native representation changes what "in stock"
   means per tool; the Arm N default-stock run exists so the comparison does not
   rest on that conversion alone.
2. **Template and model asymmetry.** The arms do not share a reaction model.
   This is an end-to-end user-reproducible comparison, not an engine comparison.
3. **Timeout.** A 31 s cap favours whichever tool front-loads cheap routes.
   The cap, the grace period and the timeout counts per arm are all reported.
4. **Thread count and resource ceiling.** The 2026-09 run enforced 8 CPU /
   6 GiB inside Docker with networking disabled. Any re-run on different
   hardware is a new baseline, not a continuation, and the enforcement method
   must be recorded.
5. **Who configured the competitor.** Each competitor arm uses a documented,
   publicly obtainable configuration fixed before the run, and the report links
   the exact recipe so a third party can dispute it.

### The timing fields are not yet comparable across arms

Audited 2026-12-09 against the current adapters. `planning_elapsed_ms` is
populated with a different bracket in each arm, and
`scripts/four_tool_report.py` prints all of them in one p50/p95 column:

| Arm | What `planning_elapsed_ms` currently holds |
|---|---|
| RENKIN (`compare_renkin_adapter.py`) | nothing — the adapter passes neither `--search-stats` nor `--first-route-stats`, so no planner-only timer is captured |
| AiZynthFinder (`compare_aizynthfinder_adapter.py`) | nothing — its self-reported `search_time` is kept in `tool_specific` with a warning that it is a tool-defined lifecycle, not a common metric |
| Syntheseus (`run_syntheseus_target.py`) | an in-process timer that excludes interpreter start and imports but **includes** torch model load, stock load and search construction |
| SynPlanner (`run_synplanner_target.py`) | the whole subprocess wall clock, including interpreter start, model load and gzip export |

Differencing those is the substitution the Arm L section forbids. Each arm
must therefore set `cold_start_elapsed_ms` (process start to just before the
planner call), `planning_elapsed_ms` (the planner call only), and
`total_elapsed_ms` (whole wrapper), and declare its bracket as
`tool_specific.<tool>.timing_bracket`.

`scripts/four_tool_report.py` now enforces this rather than trusting the
reader: its `planning_time_comparability` block is `comparable_across_arms:
false` unless every arm reporting a planning time declares exactly one and the
same bracket, and the Markdown table carries the bracket per row plus a warning
line above it when they disagree. The Syntheseus arm now reports cold start
separately from the planner call, and the SynPlanner arm reports its
whole-subprocess figure as `total_elapsed_ms` instead of labelling it planning
time. RENKIN's `--search-stats` whole-search timer is recorded the way the
AiZynthFinder arm already records its `search_time`: a tool-defined lifecycle in
`tool_specific`, not a common metric.

A planner-only timer is obtainable from every arm, at differing resolution:
RENKIN `search_stats.search_elapsed_ms`, SynPlanner's `tree_search_stats.csv`
`search_time` (0.1 s resolution), AiZynthFinder's `search_time`, and an
in-process timer for Syntheseus. But each of the four defines its own
lifecycle, so they are reported side by side with their definitions and are
not differenced.

### Why end-to-end cost is not a speed claim

The formal adapters run one process per target for every arm, including
RENKIN, so the harness is symmetric. It also means all four pay their
initialization 500 times. RENKIN's initialization is a Rust binary loading
templates and stock; the Syntheseus and SynPlanner arms load torch models.
Per-target `total_elapsed_ms` is therefore a fair and genuinely comparable
number, but what it mostly measures is cold start.

That is deployment cost, which this protocol already says must not be
narrated as an inference-speed claim. A speed claim needs the warm-worker arm
the Arm L section describes — initialization once, many targets planned — for
all four tools. That path now exists: PR #301 added Arm L-W
(`docs/benchmark/arm-l-warm-worker-protocol.md`, `scripts/warm_arm_*.py`) with
one warm runner per tool, and it declares the single shared
`warm_planner_call_only` bracket that the comparability check requires.
`compare_renkin_batch.py` remains a RENKIN-only throughput arm that does not
claim latency comparability, and is not the warm arm.

So a speed headline is no longer blocked on harness work. It is blocked only
on measurement, under the same host and cohort gates as the solve-rate run.

### Agreed sequencing (2026-12-09)

The solve-rate re-run on current versions is the near-term deliverable, with
speed carried only as a qualified note naming its bracket and its conditioning.
The warm-worker arms are built in parallel, not as a gate in front of it.

Both RENKIN-side preconditions have since landed: PR #299 (derive precursors
once per distinct product graph) and PR #302 (compute only the ring terms
`sa_score` reads) are in `main`. On the fixed 100-target corpus that is +1.2%
total and -3.6% p95 against v1.0.13, with routes byte-identical. The residual
p50 gap is attributed to chematic upstream rather than to RENKIN, so it will
not move before these runs; it is reported as a known limitation and not
waited on. The exact measured commit goes in the run manifest, as this
protocol already requires.

### The fixed 500 is not eligible for the re-run

Checked 2026-12-09 against the in-repo frozen manifests and the 2026-09-16 r2
artifacts.

`docs/benchmark/phase55-independent-test-selection.md` already records that the
first 50 results of freeze `phase55-test-candidate-20260912-003` were viewed
before final candidate selection, and states that neither the remaining 450 nor
a replacement 500 is automatically eligible. Reusing that cohort, or its
unobserved remainder, for the four-tool re-run is therefore ruled out by the
registration that governs it, not by a new judgement here.

The three in-repo freezes (`-001`, `-002`, `-003`) hold the same 500 target IDs
and differ only in manifest ordering, so picking among them changes nothing
about eligibility.

A new cohort has to be frozen. Measured exclusion arithmetic over the frozen
source list (`data/comparison/sample_full_sorted.jsonl`, 4,903 rows):

| Excluded identity set | Rows |
|---|---:|
| The three frozen 500-target candidate cohorts (same 500 IDs) | 500 |
| `results_100`, `results_500` and the formal-200 paired tables | 700 |
| The 2026-09-16 r2 cohort | 690 |
| **Eligible rows remaining after all of the above** | **3,281** |

The r2 cohort has zero overlap with the frozen 500 and 68 IDs in common with
the historical paired tables. A fresh 500-target cohort is comfortably
feasible.

The r2 artifacts are not in the repository (`/artifacts/` is git-ignored), so
the exclusion input for a new freeze lives on the machine that ran the
2026-09 comparison.

### Gate order before the new cohort is frozen

The selection document fixes the order, and it is not the order the re-run
would naturally take:

1. register how the freeze-003 50-row exposure is handled;
2. justify N with an outcome-blind power analysis
   (`scripts/phase55_mcnemar_power.py`, which accepts only development-derived
   discordance probabilities and refuses TEST rows);
3. then create and freeze a new cohort excluding every exposed identity.

Step 2 needs a VAL-derived estimate of the two discordant outcome
probabilities for the current configurations, which means running the
competitor arms on VAL. So the cohort cannot be frozen before the execution
host exists; the freeze is not host-free preparation that can run ahead.

### The scaffold overlap a competitor will raise first

The r2 cohort's own provenance audit records it: 253 of its 569 unique
scaffolds (44.5%) also appear in `data/uspto50k_raw_train_split.jsonl`, with a
further overlap against the VAL split. The audit returned `eligible` with no
blockers, and the overlap is a property of the USPTO-50K test split rather
than of the cohort selection.

It still has to be stated in the report body, because RENKIN's shipped
templates are extracted from that same train split, and a reviewer can argue
that scaffold overlap favours a template-based planner over a learned
one-step model. The honest handling is to report the overlap fraction, and to
report the solve rate on the non-overlapping scaffold subset as a secondary
table, rather than to leave the objection to a reader.

### Arm N with a tool's large default stock

AiZynthFinder's default stock is the ~17.4M-molecule ZINC set, so Arm N is not
simply Arm S with a different file. RENKIN's measured stock-load cost (issue
#86) is 34.4 s / 141 MiB for 1M lines and 58.2 s / 420 MiB for 5M lines from a
raw `.smi`, against 0.65 s / 144 MiB from a compiled `.rstock` after a one-off
34.5 s / 276 MiB compile.

Extrapolated to 17.4M molecules that is roughly a 10-minute, 2.4 GiB load per
process from `.smi`, a one-off 10-minute, 4.7 GiB compile, and an 11-second,
2.4 GiB load from `.rstock`. The extrapolation is soft: those measurements used
synthetic molecules that normalize more cheaply than real ring-rich catalogue
compounds, real duplicate rates are unknown, and the allocator may not stay
linear at 17x.

Consequences for this protocol:

- RENKIN's Arm N runs as one compile outside the measured window plus
  `.rstock` loads inside it. A raw `.smi` load per target would exceed the
  31 s cap on stock loading alone, which would be a measurement artefact
  rather than a result. `scripts/compare_run.py` already accepts a `.rstock`
  path, and the compile and its hash go in the run manifest.
- Even with `.rstock`, roughly 11 s of a 31 s per-target budget is stock load.
  This is the clearest case yet of why per-target `total_elapsed_ms` is
  deployment cost: under Arm N it is dominated by how each tool loads a large
  catalogue, not by search. AiZynthFinder reads its stock from a prepared
  binary file, so the arms differ in load strategy as well as in load cost,
  and the report states both.
- Host sizing: a 2.4 GiB resident stock fits a single process under the 6 GiB
  ceiling but will not support parallel targets, so Arm N with the large stock
  runs serially. The one-off compile peaks near 4.7 GiB, close enough to the
  ceiling that it runs outside the enforced container or with a raised limit,
  recorded either way.

### Version-to-version speed needs an interleaved A/B in one window

Measured 2026-12-11 on the validation host, and recorded because it nearly
produced a false claim.

The 10-target VAL smoke took 3m52s (wall 232.58 s, user 196.30 s) on one commit
and 1m55s on the next, with the 10 `route_artifact_sha256` values byte-identical
across both. Three consecutive repeats of the faster commit spread by about 1%,
which looks like proof that the difference is the code. It was not. An
interleaved A/B/A/B of the two binaries, built from the two commits and run
back to back in one window with the runner, templates, stock and aggregator all
held fixed, gave:

| run | binary | wall (s) | user (s) | p50 (ms) | p95 (ms) |
|---|---|---:|---:|---:|---:|
| 1 | A (older) | 113.64 | 136.42 | 1175.4 | 1610.3 |
| 2 | B (newer) | 111.96 | 134.58 | 1139.7 | 1589.7 |
| 3 | A (older) | 111.49 | 134.73 | 1148.3 | 1592.1 |
| 4 | B (newer) | 112.44 | 135.60 | 1128.0 | 1618.9 |

A's fastest run beats both of B's. The two are indistinguishable, and the
older commit was never slow: the first measurement window was. The diff backed
this up — the newer commit touches no search, scoring, candidate or chem_env
code, and `Cargo.lock` is unchanged, so there was no mechanism for a 2x gain.

Two rules follow, and they apply to the publication host as much as to a
laptop:

1. **A set of repeats run back to back measures the stability of that window,
   not comparability with another window.** The spread within a window was
   about 2% on wall time and 4% on p50 here; across windows the same binary
   moved by more than 2x.
2. **Compare versions only interleaved, in one window, changing one thing.**
   Here only the path passed to `--renkin` changed; everything else, including
   the Python runner and the aggregator, stayed at one commit, so the only
   confound left was the binary.

`user` CPU time is the tell. It fell from 196 s to 135 s for identical work,
which I/O contention cannot explain but a lower clock — thermal state,
efficiency cores, another process competing — does. A wall-clock difference
with flat user time is worth chasing; one where user time moves with it is
usually the machine.

## Cohort: frozen as `four-tool-20261209-001`

The new cohort required above is frozen. N is 690, not 500: the registered
development-only alternative puts the sample size for 0.80 power at 690, so 500
would have been underpowered. Registration, exclusions, audit results and the
condition under which the freeze stays valid are in
[`four-tool-cohort-registration-20261209.md`](four-tool-cohort-registration-20261209.md).

The freeze is host-independent, but it is spent as soon as its outcomes are
observed. The validation run therefore uses development (VAL) targets, and the
frozen cohort is run once, for publication, on a host a third party can
reproduce.
