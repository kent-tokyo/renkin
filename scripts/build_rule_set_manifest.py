#!/usr/bin/env python3
"""
Assemble a rule-set manifest: the one file that ships a template corpus
together with its ring-context sidecar and the provenance of both
(issue #296 item 5, stage 3).

Before this, a rule set extracted from your own data was a loose pile:
a `.smi` file for `--templates`, a sidecar JSON for
`--ring-context-sidecar`, an extraction manifest nobody read, and no way
to state which belonged with which. `src/ring_context.rs` already refuses
a sidecar whose `template_file_sha256` does not match the loaded template
file, so the pairing was *enforced* at load time but not *recorded*
anywhere an auditor, a release, or a second machine could check first.

This manifest records it, `renkin doctor rule-set` verifies it, and
`renkin --rule-set` loads the pair in one argument -- which is also what
finally lets a self-extracted corpus run with the ring-context guard on,
the way the shipped corpus already does.

Usage:
    python3 scripts/build_rule_set_manifest.py \
        --rule-set-id my-corpus-v3 \
        --templates data/templates_mine.smi \
        --ring-context-sidecar data/templates_mine.ring_context.json \
        --extraction-manifest data/templates_mine.manifest.json \
        --curation-manifest data/curated.manifest.json \
        --output data/templates_mine.rule_set.json

Paths inside the manifest are written relative to the manifest's own
directory when they live under it, so a rule set stays loadable after it
is moved or copied somewhere else as a directory.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path

SCHEMA_VERSION = 1


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def count_template_lines(path: Path) -> int:
    """Raw (non-comment, non-blank) template lines. This is the count a
    reader compares against `renkin doctor templates`'s `load_success`,
    which reports how many of those lines became usable rules -- so the
    two numbers differing is informative, and computing this one the same
    way the doctor counts raw lines is what makes it so."""
    count = 0
    for raw in path.read_text().splitlines():
        line = raw.strip()
        if line and not line.startswith("#"):
            count += 1
    return count


def relative_to_manifest(path: Path, manifest_dir: Path) -> str:
    """`path` as written into the manifest: relative when it is under the
    manifest's directory, absolute otherwise. Never a `../` chain -- a
    rule set that reaches outside its own directory is not relocatable,
    and saying so with an absolute path is more honest than implying it
    is."""
    resolved = path.resolve()
    manifest_dir = manifest_dir.resolve()
    try:
        return str(resolved.relative_to(manifest_dir))
    except ValueError:
        return str(resolved)


def load_optional_json(path: str | None, label: str) -> dict | None:
    if path is None:
        return None
    try:
        return json.loads(Path(path).read_text())
    except (OSError, json.JSONDecodeError) as exc:
        raise SystemExit(f"{label} {path!r} is not readable JSON: {exc}") from exc


def build(
    rule_set_id: str,
    templates_path: Path,
    sidecar_path: Path | None,
    extraction_manifest: dict | None,
    curation_manifest: dict | None,
    reranker_model_path: Path | None,
    manifest_dir: Path,
    renkin_version: str | None,
) -> dict:
    templates_sha = sha256_file(templates_path)

    sidecar_block = None
    if sidecar_path is not None:
        sidecar = json.loads(sidecar_path.read_text())
        declared = sidecar.get("template_file_sha256")
        if declared != templates_sha:
            # Fail here rather than ship a manifest that `renkin doctor
            # rule-set` and the guard's own loader would both reject later.
            raise SystemExit(
                f"sidecar {sidecar_path} was generated from a template file whose "
                f"sha256 is {declared}, but --templates {templates_path} hashes to "
                f"{templates_sha}. Regenerate the sidecar for this exact template "
                "file (scripts/generate_ring_context_metadata.py --templates "
                f"{templates_path} --reactions <corpus>)."
            )
        sidecar_block = {
            "path": relative_to_manifest(sidecar_path, manifest_dir),
            "sha256": sha256_file(sidecar_path),
            "template_file_sha256": declared,
            "schema_version": sidecar.get("schema_version"),
            "template_count": len(sidecar.get("templates", {})),
            "intent_counts": sidecar.get("intent_counts"),
        }

    corpus_block = None
    extraction_corpus_sha = None
    if extraction_manifest is not None:
        corpus_block = extraction_manifest.get("source")
        extraction_corpus_sha = (corpus_block or {}).get("sha256")
        declared_output = extraction_manifest.get("output_sha256")
        if declared_output is not None and declared_output != templates_sha:
            raise SystemExit(
                f"--extraction-manifest records output_sha256 {declared_output}, but "
                f"--templates {templates_path} hashes to {templates_sha}: the manifest "
                "does not describe this template file."
            )
    if corpus_block is None and curation_manifest is not None:
        corpus_block = curation_manifest.get("input")

    manifest = {
        "schema_version": SCHEMA_VERSION,
        "rule_set_id": rule_set_id,
        "templates": {
            "path": relative_to_manifest(templates_path, manifest_dir),
            "sha256": templates_sha,
            "line_count": count_template_lines(templates_path),
        },
        "ring_context_sidecar": sidecar_block,
        "corpus": corpus_block,
        "curation": None,
        "extraction": None,
        "reranker": None,
        "generated_by": {
            "generator": "scripts/build_rule_set_manifest.py",
            "renkin_version": renkin_version,
            "python_version": sys.version.split()[0],
        },
    }

    if curation_manifest is not None:
        manifest["curation"] = {
            "input_row_count": curation_manifest.get("input_row_count"),
            "output_row_count": curation_manifest.get("output_row_count"),
            "reject_count": curation_manifest.get("reject_count"),
            "rejects": curation_manifest.get("rejects"),
            "mapper": curation_manifest.get("mapper"),
            "config": curation_manifest.get("config"),
            "output_sha256": (curation_manifest.get("output") or {}).get("sha256"),
        }
    if extraction_manifest is not None:
        manifest["extraction"] = {
            "reactant_radius": extraction_manifest.get("reactant_radius"),
            "reaction_count": extraction_manifest.get("reaction_count"),
            "raw_unique_template_count": extraction_manifest.get("raw_unique_template_count"),
            "extraction_error_count": extraction_manifest.get("extraction_error_count"),
            "output_template_count": extraction_manifest.get("output_template_count"),
            "extractor_sha256": extraction_manifest.get("extractor_sha256"),
        }
    if reranker_model_path is not None:
        manifest["reranker"] = {
            "path": relative_to_manifest(reranker_model_path, manifest_dir),
            "sha256": sha256_file(reranker_model_path),
        }

    # When both stages are given, extraction must have read exactly what
    # curation produced -- otherwise the templates came from something
    # other than the corpus this manifest claims. Compared only against
    # extraction's own recorded input: with no extraction manifest, the
    # corpus block is curation's *input* (the raw corpus), which is not
    # supposed to equal its output.
    curated_sha = (manifest["curation"] or {}).get("output_sha256")
    if curated_sha and extraction_corpus_sha and curated_sha != extraction_corpus_sha:
        raise SystemExit(
            f"curation produced a corpus with sha256 {curated_sha}, but extraction "
            f"read one with sha256 {extraction_corpus_sha}: these stages do not "
            "describe one pipeline run."
        )

    return manifest


def read_renkin_version() -> str | None:
    """The crate version from Cargo.toml, when this script runs inside the
    repository. Recorded for provenance only; nothing validates against
    it, because a rule set built by one version stays loadable by
    another."""
    cargo = Path(__file__).resolve().parents[1] / "Cargo.toml"
    try:
        for line in cargo.read_text().splitlines():
            if line.startswith("version"):
                return line.split('"')[1]
    except OSError:  # pragma: no cover -- script copied out of the repo
        return None
    return None


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rule-set-id", required=True,
                        help="stable name for this rule set, recorded in route provenance")
    parser.add_argument("--templates", required=True, help="template file (SMIRKS<TAB>count)")
    parser.add_argument("--ring-context-sidecar", default=None,
                        help="ring-context metadata JSON generated for THIS template file")
    parser.add_argument("--extraction-manifest", default=None,
                        help="scripts/extract_templates.py --manifest output")
    parser.add_argument("--curation-manifest", default=None,
                        help="scripts/curate_reactions.py --manifest output")
    parser.add_argument("--reranker-model", default=None,
                        help="optional reranker model to ship with this rule set")
    parser.add_argument("--output", required=True, help="rule-set manifest JSON to write")
    args = parser.parse_args()

    templates_path = Path(args.templates)
    if not templates_path.is_file():
        raise SystemExit(f"--templates {args.templates!r} is not a file")
    sidecar_path = Path(args.ring_context_sidecar) if args.ring_context_sidecar else None
    if sidecar_path is not None and not sidecar_path.is_file():
        raise SystemExit(f"--ring-context-sidecar {args.ring_context_sidecar!r} is not a file")
    reranker_path = Path(args.reranker_model) if args.reranker_model else None
    if reranker_path is not None and not reranker_path.is_file():
        raise SystemExit(f"--reranker-model {args.reranker_model!r} is not a file")

    output_path = Path(args.output)
    manifest_dir = output_path.parent if str(output_path.parent) else Path(".")
    os.makedirs(manifest_dir, exist_ok=True)

    manifest = build(
        rule_set_id=args.rule_set_id,
        templates_path=templates_path,
        sidecar_path=sidecar_path,
        extraction_manifest=load_optional_json(args.extraction_manifest, "--extraction-manifest"),
        curation_manifest=load_optional_json(args.curation_manifest, "--curation-manifest"),
        reranker_model_path=reranker_path,
        manifest_dir=manifest_dir,
        renkin_version=read_renkin_version(),
    )
    output_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(f"Wrote rule-set manifest {output_path}")
    print(f"  rule_set_id: {manifest['rule_set_id']}")
    print(f"  templates:   {manifest['templates']['path']} "
          f"({manifest['templates']['line_count']} lines)")
    print(
        "  sidecar:     "
        + (manifest["ring_context_sidecar"]["path"]
           if manifest["ring_context_sidecar"]
           else "none (the ring-context guard cannot be applied to this rule set)")
    )
    print("Validate it with: renkin doctor rule-set --manifest " + str(output_path))


if __name__ == "__main__":
    main()
