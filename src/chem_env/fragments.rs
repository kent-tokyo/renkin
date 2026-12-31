//! Precursor fragments and their integrity checks.

use super::*;

/// A standardized precursor molecule with its canonical SMILES.
pub struct PrecursorMol {
    pub smiles: String,
    pub mol: Molecule,
}

/// Split a (possibly disconnected) molecule into standardized PrecursorMol fragments.
/// Filters out chemically invalid fragments (aromatic atoms outside any ring) that
/// arise from chematic's SMIRKS BFS leaking substituents across product templates.
pub(crate) fn split_fragments(mol: &Molecule) -> Vec<PrecursorMol> {
    split_fragments_from_canonical(&canonical_smiles(mol))
}

/// [`split_fragments`] for a caller that has already canonicalized the
/// product molecule (the only thing `split_fragments` itself does with the
/// `Molecule`), so a hot path that needs the canonical string anyway -- to
/// recognize a product set it has already processed, say -- does not
/// canonicalize the same graph twice.
pub(crate) fn split_fragments_from_canonical(canonical: &str) -> Vec<PrecursorMol> {
    canonical
        .split('.')
        .filter_map(standardized_fragment)
        .collect()
}

/// Upper bound on cached fragments per thread. A search sees ~50k distinct
/// fragments over 100 targets, so one target's working set fits comfortably;
/// the bound only stops a long-lived process (server, Python session) from
/// growing without limit. Hitting it clears the cache rather than evicting
/// piecemeal: entries are cheap to recompute and this keeps the hot path a
/// single hash lookup.
const FRAGMENT_CACHE_CAP: usize = 8192;

/// Memo value: the canonical SMILES and standardized molecule, or `None` for a
/// rejected fragment.
type FragmentMemo = FxHashMap<Box<str>, Option<(String, Molecule)>>;

thread_local! {
    /// Canonical fragment SMILES -> its standardized precursor, or `None` if
    /// the fragment is rejected. [`standardize_fragment`] is a pure function
    /// of that string and the fixed [`STANDARDIZE_OPTS`], so memoizing it
    /// cannot change any result. Thread-local on purpose: `raw_propose` runs
    /// rules on a rayon pool, and a shared map would put a lock on the hot
    /// path.
    static FRAGMENT_CACHE: std::cell::RefCell<FragmentMemo> =
        std::cell::RefCell::new(FxHashMap::default());
}

/// Standardize one canonical fragment, consulting the per-thread memo first.
/// The same leaving groups and building blocks recur across templates and
/// outcomes within one expansion (about 70-80% of calls repeat a fragment
/// already seen for the same target), and parse -> standardize -> validate ->
/// canonicalize dominates `apply_retro` post-processing.
fn standardized_fragment(frag: &str) -> Option<PrecursorMol> {
    FRAGMENT_CACHE.with(|cell| {
        if let Some(hit) = cell.borrow().get(frag) {
            return hit.as_ref().map(|(smiles, mol)| PrecursorMol {
                smiles: smiles.clone(),
                mol: mol.clone(),
            });
        }
        let computed = standardize_fragment(frag);
        let mut cache = cell.borrow_mut();
        if cache.len() >= FRAGMENT_CACHE_CAP {
            cache.clear();
        }
        let out = computed.as_ref().map(|p| PrecursorMol {
            smiles: p.smiles.clone(),
            mol: p.mol.clone(),
        });
        cache.insert(frag.into(), computed.map(|p| (p.smiles, p.mol)));
        out
    })
}

fn standardize_fragment(frag: &str) -> Option<PrecursorMol> {
    let m = parse(frag).ok()?;
    let std_mol = standardize(&m, &STANDARDIZE_OPTS);
    // A reaction template can leave an explicitly bracketed cut atom
    // one H short after the bond is removed.  chematic can still
    // round-trip that graph, but downstream sanitizers correctly see
    // a radical precursor.  Reject both this under-valent form and
    // ordinary over-valence before the candidate reaches search.
    if fragment_has_valence_violation(&std_mol) {
        return None;
    }
    // Reject every fragment whose aromatic flags are unsupported by
    // graph topology/bond orders. A fragment-wide ring-digit check
    // misses mixed molecules that contain one valid ring plus a
    // separate open aromatic chain (#237).
    if aromaticity_integrity_violation(&std_mol).is_some() {
        return None;
    }
    let smi = canonical_smiles(&std_mol);
    Some(PrecursorMol {
        smiles: smi,
        mol: std_mol,
    })
}

