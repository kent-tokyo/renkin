#!/usr/bin/env python3
"""Summarize ``renkin-four-tool-row/1`` records for a benchmark report.

No popularity or repository metadata is included.  The report is deliberately
about measured outcomes and denominators, with unavailable measurements kept
out of the corresponding rate rather than treated as failures.
"""

from __future__ import annotations

import argparse
import json
import math
import random
from collections import Counter, defaultdict
from pathlib import Path
from statistics import median

try:
    from .four_tool_record import FourToolRecord, load_records
    from .warm_arm_protocol import (
        MAX_RESOLUTION_FRACTION_OF_MEDIAN,
        WARM_TIMING_BRACKET,
    )
except ImportError:  # direct ``python scripts/four_tool_report.py`` execution
    from four_tool_record import FourToolRecord, load_records
    from warm_arm_protocol import MAX_RESOLUTION_FRACTION_OF_MEDIAN, WARM_TIMING_BRACKET


def wilson_interval(successes: int, trials: int, z: float = 1.959963984540054) -> list[float] | None:
    if trials == 0:
        return None
    p = successes / trials
    denominator = 1 + z * z / trials
    centre = (p + z * z / (2 * trials)) / denominator
    margin = z * math.sqrt(p * (1 - p) / trials + z * z / (4 * trials * trials)) / denominator
    return [max(0.0, centre - margin), min(1.0, centre + margin)]


def _rate(values: list[bool | None]) -> dict[str, object]:
    measured = [value for value in values if value is not None]
    successes = sum(measured)
    return {
        "successes": successes,
        "trials": len(measured),
        "rate": successes / len(measured) if measured else None,
        "wilson_95": wilson_interval(successes, len(measured)),
    }


def percentile(values: list[float], quantile: float) -> float | None:
    """Return the nearest-rank percentile with a documented deterministic rule."""
    if not values:
        return None
    if not 0 <= quantile <= 1:
        raise ValueError("quantile must be between 0 and 1")
    ordered = sorted(values)
    rank = max(1, math.ceil(quantile * len(ordered)))
    return ordered[rank - 1]


def _paired_bootstrap_ci(values: list[int], seed: int = 0, draws: int = 10_000) -> list[float] | None:
    """Return a deterministic percentile CI for a paired difference sample."""
    if not values:
        return None
    rng = random.Random(seed)
    n = len(values)
    estimates = [sum(values[rng.randrange(n)] for _ in range(n)) / n for _ in range(draws)]
    estimates.sort()
    return [estimates[int(0.025 * (draws - 1))], estimates[int(0.975 * (draws - 1))]]


def _exact_mcnemar_p(discordant_a: int, discordant_b: int) -> float:
    """Return a two-sided exact McNemar p-value."""
    discordant = discordant_a + discordant_b
    if discordant == 0:
        return 1.0
    smaller = min(discordant_a, discordant_b)
    tail = sum(math.comb(discordant, k) for k in range(smaller + 1)) / (2 ** discordant)
    return min(1.0, 2 * tail)


def _paired_comparison(left: list[FourToolRecord], right: list[FourToolRecord]) -> dict[str, object]:
    left_by_target = {row.target_id: row for row in left}
    right_by_target = {row.target_id: row for row in right}
    paired = [
        (left_by_target[target_id].strict_route_to_shared_stock,
         right_by_target[target_id].strict_route_to_shared_stock)
        for target_id in sorted(left_by_target.keys() & right_by_target.keys())
        if left_by_target[target_id].strict_route_to_shared_stock is not None
        and right_by_target[target_id].strict_route_to_shared_stock is not None
    ]
    left_wins = sum(a and not b for a, b in paired)
    right_wins = sum(not a and b for a, b in paired)
    differences = [int(a) - int(b) for a, b in paired]
    return {
        "paired_trials": len(paired),
        "left_wins": left_wins,
        "right_wins": right_wins,
        "ties": len(paired) - left_wins - right_wins,
        "difference_left_minus_right": sum(differences) / len(differences) if differences else None,
        "paired_bootstrap_95": _paired_bootstrap_ci(differences),
        "mcnemar_exact_two_sided_p": _exact_mcnemar_p(left_wins, right_wins),
    }


