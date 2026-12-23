//! Per-route metadata: families, conditions, cost and element constraints.

use super::*;

/// Classify a rule name into a human-readable reaction family.
/// Hand-crafted rules only; extracted templates return None.
pub fn reaction_family_for_rule(rule: &str) -> Option<&'static str> {
    match rule {
        "ester_cleavage" => Some("esterification"),
        "amide_cleavage" => Some("amide_coupling"),
        "friedel_crafts_acylation_retro" => Some("friedel_crafts_acylation"),
        "aryl_carboxylation_retro" => Some("decarboxylation"),
        "aryl_ether_retro" => Some("ullmann_ether"),
        // aryl_chloride_retro / aryl_iodide_retro / aryl_fluoride_snAr_retro
        // removed from default_rules() (31.11, chem_env.rs) — atom-loss bug,
        // no tracked reagent. aryl_amine_retro and buchwald_hartwig_retro
        // removed the same way (issue #77, ring-fused-nitrogen atom loss --
        // buchwald_hartwig_retro's surviving fragment came back corrupted
        // too). Arms deleted so this stays dead-code-free.
        "aryl_chloride_to_bromide" => Some("halogen_exchange"),
        "suzuki_retro" => Some("suzuki_coupling"),
        // heck_retro's own entry removed with the rule (2026-08-29,
        // ring-fusion connectivity-collapse defect on indene-type targets
        // -- see the removal comment in chem_env.rs's default_rules()).
        // heck_retro_terminal is unaffected (structurally immune) and
        // keeps its family below.
        "heck_retro_terminal" => Some("heck_reaction"),
        "wittig_retro" => Some("wittig_reaction"),
        "reductive_amination_retro" => Some("reductive_amination"),
        "sonogashira_retro" => Some("sonogashira_coupling"),
        "sulfonamide_retro" => Some("sulfonamide_formation"),
        "diaryl_sulfone_retro" => Some("friedel_crafts_sulfonylation"),
        "carbamate_cleavage" => Some("carbamate_formation"),
        "urea_cleavage" => Some("urea_formation"),
        "boc_deprotection_retro" => Some("boc_deprotection"),
        "boc_protection_retro" => Some("boc_protection"),
        "cbz_deprotection_retro" => Some("cbz_deprotection"),
        // n_benzylation_retro / michael_retro / negishi_retro /
        // grignard_addition_retro removed from default_rules() (v0.36.0
        // rule-safety census, chem_env.rs) -- same ring-fused
        // bare-fragment atom-duplication defect as aryl_amine_retro/
        // buchwald_hartwig_retro above. Arms deleted so this stays
        // dead-code-free.
        "claisen_retro" => Some("claisen_condensation"),
        "acyl_chloride_from_acid" => Some("acyl_chloride_formation"),
        "alcohol_oxidation_retro" => Some("carbonyl_reduction"),
        _ => None,
    }
}

/// True iff `rule` came from `chem_env::load_rules_from_file` (always named
/// `extracted_{i}`) rather than `default_rules()`. Used for `metadata_source`/
/// `metadata_scope` tagging (unchanged since PR #48): `conditions_for_rule`/
/// `reaction_family_for_rule` both return `None` for 3 legitimately-hand-crafted
/// generic-cleavage rules, so `.is_some()` on either would mis-tag those 3 as
/// extracted. (`RetroRule::template_id`'s `rule:`/`smirks-sha256:` prefix is
/// also a reliable discriminator now, but this function's name-prefix check
/// is kept as-is to avoid changing existing tagging behavior.)
///
/// `pub` (not `pub(crate)`) because the `renkin` binary needs the same
/// discriminator to warn, at template-load time, that extracted templates
/// are about to be applied with the ring-context guard disabled (Issue #72).
pub fn is_extracted_template(rule: &str) -> bool {
    rule.starts_with("extracted_")
}

