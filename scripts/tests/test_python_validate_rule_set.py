"""Tests for `renkin.validate_rule_set` and `find_routes(rule_set_path=...)`
(issue #296 item 5) -- a rule set as one hash-verified unit: a template
corpus plus the ring-context sidecar generated for it.

Runs against the actual **installed** `renkin` Python package, same
convention as `test_python_validate_templates.py`. To run these:
`maturin develop --features python` (or install a built wheel) first.

What these pin is the fail-closed part. A manifest is a claim about files
on disk; if the files can drift from the claim without anyone noticing,
the manifest is worse than nothing, because a route would carry
provenance it cannot support. So a mismatch has to stop a planning run,
not warn.
"""

import hashlib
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

SMIRKS = "[C:1]-[C:2](=[O:3])-[NH:6]-[C:5]>>[C:1]-[C:2](=[O:3])-[OH:4].[C:5]-[NH2:6]"
TEMPLATES = f"# Source: curated.smi@sha256:abc\n{SMIRKS}\t7\n"


def sha256_text(text):
    return hashlib.sha256(text.encode()).hexdigest()


def template_id(smirks):
    """`src/chem_env/rules.rs`'s own scheme, which the sidecar is keyed by."""
    return "smirks-sha256:" + hashlib.sha256(smirks.strip().encode()).hexdigest()


def write_rule_set(directory, with_sidecar=True, templates_text=TEMPLATES):
    """A complete, consistent rule set on disk; returns the manifest path."""
    directory = Path(directory)
    templates = directory / "templates.smi"
    templates.write_text(templates_text)
    templates_sha = sha256_text(templates_text)

    sidecar_block = None
    if with_sidecar:
        sidecar = directory / "sidecar.json"
        sidecar_text = json.dumps(
            {
                "schema_version": 2,
                "template_file_sha256": templates_sha,
                "templates": {
                    template_id(SMIRKS): {
                        "smirks_sha256": template_id(SMIRKS),
                        "simplified_smirks": SMIRKS,
                        "count": 7,
                        "source_occurrences_matched": 7,
                        # LHS-minus-RHS for this template. The guard
                        # re-derives these and refuses a sidecar that
                        # disagrees, so the fixture has to be honest.
                        "changed_bonds": [
                            {
                                "map_a": 2,
                                "map_b": 6,
                                "operation": "delete",
                                "intent": "non_ring",
                                "ring_observations": 0,
                                "non_ring_observations": 7,
                                "ambiguous_observations": 0,
                                "unknown_observations": 0,
                            }
                        ],
                    }
                },
            }
        )
        sidecar.write_text(sidecar_text)
        sidecar_block = {
            "path": "sidecar.json",
            "sha256": sha256_text(sidecar_text),
            "template_file_sha256": templates_sha,
            "schema_version": 2,
            "template_count": 1,
        }

    manifest = directory / "rule_set.json"
    manifest.write_text(
        json.dumps(
            {
                "schema_version": 1,
                "rule_set_id": "test-rules",
                "templates": {
                    "path": "templates.smi",
                    "sha256": templates_sha,
                    "line_count": 1,
                },
                "ring_context_sidecar": sidecar_block,
                "corpus": {
                    "kind": "local_reactions_file",
                    "path": "curated.smi",
                    "sha256": "abc",
                },
            }
        )
    )
    return manifest


