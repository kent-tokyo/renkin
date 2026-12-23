//! Retro rules, prepared rule sets and the built-in defaults.

use super::*;

pub use chematic::core::Molecule;

#[derive(Debug, Clone)]
pub struct RetroRule {
    pub name: String,
    /// Stable identity, independent of file position/order/count and of the
    /// `name` display string. Hand-crafted rules: `rule:<name>`. Extracted
    /// templates: `smirks-sha256:<hex>` (see `template_id_for_smirks`).
    pub template_id: String,
    /// SMIRKS in "reactant>>product1.product2" form (retro direction).
    pub smirks: String,
    /// Log-frequency weight from USPTO training data. Hand-crafted rules use 1.0 (neutral).
    /// Extracted templates use ln(count + 1) — higher = more frequent in training set.
    pub weight: f64,
    /// Bitmask of required atomic numbers (bit N set ⟺ element N must appear in the target).
    /// Zero means no pre-screening (always attempt). Set at load time from SMIRKS or rule name.
    pub required_elements: u64,
}

impl Default for RetroRule {
    fn default() -> Self {
        Self {
            name: String::new(),
            template_id: String::new(),
            smirks: String::new(),
            weight: 1.0,
            required_elements: 0,
        }
    }
}

/// SMIRKS templates compiled once for reuse across every expansion in one
/// search or candidate-pool run. Graph-based rules have no entry because they
/// do not pass through chematic's reaction parser.
pub(crate) struct PreparedRuleSet {
    pub(super) by_template_id: FxHashMap<String, PreparedRetroRule>,
}

pub(crate) struct PreparedRetroRule {
    pub(super) source_smirks: String,
    pub(super) variants: Vec<PreparedReaction>,
    /// Conservative lower bounds for explicit element occurrences on the
    /// target (left-hand) side of the SMIRKS. Ambiguous atom expressions are
    /// omitted, so this signature may fail open but must never reject a valid
    /// match.
    pub(super) required_element_counts: Vec<(u8, u16)>,
    /// Explicit aromatic/aliphatic element lower bounds. Generic atomic
    /// number queries (`[#6]`) and compound atom expressions are omitted.
    pub(super) required_aromatic_element_counts: Vec<(u8, u16)>,
    pub(super) required_aliphatic_element_counts: Vec<(u8, u16)>,
    /// Conservative lower bounds for directly connected explicit element
    /// pairs on the target side. Ring-closure and ambiguous-atom bonds are
    /// omitted, so this also fails open.
    pub(super) required_bond_counts: Vec<(u16, u16)>,
    /// Same lower bounds with an explicit, unambiguous bond order attached.
    /// Implicit/query/stereo bond expressions are omitted, preserving the
    /// prefilter's no-false-negative contract.
    pub(super) required_typed_bond_counts: Vec<(u16, u16)>,
    /// Conservative lower bounds for the target-side query graph size.
    pub(super) required_atom_count: u16,
    pub(super) required_bond_count: u16,
}

impl PreparedRetroRule {
    pub(crate) fn variants(&self) -> &[PreparedReaction] {
        &self.variants
    }

    pub(crate) fn matches_inventory(&self, target: &crate::search::MoleculeInventory) -> bool {
        target.atom_count >= self.required_atom_count as usize
            && target.bond_count >= self.required_bond_count as usize
            && self
                .required_element_counts
                .iter()
                .all(|&(atomic_number, count)| {
                    target.element_counts[atomic_number as usize] >= count
                })
            && self
                .required_aromatic_element_counts
                .iter()
                .all(|&(atomic_number, count)| {
                    target.aromatic_element_counts[atomic_number as usize] >= count
                })
            && self
                .required_aliphatic_element_counts
                .iter()
                .all(|&(atomic_number, count)| {
                    target.aliphatic_element_counts[atomic_number as usize] >= count
                })
            && self.required_bond_counts.iter().all(|&(key, count)| {
                target
                    .bond_counts
                    .binary_search_by_key(&key, |&(target_key, _)| target_key)
                    .is_ok_and(|index| target.bond_counts[index].1 >= count)
            })
            && self.required_typed_bond_counts.iter().all(|&(key, count)| {
                target
                    .typed_bond_counts
                    .binary_search_by_key(&key, |&(target_key, _)| target_key)
                    .is_ok_and(|index| target.typed_bond_counts[index].1 >= count)
            })
    }
}

