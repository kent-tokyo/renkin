//! Raw rule application shared with route search.

use super::*;

/// Per-candidate verdict for the target-element accounting check
/// (`docs/design/candidate-time-element-accounting-gate-v0.md`), mirrors
/// [`crate::spectator_bond::SpectatorBondGateVerdict`]'s shape -- an
/// explicit three-way enum, never an implicit bool, so "not evaluated" can
/// never be silently conflated with "passed". Unlike `SpectatorBondLoss`,
/// `Rejected` carries no findings payload: the element-count mismatch
/// itself, recomputed on demand from `step_element_accounting`, is the
/// whole story, there's no bond-level detail to attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementAccountingGateVerdict {
    Accepted,
    Rejected,
    NotEvaluable,
}

impl From<Option<bool>> for ElementAccountingGateVerdict {
    /// Maps [`crate::synthesizability::step_element_accounting`]'s
    /// `Option<bool>` directly: `Some(true)` -> `Accepted`, `Some(false)`
    /// -> `Rejected`, `None` (parse failure) -> `NotEvaluable`.
    fn from(accounted: Option<bool>) -> Self {
        match accounted {
            Some(true) => Self::Accepted,
            Some(false) => Self::Rejected,
            None => Self::NotEvaluable,
        }
    }
}

/// One raw one-step retrosynthetic proposal: a single rule application
/// against a single target, before candidate-level canonical merge.
pub struct RawCandidate {
    pub rule_name: String,
    pub template_id: String,
    pub rule_weight: f64,
    pub original_rank: usize,
    pub upstream_score: Option<f32>,
    pub upstream_score_status: UpstreamScoreStatus,
    pub precursors: Vec<PrecursorMol>,
    /// Always populated (design doc §4), even under
    /// [`crate::search::ElementAccountingGatePolicy::Off`] -- `NotEvaluable`
    /// in that case, without ever calling `step_element_accounting` (no
    /// parse cost paid on the default path, same rationale as
    /// `spectator_bond_policy`'s own opt-in guard).
    pub element_accounting_gate: ElementAccountingGateVerdict,
}

/// [`crate::search::ElementAccountingGatePolicy::Gated`]'s own diagnostic
/// trail for a candidate it excluded -- mirrors
/// [`crate::spectator_bond::GatedCandidateRecord`]'s rule/template/precursor
/// fields, minus a findings payload (design doc §4: no bond-level detail to
/// attach here, the mismatch is recomputable on demand from the SMILES
/// already in this record) plus the target SMILES, so an exclusion is never
/// silent.
#[derive(Debug, Clone, Serialize)]
pub struct ElementAccountingGatedCandidateRecord {
    pub rule_name: String,
    pub template_id: String,
    pub target_smiles: String,
    pub precursor_smiles: Vec<String>,
}

/// Apply every rule in `active_rules` to `target_mol`, exactly as
/// `find_routes`' retro-cache-miss branch does. Shared verbatim by both
/// callers -- see module doc. `active_rules` is the caller's own selection
/// (already mode-specific); this function does not choose rules itself.
///
/// `ring` defaults to `RingContextConfig::Disabled`, which reproduces
/// pre-existing behaviour exactly (delegates straight to `apply_retro`,
/// unchanged). Returns per-call ring-context diagnostics
/// alongside the candidates so a serial caller (`find_routes`'s A* loop)
/// can accumulate them across many `raw_propose` calls without needing a
/// shared mutex here.
///
/// `spectator_bond_policy`: opt-in (see
/// `SearchConfig::spectator_bond_policy`'s own doc for why) -- `Off` skips
/// `spectator_bond::detect_case_a`/`detect_case_b` entirely for every rule
/// this call considers, returning an empty findings `Vec` and an empty
/// gated-out `Vec`, byte-for-byte identical to this function's own
/// pre-existing return shape before either existed. `DiagnosticsOnly` runs
/// both detectors against `target_mol` for every rule with a non-empty
/// `smirks` (graph-based rules have nothing to analyze, same short-circuit
/// the detectors apply themselves) and returns every finding, regardless
/// of whether that rule's own application happened to yield a candidate
/// here -- detection is about the rule/target pair, not about this call's
/// own candidate-filtering outcome. `Gated` additionally correlates each
/// candidate this call actually produced against those findings via
/// [`crate::spectator_bond::gate_candidates`] and drops the ones it
/// resolves with confidence, returning each dropped one (with its
/// findings) in the fourth tuple element instead.
///
/// `element_accounting_policy`: opt-in (see
/// `SearchConfig::element_accounting_policy`'s own doc), an independent
/// axis from `spectator_bond_policy` -- `Off` sets every candidate's
/// [`ElementAccountingGateVerdict`] to `NotEvaluable` without ever calling
/// `step_element_accounting`, so no parsing cost is paid on the default
/// path, byte-for-byte identical to this function's own pre-existing
/// return shape before this gate existed (empty fifth tuple element).
/// `DiagnosticsOnly` computes and attaches the real verdict to every
/// candidate but never excludes one. `Gated` additionally drops candidates
/// whose verdict is `Rejected`, recording each in the fifth tuple element.
/// Evaluated after spectator-bond gating so that mechanism's own candidate
/// set and diagnostics are completely unaffected by this one existing.
/// One rule's own contribution to a [`raw_propose`] call: its surviving
/// candidates, ring-context diagnostics, SpectatorBondLoss findings,
/// spectator-bond gated-out records, and element-accounting gated-out
/// records. Named here only because clippy's `type_complexity` lint flags
/// the equivalent 5-tuple inline; not otherwise a meaningful abstraction
/// boundary.
pub(super) type PerRuleProposal = (
    Vec<RawCandidate>,
    crate::ring_context::RingContextDiagnostics,
    Vec<crate::spectator_bond::SpectatorBondLossFinding>,
    Vec<crate::spectator_bond::GatedCandidateRecord>,
    Vec<ElementAccountingGatedCandidateRecord>,
);

