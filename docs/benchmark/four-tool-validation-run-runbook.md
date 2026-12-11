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
| ~20 GB free disk on the volume holding the compile output and the container image | Verified 2026-12-11: the Mac's internal disk had **11 GiB free**, which is not enough headroom for a ZINC-scale `.rstock` compile plus an image pull. Put `--output` for the compile, and Docker's data root if it can be moved, on the external drive, or free space first |
| `data/templates_extracted_5000.smi` obtained separately | It is **gitignored and therefore absent from a clean worktree**; see the next section |

Do not run from a working checkout that has uncommitted changes. Make a separate
clean one:

```sh
git -C "$REPO" fetch origin
git -C "$REPO" worktree add ../renkin-bench origin/main
cd ../renkin-bench && git rev-parse HEAD   # record this in the run manifest
cargo build --release
```

## The template corpus is not in the repository

Corrected 2026-12-11, after a clean worktree was built on the measurement host.
An earlier revision of this runbook said `data/templates_extracted_5000.smi` was
"in the checkout". It is not. `.gitignore` line 73 is
`data/templates_extracted*.smi`, so the file exists only where someone generated
or copied it. On the measurement host it was present solely as an untracked
525 KB file inside the stale working checkout, which the runbook also forbids
measuring from.

This is not only a runbook defect. A published benchmark cannot depend on a file
a third party has no way to obtain, so the corpus has to be either reproducible
or shipped. It is reproducible, and the reproduction is already registered:

```sh
# Provenance: data/templates_extracted_5000.smi.PROVENANCE.md (issues #98, #100)
python3 scripts/extract_templates.py \
  --dataset bisectgroup/USPTO_50K \
  --split train \
  --dataset-revision 08a575f0546b2be57242997fd45f684d6814d5a9 \
  --top 5000 \
  --reactant-radius 1 \
  --output data/templates_extracted_5000.smi \
  --manifest data/templates_extracted_5000.smi.manifest.json
```

Then check the result against the copy registered with the cohort freeze:

```sh
python3 - <<'EOF'
import hashlib, json
got = hashlib.sha256(open("data/templates_extracted_5000.smi","rb").read()).hexdigest()
want = json.load(open("data/comparison/provenance/templates_extracted_5000.smi.manifest.json"))
print(got, want.get("sha256"))
EOF
```

Choose one of these, in this order of preference, and record which in the run
manifest:

1. **Regenerate** on the measurement host with the command above and confirm the
   hash. This needs network access to the dataset host and rdkit/rdchiral, so do
   it before the measurement window, not inside it.
2. **Copy** the existing untracked file from the stale working checkout into the
   clean worktree, then confirm the hash. Reading from the stale checkout is
   fine; measuring from it is not.
3. **Place** a hash-checked copy on the external drive beside the other assets
   and pass `--templates $DATA/...`, which is what the other arms already do.

If the hash does not match the registered manifest, stop. A different template
corpus is a different RENKIN configuration, and the 2026-09 numbers were taken
with the registered one.

## Asset inventory

Verified present on the drive on 2026-12-09:

| Arm | Assets | State |
|---|---|---|
| RENKIN | `$DATA/data/comparison/formal_v1.0.3_candidate_20260908/stock_union_eMolecules_renkin_canonical.rstock` (5.5 MB); `data/templates_extracted_5000.smi` **not in the checkout** (see below) | stock ready; template corpus must be supplied |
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
  --ring-context-policy disabled \
  --public-data-dir "$DATA/data/comparison/aizynthfinder_public_data" \
  --aizynthfinder-image <image> \
  --timeout-s 31 --grace-s 10 \
  --output-dir artifacts/val-smoke-10 \
  --merged-output artifacts/val-smoke-10/rows.jsonl \
  --report-output artifacts/val-smoke-10/report.json \
  --markdown-report-output artifacts/val-smoke-10/report.md
```

The guard policy is now a required argument, with no default, and the run
manifest records it next to the template and sidecar hashes. See the next
section for why the smoke run states `disabled`.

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

## The ring-context guard is coupled to the template corpus

Found 2026-12-11, from an external review of 1.0.16, and confirmed in the code.

`scripts/run_four_tool_benchmark.py` passed no ring-context policy to
`compare_run.py`, whose own default is `disabled`; and
`compare_renkin_adapter.py` passes an explicit `--ring-context-policy disabled`
whenever a `--templates` path is given without a policy
(`scripts/compare_renkin_adapter.py:307-316`). So every four-tool run so far
would have measured an **unguarded** RENKIN while the shipped CLI default is
`conservative`. The runner now **requires** `--ring-context-policy` and records
it in the run manifest with the template and sidecar hashes.

The second half is sharper. The built-in sidecar
`data/ring_context_metadata_500.json` was generated from
`data/templates_extracted_500.smi` and carries that file's hash
(`src/ring_context.rs:190-200`). Against any other corpus the binary declines
it: with a policy given and no sidecar it exits 1 (`src/main.rs:1642-1650`),
and with no policy at all it silently resolves to `Disabled`
(`src/main.rs:1601-1613`). **There is no shipped sidecar for the 5,000-template
corpus**, so `conservative` on that corpus requires generating one:

```sh
python3 scripts/generate_ring_context_metadata.py \
  --templates data/templates_extracted_5000.smi \
  --output data/ring_context_metadata_5000.json
