#!/usr/bin/env python3
"""Syntheseus warm-worker arm: load the reaction model once, plan N targets.

The per-target formal runner (`run_syntheseus_target.py`) pays a LocalRetro
model load for every target, which is most of its measured time. Here the
model and the stock inventory are loaded once, in the initialization phase,
and only the search is timed.

A fresh search object is constructed per target because a Syntheseus search
algorithm owns the graph it built for its target; the construction happens
outside the timer, exactly as the model load does. The reaction model itself
is shared across targets, so whether its internal caches make later targets
cheaper is answered by the replay pass rather than assumed either way.
"""

from __future__ import annotations

import argparse
import json
import time
from pathlib import Path
from typing import Callable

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

TIMER_SOURCE = "in-process time.monotonic around RetroStarSearch.run_from_mol + route extraction"
TIMER_RESOLUTION_MS = 0.001
INIT_INCLUDES = [
    "process_start",
    "imports",
    "localretro_model_load",
    "stock_inventory_load",
]


def load_stock(path: str | Path) -> list[str]:
    return [
        line.split()[0]
        for line in Path(path).read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]


def make_planner(args: argparse.Namespace) -> tuple[Callable[[str], WarmPlanOutcome], float]:
    """Initialize Syntheseus once and return its per-target planner call."""
    started = time.monotonic()
    from syntheseus.interface.molecule import Molecule
    from syntheseus.reaction_prediction.inference import LocalRetroModel
    from syntheseus.search.algorithms.best_first.retro_star import RetroStarSearch
    from syntheseus.search.analysis.route_extraction import iter_routes_cost_order
    from syntheseus.search.mol_inventory import SmilesListInventory
    from syntheseus.search.node_evaluation.common import (
        ConstantNodeEvaluator,
        ReactionModelLogProbCost,
    )

    model = LocalRetroModel(model_dir=args.model_dir, device="cpu")
    inventory = SmilesListInventory(load_stock(args.stock))

    def plan(smiles: str) -> WarmPlanOutcome:
        # Construction is per-target by necessity (the algorithm owns its
        # search graph) and is therefore kept outside the timed call, like the
        # model load. Only run_from_mol and the rank-1 extraction are timed.
        search = RetroStarSearch(
            reaction_model=model,
            mol_inventory=inventory,
            limit_iterations=args.limit_iterations,
            limit_reaction_model_calls=args.limit_reaction_model_calls,
            time_limit_s=args.timeout_s,
            value_function=ConstantNodeEvaluator(constant=0.0),
            and_node_cost_fn=ReactionModelLogProbCost(),
        )
        graph, _ = search.run_from_mol(Molecule(smiles))
        routes = list(iter_routes_cost_order(graph, max_routes=1))
        return WarmPlanOutcome(route_found=bool(routes), route_count=len(routes))

    init_elapsed_ms = (time.monotonic() - started) * 1000
    return plan, init_elapsed_ms


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", required=True, help="frozen target manifest (JSONL)")
    parser.add_argument("--model-dir", required=True)
    parser.add_argument("--stock", required=True)
    parser.add_argument("--arm-id", default="syntheseus-0.8.0-localretro-retrostar-warm-worker")
    parser.add_argument("--limit-iterations", type=int, default=30)
    parser.add_argument("--limit-reaction-model-calls", type=int, default=1000)
    parser.add_argument("--timeout-s", type=float, default=120)
    parser.add_argument("--passes", type=int, default=2, help="2 runs the replay pass")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--tool-version")
    parser.add_argument("--resource-enforcement")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()

    targets = load_targets(args.targets, args.limit)
    process_started = time.monotonic()
    planner, init_elapsed_ms = make_planner(args)
    measurements = time_plan_order(targets, passes=args.passes, planner=planner)
    warm_run = build_warm_run(
        measurements,
        tool="syntheseus",
        arm_id=args.arm_id,
        timer_source=TIMER_SOURCE,
        timer_resolution_ms=TIMER_RESOLUTION_MS,
        init_includes=INIT_INCLUDES,
        init_elapsed_ms=init_elapsed_ms,
        process_wall_clock_ms=(time.monotonic() - process_started) * 1000,
        passes=args.passes,
        tool_version=args.tool_version,
        resource_enforcement=args.resource_enforcement,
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
