//! Single-missing-partner enumeration against a partner library.

use super::*;

/// Schema version of [`ForwardEnumerationReport`]. Wholly separate from
/// [`FORWARD_REPORT_SCHEMA_VERSION`] -- bumping one never implies anything
/// about the other.
pub const FORWARD_ENUMERATION_REPORT_SCHEMA_VERSION: u32 = 1;

/// Configuration for [`enumerate_products_detailed`].
#[derive(Debug, Clone)]
pub struct ForwardEnumerationConfig {
    pub max_results: usize,
    /// Cap on partners tried per (template, slot) pair.
    pub max_partners_per_template: usize,
    /// Global cap on (template, slot, partner) combinations attempted across
    /// the whole call, independent of `max_partners_per_template`.
    pub max_combinations: usize,
    pub strict_template_errors: bool,
    pub reject_no_op: bool,
}

impl Default for ForwardEnumerationConfig {
    fn default() -> Self {
        Self {
            max_results: 5,
            max_partners_per_template: 50,
            max_combinations: 2000,
            strict_template_errors: false,
            reject_no_op: true,
        }
    }
}

/// Reference to the partner that filled the "other" slot of a binary match.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardEnumerationPartnerRef {
    pub row_index: usize,
    pub label: Option<String>,
    pub canonical_smiles: String,
}

/// One rule application (at a specific slot, with a specific partner if any)
/// that contributed to a [`ForwardEnumerationCandidate`].
#[derive(Debug, Clone, Serialize)]
pub struct ForwardEnumerationSource {
    pub template_id: String,
    pub rule_name: String,
    pub template_weight: f64,
    pub source_rank: usize,
    /// 0-based LHS slot the known reactant was bound to (always 0 for a
    /// unary template).
    pub slot_index: usize,
    /// `None` for a unary template (no partner needed).
    pub partner: Option<ForwardEnumerationPartnerRef>,
}

/// A merged forward-enumeration candidate: one canonical product multiset,
/// with every contributing (template, slot, partner) retained.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardEnumerationCandidate {
    /// `sha256:<hex>` of the known reactant's canonical SMILES and the
    /// sorted canonical product multiset -- deliberately excludes the
    /// partner, so different partners converging on the same products merge
    /// into one candidate (see [`ForwardEnumerationSource`] for per-partner
    /// provenance).
    pub candidate_id: String,
    pub products: Vec<String>,
    pub rank: usize,
    /// Ranking signal only -- the maximum contributing source's template
    /// weight. This is NOT a calibrated probability of reaction success.
    pub proposal_score: f64,
    pub sources: Vec<ForwardEnumerationSource>,
}

/// Structured, deterministic accounting of one
/// [`enumerate_products_detailed`] call.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ForwardEnumerationStats {
    pub rules_loaded: usize,
    pub smirks_rules: usize,
    pub graph_rules_skipped: usize,
    pub templates_inspected: usize,
    pub templates_unary: usize,
    /// Arity-2 templates with a partners file given and at least one
    /// contributing slot -- i.e. actually attempted, not merely eligible.
    pub templates_binary_supported: usize,
    pub templates_binary_skipped_no_partners: usize,
    /// Arity >= 3: always counted here and reported unsupported via a
    /// warning, never silently skipped.
    pub templates_unsupported_arity: usize,
    /// Count of (template, known-reactant slot) assignments for which at
    /// least one attempted unary/binary application produced an accepted
    /// outcome. Not a substructure-match count: since this PR has no
    /// partner-side pre-filter, this is a byproduct of combinations
    /// actually attempted, not an independent structural pre-check -- if
    /// `--partners` is omitted, or no partner in the file happens to
    /// produce an accepted outcome for a given binary slot, that slot is
    /// simply not counted here (its match status is undetermined, not
    /// zero).
    pub slot_assignments_with_accepted_outcome: usize,
    pub partners_scanned: usize,
    pub partners_matched: usize,
    /// True total count of malformed partner-file lines (never capped).
    pub partner_records_skipped_malformed: usize,
    /// Count of per-line diagnostics actually retained in
    /// `ForwardEnumerationReport::partner_load_warnings` (capped at
    /// [`MAX_PARTNER_LOAD_DIAGNOSTICS`]).
    pub partner_diagnostics_returned: usize,
    /// True when `partner_records_skipped_malformed` exceeds
    /// `partner_diagnostics_returned` -- more malformed lines existed than
    /// were retained as diagnostics.
    pub partner_diagnostics_truncated: bool,
    pub combinations_attempted: usize,
    pub raw_outcomes: usize,
    pub accepted_outcomes_before_merge: usize,
    pub invalid_outcomes_rejected: usize,
    pub no_op_outcomes_rejected: usize,
    /// (template, slot) assignments skipped before ever calling
    /// `run_reactants`, because the slot's atom-map numbers share no overlap
    /// with any product's -- counted separately from `raw_outcomes`.
    pub spectator_slot_skips: usize,
    pub duplicate_candidates_merged: usize,
    pub candidates_before_limit: usize,
    pub candidates_returned: usize,
    pub partners_per_template_capped: bool,
    pub combinations_capped: bool,
    pub results_capped: bool,
    /// OR of `partners_per_template_capped`, `combinations_capped`, `results_capped`.
    pub truncated: bool,
    pub templates_file_sha256: Option<String>,
    pub partners_file_sha256: Option<String>,
}

