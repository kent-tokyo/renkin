#!/usr/bin/env python3
"""Common contract for the four-tool warm-worker arm (Arm L-W).

The formal four-tool adapters run one process per target, so every arm pays
its initialization once per target. That is symmetric and therefore fair, but
what it mostly measures is deployment cost: the Python arms load a torch model
500 times. ``docs/benchmark/four-tool-protocol.md`` forbids narrating that as
an inference-speed claim, and a speed claim therefore needs a warm arm --
initialize once, plan many targets.

This module is the measurement contract for that arm. It deliberately holds no
tool-specific code: each tool's runner produces a ``renkin-warm-arm/1``
artifact and this module decides whether the resulting planning times may be
read across arms at all. The decision is asserted here rather than left to the
reader, in the same spirit as ``four_tool_report.py``'s
``planning_time_comparability`` block.

Design rules the gates below enforce, and why each exists:

* **One initialization per run.** ``process_count`` must be 1. An arm that
  restarts its process between targets is a cold arm wearing a warm label.
* **One declared bracket, shared by every arm.** ``timing_bracket`` must be
  identical across arms. Arms have historically filled ``planning_elapsed_ms``
  with a planner-only timer, a whole-subprocess wall clock, or nothing.
* **Initialization never enters a per-target cell.** The init cost is reported
  once at worker level. A row whose planning time silently contains model load
  would make the warm arm the cold arm again, so the harness checks that the
  per-target times sum to no more than the process wall clock minus init.
* **Timer resolution must be fine enough for the measured magnitude.** A 0.1 s
  timer (SynPlanner's ``tree_search_stats.csv``) cannot resolve a warm target
  that takes a few hundred milliseconds. Such an arm is ``not_measured``, not
  rounded.
* **Cross-target state is disclosed, and the same gate applies to RENKIN.** A
  warm process may accumulate caches across targets. The replay pass (the same
  target list planned twice in one process) detects it. Where a tool's output
  format collapses duplicate targets the replay is unavailable, and the arm
  declares ``undetermined`` rather than ``init_only``.
* **Warm-up targets are excluded from statistics, by the same count for every
  arm.** The first targets in a warm process pay lazily-initialized work (JIT,
  allocator growth, first-call model graph capture).

None of these gates reward RENKIN. RENKIN's own arm is subject to each of
them, and the replay gate exists specifically to stop RENKIN's warm process
from claiming a speed that comes from reusing work across targets while a
competitor's arm cannot.
"""

from __future__ import annotations

import argparse
import json
import statistics
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

try:
    from .four_tool_record import TOOLS, FourToolRecord
except ImportError:  # direct script execution
    from four_tool_record import TOOLS, FourToolRecord

SCHEMA_VERSION = "renkin-warm-arm/1"

#: The only bracket a warm arm may declare. Named rather than free text so a
#: runner cannot quietly widen it: the timer starts immediately before the
#: planner call for one target and stops immediately after it returns, and it
#: contains no process start, no import, no model/template/stock load, no
#: search-object construction, and no route export or audit.
WARM_TIMING_BRACKET = "warm_planner_call_only"

#: Targets excluded from statistics at the start of a warm run. Identical for
#: every arm; an arm may not choose its own.
WARMUP_TARGETS = 3

#: An arm's planning times are refused when its timer cannot resolve them.
#: 0.1 s resolution against a 300 ms median is a 33% quantization error.
MAX_RESOLUTION_FRACTION_OF_MEDIAN = 0.05

#: Pass-2 being faster than pass-1 by more than this fraction is treated as
#: evidence of cross-target state, not noise.
REPLAY_SPEEDUP_TOLERANCE = 0.05

#: Below this many paired targets the replay medians are too noisy to separate
#: cache accumulation from scheduling jitter, so the state stays
#: ``undetermined`` instead of being declared either way on three samples.
MIN_PAIRED_REPLAY = 10

CROSS_TARGET_STATES = frozenset({"init_only", "accumulating", "undetermined"})


