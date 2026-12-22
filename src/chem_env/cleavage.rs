//! Hand-written graph cleavages and the fragment builders they share.

use super::*;

/// Collect all atoms reachable from `start` when the bond (bridge_a, bridge_b) is removed.
pub(super) fn get_component(
    mol: &Molecule,
    start: AtomIdx,
    bridge_a: AtomIdx,
    bridge_b: AtomIdx,
) -> FxHashSet<AtomIdx> {
    let mut visited = FxHashSet::default();
    let mut stack = vec![start];
    visited.insert(start);
    while let Some(cur) = stack.pop() {
        for (neighbor, _) in mol.neighbors(cur) {
            if (cur == bridge_a && neighbor == bridge_b)
                || (cur == bridge_b && neighbor == bridge_a)
            {
                continue;
            }
            if visited.insert(neighbor) {
                stack.push(neighbor);
            }
        }
    }
    visited
}

/// Build a sub-molecule from a set of atom indices, preserving all intra-set bonds.
pub(super) fn build_sub_molecule(mol: &Molecule, atoms: &FxHashSet<AtomIdx>) -> Option<Molecule> {
    let mut builder = MoleculeBuilder::new();
    let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();

    for &old_idx in atoms {
        let new_idx = builder.add_atom(mol.atom(old_idx).clone());
        idx_map.insert(old_idx, new_idx);
    }
    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if atoms.contains(&a) && atoms.contains(&b) {
            let (&new_a, &new_b) = (idx_map.get(&a)?, idx_map.get(&b)?);
            builder.add_bond(new_a, new_b, bond.order).ok()?;
        }
    }
    Some(builder.build())
}

/// Build a sub-molecule while changing one retained bond order. Used only for
/// graph rules whose retrosynthetic precursor changes bond order at the cut
/// center (currently urea -> isocyanate + amine).
pub(super) fn build_sub_molecule_with_bond_order(
    mol: &Molecule,
    atoms: &FxHashSet<AtomIdx>,
    changed_a: AtomIdx,
    changed_b: AtomIdx,
    changed_order: BondOrder,
) -> Option<Molecule> {
    let mut builder = MoleculeBuilder::new();
    let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();

    for &old_idx in atoms {
        let new_idx = builder.add_atom(mol.atom(old_idx).clone());
        idx_map.insert(old_idx, new_idx);
    }
    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if atoms.contains(&a) && atoms.contains(&b) {
            let (&new_a, &new_b) = (idx_map.get(&a)?, idx_map.get(&b)?);
            let order = if (a == changed_a && b == changed_b) || (a == changed_b && b == changed_a)
            {
                changed_order
            } else {
                bond.order
            };
            builder.add_bond(new_a, new_b, order).ok()?;
        }
    }
    Some(builder.build())
}

/// Build a sub-molecule and append a Br atom bonded to `cut_atom`.
pub(super) fn build_sub_molecule_with_br(
    mol: &Molecule,
    atoms: &FxHashSet<AtomIdx>,
    cut_atom: AtomIdx,
) -> Option<Molecule> {
    let mut builder = MoleculeBuilder::new();
    let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();

    for &old_idx in atoms {
        let new_idx = builder.add_atom(mol.atom(old_idx).clone());
        idx_map.insert(old_idx, new_idx);
    }
    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if atoms.contains(&a) && atoms.contains(&b) {
            let (&new_a, &new_b) = (idx_map.get(&a)?, idx_map.get(&b)?);
            builder.add_bond(new_a, new_b, bond.order).ok()?;
        }
    }
    // Add Br single-bonded to the cut site
    let br_idx = builder.add_atom(Atom::new(Element::BR));
    let &cut_new = idx_map.get(&cut_atom)?;
    builder.add_bond(cut_new, br_idx, BondOrder::Single).ok()?;
    Some(builder.build())
}

