//! Parsing, canonicalization and stock identity.

use super::*;

/// Number of non-hydrogen atoms (SynPlanner's `len(molecule)`).
pub fn heavy_atom_count(mol: &Molecule) -> usize {
    mol.atoms()
        .filter(|(_, atom)| atom.element != chematic::core::Element::H)
        .count()
}

/// Maximum molecular graph size accepted at the shared SMILES boundary.
/// These limits are intentionally independent of the text-byte limit: a
/// compact, valid SMILES can still describe an unexpectedly large graph.
pub const MAX_MOLECULE_ATOMS: usize = 4096;

pub const MAX_MOLECULE_BONDS: usize = 8192;

pub fn mol_from_smiles(smiles: &str) -> Result<Molecule> {
    let molecule = parse(smiles).with_context(|| format!("Failed to parse SMILES: {smiles}"))?;
    if molecule.atom_count() > MAX_MOLECULE_ATOMS {
        anyhow::bail!(
            "resource_exhausted: molecule exceeds {} atoms",
            MAX_MOLECULE_ATOMS
        );
    }
    let bond_count = molecule.bonds().count();
    if bond_count > MAX_MOLECULE_BONDS {
        anyhow::bail!(
            "resource_exhausted: molecule exceeds {} bonds",
            MAX_MOLECULE_BONDS
        );
    }
    Ok(molecule)
}

pub fn to_canonical(mol: &Molecule) -> String {
    canonical_smiles(mol)
}

/// Structurally clear every atom's `atom_map`, leaving every other property
/// (element, charge, isotope, aromaticity, chirality, hydrogen count,
/// wildcard, stereo groups, stereo neighbor order, bond directions, bond
/// orders, ring topology) untouched.
///
/// Ground-truth label pipelines that need map-free canonical SMILES from
/// mapped reaction data (e.g. `scripts/generate_real_labels.py`) must clear
/// atom maps this way, not via string manipulation on the SMILES text --
/// `:` is also SMILES bond syntax (explicit aromatic/double bonds), so a
/// text-level `:\d+` strip can corrupt a ring-closure digit that follows an
/// explicit bond symbol instead of an atom map (see the regression tests
/// below for a concrete case). Rebuilds via [`MoleculeBuilder`] rather than
/// mutating in place because [`Molecule`] exposes no atom mutator for
/// `atom_map` (only `set_charge`/`set_isotope`/`set_element`/etc. -- by
/// design, atom maps are meant to be set once during parsing/reaction
/// construction, not edited post hoc).
///
/// Atoms and bonds are re-added in exactly the same order as `mol` yields
/// them, so atom/bond indices are unchanged and `stereo_groups`/
/// `stereo_neighbor_order`/`bond_directions` (all keyed by index) can be
/// copied over verbatim -- see `MoleculeBuilder::from_molecule`'s own doc
/// comment for why that invariant is what makes the verbatim copy valid.
pub fn clear_atom_maps(mol: &Molecule) -> Molecule {
    let mut builder = MoleculeBuilder::new();
    for (_, atom) in mol.atoms() {
        let mut a = atom.clone();
        a.atom_map = None;
        builder.add_atom(a);
    }
    for (_, bond) in mol.bonds() {
        let _ = builder.add_bond(bond.atom1, bond.atom2, bond.order);
    }
    builder.copy_stereo_groups_from(mol);
    builder.copy_stereo_from(mol);
    builder.copy_bond_directions_from(mol);
    builder.build()
}

pub(crate) static STANDARDIZE_OPTS: StandardizeOptions = StandardizeOptions {
    canonical_tautomer: false,
    neutralize_charges: false,
    remove_explicit_h: true,
    largest_fragment_only: false,
    zwitterion_handling: ZwitterionHandling::Keep,
};

/// The single, shared stock-identity policy: standardize (see
/// `STANDARDIZE_OPTS`'s doc comment for exactly what that does and doesn't
/// fold together), then canonicalize. This is the *only* function that
/// decides "what counts as the same molecule for stock-membership
/// purposes" — `ChemEnv::is_building_block`/`from_smiles_iter` and any
/// other consumer that needs an independent stock-identity check (e.g. the
/// Synthesizability Kernel, `src/synthesizability/signals.rs`) must call
/// this rather than hand-duplicating `STANDARDIZE_OPTS`, so the policy can
/// only ever drift by being changed here.
pub(crate) fn canonical_stock_identity(mol: &Molecule) -> String {
    canonical_smiles(&standardize(mol, &STANDARDIZE_OPTS))
}

