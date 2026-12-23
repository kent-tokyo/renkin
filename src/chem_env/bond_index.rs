//! Bond-center template index.

use super::*;

/// Extract (elem1, elem2) bond-pair signatures from a SMIRKS reactant pattern.
///
/// Parses bracket atoms and the bond topology of the SMIRKS left-hand side to
/// determine which element-pair bonds the template can break.  Returns sorted,
/// deduplicated `(min_atomic_num, max_atomic_num)` pairs.
pub fn bond_pairs_from_smirks(smirks: &str) -> Vec<(u8, u8)> {
    let reactant = match smirks.split_once(">>") {
        Some((lhs, _)) => lhs,
        None => return vec![],
    };
    // Same element table used in required_elements_from_smirks.
    const ELEMENTS: &[(&str, u8)] = &[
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
        ("B", 5),
        ("C", 6),
        ("N", 7),
        ("O", 8),
        ("F", 9),
        ("P", 15),
        ("S", 16),
        ("I", 53),
    ];
    fn elem_at(bytes: &[u8], mut j: usize) -> Option<u8> {
        while j < bytes.len() && matches!(bytes[j], b'@' | b'+' | b'-' | b'#') {
            j += 1;
        }
        for (sym, an) in ELEMENTS {
            let end = j + sym.len();
            if end <= bytes.len() && bytes[j..end].eq_ignore_ascii_case(sym.as_bytes()) {
                return Some(*an);
            }
        }
        None
    }
    let bytes = reactant.as_bytes();
    let mut pairs: Vec<(u8, u8)> = Vec::new();
    let mut stack: Vec<Option<u8>> = Vec::new(); // branch context atom
    let mut prev: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => {
                if let Some(elem) = elem_at(bytes, i + 1) {
                    if let Some(p) = prev {
                        let pair = if p <= elem { (p, elem) } else { (elem, p) };
                        pairs.push(pair);
                    }
                    prev = Some(elem);
                }
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
            }
            b'(' => stack.push(prev),
            b')' => prev = stack.pop().flatten(),
            b'.' => {
                // Top-level component separator (never appears inside a
                // bracket atom -- those bytes are already skipped above).
                // Without this reset, the last atom of one disconnected
                // fragment and the first atom of the next would be
                // recorded as a bonded pair, which they are not --
                // `TemplateBondIndex`'s AND/subset retrieval treats every
                // returned pair as a hard requirement, so a spurious
                // cross-fragment pair here would wrongly exclude targets
                // that lack that nonexistent bond (a false negative).
                prev = None;
                stack.clear();
            }
            _ => {}
        }
        i += 1;
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

/// Bond-center template index (RetroKNN-inspired).
///
/// Indexes templates by the element-pair bonds their SMIRKS patterns can break.
/// At search time, only templates relevant to bonds present in the target molecule
/// are retrieved, avoiding unnecessary SMARTS matching for incompatible templates.
///
/// OR/union retrieval: a rule is retrieved if the target shares *any one*
/// element-pair bond with it. Phase B.1 (2026-08-12) tried an AND/subset
/// variant (require *every* pair present, not just one) to get more
/// exclusion power at 5,000+ templates -- it worked (94.8-99.3% ->
/// ~81% average retained) but not nearly enough to clear that program's
/// speed gate (1.14x -> 1.18x, needed >=1.5x), and wasn't independently
/// validated against this OR baseline at this feature's actual shipped
/// usage point (500-template default, route search via `--bond-index`).
/// Reverted rather than shipped as an unvalidated behavior change to an
/// already-production flag -- see `data/phase_b1_frontier/findings.md`
/// for the full negative-result writeup and cost attribution.
pub struct TemplateBondIndex {
    pub(super) index: FxHashMap<(u8, u8), Vec<usize>>,
    /// Graph-based rules (empty SMIRKS) — always included.
    pub(super) graph_indices: Vec<usize>,
    /// Rules with unparseable / empty bond pairs — included as fallback.
    pub(super) fallback_indices: Vec<usize>,
}

