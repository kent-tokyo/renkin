"""Convert bisectgroup/USPTO_50K parquet -> renkin-forward benchmark corpus JSONL.

Usage: prepare_uspto50k_forward_corpus.py <dir with train_*.parquet/test_*.parquet> <out.jsonl>
Requires rdkit and pyarrow. Strips atom maps; the raw corpus is never committed."""
import sys, glob, json
import pyarrow.parquet as pq
from rdkit import Chem, RDLogger
RDLogger.DisableLog("rdApp.*")
src, out = sys.argv[1], sys.argv[2]
def strip(smi):
    m = Chem.MolFromSmiles(smi)
    if m is None: return None
    for a in m.GetAtoms(): a.SetAtomMapNum(0)
    return Chem.MolToSmiles(m)
n = bad = 0
with open(out, "w") as f:
    for split in ("train", "test"):
        for p in sorted(glob.glob(f"{src}/{split}_*.parquet")):
            for r in pq.read_table(p).to_pylist():
                n += 1
                reac = [strip(s) for s in r["reactants"].split(".")]
                prod = strip(r["product"])
                if prod is None or any(x is None for x in reac):
                    bad += 1; continue
                f.write(json.dumps({"schema_version": 1, "reaction_id": f"{split}:{r['id']}:{n}",
                    "reactants": reac, "accepted_products": [[prod]],
                    "reaction_class": r["class"]}) + "\n")
print(f"rows={n} unparseable_skipped={bad}", file=sys.stderr)