def summarize(records: list[FourToolRecord]) -> dict[str, object]:
    groups: dict[tuple[str, str], list[FourToolRecord]] = defaultdict(list)
    for record in records:
        groups[(record.tool, record.arm_id)].append(record)
    summaries = []
    for (tool, arm_id), rows in sorted(groups.items()):
        planning = [row.planning_elapsed_ms for row in rows if row.planning_elapsed_ms is not None]
        rss = [row.peak_rss_bytes for row in rows if row.peak_rss_bytes is not None]
        summaries.append({
            "tool": tool,
            "arm_id": arm_id,
            "n_rows": len(rows),
            "run_status": dict(sorted(Counter(row.run_status for row in rows).items())),
            "native_route_found": _rate([row.route_found for row in rows]),
            "strict_route_to_shared_stock": _rate(
                [row.strict_route_to_shared_stock for row in rows]
            ),
            "common_audit_status": dict(
                sorted(Counter(row.common_audit_status or "not_measured" for row in rows).items())
            ),
            "planning_elapsed_ms": {
                "n": len(planning),
                "median": median(planning) if planning else None,
                "p95": percentile(planning, 0.95),
            },
            "peak_rss_bytes": {
                "n": len(rss),
                "max": max(rss) if rss else None,
                "measurement_methods": sorted({
                    row.rss_measurement_method for row in rows
                    if row.peak_rss_bytes is not None and row.rss_measurement_method
                }),
            },
            "resource_enforcement": sorted({
                str(row.tool_specific.get(tool, {}).get("resource_enforcement"))
                for row in rows
                if row.tool_specific.get(tool, {}).get("resource_enforcement") is not None
            }),
            "timing_brackets": sorted({
                str(row.tool_specific.get(tool, {}).get("timing_bracket"))
                for row in rows
                if row.tool_specific.get(tool, {}).get("timing_bracket") is not None
            }),
            "warm_worker": _warm_worker_summary(tool, rows),
        })
    comparisons = {}
    for index, left in enumerate(summaries):
        left_rows = groups[(left["tool"], left["arm_id"])]
        for right in summaries[index + 1:]:
            right_rows = groups[(right["tool"], right["arm_id"])]
            key = f"{left['tool']}:{left['arm_id']}__vs__{right['tool']}:{right['arm_id']}"
            comparisons[key] = {
                "left": {"tool": left["tool"], "arm_id": left["arm_id"]},
                "right": {"tool": right["tool"], "arm_id": right["arm_id"]},
                **_paired_comparison(left_rows, right_rows),
            }
    return {
        "schema_version": "renkin-four-tool-report/1",
        "n_records": len(records),
        "groups": summaries,
        "paired_comparisons": comparisons,
        "planning_time_comparability": _planning_comparability(summaries),
        "warm_arm_comparability": _warm_arm_comparability(summaries),
    }


def _planning_comparability(summaries: list[dict[str, object]]) -> dict[str, object]:
    """State whether the planning p50/p95 column may be read across arms.

    An arm's ``planning_elapsed_ms`` is only comparable with another's when
    both bracket the same thing. Arms have historically filled this field with
    a planner-only timer, a whole-subprocess wall clock, or nothing at all, so
    a shared bracket is asserted here rather than assumed by the reader.
    """
    timed = [
        group for group in summaries
        if group["planning_elapsed_ms"]["median"] is not None  # type: ignore[index]
    ]
    undeclared = sorted(
        f"{group['tool']}:{group['arm_id']}" for group in timed
        if len(group["timing_brackets"]) != 1  # type: ignore[arg-type]
    )
    brackets = sorted({
        group["timing_brackets"][0] for group in timed  # type: ignore[index]
        if len(group["timing_brackets"]) == 1  # type: ignore[arg-type]
    })
    comparable = not undeclared and len(brackets) <= 1
    if comparable:
        reason = None
    elif undeclared:
        reason = (
            "these arms report a planning time without declaring exactly one "
            "timing_bracket: " + ", ".join(undeclared)
        )
    else:
        reason = "arms bracket planning time differently: " + ", ".join(brackets)
    return {
        "arms_reporting_planning_time": [
            f"{group['tool']}:{group['arm_id']}" for group in timed
        ],
        "declared_brackets": brackets,
        "arms_without_a_declared_bracket": undeclared,
        "comparable_across_arms": comparable,
        "reason": reason,
    }