/// Build a sub-molecule and append a Cl atom bonded to `cut_atom`.
pub(super) fn build_sub_molecule_with_cl(
    mol: &Molecule,
    atoms: &FxHashSet<AtomIdx>,
    cut_atom: AtomIdx,
) -> Option<Molecule> {
    let mut builder = MoleculeBuilder::new();
    let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();

    for &old_idx in atoms {
        let new_idx = builder.add_atom(mol.atom(old_idx).clone());
        idx_map.insert(old_idx, new_idx);
    }
    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if atoms.contains(&a) && atoms.contains(&b) {
            let (&new_a, &new_b) = (idx_map.get(&a)?, idx_map.get(&b)?);
            builder.add_bond(new_a, new_b, bond.order).ok()?;
        }
    }
    let cl_idx = builder.add_atom(Atom::new(Element::CL));
    let &cut_new = idx_map.get(&cut_atom)?;
    builder.add_bond(cut_new, cl_idx, BondOrder::Single).ok()?;
    Some(builder.build())
}

/// Build a sub-molecule and append a boronic acid (-B(OH)2) bonded to
/// `cut_atom` -- the boron gets one bond to `cut_atom` plus two bonds to
/// O atoms, each O picking up an implicit H from valence (same
/// implicit-H-from-valence mechanism `build_sub_molecule_with_br`/
/// `with_cl` already rely on for their own appended atom).
pub(super) fn build_sub_molecule_with_boronic_acid(
    mol: &Molecule,
    atoms: &FxHashSet<AtomIdx>,
    cut_atom: AtomIdx,
) -> Option<Molecule> {
    let mut builder = MoleculeBuilder::new();
    let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();

    for &old_idx in atoms {
        let new_idx = builder.add_atom(mol.atom(old_idx).clone());
        idx_map.insert(old_idx, new_idx);
    }
    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if atoms.contains(&a) && atoms.contains(&b) {
            let (&new_a, &new_b) = (idx_map.get(&a)?, idx_map.get(&b)?);
            builder.add_bond(new_a, new_b, bond.order).ok()?;
        }
    }
    let b_idx = builder.add_atom(Atom::new(Element::B));
    let &cut_new = idx_map.get(&cut_atom)?;
    builder.add_bond(cut_new, b_idx, BondOrder::Single).ok()?;
    for _ in 0..2 {
        let o_idx = builder.add_atom(Atom::new(Element::O));
        builder.add_bond(b_idx, o_idx, BondOrder::Single).ok()?;
    }
    Some(builder.build())
}

/// Graph-based retro for Ar-SO2-Ar diaryl sulfones:
/// cleave each Ar-S bridge bond to give [Ar-SO2-Cl, Ar'-H].
pub(super) fn diaryl_sulfone_cleavage(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);

        // One end must be aromatic C, the other must be S
        let (ar_idx, s_idx) = {
            let atom_a = mol.atom(a);
            let atom_b = mol.atom(b);
            if atom_a.element == Element::S && atom_b.aromatic && atom_b.element == Element::C {
                (b, a)
            } else if atom_b.element == Element::S
                && atom_a.aromatic
                && atom_a.element == Element::C
            {
                (a, b)
            } else {
                continue;
            }
        };

        // S must be a sulfone: at least two double bonds to O
        let o_double_count = mol
            .neighbors(s_idx)
            .filter(|&(nb, bond_idx): &(AtomIdx, BondIdx)| {
                mol.atom(nb).element == Element::O && mol.bond(bond_idx).order == BondOrder::Double
            })
            .count();
        if o_double_count < 2 {
            continue;
        }

        // Must be a bridge bond
        if !is_bridge_bond(mol, ar_idx, s_idx) {
            continue;
        }

        let comp_ar = get_component(mol, ar_idx, ar_idx, s_idx); // Ar' side (gets H)
        let comp_s = get_component(mol, s_idx, ar_idx, s_idx); // Ar-SO2 side (gets Cl)

        let Some(frag_arh) = build_sub_molecule(mol, &comp_ar) else {
            continue;
        };
        let Some(frag_so2cl) = build_sub_molecule_with_cl(mol, &comp_s, s_idx) else {
            continue;
        };

        let precs_arh = split_fragments(&frag_arh);
        let precs_so2cl = split_fragments(&frag_so2cl);
        if precs_arh.is_empty() || precs_so2cl.is_empty() {
            continue;
        }

        let mut key_parts: Vec<&str> = precs_arh
            .iter()
            .chain(precs_so2cl.iter())
            .map(|p| p.smiles.as_str())
            .collect();
        key_parts.sort_unstable();
        let key = key_parts.join("|");
        if !seen.insert(key) {
            continue;
        }

        let mut prec_set = precs_arh;
        prec_set.extend(precs_so2cl);
        results.push(prec_set);
    }
    results
}

