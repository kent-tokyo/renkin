---
title: "Forward-Prediction Baseline (USPTO-50k)"
description: "First real-corpus baseline for renkin-forward: proposal coverage versus ranking, with the embedded rules and with extracted templates."
---

# Forward-Prediction Baseline (USPTO-50k)

"PR B" of [issue #61](https://github.com/kent-tokyo/renkin/issues/61): the first
real-corpus measurement with the [benchmark harness](forward-benchmark.md).
It answers the issue's central question — *is RENKIN limited by candidate
proposal coverage or by ranking?* — and makes no claim beyond this one corpus.

## Result

**Proposal coverage is the bottleneck.** With the embedded rules, the correct
product is in the candidate pool for only 5.0% of reactions, but when it is
present it is ranked first 25% of the time and in the top 10 for 80%.

Corpus: `bisectgroup/USPTO_50K` (revision `08a575f0`), train + test, 45,015 lines →
44,758 reactions after dedup (257 merged), 0 invalid. Atom maps stripped; no
reagent separation (the dataset has none). Corpus SHA-256
`e55755fc9543019845fcd4332cf231c28efc36e7514b96ae42c646209ab7d6f5`.
Splits use the harness's own SHA-256 group buckets.

| Rule set | Rules | Coverage | Cond. top-1 | Cond. top-10 | E2E top-1 | E2E top-10 | p50 latency |
|---|---|---|---|---|---|---|---|
| embedded default | 24 | 5.0% | 25.4% | 79.6% | 1.3% | 4.0% | 0.7 ms |
| file: `data/templates_extracted_500.smi`, **dataset test rows only** | 500 | 75.2% | 72.1% | 99.9% | 54.2% | 75.1% | 8.9 ms |

"Cond." is conditional on the correct product being in the pool; "E2E" is
end-to-end over all reactions. They are never conflated.

## How to read the extracted-template row

Those 500 templates were extracted from the dataset's own **train** split, so
only the rows whose id starts `test:` (4,955 reactions) are held out; the 39,803
`train:` rows are in-sample (74.4% coverage) and must not be quoted. This is the
dataset's split, not the harness's SHA-256 split, and it did not go through the
`train-extracted` manifest contract, so it is **not** a frozen leakage-safe
result and is not a release claim. A formal run needs a `--template-source
train-extracted` bundle built against the harness split.

Of the embedded rules' misses, 6,344 reactions got an empty pool and 36,156 a
non-empty pool without the right product; graph-only rules were skipped 492,338 times (rule applications) because they have no forward SMIRKS. Invalid and no-op candidate rates
were 0 in both runs.

## Reproduce

```bash
pip install rdkit pyarrow
# download the parquet files for train/test (bisectgroup/USPTO_50K) into $D
python3 scripts/prepare_uspto50k_forward_corpus.py $D corpus.jsonl
cargo build --release -p renkin-forward
renkin-forward benchmark --corpus corpus.jsonl --output-rows rows.jsonl --output-report report.json
renkin-forward benchmark --corpus corpus.jsonl --template-source file \
  --templates data/templates_extracted_500.smi --output-rows rows.jsonl --output-report report.json
```

Committed artifacts (aggregates only; raw rows and the corpus are not
committed) are in `data/forward_baseline/`. Runtime: about 2 min embedded and
7 min file-backed on 4 CPUs.

## Next (Phase 2)

Extending proposal coverage is where the gain is. Candidates: forward SMIRKS for
the graph-only rules, train-extracted forward templates through the manifest
contract, and a leakage-safe re-run. The reranker (Phase 3) is not justified
by this baseline: top-10 conditional is already 80–99.9%.

## Miss taxonomy (extracted-template arm, dataset test rows)

Of the 4,955 held-out reactions, 1,231 (24.8%) have no correct candidate. Every
miss falls in exactly one bucket (from the harness's own `failure_reason` and
`stereo_status`):

| Bucket | Reactions | Share of misses |
|---|---:|---:|
| No template applies (empty pool) | 607 | 49.3% |
| Pool present, correct product absent | 526 | 42.7% |
| Constitution right, stereochemistry wrong | 98 | 8.0% |

The stereo-only bucket is the cheapest to recover (the right graph is already
proposed). The empty-pool bucket is bounded by the 500-template vocabulary; the
non-empty-pool bucket needs a per-reaction look at the reaction centre, which
this harness does not yet classify (the corpus has no reaction classes: all
`UNK`). Those two are the Phase 2 starting points; neither is attempted here.

## Leakage-safe arm: templates extracted from the harness `train` split

The earlier extracted-template row used templates from the dataset's own train
split. This arm closes that gap: the first 500 templates (by frequency) were
re-extracted with `scripts/extract_templates.py` from **only the 31,335
reactions the harness itself assigned to `train`**, and run through the
`--template-source train-extracted` contract (manifest with the templates
hash, the corpus hash, split protocol 1 and `included_split: "train"`). No
validation or test reaction influenced a template.

| Split | Reactions | Coverage | Cond. top-1 | Cond. top-10 | E2E top-1 | E2E top-10 |
|---|---:|---:|---:|---:|---:|---:|
| val | 6,769 | 74.3% | 72.1% | 99.9% | 53.6% | 74.3% |
| test | 6,654 | 74.0% | 72.0% | 99.9% | 53.3% | 73.9% |
| train (in-sample, not quoted) | 31,335 | 74.2% | 72.1% | 99.9% | 53.5% | 74.1% |

The same rules on the embedded 24-rule baseline give 5.3% (val) and 5.1% (test)
coverage. Val and test match the in-sample train row to within about 0.3 points,
so at 500 templates there is no sign of overfitting, and the dataset-split
number above was not inflated by leakage.

Reproduce with `scripts/prepare_forward_train_templates.py` (the steps are in its
docstring). The 500 templates, their manifest and the report are committed in
`data/forward_baseline/uspto50k_train500_*`. Latency is p50 12.8 ms, p95 16.6 ms
(single thread, three runs in parallel, so a little pessimistic).

Larger template sets are measured in the next section.

This is a measurement, not a release claim: one corpus, one split, one seed, and no
preregistered gate. Ranking is already near its ceiling once the product is
proposed (conditional top-10 99.9%), so the remaining headroom is proposal
coverage: 25.7% of val/test reactions still get no correct candidate.

## More templates: coverage versus latency (val subset)

The empty-pool bucket (no template applies) is the largest miss class, so the
next question is how much a bigger template set helps. Templates are the first
500 / 1,500 / 5,000 by frequency, all extracted from the harness `train` split
only. Measured on the first 3,000 `val` reactions (a subset, so each run's
manifest records that subset's hash as the corpus; the split of every reaction
is unchanged because it depends only on its own group key). Test was not used.

| Templates | Coverage | E2E top-1 | E2E top-10 | Cond. top-10 | Empty pool | p50 latency | p95 latency |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 500 | 73.6% | 52.6% | 73.5% | 99.9% | 14.2% | 2.3 ms | 4.8 ms |
| 1,500 | 82.8% | 57.7% | 82.6% | 99.8% | 7.1% | 7.7 ms | 14.3 ms |
| 5,000 | 86.9% | 59.7% | 86.5% | 99.6% | 4.4% | 36.8 ms | 63.3 ms |

More templates raise coverage with diminishing returns (+9.2 points for the
first 1,000 extra templates, +4.1 for the next 3,500) and no real ranking cost
(conditional top-10 stays above 99.5%).

**Latency note.** The first version of this table reported p50 of 8 / 163 / 666 ms,
which looked like linear growth in the template count. That was an artefact:
`predict_products_detailed` leans on chematic's shared compiled-reaction cache,
which holds 2,048 entries, so a rule set past that size is recompiled on every
prediction. `PreparedForwardRules` (compile once, then
`predict_products_prepared`) removes the cliff: identical candidates, warnings
and statistics on all 9,000 rows above, 4x faster at 500 templates and 18x at
5,000. The benchmark harness now uses it, so `elapsed_ms` measures prediction and
not rule compilation (about 0.5 s once for 5,000 templates). The numbers above
were taken with three runs sharing 4 CPUs.

Artifacts: `data/forward_baseline/uspto50k_val3000_train{500,1500,5000}_{report,manifest}.json`.
The templates are not committed; re-extract them with
`scripts/prepare_forward_train_templates.py` (two count-1 stereo templates can
differ between extractions because of upstream RDKit ordering, which is below
the top 500 but can matter near the top-5,000 cut).
