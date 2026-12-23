use super::*;

/// Frozen fixture, `extracted_4255` on `C2c1cc(c(F)cc1C(O2)=O)F` (a
/// difluoro-substituted isobenzofuran-1(3H)-one / phthalide, benzo-fused
/// gamma-butyrolactone) <- `O=C.C(=O)O.c1(F)ccccc1F` (formaldehyde +
/// formic acid + 1,2-difluorobenzene, three independent fragments): a
/// third individually-investigated step from Finding #4's pilot
/// (`docs/validation/finding4-validator-pilot-2026-08-23.md`), per that
/// doc's own protocol -- not by re-running search.
///
/// Classified as **`genuine_template_error`**, the same failure class as
/// `extracted_112_indanone_is_genuine_template_error` above: a
/// two-or-more-fragment SMIRKS retro-template that models what is
/// actually an intramolecular ring bond as an intermolecular one.
///
/// `extracted_4255`'s SMIRKS
/// (`[C:2]-[O:3]-[CH2:1]-[c:5](:[c:4]):[c:6]>>O=[CH2:1].[C:2]-[OH:3].[c:4]:[cH:5]:[c:6]`)
/// breaks the phthalide's two ring-closing bonds (benzylic CH2-O and
/// benzylic CH2-aromatic) *and additionally* severs the carbonyl
/// carbon's own bond to its aromatic ring neighbor -- a bond the LHS
/// pattern never even examines (that aromatic atom isn't matched at
/// all), so the template has no way to know it's discarding a real,
/// present bond rather than a genuinely absent one. The result is 3
/// mutually independent fragments instead of the 2 that a correct retro
/// of this bicyclic lactone would produce (an open aryl fragment still
/// bearing both substituents, plus formaldehyde) -- let alone
/// recognizing this disconnection is intramolecular to begin with.
///
/// Both directions confirm this empirically:
/// - `apply_retro` on the real target reproduces the exact same
///   3-fragment disconnection fresh -- `["O=C", "C(=O)O",
///   "c1(F)ccccc1F"]`, the fixture's own precursors, matching the
///   pilot harness's raw output exactly.
/// - Forward-replaying those 3 precursors through the reversed SMIRKS
///   can only ever form ONE new bond (benzylic CH2 to one aromatic
///   ring), leaving the carbonyl fragment dangling as an open ester
///   chain (`Ar-CH2-O-C(=O)H`) rather than closing the second bond
///   back onto the SAME ring to re-form the fused 5-membered lactone --
///   structurally impossible from 3 independent molecules via this
///   rule. Neither of the 2 resulting open-chain regiochemical products
///   is or can be the bicyclic target.
///
/// Same likely-general-failure-class note as `extracted_112`: any
/// multi-fragment SMIRKS whose RHS declares a mapped atom's spectator
/// bond (one never examined by the LHS pattern) as absent will make
/// this same mistake whenever the target happens to have that
/// substituent tethered elsewhere. Not investigated further here.
#[test]
fn extracted_4255_difluorophthalide_is_genuine_template_error() {
    let target = "C2c1cc(c(F)cc1C(O2)=O)F";
    let precursors = [
        "O=C".to_string(),
        "C(=O)O".to_string(),
        "c1(F)ccccc1F".to_string(),
    ];
    let smirks =
        "[C:2]-[O:3]-[CH2:1]-[c:5](:[c:4]):[c:6]>>O=[CH2:1].[C:2]-[OH:3].[c:4]:[cH:5]:[c:6]";
    let rule = rr("extracted_4255", smirks);
    let target_mol = mol_from_smiles(target).unwrap();
    let target_canon = to_canonical(&target_mol);

    // apply_retro reproduces the exact 3-fragment disconnection fresh,
    // from the real target -- confirms this isn't a harness-only
    // artifact.
    let retro_outcomes = apply_retro(&target_mol, &rule);
    let retro_smiles: Vec<Vec<String>> = retro_outcomes
        .iter()
        .map(|outcome| outcome.iter().map(|p| to_canonical(&p.mol)).collect())
        .collect();
    let expected_precursors: Vec<String> = precursors
        .iter()
        .map(|s| to_canonical(&mol_from_smiles(s).unwrap()))
        .collect();
    assert!(
        retro_smiles.iter().any(|outcome| outcome
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            == expected_precursors.iter().collect()),
        "apply_retro must still reproduce this exact 3-fragment disconnection: {retro_smiles:?}"
    );

    // Exhaustive forward replay of the declared precursors: every
    // possible product is a plain open-chain formate-ester regioisomer,
    // never the fused bicyclic target.
    let reactant_mols: Vec<Molecule> = precursors
        .iter()
        .map(|s| mol_from_smiles(s).unwrap())
        .collect();
    let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
    let (lhs, rhs) = smirks.split_once(">>").unwrap();
    let fwd = format!("{rhs}>>{lhs}");
    let products: std::collections::BTreeSet<String> = run_reactants(&fwd, &reactant_refs)
        .unwrap()
        .into_iter()
        .flatten()
        .map(|m| to_canonical(&m))
        .collect();
    // Product count (currently 2 open-chain formate-ester regioisomers)
    // is supplementary evidence, not the classification's essential
    // claim -- a future chematic regiochemistry-enumeration/dedup
    // change could shift the count without changing the underlying
    // chemical conclusion. The essential claims are: at least one
    // product exists, and none of them is the target. Canonical-SMILES
    // inequality is a sufficient stand-in for "never reconstructs the
    // fused ring" here since this target has no stereocenters -- a
    // constitutional match would necessarily canonicalize identically.
    assert!(
        !products.is_empty(),
        "forward replay of the declared precursors must produce at least one candidate \
             product: {products:?}"
    );
    assert!(
        !products.contains(&target_canon),
        "formaldehyde + formic acid + 1,2-difluorobenzene as three separate molecules must \
             never be able to forward-produce the fused bicyclic target -- if this starts \
             passing, the underlying chematic/apply_retro fragment-tether-tracking behavior \
             changed and this classification needs re-checking, not just the assertion updated: \
             {products:?}"
    );
}

