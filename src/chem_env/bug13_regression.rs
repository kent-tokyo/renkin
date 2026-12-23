use super::*;

/// Regression test for chematic Bug #13 (fixed in 0.4.12):
/// run_reactants must not leak BFS across product templates.
/// Amide cleavage of acetanilide must give exactly 2 clean products.
#[test]
fn smirks_amide_cleavage_no_bfs_leakage() {
    let mol = parse("CC(=O)Nc1ccccc1").unwrap();
    let smirks = "[C:1](=[O:2])[N:3]>>[C:1](=[O:2])O.[N:3]";
    let results = run_reactants(smirks, &[&mol]).unwrap_or_default();
    assert!(!results.is_empty(), "expected at least one result set");
    for group in &results {
        assert_eq!(
            group.len(),
            2,
            "expected exactly 2 products, got {}: {:?}",
            group.len(),
            group.iter().map(canonical_smiles).collect::<Vec<_>>()
        );
    }
}
