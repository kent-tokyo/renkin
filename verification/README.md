# Verification

Status: **experimental**. Not a shipped package, and no shipped crate depends
on anything here. Builds, CLI, Python and WASM outputs are unaffected.

What is covered:

- the audit verdict for each policy (`derive_status` and the flags fed to it,
  `src/bridge/audit.rs`), AU01 to AU08;
- the rollup of step validation statuses (`aggregate_route`,
  `src/validation/mod.rs`), VA01 to VA06.

[`specs/`](specs/README.md) states the claims, assumptions and limits.

## What "proved" means here

The theorems are about **models** written in AnTT, the proof checker of
[Rattle](https://github.com/anthropics/rattle). The Rattle compiler is not
used, so no theorem is about the Rust code. The Rust output is judged by the
models on generated inputs:

- `crates/renkin-verify` calls RENKIN's public API and writes the inputs and
  results as an AnTT module. It covers every step list up to 6 steps, random
  longer ones, and random audits that reach all 12 combinations of policy,
  failure and not_evaluable.
- `src/validation/mod.rs` also has a plain Rust test over every step list up to
  12 steps.
- `rattle/mutate.py` puts wrong steps into the Rust sources; each must be
  caught.

Rattle is a research preview: it is not maintained, has known holes and is not
security audited. The setup follows chematic's `formal/rattle`, at the same
Rattle commit.

## Layout

| Path | Content |
| --- | --- |
| `rattle/antt/src/` | Models (`Audit`, `Validation`), frozen statements (`Statements`), case judge (`Check`) |
| `rattle/*.sh`, `rattle/mutate.py` | Build the checker, check proofs, differential and mutation tests |
| `specs/` | Machine-readable property catalogue |
| `scripts/check_specs.py` | Keeps the catalogue and the statements in step |
| `fixtures/` | Shared test data (none yet) |

## Running

x86-64 Linux. `setup.sh` builds AnTT once (about 17 minutes, several GiB of
memory).

```sh
verification/rattle/setup.sh   # or set RATTLE_DIR to a Rattle checkout with AnTT built
verification/rattle/run.sh     # RATTLE_MUTANT=0 skips the mutation check
python3 verification/scripts/check_specs.py
```
