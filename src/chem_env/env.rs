//! `ChemEnv`: stock lookup.

use super::*;

/// Building-block library.
///
/// Stock membership is an exact-identity check: every entry is standardized
/// (see `STANDARDIZE_OPTS` — explicit H removed, tautomers and charges left
/// as written, stereo preserved) and stored by canonical SMILES. A query
/// molecule is a stock hit iff its canonicalized-and-standardized form
/// exactly matches an entry — never a subgraph/substructure match. This
/// project previously used a VF2 subgraph-isomorphism fallback here; it was
/// removed because full-coverage subgraph matches do not imply molecular
/// identity, which produced false-positive stock hits (see the
/// `stock membership must not use subgraph matching` tests below).
pub struct ChemEnv {
    /// Standardized canonical SMILES of every BB — the sole identity lookup.
    pub(super) canon_set: FxHashSet<String>,
    pub(super) bb_count: usize,
    /// Opt-in SynPlanner `min_mol_size` parity; see
    /// [`ChemEnv::with_small_molecule_terminal`]. Never affects stock
    /// membership (`is_building_block*`).
    pub(super) small_molecule_terminal: Option<usize>,
}

impl ChemEnv {
    /// Load a stock from a `.smi` text file or a compiled `.rstock` snapshot.
    ///
    /// Issue #86: a realistic vendor catalog is hundreds of megabytes of
    /// `.smi` (AiZynthFinder's default public ZINC stock is 17,422,831
    /// compounds), so the text form is no longer read into memory. The `.smi`
    /// path streams line by line under
    /// [`crate::io_limits::MAX_STOCK_FILE_BYTES`], leaving the identity hash
    /// set as the only structure that grows with the catalog, instead of
    /// paying for the file bytes plus a UTF-8 copy of them on top of it.
    pub fn load(path: &str) -> Result<Self> {
        let compiled_extension = std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rstock"));
        if compiled_extension || crate::compiled_stock::file_starts_with_magic(path)? {
            let bytes = crate::io_limits::read_bounded_bytes_path_with_limit(
                path,
                "compiled building blocks",
                crate::io_limits::MAX_COMPILED_STOCK_BYTES,
            )
            .with_context(|| format!("Failed to read building blocks from {path}"))?;
            let decoded = crate::compiled_stock::decode_compiled_stock(&bytes)
                .with_context(|| format!("Failed to load compiled building blocks from {path}"))?;
            // Release the file buffer before allocating the hash table. The
            // decoded strings own their bytes, so retaining the original
            // artifact here would only inflate peak RSS for million-row stocks.
            drop(bytes);
            return Ok(Self::from_canonical_smiles(decoded.canonical_smiles));
        }
        let reader = crate::io_limits::open_bounded_reader_with_limit(
            path,
            "building blocks",
            crate::io_limits::MAX_STOCK_FILE_BYTES,
        )
        .with_context(|| format!("Failed to read building blocks from {path}"))?;
        Self::from_smi_reader(reader, path)
    }

    /// Streaming half of [`ChemEnv::load`]'s `.smi` path. Each line is read
    /// under the shared line cap and dropped once its identity is interned,
    /// so peak memory tracks the stock's unique identities, not the file.
    /// Row-level behaviour is unchanged: blank and `#` lines are skipped, the
    /// first whitespace-separated token is the SMILES, and an unparseable row
    /// is skipped (`stock_import` is the path that accounts for rejections).
    pub(super) fn from_smi_reader(mut reader: impl std::io::BufRead, path: &str) -> Result<Self> {
        let mut canon_set: FxHashSet<String> = FxHashSet::default();
        let mut bb_count = 0usize;
        while let Some(line) =
            crate::io_limits::read_bounded_line(&mut reader, "building blocks line")
                .with_context(|| format!("building blocks {path} could not be read"))?
        {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some(smiles) = line.split_whitespace().next() else {
                continue;
            };
            let Ok(canon) = canonical_stock_identity_from_smiles(smiles) else {
                continue;
            };
            if canon_set.insert(canon) {
                bb_count += 1;
            }
        }
        Ok(Self {
            canon_set,
            bb_count,
            small_molecule_terminal: None,
        })
    }

    pub fn in_memory(smiles_list: &[&str]) -> Self {
        Self::from_smiles_iter(smiles_list.iter().map(|s| s.to_string()))
    }

