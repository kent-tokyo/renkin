import json
import tempfile
import unittest
from pathlib import Path

from scripts.warm_arm_protocol import (
    WARM_TIMING_BRACKET,
    WARMUP_TARGETS,
    WarmArmError,
    WarmArmRun,
    WarmPlanOutcome,
    WarmTargetMeasurement,
    WarmWorkerManifest,
    audit_run,
    compare_arms,
    declare_cross_target_state,
    load_run,
    plan_order,
    render_markdown,
    time_plan_order,
    to_four_tool_rows,
)


def manifest(**overrides):
    defaults = dict(
        tool="renkin",
        arm_id="renkin-warm-worker-shared-stock",
        process_count=1,
        init_elapsed_ms=1_000.0,
        init_includes=["process_start", "template_load"],
        process_wall_clock_ms=100_000.0,
        timer_resolution_ms=0.001,
        timer_source="in-process monotonic timer around the planner call",
        cross_target_state="init_only",
        cross_target_state_evidence="replay compared",
    )
    defaults.update(overrides)
    return WarmWorkerManifest(**defaults)


def measurements(n=16, *, passes=2, first_pass_ms=300.0, second_pass_ms=300.0):
    rows = []
    for pass_index in range(1, passes + 1):
        elapsed = first_pass_ms if pass_index == 1 else second_pass_ms
        for position in range(n):
            rows.append(
                WarmTargetMeasurement(
                    target_id=f"t{position:03d}",
                    target_smiles="CCO",
                    sample_rank=position,
                    pass_index=pass_index,
                    call_index=n * (pass_index - 1) + position,
                    planning_elapsed_ms=elapsed,
                    route_found=True,
                    tool_reported_route_count=1,
                )
            )
    return rows


class WarmContractTests(unittest.TestCase):
    def test_clean_warm_run_is_admissible(self):
        run = WarmArmRun(manifest=manifest(), targets=measurements())
        audit = audit_run(run)
        self.assertTrue(audit["admissible"], audit["failures"])
        self.assertEqual(audit["declared_bracket"], WARM_TIMING_BRACKET)
        # Warm-up is a property of process start, so only the first calls count.
        self.assertEqual(audit["n_warmup_excluded"], WARMUP_TARGETS)
        self.assertEqual(audit["n_targets_measured"], 16 - WARMUP_TARGETS)

    def test_warmup_targets_are_excluded_from_statistics(self):
        rows = measurements(n=16, passes=1)
        for row in rows[:WARMUP_TARGETS]:
            row.planning_elapsed_ms = 9_000.0
        run = WarmArmRun(manifest=manifest(replay_supported=False), targets=rows)
        audit = audit_run(run)
        self.assertEqual(audit["planning_median_ms"], 300.0)

    def test_more_than_one_process_is_not_a_warm_arm(self):
        run = WarmArmRun(manifest=manifest(process_count=4), targets=measurements())
        audit = audit_run(run)
        self.assertFalse(audit["admissible"])
        self.assertTrue(any("process_count" in failure for failure in audit["failures"]))

    def test_coarse_timer_is_refused_rather_than_rounded(self):
        run = WarmArmRun(
            manifest=manifest(tool="synplanner", timer_resolution_ms=100.0, replay_supported=False),
            targets=measurements(passes=1),
        )
        audit = audit_run(run)
        self.assertFalse(audit["admissible"])
        self.assertTrue(any("resolution" in failure for failure in audit["failures"]))

    def test_initialization_leaking_into_per_target_times_is_detected(self):
        run = WarmArmRun(
            manifest=manifest(process_wall_clock_ms=2_000.0),
            targets=measurements(),
        )
        audit = audit_run(run)
        self.assertFalse(audit["admissible"])
        self.assertTrue(any("wall clock" in failure for failure in audit["failures"]))

    def test_faster_replay_contradicts_init_only(self):
        run = WarmArmRun(
            manifest=manifest(),
            targets=measurements(first_pass_ms=300.0, second_pass_ms=100.0),
        )
        audit = audit_run(run)
        self.assertFalse(audit["admissible"])
        self.assertTrue(any("replay" in failure for failure in audit["failures"]))

    def test_declared_state_follows_the_replay_measurement(self):
        accumulating = WarmArmRun(
            manifest=manifest(), targets=measurements(first_pass_ms=300.0, second_pass_ms=100.0)
        )
        declare_cross_target_state(accumulating)
        self.assertEqual(accumulating.manifest.cross_target_state, "accumulating")
        self.assertIn("pass-2 median", accumulating.manifest.cross_target_state_evidence)

        steady = WarmArmRun(manifest=manifest(), targets=measurements())
        declare_cross_target_state(steady)
        self.assertEqual(steady.manifest.cross_target_state, "init_only")

        single_pass = WarmArmRun(
            manifest=manifest(replay_supported=False), targets=measurements(passes=1)
        )
        declare_cross_target_state(single_pass)
        self.assertEqual(single_pass.manifest.cross_target_state, "undetermined")

    def test_too_few_paired_targets_leaves_the_state_undecided(self):
        run = WarmArmRun(
            manifest=manifest(),
            targets=measurements(n=6, first_pass_ms=300.0, second_pass_ms=100.0),
        )
        declare_cross_target_state(run)
        self.assertEqual(run.manifest.cross_target_state, "undetermined")
        audit = audit_run(run)
        self.assertTrue(audit["admissible"], audit["failures"])
        self.assertTrue(any("not decidable" in warning for warning in audit["warnings"]))

    def test_declared_replay_without_a_second_pass_fails(self):
        run = WarmArmRun(manifest=manifest(replay_supported=True), targets=measurements(passes=1))
        audit = audit_run(run)
        self.assertFalse(audit["admissible"])
        self.assertTrue(any("replay_supported" in failure for failure in audit["failures"]))

    def test_accumulating_arm_is_admissible_but_warned(self):
        run = WarmArmRun(
            manifest=manifest(cross_target_state="accumulating"),
            targets=measurements(first_pass_ms=300.0, second_pass_ms=100.0),
        )
        audit = audit_run(run)
        self.assertTrue(audit["admissible"], audit["failures"])
        self.assertTrue(any("throughput" in warning for warning in audit["warnings"]))

    def test_contract_rejects_malformed_artifacts(self):
        with self.assertRaises(WarmArmError):
            manifest(cross_target_state="warm-ish")
        with self.assertRaises(WarmArmError):
            manifest(tool="not-a-tool")
        with self.assertRaises(WarmArmError):
            manifest(timer_source="")
        with self.assertRaises(WarmArmError):
            WarmArmRun(manifest=manifest(), targets=[])
        with self.assertRaises(WarmArmError):
            WarmArmRun(manifest=manifest(), targets=measurements(n=1, passes=1) * 2)
        with self.assertRaises(WarmArmError):
            WarmTargetMeasurement(
                target_id="t", target_smiles="C", sample_rank=0, pass_index=0,
                call_index=0, planning_elapsed_ms=1.0, route_found=True,
            )