/// Regression test for chematic issue #19 (fixed in 0.4.14):
/// parse_smarts must accept atom-map notation (:N).
#[test]
fn parse_smarts_accepts_atom_maps() {
    assert!(parse_smarts("[C:1](=[O:2])[N:3]").is_ok());
    assert!(parse_smarts("[NH2:1]-[c:2]").is_ok());
    assert!(parse_smarts("[O:1]=[C:2]").is_ok());
    // Phase 15: @/@@ stereo + atom-map (chematic #20 fixed in 0.4.13)
    assert!(parse_smarts("[C@:1]").is_ok(), "@ + atom-map must parse");
    assert!(
        parse_smarts("[C@@H:2]").is_ok(),
        "@@ + H + atom-map must parse"
    );
    assert!(
        parse_smarts("[C@H:1]-[c:2]").is_ok(),
        "stereo SMIRKS reactant must parse"
    );
}

/// Phase 15 regression: tetrahedral @/@@ in run_reactants (chematic #20, fixed in v0.4.13).
/// A stereo-specific SMIRKS must only match the correct enantiomer.
#[test]
fn tetrahedral_stereo_filter_rejects_wrong_enantiomer() {
    // Retro-oxidation: chiral alcohol → ketone.
    // [C:1]-[C@H:2](-[OH:3])-[c:4] should match only the R-enantiomer.
    let smirks = "[C:1]-[C@H:2](-[OH:3])-[c:4]>>[C:1]-[C:2](=[O:3])-[c:4]";
    let r_alcohol = parse("C[C@H](O)c1ccccc1").unwrap(); // (R) — should match
    let s_alcohol = parse("C[C@@H](O)c1ccccc1").unwrap(); // (S) — must NOT match

    let r_results = run_reactants(smirks, &[&r_alcohol]).unwrap_or_default();
    let s_results = run_reactants(smirks, &[&s_alcohol]).unwrap_or_default();

    if r_results.is_empty() {
        // The mapped product carbon retains the reactant's explicit H;
        // chematic 1.1.1 correctly rejects the resulting pentavalent
        // carbon. Matching must still be enantiomer-selective.
        assert_eq!(
            assert_native_rejection(
                smirks,
                &r_alcohol,
                chematic::rxn::ProductRejectionReason::Valence,
            ),
            1
        );
    }
    assert!(
        s_results.is_empty(),
        "S-alcohol must NOT match @-SMIRKS (chematic #20 regression); got {} result(s)",
        s_results.len()
    );
    assert_native_no_match(smirks, &s_alcohol);
}

/// Regression test for chematic issue #18 (fixed in 0.4.14):
/// run_reactants products must not have unnecessary bracket atoms.
#[test]
fn run_reactants_products_no_bracket_atoms() {
    let mol = parse("CC(=O)Nc1ccccc1").unwrap();
    let smirks = "[C:1](=[O:2])[N:3]>>[C:1](=[O:2])O.[N:3]";
    let results = run_reactants(smirks, &[&mol]).unwrap_or_default();
    assert!(!results.is_empty());
    for group in &results {
        for product in group {
            let canon = canonical_smiles(product);
            assert!(
                !canon.starts_with('['),
                "product has unexpected bracket atom: {canon}"
            );
        }
    }
}

/// Regression test for chematic issue #21 (fixed in 0.4.15):
/// run_reactants must filter reactants by E/Z geometry when SMIRKS specifies /\.
/// Using the retro-Wittig example from the issue: Z-specific SMIRKS must not match E-alkene.
#[test]
fn ez_stereo_filter_rejects_wrong_geometry() {
    // Z-selective SMIRKS: [C:1]/[C:2]=[C:3]\[C:4] matches only Z-alkenes
    let smirks = "[C:1]/[C:2]=[C:3]\\[C:4]>>[C:1][C:2]=O.[O:3]=[C:4]";
    let z_hexene = parse("CC/C=C\\CC").unwrap(); // (Z)-3-hexene — should match
    let e_hexene = parse("CC/C=C/CC").unwrap(); // (E)-3-hexene — must NOT match

    let z_results = run_reactants(smirks, &[&z_hexene]).unwrap_or_default();
    let e_results = run_reactants(smirks, &[&e_hexene]).unwrap_or_default();

    assert!(
        !z_results.is_empty(),
        "Z-alkene must match Z-SMIRKS (chematic #21 regression)"
    );
    assert!(
        e_results.is_empty(),
        "E-alkene must NOT match Z-SMIRKS (chematic #21 regression); got {} result set(s)",
        e_results.len()
    );
}

