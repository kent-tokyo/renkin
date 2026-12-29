//! Corpus loading, reaction identity and the leakage-safe split.

use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct CorpusRow {
    schema_version: u32,
    reaction_id: String,
    reactants: Vec<String>,
    accepted_products: Vec<Vec<String>>,
    #[serde(default)]
    reaction_class: Option<String>,
    /// Explicit patent-family/chronological grouping key, preferred over the
    /// deterministic reactant-hash fallback when the corpus supplies one
    /// (Phase 0: "prefer patent-family or chronological grouping where
    /// metadata permits").
    #[serde(default)]
    group_key: Option<String>,
}

/// One rejected corpus line -- a diagnostic, never a silent drop (every
/// rejection is also reflected in [`CorpusLoadStats`]'s counters).
#[derive(Debug, Clone, Serialize)]
pub struct CorpusLoadWarning {
    pub line_number: usize,
    pub code: String,
    pub message: String,
}

/// Structured, deterministic accounting of one [`load_corpus`] call. Every
/// count is independently incremented at the point it describes.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CorpusLoadStats {
    pub total_lines: usize,
    pub blank_lines_skipped: usize,
    /// Lines that are not even valid `CorpusRow` JSON (missing/wrong-typed
    /// required fields, or invalid JSON syntax) -- these can't reliably
    /// yield a `reaction_id`, so unlike every other rejection category they
    /// never become a [`BenchRow`], only a stats increment plus a
    /// [`CorpusLoadWarning`].
    pub malformed_json: usize,
    pub wrong_schema_version: usize,
    pub unparseable_smiles: usize,
    pub empty_reactants_or_products: usize,
    pub duplicate_records_merged: usize,
    /// Two rows sharing a reaction identity each supplied a different
    /// non-empty explicit `group_key` -- an unresolvable corpus data-quality
    /// problem: neither value can be trusted over the other, so guessing
    /// (even deterministically) would silently risk a leakage-safety
    /// violation. The affected reaction is REJECTED (moved out of the
    /// returned reactions into an `InvalidReactionAttempt` with reason
    /// `"conflicting_group_key"`), never kept under either candidate key.
    /// See the `conflicting_explicit_group_key` warning for both values.
    pub conflicting_group_keys: usize,
    /// The same corpus `reaction_id` was used for two rows that canonicalize
    /// to a DIFFERENT reaction identity (different reactants and/or accepted
    /// products) -- a corpus integrity problem distinct from the identity-
    /// level duplicate-merge above. The later row is rejected (`reason`
    /// `"conflicting_reaction_id"`), never silently accepted as if
    /// `reaction_id` were a reliable per-reaction key (it is documented as
    /// NOT used for identity/splitting precisely because corpora can't be
    /// trusted to keep it unique).
    pub conflicting_reaction_ids: usize,
    pub reactions_loaded: usize,
    /// True once rejections exceed [`MAX_CORPUS_LOAD_WARNINGS`] -- the
    /// counters above always hold the true totals regardless.
    pub warnings_truncated: bool,
}

/// One canonicalized, deduplicated benchmark reaction, ready for prediction.
#[derive(Debug, Clone)]
pub struct BenchReaction {
    pub reaction_id: String,
    pub source_line: usize,
    /// The corpus's own reactant SMILES, in the corpus's own order --
    /// **this, not `reactants_canonical`, is what gets passed to
    /// `predict_products_detailed`.** A real caller of `renkin-forward
    /// predict` passes their own reactant text, not a pre-canonicalized,
    /// pre-sorted rewrite of it; `@`/`@@` tetrahedral spelling is relative
    /// to neighbor order, which a text rewrite can change even though the
    /// underlying molecule is identical (observed empirically while
    /// building this harness's fixture -- see
    /// `docs/guides/forward-benchmark.md`'s "Stereochemistry comparison"
    /// section). Feeding the harness's own normalized text instead would
    /// measure the harness's preprocessing, not the engine a caller
    /// actually invokes.
    pub reactants_original: Vec<String>,
    /// Sorted canonical reactant SMILES -- used for reaction identity,
    /// group key, `has_stereochemistry`, and the reported row fields.
    /// Never passed to `predict_products_detailed` (see
    /// `reactants_original`).
    pub reactants_canonical: Vec<String>,
    /// Every accepted correct product multiset, each inner list sorted, the
    /// outer list itself sorted (so declaration order in the corpus never
    /// affects the reaction-identity hash).
    pub accepted_products_canonical: Vec<Vec<String>>,
    pub reaction_class: Option<String>,
    pub group_key: String,
    /// Auto-detected from the presence of `@`/`/`/`\` in any canonical
    /// reactant or accepted-product SMILES -- never trusted from
    /// caller-supplied metadata, since it is fully derivable and therefore
    /// always self-consistent with the SMILES actually used for matching.
    pub has_stereochemistry: bool,
}