/// A versioned, fully-detailed single-known-reactant forward-enumeration
/// result. See [`FORWARD_ENUMERATION_REPORT_SCHEMA_VERSION`].
#[derive(Debug, Clone, Serialize)]
pub struct ForwardEnumerationReport {
    pub schema_version: u32,
    pub known_reactant: ForwardReactant,
    pub candidates: Vec<ForwardEnumerationCandidate>,
    pub stats: ForwardEnumerationStats,
    pub warnings: Vec<ForwardWarning>,
    /// Bounded per-line diagnostics for malformed `--partners` lines (see
    /// [`MAX_PARTNER_LOAD_DIAGNOSTICS`]); empty when `--partners` was
    /// omitted or every line parsed cleanly. Cross-check against
    /// `stats.partner_records_skipped_malformed`/`partner_diagnostics_truncated`
    /// for the true total when this list was capped.
    pub partner_load_warnings: Vec<PartnerLoadWarning>,
}

/// Candidate identity for enumeration: SHA-256 over a domain separator
/// distinct from [`candidate_id_for`]'s (so the two hash schemes can never
/// collide), the known reactant's canonical SMILES, an explicit section
/// separator, then the sorted canonical product multiset
/// ([`hash_string_sequence`]). Deliberately excludes the partner -- see
/// [`ForwardEnumerationCandidate::candidate_id`].
pub(super) fn enumeration_candidate_id_for(
    known_reactant_canon: &str,
    products: &[String],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-enumeration-candidate-v1\0");
    hasher.update((known_reactant_canon.len() as u64).to_be_bytes());
    hasher.update(known_reactant_canon.as_bytes());
    hasher.update(b"\0products\0");
    hash_string_sequence(&mut hasher, products);
    format!("sha256:{}", renkin::sha256_hex(hasher.finalize()))
}

