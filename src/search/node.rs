//! Frontier nodes and per-search caches.

use super::*;

/// Cached expansion for one (target_smiles, rule) combination.
#[derive(Debug)]
pub(super) struct RetroEntry {
    pub(super) rule_name: String,
    pub(super) template_id: String,
    pub(super) step_cost: f64,
    pub(super) precursor_smiles: Vec<Arc<str>>,
}

pub(super) type RetroCache = FxHashMap<String, Arc<Vec<RetroEntry>>>;

pub(super) fn extract_building_blocks(steps: &[ReactionStep]) -> Vec<String> {
    let targets: std::collections::HashSet<&str> =
        steps.iter().map(|s| s.target.as_str()).collect();
    let mut bbs: Vec<String> = steps
        .iter()
        .flat_map(|s| s.precursors.iter())
        .filter(|p| !targets.contains(p.as_str()))
        .cloned()
        .collect();
    bbs.sort_unstable();
    bbs.dedup();
    bbs
}

#[derive(Clone)]
pub(super) struct FEntry {
    pub(super) smiles: Arc<str>,
    pub(super) mol: Arc<Molecule>,
}

impl std::fmt::Debug for FEntry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FEntry")
            .field("smiles", &self.smiles)
            .finish_non_exhaustive()
    }
}

/// Persistent linked-list node for synthesis path sharing.
/// Children share the parent's prefix via Arc::clone (pointer copy only).
#[derive(Debug, Clone)]
pub(super) struct PathNode {
    pub(super) target: String,
    pub(super) expansions: Arc<Vec<RetroEntry>>,
    pub(super) entry_index: usize,
    pub(super) prev: Option<Arc<PathNode>>,
}

pub(super) fn collect_path(mut cur: Option<&Arc<PathNode>>) -> Vec<ReactionStep> {
    let mut steps = Vec::new();
    while let Some(node) = cur {
        let entry = node
            .expansions
            .get(node.entry_index)
            .expect("PathNode entry index must refer to its retained expansion set");
        steps.push(ReactionStep {
            rule: entry.rule_name.clone(),
            template_id: entry.template_id.clone(),
            target: node.target.clone(),
            precursors: entry
                .precursor_smiles
                .iter()
                .map(|precursor| precursor.to_string())
                .collect(),
            conditions: conditions_for_rule(&entry.rule_name),
            atom_economy: None,
            atom_economy_raw_percent: None,
            atom_economy_status: AtomEconomyStatus::NotEvaluable,
            step_confidence: 0.0,
            reaction_family: reaction_family_for_rule(&entry.rule_name).map(str::to_string),
            procedure_hint: procedure_hint_for_rule(&entry.rule_name).map(str::to_string),
            metadata_source: (!is_extracted_template(&entry.rule_name))
                .then_some(MetadataSource::HandcraftedDefault),
            metadata_scope: (!is_extracted_template(&entry.rule_name))
                .then_some(EvidenceScope::ReactionFamily),
            evidence: None,
        });
        cur = node.prev.as_ref();
    }
    steps.reverse();
    steps
}

#[derive(Debug, Clone)]
pub(super) struct Node {
    pub(super) frontier: SmallVec<[FEntry; 6]>,
    pub(super) path: Option<Arc<PathNode>>,
    pub(super) depth: u32,
    pub(super) g: f64,
    pub(super) h: f64,
    /// Index into `crowd_out.candidate_trace`, set only when
    /// `SearchConfig::candidate_trace_cap` is `Some` and the cap hasn't been
    /// reached yet. `None` (the default) costs nothing beyond this field's
    /// own size -- see [`CandidateTraceRecord`].
    pub(super) trace_id: Option<u64>,
    /// The `template_id` of the rule that produced this node's own step,
    /// i.e. the last edge on `path` -- `None` for the root (no step) or any
    /// other node with no well-defined rule identity of its own (see
    /// `docs/design/diversity-reserved-beam-v0.md` §3: such nodes are never
    /// eligible for family-diversity beam-slot reservation, only for the
    /// pure-score portion). Populated once at push time from the same
    /// `entry.template_id` `CandidateTraceRecord` already reads, at no
    /// extra per-node cost. Read by `select_beam_survivors`, called from
    /// `beam_prune` whenever `SearchConfig::beam_diversity_policy != Off`.
    pub(super) family_key: Option<String>,
}