def _warm_worker_summary(tool: str, rows: list[FourToolRecord]) -> dict[str, object] | None:
    """Collect what a warm arm's rows say about their shared worker.

    Returns None for a cold arm, which is how the report tells the two kinds
    of arm apart: a warm row carries ``tool_specific.<tool>.warm_worker``,
    written by ``scripts/warm_arm_protocol.py``. The values are read from the
    rows rather than re-derived, and disagreement inside one arm is kept
    visible instead of being collapsed to the first value.
    """
    blocks = [
        row.tool_specific.get(tool, {}).get("warm_worker")
        for row in rows
        if isinstance(row.tool_specific.get(tool, {}).get("warm_worker"), dict)
    ]
    if not blocks:
        return None
    measured = [row for row in rows if row.planning_elapsed_ms is not None]
    init_values = sorted({float(block["init_elapsed_ms"]) for block in blocks})
    return {
        "n_warm_rows": len(blocks),
        "init_elapsed_ms": init_values,
        "amortized_init_per_target_ms": (
            [value / len(measured) for value in init_values] if measured else None
        ),
        "process_count": sorted({int(block.get("process_count", 0)) for block in blocks}),
        "cross_target_state": sorted({
            str(block.get("cross_target_state")) for block in blocks
        }),
        "timer_resolution_ms": sorted({
            float(block.get("timer_resolution_ms", 0.0)) for block in blocks
        }),
        "timer_source": sorted({str(block.get("timer_source")) for block in blocks}),
        "replay_supported": sorted({bool(block.get("replay_supported")) for block in blocks}),
    }


def _warm_arm_comparability(summaries: list[dict[str, object]]) -> dict[str, object]:
    """State whether the warm arms may be read against each other here.

    ``scripts/warm_arm_protocol.py`` gates a warm run while the run artifacts
    are still around; by report time only the rows survive, so the same
    conditions are re-checked from what the rows carry. The checks are the
    ones a reader would otherwise have to trust: one process per arm, a
    cross-target state that was actually measured, a timer fine enough for the
    arm's own median, and no cold arm sharing the warm column.
    """
    warm = [group for group in summaries if group.get("warm_worker")]
    if not warm:
        return {
            "warm_arms": [],
            "cold_arms_in_the_warm_column": [],
            "comparable_across_arms": False,
            "reasons": ["no warm-worker arm is present in these records"],
        }
    names = {id(group): f"{group['tool']}:{group['arm_id']}" for group in summaries}
    reasons: list[str] = []

    cold_in_column = sorted(
        names[id(group)] for group in summaries
        if not group.get("warm_worker")
        and WARM_TIMING_BRACKET in (group.get("timing_brackets") or [])
    )
    if cold_in_column:
        reasons.append(
            "these arms declare the warm bracket without warm-worker metadata: "
            + ", ".join(cold_in_column)
        )

    restarted = sorted(
        names[id(group)] for group in warm
        if group["warm_worker"]["process_count"] != [1]  # type: ignore[index]
    )
    if restarted:
        reasons.append(
            "these warm arms did not initialize exactly once: " + ", ".join(restarted)
        )

    unmeasured_state = sorted(
        f"{names[id(group)]} ({', '.join(group['warm_worker']['cross_target_state'])})"  # type: ignore[index]
        for group in warm
        if group["warm_worker"]["cross_target_state"] != ["init_only"]  # type: ignore[index]
    )
    if unmeasured_state:
        reasons.append(
            "these warm arms do not have a measured init_only cross-target state, so "
            "their per-target time may be a throughput figure: "
            + ", ".join(unmeasured_state)
        )

    coarse = []
    for group in warm:
        median_ms = group["planning_elapsed_ms"]["median"]  # type: ignore[index]
        resolutions = group["warm_worker"]["timer_resolution_ms"]  # type: ignore[index]
        if median_ms is None or not resolutions:
            continue
        if max(resolutions) > float(median_ms) * MAX_RESOLUTION_FRACTION_OF_MEDIAN:
            coarse.append(
                f"{names[id(group)]} ({max(resolutions)} ms against a "
                f"{float(median_ms):.1f} ms median)"
            )
    if coarse:
        reasons.append(
            "these warm arms cannot resolve their own planning times: " + ", ".join(sorted(coarse))
        )

    brackets = sorted({
        bracket for group in warm for bracket in (group.get("timing_brackets") or [])
    })
    if brackets != [WARM_TIMING_BRACKET]:
        reasons.append(
            "warm arms must declare exactly the warm bracket; found: "
            + (", ".join(brackets) or "none")
        )

    return {
        "warm_arms": sorted(names[id(group)] for group in warm),
        "cold_arms_in_the_warm_column": cold_in_column,
        "comparable_across_arms": not reasons,
        "reasons": reasons,
    }


