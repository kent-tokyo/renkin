#!/usr/bin/env python3
"""
Extract retrosynthetic SMIRKS templates from a reaction dataset,
then simplify them to chematic-compatible basic SMARTS.

Usage:
    # HuggingFace dataset (default: USPTO-50k)
    python3 scripts/extract_templates.py [--top N] [--output data/templates_extracted.smi]

    # Local reactions file (one reaction SMILES per line: reactants>>products)
    python3 scripts/extract_templates.py --reactions reactions.smiles --top 50000 \
        --output data/templates_extracted_50000.smi

    # Research-only reaction-centre abstraction with reproducibility manifest
    python3 scripts/extract_templates.py --reactions reactions.smiles --top 50000 \
        --reactant-radius 0 --output /tmp/templates_radius0.smi \
        --manifest /tmp/templates_radius0.manifest.json

Output format (one template per line, tab-separated):
    <simplified_SMIRKS>  <count>
"""

import argparse
import hashlib
import json
import random
import re
import sys
from collections import Counter
from pathlib import Path

# The chemistry dependencies (rdkit, rdchiral) and the dataset-access ones
# (datasets, huggingface_hub) are imported separately because they are needed
# by different paths: `--reactions <local file>` and every helper this module
# exports to `generate_ring_context_metadata.py` need only the former. Before
# this split, a caller with its own corpus and no `datasets` installed got a
# `NameError` on `Chem` from an imported helper rather than a missing-dataset
# dependency error it could act on. `HAVE_DEPS` keeps its original meaning --
# every dependency, i.e. what the default HuggingFace path needs.
try:
    from numpy import random as numpy_random
    import rdchiral.template_extractor as rdchiral_template_extractor
    from rdkit import Chem

    extract_from_reaction = rdchiral_template_extractor.extract_from_reaction

    HAVE_CHEM_DEPS = True
except ImportError:  # pragma: no cover -- exercised by scripts/tests without the deps installed
    HAVE_CHEM_DEPS = False

try:
    from datasets import load_dataset
    from huggingface_hub import HfApi

    HAVE_DATASET_DEPS = True
except ImportError:  # pragma: no cover -- exercised by scripts/tests without the deps installed
    HAVE_DATASET_DEPS = False

HAVE_DEPS = HAVE_CHEM_DEPS and HAVE_DATASET_DEPS

# Issue #100: prior runs of this script never pinned a dataset revision, so
# a corpus generated today from --dataset bisectgroup/USPTO_50K --split train
# is not reproducible even with the exact same command -- "whatever HEAD
# happens to be right now" drifts. Mirrors the exact pattern
# scripts/generate_ring_context_metadata.py already uses for the same
# dataset. This is the revision that dataset resolved to as of this fix
# (2026-08-22) -- NOT verified to be the revision any specific already-generated
# corpus (e.g. the local, gitignored data/templates_extracted_5000.smi) was
# actually built from; that file predates this pinning and its exact
# revision could not be reconstructed (see
# data/templates_extracted_5000.smi.PROVENANCE.md). Use --resolve-latest to
# deliberately re-baseline against upstream drift instead.
PINNED_DATASET_REVISION = "08a575f0546b2be57242997fd45f684d6814d5a9"


def resolve_dataset_revision(dataset_id: str, requested: str | None, resolve_latest: bool) -> tuple:
    """Returns (revision, resolution_method). Mirrors
    generate_ring_context_metadata.py's function of the same name exactly."""
    if requested:
        return requested, "user-provided"
    if resolve_latest:
        info = HfApi().dataset_info(dataset_id)
        return info.sha, "resolved-via-HfApi.dataset_info-at-generation-time (--resolve-latest)"
    return PINNED_DATASET_REVISION, "pinned-default"


