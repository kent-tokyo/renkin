//! Per-reaction status classification and failure reasons.

use super::*;

/// Structurally clears chirality and E/Z bond-direction stereo information
/// from a molecule, rebuilt via the public `chematic::core::MoleculeBuilder`
/// API (mirrors [`clear_atom_maps`]). Every atom's `chirality` is reset to
/// `Chirality::None`; every directional (`Up`/`Down`, i.e. `/`/`\`) bond is
/// normalized to `Single`. Unlike `clear_atom_maps`, enhanced stereo groups,
/// the SMILES stereo-neighbor order, and the auxiliary bond-direction map
/// are deliberately NOT copied over from the source molecule -- carrying
/// any of those forward would silently reintroduce the stereochemistry this
/// function exists to remove.
pub(super) fn clear_stereochemistry(mol: &chematic::core::Molecule) -> chematic::core::Molecule {
    let mut builder = chematic::core::MoleculeBuilder::new();
    for (_, atom) in mol.atoms() {
        let mut a = atom.clone();
        a.chirality = chematic::core::Chirality::None;
        builder.add_atom(a);
    }
    for (_, bond) in mol.bonds() {
        let order = match bond.order {
            chematic::core::BondOrder::Up | chematic::core::BondOrder::Down => {
                chematic::core::BondOrder::Single
            }
            other => other,
        };
        let _ = builder.add_bond(bond.atom1, bond.atom2, order);
    }
    builder.build()
}

/// Best-effort stereo-flattened canonical form used only for the
/// "stereochemistry-ignored" comparison dimension. Structural (via
/// [`clear_stereochemistry`]), not a text strip-then-reparse -- verified
/// empirically (see this module's tests) to collapse both tetrahedral
/// (`@`/`@@`) and double-bond (`/`/`\`) stereo markers to the same
/// canonical form as the equivalent achiral input.
///
/// `s` is always an already-canonical SMILES string produced earlier in
/// this module, so re-parsing it should never fail in practice; `None` is
/// still returned rather than assumed-impossible, so a caller can mark the
/// whole comparison [`StereoIgnoredOutcome::Unsupported`] instead of
/// silently falling back to the stereo-aware value on the one input that
/// somehow doesn't re-parse.
pub(super) fn stereo_ignored_canonical(s: &str) -> Option<String> {
    let mol = mol_from_smiles(s).ok()?;
    Some(canonical_smiles(&clear_stereochemistry(&mol)))
}

/// Stereo-ignored form of a whole accepted-product (or candidate-product)
/// multiset, sorted. `None` (not a silent fallback to the stereo-aware
/// form) if any member fails to convert.
pub(super) fn stereo_ignored_set(products: &[String]) -> Option<Vec<String>> {
    let mut out = Vec::with_capacity(products.len());
    for s in products {
        out.push(stereo_ignored_canonical(s)?);
    }
    out.sort_unstable();
    Some(out)
}

/// Outcome of the stereochemistry-ignored comparison dimension for one row.
/// A dedicated tri-state, not a `bool`: collapsing "no hit" and "couldn't
/// compute this at all" into the same `false` would silently misreport an
/// unsupported case as a clean miss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StereoIgnoredOutcome {
    /// A correct candidate was found within the top-10 under the
    /// stereochemistry-ignored comparison.
    Hit,
    /// The comparison was computed successfully; no correct candidate was
    /// found within the top-10.
    NoHit,
    /// At least one accepted-product or candidate-product SMILES for this
    /// reaction could not be converted by [`stereo_ignored_canonical`] --
    /// never silently reported as a hit or a miss.
    Unsupported,
}

/// Why one reaction landed where it did -- Phase 1's "success/failure
/// reason" breakdown dimension. Deliberately coarse: classifying *why* a
/// template failed to apply (missing forward SMIRKS, atom-mapping mismatch,
/// etc.) is Phase 2 territory (issue #61), not this harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    HitTop1,
    HitTop5,
    HitTop10,
    // Explicit rename: serde's `snake_case` conversion does not insert an
    // underscore before a trailing digit run, so the derive alone would
    // produce "hit_beyond10" here -- inconsistent with every other
    // variant's underscore-before-word convention, and with `as_str()`
    // below. Pinned explicitly so the derived `Serialize` impl (used for
    // `BenchRow::failure_reason`) and `as_str()` (used for breakdown bucket
    // keys) can never silently disagree.
    #[serde(rename = "hit_beyond_10")]
    HitBeyond10,
    CorrectAbsentEmptyPool,
    CorrectAbsentNonemptyPool,
    InputInvalid,
    PredictionError,
}

