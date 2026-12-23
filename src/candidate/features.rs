//! Template transformation and candidate features.

use super::*;

/// Template-level reaction-center features, computed once per template
/// SMIRKS from the template alone (LHS vs RHS atom-mapped bond diff) and
/// cached -- never inferred from an actual (target, precursors) molecule
/// instance, since `apply_retro`'s output molecules have no atom_map left
/// (chematic clears it on the product side during transform), so there is
/// no reliable per-instance atom mapping to diff. Graph-based rules (empty
/// SMIRKS) are never extractable -- their transformation isn't expressed as
/// a SMIRKS bond diff at all, and `extractable = false` must not be papered
/// over by guessing values from the rule name or from what a candidate's
/// molecules happen to look like.
#[derive(Debug, Clone, Copy, Default)]
pub struct TemplateTransformationFeatures {
    pub mapped_atom_count: u32,
    pub unmapped_atom_count: u32,
    pub deleted_bond_count: u32,
    pub added_bond_count: u32,
    pub changed_bond_order_count: u32,
    pub reaction_center_atom_count: u32,
    pub extractable: bool,
}

/// Keyed by `(template_id, sha256(smirks))`, not `template_id` alone --
/// `template_id` is meant to be stable, but keying on it alone would let a
/// caller that (incorrectly) reuses the same `template_id` for two
/// different SMIRKS strings silently read back whichever one was cached
/// first, across calls or even across parallel test threads sharing this
/// process-global cache.
pub(super) type TransformationCacheKey = (String, String);

pub(super) fn transformation_cache()
-> &'static Mutex<HashMap<TransformationCacheKey, TemplateTransformationFeatures>> {
    static CACHE: OnceLock<Mutex<HashMap<TransformationCacheKey, TemplateTransformationFeatures>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn smirks_hash(smirks: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(smirks.as_bytes());
    crate::sha256_hex(hasher.finalize())
}

/// atom_map -> (mol_idx, atom_idx) for one side (reactants or products) of a
/// `Reaction`. `duplicate` is true if the same atom_map number appears on
/// more than one atom within this side -- an ambiguous mapping that must
/// never be silently resolved to "whichever one was inserted last".
pub(super) struct AtomMapIndex {
    pub(super) by_map: rustc_hash::FxHashMap<u16, (usize, chematic::core::AtomIdx)>,
    pub(super) duplicate: bool,
}

pub(super) fn index_atoms_by_map(mols: &[Molecule]) -> AtomMapIndex {
    let mut by_map = rustc_hash::FxHashMap::default();
    let mut duplicate = false;
    for (mol_idx, mol) in mols.iter().enumerate() {
        for (atom_idx, atom) in mol.atoms() {
            if let Some(map_num) = atom.atom_map
                && by_map.insert(map_num, (mol_idx, atom_idx)).is_some()
            {
                duplicate = true;
            }
        }
    }
    AtomMapIndex { by_map, duplicate }
}

/// Bond key = (min, max) of the two endpoints' atom_map numbers -- globally
/// unique across a multi-component side, unlike `chematic::core::AtomIdx`
/// (which is only unique *within* one molecule; the same `AtomIdx(0)` can
/// name a different atom in each precursor fragment). Only bonds where BOTH
/// endpoints are mapped are included; a bond touching an unmapped atom isn't
/// part of the mapped-skeleton diff.
pub(super) fn bond_orders_by_atom_map(
    mols: &[Molecule],
    index: &rustc_hash::FxHashMap<u16, (usize, chematic::core::AtomIdx)>,
) -> rustc_hash::FxHashMap<(u16, u16), chematic::core::BondOrder> {
    let mut bonds = rustc_hash::FxHashMap::default();
    for (&map_a, &(mol_idx, atom_idx)) in index {
        let mol = &mols[mol_idx];
        for (neighbor_idx, bond_idx) in mol.neighbors(atom_idx) {
            let Some(map_b) = mol.atom(neighbor_idx).atom_map else {
                continue;
            };
            if map_b <= map_a {
                continue; // visit each edge once, from its lower-numbered endpoint
            }
            bonds.insert((map_a, map_b), mol.bond(bond_idx).order);
        }
    }
    bonds
}