def simplify_atom(atom_smarts: str) -> str:
    """
    Strip chematic-unsupported constraints from a bracket atom.

    Keeps: element symbol, H-count (e.g. NH2), aromaticity (lowercase), atom map (:N).
    Removes: D (degree), +0/+1/-1 (charge as constraint), semicolons, H0.

    Examples:
      [O;D1;H0:3]  → [O:3]
      [NH2;D1;+0:1] → [NH2:1]
      [c;H0;D3;+0:1] → [c:1]
      [C;H0;D3;+0:1] → [C:1]
      [OH;D1;+0:1]  → [OH:1]
      [N+;H0;D3:1]  → [N+:1]   (keep real charge +/-)
      [O-]          → [O-]     (keep real charge)
    """
    # Extract atom map if present
    map_match = re.search(r':(\d+)', atom_smarts)
    atom_map = f":{map_match.group(1)}" if map_match else ""

    # Get the content inside brackets
    inner = atom_smarts[1:-1]  # strip [ ]

    # Remove atom map from inner for processing
    inner_no_map = re.sub(r':\d+$', '', inner)

    # Split by semicolons (AND logic) — keep only first part (element/H/charge)
    parts = inner_no_map.split(';')
    base = parts[0]

    # Remove D-constraints within the kept part: D1, D2, D3, D4
    base = re.sub(r'D\d+', '', base)
    # Remove H0 (zero explicit H — often implicit anyway)
    base = re.sub(r'H0', '', base)
    # Remove +0 (neutral charge constraint — we keep explicit +/- though)
    base = re.sub(r'\+0', '', base)
    # Clean up any trailing/leading punctuation
    base = base.strip(';').strip()

    # Reassemble bracket atom
    result = f"[{base}{atom_map}]"
    # Remove empty brackets that might result
    if result in ('[]', '[:]'):
        return ''
    return result


def simplify_smirks(smirks: str) -> str:
    """
    Convert an rdchiral SMIRKS to chematic-compatible basic SMARTS.
    Processes bracket atoms to strip unsupported constraints.
    """
    def replace_bracket(m):
        return simplify_atom(m.group(0))

    return re.sub(r'\[[^\]]+\]', replace_bracket, smirks)


def _has_top_level_dot(smarts: str) -> bool:
    """True if `smarts` contains a `.` (disconnected-fragment separator)
    outside any [...]/(...) nesting. Issue #98: chematic-smarts 0.16.0's
    `parse_smarts` (verified by reading its actual source,
    chematic-smarts-0.16.0/src/parser.rs::Parser::parse) calls
    `parse_chain` exactly once and then treats ANY leftover non-whitespace
    character as `SmartsError::UnexpectedChar` -- there is no code path
    that consumes a second, disconnected fragment. A reactant-side `.`
    therefore always fails to load, unconditionally, not just for the one
    template this issue originally reported. This is reactant-only by
    design: a retro-template's reactant side matches a single target
    molecule (one connected structure, by the nature of retrosynthesis),
    while its product side routinely and correctly has multiple
    `.`-separated precursor fragments -- that's the whole point of a
    disconnection template, and chematic parses that side differently
    (see chem_env.rs's own SMIRKS split), so this check must never be
    applied there.
    """
    depth = 0
    for ch in smarts:
        if ch in "[(":
            depth += 1
        elif ch in "])":
            depth -= 1
        elif ch == "." and depth == 0:
            return True
    return False


def is_valid_for_chematic(smirks: str) -> bool:
    """
    Quick heuristic check: does the simplified SMIRKS look parseable?
    We try RDKit as a proxy (chematic subset overlaps with basic RDKit SMARTS) --
    but RDKit's SMARTS parser accepts a disconnected-fragment reactant that
    chematic's never does (issue #98), so that specific case is checked
    directly rather than trusted to the RDKit proxy.
    """
    try:
        parts = smirks.split('>>')
        if len(parts) != 2:
            return False
        reactant = parts[0]
        if _has_top_level_dot(reactant):
            return False
        # Try parsing reactant side with RDKit
        mol = Chem.MolFromSmarts(reactant)
        return mol is not None
    except Exception:
        return False


def load_reactions_from_file(path: str) -> list:
    """Load reactions from a plain text file (one reaction SMILES per line)."""
    rows = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith('#'):
                continue
            # Accept tab-separated (first column is reaction SMILES) or bare SMILES
            rxn = line.split('\t')[0]
            if '>>' not in rxn:
                continue
            reactants, _, products = rxn.partition('>>')
            rows.append({
                "reactants": reactants,
                "products": products,
                "_id": str(len(rows)),
            })
    return rows