/// A corpus line that parsed structurally (has a `reaction_id`) but whose
/// content is invalid -- wrong schema version, empty reactants/products, or
/// unparseable SMILES. Becomes a [`BenchRow`] with
/// [`FailureReason::InputInvalid`], never silently dropped.
#[derive(Debug, Clone)]
pub struct InvalidReactionAttempt {
    pub reaction_id: String,
    pub source_line: usize,
    pub reason: String,
}

/// Reaction identity: SHA-256 over a domain separator, the sorted canonical
/// reactants, then every accepted product multiset (each already sorted,
/// the outer list itself sorted) -- used only to dedupe exact-duplicate
/// corpus records, never as the split/group key (see module docs).
pub(super) fn reaction_identity_hash(
    reactants_sorted: &[String],
    accepted_products_sorted: &[Vec<String>],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-bench-reaction-v1\0");
    hash_string_sequence(&mut hasher, reactants_sorted);
    hasher.update(b"\0products\0");
    hasher.update((accepted_products_sorted.len() as u64).to_be_bytes());
    for set in accepted_products_sorted {
        hash_string_sequence(&mut hasher, set);
    }
    renkin::sha256_hex(hasher.finalize())
}

/// Deterministic grouped-reaction-hash fallback (Phase 0: "otherwise use a
/// deterministic grouped reaction hash") -- SHA-256 over a domain separator
/// distinct from [`reaction_identity_hash`]'s, plus the sorted canonical
/// reactants alone (deliberately excluding accepted products -- see module
/// docs on why the split key must be reactant-only).
pub(super) fn fallback_group_key(reactants_sorted: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-bench-group-v1\0");
    hash_string_sequence(&mut hasher, reactants_sorted);
    renkin::sha256_hex(hasher.finalize())
}

/// Deterministic bucket in `[0, 100)` for a group key, via SHA-256 -- not
/// Rust's `Hash`/`DefaultHasher` (unstable across processes) and not a
/// seeded PRNG. The same group key always maps to the same bucket, in this
/// process, any other process, or the Python reranker script's identical
/// `int.from_bytes(digest[:4], "big") % 100` convention.
pub fn split_bucket(group_key: &str) -> u32 {
    let mut hasher = Sha256::new();
    hasher.update(group_key.as_bytes());
    let digest = hasher.finalize();
    u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 100
}

/// Resolves a group key to its split name (`"train"`/`"val"`/`"test"`) via
/// [`split_bucket`] and the [`TRAIN_MAX_BUCKET`]/[`VAL_MAX_BUCKET`] cutoffs.
pub fn split_for_group(group_key: &str) -> &'static str {
    let bucket = split_bucket(group_key);
    if bucket < TRAIN_MAX_BUCKET {
        "train"
    } else if bucket < VAL_MAX_BUCKET {
        "val"
    } else {
        "test"
    }
}

