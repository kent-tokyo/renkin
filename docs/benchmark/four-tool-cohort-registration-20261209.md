# Four-tool cohort registration: `four-tool-20261209-001`

This is the pre-execution registration for the four-tool re-run's target cohort.
It is not a benchmark result. No planner has been run against this cohort.

Protocol: [`four-tool-protocol.md`](four-tool-protocol.md).
Governing selection rules: [`phase55-independent-test-selection.md`](phase55-independent-test-selection.md).

## Cohort identity

| Field | Value |
|---|---|
| Freeze ID | `four-tool-20261209-001` |
| N | 690 |
| Cohort targets SHA-256 | `a9935e0a843317fdb2150d4f063505e0be77a3fc8d500e55bfb1c0d2f964df93` |
| Frozen manifest | `data/comparison/four_tool_20261209/frozen-cohort.json` |
| Frozen sample list | `data/comparison/four_tool_20261209/frozen-sample-list.jsonl` |
| Candidate manifest | `cohort-candidate.json`, SHA-256 `d1e00e57…` |
| Provenance audit | `provenance-audit.json`, SHA-256 `f60d431e…` |
| Source list | `data/comparison/sample_full_sorted.jsonl`, 4,903 rows, SHA-256 `572f7796…` |
| Selection rule | `SHA256(protocol_version + '|' + canonical_smiles)`, sorted by `(sample_key, canonical_smiles)`, first N eligible rows |

Selection read no search outcome. The rule is deterministic given the source
list and the exclusion set, so a third party can rebuild the same 690 targets.

## Exclusions

| Excluded artifact | Rows | New target IDs removed |
|---|---:|---:|
| `exclusions/frozen-500-identities.jsonl` | 500 | 500 |
| `exclusions/r2-690-identities.jsonl` | 690 | 690 |
| `results_100/paired_table_native.json` | 100 | 91 |
| `results_100/paired_table_shared_stock.json` | 100 | 0 |
| `results_500/paired_table_native.json` | 500 | 341 |
| `results_500/paired_table_shared_stock.json` | 500 | 0 |
| `formal_200_…/paired_table_shared_stock.json` | 200 | 200 |

1,822 target IDs and 1,190 canonical structures were excluded in total, leaving
3,281 eligible rows from which the 690 were drawn.

The two identity lists were added to the repository for this registration so the
exclusion input is reproducible. `frozen-500-identities.jsonl` is derived from
the in-repo `phase55-test-candidate-20260912-003` frozen manifest.
`r2-690-identities.jsonl` is derived from
`artifacts/phase55-independent-test-20260916-r2/frozen-sample-list.jsonl`, which
is git-ignored and lives on the machine that ran the 2026-09 comparison; only
the target IDs and canonical SMILES were copied, no outcomes.

## How the freeze-003 exposure is handled

`phase55-independent-test-selection.md` records that the first 50 results of
`phase55-test-candidate-20260912-003` were viewed before final candidate
selection, and that neither the remaining 450 nor a replacement 500 is
automatically eligible.

This registration does not reuse any part of it. All 500 of its target IDs and
all 500 of its canonical structures are excluded outright, so no identity whose
outcome has been seen enters this cohort. The provenance audit confirms zero
identity overlap.

## Sample size

N is carried forward from the registered 2026-09 alternative rather than chosen
now, so that no observed outcome selects its own N:

- development-only assumptions, as registered in
  `phase55-independent-test-protocol-20260916-r2.md`: RENKIN-only 31/200
  (0.155), AiZynthFinder-only 20/200 (0.100);
- `scripts/phase55_mcnemar_power.py --renkin-only-probability 0.155
  --aizynthfinder-only-probability 0.10 --alpha 0.05 --target-power 0.80
  --max-sample-size 800`;
- result: N = 690, calculated power 0.80022, two-sided exact McNemar.

That tool cannot read TEST rows, which is what keeps this outcome-blind.

Two things follow, and both are stated rather than buried:

1. **500 would have been underpowered.** The earlier plan's "fixed 500" is below
   the registered N for this alternative. Running 690 then reporting 500 would
   also invite the objection that N shrank after a 690-target run existed.
