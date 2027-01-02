---
title: "RENKIN: Audit Retrosynthesis Routes from Any Supported Planner"
description: "A pure-Rust CASP planner and reproducible local route-audit layer for Python, Rust, CLI, MCP, and WebAssembly."
---

# RENKIN

**Audit routes from other planners. Plan your own. Keep the evidence local.**

RENKIN checks routes from AiZynthFinder, Syntheseus, SynPlanner, and RENKIN
with the same deterministic rules. It is also a pure-Rust computer-aided
synthesis planning (CASP) engine that searches from target SMILES to a declared
stock.

[Audit a route from your planner](guides/audit-other-planners.md){ .md-button .md-button--primary }
[Try an example in the browser](https://kent-tokyo.github.io/renkin/playground/?demo=aizynthfinder){ .md-button }

Current release: **v1.0.19**.

## Start here

The [RENKIN overview](overview.md) explains how planning and route auditing work, including what the results can tell you about a proposed synthesis.

=== "Browser"

    [Open the local WebAssembly playground](https://kent-tokyo.github.io/renkin/playground/){ .md-button .md-button--primary }

=== "Python"

    ```bash
    pip install renkin
    ```

    ```python
    import renkin
    routes = renkin.find_routes("CC(=O)Oc1ccccc1C(=O)O", depth=5)
    ```

=== "CLI"

    ```bash
    cargo install renkin
    renkin --target "CC(=O)Oc1ccccc1C(=O)O" --depth 5
    ```

## Two complementary jobs

| Job | RENKIN does | Read next |
| --- | --- | --- |
| Plan | Searches with bounded A*/beam exploration, rule/template expansion, and declared building-block stock | [Quick start](getting_started/quickstart.md) |
| Audit | Checks route topology, structure, stock policy, optional forward replay, and evidence receipts | [Audit other planners](guides/audit-other-planners.md) |

RENKIN is pure Rust: no dependency it compiles builds C, C++ or assembly, in
any build or behind any optional feature, so installing it needs no RDKit, no
Boost and no C toolchain — see the [Pure Rust guide](guides/pure-rust.md) for
the rule, for where the platform's own C runtime and CPython sit outside it,
and for the CI check that keeps it true. It is available as a Rust crate,
CLI, Python package, MCP server, and browser WebAssembly module. Local audit
inputs and private-stock policies stay local unless an operator deliberately
exports them.

The default planner currently has 24 hand-crafted rules. Native builds embed a
402-compound stock; WASM uses a compiled-in 152-compound set. Supply an explicit stock file when this
distinction matters to a run; see [Default stock](guides/default-stock.md).

## What an audit report means

An audit verdict is `pass`, `fail`, or `partial`. `partial` is intentional:
if the supplied route cannot support a check, for example because it lacks an
atom-mapped reaction representation, RENKIN records `not_evaluable` instead
of inventing a result. A route report is not an experimental-success,
yield, safety, or regulatory claim.

Useful guides:

- [FAQ](faq.md)
- [Comparison with other tools](comparison/open-source-retrosynthesis-tools.md)
- [Bring your own rules and model](guides/custom-rules-and-models.md)
- [Private stock policy](guides/private-stock-policy.md)
- [Chemical review rubric](guides/chemical-review-rubric.md)
- [Evidence-carrying interchange](guides/evidence-carrying-interchange.md)
- [MCP server](guides/mcp.md)

## Benchmark boundary

The registered Phase 55 TEST used a frozen 690-target cohort, shared stock,
and declared budgets. RENKIN had 481/690 strict routes (69.71%) and
AiZynthFinder 4.4.1 had 32/690 (4.64%); the paired coverage difference was
+65.07 percentage points (95% CI +61.45 to +68.55).

This supports a coverage result only for that registered configuration. It
does not establish universal planner superiority or experimental viability.
Peak-RSS and time-to-first-route receipts are still pending, so it does not
support a whole-cohort performance claim. See the [Benchmark overview](benchmark.md)
and [formal Phase 55 result record](benchmark/phase55-r2-result-20260916.md).

## Choose an interface

| Need | Interface |
| --- | --- |
| Application integration | [Python API](api/python.md) or [Rust API](api/rust.md) |
| Browser-only workflow | [WASM / JavaScript](api/wasm.md) |
| Automation agent | [MCP server](guides/mcp.md) |
| Forward validation and retrieval | [Forward tools](guides/forward-prediction.md) |

For source, releases, and issue tracking, visit
[github.com/kent-tokyo/renkin](https://github.com/kent-tokyo/renkin).