    pub(super) fn from_smiles_iter(iter: impl Iterator<Item = String>) -> Self {
        let mut canon_set: FxHashSet<String> = FxHashSet::default();
        let mut bb_count = 0usize;

        for smiles in iter {
            let Ok(canon) = canonical_stock_identity_from_smiles(&smiles) else {
                continue;
            };
            if !canon_set.insert(canon) {
                continue; // duplicate
            }
            bb_count += 1;
        }

        Self {
            canon_set,
            bb_count,
            small_molecule_terminal: None,
        }
    }

    /// Build directly from identities already validated by the compiled-stock
    /// decoder. This is deliberately not public: arbitrary caller-provided
    /// strings must still pass through `from_smiles_iter` and the chemistry
    /// normalization policy.
    pub(super) fn from_canonical_smiles(entries: Vec<String>) -> Self {
        let bb_count = entries.len();
        let canon_set = entries.into_iter().collect();
        Self {
            canon_set,
            bb_count,
            small_molecule_terminal: None,
        }
    }

    /// Add every identity of `other` to this library (set union). The
    /// small-molecule-terminal setting of `self` is kept.
    pub fn merge(&mut self, other: ChemEnv) {
        for canon in other.canon_set {
            if self.canon_set.insert(canon) {
                self.bb_count += 1;
            }
        }
    }

    /// Number of building blocks in the library.
    pub fn bb_count(&self) -> usize {
        self.bb_count
    }

    /// Fast O(1) BB check for an already-canonical, already-standardized
    /// SMILES string. Skips molecule parsing/standardization/re-canonicalization.
    /// Use this only when the input is guaranteed to already be in that exact
    /// form (e.g. `FEntry.smiles` in search, which is produced by
    /// `split_fragments`'s `standardize` + `canonical_smiles` pipeline).
    pub fn is_building_block_smiles(&self, canonical_smi: &str) -> bool {
        self.canon_set.contains(canonical_smi)
    }

    /// SynPlanner `min_mol_size`/`exclude_small` parity (opt-in): during
    /// search, any molecule with at most `max_heavy_atoms` heavy (non-H)
    /// atoms is treated as a route terminal even if it is **not** in stock.
    /// Stock membership itself (`is_building_block*`, audits, stock
    /// reports) is unchanged -- only [`Self::is_search_terminal`]/
    /// [`Self::is_search_terminal_smiles`] consult this, so callers can
    /// always tell a size terminal apart from a purchasable building block.
    pub fn with_small_molecule_terminal(mut self, max_heavy_atoms: usize) -> Self {
        self.small_molecule_terminal = Some(max_heavy_atoms);
        self
    }

    /// The configured small-molecule terminal threshold, if any.
    pub fn small_molecule_terminal(&self) -> Option<usize> {
        self.small_molecule_terminal
    }

    /// `true` iff a small-molecule threshold is configured and `smiles`
    /// parses to at most that many heavy atoms. Unparseable input is never
    /// a terminal.
    pub fn is_small_molecule_terminal_smiles(&self, smiles: &str) -> bool {
        let Some(limit) = self.small_molecule_terminal else {
            return false;
        };
        parse(smiles).is_ok_and(|mol| heavy_atom_count(&mol) <= limit)
    }

    /// Search-time terminal check: stock membership, or (opt-in) a small
    /// molecule. For an already-canonical, already-standardized SMILES.
    pub fn is_search_terminal_smiles(&self, canonical_smi: &str) -> bool {
        self.is_building_block_smiles(canonical_smi)
            || self.is_small_molecule_terminal_smiles(canonical_smi)
    }

    /// Search-time terminal check for a parsed molecule; see
    /// [`Self::is_search_terminal_smiles`].
    pub fn is_search_terminal(&self, mol: &Molecule) -> bool {
        self.is_building_block(mol)
            || self
                .small_molecule_terminal
                .is_some_and(|limit| heavy_atom_count(mol) <= limit)
    }

    /// Check if `mol` is in the building-block library.
    ///
    /// Exact-identity check only: standardizes `mol` with the same policy
    /// used to build `canon_set`, then does an O(1) canonical-SMILES lookup.
    /// No subgraph/substructure matching — a partial match is not membership.
    pub fn is_building_block(&self, mol: &Molecule) -> bool {
        self.canon_set.contains(&canonical_stock_identity(mol))
    }

    /// Content hash over every canonical BB SMILES (sorted before hashing,
    /// so it is order-independent) -- distinct from a caller-supplied
    /// `stock_identity` label: a manifest that only records a label can't
    /// tell a real stock swap apart from a re-labeled identical stock, or a
    /// silently-truncated one under the same label. This hashes what's
    /// actually IN the stock.
    pub fn content_sha256(&self) -> String {
        crate::compiled_stock::semantic_content_sha256(self.canon_set.iter().map(String::as_str))
    }
}
