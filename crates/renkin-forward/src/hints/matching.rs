//! Matching known reactants to template slots.

use super::*;

/// One slot's raw VF2 embeddings (query atom index -> target `AtomIdx`) for
/// one known reactant.
pub(super) type SlotMatchSites = Vec<FxHashMap<usize, AtomIdx>>;
/// Every contributing slot index a known reactant matches at least once,
/// with its (possibly capped) match sites and whether the cap was hit.
pub(super) type ReactantSlotMatches = FxHashMap<usize, (SlotMatchSites, bool)>;

/// Every embedding of one slot's query into one known reactant, capped at
/// `max_matches_per_slot`, with an explicit flag when more embeddings
/// existed beyond the cap (requests one extra match internally to detect
/// this deterministically, rather than treating a result count equal to the
/// cap as ambiguous).
pub(crate) fn match_slot(
    slot: &QuerySlot,
    known_reactant: &Molecule,
    max_matches_per_slot: usize,
) -> (SlotMatchSites, bool) {
    let probe_cap = max_matches_per_slot.saturating_add(1);
    let config = MatchConfig {
        max_matches: Some(probe_cap),
        ..Default::default()
    };
    let mut matches = smarts::find_matches_with_config(&slot.query, known_reactant, &config);
    let truncated = matches.len() > max_matches_per_slot;
    matches.truncate(max_matches_per_slot);
    (matches, truncated)
}

/// One (known reactant, slot) pairing within a [`SlotAssignment`].
#[derive(Debug, Clone)]
pub(crate) struct SlotMatch {
    pub(crate) known_reactant_index: usize,
    pub(crate) slot_index: usize,
    pub(crate) match_sites: Vec<FxHashMap<usize, AtomIdx>>,
    pub(crate) match_sites_truncated: bool,
}

/// One complete injective assignment of every known reactant to a distinct
/// contributing slot of a [`ParsedHintTemplate`]; contributing slots left
/// over become `missing_slot_indices`.
#[derive(Debug, Clone)]
pub(crate) struct SlotAssignment {
    /// One entry per known reactant, ordered by `known_reactant_index`.
    pub(crate) matches: Vec<SlotMatch>,
    pub(crate) missing_slot_indices: Vec<usize>,
}

/// Caps for slot matching and assignment enumeration.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HintMatchConfig {
    pub(crate) max_matches_per_slot: usize,
    pub(crate) max_assignments_per_template: usize,
}

/// Enumerate every injective assignment of `known_reactants` to distinct
/// contributing slots of `template` (every known reactant must be placed;
/// if there are more known reactants than contributing slots, the template
/// simply does not apply and no assignments are produced). Returns the
/// assignments plus whether the full permutation space was capped by
/// `max_assignments_per_template`.
///
/// This performs no reaction application: only `find_matches_with_config`
/// (static SMARTS matching) is ever called.
pub(crate) fn enumerate_slot_assignments(
    template: &ParsedHintTemplate,
    known_reactants: &[Molecule],
    config: &HintMatchConfig,
) -> (Vec<SlotAssignment>, bool) {
    let contributing = contributing_slot_indices(template);
    if known_reactants.is_empty() || known_reactants.len() > contributing.len() {
        return (vec![], false);
    }

    // matches_by_reactant[r] = slot_index -> (match_sites, truncated) for
    // every contributing slot the reactant matches at least once.
    let matches_by_reactant: Vec<ReactantSlotMatches> = known_reactants
        .iter()
        .map(|mol| {
            contributing
                .iter()
                .filter_map(|&slot_idx| {
                    let (sites, truncated) = match_slot(
                        &template.lhs_slots[slot_idx],
                        mol,
                        config.max_matches_per_slot,
                    );
                    if sites.is_empty() {
                        None
                    } else {
                        Some((slot_idx, (sites, truncated)))
                    }
                })
                .collect()
        })
        .collect();

    if matches_by_reactant.iter().any(FxHashMap::is_empty) {
        // At least one known reactant matches no contributing slot at all:
        // no valid assignment can place every known reactant.
        return (vec![], false);
    }

    let mut assignments = Vec::new();
    let mut truncated = false;
    let mut used_slots: Vec<usize> = Vec::with_capacity(known_reactants.len());
    assign_recursive(
        &matches_by_reactant,
        &contributing,
        &mut used_slots,
        config.max_assignments_per_template,
        &mut assignments,
        &mut truncated,
    );

    for assignment in &mut assignments {
        assignment.missing_slot_indices = contributing
            .iter()
            .filter(|slot_idx| {
                !assignment
                    .matches
                    .iter()
                    .any(|m| m.slot_index == **slot_idx)
            })
            .copied()
            .collect();
    }

    (assignments, truncated)
}

pub(super) fn assign_recursive(
    matches_by_reactant: &[ReactantSlotMatches],
    contributing: &[usize],
    used_slots: &mut Vec<usize>,
    max_assignments: usize,
    out: &mut Vec<SlotAssignment>,
    truncated: &mut bool,
) {
    if out.len() >= max_assignments {
        *truncated = true;
        return;
    }
    if used_slots.len() == matches_by_reactant.len() {
        let matches = used_slots
            .iter()
            .enumerate()
            .map(|(reactant_idx, &slot_idx)| {
                let (sites, site_truncated) = &matches_by_reactant[reactant_idx][&slot_idx];
                SlotMatch {
                    known_reactant_index: reactant_idx,
                    slot_index: slot_idx,
                    match_sites: sites.clone(),
                    match_sites_truncated: *site_truncated,
                }
            })
            .collect();
        out.push(SlotAssignment {
            matches,
            missing_slot_indices: Vec::new(), // filled in by the caller
        });
        return;
    }
    let reactant_idx = used_slots.len();
    for &slot_idx in contributing {
        if used_slots.contains(&slot_idx) {
            continue;
        }
        if !matches_by_reactant[reactant_idx].contains_key(&slot_idx) {
            continue;
        }
        used_slots.push(slot_idx);
        assign_recursive(
            matches_by_reactant,
            contributing,
            used_slots,
            max_assignments,
            out,
            truncated,
        );
        used_slots.pop();
        if out.len() >= max_assignments {
            *truncated = true;
            return;
        }
    }
}