2. **The assumptions describe the 1.0.7-era configurations.** They are
   development-derived and were registered before any of this, so they are
   admissible, but they are not a prediction about the current versions. If the
   current configurations are further apart than the alternative assumes, the
   realised power is higher than 0.80; if closer, lower. The report states the
   assumed alternative next to the observed discordance.

## Provenance audit

`eligible: true`, no blockers, run against the three USPTO-50K raw split files
with the same two provenance artifacts the 2026-09 audit registered
(`provenance/source-provenance.json`, SHA-256 `000f8306…`, and
`provenance/templates_extracted_5000.smi.manifest.json`, SHA-256 `dafae64a…`,
both byte-identical to the registered copies). They are vendored here because
the originals are git-ignored.

| Check | Result |
|---|---|
| Identity overlap with train / val / test splits | none |
| Unparseable split products | none |
| Scaffold overlap with the train split | 256 / 592 unique cohort scaffolds (43.2%) |
| Scaffold overlap with the val split | 115 / 592 (19.4%) |
| Scaffold overlap with the test split | 591 / 592 (99.8%) |

The test-split figure is expected and is not a finding: the cohort is drawn from
the test split. The train-split figure is the one a reviewer will raise, because
RENKIN's shipped templates are extracted from that same split. It is close to
the 44.5% the 2026-09 cohort recorded, which is consistent with it being a
property of USPTO-50K rather than of either selection. Handling is unchanged
from the protocol: report the fraction, and report the solve rate on the
non-overlapping scaffold subset as a secondary table.

## Is this cohort usable for the publication run?

Yes, and nothing about the freeze depends on the execution host: it was produced
from the frozen source list, the vendored provenance artifacts and the exclusion
lists, all of which are in the repository.

**But it stops being usable the moment its outcomes are observed.** That is
exactly what disqualified freeze-003. So the validation run must not use this
cohort:

- the Mac validation run — confirming that the protocol, the adapters, the
  stock compile and the resumable runner actually work — uses **development
  targets only (VAL)**, which is also what the selection document already
  requires for adapter smoke checks;
- `four-tool-20261209-001` stays untouched until the publication run on a host
  whose configuration a third party can reproduce.

If the frozen cohort is ever run outside that single publication run, including
"just to see", this registration is void and a new cohort has to be frozen from
the remaining eligible rows.

## Reproduction

```sh
python3 scripts/prepare_phase55_independent_cohort.py \
  --source data/comparison/sample_full_sorted.jsonl \
  --exclude data/comparison/exclusions/frozen-500-identities.jsonl \
  --exclude data/comparison/exclusions/r2-690-identities.jsonl \
  --exclude data/comparison/results_100/paired_table_native.json \
  --exclude data/comparison/results_100/paired_table_shared_stock.json \
  --exclude data/comparison/results_500/paired_table_native.json \
  --exclude data/comparison/results_500/paired_table_shared_stock.json \
  --exclude data/comparison/formal_v1.0.3_candidate_20260908/formal_200_native_rstock_combined_v2_20260908/paired_table_shared_stock.json \
  --cohort-size 690 --output /tmp/cohort-candidate.json

python3 scripts/audit_phase55_cohort_provenance.py \
  --manifest /tmp/cohort-candidate.json \
  --split <path>/uspto50k_raw_train_split.jsonl \
  --split <path>/uspto50k_raw_val_split.jsonl \
  --split <path>/uspto50k_raw_test_split.jsonl \
  --source-provenance data/comparison/provenance/source-provenance.json \
  --training-provenance data/comparison/provenance/templates_extracted_5000.smi.manifest.json \
  --output /tmp/provenance-audit.json

python3 scripts/freeze_phase55_cohort.py \
  --candidate /tmp/cohort-candidate.json --audit /tmp/provenance-audit.json \
  --freeze-id four-tool-20261209-001 \
  --sample-list-output /tmp/frozen-sample-list.jsonl \
  --output /tmp/frozen-cohort.json
```

The three raw split files are git-ignored; `data/uspto50k_raw_*_split.jsonl` in a
full checkout points at them. The rebuilt cohort hash must equal the value above.
