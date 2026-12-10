# Four-tool validation run: runbook

This runbook is for the **validation run**: confirming that the protocol, the
adapters, the stock compile and the resumable loop actually work end to end, and
producing internal-only numbers. It is not the publication run.

Two rules govern it, and neither is negotiable:

1. **Development targets only.** The validation run uses
   `data/phase_b1_frontier/val_sample_disjoint_200.jsonl` (200 VAL rows, already
   registered for development use). The frozen cohort
   `four-tool-20261209-001` is not touched — observing its outcomes voids the
   registration, exactly as it did for freeze-003. See
   [`four-tool-cohort-registration-20261209.md`](four-tool-cohort-registration-20261209.md).
2. **Publication numbers are not produced here.** This host runs the planners
   inside a Linux VM on macOS. The virtualization overhead and the inability to
   pin CPUs reproducibly are both things a reviewer can dispute, so the
   publication run happens on a host whose configuration a third party can
   reproduce.

Throughout, `$REPO` is a clean checkout and `$DATA` is the external drive's
`renkin_data` directory.

## Preconditions

| Item | Why it matters |
|---|---|
| A **clean** checkout at a named commit | Run manifests record the commit; a dirty or stale tree makes the numbers unreproducible |
| `cargo` and a running Docker daemon on the host OS | The RENKIN arm builds a binary; the AiZynthFinder arm is a container |
| The external drive attached | Every competitor asset and the shared-stock `.rstock` live there |
| ~5 GB free RAM for the stock compile, ~3 GB resident per planner process | Arm N with the large default stock; see the protocol's Arm N section |

Do not run from a working checkout that has uncommitted changes. Make a separate
clean one:

```sh
git -C "$REPO" fetch origin
git -C "$REPO" worktree add ../renkin-bench origin/main
cd ../renkin-bench && git rev-parse HEAD   # record this in the run manifest
cargo build --release
```

## Asset inventory

Verified present on the drive on 2026-12-09:

| Arm | Assets | State |
|---|---|---|
| RENKIN | `$DATA/data/comparison/formal_v1.0.3_candidate_20260908/stock_union_eMolecules_renkin_canonical.rstock` (5.5 MB); `data/templates_extracted_5000.smi` in the checkout | ready |
| AiZynthFinder 4.4.1 | `$DATA/data/comparison/aizynthfinder_public_data/`: `uspto_model.onnx`, `uspto_filter_model.onnx`, `uspto_ringbreaker_model.onnx`, `uspto_templates.csv.gz`, `shared_stock.hdf5`, `zinc_stock.hdf5` (663 MB, the Arm N default stock) | assets ready; **container image presence not verified** |
| SynPlanner | `$DATA/.synplanner-data-v1.6.0/`: `building_blocks/`, `policy/supervised_{gcn,gps}/`, `value/supervised_gcn/`, `policy/supervised_gps/v1/reaction_rules.tsv` | **1.6.0 assets against a 1.7.0 arm pin — untested combination** |
| Syntheseus | LocalRetro model directory | **missing**, and 0.9.0 is outside the verified interval anyway, so this arm stays `not_measured` |

No downloads from zenodo, figshare or Hugging Face are needed for the arms that
can run, which is worth knowing because those hosts are blocked from the cloud
environment.

## Order of work

Each step is a stopping point. Nothing later depends on finishing a step in one
sitting.

### 1. Adapter smoke, 10 VAL targets, shared stock

Confirms output identity, stock matching and the audit path before anything long
runs. `--comparison-mode shared_stock` with the registered `.rstock`.

