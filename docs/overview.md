---
title: "RENKIN (retrosynthesis software)"
description: "An overview of RENKIN, open-source software for planning chemical syntheses and checking routes exported by several retrosynthesis tools."
---

# RENKIN (retrosynthesis software)

RENKIN is open-source software for computer-aided synthesis planning (CASP).
It searches for ways to make a target molecule and can also examine a route
that another program has already proposed. These two tasks are called
**retrosynthetic planning** and **route auditing**.

The [project](https://github.com/kent-tokyo/renkin) is written in Rust and
distributed under the [MIT license](https://github.com/kent-tokyo/renkin/blob/master/LICENSE).
Its [interfaces](getting_started/installation.md) include a command-line
program, a Rust library, Python bindings and a WebAssembly build for browsers.

## How planning works

Retrosynthesis works backwards from a target molecule to possible starting
materials. RENKIN takes a molecular structure, typically written as a SMILES
string, and applies reaction templates. Each template describes how a
structure could be broken down into one or more precursors. The planner
can explore several alternatives at each step.

A search also uses a **stock**, a list of compounds treated as available.
Suppose a proposed route starts from compounds A and B. If both appear in
the stock, the search can stop at those compounds. If B is absent, the
planner may need to find a way to make B or choose a different route.
A stock entry alone does not establish that a supplier can deliver the compound.

## What a route audit checks

RENKIN's audit component, called Bridge, reads routes from RENKIN,
[AiZynthFinder](guides/aizynthfinder-audit-demo.md),
[Syntheseus](guides/syntheseus-audit-demo.md) and
[SynPlanner](guides/synplanner-audit-demo.md). It checks how the steps
connect, compares starting materials with the selected stock and, where
the reaction information permits, replays a transformation in the forward
direction to check whether it produces the recorded structure.

In the example above, an audit can flag B as missing from a second stock
list while leaving the proposed route unchanged. The
[audit manifest](guides/audit-reproducibility-contract.md) records the
inputs and settings so that the basis for the result can be examined.

## Interpretation and limitations

A successful replay shows that a computational rule reproduces a structure.
It does not establish an experimental yield or demonstrate that the reaction
will work in a laboratory. Likewise, a search that finds no route may have
exhausted its time budget or lacked a suitable template.

The project's [planner comparisons](guides/open-source-retrosynthesis-comparison.md)
report results for specified targets, stocks and search settings. A route
discovery rate measures how often a planner met the search criteria in that
test. It is not a measure of experimental success.

## Further reading

- [BioSymphony's guide to retrosynthesis planning](https://github.com/BioSymphony/small-molecules/blob/main/references/retrosynthesis-planning.md)
  describes RENKIN alongside other planning tools.
- The [source repository](https://github.com/kent-tokyo/renkin/releases)
  records changes to the software by release.
