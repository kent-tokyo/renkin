#!/usr/bin/env python3
"""AiZynthFinder warm-worker arm: load the policies once, plan N targets.

The formal arm runs one `aizynthcli` container per target precisely so a
per-target wall-clock deadline can be authoritative, and therefore reloads the
expansion policy and the filter model 500 times. That cost is deployment cost.

This arm instead drives AiZynthFinder's documented Python API in one process:
`AiZynthFinder(configfile=...)` plus the policy selection is the initialization,
and only `tree_search()` and the rank-1 route build are timed. The timer is
ours, not AiZynthFinder's self-reported `search_time`: that field is a
tool-defined lifecycle which the four-tool protocol keeps in `tool_specific`
rather than in a common column, and it is recorded here the same way for
cross-checking.
"""

from __future__ import annotations

import argparse
import json
import time
from typing import Any, Callable

try:
    from .warm_arm_protocol import (
        WarmPlanOutcome,
        build_warm_run,
        load_targets,
        time_plan_order,
    )
except ImportError:  # direct script execution
    from warm_arm_protocol import (
        WarmPlanOutcome,
        build_warm_run,
        load_targets,
        time_plan_order,
    )

TIMER_SOURCE = "in-process time.monotonic around AiZynthFinder.tree_search + build_routes"
TIMER_RESOLUTION_MS = 0.001
INIT_INCLUDES = [
    "process_start",
    "imports",
    "expansion_policy_load",
    "filter_policy_load",
    "stock_load",
]


def make_planner(args: argparse.Namespace) -> tuple[Callable[[str], WarmPlanOutcome], float, Any]:
    """Initialize AiZynthFinder once and return its per-target planner call."""
    started = time.monotonic()
    from aizynthfinder.aizynthfinder import AiZynthFinder

    finder = AiZynthFinder(configfile=args.config)
    finder.stock.select(args.stock_key)
    finder.expansion_policy.select(args.expansion_policy_key)
    if args.filter_policy_key:
        finder.filter_policy.select(args.filter_policy_key)

    def plan(smiles: str) -> WarmPlanOutcome:
        finder.target_smiles = smiles
        started = time.monotonic()
        finder.tree_search()
        finder.build_routes()
        elapsed_ms = (time.monotonic() - started) * 1000
        # `is_solved` is AiZynthFinder's own success signal; a non-empty route
        # collection does not imply a solved target, exactly as the per-target
        # adapter documents. Reading the statistics object walks the search
        # tree, so it is deliberately outside the inner timer reported above.
        stats = finder.extract_statistics()
        return WarmPlanOutcome(
            route_found=bool(stats.get("is_solved")),
            route_count=len(finder.routes),
            planning_elapsed_ms=elapsed_ms,
        )

    init_elapsed_ms = (time.monotonic() - started) * 1000
    return plan, init_elapsed_ms, finder


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", required=True, help="frozen target manifest (JSONL)")
    parser.add_argument("--config", required=True, help="aizynthfinder YAML config")
    parser.add_argument("--stock-key", default="stock")
    parser.add_argument("--expansion-policy-key", default="uspto")
    parser.add_argument("--filter-policy-key", default="")
    parser.add_argument("--arm-id", default="aizynthfinder-4.4.1-warm-worker")
    parser.add_argument("--passes", type=int, default=2, help="2 runs the replay pass")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--tool-version")
    parser.add_argument("--resource-enforcement")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    targets = load_targets(args.targets, args.limit)
    process_started = time.monotonic()
    planner, init_elapsed_ms, _finder = make_planner(args)
    measurements = time_plan_order(targets, passes=args.passes, planner=planner)
    warm_run = build_warm_run(
        measurements,
        tool="aizynthfinder",
        arm_id=args.arm_id,
        init_elapsed_ms=init_elapsed_ms,
        process_wall_clock_ms=(time.monotonic() - process_started) * 1000,
        passes=args.passes,
        timer_source=TIMER_SOURCE,
        timer_resolution_ms=TIMER_RESOLUTION_MS,
        init_includes=INIT_INCLUDES,
        tool_version=args.tool_version,
        resource_enforcement=args.resource_enforcement,
        notes=[
            "AiZynthFinder's own search_time is a tool-defined lifecycle and is not "
            "the number in planning_elapsed_ms; the timer here is the harness's.",
        ],
    )
    warm_run.write(args.output)
    print(json.dumps({
        "schema_version": warm_run.schema_version,
        "n_measurements": len(warm_run.targets),
        "cross_target_state": warm_run.manifest.cross_target_state,
        "init_elapsed_ms": warm_run.manifest.init_elapsed_ms,
    }, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
