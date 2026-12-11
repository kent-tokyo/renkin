"""Tests for `scripts/build_rule_set_manifest.py` (issue #296 item 5).

The manifest's job is to say which sidecar belongs to which template file
and where both came from, so these tests concentrate on the mismatches it
must refuse to write: a sidecar generated from another template file, an
extraction manifest describing another corpus, and a curated corpus that
is not the one extraction read. Each of those would otherwise surface
much later -- at best as a `renkin doctor rule-set` failure, at worst as a
rule set that plans while claiming provenance it does not have.
"""

import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_rule_set_manifest as brsm  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]

TEMPLATES = (
    "# Source: curated.smi@sha256:abc\n"
    "[C:1]-[C:2](=[O:3])-[NH:6]-[C:5]>>[C:1]-[C:2](=[O:3])-[OH:4].[C:5]-[NH2:6]\t7\n"
)


def sha256_text(text):
    return hashlib.sha256(text.encode()).hexdigest()


class CountTemplateLinesTests(unittest.TestCase):
    def test_comments_and_blanks_do_not_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "t.smi"
            path.write_text("# header\n\nA>>B\t1\nC>>D\t2\n")
            self.assertEqual(brsm.count_template_lines(path), 2)


class RelativeToManifestTests(unittest.TestCase):
    def test_a_file_under_the_manifest_directory_is_relative(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "sub").mkdir()
            target = tmp / "sub" / "templates.smi"
            target.write_text("x")
            self.assertEqual(
                brsm.relative_to_manifest(target, tmp), str(Path("sub/templates.smi"))
            )

    def test_a_file_outside_it_is_absolute_rather_than_a_dotdot_chain(self):
        """A rule set reaching outside its own directory is not
        relocatable; an absolute path says so instead of implying it is."""
        with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
            target = Path(a) / "templates.smi"
            target.write_text("x")
            written = brsm.relative_to_manifest(target, Path(b))
            self.assertTrue(Path(written).is_absolute())
            self.assertNotIn("..", written)


class BuildTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.templates = self.tmp / "templates.smi"
        self.templates.write_text(TEMPLATES)
        self.templates_sha = sha256_text(TEMPLATES)

    def sidecar(self, template_file_sha256=None):
        path = self.tmp / "sidecar.json"
        path.write_text(
            json.dumps(
                {
                    "schema_version": 2,
                    "template_file_sha256": template_file_sha256 or self.templates_sha,
                    "intent_counts": {"non_ring": 1},
                    "templates": {"smirks-sha256:x": {}},
                }
            )
        )
        return path

    def build(self, **overrides):
        kwargs = dict(
            rule_set_id="mine-v1",
            templates_path=self.templates,
            sidecar_path=None,
            extraction_manifest=None,
            curation_manifest=None,
            reranker_model_path=None,
            manifest_dir=self.tmp,
            renkin_version="1.2.3",
        )
        kwargs.update(overrides)
        return brsm.build(**kwargs)

    def test_templates_are_pinned_by_hash_and_line_count(self):
        manifest = self.build()
        self.assertEqual(manifest["schema_version"], brsm.SCHEMA_VERSION)
        self.assertEqual(manifest["templates"]["sha256"], self.templates_sha)
        self.assertEqual(manifest["templates"]["line_count"], 1)
        self.assertEqual(manifest["templates"]["path"], "templates.smi")

    def test_a_matching_sidecar_is_recorded_with_its_own_hash(self):
        manifest = self.build(sidecar_path=self.sidecar())
        block = manifest["ring_context_sidecar"]
        self.assertEqual(block["template_file_sha256"], self.templates_sha)
        self.assertEqual(block["template_count"], 1)
        self.assertEqual(block["intent_counts"], {"non_ring": 1})

    def test_a_sidecar_from_another_template_file_is_refused(self):
        with self.assertRaises(SystemExit) as caught:
            self.build(sidecar_path=self.sidecar(template_file_sha256="0" * 64))
        self.assertIn("Regenerate the sidecar", str(caught.exception))

    def test_no_sidecar_is_allowed_and_recorded_as_absent(self):
        """A rule set without a sidecar is legitimate -- it just cannot be
        guarded, which `renkin doctor rule-set` warns about."""
        self.assertIsNone(self.build()["ring_context_sidecar"])

    def test_an_extraction_manifest_for_another_template_file_is_refused(self):
        with self.assertRaises(SystemExit) as caught:
            self.build(
                extraction_manifest={
                    "output_sha256": "0" * 64,
                    "source": {"kind": "local_reactions_file", "sha256": "abc"},
                }
            )
        self.assertIn("does not describe this template file", str(caught.exception))

    def test_the_corpus_comes_from_the_extraction_manifest(self):
        manifest = self.build(
            extraction_manifest={
                "output_sha256": self.templates_sha,
                "source": {"kind": "local_reactions_file", "path": "c.smi", "sha256": "abc"},
                "reactant_radius": 1,
                "reaction_count": 2,
            }
        )
        self.assertEqual(manifest["corpus"]["sha256"], "abc")
        self.assertEqual(manifest["extraction"]["reactant_radius"], 1)

    def test_curation_supplies_the_corpus_when_extraction_did_not(self):
        manifest = self.build(
            curation_manifest={
                "input": {"path": "raw.smi", "sha256": "raw-hash"},
                "input_row_count": 10,
                "output_row_count": 4,
                "rejects": {"duplicate": 6},
                "output": {"sha256": "curated-hash"},
            }
        )
        self.assertEqual(manifest["corpus"]["sha256"], "raw-hash")
        self.assertEqual(manifest["curation"]["output_row_count"], 4)

    def test_stages_describing_different_corpora_are_refused(self):
        """Curation's output and extraction's input must be the same file,
        or the two manifests are not one pipeline run."""
        with self.assertRaises(SystemExit) as caught:
            self.build(
                extraction_manifest={
                    "output_sha256": self.templates_sha,
                    "source": {"kind": "local_reactions_file", "sha256": "extracted-from"},
                },
                curation_manifest={"output": {"sha256": "curated-to"}},
            )
        self.assertIn("do not describe one pipeline run", str(caught.exception))

    def test_a_reranker_is_recorded_by_hash(self):
        model = self.tmp / "model.txt"
        model.write_text("tree")
        manifest = self.build(reranker_model_path=model)
        self.assertEqual(manifest["reranker"]["sha256"], sha256_text("tree"))


class CommandLineTests(unittest.TestCase):
    def test_end_to_end_writes_a_manifest_the_doctor_accepts(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            templates = tmp / "templates.smi"
            templates.write_text(TEMPLATES)
            output = tmp / "rule_set.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(REPO_ROOT / "scripts" / "build_rule_set_manifest.py"),
                    "--rule-set-id", "cli-v1",
                    "--templates", str(templates),
                    "--output", str(output),
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn("renkin doctor rule-set", result.stdout)
            manifest = json.loads(output.read_text())
            self.assertEqual(manifest["rule_set_id"], "cli-v1")

            binary = REPO_ROOT / "target" / "debug" / "renkin"
            if not binary.exists():
                self.skipTest("needs a debug build of the renkin binary (cargo build)")
            doctor = subprocess.run(
                [str(binary), "doctor", "rule-set", "--manifest", str(output),
                 "--output", "json"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(doctor.returncode, 0, doctor.stderr)
            report = json.loads(doctor.stdout)
            # No sidecar and no recorded corpus: warnings, not failures.
            self.assertEqual(report["overall"], "warn")
            self.assertEqual(report["rule_set_id"], "cli-v1")

    def test_a_missing_template_file_is_an_invocation_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            result = subprocess.run(
                [
                    sys.executable,
                    str(REPO_ROOT / "scripts" / "build_rule_set_manifest.py"),
                    "--rule-set-id", "x",
                    "--templates", str(Path(tmp) / "absent.smi"),
                    "--output", str(Path(tmp) / "out.json"),
                ],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("is not a file", result.stderr)


if __name__ == "__main__":
    unittest.main()