/// diaryl_sulfone_retro: diphenyl sulfone → benzenesulfonyl chloride + benzene.
#[test]
fn diaryl_sulfone_retro_diphenyl_sulfone() {
    let mol = mol_from_smiles("O=S(=O)(c1ccccc1)c1ccccc1").unwrap(); // diphenyl sulfone
    let rule = rr("diaryl_sulfone_retro", "");
    let results = apply_retro(&mol, &rule);

    assert!(
        !results.is_empty(),
        "diaryl_sulfone_retro must fire on diphenyl sulfone"
    );
    // Must produce benzenesulfonyl chloride (PhSO2Cl) and benzene (PhH)
    let flat: Vec<_> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.as_str()))
        .collect();
    // canonical SMILES for PhSO2Cl is "O=S(c1ccccc1)(Cl)=O"
    let has_so2cl = flat.iter().any(|s| s.contains("Cl") && s.contains('S'));
    assert!(has_so2cl, "must produce ArSO2Cl; got {flat:?}");
    let has_benzene = flat.contains(&"c1ccccc1");
    assert!(has_benzene, "must produce benzene; got {flat:?}");
}

/// diaryl_sulfone_retro: asymmetric sulfone gives two distinct disconnections.
#[test]
fn diaryl_sulfone_retro_asymmetric() {
    // 4-methylphenyl phenyl sulfone
    let mol = mol_from_smiles("O=S(=O)(c1ccc(C)cc1)c1ccccc1").unwrap();
    let rule = rr("diaryl_sulfone_retro", "");
    let results = apply_retro(&mol, &rule);

    assert!(
        results.len() >= 2,
        "asymmetric diaryl sulfone must give ≥2 disconnections; got {}",
        results.len()
    );
}

/// diaryl_sulfone_retro must NOT fire on a simple thioether (no =O on S).
#[test]
fn diaryl_sulfone_retro_no_fire_on_thioether() {
    let mol = mol_from_smiles("c1ccccc1Sc1ccccc1").unwrap(); // diphenyl thioether
    let rule = rr("diaryl_sulfone_retro", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        results.is_empty(),
        "diaryl_sulfone_retro must NOT fire on thioether; got {} result set(s)",
        results.len()
    );
}

/// Symmetric counterpart: E-selective SMIRKS must match E-alkene and reject Z-alkene.
#[test]
fn ez_stereo_e_selective_smirks() {
    // E-selective SMIRKS: [C:1]/[C:2]=[C:3]/[C:4] matches only E-alkenes
    let smirks = "[C:1]/[C:2]=[C:3]/[C:4]>>[C:1][C:2]=O.[O:3]=[C:4]";
    let e_hexene = parse("CC/C=C/CC").unwrap(); // (E)-3-hexene — should match
    let z_hexene = parse("CC/C=C\\CC").unwrap(); // (Z)-3-hexene — must NOT match

    let e_results = run_reactants(smirks, &[&e_hexene]).unwrap_or_default();
    let z_results = run_reactants(smirks, &[&z_hexene]).unwrap_or_default();

    assert!(!e_results.is_empty(), "E-alkene must match E-SMIRKS");
    assert!(
        z_results.is_empty(),
        "Z-alkene must NOT match E-SMIRKS; got {} result set(s)",
        z_results.len()
    );
}

/// Stereo-unspecified SMIRKS must match both E- and Z-alkenes.
#[test]
fn ez_stereo_unspecified_smirks_matches_both_geometries() {
    // No /\ in SMIRKS → geometry-agnostic
    let smirks = "[C:1][C:2]=[C:3][C:4]>>[C:1][C:2]=O.[O:3]=[C:4]";
    let e_hexene = parse("CC/C=C/CC").unwrap();
    let z_hexene = parse("CC/C=C\\CC").unwrap();

    let e_results = run_reactants(smirks, &[&e_hexene]).unwrap_or_default();
    let z_results = run_reactants(smirks, &[&z_hexene]).unwrap_or_default();

    assert!(
        !e_results.is_empty(),
        "non-stereo SMIRKS must match E-alkene"
    );
    assert!(
        !z_results.is_empty(),
        "non-stereo SMIRKS must match Z-alkene"
    );
}

/// Real-world example: retro-Wittig on (E)-stilbene vs (Z)-stilbene.
/// E-selective SMIRKS (Ph/C=C/Ph pattern) must discriminate between isomers.
#[test]
fn ez_stereo_stilbene_wittig_discrimination() {
    // E-selective retro-Wittig: splits E-stilbene into two benzaldehyde equivalents
    let smirks = "[c:1]/[C:2]=[C:3]/[c:4]>>[c:1][C:2]=O.[O:3]=[C:4][c:4]";
    let e_stilbene = parse("c1ccccc1/C=C/c1ccccc1").unwrap(); // (E)-stilbene
    let z_stilbene = parse("c1ccccc1/C=C\\c1ccccc1").unwrap(); // (Z)-stilbene

    let e_results = run_reactants(smirks, &[&e_stilbene]).unwrap_or_default();
    let z_results = run_reactants(smirks, &[&z_stilbene]).unwrap_or_default();

    assert!(
        !e_results.is_empty(),
        "E-selective SMIRKS must fire on (E)-stilbene"
    );
    assert!(
        z_results.is_empty(),
        "E-selective SMIRKS must NOT fire on (Z)-stilbene; got {} result set(s)",
        z_results.len()
    );
}

