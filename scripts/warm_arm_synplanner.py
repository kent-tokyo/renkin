#!/usr/bin/env python3
"""SynPlanner warm-worker arm, with the timer on our side.

SynPlanner is warm by construction: its `planning` subcommand plans a whole
target file in one process, so the policy and value networks load once. The
difficulty was never the warming, it was the timer. The CLI's only
planner-only number is `search_time` in `tree_search_stats.csv`, and
`Tree.to_stats_dict` writes it as `round(self.curr_time, 1)` — 0.1 s
resolution, a quantization error of tens of percent against a warm target of a
few hundred milliseconds. Its route export is also keyed by target SMILES, so
the same target cannot be planned twice in one process and read back, which
leaves the replay comparison unavailable.

So this runner has two modes:

* `--mode in-process` (default) loads SynPlanner's resources once through its
  own public helpers, then per target builds a `Tree` and times `tree.run()`
  with our timer. Tree construction sits outside the timer, exactly as the
  Syntheseus arm keeps its per-target search construction outside. This is the
  mode that makes the arm admissible: µs resolution and a real replay pass.
* `--mode cli` drives `synplan planning` and reads `tree_search_stats.csv`. It
  is kept because it is what a user reproduces from the public CLI, and it
  declares `timer_resolution_ms = 100` and `replay_supported = False` so the
  protocol's gates mark it `not_measured` rather than rounding it into a
  comparison.

The in-process mode mirrors `synplan.interfaces.cli.planning_cli`'s own
configuration handling (verified against synplanner 1.7.0) rather than
reimplementing it, so the arm stays a documented public configuration: the
same YAML, the same policy and evaluation construction, the same
`Tree`. Nothing about the search is tuned here.

A target that is already a building block is not searched by SynPlanner at all
("buy it instead"). That outcome is recorded as a measured, unsolved target
with the membership check's own time, and flagged, rather than dropped — the
protocol requires every arm to report the same target set.
"""

from __future__ import annotations

import argparse
import csv
import json
import subprocess
import time
from pathlib import Path
from typing import Any

try:
    from .warm_arm_protocol import (
        WarmArmError,
        WarmArmRun,
        WarmPlanOutcome,
        WarmTargetMeasurement,
        build_warm_run,
        load_targets,
        plan_order,
        target_smiles_of,
        time_plan_order,
    )
except ImportError:  # direct script execution
    from warm_arm_protocol import (
        WarmArmError,
        WarmArmRun,
        WarmPlanOutcome,
        WarmTargetMeasurement,
        build_warm_run,
        load_targets,
        plan_order,
        target_smiles_of,
        time_plan_order,
    )

CLI_TIMER_SOURCE = "SynPlanner tree_search_stats.csv search_time (0.1 s resolution)"
CLI_TIMER_RESOLUTION_MS = 100.0
IN_PROCESS_TIMER_SOURCE = "in-process time.monotonic around synplan Tree.run()"
IN_PROCESS_TIMER_RESOLUTION_MS = 0.001
INIT_INCLUDES = [
    "process_start",
    "imports",
    "policy_network_load",
    "value_network_load",
    "reaction_rules_load",
    "building_blocks_load",
]
TARGET_COLUMNS = ("target_smiles", "smiles", "molecule", "target")


def build_command(args: argparse.Namespace, target_file: Path, results_dir: Path) -> list[str]:
    return [
        args.synplan, "planning",
        "--config", args.config,
        "--targets", str(target_file),
        "--reaction_rules", args.reaction_rules,
        "--building_blocks", args.building_blocks,
        "--policy_network", args.policy_network,
        "--value_network", args.value_network,
        "--results_dir", str(results_dir),
        "--export_routes",
    ]


def parse_search_stats(path: str | Path) -> list[dict[str, Any]]:
    """Read `tree_search_stats.csv` in the order SynPlanner planned.

    The file is one row per target in input order. Only the two fields this
    arm needs are extracted, and a missing `search_time` is kept as None
    instead of being guessed from anything else.
    """
    with open(path, encoding="utf-8", newline="") as handle:
        rows = list(csv.DictReader(handle))
    if not rows:
        raise WarmArmError(f"{path}: SynPlanner wrote no search statistics")
    parsed = []
    for row in rows:
        smiles = next((row[name] for name in TARGET_COLUMNS if row.get(name)), None)
        raw_time = row.get("search_time")
        try:
            search_time_ms = None if raw_time in (None, "") else float(raw_time) * 1000
        except ValueError as exc:
            raise WarmArmError(f"{path}: unparseable search_time {raw_time!r}") from exc
        parsed.append({
            "target_smiles": smiles,
            "search_time_ms": search_time_ms,
            "num_routes": _optional_int(row.get("num_routes") or row.get("number_of_routes")),
            "solved": _optional_bool(row.get("solved") or row.get("is_solved")),
        })
    return parsed


