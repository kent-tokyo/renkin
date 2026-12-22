"""Tests for `renkin.audit_route_file` / `renkin.read_route_text`
(`python/renkin/route_file.py`) -- the pure-Python path-taking wrapper
around the unchanged string API `renkin.audit_route_report`.

Two layers, deliberately split:

* The `read_route_text` tests need no compiled extension at all -- they
  load `route_file.py` straight from the checkout (same
  `importlib.util.spec_from_file_location` pattern as
  `test_python_audit_report.py`'s `_load_local_audit_report_module`), so
  they run in CI jobs that have no `renkin` wheel installed, against the
  *real* committed `aizynthcli` fixtures including the gzipped batch
  export.
* The `audit_route_file` tests need the wheel (they call into the Rust
  audit pipeline) and skip without it, same `requires_renkin_module`
  convention as the sibling Python test files.

The core correctness gate is `test_gzip_and_plain_audit_identically`: the
whole point of this module is that a path-taking caller gets exactly what
a string-taking caller gets, so auditing a real `.json.gz` batch export
must produce a report identical to auditing its decompressed text through
`audit_route_report` -- `audit_manifest.input_sha256` included, since that
hashes the decompressed text rather than the on-disk encoding.
"""

import dataclasses
import gzip
import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

try:
    import renkin

    RENKIN_IMPORTABLE = True
except ImportError:
    RENKIN_IMPORTABLE = False

requires_renkin_module = unittest.skipUnless(
    RENKIN_IMPORTABLE,
    "requires an installed renkin Python package (maturin develop / pip install a built wheel)",
)

REPO_ROOT = Path(__file__).resolve().parent.parent.parent

AZF_DIR = REPO_ROOT / "tests" / "fixtures" / "aizynthfinder" / "v4.4.1"
AZF_SINGLE = AZF_DIR / "single_trees.json"
AZF_BATCH_GZ = AZF_DIR / "batch_output.json.gz"
STOCK = REPO_ROOT / "data" / "building_blocks.smi"


