# Default stock

RENKIN's default starting-material set depends on where it runs. This guide
says which set you get, why, and how to see it from a run.

## Which default you get

| Surface | Default stock | Compounds (unique) |
|---|---|---:|
| Python, MCP, `expand`, `template`, benchmark | `data/building_blocks.smi` **embedded in the binary** (independent of the working directory) | 402 |
| CLI `search` (interim, see below) | `data/building_blocks.smi` from the working directory, else the compiled-in set | 402 / 152 |
| WASM / browser / `npm install renkin` | compiled-in set (no filesystem, size budget) | 152 |

Before this change every native surface read the file relative to the working
directory and silently fell back to the 152-compound compiled-in set when it was
missing, so a `pip install` or any other working directory solved far fewer
targets (below). Native defaults are now embedded. CLI `search` still has the
old resolution until the `--stock`/`--building-blocks` loading rework (#348)
lands; it will then use the embedded stock too. WASM keeps the smaller set. The
two sets are not nested: 48 of the 152 compiled-in compounds are not in the file
(for example ethylene, benzyl bromide, succinyl dichloride).

## Why it matters

On the fixed 100-target cohort (`data/comparison/sample_full_sorted.jsonl`,
depth 5, beam 100, 10 s per target, single thread, v1.0.17):

| Default stock | Targets with a route |
|---|---:|
| repository file / embedded (402) | 12 / 100 |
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

`working_directory_file` is informational: it is never used as the default.

`content_sha256` is order-independent over the unique canonical stock
identities, so two runs with the same hash used the same stock.