def _optional_int(value: Any) -> int | None:
    try:
        return None if value in (None, "") else int(float(value))
    except (TypeError, ValueError):
        return None


def _optional_bool(value: Any) -> bool | None:
    if value in (None, ""):
        return None
    return str(value).strip().lower() in {"1", "true", "yes"}


def measurements_from_stats(
    stats: list[dict[str, Any]], targets: list[dict[str, Any]]
) -> list[WarmTargetMeasurement]:
    """Map the statistics rows onto the plan order, positionally."""
    if len(stats) != len(targets):
        raise WarmArmError(
            f"SynPlanner reported {len(stats)} rows for {len(targets)} planned targets"
        )
    measurements = []
    for (call_index, pass_index, target), row in zip(plan_order(targets, 1), stats):
        smiles = target_smiles_of(target)
        reported = row["target_smiles"]
        if reported and reported != smiles:
            raise WarmArmError(
                f"plan order mismatch at position {call_index}: "
                f"expected {smiles!r}, SynPlanner reported {reported!r}"
            )
        route_count = row["num_routes"]
        solved = row["solved"]
        if solved is None:
            solved = bool(route_count) if route_count is not None else False
        measurements.append(
            WarmTargetMeasurement(
                target_id=target["target_id"],
                target_smiles=smiles,
                sample_rank=target.get("sample_rank", call_index),
                pass_index=pass_index,
                call_index=call_index,
                planning_elapsed_ms=row["search_time_ms"],
                route_found=solved,
                tool_reported_route_count=route_count if solved else None,
            )
        )
    return measurements


def build_cli_run(
    stats: list[dict[str, Any]],
    targets: list[dict[str, Any]],
    *,
    arm_id: str,
    init_elapsed_ms: float,
    process_wall_clock_ms: float,
    tool_version: str | None = None,
    resource_enforcement: str | None = None,
) -> WarmArmRun:
    return build_warm_run(
        measurements_from_stats(stats, targets),
        tool="synplanner",
        arm_id=arm_id,
        init_elapsed_ms=init_elapsed_ms,
        process_wall_clock_ms=process_wall_clock_ms,
        passes=1,
        timer_source=CLI_TIMER_SOURCE,
        timer_resolution_ms=CLI_TIMER_RESOLUTION_MS,
        init_includes=INIT_INCLUDES,
        replay_supported=False,
        tool_version=tool_version,
        resource_enforcement=resource_enforcement,
        notes=[
            "search_time is written at 0.1 s resolution, which the protocol's "
            "resolution gate rejects for warm-scale latencies.",
            "The route export is keyed by target SMILES, so the same target cannot "
            "be planned twice in one process and read back: no replay evidence.",
            "init_elapsed_ms is derived (process wall clock minus the reported "
            "search times), not measured inside the process.",
        ],
    )


def derived_init_ms(stats: list[dict[str, Any]], process_wall_clock_ms: float) -> float:
    """Initialization as the residual of the process wall clock.

    SynPlanner reports no initialization time, and this arm runs its CLI
    rather than its API, so the residual is the only number available. It is
    labelled as derived in the artifact's notes so the report does not present
    it as a measurement.
    """
    planned = sum(row["search_time_ms"] or 0.0 for row in stats)
    return max(process_wall_clock_ms - planned, 0.0)


def run_cli(args: argparse.Namespace) -> WarmArmRun:
    targets = load_targets(args.targets, args.limit)
    work = Path(args.output).with_suffix("")
    work.mkdir(parents=True, exist_ok=True)
    target_file = work / "targets.smi"
    target_file.write_text(
        "\n".join(target_smiles_of(target) for target in targets) + "\n", encoding="utf-8"
    )
    results_dir = work / "synplan-results"
    results_dir.mkdir(exist_ok=True)
    started = time.monotonic()
    completed = subprocess.run(
        build_command(args, target_file, results_dir), check=False, capture_output=True, text=True
    )
    process_wall_clock_ms = (time.monotonic() - started) * 1000
    if completed.returncode != 0:
        raise WarmArmError(completed.stderr.strip()[-2000:] or "synplan planning failed")
    stats_path = results_dir / "tree_search_stats.csv"
    if not stats_path.exists():
        raise WarmArmError(f"missing SynPlanner statistics: {stats_path}")
    stats = parse_search_stats(stats_path)
    return build_cli_run(
        stats,
        targets,
        arm_id=args.arm_id,
        init_elapsed_ms=derived_init_ms(stats, process_wall_clock_ms),
        process_wall_clock_ms=process_wall_clock_ms,
        tool_version=args.tool_version,
        resource_enforcement=args.resource_enforcement,
    )