/// Applies one (template, slot, optional-partner) combination -- trying
/// every forward SMIRKS variant in `fwd_variants` (see
/// `forward_smirks_variants`; a single element for an ordinary template)
/// via `run_reactants` -- folding every accepted outcome into `candidates`
/// and every diagnostic into `warnings`/`stats`. Returns whether at least
/// one outcome was accepted (used by the caller to track
/// `stats.slot_assignments_with_accepted_outcome`/`stats.partners_matched`).
/// Two variants that happen to produce the same real outcome merge into
/// one source below (keyed on `(template_id, rule_name, slot_index,
/// partner.row_index)`, not on which variant matched), so trying multiple
/// variants never inflates the candidate list.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_combination(
    fwd_variants: &[String],
    ordering: &[&Molecule],
    known_canon: &str,
    rule: &RetroRule,
    source_rank: usize,
    slot_index: usize,
    partner: Option<&PartnerRecord>,
    config: &ForwardEnumerationConfig,
    stats: &mut ForwardEnumerationStats,
    warnings: &mut Vec<ForwardWarning>,
    candidates: &mut BTreeMap<String, (Vec<String>, Vec<ForwardEnumerationSource>)>,
) -> bool {
    let mut matched = false;
    let other_canon = partner.map(|p| p.canonical_smiles.as_str());
    // [#N]-bearing templates (Issue #88) may have multiple validated
    // forward readings; try every one. Two readings producing the same
    // real outcome merge below (keyed on template_id/rule_name/slot_index/
    // partner, not on which reading matched), so this never inflates the
    // candidate list -- only `stats.duplicate_candidates_merged`, which is
    // accurate: it genuinely matched more than once.
    let mut any_ok = false;
    let mut last_err = None;
    for fwd_smirks in fwd_variants {
        let outcomes = match chematic::rxn::run_reactants(fwd_smirks, ordering) {
            Ok(o) => {
                any_ok = true;
                o
            }
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        for outcome in &outcomes {
            stats.raw_outcomes += 1;

            let products = match canonicalize_outcome(outcome) {
                Ok(p) => p,
                Err(code) => {
                    stats.invalid_outcomes_rejected += 1;
                    warnings.push(ForwardWarning {
                        code: code.to_string(),
                        template_id: Some(rule.template_id.clone()),
                        rule_name: Some(rule.name.clone()),
                        message: format!("outcome rejected: {code}"),
                    });
                    continue;
                }
            };

            if config.reject_no_op {
                let mut reactant_set: Vec<String> = match other_canon {
                    Some(o) => vec![known_canon.to_string(), o.to_string()],
                    None => vec![known_canon.to_string()],
                };
                reactant_set.sort_unstable();
                if products == reactant_set {
                    stats.no_op_outcomes_rejected += 1;
                    continue;
                }
            }

            if let Some(msg) = atom_charge_imbalance_diagnostic(ordering, outcome) {
                warnings.push(ForwardWarning {
                    code: "atom_balance_diagnostic".to_string(),
                    template_id: Some(rule.template_id.clone()),
                    rule_name: Some(rule.name.clone()),
                    message: msg,
                });
            }

            stats.accepted_outcomes_before_merge += 1;
            matched = true;

            let candidate_id = enumeration_candidate_id_for(known_canon, &products);
            let partner_ref = partner.map(|p| ForwardEnumerationPartnerRef {
                row_index: p.row_index,
                label: p.label.clone(),
                canonical_smiles: p.canonical_smiles.clone(),
            });
            let source = ForwardEnumerationSource {
                template_id: rule.template_id.clone(),
                rule_name: rule.name.clone(),
                template_weight: rule.weight,
                source_rank,
                slot_index,
                partner: partner_ref,
            };

            match candidates.entry(candidate_id) {
                Entry::Vacant(e) => {
                    e.insert((products, vec![source]));
                }
                Entry::Occupied(mut e) => {
                    stats.duplicate_candidates_merged += 1;
                    let (existing_products, sources) = e.get_mut();
                    debug_assert_eq!(
                        existing_products, &products,
                        "candidate_id collision: different product multisets hashed to the same ID"
                    );
                    let dup = sources.iter_mut().find(|s| {
                        s.template_id == source.template_id
                            && s.rule_name == source.rule_name
                            && s.slot_index == source.slot_index
                            && s.partner.as_ref().map(|p| p.row_index)
                                == source.partner.as_ref().map(|p| p.row_index)
                    });
                    match dup {
                        Some(existing) => {
                            existing.source_rank = existing.source_rank.min(source.source_rank);
                        }
                        None => sources.push(source),
                    }
                }
            }
        }
    }
    if !any_ok && let Some(e) = last_err {
        warnings.push(ForwardWarning {
            code: "combination_application_failed".to_string(),
            template_id: Some(rule.template_id.clone()),
            rule_name: Some(rule.name.clone()),
            message: format!("run_reactants failed: {e:?}"),
        });
    }
    matched
}

/// Enumerate forward reaction products reachable from a single known
/// reactant, with full candidate provenance, deterministic ranking, and
/// structured stats/warnings.
///
/// Bounded, template-guided enumeration -- not an open-ended generative
/// predictor. Unary templates apply directly. Binary (two-reactant)
/// templates try the known reactant in each compatible LHS slot and search
/// `partners` for the other slot; `partners` may be omitted, in which case
/// binary templates are skipped (counted + warned), not attempted with an
/// invented partner. Templates requiring two or more missing partners are
/// always counted and reported as unsupported, never silently skipped.
pub fn enumerate_products_detailed(
    known_reactant: &str,
    partners: Option<&[PartnerRecord]>,
    rules: &[RetroRule],
    config: &ForwardEnumerationConfig,
) -> Result<ForwardEnumerationReport> {
    if config.max_results == 0 {
        bail!("max_results must be greater than 0");
    }
    if config.max_partners_per_template == 0 {
        bail!("max_partners_per_template must be greater than 0");
    }
    if config.max_combinations == 0 {
        bail!("max_combinations must be greater than 0");
    }

    let known_mol = mol_from_smiles(known_reactant)
        .with_context(|| format!("known reactant {known_reactant:?} failed to parse"))?;
    let known_canon = canonical_smiles(&known_mol);
    let known_reactant_report = ForwardReactant {
        input_smiles: known_reactant.to_string(),
        canonical_smiles: known_canon.clone(),
        input_index: 0,
    };

    let partner_records: &[PartnerRecord] = partners.unwrap_or(&[]);
    let mut partner_mols: Vec<Molecule> = Vec::with_capacity(partner_records.len());
    for record in partner_records {
        let mol = mol_from_smiles(&record.canonical_smiles).with_context(|| {
            format!(
                "partner row {} ({:?}) failed to re-parse from its own canonical SMILES",
                record.row_index, record.canonical_smiles
            )
        })?;
        partner_mols.push(mol);
    }

    let mut stats = ForwardEnumerationStats {
        rules_loaded: rules.len(),
        partners_scanned: partner_records.len(),
        ..Default::default()
    };
    let mut warnings: Vec<ForwardWarning> = Vec::new();
    let mut candidates: BTreeMap<String, (Vec<String>, Vec<ForwardEnumerationSource>)> =
        BTreeMap::new();
    let mut matched_partner_rows: std::collections::HashSet<usize> =
        std::collections::HashSet::new();

    'templates: for (source_rank, rule) in rules.iter().enumerate() {
        if rule.smirks.is_empty() {
            stats.graph_rules_skipped += 1;
            continue;
        }
        stats.smirks_rules += 1;

        if !rule.weight.is_finite() {
            let msg = format!(
                "template {:?} has a non-finite weight ({}), excluded from consideration",
                rule.template_id, rule.weight
            );
            if config.strict_template_errors {
                bail!(msg);
            }
            warnings.push(ForwardWarning {
                code: "invalid_template_weight".to_string(),
                template_id: Some(rule.template_id.clone()),
                rule_name: Some(rule.name.clone()),
                message: msg,
            });
            continue;
        }

        stats.templates_inspected += 1;

        let fwd_variants = forward_smirks_variants(&rule.smirks);
        if fwd_variants.is_empty() {
            let msg = format!(
                "template {:?}: no valid forward SMIRKS reading",
                rule.template_id
            );
            if config.strict_template_errors {
                bail!(msg);
            }
            warnings.push(ForwardWarning {
                code: "invalid_forward_smirks".to_string(),
                template_id: Some(rule.template_id.clone()),
                rule_name: Some(rule.name.clone()),
                message: msg,
            });
            continue;
        }

        // Re-parses the first variant (already validated once inside
        // `forward_smirks_variants`) to get structural access to per-slot
        // atom maps for arity detection and spectator-slot analysis --
        // cheap for a short SMIRKS string, and this is the only place in
        // the crate that needs the parsed `Reaction` shape rather than just
        // knowing it parses. Every variant of a `[#N]`-bearing template
        // shares identical atom-map/connectivity structure by construction
        // (only the element/aromaticity annotation at existing positions
        // differs -- see `chem_env::expand_hash_atom_variants`), so arity
        // and spectator-slot classification are the same for all of them;
        // only the actual `run_reactants` call needs to try every variant
        // (see `apply_combination` below).
        let reaction = match chematic::rxn::parse_reaction(&fwd_variants[0]) {
            Ok(r) => r,
            Err(e) => {
                let msg = format!(
                    "template {:?}: forward SMIRKS failed to re-parse for arity/slot analysis: {e:?}",
                    rule.template_id
                );
                if config.strict_template_errors {
                    bail!(msg);
                }
                warnings.push(ForwardWarning {
                    code: "invalid_forward_smirks".to_string(),
                    template_id: Some(rule.template_id.clone()),
                    rule_name: Some(rule.name.clone()),
                    message: msg,
                });
                continue;
            }
        };

        let arity = reaction.reactants.len();
        let contributing = contributing_lhs_slots(&reaction);

        match arity {
            1 => {
                stats.templates_unary += 1;
                if !contributing[0] {
                    stats.spectator_slot_skips += 1;
                    continue;
                }
                if stats.combinations_attempted >= config.max_combinations {
                    stats.combinations_capped = true;
                    break 'templates;
                }
                stats.combinations_attempted += 1;
                let matched = apply_combination(
                    &fwd_variants,
                    &[&known_mol],
                    &known_canon,
                    rule,
                    source_rank,
                    0,
                    None,
                    config,
                    &mut stats,
                    &mut warnings,
                    &mut candidates,
                );
                if matched {
                    stats.slot_assignments_with_accepted_outcome += 1;
                }
            }
            2 => {
                if partner_records.is_empty() {
                    stats.templates_binary_skipped_no_partners += 1;
                    warnings.push(ForwardWarning {
                        code: "binary_template_skipped_no_partners".to_string(),
                        template_id: Some(rule.template_id.clone()),
                        rule_name: Some(rule.name.clone()),
                        message: "binary template requires --partners to enumerate its \
                                  missing reactant slot"
                            .to_string(),
                    });
                    continue;
                }
                if contributing.iter().any(|&c| c) {
                    stats.templates_binary_supported += 1;
                }

                for (slot_index, &is_contributing) in contributing.iter().enumerate() {
                    if !is_contributing {
                        stats.spectator_slot_skips += 1;
                        continue;
                    }
                    let mut slot_matched = false;
                    for (tried, (partner, partner_mol)) in
                        partner_records.iter().zip(partner_mols.iter()).enumerate()
                    {
                        if tried >= config.max_partners_per_template {
                            stats.partners_per_template_capped = true;
                            break;
                        }
                        if stats.combinations_attempted >= config.max_combinations {
                            stats.combinations_capped = true;
                            break 'templates;
                        }
                        stats.combinations_attempted += 1;

                        let ordering: [&Molecule; 2] = if slot_index == 0 {
                            [&known_mol, partner_mol]
                        } else {
                            [partner_mol, &known_mol]
                        };

                        let matched = apply_combination(
                            &fwd_variants,
                            &ordering,
                            &known_canon,
                            rule,
                            source_rank,
                            slot_index,
                            Some(partner),
                            config,
                            &mut stats,
                            &mut warnings,
                            &mut candidates,
                        );
                        if matched {
                            slot_matched = true;
                            matched_partner_rows.insert(partner.row_index);
                        }
                    }
                    if slot_matched {
                        stats.slot_assignments_with_accepted_outcome += 1;
                    }
                }
            }
            _ => {
                stats.templates_unsupported_arity += 1;
                warnings.push(ForwardWarning {
                    code: "template_arity_unsupported".to_string(),
                    template_id: Some(rule.template_id.clone()),
                    rule_name: Some(rule.name.clone()),
                    message: format!(
                        "template requires {arity} reactant slots; enumerate currently supports \
                         at most one missing partner (arity <= 2), reported as unsupported \
                         rather than silently skipped"
                    ),
                });
            }
        }
    }

    stats.partners_matched = matched_partner_rows.len();
    stats.candidates_before_limit = candidates.len();

    let mut built: Vec<ForwardEnumerationCandidate> = candidates
        .into_iter()
        .map(|(candidate_id, (products, mut sources))| {
            sources.sort_by(|a, b| {
                b.template_weight
                    .total_cmp(&a.template_weight)
                    .then_with(|| a.template_id.cmp(&b.template_id))
                    .then_with(|| a.rule_name.cmp(&b.rule_name))
                    .then_with(|| a.slot_index.cmp(&b.slot_index))
                    .then_with(|| {
                        a.partner
                            .as_ref()
                            .map(|p| p.row_index)
                            .cmp(&b.partner.as_ref().map(|p| p.row_index))
                    })
            });
            let proposal_score = sources
                .iter()
                .map(|s| s.template_weight)
                .fold(f64::NEG_INFINITY, f64::max);
            ForwardEnumerationCandidate {
                candidate_id,
                products,
                rank: 0,
                proposal_score,
                sources,
            }
        })
        .collect();

    built.sort_by(|a, b| {
        b.proposal_score
            .total_cmp(&a.proposal_score)
            .then_with(|| b.sources.len().cmp(&a.sources.len()))
            .then_with(|| a.products.cmp(&b.products))
            .then_with(|| a.candidate_id.cmp(&b.candidate_id))
    });

    let results_capped = built.len() > config.max_results;
    built.truncate(config.max_results);
    for (i, c) in built.iter_mut().enumerate() {
        c.rank = i;
    }

    stats.candidates_returned = built.len();
    stats.results_capped = results_capped;
    stats.truncated =
        stats.partners_per_template_capped || stats.combinations_capped || stats.results_capped;

    let mut seen_warnings = std::collections::HashSet::new();
    warnings.retain(|w| {
        seen_warnings.insert((
            w.code.clone(),
            w.template_id.clone(),
            w.rule_name.clone(),
            w.message.clone(),
        ))
    });

    Ok(ForwardEnumerationReport {
        schema_version: FORWARD_ENUMERATION_REPORT_SCHEMA_VERSION,
        known_reactant: known_reactant_report,
        candidates: built,
        stats,
        warnings,
        // Populated by the caller from `PartnerLoadOutcome` -- this function
        // only receives already-loaded `PartnerRecord`s, not raw file lines.
        partner_load_warnings: Vec::new(),
    })
}