/// A template's reaction-center diff, computed independently of
/// `chematic::rxn::find_reaction_center` -- that function's `broken_bonds`/
/// `formed_bonds`/`changed_atoms` are `AtomIdx` pairs scoped to a single
/// molecule (reactant-side `AtomIdx`s and product-side `AtomIdx`s are
/// different numbering spaces even in the single-component case, and a
/// multi-component precursor side has yet another collision risk *within*
/// that space: `AtomIdx(0)` in precursor fragment 0 is a different atom
/// from `AtomIdx(0)` in precursor fragment 1). Pooling those into one
/// `HashSet<AtomIdx>` (the previous implementation) would silently
/// undercount `reaction_center_atom_count` for any multi-component SMIRKS --
/// which is the common case for a disconnection template. Every quantity
/// here is instead keyed by atom_map number, which is globally unique
/// across the whole reaction by construction.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ReactionCenterDiff {
    pub(super) deleted_bond_count: u32,
    pub(super) added_bond_count: u32,
    pub(super) changed_bond_order_count: u32,
    pub(super) reaction_center_atom_count: u32,
    pub(super) extractable: bool,
}

pub(super) fn compute_reaction_center(rxn: &chematic::rxn::Reaction) -> ReactionCenterDiff {
    let reactant_index = index_atoms_by_map(&rxn.reactants);
    let product_index = index_atoms_by_map(&rxn.products);
    if reactant_index.by_map.is_empty() || reactant_index.duplicate || product_index.duplicate {
        return ReactionCenterDiff::default();
    }

    let reactant_bonds = bond_orders_by_atom_map(&rxn.reactants, &reactant_index.by_map);
    let product_bonds = bond_orders_by_atom_map(&rxn.products, &product_index.by_map);

    let mut deleted = 0u32;
    let mut changed_order = 0u32;
    let mut center_maps: std::collections::HashSet<u16> = std::collections::HashSet::new();
    for (&key, r_order) in &reactant_bonds {
        match product_bonds.get(&key) {
            None => {
                deleted += 1;
                center_maps.insert(key.0);
                center_maps.insert(key.1);
            }
            Some(p_order) if p_order != r_order => {
                changed_order += 1;
                center_maps.insert(key.0);
                center_maps.insert(key.1);
            }
            _ => {}
        }
    }
    let mut added = 0u32;
    for &key in product_bonds.keys() {
        if !reactant_bonds.contains_key(&key) {
            added += 1;
            center_maps.insert(key.0);
            center_maps.insert(key.1);
        }
    }

    for (&map_num, &(r_mol_idx, r_atom_idx)) in &reactant_index.by_map {
        if let Some(&(p_mol_idx, p_atom_idx)) = product_index.by_map.get(&map_num) {
            let r_atom = rxn.reactants[r_mol_idx].atom(r_atom_idx);
            let p_atom = rxn.products[p_mol_idx].atom(p_atom_idx);
            if r_atom.element != p_atom.element
                || r_atom.charge != p_atom.charge
                || r_atom.aromatic != p_atom.aromatic
            {
                center_maps.insert(map_num);
            }
        }
    }

    ReactionCenterDiff {
        deleted_bond_count: deleted,
        added_bond_count: added,
        changed_bond_order_count: changed_order,
        reaction_center_atom_count: center_maps.len() as u32,
        extractable: true,
    }
}

