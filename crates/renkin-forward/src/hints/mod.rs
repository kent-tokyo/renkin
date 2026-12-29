//! Static, partner-free forward-template analysis: which template slots a
//! known reactant can occupy, and what the remaining (missing) slots
//! require -- without inventing partner molecules or calling
//! `chematic::rxn::run_reactants`. Backs `renkin-forward hints`, a
//! retrieval-hint mode distinct from `predict` (all reactants known,
//! concrete products) and `enumerate` (one missing partner, filled from an
//! explicit library, concrete products).
//!
//! Unlike `enumerate`'s `contributing_lhs_slots` (which operates on
//! `chematic::rxn::Reaction`'s plain `Molecule`s from `parse_reaction`),
//! every type here is built from `chematic::smarts::parse_smarts`, so a
//! slot's `QueryAtom::atom_map` is always available -- `hints` never
//! depends on `parse_reaction` for slot splitting or matching.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context;
use chematic::core::{AtomIdx, Element, Molecule};
use chematic::smarts::{
    self, AtomPrimitive, AtomQuery, BondPrimitive, BondQuery, MatchConfig, QueryMolecule,
};
use chematic::smiles::canonical_smiles;
use renkin::chem_env::{RetroRule, mol_from_smiles};
use rustc_hash::FxHashMap;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::hash_string_sequence;

mod features;
mod generate;
mod matching;
mod template;
mod types;

use features::*;
pub use generate::*;
pub(crate) use matching::*;
pub(crate) use template::*;
pub use types::*;

#[cfg(test)]
mod tests;
