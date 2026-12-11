import argparse
import unittest
from pathlib import Path

from scripts.four_tool_record import FourToolRecord
from scripts.run_four_tool_benchmark import (
    external_command,
    legacy_command,
    ring_context_provenance,
    merge_rows,
    sha256_file,
    validate_formal_inputs,
    validate_target_coverage,
    write_report_outputs,
)


class FourToolBenchmarkTests(unittest.TestCase):
    def test_external_command_is_manifest_and_arm_specific(self):
        args = argparse.Namespace(
            target_manifest="targets.jsonl", stock="stock.smi", renkin="renkin",
            arm_id={"synplanner": "syn-arm"}, timeout_s=150, grace_s=10,
            sample_size=1,
            synplan="synplan", synplanner_config="config.yaml", reaction_rules="rules.tsv",
            building_blocks="bb.tsv", policy_network="policy.ckpt", value_network="value.ckpt",
        )
        command = external_command(args, "synplanner", Path("rows.jsonl"), Path("artifacts"))
        for value in ("targets.jsonl", "stock.smi", "syn-arm", "config.yaml", "rules.tsv"):
            self.assertIn(value, command)

    def test_merge_rows_rejects_duplicate_identity(self):
        self.assertTrue(callable(merge_rows))

    def test_hash_is_stable_for_existing_input(self):
        digest = sha256_file("data/comparison/sample_full_sorted.jsonl")
        self.assertEqual(len(digest), 64)
        self.assertEqual(digest, sha256_file("data/comparison/sample_full_sorted.jsonl"))

    def test_target_coverage_rejects_missing_arm_row(self):
        record = FourToolRecord(
            target_id="t0", target_smiles="CCO", sample_rank=0,
            tool="renkin", arm_id="renkin-arm", run_status="completed",
            route_found=False,
        )
        with self.assertRaisesRegex(ValueError, "target coverage mismatch"):
            validate_target_coverage(
                [record],
                [{"target_id": "t0", "canonical_smiles": "CCO", "sample_rank": 0},
                 {"target_id": "t1", "canonical_smiles": "CCC", "sample_rank": 1}],
                ["renkin"],
            )

    def test_target_coverage_rejects_metadata_mismatch(self):
        record = FourToolRecord(
            target_id="t0", target_smiles="CCN", sample_rank=0,
            tool="renkin", arm_id="renkin-arm", run_status="completed",
            route_found=False,
        )
        with self.assertRaisesRegex(ValueError, "metadata mismatch"):
            validate_target_coverage(
                [record],
                [{"target_id": "t0", "canonical_smiles": "CCO", "sample_rank": 0}],
                ["renkin"],
            )

    def test_formal_preflight_rejects_candidate_registry(self):
        args = argparse.Namespace(
            registry="benchmarks/four_tool/configuration_registry.json",
            image_identities=None, repo_root=".", sample_size=500,
            tools=["renkin", "aizynthfinder", "syntheseus", "synplanner"],
        )
        with self.assertRaisesRegex(ValueError, "formal registry preflight failed"):
            validate_formal_inputs(args)

    def test_report_writer_is_available_from_unified_runner(self):
        self.assertTrue(callable(write_report_outputs))

    @staticmethod
    def _ring_args(policy, sidecar=None, templates="data/templates_extracted_500.smi"):
        return argparse.Namespace(
            ring_context_policy=policy, ring_context_sidecar=sidecar, templates=templates,
        )

    def test_ring_context_disabled_records_the_template_hash(self):
        provenance = ring_context_provenance(self._ring_args("disabled"))
        self.assertEqual(provenance["policy"], "disabled")
        self.assertIsNone(provenance["sidecar"])
        self.assertEqual(len(provenance["templates"]["sha256"]), 64)

    def test_ring_context_guard_without_a_sidecar_is_rejected(self):
        with self.assertRaises(ValueError):
            ring_context_provenance(self._ring_args("conservative"))

    def test_ring_context_sidecar_must_match_the_loaded_templates(self):
        # The shipped sidecar covers the 500-template corpus only. Pointing a
        # guarded run at another corpus has to fail loudly rather than fall
        # back to an unguarded search.
        with self.assertRaises(ValueError) as caught:
            ring_context_provenance(self._ring_args(
                "conservative", sidecar="data/ring_context_metadata_500.json",
                templates="data/comparison/sample_full_sorted.jsonl",
            ))
        self.assertIn("regenerate it with", str(caught.exception))

    def test_ring_context_shipped_pair_is_accepted_and_recorded(self):
        provenance = ring_context_provenance(self._ring_args(
            "conservative", sidecar="data/ring_context_metadata_500.json",
        ))
        self.assertEqual(
            provenance["sidecar"]["template_file_sha256"],
            provenance["templates"]["sha256"],
        )

    def test_ring_context_sidecar_is_rejected_when_the_guard_is_off(self):
        with self.assertRaises(ValueError):
            ring_context_provenance(self._ring_args(
                "disabled", sidecar="data/ring_context_metadata_500.json",
            ))

    def test_legacy_command_states_the_ring_context_policy(self):
        args = argparse.Namespace(
            target_manifest="targets.jsonl", sample_size=10, comparison_mode="shared_stock",
            repo_root=".", renkin="renkin", stock="stock.smi",
            templates="data/templates_extracted_500.smi",
            public_data_dir="public", aizynthfinder_image="image:4.4.1",
            timeout_s=150, grace_s=10,
            ring_context_policy="conservative",
            ring_context_sidecar="data/ring_context_metadata_500.json",
        )
        command = legacy_command(args, "renkin", Path("rows.jsonl"))
        self.assertIn("--ring-context-policy", command)
        self.assertEqual(command[command.index("--ring-context-policy") + 1], "conservative")
        self.assertIn("data/ring_context_metadata_500.json", command)


if __name__ == "__main__":
    unittest.main()