/// Frozen fixture, `extracted_109` on `C1CCCC[C@H](N1)C` <-
/// `C(C)(CCCC)=O.C(CCN)C` (a methyl-butyl ketone + n-butylamine): a
/// third individually-investigated step from Finding #4's pilot
/// (`docs/validation/finding4-validator-pilot-2026-08-23.md`), per
/// that doc's own protocol -- not by re-running search.
///
/// Note: the pilot's preliminary visual note called the target
/// "2-methylpiperidine". That was wrong -- `target_mol.atom_count()`
/// is 8 (6 ring carbons + 1 ring nitrogen + 1 exocyclic methyl),
/// confirming a 7-membered ring: this is **2-methylazepane**
/// (hexahydro-2-methyl-1H-azepine), not the 6-membered piperidine.
/// Doesn't change the classification below, but corrects the record.
///
/// Classified as **`genuine_template_error`**, and a second concrete
/// instance of the same failure class documented on `extracted_112`
/// (`extracted_112_indanone_is_genuine_template_error` above): a
/// two-fragment retro-SMIRKS (RHS = `ketone . amine`, `.`-separated)
/// applied to a target where the two "fragments" are not actually
/// separate molecules -- they're tethered to each other via the rest
/// of a ring the LHS pattern never examines.
///
/// `extracted_109`'s SMIRKS
/// (`[C:2]-[CH:1](-[NH:5]-[C:4])-[C:3]>>O=[C:1](-[C:2])-[C:3].[C:4]-[NH2:5]`)
/// is a standard retro-reductive-amination template, correct in
/// general for genuinely intermolecular cases (ketone + amine ->
/// secondary amine). In the target, `[CH:1]` and `[NH:5]` are two
/// adjacent atoms of the SAME 7-membered ring; `[C:4]` (`NH:5`'s other
/// neighbor) is reachable from `[CH:1]`'s own other ring substituent
/// via the rest of that same ring. Cutting only the matched
/// `[CH:1]`-`[NH:5]` bond therefore cannot split the molecule in two
/// -- topologically it can only open the ring into a single
/// amino-ketone chain. The real retro-relationship here is an
/// intramolecular ring-closing reductive amination (one precursor
/// molecule, not two separate building blocks).
///
/// Confirmed empirically, both directions:
/// - `apply_retro` on the real target reproduces the exact same wrong
///   two-fragment split fresh (not a harness-only artifact) -- and the
///   two fragments' combined heavy-atom count (12: 7 + 5) *exceeds*
///   the target's own heavy-atom count (8), which is impossible for a
///   real bond-breaking disconnection (retro of this reaction class
///   should conserve every target atom and add exactly one new
///   oxygen). That numeric inflation is itself direct evidence the
///   declared fragmentation isn't a real graph cut of this target.
/// - Forward-replaying the declared precursors through the reversed
///   SMIRKS produces exactly one product, a plain open-chain secondary
///   amine -- not a ring, and not the target under any of canonical /
///   connectivity-only (stereo-stripped) comparison.
///
/// The validator's `Invalid` verdict is correct, for the right reason.
/// Atom-balance still reports `true` in the pilot's own harness output
/// because `atom_conservation` checks gross formula/MW, not graph
/// connectivity -- expected, not a separate bug, same as
/// `extracted_112`.
#[test]
fn extracted_109_azepane_is_genuine_template_error() {
    let target = "C1CCCC[C@H](N1)C";
    let precursors = ["C(C)(CCCC)=O".to_string(), "C(CCN)C".to_string()];
    let smirks = "[C:2]-[CH:1](-[NH:5]-[C:4])-[C:3]>>O=[C:1](-[C:2])-[C:3].[C:4]-[NH2:5]";
    let rule = rr("extracted_109", smirks);
    let target_mol = mol_from_smiles(target).unwrap();
    let target_canon = to_canonical(&target_mol);

    assert_eq!(
        target_mol.atom_count(),
        8,
        "target must be the 7-membered-ring 2-methylazepane (8 heavy atoms), \
             not the 6-membered piperidine the pilot's preliminary note assumed"
    );

    // apply_retro reproduces the exact wrong disconnection fresh, from
    // the real target -- confirms this isn't a harness-only artifact.
    let retro_outcomes = apply_retro(&target_mol, &rule);
    if retro_outcomes.is_empty() {
        assert_native_rejection(
            smirks,
            &target_mol,
            chematic::rxn::ProductRejectionReason::Valence,
        );
    }
    let retro_smiles: Vec<Vec<String>> = retro_outcomes
        .iter()
        .map(|outcome| outcome.iter().map(|p| to_canonical(&p.mol)).collect())
        .collect();
    let expected_precursors: Vec<String> = precursors
        .iter()
        .map(|s| to_canonical(&mol_from_smiles(s).unwrap()))
        .collect();
    if !retro_outcomes.is_empty() {
        assert!(
            retro_smiles.iter().any(|outcome| outcome
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                == expected_precursors.iter().collect()),
            "apply_retro must still reproduce this exact wrong disconnection: {retro_smiles:?}"
        );
    }

    // The declared precursors' combined atom count must exceed the
    // target's own -- direct evidence this "split" is not a real cut
    // of this target's graph (impossible for a genuine disconnection).
    let precursor_atom_total: usize = precursors
        .iter()
        .map(|s| mol_from_smiles(s).unwrap().atom_count())
        .sum();
    assert!(
        precursor_atom_total > target_mol.atom_count(),
        "declared precursors ({precursor_atom_total} atoms) were expected to exceed the \
             target's own atom count ({}) -- if this stops holding, the underlying apply_retro \
             ring-splitting behavior changed and this classification needs re-checking",
        target_mol.atom_count()
    );

    // Forward replay of the declared precursors: only one product
    // forms, a plain open-chain secondary amine -- not the target,
    // under canonical or connectivity-only (stereo-stripped) identity.
    let reactant_mols: Vec<Molecule> = precursors
        .iter()
        .map(|s| mol_from_smiles(s).unwrap())
        .collect();
    let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
    let (lhs, rhs) = smirks.split_once(">>").unwrap();
    let fwd = format!("{rhs}>>{lhs}");
    let products: std::collections::BTreeSet<String> = run_reactants(&fwd, &reactant_refs)
        .unwrap()
        .into_iter()
        .flatten()
        .map(|m| to_canonical(&m))
        .collect();
    // Product count (currently 1) is supplementary evidence, not the
    // classification's essential claim -- demoted from a hard
    // assertion so a future chematic enumeration change can't
    // spuriously break this fixture without changing the chemical
    // conclusion. The essential claims are: at least one product
    // exists, and none of them is the target (checked below, plus the
    // stereo-stripped connectivity check).
    assert!(
        !products.is_empty(),
        "forward replay of the declared precursors must produce at least one candidate \
             product: {products:?}"
    );
    assert!(
        !products.contains(&target_canon),
        "two separate molecules must never forward-produce the ring target: {products:?}"
    );
    let strip_stereo = |s: &str| s.replace('@', "");
    let target_no_stereo = strip_stereo(&target_canon);
    assert!(
        !products.iter().any(|p| strip_stereo(p) == target_no_stereo),
        "products must not even match the target's connectivity ignoring stereo -- this is \
             a connectivity error, not a stereo-only gap like co_aliphatic_cleavage: {products:?}"
    );
}

