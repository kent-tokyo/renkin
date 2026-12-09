#!/usr/bin/env python3
"""RENKIN warm-worker arm: one process, one initialization, N targets.

This arm claims no facility the competitor arms lack. `renkin-bench` loads the
templates and the stock once, then calls the planner per target with an
in-process timer that brackets the planner call only (`BenchResult.time_ms`),
and reports the initialization separately (`BenchReport.init_elapsed_ms`).
Those are exactly the three numbers the warm contract asks every arm for.

The replay pass is produced by listing each target twice in one input file:
`renkin-bench` keeps one result per input line in order, so the second
occurrence of a target measures what the process had already learned from the
first. That is how `cross_target_state` is evidenced rather than asserted —
see `scripts/warm_arm_protocol.py`.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import time
from pathlib import Path
from typing import Any

try:
    from .warm_arm_protocol import (
        WARM_TIMING_BRACKET,
        WarmArmError,
        WarmArmRun,
        WarmTargetMeasurement,
        WarmWorkerManifest,
        declare_cross_target_state,
        load_targets,
        target_smiles_of,
    )
except ImportError:  # direct script execution
    from warm_arm_protocol import (
        WARM_TIMING_BRACKET,
        WarmArmError,
        WarmArmRun,
        WarmTargetMeasurement,
        WarmWorkerManifest,
        declare_cross_target_state,
        load_targets,
        target_smiles_of,
    )

#: `BenchResult.time_ms` comes from `Instant::elapsed` around the planner call.
TIMER_SOURCE = "renkin-bench BenchResult.time_ms (std::time::Instant around find_routes)"
TIMER_RESOLUTION_MS = 0.001
INIT_INCLUDES = ["process_start", "template_load", "stock_load", "engine_construction"]



def write_input(targets: list[dict[str, Any]], path: Path, *, passes: int) -> None:
    """Write the plan order: the whole list once per pass, in the same order."""
    lines = []
    for _ in range(passes):
        for target in targets:
            smiles = target_smiles_of(target)
            lines.append(f"{smiles} {target['target_id']}")
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def build_command(args: argparse.Namespace, input_path: Path) -> list[str]:
    command = [
        args.renkin_bench,
        "--input", str(input_path),
        "--building-blocks", args.stock,
        "--templates", args.templates,
        "--depth", str(args.depth),
        "--beam-width", str(args.beam_width),
        "--max-routes", str(args.max_routes),
        "--include-routes",
    ]
    if args.max_expansions is not None:
        command += ["--max-expansions", str(args.max_expansions)]
    # Anything else this arm pins (search mode, diagnostics, a guard policy and
    # its sidecar) is passed through verbatim and recorded in the artifact, so
    # the configuration is disputable from the artifact alone rather than from
    # the operator's memory of what they typed.
    command += list(args.bench_arg or [])
    return command


def measurements_from_report(
    report: dict[str, Any], targets: list[dict[str, Any]], *, passes: int
) -> list[WarmTargetMeasurement]:
    """Map `renkin-bench` results back onto plan order.

    The mapping is positional, not by SMILES: in a replay run the same target
    appears twice and only its position distinguishes the two measurements.
    """
    results = report["results"]
    expected = len(targets) * passes
    if len(results) != expected:
        raise WarmArmError(f"expected {expected} results in plan order, got {len(results)}")
    measurements = []
    for call_index, result in enumerate(results):
        target = targets[call_index % len(targets)]
        pass_index = call_index // len(targets) + 1
        best_route = result.get("best_route")
        measurements.append(
            WarmTargetMeasurement(
                target_id=target["target_id"],
                target_smiles=target_smiles_of(target),
                sample_rank=target.get("sample_rank", call_index % len(targets)),
                pass_index=pass_index,
                call_index=call_index,
                planning_elapsed_ms=result["time_ms"],
                route_found=bool(result["solved"]),
                tool_reported_route_count=result.get("routes_found") if result["solved"] else None,
                route_artifact_sha256=None if best_route is None else _route_sha256(best_route),
            )
        )
    return measurements


def _route_sha256(route: Any) -> str:
    import hashlib

    encoded = json.dumps(route, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def build_run(
    report: dict[str, Any],
    targets: list[dict[str, Any]],
    *,
    passes: int,
    arm_id: str,
    process_wall_clock_ms: float,
    tool_version: str | None = None,
    resource_enforcement: str | None = None,
    command: list[str] | None = None,
) -> WarmArmRun:
    measurements = measurements_from_report(report, targets, passes=passes)
    manifest = WarmWorkerManifest(
        tool="renkin",
        arm_id=arm_id,
        process_count=1,
        init_elapsed_ms=report["init_elapsed_ms"],
        init_includes=list(INIT_INCLUDES),
        process_wall_clock_ms=process_wall_clock_ms,
        timer_resolution_ms=TIMER_RESOLUTION_MS,
        timer_source=TIMER_SOURCE,
        timing_bracket=WARM_TIMING_BRACKET,
        cross_target_state="init_only",
        cross_target_state_evidence="pending replay comparison",
        replay_supported=passes >= 2,
        tool_version=tool_version,
        resource_enforcement=resource_enforcement,
        notes=[] if command is None else ["command: " + " ".join(command)],
    )
    run = WarmArmRun(manifest=manifest, targets=measurements)
    declare_cross_target_state(run)
    return run


def run(args: argparse.Namespace) -> WarmArmRun:
    targets = load_targets(args.targets, args.limit)
    work = Path(args.output).with_suffix("")
    work.mkdir(parents=True, exist_ok=True)
    input_path = work / "plan-order.smi"
    write_input(targets, input_path, passes=args.passes)
    command = build_command(args, input_path)
    started = time.monotonic()
    completed = subprocess.run(command, check=False, capture_output=True, text=True)
    process_wall_clock_ms = (time.monotonic() - started) * 1000
    if completed.returncode != 0:
        detail = completed.stderr.strip()[-2000:] or "renkin-bench failed"
        raise WarmArmError(detail)
    report = json.loads(completed.stdout)
    (work / "renkin-bench-report.json").write_text(completed.stdout, encoding="utf-8")
    return build_run(
        report,
        targets,
        passes=args.passes,
        arm_id=args.arm_id,
        process_wall_clock_ms=process_wall_clock_ms,
        tool_version=args.tool_version,
        resource_enforcement=args.resource_enforcement,
        command=command,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", required=True, help="frozen target manifest (JSONL)")
    parser.add_argument("--stock", required=True)
    parser.add_argument("--templates", required=True)
    parser.add_argument("--renkin-bench", default="target/release/renkin-bench")
    parser.add_argument("--arm-id", default="renkin-warm-worker-shared-stock")
    parser.add_argument("--depth", type=int, default=5)
    parser.add_argument("--beam-width", type=int, default=100)
    parser.add_argument("--max-routes", type=int, default=5)
    parser.add_argument("--max-expansions", type=int)
    parser.add_argument(
        "--bench-arg", action="append",
        help="extra renkin-bench argument to pin this arm's configuration (repeatable)",
    )
    parser.add_argument("--passes", type=int, default=2, help="2 runs the replay pass")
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