/// Graph-based retro-Suzuki: cleave every Ar–Ar bridge bond and return
/// [Ar-Br, Ar'] and [Ar, Ar'-Br] precursor sets.
pub(super) fn biaryl_cleavage(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);

        // Both endpoints must be aromatic carbon
        let atom_a = mol.atom(a);
        let atom_b = mol.atom(b);
        if !atom_a.aromatic || atom_a.element != Element::C {
            continue;
        }
        if !atom_b.aromatic || atom_b.element != Element::C {
            continue;
        }

        // Must be a bridge bond (not inside any ring)
        if !is_bridge_bond(mol, a, b) {
            continue;
        }

        let comp_a = get_component(mol, a, a, b);
        let comp_b = get_component(mol, b, a, b);

        // Generate both orientations: which ring gets Br vs. the boronic
        // acid -- a real retro-Suzuki needs one aryl-halide partner *and*
        // one boron-containing partner, not "aryl halide + plain arene".
        for (comp_br, cut_br, comp_b_acid, cut_b_acid) in
            [(&comp_a, a, &comp_b, b), (&comp_b, b, &comp_a, a)]
        {
            let Some(frag_br) = build_sub_molecule_with_br(mol, comp_br, cut_br) else {
                continue;
            };
            let Some(frag_plain) =
                build_sub_molecule_with_boronic_acid(mol, comp_b_acid, cut_b_acid)
            else {
                continue;
            };

            let precs_br = split_fragments(&frag_br);
            let precs_plain = split_fragments(&frag_plain);
            if precs_br.is_empty() || precs_plain.is_empty() {
                continue;
            }

            // De-duplicate identical orientations (e.g. symmetric biaryls)
            let mut key_parts: Vec<&str> = precs_br
                .iter()
                .chain(precs_plain.iter())
                .map(|p| p.smiles.as_str())
                .collect();
            key_parts.sort_unstable();
            let key = key_parts.join("|");
            if !seen.insert(key) {
                continue;
            }

            let mut prec_set = precs_br;
            prec_set.extend(precs_plain);
            results.push(prec_set);
        }
    }
    results
}

/// Graph-based amide cleavage: C(=O)-N → carboxylic acid + amine.
///
/// Uses graph splitting to avoid BFS-leakage from chematic's run_reactants,
/// which duplicates unmapped atoms into both product templates.
pub(super) fn amide_cleavage(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if bond.order != BondOrder::Single {
            continue;
        }

        // Identify which end is the carbonyl C and which is N.
        let (c_idx, n_idx) = {
            let aa = mol.atom(a);
            let ab = mol.atom(b);
            if aa.element == Element::C && ab.element == Element::N {
                (a, b)
            } else if aa.element == Element::N && ab.element == Element::C {
                (b, a)
            } else {
                continue;
            }
        };

        // The carbon must have an adjacent double-bond O (i.e. be a carbonyl C).
        let has_keto_o = mol.neighbors(c_idx).any(|(nb, bond_idx)| {
            nb != n_idx
                && mol.atom(nb).element == Element::O
                && mol.bond(bond_idx).order == BondOrder::Double
        });
        if !has_keto_o {
            continue;
        }

        // Only bridge bonds produce two clean fragments.
        if !is_bridge_bond(mol, c_idx, n_idx) {
            continue;
        }

        let comp_c = get_component(mol, c_idx, c_idx, n_idx);
        let comp_n = get_component(mol, n_idx, c_idx, n_idx);

        // C side: add explicit OH to mimic carboxylic acid.
        let Some(frag_acid) = build_sub_molecule_with_oh(mol, &comp_c, c_idx) else {
            continue;
        };
        let Some(frag_amine) = build_sub_molecule(mol, &comp_n) else {
            continue;
        };

        let precs_acid = split_fragments(&frag_acid);
        let precs_amine = split_fragments(&frag_amine);
        if precs_acid.is_empty() || precs_amine.is_empty() {
            continue;
        }

        let mut key_parts: Vec<&str> = precs_acid
            .iter()
            .chain(precs_amine.iter())
            .map(|p| p.smiles.as_str())
            .collect();
        key_parts.sort_unstable();
        let key = key_parts.join("|");
        if !seen.insert(key) {
            continue;
        }

        let mut prec_set = precs_acid;
        prec_set.extend(precs_amine);
        results.push(prec_set);
    }
    results
}

