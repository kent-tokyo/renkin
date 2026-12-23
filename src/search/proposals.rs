//! Per-expansion proposal handling: generators, dedup and reranking.

use super::*;

pub(super) fn node_is_direct_generator(node: &Node) -> bool {
    node.path
        .as_ref()
        .and_then(|path| path.expansions.get(path.entry_index))
        .is_some_and(|entry| entry.rule_name == "direct_generator")
}

/// Convert checked direct-generator output into the same lightweight
/// expansion representation used by native rules. This is deliberately a
/// separate helper: generator transport/SMILES validation happens at the
/// adapter boundary, while frontier insertion remains subject to the normal
/// deduplication, heuristic, stock, and completed-route integrity checks.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct DirectGeneratorDiagnostics {
    pub(super) proposals: u64,
    pub(super) admitted: u64,
    pub(super) integrity_rejected: u64,
    pub(super) parse_rejected: u64,
    pub(super) same_target_rejected: u64,
}

pub(super) fn direct_generator_entries(
    generator: &dyn RetroGenerator,
    target: &str,
    depth: u32,
    molecule_cache: &mut FxHashMap<Arc<str>, Arc<Molecule>>,
) -> (Vec<RetroEntry>, DirectGeneratorDiagnostics) {
    let context = RetroGenerationContext {
        depth,
        max_proposals: MAX_DIRECT_GENERATOR_PROPOSALS,
    };
    let Ok(decision) = generator.propose_checked(target, &context) else {
        return (Vec::new(), DirectGeneratorDiagnostics::default());
    };
    let mut diagnostics = DirectGeneratorDiagnostics {
        proposals: decision.proposals.len() as u64,
        ..Default::default()
    };
    let max_source_rank = decision
        .proposals
        .iter()
        .map(|proposal| proposal.provenance.source_rank)
        .max()
        .unwrap_or(0);
    let entries = decision
        .proposals
        .into_iter()
        .filter_map(|proposal| {
            // A direct proposal is still only a candidate, but proposals
            // that already violate RENKIN's route-integrity boundary can
            // never become a strict route by adding downstream steps. Drop
            // those before allocating frontier state. This is intentionally
            // limited to the opt-in direct-generator arm; native candidates
            // retain their established behavior and the staged retry can
            // therefore never regress an existing native success.
            if !route_integrity_defects(
                &crate::retro_generator::proposal_to_route(&proposal),
                target,
            )
            .is_empty()
            {
                diagnostics.integrity_rejected += 1;
                return None;
            }
            let mut precursors = Vec::with_capacity(proposal.precursors.len());
            for smiles in proposal.precursors {
                let Ok(mol) = mol_from_smiles(&smiles) else {
                    diagnostics.parse_rejected += 1;
                    return None;
                };
                let mol = standardize(&mol, &crate::chem_env::STANDARDIZE_OPTS);
                let canonical = to_canonical(&mol);
                if canonical == target {
                    diagnostics.same_target_rejected += 1;
                    return None;
                }
                precursors.push(crate::chem_env::PrecursorMol {
                    smiles: canonical,
                    mol,
                });
            }
            let step_cost = step_cost_iter(precursors.iter().map(|p| &p.mol));
            // Preserve the generator's explicit rank as a small
            // ordering-only signal. The bounded 0.02 correction is much
            // smaller than the chemistry-derived cost and is used only for
            // the opt-in direct-generator arm; native candidates retain
            // their original score. This makes source rank useful without
            // pretending it is a calibrated synthesis cost.
            let rank_bonus = if max_source_rank == 0 {
                0.0
            } else {
                0.02 * (max_source_rank.saturating_sub(proposal.provenance.source_rank) as f64
                    / max_source_rank as f64)
            };
            let precursor_smiles = precursors
                .into_iter()
                .map(|precursor| {
                    let smiles = Arc::<str>::from(precursor.smiles);
                    molecule_cache
                        .entry(Arc::clone(&smiles))
                        .or_insert_with(|| Arc::new(precursor.mol));
                    smiles
                })
                .collect();
            diagnostics.admitted += 1;
            Some(RetroEntry {
                rule_name: "direct_generator".to_owned(),
                template_id: format!(
                    "generator:{}:{}",
                    proposal.provenance.generator_id, proposal.candidate_id
                ),
                step_cost: step_cost - rank_bonus,
                precursor_smiles,
            })
        })
        .collect::<Vec<_>>();
    (entries, diagnostics)
}

/// Issue #101 / Phase 1B accounting for one node's expansion:
/// count (a) proposals from *different* templates whose precursor SMILES
/// multiset (sorted) is identical to an already-seen one -- same as the
/// original Issue #101 counter -- and (b) how many candidates would remain
/// under two dedup strategies (same-template-only vs. cross-template).
/// Search applies the provenance-preserving same-template variant before
/// child materialization; cross-template merging remains diagnostics-only
/// because it would discard distinct evidence/provenance.
///
/// Returns `(cross_template_duplicates, after_same_template_dedup,
/// after_cross_template_dedup)`.
pub(super) fn dedup_counts(entries: &[RetroEntry]) -> (u64, u64, u64) {
    let mut cross_template_duplicates = 0u64;
    // Keyed by (template_id, sorted precursor signature): collapses only
    // exact same-template repeats.
    let mut seen_same_template: FxHashSet<(&str, SmallVec<[&str; 4]>)> = FxHashSet::default();
    // Keyed by sorted precursor signature alone: collapses regardless of template.
    let mut seen_cross_template: FxHashMap<SmallVec<[&str; 4]>, &str> = FxHashMap::default();
    for e in entries {
        let mut sig: SmallVec<[&str; 4]> = e
            .precursor_smiles
            .iter()
            .map(|precursor| precursor.as_ref())
            .collect();
        sig.sort_unstable();
        seen_same_template.insert((e.template_id.as_str(), sig.clone()));
        match seen_cross_template.get(sig.as_slice()) {
            Some(&prev_template) if prev_template != e.template_id => {
                cross_template_duplicates += 1;
            }
            Some(_) => {}
            None => {
                seen_cross_template.insert(sig, e.template_id.as_str());
            }
        }
    }
    (
        cross_template_duplicates,
        seen_same_template.len() as u64,
        seen_cross_template.len() as u64,
    )
}