def make_planner(
    args: argparse.Namespace,
) -> tuple[Any, float, list[list[dict[str, Any]]]]:
    """Load SynPlanner's resources once and return its per-target planner call.

    The configuration handling mirrors ``synplan.interfaces.cli.planning_cli``
    so this stays the tool's own documented public configuration: the same
    YAML keys, the same policy and evaluation construction, the same ``Tree``.
    Only the loop and the timer are ours.
    """
    started = time.monotonic()
    import yaml
    from synplan.chem.utils import mol_from_smiles
    from synplan.mcts.config import CombinedPolicyConfig
    from synplan.mcts.evaluation import (
        PolicyEvaluationConfig,
        RandomEvaluationConfig,
        RDKitEvaluationConfig,
        RolloutEvaluationConfig,
        ValueNetworkEvaluationConfig,
    )
    from synplan.mcts.search import build_target_routes
    from synplan.mcts.tree import Tree, TreeConfig
    from synplan.ml.config import PolicyNetworkConfig
    from synplan.utils.loading import (
        load_building_blocks,
        load_combined_policy_function,
        load_evaluation_function,
        load_policy_function,
        load_reaction_rules,
    )

    with open(args.config, encoding="utf-8") as handle:
        config = yaml.safe_load(handle)
    search_config = dict(config["tree"])
    if "combined_policy" in config:
        policy_function = load_combined_policy_function(
            combined_config=CombinedPolicyConfig.from_dict(config["combined_policy"])
        )
    else:
        policy_function = load_policy_function(
            policy_config=PolicyNetworkConfig.from_dict(
                {**config["node_expansion"], "weights_path": args.policy_network}
            )
        )
    reaction_rules = load_reaction_rules(args.reaction_rules)
    building_blocks = load_building_blocks(args.building_blocks, standardize=False)

    node_evaluation = config.get("node_evaluation", {})
    evaluation_type = node_evaluation.get("evaluation_type", "rollout")
    normalize = node_evaluation.get("normalize", False)
    if evaluation_type == "gcn":
        if not args.value_network:
            raise WarmArmError("value_network is required when evaluation_type is 'gcn'")
        evaluation_config = ValueNetworkEvaluationConfig(
            weights_path=args.value_network, normalize=normalize
        )
    elif evaluation_type == "rollout":
        evaluation_config = RolloutEvaluationConfig(
            policy_network=policy_function,
            reaction_rules=reaction_rules,
            building_blocks=building_blocks,
            min_mol_size=search_config.get("min_mol_size", 6),
            max_depth=search_config.get("max_depth", 6),
            normalize=normalize,
        )
    elif evaluation_type == "random":
        evaluation_config = RandomEvaluationConfig(normalize=normalize)
    elif evaluation_type == "policy":
        evaluation_config = PolicyEvaluationConfig(normalize=normalize)
    elif evaluation_type == "rdkit":
        evaluation_config = RDKitEvaluationConfig(
            score_function=node_evaluation.get("score_function", "sascore"),
            normalize=normalize,
        )
    else:
        raise WarmArmError(f"unknown evaluation_type {evaluation_type!r}")
    evaluation_function = load_evaluation_function(evaluation_config)

    tree_config = TreeConfig.from_dict(search_config)
    tree_config.silent = True
    collected_routes: list[list[dict[str, Any]]] = []

    def plan(smiles: str) -> WarmPlanOutcome:
        target_mol = mol_from_smiles(smiles)
        if str(target_mol) in building_blocks:
            # SynPlanner does not search a target that is already purchasable.
            # Recorded as a measured, unsolved target so the arm still reports
            # the same target set as the others.
            collected_routes.append([])
            return WarmPlanOutcome(route_found=False, route_count=0)
        # Tree construction is per-target by necessity and is kept outside the
        # timed call, like the model load.
        tree = Tree(
            target=target_mol,
            config=tree_config,
            reaction_rules=reaction_rules,
            building_blocks=building_blocks,
            expansion_function=policy_function,
            evaluation_function=evaluation_function,
        )
        started_call = time.monotonic()
        tree.run()
        elapsed_ms = (time.monotonic() - started_call) * 1000
        # Route extraction walks the finished tree, so it is outside the
        # bracket this arm declares.
        routes = build_target_routes(tree)
        collected_routes.append(routes)
        return WarmPlanOutcome(
            route_found=bool(tree.winning_nodes),
            route_count=len(routes),
            planning_elapsed_ms=elapsed_ms,
        )

    init_elapsed_ms = (time.monotonic() - started) * 1000
    return plan, init_elapsed_ms, collected_routes