/// Compute (and cache) template-level transformation features for one rule.
/// Keyed by `(template_id, sha256(smirks))` -- see
/// [`TransformationCacheKey`]'s doc for why `template_id` alone isn't safe.
pub fn template_transformation_features(rule: &RetroRule) -> TemplateTransformationFeatures {
    let cache_key = (rule.template_id.clone(), smirks_hash(&rule.smirks));
    if let Some(cached) = transformation_cache().lock().unwrap().get(&cache_key) {
        return *cached;
    }

    let features = if rule.smirks.is_empty() {
        TemplateTransformationFeatures {
            extractable: false,
            ..Default::default()
        }
    } else {
        match chematic::rxn::parse_reaction(&rule.smirks) {
            Ok(rxn) => {
                let has_atom_map = rxn
                    .reactants
                    .iter()
                    .any(|m| m.atoms().any(|(_, a)| a.atom_map.is_some()));
                if !has_atom_map {
                    TemplateTransformationFeatures {
                        extractable: false,
                        ..Default::default()
                    }
                } else {
                    let mapped_atom_count = rxn
                        .reactants
                        .iter()
                        .flat_map(|m| m.atoms())
                        .filter(|(_, a)| a.atom_map.is_some())
                        .count() as u32;
                    let unmapped_atom_count = rxn
                        .reactants
                        .iter()
                        .flat_map(|m| m.atoms())
                        .filter(|(_, a)| a.atom_map.is_none())
                        .count() as u32;
                    let center = compute_reaction_center(&rxn);
                    if !center.extractable {
                        // Ambiguous duplicate atom_map numbers on one side --
                        // never guess which occurrence was intended.
                        TemplateTransformationFeatures {
                            mapped_atom_count,
                            unmapped_atom_count,
                            extractable: false,
                            ..Default::default()
                        }
                    } else {
                        TemplateTransformationFeatures {
                            mapped_atom_count,
                            unmapped_atom_count,
                            deleted_bond_count: center.deleted_bond_count,
                            added_bond_count: center.added_bond_count,
                            changed_bond_order_count: center.changed_bond_order_count,
                            reaction_center_atom_count: center.reaction_center_atom_count,
                            extractable: true,
                        }
                    }
                }
            }
            Err(_) => TemplateTransformationFeatures {
                extractable: false,
                ..Default::default()
            },
        }
    };

    transformation_cache()
        .lock()
        .unwrap()
        .insert(cache_key, features);
    features
}

/// Deterministic aggregate of per-source template-transformation features
/// for a merged candidate with multiple sources. `_fraction` and `_mean`
/// divide by `features.len()`, which is always >= 1 for a real candidate
/// (a candidate always has at least one source) -- never NaN/Inf.
#[derive(Debug, Clone, Copy, Default)]
pub struct TransformationFeatureAggregate {
    pub reaction_center_atom_count_min: u32,
    pub reaction_center_atom_count_max: u32,
    pub reaction_center_atom_count_mean: f32,
    pub reaction_center_extractable_fraction: f32,
}

pub fn aggregate_transformation_features(
    features: &[TemplateTransformationFeatures],
) -> TransformationFeatureAggregate {
    if features.is_empty() {
        return TransformationFeatureAggregate::default();
    }
    let extractable: Vec<&TemplateTransformationFeatures> =
        features.iter().filter(|f| f.extractable).collect();
    let (min, max, mean) = if extractable.is_empty() {
        (0, 0, 0.0)
    } else {
        let counts: Vec<u32> = extractable
            .iter()
            .map(|f| f.reaction_center_atom_count)
            .collect();
        let min = *counts.iter().min().unwrap();
        let max = *counts.iter().max().unwrap();
        let mean = counts.iter().sum::<u32>() as f32 / counts.len() as f32;
        (min, max, mean)
    };
    TransformationFeatureAggregate {
        reaction_center_atom_count_min: min,
        reaction_center_atom_count_max: max,
        reaction_center_atom_count_mean: mean,
        reaction_center_extractable_fraction: extractable.len() as f32 / features.len() as f32,
    }
}

