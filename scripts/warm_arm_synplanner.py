#!/usr/bin/env python3
"""SynPlanner warm-worker arm: one `synplan planning` process, N targets.

SynPlanner is warm by construction: its `planning` subcommand takes a target
file and plans every target in one process, so the policy network and the
value network are loaded once. The difficulty is not the warming, it is the
timer.

The only planner-only number SynPlanner exposes is `search_time` in
`tree_search_stats.csv`, written at 0.1 s resolution. Against a warm target
that takes a few hundred milliseconds that is a quantization error of tens of
percent, so this arm is expected to fail the resolution gate in
`scripts/warm_arm_protocol.py` and be reported as `not_measured` rather than
rounded into a comparison. The run is still worth producing: it gives the
arm's solve outcomes, its one-off initialization cost and its throughput.

Two consequences are declared in the artifact rather than left implicit:

* `timer_resolution_ms = 100`, which the protocol's gate acts on.
* `replay_supported = False`. SynPlanner's route export is a dictionary keyed
  by target SMILES, so planning the same target twice in one process collapses
  into one entry and the replay comparison is unavailable. The arm therefore
  declares `cross_target_state = undetermined`.

Closing this gap needs an in-process wrapper around SynPlanner's search API
with our own timer, the way the Syntheseus and AiZynthFinder arms do it. Until
that exists, a four-way warm latency table has three arms and a documented
hole, which is a better outcome than a fourth column that looks comparable.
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
        WarmTargetMeasurement,
        build_warm_run,
        load_targets,
        plan_order,
        target_smiles_of,
    )
except ImportError:  # direct script execution
    from warm_arm_protocol import (
        WarmArmError,
        WarmArmRun,
        WarmTargetMeasurement,
        build_warm_run,
        load_targets,
        plan_order,
        target_smiles_of,
    )

TIMER_SOURCE = "SynPlanner tree_search_stats.csv search_time (0.1 s resolution)"
TIMER_RESOLUTION_MS = 100.0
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


def build_run(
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
        timer_source=TIMER_SOURCE,
        timer_resolution_ms=TIMER_RESOLUTION_MS,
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


def run(args: argparse.Namespace) -> WarmArmRun:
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
    return build_run(
        stats,
        targets,
        arm_id=args.arm_id,
        init_elapsed_ms=derived_init_ms(stats, process_wall_clock_ms),
        process_wall_clock_ms=process_wall_clock_ms,
        tool_version=args.tool_version,
        resource_enforcement=args.resource_enforcement,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", required=True, help="frozen target manifest (JSONL)")
    parser.add_argument("--synplan", required=True)
    parser.add_argument("--config", required=True)
    parser.add_argument("--reaction-rules", required=True, dest="reaction_rules")
    parser.add_argument("--building-blocks", required=True, dest="building_blocks")
    parser.add_argument("--policy-network", required=True, dest="policy_network")
    parser.add_argument("--value-network", required=True, dest="value_network")
    parser.add_argument("--arm-id", default="synplanner-1.7.0-warm-worker")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--tool-version")
    parser.add_argument("--resource-enforcement")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    warm_run = run(args)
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