/// Graph-based ester cleavage: R-C(=O)-O-R' → carboxylic acid + alcohol/phenol.
///
/// Mirrors amide_cleavage but cuts C-O instead of C-N.
/// Avoids BFS-leakage that affects the SMIRKS version of this rule.
/// Skips terminal -OH (free carboxylic acids) by checking the O-side component size.
pub(super) fn ester_cleavage_graph(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if bond.order != BondOrder::Single {
            continue;
        }

        // Identify which end is the carbonyl C and which is the ester O.
        let (c_idx, o_idx) = {
            let aa = mol.atom(a);
            let ab = mol.atom(b);
            if aa.element == Element::C && ab.element == Element::O {
                (a, b)
            } else if aa.element == Element::O && ab.element == Element::C {
                (b, a)
            } else {
                continue;
            }
        };

        // The carbon must be a carbonyl C (has adjacent C=O, not the O we're cutting).
        let has_keto_o = mol.neighbors(c_idx).any(|(nb, bond_idx)| {
            nb != o_idx
                && mol.atom(nb).element == Element::O
                && mol.bond(bond_idx).order == BondOrder::Double
        });
        if !has_keto_o {
            continue;
        }

        // Only bridge bonds produce two clean fragments.
        if !is_bridge_bond(mol, c_idx, o_idx) {
            continue;
        }

        let comp_c = get_component(mol, c_idx, c_idx, o_idx);
        let comp_o = get_component(mol, o_idx, c_idx, o_idx);

        // Skip free carboxylic acids: the O side has only the O atom itself (terminal -OH).
        if comp_o.len() <= 1 {
            continue;
        }

        // C side: add OH → carboxylic acid fragment.
        let Some(frag_acid) = build_sub_molecule_with_oh(mol, &comp_c, c_idx) else {
            continue;
        };
        // O side: the O keeps its bond to R'; implicit H fills valence → R'-OH.
        let Some(frag_alcohol) = build_sub_molecule(mol, &comp_o) else {
            continue;
        };

        let precs_acid = split_fragments(&frag_acid);
        let precs_alcohol = split_fragments(&frag_alcohol);
        if precs_acid.is_empty() || precs_alcohol.is_empty() {
            continue;
        }

        let mut key_parts: Vec<&str> = precs_acid
            .iter()
            .chain(precs_alcohol.iter())
            .map(|p| p.smiles.as_str())
            .collect();
        key_parts.sort_unstable();
        let key = key_parts.join("|");
        if !seen.insert(key) {
            continue;
        }

        let mut prec_set = precs_acid;
        prec_set.extend(precs_alcohol);
        results.push(prec_set);
    }
    results
}

/// Graph-based aryl ether cleavage: Ar-O-R → Ar-OH + R-OH (retro-Ullmann
/// ether synthesis, simplified "leaving fragment" semantics matching the
/// retired SMIRKS-string version of this rule).
///
/// Excludes an ester oxygen (Ar-O-C(=O)-R): mirrors ester_cleavage_graph's
/// own carbonyl-neighbor check, applied to the *other* carbon the O is
/// bonded to (not the aromatic one being cut). Without this exclusion, an
/// aryl ester's ester bond gets mislabeled as a retro-Ullmann ether
/// disconnection (wrong reaction_family/conditions/procedure_hint) --
/// see docs/design/retro-rule-precision-gaps-v0.md #1.
pub(super) fn aryl_ether_cleavage(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if bond.order != BondOrder::Single {
            continue;
        }

        // Identify which end is the aromatic C and which is O.
        let (ar_idx, o_idx) = {
            let aa = mol.atom(a);
            let ab = mol.atom(b);
            if aa.aromatic && aa.element == Element::C && ab.element == Element::O {
                (a, b)
            } else if ab.aromatic && ab.element == Element::C && aa.element == Element::O {
                (b, a)
            } else {
                continue;
            }
        };

        // Exclude an ester oxygen: O also bonded to a carbonyl carbon (a
        // carbon with an adjacent C=O, other than the O being cut here).
        let is_ester_oxygen = mol.neighbors(o_idx).any(|(nb, _)| {
            nb != ar_idx
                && mol.atom(nb).element == Element::C
                && mol.neighbors(nb).any(|(nb2, bond_idx2)| {
                    nb2 != o_idx
                        && mol.atom(nb2).element == Element::O
                        && mol.bond(bond_idx2).order == BondOrder::Double
                })
        });
        if is_ester_oxygen {
            continue;
        }

        // Only bridge bonds produce two clean fragments.
        if !is_bridge_bond(mol, ar_idx, o_idx) {
            continue;
        }

        let comp_ar = get_component(mol, ar_idx, ar_idx, o_idx);
        let comp_o = get_component(mol, o_idx, ar_idx, o_idx);

        // Aromatic side: add OH → phenol fragment.
        let Some(frag_phenol) = build_sub_molecule_with_oh(mol, &comp_ar, ar_idx) else {
            continue;
        };
        // O side: keeps its existing bond(s); implicit H fills valence → R-OH.
        let Some(frag_alcohol) = build_sub_molecule(mol, &comp_o) else {
            continue;
        };

        let precs_phenol = split_fragments(&frag_phenol);
        let precs_alcohol = split_fragments(&frag_alcohol);
        if precs_phenol.is_empty() || precs_alcohol.is_empty() {
            continue;
        }

        let mut key_parts: Vec<&str> = precs_phenol
            .iter()
            .chain(precs_alcohol.iter())
            .map(|p| p.smiles.as_str())
            .collect();
        key_parts.sort_unstable();
        let key = key_parts.join("|");
        if !seen.insert(key) {
            continue;
        }

        let mut prec_set = precs_phenol;
        prec_set.extend(precs_alcohol);
        results.push(prec_set);
    }
    results
}

