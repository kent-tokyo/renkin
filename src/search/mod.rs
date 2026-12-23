use crate::chem_env::{
    ChemEnv, Molecule, RetroRule, TemplateBondIndex, canonical_stock_identity_from_smiles,
    mol_from_smiles, to_canonical,
};
use crate::evidence::{EvidenceScope, MetadataSource, StepEvidence, TemplateMetadataEntry};
use crate::retro_generator::{RetroGenerationContext, RetroGenerator};
use crate::score::{sa_score, step_cost_iter, template_bonus};
use crate::spectator_bond::SpectatorBondPolicy;
use crate::synthesizability::{ElementAccountingStatus, compute_element_accounting};
use anyhow::{Context, Result, bail};
use chematic::chem::{molecular_weight, standardize};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use smallvec::{SmallVec, smallvec};
use std::collections::BinaryHeap;
use std::sync::{Arc, OnceLock};

mod config;
mod control;
mod engine;
mod estimators;
mod frontier;
mod integrity;
mod metadata;
mod node;
mod proposals;
mod retry;
mod route;
mod run;
mod stats;

pub use config::*;
pub use control::*;
pub use engine::*;
pub use estimators::*;
pub use frontier::*;
pub use integrity::*;
pub use metadata::*;
pub(crate) use node::*;
use proposals::*;
pub use retry::*;
pub use route::*;
pub use run::*;
pub use stats::*;

#[cfg(test)]
mod tests;

/// Cooperative cancellation foundation (v0.24 coverage-mode Phase 41.18A):
/// [`SearchControl`]/[`SearchTermination`]/[`SearchRunResult`]/
/// [`find_routes_with_control`]. Additive-only -- these tests exist
/// specifically to pin down that nothing about [`find_routes`]'s existing
/// contract moved.
#[cfg(test)]
mod cooperative_cancellation_tests;

/// RENKIN Bridge PR1: completed-route structural-integrity gate
/// (`RouteIntegrityDefect`/`RouteIntegrityDiagnostics`/
/// `route_integrity_defects`) -- the acceptance-boundary check wired into
/// `find_routes_with_control`'s frontier loop.
#[cfg(test)]
mod route_integrity_tests;
