---
title: "Rust Retrosynthesis Library: RENKIN API Reference"
description: "RENKIN's core Rust API: ChemEnv, SearchConfig, find_routes, RetroRule, and the feature flags for Python bindings and the NN template scorer."
---

# Rust API

## Core Types

### `ChemEnv`

The chemical environment holding the building block database.

```rust
use renkin::chem_env::{ChemEnv, mol_from_smiles};

// Load from SMILES file (402 unique compounds when this file is present --
// `?` propagates an error if it isn't; ChemEnv::load itself has no fallback).
let env = ChemEnv::load("data/building_blocks.smi")?;

// Load from in-memory list
let env = ChemEnv::in_memory(&["CC(=O)O", "c1ccccc1", "Brc1ccccc1"]);

// Check if a molecule is in the stock
let mol = mol_from_smiles("CC(=O)O")?;
assert!(env.is_building_block(&mol));
```

### `SearchConfig`

Configuration for the retrosynthesis search. Has a manual `Default` impl (not
`#[derive(Default)]`) — always use `..Default::default()` for fields you don't
set explicitly, since new fields are added over time.

```rust
use renkin::search::SearchConfig;

let config = SearchConfig {
    max_depth: 5,      // maximum retrosynthetic depth
    max_routes: 3,     // maximum number of routes to return
    beam_width: 50,    // A* beam width (0 = unlimited)
    ..Default::default()
};
```

`config.strategy_name()` returns `"a_star"` when `beam_width` is 0 and
`"beam"` otherwise.

#### Route constraints

`route_constraints` holds route-level eligibility clauses. The search checks
them when a route has no unsolved molecule left, so a rejected route does not
take one of the `max_routes` slots. The default (every field empty) accepts
every route and leaves the search unchanged.

```rust
use renkin::constraints::RouteConstraints;
use renkin::search::SearchConfig;

let config = SearchConfig {
    max_routes: 3,
    route_constraints: RouteConstraints {
        max_steps: Some(3),
        avoid_building_blocks: vec!["Brc1ccccc1".to_string()],
        ..Default::default()
    },
    ..Default::default()
};
```

The clauses are `max_steps`, `max_route_cost`, `min_confidence`,
`min_success_probability`, `require_building_blocks`, `avoid_building_blocks`,
`require_reaction_families`, `avoid_reaction_families`, and the
`forbidden_elements` / `required_elements` bitmasks. The config's own element
masks are folded in automatically. `SearchStats::route_constraints` reports how
many complete routes were rejected and by which clause.

### `find_routes`

Main search function. Returns `(Vec<Route>, SearchStats)`, not a bare `Vec<Route>`.

```rust
use renkin::chem_env::{ChemEnv, default_rules};
use renkin::search::{SearchConfig, find_routes};

let env = ChemEnv::load("data/building_blocks.smi")?;
let rules = default_rules();
let config = SearchConfig { max_depth: 5, ..Default::default() };

let (routes, stats) = find_routes("CC(=O)Oc1ccccc1C(=O)O", &env, &rules, &config)?;
println!("Found {} routes ({} nodes expanded)", routes.len(), stats.nodes_expanded);
for route in &routes {
    println!("Route depth: {}", route.depth); // `depth` is a plain field, not a method
}
```

A full, CI-compiled-and-run version of this example lives at `examples/quickstart.rs`:

```rust
--8<-- "examples/quickstart.rs"
```

## Reaction Rules

```rust
use renkin::chem_env::{default_rules, RetroRule};

// Get the current compiled-in default rule set
let rules = default_rules();

// Each rule has a stable template_id, name, and SMIRKS pattern
// (SMIRKS is empty for graph-based rules dispatched by name in apply_retro,
// e.g. "ester_cleavage", "amide_cleavage", "suzuki_retro")
for rule in &rules {
    println!("{} ({}): {}", rule.name, rule.template_id, rule.smirks);
}

// Apply a single rule to a molecule
use renkin::chem_env::{apply_retro, mol_from_smiles};
let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O")?;
let ester_rule = rules.iter().find(|r| r.name == "ester_cleavage").unwrap();
let precursor_sets = apply_retro(&mol, ester_rule); // Vec<Vec<PrecursorMol>>
```

`RetroRule` has 5 fields: `name`, `template_id` (`rule:<name>` for hand-crafted
rules, `smirks-sha256:<hex>` for extracted templates), `smirks`, `weight`, and
`required_elements`. A hand-written literal should use
`..Default::default()` for omitted fields. See
[Reaction Evidence Metadata](../guides/reaction-evidence.md) for template IDs
and sidecars.

## Validating a Template File

`renkin::template_doctor::build_template_doctor_report(path)` returns the
same report as `renkin doctor templates` and Python's
`renkin.validate_templates`: an `overall` severity and the `sha256`,
`source_header`, `load_success`, and `concrete_application` checks. It returns
`Err` only when the file cannot be read; a file that is unusable as a rule set
comes back as a failing check. See [Bring Your Own Rules and
Model](../guides/custom-rules-and-models.md).

## Molecule Utilities

```rust
use renkin::chem_env::{mol_from_smiles, to_canonical};

// Parse SMILES
let mol = mol_from_smiles("CC(=O)O")?;

// Get canonical SMILES
let canon = to_canonical(&mol);
println!("{}", canon);  // "CC(=O)O"
```

## Feature Flags

| Feature | Description |
|---------|-------------|
| `python` | Enable PyO3 Python bindings (for `maturin build`) |
| `nn-scoring` | ONNX-based template relevance scorer (`--scorer` CLI flag); not available on wasm32 |
| *(default: wasm32 target)* | WASM bindings via `wasm-bindgen`, gated on `target_arch = "wasm32"` rather than a Cargo feature |

The CLI-only `--downstream-selector` is an opt-in ordering experiment using
bounded stock reachability. It preserves candidates and is not a default or
accuracy claim; see the candidate-pool guide for its current evaluation status.

## Error Types

RENKIN uses `anyhow::Error` for all fallible operations in the CLI and native
library surface (PyO3 wraps these as Python `ValueError`; WASM formats them
into the `{"error": "..."}` JSON shape). Common errors:
- SMILES parse failures from chematic
- Building block file I/O errors
- Template metadata sidecar validation failures (schema version, duplicate/dangling reference IDs, out-of-range yields, etc.)
