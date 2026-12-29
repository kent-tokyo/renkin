//! Retrieval-hint report schema.

use super::*;

/// Schema version of [`ForwardRetrievalHintReport`]. Bump whenever a field
/// is added, removed, or its meaning changes.
pub const FORWARD_RETRIEVAL_HINT_REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize)]
pub struct HintKnownReactantRef {
    pub input_index: usize,
    pub canonical_smiles: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HintMappedAtom {
    pub template_map: u16,
    pub target_atom_index: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct HintMatchSite {
    pub target_atom_indices: Vec<u32>,
    pub mapped_atoms: Vec<HintMappedAtom>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HintKnownAssignment {
    pub input_index: usize,
    pub slot_index: usize,
    pub match_sites: Vec<HintMatchSite>,
    /// `true` if `--max-matches-per-slot` capped the number of `match_sites`
    /// below the true count -- a capped assignment is not the complete
    /// picture of where this known reactant matches.
    pub match_sites_truncated: bool,
}

/// Conservative, best-effort summary of a missing partner slot's atom
/// constraints. `query_smarts` (on the enclosing [`HintMissingPartner`]) is
/// always authoritative; every field here is auxiliary and may be
/// incomplete -- see `summary_complete`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HintRequiredFeatures {
    pub required_elements: Vec<String>,
    /// Elements excluded by a `NOT` over a single element primitive (e.g.
    /// `[!#6]` -> `["C"]`) -- an explicit negative constraint, not folded
    /// into `required_elements`.
    pub excluded_elements: Vec<String>,
    pub aromatic: Option<bool>,
    pub charge: Option<i8>,
    pub hydrogen_constraints: Vec<String>,
    pub degree: Option<u8>,
    pub ring_membership: Option<bool>,
    /// `[RN]` -- number of SSSR rings containing the atom (`R0` = acyclic).
    /// Distinct from `ring_membership` (`[R]`/`[!R]`, "in any ring or not").
    pub ring_count: Option<u8>,
    pub valence: Option<u8>,
    pub hybridization: Option<u8>,
    pub isotope: Option<u16>,
    pub chirality: Option<u8>,
    /// `false` when any atom in this slot's query contains: a recursive
    /// `$(...)` condition; a `NOT` over anything other than a single
    /// element (a bare `[!#6]`-style exclusion is fully captured by
    /// `excluded_elements` and does NOT make this `false`); or an `OR`
    /// combining primitives of genuinely different kinds (e.g. `[c,C]` --
    /// aromatic vs. aliphatic, or `[N,+1]` -- element vs. charge), since
    /// folding such alternatives into these fields would misrepresent a
    /// choice as a simultaneous requirement. An `OR` across values of the
    /// *same* primitive kind (e.g. `[N;H1,H2]`, `[N,O]`) is still
    /// considered completely summarized -- multiple `required_elements`/
    /// `hydrogen_constraints` entries already mean "any of these".
    ///
    /// Also `false` whenever the slot's query spans more than one atom
    /// (`query.atoms.len() > 1`) or has any bond at all (`!query.bonds
    /// .is_empty()`): every field above is a flat, atom-order-independent
    /// union/merge across the whole slot, so it cannot represent *which*
    /// atom carries *which* constraint, nor the bond topology connecting
    /// them. `[N:1][O:2]` (two bonded atoms, one N one O) and `[N,O:1]`
    /// (one atom that is N-or-O) produce recognizably different summaries
    /// only by accident of what happens to disagree; a multi-atom slot
    /// with no per-field disagreement would otherwise look identical to a
    /// single, fully-known atom. In every case, `query_smarts` on the
    /// enclosing type remains the authoritative representation; this
    /// struct is always auxiliary.
    pub summary_complete: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HintMissingPartner {
    pub slot_index: usize,
    pub query_smarts: String,
    pub required_features: HintRequiredFeatures,
}

#[derive(Debug, Clone, Serialize)]
pub struct HintBondChange {
    pub left_map: u16,
    pub right_map: u16,
    /// `"single"`/`"double"`/`"triple"`/`"aromatic"`/`"any"`/`"ring"`/
    /// `"up"`/`"down"`, `"complex"` for a compound AND/OR/NOT bond query
    /// this describer does not attempt to flatten, or
    /// `"directional_unspecified"` for an `"up"`/`"down"` bond whose
    /// orientation could not be trusted (see `mapped_bond_signature`) --
    /// never a possibly-wrong `"up"`/`"down"` in that case.
    pub order: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HintTransformation {
    pub bonds_formed: Vec<HintBondChange>,
    pub bonds_broken: Vec<HintBondChange>,
    pub bonds_order_changed: Vec<HintBondChange>,
}

/// `basis` is one of `"rule_name"`, `"derived_bond_delta"`, or
/// `"ambiguous_across_sources"` -- never a numeric confidence, and never a
/// named-reaction guess (e.g. "Buchwald-Hartwig") unless trusted template
/// metadata provides it, which `RetroRule` does not currently carry.
///
/// `"ambiguous_across_sources"` (`label` = `"mixed"`) is set when two
/// differently-named templates merge into the same hint (same retrieval
/// signature) but disagree on `"rule_name"`-basis label -- e.g. two rules
/// named differently that happen to produce the same bond delta/slot
/// structure for a multi-bond-change template. Rather than silently
/// keeping whichever source happened to be inserted first, both are
/// represented as unresolved. `"derived_bond_delta"`-basis labels cannot
/// disagree this way: they're derived purely from the (identical, since
/// part of the merge key) bond delta, not from either source's name.
#[derive(Debug, Clone, Serialize)]
pub struct HintReactionFamily {
    pub label: String,
    pub basis: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HintSource {
    pub template_id: String,
    pub rule_name: String,
    pub template_weight: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RetrievalHint {
    pub hint_id: String,
    pub rank: usize,
    pub reaction_family: HintReactionFamily,
    pub known_assignments: Vec<HintKnownAssignment>,
    pub missing_partners: Vec<HintMissingPartner>,
    pub transformation: HintTransformation,
    /// One query pattern per top-level forward-product component. Plural
    /// (unlike a single concrete product SMILES) because a template's
    /// product side may itself have multiple disconnected components (e.g.
    /// a metathesis-style swap) -- every one is a query pattern, never a
    /// concrete predicted structure.
    pub product_query_smarts: Vec<String>,
    /// Auxiliary only -- always derivable from `reaction_family`/
    /// `missing_partners`/`sources`, never overclaiming a named reaction or
    /// literal patent presence.
    pub search_terms: Vec<String>,
    /// Ranking signal only (maximum contributing source's template
    /// weight) -- not a probability of reaction success.
    pub proposal_score: f64,
    pub sources: Vec<HintSource>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ForwardRetrievalHintStats {
    pub rules_loaded: usize,
    pub templates_inspected: usize,
    /// A rule with an empty `smirks` field -- a graph-based/hard-coded
    /// transformation (e.g. Boc deprotection) rather than a reversible
    /// SMIRKS template, so it has no retro-SMIRKS to reverse and analyze
    /// statically. Same convention as `predict`/`enumerate`'s own
    /// `graph_rules_skipped`; never counted as a parse failure.
    pub graph_rules_skipped: usize,
    /// A non-empty retro SMIRKS that failed reversal or per-component
    /// SMARTS parsing -- always counted, the template is simply skipped,
    /// never a hard error for the whole report.
    pub template_parse_failed: usize,
    /// Sum of top-level forward-LHS + forward-RHS SMARTS components
    /// (`chematic::smarts::parse_smarts` calls) across every successfully
    /// parsed template -- the real per-template cost driver for the
    /// matching work below.
    pub smarts_components_parsed: usize,
    pub assignments_generated: usize,
    /// Templates for which `--max-assignments-per-template` cut off the
    /// full permutation space.
    pub templates_with_assignments_truncated: usize,
    pub hints_before_merge: usize,
    pub duplicate_hints_merged: usize,
    pub hints_returned: usize,
    pub hints_capped: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ForwardRetrievalHintReport {
    pub schema_version: u32,
    pub known_reactants: Vec<HintKnownReactantRef>,
    pub hints: Vec<RetrievalHint>,
    pub stats: ForwardRetrievalHintStats,
}