/// Clears every atom's reaction atom-map number on a parsed molecule,
/// rebuilt via the public [`chematic::core::MoleculeBuilder`] API (there is
/// no in-place mutator for `Atom::atom_map` on `Molecule` itself). Atom and
/// bond order is preserved exactly (same indices in, same indices out), so
/// the `copy_*_from` convenience methods can carry over stereo groups,
/// stereo neighbor order, and bond directions verbatim -- this must NOT be
/// done by editing the canonical SMILES *text*: `canonical_smiles` decides
/// bracket-vs-organic-subset notation based on whether an atom needs
/// brackets at canonicalization time (atom_map present being one such
/// reason), so stripping only the `:<digits>` substring from already-
/// generated text leaves a redundant, non-canonical `[C]`/`[OH]`-style
/// bracket behind instead of collapsing to `C`/`O` -- silently producing a
/// DIFFERENT canonical string than the same molecule parsed without atom
/// maps in the first place (verified empirically while diagnosing this).
///
/// Without this, two corpus rows encoding the literal same reaction but
/// with different atom-map numbering would get different
/// `reaction_identity_hash`/`group_key` values, defeating dedup and
/// leakage-safe splitting.
pub(super) fn clear_atom_maps(mol: &chematic::core::Molecule) -> chematic::core::Molecule {
    let mut builder = chematic::core::MoleculeBuilder::new();
    for (_, atom) in mol.atoms() {
        let mut a = atom.clone();
        a.atom_map = None;
        builder.add_atom(a);
    }
    for (_, bond) in mol.bonds() {
        let _ = builder.add_bond(bond.atom1, bond.atom2, bond.order);
    }
    builder.copy_stereo_groups_from(mol);
    builder.copy_stereo_from(mol);
    builder.copy_bond_directions_from(mol);
    builder.build()
}

/// Canonicalizes one SMILES, returning `None` (not an error) on failure --
/// callers decide how a single bad SMILES affects the enclosing record.
/// Clears any reaction atom-map annotation before canonicalizing (see
/// [`clear_atom_maps`]) -- this is corpus-side canonicalization only, used
/// for reaction identity, group-key derivation, and comparison against real
/// (always map-free) candidate products, never for `reactants_original`
/// (what's actually fed to `predict_products_detailed`).
pub(super) fn try_canonicalize(smiles: &str) -> Option<String> {
    mol_from_smiles(smiles)
        .ok()
        .map(|mol| canonical_smiles(&clear_atom_maps(&mol)))
}

/// Return type of [`load_corpus`]: loaded reactions, invalid-but-attributable
/// attempts, load-time accounting, and bounded diagnostic warnings.
pub type CorpusLoadResult = Result<(
    Vec<BenchReaction>,
    Vec<InvalidReactionAttempt>,
    CorpusLoadStats,
    Vec<CorpusLoadWarning>,
)>;

