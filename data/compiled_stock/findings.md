# CompiledStockV1 local performance gate

Date: 2026-09-04
Build: `cargo build -p renkin --release --bin renkin` from `ff86d1c` plus the
uncommitted CompiledStockV1 implementation and pre-existing unrelated changes.
Method: one release binary, one process per measurement, `/usr/bin/time -lp`,
depth 0 with the target equal to the first stock entry. No network or external
service was used. Generated `.rstock` artifacts were kept under `/tmp`, not in
the repository.

## 100,397-entry union stock

Source: `data/stock_tiers/tier_100000_union_default.imported.smi`

| operation | wall time | max RSS |
|---|---:|---:|
| one-time `stock compile` | 31.36 s | 37,011,456 B |
| plain `.smi` load + depth-0 search | 30.15 s | 29,802,496 B |
| compiled `.rstock` load + depth-0 search | 0.03 s | 15,712,256 B |

The repeated-process path is approximately **1,005x faster** in this one-run
local comparison. Both searches returned the same direct-purchase route.

Artifact facts:

- molecule count: 100,397
- source SHA-256:
  `sha256:194cffe24e9750339f12db7abe5804f9918181e0c5d68b356c72536621b0e50c`
- semantic content SHA-256:
  `sha256:a40f46e996d1eb3410bdf87e30c616852c5b9e59fdc8a320ce6b55e9b4bdaa38`
- rejected rows: 0; duplicate rows: 0

## 1,000,362-entry union stock

Source: `data/stock_tiers/tier_1000000_union_default.imported.smi`

| operation | wall time | max RSS |
|---|---:|---:|
| one-time `stock compile` | 296.00 s | 334,397,440 B |
| compiled `.rstock` load + depth-0 search | 0.33 s | 132,562,944 B |

A same-build plain-load repeat was intentionally not spent after the 100k
paired result; the one-time compiler itself performs the full parse,
standardize, and canonicalize pass and bounds that work at 296 seconds here.
The earlier 817-second plain-load measurement used an older dependency state
and is not presented as a paired speed ratio for this build.

Artifact facts:

- molecule count: 1,000,362
- source SHA-256:
  `sha256:f76dda5d1126c3db1b4e0b0777b469788dc8ad8e1d264032847cb8fd6db68b76`
- semantic content SHA-256:
  `sha256:c9f89c5872afd3225255414bcbfb93659f788bd34c300e00f8041638e32ade9e`
- rejected rows: 0; duplicate rows: 0

## Gate verdict

**PASS for local candidate status.** The implementation removes the measured
per-process chemistry-normalization tax while retaining schema, normalization,
count, payload, sorting/uniqueness, and semantic-content checks. Release status
still requires the normal full workspace tests, clippy, and packaging checks.

## Stock-loader scale measurement (Issue #86)

Date: 2026-12-09
Build: `cargo build --release --bin renkin` at `d1d9e4a` plus the streaming
`ChemEnv::load` change in this PR. The "before" column is the same commit with
that change stashed. Method: one process per measurement, peak RSS read from
`/proc/<pid>/status` `VmHWM`, wall time around the whole process, depth-0
search with `--target` equal to the stock's first entry (so a `routes_found: 1`
confirms the stock really was loaded and matched). No network.

Stocks are synthetic: every row is a distinct acyclic C/N/O chain, one row per
integer, so no row is a duplicate and none is rejected. Two widths were used
because identity length, not row count alone, drives memory: 15 characters
(close to this repo's own `data/building_blocks.smi`, mean 12.8) and 40
characters (closer to a drug-like ZINC catalog entry).

| stock | file | before: wall / peak RSS | after: wall / peak RSS |
|---|---:|---:|---:|
| 100k x 15 chars | 1.6 MB | — | 1.2 s / 12 MiB |
| 1M x 15 chars | 16 MB | — | 11.1 s / 108 MiB |
| 1M x 40 chars | 41 MB | 37.7 s / 178 MiB | 34.4 s / 141 MiB |
| 5M x 15 chars | 80 MB | **rejected: `resource_exhausted`** | 58.2 s / 420 MiB |

The 5M row is the blocker this issue describes: at 80 MB the file exceeded the
shared 64 MiB text cap and the load failed outright in 0.1 s. The 1M x 40 row
shows what streaming buys where the old path did work — 37 MiB less peak RSS,
which is the file buffer plus its UTF-8 copy no longer being held while the
identity set is built.

Compiled-snapshot path, same 1M x 40 stock:

| operation | wall time | peak RSS | artifact |
|---|---:|---:|---:|
| `stock compile` | 34.5 s | 276 MiB | 43 MB `.rstock` |
| `.rstock` load + depth-0 search | 0.65 s | 144 MiB | — |

### What this implies for a 17.4M-compound arm

Linear extrapolation from the 1M x 40 measurements (per row: 34.4 us,
148 bytes resident) to AiZynthFinder's 17,422,831-compound default ZINC stock:

| path | wall time | peak RSS |
|---|---:|---:|
| plain `.smi` load, every process | ~10 min | ~2.4 GiB |
| one-time `stock compile` | ~10 min | ~4.7 GiB |
| `.rstock` load, every process | ~11 s | ~2.4 GiB |

So the 17.4M matched-stock arm is within reach of an ordinary workstation, and
the binding constraint is the one-time compile at roughly 5 GiB, not the
per-search load. A benchmark arm should compile once and run searches against
the `.rstock`; the ~750 MB artifact that implies stays inside
`MAX_COMPILED_STOCK_BYTES`.

Caveats, stated because the extrapolation is doing real work here: these are
synthetic identities, so canonicalization cost per molecule is lower than for
ring-rich drug-like structures, the dedup rate of a real catalog is unknown and
reduces both figures, and allocator behaviour need not stay linear across a
17x jump. The numbers bound the order of magnitude, not the final figure. The
remaining #86 work (sourcing a structure-level ZINC corpus, licensing,
normalization, identity verification at full scale) is untouched by this.
