"""Tests for `renkin.validate_templates` (issue #296 item 5) -- running a
rule-set file through the same checks `renkin doctor templates` runs,
before a planning run loads it.

Runs against the actual **installed** `renkin` Python package, same
convention as `test_python_audit_route.py`. To run these:
`maturin develop --features python` (or install a built wheel) first.

The point of the binding is that a caller extracting or training its own
rules can find out whether a file is usable *before* planning with it, so
these tests pin the three answers a planning run cannot give: do the
lines load, is the generation provenance recorded, and are the loaded
rules concretely applicable.
"""

import json
import subprocess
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

GOOD = "# Source: USPTO-50k@1a2b3c\n[C:1][O:2]>>[C:1].[O:2]\t42\n"


def write(text):
    handle = tempfile.NamedTemporaryFile(
        "w", suffix=".smi", delete=False, encoding="utf-8"
    )
    handle.write(text)
    handle.close()
    return handle.name


def report(text):
    return json.loads(renkin.validate_templates(write(text)))


@requires_renkin_module
class ValidateTemplatesTests(unittest.TestCase):
    def test_well_formed_file_passes_every_check(self):
        result = report(GOOD)
        self.assertEqual(result["overall"], "pass")
        names = [c["name"] for c in result["checks"]]
        self.assertEqual(
            names, ["sha256", "source_header", "load_success", "concrete_application"]
        )
        self.assertTrue(
            any("sha256:" in c["message"] for c in result["checks"]),
            "the content hash has to be reported so a caller can record it",
        )

    def test_unrecorded_provenance_warns_without_failing(self):
        """A usable file with no '# Source:' header is a warning.

        Warning rather than failing matters: an unpinned rule set still
        plans, it just cannot be traced back to a dataset revision.
        """
        result = report("[C:1][O:2]>>[C:1].[O:2]\t42\n")
        self.assertEqual(result["overall"], "warn")
        header = next(c for c in result["checks"] if c["name"] == "source_header")
        self.assertEqual(header["severity"], "warn")

    def test_source_header_without_a_revision_warns(self):
        result = report("# Source: USPTO-50k\n[C:1][O:2]>>[C:1].[O:2]\n")
        header = next(c for c in result["checks"] if c["name"] == "source_header")
        self.assertEqual(header["severity"], "warn")
        self.assertIn("revision", header["message"])

    def test_empty_rule_set_fails(self):
        result = report("# Source: nothing@here\n")
        self.assertEqual(result["overall"], "fail")
        load = next(c for c in result["checks"] if c["name"] == "load_success")
        self.assertEqual(load["severity"], "fail")

    def test_unloadable_lines_are_counted_not_silently_dropped(self):
        result = report(GOOD + "this is not a smirks\n")
        load = next(c for c in result["checks"] if c["name"] == "load_success")
        self.assertEqual(load["severity"], "warn")
        self.assertIn("1/2", load["message"])

    def test_missing_file_raises(self):
        with self.assertRaises(ValueError):
            renkin.validate_templates("/nonexistent/templates.smi")

    def test_matches_the_cli_report_exactly(self):
        """The binding and `renkin doctor templates --output json` agree.

        This is the reason the checks were moved into the library: two
        implementations of "is this rule set usable" would eventually
        disagree, and a pipeline would trust the wrong one.
        """
        binary = REPO_ROOT / "target" / "debug" / "renkin"
        if not binary.exists():
            self.skipTest("needs a debug build of the renkin binary (cargo build)")
        path = write(GOOD)
        cli = subprocess.run(
            [str(binary), "doctor", "templates", "--templates", path, "--output", "json"],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(
            json.loads(renkin.validate_templates(path)), json.loads(cli.stdout)
        )


if __name__ == "__main__":
    unittest.main()
