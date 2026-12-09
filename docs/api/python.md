---
title: "Python Retrosynthesis with RENKIN"
description: "Compact reference for RENKIN's local Python planning, audit, and forward-validation APIs."
---

# Python API

The extension returns JSON strings so its Rust, CLI, Python, and WASM surfaces
can share stable report shapes. Parse the result before using it. It makes no
network request; caller-provided local paths are the only filesystem inputs.

```python
import json
import renkin

result = json.loads(renkin.find_routes("CC(=O)Oc1ccccc1C(=O)O", depth=5))
print(result["routes_found"])
print(renkin.__version__)
```

## Capabilities first

```python
capabilities = json.loads(renkin.capabilities())
```

Use this machine-readable contract for the installed version's limits,
accepted audit formats and policies, filesystem/network stance, and
cancellation boundary. Calls are synchronous; ordinary search and audit do
not expose cooperative cancellation.

## Plan routes

```python
renkin.find_routes(
    target,
    depth=5,
    max_routes=5,
    beam_width=0,
    building_blocks=None,
    templates_path=None,
    search_mode="standard",
    # further keyword arguments are optional
)
```

The return value has `target`, `routes_found`, `routes`, and search metadata.
`routes` may contain `route_cost`, `confidence`, and `success_probability`.
The latter two are ranking signals, not calibrated experimental probabilities
or yield predictions.