/// Graph-based sulfonamide cleavage: Ar-SO2-NHR → Ar-SO2Cl + H2NR.
///
/// Cuts the S-N bond of a sulfonamide where S is a sulfonyl (S(=O)(=O)).
/// Mirrors diaryl_sulfone_cleavage (sulfonyl check) and amide_cleavage (bridge split).
/// Avoids BFS-leakage present in the SMIRKS version.
pub(super) fn sulfonamide_cleavage_graph(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if bond.order != BondOrder::Single {
            continue;
        }

        // Identify which end is S (sulfonyl) and which is N.
        let (s_idx, n_idx) = {
            let aa = mol.atom(a);
            let ab = mol.atom(b);
            if aa.element == Element::S && ab.element == Element::N {
                (a, b)
            } else if aa.element == Element::N && ab.element == Element::S {
                (b, a)
            } else {
                continue;
            }
        };

        // S must be a sulfone: at least two double-bond O neighbours.
        let o_double_count = mol
            .neighbors(s_idx)
            .filter(|&(nb, bond_idx): &(AtomIdx, BondIdx)| {
                mol.atom(nb).element == Element::O && mol.bond(bond_idx).order == BondOrder::Double
            })
            .count();
        if o_double_count < 2 {
            continue;
        }

        // Only bridge bonds produce two clean fragments.
        if !is_bridge_bond(mol, s_idx, n_idx) {
            continue;
        }

        let comp_s = get_component(mol, s_idx, s_idx, n_idx); // Ar-SO2 side (gets Cl)
        let comp_n = get_component(mol, n_idx, s_idx, n_idx); // amine side (gets H)

        let Some(frag_so2cl) = build_sub_molecule_with_cl(mol, &comp_s, s_idx) else {
            continue;
        };
        let Some(frag_amine) = build_sub_molecule(mol, &comp_n) else {
            continue;
        };

        let precs_so2cl = split_fragments(&frag_so2cl);
        let precs_amine = split_fragments(&frag_amine);
        if precs_so2cl.is_empty() || precs_amine.is_empty() {
            continue;
        }

        let mut key_parts: Vec<&str> = precs_so2cl
            .iter()
            .chain(precs_amine.iter())
            .map(|p| p.smiles.as_str())
            .collect();
        key_parts.sort_unstable();
        let key = key_parts.join("|");
        if !seen.insert(key) {
            continue;
        }

        let mut prec_set = precs_so2cl;
        prec_set.extend(precs_amine);
        results.push(prec_set);
    }
    results
}