def _load_local_route_file_module():
    """Load the pure-Python wrapper without requiring a built extension."""
    module_name = "renkin_route_file_source_test"
    spec = importlib.util.spec_from_file_location(
        module_name, REPO_ROOT / "python" / "renkin" / "route_file.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[module_name] = module
    spec.loader.exec_module(module)
    return module


route_file_module = _load_local_route_file_module()


class ReadRouteTextTest(unittest.TestCase):
    def test_reads_plain_fixture_bytes_for_bytes(self):
        text = route_file_module.read_route_text(AZF_SINGLE)
        self.assertEqual(text, AZF_SINGLE.read_text(encoding="utf-8"))
        # Real AiZynthFinder single-target export shape, not a stub.
        self.assertEqual(json.loads(text)[0]["type"], "mol")

    def test_decompresses_real_gzipped_batch_export(self):
        text = route_file_module.read_route_text(AZF_BATCH_GZ)
        self.assertEqual(text, gzip.decompress(AZF_BATCH_GZ.read_bytes()).decode("utf-8"))
        # aizynthcli batch output is a Pandas-style table, not a tree list.
        self.assertIn("schema", json.loads(text))

    def test_gzip_detected_by_content_not_extension(self):
        """A gzipped file named `.json`, and plain JSON named `.json.gz`,
        both read correctly -- nothing enforces the extension matches the
        bytes, in either direction, so the magic bytes decide."""
        plain = AZF_SINGLE.read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as tmp:
            misnamed_gz = Path(tmp) / "actually_gzip.json"
            misnamed_gz.write_bytes(gzip.compress(plain.encode("utf-8")))
            self.assertEqual(route_file_module.read_route_text(misnamed_gz), plain)

            misnamed_plain = Path(tmp) / "actually_plain.json.gz"
            misnamed_plain.write_text(plain, encoding="utf-8")
            self.assertEqual(route_file_module.read_route_text(misnamed_plain), plain)

    def test_rejects_corrupt_gzip(self):
        with tempfile.TemporaryDirectory() as tmp:
            corrupt = Path(tmp) / "truncated.json.gz"
            corrupt.write_bytes(gzip.compress(b'[{"type": "mol"}]')[:12])
            with self.assertRaises(ValueError) as ctx:
                route_file_module.read_route_text(corrupt)
            self.assertIn("gzip-decompress", str(ctx.exception))

    def test_rejects_non_utf8(self):
        with tempfile.TemporaryDirectory() as tmp:
            bad = Path(tmp) / "latin1.json"
            bad.write_bytes(b'["\xff\xfe"]')
            with self.assertRaises(ValueError) as ctx:
                route_file_module.read_route_text(bad)
            self.assertIn("not valid UTF-8", str(ctx.exception))

    def test_rejects_directory(self):
        with self.assertRaises((ValueError, OSError)):
            route_file_module.read_route_text(AZF_DIR)

    @unittest.skipUnless(hasattr(os, "O_NOFOLLOW"), "needs O_NOFOLLOW")
    def test_rejects_symlink(self):
        with tempfile.TemporaryDirectory() as tmp:
            link = Path(tmp) / "link.json"
            try:
                os.symlink(AZF_SINGLE, link)
            except (OSError, NotImplementedError) as exc:  # pragma: no cover
                self.skipTest("cannot create symlinks here: {}".format(exc))
            with self.assertRaises(OSError):
                route_file_module.read_route_text(link)

    def test_rejects_oversized_input(self):
        """Same ceiling the CLI applies, checked by shrinking the limit
        rather than writing a 64 MiB file."""
        original = route_file_module.MAX_AUDIT_INPUT_BYTES
        route_file_module.MAX_AUDIT_INPUT_BYTES = 8
        try:
            with self.assertRaises(ValueError) as ctx:
                route_file_module.read_route_text(AZF_SINGLE)
            self.assertIn("resource_exhausted", str(ctx.exception))
        finally:
            route_file_module.MAX_AUDIT_INPUT_BYTES = original

    def test_rejects_oversized_decompressed_input(self):
        """A small, highly compressible file must not expand without
        bound -- the ceiling applies after decompression too."""
        original = route_file_module.MAX_AUDIT_INPUT_BYTES
        with tempfile.TemporaryDirectory() as tmp:
            bomb = Path(tmp) / "expands.json.gz"
            bomb.write_bytes(gzip.compress(b"[" + b" " * 4096 + b"]"))
            route_file_module.MAX_AUDIT_INPUT_BYTES = 1024
            try:
                with self.assertRaises(ValueError) as ctx:
                    route_file_module.read_route_text(bomb)
                self.assertIn("resource_exhausted", str(ctx.exception))
                self.assertIn("decompressed", str(ctx.exception))
            finally:
                route_file_module.MAX_AUDIT_INPUT_BYTES = original

    def test_input_byte_limit_matches_the_cli(self):
        """The limit is mirrored from `MAX_AUDIT_INPUT_BYTES` in
        `src/cli/audit_route.rs`; assert against that source, so a change on either
        side fails here instead of drifting silently."""
        main_rs = (REPO_ROOT / "src" / "cli" / "audit_route.rs").read_text(encoding="utf-8")
        self.assertIn(
            "const MAX_AUDIT_INPUT_BYTES: u64 = 64 * 1024 * 1024;",
            main_rs,
            "src/cli/audit_route.rs's audit-input ceiling changed -- update "
            "python/renkin/route_file.py's MAX_AUDIT_INPUT_BYTES to match",
        )
        self.assertEqual(route_file_module.MAX_AUDIT_INPUT_BYTES, 64 * 1024 * 1024)


@requires_renkin_module
class AuditRouteFileTest(unittest.TestCase):
    def test_audits_real_aizynthfinder_single_export_without_stock(self):
        report = renkin.audit_route_file(AZF_SINGLE, format="aizynthfinder")
        self.assertEqual(report.source_format, "aizynthfinder")
        self.assertEqual(report.summary.routes_total, len(report.routes))
        self.assertGreater(report.summary.routes_total, 0)
        # No stock configured: stock checks must report not-evaluable,
        # never a silent pass.
        for route in report.routes:
            self.assertEqual(route.stock_validation.status, "not_evaluable")

    def test_format_auto_detects_aizynthfinder(self):
        explicit = renkin.audit_route_file(AZF_SINGLE, format="aizynthfinder")
        detected = renkin.audit_route_file(AZF_SINGLE)
        self.assertEqual(dataclasses.asdict(detected), dataclasses.asdict(explicit))

    def test_gzip_and_plain_audit_identically(self):
        """The whole contract of this module: a path-taking caller gets
        exactly what a string-taking caller gets, and the on-disk
        encoding is invisible to the report (including
        `audit_manifest.input_sha256`)."""
        from_path = renkin.audit_route_file(AZF_BATCH_GZ, format="aizynthfinder")
        from_text = renkin.audit_route_report(
            gzip.decompress(AZF_BATCH_GZ.read_bytes()).decode("utf-8"),
            format="aizynthfinder",
        )
        self.assertEqual(dataclasses.asdict(from_path), dataclasses.asdict(from_text))

    @unittest.skipUnless(STOCK.exists(), "needs data/building_blocks.smi from the checkout")
    def test_stock_path_matches_passing_stock_text(self):
        from_path = renkin.audit_route_file(
            AZF_SINGLE, format="aizynthfinder", stock_path=STOCK
        )
        from_text = renkin.audit_route_report(
            AZF_SINGLE.read_text(encoding="utf-8"),
            format="aizynthfinder",
            stock_text=STOCK.read_text(encoding="utf-8"),
        )
        self.assertEqual(dataclasses.asdict(from_path), dataclasses.asdict(from_text))
        for route in from_path.routes:
            self.assertNotEqual(route.stock_validation.status, "not_evaluable")

    def test_policy_is_forwarded(self):
        for policy in ("informational", "standard", "strict"):
            with self.subTest(policy=policy):
                from_path = renkin.audit_route_file(
                    AZF_SINGLE, format="aizynthfinder", policy=policy
                )
                self.assertEqual(from_path.audit_manifest.policy, policy)

    def test_invalid_format_raises(self):
        with self.assertRaises(ValueError):
            renkin.audit_route_file(AZF_SINGLE, format="not-a-planner")

    def test_missing_file_raises_oserror(self):
        with self.assertRaises(OSError):
            renkin.audit_route_file(AZF_DIR / "does_not_exist.json")


if __name__ == "__main__":
    unittest.main()
