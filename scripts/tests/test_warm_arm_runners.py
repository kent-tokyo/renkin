import json
import tempfile
import unittest
from pathlib import Path

from scripts import warm_arm_protocol, warm_arm_renkin, warm_arm_synplanner
from scripts.warm_arm_protocol import WarmArmError, audit_run

TARGETS = [
    {"target_id": f"t{index:03d}", "canonical_smiles": "CCO", "sample_rank": index}
    for index in range(16)
]


def bench_report(times, *, init_ms=1_200.0):
    return {
        "init_elapsed_ms": init_ms,
        "results": [
            {
                "smiles": "CCO",
                "name": f"t{index:03d}",
                "solved": True,
                "routes_found": 2,
                "time_ms": value,
                "best_route": {"steps": [{"template_id": "x"}]},
            }
            for index, value in enumerate(times)
        ],
    }


class RenkinWarmArmTests(unittest.TestCase):
    def test_plan_order_input_lists_every_target_once_per_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "plan-order.smi"
            warm_arm_renkin.write_input(TARGETS, path, passes=2)
            lines = path.read_text(encoding="utf-8").strip().splitlines()
        self.assertEqual(len(lines), 32)
        self.assertEqual(lines[0], "CCO t000")
        self.assertEqual(lines[16], "CCO t000")

    def test_results_are_mapped_by_position_not_by_smiles(self):
        report = bench_report([300.0] * 32)
        rows = warm_arm_renkin.measurements_from_report(report, TARGETS, passes=2)
        self.assertEqual([row.target_id for row in rows],
                         [f"t{index:03d}" for index in range(16)] * 2)
        self.assertEqual([row.pass_index for row in rows], [1] * 16 + [2] * 16)
        self.assertEqual([row.call_index for row in rows], list(range(32)))
        self.assertIsNotNone(rows[0].route_artifact_sha256)

    def test_a_short_result_list_is_an_error_not_a_silent_truncation(self):
        with self.assertRaises(WarmArmError):
            warm_arm_renkin.measurements_from_report(bench_report([300.0] * 31), TARGETS, passes=2)

    def test_steady_replay_declares_init_only_and_passes_the_contract(self):
        run = warm_arm_renkin.build_run(
            bench_report([300.0] * 32), TARGETS, passes=2,
            arm_id="renkin-warm-worker-shared-stock", process_wall_clock_ms=20_000.0,
        )
        self.assertEqual(run.manifest.cross_target_state, "init_only")
        audit = audit_run(run)
        self.assertTrue(audit["admissible"], audit["failures"])
        self.assertEqual(audit["init_elapsed_ms"], 1_200.0)

    def test_renkin_gets_no_exemption_when_its_replay_is_faster(self):
        run = warm_arm_renkin.build_run(
            bench_report([300.0] * 16 + [100.0] * 16), TARGETS, passes=2,
            arm_id="renkin-warm-worker-shared-stock", process_wall_clock_ms=20_000.0,
        )
        self.assertEqual(run.manifest.cross_target_state, "accumulating")
        self.assertIn("replay of", run.manifest.cross_target_state_evidence)

    def test_single_pass_leaves_cross_target_state_undetermined(self):
        run = warm_arm_renkin.build_run(
            bench_report([300.0] * 16), TARGETS, passes=1,
            arm_id="renkin-warm-worker-shared-stock", process_wall_clock_ms=10_000.0,
        )
        self.assertEqual(run.manifest.cross_target_state, "undetermined")
        self.assertTrue(any("not ruled out" in warning for warning in audit_run(run)["warnings"]))

    def test_command_passes_pinned_configuration_through_and_records_it(self):
        import argparse

        args = argparse.Namespace(
            renkin_bench="renkin-bench", stock="stock.smi", templates="t.smi",
            depth=5, beam_width=100, max_routes=5, max_expansions=20,
            bench_arg=["--cross-template-dedup"],
        )
        command = warm_arm_renkin.build_command(args, Path("plan.smi"))
        self.assertIn("--max-expansions", command)
        self.assertEqual(command[-1], "--cross-template-dedup")
        run = warm_arm_renkin.build_run(
            bench_report([300.0] * 32), TARGETS, passes=2,
            arm_id="renkin-warm-worker-shared-stock", process_wall_clock_ms=20_000.0,
            command=command,
        )
        self.assertTrue(any("--cross-template-dedup" in note for note in run.manifest.notes))


SEARCH_STATS_CSV = "target_smiles,num_routes,search_time,solved\n" + "".join(
    f"CCO,{index % 3},0.3,{index % 4 != 1}\n" for index in range(16)
)