/// Graph-based carbamate cleavage: R-O-C(=O)-NHR' → R-O-C(=O)Cl + H2NR'.
///
/// Cuts the N–carbonyl-C bond only when the carbonyl is also bonded to an
/// O-linked organic substituent. This keeps the generic rule distinct from
/// amide cleavage and from the narrower Boc/Cbz deprotection handlers.
pub(super) fn carbamate_cleavage_graph(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        if bond.order != BondOrder::Single {
            continue;
        }
        let (a, b) = (bond.atom1, bond.atom2);
        let (n_idx, c_idx) = {
            let aa = mol.atom(a);
            let ab = mol.atom(b);
            if aa.element == Element::N && ab.element == Element::C {
                (a, b)
            } else if aa.element == Element::C && ab.element == Element::N {
                (b, a)
            } else {
                continue;
            }
        };

        let has_carbonyl_oxygen = mol.neighbors(c_idx).any(|(nb, bond_idx)| {
            mol.atom(nb).element == Element::O && mol.bond(bond_idx).order == BondOrder::Double
        });
        let has_organic_oxygen = mol.neighbors(c_idx).any(|(nb, bond_idx)| {
            if mol.atom(nb).element != Element::O || mol.bond(bond_idx).order != BondOrder::Single {
                return false;
            }
            mol.neighbors(nb).any(|(other, other_bond)| {
                other != c_idx
                    && mol.bond(other_bond).order == BondOrder::Single
                    && mol.atom(other).element != Element::H
            })
        });
        if !has_carbonyl_oxygen || !has_organic_oxygen || !is_bridge_bond(mol, n_idx, c_idx) {
            continue;
        }

        let comp_n = get_component(mol, n_idx, n_idx, c_idx);
        let comp_c = get_component(mol, c_idx, n_idx, c_idx);
        let Some(frag_amine) = build_sub_molecule(mol, &comp_n) else {
            continue;
        };
        let Some(frag_chloroformate) = build_sub_molecule_with_cl(mol, &comp_c, c_idx) else {
            continue;
        };
        let precs_amine = split_fragments(&frag_amine);
        let precs_chloroformate = split_fragments(&frag_chloroformate);
        if precs_amine.is_empty() || precs_chloroformate.is_empty() {
            continue;
        }

        let mut prec_set = precs_chloroformate;
        prec_set.extend(precs_amine);
        let mut key: Vec<&str> = prec_set.iter().map(|p| p.smiles.as_str()).collect();
        key.sort_unstable();
        if seen.insert(key.join("|")) {
            results.push(prec_set);
        }
    }
    results
}

/// Graph-based urea cleavage: R-NH-C(=O)-NHR' → R-N=C=O + H2NR'.
///
/// Only carbonyl carbons with two single-bonded nitrogen neighbours are
/// considered. The retained C–N bond is upgraded to a double bond in the
/// isocyanate precursor; the cut nitrogen becomes the amine precursor.
pub(super) fn urea_cleavage_graph(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for (_, bond) in mol.bonds() {
        if bond.order != BondOrder::Single {
            continue;
        }
        let (n_cut, c_idx) = {
            let a = mol.atom(bond.atom1);
            let b = mol.atom(bond.atom2);
            if a.element == Element::N && b.element == Element::C {
                (bond.atom1, bond.atom2)
            } else if a.element == Element::C && b.element == Element::N {
                (bond.atom2, bond.atom1)
            } else {
                continue;
            }
        };
        let carbonyl_oxygen = mol.neighbors(c_idx).any(|(nb, bond_idx)| {
            mol.atom(nb).element == Element::O && mol.bond(bond_idx).order == BondOrder::Double
        });
        let nitrogen_neighbors: Vec<AtomIdx> = mol
            .neighbors(c_idx)
            .filter_map(|(nb, bond_idx)| {
                (mol.atom(nb).element == Element::N
                    && mol.bond(bond_idx).order == BondOrder::Single)
                    .then_some(nb)
            })
            .collect();
        if !carbonyl_oxygen || nitrogen_neighbors.len() != 2 || !is_bridge_bond(mol, n_cut, c_idx) {
            continue;
        }
        let Some(&n_retained) = nitrogen_neighbors.iter().find(|&&n| n != n_cut) else {
            continue;
        };

        let comp_amine = get_component(mol, n_cut, n_cut, c_idx);
        let comp_isocyanate = get_component(mol, c_idx, n_cut, c_idx);
        let Some(frag_amine) = build_sub_molecule(mol, &comp_amine) else {
            continue;
        };
        let Some(frag_isocyanate) = build_sub_molecule_with_bond_order(
            mol,
            &comp_isocyanate,
            n_retained,
            c_idx,
            BondOrder::Double,
        ) else {
            continue;
        };
        let precs_amine = split_fragments(&frag_amine);
        let precs_isocyanate = split_fragments(&frag_isocyanate);
        if precs_amine.is_empty() || precs_isocyanate.is_empty() {
            continue;
        }
        let mut prec_set = precs_isocyanate;
        prec_set.extend(precs_amine);
        let mut key: Vec<&str> = prec_set.iter().map(|p| p.smiles.as_str()).collect();
        key.sort_unstable();
        if seen.insert(key.join("|")) {
            results.push(prec_set);
        }
    }
    results
}