// ── declared_forward_smirks: forward-replay evidence for graph-based rules ──
//
// Closes the gap in docs/design/retro-rule-precision-gaps-v0.md #5:
// graph-based rules (empty RetroRule::smirks) have no string for
// bridge::forward to reverse-apply, so routes using them could never
// reach forward_validation: pass via self-audit. See that function's
// own doc comment for the full mechanism.

/// Frozen fixture, `extracted_112` on `c2ccc1CCC(c1c2)=O` (1-indanone)
/// <- `C(C(=O)Cl)C.c1ccc(C)cc1` (propionyl chloride + toluene): a
/// second individually-investigated step from Finding #4's pilot
/// (`docs/validation/finding4-validator-pilot-2026-08-23.md`), per
/// that doc's own protocol -- not by re-running search.
///
/// Classified as **`genuine_template_error`**, more serious than the
/// `co_aliphatic_cleavage` case
/// (`co_aliphatic_cleavage_piperidinyl_carbamate_is_source_step_underspecified`
/// in `validation::forward`'s tests): there the *connectivity* was
/// right and only stereochemistry was unverifiable. Here the
/// connectivity itself is wrong.
///
/// `extracted_112`'s own SMIRKS
/// (`[C:2]-[C:1](=[O:3])-[c:5](:[c:4]):[c:6]>>Cl-[C:1](-[C:2])=[O:3].[c:4]:[cH:5]:[c:6]`)
/// is a completely standard, real retro-Friedel-Crafts-acylation
/// template (Ar-C(=O)R -> ArH + Cl-C(=O)R), correct as a general
/// *intermolecular* transform. 1-indanone's ketone carbon and its
/// aromatic ring are not just "nearby" -- the ring is the SAME ring
/// the ketone's own alkyl tail (via the fused 5-membered ring) loops
/// back onto, making the real disconnection intramolecular (the real
/// synthesis: 3-arylpropionic acid/chloride cyclizes onto its own
/// tethered phenyl ring). The template's LHS only examines the
/// immediate reaction-center neighborhood (the acyl carbon, its two
/// substituents, and the three explicitly-matched ring atoms) and has
/// no way to notice that the "two separate RHS fragments" it declares
/// are, in THIS specific target, still connected to each other via
/// the tether atoms outside that match.
///
/// Both directions confirm this empirically, not just structurally:
/// - `apply_retro` on the real target reproduces the exact same wrong
///   disconnection fresh (not a one-off harness artifact) --
///   `["C(C(=O)Cl)C", "c1ccc(C)cc1"]`, the fixture's own precursors.
/// - Forward-replaying those precursors through the reversed SMIRKS
///   is exhaustive (chematic tries the acylation at every one of
///   toluene's aromatic C-H positions) and produces exactly 3 distinct
///   products -- the ortho/meta/para propiophenone regioisomers --
///   **none of which is or can be 1-indanone**: toluene and propionyl
///   chloride as two genuinely separate, untethered molecules can only
///   ever combine into an open-chain aryl ketone, never a fused
///   bicyclic ring system, regardless of which ring position reacts.
///
/// The validator's `Invalid` verdict is correct, and correct for the
/// right reason: this declared step does not describe a real
/// reaction. Atom-balance still reports `true` for this step (already
/// confirmed by the pilot's own harness output) because
/// `atom_conservation`'s check is gross-formula/MW-based, not
/// connectivity-aware -- expected, not a separate bug; exactly why the
/// SMIRKS-reversal forward validator exists as a distinct check.
///
/// Likely a general failure-class, not unique to this one template:
/// any two-fragment SMIRKS retro-template whose RHS declares two
/// independent products can silently produce this same
/// intramolecular-modeled-as-intermolecular error whenever the target
/// happens to have those two "fragments" tethered together elsewhere
/// (any other ring-forming disconnection matched by a template learned
/// from intermolecular training examples). Not investigated further
/// here -- filing as a general issue is a separate, explicitly
/// authorized step, not implied by this fixture.
#[test]
fn extracted_112_indanone_is_genuine_template_error() {
    let target = "c2ccc1CCC(c1c2)=O";
    let precursors = ["C(C(=O)Cl)C".to_string(), "c1ccc(C)cc1".to_string()];
    let smirks =
        "[C:2]-[C:1](=[O:3])-[c:5](:[c:4]):[c:6]>>Cl-[C:1](-[C:2])=[O:3].[c:4]:[cH:5]:[c:6]";
    let rule = rr("extracted_112", smirks);
    let target_mol = mol_from_smiles(target).unwrap();
    let target_canon = to_canonical(&target_mol);

    // apply_retro reproduces the exact wrong disconnection fresh, from
    // the real target -- confirms this isn't a harness-only artifact.
    let retro_outcomes = apply_retro(&target_mol, &rule);
    let retro_smiles: Vec<Vec<String>> = retro_outcomes
        .iter()
        .map(|outcome| outcome.iter().map(|p| to_canonical(&p.mol)).collect())
        .collect();
    let expected_precursors: Vec<String> = precursors
        .iter()
        .map(|s| to_canonical(&mol_from_smiles(s).unwrap()))
        .collect();
    assert!(
        retro_smiles.iter().any(|outcome| outcome
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            == expected_precursors.iter().collect()),
        "apply_retro must still reproduce this exact wrong disconnection: {retro_smiles:?}"
    );

    // Exhaustive forward replay of the declared precursors: every
    // possible product is a plain open-chain propiophenone
    // regioisomer, none of which is (or topologically can be) the
    // fused-ring target.
    let reactant_mols: Vec<Molecule> = precursors
        .iter()
        .map(|s| mol_from_smiles(s).unwrap())
        .collect();
    let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
    let (lhs, rhs) = smirks.split_once(">>").unwrap();
    let fwd = format!("{rhs}>>{lhs}");
    let products: std::collections::BTreeSet<String> = run_reactants(&fwd, &reactant_refs)
        .unwrap()
        .into_iter()
        .flatten()
        .map(|m| to_canonical(&m))
        .collect();
    assert_eq!(
        products.len(),
        3,
        "expected exactly the 3 open-chain ortho/meta/para regioisomers: {products:?}"
    );
    assert!(
        !products.contains(&target_canon),
        "toluene + propionyl chloride as two separate molecules must never be able to \
             forward-produce the fused-ring target -- if this starts passing, the underlying \
             chematic/apply_retro fragment-tether-tracking behavior changed and this \
             classification needs re-checking, not just the assertion updated: {products:?}"
    );
}

