import json
import unittest

from scripts.four_tool_record import FourToolRecord
from scripts.four_tool_report import percentile, render_markdown, summarize, wilson_interval


def row(tool, target, strict, elapsed):
    return FourToolRecord(
        target_id=target, target_smiles="CCO", sample_rank=0, tool=tool,
        arm_id=f"{tool}-arm", run_status="completed", route_found=True,
        common_route_parseable=True, strict_route_to_shared_stock=strict,
        common_audit_status="pass" if strict else "fail",
        planning_elapsed_ms=elapsed,
    )


def bracketed_row(tool, target, elapsed, bracket):
    record = row(tool, target, True, elapsed)
    record.tool_specific = {tool: {"timing_bracket": bracket}}
    return record


def warm_row(tool, target, elapsed, **warm_overrides):
    """A row as scripts/warm_arm_protocol.py writes it for a warm arm."""
    record = row(tool, target, True, elapsed)
    warm = {
        "init_elapsed_ms": 4_000.0,
        "init_includes": ["process_start", "model_load"],
        "process_count": 1,
        "timer_source": "in-process monotonic timer around the planner call",
        "timer_resolution_ms": 0.001,
        "cross_target_state": "init_only",
        "cross_target_state_evidence": "replay compared",
        "replay_supported": True,
    }
    warm.update(warm_overrides)
    record.tool_specific = {
        tool: {"timing_bracket": "warm_planner_call_only", "warm_worker": warm}
    }
    return record


class WarmArmReportTests(unittest.TestCase):
    def test_a_cold_only_report_has_no_warm_verdict(self):
        payload = summarize([row("renkin", "t0", True, 10)])
        self.assertIsNone(payload["groups"][0]["warm_worker"])
        warm = payload["warm_arm_comparability"]
        self.assertFalse(warm["comparable_across_arms"])
        self.assertEqual(warm["warm_arms"], [])
        self.assertNotIn("Warm-worker arms", render_markdown(payload))

    def test_matching_warm_arms_are_comparable(self):
        records = [
            warm_row("renkin", "t0", 300.0), warm_row("renkin", "t1", 320.0),
            warm_row("syntheseus", "t0", 900.0), warm_row("syntheseus", "t1", 950.0),
        ]
        payload = summarize(records)
        warm = payload["warm_arm_comparability"]
        self.assertTrue(warm["comparable_across_arms"], warm["reasons"])
        self.assertEqual(warm["warm_arms"], ["renkin:renkin-arm", "syntheseus:syntheseus-arm"])
        group = payload["groups"][0]
        self.assertEqual(group["warm_worker"]["init_elapsed_ms"], [4_000.0])
        self.assertEqual(group["warm_worker"]["amortized_init_per_target_ms"], [2_000.0])
        rendered = render_markdown(payload)
        self.assertIn("Warm-worker arms", rendered)
        self.assertNotIn("not comparable across these arms", rendered)

    def test_a_coarse_warm_timer_blocks_the_warm_column(self):
        records = [
            warm_row("renkin", "t0", 300.0), warm_row("renkin", "t1", 320.0),
            warm_row("synplanner", "t0", 300.0, timer_resolution_ms=100.0),
            warm_row("synplanner", "t1", 300.0, timer_resolution_ms=100.0),
        ]
        payload = summarize(records)
        warm = payload["warm_arm_comparability"]
        self.assertFalse(warm["comparable_across_arms"])
        self.assertTrue(any("cannot resolve" in reason for reason in warm["reasons"]))
        self.assertIn("not comparable across these arms", render_markdown(payload))

    def test_an_unmeasured_cross_target_state_blocks_the_warm_column(self):
        records = [
            warm_row("renkin", "t0", 300.0),
            warm_row("syntheseus", "t0", 900.0, cross_target_state="accumulating"),
        ]
        warm = summarize(records)["warm_arm_comparability"]
        self.assertFalse(warm["comparable_across_arms"])
        self.assertTrue(any("throughput figure" in reason for reason in warm["reasons"]))

    def test_a_restarted_worker_is_not_a_warm_arm(self):
        records = [warm_row("renkin", "t0", 300.0, process_count=500)]
        warm = summarize(records)["warm_arm_comparability"]
        self.assertFalse(warm["comparable_across_arms"])
        self.assertTrue(any("initialize exactly once" in reason for reason in warm["reasons"]))

    def test_a_cold_arm_claiming_the_warm_bracket_is_caught(self):
        records = [
            warm_row("renkin", "t0", 300.0),
            bracketed_row("syntheseus", "t0", 900.0, "warm_planner_call_only"),
        ]
        warm = summarize(records)["warm_arm_comparability"]
        self.assertFalse(warm["comparable_across_arms"])
        self.assertTrue(any("without warm-worker metadata" in reason for reason in warm["reasons"]))