/// Build a sub-molecule and append an OH group bonded to `cut_atom`.
pub(super) fn build_sub_molecule_with_oh(
    mol: &Molecule,
    atoms: &FxHashSet<AtomIdx>,
    cut_atom: AtomIdx,
) -> Option<Molecule> {
    let mut builder = MoleculeBuilder::new();
    let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();

    for &old_idx in atoms {
        let new_idx = builder.add_atom(mol.atom(old_idx).clone());
        idx_map.insert(old_idx, new_idx);
    }
    for (_, bond) in mol.bonds() {
        let (a, b) = (bond.atom1, bond.atom2);
        if atoms.contains(&a) && atoms.contains(&b) {
            let (&new_a, &new_b) = (idx_map.get(&a)?, idx_map.get(&b)?);
            builder.add_bond(new_a, new_b, bond.order).ok()?;
        }
    }
    let o_idx = builder.add_atom(Atom::new(Element::O));
    let &cut_new = idx_map.get(&cut_atom)?;
    builder.add_bond(cut_new, o_idx, BondOrder::Single).ok()?;
    Some(builder.build())
}

/// Graph-based Boc deprotection retro:
/// N-C(=O)-O-C(C)(C)C → N-H  (removes Boc group, "protected amine" retro synthesis)
pub(super) fn boc_deprotection(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    // Find N–C(=O)–O–C(C)(C)C substructure via SMARTS and remove the Boc group.
    // This is modelled as: cut the N–C bond of the carbamate.
    let boc_smarts = "[N;!$(N=*)]C(=O)OC(C)(C)C";
    let Ok(query) = chematic::smarts::parse_smarts(boc_smarts) else {
        return vec![];
    };
    let matches = chematic::smarts::find_matches(&query, mol);
    if matches.is_empty() {
        return vec![];
    }

    let mut results = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for m in matches {
        // m[0] = N, m[1] = carbonyl C
        if m.len() < 2 {
            continue;
        }
        let Some(&n_idx) = m.get(&0) else { continue };
        let Some(&c_idx) = m.get(&1) else { continue };

        if !is_bridge_bond(mol, n_idx, c_idx) {
            continue;
        }

        let comp_n = get_component(mol, n_idx, n_idx, c_idx);
        let Some(frag_n) = build_sub_molecule(mol, &comp_n) else {
            continue;
        };

        let precs = split_fragments(&frag_n);
        if precs.is_empty() {
            continue;
        }

        let key = precs
            .iter()
            .map(|p| p.smiles.as_str())
            .collect::<Vec<_>>()
            .join("|");
        if !seen.insert(key) {
            continue;
        }
        results.push(precs);
    }
    results
}

