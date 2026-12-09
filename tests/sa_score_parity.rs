//! `renkin::score::sa_score` skips the parts of chematic's `ring_bundle` that
//! the SA formula never reads. It must stay bit-identical to
//! `chematic::chem::sa_score`, or search heuristics (and so routes) change.
//! A chematic upgrade that makes `sa_score_with_bundle` read another bundle
//! field fails here.

use renkin::chem_env::mol_from_smiles;

/// Ring topologies where spiro / bridgehead / macrocycle terms are non-zero.
const RING_EDGE_CASES: &[&str] = &[
    "C1CCCCC11CCCC1",                     // spiro[4.5]decane
    "C1CC2CCC1C2",                        // norbornane
    "C1CC2CCC1CC2",                       // bicyclo[2.2.2]octane
    "CN1C2CCC1CC(C2)OC(=O)C(CO)c1ccccc1", // tropane (atropine)
    "C1C2CC3CC1CC(C2)C3",                 // adamantane
    "C12C3C4C1C5C2C3C45",                 // cubane
    "C1CCCCCCCCCCC1",                     // macrocycle
    "OO1OOC12CCCCC2",                     // peroxide spiro cage
    "C[C@H]1CC[C@@H]2C[C@H]1C2(C)C",      // pinane
    "CC1(C)C2CCC1(C)C(=O)C2",             // camphor
    "O=C1N2CCC3(c4ccccc4)C(N2)C1C3",      // bridged lactam
    "c1ccc2c(c1)ccc1ccccc12",             // fused aromatic
    "C",
    "[Na+].[Cl-]",
];

fn corpus() -> Vec<String> {
    let mut smiles: Vec<String> = RING_EDGE_CASES.iter().map(|s| s.to_string()).collect();
    let targets = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/data/comparison/sample_full_sorted.jsonl"
    ))
    .expect("targets corpus");
    for line in targets.lines().filter(|l| !l.trim().is_empty()) {
        let v: serde_json::Value = serde_json::from_str(line).expect("jsonl row");
        smiles.push(
            v["canonical_smiles"]
                .as_str()
                .expect("canonical_smiles")
                .to_owned(),
        );
    }
    let stock = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/data/comparison/shared_stock/shared_stock.smi"
    ))
    .expect("stock corpus");
    smiles.extend(
        stock
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_whitespace().next())
            .map(str::to_owned),
    );
    smiles
}

#[test]
fn lean_sa_score_is_bit_identical_to_chematic() {
    let mut checked = 0usize;
    let mut mismatches = Vec::new();
    for smi in corpus() {
        let Ok(mol) = mol_from_smiles(&smi) else {
            continue;
        };
        let ours = renkin::score::sa_score(&mol);
        let upstream = chematic::chem::sa_score(&mol);
        if ours.to_bits() != upstream.to_bits() {
            mismatches.push(format!("{smi}: renkin={ours} chematic={upstream}"));
        }
        checked += 1;
    }
    assert!(checked > 5000, "corpus unexpectedly small: {checked}");
    assert!(
        mismatches.is_empty(),
        "SA score drift:\n{}",
        mismatches.join("\n")
    );
}