/// Parses `smiles` and applies [`canonical_stock_identity`]. `Err` if the
/// SMILES doesn't parse -- callers that need to distinguish "doesn't parse"
/// from "parses but isn't a stock hit" should match on the `Result` rather
/// than collapsing both to `false`/`None`.
pub(crate) fn canonical_stock_identity_from_smiles(smiles: &str) -> Result<String> {
    let mol = parse(smiles).with_context(|| format!("Failed to parse SMILES: {smiles}"))?;
    // A hydrogen-only row cannot be a purchasable molecular building block.
    // Do not rely on standardization to erase it: chematic 1.1 retains these
    // atoms when writing canonical SMILES.
    if !mol.atoms().any(|(_, atom)| atom.element != Element::H) {
        anyhow::bail!("SMILES has no heavy atoms for stock identity: {smiles}");
    }
    let canonical = canonical_stock_identity(&mol);
    if canonical.is_empty() {
        anyhow::bail!("SMILES has no atoms after stock-identity standardization: {smiles}");
    }
    Ok(canonical)
}

// ── Graph-based Ar-Ar bond cleavage (Suzuki retro) ─────────────────────────
//
// chematic's run_reactants seeds BFS globally, so applying the SMIRKS
// [c:1][c:2]>>[c:1]Br.[c:2] to biphenyl produces broken fragments like
// c(Br)(-c1ccccc1)cccc instead of clean Brc1ccccc1 + c1ccccc1.
// We work around this by computing the two connected components directly
// from the molecular graph using MoleculeBuilder.

/// Test whether removing the bond (a, b) disconnects the graph (i.e., it is a bridge bond).
pub(crate) fn is_bridge_bond(mol: &Molecule, a: AtomIdx, b: AtomIdx) -> bool {
    // BFS from `a`, skipping the direct a→b edge. If b is not reachable → bridge.
    let mut visited = FxHashSet::default();
    let mut stack = vec![a];
    visited.insert(a);
    while let Some(cur) = stack.pop() {
        for (neighbor, _) in mol.neighbors(cur) {
            if cur == a && neighbor == b {
                continue;
            }
            if visited.insert(neighbor) {
                stack.push(neighbor);
            }
        }
    }
    !visited.contains(&b)
}

/// Every bridge bond of `mol`, found in one iterative lowlink DFS (O(V+E)).
/// Prefer this over [`is_bridge_bond`] (one O(V+E) search per call) when
/// several bonds of the same molecule are queried. Keys are `(min, max)` atom
/// indices.
pub(crate) fn bridge_bonds(mol: &Molecule) -> FxHashSet<(u32, u32)> {
    let n = mol.atom_count();
    // 0 = unvisited; otherwise the 1-based DFS discovery order.
    let mut order = vec![0usize; n];
    let mut low = vec![0usize; n];
    let mut time = 0;
    let mut bridges = FxHashSet::default();
    for root in 0..n {
        if order[root] != 0 {
            continue;
        }
        time += 1;
        order[root] = time;
        low[root] = time;
        // (atom, bond to its DFS parent, remaining neighbors)
        let mut stack = vec![(root, None, mol.neighbors(AtomIdx(root as u32)))];
        while let Some((cur, parent_bond, neighbors)) = stack.last_mut() {
            let (cur, parent_bond) = (*cur, *parent_bond);
            if let Some((next, bond)) = neighbors.next() {
                if Some(bond) == parent_bond {
                    continue;
                }
                let next = next.0 as usize;
                if order[next] == 0 {
                    time += 1;
                    order[next] = time;
                    low[next] = time;
                    stack.push((next, Some(bond), mol.neighbors(AtomIdx(next as u32))));
                } else {
                    low[cur] = low[cur].min(order[next]);
                }
                continue;
            }
            stack.pop();
            if let Some(&(parent, ..)) = stack.last() {
                low[parent] = low[parent].min(low[cur]);
                if low[cur] > order[parent] {
                    let (a, b) = (parent as u32, cur as u32);
                    bridges.insert((a.min(b), a.max(b)));
                }
            }
        }
    }
    bridges
}
