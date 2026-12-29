---
title: "Audit Routes from Other Retrosynthesis Planners"
description: "Check AiZynthFinder, Syntheseus, SynPlanner, or RENKIN routes locally with one command and one set of deterministic checks."
---

# Audit routes from other planners

Keep the planner you already use. `renkin audit-route` reads its exported
routes and checks them with the same rules RENKIN applies to its own.

```bash
pip install renkin
```

```python
import renkin

report = renkin.audit_route_file("output.json.gz", stock_path="stock.smi")
for route in report.routes:
    print(route.status, [finding.code for finding in route.findings])
```

Agents can call the same checks through the [MCP server](mcp.md) (`audit_route`).

The CLI does the same (`cargo install renkin`):

```bash
renkin audit-route output.json.gz --stock stock.smi --output human
```

To try it without installing anything, open a real example in the browser:
[AiZynthFinder](https://kent-tokyo.github.io/renkin/playground/?demo=aizynthfinder) ·
[Syntheseus](https://kent-tokyo.github.io/renkin/playground/?demo=syntheseus) ·
[SynPlanner](https://kent-tokyo.github.io/renkin/playground/?demo=synplanner) ·
[a failing route](https://kent-tokyo.github.io/renkin/playground/?demo=failing).
The audit runs locally in your browser.

## What gets checked

- **Structure:** the route is a well-formed tree for its target.
- **Stock:** every leaf is in the stock *you* supply, whatever the planner
  claimed. Without a stock file this is reported as not evaluated.
- **Forward replay:** the declared reaction is re-applied to the precursors,
  when the export carries an atom-mapped reaction.

Each route gets `pass`, `fail`, or `partial`. `partial` means that a check
could not be run and, under the default policy, no gating finding was found.

## Supported inputs

| Planner | What you pass in | Forward replay | Walkthrough |
| --- | --- | --- | --- |
| AiZynthFinder (verified 4.3.2, 4.4.0, 4.4.1) | `aizynthcli` output, `.json` or `.json.gz` | When the step has `mapped_reaction_smiles` | [Demo](aizynthfinder-audit-demo.md) |
| Syntheseus | JSON from `renkin.syntheseus_exporter` (Syntheseus has no route export of its own) | Not evaluated: no atom mapping, so these routes do not reach `pass` | [Demo](syntheseus-audit-demo.md) |
| SynPlanner | `--export_routes` results | Runs on the atom-mapped reactions in the export | [Demo](synplanner-audit-demo.md) |
| RENKIN | `--format json` output | When the route declares a mapped reaction | [Contract](audit-reproducibility-contract.md) |

Exact verified versions and limits are in each walkthrough. A shape RENKIN does
not recognize is an error, not a guess.

## What an audit does not tell you

A `pass` is not evidence that a synthesis will work in the laboratory. It says
nothing about yield, conditions, safety, or regulatory acceptability. A `fail`
on stock can simply mean your stock differs from the one the planner searched.

## Next steps

- [Private stock policy](private-stock-policy.md) for procurement-aware leaf decisions
- [Audit reproducibility](audit-reproducibility-contract.md) for manifests and policies
- [Report a route that audits wrongly](https://github.com/kent-tokyo/renkin/issues/new?template=adapter_compatibility.yml)