impl FailureReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HitTop1 => "hit_top1",
            Self::HitTop5 => "hit_top5",
            Self::HitTop10 => "hit_top10",
            Self::HitBeyond10 => "hit_beyond_10",
            Self::CorrectAbsentEmptyPool => "correct_absent_empty_pool",
            Self::CorrectAbsentNonemptyPool => "correct_absent_nonempty_pool",
            Self::InputInvalid => "input_invalid",
            Self::PredictionError => "prediction_error",
        }
    }

    /// True for a row that never received a real candidate pool (no
    /// `predict_products_detailed` call succeeded) -- excluded from every
    /// pool/latency/accuracy aggregate, but still counted in
    /// `valid_input_rate`'s denominator.
    pub(super) fn is_non_attempt(self) -> bool {
        matches!(self, Self::InputInvalid | Self::PredictionError)
    }
}

/// Whether a row's input (reactants/accepted products) canonicalized at all.
/// Orthogonal to [`ProposalStatus`]/[`RankingStatus`]/[`StereoStatus`] below:
/// this alone answers "did we even attempt prediction", the others answer
/// "how did the attempt go".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputStatus {
    Valid,
    Invalid,
}

impl InputStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Invalid => "invalid",
        }
    }
}

/// Whether a correct candidate was present in the pool -- independent of
/// where it ranked (see [`RankingStatus`]) and independent of stereochemistry
/// (see [`StereoStatus`]). Unlike [`FailureReason`] (which conflates "did we
/// find it" with "how well ranked" into one flat enum), this and
/// `RankingStatus` are orthogonal: every `Covered` row has a concrete
/// `RankingStatus`, every non-`Covered` row has `RankingStatus::NotApplicable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// A correct candidate is present somewhere in the pool.
    Covered,
    /// No correct candidate, and the pool itself was empty.
    MissedEmptyPool,
    /// No correct candidate found, but the pool was non-empty.
    MissedNonemptyPool,
    /// The candidate pool was truncated (`ForwardStats::truncated`) before a
    /// correct candidate was confirmed absent -- absence can't be asserted
    /// when candidates past the cap were never examined. Wired for
    /// correctness but unreachable with this harness's own predict config
    /// (`max_results: usize::MAX` never truncates); kept as a real state
    /// rather than silently folded into `MissedNonemptyPool`, since a future
    /// caller that lowers `max_results` would otherwise get a silently wrong
    /// "confirmed absent" claim.
    CappedUnknown,
    /// The prediction call itself failed (see [`FailureReason::PredictionError`]).
    Error,
    /// Prediction was never attempted (input invalid -- see [`InputStatus::Invalid`]).
    NotAttempted,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Covered => "covered",
            Self::MissedEmptyPool => "missed_empty_pool",
            Self::MissedNonemptyPool => "missed_nonempty_pool",
            Self::CappedUnknown => "capped_unknown",
            Self::Error => "error",
            Self::NotAttempted => "not_attempted",
        }
    }
}

pub(super) fn proposal_status_for(
    correct_candidate_present: bool,
    candidate_count: usize,
    truncated: bool,
) -> ProposalStatus {
    if correct_candidate_present {
        ProposalStatus::Covered
    } else if truncated {
        ProposalStatus::CappedUnknown
    } else if candidate_count == 0 {
        ProposalStatus::MissedEmptyPool
    } else {
        ProposalStatus::MissedNonemptyPool
    }
}

/// Where the best correct candidate ranked -- `NotApplicable` whenever
/// `proposal_status != Covered` (there is nothing to rank). See
/// [`ProposalStatus`]'s doc comment for the orthogonality contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RankingStatus {
    Top1,
    Top5,
    Top10,
    Beyond10,
    NotApplicable,
}

impl RankingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Top1 => "top1",
            Self::Top5 => "top5",
            Self::Top10 => "top10",
            Self::Beyond10 => "beyond10",
            Self::NotApplicable => "not_applicable",
        }
    }
}

pub(super) fn ranking_status_for(
    proposal_status: ProposalStatus,
    best_correct_rank: Option<usize>,
) -> RankingStatus {
    match (proposal_status, best_correct_rank) {
        (ProposalStatus::Covered, Some(rank)) if rank < 1 => RankingStatus::Top1,
        (ProposalStatus::Covered, Some(rank)) if rank < 5 => RankingStatus::Top5,
        (ProposalStatus::Covered, Some(rank)) if rank < 10 => RankingStatus::Top10,
        (ProposalStatus::Covered, Some(_)) => RankingStatus::Beyond10,
        _ => RankingStatus::NotApplicable,
    }
}

/// Stereochemistry comparison outcome, orthogonal to `ranking_status`/
/// `proposal_status` -- `NotApplicable` whenever prediction was never
/// attempted; otherwise mirrors [`StereoIgnoredOutcome`] plus the exact-hit
/// case. `Unsupported` is never silently collapsed to `NoHit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StereoStatus {
    /// Correct under the stereochemistry-AWARE comparison (implies correct
    /// under the ignored comparison too).
    ExactHit,
    /// Correct only once stereochemistry is ignored -- "constitution right,
    /// stereochemistry wrong".
    StereoOnlyHit,
    NoHit,
    Unsupported,
    NotApplicable,
}

