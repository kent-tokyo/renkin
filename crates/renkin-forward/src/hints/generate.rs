//! Hint assembly.

use super::*;

/// Caps for [`generate_retrieval_hints`], mirroring `ForwardEnumerationConfig`'s
/// shape.
#[derive(Debug, Clone, Copy)]
pub struct HintGenerationConfig {
    pub max_hints: usize,
    pub max_matches_per_slot: usize,
    pub max_assignments_per_template: usize,
}

impl Default for HintGenerationConfig {
    fn default() -> Self {
        Self {
            max_hints: 50,
            max_matches_per_slot: 20,
            max_assignments_per_template: 200,
        }
    }
}

pub(super) fn build_hint(
    template: &ParsedHintTemplate,
    assignment: &SlotAssignment,
) -> RetrievalHint {
    let known_assignments: Vec<HintKnownAssignment> = assignment
        .matches
        .iter()
        .map(|m| {
            let match_sites = m
                .match_sites
                .iter()
                .map(|site| {
                    let mut target_atom_indices: Vec<u32> =
                        site.values().map(|idx| idx.0).collect();
                    target_atom_indices.sort_unstable();
                    let slot = &template.lhs_slots[m.slot_index];
                    let mut mapped_atoms: Vec<HintMappedAtom> = site
                        .iter()
                        .filter_map(|(query_idx, target_idx)| {
                            slot.query.atoms[*query_idx].atom_map.map(|template_map| {
                                HintMappedAtom {
                                    template_map,
                                    target_atom_index: target_idx.0,
                                }
                            })
                        })
                        .collect();
                    mapped_atoms.sort_by_key(|a| (a.template_map, a.target_atom_index));
                    HintMatchSite {
                        target_atom_indices,
                        mapped_atoms,
                    }
                })
                .collect();
            HintKnownAssignment {
                input_index: m.known_reactant_index,
                slot_index: m.slot_index,
                match_sites,
                match_sites_truncated: m.match_sites_truncated,
            }
        })
        .collect();

    let missing_partners: Vec<HintMissingPartner> = assignment
        .missing_slot_indices
        .iter()
        .map(|&slot_idx| {
            let slot = &template.lhs_slots[slot_idx];
            HintMissingPartner {
                slot_index: slot_idx,
                query_smarts: slot.source_smarts.clone(),
                required_features: extract_required_features(&slot.query),
            }
        })
        .collect();

    let delta = compute_bond_delta(&template.lhs_slots, &template.rhs_components);
    let transformation = HintTransformation {
        bonds_formed: delta
            .formed
            .iter()
            .map(|(a, b, q, trusted)| HintBondChange {
                left_map: *a,
                right_map: *b,
                order: describe_bond_order_for_hint(q, *trusted),
            })
            .collect(),
        bonds_broken: delta
            .broken
            .iter()
            .map(|(a, b, q, trusted)| HintBondChange {
                left_map: *a,
                right_map: *b,
                order: describe_bond_order_for_hint(q, *trusted),
            })
            .collect(),
        bonds_order_changed: delta
            .order_changed
            .iter()
            .map(|(a, b, q, trusted)| HintBondChange {
                left_map: *a,
                right_map: *b,
                order: describe_bond_order_for_hint(q, *trusted),
            })
            .collect(),
    };

    let reaction_family = derive_reaction_family(&template.rule_name, &template.lhs_slots, &delta);
    let product_query_smarts: Vec<String> = template
        .rhs_components
        .iter()
        .map(|c| c.source_smarts.clone())
        .collect();

    let mut search_terms = vec![reaction_family.label.clone()];
    search_terms.push(template.rule_name.replace(['_', '-'], " "));
    for mp in &missing_partners {
        for elem in &mp.required_features.required_elements {
            search_terms.push(format!("{elem} partner"));
        }
    }
    search_terms.sort();
    search_terms.dedup();

    let known_slot_roles: Vec<String> = assignment
        .matches
        .iter()
        .map(|m| template.lhs_slots[m.slot_index].source_smarts.clone())
        .collect();
    let missing_partner_smarts: Vec<String> = missing_partners
        .iter()
        .map(|m| m.query_smarts.clone())
        .collect();
    let hint_id = hint_merge_key(
        &known_slot_roles,
        &missing_partner_smarts,
        &delta,
        &product_query_smarts,
    );

    RetrievalHint {
        hint_id,
        rank: 0, // assigned after sort/merge
        reaction_family,
        known_assignments,
        missing_partners,
        transformation,
        product_query_smarts,
        search_terms,
        proposal_score: template.template_weight,
        sources: vec![HintSource {
            template_id: template.template_id.clone(),
            rule_name: template.rule_name.clone(),
            template_weight: template.template_weight,
        }],
    }
}