/// Version 1 of the candidate feature schema. Every feature has a stable
/// name and a fixed position in [`CandidateFeatures`]'s `values`/`missing`
/// -- look up a position with [`feature_index`], never hardcode a raw index
/// in a consumer, since a later schema version may add or reorder features
/// under a new version number.
///
/// Two groups, split by leakage exposure -- this is the reason
/// [`CandidateFeatures::missing`] exists, not an incidental detail:
///
/// - **Group 1** (`FEATURE_NAMES_V1[..FEATURE_GROUP1_LEN]`): structural,
///   chemistry-integrity, and reaction-center features. Computable from
///   (target, precursors, template) alone, so [`extract_features`] always
///   attempts these regardless of what else the caller supplies.
/// - **Group 2** (the remainder): availability (depends on a stock/building
///   -block library) and template-frequency (depends on which train split
///   a given template's count was observed in -- see
///   [`CandidateSource::template_log_frequency_raw`]'s doc). These stay
///   `missing` until the caller supplies the corpus-dependent input
///   (`stock`) they need; a pool exported before stock/split-freezing lands
///   must never silently ship a leakage-contaminated or wrong-stock value
///   as if it were real.
pub const FEATURE_SCHEMA_VERSION: u32 = 1;

pub const FEATURE_NAMES_V1: &[&str] = &[
    // -- structural (group 1) --
    "num_precursors",
    "target_heavy_atom_count",
    "precursor_heavy_atom_count_sum",
    "precursor_heavy_atom_count_max",
    // Not the chemistry "atom economy" (MW(product)/ΣMW(reagents), see
    // `search.rs::RouteStep::atom_economy`) -- this is a heavy-atom-COUNT
    // ratio, a cheaper, MW-free proxy. Named accordingly so the two are
    // never confused in a feature-importance report or a doc.
    "heavy_atom_retention_ratio",
    // -- chemistry-integrity (group 1) --
    "net_charge_balanced",
    "no_heavy_atom_gain",
    // -- reaction-center / provenance (group 1) --
    "source_template_count",
    "reaction_center_atom_count_min",
    "reaction_center_atom_count_max",
    "reaction_center_atom_count_mean",
    "reaction_center_extractable_fraction",
    "min_base_step_cost",
    // Missing whenever no source has an upstream score -- always the case
    // under ProposalMode::Exhaustive/BondIndexed (no scorer involved at
    // all). This is a mode-dependent absence, not a leakage concern, so it
    // stays group 1: unlike the stock/frequency features below, there is no
    // "supply the missing input and it becomes available" story for it.
    "best_upstream_score",
    // -- availability (group 2 -- stock-dependent) --
    "fraction_precursors_in_stock",
    "all_precursors_in_stock",
    // -- frequency (group 2 -- train-split-dependent) --
    "max_template_log_frequency",
    "mean_template_log_frequency",
];

/// Number of group-1 (always-attempted) features at the front of
/// `FEATURE_NAMES_V1`. Everything from this index onward is group 2.
pub const FEATURE_GROUP1_LEN: usize = 14;

/// Stable index of a named feature within [`FEATURE_NAMES_V1`], or `None` if
/// the name isn't in this schema version.
pub fn feature_index(name: &str) -> Option<usize> {
    FEATURE_NAMES_V1.iter().position(|&n| n == name)
}

/// SHA-256 over `FEATURE_SCHEMA_VERSION` and the exact ordered
/// `FEATURE_NAMES_V1` list, length-prefixed so no separator ambiguity is
/// possible. A consumer (e.g. `scripts/train_reranker.py`, which mirrors
/// this schema in Python since it has no way to import this crate) recomputes
/// this hash from its own copy of the feature names and compares it against
/// a pool manifest's `feature_schema_hash` -- if the two languages' feature
/// lists ever silently drift apart, this is the check that catches it,
/// rather than a length-only comparison that would miss a same-length
/// reorder or rename.
pub fn feature_schema_hash() -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-retrospect-feature-schema-v1\0");
    hasher.update(FEATURE_SCHEMA_VERSION.to_be_bytes());
    hasher.update((FEATURE_NAMES_V1.len() as u64).to_be_bytes());
    for name in FEATURE_NAMES_V1 {
        hasher.update((name.len() as u64).to_be_bytes());
        hasher.update(name.as_bytes());
    }
    format!("sha256:{}", crate::sha256_hex(hasher.finalize()))
}

