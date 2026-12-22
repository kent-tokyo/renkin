//! Applying a retro rule to a molecule.

use super::*;

#[cfg(feature = "perf-instrumentation")]
pub(super) static APPLY_RETRO_CALLS: AtomicU64 = AtomicU64::new(0);

/// Total number of `apply_retro` calls made so far in this process, for the
/// apply-retro-performance-regression gate. Only tracked when the
/// `perf-instrumentation` feature is enabled (off by default; the default
/// build path never touches this counter, so there's no shared-atomic
/// contention on the `apply_retro` hot path in production).
#[cfg(feature = "perf-instrumentation")]
pub fn apply_retro_call_count() -> u64 {
    APPLY_RETRO_CALLS.load(Ordering::Relaxed)
}

#[cfg(not(feature = "perf-instrumentation"))]
pub fn apply_retro_call_count() -> u64 {
    0
}

/// Reset the counter above (e.g. between gate segments/targets).
#[cfg(feature = "perf-instrumentation")]
pub fn reset_apply_retro_call_count() {
    APPLY_RETRO_CALLS.store(0, Ordering::Relaxed);
}

#[cfg(not(feature = "perf-instrumentation"))]
pub fn reset_apply_retro_call_count() {}

#[cfg(feature = "perf-instrumentation")]
pub(super) static APPLY_REACTION_NANOS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "perf-instrumentation")]
pub(super) static APPLY_POSTPROCESS_NANOS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "perf-instrumentation")]
pub(super) static APPLY_PRODUCT_SETS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "perf-instrumentation")]
pub(super) static APPLY_PRODUCT_SETS_UNIQUE: AtomicU64 = AtomicU64::new(0);

/// Wall-clock and work split of [`apply_retro`] across every call since the
/// last [`reset_apply_retro_phase_nanos`], tracked only under the
/// `perf-instrumentation` feature (the default build never touches these
/// atomics, same as [`apply_retro_call_count`]).
///
/// `reaction` is time inside chematic's `run_reactants`/
/// `run_reactants_with_rings` (SMARTS match enumeration plus product
/// construction -- chematic does not split those two further for us).
/// `postprocess` is RENKIN's own per-outcome work after the call returns:
/// charge repair, the aromaticity-integrity screen, `split_fragments`'
/// canonical-SMILES round-trip, and outcome dedup. `product_sets` counts
/// the product sets chematic returned; `product_sets_unique` counts those
/// that survived RENKIN's own outcome dedup, so the gap is exactly the
/// re-processing that distinct atom-map orientations over one atom set
/// cause.
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct ApplyRetroPhaseNanos {
    pub reaction: u64,
    pub postprocess: u64,
    pub product_sets: u64,
    pub product_sets_unique: u64,
}

#[cfg(feature = "perf-instrumentation")]
pub fn apply_retro_phase_nanos() -> ApplyRetroPhaseNanos {
    ApplyRetroPhaseNanos {
        reaction: APPLY_REACTION_NANOS.load(Ordering::Relaxed),
        postprocess: APPLY_POSTPROCESS_NANOS.load(Ordering::Relaxed),
        product_sets: APPLY_PRODUCT_SETS.load(Ordering::Relaxed),
        product_sets_unique: APPLY_PRODUCT_SETS_UNIQUE.load(Ordering::Relaxed),
    }
}

#[cfg(not(feature = "perf-instrumentation"))]
pub fn apply_retro_phase_nanos() -> ApplyRetroPhaseNanos {
    ApplyRetroPhaseNanos::default()
}

#[cfg(feature = "perf-instrumentation")]
pub fn reset_apply_retro_phase_nanos() {
    APPLY_REACTION_NANOS.store(0, Ordering::Relaxed);
    APPLY_POSTPROCESS_NANOS.store(0, Ordering::Relaxed);
    APPLY_PRODUCT_SETS.store(0, Ordering::Relaxed);
    APPLY_PRODUCT_SETS_UNIQUE.store(0, Ordering::Relaxed);
}

#[cfg(not(feature = "perf-instrumentation"))]
pub fn reset_apply_retro_phase_nanos() {}