```

This needs the USPTO-50k training split and rdkit, so do it before the
measurement window. The runner refuses a sidecar whose recorded
`template_file_sha256` is not the corpus being loaded, which is what makes a
500-sidecar-with-5,000-corpus mistake loud instead of silently unguarded.

This collides with the protocol's Arm N pin of `conservative`, and the collision
is a real decision, not a bug:

- The Phase 55 lineage that produced 481/690 (69.71%) used the 5,000-template
  corpus (`docs/benchmark/phase55-val-recovery-rerun.md`) **unguarded** — the
  adapter was not passing a policy at the time. Continuity with that number
  means the 5,000 corpus.
- Measuring the configuration a user actually gets from a shipped RENKIN means
  `data/templates_extracted_500.smi` with `conservative`, which is the only
  pair the shipped sidecar covers, and which is also not gitignored.
- The guard costs reachability: on 500 targets, shared-stock reach was 73/500
  guarded against 77/500 unguarded (exact McNemar `p=0.125`,
  `data/comparison/results_500/conservative_vs_disabled.md`).

So a published headline has to name both the corpus and the policy, and a
competitor is entitled to ask why. The validation run states `disabled` to stay
comparable with the Phase 55 lineage while the publication configuration is
decided; whichever is chosen, the manifest now proves which one ran.

## Smoke run, 2026-12-11: what the RENKIN arm actually reported

The 10-target VAL smoke ran on commit `cb15b5d` (`origin/main` after #321),
RENKIN arm only, because the Docker daemon was unresponsive. 10/10
`completed`, 8/10 `route_found`, no timeouts, peak RSS 267 MB, 3m52s wall for
the sweep. `run_manifest.json` carried the ring-context block as intended
(policy `disabled`, template sha256 `7e0d105d…`, sidecar `null`), and the arm
id ends in `-disabled`.

The run's value was not the numbers. Two reporting defects showed up, both of
the same shape as the one the 1.0.16 review found, and both fixed in the same
PR as this note:

1. **The primary endpoint was never measured.**
   `strict_route_to_shared_stock` was `null` for all 10 rows, so the report
   printed `trials=0` under a heading that calls it the primary endpoint, while
   `common_audit_status` read `fail=8, not_measured=2`. The audit had in fact
   passed on all 8 routed targets: the legacy rows carry
   `all_leaves_in_configured_stock=True`, `validator_confirmed_route_found=True`
   and `target_element_accounting_status=accounted`, and `compare_run.py`'s own
   summary reported `validator_confirmed_route_found_rate = 0.8`.
   `convert_existing_rows.py` was reading
   `strict_validated_route_to_configured_stock`, a key `PlannerComparisonRow`
   does not have — the strict endpoint is derived, and `compare_aggregate.py`
   derives it. So `strict` was always `None`, and the `"pass" if strict is True
   else "fail"` branch then marked every parseable row `fail`. Both arms that
   go through this converter, RENKIN and AiZynthFinder, were affected.
2. **The whole-process elapsed time was reported as planning time.** The
   converter copied `total_elapsed_ms` into `planning_elapsed_ms`, so the arm
   claimed a planning time it never measured, with no `timing_bracket`. #300's
   comparability guard then reported the missing bracket, which reads as a
   bookkeeping gap rather than the missing measurement it was.

Anything produced by a four-tool run before this fix understates the RENKIN and
AiZynthFinder strict endpoint and overstates their audit failures. Re-derive
from the legacy `*.jsonl` rows rather than trusting an old `report.json`.

Re-run after the fix, on `9644d4d`: `strict_route_to_shared_stock` 8/8
(rate 1.0, Wilson 95% 0.676-1.000), `common_audit_status` `pass=8,
not_measured=2`, `planning_elapsed_ms` empty on all 10 rows so the arm drops
out of `arms_reporting_planning_time`, and 10/10 `completed` with 8/10
`route_found` reproduced. The 10 `route_artifact_sha256` values are identical
to the pre-fix run, so the fix moved the reporting and nothing else.

The timings from these runs are not usable as a version comparison; see the
protocol's section on interleaved A/B.

Two rows carried `stereo_center_count_mismatch` warnings
(`uspto50k_val#L4762` ×3, `uspto50k_val#L3863` ×1); nothing crashed.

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
