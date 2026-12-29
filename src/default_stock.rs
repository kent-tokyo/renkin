//! Identity of the default starting-material stock.
//!
//! The default stock is resolved at run time, not at build time:
//!
//! * native surfaces use the curated `data/building_blocks.smi`, embedded in
//!   the binary at build time, so the default no longer depends on the
//!   working directory;
//! * the WASM module keeps the smaller compiled-in
//!   [`crate::DEFAULT_BUILDING_BLOCKS`] (size budget, no filesystem).
//!
//! The two sets differ, so which one a run used decides which targets can be
//! solved. This module reports the active source, the unique-compound count,
//! and the order-independent content hash of each candidate.

use crate::DEFAULT_BUILDING_BLOCKS;
use crate::chem_env::ChemEnv;
use serde_json::{Value, json};

/// Path (relative to the working directory) of the repository stock file.
pub const DEFAULT_STOCK_FILE: &str = "data/building_blocks.smi";

/// Which source the default stock was resolved from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultStockSource {
    /// `data/building_blocks.smi` embedded in the binary at build time.
    Embedded,
    /// The compiled-in [`DEFAULT_BUILDING_BLOCKS`] set.
    CompiledIn,
}

impl DefaultStockSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Embedded => "embedded:data/building_blocks.smi",
            Self::CompiledIn => "compiled-in",
        }
    }
}

/// The repository stock file, embedded at build time.
#[cfg(not(target_arch = "wasm32"))]
const EMBEDDED_STOCK: &str = include_str!("../data/building_blocks.smi");

/// Native default: the embedded repository stock, independent of the
/// working directory.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_default() -> (ChemEnv, DefaultStockSource) {
    let smiles: Vec<&str> = EMBEDDED_STOCK
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    (ChemEnv::in_memory(&smiles), DefaultStockSource::Embedded)
}

/// WASM has no filesystem: the compiled-in set is the default.
#[cfg(target_arch = "wasm32")]
pub fn load_default() -> (ChemEnv, DefaultStockSource) {
    (compiled_in_env(), DefaultStockSource::CompiledIn)
}

pub fn compiled_in_env() -> ChemEnv {
    ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS)
}

/// `{compound_count, content_sha256}` of a loaded stock. The count is the
/// number of unique stock identities; the hash is order-independent.
pub fn env_identity(env: &ChemEnv) -> Value {
    json!({
        "compound_count": env.bb_count(),
        "content_sha256": env.content_sha256(),
    })
}

/// Describe the default stock for capability/diagnostic output: the active
/// source plus the identity of each candidate. `working_directory_file` is
/// informational only (it is never used as the default) and is `null` when
/// the working directory has no readable stock file.
pub fn describe_default() -> Value {
    let (active_env, source) = load_default();
    let compiled_in = match source {
        DefaultStockSource::CompiledIn => env_identity(&active_env),
        DefaultStockSource::Embedded => env_identity(&compiled_in_env()),
    };
    #[cfg(not(target_arch = "wasm32"))]
    let working_directory_file = ChemEnv::load(DEFAULT_STOCK_FILE)
        .ok()
        .map(|env| env_identity(&env));
    #[cfg(target_arch = "wasm32")]
    let working_directory_file: Option<Value> = None;
    json!({
        "active_source": source.label(),
        "active": env_identity(&active_env),
        "compiled_in": compiled_in,
        "compiled_in_raw_entries": DEFAULT_BUILDING_BLOCKS.len(),
        "working_directory_file": working_directory_file,
        "resolution": "native: embedded data/building_blocks.smi; WASM: compiled-in set",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_in_identity_is_stable_and_smaller_than_the_repo_file() {
        let compiled = compiled_in_env();
        // Documented in README/docs: 152 unique compounds compiled in.
        assert_eq!(compiled.bb_count(), 152);
        let (embedded, source) = load_default();
        assert_eq!(source, DefaultStockSource::Embedded);
        assert_eq!(embedded.bb_count(), 402);
        assert_ne!(compiled.content_sha256(), embedded.content_sha256());
        // The embedded copy is the repository file, byte for byte in effect.
        let file = ChemEnv::load(DEFAULT_STOCK_FILE).expect("repo stock file");
        assert_eq!(embedded.content_sha256(), file.content_sha256());
    }

    #[test]
    fn describe_default_reports_active_source_and_candidates() {
        let described = describe_default();
        // cargo test runs from the crate root, where the file exists.
        assert_eq!(
            described["active_source"],
            "embedded:data/building_blocks.smi"
        );
        assert_eq!(described["active"]["compound_count"], 402);
        assert_eq!(described["compiled_in"]["compound_count"], 152);
        assert_eq!(described["working_directory_file"], described["active"]);
    }
}