/// Repair a specific charge-loss defect in `[#N]` hash-atom template
/// application (see `hash_atom_candidate_symbols`): expanding a spectator
/// `[#7:m]`/`[#15:m]` into the literal, always-neutral candidate `N`/`n`/
/// `P`/`p` discards the real matched atom's formal charge, because
/// `run_reactants` builds the output atom from the template's literal
/// spelling, not from the real substrate atom it stood in for (confirmed:
/// `run_reactants`'s output atoms never carry `atom_map`, so there is no
/// way to recover the real atom's own charge from the public API -- see
/// the L4703 root-cause investigation, Issue #106).
///
/// The one narrow, ring-size-independent invariant this restores: an
/// aromatic N/P bonded, via a non-aromatic bond, to an exocyclic O/S atom
/// carrying a negative charge, must itself carry a positive charge -- the
/// standard N-oxide/phosphine-oxide-anion charge-separation pair (e.g.
/// pyridine N-oxide's `[n+]...[O-]`). Without the matching `+`, the ring is
/// unkekulizable and round-trips as invalid SMILES in any strict external
/// parser (RDKit), even though chematic's own looser kekulization heuristic
/// (which treats a neutral substituted aromatic N as a lone-pair donor,
/// same as N-alkylpyrrole) accepts it silently.
///
/// Deliberately does NOT key on substituent degree or ring size -- only on
/// the O/S⁻ neighbor -- so it cannot fire on N-alkyl/N-aryl-substituted
/// azoles (pyrrole, indole, caffeine's N-methyl, ...), whose exocyclic
/// substituent is carbon, not an anionic heteroatom.
pub(super) fn repair_spectator_oxide_charge(mol: &mut Molecule) {
    let mut to_charge: Vec<AtomIdx> = Vec::new();
    for (idx, atom) in mol.atoms() {
        if !atom.aromatic || atom.charge != 0 {
            continue;
        }
        if !matches!(atom.element.atomic_number(), 7 | 15) {
            continue;
        }
        let has_negative_oxide_neighbor = mol.neighbors(idx).any(|(nidx, bidx)| {
            mol.bond(bidx).order != BondOrder::Aromatic
                && matches!(mol.atom(nidx).element.atomic_number(), 8 | 16)
                && mol.atom(nidx).charge < 0
        });
        if has_negative_oxide_neighbor {
            to_charge.push(idx);
        }
    }
    for idx in to_charge {
        mol.set_charge(idx, 1);
    }
}

/// Apply a single retro-rule to a molecule.
/// Returns all possible precursor sets as (canonical_smiles, Molecule) pairs.
///
/// Rules with an empty `smirks` field are dispatched to graph-based handlers
/// (keyed by `name`). SMIRKS rules use chematic's run_reactants; fragments are
/// split on '.' in canonical SMILES and filtered for BFS-leakage artefacts.
pub fn apply_retro(mol: &Molecule, rule: &RetroRule) -> Vec<Vec<PrecursorMol>> {
    apply_retro_impl(mol, rule, None, None)
}

pub(crate) fn apply_retro_prepared(
    mol: &Molecule,
    rule: &RetroRule,
    prepared: Option<&PreparedRetroRule>,
) -> Vec<Vec<PrecursorMol>> {
    apply_retro_impl(mol, rule, prepared, None)
}

pub(crate) fn apply_retro_prepared_with_rings(
    mol: &Molecule,
    rule: &RetroRule,
    prepared: Option<&PreparedRetroRule>,
    rings: &chematic::perception::RingSet,
) -> Vec<Vec<PrecursorMol>> {
    apply_retro_impl(mol, rule, prepared, Some(rings))
}

