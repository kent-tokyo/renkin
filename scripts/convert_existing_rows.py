#!/usr/bin/env python3
"""Convert legacy RENKIN/AiZynthFinder rows to the four-tool row schema."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any

try:
    from .four_tool_record import FourToolRecord
except ImportError:  # direct script execution
    from four_tool_record import FourToolRecord


def strict_validated_stock_success(row: dict[str, Any]) -> bool | None:
    """Decide the strict endpoint from the fields a legacy row actually has.

    ``PlannerComparisonRow`` has no ``strict_validated_route_to_configured_stock``
    field: the strict endpoint is derived, and ``compare_aggregate`` derives it
    with ``_strict_validated_stock_success``. Reading a key that cannot exist
    made this converter report ``None`` for every row, which left the four-tool
    report's primary endpoint at ``trials=0`` while pushing every parseable row
    to ``fail``. ``scripts/tests/test_convert_existing_rows.py`` pins this
    against the aggregate's definition so the two cannot drift.

    Returns ``None`` when the row carries no stock verdict at all, so an
    unmeasured row stays unmeasured instead of counting as a failure.
    """
    leaves = row.get("all_leaves_in_configured_stock")
    if leaves is None:
        return None
    if leaves is not True:
        return False
    if row.get("validator_confirmed_route_found") is True:
        return True
    # A depth-zero route means the target itself is the configured stock leaf:
    # there is no reaction step to element-account, so the common validator
    # reports not_evaluable and stock identity is the whole contract.
    return (
        row.get("route_found") is True
        and row.get("route_tree_parseable") is True
        and row.get("best_route_step_count") == 0
    )


def convert_row(row: dict[str, Any]) -> FourToolRecord:
    tool = row["tool"]
    if tool not in {"renkin", "aizynthfinder"}:
        raise ValueError(f"legacy converter only accepts RENKIN/AiZynthFinder, got {tool!r}")
    route_found = row.get("route_found")
    parseable = row.get("reaction_steps_parseable")
    strict = strict_validated_stock_success(row)
    audit_status = None
    if parseable is True and strict is not None:
        audit_status = "pass" if strict else "fail"
    warnings = row.get("adapter_warnings", []) + row.get("common_validation_warnings", [])
    failure_reason = None
    if row.get("run_status") != "completed":
        failure_reason = (warnings[0].get("detail") if warnings else None) or "legacy run did not complete"
    return FourToolRecord(
        target_id=row["target_id"], target_smiles=row["target_smiles"],
        sample_rank=row["sample_rank"], tool=tool,
        arm_id=row["configuration_id"], run_status=row["run_status"],
        route_found=route_found,
        tool_reported_route_count=row.get("tool_reported_route_count"),
        common_route_parseable=parseable,
        strict_route_to_shared_stock=strict,
        common_audit_status=audit_status,
        total_elapsed_ms=row.get("total_elapsed_ms"),
        # Deliberately not planning_elapsed_ms: a legacy row's elapsed time is
        # the whole subprocess, cold start included, and copying it into the
        # planning column made this arm report a planning time it never
        # measured -- under no timing_bracket, so PR #300's comparability
        # guard then blamed the missing bracket rather than the missing
        # measurement. RENKIN's own planner timer stays a diagnostic
        # (tool_reported_search_time_s), per the protocol.
        planning_elapsed_ms=None,
        peak_rss_bytes=row.get("peak_rss_bytes"),
        rss_measurement_method=row.get("rss_measurement_method"),
        raw_output_sha256=row.get("raw_output_sha256"),
        route_artifact_sha256=row.get("normalized_route_sha256"),
        failure_reason=failure_reason,
        warnings=warnings,
        tool_specific={tool: row.get("tool_specific", {})},
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("legacy_rows")
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    output = []
    with open(args.legacy_rows, encoding="utf-8") as handle:
        for line_number, line in enumerate(handle, 1):
            if not line.strip():
                continue
            try:
                output.append(convert_row(json.loads(line)).to_json_line())
            except (KeyError, TypeError, ValueError, json.JSONDecodeError) as exc:
                raise ValueError(f"{args.legacy_rows}:{line_number}: {exc}") from exc
    Path(args.output).write_text("\n".join(output) + ("\n" if output else ""), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