#[test]
fn declared_forward_smirks_none_for_smirks_based_rule() {
    // co_aliphatic_cleavage already has a real smirks -- this function
    // must not do anything for it (forward.rs's existing
    // rules_by_template_id path already handles it).
    assert_eq!(
        declared_forward_smirks(
            "co_aliphatic_cleavage",
            "CO",
            &["C".to_string(), "O".to_string()]
        ),
        None
    );
}

#[test]
fn declared_forward_smirks_none_for_unknown_rule() {
    assert_eq!(
        declared_forward_smirks("not_a_real_rule", "CO", &["C".to_string(), "O".to_string()]),
        None
    );
}

#[test]
fn declared_forward_smirks_ester_cleavage_real_repro() {
    // The exact repro from docs/design/retro-rule-precision-gaps-v0.md
    // #5: aspirin's ester_cleavage-based route.
    let target = "CC(=O)Oc1ccccc1C(=O)O";
    let precursors = vec![
        to_canonical(&mol_from_smiles("CC(=O)O").unwrap()),
        to_canonical(&mol_from_smiles("Oc1ccccc1C(=O)O").unwrap()),
    ];
    let smirks = declared_forward_smirks("ester_cleavage", target, &precursors)
        .expect("must derive a forward smirks for this real ester_cleavage outcome");

    // Real, atom-mapped, and -- most importantly -- actually replays
    // forward via chematic's own reaction engine, exactly the check
    // bridge::forward::validate_step_forward performs.
    assert!(
        smirks.contains(':'),
        "expected atom-mapped smirks: {smirks}"
    );
    let (lhs, rhs) = smirks.split_once(">>").unwrap();
    let forward_smirks = format!("{rhs}>>{lhs}");
    let reactant_mols: Vec<Molecule> = rhs
        .split('.')
        .map(|s| mol_from_smiles(s).unwrap())
        .collect();
    let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
    let products = run_reactants(&forward_smirks, &reactant_refs)
        .expect("forward-reversed smirks must at least parse and run");
    let target_canon = to_canonical(&mol_from_smiles(target).unwrap());
    let reproduced = products.iter().any(|pset| {
        pset.iter()
            .any(|p| to_canonical(&clear_atom_maps(p)) == target_canon)
    });
    assert!(
        reproduced,
        "forward-reversed smirks must reproduce the real target: {smirks}"
    );
}

