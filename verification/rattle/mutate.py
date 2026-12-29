#!/usr/bin/env python3
"""Each mutant puts one wrong step into one of the checked Rust files (restored
afterwards) and judge.sh must then fail. Refuses to run if a file has local
edits."""

import os
import subprocess
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
root = here.parent.parent
AUDIT = root / "src/bridge/audit.rs"
VALIDATION = root / "src/validation/mod.rs"

AUDIT_MUTANTS = [
    ("informational passes a gating finding",
     "AuditPolicy::Informational => AuditStatus::Partial,", "AuditPolicy::Informational => AuditStatus::Pass,"),
    ("strict accepts not_evaluable",
     "AuditPolicy::Informational | AuditPolicy::Standard => AuditStatus::Partial,\n            AuditPolicy::Strict => AuditStatus::Fail,",
     "AuditPolicy::Informational | AuditPolicy::Standard => AuditStatus::Partial,\n            AuditPolicy::Strict => AuditStatus::Partial,"),
    ("a missing stock is forgotten",
     "let any_not_evaluable = stock_validation.status == CheckStatus::NotEvaluable",
     "let any_not_evaluable = false"),
    ("an unevaluated element check is forgotten",
     "|| element_status == crate::synthesizability::ElementAccountingStatus::NotEvaluable", ""),
    ("an unevaluated forward check is forgotten",
     ".any(|s| s.forward_validation.status == CheckStatus::NotEvaluable);",
     ".any(|s| s.forward_validation.status == CheckStatus::NotEvaluable && false);"),
    ("gating findings are ignored",
     "|| findings.iter().any(|f| f.severity == AuditSeverity::Gating)", ""),
    ("a parse failure is never gating",
     "status: derive_status(any_gating, false, policy),", "status: derive_status(false && any_gating, false, policy),"),
]

VALIDATION_MUTANTS = [
    ("invalid does not dominate",
     "if statuses.contains(&StepValidationStatus::Invalid) {", "if statuses.first() == Some(&StepValidationStatus::Invalid) {"),
    ("an empty route is not validated",
     "if statuses.iter().all(|s| *s == StepValidationStatus::Valid) {",
     "if !statuses.is_empty() && statuses.iter().all(|s| *s == StepValidationStatus::Valid) {"),
    ("any unevaluable step makes the route unevaluable",
     ".all(|s| *s == StepValidationStatus::NotEvaluable)", ".any(|s| *s == StepValidationStatus::NotEvaluable)"),
]


def run(*args, **kwargs):
    return subprocess.run(args, capture_output=True, text=True, **kwargs)


def build():
    result = run("cargo", "build", "--quiet", "-p", "renkin-verify", cwd=root)
    if result.returncode:
        sys.exit(result.stderr)


def main() -> int:
    groups = [(AUDIT, AUDIT_MUTANTS), (VALIDATION, VALIDATION_MUTANTS)]
    originals = {}
    for path, _ in groups:
        if run("git", "-C", str(root), "diff", "--quiet", "--", str(path)).returncode:
            sys.exit(f"refusing: {path} has local edits")
        originals[path] = path.read_text(encoding="utf-8")
    status = 0
    try:
        for path, group in groups:
            for name, old, new in group:
                original = originals[path]
                if original.count(old) != 1:
                    sys.exit(f"mutant '{name}': text found {original.count(old)} times, expected once")
                path.write_text(original.replace(old, new), encoding="utf-8")
                build()
                result = run(str(here / "judge.sh"), "1", "200")
                if result.returncode == 1 and "rejected by the models" in result.stderr:
                    print(f"mutant killed: {name}", flush=True)
                else:
                    print(f"mutant survived: {name}\n{result.stderr[-2000:]}", file=sys.stderr)
                    status = 1
                path.write_text(original, encoding="utf-8")
    finally:
        for path, original in originals.items():
            path.write_text(original, encoding="utf-8")
        build()
    return status


if __name__ == "__main__":
    os.environ.setdefault("CARGO_TARGET_DIR", str(root / "target"))
    sys.exit(main())