def _rate_text(value: dict[str, object]) -> str:
    rate = value["rate"]
    if rate is None:
        return "not_measured"
    interval = value["wilson_95"]
    return f"{value['successes']}/{value['trials']} ({float(rate):.3f}; 95% CI {interval[0]:.3f}-{interval[1]:.3f})"


def _render_warm_section(payload: dict[str, object]) -> list[str]:
    """Render the warm-worker arms separately from the cold ones.

    A warm cell and a cold cell are different quantities -- one excludes the
    initialization the other is mostly made of -- so they never share a table
    here, however similar the column headings look.
    """
    warm_groups = [group for group in payload["groups"] if group.get("warm_worker")]
    if not warm_groups:
        return []
    comparability = payload.get("warm_arm_comparability") or {}
    lines = [
        "",
        "## Warm-worker arms (Arm L-W)",
        "",
        "Initialization is paid once per run and is reported at worker level; it is "
        "never divided into a per-target cell. See "
        "`docs/benchmark/arm-l-warm-worker-protocol.md`.",
        "",
    ]
    if not comparability.get("comparable_across_arms"):
        lines += [
            "> The warm planning column is **not comparable across these arms**: "
            + " ".join(f"{reason}." for reason in comparability.get("reasons", [])),
            "",
        ]
    lines += [
        "| Tool / arm | Warm rows | Warm planning p50 / p95 (ms) | Init once (ms) | "
        "Init amortized per target (ms) | Timer resolution (ms) | Cross-target state |",
        "|---|---:|---:|---:|---:|---:|---|",
    ]
    for group in warm_groups:
        warm = group["warm_worker"]
        planning = group["planning_elapsed_ms"]
        latency = ("not_measured" if planning["median"] is None else
                   f"{planning['median']} / {planning['p95']}")
        amortized = warm["amortized_init_per_target_ms"]
        lines.append(
            f"| `{group['tool']}` / `{group['arm_id']}` | {warm['n_warm_rows']} | "
            f"{latency} | {_join_numbers(warm['init_elapsed_ms'])} | "
            f"{'n/a' if amortized is None else _join_numbers(amortized)} | "
            f"{_join_numbers(warm['timer_resolution_ms'])} | "
            f"{', '.join(warm['cross_target_state'])} |"
        )
    return lines


def _join_numbers(values: list[float]) -> str:
    return ", ".join(f"{float(value):.1f}" for value in values)


