use anyhow::{Context, Result, bail};
use chematic::chem::standardize::{StandardizeOptions, ZwitterionHandling, standardize};
use chematic::core::{Atom, AtomIdx, BondIdx, BondOrder, Element, MoleculeBuilder};
use chematic::rxn::{PreparedReaction, run_reactants};
use chematic::smarts::parse_smarts;
use chematic::smiles::{canonical_smiles, parse};
use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};
use std::fs;
#[cfg(feature = "perf-instrumentation")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "perf-instrumentation")]
use std::time::Instant;

mod apply;
mod bond_index;
mod cleavage;
mod env;
mod fragments;
mod hash_atoms;
mod molecule;
mod requirements;
mod rules;
mod templates;
#[cfg(test)]
mod test_support;

pub use apply::*;
pub use bond_index::*;
use cleavage::*;
pub use env::*;
pub use fragments::*;
pub use hash_atoms::*;
pub use molecule::*;
pub(crate) use requirements::*;
pub use rules::*;
pub use templates::*;
#[cfg(test)]
pub(crate) use test_support::*;

#[cfg(test)]
mod clear_atom_maps_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bug13_regression;

#[cfg(test)]
mod chematic_regression;

#[cfg(test)]
mod phase15_stereo;

#[test]
fn canonical_smiles_is_deterministic() {
    // Regression test for chematic Bug #14 (fixed in 0.4.12):
    // canonical_smiles() must return the same string for the same molecule
    // regardless of how the SMILES was written.
    // Note: aromatic vs Kekulé (c1ccccc1 vs C1=CC=CC=C1) are treated as
    // different representations by chematic and intentionally excluded here.
    let pairs = [
        ("Nc1ccccc1", "c1ccc(N)cc1", "aniline"),
        ("Oc1ccccc1", "c1ccc(O)cc1", "phenol"),
        ("Brc1ccccc1", "c1ccc(Br)cc1", "bromobenzene"),
        ("CC(=O)O", "OC(C)=O", "acetic acid"),
    ];
    for (s1, s2, name) in pairs {
        let c1 = canonical_smiles(&parse(s1).unwrap());
        let c2 = canonical_smiles(&parse(s2).unwrap());
        assert_eq!(
            c1, c2,
            "{name}: '{s1}' and '{s2}' should have the same canonical SMILES"
        );
    }
}
