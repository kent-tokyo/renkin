#![forbid(unsafe_code)]

pub mod hints;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use anyhow::{Context, Result, bail};
use chematic::core::Element;
use chematic::smiles::canonical_smiles;
use renkin::chem_env::{Molecule, RetroRule, aromaticity_integrity_violation, mol_from_smiles};
use renkin::search::Route;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub mod bench;

/// Schema version of [`ForwardPredictionReport`]. Bump whenever a field is
/// added, removed, or its meaning changes, so downstream JSON consumers can
/// detect incompatible changes instead of silently misreading a report.
pub const FORWARD_REPORT_SCHEMA_VERSION: u32 = 1;

// Test-only instrumentation: counts `predict_products_detailed` calls, so
// tests can assert that callers with a single-execution contract
// (`validate_route`, the CLI) never make a redundant second pass over the
// (potentially large) rule set for the same step. Thread-local, not a
// process-wide static: `cargo test` runs tests concurrently on separate
// threads, and a shared counter would be polluted by unrelated tests
// calling `predict_products_detailed` at the same time.
#[cfg(test)]
thread_local! {
    static PREDICT_DETAILED_CALL_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

mod enumerate;
mod hashing;
mod outcome;
mod partners;
mod predict;
mod templates;
mod types;
mod validate;

pub use enumerate::*;
pub use hashing::*;
pub(crate) use outcome::*;
pub use partners::*;
pub use predict::*;
pub use templates::*;
pub use types::*;
pub use validate::*;

#[cfg(test)]
mod tests;