def extract_from_reaction_with_radius(reaction: dict, reactant_radius: int):
    """Run rdchiral extraction with an explicit reactant-side radius.

    rdchiral 1.1.0 hard-codes radius=1 inside extract_from_reaction while its
    public fragment helper already accepts a radius.  The sequential offline
    extractor temporarily wraps that helper, delegates every other behavior
    to rdchiral unchanged, and restores the module immediately afterward.
    """
    if reactant_radius not in (0, 1):
        raise ValueError("reactant_radius must be 0 or 1")

    # rdchiral 1.1.0 imports `shuffle` from `numpy.random` and uses it on
    # tetrahedral map numbers while resolving a stereochemical fragment.
    # Seeding Python's `random` alone does not affect that shuffle (the first
    # version of this guard made exactly that mistake). Seed BOTH global RNGs
    # deterministically per reaction and restore both caller states afterward.
    # Without this boundary, rare stereochemical templates alternate between
    # @ and @@ across otherwise-identical extraction processes.
    rng_state = random.getstate()
    numpy_rng_state = numpy_random.get_state()
    seed_material = json.dumps(reaction, sort_keys=True, separators=(",", ":"))
    seed_digest = hashlib.sha256(seed_material.encode()).digest()
    random.seed(seed_digest)
    numpy_random.seed(int.from_bytes(seed_digest[:4], "big"))

    if reactant_radius == 1:
        try:
            return extract_from_reaction(reaction)
        finally:
            random.setstate(rng_state)
            numpy_random.set_state(numpy_rng_state)

    original = rdchiral_template_extractor.get_fragments_for_changed_atoms

    def radius_override(
        mols,
        changed_atom_tags,
        radius=0,
        category="reactants",
        expansion=None,
    ):
        if category == "reactants":
            radius = reactant_radius
        return original(
            mols,
            changed_atom_tags,
            radius=radius,
            category=category,
            expansion=[] if expansion is None else expansion,
        )

    rdchiral_template_extractor.get_fragments_for_changed_atoms = radius_override
    try:
        return extract_from_reaction(reaction)
    finally:
        rdchiral_template_extractor.get_fragments_for_changed_atoms = original
        random.setstate(rng_state)
        numpy_random.set_state(numpy_rng_state)


def extract_templates(
    top_n: int,
    output_path: str,
    reactions_path: str | None = None,
    dataset_id: str = "bisectgroup/USPTO_50K",
    split: str = "train",
    dataset_revision: str | None = None,
    resolve_latest: bool = False,
    reactant_radius: int = 1,
    manifest_path: str | None = None,
) -> dict:
    if reactions_path:
        print(f"Loading reactions from {reactions_path}...", flush=True)
        rows = load_reactions_from_file(reactions_path)
        # The header's `@...` part is what `renkin doctor templates` reads to
        # decide whether a rule set's provenance is pinned. A HuggingFace
        # corpus pins a dataset revision; a local corpus has no revision, so
        # its content hash is what pins it -- the same guarantee, stated in
        # the same place, rather than an unpinned warning for every rule set
        # extracted from the user's own data.
        corpus_sha256 = hashlib.sha256(Path(reactions_path).read_bytes()).hexdigest()
        source_desc = f"{reactions_path}@sha256:{corpus_sha256}"
        source_identity = {
            "kind": "local_reactions_file",
            "path": reactions_path,
            "sha256": corpus_sha256,
        }
    else:
        revision, revision_resolution = resolve_dataset_revision(
            dataset_id, dataset_revision, resolve_latest
        )
        print(f"Pinned dataset revision: {revision} ({revision_resolution})", flush=True)
        print(f"Loading {dataset_id} ({split} split)...", flush=True)
        ds = load_dataset(dataset_id, split=split, revision=revision)
        rows = ds
        source_desc = f"{dataset_id}@{revision} ({split} split, {len(ds)} reactions)"
        source_identity = {
            "kind": "huggingface_dataset",
            "dataset_id": dataset_id,
            "split": split,
            "revision": revision,
            "revision_resolution": revision_resolution,
        }
    print(f"  {len(rows)} reactions loaded", flush=True)

    counts: Counter = Counter()
    errors = 0

    for i, row in enumerate(rows):
        if i % 5000 == 0:
            print(f"  Processing {i}/{len(rows)}...", flush=True)
        try:
            reaction = {
                "reactants": row["reactants"],
                "products": row["products"] if "products" in row else row.get("product", ""),
                "_id": row["_id"] if "_id" in row else row.get("id", str(i)),
            }
            result = extract_from_reaction_with_radius(reaction, reactant_radius)
            template = result.get("reaction_smarts")
            if template:
                counts[template] += 1
        except Exception:
            errors += 1

    print(f"\nExtracted {len(counts)} unique templates ({errors} errors)", flush=True)

    # Simplify and deduplicate
    simplified: Counter = Counter()
    for smirks, count in counts.items():
        simple = simplify_smirks(smirks)
        if is_valid_for_chematic(simple):
            simplified[simple] += count

    print(f"After simplification: {len(simplified)} unique chematic-compatible templates",
          flush=True)

    top = simplified.most_common(top_n)
    print(f"Writing top {len(top)} templates to {output_path}", flush=True)

    output_text = "\n".join(
        [
            "# RENKIN extracted SMIRKS templates",
            f"# Source: {source_desc}",
            f"# Tool: rdchiral reactant_radius={reactant_radius} + simplification for chematic compatibility",
            "# Format: SMIRKS<TAB>count",
            *(f"{smirks}\t{count}" for smirks, count in top),
            "",
        ]
    )
    Path(output_path).write_text(output_text)

    manifest = {
        "schema_version": 1,
        "source": source_identity,
        "reactant_radius": reactant_radius,
        "reaction_count": len(rows),
        "raw_unique_template_count": len(counts),
        "extraction_error_count": errors,
        "simplified_unique_template_count": len(simplified),
        "output_template_count": len(top),
        "top_n_requested": top_n,
        "output_path": output_path,
        "output_sha256": hashlib.sha256(output_text.encode()).hexdigest(),
        "extractor_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
    }
    if manifest_path:
        Path(manifest_path).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")

    print(f"Done. Top template count: {top[0][1] if top else 0}", flush=True)
    print("\nTop 10 simplified templates:", flush=True)
    for smirks, count in top[:10]:
        print(f"  {count:5d}x  {smirks[:100]}", flush=True)
    return manifest


