#!/usr/bin/env python3
"""
Curate a raw reaction corpus into the atom-mapped, deduplicated file that
rule extraction and ring-context metadata both read (issue #296 item 5,
stage 0).

`scripts/extract_templates.py --reactions` and
`scripts/generate_ring_context_metadata.py --reactions` both assume their
input is already atom-mapped, chemically sane and free of duplicates.
Nothing in this repository produced such a file from a raw corpus: the
extractor counted its failures (`errors`) without saying why, so "nine
tenths of my corpus had no atom maps" and "nine tenths of my corpus is
genuinely not extractable" looked identical. This script is that missing
stage, and its reject ledger is the per-reason answer.

Every rejection is recorded with its reason and its input line, so the
curated file never silently loses a reaction. Curation is deterministic:
input order is preserved, deduplication keeps the first occurrence, and
no stage consults a random source.

Usage:
    python3 scripts/curate_reactions.py \
        --input raw_reactions.smi \
        --output curated_reactions.smi \
        --reject-ledger curated_reactions.rejects.jsonl \
        --manifest curated_reactions.manifest.json

Input format (one reaction per line, `#` comments skipped):
    <reactants>>><product>[<TAB>anything else]

Output format: the same, minus every rejected line, with a provenance
header. The output is accepted verbatim by both
`extract_templates.py --reactions` and
`generate_ring_context_metadata.py --reactions`.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.metadata
import json
import platform
import sys
from dataclasses import dataclass, field
from pathlib import Path

try:
    from rdkit import Chem, RDLogger, rdBase

    # RDKit logs every unparseable SMILES to stderr. A curation run over a
    # messy corpus is *expected* to hit those; they are reported as ledger
    # rows with a reason, which is strictly more information than the log
    # line, so the log would only bury the run's own output.
    RDLogger.DisableLog("rdApp.*")
    HAVE_RDKIT = True
except ImportError:  # pragma: no cover -- exercised by scripts/tests without rdkit
    HAVE_RDKIT = False

SCHEMA_VERSION = 1

# Every reason a row can leave the corpus, in a fixed order so a manifest's
# `rejects` block has stable key order whatever the input looked like.
REJECT_REASONS = (
    "malformed",
    "unparseable",
    "unmapped",
    "mapping_failed",
    "unbalanced",
    "no_change",
    "too_many_reactant_fragments",
    "too_many_heavy_atoms",
    "disallowed_element",
    "duplicate",
)


@dataclass(frozen=True)
class CurationConfig:
    """What curation enforces. Defaults are deliberately permissive about
    chemistry (a corpus is the user's own) and strict about the two things
    the downstream stages cannot recover from on their own: a missing atom
    map and a duplicate."""

    max_reactant_fragments: int = 8
    max_heavy_atoms: int = 200
    allowed_elements: frozenset[str] | None = None
    require_atom_mapping: bool = True
    strip_unmapped_reactant_fragments: bool = True
    deduplicate: bool = True

    def as_json(self) -> dict:
        return {
            "max_reactant_fragments": self.max_reactant_fragments,
            "max_heavy_atoms": self.max_heavy_atoms,
            "allowed_elements": (
                None if self.allowed_elements is None else sorted(self.allowed_elements)
            ),
            "require_atom_mapping": self.require_atom_mapping,
            "strip_unmapped_reactant_fragments": self.strip_unmapped_reactant_fragments,
            "deduplicate": self.deduplicate,
        }


@dataclass
class Reject:
    line_number: int
    reason: str
    detail: str
    reaction: str

    def as_json(self) -> dict:
        return {
            "line_number": self.line_number,
            "reason": self.reason,
            "detail": self.detail,
            "reaction": self.reaction,
        }


@dataclass
class CurationResult:
    curated: list[str] = field(default_factory=list)
    rejects: list[Reject] = field(default_factory=list)
    input_row_count: int = 0
    agents_stripped_count: int = 0
    externally_mapped_count: int = 0

    def reject_counts(self) -> dict:
        counts = {reason: 0 for reason in REJECT_REASONS}
        for reject in self.rejects:
            counts[reject.reason] += 1
        return counts


def split_top_level(smiles: str) -> list[str]:
    """Split a SMILES on `.` separators that are outside any `[...]`/`(...)`.

    Mirrors `extract_templates._has_top_level_dot`'s depth tracking: a `.`
    inside a bracket atom or a branch is part of one fragment, not a
    fragment separator.
    """
    fragments = []
    depth = 0
    current: list[str] = []
    for ch in smiles:
        if ch in "[(":
            depth += 1
        elif ch in "])":
            depth -= 1
        if ch == "." and depth == 0:
            fragments.append("".join(current))
            current = []
        else:
            current.append(ch)
    fragments.append("".join(current))
    return [f for f in fragments if f]


def parse_reaction_line(line: str) -> tuple[str, str] | None:
    """`(reactants, product)` for one input line, or None when the line is
    not a reaction at all (blank, a comment, or without exactly one `>>`).

    A reaction SMILES may also be written with an agent field
    (`reactants>agents>product`); such a line reaches us as a single `>>`
    split only when the agent field is empty, so a three-field line is
    handled by treating anything after a second `>` as the product side's
    own problem rather than guessing. Only the first tab-separated column
    is read, matching `extract_templates.load_reactions_from_file`.
    """
    stripped = line.strip()
    if not stripped or stripped.startswith("#"):
        return None
    reaction = stripped.split("\t")[0]
    if reaction.count(">>") != 1:
        return None
    reactants, _, product = reaction.partition(">>")
    if not reactants or not product:
        return None
    return reactants, product


def atom_map_numbers(mol) -> set:
    return {atom.GetAtomMapNum() for atom in mol.GetAtoms() if atom.GetAtomMapNum()}


def element_counts(mol) -> dict:
    counts: dict[str, int] = {}
    for atom in mol.GetAtoms():
        symbol = atom.GetSymbol()
        counts[symbol] = counts.get(symbol, 0) + 1
    return counts


def strip_atom_maps(mol):
    copy = Chem.Mol(mol)
    for atom in copy.GetAtoms():
        atom.SetAtomMapNum(0)
    return copy


def canonical_reaction_key(reactant_mol, product_mol) -> str:
    """The identity two rows are duplicates under: canonical SMILES of both
    sides with atom maps removed, reactant fragments sorted.

    Atom maps are excluded deliberately. Two rows that differ only in their
    map numbering describe the same reaction and extract to the same
    template, so keeping both would double that template's count and skew
    every frequency-ordered selection downstream.
    """
    reactants = sorted(
        Chem.MolToSmiles(frag) for frag in Chem.GetMolFrags(
            strip_atom_maps(reactant_mol), asMols=True, sanitizeFrags=False
        )
    )
    product = Chem.MolToSmiles(strip_atom_maps(product_mol))
    return ".".join(reactants) + ">>" + product


def unmapped_fragment_removal(reactants: str, product_maps: set) -> tuple[str, int]:
    """Drop reactant fragments that contribute no mapped atom to the product.

    Those fragments are the corpus's solvents, catalysts and spectator
    reagents. rdchiral's extractor looks only at atoms that changed, so
    keeping them does not corrupt a template, but it does make two
    otherwise-identical reactions look different (one run in THF, one in
    DMF), which splits one template's support across several rows and
    affects the frequency cut. Removal is purely textual on top-level
    fragments: a fragment survives iff one of its atom-map numbers appears
    in the product.

    Returns `(reactants, removed_fragment_count)`. A row whose every
    fragment would be removed is left untouched -- an empty reactant side
    is not an improvement, and the balance check below is the right place
    for that row to fail.
    """
    fragments = split_top_level(reactants)
    if len(fragments) <= 1:
        return reactants, 0
    kept = []
    for fragment in fragments:
        mol = Chem.MolFromSmiles(fragment, sanitize=False)
        if mol is None:
            kept.append(fragment)
            continue
        if atom_map_numbers(mol) & product_maps:
            kept.append(fragment)
    if not kept:
        return reactants, 0
    return ".".join(kept), len(fragments) - len(kept)


def curate(
    lines,
    config: CurationConfig | None = None,
    mapper=None,
) -> CurationResult:
    """Run every curation stage over `lines`, in input order.

    `mapper`, when given, is called as `mapper(reaction_smiles)` for each
    row that carries no atom map and must return a mapped reaction SMILES
    (or raise/return a falsy value to reject the row as
    `mapping_failed`). It is a parameter rather than an import so that the
    external mapper stays an optional dependency and the stage stays
    testable without one.
    """
    if not HAVE_RDKIT:
        raise RuntimeError(
            "curate() needs rdkit (pip install rdkit); only the pure-text "
            "helpers in this module work without it"
        )
    config = config or CurationConfig()
    result = CurationResult()
    seen: dict[str, int] = {}

    for line_number, line in enumerate(lines, 1):
        parsed = parse_reaction_line(line)
        if parsed is None:
            if line.strip() and not line.strip().startswith("#"):
                result.input_row_count += 1
                result.rejects.append(
                    Reject(
                        line_number,
                        "malformed",
                        "not exactly one '>>' with a non-empty side",
                        line.strip()[:400],
                    )
                )
            continue
        result.input_row_count += 1
        reactants, product = parsed
        reaction = f"{reactants}>>{product}"

        reactant_mol = Chem.MolFromSmiles(reactants, sanitize=False)
        product_mol = Chem.MolFromSmiles(product, sanitize=False)
        if reactant_mol is None or product_mol is None:
            result.rejects.append(
                Reject(line_number, "unparseable", "RDKit could not parse a side", reaction)
            )
            continue

        product_maps = atom_map_numbers(product_mol)
        if not product_maps:
            if mapper is None:
                if config.require_atom_mapping:
                    result.rejects.append(
                        Reject(
                            line_number,
                            "unmapped",
                            "product carries no atom-map numbers and no --mapper was given; "
                            "rdchiral extraction needs a mapped reaction",
                            reaction,
                        )
                    )
                    continue
            else:
                try:
                    mapped = mapper(reaction)
                except Exception as exc:  # noqa: BLE001 -- any mapper failure is a reject
                    mapped = None
                    detail = f"{type(exc).__name__}: {exc}"
                else:
                    detail = "mapper returned no reaction"
                remapped = parse_reaction_line(mapped) if mapped else None
                if remapped is None:
                    result.rejects.append(
                        Reject(line_number, "mapping_failed", detail, reaction)
                    )
                    continue
                reactants, product = remapped
                reaction = f"{reactants}>>{product}"
                reactant_mol = Chem.MolFromSmiles(reactants, sanitize=False)
                product_mol = Chem.MolFromSmiles(product, sanitize=False)
                if reactant_mol is None or product_mol is None:
                    result.rejects.append(
                        Reject(
                            line_number,
                            "mapping_failed",
                            "mapper returned an unparseable reaction",
                            reaction,
                        )
                    )
                    continue
                product_maps = atom_map_numbers(product_mol)
                if not product_maps and config.require_atom_mapping:
                    result.rejects.append(
                        Reject(
                            line_number,
                            "unmapped",
                            "mapper returned a reaction with no atom-map numbers",
                            reaction,
                        )
                    )
                    continue
                result.externally_mapped_count += 1

        if config.strip_unmapped_reactant_fragments and product_maps:
            stripped_reactants, removed = unmapped_fragment_removal(reactants, product_maps)
            if removed:
                reactants = stripped_reactants
                reaction = f"{reactants}>>{product}"
                reactant_mol = Chem.MolFromSmiles(reactants, sanitize=False)
                if reactant_mol is None:
                    result.rejects.append(
                        Reject(
                            line_number,
                            "unparseable",
                            "reactant side stopped parsing after agent removal",
                            reaction,
                        )
                    )
                    continue
                result.agents_stripped_count += removed

        # Balance, two ways. The mapped-atom check is the one that matters
        # for extraction: a product atom whose map number is absent from the
        # reactants means the row's mapping is incomplete, and rdchiral will
        # read that atom as "changed" and bake a wrong environment into the
        # template. The element check catches an unbalanced row whose maps
        # happen to line up.
        reactant_maps = atom_map_numbers(reactant_mol)
        missing_maps = sorted(product_maps - reactant_maps)
        if missing_maps:
            result.rejects.append(
                Reject(
                    line_number,
                    "unbalanced",
                    f"{len(missing_maps)} product atom-map number(s) absent from the "
                    f"reactants (e.g. {missing_maps[:5]})",
                    reaction,
                )
            )
            continue
        reactant_elements = element_counts(reactant_mol)
        product_elements = element_counts(product_mol)
        short = {
            symbol: count - reactant_elements.get(symbol, 0)
            for symbol, count in product_elements.items()
            if count > reactant_elements.get(symbol, 0)
        }
        if short:
            result.rejects.append(
                Reject(
                    line_number,
                    "unbalanced",
                    f"product has element(s) the reactants cannot supply: "
                    f"{json.dumps(short, sort_keys=True)}",
                    reaction,
                )
            )
            continue

        fragments = split_top_level(reactants)
        if len(fragments) > config.max_reactant_fragments:
            result.rejects.append(
                Reject(
                    line_number,
                    "too_many_reactant_fragments",
                    f"{len(fragments)} > {config.max_reactant_fragments}",
                    reaction,
                )
            )
            continue
        heavy_atoms = max(reactant_mol.GetNumAtoms(), product_mol.GetNumAtoms())
        if heavy_atoms > config.max_heavy_atoms:
            result.rejects.append(
                Reject(
                    line_number,
                    "too_many_heavy_atoms",
                    f"{heavy_atoms} > {config.max_heavy_atoms}",
                    reaction,
                )
            )
            continue
        if config.allowed_elements is not None:
            present = set(reactant_elements) | set(product_elements)
            disallowed = sorted(present - config.allowed_elements)
            if disallowed:
                result.rejects.append(
                    Reject(
                        line_number,
                        "disallowed_element",
                        f"element(s) outside --allowed-elements: {disallowed}",
                        reaction,
                    )
                )
                continue

        try:
            key = canonical_reaction_key(reactant_mol, product_mol)
        except Exception as exc:  # noqa: BLE001 -- canonicalization is RDKit's call
            result.rejects.append(
                Reject(
                    line_number,
                    "unparseable",
                    f"canonicalization failed: {type(exc).__name__}: {exc}",
                    reaction,
                )
            )
            continue

        reactant_key, _, product_key = key.partition(">>")
        if reactant_key == product_key:
            result.rejects.append(
                Reject(line_number, "no_change", "reactants and product are identical", reaction)
            )
            continue

        if config.deduplicate:
            first = seen.get(key)
            if first is not None:
                result.rejects.append(
                    Reject(
                        line_number,
                        "duplicate",
                        f"same reaction as input line {first} (atom maps ignored)",
                        reaction,
                    )
                )
                continue
            seen[key] = line_number

        result.curated.append(reaction)

    return result


def build_manifest(
    input_path: str,
    output_path: str,
    input_sha256: str,
    output_sha256: str,
    config: CurationConfig,
    result: CurationResult,
    mapper_name: str,
) -> dict:
    return {
        "schema_version": SCHEMA_VERSION,
        "stage": "curation",
        "input": {"path": input_path, "sha256": input_sha256},
        "output": {"path": output_path, "sha256": output_sha256},
        "config": config.as_json(),
        "mapper": mapper_name,
        "input_row_count": result.input_row_count,
        "output_row_count": len(result.curated),
        "agents_stripped_count": result.agents_stripped_count,
        "externally_mapped_count": result.externally_mapped_count,
        "reject_count": len(result.rejects),
        "rejects": result.reject_counts(),
        "generator": "scripts/curate_reactions.py",
        "generator_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "rdkit_version": rdBase.rdkitVersion if HAVE_RDKIT else None,
        "python_version": platform.python_version(),
    }


def render_output(curated: list[str], input_path: str, input_sha256: str) -> str:
    """The curated file's text, including the provenance header both
    downstream consumers skip as comments but an auditor can read."""
    return "\n".join(
        [
            "# RENKIN curated reactions",
            f"# Source: {input_path}@sha256:{input_sha256}",
            "# Tool: scripts/curate_reactions.py",
            "# Format: reactants>>product (atom-mapped)",
            *curated,
            "",
        ]
    )


def resolve_mapper(name: str):
    """Return `(callable, label)` for `--mapper`.

    The external mapper is an optional dependency and stays that way: a
    missing one is a hard, named error at startup, never a silent
    downgrade to "every unmapped row disappears".
    """
    if name == "none":
        return None, "none"
    if name == "rxnmapper":
        try:
            from rxnmapper import RXNMapper
        except ImportError as exc:  # pragma: no cover -- optional dependency
            raise SystemExit(
                "--mapper rxnmapper needs the rxnmapper package "
                "(pip install rxnmapper). Without it, rows carrying no atom "
                "map are rejected as 'unmapped' rather than mapped here."
            ) from exc
        mapper = RXNMapper()

        def map_one(reaction: str) -> str:  # pragma: no cover -- optional dependency
            results = mapper.get_attention_guided_atom_maps([reaction])
            return results[0]["mapped_rxn"] if results else ""

        try:  # pragma: no cover -- optional dependency
            version = importlib.metadata.version("rxnmapper")
        except importlib.metadata.PackageNotFoundError:  # pragma: no cover
            version = "unknown"
        return map_one, f"rxnmapper@{version}"
    raise SystemExit(f"unknown --mapper {name!r} (expected 'none' or 'rxnmapper')")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, help="raw reaction file (reactants>>product)")
    parser.add_argument("--output", required=True, help="curated reaction file to write")
    parser.add_argument("--reject-ledger", default=None, help="per-rejection JSONL path")
    parser.add_argument("--manifest", default=None, help="curation manifest JSON path")
    parser.add_argument("--mapper", default="none", choices=("none", "rxnmapper"),
                        help="how to atom-map rows that carry no map (default: none, "
                             "which rejects them)")
    parser.add_argument("--max-reactant-fragments", type=int,
                        default=CurationConfig.max_reactant_fragments)
    parser.add_argument("--max-heavy-atoms", type=int, default=CurationConfig.max_heavy_atoms)
    parser.add_argument("--allowed-elements", default=None,
                        help="comma-separated element whitelist (default: no restriction)")
    parser.add_argument("--keep-duplicates", action="store_true",
                        help="do not deduplicate (default: deduplicate on the "
                             "map-independent canonical reaction)")
    parser.add_argument("--keep-unmapped-reactant-fragments", action="store_true",
                        help="keep reactant fragments that contribute no mapped atom "
                             "(solvents, catalysts, spectator reagents)")
    args = parser.parse_args()

    if not HAVE_RDKIT:
        print(
            "Missing dependency: rdkit (pip install rdkit). Curation needs it to "
            "parse, balance-check and canonicalize reactions.",
            file=sys.stderr,
        )
        raise SystemExit(1)

    config = CurationConfig(
        max_reactant_fragments=args.max_reactant_fragments,
        max_heavy_atoms=args.max_heavy_atoms,
        allowed_elements=(
            None
            if args.allowed_elements is None
            else frozenset(e.strip() for e in args.allowed_elements.split(",") if e.strip())
        ),
        strip_unmapped_reactant_fragments=not args.keep_unmapped_reactant_fragments,
        deduplicate=not args.keep_duplicates,
    )
    mapper, mapper_name = resolve_mapper(args.mapper)

    input_bytes = Path(args.input).read_bytes()
    input_sha256 = hashlib.sha256(input_bytes).hexdigest()
    lines = input_bytes.decode("utf-8").splitlines()

    result = curate(lines, config, mapper=mapper)

    output_text = render_output(result.curated, args.input, input_sha256)
    Path(args.output).write_text(output_text)
    output_sha256 = hashlib.sha256(output_text.encode()).hexdigest()

    if args.reject_ledger:
        with open(args.reject_ledger, "w") as f:
            for reject in result.rejects:
                f.write(json.dumps(reject.as_json(), sort_keys=True) + "\n")

    manifest = build_manifest(
        args.input,
        args.output,
        input_sha256,
        output_sha256,
        config,
        result,
        mapper_name,
    )
    if args.manifest:
        Path(args.manifest).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")

    print(f"Curated {len(result.curated)}/{result.input_row_count} reactions "
          f"-> {args.output}")
    if result.agents_stripped_count:
        print(f"  stripped {result.agents_stripped_count} unmapped reactant fragment(s)")
    if result.externally_mapped_count:
        print(f"  atom-mapped {result.externally_mapped_count} row(s) with {mapper_name}")
    for reason, count in result.reject_counts().items():
        if count:
            print(f"  rejected {count:7d}  {reason}")


if __name__ == "__main__":
    main()