def render_markdown(payload: dict[str, object]) -> str:
    lines = [
        "# Four-tool benchmark report",
        "",
        "Generated from `renkin-four-tool-row/1` records. This report contains measured outcomes only; `not_measured` is not a failure.",
        "",
        f"- Records: {payload['n_records']}",
        "- Primary endpoint: rank-1 `strict_route_to_shared_stock`",
        "- Popularity metrics: not included",
        "",
        "## Summary",
        "",
        "| Tool / arm | Rows | Native route found | Strict shared-stock pass | Planning p50 / p95 (ms) | Timing bracket | Peak RSS (bytes; method) | Resource enforcement |",
        "|---|---:|---|---|---:|---|---|---|",
    ]
    comparability = payload.get("planning_time_comparability") or {}
    if comparability and not comparability.get("comparable_across_arms"):
        lines[-2:-2] = [
            f"> The planning p50 / p95 column is **not comparable across arms**: "
            f"{comparability.get('reason')}. Read each cell only against its own "
            f"timing bracket.",
            "",
        ]
    for group in payload["groups"]:
        enforcement = ", ".join(group["resource_enforcement"]) or "not_measured"
        planning = group["planning_elapsed_ms"]
        latency = ("not_measured" if planning["median"] is None else
                   f"{planning['median']} / {planning['p95']}")
        brackets = group.get("timing_brackets") or []
        bracket_text = ", ".join(brackets) if brackets else "not_declared"
        rss = group["peak_rss_bytes"]
        rss_text = "not_measured" if rss["max"] is None else str(rss["max"])
        if rss["measurement_methods"]:
            rss_text += "; " + ", ".join(rss["measurement_methods"])
        lines.append(
            f"| `{group['tool']}` / `{group['arm_id']}` | {group['n_rows']} | "
            f"{_rate_text(group['native_route_found'])} | "
            f"{_rate_text(group['strict_route_to_shared_stock'])} | "
            f"{latency} | {bracket_text} | {rss_text} | {enforcement} |"
        )
    lines += _render_warm_section(payload)
    lines += [
        "",
        "## Run-status accounting",
        "",
        "| Tool / arm | Status counts | Common audit statuses |",
        "|---|---|---|",
    ]
    for group in payload["groups"]:
        statuses = ", ".join(f"{key}={value}" for key, value in group["run_status"].items())
        audits = ", ".join(f"{key}={value}" for key, value in group["common_audit_status"].items())
        lines.append(f"| `{group['tool']}` / `{group['arm_id']}` | {statuses} | {audits} |")
    lines += [
        "",
        "## Paired strict-endpoint comparisons",
        "",
        "Each comparison uses targets evaluable by both arms. `difference` is left minus right; p-values are two-sided exact McNemar tests.",
        "",
        "| Pair | Paired n | Left wins | Right wins | Difference | Bootstrap 95% CI | McNemar p |",
        "|---|---:|---:|---:|---:|---|---:|",
    ]
    for key, comparison in payload["paired_comparisons"].items():
        ci = comparison["paired_bootstrap_95"]
        ci_text = "not_measured" if ci is None else f"{ci[0]:.3f} to {ci[1]:.3f}"
        difference = comparison["difference_left_minus_right"]
        lines.append(
            f"| `{key}` | {comparison['paired_trials']} | {comparison['left_wins']} | "
            f"{comparison['right_wins']} | "
            f"{difference if difference is not None else 'not_measured'} | {ci_text} | "
            f"{comparison['mcnemar_exact_two_sided_p']:.4g} |"
        )
    lines += [
        "",
        "## Interpretation boundary",
        "",
        "These rates are descriptive for the supplied target cohort. They do not establish experimental yield, universal chemical correctness, or superiority outside the declared protocol.",
        "",
    ]
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("records")
    parser.add_argument("--output", required=True)
    parser.add_argument("--markdown-output")
    args = parser.parse_args()
    payload = summarize(load_records(args.records))
    Path(args.output).write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.markdown_output:
        Path(args.markdown_output).write_text(render_markdown(payload), encoding="utf-8")
    print(json.dumps(payload, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