| Group | Key arguments | Meaning |
| --- | --- | --- |
| Search | `depth`, `max_routes`, `beam_width` | Bound retrosynthetic exploration; `beam_width=0` leaves it unbounded by beam pruning. Prefer a bounded beam -- see [Choosing a beam width](#choosing-a-beam-width). |
| Stock | `building_blocks`, `avoid_elements`, `require_elements`, `bb_prices_path` | Supply explicit stock or filter/rank leaves. With no `building_blocks`, the extension loads `data/building_blocks.smi` when available, otherwise the compiled fallback. |
| Templates | `templates_path`, `template_metadata_path`, `top_templates` | Add extracted templates and optional evidence; metadata is validated before search. |
| Ordering | `reranker_model_path`, `reranker_freq_table_path` | Reorder candidates only. The candidate set is not silently replaced. |
| Constraints | `avoid_building_blocks`, `require_building_blocks`, `max_route_cost`, `min_confidence`, `min_success_probability`, `require_reaction_families`, `avoid_reaction_families`, `max_steps` | Route eligibility, enforced inside the search. A rejected route does not use up a `max_routes` slot. `prefer_reaction_families` only reorders. |
| Budgets | `time_limit_seconds`, `max_expansions`, `max_tree_size`, `max_branching` | Stop or narrow the search by something other than depth. Each echoes its value in the output, and the stopping budgets set `termination` when they end the search. Standard mode only; `0` raises. |
| Stock semantics | `exclude_target_from_stock`, `banned_molecules`, `small_molecule_terminal`, `priority_templates` | Opt-in parity options for other planners; each adds a matching output field. |
| Route sets | `cluster`, `n_clusters`, `max_clusters`, `route_diversity`, `diversity_radius` | Add `route_clusters` or `route_set_diversity` to the result. |
| Diagnostics | `search_diagnostics`, `candidate_trace_limit`, `search_stats`, `first_route_stats` | Add bounded search diagnostics (a trace limit enables them), node and cache counts, or the cost of reaching the first route. |

Because constraints are checked when a route completes, the search keeps
going until it has `max_routes` eligible routes or a budget stops it. With
`search_stats=True`, `search_stats.route_constraints` counts the complete
routes each clause rejected, so "no eligible route within this budget" is
distinguishable from "no route exists".

`search_mode` is either `"standard"` or `"coverage"`. Coverage requires
`coverage_templates_path`; optional `coverage_timeout_seconds` and
`coverage_beam_width` apply only to its second stage. Stage-specific fields
are absent in standard-mode output rather than guessed as null values.

The ring-context guard that the CLI turns on by default for the shipped
template corpus (`--ring-context-policy`, Issue #72) has no Python argument.
Extracted templates loaded through `templates_path` are applied without it,
and no warning is printed. Use the CLI when you need that guard.

The opt-in `spectator_bond_policy` and `element_accounting_policy` values are
`"off"`, `"diagnostics_only"`, or `"gated"`. `beam_diversity_policy` is
`"off"`, `"diagnostics_only"`, or `"active"`; use `beam_diversity_slots`
only with that policy. Invalid combinations raise `ValueError` before search.

## Validate a rule set before planning with it

```python
report = json.loads(renkin.validate_templates("data/templates_mine.smi"))
if report["overall"] == "fail":
    raise SystemExit(report["checks"])
```

`overall` is `"pass"`, `"warn"` or `"fail"`, and `checks` carries the four
named checks `renkin doctor templates` runs: the file's `sha256`, whether its
`source_header` pins a dataset revision, `load_success` (how many raw lines
became usable rules, with rejections counted rather than dropped), and
`concrete_application` (how many loaded rules can be applied to a concrete
molecule). `fail` means the file is unusable as a rule set; `warn` means it
will plan but something is worth knowing. An unreadable or oversized file
raises `ValueError`.

This is the same report the CLI prints, computed by the same code, so a
pipeline and the CLI cannot disagree about a file. See
[Bring Your Own Rules and Model](../guides/custom-rules-and-models.md) for
the extraction-to-planning path.

## A single-step model written in Python

`retro_generator` takes any callable, so a trained single-step model can
propose disconnections without a Rust build:

```python
def model(target, depth, max_proposals):
    """Return up to max_proposals disconnections of target."""
    return [
        {"precursors": ["Oc1ccccc1", "c1ccccc1"], "confidence": 0.81},
        ["CCO", "OC(=O)c1ccccc1"],  # a bare sequence is also accepted
    ]

result = json.loads(
    renkin.find_routes("c1ccc2c(c1)oc1ccccc12", depth=2, retro_generator=model)
)
```

The model is consulted through the same staged retry a file-backed generator
uses: the native rules run first, and the model is asked only for targets they
leave unsolved. So adding a model cannot change a route the rules already
found.

| Argument | Meaning |
| --- | --- |
| `retro_generator` | The callable, invoked as `(target, depth, max_proposals)`. |
| `retro_generator_slots` | Beam slots reserved for its proposals. Requires `retro_generator`. |
| `retro_generator_id`, `retro_generator_version` | Provenance recorded on every step the model produced. Neither may be blank. |
| `retro_generator_sha256` | Hash of the model artifact. Without it the recorded value is `unpinned:python-callable`, which says plainly that the audit trail cannot prove which weights ran. |

Each accepted proposal becomes a step with `rule: "direct_generator"` and a
`template_id` of `generator:<id>:<rank>:<target>`. Proposals are validated as
chemistry (atom accounting included) before they can become steps, exactly as
a rule-derived candidate is.

The boundary is fail-closed. If the callable raises, returns something that is
not a sequence of precursor sequences, or returns blank precursors, it is
treated as an abstention and the search proceeds on the native rules alone; a
warning goes to stderr. A bare string is rejected rather than read
character-by-character. Atom mapping is not accepted over this boundary --
mapping is evidence, and unpinned mapping does not belong in audit output.
`retro_generator` requires `search_mode="standard"`. See
[Bring Your Own Rules and Model](../guides/custom-rules-and-models.md) for the
full path from a reaction dataset to a planning run.

## Choosing a beam width

`beam_width=0` is the historical default and means unlimited A\*. It is almost
never the right choice. Measured on the first 100 targets of
`data/comparison/sample_full_sorted.jsonl` at `depth=5` with a 10-second limit:

| Setting | Targets solved | Frontier expansions | Distinct molecules expanded | Wall time |
| --- | ---: | ---: | ---: | ---: |
| `beam_width=0` (unlimited A\*) | 12 | 1,034,655 | 26,483 | 138 s |
| `beam_width=100` | 12 | 16,156 | 5,139 | 12.6 s |

The solved targets are the *same twelve*, not merely the same count, and
raising the unlimited run's budget threefold adds none. Unlimited A\* spends
97% of its expansions revisiting molecules it has already expanded, in
different frontier combinations; a bounded beam discards those combinations
and loses nothing here.

Use `beam_width=100` as a starting point, or let a profile choose:
`--search-profile balanced` on the CLI already sets a beam of 100. The
default is left unbounded only because changing it would change the routes
every existing caller gets.

`search_stats` lets you check this for your own targets: `nodes_expanded`
divided by `retro_cache_misses` is how many frontier states the search
visited per distinct molecule it learned about. Near 1 means there is
nothing for a beam to discard; a large ratio means most of the budget is
going to recombination.

## Building blocks

Pass `building_blocks` for an in-memory stock that is independent of the
current working directory. Otherwise the extension uses the repository stock
file when it can find it and the compiled fallback when it cannot. Exact
standardized canonical-SMILES identity decides stock membership; relaxed
substructure matching is not a stock check.

## Forward checks

```python
predictions = json.loads(
    renkin.predict_forward(["Oc1ccccc1C(=O)O", "CCO"], max_results=5)
)

checks = json.loads(
    renkin.validate_forward(json.dumps(result["routes"][0]), max_results=5)
)
```

Both accept an optional `templates_path`. `predict_forward` returns template
applications and candidate products; `validate_forward` reports every route
step and whether its target appears among the bounded forward predictions.
They do not predict conditions, yield, or laboratory success.

## Audit an existing route

```python
with open("route.json", encoding="utf-8") as handle:
    report = json.loads(
        renkin.audit_route(handle.read(), format="auto", policy="standard")
    )
```

`format` accepts `auto`, `renkin`, `aizynthfinder`, `syntheseus`, or
`synplanner`. Pass newline-delimited SMILES with `stock_text` to enable stock
checks. `policy` is `informational`, `standard`, or `strict`; it changes only
the derived `pass`/`fail`/`partial` status, never the findings. See the
[audit contract](../guides/audit-reproducibility-contract.md) for report
semantics and the [private-stock guide](../guides/private-stock-policy.md) for
vendor policy.

### Audit a planner's output file directly

```python
report = renkin.audit_route_file(
    "output.json.gz",                       # aizynthcli batch output, as written
    format="aizynthfinder",
    stock_path="data/building_blocks.smi",
)
print(report.summary.passed, report.summary.fail, report.summary.partial)
```

`audit_route_file` takes a path instead of a string and returns the typed
report. It is pure Python over the unchanged `audit_route`: it reads the file,
gunzips it when the leading bytes are gzip (the content decides, not the
extension -- `aizynthcli --output out.json.gz` and SynPlanner's
`results.json.gz` are gzipped by convention), then calls `audit_route_report`.
Regular files only, no symlinks, and a 64 MiB ceiling before and after
decompression -- the same input boundary `renkin audit-route` applies. The
on-disk encoding never reaches the report: a gzipped file and a decompressed
copy of it audit to identical reports, `audit_manifest.input_sha256` included.

`audit_route_report(content, ...)` is the same typed report from a string, with
`audit_route`'s exact arguments, validation, and errors. `read_route_text(path)`
exposes only the read-and-maybe-gunzip step, for callers that want the text.

## Errors and compatibility

Invalid SMILES, invalid policy values, unreadable or malformed assets,
resource limits, and unsupported route shapes raise `ValueError`. Do not
interpret an exception as an empty result. Pin `renkin.__version__`, asset
hashes, stock, template files, and budgets when a result must be reproduced.
