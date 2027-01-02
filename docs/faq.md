---
title: "RENKIN FAQ: Retrosynthesis Route Auditing and Planning"
description: "Short answers about auditing AiZynthFinder, Syntheseus and SynPlanner routes with RENKIN, its MCP server for AI agents, data privacy and limits."
---

# Frequently asked questions

## What is RENKIN?

An open-source (MIT) tool written in Rust that does two things. It audits
retrosynthesis routes, including routes produced by other planners, and it
plans routes from a target SMILES to a declared stock of building blocks. It
is available as a CLI, Rust crate, Python package, MCP server and browser
WebAssembly module.

It is pure Rust: nothing it compiles builds C, C++ or assembly, so installing
it needs no RDKit, no Boost and no C toolchain. See [Pure
Rust](guides/pure-rust.md) for what that covers and what it does not.

## How do I check a route from AiZynthFinder?

```bash
pip install renkin
```

```python
import renkin

report = renkin.audit_route_file("output.json.gz", stock_path="stock.smi")
for route in report.routes:
    print(route.status, [finding.code for finding in route.findings])
```

See [Audit routes from other planners](guides/audit-other-planners.md).

## Which planners' routes can it audit?

AiZynthFinder (verified 4.3.2, 4.4.0, 4.4.1), Syntheseus (through
`renkin.syntheseus_exporter`), SynPlanner (`--export_routes` results) and
RENKIN's own JSON output. A shape it does not recognize is an error, not a
guess.

## What does the audit check?

Route structure, whether every leaf is in the stock *you* supply, forward
replay of declared atom-mapped reactions, and provenance. Each route gets
`pass`, `fail` or `partial`. Syntheseus exports carry no atom mapping, so
forward replay is not evaluated and those routes do not reach `pass`.

## Does a `pass` mean the synthesis will work?

No. It is not evidence of yield, selectivity, safety or laboratory
feasibility. A `fail` on stock can simply mean your stock differs from the one
the planner searched.

## Can an AI agent use RENKIN?

Yes. `renkin-mcp` is a local [Model Context Protocol server](guides/mcp.md)
over standard input/output, with an `audit_route` tool and route search tools.

## Are my molecules or stock lists uploaded?

No. The CLI, Python package and MCP server run on your machine, and the
[browser playground](https://kent-tokyo.github.io/renkin/playground/) runs in
your browser.

## How is it different from AiZynthFinder, ASKCOS or Syntheseus?

See the [feature comparison](comparison/open-source-retrosynthesis-tools.md).
RENKIN does not claim to be a better planner in general; the
[benchmark page](benchmark.md) states the limits of the data it has.

## Does the planner guarantee the best route?

No. It returns routes found within the search budget and rules you give it,
with no optimality guarantee.

## How do I cite it?

Use [`CITATION.cff`](https://github.com/kent-tokyo/renkin/blob/main/CITATION.cff)
and state the version, stock and settings you used.