def attach_route_artifacts(
    measurements: list[WarmTargetMeasurement],
    collected_routes: list[list[dict[str, Any]]],
    *,
    routes_dir: Path | None = None,
) -> None:
    """Record the rank-1 route hash, and optionally the route itself.

    The routes are collected in plan order, which is the order of the
    measurements, so they are paired positionally rather than by SMILES: in a
    replay run the same target appears twice.
    """
    if len(collected_routes) != len(measurements):
        raise WarmArmError(
            f"collected {len(collected_routes)} route lists for {len(measurements)} measurements"
        )
    if routes_dir is not None:
        routes_dir.mkdir(parents=True, exist_ok=True)
    for measurement, routes in zip(measurements, collected_routes):
        if not routes:
            continue
        measurement.route_artifact_sha256 = canonical_sha256(routes[0])
        if routes_dir is not None and measurement.pass_index == 1:
            path = routes_dir / f"{measurement.target_id}.json"
            path.write_text(json.dumps({"0": routes[0]}), encoding="utf-8")


def canonical_sha256(value: Any) -> str:
    import hashlib

    encoded = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def build_in_process_run(
    measurements: list[WarmTargetMeasurement],
    *,
    arm_id: str,
    init_elapsed_ms: float,
    process_wall_clock_ms: float,
    passes: int,
    tool_version: str | None = None,
    resource_enforcement: str | None = None,
) -> WarmArmRun:
    return build_warm_run(
        measurements,
        tool="synplanner",
        arm_id=arm_id,
        init_elapsed_ms=init_elapsed_ms,
        process_wall_clock_ms=process_wall_clock_ms,
        passes=passes,
        timer_source=IN_PROCESS_TIMER_SOURCE,
        timer_resolution_ms=IN_PROCESS_TIMER_RESOLUTION_MS,
        init_includes=INIT_INCLUDES,
        tool_version=tool_version,
        resource_enforcement=resource_enforcement,
        notes=[
            "Configuration handling mirrors synplan.interfaces.cli.planning_cli; "
            "the loop and the timer are the harness's.",
            "tree_search_stats.csv's search_time is not used: it is rounded to 0.1 s.",
            "A target already in the building blocks is recorded unsolved and unsearched, "
            "which is SynPlanner's own behaviour.",
        ],
    )


def run_in_process(args: argparse.Namespace) -> WarmArmRun:
    targets = load_targets(args.targets, args.limit)
    process_started = time.monotonic()
    planner, init_elapsed_ms, collected_routes = make_planner(args)
    measurements = time_plan_order(targets, passes=args.passes, planner=planner)
    work = Path(args.output).with_suffix("")
    attach_route_artifacts(measurements, collected_routes, routes_dir=work / "routes")
    return build_in_process_run(
        measurements,
        arm_id=args.arm_id,
        init_elapsed_ms=init_elapsed_ms,
        process_wall_clock_ms=(time.monotonic() - process_started) * 1000,
        passes=args.passes,
        tool_version=args.tool_version,
        resource_enforcement=args.resource_enforcement,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", required=True, help="frozen target manifest (JSONL)")
    parser.add_argument(
        "--mode", choices=("in-process", "cli"), default="in-process",
        help="in-process owns the timer; cli reads SynPlanner's 0.1 s search_time",
    )
    parser.add_argument("--synplan", help="synplan executable (--mode cli only)")
    parser.add_argument("--passes", type=int, default=2, help="2 runs the replay pass")
    parser.add_argument("--config", required=True)
    parser.add_argument("--reaction-rules", required=True, dest="reaction_rules")
    parser.add_argument("--building-blocks", required=True, dest="building_blocks")
    parser.add_argument("--policy-network", required=True, dest="policy_network")
    parser.add_argument(
        "--value-network", dest="value_network", default="",
        help="required for --mode cli and for evaluation_type=gcn",
    )
    parser.add_argument("--arm-id")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--tool-version")
    parser.add_argument("--resource-enforcement")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    if args.mode == "cli":
        if not args.synplan or not args.value_network:
            parser.error("--mode cli requires --synplan and --value-network")
        args.arm_id = args.arm_id or "synplanner-1.7.0-cli-batch"
        warm_run = run_cli(args)
    else:
        args.arm_id = args.arm_id or "synplanner-1.7.0-warm-worker"
        warm_run = run_in_process(args)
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