/// Loads and canonicalizes a JSONL benchmark corpus (see
/// `docs/guides/forward-benchmark.md` for the full schema). Never silently
/// drops a line: every rejection increments a [`CorpusLoadStats`] counter,
/// and a line with content invalid enough to have a `reaction_id` but not
/// enough to predict from still becomes an [`InvalidReactionAttempt`] (see
/// that type's docs for exactly which rejections qualify).
pub fn load_corpus(path: &str) -> CorpusLoadResult {
    let content = renkin::io_limits::read_bounded_text_file(path, "corpus file")?;

    let mut stats = CorpusLoadStats::default();
    let mut warnings: Vec<CorpusLoadWarning> = Vec::new();
    let mut reactions: Vec<BenchReaction> = Vec::new();
    let mut invalid: Vec<InvalidReactionAttempt> = Vec::new();
    let mut seen_identity: HashMap<String, usize> = HashMap::new();
    // Tracks, per reaction identity, the explicit (non-empty, corpus-
    // supplied) `group_key` seen so far, if any -- so a LATER duplicate row
    // that happens to carry the explicit key isn't silently ignored just
    // because an EARLIER, bare duplicate happened to be dedup-retained
    // first (see `duplicate_group_key_independent_of_row_order`).
    let mut explicit_group_key: HashMap<String, String> = HashMap::new();
    // Tracks the first-seen reaction identity for each corpus `reaction_id`
    // -- `reaction_id` is documented as not used for identity/splitting
    // precisely because corpora can't be trusted to keep it unique; a LATER
    // row reusing an already-seen `reaction_id` for a DIFFERENT identity is
    // a corpus integrity problem, rejected rather than silently accepted.
    let mut reaction_id_identity: HashMap<String, String> = HashMap::new();
    // Identities whose duplicate rows carried conflicting explicit
    // `group_key` values -- collected during the loop, then the whole
    // reaction is excluded from the returned `reactions` in a final pass
    // (see after the loop): neither candidate key can be trusted.
    let mut conflicted_identities: std::collections::HashSet<String> =
        std::collections::HashSet::new();

    let push_warning = |stats: &mut CorpusLoadStats,
                        warnings: &mut Vec<CorpusLoadWarning>,
                        w: CorpusLoadWarning| {
        if warnings.len() < MAX_CORPUS_LOAD_WARNINGS {
            warnings.push(w);
        } else {
            stats.warnings_truncated = true;
        }
    };

    for (idx, line) in content.lines().enumerate() {
        let line_number = idx + 1;
        stats.total_lines += 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            stats.blank_lines_skipped += 1;
            continue;
        }

        let row: CorpusRow = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                stats.malformed_json += 1;
                push_warning(
                    &mut stats,
                    &mut warnings,
                    CorpusLoadWarning {
                        line_number,
                        code: "malformed_json".to_string(),
                        message: e.to_string(),
                    },
                );
                continue;
            }
        };

        if row.schema_version != FORWARD_BENCH_CORPUS_SCHEMA_VERSION {
            stats.wrong_schema_version += 1;
            push_warning(
                &mut stats,
                &mut warnings,
                CorpusLoadWarning {
                    line_number,
                    code: "wrong_schema_version".to_string(),
                    message: format!(
                        "unsupported corpus schema_version {} (expected {})",
                        row.schema_version, FORWARD_BENCH_CORPUS_SCHEMA_VERSION
                    ),
                },
            );
            invalid.push(InvalidReactionAttempt {
                reaction_id: row.reaction_id,
                source_line: line_number,
                reason: "wrong_schema_version".to_string(),
            });
            continue;
        }

        if row.reactants.is_empty()
            || row.accepted_products.is_empty()
            || row.accepted_products.iter().any(Vec::is_empty)
        {
            stats.empty_reactants_or_products += 1;
            push_warning(
                &mut stats,
                &mut warnings,
                CorpusLoadWarning {
                    line_number,
                    code: "empty_reactants_or_products".to_string(),
                    message: "reactants or an accepted_products entry is empty".to_string(),
                },
            );
            invalid.push(InvalidReactionAttempt {
                reaction_id: row.reaction_id,
                source_line: line_number,
                reason: "empty_reactants_or_products".to_string(),
            });
            continue;
        }

        let mut reactants_canonical: Vec<String> = Vec::with_capacity(row.reactants.len());
        let mut ok = true;
        for smi in &row.reactants {
            match try_canonicalize(smi) {
                Some(c) => reactants_canonical.push(c),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        let mut accepted_products_canonical: Vec<Vec<String>> =
            Vec::with_capacity(row.accepted_products.len());
        if ok {
            'outer: for set in &row.accepted_products {
                let mut canon_set = Vec::with_capacity(set.len());
                for smi in set {
                    match try_canonicalize(smi) {
                        Some(c) => canon_set.push(c),
                        None => {
                            ok = false;
                            break 'outer;
                        }
                    }
                }
                canon_set.sort_unstable();
                accepted_products_canonical.push(canon_set);
            }
        }

        if !ok {
            stats.unparseable_smiles += 1;
            push_warning(
                &mut stats,
                &mut warnings,
                CorpusLoadWarning {
                    line_number,
                    code: "unparseable_smiles".to_string(),
                    message: "a reactant or accepted-product SMILES failed to parse".to_string(),
                },
            );
            invalid.push(InvalidReactionAttempt {
                reaction_id: row.reaction_id,
                source_line: line_number,
                reason: "unparseable_smiles".to_string(),
            });
            continue;
        }

        reactants_canonical.sort_unstable();
        accepted_products_canonical.sort();
        // Two accepted-product entries that canonicalize to the identical
        // multiset (e.g. the same answer listed twice in the corpus, or two
        // spellings that happen to converge) must not count as two distinct
        // ground-truth outcomes -- that would inflate NDCG@10's ideal DCG
        // and double-count `accepted_product_count_min`/`_max`'s source.
        // Dedup the OUTER list only; multiplicity WITHIN one accepted
        // product multiset is untouched (each entry is already its own
        // sorted `Vec<String>`).
        accepted_products_canonical.dedup();

        let identity = reaction_identity_hash(&reactants_canonical, &accepted_products_canonical);
        let row_explicit_key = row.group_key.filter(|k| !k.is_empty());

        // `reaction_id` reused for a genuinely different reaction (different
        // reactants and/or accepted products) is a corpus integrity problem
        // -- reject this row rather than silently accepting a non-unique ID.
        if let Some(prior_identity) = reaction_id_identity.get(&row.reaction_id) {
            if *prior_identity != identity {
                stats.conflicting_reaction_ids += 1;
                push_warning(
                    &mut stats,
                    &mut warnings,
                    CorpusLoadWarning {
                        line_number,
                        code: "conflicting_reaction_id".to_string(),
                        message: format!(
                            "reaction_id {:?} was already used for a different reaction \
                             (different reactants/accepted products); rejecting this row",
                            row.reaction_id
                        ),
                    },
                );
                invalid.push(InvalidReactionAttempt {
                    reaction_id: row.reaction_id,
                    source_line: line_number,
                    reason: "conflicting_reaction_id".to_string(),
                });
                continue;
            }
        } else {
            reaction_id_identity.insert(row.reaction_id.clone(), identity.clone());
        }

        if let Some(&existing_idx) = seen_identity.get(&identity) {
            stats.duplicate_records_merged += 1;
            if let Some(new_key) = row_explicit_key {
                match explicit_group_key.get(&identity) {
                    Some(kept) if *kept != new_key => {
                        stats.conflicting_group_keys += 1;
                        conflicted_identities.insert(identity.clone());
                        push_warning(
                            &mut stats,
                            &mut warnings,
                            CorpusLoadWarning {
                                line_number,
                                code: "conflicting_explicit_group_key".to_string(),
                                message: format!(
                                    "reaction {:?} has conflicting explicit group_key values \
                                     across duplicate rows ({kept:?} vs {new_key:?}); rejecting \
                                     the whole reaction rather than guessing which is correct",
                                    reactions[existing_idx].reaction_id
                                ),
                            },
                        );
                    }
                    Some(_) => {}
                    None => {
                        // First explicit key seen for this identity: promote
                        // it onto the already-retained reaction, regardless
                        // of which occurrence happened to be dedup-retained.
                        explicit_group_key.insert(identity.clone(), new_key.clone());
                        reactions[existing_idx].group_key = new_key;
                    }
                }
            }
            continue;
        }

        let group_key = match row_explicit_key.clone() {
            Some(k) => {
                explicit_group_key.insert(identity.clone(), k.clone());
                k
            }
            None => fallback_group_key(&reactants_canonical),
        };
        let has_stereochemistry = reactants_canonical
            .iter()
            .chain(accepted_products_canonical.iter().flatten())
            .any(|s| s.contains('@') || s.contains('/') || s.contains('\\'));

        seen_identity.insert(identity, reactions.len());
        reactions.push(BenchReaction {
            reaction_id: row.reaction_id,
            source_line: line_number,
            reactants_original: row.reactants,
            reactants_canonical,
            accepted_products_canonical,
            reaction_class: row.reaction_class,
            group_key,
            has_stereochemistry,
        });
    }

    // Reject every reaction whose duplicate rows carried conflicting
    // explicit `group_key` values, rather than silently keeping whichever
    // key happened to be seen first -- moved out of `reactions` into
    // `invalid` here, once identity->index lookups from `seen_identity` are
    // stable (no more insertions happen after the loop above).
    if !conflicted_identities.is_empty() {
        let conflicted_indices: std::collections::HashSet<usize> = conflicted_identities
            .iter()
            .filter_map(|identity| seen_identity.get(identity).copied())
            .collect();
        let mut kept = Vec::with_capacity(reactions.len());
        for (i, reaction) in reactions.into_iter().enumerate() {
            if conflicted_indices.contains(&i) {
                invalid.push(InvalidReactionAttempt {
                    reaction_id: reaction.reaction_id,
                    source_line: reaction.source_line,
                    reason: "conflicting_group_key".to_string(),
                });
            } else {
                kept.push(reaction);
            }
        }
        reactions = kept;
    }

    stats.reactions_loaded = reactions.len();
    Ok((reactions, invalid, stats, warnings))
}
