//! Identity of the default starting-material stock.
//!
//! The default stock is resolved at run time, not at build time:
//!
//! * native surfaces (CLI, Python, MCP) read `data/building_blocks.smi`
//!   relative to the **current working directory** and, when that file is
//!   absent, fall back to the compiled-in [`crate::DEFAULT_BUILDING_BLOCKS`];
//! * the WASM module has no filesystem and always uses the compiled-in set.
//!
//! The two sets differ (the file is the larger, curated one), so which one a
//! run used decides which targets can be solved. This module makes that
//! visible: it reports the active source, the unique-compound count, and the
//! order-independent content hash of each candidate. It never changes which
//! stock is selected.

use crate::DEFAULT_BUILDING_BLOCKS;
use crate::chem_env::ChemEnv;
use serde_json::{Value, json};

/// Path (relative to the working directory) of the repository stock file.
pub const DEFAULT_STOCK_FILE: &str = "data/building_blocks.smi";

/// Which source the default stock was resolved from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultStockSource {
    /// `data/building_blocks.smi` found and loaded from the working directory.
    File,
    /// The compiled-in [`DEFAULT_BUILDING_BLOCKS`] set.
    CompiledIn,
}

impl DefaultStockSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "file:data/building_blocks.smi",
            Self::CompiledIn => "compiled-in",
        }
    }
}

/// Resolve the default stock exactly as every native surface does: the
/// working-directory file when it loads, otherwise the compiled-in set.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_default() -> (ChemEnv, DefaultStockSource) {
    match ChemEnv::load(DEFAULT_STOCK_FILE) {
        Ok(env) => (env, DefaultStockSource::File),
        Err(_) => (compiled_in_env(), DefaultStockSource::CompiledIn),
    }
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
/// source plus the identity of every candidate this process could resolve.
/// `file` is `null` when the working directory has no readable stock file.
pub fn describe_default() -> Value {
    let (active_env, source) = load_default();
    let file = match source {
        DefaultStockSource::File => Some(env_identity(&active_env)),
        DefaultStockSource::CompiledIn => None,
    };
    let compiled_in = match source {
        DefaultStockSource::CompiledIn => env_identity(&active_env),
        DefaultStockSource::File => env_identity(&compiled_in_env()),
    };
    let mut value = json!({
        "active_source": source.label(),
        "active": env_identity(&active_env),
        "compiled_in": compiled_in,
        "file": file,
        "file_path": DEFAULT_STOCK_FILE,
        "resolution": "working-directory file when readable, else compiled-in; WASM is always compiled-in",
    });
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "compiled_in_raw_entries".into(),
            DEFAULT_BUILDING_BLOCKS.len().into(),
        );
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_in_identity_is_stable_and_smaller_than_the_repo_file() {
        let compiled = compiled_in_env();
        // Documented in README/docs: 152 unique compounds compiled in.
        assert_eq!(compiled.bb_count(), 152);
        let file = ChemEnv::load(DEFAULT_STOCK_FILE).expect("repo stock file");
        assert_eq!(file.bb_count(), 402);
        assert_ne!(compiled.content_sha256(), file.content_sha256());
    }

    #[test]
    fn describe_default_reports_active_source_and_both_candidates() {
        let described = describe_default();
        // cargo test runs from the crate root, where the file exists.
        assert_eq!(described["active_source"], "file:data/building_blocks.smi");
        assert_eq!(described["active"]["compound_count"], 402);
        assert_eq!(described["compiled_in"]["compound_count"], 152);
        assert_eq!(described["file"]["compound_count"], 402);
        assert_eq!(described["active"], described["file"]);
    }
}