impl PreparedRuleSet {
    pub(crate) fn new(rules: &[RetroRule]) -> Self {
        Self::from_rule_sets(&[rules])
    }

    /// Compile the union of several rule slices once. This is used by staged
    /// coverage search so Stage 1 and Stage 2 share immutable query state while
    /// retaining independent frontier/search semantics.
    pub(crate) fn from_rule_sets(rule_sets: &[&[RetroRule]]) -> Self {
        let mut by_template_id = FxHashMap::default();
        for rule in rule_sets
            .iter()
            .flat_map(|rules| rules.iter())
            .filter(|rule| !rule.smirks.is_empty())
        {
            if by_template_id
                .get(&rule.template_id)
                .is_some_and(|prepared: &PreparedRetroRule| prepared.source_smirks == rule.smirks)
            {
                continue;
            }
            let variants = if rule.smirks.contains('#') {
                application_smirks_variants(&rule.smirks)
            } else {
                std::sync::Arc::new(vec![rule.smirks.clone()])
            };
            let prepared = variants
                .iter()
                .filter_map(|smirks| PreparedReaction::new(smirks).ok())
                .collect();
            let (required_atom_count, required_bond_count) =
                required_topology_size_from_smirks(&rule.smirks);
            let (required_aromatic_element_counts, required_aliphatic_element_counts) =
                required_atom_class_counts_from_smirks(&rule.smirks);
            by_template_id.insert(
                rule.template_id.clone(),
                PreparedRetroRule {
                    source_smirks: rule.smirks.clone(),
                    variants: prepared,
                    required_element_counts: required_element_counts_from_smirks(&rule.smirks),
                    required_aromatic_element_counts,
                    required_aliphatic_element_counts,
                    required_bond_counts: required_bond_counts_from_smirks(&rule.smirks),
                    required_typed_bond_counts: required_typed_bond_counts_from_smirks(
                        &rule.smirks,
                    ),
                    required_atom_count,
                    required_bond_count,
                },
            );
        }
        Self { by_template_id }
    }

    pub(crate) fn get(&self, rule: &RetroRule) -> Option<&PreparedRetroRule> {
        self.by_template_id
            .get(&rule.template_id)
            .filter(|prepared| prepared.source_smirks == rule.smirks)
    }
}