/// Rule-based reaction conditions for hand-crafted retro rules.
/// Returns None for extracted templates (conditions unknown without ML).
pub(super) fn conditions_for_rule(rule: &str) -> Option<ReactionConditions> {
    macro_rules! cond {
        ($cat:expr, $sol:expr, $tmp:expr) => {
            Some(ReactionConditions {
                catalyst: Some($cat.into()),
                solvent: Some($sol.into()),
                temperature: Some($tmp.into()),
                notes: None,
            })
        };
        ($cat:expr, $sol:expr, $tmp:expr, $note:expr) => {
            Some(ReactionConditions {
                catalyst: Some($cat.into()),
                solvent: Some($sol.into()),
                temperature: Some($tmp.into()),
                notes: Some($note.into()),
            })
        };
    }
    match rule {
        "ester_cleavage" => cond!("NaOH or LiOH (2 eq)", "THF/H₂O (2:1)", "rt → 60 °C"),
        "amide_cleavage" => cond!("LiOH (3 eq)", "THF/H₂O (3:1)", "60 °C"),
        "friedel_crafts_acylation_retro" => cond!("AlCl₃ (1.2 eq)", "DCM", "0 °C → rt"),
        "aryl_carboxylation_retro" => {
            cond!("none", "water", "150 °C", "Kolbe-Schmitt / decarboxylation")
        }
        // aryl_amine_retro's and buchwald_hartwig_retro's condition entries
        // removed with the rules (issue #77) — see reaction_family_for_rule
        // above.
        "aryl_ether_retro" => cond!("Cs₂CO₃ (2 eq)", "DMF", "110 °C", "Ullmann ether retro"),
        "aryl_chloride_to_bromide" => cond!("NaBr (excess)", "DMF", "120 °C", "halogen exchange"),
        "suzuki_retro" => cond!("Pd(PPh₃)₄ (5 mol%)", "EtOH/H₂O (3:1)", "80 °C"),
        // heck_retro's own entry removed with the rule (2026-08-29) -- see
        // reaction_family_for_rule above.
        "heck_retro_terminal" => cond!("Pd(OAc)₂ / PPh₃ (5 mol%)", "DMF", "100 °C"),
        // negishi_retro's condition entry removed with the rule (v0.36.0
        // rule-safety census) -- see reaction_family_for_rule above.
        "cc_single_cleavage" => None, // retrosynthetic disconnection only
        "wittig_retro" => cond!("Ph₃P (1.2 eq)", "toluene", "0 °C → rt"),
        "reductive_amination_retro" => cond!("NaBH₃CN (1.5 eq)", "MeOH", "rt"),
        "cn_aliphatic_cleavage" => None,
        "co_aliphatic_cleavage" => None,
        "alcohol_oxidation_retro" => {
            cond!("NaBH₄ (1.2 eq)", "EtOH", "0 °C → rt", "retro = reduction")
        }
        "sonogashira_retro" => cond!("Pd(PPh₃)₂Cl₂ / CuI (5 mol%)", "Et₃N", "60 °C"),
        "sulfonamide_retro" => cond!("Et₃N (2 eq)", "DCM", "0 °C → rt"),
        "diaryl_sulfone_retro" => cond!(
            "AlCl₃ (1.2 eq)",
            "DCM",
            "0 °C → rt",
            "Friedel-Crafts sulfonylation"
        ),
        "boc_deprotection_retro" => cond!("TFA (20 % in DCM)", "DCM", "rt"),
        // n_benzylation_retro's, michael_retro's, and
        // grignard_addition_retro's condition entries removed with the
        // rules (v0.36.0 rule-safety census) -- see reaction_family_for_rule
        // above.
        "claisen_retro" => cond!("LDA (2.0 eq)", "THF (dry)", "−78 °C"),
        "acyl_chloride_from_acid" => cond!("(COCl)₂ (1.2 eq) + cat. DMF", "DCM", "0 °C → rt"),
        "cbz_deprotection_retro" => cond!("H₂ (1 atm), Pd/C (10 %)", "EtOH", "rt"),
        _ => None,
    }
}