class WarmArmError(ValueError):
    """Raised when a warm-arm artifact violates this contract."""


@dataclass
class WarmTargetMeasurement:
    """One planner call inside a warm process."""

    target_id: str
    target_smiles: str
    sample_rank: int
    #: 1 for the first time this target was planned in this process, 2 for the
    #: replay pass. Any further pass is permitted and reported.
    pass_index: int
    #: Position in the process's plan order, counted from 0. Used to identify
    #: the warm-up targets without trusting the runner to exclude them.
    call_index: int
    planning_elapsed_ms: float | None
    route_found: bool | None
    run_status: str = "completed"
    route_artifact_sha256: str | None = None
    common_audit_status: str | None = None
    common_route_parseable: bool | None = None
    strict_route_to_shared_stock: bool | None = None
    failure_reason: str | None = None
    tool_reported_route_count: int | None = None

    def __post_init__(self) -> None:
        if self.pass_index < 1:
            raise WarmArmError("pass_index starts at 1")
        if self.call_index < 0:
            raise WarmArmError("call_index must be non-negative")
        if self.planning_elapsed_ms is not None and self.planning_elapsed_ms < 0:
            raise WarmArmError("planning_elapsed_ms must be non-negative")

    @property
    def is_warmup(self) -> bool:
        return self.call_index < WARMUP_TARGETS


@dataclass
class WarmWorkerManifest:
    """What one warm process did, measured at worker level."""

    tool: str
    arm_id: str
    #: How many OS processes planned the targets below. Must be 1.
    process_count: int
    #: Process start to immediately before the first planner call.
    init_elapsed_ms: float
    #: What that init covered, for the report body. Free text per tool.
    init_includes: list[str]
    #: Whole-process wall clock as observed by the launching harness.
    process_wall_clock_ms: float
    #: Smallest difference the arm's planner-only timer can express.
    timer_resolution_ms: float
    #: Where the number comes from, named precisely enough to dispute.
    timer_source: str
    cross_target_state: str
    cross_target_state_evidence: str
    timing_bracket: str = WARM_TIMING_BRACKET
    #: False where the tool's output format collapses duplicate targets, so
    #: the same list cannot be planned twice in one process and read back.
    replay_supported: bool = True
    resource_enforcement: str | None = None
    tool_version: str | None = None
    notes: list[str] = field(default_factory=list)

    def __post_init__(self) -> None:
        if self.tool not in TOOLS:
            raise WarmArmError(f"unsupported tool {self.tool!r}")
        if not self.arm_id:
            raise WarmArmError("arm_id is required")
        if self.cross_target_state not in CROSS_TARGET_STATES:
            raise WarmArmError(f"unsupported cross_target_state {self.cross_target_state!r}")
        if self.timer_resolution_ms <= 0:
            raise WarmArmError("timer_resolution_ms must be positive")
        if self.init_elapsed_ms < 0 or self.process_wall_clock_ms < 0:
            raise WarmArmError("elapsed values must be non-negative")
        if not self.timer_source:
            raise WarmArmError("timer_source is required")
        if not self.cross_target_state_evidence:
            raise WarmArmError("cross_target_state_evidence is required")


