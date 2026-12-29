//! Outcome canonicalization, candidate identity and reactant orderings.

use super::*;

/// Canonicalize and round-trip-validate one reaction outcome's products.
///
/// `run_reactants` returns one `Vec<Molecule>` per independent reaction
/// outcome; every molecule in that `Vec` must be kept together as a single
/// candidate. This function decides whether that outcome, as a whole, is
/// acceptable:
///
/// - Each product is canonicalized, then the canonical SMILES is re-parsed
///   (round-trip check). If *any* product in the outcome fails this, the
///   whole outcome is rejected -- a partially-valid outcome is not "fixed" by
///   dropping only the bad product, since that would silently change what
///   reaction actually happened.
/// - An outcome with zero products is rejected.
///
/// Ring-closure-digit string heuristics were deliberately removed: whether a
/// SMILES has a ring-closure digit is not a general test of chemical
/// validity. Round-tripping through the real parser is.
pub(super) fn canonicalize_outcome(
    outcome: &[Molecule],
) -> std::result::Result<Vec<String>, &'static str> {
    if outcome.is_empty() {
        return Err("empty_product_outcome");
    }
    let mut products = Vec::with_capacity(outcome.len());
    for mol in outcome {
        // Checked against the raw, just-constructed product molecule --
        // before this function's own canonical_smiles/mol_from_smiles
        // round-trip below, which (like an external tool's sanitizer) can
        // silently repair or reject the exact defect this catches, hiding
        // it here even when it's still semantically wrong (Issue #90).
        if let Some(violation) = aromaticity_integrity_violation(mol) {
            return Err(violation.reason_code());
        }
        let canon = canonical_smiles(mol);
        if mol_from_smiles(&canon).is_err() {
            return Err("product_roundtrip_failed");
        }
        products.push(canon);
    }
    products.sort_unstable();
    Ok(products)
}

pub(super) fn heavy_atom_count_and_charge(mol: &Molecule) -> (u32, i64) {
    let mut heavy = 0u32;
    let mut charge = 0i64;
    for (_, atom) in mol.atoms() {
        if atom.element != Element::H {
            heavy += 1;
        }
        charge += i64::from(atom.charge);
    }
    (heavy, charge)
}

/// Diagnostic-only atom/charge balance check -- never used to reject a
/// candidate. Reagents, leaving groups, and salts are commonly omitted from
/// a SMIRKS template, so a plain atom-count mismatch is expected and not
/// flagged; only "products gained heavy atoms from nowhere" (an actual
/// red flag) or a net formal charge change (which even an omitted neutral
/// byproduct cannot explain) are reported.
pub(super) fn atom_charge_imbalance_diagnostic(
    reactants: &[&Molecule],
    outcome: &[Molecule],
) -> Option<String> {
    let (mut r_heavy, mut r_charge) = (0u32, 0i64);
    for mol in reactants {
        let (h, c) = heavy_atom_count_and_charge(mol);
        r_heavy += h;
        r_charge += c;
    }
    let (mut p_heavy, mut p_charge) = (0u32, 0i64);
    for mol in outcome {
        let (h, c) = heavy_atom_count_and_charge(mol);
        p_heavy += h;
        p_charge += c;
    }

    let mut notes = Vec::new();
    if p_heavy > r_heavy {
        notes.push(format!(
            "products have more heavy atoms ({p_heavy}) than reactants ({r_heavy})"
        ));
    }
    if p_charge != r_charge {
        notes.push(format!(
            "net formal charge changed ({r_charge} -> {p_charge})"
        ));
    }
    if notes.is_empty() {
        None
    } else {
        Some(format!(
            "{} (reagents/leaving groups may be legitimately untracked; diagnostic only, not rejected)",
            notes.join("; ")
        ))
    }
}