pub(super) fn heavy_atom_count_and_charge(mol: &Molecule) -> (u32, i64) {
    let mut heavy = 0u32;
    let mut charge = 0i64;
    for (_, atom) in mol.atoms() {
        if atom.element != chematic::core::Element::H {
            heavy += 1;
        }
        charge += i64::from(atom.charge);
    }
    (heavy, charge)
}

/// Extract schema-v1 features for one merged candidate.
///
/// `target_mol` is the already-parsed target molecule (a caller building a
/// pool already has it -- [`propose_one_step`] parses it once per target,
/// not once per candidate).
///
/// `templates_by_id` looks up each source's [`RetroRule`] by `template_id`
/// so [`template_transformation_features`] can be computed (it needs the
/// rule's SMIRKS, which [`CandidateSource`] doesn't itself carry). Build it
/// once per pool-export call with [`index_rules_by_template_id`], not once
/// per candidate.
///
/// `stock` is optional: `None` means "no stock available for this
/// extraction," and every stock-dependent (group 2) feature stays
/// `missing`, never computed against an empty/wrong stock as if that were a
/// real answer.
pub fn extract_features(
    candidate: &ReactionCandidate,
    target_mol: &Molecule,
    templates_by_id: &HashMap<String, &RetroRule>,
    stock: Option<&crate::chem_env::ChemEnv>,
) -> CandidateFeatures {
    let n = FEATURE_NAMES_V1.len();
    let mut values = vec![0.0f32; n];
    let mut missing = vec![false; n];

    // -- structural / chemistry-integrity --
    values[0] = candidate.precursor_smiles.len() as f32;

    let mut precursor_mols: Vec<Molecule> = Vec::with_capacity(candidate.precursor_smiles.len());
    let mut reparse_failed = false;
    for smi in &candidate.precursor_smiles {
        match mol_from_smiles(smi) {
            Ok(m) => precursor_mols.push(m),
            Err(_) => reparse_failed = true,
        }
    }

    if reparse_failed || precursor_mols.is_empty() {
        // Every structural/chemistry-integrity feature past num_precursors
        // depends on re-parsing every precursor SMILES back into a
        // Molecule -- mark them missing rather than computing a partial
        // aggregate over only the precursors that happened to re-parse.
        for m in missing.iter_mut().take(7).skip(1) {
            *m = true;
        }
    } else {
        let (target_heavy, target_charge) = heavy_atom_count_and_charge(target_mol);
        let per_precursor: Vec<(u32, i64)> = precursor_mols
            .iter()
            .map(heavy_atom_count_and_charge)
            .collect();
        let precursor_heavy_sum: u32 = per_precursor.iter().map(|(h, _)| h).sum();
        let precursor_charge_sum: i64 = per_precursor.iter().map(|(_, c)| c).sum();
        let precursor_heavy_max = per_precursor.iter().map(|(h, _)| *h).max().unwrap_or(0);

        values[1] = target_heavy as f32;
        values[2] = precursor_heavy_sum as f32;
        values[3] = precursor_heavy_max as f32;
        if precursor_heavy_sum > 0 {
            values[4] = target_heavy as f32 / precursor_heavy_sum as f32;
        } else {
            missing[4] = true;
        }
        values[5] = if precursor_charge_sum == target_charge {
            1.0
        } else {
            0.0
        };
        // "no_heavy_atom_gain": this is the RETRO direction -- the target is
        // the forward reaction's product, so it must never have MORE heavy
        // atoms than its precursors combined. precursor_heavy_sum >
        // target_heavy is expected and common (reagents/leaving groups) and
        // is not a violation.
        values[6] = if precursor_heavy_sum >= target_heavy {
            1.0
        } else {
            0.0
        };
    }

    // -- reaction-center / provenance (group 1, always attempted) --
    values[7] = candidate.source_template_count as f32;
    let per_source_template_features: Vec<TemplateTransformationFeatures> = candidate
        .sources
        .iter()
        .filter_map(|s| templates_by_id.get(&s.template_id).copied())
        .map(template_transformation_features)
        .collect();
    let agg = aggregate_transformation_features(&per_source_template_features);
    values[8] = agg.reaction_center_atom_count_min as f32;
    values[9] = agg.reaction_center_atom_count_max as f32;
    values[10] = agg.reaction_center_atom_count_mean;
    values[11] = agg.reaction_center_extractable_fraction;
    values[12] = candidate.min_base_step_cost as f32;
    match candidate.best_upstream_score {
        Some(s) => values[13] = s,
        None => missing[13] = true,
    }

    // -- availability (group 2 -- stock-dependent) --
    match stock {
        Some(stock) => {
            let in_stock: Vec<bool> = candidate
                .precursor_smiles
                .iter()
                .map(|smi| stock.is_building_block_smiles(smi))
                .collect();
            let n_in_stock = in_stock.iter().filter(|b| **b).count();
            values[14] = n_in_stock as f32 / in_stock.len().max(1) as f32;
            values[15] = if in_stock.iter().all(|b| *b) {
                1.0
            } else {
                0.0
            };
        }
        None => {
            missing[14] = true;
            missing[15] = true;
        }
    }

    // -- frequency (group 2 -- train-split-dependent) --
    // `template_log_frequency_raw` is populated from `RetroRule.weight` as
    // computed over WHATEVER rule set the caller passed to
    // `propose_one_step`, not necessarily a train-split-frozen recomputation
    // -- always missing until split-aware recomputation lands, per
    // `CandidateSource::template_log_frequency_raw`'s doc.
    missing[16] = true;
    missing[17] = true;

    CandidateFeatures { values, missing }
}

