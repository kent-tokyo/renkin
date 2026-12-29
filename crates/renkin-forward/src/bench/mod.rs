//! Deterministic forward-prediction benchmark harness.
//!
//! This module is "PR A" (Phase 0 + Phase 1) of
//! [issue #61](https://github.com/kent-tokyo/renkin/issues/61): a frozen
//! benchmark protocol plus the harness that measures it, including a
//! fail-closed train-extracted template provenance contract. It intentionally
//! does NOT attempt Phase 2 (proposal-coverage improvements), Phase 3 (a
//! forward-specific reranker), or Phase 5 (a generative-model decision) --
//! see `docs/guides/forward-benchmark.md` for the full frozen protocol,
//! including every judgment call made here and why.
//!
//! Two identifiers matter and are never conflated (mirroring
//! `scripts/train_reranker.py`'s `target_id`/`group_id` distinction on the
//! retrosynthesis side):
//!
//! - **reaction identity** (this module's dedup key): the full
//!   (canonical reactants, canonical accepted-product multisets) pair. Two
//!   corpus lines that agree on both are the same record and are merged.
//! - **group key** (the leakage-safe split key): the canonical reactant
//!   multiset alone, or an explicit corpus-supplied `group_key` (preferred
//!   when the corpus carries real patent-family/chronological metadata).
//!   Two reactions sharing reactants but reporting *different* accepted
//!   products (a genuinely ambiguous/multi-outcome literature reaction)
//!   still land in the SAME split -- letting them fall into different
//!   splits would leak the reactants' identity across train/val/test.
//!
//! Splitting itself is `SHA-256(group_key) mod 100`, bucketed at the SAME
//! cutoffs as `scripts/train_reranker.py`'s `TRAIN_MAX_BUCKET`/
//! `VAL_MAX_BUCKET` (70/85) -- the same algorithm, reimplemented here because
//! Rust and Python cannot share a constant across the language boundary. If
//! either changes, change both, and update both docs.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use anyhow::{Result, bail};
use chematic::smiles::canonical_smiles;
use renkin::chem_env::{RetroRule, default_rules, mol_from_smiles};
use renkin::io_limits::read_bounded_text_file;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    ForwardPredictConfig, PreparedForwardRules, hash_string_sequence, load_templates_strict,
    predict_products_prepared, sha256_hex_of_file,
};

/// Schema version of one corpus input line. Bump whenever a field is added,
/// removed, or its meaning changes.
pub const FORWARD_BENCH_CORPUS_SCHEMA_VERSION: u32 = 1;
/// Schema version of [`BenchRow`]/[`BenchReport`]. Bumped to 2:
/// `stereochemistry_ignored_hit: bool` became
/// `stereochemistry_ignored_outcome: StereoIgnoredOutcome` (an explicit
/// `Unsupported` state replaces a silent bool-`false` for the case where
/// the comparison couldn't be computed at all -- see that type's docs).
pub const FORWARD_BENCH_REPORT_SCHEMA_VERSION: u32 = 2;
/// Schema version of the compact benchmark contract manifest emitted beside
/// a report. This is intentionally separate from the larger report schema.
pub const FORWARD_BENCH_MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Schema version of [`TrainExtractedTemplateManifest`]. This manifest is a
/// fail-closed input contract, separate from the benchmark output manifest.
pub const TRAIN_EXTRACTED_TEMPLATE_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Deterministic split-bucket cutoffs: buckets `[0, TRAIN_MAX_BUCKET)` ->
/// train, `[TRAIN_MAX_BUCKET, VAL_MAX_BUCKET)` -> val, the rest -> test.
/// SAME values as `scripts/train_reranker.py`'s `TRAIN_MAX_BUCKET`/
/// `VAL_MAX_BUCKET` (retrosynthesis reranker, PR #59) -- kept numerically
/// identical for cross-benchmark consistency, not because the two harnesses
/// share any code.
pub const TRAIN_MAX_BUCKET: u32 = 70;
pub const VAL_MAX_BUCKET: u32 = 85;

/// Version of the split ALGORITHM itself (bucket cutoffs + hash scheme
/// above), not of the schema. Bump only if `split_bucket`/`split_for_group`
/// or the cutoffs change -- `--template-manifest` asserts that a
/// `TemplateSource::TrainExtracted` bundle was built against a compatible
/// split protocol.
pub const SPLIT_PROTOCOL_VERSION: u32 = 1;

/// Cap on detailed [`CorpusLoadWarning`] entries retained, so a badly
/// malformed corpus file can't inflate the report unboundedly.
/// `CorpusLoadStats`'s counters always report the true totals regardless
/// (see [`load_partners_strict`](crate::load_partners_strict) for the same
/// bounded-diagnostics convention used elsewhere in this crate).
const MAX_CORPUS_LOAD_WARNINGS: usize = 50;

mod corpus;
mod hashing;
mod metrics;
mod report;
mod row;
mod run;
mod status;
mod template_source;

pub use corpus::*;
use hashing::*;
pub use metrics::*;
pub use report::*;
pub use row::*;
pub use run::*;
pub use status::*;
pub use template_source::*;

#[cfg(test)]
mod tests;
