//! Forward prediction from a known set of reactants.

use super::*;

/// Predict forward reaction products for a given set of reactants, with full
/// candidate provenance, deterministic ranking, and structured stats/warnings.
///
/// Pipeline order: parse reactants (preserving caller order) -> for each
/// SMIRKS-backed rule, reverse+validate its template, apply it, and treat
/// each `run_reactants` outcome as one independent candidate -> merge
/// outcomes whose canonical product multiset is identical, across templates,
/// retaining full source provenance -> sort deterministically -> apply
/// `max_results`. `max_results` is applied only after outcome separation and
/// candidate merge, never before.
///
/// Graph-based rules (empty `smirks`) are skipped -- they have no reversible
/// template string -- and counted in `stats.graph_rules_skipped`, not
/// treated as an error.
pub fn predict_products_detailed(
    reactants: &[&str],
    rules: &[RetroRule],
    config: &ForwardPredictConfig,
) -> Result<ForwardPredictionReport> {
    predict_products_inner(reactants, rules, config, None)
}

/// [`predict_products_detailed`] against a rule set whose forward SMIRKS were
/// already reversed, validated and compiled once by
/// [`PreparedForwardRules::new`]. The result is identical; only the repeated
/// per-call SMIRKS parsing is avoided. `prepared` must have been built from the
/// same `rules` slice (checked: a length mismatch is an error).
pub fn predict_products_prepared(
    reactants: &[&str],
    rules: &[RetroRule],
    prepared: &PreparedForwardRules,
    config: &ForwardPredictConfig,
) -> Result<ForwardPredictionReport> {
    if prepared.rules.len() != rules.len() {
        bail!(
            "prepared forward rules were built for {} rules but {} were supplied",
            prepared.rules.len(),
            rules.len()
        );
    }
    predict_products_inner(reactants, rules, config, Some(prepared))
}

