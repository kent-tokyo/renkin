# Default stock

RENKIN's default starting-material set depends on where it runs. This guide
says which set you get, why, and how to see it from a run.

## Which default you get

| Surface | Default stock | Compounds (unique) |
|---|---|---:|
| CLI, Python, MCP run from a repository checkout (`data/building_blocks.smi` readable from the working directory) | the repository file | 402 |
| CLI, Python, MCP run anywhere else (`pip install`, `cargo install`, another working directory) | compiled-in fallback | 152 |
| WASM / browser / `npm install renkin` | compiled-in set (no filesystem) | 152 |

The file is read **relative to the current working directory**; there is no
warning when it is missing and the fallback is used. The compiled-in set
exists because WASM cannot read files; the native fallback reuses it so a bare
install still runs. The two sets are not nested: 48 of the 152 compiled-in
compounds are not in the file (for example ethylene, benzyl bromide,
succinyl dichloride).

## Why it matters

On the fixed 100-target cohort (`data/comparison/sample_full_sorted.jsonl`,
depth 5, beam 100, 10 s per target, single thread, v1.0.17):

| Default stock | Targets with a route |
|---|---:|
| repository file (402) | 12 / 100 |
| compiled-in (152) | 2 / 100 |
| both merged (450) | 13 / 100 |

A result obtained without the file is therefore not comparable with one
obtained from a checkout. For any run where this matters, pass an explicit
stock (`--building-blocks`, `--stock`) and record its identity.

## Checking which stock a run used

- `renkin stock default-info` prints the source this process resolves, plus the
  compound count and `content_sha256` of both candidates.
- `renkin ... --search-stats` adds `search_stats.stock` to the JSON output:
  the count and `content_sha256` of the stock the run actually used, and the
  same default description.
- `capabilities()` (Python, WASM) and the MCP capability contract include a
  `default_stock` block.

`content_sha256` is order-independent over the unique canonical stock
identities, so two runs with the same hash used the same stock.