/// Insert the provenance-preserving key used by the hot child-materialization
/// loop. Returns `false` only for an exact repeat from the same template;
/// identical precursors from another template remain distinct evidence.
pub(super) fn insert_same_template_signature<'a>(
    seen: &mut FxHashSet<(&'a str, SmallVec<[&'a str; 4]>)>,
    entry: &'a RetroEntry,
) -> bool {
    let mut signature: SmallVec<[&str; 4]> = entry
        .precursor_smiles
        .iter()
        .map(|smiles| smiles.as_ref())
        .collect();
    signature.sort_unstable();
    seen.insert((entry.template_id.as_str(), signature))
}

pub(super) fn insert_cross_template_signature<'a>(
    seen: &mut FxHashSet<SmallVec<[&'a str; 4]>>,
    entry: &'a RetroEntry,
) -> bool {
    let mut signature: SmallVec<[&str; 4]> = entry
        .precursor_smiles
        .iter()
        .map(|smiles| smiles.as_ref())
        .collect();
    signature.sort_unstable();
    seen.insert(signature)
}

/// Issue #101 Task 35 runtime integration: score one expansion's raw
/// proposals with `reranker`, exactly as the offline pool pipeline scores a
/// candidate pool, and return a `candidate_id -> bonus` map on
/// `template_bonus`'s own [0.0, 0.2] scale.
///
/// Two fidelity requirements, both load-bearing:
///  - Candidates are built via [`crate::candidate::merge_into_candidates`],
///    the same merge the offline exporter (`src/pool_export.rs`) uses --
///    `entries` in the caller stays one `RetroEntry` per raw proposal
///    (crowd-out diagnostics deliberately never merges at search time), but
///    the reranker must see exactly the same candidate identities the model
///    was trained to rank, or the score-to-candidate mapping is not the one
///    that was validated.
///  - `extract_features` is called with `stock: None`, matching
///    `src/bin/pool_gen.rs`'s own `/* stock */ None` -- the offline training
///    pool was built without a stock (`fraction_precursors_in_stock` /
///    `all_precursors_in_stock` were `missing` for every training row), so
///    passing this call site's real `env` stock would feed the frozen model
///    a feature distribution it never saw in training, even though a stock
///    happens to be available here.
///
/// Rank (not raw score) becomes the bonus, via a total, content-based order
/// (`reranker_score` descending, `candidate_id` ascending as tie-break --
/// `apply_retro` runs in parallel on native, so proposal order alone is not
/// a stable tie-break and this must not depend on it). The bonus REPLACES
/// `template_bonus`/`ReactionPrior::prior` at the call site, it is never
/// added on top: summing both would push the effective step-cost bonus
/// outside the calibrated range the A*/beam-prune g/h split assumes, and
/// would stop this from being an ordering-only change.
pub(super) fn cached_one_step_stock_terminal(
    smiles: &str,
    retro_cache: &RetroCache,
    env: &ChemEnv,
) -> Option<bool> {
    let entries = retro_cache.get(smiles)?;
    Some(entries.iter().any(|entry| {
        !entry.precursor_smiles.is_empty()
            && entry
                .precursor_smiles
                .iter()
                .all(|precursor| env.is_search_terminal_smiles(precursor))
    }))
}

pub(super) fn reranker_rank_bonuses(
    reranker: &dyn crate::candidate::CandidateReranker,
    target_smi: &str,
    target_mol: &crate::chem_env::Molecule,
    raw_proposals: &[crate::candidate::RawCandidate],
    templates_by_id: &std::collections::HashMap<String, &RetroRule>,
    ranking_context: &crate::candidate::CandidateRankingContext<'_>,
) -> anyhow::Result<FxHashMap<String, f64>> {
    let mut candidates = crate::candidate::merge_into_candidates(target_smi, raw_proposals)?;
    for c in candidates.iter_mut() {
        c.features = crate::candidate::extract_features(c, target_mol, templates_by_id, None);
    }
    reranker.score_pool_with_context(target_smi, &mut candidates, ranking_context)?;
    candidates.sort_by(|a, b| {
        b.reranker_score
            .partial_cmp(&a.reranker_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.candidate_id.cmp(&b.candidate_id))
    });
    let n = candidates.len();
    Ok(candidates
        .into_iter()
        .enumerate()
        .map(|(rank, c)| (c.candidate_id, crate::score::rank_bonus(rank, n)))
        .collect())
}

/// Classify a template's provenance from its stable identity and SMIRKS
/// (competitive-diagnostics program, Phase 1B). Read-only: does not touch
/// rule loading or application.
pub(super) fn classify_provenance(template_id: &str, smirks: &str) -> CandidateProvenance {
    if template_id.starts_with("rule:") {
        CandidateProvenance::Handcrafted
    } else if smirks.contains("[#") {
        CandidateProvenance::HashAtom
    } else {
        CandidateProvenance::FileBacked
    }
}
