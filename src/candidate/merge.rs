//! Canonical merging of raw proposals.

use super::*;

/// Hashes a sequence of strings with an unambiguous, length-prefixed
/// framing: the count, then each element as (length, bytes). A plain
/// `.join(".")` is not safe here -- a canonical SMILES can itself contain a
/// `.` (a disconnected salt/ion-pair fragment), so `["C.C", "N"]` and `["C",
/// "C.N"]` would join to the identical string `"C.C.N"` despite being
/// different precursor sets.
pub(super) fn hash_string_sequence(hasher: &mut Sha256, values: &[String]) {
    hasher.update((values.len() as u64).to_be_bytes());
    for value in values {
        let bytes = value.as_bytes();
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    }
}

/// Candidate identity: SHA-256 over a domain separator
/// (`renkin-retrospect-candidate-v1`, so a later framing revision can never
/// silently collide with this one), the canonical target, an explicit
/// section separator, then the sorted (not deduplicated -- see call site)
/// precursor multiset.
pub(crate) fn candidate_id_for(canonical_target: &str, precursor_smiles: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-retrospect-candidate-v1\0");
    hash_string_sequence(&mut hasher, &[canonical_target.to_string()]);
    hasher.update(b"\0precursors\0");
    hash_string_sequence(&mut hasher, precursor_smiles);
    format!("sha256:{}", crate::sha256_hex(hasher.finalize()))
}

/// Merge sources that share `(template_id, rule_name)` within one
/// candidate's `sources` into a single entry: the same rule can legitimately
/// reach the same merged candidate through more than one distinct
/// application (e.g. a symmetric rule matching at two equivalent sites of a
/// symmetric molecule that happen to produce the identical sorted precursor
/// set) -- without this, `source_template_count` would over-count how many
/// *distinct* rules actually contributed.
///
/// `template_log_frequency_raw` and `upstream_score_status` are required to
/// agree across duplicates of the same `(template_id, rule_name)` -- both
/// are properties of the *rule*, not of a particular application, so by
/// construction every application of one active rule within one
/// `propose_one_step` call carries the same values. A mismatch means the
/// input was already inconsistent (e.g. two different `RetroRule` entries
/// sharing an id/name with different weights); this is a hard error rather
/// than a silent pick of whichever value happened to be seen first.
pub(super) fn merge_duplicate_sources(
    sources: Vec<CandidateSource>,
) -> anyhow::Result<Vec<CandidateSource>> {
    let mut order: Vec<(String, String)> = Vec::new();
    let mut by_key: HashMap<(String, String), CandidateSource> = HashMap::new();

    for s in sources {
        let key = (s.template_id.clone(), s.rule_name.clone());
        match by_key.get_mut(&key) {
            None => {
                order.push(key.clone());
                by_key.insert(key, s);
            }
            Some(existing) => {
                if existing.template_log_frequency_raw != s.template_log_frequency_raw {
                    anyhow::bail!(
                        "duplicate source (template_id={:?}, rule_name={:?}) reports \
                         inconsistent template_log_frequency_raw ({:?} vs {:?}) for what \
                         must be the same rule",
                        key.0,
                        key.1,
                        existing.template_log_frequency_raw,
                        s.template_log_frequency_raw
                    );
                }
                if existing.upstream_score_status != s.upstream_score_status {
                    anyhow::bail!(
                        "duplicate source (template_id={:?}, rule_name={:?}) reports \
                         inconsistent upstream_score_status ({:?} vs {:?}) for what must \
                         be the same rule",
                        key.0,
                        key.1,
                        existing.upstream_score_status,
                        s.upstream_score_status
                    );
                }
                existing.upstream_score = match (existing.upstream_score, s.upstream_score) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                };
                existing.original_rank = existing.original_rank.min(s.original_rank);
                existing.base_step_cost = existing.base_step_cost.min(s.base_step_cost);
            }
        }
    }

    Ok(order
        .into_iter()
        .map(|key| by_key.remove(&key).expect("key was just inserted above"))
        .collect())
}