pub(super) fn predict_products_inner(
    reactants: &[&str],
    rules: &[RetroRule],
    config: &ForwardPredictConfig,
    prepared: Option<&PreparedForwardRules>,
) -> Result<ForwardPredictionReport> {
    if config.max_results == 0 {
        bail!("max_results must be greater than 0");
    }
    if reactants.is_empty() {
        bail!("at least one reactant is required");
    }
    #[cfg(test)]
    PREDICT_DETAILED_CALL_COUNT.with(|c| c.set(c.get() + 1));

    let mut reactant_mols = Vec::with_capacity(reactants.len());
    for (idx, smiles) in reactants.iter().enumerate() {
        let mol = mol_from_smiles(smiles)
            .with_context(|| format!("reactant {idx} ({smiles:?}) failed to parse"))?;
        reactant_mols.push(mol);
    }
    // Caller-supplied order is never *sorted* -- it's reported verbatim in
    // `forward_reactants` below (`input_index`) and is always one of the
    // orderings tried against `run_reactants` (see `reactant_orderings`).
    // Additional orderings may also be tried, since `run_reactants` binds
    // reactant slots to SMIRKS components positionally; trying more
    // orderings is not the same as reordering the caller's input. The
    // candidate-identity fingerprint below separately uses a sorted copy.
    let mol_refs: Vec<&Molecule> = reactant_mols.iter().collect();

    let forward_reactants: Vec<ForwardReactant> = reactants
        .iter()
        .zip(reactant_mols.iter())
        .enumerate()
        .map(|(input_index, (smi, mol))| ForwardReactant {
            input_smiles: (*smi).to_string(),
            canonical_smiles: canonical_smiles(mol),
            input_index,
        })
        .collect();

    let mut reactant_canon: Vec<String> = forward_reactants
        .iter()
        .map(|r| r.canonical_smiles.clone())
        .collect();
    reactant_canon.sort_unstable();

    let mut stats = ForwardStats {
        rules_loaded: rules.len(),
        ..Default::default()
    };
    let mut warnings: Vec<ForwardWarning> = Vec::new();

    let (orderings, permutations_capped) = reactant_orderings(&mol_refs, &reactant_canon);
    if permutations_capped {
        warnings.push(ForwardWarning {
            code: "reactant_permutations_capped".to_string(),
            template_id: None,
            rule_name: None,
            message: format!(
                "{} reactants exceeds the {MAX_PERMUTED_REACTANTS}-reactant cap on trying \
                 every ordering against multi-component templates; only the supplied order \
                 was tried, so candidates that require a different ordering may be missing",
                mol_refs.len()
            ),
        });
    }

    // Keyed by candidate_id -> (products, sources). BTreeMap keeps iteration
    // order deterministic (candidate_id lexicographic) independent of the
    // final explicit sort below.
    let mut candidates: BTreeMap<String, (Vec<String>, Vec<ForwardCandidateSource>)> =
        BTreeMap::new();

    for (source_rank, rule) in rules.iter().enumerate() {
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

        stats.templates_attempted += 1;

        let owned_variants;
        let fwd_variants: &[PreparedForwardVariant] = match prepared {
            Some(p) => &p.rules[source_rank].variants,
            None => {
                owned_variants = forward_smirks_variants(&rule.smirks)
                    .into_iter()
                    .map(PreparedForwardVariant::uncompiled)
                    .collect::<Vec<_>>();
                &owned_variants
            }
        };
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

        // `run_reactants` matches reactant slots to SMIRKS components
        // positionally, so every distinct ordering computed above is tried;
        // an ordering that doesn't match the template's arity/shape just
        // contributes no outcomes, not an error. Only report an error if
        // every (variant, ordering) pair failed. A [#N]-bearing template
        // may have multiple validated readings (Issue #88); trying all of
        // them can produce the same real outcome more than once, but the
        // candidate merge below dedupes by (candidate_id, template_id,
        // rule_name), so this never inflates the final candidate list.
        let mut outcomes: Vec<Vec<Molecule>> = Vec::new();
        let mut last_err: Option<String> = None;
        for fwd in fwd_variants {
            for ordering in &orderings {
                match fwd.run(ordering) {
                    Ok(o) => outcomes.extend(o),
                    Err(e) => last_err = Some(e),
                }
            }
        }

        if outcomes.is_empty() {
            if let Some(e) = last_err {
                stats.template_application_errors += 1;
                let msg = format!("template {:?}: run_reactants failed: {e}", rule.template_id);
                if config.strict_template_errors {
                    bail!(msg);
                }
                warnings.push(ForwardWarning {
                    code: "template_application_failed".to_string(),
                    template_id: Some(rule.template_id.clone()),
                    rule_name: Some(rule.name.clone()),
                    message: msg,
                });
            }
            continue;
        }
        stats.templates_matched += 1;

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

            if config.reject_no_op && products == reactant_canon {
                stats.no_op_outcomes_rejected += 1;
                continue;
            }

            if let Some(msg) = atom_charge_imbalance_diagnostic(&mol_refs, outcome) {
                warnings.push(ForwardWarning {
                    code: "atom_balance_diagnostic".to_string(),
                    template_id: Some(rule.template_id.clone()),
                    rule_name: Some(rule.name.clone()),
                    message: msg,
                });
            }

            stats.accepted_outcomes_before_merge += 1;

            let candidate_id = candidate_id_for(&reactant_canon, &products);
            let source = ForwardCandidateSource {
                template_id: rule.template_id.clone(),
                rule_name: rule.name.clone(),
                template_weight: rule.weight,
                source_rank,
            };

            match candidates.entry(candidate_id) {
                Entry::Vacant(e) => {
                    e.insert((products, vec![source]));
                }
                Entry::Occupied(mut e) => {
                    stats.duplicate_candidates_merged += 1;
                    let (existing_products, sources) = e.get_mut();
                    // A candidate_id collision between two different product
                    // multisets would silently corrupt merging -- catch it
                    // immediately in debug/test builds rather than let it
                    // manifest as a mysteriously wrong `products` field.
                    debug_assert_eq!(
                        existing_products, &products,
                        "candidate_id collision: different product multisets hashed to the same ID"
                    );
                    match sources.iter_mut().find(|s| {
                        s.template_id == source.template_id && s.rule_name == source.rule_name
                    }) {
                        // The same (template_id, rule_name) reached this
                        // candidate again, possibly with a different weight
                        // or source_rank (e.g. a caller-supplied `rules`
                        // slice with near-duplicate entries) -- merge
                        // deterministically (max weight, min source_rank)
                        // rather than silently keeping whichever arrived
                        // first.
                        Some(existing) => {
                            if source.template_weight > existing.template_weight {
                                existing.template_weight = source.template_weight;
                            }
                            existing.source_rank = existing.source_rank.min(source.source_rank);
                        }
                        None => sources.push(source),
                    }
                }
            }
        }
    }

    stats.candidates_before_limit = candidates.len();

    let mut built: Vec<ForwardCandidate> = candidates
        .into_iter()
        .map(|(candidate_id, (products, mut sources))| {
            sources.sort_by(|a, b| {
                b.template_weight
                    .total_cmp(&a.template_weight)
                    .then_with(|| a.template_id.cmp(&b.template_id))
                    .then_with(|| a.rule_name.cmp(&b.rule_name))
            });
            let proposal_score = sources
                .iter()
                .map(|s| s.template_weight)
                .fold(f64::NEG_INFINITY, f64::max);
            ForwardCandidate {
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

    let truncated = built.len() > config.max_results;
    built.truncate(config.max_results);
    for (i, c) in built.iter_mut().enumerate() {
        c.rank = i;
    }

    stats.candidates_returned = built.len();
    stats.truncated = truncated;

    // A symmetric multi-reactant template can raise the exact same
    // diagnostic from more than one tried reactant ordering (e.g. the same
    // invalid/no-op outcome found twice) -- dedupe by full content, keeping
    // first-seen order (via `Vec::retain`'s in-order traversal), so a
    // caller sees each distinct warning once rather than once per ordering
    // that happened to rediscover it.
    let mut seen_warnings = std::collections::HashSet::new();
    warnings.retain(|w| {
        seen_warnings.insert((
            w.code.clone(),
            w.template_id.clone(),
            w.rule_name.clone(),
            w.message.clone(),
        ))
    });

    Ok(ForwardPredictionReport {
        schema_version: FORWARD_REPORT_SCHEMA_VERSION,
        reactants: forward_reactants,
        candidates: built,
        stats,
        warnings,
    })
}

/// Expands a report's merged candidates back into the legacy
/// [`ForwardPrediction`] shape: candidates in their final rank order, each
/// candidate's sources in their own deterministic order, one legacy record
/// per source -- then truncates the resulting **flat record list** to
/// `max_results`. This is the only place that decides the final legacy
/// record count; a caller wanting `result.len() <= max_results` to hold
/// must pass a `report` built with an effectively unlimited
/// `ForwardPredictConfig::max_results` (see [`predict_products`]), since
/// truncating candidates first and expanding after could yield either more
/// or fewer than `max_results` records.
pub fn legacy_predictions_from_report(
    report: &ForwardPredictionReport,
    max_results: usize,
) -> Vec<ForwardPrediction> {
    let mut out = Vec::new();
    for candidate in &report.candidates {
        for source in &candidate.sources {
            out.push(ForwardPrediction {
                template: source.rule_name.clone(),
                products: candidate.products.clone(),
                weight: source.template_weight,
            });
        }
    }
    out.truncate(max_results);
    out
}

/// Predict forward reaction products for a given set of reactants.
///
/// Backward-compatible wrapper over [`predict_products_detailed`]. The
/// legacy [`ForwardPrediction`] shape cannot express multiple templates
/// converging on the same product set, so each contributing source is
/// expanded back into its own record -- the same `template` name may
/// legitimately appear more than once. This is not deprecated: new
/// integrations should prefer [`predict_products_detailed`], which retains
/// full candidate/source provenance and structured stats/warnings --
/// notably including [`ForwardWarning`]s, which this function's signature
/// has no way to return; if you need visibility into template-level
/// failures, call [`predict_products_detailed`] directly.
///
/// `max_results` bounds the final flat record count
/// (`result.len() <= max_results` always holds): every candidate is
/// generated internally (not capped at the candidate level) before
/// expanding to legacy records and truncating, since one candidate can
/// expand into several records (one per source).
///
/// `max_results == 0` returns an empty result here (matching this function's
/// pre-existing behavior), unlike [`predict_products_detailed`], which
/// treats it as an invalid argument -- see that function's docs.
pub fn predict_products(
    reactants: &[&str],
    rules: &[RetroRule],
    max_results: usize,
) -> Result<Vec<ForwardPrediction>> {
    if max_results == 0 {
        return Ok(Vec::new());
    }
    let config = ForwardPredictConfig {
        max_results: usize::MAX,
        ..Default::default()
    };
    let report = predict_products_detailed(reactants, rules, &config)?;
    Ok(legacy_predictions_from_report(&report, max_results))
}