@dataclass
class WarmArmRun:
    """A warm-arm artifact: one worker manifest and its measurements."""

    manifest: WarmWorkerManifest
    targets: list[WarmTargetMeasurement]
    schema_version: str = SCHEMA_VERSION

    def __post_init__(self) -> None:
        if self.schema_version != SCHEMA_VERSION:
            raise WarmArmError(f"schema_version must be {SCHEMA_VERSION!r}")
        if not self.targets:
            raise WarmArmError("a warm run must contain at least one measurement")
        seen: set[tuple[str, int]] = set()
        for measurement in self.targets:
            key = (measurement.target_id, measurement.pass_index)
            if key in seen:
                raise WarmArmError(f"duplicate target/pass {key!r}")
            seen.add(key)

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema_version": self.schema_version,
            "manifest": vars(self.manifest),
            "targets": [vars(target) for target in self.targets],
        }

    def write(self, path: str | Path) -> None:
        Path(path).write_text(
            json.dumps(self.to_dict(), ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )

    def measured_targets(self, pass_index: int = 1) -> list[WarmTargetMeasurement]:
        """Measurements that count: one pass, warm-up targets excluded."""
        return [
            target
            for target in self.targets
            if target.pass_index == pass_index and not target.is_warmup
        ]


def load_run(path: str | Path) -> WarmArmRun:
    payload = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(payload, dict):
        raise WarmArmError("warm-arm artifact must be an object")
    if payload.get("schema_version") != SCHEMA_VERSION:
        raise WarmArmError(f"expected {SCHEMA_VERSION!r} artifact")
    try:
        manifest = WarmWorkerManifest(**payload["manifest"])
        targets = [WarmTargetMeasurement(**row) for row in payload["targets"]]
    except (KeyError, TypeError) as exc:
        raise WarmArmError(f"{path}: malformed warm-arm artifact: {exc}") from exc
    return WarmArmRun(manifest=manifest, targets=targets)


def _planning_times(targets: list[WarmTargetMeasurement]) -> list[float]:
    return [
        target.planning_elapsed_ms
        for target in targets
        if target.planning_elapsed_ms is not None
    ]


def audit_run(run: WarmArmRun) -> dict[str, Any]:
    """Check one arm against the warm contract, independently of the others.

    Returns a block naming each failed check. ``admissible`` false means this
    arm's planning times must be reported as ``not_measured`` rather than
    printed with a caveat.
    """
    manifest = run.manifest
    failures: list[str] = []
    warnings: list[str] = []

    if manifest.process_count != 1:
        failures.append(
            f"process_count is {manifest.process_count}: a warm arm initializes once"
        )
    if manifest.timing_bracket != WARM_TIMING_BRACKET:
        failures.append(
            f"timing_bracket is {manifest.timing_bracket!r}, not {WARM_TIMING_BRACKET!r}"
        )

    measured = run.measured_targets()
    times = _planning_times(measured)
    median = statistics.median(times) if times else None
    if not times:
        failures.append("no planner-only times after excluding warm-up targets")
    elif manifest.timer_resolution_ms > median * MAX_RESOLUTION_FRACTION_OF_MEDIAN:
        failures.append(
            f"timer resolution {manifest.timer_resolution_ms} ms cannot resolve a "
            f"{median:.1f} ms median (limit "
            f"{MAX_RESOLUTION_FRACTION_OF_MEDIAN:.0%} of the median)"
        )

    # Initialization must sit outside every per-target cell. If it leaked in,
    # the planner times plus init would exceed the wall clock of the process
    # that produced them.
    all_times = _planning_times(run.targets)
    accounted_ms = sum(all_times) + manifest.init_elapsed_ms
    if accounted_ms > manifest.process_wall_clock_ms * 1.02 + 1.0:
        failures.append(
            f"per-target planning times plus init ({accounted_ms:.1f} ms) exceed the "
            f"process wall clock ({manifest.process_wall_clock_ms:.1f} ms): the "
            "per-target timer is not planner-only"
        )

    if manifest.cross_target_state == "undetermined":
        warnings.append(
            "cross-target state undetermined: this arm cannot plan the same target "
            "twice in one process, so cache accumulation is not ruled out"
        )
    elif manifest.cross_target_state == "accumulating":
        warnings.append(
            "this arm reuses work across targets; its per-target time is a "
            "throughput figure and is not comparable with an arm that does not"
        )

    replay = replay_evidence(run)
    if manifest.replay_supported and replay["pass_2_present"]:
        speedup = replay["speedup_fraction"]
        if speedup is not None and replay["n_paired"] >= MIN_PAIRED_REPLAY:
            if speedup > REPLAY_SPEEDUP_TOLERANCE and manifest.cross_target_state == "init_only":
                failures.append(
                    f"replay pass is {speedup:.1%} faster than the first pass, "
                    "which contradicts cross_target_state=init_only"
                )
        elif speedup is not None:
            warnings.append(
                f"replay compared only {replay['n_paired']} targets (minimum "
                f"{MIN_PAIRED_REPLAY}): cross-target state is not decidable from this run"
            )
    elif manifest.replay_supported:
        failures.append("replay_supported is declared but no pass_index=2 measurements exist")

    return {
        "tool": manifest.tool,
        "arm_id": manifest.arm_id,
        "admissible": not failures,
        "failures": failures,
        "warnings": warnings,
        "declared_bracket": manifest.timing_bracket,
        "cross_target_state": manifest.cross_target_state,
        "n_targets_measured": len(measured),
        "n_warmup_excluded": sum(1 for target in run.targets if target.is_warmup),
        "planning_median_ms": median,
        "planning_p95_ms": (
            statistics.quantiles(times, n=20)[-1] if len(times) >= 20 else max(times, default=None)
        ),
        "init_elapsed_ms": manifest.init_elapsed_ms,
        "amortized_init_per_target_ms": (
            manifest.init_elapsed_ms / len(measured) if measured else None
        ),
        "replay": replay,
    }


def replay_evidence(run: WarmArmRun) -> dict[str, Any]:
    """Compare the first and second plan of each target in one process."""
    first = {
        target.target_id: target.planning_elapsed_ms
        for target in run.targets
        if target.pass_index == 1 and not target.is_warmup
    }
    second = {
        target.target_id: target.planning_elapsed_ms
        for target in run.targets
        if target.pass_index == 2
    }
    paired = [
        (first[target_id], second[target_id])
        for target_id in sorted(set(first) & set(second))
        if first[target_id] is not None and second[target_id] is not None
    ]
    if not paired:
        return {"pass_2_present": bool(second), "n_paired": 0, "speedup_fraction": None}
    pass1 = statistics.median(value for value, _ in paired)
    pass2 = statistics.median(value for _, value in paired)
    return {
        "pass_2_present": True,
        "n_paired": len(paired),
        "pass_1_median_ms": pass1,
        "pass_2_median_ms": pass2,
        "speedup_fraction": (pass1 - pass2) / pass1 if pass1 else None,
    }


def compare_arms(runs: list[WarmArmRun]) -> dict[str, Any]:
    """Decide whether these warm arms may be read against each other.

    Symmetry is checked on the facts, not asserted: the same target set, the
    same plan order, one shared declared bracket, and every arm admissible on
    its own terms.
    """
    audits = [audit_run(run) for run in runs]
    inadmissible = sorted(
        f"{audit['tool']}:{audit['arm_id']}" for audit in audits if not audit["admissible"]
    )
    brackets = sorted({run.manifest.timing_bracket for run in runs})

    target_sets = {}
    orders = {}
    for run in runs:
        key = f"{run.manifest.tool}:{run.manifest.arm_id}"
        measured = run.measured_targets()
        target_sets[key] = frozenset(target.target_id for target in measured)
        orders[key] = tuple(
            target.target_id
            for target in sorted(run.targets, key=lambda item: item.call_index)
            if target.pass_index == 1
        )
    distinct_sets = {value for value in target_sets.values()}
    distinct_orders = {value for value in orders.values()}

    reasons: list[str] = []
    if inadmissible:
        reasons.append("these arms fail the warm contract: " + ", ".join(inadmissible))
    if len(brackets) > 1:
        reasons.append("arms declare different timing brackets: " + ", ".join(brackets))
    if len(distinct_sets) > 1:
        reasons.append("arms did not measure the same target set")
    elif len(distinct_orders) > 1:
        reasons.append("arms planned the targets in different orders")
    accumulating = sorted(
        f"{run.manifest.tool}:{run.manifest.arm_id}"
        for run in runs
        if run.manifest.cross_target_state == "accumulating"
    )
    if accumulating:
        reasons.append(
            "these arms reuse work across targets, which is a throughput "
            "property: " + ", ".join(accumulating)
        )

    return {
        "schema_version": SCHEMA_VERSION,
        "arms": audits,
        "comparable_across_arms": not reasons,
        "reasons": reasons,
        "declared_brackets": brackets,
        "undetermined_cross_target_state": sorted(
            f"{run.manifest.tool}:{run.manifest.arm_id}"
            for run in runs
            if run.manifest.cross_target_state == "undetermined"
        ),
    }


def to_four_tool_rows(run: WarmArmRun) -> list[FourToolRecord]:
    """Convert a warm run into common per-target rows.

    ``cold_start_elapsed_ms`` is deliberately left unset: in a warm arm the
    initialization is paid once for the whole run, and dividing it across
    targets would invent a per-target cold start that nothing measured. It is
    reported at worker level in ``tool_specific.<tool>.warm_worker`` instead.
    """
    rows: list[FourToolRecord] = []
    manifest = run.manifest
    worker_block = {
        "warm_worker": {
            "init_elapsed_ms": manifest.init_elapsed_ms,
            "init_includes": list(manifest.init_includes),
            "process_count": manifest.process_count,
            "timer_source": manifest.timer_source,
            "timer_resolution_ms": manifest.timer_resolution_ms,
            "cross_target_state": manifest.cross_target_state,
            "cross_target_state_evidence": manifest.cross_target_state_evidence,
            "replay_supported": manifest.replay_supported,
        },
        "timing_bracket": manifest.timing_bracket,
    }
    if manifest.resource_enforcement:
        worker_block["resource_enforcement"] = manifest.resource_enforcement
    if manifest.tool_version:
        worker_block["warm_worker"]["tool_version"] = manifest.tool_version

    for target in run.measured_targets():
        tool_specific = {
            manifest.tool: {
                **worker_block,
                "warm_call_index": target.call_index,
                "warm_pass_index": target.pass_index,
            }
        }
        record = FourToolRecord(
            target_id=target.target_id,
            target_smiles=target.target_smiles,
            sample_rank=target.sample_rank,
            tool=manifest.tool,
            arm_id=manifest.arm_id,
            run_status=target.run_status,
            route_found=target.route_found if target.run_status == "completed" else None,
            tool_reported_route_count=target.tool_reported_route_count,
            common_route_parseable=target.common_route_parseable,
            strict_route_to_shared_stock=target.strict_route_to_shared_stock,
            common_audit_status=target.common_audit_status,
            planning_elapsed_ms=target.planning_elapsed_ms,
            route_artifact_sha256=target.route_artifact_sha256,
            failure_reason=target.failure_reason,
            tool_specific=tool_specific,
        )
        rows.append(record)
    return rows


def declare_cross_target_state(run: WarmArmRun) -> None:
    """Set ``cross_target_state`` from the replay measurement, not from belief.

    A warm process may legitimately reuse work across targets, but then its
    per-target number is a throughput figure rather than a latency one. Every
    arm is subject to this, RENKIN included: if its replay pass is faster than
    its first pass by more than the tolerance, the arm declares
    ``accumulating`` and ``compare_arms`` refuses to read it as latency.
    """
    if not run.manifest.replay_supported:
        run.manifest.cross_target_state = "undetermined"
        run.manifest.cross_target_state_evidence = (
            "run executed without a replay pass; cache accumulation not ruled out"
        )
        return
    evidence = replay_evidence(run)
    speedup = evidence.get("speedup_fraction")
    if speedup is None:
        run.manifest.cross_target_state = "undetermined"
        run.manifest.cross_target_state_evidence = "no paired replay measurements"
        return
    if evidence["n_paired"] < MIN_PAIRED_REPLAY:
        run.manifest.cross_target_state = "undetermined"
        run.manifest.cross_target_state_evidence = (
            f"replay compared {evidence['n_paired']} targets, fewer than the "
            f"{MIN_PAIRED_REPLAY} needed to separate cache accumulation from jitter "
            f"(observed {speedup:+.1%})"
        )
        return
    accumulating = speedup > REPLAY_SPEEDUP_TOLERANCE
    run.manifest.cross_target_state = "accumulating" if accumulating else "init_only"
    run.manifest.cross_target_state_evidence = (
        f"replay of {evidence['n_paired']} targets in the same process: "
        f"pass-1 median {evidence['pass_1_median_ms']:.2f} ms, "
        f"pass-2 median {evidence['pass_2_median_ms']:.2f} ms "
        f"({speedup:+.1%}; tolerance {REPLAY_SPEEDUP_TOLERANCE:.0%})"
    )


def plan_order(targets: list[dict[str, Any]], passes: int) -> list[tuple[int, int, dict[str, Any]]]:
    """Return ``(call_index, pass_index, target)`` in the order to be planned.

    Every arm plans the whole list once per pass, in the same order, so the
    symmetry check in :func:`compare_arms` can compare orders directly.
    """
    if passes < 1:
        raise WarmArmError("passes must be at least 1")
    order = []
    for pass_index in range(1, passes + 1):
        for position, target in enumerate(targets):
            order.append((len(targets) * (pass_index - 1) + position, pass_index, target))
    return order


def target_smiles_of(target: dict[str, Any]) -> str:
    try:
        return target.get("target_smiles") or target["canonical_smiles"]
    except KeyError as exc:
        raise WarmArmError(f"target manifest row has no SMILES: {exc}") from exc


def load_targets(path: str | Path, limit: int | None = None) -> list[dict[str, Any]]:
    rows = []
    with open(path, encoding="utf-8") as handle:
        for line in handle:
            if line.strip():
                rows.append(json.loads(line))
    if limit is not None:
        rows = rows[:limit]
    if not rows:
        raise WarmArmError(f"{path}: no targets")
    return rows


@dataclass
class WarmPlanOutcome:
    """What one planner call produced.

    ``planning_elapsed_ms`` lets an arm supply its own inner timer where the
    callable must also do work that does not belong in the bracket -- reading
    a tool's statistics object after the search, for instance. Left unset, the
    harness's timer around the whole call is used, which is the stricter of
    the two because it can only over-report.
    """

    route_found: bool
    route_count: int = 0
    planning_elapsed_ms: float | None = None


def time_plan_order(
    targets: list[dict[str, Any]],
    *,
    passes: int,
    planner: "Callable[[str], WarmPlanOutcome]",
) -> list[WarmTargetMeasurement]:
    """Time one planner call per entry of the plan order.

    ``planner`` takes a target SMILES and returns a :class:`WarmPlanOutcome`.
    It is the only thing inside the timer: no manifest lookup, no route
    export, no audit, no artifact write. A runner that needs any of those does
    them outside this loop. Tests inject a stub planner here, which is also
    why this harness carries no tool imports.
    """
    measurements = []
    for call_index, pass_index, target in plan_order(targets, passes):
        smiles = target_smiles_of(target)
        started = time.monotonic()
        outcome = planner(smiles)
        elapsed_ms = (time.monotonic() - started) * 1000
        if outcome.planning_elapsed_ms is not None:
            elapsed_ms = outcome.planning_elapsed_ms
        route_found, route_count = outcome.route_found, outcome.route_count
        measurements.append(
            WarmTargetMeasurement(
                target_id=target["target_id"],
                target_smiles=smiles,
                sample_rank=target.get("sample_rank", call_index % len(targets)),
                pass_index=pass_index,
                call_index=call_index,
                planning_elapsed_ms=elapsed_ms,
                route_found=route_found,
                tool_reported_route_count=route_count if route_found else None,
            )
        )
    return measurements


def build_warm_run(
    measurements: list[WarmTargetMeasurement],
    *,
    tool: str,
    arm_id: str,
    init_elapsed_ms: float,
    process_wall_clock_ms: float,
    passes: int,
    timer_source: str,
    timer_resolution_ms: float,
    init_includes: list[str],
    replay_supported: bool | None = None,
    tool_version: str | None = None,
    resource_enforcement: str | None = None,
    notes: list[str] | None = None,
) -> WarmArmRun:
    """Assemble an artifact and let the replay measurement set its state."""
    manifest = WarmWorkerManifest(
        tool=tool,
        arm_id=arm_id,
        process_count=1,
        init_elapsed_ms=init_elapsed_ms,
        init_includes=list(init_includes),
        process_wall_clock_ms=process_wall_clock_ms,
        timer_resolution_ms=timer_resolution_ms,
        timer_source=timer_source,
        timing_bracket=WARM_TIMING_BRACKET,
        cross_target_state="init_only",
        cross_target_state_evidence="pending replay comparison",
        replay_supported=passes >= 2 if replay_supported is None else replay_supported,
        tool_version=tool_version,
        resource_enforcement=resource_enforcement,
        notes=list(notes or []),
    )
    run = WarmArmRun(manifest=manifest, targets=measurements)
    declare_cross_target_state(run)
    return run


def render_markdown(comparison: dict[str, Any]) -> str:
    lines = [
        "# Warm-worker arm (Arm L-W)",
        "",
        f"Schema: `{comparison['schema_version']}`. Bracket: "
        f"`{', '.join(comparison['declared_brackets']) or 'none declared'}`.",
        "",
    ]
    if not comparison["comparable_across_arms"]:
        lines += [
            "> **These warm planning times may not be read across arms.** "
            + " ".join(f"{reason}." for reason in comparison["reasons"]),
            "",
        ]
    lines += [
        "| Tool / arm | Targets | Warm planning p50 / p95 (ms) | Init once (ms) | "
        "Init amortized per target (ms) | Cross-target state | Admissible |",
        "|---|---:|---:|---:|---:|---|---|",
    ]
    for arm in comparison["arms"]:
        median = arm["planning_median_ms"]
        p95 = arm["planning_p95_ms"]
        latency = "not_measured" if median is None else f"{median:.1f} / {p95:.1f}"
        amortized = arm["amortized_init_per_target_ms"]
        lines.append(
            f"| `{arm['tool']}` / `{arm['arm_id']}` | {arm['n_targets_measured']} | "
            f"{latency} | {arm['init_elapsed_ms']:.1f} | "
            f"{'n/a' if amortized is None else f'{amortized:.1f}'} | "
            f"{arm['cross_target_state']} | {'yes' if arm['admissible'] else 'no'} |"
        )
    for arm in comparison["arms"]:
        for failure in arm["failures"]:
            lines.append(f"\n- `{arm['tool']}` **fails**: {failure}")
        for warning in arm["warnings"]:
            lines.append(f"\n- `{arm['tool']}` note: {warning}")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runs", nargs="+", help="renkin-warm-arm/1 artifacts, one per arm")
    parser.add_argument("--rows-output", help="write common four-tool rows (JSONL) here")
    parser.add_argument("--json-output", help="write the comparison block here")
    parser.add_argument("--markdown-output", help="write the report table here")
    args = parser.parse_args()

    runs = [load_run(path) for path in args.runs]
    comparison = compare_arms(runs)
    if args.rows_output:
        lines = [row.to_json_line() for run in runs for row in to_four_tool_rows(run)]
        Path(args.rows_output).write_text(
            "\n".join(lines) + ("\n" if lines else ""), encoding="utf-8"
        )
    if args.json_output:
        Path(args.json_output).write_text(
            json.dumps(comparison, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
    if args.markdown_output:
        Path(args.markdown_output).write_text(render_markdown(comparison), encoding="utf-8")
    print(json.dumps(comparison, ensure_ascii=False, indent=2, sort_keys=True))
    return 0 if comparison["comparable_across_arms"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