/// Build a `template_id -> &RetroRule` index once per pool-export call, for
/// [`extract_features`] to look up each candidate source's rule by id
/// without an O(rules) scan per source.
///
/// Rejects a `template_id` that appears on two rules with different
/// `name`/`smirks`/`weight`/`required_elements` -- a hard error, since
/// `template_id` is meant to be a stable, unambiguous identity (see
/// `RetroRule::template_id`'s doc); silently keeping "whichever rule was
/// seen first" would let a caller's rule set be internally inconsistent
/// without ever finding out. An exact duplicate (identical on every field)
/// is tolerated, since it names the same rule twice, not two different
/// ones.
pub fn index_rules_by_template_id(
    rules: &[RetroRule],
) -> anyhow::Result<HashMap<String, &RetroRule>> {
    let mut by_id: HashMap<String, &RetroRule> = HashMap::new();
    for rule in rules {
        if let Some(existing) = by_id.get(&rule.template_id) {
            let conflicting = existing.name != rule.name
                || existing.smirks != rule.smirks
                || existing.weight != rule.weight
                || existing.required_elements != rule.required_elements;
            if conflicting {
                anyhow::bail!(
                    "template_id {:?} maps to two different rules: \
                     {{name: {:?}, smirks: {:?}, weight: {}}} vs \
                     {{name: {:?}, smirks: {:?}, weight: {}}}",
                    rule.template_id,
                    existing.name,
                    existing.smirks,
                    existing.weight,
                    rule.name,
                    rule.smirks,
                    rule.weight
                );
            }
            continue;
        }
        by_id.insert(rule.template_id.clone(), rule);
    }
    Ok(by_id)
}