/// One-line experimental procedure hint for hand-crafted retro rules (forward direction).
/// Placeholder infrastructure for QFANG-style structured procedure generation.
pub(super) fn procedure_hint_for_rule(rule: &str) -> Option<&'static str> {
    match rule {
        "ester_cleavage" => {
            Some("Dissolve in THF/H₂O, add NaOH (2 eq), stir at 60 °C, acidify to pH 2.")
        }
        "amide_cleavage" => Some("Reflux in 6M HCl or add LiOH (3 eq) in THF/H₂O at 60 °C."),
        "friedel_crafts_acylation_retro" => {
            Some("Add acid chloride to arene + AlCl₃ (1.2 eq) in DCM at 0 °C, warm to rt.")
        }
        // buchwald_hartwig_retro's entry removed with the rule (issue #77)
        // — see reaction_family_for_rule above. aryl_amine_retro never had
        // an entry here (this function's coverage was always partial).
        "aryl_ether_retro" => {
            Some("Mix aryl halide + phenol + Cs₂CO₃ (2 eq) in DMF, heat at 110 °C.")
        }
        "suzuki_retro" => {
            Some("Combine aryl boronate + aryl halide + Pd(PPh₃)₄ in EtOH/H₂O, reflux at 80 °C.")
        }
        // heck_retro's own entry removed with the rule (2026-08-29) -- see
        // reaction_family_for_rule above.
        "heck_retro_terminal" => {
            Some("Add alkene + aryl halide + Pd(OAc)₂/PPh₃ in DMF with Et₃N at 100 °C.")
        }
        "wittig_retro" => {
            Some("Add aldehyde to Ph₃P=CHR (Wittig ylide) in toluene at 0 °C, warm to rt.")
        }
        "reductive_amination_retro" => {
            Some("Mix aldehyde + amine in MeOH, add NaBH₃CN (1.5 eq), stir at rt.")
        }
        "sonogashira_retro" => {
            Some("Combine terminal alkyne + aryl halide + Pd/CuI in Et₃N at 60 °C.")
        }
        "sulfonamide_retro" => Some("Add sulfonyl chloride to amine + Et₃N (2 eq) in DCM at 0 °C."),
        "boc_deprotection_retro" => {
            Some("Treat with TFA (20% in DCM) at rt for 1 h, then evaporate.")
        }
        "boc_protection_retro" => {
            Some("Treat the amine with di-tert-butyl dicarbonate and base in DCM at rt.")
        }
        "cbz_deprotection_retro" => Some("Hydrogenate (H₂, 1 atm) over Pd/C (10%) in EtOH at rt."),
        // grignard_addition_retro's entry removed with the rule (v0.36.0
        // rule-safety census) -- see reaction_family_for_rule above.
        "acyl_chloride_from_acid" => {
            Some("Add oxalyl chloride (1.2 eq) + cat. DMF to carboxylic acid in DCM at 0 °C.")
        }
        "alcohol_oxidation_retro" => {
            Some("Reduce ketone/aldehyde with NaBH₄ (1.2 eq) in EtOH at 0 °C → rt.")
        }
        "claisen_retro" => Some(
            "Deprotonate ester α-position with LDA (2 eq) in dry THF at −78 °C, add electrophile.",
        ),
        // michael_retro's and n_benzylation_retro's entries removed with
        // the rules (v0.36.0 rule-safety census) -- grignard_addition_retro
        // and negishi_retro never had entries here in the first place --
        // see reaction_family_for_rule above.
        _ => None,
    }
}

/// Convergency score for a route: 1.0 = all leaf branches same depth (ideal parallel
/// synthesis); 0.0 = purely linear. Computed from depth of each leaf in the step tree.
pub(super) fn convergency_score(steps: &[ReactionStep]) -> f64 {
    if steps.is_empty() {
        return 1.0;
    }
    // BFS: assign depth to every molecule in the tree.
    let mut depth_map: rustc_hash::FxHashMap<&str, u32> = rustc_hash::FxHashMap::default();
    if let Some(first) = steps.first() {
        depth_map.insert(first.target.as_str(), 0);
    }
    for step in steps {
        let d = depth_map.get(step.target.as_str()).copied().unwrap_or(0);
        for prec in &step.precursors {
            depth_map.entry(prec.as_str()).or_insert(d + 1);
        }
    }
    let targets: rustc_hash::FxHashSet<&str> = steps.iter().map(|s| s.target.as_str()).collect();
    let leaf_depths: Vec<u32> = depth_map
        .iter()
        .filter(|(k, _)| !targets.contains(*k))
        .map(|(_, &v)| v)
        .collect();
    if leaf_depths.len() <= 1 {
        return 1.0;
    }
    let max = leaf_depths.iter().copied().max().unwrap_or(0) as f64;
    let min = leaf_depths.iter().copied().min().unwrap_or(0) as f64;
    if max == 0.0 {
        1.0
    } else {
        1.0 - (max - min) / max
    }
}

