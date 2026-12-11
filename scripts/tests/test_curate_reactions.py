"""Tests for `scripts/curate_reactions.py` (issue #296 item 5, stage 0).

The stage exists because the extractor could only say *how many* reactions
it failed on, never why -- so these tests pin the per-reason accounting as
much as the filtering itself. The pure-text helpers run everywhere; the
chemistry-dependent ones need rdkit (CI's reranker-tests job installs it).
"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import curate_reactions as cr  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parents[2]

requires_rdkit = unittest.skipUnless(cr.HAVE_RDKIT, "requires rdkit (pip install rdkit)")

AMIDE = "[CH3:1][C:2](=[O:3])[OH:4].[NH2:5][CH3:6]>>[CH3:1][C:2](=[O:3])[NH:5][CH3:6]"
AMIDE_ETHYL = (
    "[CH3:1][C:2](=[O:3])[OH:4].[NH2:5][CH2:6][CH3:7]"
    ">>[CH3:1][C:2](=[O:3])[NH:5][CH2:6][CH3:7]"
)


class SplitTopLevelTests(unittest.TestCase):
    def test_splits_fragments(self):
        self.assertEqual(cr.split_top_level("CCO.CC"), ["CCO", "CC"])

    def test_a_dot_inside_a_bracket_atom_is_not_a_separator(self):
        self.assertEqual(cr.split_top_level("[C:1]"), ["[C:1]"])

    def test_a_dot_inside_a_branch_is_not_a_separator(self):
        self.assertEqual(cr.split_top_level("C(C.C)C"), ["C(C.C)C"])

    def test_empty_fragments_are_dropped(self):
        self.assertEqual(cr.split_top_level("CCO..CC"), ["CCO", "CC"])


class ParseReactionLineTests(unittest.TestCase):
    def test_reads_only_the_first_tab_column(self):
        self.assertEqual(cr.parse_reaction_line("A>>B\tid-7\tnote"), ("A", "B"))

    def test_comments_and_blanks_are_not_rows(self):
        self.assertIsNone(cr.parse_reaction_line("# comment"))
        self.assertIsNone(cr.parse_reaction_line("   "))

    def test_a_line_without_an_arrow_is_not_a_row(self):
        self.assertIsNone(cr.parse_reaction_line("just some text"))

    def test_an_empty_side_is_not_a_row(self):
        self.assertIsNone(cr.parse_reaction_line(">>B"))
        self.assertIsNone(cr.parse_reaction_line("A>>"))

    def test_two_arrows_are_not_a_row(self):
        self.assertIsNone(cr.parse_reaction_line("A>>B>>C"))


class RenderOutputTests(unittest.TestCase):
    def test_header_records_the_input_and_its_hash(self):
        text = cr.render_output(["A>>B"], "raw.smi", "deadbeef")
        self.assertIn("# Source: raw.smi@sha256:deadbeef", text)
        self.assertTrue(text.endswith("A>>B\n"))

    def test_both_consumers_skip_every_header_line(self):
        """The curated file is read back by two scripts that treat `#` as a
        comment. If the header ever stopped being comment-only, extraction
        would silently try to parse it as a reaction."""
        text = cr.render_output([AMIDE], "raw.smi", "cafe")
        header = [line for line in text.splitlines() if not line.startswith("#")]
        self.assertEqual(header, [AMIDE])


@requires_rdkit
class CurateTests(unittest.TestCase):
    def test_a_clean_corpus_passes_through_in_input_order(self):
        result = cr.curate([AMIDE, AMIDE_ETHYL])
        self.assertEqual(result.curated, [AMIDE, AMIDE_ETHYL])
        self.assertEqual(result.rejects, [])
        self.assertEqual(result.input_row_count, 2)

    def test_an_unmapped_row_is_rejected_with_that_reason(self):
        result = cr.curate([AMIDE, "CCO>>CC=O"])
        self.assertEqual(result.curated, [AMIDE])
        self.assertEqual([r.reason for r in result.rejects], ["unmapped"])
        self.assertEqual(result.rejects[0].line_number, 2)

    def test_an_unmapped_row_survives_when_mapping_is_not_required(self):
        config = cr.CurationConfig(require_atom_mapping=False)
        result = cr.curate(["CCO>>CC=O"], config)
        self.assertEqual(result.curated, ["CCO>>CC=O"])

    def test_a_duplicate_is_rejected_and_names_the_first_occurrence(self):
        """Duplicates are compared with atom maps ignored: two rows that
        differ only in numbering extract to the same template, so keeping
        both would double that template's frequency."""
        renumbered = AMIDE.replace(":1]", ":9]")
        result = cr.curate([AMIDE, renumbered])
        self.assertEqual(result.curated, [AMIDE])
        self.assertEqual([r.reason for r in result.rejects], ["duplicate"])
        self.assertIn("line 1", result.rejects[0].detail)

    def test_duplicates_can_be_kept(self):
        result = cr.curate([AMIDE, AMIDE], cr.CurationConfig(deduplicate=False))
        self.assertEqual(len(result.curated), 2)

    def test_a_spectator_fragment_is_stripped_not_rejected(self):
        with_solvent = AMIDE.replace(">>", ".O>>", 1)
        result = cr.curate([with_solvent])
        self.assertEqual(result.curated, [AMIDE])
        self.assertEqual(result.agents_stripped_count, 1)

    def test_a_product_atom_the_reactants_cannot_supply_is_unbalanced(self):
        broken = "[CH3:1][C:2](=[O:3])[OH:4]>>[CH3:1][C:2](=[O:3])[NH:5][CH3:6]"
        result = cr.curate([broken])
        self.assertEqual(result.curated, [])
        self.assertEqual([r.reason for r in result.rejects], ["unbalanced"])
        self.assertIn("absent from the", result.rejects[0].detail)

    def test_an_identity_reaction_is_rejected(self):
        result = cr.curate(["[CH3:1][OH:2]>>[CH3:1][OH:2]"])
        self.assertEqual([r.reason for r in result.rejects], ["no_change"])

    def test_a_malformed_line_is_counted_as_a_row(self):
        """A line that is not a reaction still has to appear in the
        accounting: the whole point of the ledger is that input_row_count
        == output + rejects, with nothing unexplained."""
        result = cr.curate(["nonsense", "# a comment", "", AMIDE])
        self.assertEqual(result.input_row_count, 2)
        self.assertEqual(len(result.curated) + len(result.rejects), 2)
        self.assertEqual([r.reason for r in result.rejects], ["malformed"])

    def test_fragment_and_size_limits_report_the_threshold_they_hit(self):
        result = cr.curate([AMIDE], cr.CurationConfig(max_reactant_fragments=1))
        self.assertEqual([r.reason for r in result.rejects],
                         ["too_many_reactant_fragments"])
        self.assertIn("> 1", result.rejects[0].detail)
        result = cr.curate([AMIDE], cr.CurationConfig(max_heavy_atoms=1))
        self.assertEqual([r.reason for r in result.rejects], ["too_many_heavy_atoms"])

    def test_element_whitelist_names_the_offending_element(self):
        result = cr.curate(
            [AMIDE], cr.CurationConfig(allowed_elements=frozenset({"C", "O"}))
        )
        self.assertEqual([r.reason for r in result.rejects], ["disallowed_element"])
        self.assertIn("'N'", result.rejects[0].detail)

    def test_an_external_mapper_is_used_only_for_unmapped_rows(self):
        calls = []

        def mapper(reaction):
            calls.append(reaction)
            return AMIDE_ETHYL

        result = cr.curate([AMIDE, "CCO>>CC=O"], mapper=mapper)
        self.assertEqual(calls, ["CCO>>CC=O"])
        self.assertEqual(result.curated, [AMIDE, AMIDE_ETHYL])
        self.assertEqual(result.externally_mapped_count, 1)

    def test_a_failing_mapper_rejects_the_row_rather_than_the_run(self):
        def mapper(reaction):
            raise RuntimeError("model unavailable")

        result = cr.curate(["CCO>>CC=O"], mapper=mapper)
        self.assertEqual([r.reason for r in result.rejects], ["mapping_failed"])
        self.assertIn("model unavailable", result.rejects[0].detail)

    def test_a_mapper_returning_nothing_rejects_the_row(self):
        result = cr.curate(["CCO>>CC=O"], mapper=lambda reaction: "")
        self.assertEqual([r.reason for r in result.rejects], ["mapping_failed"])

    def test_reject_counts_cover_every_known_reason(self):
        counts = cr.curate([AMIDE]).reject_counts()
        self.assertEqual(sorted(counts), sorted(cr.REJECT_REASONS))

    def test_curation_is_deterministic(self):
        rows = [AMIDE_ETHYL, AMIDE, AMIDE, "CCO>>CC=O"]
        first = cr.curate(rows)
        second = cr.curate(rows)
        self.assertEqual(first.curated, second.curated)
        self.assertEqual(
            [r.as_json() for r in first.rejects], [r.as_json() for r in second.rejects]
        )