/// Hashes a sequence of strings into `hasher` with an unambiguous framing:
/// the element count, then each element as (length, bytes). A plain
/// `.join(".")` is not safe here -- a single canonical SMILES can itself
/// contain a `.` (e.g. a disconnected salt/ion-pair species), so
/// `["C.C", "N"]` and `["C", "C.N"]` would join to the identical string
/// `"C.C.N"` despite being different sequences. Length-prefixing makes the
/// encoding injective: the original sequence can always be reconstructed
/// from the byte stream, so two different sequences can never produce it.
pub(crate) fn hash_string_sequence(hasher: &mut Sha256, values: &[String]) {
    hasher.update((values.len() as u64).to_be_bytes());
    for value in values {
        let bytes = value.as_bytes();
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    }
}

/// Candidate identity, documented so downstream consumers can independently
/// recompute it: SHA-256 over a domain separator (`renkin-forward-candidate-v1`,
/// pinning this to a specific framing so it can be revised later without
/// silently colliding with an older scheme), the sorted canonical reactants
/// ([`hash_string_sequence`]), an explicit section separator, then the
/// sorted canonical product multiset ([`hash_string_sequence`]).
pub(super) fn candidate_id_for(reactant_canon: &[String], products: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-candidate-v1\0");
    hash_string_sequence(&mut hasher, reactant_canon);
    hasher.update(b"\0products\0");
    hash_string_sequence(&mut hasher, products);
    format!("sha256:{}", renkin::sha256_hex(hasher.finalize()))
}

/// `chematic::rxn::run_reactants` binds `reactants[i]` to the i-th
/// left-hand-side SMIRKS component positionally -- it does not itself try
/// every assignment of the supplied molecules to template components. A
/// two-(or more-)reactant template can therefore match in one caller-given
/// order and silently fail to match in the reverse order, even though the
/// same molecules and template are involved. To make candidate discovery
/// independent of the order the caller happened to type `--reactants` in,
/// every distinct ordering is tried and their outcomes pooled -- outcomes
/// found this way still collapse into the same candidate, since
/// [`candidate_id_for`] keys off the *sorted* canonical reactants regardless
/// of which ordering produced them. The caller-visible order (`ForwardReactant`,
/// `input_index`) is never touched; only which orderings are attempted
/// against `run_reactants`.
///
/// Capped at [`MAX_PERMUTED_REACTANTS`] reactants (permutations grow
/// factorially; real templates rarely have more components) -- above the
/// cap only the caller's original order is tried, and `predict_products_detailed`
/// reports a `reactant_permutations_capped` warning rather than silently
/// reducing coverage. Below the cap, if every reactant already canonicalizes
/// to the same SMILES, permuting can't find anything new and is skipped.
pub(super) const MAX_PERMUTED_REACTANTS: usize = 3;

pub(super) fn reactant_orderings<'a>(
    mol_refs: &[&'a Molecule],
    reactant_canon: &[String],
) -> (Vec<Vec<&'a Molecule>>, bool) {
    if mol_refs.len() < 2 {
        return (vec![mol_refs.to_vec()], false);
    }
    if mol_refs.len() > MAX_PERMUTED_REACTANTS {
        return (vec![mol_refs.to_vec()], true);
    }

    let mut sorted_canon = reactant_canon.to_vec();
    sorted_canon.sort_unstable();
    if sorted_canon.windows(2).all(|w| w[0] == w[1]) {
        return (vec![mol_refs.to_vec()], false);
    }

    let mut indices: Vec<usize> = (0..mol_refs.len()).collect();
    let mut orderings = Vec::new();
    permute_indices(&mut indices, 0, &mut |perm| {
        orderings.push(perm.iter().map(|&i| mol_refs[i]).collect());
    });
    (orderings, false)
}

pub(super) fn permute_indices(indices: &mut [usize], k: usize, visit: &mut impl FnMut(&[usize])) {
    if k == indices.len() {
        visit(indices);
        return;
    }
    for i in k..indices.len() {
        indices.swap(k, i);
        permute_indices(indices, k + 1, visit);
        indices.swap(k, i);
    }
}