pub(super) fn apply_retro_impl(
    mol: &Molecule,
    rule: &RetroRule,
    prepared: Option<&PreparedRetroRule>,
    rings: Option<&chematic::perception::RingSet>,
) -> Vec<Vec<PrecursorMol>> {
    #[cfg(feature = "perf-instrumentation")]
    APPLY_RETRO_CALLS.fetch_add(1, Ordering::Relaxed);
    if rule.smirks.is_empty() {
        return match rule.name.as_str() {
            "suzuki_retro" => biaryl_cleavage(mol),
            "diaryl_sulfone_retro" => diaryl_sulfone_cleavage(mol),
            "amide_cleavage" => amide_cleavage(mol),
            "ester_cleavage" => ester_cleavage_graph(mol),
            "aryl_ether_retro" => aryl_ether_cleavage(mol),
            "sulfonamide_retro" => sulfonamide_cleavage_graph(mol),
            "carbamate_cleavage" => carbamate_cleavage_graph(mol),
            "urea_cleavage" => urea_cleavage_graph(mol),
            "boc_deprotection_retro" => boc_deprotection(mol),
            "boc_protection_retro" => boc_protection(mol),
            "cbz_deprotection_retro" => cbz_deprotection(mol),
            _ => vec![],
        };
    }
    if !rule.smirks.contains('#') {
        // Fast path: the ~57% of the corpus with no [#N] atoms, byte-for-
        // byte identical to this function's pre-Issue-88-fix behavior --
        // zero extra allocation or lookup.
        #[cfg(feature = "perf-instrumentation")]
        let reaction_t0 = Instant::now();
        let products = match prepared {
            Some(prepared) => prepared
                .variants
                .first()
                .and_then(|reaction| match rings {
                    Some(rings) => reaction.run_reactants_with_rings(&[mol], &[rings]).ok(),
                    None => reaction.run_reactants(&[mol]).ok(),
                })
                .unwrap_or_default(),
            None => run_reactants(&rule.smirks, &[mol]).unwrap_or_default(),
        };
        #[cfg(feature = "perf-instrumentation")]
        {
            APPLY_REACTION_NANOS
                .fetch_add(reaction_t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
            APPLY_PRODUCT_SETS.fetch_add(products.len() as u64, Ordering::Relaxed);
        }
        #[cfg(feature = "perf-instrumentation")]
        let post_t0 = Instant::now();
        // Distinct SMARTS embeddings over the same atoms can build the same
        // product graphs, and chematic deliberately does not uniquify
        // reaction matches by target atom set (swapping template atoms may
        // produce distinct products, so it cannot). Two embeddings that
        // yield byte-identical product SMILES, however, can only yield
        // identical precursors: the fragment split and standardization
        // below are pure functions of that string. Keying on the raw
        // product SMILES therefore drops re-processing without dropping a
        // single distinct product or stereochemistry -- and, unlike a
        // precursor-level dedup, it does so *before* paying for
        // `split_fragments`, which is where the cost actually is.
        let mut seen_products: FxHashSet<Vec<String>> = FxHashSet::default();
        let mut outcomes: Vec<Vec<PrecursorMol>> = Vec::with_capacity(products.len());
        for product_set in products {
            let canonical: Vec<String> = product_set.iter().map(canonical_smiles).collect();
            if !seen_products.insert(canonical.clone()) {
                continue;
            }
            outcomes.push(
                canonical
                    .iter()
                    .flat_map(|product| split_fragments_from_canonical(product))
                    .collect(),
            );
        }
        #[cfg(feature = "perf-instrumentation")]
        {
            APPLY_POSTPROCESS_NANOS
                .fetch_add(post_t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
            APPLY_PRODUCT_SETS_UNIQUE.fetch_add(seen_products.len() as u64, Ordering::Relaxed);
        }
        return outcomes;
    }

    // [#N] path: try every independently-validated concrete-element
    // reading (see `application_smirks_variants`), deduping outcomes by
    // their resulting precursor SMILES set so two variants that happen to
    // agree on a real molecule don't double-count as separate outcomes.
    let mut outcomes: Vec<Vec<PrecursorMol>> = Vec::new();
    let mut seen_signatures: FxHashSet<Vec<String>> = FxHashSet::default();
    let mut seen_products: FxHashSet<Vec<String>> = FxHashSet::default();
    let mut collect_products = |product_sets: Vec<Vec<Molecule>>| {
        #[cfg(feature = "perf-instrumentation")]
        let post_t0 = Instant::now();
        #[cfg(feature = "perf-instrumentation")]
        let unique_before = seen_products.len() as u64;
        #[cfg(feature = "perf-instrumentation")]
        APPLY_PRODUCT_SETS.fetch_add(product_sets.len() as u64, Ordering::Relaxed);
        for mut products in product_sets {
            for product_mol in products.iter_mut() {
                repair_spectator_oxide_charge(product_mol);
            }
            // Fail-closed: reject the whole outcome if any raw product
            // molecule (before split_fragments' own text round-trip, which
            // can silently repair or reject the same defect -- see
            // `aromaticity_integrity_violation`'s doc comment) fails the
            // aromaticity-integrity check. This is never a partial/best-
            // effort acceptance -- one bad fragment invalidates the outcome.
            if products
                .iter()
                .any(|p| aromaticity_integrity_violation(p).is_some())
            {
                continue;
            }
            // Two `[#N]` variants (or two embeddings of one variant) that
            // build byte-identical product graphs can only split into
            // identical precursors, so skip the whole fragment/
            // standardization pass for a product set already seen instead of
            // re-deriving its precursors and discarding them at the
            // signature check below. The signature dedup stays as the
            // authority for outcomes whose *products* differ but whose
            // precursors agree.
            let canonical: Vec<String> = products.iter().map(canonical_smiles).collect();
            if !seen_products.insert(canonical.clone()) {
                continue;
            }
            let precursors: Vec<PrecursorMol> = canonical
                .iter()
                .flat_map(|product| split_fragments_from_canonical(product))
                .collect();
            let mut signature: Vec<String> = precursors.iter().map(|p| p.smiles.clone()).collect();
            signature.sort_unstable();
            if seen_signatures.insert(signature) {
                outcomes.push(precursors);
            }
        }
        #[cfg(feature = "perf-instrumentation")]
        {
            APPLY_POSTPROCESS_NANOS
                .fetch_add(post_t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
            APPLY_PRODUCT_SETS_UNIQUE.fetch_add(
                seen_products.len() as u64 - unique_before,
                Ordering::Relaxed,
            );
        }
    };
    match prepared {
        Some(prepared) => {
            for reaction in &prepared.variants {
                #[cfg(feature = "perf-instrumentation")]
                let reaction_t0 = Instant::now();
                let products = match rings {
                    Some(rings) => reaction
                        .run_reactants_with_rings(&[mol], &[rings])
                        .unwrap_or_default(),
                    None => reaction.run_reactants(&[mol]).unwrap_or_default(),
                };
                #[cfg(feature = "perf-instrumentation")]
                APPLY_REACTION_NANOS
                    .fetch_add(reaction_t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
                collect_products(products);
            }
        }
        None => {
            for variant in application_smirks_variants(&rule.smirks).iter() {
                #[cfg(feature = "perf-instrumentation")]
                let reaction_t0 = Instant::now();
                let products = run_reactants(variant, &[mol]).unwrap_or_default();
                #[cfg(feature = "perf-instrumentation")]
                APPLY_REACTION_NANOS
                    .fetch_add(reaction_t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
                collect_products(products);
            }
        }
    }
    outcomes
}

/// Returns a clone of `mol` with every atom given a fresh, sequential
/// `atom_map` (1-based, in `mol.atoms()` iteration order) -- atoms that
/// already carry a map are overwritten. Confirmed empirically that
/// `MoleculeBuilder::add_atom` preserves insertion order as `AtomIdx`
/// (mirrors `clear_atom_maps`'s own rebuild pattern above, which relies on
/// the same property for its unmapped bond indices to stay valid), and that
/// `atom_map` survives the `canonical_smiles`/`split_fragments` round-trip
/// unchanged -- so pre-mapping the input here and calling an existing,
/// *unmodified* graph-based cleavage function through the normal
/// [`apply_retro`] dispatch is sufficient to recover real atom-level
/// correspondence between target and precursors, with zero changes needed
/// to any of the graph-based rule functions themselves.
pub(super) fn with_sequential_atom_maps(mol: &Molecule) -> Molecule {
    let mut builder = MoleculeBuilder::new();
    for (idx, atom) in mol.atoms() {
        let mut a = atom.clone();
        a.atom_map = Some(idx.0 as u16 + 1);
        builder.add_atom(a);
    }
    for (_, bond) in mol.bonds() {
        let _ = builder.add_bond(bond.atom1, bond.atom2, bond.order);
    }
    builder.copy_stereo_groups_from(mol);
    builder.copy_stereo_from(mol);
    builder.copy_bond_directions_from(mol);
    builder.build()
}

/// Derives a real, atom-mapped forward SMIRKS for one specific
/// `(rule_name, target, precursors)` outcome of a **graph-based** default
/// rule (a Rust function dispatched by name in [`apply_retro`], not a
/// SMIRKS string -- `ester_cleavage`, `amide_cleavage`, `aryl_ether_retro`,
/// `suzuki_retro`, `sulfonamide_retro`, `diaryl_sulfone_retro`,
/// `boc_deprotection_retro`, `cbz_deprotection_retro` as of this writing).
///
/// Exists because these rules have no `RetroRule::smirks` string for
/// `bridge::forward`'s `declared_smirks` to reverse-apply, so any route
/// step using one of them can never reach `forward_validation: pass` via
/// self-audit today -- confirmed as a real, ~30%-of-default-rules gap, see
/// `docs/design/retro-rule-precision-gaps-v0.md` #5. This closes that gap
/// for the `bridge::route_graph::normalize_renkin_route` audit path
/// specifically, called lazily at audit time (not stored on `ReactionStep`
/// or emitted in `find_routes`'s own JSON output -- keeps this a pure
/// audit-layer concern, no search-output schema change).
///
/// Mechanism: re-runs the *same, unmodified* graph-based cleavage function
/// `apply_retro` would have used, on a fresh clone of `target` with every
/// atom given a sequential map number first (see
/// [`with_sequential_atom_maps`]) -- the map numbers propagate through the
/// existing fragment-extraction code for free, since `MoleculeBuilder`
/// clones each `Atom` (including `atom_map`) verbatim. A rule can have
/// multiple valid disconnections for one target (e.g. two ester bonds), so
/// every re-derived outcome's precursor set is compared (as an unmapped,
/// canonical multiset) against the real, already-known `precursors` this
/// step actually used -- only a genuine match is trusted, never assumed to
/// be "probably the first one." Newly-introduced leaving-group atoms (the
/// appended -OH/-Br/-Cl/-B(OH)2 etc.) are never mapped, matching how a
/// hand-crafted SMIRKS rule like `heck_retro`
/// (`"[c:1][CH:2]=[CH:3]>>[c:1][Br].[CH2:2]=[CH:3]"`) leaves its own
/// literal `Br` unmapped too.
///
/// Returns `None` when `rule_name` isn't a known graph-based default rule
/// (including: it's a real SMIRKS-based rule, which needs no help from
/// this function at all), when `target`/`precursors` fail to parse, or
/// when re-running the rule genuinely can't reproduce a matching outcome
/// (should not happen for a route this engine itself already found, but
/// never assumed -- always re-derived and verified, never guessed).
pub fn declared_forward_smirks(
    rule_name: &str,
    target_smiles: &str,
    precursor_smiles: &[String],
) -> Option<String> {
    let is_graph_based = default_rules()
        .iter()
        .any(|r| r.name == rule_name && r.smirks.is_empty());
    if !is_graph_based {
        return None;
    }

    let target_mol = mol_from_smiles(target_smiles).ok()?;
    let mapped_target = with_sequential_atom_maps(&target_mol);
    let rule = rr(rule_name, "");
    let outcomes = apply_retro(&mapped_target, &rule);

    // Canonicalize the caller's precursor SMILES before comparing -- callers
    // (e.g. a hand-authored route, or one parsed back in from external JSON)
    // aren't guaranteed to already hand us the exact canonical form, and an
    // exact-string mismatch here must never be mistaken for "not this rule's
    // outcome".
    let given: std::collections::BTreeSet<String> = precursor_smiles
        .iter()
        .map(|s| mol_from_smiles(s).map(|m| to_canonical(&m)))
        .collect::<Result<_, _>>()
        .ok()?;
    for outcome in &outcomes {
        let outcome_unmapped: std::collections::BTreeSet<String> = outcome
            .iter()
            .map(|p| to_canonical(&clear_atom_maps(&p.mol)))
            .collect();
        if outcome_unmapped == given {
            let target_side = to_canonical(&mapped_target);
            let precursor_side = outcome
                .iter()
                .map(|p| to_canonical(&p.mol))
                .collect::<Vec<_>>()
                .join(".");
            return Some(format!("{target_side}>>{precursor_side}"));
        }
    }
    None
}
