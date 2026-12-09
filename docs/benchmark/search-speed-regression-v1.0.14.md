# Search speed regression v1.0.13 -> v1.0.14: attribution and fix

Status: root-caused and fixed. Measurements below are reproducible with
`examples/search_speed_bench.rs`, which is checked in for exactly this
purpose.

## What was observed

On a fixed 100-target list from the USPTO-50k test set, search time rose
51.7% from v1.0.13 to v1.0.14, and v1.0.15 matched v1.0.14 (its gains were
tests and CI, not search code). Over the same run the top-1 routes and the
expanded-node count were byte-identical across the three versions, while
pre-dedup candidates rose about 72%.

## Measurement setup

```sh
RAYON_NUM_THREADS=1 cargo run --release --features perf-instrumentation \
  --example search_speed_bench -- \
  --targets data/comparison/sample_full_sorted.jsonl --limit 100 \
  --stock data/comparison/shared_stock/shared_stock.smi \
  --templates data/templates_extracted_500.smi \
  --depth 5 --beam-width 100 --max-expansions 20 --repeat 3
```

Single-threaded, shared stock, 500 extracted templates plus the default
rules, depth 5, beam width 100, 20 expansions, top-1. Three repeats with the
target order reversed on alternate passes; each target keeps its fastest
pass. The ring-context policy is pinned to `disabled` in the harness, so a
later change to the *default* policy cannot silently move the baseline.
`route_digest` in the output hashes every top-1 route, so two builds that
print the same digest returned the same routes.

`--features perf-instrumentation` adds chematic's own `run_reactants` work
counters plus RENKIN's split of `apply_retro` into reaction application and
precursor post-processing. It costs a few percent of wall clock, so the
version-to-version wall-clock table below is from runs *without* the
feature, and the attribution table is from runs *with* it.

## Wall clock (no instrumentation feature)

| build | p50 | p95 | total (100 targets) | routes found | all leaves in stock | route digest |
|---|---:|---:|---:|---:|---:|---|
| v1.0.13 | 125.5 ms | 562.9 ms | 20.56 s | 7 | 7 | `6b2eeab8…` |
| v1.0.14 | 192.2 ms | 845.0 ms | 31.50 s | 7 | 7 | `6b2eeab8…` |
| `main` (b3a617a) | 202.2 ms | 824.7 ms | 29.21 s | 7 | 7 | `6b2eeab8…` |
| this fix | 161.1 ms | 623.4 ms | 23.27 s | 7 | 7 | `6b2eeab8…` |

Candidates before dedup: 99,259 (v1.0.13) -> 171,002 (v1.0.14) -> 97,975
(fix). Candidates after dedup barely move (69,976 -> 70,485 -> 70,696), and
the route digest never moves.

## Where the time went

Per-stage totals over the 100 targets, from the search's own
`timing_diagnostics` plus the `apply_retro` split:

| stage | v1.0.13 | `main` | this fix |
|---|---:|---:|---:|
| `retro_proposal` (match + apply + precursor derivation) | 16.11 s | 20.98 s | 14.86 s |
| of which chematic `run_reactants` | 2.20 s | 3.49 s | 3.42 s |
| of which RENKIN precursor post-processing | 12.76 s | 16.37 s | 10.57 s |
| SA precompute | 3.34 s | 6.39 s | 6.41 s |
| candidate dedup | 0.05 s | 0.06 s | 0.05 s |
| product sets returned by chematic | 95,999 | 172,981 | 172,981 |
| of those, distinct product graphs | 95,999 | 94,334 | 94,334 |
| chematic VF2 matches | 99,591 | 178,398 | 178,398 |

Two independent findings:

1. **The v1.0.14 regression is duplicate product sets being post-processed
   one by one.** chematic 1.0.31 preserves different atom-map orientations
   over the same atom set, and reaction matching deliberately does not
   uniquify embeddings by target atom set (swapping template atoms can
   produce distinct products, so it cannot). Both are correct. The result is
   172,981 product sets where only 94,334 are distinct product graphs --
   78,647 sets, 45% of the total, were re-canonicalized, re-split into
   fragments, re-standardized and re-validated only to be discarded by the
   candidate dedup downstream. Match enumeration itself got more expensive
   too (+1.29 s, 2.20 s -> 3.49 s, in proportion to the 79% more VF2
   matches), but that is a quarter of the regression and it buys the
   orientation information; the re-processing bought nothing.

2. **A second, separate slowdown arrived after v1.0.14:** SA precompute
   doubled, 3.34 s -> 6.39 s, between v1.0.14 and `main`. The only changes
   in that range are dependency bumps (chematic 1.0.31 -> 1.2.1 -> 1.3.3,
   PRs #281 and #291) and CI work; the molecule counts it runs over are
   unchanged, so this is per-molecule cost inside chematic's `sa_score`, not
   more work asked of it. It is out of scope here and is the reason p95
   lands at +10.7% of the v1.0.13 baseline rather than inside +10%.

## The fix

`apply_retro` now keys product sets by the canonical SMILES of their product
graphs and derives precursors once per distinct key, in both the fast path
and the `[#N]` variant path. Two matches that build byte-identical product
graphs can only split into identical precursors -- the fragment split and
standardization are pure functions of that string -- so nothing distinct is
lost, including stereochemistry, which the keys carry. The dedup happens
*before* `split_fragments`, which is where the cost sat. Product
canonicalization is no longer paid twice per surviving set either:
`split_fragments_from_canonical` takes the string the key already needed.

Result: the proposal path is now *faster* than v1.0.13 (14.86 s vs 16.11 s)
on 79% more chematic matches, with the same routes.

## Guard

`tests/apply_retro_duplicate_outcome_guard.rs` pins all three properties, in
counts rather than wall clock:

- duplicate product sets produce one outcome, not one per match;
- product sets that differ -- including only in stereochemistry -- all
  survive, each with its own precursor set;
- a fixed search's raw-to-surviving candidate ratio stays under 1.8x
  (1.35x with the fix, 2.85x without it).

All three fail on `main` and pass with the fix.