def main() -> None:
    if not HAVE_CHEM_DEPS:
        print(
            "Missing dependencies: rdchiral, rdkit "
            "(see scripts/requirements-ring-context.txt).",
            file=sys.stderr,
        )
        raise SystemExit(1)

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--top", type=int, default=300,
                        help="Number of most frequent templates to keep (default: 300)")
    parser.add_argument("--output", default="data/templates_extracted.smi",
                        help="Output file path")
    parser.add_argument("--reactions", default=None,
                        help="Local reaction SMILES file (one per line: reactants>>products). "
                             "Takes precedence over --dataset when specified.")
    parser.add_argument("--dataset", default="bisectgroup/USPTO_50K",
                        help="HuggingFace dataset ID (default: bisectgroup/USPTO_50K)")
    parser.add_argument("--split", default="train",
                        help="HuggingFace dataset split (default: train)")
    parser.add_argument("--dataset-revision", default=None,
                        help=f"Exact HF dataset commit SHA to pin. If omitted, defaults to "
                             f"PINNED_DATASET_REVISION ({PINNED_DATASET_REVISION}) unless "
                             f"--resolve-latest is given. Ignored when --reactions is used.")
    parser.add_argument("--resolve-latest", action="store_true",
                        help="Resolve and pin the CURRENT HEAD revision via the Hub API "
                             "instead of PINNED_DATASET_REVISION. Only for a deliberate "
                             "re-baseline against upstream drift.")
    parser.add_argument(
        "--reactant-radius",
        type=int,
        choices=(0, 1),
        default=1,
        help="rdchiral reactant-side extraction radius (default: 1)",
    )
    parser.add_argument("--manifest", default=None, help="optional extraction manifest JSON path")
    args = parser.parse_args()

    if not args.reactions and not HAVE_DATASET_DEPS:
        print(
            "Missing dependencies: datasets, huggingface_hub (needed to read "
            f"--dataset {args.dataset}; pass --reactions <file> to extract from a "
            "local corpus instead).",
            file=sys.stderr,
        )
        raise SystemExit(1)

    extract_templates(
        args.top,
        args.output,
        reactions_path=args.reactions,
        dataset_id=args.dataset,
        split=args.split,
        dataset_revision=args.dataset_revision,
        resolve_latest=args.resolve_latest,
        reactant_radius=args.reactant_radius,
        manifest_path=args.manifest,
    )


if __name__ == "__main__":
    main()