@requires_rdkit
class CommandLineTests(unittest.TestCase):
    def test_end_to_end_writes_output_ledger_and_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            raw = tmp / "raw.smi"
            raw.write_text("\n".join([AMIDE, AMIDE, "CCO>>CC=O"]) + "\n")
            output = tmp / "curated.smi"
            ledger = tmp / "rejects.jsonl"
            manifest = tmp / "curated.manifest.json"
            subprocess.run(
                [
                    sys.executable,
                    str(REPO_ROOT / "scripts" / "curate_reactions.py"),
                    "--input", str(raw),
                    "--output", str(output),
                    "--reject-ledger", str(ledger),
                    "--manifest", str(manifest),
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn(AMIDE, output.read_text())
            reasons = [json.loads(line)["reason"] for line in ledger.read_text().splitlines()]
            self.assertEqual(reasons, ["duplicate", "unmapped"])
            recorded = json.loads(manifest.read_text())
            self.assertEqual(recorded["input_row_count"], 3)
            self.assertEqual(recorded["output_row_count"], 1)
            self.assertEqual(recorded["rejects"]["duplicate"], 1)
            # The output's hash is what the rule-set manifest later pins.
            self.assertEqual(
                recorded["output"]["sha256"],
                __import__("hashlib").sha256(output.read_bytes()).hexdigest(),
            )


if __name__ == "__main__":
    unittest.main()
