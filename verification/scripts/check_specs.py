#!/usr/bin/env python3
"""Fails when specs/properties.json and the proofs disagree: a listed theorem
that Statements.antt does not restate, a restated theorem that is not listed,
or a listed Rust file that does not exist."""

import json
import re
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[2]
spec = json.loads((root / "verification/specs/properties.json").read_text(encoding="utf-8"))
statements = (root / "verification/rattle/antt/src/Statements.antt").read_text(encoding="utf-8")

restated = set(re.findall(r"^s-([\w-]+) =", statements, re.M))
listed = [d for prop in spec["properties"] for d in prop["declarations"]]
errors = [f"listed but not restated: {d}" for d in sorted(set(listed) - restated)]
errors += [f"restated but not listed: {d}" for d in sorted(restated - set(listed))]
errors += [f"listed twice: {d}" for d in sorted(set(listed)) if listed.count(d) > 1]
errors += [
    f"{prop['id']}: no such file {path}"
    for prop in spec["properties"]
    for path in prop["rust"]
    if not (root / path).is_file()
]

for error in errors:
    print(error, file=sys.stderr)
print(f"spec {spec['spec_version']}: {len(spec['properties'])} properties, {len(listed)} theorems")
sys.exit(1 if errors else 0)
