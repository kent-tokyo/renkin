import unittest

from types import SimpleNamespace

from scripts.compare_aggregate import _strict_validated_stock_success
from scripts.convert_existing_rows import convert_row, strict_validated_stock_success


class LegacyConversionTests(unittest.TestCase):
    def test_completed_route_maps_to_common_record(self):
        record = convert_row({
            "target_id": "t0", "target_smiles": "CCO", "sample_rank": 0,
            "tool": "renkin", "run_status": "completed", "route_found": True,
            "configuration_id": "renkin-arm", "reaction_steps_parseable": True,
            "all_leaves_in_configured_stock": True,
            "validator_confirmed_route_found": True,
            "total_elapsed_ms": 12.5, "peak_rss_bytes": 10,
            "tool_specific": {"route_selection": "rank1"},
            "adapter_warnings": [], "common_validation_warnings": [],
        })
        self.assertTrue(record.strict_route_to_shared_stock)
        self.assertEqual(record.tool_specific["renkin"]["route_selection"], "rank1")

    def test_crash_requires_reason_and_does_not_claim_route(self):
        record = convert_row({
            "target_id": "t0", "target_smiles": "CCO", "sample_rank": 0,
            "tool": "aizynthfinder", "run_status": "crashed", "route_found": None,
            "configuration_id": "aizynth-arm", "adapter_warnings": [],
            "common_validation_warnings": [],
        })
        self.assertIsNone(record.route_found)
        self.assertIn("legacy run", record.failure_reason)

    # The strict endpoint is derived, not a field: PlannerComparisonRow has no
    # strict_validated_route_to_configured_stock. These pin the derivation
    # against compare_aggregate's, and pin that an unmeasured row is not a
    # failure.
    STRICT_CASES = (
        {"all_leaves_in_configured_stock": True, "validator_confirmed_route_found": True},
        {"all_leaves_in_configured_stock": True, "validator_confirmed_route_found": False,
         "route_found": True, "route_tree_parseable": True, "best_route_step_count": 0},
        {"all_leaves_in_configured_stock": True, "validator_confirmed_route_found": False,
         "route_found": True, "route_tree_parseable": True, "best_route_step_count": 3},
        {"all_leaves_in_configured_stock": False, "validator_confirmed_route_found": True},
    )

    def test_strict_endpoint_matches_the_aggregate_definition(self):
        for case in self.STRICT_CASES:
            with self.subTest(case=case):
                row = dict(case)
                reference = _strict_validated_stock_success(SimpleNamespace(
                    all_leaves_in_configured_stock=row.get("all_leaves_in_configured_stock"),
                    validator_confirmed_route_found=row.get("validator_confirmed_route_found"),
                    route_found=row.get("route_found"),
                    route_tree_parseable=row.get("route_tree_parseable"),
                    best_route_step_count=row.get("best_route_step_count"),
                ))
                self.assertEqual(strict_validated_stock_success(row), reference)

    def test_a_row_with_no_stock_verdict_is_not_measured(self):
        self.assertIsNone(strict_validated_stock_success({"reaction_steps_parseable": True}))
        record = convert_row({
            "target_id": "t0", "target_smiles": "CCO", "sample_rank": 0,
            "tool": "renkin", "run_status": "completed", "route_found": True,
            "configuration_id": "renkin-arm", "reaction_steps_parseable": True,
            "adapter_warnings": [], "common_validation_warnings": [],
        })
        self.assertIsNone(record.strict_route_to_shared_stock)
        self.assertIsNone(record.common_audit_status)

    def test_a_passing_audit_is_not_reported_as_a_failure(self):
        record = convert_row({
            "target_id": "t0", "target_smiles": "CCO", "sample_rank": 0,
            "tool": "renkin", "run_status": "completed", "route_found": True,
            "configuration_id": "renkin-arm", "reaction_steps_parseable": True,
            "all_leaves_in_configured_stock": True,
            "validator_confirmed_route_found": True,
            "adapter_warnings": [], "common_validation_warnings": [],
        })
        self.assertTrue(record.strict_route_to_shared_stock)
        self.assertEqual(record.common_audit_status, "pass")

    def test_a_failed_stock_match_still_fails(self):
        record = convert_row({
            "target_id": "t0", "target_smiles": "CCO", "sample_rank": 0,
            "tool": "renkin", "run_status": "completed", "route_found": True,
            "configuration_id": "renkin-arm", "reaction_steps_parseable": True,
            "all_leaves_in_configured_stock": False,
            "validator_confirmed_route_found": False,
            "adapter_warnings": [], "common_validation_warnings": [],
        })
        self.assertFalse(record.strict_route_to_shared_stock)
        self.assertEqual(record.common_audit_status, "fail")

    def test_whole_process_elapsed_is_not_reported_as_planning_time(self):
        record = convert_row({
            "target_id": "t0", "target_smiles": "CCO", "sample_rank": 0,
            "tool": "renkin", "run_status": "completed", "route_found": True,
            "configuration_id": "renkin-arm", "reaction_steps_parseable": True,
            "all_leaves_in_configured_stock": True,
            "validator_confirmed_route_found": True,
            "total_elapsed_ms": 2891.6,
            "adapter_warnings": [], "common_validation_warnings": [],
        })
        self.assertEqual(record.total_elapsed_ms, 2891.6)
        self.assertIsNone(record.planning_elapsed_ms)


if __name__ == "__main__":
    unittest.main()
