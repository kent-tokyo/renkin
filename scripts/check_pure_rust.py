#!/usr/bin/env python3
"""Fail if anything in the dependency graph would build C, C++ or assembly.

Pure Rust is this project's concept (docs/guides/pure-rust.md): no crate
RENKIN resolves -- including behind an optional Cargo feature -- may compile
native code or link a C library of its own. This reads the resolved
dependency graph of `cargo metadata --all-features` and fails when it finds

  * a native-code build driver in the graph (`cc`, `cmake`, `bindgen`,
    `nasm-rs`, `cxx-build`, `vcpkg`) -- a crate pulls one in precisely to
    compile C/C++/assembly in its build script, or
  * a `links` key naming a library this project would have to build or
    bundle.

It reads the *resolved* graph, not the manifests, so an optional native
dependency that stays switched off (chematic's `native-inchi`, which
compiles the IUPAC InChI C sources) is correctly reported as absent while it
stays that way, and appears the moment something enables it.

What this deliberately does not flag: the platform's own C runtime and
interpreters, which every Rust program links and which no dependency builds
-- `libc`'s declarations, CPython behind PyO3 (`links=python`), and the
Rust-only FFI declaration crates (`*-sys` crates such as `js-sys`,
`linux-raw-sys`, `windows-sys` ship no C).

Run: python3 scripts/check_pure_rust.py [--manifest-path Cargo.toml]
Exit status 0 when the graph is pure Rust, 1 otherwise.
"""

import argparse
import json
import subprocess
import sys

NATIVE_BUILD_DRIVERS = frozenset(
    {"cc", "cmake", "bindgen", "nasm-rs", "cxx-build", "vcpkg"}
)

# `links` keys that name no library this project builds or bundles: a
# build-script metadata channel between pure-Rust crates, or an interpreter
# the user already has. Add an entry only with a reason.
ALLOWED_LINKS = frozenset(
    {
        "rayon-core",  # rayon's own build-script metadata channel
        "wasm_bindgen",  # wasm-bindgen's version-compatibility channel
        "pyo3-python",  # the user's CPython, found at build time
        "python",  # ditto (pyo3-ffi)
    }
)


def metadata(manifest_path: str) -> dict:
    out = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--all-features",
            "--manifest-path",
            manifest_path,
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(out.stdout)


def findings(meta: dict) -> list:
    """Every reason the resolved graph is not pure Rust, as report lines."""
    resolved = {node["id"] for node in meta["resolve"]["nodes"]}
    by_id = {package["id"]: package for package in meta["packages"]}
    found = []
    for package_id in sorted(resolved):
        package = by_id.get(package_id)
        if package is None:
            continue
        name, version = package["name"], package["version"]
        if name in NATIVE_BUILD_DRIVERS:
            dependents = sorted(
                {
                    by_id[node["id"]]["name"]
                    for node in meta["resolve"]["nodes"]
                    if node["id"] in by_id
                    for dep in node["deps"]
                    if dep["name"].replace("-", "_") == name.replace("-", "_")
                    and any(kind["kind"] == "build" for kind in dep.get("dep_kinds", []))
                }
            )
            via = f" (pulled in by {', '.join(dependents)})" if dependents else ""
            found.append(f"{name} {version}: native-code build driver in the graph{via}")
        links = package.get("links")
        if links and links not in ALLOWED_LINKS:
            found.append(f"{name} {version}: links={links}")
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest-path", default="Cargo.toml")
    args = parser.parse_args()

    found = findings(metadata(args.manifest_path))
    if found:
        print("Not pure Rust -- the resolved dependency graph builds or links native code:")
        for line in found:
            print(f"  - {line}")
        print(
            "\nSee docs/guides/pure-rust.md. If a dependency is genuinely pure "
            "Rust and only the heuristic above misfires, allow it there and in "
            "this script, with a reason."
        )
        return 1
    print("OK: nothing in the resolved graph builds C, C++ or assembly (--all-features).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