/// Stable identity for an extracted SMIRKS template: SHA-256 of the *trimmed*
/// SMIRKS string, hex-encoded, formatted as `smirks-sha256:<hex>`. Independent
/// of file position, load order, and count. Purely syntactic — no SMIRKS
/// canonicalization is performed, so two semantically-equivalent SMIRKS written
/// differently (e.g. different atom-map numbering) get different IDs.
pub fn template_id_for_smirks(smirks: &str) -> String {
    let digest = Sha256::digest(smirks.trim().as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("smirks-sha256:{hex}")
}

pub(super) fn rr(name: &str, smirks: &str) -> RetroRule {
    let required_elements = required_elements_from_smirks(smirks);
    RetroRule {
        name: name.into(),
        template_id: format!("rule:{name}"),
        smirks: smirks.into(),
        required_elements,
        ..Default::default()
    }
}

pub fn default_rules() -> Vec<RetroRule> {
    vec![
        // ── Acyl disconnections ──────────────────────────────────────────
        // Ester C(=O)-O → carboxylic acid + alcohol/phenol
        rr("ester_cleavage", ""), // graph-based: dispatched in apply_retro (avoids BFS-leakage)
        // Graph-based: dispatched in apply_retro (SMIRKS-based had BFS-leakage)
        rr("amide_cleavage", ""),
        // Ar-C(=O)R → Ar-H + R-C(=O)Cl (Friedel-Crafts retro)
        rr(
            "friedel_crafts_acylation_retro",
            "[c:1][C:2](=[O:3])>>[c:1].[C:2](=[O:3])Cl",
        ),
        // ── Aryl C-heteroatom disconnections ────────────────────────────
        // Ar-COOH → Ar-H + HCOOH (retro-Kolbe-Schmitt / decarboxylation).
        // The trailing atom is [OH], not bare O: a bare O also matches an ester
        // oxygen (Ar-C(=O)-O-R), and the R substituent isn't captured by this
        // 3-atom pattern — run_reactants then drops R entirely when building
        // the "free HCOOH" precursor fragment, silently losing atoms (e.g.
        // methyl benzoate COC(=O)c1ccccc1 → [benzene, formic acid], losing
        // the OMe). Requiring a terminal hydroxyl restricts the match to
        // genuine free carboxylic acids, where ester_cleavage doesn't apply.
        rr(
            "aryl_carboxylation_retro",
            "[c:1][C:2](=O)[OH]>>[c:1].[C:2](=O)O",
        ),
        // `aryl_amine_retro` ("[c:1][N:2]>>[c:1].[N:2]") was removed: on a
        // ring-fused nitrogen (N shared between the aromatic ring and a
        // fused saturated ring, e.g. an indoline-like bicyclic target), it
        // deletes the nitrogen outright instead of returning it as part of
        // a second precursor fragment — a genuine atom-loss defect, not an
        // intentional reagent omission (see `reagent_omission_template_allowlist`
        // in `synthesizability/schema.rs`, which already excluded this rule).
        // Confirmed on `uspto50k_test#L2263` (issue #77). The isolated cause
        // is chematic-rxn's product-template BFS carrying substituents from
        // each bare mapped-atom RHS through the still-connected fused-ring
        // target. The two reconstructed products overlap instead of forming
        // a valid graph partition; fragment sanitization then drops the
        // malformed N-bearing product, leaving an atom-deleting precursor.
        // Disabled permanently unless a graph-based, atom-balanced
        // disconnection with an unambiguous partition is designed. See
        // `aryl_amine_retro_removed_from_default_rules` below.
        //
        // `buchwald_hartwig_retro` ("[c:1][N:2]>>[c:1]Br.[N:2]") was removed
        // for the same reason and mechanism as `aryl_amine_retro` above --
        // same root cause (both product templates' bare single-atom RHS
        // fragments let substituent-carry-through BFS sweep unchecked
        // across a ring-fusion boundary), confirmed on the same
        // `c12c(NCCC2)ccc(c1)Br`-shaped repro. Worse in practice: not only
        // does the amine fragment vanish the same way, the *surviving*
        // aryl fragment comes back corrupted too (carry-through loops the
        // other way around the same ring through the same fusion carbon,
        // producing a spurious extra `Br` plus a dangling alkyl chain that
        // don't belong on the real precursor) -- a chemically-wrong
        // "solved" route, not just a missing one. See
        // `buchwald_hartwig_retro_removed_from_default_rules` below.
        // Ar-O → Ar-OH + leaving fragment (retro-Ullmann ether synthesis).
        // Graph-based (empty smirks, dispatched in apply_retro below), not a
        // SMIRKS string: chematic-rxn's own reactant-template parser is
        // plain-SMILES-only (no SMARTS `;`/`!`/`$(...)` operators -- confirmed
        // empirically, see docs/design/retro-rule-precision-gaps-v0.md #1),
        // so excluding an ester oxygen (Ar-O-C(=O)-R, which the old bare-O
        // SMIRKS also matched, mislabeling an ester cleavage as an Ullmann
        // ether disconnection) needs a graph-based carbonyl-neighbor check,
        // mirroring ester_cleavage_graph's own pattern below.
        rr("aryl_ether_retro", ""),
        // ── Aryl C-halide disconnections ────────────────────────────────
        // `aryl_chloride_retro` ("[c:1][Cl]>>[c:1]"), `aryl_iodide_retro`
        // ("[c:1][I]>>[c:1]"), and `aryl_fluoride_snAr_retro`
        // ("[c:1][F]>>[c:1]") were removed (31.11): each deleted a halogen
        // with no tracked precursor for where it went. Real synthesis of
        // Ar-X from Ar-H needs an explicit halogenating reagent (Cl2/FeCl3,
        // NCS, I2/oxidant, Selectfluor, ...); hydrodehalogenation back to
        // Ar-H needs an explicit reducing reagent (H2/Pd, Bu3SnH, ...).
        // Neither is modeled, so retro-applying these rules silently
        // dropped atoms (target MW > precursor MW) and produced
        // chemically-invalid "solved" routes — confirmed 100% (F, I) and
        // 73%+ (Cl; the remainder was a validator false-positive, tracked
        // separately as 31.12) Invalid+imbalanced on sampled USPTO-50k
        // targets. `aryl_fluoride_snAr_retro`'s name additionally claimed
        // SNAr chemistry it didn't represent (a real SNAr retro keeps a
        // leaving group on the ring; this one deleted straight to Ar-H).
        // No atom-balanced disconnection for Ar-X <-> Ar-H exists without
        // inventing an untracked reagent, so per project policy (default to
        // remove/deprecate absent a real atom-balanced alternative) these
        // were deleted outright rather than tightened. See
        // `aryl_chloride_retro_removed_from_default_rules` below.
        //
        // Ar-Cl → Ar-Br (halogen exchange retro; Ar-Br is often a cheaper BB)
        // — atom-preserving halogen swap, NOT the same bug, kept unchanged.
        rr("aryl_chloride_to_bromide", "[c:1][Cl]>>[c:1][Br]"),
        // ── Aryl C-C disconnections ──────────────────────────────────────
        // Graph-based: find Ar-Ar bridge bonds and split into Ar-Br + Ar.
        rr("suzuki_retro", ""),
        // `heck_retro` ("[c:1][CH:2]=[CH:3]>>[c:1][Br].[CH2:2]=[CH:3]") was
        // removed (found 2026-08-29 during reaction-family-mislabel-
        // regression-v0.md's hand-inspection of §3's candidate list, not
        // the rule-safety census's own static screen -- this rule's 2-atom
        // RHS fragment doesn't match the census's "bare single-atom RHS"
        // shape, so it was never flagged by that tool): on an internal
        // alkene that's endocyclic and fused to the same aromatic ring the
        // leaving-group Br attaches to (e.g. indene -- the cyclopentene
        // ring shares its fusion bond with the benzo ring), the declared
        // 2-fragment product ([c:1][Br] + [CH2:2]=[CH:3]) collapses into a
        // single connected product, since [CH:3]'s real "far side"
        // (continuing around the fused ring) reconnects to the very
        // aromatic ring the other fragment already claims -- topologically
        // impossible to cleanly separate the way the acyclic SMIRKS
        // assumes. Confirmed by direct `apply_retro` reproduction on
        // indene (`C1=Cc2ccccc2C1`, 9 heavy atoms): the single outcome
        // produced is one 8-atom bromotoluene-shaped fragment (the mapped
        // [CH:2] atom survives only as an isolated methyl substituent,
        // its double-bond partner [CH:3] and the ring-closing carbon
        // beyond it vanish entirely) -- a chemically-wrong "solved" route,
        // same broader ring-fusion/naive-fragment-splitting defect family
        // as `aryl_amine_retro`/`buchwald_hartwig_retro`/
        // `n_benzylation_retro`/`michael_retro`/`negishi_retro` above, but
        // its own distinct signature (connectivity collapse + atom loss,
        // not the bare-fragment atom-duplication those five share) since
        // this SMIRKS's RHS fragment is 2 atoms, not 1. See
        // `heck_retro_removed_from_default_rules` below.
        //
        // `heck_retro_terminal` ("[c:1][CH:2]=[CH2:3]>>[c:1][Br].
        // [CH2:2]=[CH2:3]") does NOT share this defect and is kept: its
        // terminal [CH2:3] endpoint is fully saturated (2 H, no room for a
        // ring-closure bond) and its [CH:2] atom's valence (aromatic bond +
        // double bond + 1 H = 4) leaves no room for a second ring bond
        // either -- structurally, this SMIRKS's own matched atoms can
        // never be embedded in a ring at all, proven by valence counting,
        // not just untested.
        // Ar-CH=CH2 → Ar-Br + CH2=CH2 (retro-Heck, terminal alkene / styrene)
        rr(
            "heck_retro_terminal",
            "[c:1][CH:2]=[CH2:3]>>[c:1][Br].[CH2:2]=[CH2:3]",
        ),
        // `negishi_retro` ("[c:1][CH2:2]>>[c:1][Br].[CH3:2]") was removed:
        // v0.36.0's rule-safety census flagged it as the top candidate
        // (structurally near-identical LHS/RHS shape to the already-removed
        // `buchwald_hartwig_retro`), and direct `apply_retro` reproduction
        // confirmed a real defect on a real ring-fused target (deliberately
        // constructed, not corpus-derived -- this rule had zero findings in
        // the 15-target smoke sample) -- on an Ar-CH2 bond that's part of a
        // saturated ring fused to the aromatic ring (e.g. an
        // indane/tetralin-type substructure), a 25-atom target produced a
        // single outcome summing to 49 heavy atoms across its precursors,
        // against a chemically correct 26 (target + one new Br). Same
        // defect class as `n_benzylation_retro`/`michael_retro` above
        // (under-constrained LHS + bare RHS fragment + a cut bond that's
        // part of a ring) and the same excess-over-correct atom-count
        // shape, but the exact BFS carry-through path was not traced, so
        // "same mechanism" is inferred from the shared structural
        // precondition and signature, not directly observed -- the
        // magnitude here (49 vs. 26, ~88% excess) is well beyond round 1's
        // (~22-25% excess), which may reflect a different-sized
        // carry-through region rather than an identical failure path. See
        // `negishi_retro_removed_from_default_rules` below.
        //
        // ── Aliphatic C-C disconnections ─────────────────────────────────
        // Generic aliphatic C-C bond cleavage
        rr("cc_single_cleavage", "[C:1][C:2]>>[C:1].[C:2]"),
        // Alkene → two carbonyls (retro-Wittig / retro-HWE)
        rr("wittig_retro", "[C:1]=[C:2]>>[C:1]=O.[C:2]=O"),
        // ── C-N disconnections ───────────────────────────────────────────
        // C-N → C=O + amine (retro-reductive amination; aliphatic C only)
        rr("reductive_amination_retro", "[C:1][N:2]>>[C:1]=O.[N:2]"),
        // Generic aliphatic C-N bond cleavage (N-alkylation retro)
        rr("cn_aliphatic_cleavage", "[C:1][N:2]>>[C:1].[N:2]"),
        // ── C-O disconnections ───────────────────────────────────────────
        // Generic aliphatic C-O bond cleavage (ether / O-alkylation retro)
        rr("co_aliphatic_cleavage", "[C:1][O:2]>>[C:1].[O:2]"),
        // Alcohol → ketone/aldehyde (retro-reduction; converts C-OH to C=O)
        rr("alcohol_oxidation_retro", "[C:1][OH:2]>>[C:1]=O"),
        // ── Sonogashira coupling ─────────────────────────────────────────────
        // Ar-C≡C-R → Ar-Br + HC≡C-R (retro-Sonogashira, Pd/Cu catalysis)
        rr("sonogashira_retro", "[c:1][C:2]#[C:3]>>[c:1]Br.[C:2]#[C:3]"),
        // ── Sulfonamide / diaryl sulfone disconnections ──────────────────────
        // Ar-SO2-NHR → Ar-SO2Cl + HNR. Graph-based (avoids BFS-leakage).
        rr("sulfonamide_retro", ""),
        // Ar-SO2-Ar' → Ar-SO2Cl + Ar'H (graph-based; Friedel-Crafts sulfonylation retro)
        rr("diaryl_sulfone_retro", ""),
        // R-O-C(=O)-NHR' → R-O-C(=O)Cl + H2NR' (graph-based carbamate formation)
        rr("carbamate_cleavage", ""),
        // R-NH-C(=O)-NHR' → R-N=C=O + H2NR' (graph-based urea cleavage)
        rr("urea_cleavage", ""),
        // ── N-protection / deprotection ──────────────────────────────────────
        // N-Boc → N-H (deprotect: TFA removes Boc). Graph-based to avoid leakage.
        rr("boc_deprotection_retro", ""),
        // Free amine → N-Boc precursor, complementary to the direction above.
        rr("boc_protection_retro", ""),
        // ── N-alkylation (more specific than cn_aliphatic_cleavage) ──────────
        // `n_benzylation_retro` ("[N:1][CH2:2][c:3]>>[N:1].[Br][CH2:2][c:3]")
        // was removed: v0.36.0's rule-safety census (issue #77-class screen,
        // docs/validation/rule-safety-census-2026-08-24.md) flagged it for
        // the same bare-single-atom-RHS shape as `aryl_amine_retro`/
        // `buchwald_hartwig_retro`, and direct `apply_retro` reproduction on
        // a real target confirmed it: on an N-CH2-Ar bond that's part of a
        // ring, substituent-carry-through BFS for the "bare" [N:1] fragment
        // loops the other way around the ring, producing a fragment that's
        // nearly the entire rest of the molecule, while the declared
        // Br-CH2-Ar leaving-group fragment comes back holding a piece of
        // the ring backbone that was never really a substituent -- a
        // chemically-wrong "solved" route, not a missing one, same failure
        // shape as the two already-removed rules. See
        // `n_benzylation_retro_removed_from_default_rules` below.
        //
        // ── Grignard / organolithium retro ───────────────────────────────────
        // `grignard_addition_retro`
        // ("[C:1]([OH:2])([C:3])[C:4]>>[C:1](=O)[C:3].[C:4]") was removed:
        // flagged by the v0.36.0 census and already carrying real
        // `SpectatorBondLoss` findings, confirmed by direct `apply_retro`
        // reproduction on a real ring-fused tertiary alcohol -- when the
        // atom-matcher binds the "bare" [C:4] leaving-group slot to a
        // ring-continuation bond rather than a genuine exocyclic
        // substituent (both are structurally valid matches for this
        // under-constrained LHS), cutting it doesn't actually separate
        // the molecule, and the carry-through duplicates ring atoms into
        // both declared fragments: an 11-atom target produced a single
        // outcome summing to 18 heavy atoms, against a chemically correct
        // 11 (this SMIRKS's RHS is atom-conserving) -- same defect class
        // (under-constrained LHS + bare RHS fragment + ring-membership at
        // the cut site) as `negishi_retro`/`n_benzylation_retro`/
        // `michael_retro` above, and the same excess-over-correct
        // signature, but the two output fragments here each contain a
        // *whole* extra benzene ring the 11-atom target only has one of --
        // wholesale ring duplication, not the more modest ~22-25% excess
        // round 1's two rules showed. Whether that's the identical BFS
        // failure path or a related-but-distinct one wasn't traced; treat
        // "same mechanism" claims across these four as inferred from the
        // shared precondition and signature shape, not directly observed.
        // Not every match is wrong (a genuine exocyclic substituent, e.g.
        // a real methyl-Grignard product, still disconnects correctly --
        // see the still-passing acyclic case this rule's removed
        // `SubstituentPreservationCase` used to cover), but an
        // under-constrained LHS with no ring/degree check can't tell the
        // two apart, so the rule is disabled entirely rather than kept
        // for the subset of inputs it handles correctly, matching this
        // codebase's established policy for this whole defect class. See
        // `grignard_addition_retro_removed_from_default_rules` below.
        //
        // ── Claisen / Dieckmann condensation ────────────────────────────────
        // β-ketoester → ester + ester (retro-Claisen condensation)
        rr(
            "claisen_retro",
            "[C:1](=O)[CH2:2][C:3](=O)[O:4]>>[C:1](=O)O.[C:2]=[C:3][O:4]",
        ),
        // ── Michael addition retro ───────────────────────────────────────────
        // `michael_retro`
        // ("[C:1][CH2:2][C:3]=[O:4]>>[C:1].[CH2:2]=[C:3][OH:4]") was removed:
        // same v0.36.0 rule-safety census flag and same confirmed mechanism
        // as `n_benzylation_retro` above -- on a C-CH2-C=O bond that's part
        // of a ring (e.g. a glutarimide), the "bare" [C:1] fragment's
        // carry-through loops around the ring the other way, producing
        // nearly the whole molecule as one fragment while the declared
        // enol fragment comes back as an unreal, garbled piece. Confirmed
        // by direct `apply_retro` reproduction on a real target. See
        // `michael_retro_removed_from_default_rules` below.
        //
        // ── Acyl chloride as electrophile source ─────────────────────────────
        // Acid chloride → carboxylic acid (SOCl2 activation retro)
        rr("acyl_chloride_from_acid", "[C:1](=[O:2])Cl>>[C:1](=[O:2])O"),
        // ── N-formylation / N-acylation (Cbz retro) ─────────────────────────
        // N-Cbz → N-H (hydrogenolysis retro, graph-based)
        rr("cbz_deprotection_retro", ""),
    ]
}
