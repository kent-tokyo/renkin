#!/usr/bin/env python3
"""Build the leakage-safe inputs for `renkin-forward benchmark --template-source train-extracted`.

Steps (see docs/guides/forward-benchmark-baseline.md):
  1. python3 scripts/prepare_uspto50k_forward_corpus.py <parquet dir> corpus.jsonl
  2. renkin-forward benchmark --corpus corpus.jsonl --output-rows rows.jsonl   # assigns the harness split
  3. python3 scripts/prepare_forward_train_templates.py reactions <parquet dir> rows.jsonl train_reactions.smi
  4. python3 scripts/extract_templates.py --reactions train_reactions.smi --top 5000 --output templates.smi
  5. python3 scripts/prepare_forward_train_templates.py manifest corpus.jsonl templates.smi manifest.json --top 500

Only reactions the harness put in its `train` split are used for extraction, so
validation/test reactions never influence a template.
"""
import argparse
import glob
import hashlib
import json
import sys

import pyarrow.parquet as pq

SPLIT_PROTOCOL_VERSION = 1  # keep equal to crates/renkin-forward SPLIT_PROTOCOL_VERSION


def sha256_file(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def cmd_reactions(args):
    # reaction_id = "<split>:<dataset id>:<running index>", numbered over train then test files
    n = 0
    mapped = {}
    for split in ("train", "test"):
        for path in sorted(glob.glob(f"{args.parquet_dir}/{split}_*.parquet")):
            for r in pq.read_table(path).to_pylist():
                n += 1
                mapped[f"{split}:{r['id']}:{n}"] = f"{r['reactants']}>>{r['product']}"
    kept = 0
    with open(args.output, "w") as out:
        for line in open(args.rows):
            row = json.loads(line)
            if row["split"] == "train" and row["reaction_id"] in mapped:
                out.write(mapped[row["reaction_id"]] + "\n")
                kept += 1
    print(f"wrote {kept} harness-train reactions", file=sys.stderr)


def cmd_manifest(args):
    lines = open(args.templates).read().split("\n")
    header = [l for l in lines if l.startswith("#")]
    body = [l for l in lines if l and not l.startswith("#")]
    if args.top is not None:
        with open(args.templates_out, "w") as f:
            f.write("\n".join(header + body[: args.top]) + "\n")
        templates_path = args.templates_out
    else:
        templates_path = args.templates
    manifest = {
        "schema_version": 1,
        "templates_sha256": sha256_file(templates_path),
        "source_corpus_sha256": sha256_file(args.corpus),
        "split_protocol_version": SPLIT_PROTOCOL_VERSION,
        "included_split": "train",
    }
    json.dump(manifest, open(args.manifest, "w"), indent=2)
    print(f"wrote {args.manifest} for {templates_path}", file=sys.stderr)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("reactions")
    r.add_argument("parquet_dir"); r.add_argument("rows"); r.add_argument("output")
    r.set_defaults(fn=cmd_reactions)
    m = sub.add_parser("manifest")
    m.add_argument("corpus"); m.add_argument("templates"); m.add_argument("manifest")
    m.add_argument("--top", type=int, default=None)
    m.add_argument("--templates-out", default="templates_top.smi")
    m.set_defaults(fn=cmd_manifest)
    args = p.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