class FourToolReportTests(unittest.TestCase):
    def test_wilson_handles_no_trials(self):
        self.assertIsNone(wilson_interval(0, 0))
        self.assertEqual(len(wilson_interval(1, 1)), 2)

    def test_percentile_uses_nearest_rank(self):
        self.assertIsNone(percentile([], 0.95))
        self.assertEqual(percentile([30, 10, 20], 0.95), 30)

    def test_summary_keeps_unmeasured_out_of_denominator(self):
        records = [row("renkin", "t0", True, 10), row("renkin", "t1", None, 20)]
        payload = summarize(records)
        group = payload["groups"][0]
        self.assertEqual(group["strict_route_to_shared_stock"]["successes"], 1)
        self.assertEqual(group["strict_route_to_shared_stock"]["trials"], 1)
        self.assertEqual(group["planning_elapsed_ms"]["median"], 15)
        self.assertEqual(group["planning_elapsed_ms"]["p95"], 20)

    def test_groups_are_tool_and_arm_specific(self):
        payload = summarize([row("renkin", "t0", True, 10), row("aizynthfinder", "t0", False, 20)])
        self.assertEqual([(g["tool"], g["arm_id"]) for g in payload["groups"]],
                         [("aizynthfinder", "aizynthfinder-arm"), ("renkin", "renkin-arm")])

    def test_markdown_has_denominators_and_excludes_popularity_metrics(self):
        markdown = render_markdown(summarize([row("renkin", "t0", True, 10)]))
        self.assertIn("1/1", markdown)
        self.assertIn("95% CI", markdown)
        self.assertIn("Popularity metrics: not included", markdown)
        self.assertNotIn("star", markdown.lower())

    def test_paired_comparison_uses_common_evaluable_targets(self):
        payload = summarize([
            row("renkin", "t0", True, 10),
            row("renkin", "t1", False, 10),
            row("aizynthfinder", "t0", False, 10),
            row("aizynthfinder", "t1", False, 10),
        ])
        comparison = next(iter(payload["paired_comparisons"].values()))
        self.assertEqual(comparison["paired_trials"], 2)
        self.assertEqual(comparison["left_wins"], 0)
        self.assertEqual(comparison["right_wins"], 1)
        self.assertEqual(comparison["ties"], 1)
        self.assertEqual(comparison["difference_left_minus_right"], -0.5)
        self.assertEqual(len(comparison["paired_bootstrap_95"]), 2)
        self.assertEqual(comparison["mcnemar_exact_two_sided_p"], 1.0)

    def test_planning_times_are_not_comparable_without_a_declared_bracket(self):
        payload = summarize([row("renkin", "t0", True, 10), row("aizynthfinder", "t0", True, 20)])
        comparability = payload["planning_time_comparability"]
        self.assertFalse(comparability["comparable_across_arms"])
        self.assertEqual(
            comparability["arms_without_a_declared_bracket"],
            ["aizynthfinder:aizynthfinder-arm", "renkin:renkin-arm"],
        )
        self.assertIn("not comparable across arms", render_markdown(payload))

    def test_planning_times_are_not_comparable_when_brackets_differ(self):
        left = bracketed_row("renkin", "t0", 10, "planner_call_only")
        right = bracketed_row("synplanner", "t0", 20, "whole_process_not_planner_only")
        comparability = summarize([left, right])["planning_time_comparability"]
        self.assertFalse(comparability["comparable_across_arms"])
        self.assertEqual(comparability["arms_without_a_declared_bracket"], [])
        self.assertEqual(
            comparability["declared_brackets"],
            ["planner_call_only", "whole_process_not_planner_only"],
        )
        self.assertIn("bracket planning time differently", comparability["reason"])

    def test_planning_times_are_comparable_under_one_shared_bracket(self):
        payload = summarize([
            bracketed_row("renkin", "t0", 10, "planner_call_only"),
            bracketed_row("syntheseus", "t0", 20, "planner_call_only"),
        ])
        comparability = payload["planning_time_comparability"]
        self.assertTrue(comparability["comparable_across_arms"])
        self.assertIsNone(comparability["reason"])
        self.assertNotIn("not comparable across arms", render_markdown(payload))

    def test_an_arm_reporting_no_planning_time_does_not_block_comparability(self):
        untimed = FourToolRecord(
            target_id="t0", target_smiles="CCO", sample_rank=0, tool="aizynthfinder",
            arm_id="aizynthfinder-arm", run_status="completed", route_found=True,
        )
        payload = summarize([bracketed_row("renkin", "t0", 10, "planner_call_only"), untimed])
        comparability = payload["planning_time_comparability"]
        self.assertTrue(comparability["comparable_across_arms"])
        self.assertEqual(
            comparability["arms_reporting_planning_time"], ["renkin:renkin-arm"]
        )


if __name__ == "__main__":
    unittest.main()
