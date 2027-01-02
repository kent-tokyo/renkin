# RENKIN

**Audit retrosynthesis routes, including ones from other planners.** A local route checker and retrosynthesis planner in Rust.

[![CI](https://github.com/kent-tokyo/renkin/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kent-tokyo/renkin/actions/workflows/ci.yml)
[![Rust coverage](https://codecov.io/gh/kent-tokyo/renkin/branch/main/graph/badge.svg?flag=rust)](https://app.codecov.io/gh/kent-tokyo/renkin)
[![Ask DeepWiki](docs/assets/ask-deepwiki.svg)](https://deepwiki.com/kent-tokyo/renkin)
[![Crates.io](https://img.shields.io/crates/v/renkin.svg)](https://crates.io/crates/renkin)
[![PyPI](https://img.shields.io/pypi/v/renkin.svg)](https://pypi.org/project/renkin/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[Website](https://renkin.dev/) · [Docs](https://kent-tokyo.github.io/renkin/) · [FAQ](https://kent-tokyo.github.io/renkin/faq/) · [Playground](https://kent-tokyo.github.io/renkin/playground/) · [日本語](README_ja.md) · [中文](README_zh.md)

## Keep your planner, audit its routes

`renkin audit-route` reads routes from AiZynthFinder, Syntheseus, SynPlanner, or RENKIN and checks them with one set of deterministic rules: route structure, leaves against *your* stock, forward replay where the export carries atom-mapped reactions, and provenance.

```bash
renkin audit-route route.json --stock stock.smi --output human
```

Agents can call the same checks through the [MCP server](https://kent-tokyo.github.io/renkin/guides/mcp/) (`audit_route`). [Try it in the browser](https://kent-tokyo.github.io/renkin/playground/?demo=aizynthfinder) · [Audit guide](https://kent-tokyo.github.io/renkin/guides/audit-other-planners/) (inputs, verified versions, and what a verdict does not mean)

RENKIN also **plans** routes from target SMILES to declared building blocks.

Current release: **v1.0.19**. RENKIN is **pure Rust** (see below) and ships a CLI, Rust crate, Python package, MCP server, and browser WebAssembly module.
The default planner has 24 hand-crafted rules. Native builds embed the
402-compound stock file; WASM uses a compiled-in 152-compound set. Supply stock explicitly when it matters, and
check which one a run used with `renkin stock default-info` or
`--search-stats` ([details](docs/guides/default-stock.md)).

## Pure Rust

Every crate RENKIN compiles is Rust. No dependency builds C, C++ or assembly
— not in the default build, not on any platform, and not behind an optional
feature — so there is no RDKit, no Boost, no CMake and no C toolchain to
install, and `cargo build` is the whole build story. CI enforces this on
every pull request by checking the resolved dependency graph of every
manifest (`scripts/check_pure_rust.py`).

What that does not claim: the Python wheel is an extension module for the
CPython you already have, and a release binary links the platform's own C
runtime like any Rust program (the Linux `musl` builds statically, the `gnu`
builds against glibc 2.35 or newer). RENKIN builds neither of those; WASM
builds link no C at all. Development scripts under `scripts/` are Python and
are part of no build. See the [Pure Rust
guide](https://kent-tokyo.github.io/renkin/guides/pure-rust/) for the rule
and what it has ruled out.

## Install

```bash
pip install renkin
cargo add renkin
npm install renkin
```

## Plan a route

Plan aspirin from the CLI:

```bash
renkin --target "CC(=O)Oc1ccccc1C(=O)O" --depth 5 --beam-width 100
```

Python uses the same engine:

```python
import json, renkin
routes = json.loads(renkin.find_routes("CC(=O)Oc1ccccc1C(=O)O", depth=5))
report = json.loads(renkin.audit_route(open("route.json").read(), format="auto"))
```

## Choose an interface

| Need | Start here |
| --- | --- |
| Browser-only exploration or audit | [Playground](https://kent-tokyo.github.io/renkin/playground/) · [WASM API](https://kent-tokyo.github.io/renkin/api/wasm/) |
| Application integration | [Python](https://kent-tokyo.github.io/renkin/api/python/) · [Rust](https://docs.rs/renkin) |
| Local agent workflow | [MCP guide](https://kent-tokyo.github.io/renkin/guides/mcp/) |
| Private stock or route evidence | [Audit guide](https://kent-tokyo.github.io/renkin/guides/audit-reproducibility-contract/) · [Policy guide](https://kent-tokyo.github.io/renkin/guides/private-stock-policy/) |

`renkin capabilities`, `renkin.capabilities()`, WASM `capabilities()`, and modern MCP discovery expose each surface's effective limits. Private inputs stay local unless an operator explicitly exports them.

## Scope and benchmark boundary

An audit result is evidence, not a claim that a synthesis will succeed in the laboratory. Stock identity is exact standardized canonical-SMILES membership; model output and route imports are never accepted without validation.

The registered Phase 55 shared-stock TEST found strict routes for RENKIN on 481/690 targets (69.71%) and AiZynthFinder 4.4.1 on 32/690 (4.64%), under its pinned cohort, stock, assets, and budgets. It does **not** establish universal planner superiority, laboratory viability, or whole-cohort speed superiority. Read the [result record](https://kent-tokyo.github.io/renkin/benchmark/phase55-r2-result-20260916/) before reusing the figure.

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo llvm-cov --workspace --lib --bins --tests --fail-under-lines 89
```

The coverage badge and the 89% CI gate (`COVERAGE_MIN_PERCENT` in
`.github/workflows/coverage.yml`) measure default-feature native Rust workspace
tests, including CLI binaries. Python and WASM are tested separately and are not
part of this percentage.

For contribution rules, see [CONTRIBUTING.md](CONTRIBUTING.md); for priorities, see [ROADMAP.md](ROADMAP.md). Release history is in [CHANGELOG.md](CHANGELOG.md).

## License

MIT. See [LICENSE](LICENSE).