```sh
python3 scripts/run_four_tool_benchmark.py \
  --target-manifest data/phase_b1_frontier/val_sample_disjoint_200.jsonl \
  --sample-size 10 --tools renkin aizynthfinder \
  --comparison-mode shared_stock \
  --renkin ./target/release/renkin \
  --stock "$DATA/data/comparison/formal_v1.0.3_candidate_20260908/stock_union_eMolecules_renkin_canonical.rstock" \
  --templates data/templates_extracted_5000.smi \
  --public-data-dir "$DATA/data/comparison/aizynthfinder_public_data" \
  --aizynthfinder-image <image> \
  --timeout-s 31 --grace-s 10 \
  --output-dir artifacts/val-smoke-10 \
  --merged-output artifacts/val-smoke-10/rows.jsonl \
  --report-output artifacts/val-smoke-10/report.json \
  --markdown-report-output artifacts/val-smoke-10/report.md
```

Check in the report, not by eye:

- every target has exactly one row and `run_status` is `completed`;
- `planning_time_comparability.comparable_across_arms` — if it is `false`, read
  the reason before reading any timing number;
- `strict_route_to_shared_stock` is populated rather than `null`, which is what
  proves the audit ran.

### 2. Decide the SynPlanner arm before spending a night on it

Run step 1 with `--tools synplanner` against the 1.6.0 assets. If the 1.7.0 code
rejects them, the options are to pin the arm back to 1.6.0 with its matching
assets, or to obtain 1.7.0 assets. Either way the arm ID and the asset hashes
have to agree, and the choice goes in the run manifest. Do not run a mixed pair
and report it as "SynPlanner 1.7.0".

### 3. Stock compile for Arm N, once

Arm N uses each tool's own default stock, which for AiZynthFinder is the 17.4M
ZINC set. RENKIN reads a compiled `.rstock`; compiling is a one-off outside the
measured window.

```sh
./target/release/renkin stock compile \
  --input <zinc-smiles> --output "$DATA/zinc_stock.rstock"
```

Expect roughly 10 minutes and a peak near 5 GB, extrapolated from the issue #86
measurements, so run it with the memory ceiling lifted and record that it ran
outside the enforced container. Record the output hash. A raw `.smi` load per
target would spend the whole 31 s cap on stock loading.

### 4. VAL 200, serial, nightly

Two passes: `--comparison-mode shared_stock`, then `native` with the compiled
default stocks. Serial only — a 2.4 GB resident stock does not fit parallel
workers under a 6 GiB ceiling.

Resume: the Syntheseus and SynPlanner arms go through
`scripts/run_external_targets.py`, which is resume-safe and keeps per-target
artifacts under `--artifact-dir`, so re-running it continues rather than
restarts. For the RENKIN and AiZynthFinder arms, keep `--output-dir` on the same
path between attempts and re-run; rows already written are retained. Interrupt
with a single `SIGINT` so the wrapper records a status rather than losing the
row.

### 5. Read the result as a validation result

What this run can establish: the adapters work, the stock matching is right, the
timing brackets agree, the resumable loop survives interruption, and the
approximate shape of the numbers. What it cannot establish: anything published.
Write it up as a validation record and say so in the title.

## Cleanup

After the validation run, these can go:

| Delete | Size |
|---|---|
| `artifacts/val-smoke-10/` and per-target artifact directories | small, but many files |
| The compiled `zinc_stock.rstock`, if Arm N is not being re-run soon | ~2–3 GB |
| Container build caches and any intermediate images | GBs |
| Any raw `.smi` copy of the large default stock made only to compile it | GBs |

These must be kept:

| Keep | Why |
|---|---|
| `data/comparison/four_tool_20261209/` | the frozen cohort and its audit; the publication run depends on it |
| `data/comparison/exclusions/`, `data/comparison/provenance/` | without them the freeze is not reproducible |
| Every run manifest, merged `rows.jsonl`, aggregate and report | the evidence; small |
| `$DATA/data/comparison/aizynthfinder_public_data/` and the SynPlanner assets | re-downloading them is the slow part |
| `artifacts/phase55-independent-test-20260916-r2/` | the exclusion input for this and any future freeze |

Present the actual list of files and sizes before deleting anything.