/// Return whether a generated precursor is outside the closed-shell valence
/// contract used by RENKIN.  `validate_valence` catches over-valent atoms;
/// the explicit-H check catches the complementary template defect where a
/// bracket atom retains its pre-cut H count after losing a bond.  Unbracketed
/// organic atoms are intentionally left to chematic's implicit-H model.
pub(super) fn fragment_has_valence_violation(mol: &Molecule) -> bool {
    if !chematic::core::valence::validate_valence(mol).is_empty() {
        return true;
    }

    mol.atoms().any(|(idx, atom)| {
        let Some(explicit_h) = atom.hydrogen_count else {
            return false;
        };
        if !atom.element.is_organic_subset() {
            return false;
        }
        let inferred_h = chematic::core::valence::valence_inferred_hcount(mol, idx);

        // Aromatic `[nH]` is a valid, intentional exception: its explicit H
        // completes the aromatic valence even though the generic organic
        // valence inference reports zero implicit H.  For non-aromatic
        // bracket atoms, however, an explicit H count that differs from the
        // surviving graph's inferred count is a malformed open-shell or
        // over-valent fragment.  The old `<` check caught stale-H radicals
        // but let the opposite defect through, e.g. neutral
        // `C(C[NH]1CCCC1)OC` (three N bonds plus explicit H).
        if atom.aromatic {
            false
        } else {
            explicit_h != inferred_h
        }
    })
}

/// Why a just-constructed product molecule failed the aromaticity-integrity
/// check (see [`aromaticity_integrity_violation`]). Kept distinct so callers
/// (search stats, diagnostics) can report which invariant broke rather than
/// one opaque "invalid" bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AromaticityIntegrityViolation {
    /// An atom is flagged aromatic but doesn't lie on any ring (cycle) in
    /// the molecular graph -- e.g. an acyclic `n` produced when a hash-atom
    /// variant's independently-chosen per-side aromaticity spelling doesn't
    /// match the real, matched atom's actual ring membership (Issue #90).
    AromaticAtomNotInRing,
    /// An atom is flagged aromatic and does lie on a ring, but none of its
    /// incident bonds carry `BondOrder::Aromatic` -- the ring exists but
    /// wasn't (re-)perceived as aromatic around this atom, so treating it
    /// as aromatic is unsupported by the actual bond orders present.
    AromaticAtomWithoutAromaticBond,
}

impl AromaticityIntegrityViolation {
    /// Machine-readable reason code, stable across releases (used in
    /// diagnostics output, not just human-facing text).
    pub fn reason_code(self) -> &'static str {
        match self {
            Self::AromaticAtomNotInRing => "aromatic_atom_not_in_ring",
            Self::AromaticAtomWithoutAromaticBond => "aromatic_atom_without_aromatic_bond",
        }
    }
}

/// The first aromaticity-integrity violation found in `mol`, if any.
///
/// Checked against the raw molecule as constructed by `run_reactants` --
/// before `split_fragments`'s text round-trip (`canonical_smiles` ->
/// `parse` -> `standardize`) or any external tool's own re-parse -- because
/// that round-trip (or an external parser's sanitizer) can silently repair
/// or reject the exact defect this function exists to catch, hiding it from
/// RENKIN itself even when it's still semantically wrong (see Issue #90: a
/// piperazine-ring nitrogen wrongly flagged aromatic parses fine and gets
/// silently corrected by at least one external SMILES sanitizer, but an
/// acyclic wrongly-aromatic nitrogen elsewhere in the same corpus doesn't
/// parse at all -- both must be caught here, at the source, uniformly).
///
/// Used identically by `apply_retro` (this module), `renkin-forward`'s
/// product enumeration, and `ring_context.rs`'s match-level gate -- all
/// three reach hash-atom-expanded SMIRKS via the same
/// [`application_smirks_variants`] helper and are equally exposed.
///
/// Ring membership comes from [`bridge_bonds`] (also used by
/// `ring_context.rs`): an atom lies on a ring iff at least one of its incident bonds is not a
/// bridge.
pub fn aromaticity_integrity_violation(mol: &Molecule) -> Option<AromaticityIntegrityViolation> {
    let mut bridges = None;
    for (idx, atom) in mol.atoms() {
        if !atom.aromatic {
            continue;
        }
        let bridges = bridges.get_or_insert_with(|| bridge_bonds(mol));
        let mut in_ring = false;
        let mut has_aromatic_bond = false;
        for (neighbor, bidx) in mol.neighbors(idx) {
            if !bridges.contains(&(idx.0.min(neighbor.0), idx.0.max(neighbor.0))) {
                in_ring = true;
            }
            if mol.bond(bidx).order == BondOrder::Aromatic {
                has_aromatic_bond = true;
            }
        }
        if !in_ring {
            return Some(AromaticityIntegrityViolation::AromaticAtomNotInRing);
        }
        if !has_aromatic_bond {
            return Some(AromaticityIntegrityViolation::AromaticAtomWithoutAromaticBond);
        }
    }
    None
}
