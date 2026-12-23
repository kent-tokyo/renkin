//! Active-rule selection.

use super::*;

/// Select the active rule set for one target under `mode`, mirroring
/// `find_routes`' bond_idx / scorer fallback chains exactly for the modes
/// that have a `find_routes` analog.
///
/// Fallible: `ScorerConditioned` fails closed (returns `Err`) when
/// `input.status != Available` or `input.scores` contains any entry that
/// fails validation (out-of-bounds/duplicate `rule_index`, duplicate
/// `rank`, non-finite `raw_logit`) -- an invalid or failed scorer input
/// must never silently produce a plausible-looking but wrong active-rule
/// set, or look identical to "the scorer legitimately selected zero file
/// templates".
pub(super) fn select_active_rules<'a>(
    target_mol: &Molecule,
    rules: &'a [RetroRule],
    mode: &ProposalMode,
    bond_index: Option<&TemplateBondIndex>,
) -> anyhow::Result<Vec<ScoredRuleRef<'a>>> {
    match mode {
        ProposalMode::Exhaustive => Ok(rules
            .iter()
            .enumerate()
            .map(|(i, rule)| ScoredRuleRef {
                rule,
                source_rank: i,
                upstream_score: None,
                upstream_score_status: UpstreamScoreStatus::NotApplicable,
            })
            .collect()),
        ProposalMode::BondIndexed { top_k } => {
            // Never silently falls back to Exhaustive when no index was
            // prepared -- see `CandidateProposalContext::new`'s doc. A
            // caller that wants `BondIndexed` must explicitly request the
            // index up front (`prepare_bond_index: true`), so a missing
            // index is a caller bug, not a mode this function can recover
            // from on its own.
            let idx = bond_index.ok_or_else(|| {
                anyhow::anyhow!(
                    "ProposalMode::BondIndexed requires a prepared TemplateBondIndex -- \
                     construct CandidateProposalContext::new(rules, true), or use the \
                     propose_one_step free function (which always prepares one for this \
                     mode); this never silently falls back to Exhaustive"
                )
            })?;
            Ok(idx
                .retrieve(target_mol, *top_k, rules)
                .into_iter()
                .enumerate()
                .filter_map(|(rank, i)| {
                    rules.get(i).map(|rule| ScoredRuleRef {
                        rule,
                        source_rank: rank,
                        upstream_score: None,
                        upstream_score_status: UpstreamScoreStatus::NotApplicable,
                    })
                })
                .collect())
        }
        ProposalMode::ScorerConditioned { input, top_k } => {
            if input.status != UpstreamScoreStatus::Available {
                anyhow::bail!(
                    "ScorerConditioned proposal mode requires a successful \
                     scorer (status: Available), got {:?} -- failing closed \
                     rather than silently narrowing to zero file templates \
                     as if the scorer had succeeded",
                    input.status
                );
            }
            let offset = input.rules_offset.min(rules.len());
            let mut result: Vec<ScoredRuleRef> = rules
                .iter()
                .enumerate()
                .take(offset)
                .map(|(i, rule)| ScoredRuleRef {
                    rule,
                    source_rank: i,
                    upstream_score: None,
                    upstream_score_status: UpstreamScoreStatus::NotApplicable,
                })
                .collect();

            let mut seen_indices = std::collections::HashSet::new();
            let mut seen_ranks = std::collections::HashSet::new();
            for &(rule_index, raw_logit, rank) in &input.scores {
                if rule_index < offset || rule_index >= rules.len() {
                    anyhow::bail!(
                        "ScorerConditioned scores entry has rule_index {rule_index} \
                         out of bounds [{offset}, {})",
                        rules.len()
                    );
                }
                if !seen_indices.insert(rule_index) {
                    anyhow::bail!(
                        "ScorerConditioned scores contain duplicate rule_index {rule_index}"
                    );
                }
                if !seen_ranks.insert(rank) {
                    anyhow::bail!("ScorerConditioned scores contain duplicate rank {rank}");
                }
                if !raw_logit.is_finite() {
                    anyhow::bail!(
                        "ScorerConditioned scores entry for rule_index {rule_index} \
                         has a non-finite raw_logit ({raw_logit})"
                    );
                }
            }

            let mut by_rank: Vec<&(usize, f32, usize)> = input.scores.iter().collect();
            by_rank.sort_by_key(|s| s.2);
            let mut rank_counter = offset;
            for &(rule_index, raw_logit, _) in by_rank.into_iter().take(*top_k) {
                if let Some(rule) = rules.get(rule_index) {
                    result.push(ScoredRuleRef {
                        rule,
                        source_rank: rank_counter,
                        upstream_score: Some(raw_logit),
                        upstream_score_status: UpstreamScoreStatus::Available,
                    });
                    rank_counter += 1;
                }
            }
            Ok(result)
        }
    }
}