impl Node {
    pub(super) fn f(&self) -> f64 {
        self.g + self.h
    }
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.f().to_bits() == other.f().to_bits()
    }
}

impl Eq for Node {}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Min-heap by f = g + h (best = lowest cost first).
        other.f().total_cmp(&self.f())
    }
}

/// Build a bitmask of atomic numbers present in a canonical SMILES string.
/// Conservative: may over-report (false positives) but never under-reports (no false negatives).
/// Used to skip rules whose required elements are absent from the target molecule.
pub(crate) fn elem_mask_from_smiles(smiles: &str) -> u64 {
    const TWO_CHAR: &[(&str, u64)] = &[
        ("Cl", 17),
        ("Br", 35),
        ("Si", 14),
        ("Se", 34),
        ("Te", 52),
        ("Sn", 50),
        ("Zn", 30),
        ("Pd", 46),
        ("Cu", 29),
        ("Fe", 26),
    ];
    const ONE_CHAR: &[(char, u64)] = &[
        ('B', 5),
        ('C', 6),
        ('N', 7),
        ('O', 8),
        ('F', 9),
        ('P', 15),
        ('S', 16),
        ('I', 53),
    ];
    let mut mask: u64 = 0;
    for (sym, an) in TWO_CHAR {
        if smiles.contains(*sym) {
            mask |= 1u64 << an;
        }
    }
    for (ch, an) in ONE_CHAR {
        let lo = ch.to_ascii_lowercase();
        if smiles.chars().any(|c| c == *ch || c == lo) {
            mask |= 1u64 << an;
        }
    }
    mask
}

/// Build an element-presence mask and exact per-element counts directly from
/// an already parsed molecule. Search expansions retain the molecule alongside
/// its canonical SMILES, so callers in that hot path should not reparse or
/// rescan the string to prefilter templates.
pub(crate) struct MoleculeInventory {
    pub(crate) element_mask: u64,
    pub(crate) element_counts: [u16; 64],
    pub(crate) aromatic_element_counts: [u16; 64],
    pub(crate) aliphatic_element_counts: [u16; 64],
    pub(crate) bond_counts: SmallVec<[(u16, u16); 24]>,
    pub(crate) typed_bond_counts: SmallVec<[(u16, u16); 24]>,
    pub(crate) atom_count: usize,
    pub(crate) bond_count: usize,
}

pub(crate) fn element_inventory_from_molecule(mol: &Molecule) -> MoleculeInventory {
    let mut counts = [0u16; 64];
    let mut aromatic_counts = [0u16; 64];
    let mut aliphatic_counts = [0u16; 64];
    let mask = mol.atoms().fold(0u64, |mask, (atom_idx, _)| {
        let atom = mol.atom(atom_idx);
        let atomic_number = atom.element.atomic_number() as usize;
        if atomic_number < counts.len() {
            counts[atomic_number] = counts[atomic_number].saturating_add(1);
            let class_counts = if atom.aromatic {
                &mut aromatic_counts
            } else {
                &mut aliphatic_counts
            };
            class_counts[atomic_number] = class_counts[atomic_number].saturating_add(1);
            mask | (1u64 << atomic_number)
        } else {
            mask
        }
    });
    // Typical drug-like targets have only a few dozen distinct bond
    // signatures. Collect keys inline, then sort/run-length encode them;
    // this avoids constructing and hashing two maps for every expanded
    // molecule while producing the same sorted lookup representation.
    let mut bond_keys: SmallVec<[u16; 64]> = SmallVec::new();
    let mut typed_bond_keys: SmallVec<[u16; 64]> = SmallVec::new();
    for (_, bond) in mol.bonds() {
        let a = mol.atom(bond.atom1).element.atomic_number();
        let b = mol.atom(bond.atom2).element.atomic_number();
        if a < 64 && b < 64 {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let key = ((lo as u16) << 6) | hi as u16;
            bond_keys.push(key);
            if let Some(key) = crate::chem_env::typed_bond_count_key(a, b, bond.order) {
                typed_bond_keys.push(key);
            }
        }
    }
    fn count_sorted(mut keys: SmallVec<[u16; 64]>) -> SmallVec<[(u16, u16); 24]> {
        keys.sort_unstable();
        let mut counts: SmallVec<[(u16, u16); 24]> = SmallVec::new();
        for key in keys {
            if let Some((last_key, count)) = counts.last_mut()
                && *last_key == key
            {
                *count = count.saturating_add(1);
            } else {
                counts.push((key, 1));
            }
        }
        counts
    }
    let bond_counts = count_sorted(bond_keys);
    let typed_bond_counts = count_sorted(typed_bond_keys);
    MoleculeInventory {
        element_mask: mask,
        element_counts: counts,
        aromatic_element_counts: aromatic_counts,
        aliphatic_element_counts: aliphatic_counts,
        bond_counts,
        typed_bond_counts,
        atom_count: mol.atom_count(),
        bond_count: mol.bonds().count(),
    }
}