/// Estimate synthesis cost for a route.
///
/// `Σ(BB complexity or price) + step_count × 0.5`
///
/// BB cost: price from `prices` map if available; otherwise SA Score (1–10 scale).
/// Lower values indicate cheaper / simpler routes.
pub(super) fn compute_route_cost(
    route: &Route,
    prices: Option<&std::collections::HashMap<String, f64>>,
) -> f64 {
    use crate::score::sa_score;

    let bb_cost: f64 = route
        .building_blocks
        .iter()
        .map(|smiles| {
            if let Some(map) = prices
                && let Some(&p) = map.get(smiles.as_str())
            {
                return p;
            }
            mol_from_smiles(smiles)
                .ok()
                .map(|m| sa_score(&m))
                .unwrap_or(5.0)
        })
        .sum();
    bb_cost + route.steps.len() as f64 * 0.5
}

/// Fill the derived, presentation-facing fields only after the search has
/// selected complete routes. This leaves the main search loop responsible
/// solely for state exploration and ties every displayed value to the final
/// route.
pub(super) fn populate_route_metadata(
    routes: &mut [Route],
    rules: &[RetroRule],
    max_rule_weight: f64,
    config: &SearchConfig,
) {
    let rule_weights: FxHashMap<&str, f64> = rules
        .iter()
        .map(|rule| (rule.name.as_str(), rule.weight))
        .collect();

    for route in routes {
        let min_weight = route
            .steps
            .iter()
            .map(|step| rule_weights.get(step.rule.as_str()).copied().unwrap_or(1.0))
            .fold(f64::INFINITY, f64::min);
        route.confidence = if min_weight.is_infinite() {
            1.0
        } else {
            (min_weight / max_rule_weight).clamp(0.0, 1.0)
        };

        for step in &mut route.steps {
            let weight = rule_weights.get(step.rule.as_str()).copied().unwrap_or(1.0);
            step.step_confidence = (weight / max_rule_weight).clamp(0.0, 1.0);

            let raw = compute_atom_economy_raw(&step.target, &step.precursors);
            let (status, display) = classify_atom_economy(raw);
            step.atom_economy_raw_percent = raw;
            step.atom_economy_status = status;
            step.atom_economy = display;
            step.evidence = config
                .template_metadata
                .as_ref()
                .and_then(|metadata| metadata.get(&step.template_id))
                .and_then(|evidence| evidence.to_step_evidence(&step.target, &step.precursors));
        }

        route.success_probability = route
            .steps
            .iter()
            .map(|step| step.step_confidence)
            .product::<f64>()
            .clamp(0.0, 1.0);
        route.convergency = convergency_score(&route.steps);
        route.route_cost = compute_route_cost(route, config.bb_price_map.as_ref());
    }
}

/// Union of elements in terminal precursors. Intermediate products are
/// excluded because they are consumed by another step and are not purchasable
/// leaves.
pub(crate) fn route_leaf_element_mask(route: &Route) -> u64 {
    let targets: std::collections::HashSet<&str> = route
        .steps
        .iter()
        .map(|step| step.target.as_str())
        .collect();
    route
        .steps
        .iter()
        .flat_map(|step| step.precursors.iter())
        .filter(|precursor| !targets.contains(precursor.as_str()))
        .fold(0_u64, |mask, precursor| {
            mask | elem_mask_from_smiles(precursor)
        })
}

/// Apply element policy after a route is complete. Applying it during
/// expansion would incorrectly reject intermediates that are later consumed.
pub(super) fn apply_route_element_constraints(routes: &mut Vec<Route>, config: &SearchConfig) {
    if config.forbidden_elements != 0 {
        let forbidden = config.forbidden_elements;
        routes.retain(|route| route_leaf_element_mask(route) & forbidden == 0);
    }
    if config.required_element_present != 0 {
        let required = config.required_element_present;
        routes.retain(|route| route_leaf_element_mask(route) & required == required);
    }
}