#[test]
fn declared_forward_smirks_suzuki_retro_real_repro() {
    let target = "c1ccc(-c2ccccc2)cc1"; // biphenyl
    let precursors = vec![
        to_canonical(&mol_from_smiles("Brc1ccccc1").unwrap()),
        to_canonical(&mol_from_smiles("OB(O)c1ccccc1").unwrap()),
    ];
    let smirks = declared_forward_smirks("suzuki_retro", target, &precursors)
        .expect("must derive a forward smirks for this real suzuki_retro outcome");
    assert!(
        smirks.contains(':'),
        "expected atom-mapped smirks: {smirks}"
    );
}

#[test]
fn declared_forward_smirks_preserves_tetrahedral_stereocenter() {
    // methyl (S)-2-acetoxypropanoate: acetate ester of methyl (S)-lactate.
    // `atom.chirality` is an Atom-level field copied by `Atom::clone`, so
    // with_sequential_atom_maps's rebuild carries it through even before
    // the copy_stereo_*/copy_bond_directions_from calls below -- verified
    // directly, not just asserted; those calls stay for parity with
    // clear_atom_maps and defense against stereo forms this specific
    // case doesn't exercise (e.g. enhanced/relative stereo groups).
    let target = "CC(=O)O[C@@H](C)C(=O)OC";
    let target_canon = to_canonical(&mol_from_smiles(target).unwrap());
    let rule = rr("ester_cleavage", "");
    let outcomes = apply_retro(&mol_from_smiles(target).unwrap(), &rule);
    assert!(!outcomes.is_empty());
    for outcome in &outcomes {
        let precursors: Vec<String> = outcome
            .iter()
            .map(|p| to_canonical(&clear_atom_maps(&p.mol)))
            .collect();
        let smirks = declared_forward_smirks("ester_cleavage", target, &precursors)
            .unwrap_or_else(|| panic!("must derive a forward smirks for {precursors:?}"));
        assert!(
            smirks.contains('@'),
            "expected the stereocenter to survive into the smirks: {smirks}"
        );
        let (lhs, rhs) = smirks.split_once(">>").unwrap();
        let forward_smirks = format!("{rhs}>>{lhs}");
        let reactant_mols: Vec<Molecule> = rhs
            .split('.')
            .map(|s| mol_from_smiles(s).unwrap())
            .collect();
        let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
        let products = run_reactants(&forward_smirks, &reactant_refs)
            .expect("forward-reversed smirks must at least parse and run");
        let reproduced_exact = products.iter().any(|pset| {
            pset.iter()
                .any(|p| to_canonical(&clear_atom_maps(p)) == target_canon)
        });
        assert!(
            reproduced_exact,
            "forward replay must reproduce the exact stereo-tagged target: {smirks}"
        );
    }
}

#[test]
fn declared_forward_smirks_preserves_spectator_e_z_double_bond() {
    // The E-alkene is a spectator far from the ester bond being cut --
    // molecule-level bond-direction data (copy_bond_directions_from),
    // not the atom-level chirality field the tetrahedral case above
    // exercises.
    let target = "CC(=O)Oc1ccc(/C=C/C)cc1";
    let target_canon = to_canonical(&mol_from_smiles(target).unwrap());
    let rule = rr("ester_cleavage", "");
    let outcomes = apply_retro(&mol_from_smiles(target).unwrap(), &rule);
    assert!(!outcomes.is_empty());
    for outcome in &outcomes {
        let precursors: Vec<String> = outcome
            .iter()
            .map(|p| to_canonical(&clear_atom_maps(&p.mol)))
            .collect();
        let smirks = declared_forward_smirks("ester_cleavage", target, &precursors)
            .unwrap_or_else(|| panic!("must derive a forward smirks for {precursors:?}"));
        assert!(
            smirks.contains('/'),
            "expected the E double bond to survive into the smirks: {smirks}"
        );
        let (lhs, rhs) = smirks.split_once(">>").unwrap();
        let forward_smirks = format!("{rhs}>>{lhs}");
        let reactant_mols: Vec<Molecule> = rhs
            .split('.')
            .map(|s| mol_from_smiles(s).unwrap())
            .collect();
        let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
        let products = run_reactants(&forward_smirks, &reactant_refs)
            .expect("forward-reversed smirks must at least parse and run");
        let reproduced_exact = products.iter().any(|pset| {
            pset.iter()
                .any(|p| to_canonical(&clear_atom_maps(p)) == target_canon)
        });
        assert!(
            reproduced_exact,
            "forward replay must reproduce the exact E-configured target: {smirks}"
        );
    }
}