impl StereoStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExactHit => "exact_hit",
            Self::StereoOnlyHit => "stereo_only_hit",
            Self::NoHit => "no_hit",
            Self::Unsupported => "unsupported",
            Self::NotApplicable => "not_applicable",
        }
    }
}

pub(super) fn stereo_status_for(
    is_attempt: bool,
    stereochemistry_aware_hit: bool,
    stereochemistry_ignored_outcome: StereoIgnoredOutcome,
) -> StereoStatus {
    if !is_attempt {
        return StereoStatus::NotApplicable;
    }
    if stereochemistry_aware_hit {
        return StereoStatus::ExactHit;
    }
    match stereochemistry_ignored_outcome {
        StereoIgnoredOutcome::Hit => StereoStatus::StereoOnlyHit,
        StereoIgnoredOutcome::NoHit => StereoStatus::NoHit,
        StereoIgnoredOutcome::Unsupported => StereoStatus::Unsupported,
    }
}

/// Derives the legacy coarse [`FailureReason`] from the four orthogonal
/// status fields -- the single source of truth `compute_row`/`invalid_row`
/// call, so the two representations can never disagree (see
/// `failure_reason_is_uniquely_derivable_from_orthogonal_statuses`).
/// `FailureReason` predates `ProposalStatus::CappedUnknown` and has no
/// equivalent state for it; mapped to the closest legacy bucket
/// (`CorrectAbsentNonemptyPool`) since it's unreachable in practice anyway
/// (see [`ProposalStatus::CappedUnknown`]).
pub(super) fn derive_failure_reason(
    input_status: InputStatus,
    proposal_status: ProposalStatus,
    ranking_status: RankingStatus,
) -> FailureReason {
    if input_status == InputStatus::Invalid {
        return FailureReason::InputInvalid;
    }
    match proposal_status {
        ProposalStatus::Error => FailureReason::PredictionError,
        ProposalStatus::Covered => match ranking_status {
            RankingStatus::Top1 => FailureReason::HitTop1,
            RankingStatus::Top5 => FailureReason::HitTop5,
            RankingStatus::Top10 => FailureReason::HitTop10,
            RankingStatus::Beyond10 | RankingStatus::NotApplicable => FailureReason::HitBeyond10,
        },
        ProposalStatus::MissedEmptyPool => FailureReason::CorrectAbsentEmptyPool,
        ProposalStatus::MissedNonemptyPool | ProposalStatus::CappedUnknown => {
            FailureReason::CorrectAbsentNonemptyPool
        }
        ProposalStatus::NotAttempted => FailureReason::InputInvalid,
    }
}

/// Rejects a [`BenchRow`] whose four orthogonal status fields contradict each
/// other or `best_correct_rank` -- called by every `BenchRow` constructor
/// (`invalid_row`, `compute_row`). Since both constructors derive every
/// status field from the same handful of underlying values, this should
/// never actually fire; it exists as a real hard-error guard rather than a
/// silently-trusted invariant, per the audit's explicit request.
pub(super) fn check_status_consistency(row: &BenchRow) -> Result<()> {
    if row.input_status == InputStatus::Invalid
        && (row.proposal_status != ProposalStatus::NotAttempted
            || row.ranking_status != RankingStatus::NotApplicable
            || row.stereo_status != StereoStatus::NotApplicable)
    {
        bail!(
            "inconsistent BenchRow {:?}: input_status=invalid requires proposal_status= \
             not_attempted, ranking_status=not_applicable, stereo_status=not_applicable; got \
             {:?}/{:?}/{:?}",
            row.reaction_id,
            row.proposal_status,
            row.ranking_status,
            row.stereo_status
        );
    }
    let covered = row.proposal_status == ProposalStatus::Covered;
    let has_rank_status = row.ranking_status != RankingStatus::NotApplicable;
    if covered != has_rank_status {
        bail!(
            "inconsistent BenchRow {:?}: proposal_status=covered must have a concrete \
             ranking_status and vice versa; got {:?}/{:?}",
            row.reaction_id,
            row.proposal_status,
            row.ranking_status
        );
    }
    if covered != row.best_correct_rank.is_some() {
        bail!(
            "inconsistent BenchRow {:?}: proposal_status=covered must agree with \
             best_correct_rank.is_some(); got {:?}/{:?}",
            row.reaction_id,
            row.proposal_status,
            row.best_correct_rank
        );
    }
    if row.proposal_status == ProposalStatus::Error
        && row.stereo_status != StereoStatus::NotApplicable
    {
        bail!(
            "inconsistent BenchRow {:?}: proposal_status=error must have \
             stereo_status=not_applicable; got {:?}",
            row.reaction_id,
            row.stereo_status
        );
    }
    Ok(())
}