/// Result of a bond-index lookup, including the candidate counts needed to
/// measure the element-presence filter's exclusion power.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateBondRetrieval {
    /// Unique indexed rules collected before required-element filtering.
    pub candidates_before_element_filter: usize,
    /// Unique indexed rules remaining after required-element filtering.
    pub candidates_after_element_filter: usize,
    /// Rule indices returned after optional top-k trimming.
    pub indices: Vec<usize>,
}

impl TemplateBondIndex {
    pub fn build(rules: &[RetroRule]) -> Self {
        let mut index: FxHashMap<(u8, u8), Vec<usize>> = FxHashMap::default();
        let mut graph_indices = Vec::new();
        let mut fallback_indices = Vec::new();
        for (i, rule) in rules.iter().enumerate() {
            if rule.smirks.is_empty() {
                graph_indices.push(i);
                continue;
            }
            let pairs = bond_pairs_from_smirks(&rule.smirks);
            if pairs.is_empty() {
                fallback_indices.push(i);
            } else {
                for pair in pairs {
                    index.entry(pair).or_default().push(i);
                }
            }
        }
        Self {
            index,
            graph_indices,
            fallback_indices,
        }
    }

    /// Return indices (into the original `rules` slice) of templates relevant to `mol`.
    /// Includes graph-based rules and fallback rules unconditionally.
    /// If `top_k > 0`, the SMIRKS-matched candidates are trimmed to the top-K by weight.
    pub fn retrieve(&self, mol: &Molecule, top_k: usize, rules: &[RetroRule]) -> Vec<usize> {
        self.retrieve_with_diagnostics(mol, top_k, rules).indices
    }

    /// Retrieve rules and expose the pre/post element-filter counts for
    /// search diagnostics. The returned rule indices and ordering are exactly
    /// the same as [`Self::retrieve`].
    pub fn retrieve_with_diagnostics(
        &self,
        mol: &Molecule,
        top_k: usize,
        rules: &[RetroRule],
    ) -> TemplateBondRetrieval {
        let target_elements = mol.atoms().fold(0u64, |mask, (atom_idx, _)| {
            let atomic_number = mol.atom(atom_idx).element.atomic_number();
            if atomic_number < 64 {
                mask | (1u64 << atomic_number)
            } else {
                mask
            }
        });
        let is_eligible = |idx: usize| {
            rules
                .get(idx)
                .is_some_and(|rule| rule.required_elements & !target_elements == 0)
        };
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        let mut candidates: Vec<usize> = Vec::new();

        // Always include graph-based and fallback rules.
        for &idx in &self.graph_indices {
            if seen.insert(idx) {
                candidates.push(idx);
            }
        }
        for &idx in &self.fallback_indices {
            if seen.insert(idx) {
                candidates.push(idx);
            }
        }

        let fixed_before_filter = candidates.len();

        // Retrieve SMIRKS rules matching bonds present in the target.
        for (atom_idx, _) in mol.atoms() {
            let e1 = mol.atom(atom_idx).element.atomic_number();
            for (nb_idx, _bond_idx) in mol.neighbors(atom_idx) {
                // Only process each bond once (lower-index atom first).
                if nb_idx <= atom_idx {
                    continue;
                }
                let e2 = mol.atom(nb_idx).element.atomic_number();
                let pair = if e1 <= e2 { (e1, e2) } else { (e2, e1) };
                if let Some(indices) = self.index.get(&pair) {
                    for &idx in indices {
                        if seen.insert(idx) {
                            candidates.push(idx);
                        }
                    }
                }
            }
        }

        let candidates_before_element_filter = candidates.len();
        candidates.retain(|&idx| is_eligible(idx));
        let fixed = candidates
            .iter()
            .take(fixed_before_filter)
            .filter(|&&idx| is_eligible(idx))
            .count();
        let candidates_after_element_filter = candidates.len();

        if top_k > 0 && candidates.len() > top_k {
            // Sort SMIRKS portion by weight desc, keep top_k total.
            candidates[fixed..].sort_unstable_by(|&a, &b| {
                rules[b]
                    .weight
                    .partial_cmp(&rules[a].weight)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            candidates.truncate(fixed + top_k);
        }
        TemplateBondRetrieval {
            candidates_before_element_filter,
            candidates_after_element_filter,
            indices: candidates,
        }
    }
}
