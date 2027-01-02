# Changelog

All notable changes to RENKIN are documented in this file.  
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).  
RENKIN adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

### Upgrade notes

- **Breaking:** the optional `nn-scoring` Cargo feature is removed, along
  with the `--scorer`, `--scorer-ordering-only`, `--scorer-ordering-blend`
  and `--scorer-top-k` CLI flags, the `renkin-fp` binary,
  `SearchConfig::nn_scorer`, `renkin::scorer`, and
  `scripts/train_template_scorer.py`. It was the only part of RENKIN that
  built native code: its `tract-onnx` dependency pulls in `tract-linalg`,
  which compiles hand-written assembly through a `cc` build script. Pure
  Rust is this project's concept, and an optional feature is not an
  exception to it (see the new [Pure Rust
  guide](https://kent-tokyo.github.io/renkin/guides/pure-rust/)). Default
  builds, WASM builds and the Python wheel never enabled the feature, so
  nothing changes for them. Ordering-only template policies
  (`--template-policy-manifest`/`--template-policy-artifact`) and the
  LightGBM candidate reranker (`--reranker-model`, pure Rust) are unaffected
  and remain the supported way to bring a model.
- `renkin::coverage_mode::validate_coverage_mode_flags` loses its third
  parameter (`onnx_scorer_active`) with the feature it guarded.

### Added

- `scripts/check_pure_rust.py`, run by CI on every pull request: it fails if
  the resolved dependency graph of any manifest gains a crate that compiles
  C, C++ or assembly, including behind an optional feature.
- Docs: a Pure Rust guide stating what the rule covers, where the platform's
  own C runtime and CPython sit outside it, and how CI enforces it.
- Releases attach `renkin-mcp-<version>.mcpb`, an MCP bundle of the release binaries, and list the server in the MCP Registry as `io.github.kent-tokyo/renkin`.
- Docs: FAQ, `llms.txt`, page descriptions and structured data; the tool comparison is now in the navigation.
- Docs: an overview page for readers new to retrosynthesis, covering planning, route audits and their limits.

### Changed

- Releases also attach glibc Linux builds (`x86_64`/`aarch64-unknown-linux-gnu`, glibc 2.35 or newer). Route search is about 3.5x faster than in the static musl builds, which remain available.
- Faster ring-bond checks: the ring-context guard and the aromaticity check on precursors find every bridge of a molecule in one lowlink DFS instead of one graph search per bond. Results are unchanged.
- `route_packing_number` prunes with a clique-cover bound, so more inputs finish within the budget and report `method: "exact"` instead of `"lower_bound"`.

## [1.0.19] - 2026-12-29 "Audit Other Planners' Routes from Agents"

### Upgrade notes

- Nothing changes for existing callers. The MCP server gains a new tool,
  `audit_route`, appended after the existing seven; their order, inputs and
  outputs are unchanged. `renkin capabilities` and the MCP capability contract
  gain additive fields only.

### Added

- MCP: new `audit_route` tool audits route-export JSON from RENKIN, AiZynthFinder, Syntheseus or SynPlanner (inline text only, no file access, no default stock). It is appended after the existing tools; no existing tool's input or output changed. `capabilities` gains an additive `external_route_audit_tool` field and the MCP contract an `external_route_audit` block; `arbitrary_external_route_import` stays `false`.
- Guide "Audit routes from other planners"; the READMEs, docs home page and crate description now lead with route auditing.
- Development only: AnTT (Rattle) proofs about models of the audit verdict and
  step-status rollup logic, checked against the Rust code on generated inputs
  (`verification/`, `crates/renkin-verify`, `publish = false`). No change to any
  shipped package; see `verification/specs/` for what is and is not covered.

## [1.0.18] - 2026-12-29 "Faster Search and Stock Composition"

### Upgrade notes

Read these before upgrading a pipeline whose outputs you compare across
versions. 1.0.17 was prepared but never tagged, so this release also carries
everything listed under 1.0.17 below.

- **Routes can change on the default stock.** Native builds (CLI `search`,
  Python, MCP, `expand`, `template`, benchmark) now embed the 402-compound
  `data/building_blocks.smi` instead of reading it from the working directory
  and falling back to the compiled-in 152-compound set when it was absent. A
  run that previously hit that fallback now reaches more targets (2/100
  versus 12/100 on the fixed cohort). Runs that already had the file in the
  working directory, and WASM, are unaffected. `renkin stock default-info`
  and `search_stats.stock` report which stock a run used.
- `--stock` alone still **replaces** the default building blocks. Pass
  `--stock-add-default` to merge instead; see *Added*.
- **RENKIN no longer claims the default search returns the cheapest route.**
  The SA-based heuristic is not admissible, so A* is not optimal with it
  (see *Changed*). Nothing about the search changed: routes you got before
  are the routes you get now. `SearchConfig::optimality()` reports `"none"`
  for both strategies.
- Routes, candidate counts and `route_digest` are unchanged by this
  release's performance work (verified by interleaved A/B runs).

### Added

- Native defaults (CLI `search`, Python, MCP, `expand`, `template`, benchmark) now embed
  `data/building_blocks.smi` (402 compounds) instead of reading it from the
  working directory and silently falling back to the 152-compound set; on the
  fixed 100-target cohort that fallback solved 2/100 versus 12/100. WASM keeps
  the 152 set.
- Default stock identity is now visible at run time. `renkin stock default-info`, `search_stats.stock` (with
  `--search-stats`), and the `default_stock` block in Python/WASM `capabilities()`
  and the MCP capability contract report the active source (`file:` or
  `compiled-in`), unique compound count, and order-independent `content_sha256`
  of the stock a run used and of each default candidate. See
  `docs/guides/default-stock.md`; installs without `data/building_blocks.smi`
  get 152 compounds instead of 402 and solved 2/100 versus 12/100 on the fixed
  cohort.
- `--stock-add-default`: merge the default building blocks (or `--building-blocks`) into
  `--stock` instead of replacing them. `--stock` alone still replaces the default stock, which
  can lose targets the default stock solves (a hash-sampled vendor tier solved 0/12 of them);
  the help text now says so.
- `--stock` accepts a `.smi` or `.rstock` path and streams it at load (no price column) instead of
  reading it whole as a CSV; `--max-bb-price` keeps the CSV path.
- `renkin-forward`: `PreparedForwardRules` and `predict_products_prepared` compile a
  rule set's forward SMIRKS once. Results are identical to
  `predict_products_detailed`; rule sets above chematic's 2,048-entry shared
  cache (about 1,000 templates once variants are counted) were recompiled on
  every call, so p50 latency drops from 163 ms to 8 ms at 1,500 templates and from
  666 ms to 37 ms at 5,000. `renkin-forward benchmark` uses it, so `elapsed_ms` no
  longer includes rule compilation. Refs #61.

- Model manifests can record the chematic fingerprint they were built against
  (`fingerprint_name` / `fingerprint_version`, both optional): an `nn-scoring`
  build refuses a manifest whose version differs from the linked chematic, and
  `renkin-fp --fingerprint-version` prints the value to record. Default
  behaviour and outputs are unchanged.

### Changed

- The default heuristic is documented as inadmissible, and the "A\* returns the
  cheapest route" claim is withdrawn. The SA-based `h` charges up to 1.5 per
  unsolved molecule against a one-step true cost near 1.0, and counts
  duplicate frontier molecules twice; on 189 exhaustively searchable targets
  the first A\* route is not the cheapest in 71 of them (38%). Comments and
  docs now say so, `SearchConfig::optimality()` returns `"none"` for both
  strategies, and tests pin the known suboptimal first routes and show that a
  lower-bound heuristic matches exhaustive search. Search behaviour is
  unchanged.
- Search is faster with no change to its output. `split_fragments_from_canonical`
  memoizes standardized fragments in a bounded thread-local map: 70% (policy
  `disabled`) to 80% (`conservative`) of its calls repeated a fragment already
  seen for the same target. Interleaved A/B, one thread, 100 targets:
  `disabled` 23.9s -> 19.9s (-17%), `conservative` 30.1s -> 21.6s (-28%), with
  identical `route_digest` and candidate counts in both arms.
- Update the `chematic` facade and optional `chematic-rxn` from 1.2.1 to
  1.3.17, and the standalone `tools/chemical-space-eval` with them. The
  deprecated `inchi_*` helpers are replaced by their documented
  `approximate_inchi*` aliases, so `vendor_stock` keys are unchanged. No
  route-coverage or search-speed change is claimed without a fixed benchmark
  cohort.
- RENKIN's local `sa_score` copy is gone: `chematic::chem::sa_score` measures
  1.01x against it (500 targets x 20 rounds, identical sums), so the copy no
  longer pays for itself. `tests/sa_score_parity.rs` still pins the values.
- `src/main.rs`, `src/chem_env.rs` and the search/candidate modules are split
  into submodules (`src/cli/`, `src/chem_env/`, `src/search/`). No behaviour
  change; public paths are unchanged.
- `search_speed_bench` takes `--ring-context-policy`, so a speed run states
  the policy it measured.

### Documentation

- Issue #61 (forward prediction): a leakage-safe, train-extracted USPTO-50k
  baseline, the miss taxonomy behind it, and the template-count versus
  coverage/latency curve on the validation split.

## [1.0.17] - 2026-12-12 "MCP Route Selection"

### Upgrade notes

- **MCP tool results gain `structuredContent`.** Modern (2026-07-28) clients
  and handshake clients that negotiate 2025-06-18 or later now receive
  `outputSchema` in `tools/list` and `structuredContent` from
  `find_routes`, `plan_with_constraints`, `find_pareto_routes`,
  `validate_route`, and `explain_route`. Text results are kept, and now print
  each route's `route_id`. 2024-11-05 / 2025-03-26 clients keep the
  text-only shape.
- **`validate_route` / `explain_route` no longer require `smiles`:** they
  take `smiles` or a `route_id`. `validate_route` with `smiles` still
  searches and checks the top route, and now reports more checks than atom
  balance (see *Added*).
- **Invalid tool arguments are a tool error, not a protocol error**, for
  modern clients (see *Fixed*).
- **`initialize` echoes 2025-03-26, 2025-06-18 and 2025-11-25** when a client
  requests them, instead of always answering 2024-11-05.

### Added

- `renkin-mcp` answers `ping` in every connection state, negotiates the
  `initialize` revisions 2024-11-05, 2025-03-26, 2025-06-18, and 2025-11-25
  (echoing a supported request, otherwise the latest), and supports
  `--version` / `--help` for host install health checks.
- Releases attach prebuilt `renkin` + `renkin-mcp` archives with SHA-256 sums
  for Linux (static musl, x86_64/aarch64), macOS (arm64/x86_64), and Windows
  (x86_64), with `cargo binstall` metadata.
- MCP route selection: `find_routes`, `plan_with_constraints`, and
  `find_pareto_routes` declare an `outputSchema` and return
  `structuredContent` with, per route, a session-scoped `route_id`, a
  `route_hash`, the step list, and starting materials, plus a `search`
  section with the applied settings, the stop reason, and an `outcome` that
  separates "target in stock", "routes found", "no route, search exhausted",
  and "no route, budget exhausted". `validate_route` and `explain_route` take
  a `route_id` and work on that exact route without searching again;
  `validate_route` lists the checks it ran and what it does not evaluate. The
  per-session store is bounded (256 routes, 8 MiB); expired and unknown ids
  are explicit errors. Handshake clients on 2025-06-18 or later get the
  structured output too; 2024-11-05 / 2025-03-26 clients keep the text-only
  shape, which now prints each `route_id`.
- `docs/guides/mcp.md` documents the handshake (2024-11-05 to 2025-11-25) and
  modern (`server/discover`, 2026-07-28) sessions separately; both examples
  are executed verbatim by `tests/mcp_cli.rs`, and release binaries are
  smoke-tested through `tools/list` and one `tools/call` for every advertised
  revision (`scripts/mcp_release_smoke.sh`).
- Official wheels for Linux riscv64 (manylinux_2_31), musllinux x86_64/aarch64,
  and macOS x86_64.

### Changed

- Release workflow publishes to PyPI, npm and crates.io via trusted publishing (GitHub Actions OIDC) when a trusted publisher is registered, falling back to the `PYPI_TOKEN` / `NPM_TOKEN` / `CARGO_REGISTRY_TOKEN` secrets otherwise. npm releases now carry provenance. A manual run of the Release workflow checks the registrations without publishing.

### Fixed

- MCP (2026-07-28): arguments that fail a tool's `inputSchema` are now a tool
  result with `isError: true` instead of a `-32602` protocol error, matching
  the released 2026-07-28 schema (checked against the vendored RC schema:
  the only structural differences are in `subscriptions/listen`, which
  RENKIN does not implement). Unknown tool names stay `-32602`.
- A panic inside an MCP request handler now returns a `-32603` internal error
  for that request instead of terminating the server and the client session.

## [1.0.16] - 2026-12-10 "Constraint-Aware Search and Bring-Your-Own Models"

### Upgrade notes

Read these before upgrading a pipeline whose outputs you compare across
versions.

- **Route output can change for runs on the shipped template corpus.** The
  ring-context guard now defaults to `conservative` when the loaded templates
  (CLI `--templates`, Python `find_routes(templates_path=...)`) are the corpus
  the embedded sidecar was generated from (Issue #72, see *Changed*). Pass
  `--ring-context-policy disabled` (Python: `ring_context_policy="disabled"`)
  to get the 1.0.15 behaviour. Runs on the built-in rules, and runs on any
  other template file, are unaffected.
- **Constrained searches can return more, and different, routes.** Route
  constraints are now enforced inside the search, so a rejected route no
  longer uses up a `max_routes` slot (Issue #296, see *Added*). This applies
  to the CLI `--constraints`, the Python constraint keywords and the MCP
  `plan_with_constraints` tool. Unconstrained searches are byte-for-byte
  unchanged.
- **Rust API:** `SearchConfig` and `SearchStats` gained a public
  `route_constraints` field. Code that builds either struct with an
  exhaustive literal must add the field (`..Default::default()` keeps
  compiling); prior 1.0.x releases have added fields the same way. No public
  function or type was removed, and every new Python and MCP argument is
  optional.
- **Security:** `serde_json` is updated to 1.0.157 for three RustSec
  advisories (see *Changed*).

### Added

- Guidance on `--beam-width` / `beam_width`, measured rather than asserted
  (Issue #296, item 4). The unbounded default (`0` = unlimited A\*) turns out
  to cost 64x the frontier expansions and 11x the wall time of
  `--beam-width 100` while returning the same routes for the same targets --
  on 100 USPTO targets both solve the *same twelve*, and tripling the
  unlimited run's budget adds none. The CLI usage text and
  [the Python API guide](docs/api/python.md#choosing-a-beam-width) now say so
  and point at `--search-profile balanced`, which already sets a beam of 100.
  The default itself is unchanged: flipping it would change the routes every
  existing caller gets.

- `renkin.validate_templates(path)` and a documented end-to-end path for
  bringing your own rules and your own single-step model (Issue #296 item 5).
  `renkin doctor templates` has validated a rule-set file since Issue #100,
  but the checks lived in the CLI binary, so the Python and library surfaces
  could load a template file with no way to find out first whether its lines
  would load, what provenance it records, or how many of its rules are
  concretely applicable -- a training or extraction pipeline had to shell out
  to the CLI or guess. The report moved to `renkin::template_doctor` and is
  now reachable from Python; the CLI's output and exit codes are unchanged,
  and a test asserts the binding and `renkin doctor templates --output json`
  return the same JSON. The new
  [Bring Your Own Rules and Model](docs/guides/custom-rules-and-models.md)
  guide documents extraction, validation and planning as one path, alongside
  the Python single-step model.

- A single-step retrosynthesis model can now be supplied from Python:
  `renkin.find_routes(..., retro_generator=callable)` (Issue #296, item 5).
  Until now the only way to plug in a model was a Rust build or a pre-computed
  artifact, which was the largest gap against planners whose model is a
  swappable Python object. The callable is invoked as
  `(target, depth, max_proposals)` and may return precursor sequences or
  dicts with `precursors`/`confidence`. It goes through the existing
  `RetroGenerator` boundary, so the native rules run first and the model is
  asked only about targets they leave unsolved, proposals are validated as
  chemistry before becoming steps, and each step carries the declared
  `retro_generator_id`/`retro_generator_version` provenance (an unpinned
  artifact is recorded as `unpinned:python-callable` rather than left blank).
  The boundary is fail-closed: a callable that raises or returns the wrong
  shape abstains, and the run falls back to the rules alone.

- `--search-strategy a_star|beam` and `search_stats.strategy` (Issue #296,
  item 4, step 2). The strategy a run used was derivable only from
  `--beam-width`, and nothing reported it, so a script that meant to run a
  beam could silently run unlimited A\* because a `--beam-width` was dropped
  somewhere. The flag asserts the caller's expectation and fails loudly when
  it disagrees with the effective beam width (0 is `a_star`, positive is
  `beam`, including the width a `--search-profile` sets); it never changes
  which strategy runs. `renkin capabilities` and the MCP capability contract
  now list the available strategies. Every surface uses one spelling,
  `a_star`: the flag, `search_stats.strategy` (CLI and Python), `renkin
  capabilities` and the MCP contract, so a reported name can be passed back
  to the flag as is. The flag also accepts `a-star` as an alias.

- The MCP planning tools (`find_routes`, `find_pareto_routes`,
  `plan_with_constraints`) now accept the search budgets the native CLI and
  the Python binding have carried for several releases: `beam_width`,
  `max_expansions`, `max_tree_size`, `max_branching`,
  `exclude_target_from_stock` and a cooperative `timeout_secs`
  (Issue #296, item 2). Previously an agent could bound an MCP search only by
  `depth`. Parsing and enforcement live in one place, so every tool refuses
  the same values with the same message; absent means unlimited and a zero is
  refused rather than read as "stop before doing anything". When a budget ends
  the search the response opens with `Search stopped by budget: <names>`, so a
  truncated answer is distinguishable from a complete one. The deterministic
  budgets are standard-search arguments and are refused, not ignored, under
  `search_mode: coverage`. Advertised in both protocol eras' `tools/list`
  schemas and in the capability contract (`search.budgets`,
  `search.budget_tools`, `search.in_search_route_constraints`).

- Route constraints are now enforced *inside* the search, at its
  route-acceptance boundary, instead of being applied to the finished result
  set by each caller (Issue #296). `SearchConfig::route_constraints`
  (`renkin::constraints::RouteConstraints`) covers `max_steps`,
  `max_route_cost`, `min_confidence`, `min_success_probability`,
  require/avoid building blocks, require/avoid reaction families, and the
  existing element masks, which are folded in automatically. A rejected
  complete route no longer consumes one of the `max_routes` slots: the search
  keeps going until it has `max_routes` *eligible* routes or a budget stops
  it, so a constrained query no longer silently loses routes that lay just
  outside the unconstrained budget. `search_stats.route_constraints` reports
  how many complete routes were rejected and by which clause, so "no eligible
  route within this budget" is distinguishable from "no route exists". The
  CLI (`--constraints`), Python (`find_routes` keyword arguments) and the MCP
  `plan_with_constraints` tool all delegate to that one implementation; the
  ordering-only `prefer_reaction_families` clause is unchanged. An
  unconstrained search is byte-for-byte unchanged, output and stats JSON
  included.

- Add `renkin.audit_route_file(path, ...)` and `renkin.read_route_text(path)`
  to the Python package, so a planner's output file can be audited by path
  instead of only as a string. Gzip is detected from the leading bytes rather
  than the extension, which covers `aizynthcli --output out.json.gz` and
  SynPlanner's `results.json.gz` as written; regular files only, no symlinks,
  and the same 64 MiB ceiling `renkin audit-route` applies before and after
  decompression. Pure Python over the unchanged `audit_route`: no audit
  behavior changes, and a gzipped file and a decompressed copy of it audit to
  identical reports, `audit_manifest.input_sha256` included.

- `--format explain` now prints template-level `condition_candidates` and
  `reported_yields` from a `schema_version: 1` evidence sidecar, each with its
  cited references. Previously only substrate examples and warnings were
  shown (#41).

- `--format html` and `renkin report` show each step's reaction family,
  rule-author default conditions, curated conditions, reported yields,
  examples, warnings, and references, labelled by provenance. A saved JSON
  result keeps this information when rendered (#41).

- `examples/search_speed_bench.rs`: fixed-corpus search speed benchmark with
  per-stage attribution (match/apply vs. precursor post-processing vs. SA
  precompute) and top-1 route digests, plus
  `chem_env::apply_retro_phase_nanos` under `perf-instrumentation`.

- `tests/apply_retro_duplicate_outcome_guard.rs`: count-based regression
  guard for the duplicate-outcome re-processing above.

- Warn on stderr, at template-load time, when `--templates` loads extracted
  templates that no ring-context metadata covers and no `--ring-context-policy`
  is given: those templates carry no ring-membership information, so
  ring-breaking disconnections go undetected (Issue #72). Diagnostic only.
  The shipped template corpus no longer reaches this warning: it is guarded
  by default (see *Changed* below).

### Changed

- Internal refactor, no behavior change: the search frontier now lives behind
  a `SearchStrategy` seam (`BestFirstStrategy` = today's `BinaryHeap` on
  `f = g + h` plus `beam_prune`), so the main loop no longer touches a heap
  directly (Issue #296, item 4, step 1). Proposal generation, deduplication,
  stock semantics, route integrity, the route-constraint gate and every
  budget stay shared, which is what makes an alternative frontier discipline
  (Retro*, MCTS) a new implementation rather than a new branch in the loop.
  Verified byte-for-byte against the previous build on four targets across
  A*, beam, and reserved-diversity-beam configurations with
  `--search-diagnostics --search-stats`: every field is identical except
  `search_stats.search_elapsed_ms`, which is wall clock.

- Stream `.smi` stock files in `ChemEnv::load` and give stocks their own size
  caps, so a realistic vendor catalog can be loaded at all (Issue #86). The
  loader used to read the whole file plus a UTF-8 copy of it into memory under
  the shared 64 MiB text cap, which rejected anything past roughly 4M rows: a
  5M-row, 80 MB stock failed with `resource_exhausted` in 0.1 s and now loads
  in 58 s at 420 MiB peak. Where the old path did work it now costs less: a
  1M-row, 41 MB stock went from 37.7 s / 178 MiB to 34.4 s / 141 MiB. New caps
  are `MAX_STOCK_FILE_BYTES` (2 GiB, streamed, shared with the importer) and
  `MAX_COMPILED_STOCK_BYTES` (1 GiB, read whole because the decoder verifies
  hashes over the full payload); `MAX_STOCK_DATA_ROWS` goes from 1.1M to 20M to
  clear the 17,422,831-compound ZINC catalog #86 tracks. Row-level behaviour,
  the normalization contract and stock identity are unchanged. Measurements,
  the extrapolation to 17.4M compounds and its caveats are in
  `data/compiled_stock/findings.md`.

- Default the ring-context guard to `conservative` when the loaded
  `--templates` content is the corpus the built-in sidecar was generated from
  (Issue #72). Extracted templates carry no ring-membership information, so
  until now a `--templates` run silently applied them with no ring-topology
  guard at all. The sidecar for the checked-in corpus is embedded in the
  binary, so this needs no data directory and no new flag; a template file it
  was not generated from has no metadata, stays unguarded, and says so on
  stderr. `--ring-context-policy disabled` is the explicit opt-out, and an
  explicit policy no longer needs `--ring-context-sidecar` for the shipped
  corpus. Coverage tiers are excluded, since coverage mode rejects an active
  policy outright. The 500-target Conservative-vs-Disabled ablation found no
  statistically significant difference in `route_to_configured_stock`
  (-0.8pt, 95% CI [-1.6, -0.2], p=0.125, n=4 discordant pairs), but route
  output can change: `scripts/compare_renkin_adapter.py` now passes
  `--ring-context-policy disabled` explicitly for a Disabled arm, and
  reproducing any archived Disabled measurement requires that flag.
  The Python binding resolves the guard the same way: `find_routes(
  templates_path=...)` on the shipped corpus runs `conservative`, a template
  file of its own runs unguarded with a `UserWarning`, and the new
  `ring_context_policy` / `ring_context_sidecar_path` arguments mirror the CLI
  flags (`ring_context_policy="disabled"` is the opt-out). Python search
  output can therefore change for the shipped corpus in the same way.

- Update the `chematic` facade, optional `chematic-rxn`, and `renkin-forward`
  dependency from 1.0.31 to 1.3.3 (via 1.1.1, 1.2.0 and 1.2.1), keeping the
  CheMatic-family lockfile entries aligned, and refresh semver-compatible
  transitive dependencies in `Cargo.lock`. SMARTS hint handling was adapted
  for 1.1.1's new atom and bond primitives without collapsing unsupported
  predicates into misleading hints. The workspace test suite, clippy, and
  native, Python, nn-scoring, perf-instrumentation, and WASM build checks
  pass. No route-coverage or search-speed change is claimed from the
  dependency update itself; the measured speed changes are under *Fixed*.

- Update `serde_json` to 1.0.157 in `Cargo.lock`, which resolves
  RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659 reported against
  1.0.151.

- Update `pyo3` from 0.29 to 0.30 for the Python bindings (no source change).

- Drop the unused wasm-only `getrandom` 0.2 dependency; CheMatic no longer
  needs it on `wasm32-unknown-unknown`.

- Update the standalone `tools/chemical-space-eval` tool from `chematic` 0.11
  to 1.3.3.

- Keep invalid reaction products fail-closed when CheMatic now rejects them
  before RENKIN's own integrity checks. Regression tests check the native
  rejection reason and independently exercise RENKIN's fallback guard.

- Rebaseline synthetic forward-benchmark fixtures for the changed product
  sanitization and stereochemical candidate ordering. The frozen extracted
  alcohol-to-ketone templates with implicit product hydrogen currently yield
  no accepted product under 1.1.1; repairing those templates would change
  their IDs and requires separate provenance and coverage measurement. No
  search-success or speed equivalence with earlier releases is claimed.

### Documentation

- Bring the guides and API references in line with this release's behavior:
  route constraints are enforced inside the search (Python API, private-stock
  policy, Rust API, and the ASKCOS/Syntheseus first-route note), the Python
  budget, stock-semantics, route-set and diagnostics arguments are listed,
  `--search-strategy` / `search_stats.strategy` and the ring-context guard's
  new default are documented, the parity guides point to `retro_generator`
  and template extraction instead of listing them as missing, the
  [Bring Your Own Rules and Model](docs/guides/custom-rules-and-models.md)
  guide uses a CLI command that exists, the CLI usage text states the
  ring-context default, the README's coverage floor matches CI (89%), and
  this Unreleased section is merged into one heading per change type.

### Fixed

- The published crate could not be built: the ring-context sidecar the
  binary embeds (`data/ring_context_metadata_500.json`) was still listed in
  the package `exclude` list, so `cargo publish` failed to verify the
  tarball. The file (313 KB) now ships with the crate.

- Search speed: `apply_retro` no longer derives precursors once per reaction
  match, only once per distinct product graph. chematic 1.0.31 began
  preserving different atom-map orientations over the same atom set, and
  reaction matching deliberately does not uniquify embeddings by target atom
  set, so 45% of the product sets returned on the fixed 100-target corpus
  (78,647 of 172,981) were re-canonicalized, re-split and re-validated only
  to be discarded by the candidate dedup downstream. This was the v1.0.13 ->
  v1.0.14 regression: 20.56 s -> 31.50 s over that corpus for byte-identical
  routes. The proposal path is now faster than v1.0.13 (14.86 s vs 16.11 s)
  despite 79% more chematic matches, and total time drops from 29.21 s to
  23.27 s against current `main`. Routes, expanded nodes, stock-reaching
  count and forward-check results are unchanged. Product sets that differ,
  including only in stereochemistry, all still produce their own candidate.
  See `docs/benchmark/search-speed-regression-v1.0.14.md`.

- Search SA-score scoring is about twice as fast again. Since chematic
  1.2/1.3, `sa_score` builds a full ring descriptor bundle that now also runs
  the RDKit-profile rotatable-bond and HBA SMARTS matchers, none of which the
  score uses; this doubled the SA precompute stage after v1.0.14. RENKIN now
  computes only the three ring terms the score reads and keeps chematic's
  formula, so scores are bit-identical (`tests/sa_score_parity.rs`). On the
  100-target speed benchmark, SA precompute drops from 7.3s to 4.1s and p95
  from 671ms to 618ms (v1.0.13: 628ms), with identical routes.

- Repair the `rust-coverage` CI gate, which had been failing on every branch
  (including dependency-only PRs) since the runners moved to rustc 1.100:
  the pinned `cargo-llvm-cov` 0.8.7 mis-measures that toolchain's profiling
  output, reporting 39868/54484 (73.17%) where 0.9.4 reports 39868/44507
  (89.58%) for the same tree. Bump the pin to 0.9.4, set the line-coverage
  floor to 89% in one place with the measured percentage always printed, and
  mirror it in `codecov.yml`. Restoring the 90% floor with real tests is
  tracked separately; no test or production code changed here.

## [1.0.15] - 2026-10-10 "Rust Coverage and Documentation"

### Documentation

- Add an Ask DeepWiki badge to the English, Japanese, and Chinese READMEs.

### Testing

- Add canonicalizer, doctor, pool-generator, benchmark CLI, and MCP-tool
  regression tests. Native Rust workspace line coverage rose from 88.27% to
  90.41% in local LCOV; require at least 90% in CI and upload the report to
  Codecov for the README badge. Python and WASM are outside this measurement.

## [1.0.14] - 2026-10-03 "chematic 1.0.31 and Documentation Refresh"

### Changed

- Update the `chematic` facade and optional `chematic-rxn` dependency to
  1.0.31. Ring-context regression tests now account for both reaction-match
  orientations reported by this version while checking the same unique
  precursor sets and rejection policy.
- Fix a duplicate atomic import that prevented `perf-instrumentation` builds.

### Documentation

- Align the roadmap, workboard, and Japanese benchmark overview with v1.0.14
  and the registered Phase 55 result; retain earlier cohorts as historical
  evidence. Remove links to ignored local agent notes and shorten the WASM,
  Python, and quick-start guides without changing their API contracts.

## [1.0.13] - 2026-09-27 "SynPlanner Planning Reports"

### Added — closing remaining SynPlanner gaps

- `--format html` (CLI) / `renkin.routes_html(find_routes_json, ...)`
  (Python) / `report::routes_html_report`: a self-contained, script-free HTML
  route report with 2D molecule depictions from chematic-depict, similar to
  SynPlanner's route visualisation. Molecule cards carry badges that keep exact
  `stock` separate from an opt-in `size terminal`.
- `renkin batch --input targets.smi --output-dir DIR [--jobs N] [--html] [--
  search options]` plans many targets, as SynPlanner's `synplan planning`
  does. For each target it writes a JSON result (with search stats) and an
  optional HTML report. It also writes `summary.csv` in input order and
  `manifest.json`. Each target runs the normal search, so every search option
  applies unchanged. The default is one job, and existing results are never
  overwritten without `--overwrite`; the guard covers the manifest and route
  artifacts as well as the CSV summary.
- `--search-stats` (CLI) / `search_stats` (Python) reports tree statistics,
  as SynPlanner's `Tree.report()` does: the full `SearchStats` without the
  crowd-out block, plus nodes generated, routes returned, termination, and
  search wall time. It is reported even when routes are found; previously
  these counts appeared only in no-route diagnostics.

### Changed

- New default Cargo feature `depict` (`chematic/depict`, pure Rust) for the
  HTML report. Its rendering dependency graph adds explicitly reviewed
  permissive BSD-2/3-Clause components alongside MIT/Apache-2.0. WASM builds use
  `--no-default-features` and do not include it. A native build without it
  rejects `--format html` and `batch --html` with a clear error.

## [1.0.12] - 2026-09-27 "Planner Interoperability Controls"

### Added — SynPlanner feature parity

- `--small-molecule-terminal <N>` (CLI) / `small_molecule_terminal` (Python) /
  `ChemEnv::with_small_molecule_terminal`: SynPlanner `min_mol_size` /
  `exclude_small`. During search, a molecule with at most N heavy atoms is
  treated as a route terminal. The option is opt-in and does not change stock
  membership: `is_building_block*`, audits, and stock reports are unaffected,
  and the new `is_search_terminal*` methods carry the relaxed check. JSON lists
  each route's non-stock (size-terminal) leaves, so they are never mistaken for
  purchasable stock.
- `renkin audit-route` now reads SynPlanner's `--export_routes` public-contract
  results (`synplan-routes/1`, `{target_smiles: [RouteNode, ...]}`, including
  `results.json.gz`). The format is auto-detected or selected with
  `--format synplanner`. Routes are identified as `<target>#<index>`. This
  closes the adapter scope gap previously tracked in `bridge::synplanner`.
- `--format synplanner` and `bridge::synplanner::routes_to_synplanner_export`
  export routes in SynPlanner's `write_routes_json` shape (`{route_id:
  RouteNode}`). Reaction SMILES are forward and not atom-mapped;
  `rule_source` is `renkin` and `rule_key` is the RENKIN template ID. No
  `rule_id` or `step_id` is invented. The export round-trips through
  `audit-route`.
- `--max-tree-size <N>` (CLI) / `max_tree_size` (Python) /
  `SearchConfig::max_tree_size`: SynPlanner `max_tree_size`. The search stops
  once N search nodes exist and never exceeds that number. This sets
  `SearchStats::tree_size_limit_reached` and records `nodes_generated`, which
  is not serialized. The CLI and Python report
  `termination: tree_size_limit_reached`. Standard mode only.
- `--priority-templates <file>` / `--priority-rules <a,b>` (CLI) /
  `priority_templates` (Python) / `SearchConfig::priority_templates`:
  SynPlanner `use_priority`. In every expansion, a proposal from a listed
  template or rule receives the cheapest sibling's step cost. Names that match
  no loaded rule are reported. Repeated application to a fixpoint
  (`priority_rule_multiapplication`) is not implemented.

### Added — ASKCOS and Syntheseus feature parity

- `--max-expansions <N>` (CLI, `renkin-bench`) / `max_expansions` (Python) /
  `SearchConfig::max_expansions`: a deterministic expansion budget, equivalent
  to Syntheseus `limit_iterations` and AiZynthFinder `iteration_limit`. When it
  is reached the search stops, sets `SearchStats::expansion_limit_reached`, and
  keeps the routes found so far. The CLI and Python report this as
  `termination: expansion_limit_reached`. The public `SearchTermination` enum
  is unchanged, so downstream exhaustive matches keep compiling, and the opt-in
  retry passes do not retry a run that stopped on this budget. Standard mode
  only.
- First-route receipt: `SearchStats::first_route_nodes_expanded` and
  `first_route_expansion_calls` (deterministic) record how much search work
  was done before the first route passed the acceptance boundary.
  `first_route_elapsed_us` is native-only wall time and is not serialized.
  They are exposed through `--first-route-stats` (CLI `first_route`,
  `renkin-bench` per-target `first_route_*`) and `first_route_stats`
  (Python). This follows Syntheseus's time and calls to first solution and
  supplies the first-route event that Phase 55 left `not_measured`.
- `--ban-molecules <path>` / `--ban-smiles <A,B>` (CLI) / `banned_molecules`
  (Python) / `SearchConfig::banned_molecules` + `search::banned_molecule_set`:
  ASKCOS banned chemicals. A banned molecule is identified by the stock
  identity policy and removed as a precursor at proposal time, so it never
  appears anywhere in a route. A banned target is rejected.
- `--max-bb-price <X>`: an ASKCOS `max_ppg`-style cap that drops `--stock` CSV
  entries priced above X. It uses the CSV's price column and unit, keeps and
  counts unpriced entries, and reports kept/excluded counts.
- `--max-branching <N>` (CLI) / `max_branching` (Python) /
  `SearchConfig::max_branching`: ASKCOS `max_branching` and AiZynthFinder
  `cutoff_number`. Each expanded molecule keeps at most N distinct precursor
  sets, cheapest first. All sources of a kept set are retained.
- `--route-diversity` / `--diversity-radius <r>` (CLI) / `route_diversity`,
  `diversity_radius` (Python), backed by `diversity::route_packing_number`: the
  Syntheseus-style route-set packing number, meaning the largest subset of
  routes that are pairwise distinct under reaction-Jaccard distance. The
  default radius of 0.999 counts reaction-disjoint routes. Branch-and-bound is
  exact within a fixed budget; if the budget runs out, the result is reported
  as a lower bound.
- `renkin capabilities` advertises the new search options.

## [1.0.11] - 2026-09-27 "AiZynthFinder Workflow Parity"

### Added — AiZynthFinder feature parity

- `--time-limit-secs <N>` (CLI) / `time_limit_seconds` (Python): a wall-clock
  budget for standard search, equivalent to AiZynthFinder `time_limit`. It uses
  the existing cooperative `SearchControl` deadline, keeps routes found before
  the deadline, and reports `time_limit_secs` plus `termination`
  (`completed`/`deadline_exceeded`) in JSON. Coverage and recovery modes keep
  their own timeout flags and reject this one.
- `--exclude-target-from-stock` (CLI) / `exclude_target_from_stock` (Python) /
  `SearchConfig::exclude_target_from_stock`: AiZynthFinder's option of the same
  name. The target is never a stock terminal, so an in-stock target receives
  synthesis routes and no depth-0 route. Precursor stock identity is unchanged.
- `renkin expand` (CLI), `renkin.expand()` (Python), and `renkin::expand`:
  single-step expansion equivalent to AiZynthFinder `AiZynthExpander`. It reuses
  the search's one-step proposal path, merges by canonical precursor set, marks
  exact stock membership for each precursor, and orders by heuristic step cost,
  then by in-stock count. The order is not a policy probability or a feasibility
  claim.
- `--cluster`, `--n-clusters <K>`, `--max-clusters <N>` (CLI JSON) and
  `cluster`/`n_clusters`/`max_clusters` (Python), backed by
  `renkin::route_distance`: a route distance matrix and cluster labels,
  equivalent to AiZynthFinder `route_distances` and `RouteCollection.cluster`.
  The distance is a unit-cost Zhang–Shasha tree edit distance over canonically
  ordered molecule/reaction trees; it is not AiZynthFinder's fingerprint-weighted
  distance. Clustering uses average linkage, with the cluster count chosen by
  silhouette or fixed by the caller.
- `--format aizynth` (alias `aizynthfinder`): exports routes as an
  AiZynthFinder `trees.json`-shaped array of `ReactionTree` dicts. Reaction
  SMILES are written in retro direction and are not atom-mapped. RENKIN does not
  fabricate `mapped_reaction_smiles` or policy fields. The export round-trips
  through `renkin audit-route --format aizynthfinder`.
- `renkin capabilities` now advertises `standard_time_limit`,
  `exclude_target_from_stock`, `route_clustering`, `export_formats`, and the
  experimental `expand` command.

## [1.0.10] - 2026-09-26 "Dependency Refresh and Documentation Consolidation"

### Dependencies

- Updated the workspace `chematic` and optional `chematic-rxn` dependency family to 1.0.26.
- Updated optional ONNX scoring to `tract-onnx` 0.23.8 and the offline
  ring-context tooling to `huggingface-hub` 1.32.0.

### Documentation

- Condensed the security policy and the Python, MCP, forward-tool, route-audit,
  and reaction-evidence guides around their current bounded interfaces and
  explicit evidence limits.
- Consolidated the English, Japanese, and Chinese READMEs around installation,
  first plan/audit commands, interface selection, and explicit claim limits.
- Replaced the historical-progress-heavy roadmap and task ledger with compact
  v1.0.10 workboards that point to immutable benchmark artifacts and release
  history instead of duplicating them.
- Promoted the registered Phase 55 r2 record to the public benchmark overview
  and grouped the documentation-site navigation by planning, audit, interop,
  and forward-tool workflows.

## [1.0.9] - 2026-09-22 "Typed Route Diagnostics and Agent Limits"

### Added

- Added optional audit-finding locations: `occurrence_path` identifies the
  concrete route-tree occurrence and `step_index` identifies a decomposing
  report step. The existing verdict and finding codes are unchanged; route-wide
  findings retain no invented location.
- Added a non-authoritative atom-mapping receipt to every audited step. It
  records duplicate reactant/product map labels, product-only labels, and the
  normalized parent-child producer/consumer boundary as `valid`, `invalid`,
  or `not_evaluable`. It never completes maps or changes an existing route
  verdict.
- Added WASM `capabilities()` fields for stable search/audit limits, accepted
  audit formats and policies, network stance, and the absence of cooperative
  cancellation. The browser playground now gives audit requests the same
  bounded, termination-and-Worker-respawn cancellation behavior as search.
  A real-browser regression cancels a 100,000-route audit, verifies the next
  audit succeeds after respawn, rejects the stale reply, and observes no
  console logging of the private route input.
- Added Python `capabilities()` with versioned search, audit, and forward
  limits; accepted route formats and policies; local-filesystem/network
  stance; and the precise Stage-2-only timeout boundary. Wheel tests derive
  over-limit calls from the payload and require the installed extension to
  reject them.
- Added `renkin capabilities`, a JSON-only capability contract for the root
  CLI. It distinguishes the CLI's local gzip/interchange audit surface from
  Python/WASM and records the MCP `tools/list` discovery boundary without
  claiming arbitrary external-route import through MCP.
- Added the corresponding MCP capability contract to modern
  `server/discover` under `capabilities.experimental`. It lists the actual
  stdio, network, caller-path, search-limit, timeout, cancellation, and
  refusal boundaries while retaining `tools/list` as the only source for
  complete per-tool schemas. The legacy MCP envelope is unchanged.
- Added public trusted-route-operation and Phase 55 performance-receipt
  contracts. The latter explicitly preserves missing historical RSS and
  time-to-first-route values as `not_measured`; it does not reinterpret an
  older coverage run as a speed result.

### Changed

- The pure-Python `AuditFinding` wrapper now preserves the additive
  `occurrence_path` and `step_index` wire fields instead of discarding them.
- The CI-executed Node/WASM quickstart now verifies that the machine-readable
  capability payload matches the search and audit boundaries enforced by the
  real exports. Rust tests cover every declared search maximum and audit
  route-text, stock-line, and JSON boundaries at the inclusive maximum, with
  over-limit rejection retained for route text, total stock text, stock lines,
  nesting, and token count.
- Corrected the Python audit documentation to include the already-supported
  SynPlanner input format.
- Added a provenance- and license-pinned SynPlanner 1.7.0 fixture sliced from
  the release's own committed route JSON. Its two steps normalize and forward
  replay successfully through the existing adapter; this is a scoped route-tree
  format check, not a claim about every model or the separate wrapper format.
- Updated the pure-Rust `chematic` dependency family to 1.0.19 and kept the
  direct instrumentation crate on the same registry release.

## [1.0.8] - 2026-09-16 "Evidence Chain and Reproducibility"

- Consolidated the long-form English, Japanese, and Chinese READMEs into
  compact reference pages; refreshed the public landing pages with the
  registered Phase 55 coverage result and its explicit performance boundary.
  The current comparison guide now links to frozen protocol/result records
  instead of duplicating their lab-notebook history. Added `scripts/README.md`
  as the maintained entry-point map for reproducibility tooling.

- Validated the O7 local evidence chain against a public, attributable
  ethyl-benzoate procedure: canonical re-import preserves the route and stock
  verdict while the source artifact remains redacted. Missing water, workup,
  and waste data stay `not_evaluable`; this is not a process-performance or
  chemical-validity claim.

- Added local `--receipt-bindings` verification for canonical v1 interchange.
  It checks the original local arguments/result bodies against an MCP
  receipt's hashes and deterministic ID, then binds only hashes, route/node
  IDs, and the final re-audit hash into the report. Raw tool material is never
  serialized. Added explicit-tree canonical interchange v2 library APIs for
  direct-purchase routes and repeated precursor occurrences, including the
  opt-in `audit-route --interchange-v2` export; v1 remains supported unchanged.
- Added an end-to-end receipt-chain regression fixture covering local MCP
  arguments/results, canonical v1 export, strict re-audit, and redaction of
  private tool material from the public evidence receipt.
- Added opt-in canonical interchange v1 re-audit: `renkin audit-route
  interchange.json --format interchange --stock stock.smi` reconstructs and
  re-runs structure, stock, element, and forward checks. It fail-closes on
  missing topology, duplicate decompositions, cycles, non-canonical SMILES,
  unknown v1 fields, or a reconstructed route-hash mismatch.
- Added opt-in local `--route-metrics` process-mass receipts, bound to an
  exact normalized route hash. PMI is computed only from explicitly supplied,
  complete required mass categories; E-factor additionally requires explicit
  waste mass. Missing data remains `not_evaluable`, and reported values stay
  distinct from recomputed values.
- Added `--route-metrics-sidecar` for local provenance binding: each ledger's
  claimed source hash must match the canonical hash recomputed from the
  caller-held artifact, while the report retains only source/sidecar/receipt
  hashes and never the raw artifact.
- Added local `--input-artifact` provenance receipts for image/SVG/PDF/text
  inputs. OCR/normalization/review metadata binds to the audited target while
  reports redact locators, raw predictions, normalized SMILES, and reviewer
  identifiers.
- Added post-audit `--audit-ranking` Pareto receipts and
  `--mechanistic-evidence` step receipts. Ranking cannot promote failed or
  partial routes; incomplete or non-comparable objective contracts remain
  explicit. Mechanistic evidence records external provenance only and never
  runs DFT or changes search ordering.
- Mechanistic evidence can now be projected into a post-audit ranking axis
  only when every route supplies exactly one record for the same step,
  quantity, unit, and origin; computed records must also share an identical
  calculation-context hash. It never averages route steps or mixes methods.
- Added `--weighted-ranking` for fixed-profile post-audit ranking. Each axis
  has declared bounds, unit, basis, direction, and a weight that must sum to
  one; missing or incompatible data is rejected rather than reweighted. The
  receipt records deterministic ±10% per-axis sensitivity scenarios.

## [1.0.7] - 2026-09-13 "Public Boundary and Benchmark Contract"

- The formal paired AiZynthFinder
  comparison continues. Existing VAL-200 point estimates do not establish
  superiority; an independent frozen TEST cohort and paired confidence
  intervals remain required before making that claim.
- Hardened the public WASM boundary with explicit limits for search depth,
  route count, beam width, candidate traces, target size, and element filters.
  Invalid or oversized inputs fail closed before search begins.
- Added checked numeric conversion and strict element-filter validation to the
  MCP search and constraint tools. Standard MCP search now supports an
  optional cooperative `timeout_secs` budget; coverage mode keeps its separate
  `coverage_timeout_secs` budget and reports `deadline_exceeded` on expiry.
- Extended comparison manifests with checked worktree state and a
  `configuration_id`, so resumed or finalized runs cannot silently mix source
  or configuration identities. Shared manifest input-file enumeration is now
  centralized to keep hashing consistent.
- Refactored private-stock attachment in the audit CLI without changing the
  report schema or policy behavior.
- Refactored chemical review and private-stock assessment into focused,
  deterministic helpers. The refactor reduces duplicated record construction
  and keeps policy ordering, review statuses, and serialized output unchanged.
- Documentation consistency pass: aligned the documented hand-crafted rule
  count with `default_rules()` (24), switched current branch and workflow links
  from `master` to `main`, and corrected the stock-identity description.

## [1.0.6] - 2026-09-11 "Model Boundary and Search Hot-Path Hardening"

- Search hot-path optimization: memoize both positive and negative building-block
  lookups within a search run, avoiding repeated stock-set probes for the same
  canonical SMILES without changing route ordering or search semantics.
- Model adapter hardening: static `TemplatePolicy` artifacts must now use the
  same `schema_version` as their manifest. Mismatches fail closed before the
  artifact can influence search ordering.

## [1.0.5] - 2026-09-10 "Staged Candidate Recovery"

- VAL-200再測定では、RENKINの`route_found`はAiZynthFinderと同率の
  134/200（67.0%）だった。これは同一条件での優位性を証明する結果ではなく、
  AiZynthFinderに対する優位性は未証明である。
- Added a full-recovery diagnostic for staged direct-candidate injection on the
  fixed 28-target gap set. The non-displacing policy improved strict validated
  routes from 5/28 to 9/28 (+4) with zero regression, timeout, or crash; this
  ties the existing graph-selector arm and does not establish superiority over
  AiZynthFinder. Evidence is stored under
  `data/comparison/formal_v1.0.3_candidate_20260909/full_policy_gap28/`.
- Fixed the candidate-graph selector to accept both JSONL pools and the
  hash-pinned static-generator `proposals` artifact. Artifact output preserves
  original candidate and provenance fields, while root-target candidates stay
  unbounded and only intermediate targets are capped. Added tests for format
  conversion, provenance retention, and non-displacing root selection.
- Added deterministic missing-target group export to
  `diagnose_competitor_route_coverage.py`. On VAL-200, all 310 target-level
  gaps produced candidates with the full 9,974-template set (20,808 rows,
  zero generation failures). Unioning the non-displacing expansion raised
  competitor-edge target coverage from 68/378 to 378/378 and exact precursor
  multiset matches from 52/378 to 265/378. This remains a candidate-coverage
  diagnostic until staged recovery confirms route regression=0.
- Completed the non-displacing VAL-200 recovery arm with the expanded union
  artifact. Native first attempt remained 133/200 and staged recovery remained
  143/200, with 10 recoveries, regression=0, strict validation 143/200,
  parseability 143/143, timeout 5/200, and crash 0/200. The larger candidate
  pool produced no additional route beyond the graph selector, so downstream
  scheduling and stock reachability remain the next bottlenecks.
- Added `verify_non_displacing_recovery.py`, a dependency-free gate that
  compares the first native recovery attempt with the final selected result
  per row and fails when a native success is displaced. Applied it to the
  completed VAL-200 run: baseline 133, final 143, recovered 10, regression 0,
  timeout 5, crash 0.
- Added opt-in bounded multi-hop stock lookahead to the candidate-graph
  selector. The fixed gap28 measurement recovered 8/28 with regression 0,
  but did not match the existing 9/28 graph-selector arm; the policy is
  retained as an experiment and is not enabled by default.
- Added opt-in diversity selection to the candidate-graph selector. It keeps
  the best candidate from each `(precursor count, source-rank band)` bucket
  before filling remaining slots, without using competitor labels or
  removing root candidates. On the fixed gap28 paired arm it reached 7/28
  (baseline 5/28, two recoveries) with regression=0, but remained below the
  existing graph selector's 9/28 and is therefore not enabled by default.
- Added `diagnose_candidate_mismatch.py` to classify the 113 competitor-edge
  precursor mismatches left after candidate-pool union. It found 42 partial
  overlaps and 71 cases with no shared precursor. With the supplied canonical
  stock, a conservative candidate-graph reachability check found 49 stock-
  reachable cases (24 partial, 25 no-overlap) and 64 unreachable cases; it
  deliberately makes no claim about chemical equivalence.
- The mismatch diagnostic now reports whether missing expected precursors are
  already stock-terminal. Among the 42 partial overlaps, 28 have a missing
  stock precursor and 14 require downstream exploration, separating stock
  identity/termination work from candidate-search work.
- Measured a diagnostic policy that preserves all 24 stock-reachable
  partial-overlap intermediate targets without capping them. It recovered 7/28
  (baseline 5/28) with regression=0, but remained below the graph selector's
  9/28 and is not enabled by default.
- Added diagnostic counters for direct-generator proposals, admissions, and
  integrity/parse/self-target rejections so candidate loss can be separated
  from downstream search loss without changing search behavior.
- Applied the counters to the fixed gap28 recovery arm: 23,685 generator
  proposals were supplied, 23,407 admitted, and 278 rejected at integrity;
  no SMILES parse rejection occurred. The arm finished at 7/28, confirming
  that downstream search and stock termination remain the limiting boundary.
- Propagated generator candidates into later element, beam, and depth retries
  after the dedicated generator stages miss. The fixed gap28 arm stayed at
  7/28 with regression=0 but p95 latency rose to 102.34 seconds, so this
  remains opt-in and is not enabled by default.
- Added a narrowly guarded complementary `boc_protection_retro` candidate
  generator for neutral primary/secondary aliphatic amines. It preserves the
  existing `boc_deprotection_retro` behavior and covers route representations
  that need an N-Boc precursor downstream. Focused chemistry and element-delta
  tests pass; the representative L1006 gap still has no strict route, so this
  is recorded as candidate-coverage progress rather than a benchmark win.
- Added `diagnose_competitor_route_coverage.py` to compare competitor route
  edges with a RENKIN canonical candidate pool, including fixed-cohort
  filtering and exact precursor-multiset matching. This reports candidate
  coverage separately from downstream stock reachability; it does not claim
  route success by itself.
- Added `expand_candidate_frontier.py` for bounded, offline intermediate
  expansion. Each round feeds newly discovered precursors to `renkin-pool-gen`
  and unions all rows, so staged candidate generation cannot displace earlier
  candidates; compiled-stock inputs stop at stock-terminal molecules.
- Paired the frontier cap at 32 and 256 intermediate targets on the fixed
  gap28 recovery arm. Both retained 7/28 with zero regression and no runtime
  failures; 256 produced 27,541 candidate rows but no new recovery and raised
  p95 total elapsed to about 95.0 seconds. Larger candidate volume is therefore
  not promoted as the default; selection and downstream stock reachability are
  the next targets.
- Added and measured a stock-aware frontier selector using parent-candidate
  stock-hit ratio, hit count, and source rank. The fixed gap28 arm produced
  5,333 union rows but remained 7/28 with zero regression or runtime failures;
  p95 total elapsed was about 102.0 seconds. Stock proximity alone is not
  promoted as the selection policy.
- Added `select_retro_generator_graph.py`, which ranks only intermediate
  targets by child-candidate count and child stock termination while preserving
  every root candidate. It is an offline, label-free selector intended for the
  next fixed-cohort paired measurement.
- Measured the graph selector on the fixed gap28 recovery arm: coverage rose
  from 7/28 to 9/28 by recovering `uspto50k_val#L274` and `#L370`; all seven
  previous successes were retained, with zero invalid runs or timeout/crash.
  All nine route trees were parseable. p95 total elapsed was about 101.5
  seconds, so the selector remains an opt-in candidate-stage policy.
- Applied the graph selector to VAL-200. The same-run native first attempt
  found 133/200 routes; staged recovery found 143/200, adding 10 routes with
  zero regression among completed native successes. All 143 selected routes
  were strict validated and parseable; five wrapper timeouts and no crashes
  were recorded. This remains a candidate-stage result, not a same-condition
  superiority claim against AiZynthFinder.
- Re-ran the two newly recovered targets with the same graph-selected artifact
  and recovery configuration: both remained route-found, strictly validated,
  and parseable, with no invalid run or timeout/crash.
- Added an opt-in widened direct-generator recovery stage. When callers set
  `retro_generator_slots` explicitly and the first generator stage completes
  without a route, recovery retries with up to twice the generator capacity
  (bounded by the existing proposal limit). Native candidates remain reserved
  ahead of both stages, so this does not change the regression boundary.
- Raised only the explicit, hash-pinned retro-generator artifact limit to
  128 MiB so a full intermediate-candidate fixture can be evaluated; the
  bounded 8-target check remained 2/8 (no gain over the stock32 fixture) while
  p95 RSS rose to about 606 MiB. Full-artifact admission is therefore retained
  for research diagnostics only, not as a default or formal benchmark arm.
- Added staged direct-generator augmentation: native successes are returned
  without generator expansion, while only completed native misses receive a
  second search with hash-pinned direct proposals. This prevents candidate
  augmentation from displacing existing successes.
- Added opt-in `retro_generator_slots` admission for staged retries: the
  native top-beam is retained first and direct-generator proposals use only
  explicit extra capacity. The default remains zero, so legacy beam behavior
  is unchanged; a 28-target common-stock remeasurement confirmed no
  regression, invalid route, timeout, or crash, but the current static
  fixture produced no additional route.
- Measured the full 500→5,000→9,997-template staged recovery on the fixed
  common-stock gap-28 cohort: strict coverage increased to 7/28, with all
  3/28 baseline successes preserved and no invalid, timeout, or crash rows.
  The additional recoveries were attributed to coverage, element-accounting,
  and beam stages; the latency/RSS increase keeps this path opt-in.
- Rebuilt a direct-generator fixture from the current full template input
  (9,974 rules loaded) for the fixed gap-28 cohort. The pool contained 2,676
  rows with zero empty targets, but staged admission remained at 3/28: no
  extra route was recovered, while baseline regression, invalid routes,
  timeouts, and crashes remained zero. This keeps the next work focused on
  reaction-center applicability, chemical validity, and downstream stock
  reachability rather than unbounded candidate growth.
- Added `scripts/diagnose_candidate_stock_frontier.py` to separate direct
  stock-terminal candidates from proposals that require downstream search.
  On the same 2,676-candidate gap-28 pool, only 3 candidates across 3 targets
  had every precursor in the common stock union; the remaining 25 targets
  require downstream expansion. Partial stock overlap is reported as a
  diagnostic, never as route success.
- Added the bounded `--retro-generator-slots` CLI control for explicit staged
  admission capacity. The default remains zero and the value is capped at
  1,000 proposals, making native-beam preservation and augmentation capacity
  reproducible in comparison manifests.
- Tested an exact-stock-aware ordering signal for the opt-in direct-generator
  arm and rejected it after paired measurement: gap-28 strict coverage fell
  from the prior 5/28 to 4/28. Stock proximity remains a diagnostic/selection
  signal, separate from chemistry-derived route cost.
- Added a coverage fallback for `bond_index`: only an empty indexed result
  or a non-empty indexed result that yields zero applicable proposals retries
  against the complete rule set. Non-empty successful indexed candidate sets
  and their ordering remain unchanged, and both fallback counts are exposed in
  search diagnostics. This addresses possible coarse-signature misses without
  changing the default non-indexed search.
- Extended the comparison harness with an explicit `--bond-index` arm and
  persisted both fallback counters in per-target diagnostics. On the fixed
  gap-8 smoke, both counters were zero with 1/8 routes found and no invalid,
  timeout, or crash rows; this rules out an index-empty cause for that sample.
- Measured the combined staged direct-generator and `bond_index` arm on the
  fixed gap-28 cohort: strict coverage remained 5/28 with zero baseline
  regression, invalid, timeout, crash, or fallback rows. This confirms that
  adding the coarse index to the current augmentation arm produces no extra
  recovery on this cohort.
- Added a route-integrity precheck for direct-generator proposals. Candidates
  that cannot satisfy the strict structural boundary are rejected before
  frontier allocation; native proposals remain unchanged, and the behavior
  is covered by unit and CLI regression tests.
- Paired 32-versus-48 intermediate-candidate admission. The 48-candidate
  arm fell to 4/28 from 5/28 and raised p95 RSS to about 208 MiB, despite
  zero baseline regression, invalid route, timeout, or crash. The 32-candidate
  stock-aware bound remains the selected opt-in configuration.
- Exposed `--retro-generator-slots` in the comparison harness and included
  its value in the RENKIN configuration identifier, so staged admission
  capacity is preserved in reproducible benchmark manifests.
- Preserved `best_upstream_rank` when converting candidate-pool rows into the
  static direct-generator fixture instead of replacing it with file order.
  A current-release remeasurement stayed at 3/28 on the fixed gap cohort with
  zero regression, invalid route, timeout, or crash; the remaining limitation
  is downstream expansion rather than rank transport.
- Tested bounded root-plus-intermediate augmentation: 2,617 intermediate
  targets were generated from the root pool, then limited to 32 stock-aware
  candidates per intermediate to stay below the artifact limit. The fixed
  gap-28 cohort remained at 3/28 with zero regression, invalid route,
  timeout, or crash, while p95 RSS rose to about 155 MiB. Broadening proposal
  supply alone is therefore not adopted as the coverage strategy.
- Connected preserved generator `source_rank` to a bounded ordering-only
  bonus after stock-aware intermediate selection. On the fixed common-stock
  gap-28 cohort, the current release recovered 5/28 versus the 3/28 native
  baseline, while preserving all baseline successes (regression=0) and
  keeping strict invalid, timeout, and crash counts at zero. The result is
  limited to this cohort; it is not a claim of overall AiZynthFinder
  superiority.
- Fixed `renkin-pool-gen` input normalization for comparison sample rows with
  `canonical_smiles` and optional sample metadata.
- Added versioned MCP `AuditReceipt` metadata for modern `tools/call` responses.
  Receipts retain tool/version/model, parent-task correlation, task ID, canonical
  argument/result hashes, status, failure code, and timestamp without copying
  SMILES, route results, stock rows, or secrets; legacy response envelopes are
  unchanged.
- Added required field-level `loss_report` metadata to canonical route
  interchange exports. Normalized, inferred, preserved, and unsupported fields
  are explicit and validated before strict import.
- Extended private stock policy evaluation with exact vendor-table region
  matching and allow/block region constraints; missing or disallowed regions
  remain rejected rather than being treated as purchasable.
- Added strict canonical interchange envelope validation that rejects missing
  or malformed loss reports before audit/replay input is accepted.
- Added the agent execution replay kernel for ordered retro/condition/forward
  traces, receipt integrity checks, failure-continuation classification,
  secret-safe trace serialization, and deterministic final manifest hashes.
- Added schema-versioned `search_profile` metadata to named-profile JSON output. It records
  the effective baseline/recovery budget and policy while preserving legacy output when no
  profile is requested.
- Extended the comparison harness to forward `fast`, `balanced`, and `deep` profiles and retain
  their effective metadata in per-target rows; profile measurements remain a separate gate.
- Added a bounded bond-index recall fallback: when indexed retrieval yields at most one
  applicable proposal, the complete rule set is retried and merged without changing the
  ordinary non-indexed path. The fixed gap-28 paired measurement preserved 5/28 strict
  coverage with zero regression, invalid, timeout, or crash.
- Added an offline one-step stock-lookahead selector for bounded generator fixtures. Its
  paired gap-28 result fell from 5/28 to 4/28, so it is retained for reproducible analysis
  but is not used by the search path.
- Fixed recovery-mode staging so its baseline is strictly native and a configured direct
  generator is invoked only after a completed native miss, with reserved augmentation slots.
- Verified the combined native → direct-generator → depth/beam → coverage cascade on the
  fixed gap-28 cohort: 7/28 strict routes, zero baseline regression/invalid/timeout/crash;
  retained as an explicit deep-recovery arm because p95 elapsed was about 26.6 seconds and
  p95 RSS about 408 MiB.
- Added fail-closed profile metadata validation plus profile identity and schema version to
  comparison aggregates and run manifests.
- Fixed the v1.0.4 CI documentation gates: synchronized `CITATION.cff` to 1.0.4 and removed
  published-doc links to local, untracked benchmark artifacts.
- Condensed the public English and Japanese benchmark pages into short result summaries; detailed
  methodology and historical artifacts remain in the formal comparison guide.
- Added `scripts/compare_search_profiles.py`, a non-destructive orchestrator for running named
  profiles on one cohort and writing a portfolio manifest with per-arm artifact hashes.
- Fixed comparison aggregate generation for named-profile runs by restoring the configuration ID
  before aggregate finalization; the profile smoke gate now completes all three arms.

## [1.0.4] - 2026-09-08 "Native Search and Documentation Refresh"

### Documentation
- Published the formal 2026-09-08 VAL-200 AiZynthFinder comparison: native
  `route_found` parity at 134/200, and strict shared-stock validation at
  134/200 for RENKIN versus 123/200 for AiZynthFinder. Historical benchmark
  pages remain explicitly labeled as historical.
- Consolidated current benchmark links across the English, Japanese, Chinese,
  MkDocs index, and staged-recovery guide. Removed two unreferenced stale
  planning/comparison memos from `tasks/`.

### Changed
- Added a combined strict stock-terminal comparison metric: multi-step routes
  must pass the common structural validator and stock check, while a
  stock-confirmed depth-zero route remains a valid direct-purchase result with
  no reaction to element-account. The paired report now makes this metric
  primary and keeps stock-only/tool-native rates visible as secondary axes.
- Extended the shared-process comparison runner with aggregate and start/end
  manifest outputs, including binary/input hashes and the bounded search
  budget. Unsolved rows now emit a schema-correct null tool-reported route
  count rather than zero. This arm remains throughput evidence and does not
  claim isolated per-target RSS or cross-tool process latency.
- Fixed WASM compilation of the static TemplatePolicy, RetroGenerator, and
  ValueModel modules by excluding only their file-backed native loaders and
  imports. The model-independent interfaces remain available to WASM.
- Extended prepared-template prefiltering with conservative explicit bond-order
  and aromatic/aliphatic atom-class lower bounds. Ambiguous, implicit,
  directional, compound-query, and ring-closure expressions continue to fail
  open. Cheap inventory screening now runs before Rayon reaction jobs; target
  inventories use inline sort/run-length encoding, step-cost calculation no
  longer allocates a temporary precursor vector, and duplicate diagnostics
  borrow precursor strings instead of cloning them.
- Parallelized exact default SA-score precomputation for independent unseen,
  non-stock precursors on native untimed searches. Timed searches, custom value
  estimators, forbidden-element searches, and WASM retain the serial on-demand
  path so cancellation and model-call contracts remain unchanged.
- On a fixed local 10-target, 5,000-template, depth-2, beam-100 release smoke,
  the original three-run baseline mean was 725.63 ms/target. Exact parallel SA
  precomputation measured 349.96 ms/target over the first five runs. A later
  seven-run rebuild under higher background load measured 393.72 ms/target
  (median 381.31 ms), still 40.69% below the preceding 663.82 result and 45.74%
  below the original baseline. Solved count (1/10),
  mean expanded nodes (29), cache hits/misses (18/272), raw candidates (21,661),
  and deduplicated candidate signatures (14,700; diagnostics only) were
  unchanged in every final run. This is a local search smoke, not a matched
  AiZynthFinder latency result.
- In a fixed 40-target full-search A/B, parallel SA precomputation reduced the
  summed target search time from 328.07 s to 105.77 s (67.8%); all 40 targets
  were faster and route hashes, expanded nodes, and candidate counts matched.
  A separate shared-process VAL-200 run produced 128/200 strict stock-terminal
  successes versus 123/200 in the fixed AiZynthFinder 4.4.1 rows (+2.5 pp,
  95% paired bootstrap CI -4.5 to +9.5 pp, McNemar p=0.576). This is not
  evidence of statistical or isolated-latency superiority.
- Reused the unchanged parent-frontier heuristic contribution across sibling
  children, while preserving the exact left-to-right floating-point fold for
  newly appended precursors. On the same fixed 40-target arm this reduced
  summed search time from 105.77 s to 99.86 s (5.6%); route hashes, expanded
  nodes, and candidate counts were unchanged.
- Removed redundant parse/standardize/canonicalize work from generated
  precursor stock misses. The externally supplied root is resolved once from
  its parsed molecule; descendants already carry the canonical identity
  produced by the stock standardization pipeline. The fixed 40-target arm fell
  from 99.86 s to 74.09 s (25.8%), with all 40 targets faster, p50/p95 moving
  from 1.219/8.564 s to 0.980/5.983 s, and identical success, route hashes,
  expanded nodes, and candidate counts. Relative to the original serial-SA
  arm, summed target time is 77.4% lower. These are shared-process throughput
  measurements, not an isolated cross-tool latency claim.
- Standardized and interned direct-generator precursors before frontier
  insertion, removing a latent missing-molecule-cache failure while aligning
  generated proposals with native stock identity semantics.
- Rejected two measured allocation experiments: Arc-backed path targets were
  0.14% slower and dropping the negative stock cache was 3.39% slower on the
  fixed 40-target arm. Neither experiment remains in the implementation.
- Rejected two further exact-SA experiments on the same fixed 40-target arm.
  A conservative beam lower/upper-bound screen increased summed search time
  from the accepted 74.09 s reference to 87.61 s; on the first target it
  avoided only 28 of 975 eventual beam evictions. A bounded cross-target SA
  cache measured 77.68 s. Both preserved all route hashes, expanded-node
  counts, and candidate counts, but neither remains in the implementation.
  These non-adjacent local screens guide optimization work; they are not
  formal latency comparisons.

## [1.0.3] - 2026-09-07 "Template Expansion Performance"

### Added
- Added conservative topology-size, element-count, and connected-element-pair
  prefilters inside prepared template expansion. Query atom/bond lower bounds
  plus unambiguous atoms and bonds on each SMIRKS target side are compiled
  once; templates whose minimum inventory exceeds the target are skipped
  before reaction matching.
  Ambiguous/negated/recursive/wildcard atoms, ring-closure bonds, and unknown
  syntax fail open. On the fixed 3-target depth-5 smoke, two post-build runs
  reduced template-expansion time from a 3.240 s two-run baseline mean to
  1.252 s (61.4%) and total search time from 6.310 s to 4.198 s (33.5%), with
  identical solved outcomes. The existing 10-target depth-2 smoke remained
  10/10 solved with identical 787 raw and 547 deduplicated candidates; its
  expansion time fell from 37.8 ms to 17.0 ms.
- Added the direct-generator audit bridge: `audit_proposal` routes
  template-free precursor proposals through the existing normalized route
  audit, while `audit_proposal_checked` requires transport, SMILES, and atom
  mapping validation before auditing.
- Added fail-closed ValueModel regression coverage for negative/non-finite
  values, invalid confidence, and abstention.
- Added a hash-pinned `StaticValueModel` fixture adapter for deterministic
  cost-model A/B and calibration plumbing. It rejects non-cost manifests,
  invalid estimates, and abstaining fixture rows at load time.
- Added opt-in CLI wiring via `--value-model-manifest` and
  `--value-model-artifact`; without both flags, the legacy SA heuristic remains
  unchanged.
- Added `--scorer` support to the comparison harness for the existing ONNX
  template policy in explicit ordering-only mode. A 3-target smoke run loaded
  `data/template_scorer_500.onnx` and passed route/strict/resource checks; this
  is plumbing evidence, not a performance claim.
- Added the opt-in `--scorer-ordering-blend <0..1>` control for ONNX
  ordering-only runs. `1.0` preserves model-only ordering, `0.0` restores the
  legacy frequency prior, and intermediate values provide a hybrid ranking
  without changing candidate generation or validation.
- Extended the paired comparison harness with the same blend parameter and a
  configuration-id suffix, so model-only and hybrid arms cannot be mixed or
  resumed under an ambiguous identity.
- Added opt-in adaptive beam diversity. It reserves only the requested upper
  bound of slots, and only when the score-only beam is family-concentrated
  while lower-scoring alternative families are present; the default beam path
  is unchanged.
- Added a 3-target adaptive-diversity smoke artifact. It passed route,
  strict-audit, and timeout/crash checks, but did not improve coverage on the
  tiny sample; no performance claim is made.
- Added the first search integration seam for `RetroGenerator`: checked
  direct-precursor proposals can now augment the native expansion frontier
  without replacing it. Unconfigured searches remain byte-compatible, and
  all proposals still pass existing deduplication, stock, heuristic, and
  route-integrity boundaries.
- Added CLI loading for hash-pinned `StaticRetroGenerator` artifacts via
  `--retro-generator-manifest` and `--retro-generator-artifact`; incomplete
  pairs and hash mismatches fail before search starts.
- Added a CLI E2E fixture proving that a checked direct-generator proposal can
  coexist with native candidates and produce a validated `direct_generator`
  route without bypassing the normal search boundaries.
- Canonicalized `StaticRetroGenerator` target indexing with the shared
  standardization policy, preventing equivalent SMILES spellings from missing
  a direct-generator proposal; canonical-key collisions fail closed at load.
- Added the dependency-free `scripts/prepare_static_retro_generator.py`
  converter for turning model-output JSONL into a hash-pinned static generator
  artifact and manifest, with early validation of IDs, precursor lists, and
  confidence values.
- Confirmed the existing compiled-stock path locally: the same debug CLI smoke
  used 0.34--0.46 seconds with `.smi` loading versus 0.02 seconds with an
  equivalent `.rstock` snapshot across five runs. This is startup/load evidence,
  not a claim of end-to-end superiority over AiZynthFinder.
- Fixed the comparison harness's configured-stock reader to consume only the
  payload of `.rstock` snapshots, excluding the magic and JSON header from
  stock-audit accounting.
- Kept bond-index search opt-in after a release/depth-3 three-target smoke
  showed target-dependent timing rather than a consistent speedup; persistent
  multi-target asset reuse is the next speed-focused work item.
- Added `renkin-bench --limit N` for bounded batch timing without creating a
  temporary target file. In a 10-target depth-2 smoke using the shared
  `SearchEngine`, equivalent `.rstock` loading reduced wall time from 0.80 to
  0.23 seconds versus `.smi`; this is load/startup evidence, not an
  end-to-end AiZynthFinder comparison.
- Reduced hot-loop allocation by borrowing canonical frontier SMILES during
  retro-cache lookup and cloning only where cache or route ownership requires
  it. Search semantics are unchanged.
- Avoided reparsing or rescanning target SMILES for required-element filtering;
  the search now derives the mask from the already parsed molecule.
- Avoided Rayon setup overhead for bond-index expansions with fewer than 32
  active rules by using an equivalent sequential fast path; larger pools remain
  parallel and candidate ordering is unchanged.
- Added an explicit `--speed-profile` to the CLI, `renkin-bench`, and comparison
  harness. It enables bond-index retrieval only for a separately identified
  speed arm; the default arm remains unchanged.
- Repeated the release 10-target speed-arm smoke with compiled stock: baseline
  and speed profile were both about 0.30 seconds across three runs, so the
  profile is retained as an explicit arm rather than promoted as a default.
- Added timing evidence from the same batch: template expansion accounted for
  68.6ms of 147.4ms total search time, while the speed arm measured 79.5ms of
  expansion time and was slower on this sample. Bond-index defaults remain
  unchanged pending a larger paired sample.
- Tuned the release profile for latency-sensitive binaries with ThinLTO and a
  single codegen unit; debug and test profiles remain unchanged.

### Changed
- Canonicalized TemplatePolicy cache keys so equivalent SMILES notation does
  not trigger duplicate policy inference. This changes cache reuse only; the
  policy ordering and legacy no-model behavior remain unchanged.

---

## [1.0.2] - 2026-09-06 "Formal VAL Re-measurement"

### Added
- Added a compact normalized `route_edge_snapshot` to comparison rows so
  structural and element-accounting diagnostics can be reproduced from an
  artifact without rerunning the planner or retaining tool-native output.
- Updated `chematic` and `chematic-rxn` to 1.0.7 across the workspace.
- Added a diagnostic `target_element_excess_counts` projection to the comparison
  validators. It identifies which target elements are directionally unaccounted
  for in a route without changing acceptance, search, or benchmark denominators.
- Added an exact atom-mapped formed-bond CDS API for Bridge `RouteDocument` route sets. It fails closed on unmapped or malformed reaction evidence, while preserving the native route JSON contract and existing proxy metric.
- Added comparison-run reproducibility preflight for the next release
  candidate (#44.8). Manifests now record the crate/chematic versions and
  hash `Cargo.toml`/`Cargo.lock`; resuming a run fails closed if any recorded
  input set or SHA-256 differs, including stock, templates, sidecars,
  reranker assets, and coverage tiers. This prevents dependency or input
  mixing but does not change search or benchmark results.
- Completed the fixed disjoint VAL-200 remeasurement for #44.8 with RENKIN
  1.0.1 and chematic 1.0.7. The dedicated artifact records 21/200
  route-to-stock results (10.5%), zero timeout/crash/invalid/setup errors,
  and passing row/manifest integrity verification.
- Enabled the previously blocked `renkin-forward benchmark
  --template-source train-extracted` mode (#61). It now requires a bounded,
  strict `--template-manifest` that attests the exact template and source-
  corpus SHA-256 values, split-protocol version, and `included_split: "train"`;
  missing, malformed, stale, or mode-inapplicable manifests fail closed before
  template loading. This verifies input consistency but is not independent
  proof of the producer's extraction procedure.
- Added opt-in research tooling for radius-zero reactant template extraction
  and deterministic frequency-filtered template unions (#240). Both tools can
  emit SHA-256 manifests; radius one remains the extraction default, generated
  corpora are not packaged, and search/validation defaults are unchanged. A
  preregistered disjoint-VAL gate selected the TRAIN `count >= 25` tier (all
  167 baseline positives preserved, one added, candidate growth 1.438x). Used
  only as the final staged-recovery tier, it recovered 4/22 residual
  AiZynthFinder-only targets with 4/4 parseable, stock-terminal, and
  element-accounted routes. The cumulative targeted follow-up is 40/58; this
  does not update the frozen 4,903-target formal result.
- Fixed radius-zero extraction reproducibility (#240): rdchiral's
  stereochemistry path uses `numpy.random.shuffle`, while the first wrapper
  seeded only Python's unrelated standard RNG. Both RNG states are now seeded
  deterministically per reaction and restored afterward. Two complete
  40,008-reaction extractions are byte-identical across all 1,359 emitted
  templates; the selected `count >= 25` tier and its measured union hash are
  unchanged, so prior VAL/holdout measurements remain applicable.
- Added and evaluated a deterministic sparse radius-zero selector (#240). It
  selected four TRAIN-derived rules using only disjoint VAL labels, improving
  positive-present groups 165→170 with 1.0026x candidate growth. The frozen
  tier recovered 0/18 residual holdout targets, so it is explicitly rejected
  and must not be retuned on the consumed holdout; integrity checks remain
  unchanged.
- Added opt-in native `--search-mode recovery` (#239). A successful baseline
  remains authoritative; completed failures can conditionally retry with
  candidate-time element gating, diversity-reserved beam selection, one extra
  depth, and caller-supplied narrow-to-broad coverage tiers. Every attempt
  records its trigger, exact rule-set hash/count, depth/beam policy,
  termination, integrity rejections, and elapsed time. Coverage tiers can be
  supplied repeatedly with `--recovery-coverage-tier`, before the final
  `--coverage-templates` tier; none of these research assets is packaged or
  enabled by default. On the fixed 58-target AiZynthFinder-only follow-up
  cohort, the measured ladder recovered 36 valid stock-terminal routes with
  36/36 parseable/accounted and no timeout, crash, or invalid output. This is
  a targeted discordant-cohort diagnostic, not a new full formal result.
- Added native CLI and formal-comparison support for
  `--element-accounting-policy retry-on-integrity-failure`. It preserves the
  existing zero-overhead first pass and retries with strict candidate-time
  directional element accounting only after a completed route was concretely
  rejected for an unaccounted target element. The JSON audit record reports
  whether the retry ran and whether it recovered a route; the default remains
  `off`.
- Added opt-in `--beam-diversity-policy retry-on-beam-exhaustion`. It runs the
  existing score-only beam first and retries with diversity reservation only
  after a completed, unsuccessful run actually hit the beam limit. The two
  passes share compiled templates, emit an auditable retry record, and cannot
  displace an existing score-only success. On the fixed 58-target
  AiZynthFinder-only cohort, 20 reserved slots recovered five independently
  validated routes with no invalid route or timeout; this is not a replacement
  for a complete 4,903-target formal rerun, and `off` remains the default.

### Fixed
- Made `renkin-pool-gen` fail closed on unknown, duplicate, and value-less CLI
  arguments and added real `-h`/`--help` handling. Previously `--help` was
  silently ignored and started the default 4,903-group run, risking accidental
  overwrite of the default output paths.
- Isolated and regression-tested issue #77's removed `aryl_amine_retro`
  failure. The bare mapped-atom RHS products make chematic-rxn carry target
  substituents into two overlapping fused-ring traversals; the N-bearing raw
  product is therefore already an invalid open aromatic chain before fragment
  splitting, and sanitization leaves only an N-free precursor. The rule stays
  removed: a safe replacement requires an explicit graph partition, not a
  parser relaxation or re-enabling the defective SMIRKS.
- Regenerated the optional local 5,000-template diagnostic corpus from the
  pinned `bisectgroup/USPTO_50K` training revision and added a machine-readable
  extraction manifest (#98, #100). All 5,000 lines now load and are concretely
  applicable (previously 4,999/5,000); the superseded bytes are retained only
  as a gitignored, hash-addressed local backup. This does not change packaged
  assets, default search behavior, or the frozen formal comparison.
- Replaced the fragment-wide aromatic ring-digit heuristic with the existing
  atom-level graph-cycle and aromatic-bond integrity check. Mixed fragments
  containing both a valid aromatic ring and a separate open aromatic chain are
  now rejected in every precursor path and again at completed-route acceptance
  (#237). This prevents the malformed L4444 intermediates found during the
  formal discordant-cohort analysis from being reported as routes.
  A targeted replay also found one old formal success (`L4699`) whose valid
  beam-100 path is displaced by the changed frontier after invalid candidates
  are removed; beam 200 recovers a different valid route. The released v1.0.1
  formal result therefore remains frozen historical evidence until the current
  code receives a complete 4,903-target rerun.

## [1.0.1] - 2026-09-05 "Auditable Search Runtime"

### Changed
- Updated the root, `renkin-forward`, and direct chematic-rxn dependency
  requirements to 1.0.4, keeping the shared `Molecule` type on one registry
  dependency instance across the workspace and retiring the temporary local
  path override.

### Added
- **`renkin-mcp`** — dual-era MCP protocol support: the legacy `2024-11-05`
  `initialize` handshake and the modern `2026-07-28` `server/discover` /
  per-request `_meta` negotiation are served by the same stdio binary.
  Modern clients receive `resultType`/`_meta.serverInfo` envelopes,
  `tools/list` caching hints, JSON Schema 2020-12 schemas, and structured
  content for supported tools. See [`docs/guides/mcp.md`](docs/guides/mcp.md).
- Added a corrected, deterministic template-ID proxy for route-set chemical-
  idea diversity (Issue #233). Duplicate signatures and strict-superset route
  variations no longer affect the score, and the all-to-all normalization now
  remains valid for three or more core routes. The API and documentation state
  explicitly that this is not exact atom-mapped formed-bond CDS.
- Added transparent Route Feasibility Diagnostics (Issue #234) as a versioned
  projection over the existing Synthesizability Kernel assessment. Reports keep
  stock completion, structure, directional element accounting, forward
  validation, evidence/condition coverage, limiting steps, and missing
  information separate, with no learned or aggregate feasibility score and no
  effect on search or ranking.
- Added deterministic `renkin stock compile` snapshots (`.rstock`) with
  normalization-contract, payload, and semantic-content integrity checks.
  Compiled stocks are accepted transparently by `--building-blocks` and avoid
  reparsing and recanonicalizing every molecule on each process start.
- Added the v1.0.0 formal competitor-comparison pre-registration, fixing the
  4,903-target population, shared-stock primary endpoint, reproducibility
  requirements, paired confidence-interval gate, and interpretation limits.
- Added a fail-closed formal-benchmark preflight that verifies the complete
  target list, stock, and template bundle by row schema, count, and SHA-256
  before an expensive comparison arm starts.
- Added regression tests for formal target-count, duplicate-ID, and input-hash
  rejection. The original frozen v1.0.0 arm remains retained with its two
  route-tree integrity failures and historical HOLD verdict. A complete
  corrected v1.0.1 rerun subsequently found 591/4,903 RENKIN primary successes
  versus 200/4,903 for AiZynthFinder 4.4.1, a +7.975 percentage-point paired
  difference with bootstrap 95% CI [+7.098, +8.852]. The v1.0.1 arm passed
  exact target-set, manifest, schema, and route-hash verification; all 591
  routes were parseable and stock-terminated, so the formal publication gate
  is PASS for v1.0.1. This is superiority only on the declared matched shared-
  stock endpoint, not a claim of universal CASP superiority.

### Changed
- **`renkin-mcp`** — protocol parsing and tool business logic now live in
  `src/mcp/`; malformed JSON returns JSON-RPC `-32700`, and response
  write/flush failures are no longer silently ignored.
- **`renkin-mcp`** — both protocol eras preserve the existing opt-in
  progressive coverage-search arguments for `find_routes`.
- **`renkin-mcp`** — reuses one compiled search engine per server process,
  exposes candidate traces, full route constraints, and template-proxy
  chemical-idea diversity through the modular tool layer.

### Fixed
- The checked-in template-loader limit regression now validates the tracked
  500-template fixture instead of depending on a gitignored local 5,000-
  template artifact, so clean-clone CI exercises the intended contract.
- The adversarial security CI job delegates dependency-policy checks to its
  dedicated `cargo-deny` job instead of requiring an uninstalled duplicate
  toolchain component.
- Coverage-mode cohort conversion now carries the required sample key and
  source-line provenance into comparison sample lists and rejects malformed
  cohort group IDs instead of emitting rows the comparison runner cannot load.
- `renkin-forward benchmark --strict` now hashes its executable with a fixed-
  memory streaming reader, so Linux debug binaries larger than the external
  text-input limit retain complete reproducibility provenance.
- Diversity-reserved beam selection now backfills unused family-reservation
  slots from score order, so `Active` does not silently shrink the effective
  beam when fewer distinct families are available than requested slots.
- The comparison route normalizer now represents RENKIN's zero-step
  direct-purchase route as a valid one-node stock route, preserving its
  parseability and canonical route hash.
- Retro-generated non-aromatic bracket atoms with an explicit hydrogen count
  inconsistent with the surviving graph valence are now rejected. This
  prevents malformed neutral amine intermediates from being accepted as
  solved routes while preserving valid aromatic `[nH]` fragments.
- Fixed both route-tree integrity failures discovered by the formal v1.0.0
  comparison. A targeted same-input rerun made both rows parseable and
  stock-terminated. The subsequent full 4,903-target v1.0.1 rerun passed arm
  verification and the formal publication gate; the original v1.0.0 artifact
  and HOLD verdict remain frozen as historical evidence.
- Hardened `renkin-mcp` with a 1 MiB request-line cap, bounded JSON-structure
  validation, scalar request-ID enforcement, generic non-reflecting parse
  errors, and fail-closed unknown-tool/unknown-argument handling in both
  protocol eras.

### Performance
- Compiled each SMIRKS and validated hash-atom variant once per search or
  reusable candidate-proposal context. Normal search, ring-context match
  auditing, and accepted-match application now share immutable prepared query
  state instead of reparsing templates per frontier expansion or match.
- Reused one target SSSR ring-perception result across every active reaction
  template. A 500-template x 10-target optimized local equivalence gate kept all
  ordered outputs identical while reducing template-application time from
  0.777056 s to 0.040014 s (19.4x; scoped microbenchmark, not full-search speed).
- Memoized repeated non-stock membership checks within a search run and
  removed the usual per-node heap allocation used to sort closed-set keys.
  Search ordering and route results are unchanged.

## [1.0.0] - 2026-09-01 "Stable Release Boundary"

### Changed
- Synchronized Cargo, Python, and citation metadata for the v1.0.0 release
  candidate and marked the Python distribution as Production/Stable.
- Extended the CI version-sync gate to verify `pyproject.toml` in addition to
  Cargo and citation metadata.

## [0.66.0] - 2026-08-31 "Bounded Molecular Graphs"

### Added
- The shared SMILES parsing boundary now rejects valid but excessively large
  molecular graphs above 4,096 atoms or 8,192 bonds as `resource_exhausted`.
  The limit applies consistently to CLI, Python, WASM, and MCP callers.

## [0.65.0] - 2026-08-31 "Bounded Streaming Input"

### Added
- Canonicalization, fingerprint, and reranker JSONL utilities now use a
  shared 64KiB physical-line bound, preventing oversized stdin records from
  causing unbounded line allocations.
- Canonicalization and fingerprint utilities emit `ERR` and continue after a
  rejected stdin record, preserving line alignment for batch processing.

## [0.64.0] - 2026-08-31 "Fail-Closed CLI Boundaries"

### Added
- Unknown output formats are rejected before search instead of falling through
  to the default JSON response path.

## [0.62.0] - 2026-08-31 "Security Boundary Hardening"

### Added
- Extended bounded fail-closed reading to stock doctor manifests and forward
  benchmark manifest verification; oversized or symlinked verification inputs
  are rejected before deserialization.
- CLI and Python building-block price files, plus CLI stock CSV and target
  files, now use bounded fail-closed readers; unreadable input is no longer
  silently treated as an empty stock or price map.
- Added an explicit `cargo-deny` license allowlist for the currently locked
  dependency graph; offline all-checks now pass without accepting unknown
  licenses by default.
- Extended the shared bounded text-file reader to forward partners/corpora and
  coverage templates, including descriptor-level size enforcement that avoids
  a second path-based reread.
- Bounded renkin-forward validate route JSON read from stdin and the CLI
  template-coverage target list with the shared 64MiB reader.
- Added a process-level regression test proving oversized forward route JSON
  on stdin is rejected before parsing.
- Added a process-level regression test proving invalid UTF-8 on forward
  stdin is rejected before JSON parsing.
- Extended the bounded reader to reranker model and frequency-table files;
  oversized or symlinked scoring artifacts now fail closed before parsing.
- Added a bounded byte reader for provenance hashing; forward benchmark,
  doctor, and pool-generation artifact reads now share the same file limits.
- Extended bounded fail-closed loading to custom template validation and
  ring-context sidecars, removing remaining unbounded production text reads.
- Made local cargo-deny bans policy explicit: wildcard dependencies are denied
  and duplicate versions remain visible for dependency-drift review.
- Connected the cargo-deny license, bans, and source checks to the scheduled
  security workflow, with least-privilege job permissions.
- Added a dedicated scheduled adversarial-regression job for the MCP stdio
  boundary and comparison-manifest security contract tests.
- Added a local fail-fast security regression gate shared by the scheduled
  workflow and crates-restricted development.
- Added fail-closed structural validation for comparison-manifest security
  contracts, including threat-case IDs and release blockers.
- Existing comparison manifests are now validated before a resume run starts,
  preventing schema-drifted evidence from triggering benchmark work.
- Comparison-manifest loading now rejects oversized, symlinked, and non-regular
  files before JSON parsing.
- Manifest input hashing now applies the same 64MiB regular-file and symlink
  boundary before recording benchmark provenance.
- Provenance hashing now enforces the bound during streaming reads as well as
  the initial stat preflight, covering files that grow during hashing.
- Comparison manifests now reject excessive JSON nesting before
  deserialization, while ignoring bracket characters inside JSON strings.
- Comparison manifests now also enforce a structural JSON-token budget before
  deserialization to bound shallow delimiter storms.
- Benchmark sample-corpus loading now rejects oversized, symlinked, and
  non-regular inputs, including oversized individual lines.
- Frozen sample-list loading now uses the same bounded file and line policy
  before JSONL parsing.
- Generated sample manifests and frozen lists are now written atomically after
  flushing and syncing temporary files.
- Frozen sample-list rows now require a validated object schema and reject
  invalid ranks, target IDs, and negative sample sizes before sorting.
- Frozen sample-list rows now also require non-empty canonical SMILES, a
  positive source line number, and a lowercase 64-character SHA-256 sample key.
- CLI depth, route-count, beam-width, and template-count options now reject
  malformed or missing numeric values instead of silently falling back.
- Main CLI options now reject missing path/string values and unknown options
  instead of silently ignoring malformed invocation state.
- Building-block files loaded through the library now use the shared bounded,
  regular-file reader, rejecting oversized or symlinked stock inputs.
- Frozen sample lists now reject duplicate rows and non-contiguous ranks,
  preserving deterministic sample membership after sorting.
- Comparison manifests are now written through an fsync-and-rename atomic
  path, preventing interrupted runs from leaving truncated JSON evidence.
- Manifest security-contract snapshots are now independent per run, preventing
  post-processing from mutating the global threat-case definition.
- MCP now requires the exact JSON-RPC `2.0` envelope before dispatch, rejecting
  missing or unsupported protocol versions as structured invalid requests.
- MCP now suppresses responses for all JSON-RPC notifications based on the
  missing `id` field, rather than relying on a notification method-name prefix.
- MCP search limits now reject malformed, negative, and overflowing numeric
  arguments before search instead of silently defaulting or wrapping them.
- MCP `find_routes` now rejects wrong-typed optional strings and controls
  instead of silently treating supplied values as absent.
- MCP constraint filters and numeric thresholds now reject wrong-typed values
  instead of silently disabling the supplied filter.
- MCP Pareto objective specifications now reject wrong-typed values instead of
  silently selecting the default objective set.
- MCP Pareto objective entries now reject empty, unknown, malformed, or
  unsupported-direction specifications before route search.
- MCP `tools/call` now rejects unknown or misspelled arguments per tool instead
  of silently ignoring them.
- Added stdio subprocess coverage for MCP envelope rejection and notification
  response suppression, including following-frame preservation.
- Added adversarial MCP regression coverage proving repeated rejected requests
  do not poison a later request or echo the rejected SMILES.
- Added malformed-JSON subprocess coverage proving parse errors do not echo
  attacker-controlled content and preserve following-frame processing.
- Extended MCP subprocess coverage to unknown-argument and overflowing-budget
  rejection before chemical search dispatch.
- Added fail-closed MCP `tools/call` validation: malformed `params` or
  `arguments` are rejected, and unknown tool names no longer fall through to
  `find_routes`.
- Added shared audit text-input limits for Python and WASM: route and stock
  text are capped at 64MiB, and stock lines at 64KiB, before JSON parsing or
  stock scanning begins.
- Added shared JSON structural preflight: nesting is capped at 256 levels and
  structural delimiters at one million before route, metadata, or MCP request
  parsing.
- Deeply nested or structurally excessive MCP requests fail before dispatch.
- MCP resource-limit failures now identify `resource_exhausted` separately
  from malformed JSON parse errors while preserving JSON-RPC error codes.
- User-supplied template, metadata, stock-import, and bounded CLI text paths
  now reject symlinks before reading, preventing path indirection at file
  trust boundaries.
- Extended bounded file loading to evidence-match, template diagnostics,
  ring-context inputs, template utilities, and constraint JSON; malformed
  constraint files now fail loudly instead of silently becoming defaults.
- Added Python forward-boundary limits: at most 32 reactants and 64KiB of
  reactant text per call, 1,000 results, and 64MiB/10,000 steps for route JSON
  validation; oversized inputs fail with `resource_exhausted`.
- Added a shared 64MiB bounded text-file reader for CLI stock, private-stock,
  stock-policy, vendor-index, and vendor-match inputs, with regular-file and
  UTF-8 checks before parsing.
- Added a 64MiB bounded audit-route input reader for plain and gzip-compressed
  route exports; compressed input is capped after decompression as well.
- Added a bounded template-metadata sidecar loader: regular-file, UTF-8, and
  64MiB input checks now run before JSON parsing and evidence validation.
- Added bounded streaming limits to stock import: 64MiB total input, 64KiB
  per line, and one million data rows. Oversized or non-UTF-8 stock input now
  fails explicitly instead of allocating without a bound or silently dropping
  the source.
- Added shared search budget validation across the Rust library and all
  connected CLI/Python/WASM/MCP surfaces: target SMILES, depth, route count,
  beam width, and candidate-trace collection are now bounded before parsing
  or expansion begins.
- Added a 1 MiB bounded request-line reader to `renkin-mcp`; oversized
  newline-delimited requests are rejected without allowing unbounded line
  allocation or corrupting the framing of the following request.
- Added fail-closed JSON-RPC boundary handling to `renkin-mcp`: malformed
  JSON now returns `-32700`, invalid request shapes or non-scalar IDs return
  `-32600`, and unknown methods continue to return `-32601`.
- Added Security S0 metadata to comparison run manifests: a versioned threat
  case inventory, explicit trust boundary, resource budget, and release
  blocker list are now recorded alongside run provenance.
- Added `require_building_blocks` to CLI constraint JSON and the MCP
  `plan_with_constraints` tool. Routes can now require at least one exact
  canonical building-block leaf, complementing `avoid_building_blocks` for
  local house-stock and prohibited-material policies.
- Added matching `avoid_building_blocks` and `require_building_blocks` filters
  to the Python `find_routes()` API without changing its legacy defaults.
- Added Python `find_routes()` thresholds for inclusive `max_route_cost`,
  `min_confidence`, and `min_success_probability`, preserving empty defaults.
- Added Python `find_routes()` reaction-family constraints for required,
  avoided, and preferred families, matching the CLI/MCP planning semantics.
- Added Python `find_routes()` `max_steps` post-filter, distinct from the
  search-depth limit and preserving the legacy default when omitted.
- Added shared validation for numeric route constraints across CLI, Python,
  and MCP: costs must be finite and non-negative, while confidence and
  success-probability thresholds must be finite values in `[0,1]`.
- Added Python `find_routes()` `candidate_trace_limit`, matching the CLI's
  bounded candidate-level crowd-out trace and automatically exposing the
  `search_diagnostics` block when requested.
- Added MCP `find_routes` `candidate_trace_limit`, exposing the same bounded
  candidate-level crowd-out trace in the human-readable response.
- Added WASM `find_routes_v6`, preserving the prior policy controls while
  exposing bounded candidate traces and the full `search_diagnostics` block.
- Fixed WASM search diagnostics reporting `nodes_expanded: 0` for every run;
  the serialized counter is now incremented on all supported targets.

## [0.61.0] - 2026-08-31 "Carbamate Graph Cleavage"

### Added
- Added opt-in `--chemical-review` output for `audit-route`. The deterministic
  evidence-boundary report records its rubric version, judge ID, dimensions,
  reason codes, and severity without inventing conditions or selectivity.
- Added the graph-based `carbamate_cleavage` rule. It recognizes
  `R-O-C(=O)-NHR'` and returns the atom-accounted chloroformate/amine
  disconnection, while rejecting plain amides.

## [0.60.0] - 2026-08-31 "Evidence Coverage Benchmark"

### Added
- Added evidence-coverage metadata and reporting to benchmark output so
  coverage and ranking results remain separately interpretable.

## [0.59.0] - 2026-08-31 "Coverage Benchmark Stages"

### Added
- Added staged coverage summaries to benchmark reports, including stage,
  invocation, timeout, and elapsed-time metadata.

## [0.58.0] - 2026-08-31 "Coverage Benchmark Contract"

### Added
- Added staged coverage-mode execution to `renkin-bench` with explicit
  search-mode, coverage-template, and timeout validation.
- Added coverage-mode and template-budget metadata to benchmark reports so
  standard and coverage results remain directly distinguishable.

## [0.57.0] - 2026-08-31 "Exploration Contract"

### Added
- Added a stable, machine-readable exploration contract describing the
  proposer, inventory, search, scorer, and trace boundaries.
- Added explicit A* / beam strategy and budget metadata to benchmark reports
  so search configurations are comparable without conflating their metrics.

## [0.56.0] - 2026-08-31 "Reaction-Family Regression Gates"

### Added
- Added end-to-end regression fixtures that verify Suzuki reaction-family
  metadata on generated steps and prevent ester cleavages from being labeled
  as Ullmann ether disconnections.
- Marked the reaction-family mislabel regression design slice as implemented.

## [0.55.1] - 2026-08-31 "Documentation Link Fix"

### Fixed
- Fixed the strict documentation build by linking the current-master
  benchmark artifact to its GitHub source path.

## [0.55.0] - 2026-08-31 "Current-master Benchmark Contract"

### Added
- Added a reproducible current-master benchmark snapshot with per-target
  rows, aggregate metrics, and commit/binary/input provenance hashes.
- Documented the Phase 0 distinction between a current-master smoke snapshot,
  historical comparison artifacts, and the future formal TEST run.

## [0.54.1] - 2026-08-31 "CI Lint Compatibility"

### Fixed
- Moved MCP unit tests to the end of the module so the latest Clippy lint
  configuration passes in CI.

## [0.54.0] - 2026-08-31 "MCP Coverage Search"

### Added
- Added opt-in progressive coverage search to the MCP `find_routes` tool,
  matching the existing CLI and Python Stage 1/Stage 2 contract.
- MCP coverage responses now report the selected stage, Stage 2 invocation,
  timeout status, and per-stage elapsed time.

### Changed
- MCP `find_routes` now rejects missing, empty, or invalid coverage template
  files before searching, rather than silently falling back.
- Updated MCP documentation and the stale building-block description.
- Refreshed public documentation to match the 0.54.0 implementation,
  including the 21 built-in rules, exact canonical-SMILES stock identity, and
  current package-version examples.

## [0.53.0] - 2026-08-31 "chematic 0.26 Compatibility"

### Changed
- Updated `chematic` and `chematic-rxn` from 0.20.1 to 0.26.0 across the
  root crate and `renkin-forward`, keeping all molecule types on one upstream
  version.
- Refreshed the Cargo.lock dependency graph to the latest compatible releases.

## [0.52.0] - 2026-08-31 "Closed-Shell Precursor Guard"

### Fixed
- Retro-template fragments with over-valent atoms or an explicit-H deficit
  after bond cleavage are now rejected before entering the search frontier.
- Added regression coverage for radical-like fragments and valid aromatic and
  charged molecules, improving route realism without changing standard search
  output for valid precursors.

## [0.51.0] - 2026-08-31 "One-Step Positive Recall Metrics"

### Added
- Phase A.5 metrics now report proposal-order positive recall@1/10/50/100,
  with zero-candidate groups retained in the denominator.
- The five-arm report carries these one-step recall metrics separately from
  learned-ranker evaluation.

## [0.50.0] - 2026-08-31 "Reported Candidate Pool Accounting"

### Added
- Phase A.5's five-arm summary now carries each arm's persisted candidate
  pool accounting alongside coverage, latency, and deduplication metrics.
- Reports remain compatible with pre-v0.49 metrics and mark unavailable
  accounting as `null` rather than reconstructing it silently.

## [0.49.0] - 2026-08-31 "Consumed Candidate Pool Accounting"

### Added
- Phase A.5 metrics now consume persisted candidate-pool accounting from the
  target/group index, with an explicit legacy fallback when older exports do
  not contain the field.
- The Python consumer rechecks raw/unique/duplicate and rule-level accounting
  invariants before reporting deduplication metrics.

## [0.48.0] - 2026-08-31 "Persisted Candidate Pool Accounting"

### Added
- Target/group index JSONL records now preserve successful one-step proposal
  statistics, including raw, unique, and duplicate candidate counts plus
  rule-level accounting.
- Export validation checks the candidate-pool accounting invariants and keeps
  parse-failure and target-ID-mismatch records explicitly unmeasured.

## [0.47.0] - 2026-08-31 "Explicit Candidate Deduplication Accounting"

### Added
- One-step candidate pools now expose the number of raw rule-application
  outcomes removed while merging identical precursor sets.
- Added regression coverage for the raw/unique/deduplicated accounting
  invariant.

## [0.46.0] - 2026-08-31 "Per-Rule Candidate Pool Diagnostics"

### Added
- One-step candidate pools now expose deterministic per-rule accounting with
  proposal rank, stable template identity, target-element eligibility, and raw
  candidate yield.
- Added regression coverage for diagnostic ordering, zero-yield rules, and
  legacy/context API parity.

## [0.45.0] - 2026-08-31 "Per-Rule Candidate Yield Accounting"

### Added
- One-step candidate pools now report how many eligible rules produced raw
  candidates and how many produced none, completing the rule-level accounting
  needed to diagnose zero-positive pools.
- Added regression coverage for per-rule candidate-yield accounting.

## [0.44.0] - 2026-08-30 "Target-Eligible Rule Accounting"

### Added
- One-step candidate pools now distinguish proposal-mode filtering from
  target-element filtering, and report the number of rules actually attempted.
- Added regression coverage for the accounting invariants when a selected rule
  is ineligible for the target's elements.

## [0.43.0] - 2026-08-30 "Explicit Candidate Pool Accounting"

### Added
- One-step candidate pools now expose deterministic accounting for selected
  rules, raw rule-application candidates, and unique merged candidates as a
  first-class metrics contract for Phase 1 coverage evaluation.
- Added regression coverage for the accounting invariants and legacy/context
  proposal API parity.

## [0.42.0] - 2026-08-30 "One-Step Candidate Pool Metrics"

### Added
- One-step candidate pools now expose deterministic counts for considered
  rules, raw rule-application candidates, and unique candidates after
  precursor-set merging, enabling coverage measurements without reconstructing
  them from candidate provenance.
- Added regression coverage for the new metrics and context/legacy API parity.

## [0.41.0] - 2026-08-30 "Bond-Index Retrieval Diagnostics"

### Added
- Search diagnostics now report unique bond-index candidates before and after
  required-element filtering, making Phase 1 candidate-coverage measurements
  reproducible without changing route selection or ordering.
- Added regression coverage for retrieval counts and search-level aggregation.

## [0.40.0] - 2026-08-30 "Element-Aware Template Retrieval"

### Added
- Phase 1 template retrieval now combines reaction-center bond indexing with
  required-element bitmasks, avoiding template application when the target
  cannot contain a required element while preserving deterministic top-k order.
- Added regression coverage for missing-element filtering and eligible fixed
  rules in bond-index retrieval.

## [0.39.0] - 2026-08-30 "Reproducible Forward Benchmark Contracts"

### Added
- Compact benchmark manifests and fail-closed rerun verification for
  `renkin-forward benchmark`, including corpus, rules, split, schema, and
  reproducibility hashes.

## [0.38.0] - 2026-08-30 "Vendor Stock Intelligence"

### Added
- v0.38 groundwork: typed CSV/TSV vendor-stock import with ID, vendor,
  price, lead-time, and availability fields.
- Explicit vendor match modes (`exact`, `parent-ignoring-salts`,
  `stereo-ignored`, and `tautomer-related`) with deterministic priority;
  relaxed matches never become exact stock identity.
- Pure-Rust InChIKey candidate indexing and `renkin stock vendor-index` /
  `vendor-match` inspection commands.

## [0.37.0] - 2026-08-30 "Verified Candidate Integrity"

This release makes candidate-level element accounting observable and
optionally fail-closed, and measures the existing route validator against
RENKIN's full labeled USPTO-50k test set.

### Added
- Candidate-time `ElementAccountingGatePolicy` with `off` (default),
  `diagnostics-only`, and `gated` modes. The gate is independent from
  `SpectatorBondPolicy`; diagnostics preserve the candidate trail while
  `gated` excludes only candidates whose target requires an element absent
  from their precursor set. The policy is available through the CLI,
  Python, and WASM APIs.
- Search diagnostics now report element-accounting crowd-out separately,
  with process-level integration coverage for default, diagnostic-only,
  and gated behavior. `Gated` remains opt-in because the rollout smoke
  found an allowlist-consistency issue that requires a separate policy
  decision.
- `examples/validator_accuracy_probe.rs` and its reproducibility report
  under `data/validator_accuracy_probe_2026-08-30/`, measuring all 4,903
  labeled targets without search-time collection. The report separates
  blended graph-rule acceptance (46.1%) from genuine rule-specific SMIRKS
  reproduction (2.4%) and records the deliberately limited true-reject
  corpus rather than overstating validator accuracy.

### Changed
- `RawCandidate` carries the element-accounting verdict from the real
  `raw_propose` path, while the default `Off` mode avoids the parse cost and
  preserves existing search behavior.
- WASM exposes `find_routes_v5` as the versioned API extension for the new
  policy; existing API versions remain unchanged.

## [0.36.0] - 2026-08-30 "Scalable Stock & Audited Coverage"

v0.36.0 Phase 1 (rule-safety census): a mechanical static screen of every
hand-crafted `default_rules()` SMIRKS against the risk shape that broke
`aryl_amine_retro`/`buchwald_hartwig_retro`
([0.32.0](#0320---2026-08-22-typed-reports--verified-planner-matrix)/
[0.35.0](#0350---2026-08-24-template-integrity--spectator-bond-loss),
issue #77) -- a minimally-constrained LHS plus a bare single-atom RHS
product fragment. Four more rules matching that exact shape reproduced
the same defect on real targets across two rounds and are removed below;
this closes out the plan's originally-named priority table.

### Added
- `examples/rule_safety_census.rs`: a static SMIRKS screen of every
  `default_rules()` entry for the `aryl_amine_retro`/
  `buchwald_hartwig_retro` risk shape (multi-product RHS + a bare
  single-atom RHS fragment) -- screening only, never removes or fixes a
  rule itself. Reproducible via `cargo run --example rule_safety_census`;
  report at `docs/validation/rule-safety-census-2026-08-24.md` +
  `data/rule_safety_census_2026-08-24.json`.
- `stock_import` module (`src/stock_import.rs`, Phase 2 PR 1, #194): a
  deterministic `.smi` stock importer core with a versioned provenance
  manifest (`StockManifest`) -- typed rejection/duplicate reasons,
  input/output SHA-256, and a normalization-policy snapshot, closing the
  gap where `ChemEnv::load` silently drops unparseable/duplicate rows
  with no count surfaced anywhere. Library module only in that PR; see
  `docs/design/stock-import-v0.md`.
- `renkin stock import` / `renkin doctor stock` CLI subcommands (Phase 2
  PR 2): a stable, third-party-reproducible CLI around `stock_import`'s
  core, never reimplementing its canonicalize/dedup/manifest logic.
  `stock import` writes the output `.smi` + manifest atomically (temp
  file + rename, never a partial pair), refuses to overwrite an existing
  destination without `--force`, rejects `--input`/`--output`/
  `--manifest` collisions, and supports `--fail-on-rejection` for strict
  pipelines (artifacts are still written first). `doctor stock`
  independently re-verifies a stock/manifest pair -- hash, row-count
  arithmetic, re-import idempotency, normalization-contract and
  importer-version agreement, source-provenance completeness -- with
  typed PASS/WARN/FAIL severities and stable exit codes (0/1/2). See
  `docs/design/stock-import-v0.md` §6 for the full CLI/exit-code
  contract.
- `PlannerComparisonRow` schema v1.1 (Phase 2 PR 4, Issue #66 open-source
  comparison harness): `validator_confirmed_route_found`/`not_evaluable`
  give a validator-gated companion to tool-native `route_found` for both
  RENKIN and AiZynthFinder, keeping solve rate and route quality as two
  separate, non-conflated aggregate rates. RENKIN-only
  `gated_out_candidate_count`/`gated_out_reasons` surface what
  `--spectator-bond-policy gated` actually excluded per target, via a new
  `--spectator-bond-policy` flag on `scripts/compare_run.py` (orthogonal to
  `--ring-context-policy`, its own `spectator_bond_policy` run-manifest
  field, never the same arm/label). See
  `docs/guides/open-source-retrosynthesis-comparison.md`, "Common post-hoc
  validation" and "RENKIN-specific diagnostics".
- `stock_import::recanonicalize_stock_smiles` + `examples/isotope_sample_check.rs`:
  a standing tool (not wired into the CLI) that re-applies RENKIN's real
  stock-identity canonicalization path to every line of a `.smi` sample
  and reports isotope-label survival, so a future `chematic` bump can be
  re-checked against a real corpus sample before trusting a `renkin
  doctor stock reimport_idempotency` PASS. Confirms, against the real
  12,684-row deuterium/tritium subset of `data/building_blocks_emolecules.smi`,
  that the `chematic` 0.20.1 bump above genuinely fixes the isotope-loss
  defect: 0 parse failures, 0 losses (full reversal from pre-fix
  behavior). A separate 49,912-row stratified sample of the same file
  (every 190th row, covering canonicalization idempotency broadly rather
  than isotopes specifically) found 0 cycles / 0 non-convergent lines
  across up to 8 repeated re-canonicalization passes -- every line
  reaches a stable fixed point, the actual property `chematic` 0.20.1 was
  meant to restore. Full investigation record, including the 29
  structurally-unusual (but never non-idempotent) lines from that sample
  and what's confirmed vs. still-open about each explanation, at
  `docs/design/PHASE3A_CHEMATIC_ISOTOPE_FIX_STATUS.md`.
- **eMolecules stock provenance retrofit (v0.36.0 Phase 2 PR 2):
  `data/building_blocks_emolecules_canonical.smi`'s manifest**
  (`data/building_blocks_emolecules_canonical.manifest.json`, tracked;
  the 385MB stock file itself stays gitignored, matching every other
  large-stock precedent in this repo). Generated via `renkin stock
  import` against the existing `data/building_blocks_emolecules.smi`
  (itself an eMolecules-free-tier-2024-01-01 extract already filtered by
  `scripts/prepare_emolecules.py`, not raw eMolecules -- the manifest's
  `source.label` says exactly that): 9,483,212 input rows -> 9,483,209
  accepted (3 unparseable) -> 9,481,986 unique canonical structures
  (1,223 duplicates collapsed under chematic identity).
  `renkin doctor stock` against the result: **8/9 checks PASS, 1 WARN**
  (`source_provenance`: no license recorded -- honest, not fabricated),
  **1 FAIL** (`reimport_idempotency`). Root-caused the FAIL directly (a
  real second `renkin stock import` on the canonical output, diffed
  byte-for-byte against the first): **31 lines differ out of 9,481,986
  (0.00033%)**, isolated to a bare-`chematic` `canonical_smiles(x) !=
  canonical_smiles(canonical_smiles(x))` residual for E/Z-coupled and
  locally-symmetric-stereocenter inputs -- roughly 1/10th the rate of
  the original 290/9.47M defect this investigation already root-caused
  and fixed (chematic #389/#392/#390, shipped in 0.20.1). RDKit InChI/
  InChIKey confirmed identical real chemistry on 2 of the 31 cases --
  pure text-representation instability, not a stock-identity or
  correctness defect. Filed as chematic issue #423 with 3 minimal,
  isolated (non-corpus) witnesses; **not blocking** -- the stock content
  itself is complete and chemically correct, this residual only affects
  whether `renkin doctor stock` can report a byte-for-byte-reproducible
  PASS. This closes out Phase 2 PR 2's actual scope; the 10k/100k/1M
  pilot tiers (Phase 2 PR 5) and the exact-ZINC-scale shared-stock arm
  (Phase 3, issue #86) remain separately gated, not started here.
- `renkin doctor templates <file.smi>` (issue #100): reports an
  extracted-template corpus's own SHA-256, whether its header records a
  revision-pinned source (`# Source: {dataset}@{revision}`, the format
  `scripts/extract_templates.py` already writes), and load/concrete-
  application counts -- reusing `load_rules_from_file`/
  `concrete_application_status` directly (the same functions
  `examples/hashatom_corpus_stats.rs` already used ad hoc) so the two can
  never silently disagree. Same `--output human|json` and PASS/WARN/FAIL
  exit-code contract as `renkin doctor stock`. Unlike `doctor stock`,
  there's no separate manifest file to verify against -- templates are
  generated by a Python script this crate doesn't control the output
  format of, so every check is computed fresh from the file itself.
  Verified against both real corpora: `data/templates_extracted_5000.smi`
  reports WARN (unpinned source header, predates the revision-pinning
  fix) with 4999/5000 loaded, 0 unsupported -- matching
  `templates_extracted_5000.smi.PROVENANCE.md`'s own hand-verified facts
  exactly.

### Fixed
- Removed `n_benzylation_retro` and `michael_retro` from `default_rules()`
  (round 1): both flagged by the new rule-safety census, and both already
  carried real (not just flagged) `SpectatorBondLoss` findings from the
  existing 2026-08-24 smoke measurement. Confirmed by direct `apply_retro`
  reproduction on real ring-fused targets -- same mechanism as
  `aryl_amine_retro`/`buchwald_hartwig_retro`: the bare RHS fragment's
  substituent-carry-through BFS sweeps unchecked across a ring-fusion
  boundary. `n_benzylation_retro`'s "bare" `[N:1]` fragment carries
  through nearly the whole molecule on an N-CH2-Ar bond that's part of a
  ring; `michael_retro`'s "bare" `[C:1]` fragment does the same on a
  C-CH2-C=O bond in a ring (a glutarimide), with the declared enol
  fragment coming back as an unreal, garbled piece in both cases.
- Removed `negishi_retro` and `grignard_addition_retro` from
  `default_rules()` (round 2): `negishi_retro` was the plan's own
  top-priority candidate (structurally near-identical to
  `buchwald_hartwig_retro`) despite producing zero findings in the
  15-target smoke sample -- confirmed anyway via a deliberately
  constructed ring-fused (indane/tetralin-type) target, since zero
  findings in a small right-censored sample isn't evidence of safety.
  This is a weaker evidence chain than round 1's two rules (real
  corpus-derived `SpectatorBondLoss` findings *and* reproduction on
  drug-like smoke-corpus targets): `negishi_retro` rests on a
  hand-constructed repro target and zero corpus findings, so its removal
  is confirmed but less independently corroborated than the other three.
  `grignard_addition_retro` also carries real `SpectatorBondLoss`
  findings; its first tested target didn't match the rule's LHS at all
  (0 outcomes, not a negative result), but a second target (a ring-fused
  tertiary alcohol) confirmed a real defect. Both show the same
  excess-over-correct duplication direction as round 1's fixes -- the
  bare fragment's carry-through re-collects atoms the other declared
  fragment already claims, so the outcome's precursors sum to *more*
  heavy atoms than chemically correct, not fewer: `negishi_retro`'s
  broken outcome summed to 49 against a correct 26 (a 25-atom target +
  one new Br); `grignard_addition_retro`'s summed to 18 against a
  correct 11 (atom-conserving SMIRKS, no new atom) -- a considerably
  larger relative excess (~64-88%) than round 1's ~22-25%, so "same
  mechanism" across all four is inferred from the shared structural
  precondition and signature shape, not a traced identical BFS path.
  **The hand-crafted rule count drops from 26 to 22 across both
  rounds**; any route search that previously depended on any of these
  four rules will no longer find that route -- this is a correctness
  fix, not a regression.
- `crates/renkin-forward/src/bench.rs`'s
  `compute_row_predicts_from_reactants_original_not_reactants_canonical`
  and `crates/renkin-forward/tests/bench.rs`'s fixture corpus
  (`crates/renkin-forward/tests/fixtures/forward_bench_corpus.jsonl`)
  both pinned a candidate rank that's sensitive to `default_rules()`'s
  exact composition; both updated to the correct post-removal values
  (rank 6 -> 4) and the fixture's `stereochemistry-hit-top10` reaction_id
  renamed to `stereochemistry-hit-top5` to match, rather than leaving a
  passing-but-misleadingly-named fixture.
- Removed `heck_retro` from `default_rules()` (found 2026-08-29, separately
  from the rule-safety census above -- this SMIRKS's 2-atom RHS fragment
  doesn't match the census's "bare single-atom RHS" screen, so the static
  tool never flagged it; found instead by hand-inspecting
  `docs/design/reaction-family-mislabel-regression-v0.md`'s §3 candidate
  list for a different defect class entirely). On an internal alkene
  that's endocyclic and fused to the same aromatic ring the leaving-group
  Br attaches to (e.g. indene), the declared 2-fragment product collapses
  into a single connected fragment: confirmed by direct `apply_retro`
  reproduction on indene (9 heavy atoms) producing one 8-atom
  bromotoluene-shaped outcome instead of two well-formed fragments summing
  to 10. Same broader ring-fusion/naive-fragment-splitting defect family as
  the five rules above, but its own distinct signature (connectivity
  collapse + atom loss, not bare-fragment atom duplication) since this
  SMIRKS's RHS fragment is 2 atoms, not 1. `heck_retro_terminal` is kept --
  proven structurally immune (its terminal `[CH2]` endpoint and fully-used
  `[CH]` valence leave no room for either mapped atom to be part of a
  ring). **The hand-crafted rule count now drops to 21** (26 -> 22 across
  the census's two rounds, -> 21 here).

### Known Limitations
- Six rules remain flagged by the static screen but unattempted:
  `friedel_crafts_acylation_retro`, `aryl_carboxylation_retro`,
  `cc_single_cleavage`, `reductive_amination_retro`,
  `cn_aliphatic_cleavage`, `co_aliphatic_cleavage`. The last three are the
  plan's own "new, unverified angle" (BFS carry-through from an aliphatic
  cut site into an adjacent/fused aromatic ring elsewhere in the
  molecule, never actually tested against a fixture) -- distinct future
  work, not a completed check that came back clean.
- `scripts/ord_evidence_audit.py`'s `AUDIT_ONLY_TEMPLATE_IDS` frozenset
  still names `"rule:michael_retro"`: a deliberate no-op left in place
  rather than touched this round (the set only gates audit-report
  classification of *matched* template IDs from real ORD literature
  data; since the rule no longer exists in `default_rules()`, no future
  match can ever produce that string, so the entry is inert, not
  misleading in a way that affects any real audit run). Out of this
  round's doc-cascade scope (ORD-evidence tooling, not rule-count docs);
  flagged here so it reads as a decision, not an oversight.

### Dependencies
- `chematic`/`chematic-rxn`: `0.16` -> `0.20.1`. Not a patch-level jump
  from RENKIN's own perspective, despite the numbers: this closes out
  the `renkin doctor stock reimport_idempotency` FAIL discovered during
  v0.36.0 Phase 2's eMolecules stock provenance retrofit (still frozen,
  not yet opened as its own PR), root-caused to three independent, upstream
  `chematic` correctness defects, all fixed and shipped in this range:
  - Isotope-labeled hydrogen (`[2H]`/`[3H]`) was silently stripped by
    `remove_hydrogens` on every canonicalization pass, not just
    re-canonicalization (chematic#389).
  - `remove_hydrogens` never restored `Molecule`'s
    `stereo_neighbor_order`/`bond_directions` side tables, which could
    flip a declared tetrahedral stereocenter to its mirror image on
    re-canonicalization (chematic#392) -- 289/290 of the originating
    290-compound eMolecules-derived corpus resolved by this fix alone.
  - A coupled stereo-alkene E/Z canonicalization defect (chematic#390,
    two independent root causes in `resolve_ez_markers`'s carrier
    election and `normalize_ez`'s sign-seeding) could silently change a
    molecule's real geometry, closing the corpus's one remaining
    mismatch (290/290).
  - Also included in this range: two more independent correctness fixes
    found by chematic's own new idempotency property test
    (chematic#395, #399) that landed in the same `0.20.1` release, and
    the `0.17`-`0.20.0` feature/fix history in between (stereo-safe 3D
    generation, a connectivity-ordered coordinate engine, format/Python/
    WASM breadth, MMFF94 accuracy fixes -- see chematic's own
    `CHANGELOG.md` for the full record, not reproduced here).
  - Verified before merging this bump (all against the exact published
    `chematic` v0.20.1, not a local checkout): the real 290-compound
    eMolecules-derived corpus this investigation originated from,
    two independent ways -- idempotence 290/290 and, independently, an
    RDKit InChIKey cross-check, 290/290 (corpus itself not committed,
    only aggregate counts, matching this investigation's own standing
    discipline); `renkin doctor stock reimport_idempotency` against
    `data/building_blocks.smi` (402 compounds) now **PASSes** (was the
    originating FAIL); isotope and issue #390 witness fixtures directly;
    full RENKIN workspace test suite (`cargo test --workspace --lib`
    and `--tests`); `cargo check --target wasm32-unknown-unknown --lib`
    and `--features python`; `cargo package --list`; `doc_facts`
    (`HAND_CRAFTED_RULE_COUNT`/`BUILDING_BLOCK_FILE_COUNT`/
    `BUILDING_BLOCK_FALLBACK_COUNT`) unchanged (22/402/152); a
    small-scale retrosynthesis smoke test (aspirin's real ester-cleavage
    route still found and correctly scored; an E/Z-stereo hydrazone
    target parses and searches cleanly, exercising the fixed code path
    directly, even though it returns zero routes -- no template covers
    that bond, not a regression).
  - Not run this round, deliberately: the formal 4,907-target Step 0
    remeasurement, the full 9.47M-compound eMolecules re-import, and any
    change to the provenance retrofit's own frozen scope -- this bump is
    the dependency update alone, Phase 5's own re-verification ladder
    (minimal fixtures already covered above -> 290-case corpus already
    covered above -> a 12,688-row raw isotopic-H subset -> the
    402-compound stock doctor already covered above -> a lightweight
    9.47M-row probe -> exactly one full re-import -> `renkin doctor
    stock` all-PASS) is separate, later work before that provenance
    retrofit itself resumes.

## [0.35.0] - 2026-08-24 "Template Integrity & Spectator Bond Loss"

A retro-rule (hand-crafted or extracted) whose matched/product-fragment
atoms sit on a real ring-fusion junction can have chematic's own
substituent-carry-through BFS sweep unchecked into the wrong side of that
ring — producing a precursor that looks atom-balanced but has silently
lost real target atoms. This release adds `SpectatorBondLoss`: detection
of that exact mechanism (two independent sub-cases), an opt-in fail-closed
gate that excludes only the candidates it can identify with confidence,
and the CLI/Python/WASM surface to actually use it — plus the hand-crafted
rule fix (`buchwald_hartwig_retro`) this same investigation found along
the way.

### Added
- `SpectatorBondLoss` detection (`src/spectator_bond.rs`, PR #186): two
  independent sub-cases sharing one typed
  `SpectatorBondLossFinding`/`SpectatorBondLossCase` shape —
  `MatchedPairUndeclared` (Case A: a real target bond directly connects
  two matched atoms but neither the LHS nor any RHS fragment declares it)
  and `CrossProductTerritory` (Case B: a real target path connects matched
  atoms belonging to *different* RHS product fragments, running only
  through genuinely unmatched atoms — RENKIN's own independent BFS
  territory model, not a port of chematic's private internals).
- `SpectatorBondLossFinding.target_smiles`: canonical SMILES of the exact
  target a finding was detected against, so findings accumulated across a
  whole search can be traced back to the specific candidate/route step
  they apply to (PR #187).
- `SearchConfig::spectator_bond_policy: SpectatorBondPolicy` (`Off` /
  `DiagnosticsOnly` / `Gated`), wired through `raw_propose` and shared by
  `find_routes` and the standalone candidate-pool API. `DiagnosticsOnly`
  records every finding in `CrowdOutDiagnostics::spectator_bond_loss_findings`
  without excluding any candidate. `Gated` additionally runs
  `gate_candidates` — per-candidate correlation to the specific match that
  produced it (via `find_reaction_matches`/`apply_reaction_match`,
  provably identical to what `run_reactants` itself would have produced
  for that match), so a rule with several matches against one target only
  rejects the actually-defective candidate, never a clean sibling. v1
  scope: only rules with no `#` in their SMIRKS (PR #188).
- `CrowdOutDiagnostics::spectator_bond_gated_out`: every candidate `Gated`
  actually excluded, with the finding(s) that justified it — an exclusion
  is never silent, even though the candidate no longer appears anywhere
  else in the run (PR #188).
- CLI `--spectator-bond-policy <off|diagnostics-only|gated>`, Python
  `find_routes(..., spectator_bond_policy="off")`, and WASM
  `find_routes_v3` (extends `find_routes_v2`, not a breaking signature
  change) — the same policy, same three values, on every surface (PR
  #189).
- `examples/spectator_bond_smoke.rs`, a reusable lightweight measurement
  tool, plus a real 15-target `DiagnosticsOnly` run
  (`docs/validation/spectator-bond-smoke-2026-08-24.md`): 19,606 findings
  (893 Case A, 18,713 Case B) across 276 distinct rules from just 15
  targets — far more findings than the 4 originally-known instances, not
  a corpus-wide defect-rate claim (small, right-censored sample; see
  Known Limitations). One hand-verified, previously-unknown template
  defect found on a real search trace (not a constructed fixture):
  `extracted_288` mismodels a 4-membered β-lactone ring-opening as an
  intermolecular ester cleavage, silently dropping a methyl substituent —
  the exact same ring-tether-blindness pattern as the four templates
  Finding #4 already confirmed, now shown to generalize beyond them (PR
  #187).

### Fixed
- `declared_map_pairs` (`src/spectator_bond.rs`) now returns `None` on an
  unparseable LHS/RHS fragment instead of silently treating it as
  "declares nothing" — the latter is a diagnostics-only blind spot but a
  real false-reject risk for `Gated`, so `gate_candidates` refuses to
  trust it and reports `NotEvaluable("unparseable_declared_bonds")`
  instead (PR #188).
- `gate_candidates` never silently accepts or rejects when confidence
  can't be established: a `#`-bearing rule, a match that can't be
  correlated back to any candidate, or the same candidate signature
  reached by both a defective and a clean match all resolve to
  `NotEvaluable`, never a guess in either direction (PR #188).
- Removed `buchwald_hartwig_retro` from `default_rules()`: the same
  ring-fused-nitrogen atom-loss defect `aryl_amine_retro` was removed for
  ([0.32.0](#0320---2026-08-22-typed-reports--verified-planner-matrix),
  issue #77) — substituent-carry-through BFS sweeps unchecked across the
  ring-fusion boundary — but worse: the surviving "aryl" fragment comes
  back corrupted too (a spurious extra bromine plus a dangling alkyl
  chain leaked in from the far side of the ring), not just a missing
  fragment. Confirmed by direct reproduction on the same target shape as
  the original `aryl_amine_retro` repro. **The hand-crafted rule count
  drops from 27 to 26** — any route search that previously depended on
  this rule for a Buchwald-Hartwig-type Ar-N disconnection will no longer
  find that route; this is a correctness fix (the routes it produced
  could be chemically wrong, not just missing), not a regression.
- 3 pre-existing `clippy::redundant_closure` findings under
  `--features python` (never caught by CI, which only runs the
  default-features clippy check) in `predict_forward_py`/
  `validate_forward_py`'s error mapping — unrelated to this release's own
  changes, found incidentally while verifying them.

### Known Limitations
- `Gated` policy only ever rejects candidates from rules with no `#` in
  their SMIRKS (~57% of a typical extracted-template corpus); `[#N]`
  hash-atom rules stay `DiagnosticsOnly` regardless of policy, since the
  match-replay correlation this relies on doesn't hold for
  `application_smirks_variants`'s concrete-element expansion path.
- `spectator_bond_policy` defaults to `Off` on every surface (CLI/Python/
  WASM/Rust) — zero behavior change and zero extra cost unless a caller
  explicitly opts in.
- The 15-target smoke measurement is a small, right-censored sample (a
  90-second per-target timeout under-represents slow searches) and must
  not be read as "N% of the template corpus is defective" or any other
  corpus-wide population claim — see the measurement doc's own caveats.
- No full 4,907-target (or 5,000-template corpus-wide) remeasurement was
  run for this release; a `Gated`-policy smoke re-run (excluded-candidate
  counts, route-count deltas) is deferred to post-release evidence or a
  v0.35.1 decision, not blocking this release.
- The unrelated chematic-side search-performance regression tracked by
  issue #128 is followed upstream separately and is not addressed by
  this release.

## [0.34.0] - 2026-08-23 "SynPlanner Bridge"

RENKIN Bridge's fourth route-source adapter: unlike Syntheseus (no native
export at all) or AiZynthFinder (route metadata *optionally* carries atom
mapping), SynPlanner ships a real native route export whose reaction SMILES
genuinely carries usable, forward-replayable atom maps — the first adapter
in this codebase whose routes can reach a real `pass` verdict, not just
`not_evaluable`.

### Added
- `renkin audit-route`: a new `--format synplanner` (and `auto`-detection
  support) for real SynPlanner 1.6.0 `write_routes_json` exports
  (`{route_id: RouteNode}` shape). Confirmed against real SynPlanner output
  twice -- hand-constructed reactions run through SynPlanner's own real
  exporter, and a real CPU-only MCTS-searched planning run through the real
  `synplan planning` CLI end to end -- see
  `docs/design/synplanner-adapter-v1.md` and
  `tests/fixtures/synplanner/v1.6.0/`. Across 317 real reaction nodes in a
  167-route real search: every one carries a structurally valid atom map
  (no duplicates, no orphans), and every real cross-step boundary is
  consistent, despite SynPlanner's own exporter documenting its default
  path as non-reconciled. The separate `--export_routes` "public contract"
  wrapper format is not yet supported (tracked, not a silent gap).
- Playground Audit tab gained SynPlanner as a fourth format option, with a
  "Load SynPlanner example" button demonstrating a genuine `PASS` verdict
  on real MCTS-planning output — audits entirely client-side via the
  existing `audit_route_v2` WASM export, no new export needed.
- [Audit a Real SynPlanner Route](https://github.com/kent-tokyo/renkin/blob/master/docs/guides/synplanner-audit-demo.md):
  a 5-minute walkthrough against the real committed fixtures, including a
  companion example showing a deliberately-invalid-chemistry fixture
  correctly failing.
- 4-way (RENKIN-native/AiZynthFinder/Syntheseus/SynPlanner) structural and
  policy-verdict parity tests in `tests/cross_tool_audit.rs`, extending the
  existing 3-way cross-tool conformance suite.

## [0.33.0] - 2026-08-23 "Chemical Integrity & Reproducible Templates"

Reproducibility and diagnostics for the template-extraction pipeline, plus
a privacy fix -- no shipped-package chemistry behavior changes beyond the
CLI diagnostic below. `aryl_amine_retro`'s removal (issue #77) and the
benchmark-page accuracy fix already shipped in
[0.32.0](#0320---2026-08-22-typed-reports--verified-planner-matrix); not
recounted here.

### Added
- CLI: a loaded `--templates` file with hash-atom (`[#N]`) templates that
  are `Unsupported` for concrete application (issue #99) now reports a
  reason-broken-down count to stderr right after the existing "Loaded N
  templates" line -- e.g. `1 of 1 loaded templates are unsupported for
  concrete application (will never produce a route):
  inconsistent_element=1`. Silent when there's nothing to report (both
  checked-in corpora currently have zero unsupported templates); previously
  the only way to see this was the offline `examples/hashatom_corpus_stats.rs`
  audit tool, run separately against a template file. This is the only
  change in this release that affects the shipped `renkin` binary/package;
  everything else below is dev-tooling (`scripts/`) or repository data.
- `scripts/extract_templates.py --dataset-revision`/`--resolve-latest`
  (issue #100): pins a HuggingFace dataset revision by default
  (`PINNED_DATASET_REVISION`, mirroring `generate_ring_context_metadata.py`'s
  existing pattern) instead of always resolving to whatever HEAD happens to
  be at generation time. The output file's `# Source:` header now records
  `{dataset_id}@{revision}`. Forward-looking only -- does not recover the
  exact dataset revision or package versions that produced the existing,
  gitignored `data/templates_extracted_5000.smi` (that history is genuinely
  unrecoverable; see the new `data/templates_extracted_5000.smi.PROVENANCE.md`
  for what is and isn't known about that file). Issue #100 stays open.

### Fixed
- `scripts/extract_templates.py` (issue #98): rejects a disconnected-fragment
  reactant SMARTS (`A.B>>...`) at extraction time instead of letting RDKit's
  looser proxy check wave it through. Confirmed by reading `chematic-smarts`
  0.16.0's actual parser source: a reactant-side `.` always fails to load in
  chematic, unconditionally. Forward-looking only -- the one already-affected
  line in the existing, gitignored `data/templates_extracted_5000.smi` is
  untouched by design. Issue #98 stays open.
- Privacy: redacted the local machine username that had leaked into 12
  committed manifest JSON files (`data/coverage_mode_formal_test/`,
  `data/phase_b1_frontier/`) via `ps`'s full-executable-path output and
  captured command-line arguments. Root-caused and fixed in
  `scripts/compare_manifest.py` (`redact_home_dir`, derived from
  `os.path.expanduser("~")` at call time, never a hardcoded name) so future
  manifests can't leak it the same way. Content-only redaction; git history
  itself was left untouched at the user's explicit instruction.

### Changed
- `huggingface_hub` pinned to `1.28.0` in `scripts/requirements-ring-context.txt`
  -- an optional dependency of the local, gitignored template-extraction
  tooling, not a runtime dependency of the shipped `renkin` package.

## [0.32.0] - 2026-08-22 "Typed Reports & Verified Planner Matrix"

A typed Python report API, a wider verified AiZynthFinder range, and a
chemical-integrity fix that drops a rule caught deleting a target atom.

### Added
- `renkin.audit_route_report(...) -> AuditRouteReport` (Phase 2A):
  a typed Python counterpart to `renkin.audit_route(...) -> str`, which
  stays completely unchanged. Pure-Python (`python/renkin/audit_report.py`),
  no Rust/CLI/WASM changes -- calls the existing string API and parses its
  JSON into attribute-accessible dataclasses
  (`report.audit_manifest.policy`, `report.routes[0].findings`,
  `report.routes[0].steps[0].forward_validation`). See
  [Typed Reports](https://github.com/kent-tokyo/renkin/blob/master/docs/api/python.md#audit_route_report)
  for the full field reference and the documented absent-vs-null collapse.
- AiZynthFinder version matrix (Phase 2B): individually verified
  against real, artifact-captured `aizynthcli` output from `4.3.2` and
  `4.4.0`, alongside the existing `4.4.1` verification —
  `tests/fixtures/aizynthfinder/v4.3.2/` and `.../v4.4.0/`, each with its
  own `PROVENANCE.md` (SHA-256-pinned public data bundle, real capture
  commands, real search results). All three versions ran against a
  byte-identical public model/stock data bundle and the identical target
  molecules, so the comparison isolates real package-level differences.
  New `tests/aizynthfinder_version_matrix.rs` asserts all three produce
  identical audit verdicts for the same real routes. One confirmed,
  harmless cross-version JSON difference was found: `4.3.2`'s route
  `scores` object carries an extra `"average template occurrence"` field
  absent from `4.4.0`/`4.4.1` — outside the tree structure RENKIN's
  normalizer reads, so it doesn't affect any verdict. See
  [AiZynthFinder audit demo](https://github.com/kent-tokyo/renkin/blob/master/docs/guides/aizynthfinder-audit-demo.md#compatibility)
  for the updated compatibility table.

### Fixed
- Removed `aryl_amine_retro` from `default_rules()` (issue #77): it
  deleted a ring-fused nitrogen outright instead of returning it as part
  of a second (amine) precursor fragment, on targets where the nitrogen
  is shared between the aromatic ring and a fused saturated ring.
  Confirmed on `uspto50k_test#L2263`. Root cause not yet isolated;
  disabled per the same atom-loss policy already applied to the 31.11
  halide-rule removals, pending further investigation. **The
  hand-crafted rule count drops from 28 to 27** — any route search that
  previously depended on this rule for a Chan-Lam-type Ar-N
  disconnection will no longer find that route; this is a correctness
  fix (the routes it removed could be chemically invalid), not a
  regression. Issue #77 stays open pending root cause and a possible
  safe replacement.

## [0.31.0] - 2026-08-22 "Syntheseus 0.8 Compatibility"

Verified against Syntheseus `0.8.0`, not just `0.7.2` — and RENKIN Bridge finally leads the README instead of being buried under it.

### Added
- Syntheseus `0.8.0` compatibility, independently verified against `0.7.2`
  via a real dual-version spike
  ([`docs/design/syntheseus-0.8-compatibility-spike.md`](https://github.com/kent-tokyo/renkin/blob/master/docs/design/syntheseus-0.8-compatibility-spike.md)):
  artifact-pinned wheel + sdist provenance (SHA-256), a reusable public-API
  introspection tool (`scripts/syntheseus_compat_introspect.py`), and a
  byte-level exporter-output diff across both versions.
- `pip install renkin[syntheseus]` now declares
  `syntheseus>=0.7.2,<=0.8.0` (previously an exact `==0.7.2` pin).
  Individually verified against real PyPI artifacts: only `0.7.2` and
  `0.8.0`. The interval admits any intermediate release too (a
  hypothetical future `0.7.3`, for instance) — it isn't restricted to
  exactly the two named versions. The upper bound stays capped at
  `0.8.0`, not an open-ended `<0.9`: an unverified release above the
  verified range (`0.8.1`, `0.9.0`, ...) isn't silently accepted just
  because it would likely still work — verified and supported are not
  the same claim.
- CI: a `syntheseus-compat-matrix` job runs the full exporter test suite
  against each verified version independently (exact pins, separate
  jobs); a `syntheseus-dependency-resolution` job runs real `pip install`
  resolver smoke tests in two clean venvs (default resolution resolves to
  the newest verified version; a pre-installed lower endpoint is
  preserved, not force-upgraded), plus wheel `METADATA` structural tests
  (`Provides-Extra`, `Requires-Dist`, no stale exact pin survives).
- Playground Audit tab: three example-loading buttons (AiZynthFinder /
  Syntheseus / a deliberately failing route), each loading a real
  committed fixture with zero outbound network requests, plus shareable
  `?demo=aizynthfinder|syntheseus|failing` URLs.

### Changed
- README/PyPI description now leads with RENKIN Bridge ("audit any route
  from any planner") instead of burying it below the engine's own
  feature table; new "Audit a Route" section with corrected, real
  (`dumps_syntheseus_route_v1`-based) example code.

**Compatibility-verified does not mean forward-validation-capable.**
Forward validation stays `not_evaluable` (`MissingAtomMapping`) for every
real Syntheseus route on both verified versions — `reaction_smiles`
carries no atom mapping on either `0.7.2` or `0.8.0`, confirmed
independently by the same compatibility spike. RENKIN never fabricates a
mapping to force a pass.

## [0.30.0] - 2026-08-22 "Syntheseus Bridge"

Syntheseus has no route export. RENKIN built one — and audits it exactly like every other adapter.

### Added
- `renkin.syntheseus_exporter` (optional, `pip install renkin[syntheseus]`):
  exports a Syntheseus `SynthesisGraph` to the `syntheseus-route-v1` JSON
  interchange format. Public-API-only, fail-loud on unsupported object
  shapes, deterministic and byte-stable output.
- `renkin audit-route --format syntheseus` (also auto-detected): a third
  route adapter (`bridge::syntheseus::normalize_syntheseus_route`),
  alongside RENKIN-native and AiZynthFinder. Convergent/non-tree
  Syntheseus routes are handled by duplicating the shared sub-tree under
  each parent, the same behavior the RENKIN-native adapter already has.
  Forward validation reports `not_evaluable` for every real Syntheseus
  route today — Syntheseus's `reaction_smiles` carries no atom mapping,
  so RENKIN honestly reports "can't verify" rather than fabricating a
  pass (see the [Syntheseus audit demo](https://github.com/kent-tokyo/renkin/blob/master/docs/guides/syntheseus-audit-demo.md#step-3-why-forward-validation-stays-not_evaluable)).
- Playground Audit tab gained Syntheseus as a third format option —
  audits entirely client-side via the existing `audit_route_v2` WASM
  export, no new export needed.
- [Audit a Syntheseus Route](https://github.com/kent-tokyo/renkin/blob/master/docs/guides/syntheseus-audit-demo.md):
  a 5-minute walkthrough against the real committed fixtures.
- 3-way (RENKIN-native/AiZynthFinder/Syntheseus) structural and
  policy-verdict parity tests in `tests/cross_tool_audit.rs`, extending
  the existing 2-way cross-tool conformance suite.

### Changed
- Python package moved to maturin's mixed Rust/Python layout
  (`python/renkin/`) to host the pure-Python exporter alongside the
  compiled extension. `import renkin` and every existing binding
  (`find_routes`, `predict_forward`, `validate_forward`, `audit_route`)
  are unaffected.
- `bridge::route_graph::build` (the flat-steps-to-tree algorithm) is now
  shared by both the RENKIN-native and Syntheseus adapters, parameterized
  by a leaf-classification closure instead of hardcoding RENKIN's own
  `building_blocks` policy.

## [0.29.0] - 2026-08-22 "Audit Policy Profiles"

Audit the same route under informational, standard, or strict policy — without hiding or changing the underlying findings.

### Added
- `--policy informational|standard|strict` on `renkin audit-route`,
  consistent across the CLI, Rust API, Python, and WASM — policy never
  hides or changes a finding, only how the overall pass/fail/partial
  verdict is derived from findings already collected.
- First Python binding for route auditing: `renkin.audit_route()`.
- WASM `audit_route_v2()` (policy-aware); the existing `audit_route()`
  remains as a `standard`-policy wrapper, unchanged.
- Playground Audit tab gained a policy selector.

### Changed
- `audit_manifest.policy` now records the actual policy used for each
  audit, instead of a fixed `"standard"`.
- npm package README corrected: documents actual browser/bundler usage
  instead of a plain-Node.js example that never worked against the
  published package.

## [0.28.0] - 2026-08-21 "Audit Playground"

Audit a route in your browser — the same pipeline, the same verdict, zero network calls.

### Added
- Playground `[ Audit a Route ]` tab: paste or upload a RENKIN or
  AiZynthFinder route export (and optionally a stock list) and get the
  same pass/fail/partial verdict `renkin audit-route` produces, entirely
  client-side via a new `audit_route` WASM export.

### Changed
- `renkin audit-route`'s report-building pipeline (format detection,
  parsing, manifest/summary assembly) is now shared between the CLI and
  the playground's WASM export (`bridge::audit_route`), not maintained as
  two copies.

## [0.27.0] - 2026-08-20 "Reproducible Route Audit"

Reproduce what was audited, from which input, with which stock and policy.

### Added
- Audit Manifest with RENKIN version, report schema version, source
  format/version, input SHA-256, stock SHA-256 and audit policy.
- Adapter conformance coverage shared by RENKIN-native and AiZynthFinder
  route inputs.
- Reproducibility and compatibility contract documentation.

### Changed
- Playground searches now run in a Web Worker.
- Playground searches support cancellation and explicit time budgets.
- Browser search defaults to a bounded beam width of 50.
- Playground structure rendering keeps molecular SMILES local during
  normal operation.
- Search settings can be reproduced through exact exports/copy actions.
- Playground EN/JA/ZH interface coverage was completed.

## [0.26.0] - 2026-08-19

### Added
- Audit real AiZynthFinder v4.4.1 single-target route JSON.
- Audit AiZynthFinder batch JSON and gzip-compressed output.
- Strict automatic detection of RENKIN and AiZynthFinder route formats.
- Cross-tool route auditing through the same tool-neutral pipeline.
- Captured real-output fixtures with reproducible provenance.

### Changed
- Updated PyO3 to 0.29.2.
- Updated chematic and chematic-rxn to 0.16.0.

### Fixed
- Forward replay no longer depends on precursor component ordering.

## [0.25.0] - 2026-08-18

### Added
- `renkin audit-route` for auditing RENKIN-native route JSON.
- Tool-neutral route audit model.
- Per-step declared-reaction forward replay.
- Machine-readable pass/fail/partial reports.
- `search_diagnostics` parameter for `renkin.find_routes()` (Python) —
  identical to the CLI's `--search-diagnostics` flag.
- `renkin-doctor` now verifies the reranker model/frequency-table and
  coverage-mode template assets against their release-asset manifests'
  SHA-256, not just checking for their presence.
- A type stub (`renkin.pyi` + `py.typed`) ships alongside the compiled
  Python extension in every wheel — editors/mypy/pyright pick up
  `find_routes`/`predict_forward`/`validate_forward`'s real signatures
  automatically, no configuration needed.
- `docs/api/python.md` documents `search_mode`/`coverage_templates_path`/
  `top_templates`/`coverage_timeout_seconds` (previously undocumented
  despite being live since v0.24.0) and `search_diagnostics`, with a new
  CI-run coverage-mode example (`examples/coverage_mode.py`).

### Changed
- Completed routes now fail closed on structural integrity defects.
- Guarded ring-context policies fail closed when metadata is unavailable.

### Fixed
- Stock `.smi` files containing names are parsed using the SMILES token only.
- CLI/Python JSON schema parity — `renkin.find_routes()` (Python) was
  missing `joint_success_probability` entirely, had no way to request
  `search_diagnostics`, and its empty-route `diagnostics` object had only 1
  of the CLI's 7 fields. All three now match the `renkin` CLI's own
  `--format json` output exactly.

## [0.24.0] — 2026-08-17

**Headline: coverage mode, an opt-in Stage-1/Stage-2 escalation that
trades cost for route-search coverage.** Phase B.2's benchmark result
(`data/phase_b1_frontier/findings.md`) showed that escalating only
targets a 500-template search failed to solve, into a second search
against a larger 2,000-template set, converts real candidate-pool
coverage gains into route coverage with zero regressions — at an
opt-in cost tier (p95 5.72x vs. the 500-template baseline), not
justified as a new default. This release ships that architecture as a
real CLI/Python feature, backed by a one-shot 500-target formal-TEST
confirmation (`data/coverage_mode_formal_test/protocol_v2.md`,
`results_v2/`): coverage +6.0pp, net gain +30, zero regressions, zero
reranker failures, Stage-2 timeout rate 0.25% — all against
pre-registered thresholds. One correctness defect the formal-TEST
gate caught (a single target's Stage-2 route with an unparseable
precursor SMILES, an N-oxide charge-handling bug in `[#N]` hash-atom
template expansion) was root-caused and fixed pre-release; see
`data/coverage_mode_formal_test/corrective_verification_l4703/SUMMARY.md`
for the full root cause and verification record.

### Added
- **Coverage mode** — `--search-mode standard|coverage` /
  `--coverage-templates <path>` / `--coverage-timeout-secs <N>` (CLI);
  `search_mode` / `coverage_templates_path` / `coverage_timeout_seconds`
  / `top_templates` (Python) ([#101](https://github.com/kent-tokyo/renkin/issues/101)).
  Stage 1 runs unchanged (byte-identical to standard mode); only if it
  finds nothing does Stage 2 run, cooperatively cancellable on
  `--coverage-timeout-secs`, against a separately loaded, larger
  template set. Stage 1's route is never overwritten by construction —
  there is no merge step, Stage 2 only ever runs in the branch where
  Stage 1 came back empty. Standard-mode output (CLI and Python) is
  byte-for-byte unchanged: the new observability fields
  (`search_mode`, `selected_stage`, `stage2_invoked`, `stage1_timeout`,
  `stage2_timeout`, `stage1_elapsed_ms`, `stage2_elapsed_ms`,
  `total_elapsed_ms`) are omitted, not `null`, outside coverage mode.
  `--bond-index`, an ONNX `--scorer`, or an active
  `--ring-context-policy` all fail loud in coverage mode in this
  version — by flag presence alone, before any sidecar/model asset
  loads — since Stage 2 would need its own, separately validated
  retrieval index / scorer vocabulary / ring-context sidecar that
  doesn't exist yet.
- **`SearchControl` / `find_routes_with_control`** (`src/search.rs`) —
  additive cooperative-cancellation foundation coverage mode's Stage 2
  is built on: an optional deadline checked at three points in the
  frontier loop, actually stopping the search on expiry rather than
  merely eventually returning past it. No detached threads. Zero
  change to `SearchConfig`, `SearchStats`, or `find_routes`'s existing
  behavior — verified byte-identical, not just asserted.
- **`scripts/fetch_coverage_templates.py`** — downloads and SHA-256
  verifies the frozen Stage-2 template set (`templates_2000.smi`) from
  a GitHub Release asset, mirroring `scripts/fetch_reranker_model.py`'s
  established pattern. `templates_2000.smi` is derived from USPTO-50k
  TRAIN (undocumented upstream license, same disclosed gap as the
  reranker's `model.txt`), so it's excluded from the
  crates.io/PyPI/npm packages and distributed as an opt-in asset on
  the GitHub Release instead.

### Fixed
- **N-oxide/hash-atom charge loss in Stage-2 route construction** —
  `[#N]` hash-atom SMIRKS expansion (`hash_atom_candidate_symbols`)
  only offered neutral element spellings, so applying an expanded
  template to a spectator atom that was actually charged in the real
  substrate (e.g. a pyridine N-oxide's `[n+]`) built the output
  precursor from the template's literal (neutral) spelling instead of
  the real atom, producing a formally invalid, unkekulizable SMILES —
  `route_found: true` but an unparseable route tree. Found by the
  coverage-mode formal-TEST gate on one target out of 500
  (`corrective_verification_l4703/SUMMARY.md` has the full root cause
  and a VAL-scale locality check showing no other target's output
  changed).
- An independent review round on the coverage-mode CLI/Python PR found
  8 issues, several of them tests that passed without actually proving
  the behavior they claimed to protect — not just weak tests, genuinely
  non-provative ones counted as verified. All 8 fixed in the same PR
  and mutation-verified, both by the implementer and, in a second
  focused round, independently by the same review agent from a fresh
  pull of the branch. See `data/coverage_mode_formal_test/protocol.md`'s
  companion history and the PR itself for the full list.
- A follow-up CI gap (a field-parity test silently self-skipping in CI
  because the release binary wasn't built in that job) was found by
  that same review round and fixed separately, confirmed via the
  actual CI log that the test now runs for real.

## [0.23.0] — 2026-08-11

**Headline: makes the reranker actually usable.** v0.22.0 proved the
reranker works (a real, measured route-search improvement). v0.23.0 is
the usability/distribution unlock on top of that same, unchanged
algorithm — not a new accuracy claim. The paired 100-target route-search
gate (`route_to_configured_stock` 16→20/100, +4/-0) and the formal TEST
gate figures (top1 +12.72pp, MRR +11.87pp, top10 +9.08pp) are v0.22.0
results, cited here as already-established evidence for why this
distribution work is worth shipping, not re-measured in this release.

### Added
- **Python reranker exposure** ([#101](https://github.com/kent-tokyo/renkin/issues/101)) — `find_routes()` gains `reranker_model_path`/`reranker_freq_table_path`:
  ```python
  renkin.find_routes(
      target, reranker_model_path="model.txt",
      reranker_freq_table_path="frequency_table.json",
  )
  ```
  Mirrors the `renkin` CLI's `--reranker-model`/`--reranker-freq-table` flags exactly: a missing/mismatched pair or a load failure falls back to legacy ordering with a stderr warning, never a hard error. When a reranker is configured, the JSON output gains a `reranker_failures` integer field (present and accurate for a healthy vs. degraded run, matching the CLI's own observability contract exactly) — absent entirely when no reranker is configured. Closes v0.22.0's disclosed gap where the reranker had no Python surface at all. Verified against a real trained model via a built wheel installed outside the repo, not just unit tests.
- **`scripts/fetch_reranker_model.py`** ([#101](https://github.com/kent-tokyo/renkin/issues/101)) — downloads the frozen `model.txt`/`frequency_table.json` from a GitHub Release asset and SHA-256 verifies before use. Two manifests, not one: `freeze_manifest.json` (training-time provenance) gives a whole-file hash for `model.txt`, and both a whole-file hash (via the new `release_asset_manifest.json`, download authenticity) *and* an inner-`table`-data hash (via `freeze_manifest.json`, content self-consistency — computed before `phase3e_export_frequency_table.py` wraps the table in `_purpose`/`entries`/`table` keys) for `frequency_table.json`, so both files get an unambiguous double-checked "SHA-256 verified download" guarantee. No new dependency: shells out to `curl`, matching this repo's existing `scripts/fetch_chembl_approved.py` convention. `model.txt` is deliberately not bundled into the crates.io/PyPI/npm packages themselves — its USPTO-50k training data's license is undocumented upstream (see `docs/guides/open-source-retrosynthesis-comparison.md`'s "Known gaps") — so this script is the "batteries-included" path instead: one command, downloaded from a versioned release asset with cryptographic provenance, rather than silently bundling a research-provenance artifact into an MIT-licensed package. (`frequency_table.json` is already committed/bundled — this script re-verifies it too for a single consistent command, not because it was otherwise unavailable.) **Canonical assets stay pinned to the `v0.22.0` release** (the release that actually produced this frozen model) — `release_asset_manifest.json`'s `release_tag` is the source of truth the fetch script's default `--version` resolves from, deliberately *not* the crate's own current version, so this script keeps working unmodified across future version bumps that don't re-issue the model. `model.txt`/`frequency_table.json` are live on that release today, independently confirmed via GitHub's own server-side asset digest; a future correction ships as a new release version rather than overwriting these in place.

### Fixed
- A 5-agent independent review pass on the above (PR #108) found and fixed 7 issues before merge, most significantly: `fetch_reranker_model.py`'s `--version` had originally defaulted from `Cargo.toml`'s crate version instead of the asset manifest's own `release_tag` — would have silently broken the documented zero-arg invocation on this very release's version bump, caught and fixed before it could ship; and `find_routes_py` initially didn't surface `reranker_failures`, reopening an observability gap PR #106's own review had already closed for the CLI.

## [0.22.0] — 2026-08-11

### Added
- **`renkin` CLI** — `--search-diagnostics` flag adds a `search_diagnostics` block (beam eviction counts and scores, cross-template duplicate precursor-signature count, rule-application attempts, stock-terminal/non-stock candidate counts, depth-wise branching factor, hypothetical same-/cross-template dedup counts) to JSON output, on both the route-found and no-route-found paths ([#101](https://github.com/kent-tokyo/renkin/issues/101)). Diagnostics-only: the counters are bookkeeping added at points `find_routes`'s search loop already visits — they do not change candidate expansion, scoring, pruning order, or default output (the block is omitted, not `null`, unless the flag is passed). Added to trace the beam-width crowd-out effect measured in the Issue #101 100-target sensitivity gate (Conservative × shared-stock, beam 100/200/300): `route_to_configured_stock` plateaus at beam≥200 while timeouts and p95 latency keep growing, and one target (`L1541`) is solved only at beam=200 — lost again at beam=300 — a non-monotonic result inconsistent with a pure beam-budget explanation, motivating this instrumentation over simply raising the default beam width.
- **`renkin` CLI** — `--candidate-trace-limit <N>` (implies `--search-diagnostics`): collects up to `N` per-candidate trace records (parent molecule, generating template/provenance, precursor signature, f-score, beam rank at each prune it was subject to, whether it survived, whether it later fed a returned route) into `search_diagnostics.candidate_trace`, in first-generated (deterministic) order — competitive-diagnostics program Phase 1B, offline use only. Collection is gated by a new `SearchConfig::candidate_trace_cap: Option<usize>` field (`None` by default): unlike the always-on aggregate counters above, per-candidate records are real per-search allocation, so the no-trace path (the overwhelming majority of calls) does zero extra work beyond one `Option` check per candidate. Diagnostics-only in the same sense as `--search-diagnostics` — nothing about which candidates are expanded, scored, kept, or in what order changes.
- **Real-data-trained candidate reranking** ([#101](https://github.com/kent-tokyo/renkin/issues/101) Task 35, [#105](https://github.com/kent-tokyo/renkin/pull/105)/[#106](https://github.com/kent-tokyo/renkin/pull/106)) — the RETROSPECT-inspired candidate-reranking foundation from v0.19.0 (feature schema v1, candidate-pool exporter, offline gate tooling — until now infrastructure only, self-tested against synthetic data) has been trained on real ground-truth labels and, separately, wired into route search as an ordering-only option:
  - **Offline training/gate infrastructure** (#105): real USPTO-50k ground-truth labels for all 4,903 formal-TEST-quarantined targets, with train/val kept structurally decontaminated from the TEST set; a new `renkin-canonicalize`/`renkin-pool-gen` CLI pair for batch candidate-pool generation, scaled from 100 to full 39,927-group TRAIN / 4,931-group VAL pools; a canonical-identity safety audit confirming a ~0.27% canonicalization drift rate produces no chirality flips (RDKit InChI-confirmed); LightGBM training on the full TRAIN pool.
  - **Formal offline gate: PASS.** VAL screening gate (top1 +11.68pp, MRR +11.25pp, top10 +9.35pp, all 5 checks passed) matched in magnitude by the formal, held-out 4,903-target TEST gate run exactly once against the model frozen immediately after VAL passed — no sign of VAL-specific overfitting: end-to-end top1_hit_rate **16.40% → 29.13% (+12.72pp)**, mean_reciprocal_rank **28.62% → 40.49% (+11.87pp)**, top10_hit_rate **53.99% → 63.08% (+9.08pp)**, paired-bootstrap top1 delta 95% CI `[0.1142, 0.1401]` (lower bound positive). Error taxonomy across the 4,903 TEST groups: 1,742 groups improved by reranking vs. 416 regressed (net **+1,326**, ~4.2:1 win:loss ratio by count). **1,618 of 4,903 TEST groups (33.0%) have zero positive candidates in their own pool** — a candidate-*generation* coverage gap that reranking, which can only reorder candidates already proposed, cannot close by construction; this is the ceiling on what reranking alone can fix, unchanged by this work. This offline gate evaluates candidate-*ranking* quality only — it is not a 4,903-target route-search benchmark, and makes no route-search claim.
  - **Runtime integration** (#106): the frozen model wired into `find_routes`'s hot loop as an ordering-only rank bonus on `template_bonus`'s existing `[0.0, 0.2]` scale (replacing it, not adding to it) — candidate set and cardinality are unchanged either way, only which node a given `step_cost` explores first. New `--reranker-model <path>`/`--reranker-freq-table <path>` CLI flags; omitting either (the default) reproduces legacy ordering byte-for-byte (verified: 99/100 targets byte-identical stdout across a 100-target gate, the one exception a wall-clock timeout-boundary flip unrelated to the code path); a missing pair or a model/table load failure warns to stderr and falls back to legacy ordering rather than failing the run; a mid-run inference failure disables the reranker for the remainder of that run and is counted (`reranker_failures`, surfaced in JSON output whenever a reranker is configured). Pure-Rust, from-scratch LightGBM text-model reader (`src/reranker.rs`, no C/C++ dependency, no third-party inference crate), proven bit-exact against Python's `lightgbm.Booster.predict()` on a real 3000-row sample. A fixed 100-target route-search gate (Conservative × shared-stock, beam-width 100, identical corpus/stock/templates/budget, reranker OFF vs. ON) confirms the offline gain converts into a real route-search improvement: `route_to_configured_stock` **16 → 20 of 100 (+4, +25% relative)**, **4 targets newly solved, 0 regressed**, 0 invalid/unparseable routes in either arm, timeout count improved 1→0. One newly-solved target, `L1541`, is notable mechanism evidence: an earlier beam-width sensitivity gate on this same sample found it solved only at `--beam-width 200` (not 100 or 300) — a non-monotonic result that had already ruled out "just raise the beam width" as an explanation. With the reranker on at the *unchanged* default beam width of 100, this target now resolves to a clean, fully-stocked 5-step route with zero validator warnings — consistent with (not proof of) the candidate-ordering/crowd-out hypothesis that beam-width alone could not confirm. This 100-target result is fixed-protocol evidence on one sample, not a re-run of the 4,903-target formal TEST set. No default beam width, timeout, stock, or ring-context policy changed; no PR #104 (open-state dominance) mechanism used; no Yomitoki dependency.
  - **CLI/Python/WASM surface**: native CLI only in this release — no Python (`find_routes(...)`) or WASM parameter exposes the reranker, and `src/reranker.rs` is excluded from the `wasm32` target entirely. The frozen model itself (`model.txt`, 707 KB) is not distributed via crates.io, PyPI, or npm — only its SHA-256, hyperparameters, and full training provenance are (`freeze_manifest.json`, shipped via crates.io); a `cargo install`/`cargo add renkin` user gets working `--reranker-model`/`--reranker-freq-table` flags and the committed frequency table, but must reproduce the model themselves via the (also-shipped) training pipeline to use them — this is not yet a batteries-included feature.

## [0.21.1] — 2026-08-09

### Fixed
- **`renkin` lib** — `[#N]`/`[#N:map]` bare atomic-number SMARTS primitives in extracted templates (e.g. `[#7:2]`, "any nitrogen, aromaticity unspecified") no longer silently fail at *apply* time, in retrosynthesis search, `renkin-forward`, or the ring-context safety guard ([#88](https://github.com/kent-tokyo/renkin/issues/88), [#89](https://github.com/kent-tokyo/renkin/pull/89)). Root cause: `chematic::rxn`'s apply-time path (`run_reactants`/`parse_reaction`/`find_reaction_matches`) parses a SMIRKS through the SMILES grammar, which has no spelling for "any element" — while `chem_env::load_rules_from_file`'s load-time validation uses the SMARTS-capable parser, which accepts `[#N]` fine, so load-time success gave no signal about apply-time success. Affected 217/500 templates (~43%) in the frozen benchmark corpus (`data/templates_extracted.smi`), across four independently-broken call sites (`apply_retro`, `renkin-forward`'s product enumeration, the ring-context guard's match-level calls, and `RingContextGuard::load`'s atom-map table construction). Fixed via a shared, cached per-application SMIRKS-variant expansion (`chem_env::application_smirks_variants`): `load_rules_from_file`'s output stays exactly 500 logical rules unchanged, and all `[#N]` handling happens only when a template is applied, with each template's combinatorial space capped at 64 variants (falls closed as `Unsupported { VariantLimitExceeded }` beyond the cap rather than silently truncating) and outcomes deduped by canonical-product signature. Figures from the optional, gitignored, locally generated 5,000-template corpus (`_5000.smi`, loaded only via explicit `--templates`, never a shipped default) are local diagnostics on one unverified local file, not auditable results. On this corpus, PR #89 alone initially left 154 templates over the 64-variant cap (`VariantLimitExceeded`); PR #91's spectator-atom grouping (below) reduces the shipped v0.21.1 result to **0 `VariantLimitExceeded` among the 4,999 loaded templates**. See PR #89 for full root-cause analysis, corpus statistics, and the regression/compatibility test list (candidate-pool exporter, ONNX scorer shape contract, ring-context sidecar resolution).
- **`renkin` lib** — the hash-atom fix above (PR #89, as merged) had its own bug: independent per-side aromaticity was applied to every shared atom-map, including pure spectators unchanged by the reaction, which could produce an internally inconsistent product (`Atom { aromatic: true }` with no incident aromatic/ring bonds) ([#90](https://github.com/kent-tokyo/renkin/issues/90), [#91](https://github.com/kent-tokyo/renkin/pull/91)). A re-audit of the prior 100-target measurement found this across all 4 arms — 3 outright invalid routes plus 2 silent regressions (a previously-valid route replaced by an invalid one), 5 distinct targets, invisible to a raw `route_found` count alone. Fixed by (1) classifying each shared atom-map as `Spectator`/`ReactionCenter`/`Unknown` and only letting confirmed `ReactionCenter` atoms take independent per-side aromaticity, and (2) a new atom-level aromaticity-integrity check on the raw, just-constructed product (before any canonicalizing round-trip could hide the defect), wired into all three of #88's call sites. A fresh 3-way 100-target re-run (pre-#89 baseline / #89-as-merged / this fix) confirms **0 invalid or unparseable routes across all 4 arms** with this fix applied. **The 16→21 (`Disabled`)/14→16 (`Conservative`) `route_found_rate` figures previously reported for PR #89 are withdrawn as official numbers** — they were measured against the buggy pre-#91 binary; see PR #91 for the corrected per-target breakdown. This fix does not claim general coverage improved. A pre-existing, unrelated beam-width crowd-out limitation remains documented and unfixed: `uspto50k_test#L1541` is not solved at `--beam-width 100` (in either policy) because the now-larger set of real per-node candidates competes for the same fixed beam budget; `--beam-width 300` recovers the identical route found before the hash-atom fix. Issue #88 stays open.

### Changed
- **`chematic` dependency** — updated `0.10.0` → **`0.11.0`** (root crate, `renkin-forward`, and the optional `chematic-rxn` perf-instrumentation dependency, kept in lockstep). Merged via three separate Dependabot PRs, each green on CI; no RENKIN source changes were required for the bump itself.

## [0.21.0] — 2026-08-05

### Added
- **Ring-context safety guard for extracted templates** ([#72](https://github.com/kent-tokyo/renkin/issues/72)): an opt-in, match-level filter gating `data/templates_extracted_*.smi` application through chematic 0.10.0's match-level API (`find_reaction_matches`/`apply_reaction_match`, [chematic#225](https://github.com/kent-tokyo/chematic/issues/225)). Extracted templates carry no ring-membership information at all (confirmed both by reading `rdchiral`'s own source and by re-running the full 40,008-reaction USPTO-50k extraction — see #72's posted comment), so a bare SMARTS match can't tell whether a given disconnection is breaking a ring open; a template whose training occurrences were overwhelmingly non-ring can still pattern-match a ring bond in an unrelated target and silently produce a structurally wrong precursor (`extracted_9`'s original failure). `scripts/generate_ring_context_metadata.py` re-derives, for each of the 500 checked-in templates' changed (deleted) mapped bonds, a `RingBondIntent` (`Ring`/`NonRing`/`Either`/`Unknown`) from the REAL product molecule of every historical source reaction, keyed by `smirks-sha256:<hex>` (the same stable `RetroRule::template_id` extracted templates already carry — not `extracted_N`, an unstable, re-extraction-order-dependent line position). Each raw SMARTS-pattern match against a real product is cross-checked against that specific historical reaction's actual formed/deleted bond (independently re-derived from the dataset's own atom-mapped reactants/product, `product_bonds - reactant_bonds`) before counting it as an observation — a template's LHS pattern can coincidentally match elsewhere in the same molecule at a site the reaction never touched, and counting every such incidental match (an earlier draft of this generator did) inflates `Either` classifications and silently permits exactly the ring-opening misapplication this guard exists to catch. Re-running the corrected generator over the full corpus dropped `Either` from 62 to 18 changed bonds (all 44 flips moved `Either → NonRing`, none towards `Ring` or `Unknown`) and left `extracted_9` (Issue #72's original template) at 231/231 non-ring observations, exactly its checked-in occurrence count. The dataset revision is pinned by default (`PINNED_DATASET_REVISION`, the exact commit the checked-in sidecar was generated from — `--resolve-latest` opts into dynamic Hub-API HEAD resolution instead, for a deliberate re-baseline); regenerating twice at the pinned revision reproduces byte-identical output. `scripts/requirements-ring-context.txt` pins the generator's own (non-runtime) Python dependencies. New `renkin` CLI flag values: `--ring-context-policy <disabled|audit-only|conservative|ring-only|element-only>` / `--ring-context-sidecar <path>`. `Disabled` (the default) is completely untouched — `SearchConfig::ring_context` defaults to `RingContextConfig::Disabled`, delegating straight to the pre-existing `apply_retro`; non-`Disabled` policies always carry a loaded guard (`RingContextConfig::Guarded { guard, policy }`) — there is no representable "enforce without a guard" state, unlike an earlier draft of this API that paired a policy enum with an `Option<Guard>` and silently fell back to legacy behavior when the guard was absent. `policy` is two independent axes (`ExtractedTemplateSafetyPolicy { ring_context, element_accounting }`, each `AuditOnly` or `Enforce`): `audit-only` sets both to `AuditOnly` (classifies everything, always returns the legacy output verbatim — byte-identical to `Disabled` by construction); `conservative` sets both to `Enforce`; `ring-only`/`element-only` enforce one axis while leaving the other diagnostic-only, isolating each gate's individual contribution for measurement. Diagnostics are exposed via `--verbose`'s existing stderr path (a new `ring_context_diagnostics` JSON line), not the stdout route schema, to avoid any risk to existing JSON consumers. `RingContextGuard::load` hard-fails (never silently degrades) on: a `template_file_sha256` mismatch, incomplete or extra sidecar template coverage against the loaded `.smi` file, a sidecar entry keyed under the wrong `template_id_for_smirks`, a duplicate or self-loop changed bond, a declared `intent` that doesn't match what its own observation counts recompute to, or a changed bond that doesn't independently re-derive as LHS-minus-RHS from its own SMIRKS. The guard's effective coverage is bounded by the same pre-existing `chematic::rxn::parse_reaction` gap `hints` already documents above (500/500 vs. 283/500): 217/500 checked-in templates already fail to parse via the concrete-application path on unmodified `master` (an unrelated, pre-existing limitation, not introduced here) and so never reach match classification either way. 40+ new tests across `src/ring_context.rs` and `scripts/tests/test_generate_ring_context_metadata.py`, anchored by an end-to-end regression using the real `extracted_9` template against a real isoindolinone (the same defect class as #72's original `L984` failure — a lactam ring N–C(=O) bond `extracted_9`'s training data never saw as a ring bond): `Conservative` correctly rejects the match the legacy path still misapplies. See `docs/design/ring-context-guard-100-target-gate.md` for the 100-target six-arm measurement (`Disabled`/`AuditOnly`/`Conservative`/`RingOnly`/`ElementOnly`, plus a same-process `Conservative` determinism repeat) and a shared-stock (393-compound `data/comparison/shared_stock/shared_stock.smi`) confirmatory 3-arm rerun reproducing the identical target-level result.
- **`renkin-forward` CLI** — `renkin-forward benchmark --corpus <path.jsonl> --output-rows <path.jsonl> [--output-report <path.json>] [--template-source embedded|file|train-extracted] [--templates <path>] [--strict]`: standalone, deterministic forward-prediction benchmark harness measuring proposal coverage and ranking quality *separately* — the frozen protocol and harness (Phase 0 + Phase 1) of [#61](https://github.com/kent-tokyo/renkin/issues/61). Corpus is a user-supplied JSONL file (never bundled, like the existing ORD evidence-import corpus); leakage-safe train/val/test splitting is `SHA-256(group_key) mod 100` at the same 70/85 cutoffs as `scripts/train_reranker.py`'s reranker split, grouped by canonical reactant multiset (or an explicit corpus-supplied `group_key`, resolved across all duplicate occurrences of a reaction, never just the first-encountered one) — never by accepted products, so an ambiguous multi-outcome reaction never splits across train and test. Reaction identity and group-key hashing clear reaction atom-map numbers structurally (via `MoleculeBuilder`, not a text strip) before hashing, so two rows encoding the same reaction with different atom-map spelling dedupe and split identically; a conflicting explicit `group_key` or a `reaction_id` reused for genuinely different chemistry rejects the whole reaction rather than guessing. `--template-source file` uses *only* the given rule file, never merged with embedded defaults; `train-extracted` is a recognized-but-hard-rejected mode until a `--template-manifest` can verify the train-only split boundary (loading it exactly like `file` today would be an unverifiable label, not a guarantee). One output row per reaction with full provenance (including a `rules_content_sha256`/`cargo_lock_sha256`/`config_sha256`/`reproducibility_sha256` reproducibility bundle, populated for every `template_source`), min/max/mixed accepted-product arity, best-correct-rank, top-1/5/10 hit, and both a stereochemistry-aware hit and a tri-state (`hit`/`no_hit`/`unsupported`) stereochemistry-ignored outcome — computed via a structural chirality/bond-direction clear, never a text strip. Four orthogonal per-row status fields (`input_status`/`proposal_status`/`ranking_status`/`stereo_status`) decompose the legacy coarse `failure_reason` into independently-meaningful dimensions (the legacy field is now *derived* from them, so the two can never disagree, and a constructor-level check rejects any row whose statuses contradict each other or `best_correct_rank`). `ndcg_at_10` is genuine multi-positive binary-relevance NDCG (every candidate matching ANY accepted outcome counts, ideal DCG divides by the true accepted-outcome count); aggregate metrics report conditional and end-to-end top-1/5/10/MRR/NDCG@10/mean-best-rank *separately, never conflated*, broken down by reaction class, reactant count, accepted-product arity, stereochemistry presence, template source, candidate-pool-size bucket, failure reason, and all four orthogonal statuses; a top-level `diagnostics` block gives report-wide warning/error/rejection totals transcribed from already-computed sources, never re-derived. `--strict` promotes every counted-and-continued data-quality issue (malformed JSON, wrong schema version, unparseable SMILES, empty reactants/products, conflicting group key/reaction_id, a per-row prediction failure, a candidate-cap-obscured miss, or incomplete reproducibility provenance) to a whole-run hard error, for a formal/reportable run — a legitimate proposal/ranking/stereo miss never triggers it. Deterministic and byte-identical across repeated runs except each row's `elapsed_ms` and the report's `latency_ms` percentiles. Ships with a small hand-authored synthetic fixture corpus exercising every failure-reason category — not a real benchmark corpus and not an accuracy claim; Phase 2 onward (proposal-coverage improvements, a forward-specific reranker, the acceptance gate, any generative-model decision) is explicitly out of scope for this PR. See the [Forward-Prediction Benchmark guide](docs/guides/forward-benchmark.md).
- **`renkin-forward` CLI** — `renkin-forward enumerate --reactant <SMILES> [--partners <path>] [--templates <path>] [--max-results N] [--max-partners-per-template N] [--max-combinations N]`: bounded, template-guided forward enumeration foundation for a single known reactant, distinct from `predict` (which requires the caller to supply every reactant). Unary templates apply directly; binary (two-reactant) templates try the known reactant in each compatible LHS slot and search an explicit `--partners` SMILES library for the other slot — never an implicit or embedded corpus. Templates requiring two or more missing partners are always counted and reported as unsupported (`templates_unsupported_arity`), never silently skipped. A known-reactant slot whose atom-map numbers share no overlap with any product (a structural spectator) is skipped before ever calling `run_reactants`. Output is a new, separately-versioned `ForwardEnumerationReport` (`FORWARD_ENUMERATION_REPORT_SCHEMA_VERSION`) with full per-candidate provenance (template, slot, partner row/label), deterministic ranking (`proposal_score` is a ranking signal only, never a probability), and structured stats/warnings/truncation reporting; `ForwardPredictionReport`/`predict`/`validate` are unchanged ([#64](https://github.com/kent-tokyo/renkin/issues/64), follow-up to [#57](https://github.com/kent-tokyo/renkin/issues/57)). Phase 1 foundation only: no partner-side pre-filter (every attempted combination calls `run_reactants` directly, bounded by `--max-partners-per-template`/`--max-combinations`), no large-library benchmark. Malformed `--partners` lines are never a hard error by themselves; up to 20 per-line diagnostics (row index, offending token, parser message) are returned in `partner_load_warnings`, with `stats.partner_records_skipped_malformed`/`partner_diagnostics_truncated` always reporting the true total even once that cap is hit. See the [Forward Enumeration guide](docs/guides/forward-enumeration.md).
- **`renkin-forward` CLI** — `renkin-forward hints --reactants <SMILES>... [--templates <path>] [--max-hints N] [--max-matches-per-slot N] [--max-assignments-per-template N]`: partner-free retrieval hints, Phase 2 of [#64](https://github.com/kent-tokyo/renkin/issues/64) — an information-assisted-retrieval mode for patent/database search, distinct from both `predict` (concrete products, all reactants known) and `enumerate` (concrete products, one missing partner filled from an explicit library). `hints` never invents a partner molecule and never predicts a concrete product: for every compatible template it reports which slot(s) the known reactant(s) statically match (via `chematic::smarts::parse_smarts` + `find_matches_with_config`, never `run_reactants`), the exact SMARTS query for every still-missing partner slot plus a best-effort conservative feature summary (with an explicit `summary_complete` flag for content this walker can't safely flatten — e.g. an `OR` whose branches disagree, like `[c,C]` aromatic-vs-aliphatic, or a missing-partner query spanning more than one atom/bond, since a flat field summary cannot represent that topology), the bond-forming/breaking/order-changing delta derived purely from atom-map comparison (with a `"directional_unspecified"` fail-closed value for an `up`/`down` bond whose orientation can't be trusted after atom-map sorting), and a product *query pattern* (`product_query_smarts`, never a concrete SMILES). Templates converging on the same retrieval signature (slot roles, missing-partner patterns, bond delta, product patterns) merge into one hint with every contributing template retained, unioning `search_terms` across all sources and marking `reaction_family` as `"ambiguous_across_sources"`/`"mixed"` (rather than keeping whichever source was processed first) when merged sources disagree on a rule_name-derived label. `hints` accepts a strict superset of the SMARTS syntax `predict`/`enumerate` can run concretely (verified against the real extracted-template corpus: 500/500 vs. 283/500). Output is a new, separately-versioned `ForwardRetrievalHintReport` (`FORWARD_RETRIEVAL_HINT_REPORT_SCHEMA_VERSION`); `ForwardPredictionReport`/`ForwardEnumerationReport`/`predict`/`enumerate` are unchanged. See the [Forward Retrieval Hints guide](docs/guides/forward-retrieval-hints.md).
- **Open-source retrosynthesis comparison harness** (foundation, [#66](https://github.com/kent-tokyo/renkin/issues/66)): a reproducible, fair-condition comparison between RENKIN and AiZynthFinder, distinct from the existing (explicitly non-matched) planner comparison table. Adds a versioned `PlannerComparisonRow` JSONL schema with a closed `tool` enum (`renkin`/`aizynthfinder` only — no commercial platform can be constructed here, enforced by three separate tests), a tool-agnostic common route DAG representation with a normalized route hash that is identical across tools for the same proposed disconnection, common post-hoc validation (structural parseability, stock-leaf matching, a directional per-element `target_element_accounting_status` check — NOT exact mass conservation — a closed structural-warning taxonomy) applied identically to both tools' output, a deterministic domain-separated target-sampling algorithm producing nested 100/500/4,903 subsets from `data/uspto50k_test.smi` (4,903 after canonical-SMILES dedup — kept explicitly distinct from the historical 4,907-row RENKIN-only corpus), adapters wrapping the existing unmodified `renkin` CLI and `aizynthcli` (via a new `docker/aizynthfinder.Dockerfile`, linux/arm64, no upstream source modification), a shared-stock construction path (`scripts/compare_shared_stock.py`: RENKIN's building-block list parsed directly with RDKit, InChIKeys written straight to an AiZynthFinder-format HDF5 — bypassing `smiles2stock`'s lossy conversion pipeline entirely, for a guaranteed zero-diff identity between both tools' stocks), and paired-statistics infrastructure (bootstrap CI, exact McNemar test) for future larger-sample rounds. Commercial platforms (SciFinder, Reaxys, etc.) are explicitly out of scope; ASKCOS is assessed feasibility-only this round and classified `reproducible_with_manual_setup` (see [ASKCOS feasibility](docs/comparison/askcos-feasibility-issue-66.md)) — no ASKCOS adapter exists. This round covers foundation + a 100-target feasibility measurement (including a per-target audit of every RENKIN-solved route and a stratified verification of AiZynthFinder's step-extraction — see `data/comparison/results_100/per_target_audit.md`); AiZynthFinder repeat-run variance was subsequently characterized (`data/comparison/results_100_repeatability/repeatability_report.md`) and the formal 500-target comparison has since been run — see the entry below. The 4,903-target full-corpus comparison remains not started. See the [comparison guide](docs/guides/open-source-retrosynthesis-comparison.md).
- **500-target RENKIN vs AiZynthFinder comparison** ([#66](https://github.com/kent-tokyo/renkin/issues/66)): the formal 500-target round of the harness above, run at the pinned commit `e479b27` (tag `issue66-500-base-e479b27`, post-[#83](https://github.com/kent-tokyo/renkin/pull/83)). Six independently-resumable arms (RENKIN Conservative/Disabled × shared_stock/native, AiZynthFinder × shared_stock/native; `--ring-context-policy conservative` is RENKIN's official configuration for the headline comparison — Disabled is an ablation-only arm, not a headline arm), each integrity-verified (`scripts/compare_verify_arm.py`: exact 500/500 coverage, 0 schema/duplicate/missing-target problems, `route_found=true` ⇒ hash present, binary/commit/Docker-image/input-file hashes unchanged for the full arm duration) and captured with a run manifest (`scripts/compare_manifest.py`). Under this fixed 500-target sample, the shared 393-compound stock, and each tool's configured policy and search budget, RENKIN Conservative's `route_to_shared_stock` outcome was 9.8 percentage points higher than AiZynthFinder's (73/500 vs 24/500, 95% CI [7.0, 12.8], exact McNemar p≈1.9e-11) — a statistically significant paired difference under this protocol, not a general claim about search-algorithm superiority (shared_stock does not isolate search-engine quality in full; see the comparison guide's scoped interpretation). The native-mode arm (each tool's own stock) shows the opposite direction (RENKIN 73/500 vs AiZynthFinder 316/500, −48.6pt, 95% CI [−53.0, −44.2], p≈5.7e-69); this reflects the full set of unmatched native-mode conditions, of which the ~402-vs-17.4M-compound stock gap is one contributor, not a proven sole cause. A Conservative-vs-Disabled ring-context-guard ablation ([#72](https://github.com/kent-tokyo/renkin/issues/72)/[#242](https://github.com/kent-tokyo/renkin/pull/242)) found no statistically significant difference at this sample size (−0.8pt, 95% CI [−1.6, −0.2], p=0.125, n=4 discordant pairs — with only 4 discordant pairs the bootstrap CI is descriptive and the exact McNemar test is the primary inferential result here). No cross-tool latency-superiority claim is made — all wall-clock figures are single-machine, sequential-run observations. Full results, per-target audit, and reproduction commands: `data/comparison/results_500/aggregate_report.md`.

### Fixed
- **`renkin` lib** — `ReactionStep::atom_economy` (MW(target) / Σ MW(precursors) × 100) is no longer silently clamped to 100.0 when the raw ratio exceeds it ([#79](https://github.com/kent-tokyo/renkin/issues/79)): a route whose *represented* precursor set (only the precursors a template names, not every reactant/reagent the real reaction would use) supplies less mass than the target needs previously reported an atom economy indistinguishable from a genuinely perfect route, since both clamped to `100.0`. A new `atom_economy_status` field (`normal` / `above_expected_range` / `not_evaluable`, always serialized) and `atom_economy_raw_percent` (the unclamped ratio, populated whenever both molecular weights are computable) are added to every step; `atom_economy` itself is now `None` — never a fabricated substitute — whenever `atom_economy_status` isn't `normal`. The denominator is all-or-nothing: a single unparseable precursor makes the whole ratio `not_evaluable` rather than silently shrinking the denominator over just the parseable ones and inflating the result; a non-finite (NaN/±Infinity) ratio is likewise always `not_evaluable` and never serialized. **`above_expected_range` is deliberately not proof of target-atom loss on its own**: an omitted reactant or reagent (a leaving-group source, a catalyst, a deprotection's H2) can contribute mass that is absent from the represented precursor set and push this MW ratio over 100% for a perfectly valid route. Heavy-element accounting may still report `Accounted` when the omitted contribution is hydrogen-only (element accounting is heavy-element-only by design — hydrogen doesn't count against a target either way) — confirmed with a real fixture pair sharing the identical `(atom_economy_status, ...)` value but resolving oppositely under the independent directional element-accounting check (`synthesizability::element_accounting`), which is what can actually tell an intentional omission apart from genuine atom loss. `renkin-forward`'s human-readable route explanation now flags an `above_expected_range` step with a neutral message listing omitted reactants/reagents, an incomplete template outcome, and target-atom loss as possible causes, and points at the element-accounting diagnostic — it never asserts loss as a standalone claim. The post-hoc `--format pareto`/MCP Pareto atom-economy objective is also corrected: it previously averaged only the `Normal`-status steps via `filter_map`, silently hiding a route with one genuinely bad step behind a plausible-looking mean; a route's atom-economy objective is now `None` (not evaluable) as soon as any step isn't `Normal`. In Pareto comparisons, an evaluable value always beats a non-evaluable one regardless of min/max direction, two non-evaluable routes tie, and a route is never labeled `best_atom_economy` when its own value isn't evaluable (even alone on the front) — never converted to 0 or ±infinity. This route-selection/labeling change is deliberate; search-time exploration itself is unaffected, since `atom_economy` was already excluded from search-time ranking before this change and remains so. Verified byte-identical route search/selection/JSON route hash against `origin/master` for a real target aside from the new/changed atom-economy fields.
- **`sha2` dependency** — updated `0.10.9` → **`0.11.0`** ([Dependabot](https://github.com/kent-tokyo/renkin/pull/76)): the new `digest`/`sha2` output type (`hybrid_array::Array<u8, N>`, replacing `generic_array::GenericArray<u8, N>`) no longer implements `LowerHex`, so every `format!("sha256:{:x}", hasher.finalize())`-style call site across the crate (`src/chem_env.rs`, `src/candidate.rs`, `src/pool_export.rs`, `src/synthesizability/{signals,provenance}.rs`, `crates/renkin-forward/src/{lib,hints}.rs`, both perf-gate examples) failed to compile against the bumped version. Added a single shared `renkin::sha256_hex(digest: impl AsRef<[u8]>) -> String` (byte-for-byte identical hex output to the old `{:x}` formatting) and switched every site to call it instead of hand-rolling the encoding at each location. No hash *values* changed — this is purely a formatting-API fix, not a hashing-policy change.
- **`renkin` lib** — `ChemEnv::is_building_block`/`is_bb` (`src/chem_env.rs`, `src/search.rs`) no longer accept a stock hit via VF2 subgraph-isomorphism matching ([#71](https://github.com/kent-tokyo/renkin/issues/71)): stock membership is now an exact-identity check only — every stock entry and every query molecule is standardized (explicit H removed; tautomers, charge, and stereo left exactly as written — the same `STANDARDIZE_OPTS` policy already used for search-generated precursors) and compared by canonical SMILES, never by partial/subgraph match. The VF2 fallback previously accepted a molecule as a stock hit whenever a full-coverage subgraph match existed against a `parse_smarts`-converted stock entry — a strictly weaker condition than genuine molecular identity — so RENKIN could report a route as solved with a leaf that isn't actually present in the configured stock (found via an independent per-target audit for [#66](https://github.com/kent-tokyo/renkin/issues/66): 1,4-pentadiene, glyoxylic acid, and phenylacetaldehyde were each accepted as stock hits despite not appearing in `data/building_blocks.smi` under any notation). A full sweep of every one-step retro-fragment across the real 4,903-target corpus against the real 402-compound default stock confirms the scope: 156 false-positive stock hits eliminated, 299 genuine stock hits unaffected, 0 new false negatives introduced (`chem_env::tests::issue_71_before_after_stock_identity_diff`, `#[ignore]`d one-off diagnostic). Re-measured on the same 100-target `shared_stock` sample from #70: `route_to_configured_stock_rate` decreased (0.18 → 0.16), tracking `route_found_rate`'s own decrease (0.21 → 0.16) since the same false stock match previously let the search terminate there too, not just the post-hoc validator. The number that matters is the *gap* between the two rates: previously 3 of 21 found routes had a leaf not actually in stock; that gap is now exactly zero (16/16) — every route RENKIN reports as found now genuinely terminates in the configured stock.
- **`chematic` dependency** — updated `0.8.0` → **`0.8.1`** ([chematic#205](https://github.com/kent-tokyo/chematic/issues/205), [chematic#206](https://github.com/kent-tokyo/chematic/pull/206)): `canonical_smiles()` previously read a molecule's raw, stored explicit hydrogen count when deciding whether an atom needed bracket notation, instead of the crate's own construction-path-independent inference — so a reaction-derived molecule and a directly-parsed molecule of the same compound (e.g. `Clc1ccccc1` vs the same chlorobenzene produced by a template) could serialize to two different canonical strings, and would therefore fail to merge into the same `enumerate`/`predict` candidate. `0.8.1` unifies this, so `canonical_smiles()` is now genuinely construction-path invariant. One `renkin-forward` test had a golden string pinned to the old, divergent output; it's now updated to assert direct-parse equality, and four new regression tests cover partner rows spelled via different construction paths, unary-vs-binary template paths converging on one candidate, byte-identical repeated reports, and construction-path-independent no-op rejection — all four fail against `0.8.0` and pass against `0.8.1`.

### Changed
- **`chematic` dependency** — updated `0.9.0` → **`0.10.0`** (`Cargo.toml`, `crates/renkin-forward/Cargo.toml`). Upstream 0.10.0 adds `find_reaction_matches`/`apply_reaction_match` to `chematic-rxn` ([chematic#225](https://github.com/kent-tokyo/chematic/issues/225), filed against this project's own drafted design — see [Issue #72](https://github.com/kent-tokyo/renkin/issues/72)'s recommended fix path), with `run_reactants`/`run_reactants_strict` reimplemented in terms of the new match-level API in a behavior/performance-preserving way; fixes the MRV reader (`chematic-mol`) to perceive 2D wedge/hash and E/Z stereo (chematic#202) — inapplicable here, confirmed via `grep -rn "mrv\|Mrv\|MRV"` across `src`/`crates` returning zero hits, so RENKIN never parses MRV files and this migration note (cached MRV-derived canonical forms could diverge) is inert; and fixes `chematic-smiles`'s shared E/Z carrier-bond joint-component solver (chematic#149, 10/18 previously-non-invariant fixtures now fully permutation-invariant, 8 remain a documented ring-constrained residual, exactly 6 changed `canonical_smiles()` lines across a 5,000-molecule reference corpus per upstream's own migration note, all within the 18 pinned fixtures). No CIP/ECFP4/RDKit-benchmark changes upstream. Verified no behavioral change on RENKIN's side: `cargo fmt`/`clippy -D warnings` clean; `cargo test --workspace` (329 lib tests) unchanged; `cargo test --workspace --all-features` hits the same pre-existing PyO3/maturin macOS linker failure confirmed present on unmodified pre-bump master too (not a chematic-caused regression); a full before/after 100-target re-run (both native and shared-stock arms) shows the **native arm byte-identical on every field for all 100 targets** (zero diffs) and the shared-stock arm identical except two boundary-case flips between `timeout` and `completed` (`uspto50k_test#L1446`, `uspto50k_test#L4422` — the same shared, non-dedicated hardware timing noise already disclosed in `data/comparison/results_100_repeatability/repeatability_report.md`, where `L4422` is the exact target already flagged there as run-to-run boundary-timeout variant; net zero effect on every aggregate rate — `route_found_rate`, `route_to_configured_stock_rate`, `target_elements_accounted_route_rate`, `timeout_rate` all identical before/after in both arms); `renkin-forward enumerate`/`hints` against the full extracted-500 template corpus report byte-identical full JSON output (not just `.stats`) before vs after.

## [0.20.0] — 2026-07-29

### Added
- **`renkin` CLI** — `renkin evidence match --input <reactions.jsonl> [--templates <file.smi>] --output <matches.jsonl>`: deterministic, exact-set batch matching of external reaction records against RENKIN's stable `template_id`s, reusing the same canonicalization and single-step retro application as route search / `evidence::match_example`. No fuzzy or similarity matching; a malformed SMILES yields `invalid_input` for that record only, a malformed JSONL line is a hard error with its line number, and `matching_template_ids` are always sorted ([#41](https://github.com/kent-tokyo/renkin/issues/41) phase 3A)
- **`renkin` CLI** — `renkin evidence validate-sidecar --metadata <sidecar.json>`: revalidates a metadata sidecar via RENKIN's own loader, exiting non-zero on failure (used by `scripts/ord_evidence_audit.py` to guarantee an invalid sidecar is never reported as a successful conversion)
- **`scripts/ord_evidence_audit.py`** — offline, network-free converter/auditor from a locally-downloaded [ORD](https://github.com/open-reaction-database/ord-data) corpus to a `schema_version: 2` evidence sidecar, plus an audit report and a reproducibility manifest (input hashes, RENKIN version/commit, dependency versions, exact CLI invocation). Every record is independently matched via `renkin evidence match` and only accepted on a **unique** template match, a single unambiguous yield candidate (or none), and provenance; anything else is excluded and counted under a named reason in the audit report rather than guessed at. Two runs on the same input produce byte-identical sidecar/report output. Dependencies pinned separately in `scripts/requirements-ord-evidence.txt` (`ord-schema`, Apache-2.0) — never added to the RENKIN runtime. See `scripts/README_ord_evidence.md` and [Reaction Evidence guide](docs/guides/reaction-evidence.md#importing-from-ord-open-reaction-database)
- **`examples/apply_retro_perf_gate.rs`** — reproducible `apply_retro`/`run_reactants` performance-regression gate: runs a fixed, SHA-256-pinned target/template/stock corpus and reports per-target elapsed time, `apply_retro` call count, `run_reactants`-level counters (with `--features perf-instrumentation`), route outcome, and aggregate p50/p90/p95/max, plus full run provenance (chematic pin, release/thread/OS info, stock compound count, embedded-fallback status)
- **`renkin` lib** — `chem_env::apply_retro_call_count()`/`reset_apply_retro_call_count()`: available under the optional `perf-instrumentation` feature for regression measurement; the default production path has no counter or atomic-increment overhead

### Fixed
- **`renkin` lib** — resolves the `apply_retro`/`run_reactants` performance regression identified between chematic 0.4.25 and 0.4.30 (root-caused to a redundant `canonical_smiles()` rewrite plus unbounded combinatorial canonicalization cost on symmetric molecules, see `artifacts/perf_root_cause/`): `chematic` is now a registry dependency on **`0.8.0`** (previously a git dependency pinned to commit `97c87e3`, which only fixed the redundant-write half of the regression). `0.8.0` includes chematic's own automorphism-orbit-pruned canonicalization ([chematic#193](https://github.com/kent-tokyo/chematic/pull/193), commit `3e45f55`, confirmed an ancestor of the `v0.8.0` tag), which fixes the combinatorial half the narrow pin explicitly left open. On a same-session, sequential 30-target gate against current `origin/master` (see `artifacts/perf_root_cause/fix_summary_0.8.md`): total elapsed 34.7% faster, p50/p90/p95 18–34% faster, and the single worst-case target — 12% *slower* under the narrow `97c87e3` pin — is now **42.2% faster**, confirmed non-noise via 3 independent isolated repeats per version with non-overlapping timing ranges. `apply_retro_calls` identical across every arm and repeat (zero correctness/search-behavior change). One real, upstream-confirmed canonical-SMILES behavior change was found and audited: chematic `0.6.0` silently collapsed two structurally distinct dative-bonded molecules (`N->[Fe]` vs `N<-[Fe]`) to the same canonical string; `0.8.0` correctly distinguishes them (chematic#196). Zero impact on RENKIN — dative bonds never appear in `data/building_blocks.smi`, `data/templates_extracted_5000.smi`, or this repo's own source. The formal 4,907-target Step 0 remeasurement remains not run.

### Notes
- Yield basis imported from ORD is only ever `"conversion"` (ORD's own `outcome.conversion` field) or `"unknown"` — ORD's `YIELD` measurement type doesn't itself distinguish an isolated-weight yield from a calibrated-assay yield, so that distinction is never guessed from `uses_internal_standard`/`uses_authentic_standard`
- `rule:cn_aliphatic_cleavage` / `rule:michael_retro` / `rule:co_aliphatic_cleavage` matches are counted in the audit report but excluded from the sidecar in this phase (generic single-bond-break rules; a unique exact-precursor match alone isn't yet trusted as sufficient evidence for them)
- This is Phase 3A of [#41](https://github.com/kent-tokyo/renkin/issues/41): the import pipeline only. Automatic side-reaction prediction and yield prediction remain unimplemented; no real ORD corpus is bundled with RENKIN (only a hand-authored test fixture) — a real starter evidence pack is expected as a separate follow-up PR

## [0.19.0] — 2026-07-29

### Added
- **`renkin-forward` CLI** — `--report` flag on `predict` emits a full, versioned `ForwardPredictionReport` (`FORWARD_REPORT_SCHEMA_VERSION = 1`) with canonicalized reactants, merged candidates (full per-template source provenance retained, deterministic ranking), and structured stats/warnings; `--help`/`--version` for the binary and both subcommands; unknown options, missing option values, invalid `--max-results`, and `--max-results 0` are now hard errors instead of being silently ignored or defaulted ([#57](https://github.com/kent-tokyo/renkin/issues/57))
- **`renkin-forward` lib** — `predict_products_detailed()`/`ForwardPredictConfig` alongside the existing `predict_products()` (kept as a backward-compatible thin wrapper, not deprecated): each independent `run_reactants` outcome is now kept as its own candidate instead of being flattened together with a template's other outcomes, product validation replaces a string heuristic with real canonicalization + round-trip re-parsing, no-op transformations (product multiset == reactant multiset) are rejected, and non-finite template weights are excluded rather than silently treated as equal
- **`renkin-forward` lib** — `load_templates_strict()`: an explicitly-supplied `--templates` file that's missing, unreadable, or contains zero valid templates is now a hard error, not a silently-empty template corpus
- **`renkin-forward` lib** — candidate IDs use an explicit length-prefixed, domain-separated SHA-256 framing (`renkin-forward-candidate-v1`) instead of a plain `.join(".")`, which could collide when a canonical SMILES itself contains a `.` (e.g. a disconnected salt/ion pair) — `["C.C","N"]` and `["C","C.N"]` now hash differently on both the reactant and product side; a `candidate_id` collision between genuinely different product multisets trips a `debug_assert!` in debug/test builds instead of silently corrupting the merge
- **`renkin-forward` lib** — `legacy_predictions_from_report()`: generates the full candidate set internally and truncates the flat, per-source-expanded record list only at the end, so `predict_products()`'s `result.len() <= max_results` now holds regardless of how many sources/candidates converge (previously candidates were capped *before* per-source expansion, which could yield more or fewer than `max_results`)
- **`renkin-forward` CLI** — `predict` without `--report` now also surfaces template-application warnings on stderr (previously only `--report` mode did, since `predict_products()`'s return type can't carry warnings — its doc comment now says to use `predict_products_detailed()` for warning visibility)
- **`renkin-forward` CLI** — `predict`/`validate` each reject the other subcommand's options as hard errors (e.g. `predict --route-json`, `validate --reactants`, `validate --report`) instead of silently accepting them
- **`renkin-forward` CLI** — `validate --route-json` step parsing is strict: a step that isn't a JSON object, or has a missing/wrong-type/empty `target` or `precursors` field (including a non-string or empty precursor, or an empty `precursors` array), is a hard error naming the step index and field — previously malformed values were silently coerced away via `filter_map`/`unwrap_or_default`
- **docs** — new [Forward Reaction Prediction guide](docs/guides/forward-prediction.md) documenting standalone `predict`, the detailed report schema, template inversion, ranking/merge semantics, error handling, limitations, and the Rust API; `crates/renkin-forward/README.md` added
- **`renkin` lib** — `candidate` module: `propose_one_step()` extracts deterministic one-step retrosynthetic candidate proposal (rule selection via `ProposalMode::Exhaustive`/`BondIndexed`/`ScorerConditioned`, canonical-precursor-set merging with full per-application source provenance retained) as a standalone API, independent of `find_routes`; candidate feature schema v1 (`FEATURE_SCHEMA_VERSION`, `FEATURE_NAMES_V1`, `extract_features()`) computes structural, chemistry-integrity, and reaction-center-template features (always attempted) plus stock-availability and template-frequency features (explicitly `missing` unless leakage-safe inputs are supplied) — inspired by Pappala et al. (2026), "RETROSPECT" (arXiv:2606.07181; see `CITATION.cff`), independently implemented, no upstream source copied
- **`renkin` lib** — `pool_export` module: JSONL candidate-pool exporter (`candidate_rows_for_pool()`, `write_jsonl()`, byte-identical across repeated runs) with a sidecar `PoolManifest` (`build_manifest()`) recording feature schema version, `ProposalMode` summary, an order-independent SHA-256 rules-content hash, and stock identity/count, so an exported pool can't be silently trained on under one assumption and evaluated under another
- **`scripts/train_reranker.py`** — standalone (not in `pyproject.toml`) LambdaMART (`LGBMRanker`, `objective="lambdarank"`) training/evaluation script: leakage-safe deterministic target-level train/val/test splitting by SHA-256 hash bucket (never by candidate), coverage (`targets_with_zero_positive_in_pool`) reported separately from ranking quality (`top1_hit_rate`, `mean_reciprocal_rank`), `--self-test` exercises all deterministic logic without needing real data or `lightgbm` installed. Not yet run against any real corpus — see [Candidate Pools and Reranker Training guide](docs/guides/reranker-candidate-pools.md) for current scope and what's not done yet (real-scale pool generation, an actual training run, an offline-gate decision, runtime integration)
- **docs** — new [Candidate Pools and Reranker Training guide](docs/guides/reranker-candidate-pools.md) documenting `propose_one_step`, `ProposalMode`, the feature schema, JSONL/manifest export, and `train_reranker.py` usage
- **`scripts/train_reranker.py`** — full leakage-safe evaluation tooling, all scored through one shared `score_fn(rows) -> list[float]` interface so no arm gets a different tie-break or metric definition than any other: conditional (denominator = groups with a positive candidate in-pool) and end-to-end (denominator = every labeled group; a coverage miss scores 0, never excluded) `top1_hit_rate`/`top10_hit_rate`/`mean_reciprocal_rank`/`mean_ndcg10`/`mean_best_positive_rank`; seven deterministic baseline arms needing no `lightgbm` (`original_rank`, `upstream_score`, `template_frequency`, `upstream_plus_frequency` via Borda-style rank fusion, `structural`, `reaction_center`, `availability`), a train-frozen `fit_template_frequency()` (counts template proposals across train-split rows only, regardless of label, so it can't leak label information), and a finite `_MISSING_SENTINEL` (never NaN/Inf) so a row missing an arm's relevant feature ranks deterministically last; pinned `LIGHTGBM_HYPERPARAMETERS`/`EARLY_STOPPING_ROUNDS` (`objective="lambdarank"`, fixed seed/threads, `deterministic=True`) instead of library defaults; a paired bootstrap (`paired_bootstrap`, `--bootstrap-resamples`/`--bootstrap-seed`) clustered at `target_id` (never `group_id` alone, matching the train/val/test split's own leakage-safe grouping) and a machine-judged offline gate (`--gate-baseline-arm`/`--gate-treatment-arm`/`--gate-split`/`--gate-out`) requiring identical group coverage between arms, top-1 delta ≥ +1.0pp, MRR delta ≥ +0.01, top-10 regression capped at 0.2pp, and the top-1 delta's 95% CI lower bound > 0 before PASSing
- **`scripts/tests/`** — new `unittest`-based test suite (`__init__.py` + `test_reranker_schema.py`, `test_reranker_labels.py`, `test_reranker_metrics.py`, `test_reranker_baselines.py`, `test_reranker_bootstrap.py`, `test_reranker_training.py`, 105 tests) carrying the detailed regression coverage `--self-test` no longer does (see below); `lightgbm`-dependent cases are isolated into their own `@unittest.skipUnless(LIGHTGBM_AVAILABLE, ...)`-gated classes asserting training code-path/artifact-field correctness only, never a model-quality claim. Run with `python3 -m unittest discover -s scripts/tests -p "test_*.py"`; wired into CI as the new `reranker-tests` job in `.github/workflows/ci.yml` alongside `--self-test`

### Fixed
- **`renkin-forward`** — `validate_route()`'s `verified` is now computed over the full, untruncated candidate set instead of an arbitrary `--max-results`-capped list, so a real match can no longer be hidden by the display cap. **Behavior change:** this is a wider match set than the old top-5-limited behavior, so a step that previously read `verified: false` purely because the match fell outside the old cap may now read `verified: true`.
- **`renkin-forward` lib** — `chematic::rxn::run_reactants` binds reactant slots to SMIRKS template components *positionally*, so the same reactants supplied in a different order could find a completely different (or empty) set of outcomes. `predict_products_detailed()` now tries every distinct ordering up to 3 reactants and pools the results — outcomes found this way still collapse into the same candidate, since candidate identity is keyed on the *sorted* canonical reactants regardless of which ordering produced them; beyond 3 reactants, only the caller's order is tried and a `reactant_permutations_capped` warning is emitted rather than silently reducing coverage. This also fixes `validate_route()`/CLI `validate`: `verified` no longer depends on the order a route happens to list a step's precursors in.
- **`renkin-forward` lib** — `validate_route()` now calls `predict_products_detailed()` exactly once per step (previously once for `verified`, again via `predict_products()` for `top_predictions` — two full template-application passes per step); the CLI `validate` subcommand likewise now derives both `verified` and `top_predictions` from a single per-step report instead of calling the prediction engine twice
- **`renkin-forward` lib** — an empty reactant list is now a hard error inside `predict_products_detailed()` itself (a library invariant), not only enforced by the CLI
- **`renkin-forward` lib** — when the same `(template_id, rule_name)` reaches a candidate more than once with a different weight/source_rank (e.g. a caller-supplied `rules` slice with near-duplicate entries), the two are now merged deterministically (max weight, min source_rank) instead of silently keeping whichever the loop visited first
- **`renkin-forward` lib** — trying multiple reactant orderings (above) means a symmetric template can raise the exact same diagnostic from more than one ordering; `warnings` is now deduped by full content (code/template_id/rule_name/message), preserving first-seen order, so a caller sees each distinct warning once rather than once per ordering that rediscovered it — `stats` counters are unaffected and still reflect every raw outcome across every ordering tried
- **`renkin` lib** — `CandidatePool`/`CandidateRow` gain `group_id` (a caller-supplied dataset reaction/example id, one LightGBM ranking group), kept explicitly distinct from `target_id` (the canonical target structure, used only as the leakage-safe split key): two dataset examples producing the same target structure now share a split but always get separate ranking groups. `propose_one_step()` takes `group_id` as its first parameter (only test call sites were affected). Added `pool_export::TargetPoolRecord`/`ProposalStatus`/`write_target_pool_jsonl()`: one record per (group_id, target) proposal attempt, exported alongside (never derived from) the candidate JSONL, so a target with zero one-step candidates — or one whose SMILES failed to parse — still gets exactly one record and is never silently absent from a coverage denominator
- **`scripts/train_reranker.py`** — labels are now schema-versioned (`{schema_version: 1, group_id, target_id, correct_precursor_sets: [[...], ...]}`): multiple accepted correct precursor multisets per group, hard errors on a non-v1 schema, an unsorted `correct_precursor_sets` entry, an empty one, or a duplicate `group_id` with conflicting data (an identical duplicate is tolerated). A group present in the new `--groups` (group index) input but absent from `--labels` is a hard error by default — never silently treated as "every candidate negative" — unless `--allow-unlabeled` is passed, in which case it's excluded from training/evaluation and reported separately as an unlabeled count, not folded into the zero-positive coverage gap. Splitting/grouping/coverage all now operate on `group_id` for ranking and `target_id` for the leakage-safe split, matching the Rust-side separation above; `evaluate()`'s coverage fields are computed from the group index + labels, not inferred from which `group_id`s happen to appear in the candidate pool
- **`renkin` lib** — feature `atom_economy` renamed to `heavy_atom_retention_ratio` in `FEATURE_NAMES_V1` before `FEATURE_SCHEMA_VERSION = 1` is otherwise relied on for hashing: it is a heavy-atom-*count* ratio, not RENKIN's existing MW-based chemistry "atom economy" reported per route step (`RouteStep::atom_economy`) — the two were at risk of being confused under the same name
- **`renkin` lib** — `CandidateSource` gains `upstream_score_status` (previously dropped when a `RawCandidate` was turned into a source) and renames `template_log_frequency` to `template_log_frequency_raw`; both are exported per-source on `CandidateRow.sources[]` (`pool_export::SourceRow`) alongside `template_id`/`rule_name`/`original_rank`/`upstream_score`/`base_step_cost`, so full per-rule provenance survives export, not just the merged candidate's aggregates. Sources sharing `(template_id, rule_name)` within one merged candidate (e.g. a symmetric rule matching two equivalent sites that happen to produce the identical sorted precursor set) are now merged into one entry instead of inflating `source_template_count`; a mismatch in `template_log_frequency_raw`/`upstream_score_status` between two such duplicates is a hard error, since both must be properties of the rule, not the application. `sources`' deterministic sort gains `rule_name` as a final tie-break. **Fixed:** `best_upstream_rank` is now the `original_rank` of whichever source actually achieved `best_upstream_score`, not the plain minimum rank across all sources (which could belong to a different, lower-scoring source)
- **`renkin` lib** — `ProposalMode::ScorerConditioned` no longer classifies hand-crafted vs. file templates by the `extracted_` name prefix; classification is now by position (`[0, rules_offset)`), matching `TemplateScorer`'s own convention exactly. Its scorer input is now `ScorerConditionedInput` (deliberately not gated behind the `nn-scoring` feature, unlike the struct it replaces) carrying `scores`, `status`, `rules_offset`, `scorer_identity`, and `scorer_model_sha256`; `propose_one_step` now fails closed (`Err`) when `status != Available` instead of silently narrowing to zero file templates as if the scorer had succeeded, and validates every scored entry (`rule_index` in bounds and non-duplicate, `rank` non-duplicate, `raw_logit` finite) before use
- **`renkin` lib** — `TemplateScorer::score_templates` (behind the `nn-scoring` feature): no longer panics on an empty model output (`OutputShapeMismatch` instead of indexing `outputs[0]`); rejects non-finite logits (new `NonFiniteOutput` status) instead of silently ranking them; tie-breaks equal logits by ascending `rule_index` instead of leaving the order unspecified; a rule set with zero file templates now reports the new `NoFileTemplates` status instead of the misleading `ModelNotConfigured` (a model *is* loaded — there is simply nothing in this rule set for it to score)
- **`renkin` lib** — `template_transformation_features()`'s reaction-center computation no longer uses `chematic::rxn::find_reaction_center`'s returned `AtomIdx` values directly as a unique-atom count: those are scoped to a single molecule, so reactant-side and product-side `AtomIdx`s are different numbering spaces even in the simplest case, and a multi-component precursor side has a further collision risk (`AtomIdx(0)` in one precursor fragment is a different atom from `AtomIdx(0)` in another) — pooling them into one `HashSet<AtomIdx>` (the previous approach) could silently undercount `reaction_center_atom_count` for any multi-component disconnection template, which is the common case. The diff (deleted/added/changed-order bonds, changed atoms, and the reaction-center atom count) is now computed independently, keyed entirely by atom_map number (globally unique across the whole reaction by construction) via a bond key of `(min(map_a, map_b), max(map_a, map_b))`. A template is `extractable: false` (not guessed) when either side has an ambiguous duplicate atom_map number. `template_transformation_features`'s cache key is now `(template_id, sha256(smirks))` rather than `template_id` alone, so a caller that (incorrectly) reuses the same `template_id` for two different SMIRKS can no longer read back a stale cached result. `index_rules_by_template_id()` now returns `Result`, rejecting a `template_id` shared by two rules with different `name`/`smirks`/`weight`/`required_elements` (an exact duplicate is still tolerated)
- **`renkin` lib** — `pool_export::write_jsonl`/`write_target_pool_jsonl` now hard-validate every row/record before writing anything (matching feature-vector lengths against `FEATURE_NAMES_V1`, non-finite values only where marked `missing`, non-empty `precursor_smiles`/`sources`, no duplicate `candidate_id` within one `group_id`, no duplicate `group_id` in the group index) and return the SHA-256 digest of exactly the bytes written, instead of `()`. `build_manifest()` now returns `anyhow::Result<PoolManifest>`: it takes the target/group index and the two write digests directly (never independently recomputed), cross-validates every `group_id` in the candidate rows against a consistent group-index entry, and derives `target_count`/`group_count` from that index rather than trusting a caller-supplied number. `PoolManifest` gains `feature_schema_hash` (new `candidate::feature_schema_hash()`, a SHA-256 over the feature schema version + names — mirrored in Python by `scripts/train_reranker.py` so a same-length rename/reorder is still detectable), `stock_content_sha256` (new `ChemEnv::content_sha256()`, hashing the stock's actual compound content so a swap under an unchanged `stock_identity` label is detectable), `candidate_jsonl_sha256`/`target_group_index_sha256`, `group_count`, and `provenance: PoolProvenance` (`renkin_git_commit`, `cargo_lock_sha256`, `chematic_version`, `target_input_sha256`, `stock_source`, `embedded_fallback_used`, `export_config` — all caller-supplied, since this crate has no way to derive git/build state or its caller's own driver input itself). `ProposalModeSummary` now also carries `rules_offset`/`scorer_identity`/`scorer_model_sha256`/`scorer_status` for `ScorerConditioned` pools. `rules_content_hash()` now includes each rule's `name` (not just `template_id`/`smirks`/`weight`/`required_elements`), so a rename alone changes the hash
- **`scripts/train_reranker.py`** — hard-validates a manifest (`validate_manifest`) and every pool row (`validate_pool_rows`) before training/evaluation: `manifest_schema_version`/`feature_schema_version`/`feature_names`/`feature_schema_hash` must match this script's own `FEATURE_NAMES_V1`/`feature_schema_hash()` mirror of the Rust schema, `candidate_jsonl_sha256`/`target_group_index_sha256` must match the actual on-disk `--pool`/`--groups` file hashes, a `scorer_conditioned` manifest's `scorer_status` must be `"available"`, and `stock_identity`/`stock_content_sha256` must both be present or both absent. Each pool row's `feature_values`/`feature_missing` lengths are checked against `FEATURE_NAMES_V1` *before* any `zip()` (previously an unchecked `zip()` in `label_and_split_rows` would silently truncate to the shorter list on a length mismatch instead of erroring), non-missing values must be finite, `precursor_smiles`/`sources` must be non-empty, and `candidate_id` must not repeat within one `group_id`
- **`renkin` lib / `scripts/train_reranker.py`** — **`MANIFEST_SCHEMA_VERSION` 1 → 2** on both sides (a v1 manifest is now rejected, not silently accepted as if its shape hadn't changed): `build_manifest`/`validate_manifest` now also cross-check each group index record's `candidate_count` against the number of candidate rows actually observed for that `group_id` (previously the field was written but never verified against real row counts), closing a gap in Commit 4's own validation where a manifest could claim a `candidate_count` the exported rows didn't back up
- **`scripts/train_reranker.py`** — `self_test()` is pruned to a fast (~1-2s), dependency-minimal smoke test of the deterministic core only (split determinism, minimal manifest/row schema round-trip, labeling/missing-to-NaN, `evaluate()`'s tie-break, a tiny paired-bootstrap + gate PASS smoke, and a minimal `lightgbm` end-to-end smoke if importable); the detailed regression assertions it previously carried inline now live in `scripts/tests/` (above), where each is independently runnable and named
- **`renkin` lib** — `ProposalMode::BondIndexed` no longer rebuilds `TemplateBondIndex::build(rules)` on every `propose_one_step` call: new `candidate::CandidateProposalContext` builds the (target-independent) index once and reuses it across every target proposed against it. The free-standing `propose_one_step()` function is now a single-call compatibility wrapper around a freshly-built, single-use context, so every existing call site is unaffected; a real multi-target pool-generation driver should build one context and call `CandidateProposalContext::propose_one_step` per target instead. A context built with `prepare_bond_index: false` that is then asked to run `BondIndexed` proposal returns `Err` — never a silent fallback to `Exhaustive`
- **`renkin` lib** — `TemplateScorer::score_templates` (behind the `nn-scoring` feature) is refactored into a thin ONNX-glue pipeline (parse target → fingerprint → run inference → extract raw logits) handing off to a new pure function, `validate_and_rank_logits`, that owns every shape/finiteness/tie-break/offset rule and is directly unit-tested without a real ONNX model (13 new tests). `rules_offset` is no longer silently clamped to `n_rules`: an oversized offset (a caller config bug) is now its own `OutputShapeMismatch`, distinct from a real zero-file-template rule set (`NoFileTemplates`)

### Changed
- **`renkin-forward` CLI** — `--max-results` means different things depending on `--report`: without it, the cap applies to the flat legacy record list *after* per-source expansion; with it, the cap applies directly to the merged candidate list. `--help` now spells this out explicitly instead of using one ambiguous shared description.
- **deps** — `renkin-forward` now depends on `sha2 = "0.10"` for candidate-ID hashing; `Cargo.lock` is updated accordingly (this PR is not doc/crate-only once the lockfile is included)
- **docs** — `README.md`/`README_ja.md`/`README_zh.md`'s `## Citation` section no longer embeds a version-pinned BibTeX block (one more place to keep in sync on every release); it now points at `CITATION.cff` directly, which GitHub's "Cite this repository" button already reads and can export as BibTeX/APA on demand. CI's version-sync check now validates `CITATION.cff`'s `version` field instead of a README string match.

## [0.18.0] — 2026-07-26

### Added
- **`renkin` search** — `ReactionExample` substrate-specific evidence records (metadata sidecar `schema_version: 2`, `examples` array): curated conditions/reported yield/warnings/references tied to one exact target + precursor set, distinct from template-level evidence ([#41](https://github.com/kent-tokyo/renkin/issues/41) phase 2)
- **`renkin` search** — `evidence.examples` resolved per step (not merely cloned) against the step's exact target/precursors via canonical, order-independent SMILES matching: every exact-substrate match is kept, same-template-different-substrate precedents are capped at 3, and each entry carries a machine-readable `match_kind` (`exact_substrate`/`template_only`) plus a `template_examples_total` count — so JSON/Python consumers, not just `--format explain`, can tell "evidence for this exact reaction" from "literature precedent for a different substrate" and know how many examples were truncated. When a template has `examples`, `evidence.references` is likewise trimmed to only the ids actually cited by what's kept; a template with no `examples` keeps its full reference list untouched (including standalone citations not cited by any condition/yield/warning), so this never affects `schema_version: 1` entries. `schema_version: 1` sidecars are unaffected; `examples` requires `schema_version: 2`, and (to keep substrate-specific data actually substrate-specific) `schema_version: 2` requires reported yields under `examples[].reported_yield` rather than the template-level `reported_yields` list
- **`renkin` CLI** — `--format explain` now renders per-step evidence: rule-author default conditions (labeled as such, never conflated with literature data), curated examples (exact-substrate matches shown first, template-only ones explicitly labeled "not a prediction"), and warnings — each with its own resolved references shown directly under it (conditions/yield/warning each cite their own `reference_ids`), deduplicated when the same reference backs more than one part of an example

### Changed
- **`renkin` search** — corrected `success_probability`'s framing in docs and `--format explain` output: it's a template-frequency route ranking score, not a calibrated experimental success probability (JSON field name unchanged)

## [0.17.0] — 2026-07-25

### Added
- **`renkin` search** — stable `template_id` on every `RetroRule`/`ReactionStep` (`rule:<name>` for hand-crafted rules, `smirks-sha256:<hex>` for extracted templates), independent of file order/position/count ([#41](https://github.com/kent-tokyo/renkin/issues/41) phase 1)
- **`renkin` search** — `--template-metadata <path>` / Python `template_metadata_path` — JSON evidence sidecar (curated conditions, reported yields, references, warnings) attached to matching steps via `template_id`; validated before search starts, unmatched templates get no fabricated data
- **`renkin` CLI** — `renkin template ids <file.smi>` subcommand (TSV/JSON) to list stable template IDs for authoring a sidecar
- **Python bindings** — `find_routes(templates_path=..., template_metadata_path=...)` optional kwargs (previously `find_routes` had no way to load extracted templates at all)

## [0.16.0] — 2026-07-25

### Added
- **`renkin` search** — `cascade` subcommand (Stage 1 + Stage 2 chained search), retro cache stats, graph ester cleavage rule
- **`renkin` search** — `--top-templates` filter; raw/validated/practical solved-rate metrics
- **`renkin` search** — graph-based sulfonamide cleavage rule, cascade quality metrics, hard-case corpus
- **`renkin` search** — templates now ranked per-node instead of once at the root
- **`renkin` search** — step metadata now tagged with provenance (handcrafted vs unknown template)
- **renkin-bench** — `--plausibility` passthrough, N-way parallel shard runner
- **renkin-bench** — per-target screening runner with a hard timeout, isolated per-target subprocess
- **examples/inspect_validation** — new example for inspecting validation output
- **scripts/aggregate_bench_results.py** — aggregates chunked bench output for harness-integrity checks

### Fixed
- **validation** — forward validation changed from bool to a three-valued `StepValidationStatus` (`Valid`/`Invalid`/`NotEvaluable`) for graph-based retro rules — API change for consumers of the validation output
- **validation** — step validation now binds to the originating rule instead of any corroborating rule, eliminating cross-rule false-positive `Valid` results
- **validation** — VF2 structural fallback for canonical-SMILES false negatives
- **chem** — `aryl_carboxylation_retro` restricted to free carboxylic acids (was misfiring on esters, silently dropping the ester's R group)
- **renkin-bench** — `compare` now keys on smiles+index instead of name
- **renkin-bench** — cap `RAYON_NUM_THREADS` per child in the per-target screening runner

### Removed
- **chem** — `aryl_fluoride_snAr_retro`, `aryl_iodide_retro`, `aryl_chloride_retro` dropped from `default_rules()`: each had an atom-generation/loss bug (`[c:1][X]>>[c:1]`) with no chemically valid fix, so they were removed rather than patched

### Changed
- **benchmark** — re-measured USPTO-50k after the validation and rule fixes above; publicly reported solved rates dropped from the previous (bugged) 78.0% raw / 95.9% cascade to a corrected raw_solved_rate of 20.09% (986/4907). The prior numbers counted routes inflated by the atom-loss and cross-rule validation bugs, not a regression in search capability — see `tasks/phase31_final_remeasurement_run.md` for full provenance
- **data** — deduplicated `building_blocks.smi`, added heteroaryl sulfonyl chlorides
- **deps** — `chematic` 0.4.22 → 0.4.30
- **deps** — `crossbeam-epoch` 0.9.18 → 0.9.20 (RUSTSEC-2026-0204)
- **deps** — `rustc-hash` 2.1.2 → 2.1.3, `tract-onnx` 0.23.3 → 0.23.4
- **ci** — bumped `actions/upload-artifact`, `actions/cache`, `actions/setup-node`

---

## [0.15.5] — 2026-06-28

### Added
- **renkin-bench** — `--quietset-out <file>` exports quietset-compatible JSONL observations (sample_id, label, score, evaluator_id, budget, seed) for stability filtering across multiple configs
- **renkin-bench** — `--evaluator-id <id>` overrides auto-generated evaluator name (`renkin-d{depth}-b{beam}`)
- **renkin-bench compare** — new subcommand: diff two bench JSON outputs showing solved-rate delta, newly solved targets, and regressions
- **scripts/bench_stability.sh** — run bench across multiple beam widths and pipe through `quietset score/filter` automatically
- **MCP `diagnose_failure`** — new tool: analyse SearchStats to explain why no route was found and return actionable suggestions (depth, beam, templates, stock)

---

## [0.15.4] — 2026-06-27

### Fixed
- **release.yml** — smoke test used `renkin.version()` (non-existent); corrected to `renkin.__version__`
- **release.yml** — PyPI propagation wait: replaced single `sleep 60` with retry loop (5 × 60 s)

### Added
- **ci.yml** — `python-smoke` job builds wheel and validates Python API on every push to master (pre-release gate)
- **SECURITY.md** — vulnerability reporting policy; GitHub Security policy now Enabled
- **.github/dependabot.yml** — weekly Dependabot updates for Cargo, npm, pip, GitHub Actions
- **security-audit.yml** — `rustsec/audit-check` on push/PR/weekly schedule
- **README / README_ja** — 3-row badge layout, `Why RENKIN?` section, Security section

---

## [0.15.3] — 2026-06-26

### Changed
- **README.md** — replaced `5,000 retro rules` with `20 built-in + up to 50k via --templates` in the architecture diagram; updated `chem_env.rs` comment in file listing.
- **docs/index.md** — updated `(5,000 via --templates)` to `(5k–50k via --templates)`.

---

## [0.15.2] — 2026-06-26

### Changed
- **README Roadmap** — moved 3 completed items from `[ ]` to `[x]`: Cargo workspace, `renkin-forward predict`, `renkin-forward validate`.
- **README / README_ja Competitive Landscape** — updated RENKIN's template entry from `rdchiral (5,000)` to `rdchiral (5k default; 50k via --templates)`.
- **README Pipeline Examples** — added 3 concrete CLI pipeline examples: route cost scoring, forward validation pipe, bond-center index.
- **Citation** — updated `version` and `url` to reference v0.15.2 release.

---

## [0.15.1] — 2026-06-26

### Fixed
- **`renkin-forward validate` stdin support** — `--route-json` is now optional; omit it to read JSON from stdin, enabling `renkin ... --format json | renkin-forward validate` pipelines.
- **`renkin-forward validate` JSON format** — now accepts both a route object `{"steps":[...]}` and the full `find_routes` output `{"routes":[{"steps":[...]}]}`; the first route is used automatically.
- **`docs/benchmark.md`** — "Latest Results (v0.2.1)" updated to "v0.15.0".

### Changed
- **README.md / README_ja.md Key Features** — updated to reflect v0.15.x capabilities: 50k templates, route cost scoring, forward validation, PaRoutes benchmark, Retro\* hooks, atom balance checker, procedure hints, MCP tools.
- **docs/index.md Key Features** — same update.

---

## [0.15.0] — 2026-06-26

### Added
- **`validate_route` MCP tool** — find the best retrosynthetic route for a SMILES and validate it: per-step atom balance check (target_MW ≤ Σ precursor_MW) + confidence/probability summary. Usable from Claude Desktop.
- **`estimate_diversity` MCP tool** — find N routes for a SMILES and report route diversity score (1 - avg pairwise Jaccard of building-block sets) plus building block breakdown per route.
- **Tool dispatch fix in `renkin-mcp`** — `tools/call` now correctly dispatches by `params.name`; previously all tool calls routed to `find_routes` regardless of tool name.
- **Template auto-detection in `renkin-mcp`** — prefers `data/templates_extracted_50000.smi` over `_5000.smi` when both are present.

### Docs
- **README.md / README_ja.md** — added benchmark scope note: USPTO-50k is a standardized sanity benchmark, not proof of broad real-world performance. Reaction space coverage is narrow (pharmaceutical C–C / C–N bias); OOD ChEMBL results (81.8%) contextualize generalization. Motivated by "A Critical Look at the USPTO Benchmark" literature thread.

---

## [0.14.0] — 2026-06-26

### Added
- **`ReactionStep.procedure_hint: Option<String>`** — one-line experimental procedure suggestion for the forward reaction. Populated for 19 hand-crafted rules; `None` (omitted from JSON) for extracted templates and fallback rules.
- **`procedure_hint_for_rule()`** in `search.rs` — maps rule names to brief procedural summaries (e.g. `"Combine aryl boronate + aryl halide + Pd(PPh₃)₄ in EtOH/H₂O, reflux at 80 °C."`).

### Architecture note
This is placeholder infrastructure for QFANG-style structured procedure generation. Once an ML backend (QFANG, ORD-trained model) is available, it can be plugged in via a `ReactionPrior`-style hook to populate `procedure_hint` with predicted action sequences instead of the static strings.

### Reference
QFANG (arXiv) — generates structured experimental procedures from reaction equations trained on 905k patent-derived action sequences. The `procedure_hint` field is the renkin-side receiver for that pipeline.

---

## [0.13.0] — 2026-06-26

### Added
- **Atom balance checker** — `renkin-bench` now verifies that each step of the best route satisfies `target_MW ≤ Σ precursor_MW` (within 1% tolerance). Violation signals a template that causes atoms to appear from nowhere — a defect highlighted by the CompleteRXN line of work.
- **`BenchResult.atom_balance_ok: bool`** — per-target flag (omitted when no routes found).
- **`BenchReport.pct_atom_balanced: f64`** — percentage of solved targets where the best route passes the atom balance check.

### Reference
CompleteRXN (arXiv) — reaction completion and balance validation; motivates per-step MW consistency checks in template-based planning.

---

## [0.12.0] — 2026-06-26

### Added
- **`scripts/train_template_scorer.py --reactions <file>`** — same API as `extract_templates.py --reactions`; train the scorer on the same local reactions file used for template extraction. Enables consistent 50k-template training pipeline.
- **`--dataset <hf_id>` / `--split <split>`** flags — explicit control over HuggingFace dataset (default unchanged: `bisectgroup/USPTO_50K` / `train`).
- **`--device <cpu|cuda|mps>`** — PyTorch device selection (default: `cpu`). Apple Silicon MPS or CUDA recommended for 50k-class training.
- **`--checkpoint-every <N>`** — save intermediate `.pt` checkpoints every N epochs. Checkpoint path: `{output_stem}_ep{N}.pt`. Useful for long training runs (~20-40 min on 480k reactions).
- **CosineAnnealingLR scheduler** — replaces constant LR; improves convergence stability for large output class counts (50k).
- **Model size logging** — prints total parameter count before training: `Training MLP: 2048->1024->512->N | X.XM params`.

### Usage (50k template pipeline end-to-end)
```bash
python3 scripts/extract_templates.py \
  --reactions /tmp/uspto_mit.smiles --top 50000 \
  --output data/templates_extracted_50000.smi

python3 scripts/train_template_scorer.py \
  --templates data/templates_extracted_50000.smi \
  --reactions /tmp/uspto_mit.smiles \
  --output data/template_scorer_50k.onnx \
  --device mps --checkpoint-every 10

renkin -t "Cc1ccc(-c2ccccc2)cc1" \
  --templates data/templates_extracted_50000.smi \
  --scorer data/template_scorer_50k.onnx --format json
```

---

## [0.11.0] — 2026-06-26

### Added
- **`scripts/extract_templates.py --reactions <file>`** — dataset-agnostic template extraction from a local reaction SMILES file (one `reactants>>products` per line). Enables use of USPTO-MIT or any proprietary reaction database without HuggingFace dependency at extraction time.
- **`--dataset <hf_id>` / `--split <split>`** flags — explicit control over the HuggingFace dataset to load (default unchanged: `bisectgroup/USPTO_50K` / `train`).

### Usage
```bash
# Export USPTO-MIT from HuggingFace, then extract 50k templates
python3 -c "
from datasets import load_dataset
ds = load_dataset('firechem/USPTO_MIT', split='train')
with open('/tmp/uspto_mit.smiles', 'w') as f:
    for row in ds: f.write(row['rxn'] + '\n')
"
python3 scripts/extract_templates.py \
  --reactions /tmp/uspto_mit.smiles \
  --top 50000 \
  --output data/templates_extracted_50000.smi
```

### Reference
- USPTO-MIT (~480k reactions) is the standard large-scale benchmark for retrosynthesis template extraction. Using it as source is expected to yield 20k–50k unique simplified templates vs. 3k–8k from USPTO-50k.

---

## [0.10.0] — 2026-06-26

### Added
- **PaRoutes benchmark adapter** — `renkin-bench --input-format paroutes` reads the PaRoutes JSON format (Genheden et al., 2022). Each entry is a mol/reaction route tree; targets and ground-truth synthesis depths are extracted automatically.
- **`--input-format smi|paroutes`** CLI flag for `renkin-bench` (default: `smi`, existing behaviour unchanged).
- **`BenchResult.gt_depth`** — ground-truth synthesis depth from PaRoutes (omitted in smi mode).
- **`BenchResult.depth_delta`** — `renkin_depth - gt_depth` per solved target (omitted in smi mode).
- **`BenchResult.route_diversity`** — route diversity score ∈ [0, 1]: `1 - avg_pairwise_Jaccard` of building-block sets across returned routes (omitted when fewer than 2 routes found).
- **`BenchReport.avg_route_diversity`** — mean diversity over targets with ≥ 2 routes.
- **`BenchReport.avg_depth_delta`** — mean depth delta over solved PaRoutes targets (0.0 in smi mode).

### Reference
- PaRoutes (Genheden et al., 2022) — multi-step retrosynthesis benchmark with 10 k ground-truth routes.
- Syntheseus (Maziarz et al., 2023) — standardised retrosynthesis evaluation framework (solved rate, route length, diversity).

---

## [0.9.0] — 2026-06-26

### Added
- **`ReactionPrior` trait** — pluggable template scoring for A\* expansion (Retro\*-style). `fn prior(&self, template_name: &str, target_smiles: &str) -> f64`. Implement to substitute frequency weighting with a neural reaction scorer.
- **`FrequencyPrior`** — default implementation using log-frequency weights (same behavior as pre-v0.9). Constructed via `FrequencyPrior::from_rules(rules)`.
- **`SearchConfig.reaction_prior: Option<Arc<dyn ReactionPrior>>`** — `None` = `FrequencyPrior` behavior (default).

### Architecture
With v0.8.0 `MoleculeValueEstimator` + v0.9.0 `ReactionPrior`, the Retro\* dual-hook architecture is complete:
- **Value hook**: how hard is this molecule to synthesize? (`MoleculeValueEstimator`)
- **Prior hook**: how likely is this template to work here? (`ReactionPrior`)

### Reference
Retro\* (ICML 2020) — neural-guided AND-OR tree search with molecule value + reaction prior.

---

## [0.8.0] — 2026-06-26

### Added
- **`MoleculeValueEstimator` trait** — pluggable A\* heuristic (Retro\*-style). Implement to substitute SA Score with a neural value function without changing the search algorithm. `SaScoreEstimator` is the default implementation (same behavior as before).
- **`SearchConfig.value_estimator: Option<Arc<dyn MoleculeValueEstimator>>`** — `None` = default SA Score behavior.
- **`ReactionStep.reaction_family: Option<String>`** — human-readable reaction family for each synthesis step (e.g. `"suzuki_coupling"`, `"esterification"`, `"buchwald_hartwig"`). `None` for extracted templates without manual assignment.

### Reference
Retro\* (ICML 2020) — pluggable value estimator architecture for AND-OR tree search.

---

## [0.7.0] — 2026-06-26

### Added
- **`Route.route_cost: f64`** — estimated synthesis cost: `Σ(BB complexity or price) + step_count × 0.5`. Lower = cheaper / simpler route.
  - Default (no price file): uses SA Score as BB complexity proxy (`chematic::chem::sa_score`).
  - With `--bb-prices path.csv`: uses actual prices from CSV (`SMILES,price_per_gram`); unmatched BBs fall back to SA Score.
- **`--bb-prices <path>` CLI flag** in `renkin` and `renkin-bench`.
- **`bb_prices_path` parameter** in `renkin.find_routes()` Python API.
- **`best_route_cost` / `avg_route_cost`** in benchmark JSON output.

### Changed
- Roadmap item "Route cost scoring" is now complete ✓.

---

## [0.6.0] — 2026-06-26

### Added
- **`renkin-forward` CLI binary** — standalone tool in `crates/renkin-forward/`:
  - `renkin-forward predict --reactants "A" "B" [--templates file.smi] [--max-results N]` — predict products from reactants
  - `renkin-forward validate --route-json '...' [--templates file.smi]` — validate a retrosynthetic route step-by-step; `verified=true` when forward prediction reproduces the target
- **`renkin.predict_forward()`** Python API — predict products inline (no circular dep; logic inlined in python.rs)
- **`renkin.validate_forward()`** Python API — validate a route JSON object returned by `find_routes()`

### Reference
ReactionT5 / Chemformer / Molecular Transformer — forward validation pattern adapted as rule-based (no ML).

---

## [0.5.0] — 2026-06-26

### Added
- **Bond-center template index** (`TemplateBondIndex`) — RetroKNN-inspired, ML-free template retrieval. Indexes templates by the element-pair bonds their SMIRKS patterns can break. At search time, only templates relevant to bonds present in the target molecule are tried, skipping irrelevant SMARTS matching.
- **`--retrieval-top-k N` flag** (CLI and benchmark) — enables bond-center retrieval, capping SMIRKS-matched candidates at N per expansion step (sorted by frequency weight). Graph-based and fallback rules are always included. Default 0 = disabled (all templates tried).
- **`bond_pairs_from_smirks()`** in `chem_env` — extracts `(min_elem, max_elem)` pair signatures from a SMIRKS reactant pattern. Reuses the existing element lookup table from `required_elements_from_smirks`.
- **`SearchConfig.retrieval_top_k`** field (default 0).

### Reference
RetroKNN (arXiv 2022) — local reaction template retrieval via atom/bond-environment stores.

---

## [0.4.0] — 2026-06-26

### Added
- **`ReactionStep.step_confidence`** — per-step template confidence (`rule_weight / max_rule_weight`). Hand-crafted rules yield equal values; extracted templates are differentiated by training frequency.
- **`Route.success_probability`** — product of step_confidence values across all steps (Retro-prob style). Estimates the probability that every step in the route succeeds. Single-step routes equal their step_confidence; multi-step routes decay multiplicatively.
- **`joint_success_probability`** in top-level JSON output — `1 − Π(1 − p_i)` over all returned routes: probability at least one route succeeds.
- **Benchmark enrichment** (`renkin-bench`): `nodes_expanded`, `best_confidence`, `best_success_prob`, `best_convergency` per target; `avg_nodes_expanded`, `avg_confidence`, `avg_convergency`, `avg_success_prob` in summary.

### Reference
Retro-prob (arXiv 2022), Syntheseus (arXiv 2023), PaRoutes (arXiv 2022) — probabilistic route scoring and Syntheseus-style benchmark metrics.

---

## [0.3.0] — 2026-06-26

### Added
- **Reaction conditions** (`conditions` field on each route step) — rule-based catalyst / solvent / temperature suggestions for all 29 hand-crafted retro rules. Extracted templates return `null` (conditions unknown without ML). No new dependencies; pure Rust lookup.
- **Atom economy** (`atom_economy: f64` on each route step) — `MW(target) / Σ MW(precursors) × 100`. Measures what fraction of precursor atoms end up in the desired product (green chemistry metric; OSS competitors do not expose this).
- **Convergency score** (`convergency: f64` on each route) — `1.0` = all branches same depth (parallel synthesis possible); `0.0` = purely linear route. Computed from leaf-depth variance in the synthesis tree.

### Changed
- `ReactionStep` gains `conditions` and `atom_economy` fields (additive; JSON consumers unaffected, Rust struct literals must add fields)
- `Route` gains `convergency` field (additive)

---

## [0.2.1] — 2026-06-26

### Fixed
- Sync `pyproject.toml` version to `0.2.1` (was stuck at `0.1.0`, causing maturin to publish `0.1.0` wheels and PyPI to skip them as already-existing — Python users never received v0.2.0)
- `docs/benchmark.md`: version header updated from v0.1.8 → v0.2.1; comparison table updated
- `docs/api/python.md`: `renkin.version()` example updated from `'0.1.0'` → `'0.2.1'`

---

## [0.2.0] — 2026-06-26

### Breaking
- `find_routes()` now returns `Result<(Vec<Route>, SearchStats)>` instead of `Result<Vec<Route>>`

### Added
- `Route.confidence: f64` — template frequency ratio (0 = rare templates, 1 = maximally common)
- `SearchStats { nodes_expanded: u64 }` — diagnostic stats returned with every search
- JSON/Python output includes `diagnostics: { nodes_expanded }` when `routes_found == 0`
- In-search pruning for `--avoid-elements`: expansions where a BB precursor contains a forbidden element are skipped before being pushed onto the heap
- 4 new regression tests: confidence range, stats non-zero on failure, pruning correctness, tuple return

### Changed
- README: constraint description updated to reflect dual-layer enforcement (in-search pruning + post-filter)

---

## [0.1.8] — 2026-06-26

### Changed
- **Benchmark comparison language softened** — replaced "exceeds AiZynthFinder/Retro\*" with explicit "not a matched-condition comparison" note; added evaluation definition (what "solved" means)
- **Version sync** — README/README\_ja citation, docs/benchmark\*, docs/index.md, docs/api/python.md all updated to v0.1.8 and 509 BBs
- **`building_blocks` in JSON** — now documented in Key Features table

### Fixed
- docs/index.md: `20 reaction rules` and `480+ building blocks` updated to reflect actual CLI capability (5,000 templates via `--templates`, 509 BBs)

---

## [0.1.7] — 2026-06-26

### Added
- **`renkin-mcp` binary** — MCP server (JSON-RPC 2.0 over stdio) for AI agent integration:
  - Tool `find_routes` with `smiles`, `depth`, `max_routes`, `avoid_elements`, `require_elements` params
  - Returns ASCII tree output + `building_blocks` list per route
  - Auto-loads `data/building_blocks.smi` / `data/templates_extracted_5000.smi` if present
  - Register in Claude Desktop: `{"mcpServers": {"renkin": {"command": "/path/to/renkin-mcp"}}}`
  - No new dependencies (serde_json already present)

---

## [0.1.6] — 2026-06-25

### Added
- **`building_blocks` field in JSON/Python output** — each `Route` now includes `building_blocks: Vec<String>`, the leaf starting-material SMILES (no manual step parsing needed)

### Fixed
- **WASM playground crash** — `std::time::Instant::now()` panics on `wasm32-unknown-unknown`; timing and node counters are now gated behind `#[cfg(not(target_arch = "wasm32"))]`

---

## [0.1.5] — 2026-06-25

### Added
- **`--format tree`** — ASCII tree output for retrosynthesis routes:
  ```
  Route 1  [score=1.10, depth=1]
  OC(=O)c1ccccc1OC(=O)C
  └── [ester_cleavage]
      ├── OC(=O)C  ✓ BB
      └── c1cccc(c1O)C(O)=O  ✓ BB
  ```
- **`--format mermaid`** — Mermaid flowchart output (paste into GitHub/Notion for rendered diagrams)
- **`score` field in JSON output** — each route now includes `score: f64` (cumulative A* step cost; lower = better); routes are already sorted best-first
- **`building_blocks` field in JSON output** — each route now includes `building_blocks: Vec<String>`, the leaf precursors (starting materials to purchase) without requiring manual step parsing
- `src/display.rs` — new module with `format_route_tree()` and `format_route_mermaid()`
- **Constraint-based search** — two new CLI flags (also available in Python API):
  - `--avoid-elements / -e "Br,I"` — drop any route whose leaf BBs contain a forbidden element
  - `--require-elements / -r "B"` — keep only routes whose leaf BB union supplies each required element
  - `chem_env::elem_symbols_to_mask()` helper maps symbol CSV → u64 bitmask (same format as `RetroRule::required_elements`)
  - `SearchConfig` gains `forbidden_elements: u64` and `required_element_present: u64` (both default 0 = no constraint)
  - Constraints compose freely: `--require-elements B --avoid-elements Br,I` narrows biphenyl from 5 routes to 1
- **`--verbose / -v`** — print search statistics to stderr after each run:
  ```
  [renkin] search complete
    nodes popped   : 7
    nodes expanded : 6
    routes found   : 5
    elapsed        : 0.04 s
  ```
  `SearchConfig.verbose: bool` (default false); does not affect stdout (JSON/tree/mermaid unaffected)
- `scripts/train_template_scorer.py` — MLP template scorer training script added to repo
- README: Constraint-based Search section with before/after example (5 routes → 1 route)

### Fixed
- `src/display.rs`: removed dead `child_prefix` variable (same expression as `rule_prefix`; suppressed with `let _ =`)
- `scripts/train_template_scorer.py`: added `result.returncode` check in `ecfp4_batch()` — subprocess failure previously silently corrupted training fingerprints
- `data/*.onnx` and `data/*.onnx.data` added to `.gitignore` (large binary weights)

---

## [0.1.4] — 2026-06-23

### Changed
- chematic updated **0.4.15 → 0.4.16**
  - Patch release; E/Z stereo filter (issue #21) remains active as of 0.4.15

### Added
- **`diaryl_sulfone_retro` rule** (graph-based) — cleaves Ar-SO₂-Ar bridge bonds into Ar-SO₂-Cl + Ar'-H;
  `build_sub_molecule_with_cl` helper added alongside existing `_with_br`
- **Building block set expanded 480 → 509** (+29 entries):
  - Ar-OCF₃ series (10 entries): `FC(F)(F)Oc1ccccc1`, 4-Br/Cl/F/NH₂/F-OCF₃ arenes, OCF₃ pyridines
  - ArCF₃ amines / halides (8 entries): ortho/meta isomers, 3-/4-aminobenzotrifluoride, etc.
  - CF₃CH₂ series (3 entries): 2,2,2-trifluoroethanol, -amine, -bromide
  - Sulfonyl chlorides (11 entries): EtSO₂Cl, PrSO₂Cl, PhSO₂Cl, TsCl, 4-Cl/F/3-F/4-OMe-PhSO₂Cl, iPrSO₂Cl, 5-Me-2-PySO₂Cl
- **E/Z stereo coverage expanded** — 3 new regression tests in `chematic_regression`:
  - `ez_stereo_e_selective_smirks`: E-SMIRKS matches E-alkene and rejects Z-alkene
  - `ez_stereo_unspecified_smirks_matches_both_geometries`: stereo-unspecified SMIRKS is permissive
  - `ez_stereo_stilbene_wittig_discrimination`: (E)/(Z)-stilbene discrimination on real molecule
- **3 regression tests for `diaryl_sulfone_retro`**: diphenyl sulfone, asymmetric sulfone, thioether guard
- **USPTO-50k benchmark**: **78.1%** (3,831/4,907) — +5 molecules vs v0.1.3 (78.0%)

---

## [0.1.3] — 2026-06-22

### Changed
- chematic dependency updated to **0.4.15** / chematic-rxn **0.4.15**
  - Issue #21 (E/Z double-bond stereo filtering in `run_reactants`) now active:
    SMIRKS templates with `/`/`\` on both sides of a double bond correctly
    filter reactants whose geometry does not match (filter/point 1).
    Transfer (point 2) and create (point 3) remain as chematic follow-up.
- Phase A full-run benchmark **top-5000 templates**: **78.1%** (3,830/4,907 — all 50 chunks ✅)
  - top-500 → top-5000: +6.0 pp improvement
  - All ~4,900 chematic-compatible templates from 5,000 extracted candidates applied
- Phase A full-run benchmark (beam=100, depth=5, top-500, Phase A): **72.1%** (3,540/4,907 — all 50 chunks complete ✅)
  

### Added
- **Phase 15 — tetrahedral `@`/`@@` stereo fully integrated** (chematic #20, fixed in v0.4.13):
  - 15.1 `stereo_templates_load_from_file_and_filter`: @/@@ templates from top-500 file load
    and correctly reject the wrong enantiomer via `apply_retro`
  - 15.2 `non_stereo_smirks_matches_both_enantiomers`: stereo-unspecified SMIRKS is permissive
  - 15.3 `stereo_transferred_to_product`: L-alanine retro confirms product retains @@ (point 2)
  - 15.3 `both_stereo_templates_are_enantiomer_selective`: R- and S-templates cross-validated
- `parse_smarts_accepts_atom_maps` extended with `[C@:1]`, `[C@@H:2]` cases
- Regression test `ez_stereo_filter_rejects_wrong_geometry` — verifies that
  a Z-selective SMIRKS `[C:1]/[C:2]=[C:3]\\[C:4]` rejects (E)-3-hexene
  reactants (chematic issue #21 regression)

---

## [0.1.2] — 2026-06-22

### Added
- **Phase A: Template frequency weighting** — `RetroRule.weight = ln(count+1)` from USPTO-50k
  training set; `template_bonus` reduces beam step_cost by up to 0.2 for high-frequency templates
  - Raises USPTO-50k performance: 52% → **71%** (100-molecule confirmed, full run in progress)
  - Ablation control (bonus disabled): 52%, confirms +19 pp is real
  - Methodology matches AiZynthFinder's neural template scoring (training-set frequency → inference-time priority)
- **`RetroRule.required_elements: u64`** — bitmask of atomic numbers required for a rule to match;
  skips impossible rules before `apply_retro` (`required_elements_from_smirks` at load time,
  `elem_mask_from_smiles` at search time); no false negatives by design
- **`ChemEnv::is_building_block_smiles`** — O(1) HashSet lookup for already-canonical SMILES;
  `is_bb` in search uses this as a fast path with VF2 fallback preserved for correctness
- **top-5000 template extraction** — `data/templates_extracted_5000.smi` (5,000 templates from
  USPTO-50k training set via `scripts/extract_templates.py --top 5000`)
- **chematic issue #21 resolved** — E/Z double-bond stereochemistry (`/`/`\`) in SMIRKS:
  filter (point 1) implemented upstream; reactants with mismatched E/Z geometry are now rejected.
  Pending chematic release and RENKIN Phase 15 integration (transfer/create remain as follow-up).

### Changed
- **`split_fragments` de-duplicated canonicalization** — removed redundant second `canonical_smiles`
  call and `parse` re-parse per fragment; `std_mol` used directly as `PrecursorMol.mol`
- **`load_rules_from_file` now parses frequency count** (tab-separated second column) and sets
  `weight = ln(count + 1)` on each extracted template; hand-crafted rules default to `weight = 1.0`
- **`default_rules()` refactored** — uses `rr(name, smirks)` helper for brevity; comments preserved;
  `required_elements` computed at construction via `required_elements_from_smirks`
- chematic dependency updated to **0.4.14**
  - Issue #18 (bracket atom notation `[O]`/`[N]`) fixed
  - Issue #19 (`parse_smarts` atom-map notation `:N`) fixed → template validation now uses
    `parse_smarts` directly instead of probe-molecule run
  - Issue #20 (tetrahedral `@`/`@@` in `run_reactants`) fixed in v0.4.13

### Known Limitations
- WASM playground uses 31 hand-crafted rules only (size/bindgen constraints)
- Tetrahedral stereochemistry (`@`/`@@`) fixed in chematic v0.4.13; RENKIN Phase 15 integration pending
- E/Z double-bond stereochemistry (`/`/`\`) in SMIRKS: filter active via chematic-rxn 0.4.15
  (issue #21); transfer and create (points 2/3) remain as chematic follow-up
- All benchmark numbers (47.2%, 72.1%) measured on USPTO-50k standard train/test split (same corpus).
  Out-of-distribution generalization not yet evaluated.

---

## [0.1.1] — 2026-06-22

### Added
- **Auto template extraction pipeline** (`scripts/extract_templates.py`)
  - rdchiral extraction from USPTO-50k training set (40,008 reactions)
  - Constraint stripping for chematic compatibility (D/H0/+0/`;` removed)
  - top-500 → 283 chematic-compatible templates (`data/templates_extracted.smi`)
- **`--templates` flag** for CLI (`renkin`) and benchmark (`renkin-bench`)
  - `load_rules_from_file()` validates each template via `run_reactants` probe
- **Chunked benchmark runner** (`scripts/run_benchmark_chunks.sh`)
  - Resumable 100-mol-per-chunk evaluation with per-chunk JSON output
  - Fixed Python code injection vulnerability (file path via `sys.argv`, not string interpolation)
- **6 additional hand-crafted rules** (total: 31, was 21)
  - `boc_deprotection_retro`, `cbz_deprotection_retro` (graph-based)
  - `sonogashira_retro`, `sulfonamide_retro`, `n_benzylation_retro`
  - `grignard_addition_retro`, `claisen_retro`, `michael_retro`
  - `acyl_chloride_from_acid`, `heck_retro_terminal`, `cc_single_cleavage`
- **Playground presets** — Acetamide + Haber-Bosch annotation, i18n (EN/JA/ZH)
- **Regression tests** for chematic Bug #13 and Bug #14 (both fixed in 0.4.12)

### Changed
- **USPTO-50k benchmark: 7.5% → 47.2%** (full 4,907 molecules)
  - 7.5%  — 31 rules, depth=3
  - 27.8% — 222 rules (31+191 auto), depth=3
  - 38.9% — 222 rules, depth=5
  - **47.2% — 314 rules (31+283 auto), depth=5** ← current best
  - Surpasses ASKCOS (41%) and AiZynthFinder lower bound (45%)
- **`ChemEnv` BB lookup**: VF2-only → canonical-SMILES `HashSet` (O(1), scales to millions)
  - Removed double-pass normalization workaround (chematic Bug #14 fixed in 0.4.12)
- **`RetroRule`**: `&'static str` → `String` (supports runtime-loaded templates)
- chematic dependency updated to **0.4.12** (Bug #13 BFS leakage + Bug #14 canonical SMILES fixed)
- RENKIN acronym restored in README and playground title
- SMILES label font size increased (0.72 → 0.80 rem) for readability

### Fixed
- Shell code injection in `run_benchmark_chunks.sh` (file path interpolated into `python3 -c` string)
- Stale `chematic Bug #14` reference in `ChemEnv` struct docstring
- `cargo fmt` / clippy warnings throughout

### Security
- `run_benchmark_chunks.sh`: file paths now passed via `sys.argv` / `jq` argument, never interpolated into Python code strings

### Known Limitations
- WASM playground uses 31 hand-crafted rules only (auto-extracted templates not bundled — size/bindgen constraints)
- Tetrahedral stereochemistry (`@`/`@@`) in SMIRKS — fixed in chematic v0.4.13 (issue #20); RENKIN Phase 15 integration pending
- E/Z double-bond stereochemistry (`/`/`\`) in SMIRKS — filter fixed in chematic (#21); pending release + RENKIN Phase 15 integration

---

## [0.1.0] — 2026-06-20

Initial public release. Published to [crates.io](https://crates.io/crates/renkin), [PyPI](https://pypi.org/project/renkin/), and [npm](https://www.npmjs.com/package/renkin).

### Added
- **Core retrosynthesis engine** (`src/chem_env.rs`)
  - 14 SMIRKS retro-rules: ester, amide, Friedel-Crafts acylation, aryl C-N/C-O, Buchwald-Hartwig, aryl ether, Suzuki (graph-based), C-C, Wittig, reductive amination, C-N/C-O aliphatic, alcohol oxidation
  - Fragment sanitization: `.`-split canonical SMILES + `standardize(remove_explicit_h)` + open-chain aromatic filter
  - Building block identity via VF2 substructure matching (`parse_smarts` + `find_matches`) — immune to canonical SMILES ordering issues
  - `HashMap<(atom_count, bond_count), Vec<BbEntry>>` pre-filter for O(1) lookup before VF2
- **Graph-based Ar-Ar cleavage** (`biaryl_cleavage`) — bridge-bond DFS correctly handles symmetric biaryls without SMIRKS BFS leakage artifacts
- **A\* / AND-OR tree search** (`src/search.rs`)
  - Priority queue (`BinaryHeap`) with closed-list deduplication
  - Degenerate-route filter (skips precursor sets containing the target itself)
  - Depth-0 routes (target is a building block)
  - Beam-width pruning (`--beam-width N`, 0 = unlimited A\*)
- **SA Score heuristic** (`src/score.rs`) — `h = Σ(1.0 + 0.5 × (sa − 1) / 9)`, admissible upper bound for A\*
- **Parallel rule application** — `rayon::par_iter()` on non-WASM; sequential fallback on `wasm32`
- **Python bindings** (`src/python.rs`) via PyO3 + maturin
  - `renkin.find_routes(smiles, depth, max_routes, beam_width, building_blocks=None) -> dict`
  - `renkin.version() -> str`
- **WASM bindings** (`src/wasm.rs`) via wasm-bindgen
  - `find_routes(target, depth, max_routes, beam_width) -> String` (JSON)
  - `version() -> String`
  - 493 KB bundle via `wasm-pack build --target web --no-default-features`
- **CLI binary** (`src/main.rs`) — `renkin --target SMILES --depth N --beam-width N`
- **Benchmark binary** (`src/bin/benchmark.rs`) — `renkin-bench --input file.smi` → JSON report
- **Browser WASM demo** (`demo/index.html`) — SmilesDrawer 2D rendering, preset examples, beam/depth controls
- **277 building blocks** (`data/building_blocks.smi`) — aliphatics, acyl chlorides, carbonyls, aryl halides, boronic acids, heterocycles, amino acids, sulfonyl chlorides, isocyanates, protecting-group reagents
- **42-molecule benchmark set** (`data/benchmark_targets.smi`) — ester/amide/C-N/C-O/Suzuki/Buchwald/Wittig coverage
- **23 unit tests** across `chem_env`, `search`, `score`
- **GitHub Actions** CI (`ci.yml`) — `cargo test` + `cargo fmt --check` on push/PR
- **GitHub Actions** Release (`release.yml`) — multi-platform Python wheels (Linux/macOS/Windows), npm WASM, crates.io on `v*` tag push
- **GitHub Secrets** configured: `PYPI_TOKEN`, `NPM_TOKEN`, `CARGO_REGISTRY_TOKEN`

### Known Limitations (v0.1.0)
- chematic issues #13 (BFS leakage) and #14 (non-deterministic canonical SMILES) are unresolved upstream — workarounds in place
- USPTO-50k success rate: 2.6% (depth=2, beam=20, 500-mol sample) — reflects 277-BB stock, not rule quality
- macOS arm64 wheel only at initial PyPI release (multi-platform added via CI for subsequent releases)

---

[Unreleased]: https://github.com/kent-tokyo/renkin/compare/v1.0.15...HEAD
[1.0.15]: https://github.com/kent-tokyo/renkin/compare/v1.0.14...v1.0.15
[1.0.14]: https://github.com/kent-tokyo/renkin/compare/v1.0.13...v1.0.14
[1.0.13]: https://github.com/kent-tokyo/renkin/compare/v1.0.12...v1.0.13
[1.0.12]: https://github.com/kent-tokyo/renkin/compare/v1.0.11...v1.0.12
[1.0.11]: https://github.com/kent-tokyo/renkin/compare/v1.0.10...v1.0.11
[1.0.10]: https://github.com/kent-tokyo/renkin/compare/v1.0.9...v1.0.10
[1.0.9]: https://github.com/kent-tokyo/renkin/compare/v1.0.8...v1.0.9
[1.0.8]: https://github.com/kent-tokyo/renkin/compare/v1.0.7...v1.0.8
[1.0.7]: https://github.com/kent-tokyo/renkin/compare/v1.0.6...v1.0.7
[1.0.6]: https://github.com/kent-tokyo/renkin/compare/v1.0.5...v1.0.6
[1.0.5]: https://github.com/kent-tokyo/renkin/compare/v1.0.4...v1.0.5
[1.0.4]: https://github.com/kent-tokyo/renkin/compare/v1.0.3...v1.0.4
[1.0.3]: https://github.com/kent-tokyo/renkin/compare/v1.0.2...v1.0.3
[1.0.2]: https://github.com/kent-tokyo/renkin/compare/v1.0.1...v1.0.2
[1.0.1]: https://github.com/kent-tokyo/renkin/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/kent-tokyo/renkin/compare/v0.66.0...v1.0.0
[0.66.0]: https://github.com/kent-tokyo/renkin/compare/v0.65.0...v0.66.0
[0.65.0]: https://github.com/kent-tokyo/renkin/compare/v0.64.0...v0.65.0
[0.64.0]: https://github.com/kent-tokyo/renkin/compare/v0.63.0...v0.64.0
[0.62.0]: https://github.com/kent-tokyo/renkin/compare/v0.61.0...v0.62.0
[0.54.0]: https://github.com/kent-tokyo/renkin/compare/v0.53.0...v0.54.0
[0.53.0]: https://github.com/kent-tokyo/renkin/compare/v0.52.0...v0.53.0
[0.52.0]: https://github.com/kent-tokyo/renkin/compare/v0.51.0...v0.52.0
[0.51.0]: https://github.com/kent-tokyo/renkin/compare/v0.50.0...v0.51.0
[0.50.0]: https://github.com/kent-tokyo/renkin/compare/v0.49.0...v0.50.0
[0.49.0]: https://github.com/kent-tokyo/renkin/compare/v0.48.0...v0.49.0
[0.48.0]: https://github.com/kent-tokyo/renkin/compare/v0.47.0...v0.48.0
[0.47.0]: https://github.com/kent-tokyo/renkin/compare/v0.46.0...v0.47.0
[0.46.0]: https://github.com/kent-tokyo/renkin/compare/v0.45.0...v0.46.0
[0.45.0]: https://github.com/kent-tokyo/renkin/compare/v0.44.0...v0.45.0
[0.44.0]: https://github.com/kent-tokyo/renkin/compare/v0.43.0...v0.44.0
[0.43.0]: https://github.com/kent-tokyo/renkin/compare/v0.42.0...v0.43.0
[0.42.0]: https://github.com/kent-tokyo/renkin/compare/v0.41.0...v0.42.0
[0.41.0]: https://github.com/kent-tokyo/renkin/compare/v0.40.0...v0.41.0
[0.40.0]: https://github.com/kent-tokyo/renkin/compare/v0.39.0...v0.40.0
[0.39.0]: https://github.com/kent-tokyo/renkin/compare/v0.38.0...v0.39.0
[0.38.0]: https://github.com/kent-tokyo/renkin/compare/v0.37.0...v0.38.0
[0.37.0]: https://github.com/kent-tokyo/renkin/compare/v0.36.0...v0.37.0
[0.36.0]: https://github.com/kent-tokyo/renkin/compare/v0.35.0...v0.36.0
[0.1.1]: https://github.com/kent-tokyo/renkin/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kent-tokyo/renkin/releases/tag/v0.1.0
## [0.59.0] - 2026-08-31 "Coverage Benchmark Observability"

### Added
- Added aggregate Stage 1/Stage 2 selection, invocation, and timeout counts
  to `renkin-bench` coverage-mode reports for direct paired comparisons.
- Added regression coverage for the new benchmark summary fields while
  preserving standard-mode report output.
## [0.60.0] - 2026-08-31 "Evidence-Aware Benchmark Contract"

### Added
- Added optional template-evidence sidecar loading to `renkin-bench`.
- Added best-route counts for attached evidence, exact-substrate examples,
  reported yields, and condition candidates without fabricating predictions.
- Added aggregate evidence coverage totals while preserving standard-mode
  output when no sidecar is supplied.