pub(crate) fn raw_propose(
    target_mol: &Molecule,
    target_smi: &str,
    active_rules: &[ScoredRuleRef<'_>],
    prepared_rules: Option<&crate::chem_env::PreparedRuleSet>,
    ring: crate::ring_context::RingContextArgs,
    spectator_bond_policy: crate::spectator_bond::SpectatorBondPolicy,
    element_accounting_policy: crate::search::ElementAccountingGatePolicy,
) -> (
    Vec<RawCandidate>,
    crate::ring_context::RingContextDiagnostics,
    Vec<crate::spectator_bond::SpectatorBondLossFinding>,
    Vec<crate::spectator_bond::GatedCandidateRecord>,
    Vec<ElementAccountingGatedCandidateRecord>,
) {
    use crate::search::ElementAccountingGatePolicy;
    use crate::spectator_bond::SpectatorBondPolicy;

    let target_inventory = crate::search::element_inventory_from_molecule(target_mol);

    // Run the cheap conservative screens sequentially before entering Rayon.
    // The extracted-template corpus is large, while only a subset can match a
    // given target. Scheduling thousands of immediately-empty Rayon jobs costs
    // more than one cache-friendly pass, and this also resolves each prepared
    // rule exactly once for the later expensive reaction application.
    let applicable_rules: Vec<(
        &ScoredRuleRef<'_>,
        Option<&crate::chem_env::PreparedRetroRule>,
    )> = active_rules
        .iter()
        .filter_map(|r| {
            if r.rule.required_elements != 0
                && (target_inventory.element_mask & r.rule.required_elements
                    != r.rule.required_elements)
            {
                return None;
            }
            let prepared = prepared_rules.and_then(|rules| rules.get(r.rule));
            if prepared.is_some_and(|rule| !rule.matches_inventory(&target_inventory)) {
                return None;
            }
            Some((r, prepared))
        })
        .collect();

    // Ring perception is target-specific but rule-independent. chematic's
    // default SMARTS entry point computes SSSR per query; prepared proposal
    // computes it once here and shares it across every active rule.
    let target_rings = applicable_rules
        .iter()
        .any(|(_, prepared)| prepared.is_some())
        .then(|| chematic::perception::find_sssr(target_mol));

    #[cfg(not(target_arch = "wasm32"))]
    let iter = applicable_rules.par_iter();
    #[cfg(target_arch = "wasm32")]
    let iter = applicable_rules.iter();

    // Production-default fast path. The general path below must retain one
    // diagnostics tuple per rule so it can merge optional ring/spectator/
    // accounting findings deterministically. With all three policies off,
    // those tuples contain four empty Vecs and a zeroed diagnostics struct;
    // collecting thousands of them per expanded molecule is pure overhead.
    // `flat_map_iter` preserves the ordered parallel iterator's rule/outcome
    // order while emitting RawCandidate values directly.
    if matches!(
        ring.config,
        crate::ring_context::RingContextConfig::Disabled
    ) && spectator_bond_policy == SpectatorBondPolicy::Off
        && element_accounting_policy == ElementAccountingGatePolicy::Off
    {
        let expand = |&(r, prepared): &(
            &ScoredRuleRef<'_>,
            Option<&crate::chem_env::PreparedRetroRule>,
        )| {
            let mut diag = crate::ring_context::RingContextDiagnostics::default();
            crate::ring_context::apply_retro_with_policy_prepared(
                target_mol,
                r.rule,
                &ring.config,
                &mut diag,
                prepared,
                target_rings.as_ref(),
            )
            .into_iter()
            .filter(|precs| !precs.is_empty() && !precs.iter().any(|p| p.smiles == target_smi))
            .map(move |precs| RawCandidate {
                rule_name: r.rule.name.to_string(),
                template_id: r.rule.template_id.clone(),
                rule_weight: r.rule.weight,
                original_rank: r.source_rank,
                upstream_score: r.upstream_score,
                upstream_score_status: r.upstream_score_status,
                precursors: precs,
                element_accounting_gate: ElementAccountingGateVerdict::NotEvaluable,
            })
            .collect::<Vec<_>>()
        };
        // Rayon setup/synchronization costs dominate when bond-index
        // retrieval leaves only a handful of applicable rules. Keep the
        // large-pool path parallel, but use the same ordered iterator logic
        // sequentially for small pools; candidate ordering and contents are
        // unchanged.
        if applicable_rules.len() < 32 {
            let raw = applicable_rules.iter().flat_map(expand).collect();
            return (
                raw,
                crate::ring_context::RingContextDiagnostics::default(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        let raw = iter.flat_map_iter(expand).collect();
        #[cfg(target_arch = "wasm32")]
        let raw = iter.flat_map(expand).collect();
        return (
            raw,
            crate::ring_context::RingContextDiagnostics::default(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
    }

    let per_rule: Vec<PerRuleProposal> = iter
        .map(|&(r, prepared)| {
            let mut diag = crate::ring_context::RingContextDiagnostics::default();
            let mut candidates = crate::ring_context::apply_retro_with_policy_prepared(
                target_mol,
                r.rule,
                &ring.config,
                &mut diag,
                prepared,
                target_rings.as_ref(),
            )
            .into_iter()
            .filter(|precs| !precs.is_empty() && !precs.iter().any(|p| p.smiles == target_smi))
            .map(|precs| {
                let element_accounting_gate = if element_accounting_policy
                    == ElementAccountingGatePolicy::Off
                {
                    ElementAccountingGateVerdict::NotEvaluable
                } else {
                    let precursor_smiles: Vec<String> =
                        precs.iter().map(|p| p.smiles.clone()).collect();
                    crate::synthesizability::step_element_accounting(target_smi, &precursor_smiles)
                        .into()
                };
                RawCandidate {
                    rule_name: r.rule.name.to_string(),
                    template_id: r.rule.template_id.clone(),
                    rule_weight: r.rule.weight,
                    original_rank: r.source_rank,
                    upstream_score: r.upstream_score,
                    upstream_score_status: r.upstream_score_status,
                    precursors: precs,
                    element_accounting_gate,
                }
            })
            .collect::<Vec<_>>();

            let sbl_findings = if spectator_bond_policy != SpectatorBondPolicy::Off {
                let mut findings = crate::spectator_bond::detect_case_a(target_mol, r.rule);
                findings.extend(crate::spectator_bond::detect_case_b(target_mol, r.rule));
                findings
            } else {
                Vec::new()
            };

            let mut gated_out = Vec::new();
            if spectator_bond_policy == SpectatorBondPolicy::Gated {
                let signatures: Vec<Vec<String>> = candidates
                    .iter()
                    .map(|c| {
                        let mut sig: Vec<String> =
                            c.precursors.iter().map(|p| p.smiles.clone()).collect();
                        sig.sort_unstable();
                        sig
                    })
                    .collect();
                let verdicts =
                    crate::spectator_bond::gate_candidates(target_mol, r.rule, &signatures);
                let mut kept = Vec::with_capacity(candidates.len());
                for (candidate, verdict) in candidates.into_iter().zip(verdicts) {
                    match verdict {
                        crate::spectator_bond::SpectatorBondGateVerdict::Rejected { findings } => {
                            gated_out.push(crate::spectator_bond::GatedCandidateRecord {
                                rule_name: candidate.rule_name.clone(),
                                template_id: candidate.template_id.clone(),
                                precursor_smiles: candidate
                                    .precursors
                                    .iter()
                                    .map(|p| p.smiles.clone())
                                    .collect(),
                                findings,
                            });
                        }
                        _ => kept.push(candidate),
                    }
                }
                candidates = kept;
            }

            let mut element_accounting_gated_out = Vec::new();
            if element_accounting_policy == ElementAccountingGatePolicy::Gated {
                let mut kept = Vec::with_capacity(candidates.len());
                for candidate in candidates {
                    if candidate.element_accounting_gate == ElementAccountingGateVerdict::Rejected {
                        element_accounting_gated_out.push(ElementAccountingGatedCandidateRecord {
                            rule_name: candidate.rule_name.clone(),
                            template_id: candidate.template_id.clone(),
                            target_smiles: target_smi.to_string(),
                            precursor_smiles: candidate
                                .precursors
                                .iter()
                                .map(|p| p.smiles.clone())
                                .collect(),
                        });
                    } else {
                        kept.push(candidate);
                    }
                }
                candidates = kept;
            }

            (
                candidates,
                diag,
                sbl_findings,
                gated_out,
                element_accounting_gated_out,
            )
        })
        .collect();

    let mut merged_diag = crate::ring_context::RingContextDiagnostics::default();
    let mut merged_sbl_findings = Vec::new();
    let mut merged_gated_out = Vec::new();
    let mut merged_element_accounting_gated_out = Vec::new();
    let raw: Vec<RawCandidate> = per_rule
        .into_iter()
        .flat_map(
            |(candidates, diag, sbl_findings, gated_out, element_accounting_gated_out)| {
                merged_diag.merge(&diag);
                merged_sbl_findings.extend(sbl_findings);
                merged_gated_out.extend(gated_out);
                merged_element_accounting_gated_out.extend(element_accounting_gated_out);
                candidates
            },
        )
        .collect();
    (
        raw,
        merged_diag,
        merged_sbl_findings,
        merged_gated_out,
        merged_element_accounting_gated_out,
    )
}