/// Graph-based complementary Boc-protection disconnection:
/// free primary/secondary amine -> N-Boc amine.
///
/// This is separate from `boc_deprotection_retro`, which preserves the
/// historical N-Boc -> amine direction used by existing routes.  The
/// complementary direction is needed when a valid upstream route explicitly
/// represents the final deprotection precursor.  Only neutral, aliphatic N
/// atoms with one or two heavy-atom neighbours are eligible; amide,
/// carbamate, and sulfonamide nitrogens are excluded.
pub(super) fn boc_protection(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let mut results = Vec::new();
    for (n_idx, atom) in mol.atoms() {
        if atom.element != Element::N || atom.aromatic || atom.charge != 0 {
            continue;
        }
        let neighbours: Vec<(AtomIdx, BondIdx)> = mol.neighbors(n_idx).collect();
        if neighbours.is_empty() || neighbours.len() > 2 {
            continue;
        }
        if neighbours.iter().any(|(other, bond_idx)| {
            let neighbour = mol.atom(*other);
            let bond = mol.bond(*bond_idx);
            bond.order != BondOrder::Single
                || (neighbour.element == Element::C
                    && mol
                        .neighbors(*other)
                        .any(|(carbonyl_neighbour, carbonyl_bond)| {
                            mol.atom(carbonyl_neighbour).element == Element::O
                                && mol.bond(carbonyl_bond).order == BondOrder::Double
                        }))
                || (neighbour.element == Element::S
                    && mol
                        .neighbors(*other)
                        .any(|(sulfur_neighbour, sulfur_bond)| {
                            mol.atom(sulfur_neighbour).element == Element::O
                                && mol.bond(sulfur_bond).order == BondOrder::Double
                        }))
        }) {
            continue;
        }

        let mut builder = MoleculeBuilder::new();
        let mut idx_map: FxHashMap<AtomIdx, AtomIdx> = FxHashMap::default();
        for (old_idx, existing_atom) in mol.atoms() {
            let new_idx = builder.add_atom(existing_atom.clone());
            idx_map.insert(old_idx, new_idx);
        }
        let mut copy_failed = false;
        for (_, bond) in mol.bonds() {
            let (Some(&a), Some(&b)) = (idx_map.get(&bond.atom1), idx_map.get(&bond.atom2)) else {
                copy_failed = true;
                break;
            };
            if builder.add_bond(a, b, bond.order).is_err() {
                copy_failed = true;
                break;
            }
        }
        if copy_failed {
            continue;
        }

        let carbonyl_c = builder.add_atom(Atom::new(Element::C));
        let carbonyl_o = builder.add_atom(Atom::new(Element::O));
        let linker_o = builder.add_atom(Atom::new(Element::O));
        let tert_c = builder.add_atom(Atom::new(Element::C));
        let methyl_a = builder.add_atom(Atom::new(Element::C));
        let methyl_b = builder.add_atom(Atom::new(Element::C));
        let methyl_c = builder.add_atom(Atom::new(Element::C));
        let Some(&new_n) = idx_map.get(&n_idx) else {
            continue;
        };
        let bonds = [
            (new_n, carbonyl_c, BondOrder::Single),
            (carbonyl_c, carbonyl_o, BondOrder::Double),
            (carbonyl_c, linker_o, BondOrder::Single),
            (linker_o, tert_c, BondOrder::Single),
            (tert_c, methyl_a, BondOrder::Single),
            (tert_c, methyl_b, BondOrder::Single),
            (tert_c, methyl_c, BondOrder::Single),
        ];
        if bonds
            .into_iter()
            .any(|(a, b, order)| builder.add_bond(a, b, order).is_err())
        {
            continue;
        }
        let precursors = split_fragments(&builder.build());
        if !precursors.is_empty() {
            results.push(precursors);
        }
    }
    results
}

/// Graph-based Cbz deprotection retro:
/// N-C(=O)-O-CH2-Ph → N-H  (hydrogenolysis removes Cbz group)
pub(super) fn cbz_deprotection(mol: &Molecule) -> Vec<Vec<PrecursorMol>> {
    let cbz_smarts = "[N;!$(N=*)]C(=O)OCc1ccccc1";
    let Ok(query) = chematic::smarts::parse_smarts(cbz_smarts) else {
        return vec![];
    };
    let matches = chematic::smarts::find_matches(&query, mol);
    if matches.is_empty() {
        return vec![];
    }

    let mut results = Vec::new();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for m in matches {
        if m.len() < 2 {
            continue;
        }
        let Some(&n_idx) = m.get(&0) else { continue };
        let Some(&c_idx) = m.get(&1) else { continue };

        if !is_bridge_bond(mol, n_idx, c_idx) {
            continue;
        }

        let comp_n = get_component(mol, n_idx, n_idx, c_idx);
        let Some(frag_n) = build_sub_molecule(mol, &comp_n) else {
            continue;
        };

        let precs = split_fragments(&frag_n);
        if precs.is_empty() {
            continue;
        }

        let key = precs
            .iter()
            .map(|p| p.smiles.as_str())
            .collect::<Vec<_>>()
            .join("|");
        if !seen.insert(key) {
            continue;
        }
        results.push(precs);
    }
    results
}
