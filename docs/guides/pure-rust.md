---
title: "Pure Rust: what it means in RENKIN and how it is enforced"
description: "RENKIN compiles no C, C++ or assembly in any build, including optional features. What the rule covers, where the platform's own C runtime sits outside it, and the CI check that keeps it true."
---

# Pure Rust

Pure Rust is RENKIN's concept, not a nice-to-have. `cargo build` is the whole
build story: no C or C++ compiler, no RDKit, no Boost, no CMake, no vendored
sources, on any platform RENKIN targets.

## The rule

**No crate RENKIN resolves may compile C, C++ or assembly, or link a library
of its own — including behind an optional Cargo feature, and including a
crate used only to produce a prebuilt binary or a wheel.**

A feature that is off by default is not an exception. Someone enabling it
gets a build that needs a C toolchain, and that is the thing this project
says you do not need. The rule applies to every crate in the workspace
(`renkin`, `renkin-forward`, `renkin-kg`, `renkin-verify`) and to the
standalone tools under `tools/`.

Consequences worth naming, because each has already come up:

- `chematic`'s `native-inchi` feature compiles the IUPAC InChI C sources.
  RENKIN enables `inchi` (pure Rust) and never `native-inchi`.
- ONNX inference, matrix-multiply kernels and similar numeric crates
  typically ship hand-written assembly behind a `cc` build script. RENKIN
  carries no ONNX runtime: the optional `nn-scoring` feature and its
  `--scorer` flag were removed in v1.0.20 for exactly this reason.
- Alternative allocators (mimalloc, jemalloc) are C. A measured speedup is
  not a reason to take one.
- A pure-Rust reimplementation is the accepted answer when a model format
  must be read at all. `src/reranker.rs` reads LightGBM's text dump itself
  rather than binding the LightGBM C++ library.

## What sits outside the rule

The rule is about what RENKIN's build compiles, not about the machine it
runs on:

- **The platform's C runtime.** Every Rust program links one: glibc or musl
  on Linux, the system libraries on macOS and Windows. `libc` declares those
  interfaces; it compiles nothing. Release binaries for `*-linux-musl` are
  statically linked, those for `*-linux-gnu` need glibc 2.35 or newer.
- **CPython, behind PyO3.** The Python wheel is an extension module for an
  interpreter the user already has. PyO3 builds no C.
- **`*-sys` declaration crates** such as `js-sys`, `linux-raw-sys` and
  `windows-sys`. Despite the name they are Rust-only declarations of
  platform interfaces, with no C sources and no build script that compiles
  any.
- **Development and benchmarking scripts** under `scripts/`, which are
  Python and are never part of a build, a wheel or a published crate. They
  may use RDKit, PyTorch or anything else; nothing RENKIN ships depends on
  them.

WASM builds are unaffected by all of this: they use
`--no-default-features` and link no platform C runtime at all.

## How it is enforced

```bash
python3 scripts/check_pure_rust.py
```

It reads the *resolved* dependency graph of `cargo metadata --all-features`
and fails when a native-code build driver (`cc`, `cmake`, `bindgen`,
`nasm-rs`, `cxx-build`, `vcpkg`) appears anywhere in it, or when a crate
declares a `links` key that is not a known metadata channel or the user's own
interpreter. Because it reads the resolved graph rather than the manifests,
an optional native dependency shows up the moment something enables it, and
not before. It takes well under a second and needs no build.

CI runs it on every pull request, once per manifest, in the `pure-rust` job
of `.github/workflows/ci.yml`. A dependency bump that quietly adds a C
build script fails there.

If a genuinely pure-Rust crate trips the heuristic — a new build-script
metadata channel, say — allow it by name in `ALLOWED_LINKS` in that script,
with a comment giving the reason, and add it to the list above. Do not
broaden the check itself.
