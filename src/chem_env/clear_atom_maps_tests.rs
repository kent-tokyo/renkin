use super::*;

fn canon_after_clear(smiles: &str) -> String {
    let mol = mol_from_smiles(smiles).unwrap_or_else(|e| panic!("{smiles}: {e}"));
    to_canonical(&clear_atom_maps(&mol))
}

#[test]
fn normal_mapped_atom_matches_unmapped_canonical() {
    assert_eq!(
        canon_after_clear("[CH3:1]O"),
        to_canonical(&mol_from_smiles("CO").unwrap())
    );
}

#[test]
fn multi_digit_atom_map_matches_unmapped_canonical() {
    assert_eq!(
        canon_after_clear("[CH3:123]O"),
        to_canonical(&mol_from_smiles("CO").unwrap())
    );
}

#[test]
fn isotope_survives_map_clearing() {
    assert_eq!(
        canon_after_clear("[13CH4:1]"),
        to_canonical(&mol_from_smiles("[13CH4]").unwrap())
    );
}

#[test]
fn formal_charge_survives_map_clearing() {
    assert_eq!(
        canon_after_clear("[NH4+:1]"),
        to_canonical(&mol_from_smiles("[NH4+]").unwrap())
    );
}

#[test]
fn tetrahedral_stereo_survives_map_clearing() {
    assert_eq!(
        canon_after_clear("[C@H:1](F)(Cl)Br"),
        to_canonical(&mol_from_smiles("[C@H](F)(Cl)Br").unwrap())
    );
    // Also confirm it's not just "some canonical form" but the correct
    // one -- the mirror-image @@ stereocenter must differ.
    assert_ne!(
        canon_after_clear("[C@H:1](F)(Cl)Br"),
        canon_after_clear("[C@@H:1](F)(Cl)Br")
    );
}

#[test]
fn aromatic_atoms_survive_map_clearing() {
    assert_eq!(
        canon_after_clear("[cH:1]1ccccc1"),
        to_canonical(&mol_from_smiles("c1ccccc1").unwrap())
    );
}

#[test]
fn disconnected_fragments_survive_map_clearing() {
    assert_eq!(
        canon_after_clear("[CH3:1]O.[Na+:2]"),
        to_canonical(&mol_from_smiles("CO.[Na+]").unwrap())
    );
}

#[test]
fn already_unmapped_smiles_is_a_no_op() {
    assert_eq!(
        canon_after_clear("CC(=O)O"),
        to_canonical(&mol_from_smiles("CC(=O)O").unwrap())
    );
}

/// Pins the exact failure mode a text-level `re.sub(r":\d+", "", smiles)`
/// atom-map strip has: `:` is also explicit SMILES bond syntax, so a
/// mapped aromatic ring written with explicit `:` bonds and a `:`-led
/// ring-closure digit gets its ring closure silently deleted along with
/// the atom map, corrupting the ring into an open chain.
#[test]
fn explicit_colon_bond_with_ring_closure_digit_is_not_corrupted() {
    // Benzene, atom-mapped, every ring bond written with an explicit
    // aromatic `:` bond symbol (including the closing ring bond, whose
    // digit immediately follows a `:`).
    let mapped = "[cH:1]:1:c:c:c:c:c:1";
    let benzene = to_canonical(&mol_from_smiles("c1ccccc1").unwrap());
    assert_eq!(
        canon_after_clear(mapped),
        benzene,
        "structural atom-map clearing must keep the ring closed"
    );

    // The old regex's actual output on this exact input, replayed
    // structurally: `:\d+` strips both the atom-map `:1` and the
    // ring-closure `:1`, leaving `[cH]:c:c:c:c:c` -- an open chain, a
    // different molecule entirely. If this ever equals `benzene`, the
    // fixture stopped being a real regression pin and must be replaced.
    let regex_corrupted = to_canonical(&mol_from_smiles("[cH]:c:c:c:c:c").unwrap());
    assert_ne!(
        regex_corrupted, benzene,
        "fixture no longer demonstrates the regex-corruption failure mode"
    );
}

#[test]
fn heavy_atom_count_is_unchanged_by_map_clearing() {
    let mol = mol_from_smiles("[CH3:1][CH2:2][OH:3]").unwrap();
    let cleared = clear_atom_maps(&mol);
    assert_eq!(mol.atoms().count(), cleared.atoms().count());
    assert_eq!(mol.bonds().count(), cleared.bonds().count());
    assert!(cleared.atoms().all(|(_, a)| a.atom_map.is_none()));
}