#[test]
fn declared_forward_smirks_returns_none_for_a_precursor_set_that_was_never_produced() {
    // A fabricated, chemically-unrelated precursor pair for this target
    // -- must not fabricate a "close enough" match.
    let target = "CC(=O)Oc1ccccc1C(=O)O";
    let bogus_precursors = vec!["C".to_string(), "O".to_string()];
    assert_eq!(
        declared_forward_smirks("ester_cleavage", target, &bogus_precursors),
        None
    );
}

#[test]
fn extracted_824_oxazolidinone_is_genuine_template_error() {
    // Finding #4 pilot (2026-08-23), Invalid+balanced step, target
    // O=C2NCC(O2)Cc1ccccc1 (5-benzyl-1,3-oxazolidin-2-one). SMIRKS'
    // reactant pattern is a plain acyclic carbamate: C5-O6-C3(=O4)-N2H-C1,
    // with no ring-membership or connectivity constraint tying [C:1] and
    // [C:5] together. When it matches this target, [C:1] and [C:5] are
    // mapped to the ring's C4/C5 atoms -- which the target *also* bonds
    // directly to each other (the ring's C4-C5 bond) outside the matched
    // substructure entirely. The RHS's two-fragment split
    // ([C:1]-N=C=O . [C:5]-OH) has no way to express "these two atoms
    // stay tethered" -- it silently drops the C4-C5 bond that made this
    // a ring in the first place, same ring-tether-blindness failure
    // class already confirmed for extracted_112 (genuine_template_error,
    // PR #180). Root cause of the resulting Invalid step: the retro
    // step claims methyl isocyanate + 2-phenylethanol as separate,
    // untethered precursors, but a real synthesis of this oxazolidinone
    // needs an amino-alcohol (e.g. phenylalaninol-like) reacting with an
    // *unsubstituted* one-carbon carbonyl-transfer reagent (phosgene,
    // CDI, HNCO) -- not a fully alkylated isocyanate paired with an
    // unrelated free alcohol.
    let target = "O=C2NCC(O2)Cc1ccccc1";
    let precursors = ["C(=NC)=O".to_string(), "OCCc1ccccc1".to_string()];
    let smirks = "[C:5]-[O:6]-[C:3](=[O:4])-[NH:2]-[C:1]>>[C:1]-[N:2]=[C:3]=[O:4].[C:5]-[OH:6]";
    let rule = rr("extracted_824", smirks);
    let target_mol = mol_from_smiles(target).unwrap();
    let target_canon = to_canonical(&target_mol);

    // apply_retro reproduces the exact wrong disconnection fresh, from
    // the real target -- confirms this isn't a harness-only artifact.
    let retro_outcomes = apply_retro(&target_mol, &rule);
    let retro_smiles: Vec<Vec<String>> = retro_outcomes
        .iter()
        .map(|outcome| outcome.iter().map(|p| to_canonical(&p.mol)).collect())
        .collect();
    let expected_precursors: Vec<String> = precursors
        .iter()
        .map(|s| to_canonical(&mol_from_smiles(s).unwrap()))
        .collect();
    assert!(
        retro_smiles.iter().any(|outcome| outcome
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            == expected_precursors.iter().collect()),
        "apply_retro must still reproduce this exact wrong disconnection: {retro_smiles:?}"
    );

    // Forward replay of the declared precursors: the only possible
    // product is the plain open-chain N-methyl carbamate ester -- never
    // the fused-ring target, which would require the alcohol and amine
    // to already be tethered in one molecule before ring closure.
    let reactant_mols: Vec<Molecule> = precursors
        .iter()
        .map(|s| mol_from_smiles(s).unwrap())
        .collect();
    let reactant_refs: Vec<&Molecule> = reactant_mols.iter().collect();
    let (lhs, rhs) = smirks.split_once(">>").unwrap();
    let fwd = format!("{rhs}>>{lhs}");
    let products: std::collections::BTreeSet<String> = run_reactants(&fwd, &reactant_refs)
        .unwrap()
        .into_iter()
        .flatten()
        .map(|m| to_canonical(&m))
        .collect();
    let expected_open_chain = to_canonical(&mol_from_smiles("O=C(OCCc1ccccc1)NC").unwrap());
    assert_eq!(
        products,
        std::collections::BTreeSet::from([expected_open_chain]),
        "expected exactly the single open-chain N-methyl carbamate ester: {products:?}"
    );
    assert!(
        !products.contains(&target_canon),
        "methyl isocyanate + 2-phenylethanol as two separate, untethered molecules must \
             never be able to forward-produce the fused-ring target -- if this starts passing, \
             the underlying chematic/apply_retro fragment-tether-tracking behavior changed and \
             this classification needs re-checking, not just the assertion updated: {products:?}"
    );
}
