import json
import unittest
from pathlib import Path

from scripts.four_tool_synplanner import load_export, load_target_manifest, record_for_target


FIXTURE = Path(__file__).parents[2] / "tests/fixtures/synplanner/v1.6.0/real_planning_export.results.json"


class SynPlannerAdapterTests(unittest.TestCase):
    def test_manifest_maps_canonical_smiles_to_frozen_identity(self):
        manifest = Path("data/comparison/sample_full_sorted.jsonl")
        mapping = load_target_manifest(manifest)
        first = json.loads(manifest.read_text(encoding="utf-8").splitlines()[0])
        self.assertEqual(mapping[first["canonical_smiles"]], (first["target_id"], first["sample_rank"]))

    def test_loads_target_keyed_export_and_preserves_order(self):
        export = load_export(FIXTURE)
        self.assertEqual(list(export), ["CC(=O)Oc1ccccc1C(=O)O"])
        self.assertEqual(len(export[next(iter(export))]), 2)

    def test_common_audit_is_rank_one_only(self):
        routes = load_export(FIXTURE)["CC(=O)Oc1ccccc1C(=O)O"]
        record = record_for_target(
            target_id="aspirin", target_smiles="CC(=O)Oc1ccccc1C(=O)O",
            sample_rank=0, arm_id="synplanner-1.6.0-shared-stock", routes=routes,
            audit={"status": "pass"}, raw_output_sha256="x",
        )
        decoded = json.loads(record.to_json_line())
        self.assertTrue(decoded["route_found"])
        self.assertEqual(decoded["tool_reported_route_count"], 2)
        self.assertTrue(decoded["strict_route_to_shared_stock"])
        self.assertEqual(decoded["tool_specific"]["synplanner"]["audit_rank"], 1)

    def test_no_native_routes_have_no_common_claim(self):
        record = record_for_target(
            target_id="t0", target_smiles="CCO", sample_rank=0,
            arm_id="synplanner-1.6.0-shared-stock", routes=[], raw_output_sha256="x",
        )
        self.assertFalse(record.route_found)
        self.assertIsNone(record.common_route_parseable)
        self.assertIsNone(record.strict_route_to_shared_stock)

    def test_export_key_is_recorded_when_it_is_not_the_target_spelling(self):
        # SynPlanner keys its export by an RDKit-canonical SMILES, so a row
        # matched from a single-target export has to say which key it came
        # under rather than imply an exact hit.
        record = record_for_target(
            target_id="t0", target_smiles="S(c1c([N+](=O)[O-])cc[nH]1)CC",
            sample_rank=0, arm_id="synplanner-1.7.0-shared-stock", routes=[],
            export_key="CCSc1[nH]ccc1[N+](=O)[O-]",
        )
        payload = record.tool_specific["synplanner"]
        self.assertEqual(payload["export_key"], "CCSc1[nH]ccc1[N+](=O)[O-]")
        self.assertFalse(payload["export_key_matched_target"])

    def test_export_key_absent_stays_absent(self):
        record = record_for_target(
            target_id="t0", target_smiles="CCO", sample_rank=0,
            arm_id="synplanner-1.7.0-shared-stock", routes=[],
        )
        self.assertNotIn("export_key", record.tool_specific["synplanner"])


if __name__ == "__main__":
    unittest.main()