@requires_renkin_module
class ValidateRuleSetTests(unittest.TestCase):
    def test_a_consistent_rule_set_passes_every_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = json.loads(renkin.validate_rule_set(str(write_rule_set(tmp))))
        self.assertEqual(report["overall"], "pass", report["checks"])
        self.assertEqual(report["rule_set_id"], "test-rules")
        names = [c["name"] for c in report["checks"]]
        self.assertEqual(
            names,
            ["schema_version", "templates_sha256", "ring_context_sidecar",
             "corpus_provenance"],
        )

    def test_the_template_report_is_nested_not_reimplemented(self):
        """A rule set's templates are validated by the same checks
        `validate_templates` runs, so the two surfaces cannot disagree
        about whether a file is usable."""
        with tempfile.TemporaryDirectory() as tmp:
            manifest = write_rule_set(tmp)
            report = json.loads(renkin.validate_rule_set(str(manifest)))
            nested = report["templates"]
            direct = json.loads(
                renkin.validate_templates(str(Path(tmp) / "templates.smi"))
            )
        self.assertEqual(nested["checks"], direct["checks"])

    def test_a_rule_set_without_a_sidecar_warns(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = json.loads(
                renkin.validate_rule_set(str(write_rule_set(tmp, with_sidecar=False)))
            )
        self.assertEqual(report["overall"], "warn")
        sidecar = next(
            c for c in report["checks"] if c["name"] == "ring_context_sidecar"
        )
        self.assertEqual(sidecar["severity"], "warn")
        self.assertIn("issue #72", sidecar["message"])

    def test_an_edited_template_file_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest = write_rule_set(tmp)
            templates = Path(tmp) / "templates.smi"
            templates.write_text(templates.read_text() + "# edited after the manifest\n")
            report = json.loads(renkin.validate_rule_set(str(manifest)))
        self.assertEqual(report["overall"], "fail")
        check = next(c for c in report["checks"] if c["name"] == "templates_sha256")
        self.assertEqual(check["severity"], "fail")

    def test_a_missing_manifest_raises(self):
        with self.assertRaises(ValueError):
            renkin.validate_rule_set("/nonexistent/rule_set.json")

    def test_a_manifest_that_is_not_json_raises(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "rule_set.json"
            path.write_text("not json")
            with self.assertRaises(ValueError):
                renkin.validate_rule_set(str(path))

    def test_matches_the_cli_report_exactly(self):
        binary = REPO_ROOT / "target" / "debug" / "renkin"
        if not binary.exists():
            self.skipTest("needs a debug build of the renkin binary (cargo build)")
        with tempfile.TemporaryDirectory() as tmp:
            manifest = str(write_rule_set(tmp))
            cli = subprocess.run(
                [str(binary), "doctor", "rule-set", "--manifest", manifest,
                 "--output", "json"],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertEqual(
                json.loads(renkin.validate_rule_set(manifest)), json.loads(cli.stdout)
            )


@requires_renkin_module
class FindRoutesRuleSetTests(unittest.TestCase):
    def test_a_rule_set_plans_and_its_rules_are_loaded(self):
        with tempfile.TemporaryDirectory() as tmp:
            result = json.loads(
                renkin.find_routes(
                    "CC(=O)NC",
                    depth=2,
                    rule_set_path=str(write_rule_set(tmp)),
                    building_blocks=["CC(=O)O", "CN"],
                )
            )
        self.assertEqual(result["target"], "CC(=O)NC")
        self.assertIn("routes", result)

    def test_a_broken_rule_set_refuses_to_plan(self):
        """Fail-closed: a manifest whose files have drifted must stop the
        run, not plan with whatever is on disk."""
        with tempfile.TemporaryDirectory() as tmp:
            manifest = write_rule_set(tmp)
            templates = Path(tmp) / "templates.smi"
            templates.write_text(templates.read_text() + "# edited\n")
            with self.assertRaises(ValueError) as caught:
                renkin.find_routes("CC(=O)NC", depth=2, rule_set_path=str(manifest))
        self.assertIn("templates_sha256", str(caught.exception))

    def test_rule_set_path_and_templates_path_are_mutually_exclusive(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest = write_rule_set(tmp)
            with self.assertRaises(ValueError) as caught:
                renkin.find_routes(
                    "CC(=O)NC",
                    depth=2,
                    rule_set_path=str(manifest),
                    templates_path=str(Path(tmp) / "templates.smi"),
                )
        self.assertIn("not both", str(caught.exception))

    def test_an_explicit_disabled_policy_still_wins_over_the_rule_sets_default(self):
        """A rule set with a sidecar turns the guard on by default. The
        explicit opt-out has to keep working, or reproduction runs of the
        unguarded arm become impossible."""
        with tempfile.TemporaryDirectory() as tmp:
            result = json.loads(
                renkin.find_routes(
                    "CC(=O)NC",
                    depth=2,
                    rule_set_path=str(write_rule_set(tmp)),
                    ring_context_policy="disabled",
                    building_blocks=["CC(=O)O", "CN"],
                )
            )
        self.assertIn("routes", result)


if __name__ == "__main__":
    unittest.main()