/// Exact, multiplicity-preserving identity for an unordered search frontier.
///
/// A 64-bit fingerprint is useful for a cache lookup, but it cannot be the
/// identity of an explored chemical state: a collision would silently drop a
/// distinct route. `Arc<str>` clones keep common small frontiers cheap while
/// `FxHashMap` still hashes this key and confirms equality before deduping.
pub(super) type FrontierKey = SmallVec<[Arc<str>; 6]>;

pub(super) fn frontier_key(frontier: &[FEntry]) -> FrontierKey {
    let mut keys: FrontierKey = frontier
        .iter()
        .map(|entry| Arc::clone(&entry.smiles))
        .collect();
    keys.sort_unstable_by(|left, right| left.as_ref().cmp(right.as_ref()));
    keys
}

/// Keeps only arrivals that improve a frontier's known path cost.
///
/// Model-backed priors and value estimators are public extension points and
/// need not be A*-consistent. A boolean closed set would discard a lower-cost
/// later arrival. Tracking the best `g` reopens that state while stale heap
/// entries remain cheap to skip. The shared search boundary validates costs
/// before this helper is reached.
pub(super) fn should_expand_frontier(
    frontier: &[FEntry],
    g: f64,
    best_g_by_frontier: &mut FxHashMap<FrontierKey, f64>,
) -> bool {
    let key = frontier_key(frontier);
    if best_g_by_frontier
        .get(&key)
        .is_some_and(|known_g| *known_g <= g)
    {
        return false;
    }
    best_g_by_frontier.insert(key, g);
    true
}

/// Stock-membership lookup memoized for one search run.
///
/// Every generated frontier entry is already standardized and canonicalized
/// with the stock-identity policy. The one externally supplied root entry is
/// inserted into `cache` from its parsed molecule before search starts. Both
/// positive and negative lookups are memoized, so repeated frontier visits do
/// not even repeat the stock-set hash lookup on the hot path.
pub(super) fn is_bb_cached(
    smiles: &str,
    env: &ChemEnv,
    cache: &mut FxHashMap<String, bool>,
    diagnostics: &mut StockLookupDiagnostics,
) -> bool {
    if let Some(&cached) = cache.get(smiles) {
        diagnostics.cache_hits += 1;
        return cached;
    }
    // Stock membership, or an opt-in small-molecule terminal
    // (`ChemEnv::with_small_molecule_terminal`); identical to the stock
    // lookup when no threshold is configured.
    let matched = env.is_search_terminal_smiles(smiles);
    cache.insert(smiles.to_owned(), matched);
    diagnostics.cache_misses += 1;
    if matched {
        diagnostics.positive_results += 1;
    } else {
        diagnostics.negative_results += 1;
    }
    matched
}