class SynPlannerWarmArmTests(unittest.TestCase):
    def _stats(self, text=SEARCH_STATS_CSV):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "tree_search_stats.csv"
            path.write_text(text, encoding="utf-8")
            return warm_arm_synplanner.parse_search_stats(path)

    def test_search_time_is_read_in_milliseconds(self):
        stats = self._stats()
        self.assertEqual([row["search_time_ms"] for row in stats], [300.0] * 16)
        self.assertEqual([row["solved"] for row in stats][:4], [True, False, True, True])

    def test_empty_statistics_are_an_error(self):
        with self.assertRaises(WarmArmError):
            self._stats("target_smiles,num_routes,search_time,solved\n")

    def test_plan_order_mismatch_is_refused(self):
        stats = self._stats()
        stats[1]["target_smiles"] = "c1ccccc1"
        with self.assertRaises(WarmArmError):
            warm_arm_synplanner.measurements_from_stats(stats, TARGETS)

    def test_row_count_mismatch_is_refused(self):
        with self.assertRaises(WarmArmError):
            warm_arm_synplanner.measurements_from_stats(self._stats()[:3], TARGETS)

    def test_coarse_timer_keeps_the_arm_out_of_the_comparison(self):
        stats = self._stats()
        run = warm_arm_synplanner.build_cli_run(
            stats, TARGETS, arm_id="synplanner-1.7.0-warm-worker",
            init_elapsed_ms=warm_arm_synplanner.derived_init_ms(stats, 20_000.0),
            process_wall_clock_ms=20_000.0,
        )
        self.assertFalse(run.manifest.replay_supported)
        self.assertEqual(run.manifest.cross_target_state, "undetermined")
        audit = audit_run(run)
        self.assertFalse(audit["admissible"])
        self.assertTrue(any("resolution" in failure for failure in audit["failures"]))
        self.assertTrue(any("0.1 s resolution" in note for note in run.manifest.notes))

    def test_in_process_mode_is_admissible_and_replayable(self):
        """The in-process arm is what closes the 0.1 s resolution gap."""
        measurements = warm_arm_protocol.time_plan_order(
            TARGETS, passes=2,
            planner=lambda _: warm_arm_protocol.WarmPlanOutcome(
                route_found=True, route_count=1, planning_elapsed_ms=300.0
            ),
        )
        run = warm_arm_synplanner.build_in_process_run(
            measurements, arm_id="synplanner-1.7.0-warm-worker",
            init_elapsed_ms=4_000.0, process_wall_clock_ms=20_000.0, passes=2,
        )
        self.assertTrue(run.manifest.replay_supported)
        self.assertEqual(run.manifest.cross_target_state, "init_only")
        self.assertEqual(run.manifest.timer_resolution_ms, 0.001)
        audit = audit_run(run)
        self.assertTrue(audit["admissible"], audit["failures"])

    def test_route_artifacts_are_paired_by_plan_order(self):
        measurements = warm_arm_protocol.time_plan_order(
            TARGETS[:4], passes=2,
            planner=lambda _: warm_arm_protocol.WarmPlanOutcome(route_found=True, route_count=1),
        )
        collected = [[{"type": "mol", "smiles": "CCO"}] for _ in measurements]
        collected[1] = []
        with tempfile.TemporaryDirectory() as tmp:
            routes_dir = Path(tmp) / "routes"
            warm_arm_synplanner.attach_route_artifacts(
                measurements, collected, routes_dir=routes_dir
            )
            written = sorted(path.name for path in routes_dir.iterdir())
        self.assertIsNotNone(measurements[0].route_artifact_sha256)
        self.assertIsNone(measurements[1].route_artifact_sha256)
        # Only pass 1 writes artifacts: a replay plans the same target again.
        self.assertEqual(written, ["t000.json", "t002.json", "t003.json"])

    def test_route_artifact_count_mismatch_is_refused(self):
        measurements = warm_arm_protocol.time_plan_order(
            TARGETS[:2], passes=1,
            planner=lambda _: warm_arm_protocol.WarmPlanOutcome(route_found=False),
        )
        with self.assertRaises(WarmArmError):
            warm_arm_synplanner.attach_route_artifacts(measurements, [[]])

    def test_derived_initialization_is_the_residual_of_the_wall_clock(self):
        self.assertEqual(warm_arm_synplanner.derived_init_ms(self._stats(), 20_000.0), 15_200.0)
        self.assertEqual(warm_arm_synplanner.derived_init_ms(self._stats(), 100.0), 0.0)

    def test_unparseable_search_time_is_an_error(self):
        with self.assertRaises(WarmArmError):
            self._stats("target_smiles,search_time\nCCO,fast\n")


class WarmArmArtifactTests(unittest.TestCase):
    def test_runner_artifacts_share_one_schema(self):
        renkin_run = warm_arm_renkin.build_run(
            bench_report([300.0] * 32), TARGETS, passes=2,
            arm_id="renkin-warm-worker-shared-stock", process_wall_clock_ms=20_000.0,
        )
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "renkin-warm.json"
            renkin_run.write(path)
            payload = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(payload["schema_version"], "renkin-warm-arm/1")
        self.assertEqual(payload["manifest"]["process_count"], 1)
        self.assertEqual(payload["manifest"]["timing_bracket"], "warm_planner_call_only")


if __name__ == "__main__":
    unittest.main()