/// Canonicalize and merge raw proposals into candidate-pool entries.
///
/// Candidate ID: see [`candidate_id_for`]. Proposals whose sorted precursor
/// list hashes the same are merged: every distinct-rule source's full
/// provenance is kept in `sources` (see [`merge_duplicate_sources`] for
/// same-rule duplicates), `sources` is sorted deterministically (see
/// `ReactionCandidate` doc) so the "representative" source is never
/// ambiguous, and `best_*`/`min_*`/`max_*`/`mean_*` aggregates are computed
/// over all sources -- no provenance is dropped in favor of "just the best
/// one".
pub(crate) fn merge_into_candidates(
    canonical_target: &str,
    raw: &[RawCandidate],
) -> anyhow::Result<Vec<ReactionCandidate>> {
    let mut order: Vec<String> = Vec::new();
    let mut precursors_by_id: HashMap<String, Vec<String>> = HashMap::new();
    let mut sources_by_id: HashMap<String, Vec<CandidateSource>> = HashMap::new();

    for proposal in raw {
        // Sorted but NOT deduplicated: a symmetric target can split into two
        // copies of the same fragment (e.g. bond-breaking down the middle
        // of a symmetric molecule), and that multiplicity is real
        // stoichiometry, not noise -- deduplicating would silently claim
        // one equivalent reconstitutes the target when two are actually
        // needed. This mirrors renkin-forward's product-multiset handling
        // (`["CO","CO"]` and `["CO"]` are different candidates there for
        // the same reason).
        let mut precursor_smiles: Vec<String> = proposal
            .precursors
            .iter()
            .map(|p| p.smiles.clone())
            .collect();
        precursor_smiles.sort_unstable();

        let candidate_id = candidate_id_for(canonical_target, &precursor_smiles);

        let base_step_cost = step_cost_iter(proposal.precursors.iter().map(|p| &p.mol));

        let source = CandidateSource {
            template_id: proposal.template_id.clone(),
            rule_name: proposal.rule_name.clone(),
            original_rank: proposal.original_rank,
            upstream_score: proposal.upstream_score,
            upstream_score_status: proposal.upstream_score_status,
            template_log_frequency_raw: Some(proposal.rule_weight as f32),
            base_step_cost,
        };

        if !sources_by_id.contains_key(&candidate_id) {
            order.push(candidate_id.clone());
            precursors_by_id.insert(candidate_id.clone(), precursor_smiles);
        }
        sources_by_id.entry(candidate_id).or_default().push(source);
    }

    order
        .into_iter()
        .map(|id| {
            let raw_sources = sources_by_id
                .remove(&id)
                .expect("id was just inserted above");
            let precursor_smiles = precursors_by_id
                .remove(&id)
                .expect("id was just inserted above");
            let mut sources = merge_duplicate_sources(raw_sources)?;

            sources.sort_by(|a, b| {
                b.upstream_score
                    .partial_cmp(&a.upstream_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(
                        a.base_step_cost
                            .partial_cmp(&b.base_step_cost)
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
                    .then(a.original_rank.cmp(&b.original_rank))
                    .then(a.template_id.cmp(&b.template_id))
                    .then(a.rule_name.cmp(&b.rule_name))
            });

            let best_upstream_score = sources
                .iter()
                .filter_map(|s| s.upstream_score)
                .fold(None, |acc: Option<f32>, v| {
                    Some(acc.map_or(v, |a| a.max(v)))
                });
            // The rank of whichever source achieved `best_upstream_score` --
            // NOT the plain minimum rank across all sources, which could
            // belong to a different, lower-scoring source. When no source
            // has a score at all (Exhaustive/BondIndexed), there is no
            // "best-scoring source" to correlate with, so this falls back to
            // the plain minimum rank, matching this field's only meaning in
            // that case.
            let best_upstream_rank = match best_upstream_score {
                Some(best) => sources
                    .iter()
                    .filter(|s| s.upstream_score == Some(best))
                    .map(|s| s.original_rank)
                    .min()
                    .unwrap_or(0),
                None => sources.iter().map(|s| s.original_rank).min().unwrap_or(0),
            };
            let min_base_step_cost = sources
                .iter()
                .map(|s| s.base_step_cost)
                .fold(f64::INFINITY, f64::min);
            let freqs: Vec<f32> = sources
                .iter()
                .filter_map(|s| s.template_log_frequency_raw)
                .collect();
            let max_template_frequency = freqs.iter().copied().fold(None, |acc: Option<f32>, v| {
                Some(acc.map_or(v, |a| a.max(v)))
            });
            let mean_template_frequency = if freqs.is_empty() {
                None
            } else {
                Some(freqs.iter().sum::<f32>() / freqs.len() as f32)
            };

            Ok(ReactionCandidate {
                candidate_id: id,
                target_smiles: canonical_target.to_string(),
                precursor_smiles,
                source_template_count: sources.len(),
                sources,
                best_upstream_score,
                best_upstream_rank,
                min_base_step_cost,
                max_template_frequency,
                mean_template_frequency,
                features: CandidateFeatures::default(),
                reranker_score: None,
            })
        })
        .collect()
}