class CrossArmComparisonTests(unittest.TestCase):
    def test_matching_arms_are_comparable(self):
        left = WarmArmRun(manifest=manifest(), targets=measurements())
        right = WarmArmRun(
            manifest=manifest(tool="syntheseus", arm_id="syntheseus-warm"),
            targets=measurements(),
        )
        comparison = compare_arms([left, right])
        self.assertTrue(comparison["comparable_across_arms"], comparison["reasons"])

    def test_different_target_sets_are_not_comparable(self):
        left = WarmArmRun(manifest=manifest(), targets=measurements(n=16))
        right_rows = measurements(n=16)
        for row in right_rows:
            row.target_id = row.target_id + "x"
        right = WarmArmRun(
            manifest=manifest(tool="syntheseus", arm_id="syntheseus-warm"), targets=right_rows
        )
        comparison = compare_arms([left, right])
        self.assertFalse(comparison["comparable_across_arms"])
        self.assertTrue(any("same target set" in reason for reason in comparison["reasons"]))

    def test_an_inadmissible_arm_blocks_the_comparison(self):
        left = WarmArmRun(manifest=manifest(), targets=measurements())
        right = WarmArmRun(
            manifest=manifest(
                tool="synplanner", arm_id="synplanner-warm",
                timer_resolution_ms=100.0, replay_supported=False,
            ),
            targets=measurements(passes=1),
        )
        comparison = compare_arms([left, right])
        self.assertFalse(comparison["comparable_across_arms"])
        self.assertIn("synplanner:synplanner-warm", " ".join(comparison["reasons"]))

    def test_an_accumulating_arm_blocks_the_comparison(self):
        left = WarmArmRun(manifest=manifest(), targets=measurements())
        right = WarmArmRun(
            manifest=manifest(
                tool="aizynthfinder", arm_id="aizynth-warm", cross_target_state="accumulating"
            ),
            targets=measurements(first_pass_ms=300.0, second_pass_ms=100.0),
        )
        comparison = compare_arms([left, right])
        self.assertFalse(comparison["comparable_across_arms"])
        self.assertTrue(any("throughput" in reason for reason in comparison["reasons"]))

    def test_markdown_warns_when_arms_are_not_comparable(self):
        left = WarmArmRun(manifest=manifest(), targets=measurements())
        right = WarmArmRun(
            manifest=manifest(tool="synplanner", arm_id="synplanner-warm",
                              timer_resolution_ms=100.0, replay_supported=False),
            targets=measurements(passes=1),
        )
        rendered = render_markdown(compare_arms([left, right]))
        self.assertIn("may not be read across arms", rendered)
        self.assertIn("synplanner", rendered)