/// Generate partner-free forward retrieval hints for `known_reactant_smiles`
/// against `rules`. Never calls `chematic::rxn::run_reactants` and never
/// invents partner molecules -- purely static SMARTS matching plus
/// atom-map-based bond-delta analysis.
pub fn generate_retrieval_hints(
    known_reactant_smiles: &[&str],
    rules: &[RetroRule],
    config: &HintGenerationConfig,
) -> anyhow::Result<ForwardRetrievalHintReport> {
    let known_reactants: Vec<Molecule> = known_reactant_smiles
        .iter()
        .map(|s| {
            mol_from_smiles(s).with_context(|| format!("invalid known reactant SMILES: {s:?}"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let known_reactant_refs: Vec<HintKnownReactantRef> = known_reactants
        .iter()
        .enumerate()
        .map(|(input_index, mol)| HintKnownReactantRef {
            input_index,
            canonical_smiles: canonical_smiles(mol),
        })
        .collect();

    let mut stats = ForwardRetrievalHintStats {
        rules_loaded: rules.len(),
        ..Default::default()
    };
    let match_config = HintMatchConfig {
        max_matches_per_slot: config.max_matches_per_slot,
        max_assignments_per_template: config.max_assignments_per_template,
    };

    // hint_id -> merged hint (first occurrence's fields, extra sources appended)
    let mut merged: BTreeMap<String, RetrievalHint> = BTreeMap::new();

    for rule in rules {
        stats.templates_inspected += 1;
        if rule.smirks.is_empty() {
            stats.graph_rules_skipped += 1;
            continue;
        }
        let template = match parse_hint_template(rule) {
            Ok(t) => t,
            Err(_) => {
                stats.template_parse_failed += 1;
                continue;
            }
        };
        stats.smarts_components_parsed += template.lhs_slots.len() + template.rhs_components.len();

        let (assignments, truncated) =
            enumerate_slot_assignments(&template, &known_reactants, &match_config);
        if truncated {
            stats.templates_with_assignments_truncated += 1;
        }
        stats.assignments_generated += assignments.len();

        for assignment in &assignments {
            let hint = build_hint(&template, assignment);
            stats.hints_before_merge += 1;
            match merged.entry(hint.hint_id.clone()) {
                Entry::Occupied(mut existing) => {
                    stats.duplicate_hints_merged += 1;
                    let existing = existing.get_mut();
                    if existing.reaction_family.label != hint.reaction_family.label {
                        existing.reaction_family = HintReactionFamily {
                            label: "mixed".to_string(),
                            basis: "ambiguous_across_sources".to_string(),
                        };
                    }
                    existing.search_terms.extend(hint.search_terms);
                    existing.search_terms.sort();
                    existing.search_terms.dedup();
                    existing.sources.extend(hint.sources);
                    existing
                        .sources
                        .sort_by(|a, b| a.template_id.cmp(&b.template_id));
                    existing
                        .sources
                        .dedup_by(|a, b| a.template_id == b.template_id);
                    existing.proposal_score = existing.proposal_score.max(hint.proposal_score);
                }
                Entry::Vacant(slot) => {
                    slot.insert(hint);
                }
            }
        }
    }

    let mut hints: Vec<RetrievalHint> = merged.into_values().collect();
    hints.sort_by(|a, b| {
        b.proposal_score
            .partial_cmp(&a.proposal_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.hint_id.cmp(&b.hint_id))
    });
    let hints_capped = hints.len() > config.max_hints;
    hints.truncate(config.max_hints);
    for (rank, hint) in hints.iter_mut().enumerate() {
        hint.rank = rank;
    }

    stats.hints_returned = hints.len();
    stats.hints_capped = hints_capped;

    Ok(ForwardRetrievalHintReport {
        schema_version: FORWARD_RETRIEVAL_HINT_REPORT_SCHEMA_VERSION,
        known_reactants: known_reactant_refs,
        hints,
        stats,
    })
}