class RowConversionTests(unittest.TestCase):
    def test_rows_carry_the_bracket_and_no_invented_cold_start(self):
        run = WarmArmRun(manifest=manifest(), targets=measurements())
        rows = to_four_tool_rows(run)
        self.assertEqual(len(rows), 16 - WARMUP_TARGETS)
        decoded = json.loads(rows[0].to_json_line())
        self.assertIsNone(decoded["cold_start_elapsed_ms"])
        self.assertEqual(decoded["tool_specific"]["renkin"]["timing_bracket"], WARM_TIMING_BRACKET)
        self.assertEqual(
            decoded["tool_specific"]["renkin"]["warm_worker"]["init_elapsed_ms"], 1_000.0
        )
        self.assertEqual(decoded["planning_elapsed_ms"], 300.0)

    def test_artifact_round_trips_through_disk(self):
        run = WarmArmRun(manifest=manifest(), targets=measurements())
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "renkin-warm.json"
            run.write(path)
            reloaded = load_run(path)
        self.assertEqual(reloaded.manifest.arm_id, run.manifest.arm_id)
        self.assertEqual(len(reloaded.targets), len(run.targets))

    def test_loading_a_foreign_artifact_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "other.json"
            path.write_text(json.dumps({"schema_version": "something-else"}), encoding="utf-8")
            with self.assertRaises(WarmArmError):
                load_run(path)


class PlanOrderTests(unittest.TestCase):
    def test_each_pass_repeats_the_same_order(self):
        targets = [{"target_id": "a", "target_smiles": "C"}, {"target_id": "b", "target_smiles": "N"}]
        order = plan_order(targets, 2)
        self.assertEqual([entry[0] for entry in order], [0, 1, 2, 3])
        self.assertEqual([entry[1] for entry in order], [1, 1, 2, 2])
        self.assertEqual([entry[2]["target_id"] for entry in order], ["a", "b", "a", "b"])

    def test_timed_loop_records_plan_order_and_outcomes(self):
        targets = [
            {"target_id": "a", "canonical_smiles": "C", "sample_rank": 0},
            {"target_id": "b", "canonical_smiles": "N", "sample_rank": 1},
        ]
        seen = []

        def planner(smiles):
            seen.append(smiles)
            return WarmPlanOutcome(route_found=smiles == "C", route_count=1)

        rows = time_plan_order(targets, passes=2, planner=planner)
        self.assertEqual(seen, ["C", "N", "C", "N"])
        self.assertEqual([row.call_index for row in rows], [0, 1, 2, 3])
        self.assertEqual([row.pass_index for row in rows], [1, 1, 2, 2])
        self.assertTrue(all(row.planning_elapsed_ms is not None for row in rows))
        self.assertIsNone(rows[1].tool_reported_route_count)

    def test_a_planner_may_supply_its_own_inner_timer(self):
        targets = [{"target_id": "a", "canonical_smiles": "C"}]
        rows = time_plan_order(
            targets,
            passes=1,
            planner=lambda _: WarmPlanOutcome(
                route_found=True, route_count=2, planning_elapsed_ms=42.0
            ),
        )
        self.assertEqual(rows[0].planning_elapsed_ms, 42.0)

    def test_a_target_without_smiles_is_refused(self):
        with self.assertRaises(WarmArmError):
            time_plan_order(
                [{"target_id": "a"}], passes=1,
                planner=lambda _: WarmPlanOutcome(route_found=False),
            )
        with self.assertRaises(WarmArmError):
            plan_order([{"target_id": "a"}], 0)


if __name__ == "__main__":
    unittest.main()
