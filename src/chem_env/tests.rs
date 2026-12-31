use super::*;
use super::{MAX_MOLECULE_ATOMS, mol_from_smiles};

#[test]
fn rejects_molecule_over_atom_budget() {
    let smiles = "C".repeat(MAX_MOLECULE_ATOMS + 1);
    let error = match mol_from_smiles(&smiles) {
        Ok(_) => panic!("oversized molecule unexpectedly parsed"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("resource_exhausted"));
    assert!(error.to_string().contains("atoms"));
}

/// Issue #86: a stock larger than the shared 64 MiB text cap is exactly
/// the case this loader has to serve, so the cap it is held to must be
/// the stock-specific one and nothing smaller.
#[test]
fn load_accepts_a_stock_larger_than_the_shared_text_file_cap() {
    const {
        assert!(crate::io_limits::MAX_STOCK_FILE_BYTES > crate::io_limits::MAX_TEXT_FILE_BYTES);
    }
    // Its own directory: `tempfile_dir()` is shared per process and other
    // tests remove it, which would race this one.
    let directory = std::env::temp_dir().join(format!(
        "renkin-chem-env-large-stock-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&directory).expect("create stock fixture directory");
    let path = directory.join("stock.smi");
    // One real entry, then padding comment lines past the old cap. Written
    // as comments so the test exercises the reader's bound, not chemistry.
    let mut content = String::from("CCO\n");
    let filler = format!("#{}\n", "x".repeat(1023));
    while content.len() as u64 <= crate::io_limits::MAX_TEXT_FILE_BYTES {
        content.push_str(&filler);
    }
    std::fs::write(&path, &content).expect("write oversized stock fixture");
    let result = ChemEnv::load(path.to_str().unwrap());
    let _ = std::fs::remove_dir_all(&directory);
    let env = result.expect("a stock past the shared text cap must still load");
    assert_eq!(env.bb_count(), 1);
}

#[test]
fn load_rejects_oversized_building_block_file() {
    let path =
        std::env::temp_dir().join(format!("renkin-chem-env-oversized-{}", std::process::id()));
    let file = std::fs::File::create(&path).expect("create sparse stock file");
    file.set_len(crate::io_limits::MAX_STOCK_FILE_BYTES + 1)
        .expect("grow sparse stock file");
    let result = ChemEnv::load(path.to_str().unwrap());
    let _ = std::fs::remove_file(&path);
    let error = match result {
        Ok(_) => panic!("oversized building-block input unexpectedly succeeded"),
        Err(error) => error,
    };
    assert!(
        format!("{error:#}").contains("exceeds"),
        "oversized building-block input must fail closed: {error:#}"
    );
}

#[cfg(unix)]
#[test]
fn load_rejects_symlinked_building_block_file() {
    let directory = tempfile_dir();
    let target = directory.join("stock.smi");
    let link = directory.join("stock-link.smi");
    std::fs::write(&target, "CCO\n").expect("write stock fixture");
    if let Err(error) = std::os::unix::fs::symlink(&target, &link) {
        let _ = std::fs::remove_dir_all(&directory);
        panic!("symlinks unavailable: {error}");
    }
    let result = ChemEnv::load(link.to_str().unwrap());
    let _ = std::fs::remove_dir_all(&directory);
    let error = match result {
        Ok(_) => panic!("symlinked building-block input unexpectedly succeeded"),
        Err(error) => error,
    };
    assert!(
        format!("{error:#}").contains("symlink"),
        "symlinked building-block input must fail closed: {error:#}"
    );
}

#[test]
fn rstock_extension_fails_closed_when_magic_is_corrupted() {
    let path = std::env::temp_dir().join(format!(
        "renkin-corrupt-compiled-stock-{}.rstock",
        std::process::id()
    ));
    std::fs::write(&path, "XENKIN-COMPILED-STOCK-V1\n{}\nCCO\n")
        .expect("write corrupt compiled stock fixture");
    let error = match ChemEnv::load(path.to_str().unwrap()) {
        Ok(_) => panic!("a .rstock file with corrupt magic fell back to plain SMILES"),
        Err(error) => error,
    };
    let _ = std::fs::remove_file(path);
    assert!(
        error
            .to_string()
            .contains("Failed to load compiled building blocks")
    );
}

#[cfg(unix)]
fn tempfile_dir() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("renkin-chem-env-symlink-{}", std::process::id()));
    std::fs::create_dir_all(&path).expect("create stock fixture directory");
    path
}

#[test]
fn small_molecule_terminal_is_search_only_and_never_stock() {
    let env = ChemEnv::in_memory(&["Oc1ccccc1C(=O)O"]);
    assert!(!env.is_search_terminal_smiles("CC(O)=O"));
    assert_eq!(env.small_molecule_terminal(), None);

    let env = env.with_small_molecule_terminal(4);
    assert_eq!(env.small_molecule_terminal(), Some(4));
    // Acetic acid has 4 heavy atoms: a size terminal, still not stock.
    assert!(env.is_search_terminal_smiles("CC(O)=O"));
    assert!(!env.is_building_block_smiles("CC(O)=O"));
    let acetic = mol_from_smiles("CC(=O)O").unwrap();
    assert!(env.is_search_terminal(&acetic));
    assert!(!env.is_building_block(&acetic));
    // Five heavy atoms exceed the threshold; explicit H is not counted.
    assert!(!env.is_search_terminal_smiles("CCC(O)=O"));
    assert_eq!(
        heavy_atom_count(&mol_from_smiles("[H]OC([H])=O").unwrap()),
        3
    );
    assert!(!env.is_small_molecule_terminal_smiles("not((smiles"));
}

fn env_aspirin_bbs() -> ChemEnv {
    ChemEnv::in_memory(&["CC(=O)O", "Oc1ccccc1C(=O)O", "c1ccccc1C(=O)O", "C", "O"])
}

#[test]
fn content_sha256_is_order_independent_and_detects_content_change() {
    let a = ChemEnv::in_memory(&["CCO", "CC(=O)O", "C"]);
    let b = ChemEnv::in_memory(&["C", "CC(=O)O", "CCO"]);
    assert_eq!(
        a.content_sha256(),
        b.content_sha256(),
        "hashing must not depend on input order"
    );

    let c = ChemEnv::in_memory(&["CCO", "CC(=O)O"]);
    assert_ne!(
        a.content_sha256(),
        c.content_sha256(),
        "a different BB set must hash differently even under the same caller-supplied label"
    );
}

#[test]
fn bond_pairs_from_smirks_resets_at_component_boundary() {
    // Two disconnected LHS fragments (`.`-separated) must not produce
    // a spurious bonded pair between the last atom of one fragment
    // and the first atom of the next -- see the `.` handling in
    // `bond_pairs_from_smirks`. Before that fix, `prev` carried across
    // the `.` unchanged, so this SMIRKS would have wrongly recorded a
    // Cl-N pair spanning the two disconnected fragments.
    let pairs = bond_pairs_from_smirks("[C:1][Cl:2].[N:3][O:4]>>[C:1][N:3]");
    assert!(pairs.contains(&(6, 17)), "C-Cl pair missing: {pairs:?}");
    assert!(pairs.contains(&(7, 8)), "N-O pair missing: {pairs:?}");
    assert!(
        !pairs.contains(&(7, 17)),
        "spurious Cl-N pair across '.' boundary: {pairs:?}"
    );
}

#[test]
fn element_count_prefilter_counts_only_unambiguous_target_atoms() {
    let counts = required_element_counts_from_smirks(
        "[C:1](=[O:2])[NH:3][c:4]1[cH:5][n:6]ccc1>>[C:1](=[O:2])O.[NH2:3]",
    );
    assert_eq!(counts, vec![(6, 3), (7, 2), (8, 1)]);
}

#[test]
fn element_count_prefilter_fails_open_for_ambiguous_atoms() {
    let counts =
        required_element_counts_from_smirks("[C,N:1][!#6:2][$([O,N]):3][*:4][#17:5][H:6]>>[C:1]");
    assert_eq!(counts, vec![(17, 1)]);
}

#[test]
fn atom_class_prefilter_separates_aromatic_and_aliphatic_atoms() {
    let (aromatic, aliphatic) =
        required_atom_class_counts_from_smirks("[cH:1][n:2][C:3][NH:4][#6:5][C,N:6]>>[cH:1][n:2]");
    assert_eq!(aromatic, vec![(6, 1), (7, 1)]);
    assert_eq!(aliphatic, vec![(6, 1), (7, 1)]);
}

#[test]
fn bond_count_prefilter_tracks_chain_branch_and_components() {
    let counts = required_bond_counts_from_smirks("[C:1]([O:2])[N:3][C:4].[Cl:5]>>[C:1][Cl:5]");
    assert_eq!(
        counts,
        vec![(bond_count_key(6, 7), 2), (bond_count_key(6, 8), 1),]
    );
}

#[test]
fn bond_count_prefilter_does_not_bridge_ambiguous_or_bare_atoms() {
    let counts = required_bond_counts_from_smirks("[C:1][C,N:2][O:3].[C:4]c[N:5]>>[C:1][O:3]");
    assert!(
        counts.is_empty(),
        "ambiguous bonds must fail open: {counts:?}"
    );
}

#[test]
fn typed_bond_prefilter_tracks_only_explicit_unambiguous_orders() {
    let counts =
        required_typed_bond_counts_from_smirks("[C:1](=[O:2])-[N:3]#[C:4].[c:5]:[n:6]>>[C:1]");
    assert_eq!(
        counts,
        vec![
            (typed_bond_count_key(6, 7, BondOrder::Single).unwrap(), 1),
            (typed_bond_count_key(6, 7, BondOrder::Triple).unwrap(), 1),
            (typed_bond_count_key(6, 7, BondOrder::Aromatic).unwrap(), 1),
            (typed_bond_count_key(6, 8, BondOrder::Double).unwrap(), 1),
        ]
    );
}

#[test]
fn typed_bond_prefilter_fails_open_for_implicit_and_query_bonds() {
    let counts =
        required_typed_bond_counts_from_smirks("[C:1][O:2].[C:3]-,=[N:4].[C:5]~[S:6]>>[C:1]");
    assert!(
        counts.is_empty(),
        "ambiguous orders must fail open: {counts:?}"
    );
}

#[test]
fn topology_size_prefilter_counts_bracket_and_bare_query_graphs() {
    assert_eq!(
        required_topology_size_from_smirks("[C:1]([O:2])[N:3].[Cl:4]>>[C:1]"),
        (4, 2)
    );
    assert_eq!(required_topology_size_from_smirks("CC(=O)O>>CCO"), (4, 3));
}

#[test]
fn topology_size_prefilter_omits_ring_closure_bond() {
    assert_eq!(
        required_topology_size_from_smirks("[C:1]1[C:2][C:3]1>>[C:1][C:2][C:3]"),
        (3, 2)
    );
}

#[test]
fn prepared_rule_element_count_prefilter_rejects_only_missing_counts() {
    let smirks = "[C:1][C:2][O:3]>>[C:1].[C:2][O:3]";
    let rule = RetroRule {
        name: "counted".to_string(),
        template_id: template_id_for_smirks(smirks),
        smirks: smirks.to_string(),
        required_elements: required_elements_from_smirks(smirks),
        ..RetroRule::default()
    };
    let prepared = PreparedRuleSet::new(std::slice::from_ref(&rule));
    let prepared = prepared.get(&rule).expect("prepared rule");
    let ethanol_inventory =
        crate::search::element_inventory_from_molecule(&mol_from_smiles("CCO").expect("ethanol"));
    let methanol_inventory =
        crate::search::element_inventory_from_molecule(&mol_from_smiles("CO").expect("methanol"));
    assert!(prepared.matches_inventory(&ethanol_inventory));
    assert!(!prepared.matches_inventory(&methanol_inventory));

    let smirks = "[C:1][O:2][C:3]>>[C:1][O:2].[C:3]";
    let rule = RetroRule {
        name: "bond-counted".to_string(),
        template_id: template_id_for_smirks(smirks),
        smirks: smirks.to_string(),
        required_elements: required_elements_from_smirks(smirks),
        ..RetroRule::default()
    };
    let prepared = PreparedRuleSet::new(std::slice::from_ref(&rule));
    let prepared = prepared.get(&rule).expect("prepared bond rule");
    let dimethyl_ether_inventory = crate::search::element_inventory_from_molecule(
        &mol_from_smiles("COC").expect("dimethyl ether"),
    );
    assert!(prepared.matches_inventory(&dimethyl_ether_inventory));
    assert!(!prepared.matches_inventory(&ethanol_inventory));

    let carbonyl_smirks = "[C:1]=[O:2]>>[C:1].[O:2]";
    let carbonyl_rule = RetroRule {
        name: "typed-bond-counted".to_string(),
        template_id: template_id_for_smirks(carbonyl_smirks),
        smirks: carbonyl_smirks.to_string(),
        required_elements: required_elements_from_smirks(carbonyl_smirks),
        ..RetroRule::default()
    };
    let carbonyl_prepared = PreparedRuleSet::new(std::slice::from_ref(&carbonyl_rule));
    let carbonyl_prepared = carbonyl_prepared
        .get(&carbonyl_rule)
        .expect("prepared carbonyl rule");
    assert!(!carbonyl_prepared.matches_inventory(&ethanol_inventory));
    let acetaldehyde_inventory = crate::search::element_inventory_from_molecule(
        &mol_from_smiles("CC=O").expect("acetaldehyde"),
    );
    assert!(carbonyl_prepared.matches_inventory(&acetaldehyde_inventory));
}

#[test]
fn prepared_rule_atom_class_prefilter_rejects_wrong_aromaticity() {
    let smirks = "[c:1][n:2]>>[c:1].[n:2]";
    let rule = RetroRule {
        name: "aromatic-class".to_string(),
        template_id: template_id_for_smirks(smirks),
        smirks: smirks.to_string(),
        required_elements: required_elements_from_smirks(smirks),
        ..RetroRule::default()
    };
    let prepared = PreparedRuleSet::new(std::slice::from_ref(&rule));
    let prepared = prepared.get(&rule).expect("prepared aromatic rule");
    let pyridine = crate::search::element_inventory_from_molecule(
        &mol_from_smiles("c1ccncc1").expect("pyridine"),
    );
    let piperidine = crate::search::element_inventory_from_molecule(
        &mol_from_smiles("C1CCNCC1").expect("piperidine"),
    );
    assert!(prepared.matches_inventory(&pyridine));
    assert!(!prepared.matches_inventory(&piperidine));
}

#[test]
fn bond_index_filters_templates_missing_required_target_elements() {
    let matching = "[C:1][Cl:2]>>[C:1].[Cl:2]";
    let missing_oxygen = "[C:1][Cl:2][O:3]>>[C:1].[Cl:2][O:3]";
    let rules = vec![
        RetroRule {
            smirks: matching.to_string(),
            required_elements: required_elements_from_smirks(matching),
            ..RetroRule::default()
        },
        RetroRule {
            smirks: missing_oxygen.to_string(),
            required_elements: required_elements_from_smirks(missing_oxygen),
            ..RetroRule::default()
        },
    ];
    let index = TemplateBondIndex::build(&rules);
    let target = parse("CCCl").unwrap();

    let retrieval = index.retrieve_with_diagnostics(&target, 0, &rules);
    assert_eq!(retrieval.candidates_before_element_filter, 2);
    assert_eq!(retrieval.candidates_after_element_filter, 1);
    assert_eq!(retrieval.indices, vec![0]);
    assert_eq!(index.retrieve(&target, 0, &rules), vec![0]);
}

#[test]
fn bond_index_top_k_counts_only_eligible_fixed_rules() {
    let graph_rule = RetroRule {
        name: "graph".to_string(),
        required_elements: 1u64 << 8,
        ..RetroRule::default()
    };
    let bond_rule = RetroRule {
        smirks: "[C:1][Cl:2]>>[C:1].[Cl:2]".to_string(),
        required_elements: required_elements_from_smirks("[C:1][Cl:2]>>[C:1].[Cl:2]"),
        weight: 2.0,
        ..RetroRule::default()
    };
    let rules = vec![graph_rule, bond_rule];
    let index = TemplateBondIndex::build(&rules);
    let target = parse("CCCl").unwrap();

    assert_eq!(index.retrieve(&target, 1, &rules), vec![1]);
}

#[test]
fn parse_aspirin_roundtrip() {
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O").unwrap();
    assert_eq!(mol.atom_count(), 13);
}

// ── Spectator N/P-oxide charge repair (Issue #106 / L4703) ──────────
//
// Root cause: `hash_atom_candidate_symbols` only offers "N"/"n" for
// atomic number 7 -- expanding a spectator `[#7:m]` always produces a
// literal, always-neutral output atom, even when the real matched
// substrate atom is charged (e.g. pyridine N-oxide's `[n+]`).
// `run_reactants` builds the output atom from that literal spelling,
// not from the real atom it stood in for, and its output atoms never
// carry `atom_map` (confirmed via a direct dump), so there is no way
// to recover the real charge from `run_reactants`'s public API. The
// repair instead restores the one narrow, ring-size-independent
// invariant that was broken: an aromatic N/P bonded (non-aromatically)
// to a negatively-charged exocyclic O/S must itself be positive.

#[test]
fn repair_spectator_oxide_charge_fixes_broken_n_oxide_fragment() {
    // The exact defective precursor fragment `run_reactants` produced
    // for uspto50k_test#L4703 before this fix: a pyridine-N-oxide ring
    // written with a neutral `n` despite still carrying its `[O-]`
    // substituent -- unkekulizable, rejected by RDKit
    // (`compare_route_graph.py`'s validator) as `unparseable_smiles_in_route`.
    let mut mol = mol_from_smiles("n1(cc(C(=O)OC)ccc1)[O-]").unwrap();
    repair_spectator_oxide_charge(&mut mol);
    let fixed = canonical_smiles(&mol);
    assert!(
        mol_from_smiles(&fixed).is_ok(),
        "repaired fragment must itself round-trip through chematic's own parser: {fixed}"
    );
    let n_charge = mol
        .atoms()
        .find(|(_, a)| a.element.atomic_number() == 7)
        .map(|(_, a)| a.charge);
    assert_eq!(n_charge, Some(1), "ring N must now carry +1: {fixed}");
}

#[test]
fn repair_spectator_oxide_charge_is_idempotent_on_already_correct_n_oxide() {
    let mut mol = mol_from_smiles("COC(=O)c1ccc[n+]([O-])c1-c1ccc(F)cc1").unwrap();
    let before = canonical_smiles(&mol);
    repair_spectator_oxide_charge(&mut mol);
    assert_eq!(
        canonical_smiles(&mol),
        before,
        "an already-correctly-charged N-oxide must be left unchanged"
    );
}

#[test]
fn repair_spectator_oxide_charge_ignores_n_methylpyrrole() {
    // N-alkyl substitution on a genuine lone-pair-donor ring nitrogen
    // (5-membered azole) must NOT be touched -- its exocyclic
    // substituent is carbon, not a negatively-charged O/S, so the
    // repair's neighbor check never fires.
    let mut mol = mol_from_smiles("Cn1cccc1").unwrap();
    let before = canonical_smiles(&mol);
    repair_spectator_oxide_charge(&mut mol);
    assert_eq!(
        canonical_smiles(&mol),
        before,
        "N-methylpyrrole must stay neutral"
    );
}

#[test]
fn repair_spectator_oxide_charge_ignores_n_methylindole() {
    let mut mol = mol_from_smiles("Cn1ccc2ccccc21").unwrap();
    let before = canonical_smiles(&mol);
    repair_spectator_oxide_charge(&mut mol);
    assert_eq!(
        canonical_smiles(&mol),
        before,
        "N-methylindole must stay neutral"
    );
}

#[test]
fn repair_spectator_oxide_charge_ignores_n_arylpyrrole() {
    let mut mol = mol_from_smiles("c1ccccc1n1cccc1").unwrap();
    let before = canonical_smiles(&mol);
    repair_spectator_oxide_charge(&mut mol);
    assert_eq!(
        canonical_smiles(&mol),
        before,
        "N-phenylpyrrole must stay neutral"
    );
}

#[test]
fn apply_retro_l4703_biaryl_stille_disconnection_produces_parseable_n_oxide_precursor() {
    // End-to-end regression for uspto50k_test#L4703: the exact SMIRKS
    // (templates_2000.smi entry `extracted_1312`) applied to the exact
    // target must now produce a precursor set whose N-oxide fragment
    // round-trips, instead of the pre-fix `n1(...)[O-]` defect.
    let smirks = "[#7:5]:[c:4](-[c:1](:[c:2]):[c:3]):[c:6]>>Br-[c:1](:[c:2]):[c:3].C-C-C-[CH2]-[Sn](-[CH2]-C-C-C)(-[CH2]-C-C-C)-[c:4](:[#7:5]):[c:6]";
    let rule = rr("extracted_1312", smirks);
    let mol = mol_from_smiles("COC(=O)c1ccc[n+]([O-])c1-c1ccc(F)cc1").unwrap();
    let outcomes = apply_retro(&mol, &rule);
    assert!(
        !outcomes.is_empty(),
        "the Stille disconnection must still be found"
    );
    let n_oxide_precursor = outcomes
        .iter()
        .flatten()
        .find(|p| p.smiles.contains("[n+]") || p.smiles.contains("[Sn]"))
        .unwrap_or_else(|| {
            panic!(
                "no N-oxide/Sn precursor among outcomes: {outcomes:?}",
                outcomes = outcomes
                    .iter()
                    .flatten()
                    .map(|p| &p.smiles)
                    .collect::<Vec<_>>()
            )
        });
    assert!(
        mol_from_smiles(&n_oxide_precursor.smiles).is_ok(),
        "precursor must round-trip: {}",
        n_oxide_precursor.smiles
    );
}

// ── Hash-atom ([#N]) wildcard: application-time compatibility ──────

#[test]
fn hash_atom_not_applicable_for_plain_smirks() {
    let smirks = "[N:1][CH2:2][c:3]>>[N:1].[Br][CH2:2][c:3]";
    assert!(matches!(
        expand_hash_atom_variants(smirks),
        HashAtomExpansion::NotApplicable
    ));
    assert_eq!(
        concrete_application_status(smirks),
        ConcreteApplicationStatus::Direct
    );
}

#[test]
fn hash_atom_expands_bare_nitrogen_wildcard_into_validated_variants() {
    // Real extracted template (2-anilinopyrimidine-class retro):
    // "any nitrogen" on both ring positions, aromaticity unspecified.
    let smirks = "[#7:2]:[c:1](-[NH:4]-[c:5]):[#7:3]>>Cl-[c:1](:[#7:2]):[#7:3].[NH2:4]-[c:5]";
    match expand_hash_atom_variants(smirks) {
        HashAtomExpansion::Expanded { variants } => {
            assert!(!variants.is_empty());
            for v in &variants {
                assert!(
                    chematic::rxn::parse_reaction(v).is_ok(),
                    "every returned variant must independently re-parse: {v}"
                );
                assert!(
                    !v.contains('#'),
                    "no variant may still contain a hash atom: {v}"
                );
            }
            // The all-aromatic reading must be among the survivors --
            // this is the chemically-correct one for a pyrimidine ring.
            assert!(
                variants
                    .iter()
                    .any(|v| v.contains("[n:2]") && v.contains("[n:3]")),
                "expected an all-aromatic variant among {variants:?}"
            );
        }
        other => panic!("expected Expanded, got {other:?}"),
    }
}

#[test]
fn hash_atom_allows_independent_aromaticity_choice_per_side() {
    // Same atom-map (2) appears on both LHS and RHS. Aromatization /
    // dearomatization is a real reaction class, so the two sides must
    // be allowed to pick *different* readings -- not forced to agree.
    let smirks = "[#7:2]:[c:1]:[c:3]>>Cl-[c:1](=[#7:2])-[c:3]";
    let HashAtomExpansion::Expanded { variants } = expand_hash_atom_variants(smirks) else {
        panic!("expected an Expanded outcome");
    };
    let has_mixed_reading = variants.iter().any(|v| {
        let lhs = v.split(">>").next().unwrap();
        let rhs = v.split(">>").nth(1).unwrap();
        lhs.contains("[n:2]") != rhs.contains("[n:2]")
    });
    assert!(
        has_mixed_reading,
        "expected at least one variant where the two sides disagree on aromaticity \
             for atom-map 2, among {variants:?}"
    );
}

#[test]
fn hash_atom_same_side_same_atom_map_must_agree_with_itself() {
    // Atom-map 2 appears twice, both on the LHS -- same query atom
    // instance, so both occurrences must resolve to the same reading
    // within any one variant (this is a within-side constraint, not
    // the now-relaxed cross-side one).
    let smirks = "[#7:2]-[C:1]-[#7:2]>>[N:1]";
    let HashAtomExpansion::Expanded { variants } = expand_hash_atom_variants(smirks) else {
        panic!("expected an Expanded outcome");
    };
    for v in &variants {
        let lhs = v.split(">>").next().unwrap();
        let upper_count = lhs.matches("[N:2]").count();
        let lower_count = lhs.matches("[n:2]").count();
        assert!(
            upper_count == 0 || lower_count == 0,
            "both LHS occurrences of atom-map 2 must share one reading within a variant: {v}"
        );
    }
}

#[test]
fn hash_atom_bails_on_inconsistent_element_for_same_atom_map() {
    // Synthetic: atom-map 2 is #7 (N) on one side, #8 (O) on the other --
    // internally inconsistent, must not guess a choice.
    let smirks = "[#7:2]-[C:1]>>[#8:2]-[C:1]";
    assert_eq!(
        concrete_application_status(smirks),
        ConcreteApplicationStatus::Unsupported {
            reason: HashAtomUnsupportedReason::InconsistentElement
        }
    );
}

#[test]
fn hash_atom_bails_on_combined_primitive() {
    // `#7` combined with another primitive in the same bracket --
    // outside what this expansion attempts to rewrite safely.
    let smirks = "[#7;+0:2]-[C:1]>>[N:2]-[C:1]";
    assert_eq!(
        concrete_application_status(smirks),
        ConcreteApplicationStatus::Unsupported {
            reason: HashAtomUnsupportedReason::UnhandledSyntax
        }
    );
}

#[test]
fn hash_atom_expansion_fails_closed_when_combinatorial_space_exceeds_cap() {
    // 10 distinct unmapped hash atoms (5 per side, no atom-map to
    // share a choice across) -> 2^10 = 1024 combinations, over the
    // 64-variant cap. Must be reported fully unsupported -- never a
    // silently truncated partial subset.
    let smirks = "[#7]-[#8]-[#16]-[#7]-[#8]>>[#7]-[#8]-[#16]-[#7]-[#8]";
    assert_eq!(
        concrete_application_status(smirks),
        ConcreteApplicationStatus::Unsupported {
            reason: HashAtomUnsupportedReason::VariantLimitExceeded {
                total_combinations: 1024
            }
        }
    );
    assert!(application_smirks_variants(smirks).is_empty());
}

#[test]
fn triple_bond_hash_character_is_not_mistaken_for_a_hash_atom() {
    // `#` is also the ordinary SMILES/SMARTS triple-bond symbol
    // (unrelated to the `[#N]` atomic-number primitive). A real
    // checked-in template using it: nitrile hydrolysis retro
    // (`extracted_166` in `data/templates_extracted.smi`).
    let smirks = "[C:2]-[C:1]#[N:3]>>O=[C:1](-[C:2])-[NH2:3]";
    assert_eq!(
        concrete_application_status(smirks),
        ConcreteApplicationStatus::Direct,
        "a triple bond outside any bracket must never be treated as a [#N] atom"
    );
    // The real bug this guards: a caller-side `smirks.contains('#')`
    // pre-check alone would misroute this into the hash-atom path;
    // `application_smirks_variants` must still be a safe pass-through
    // even if a caller's pre-check is that naive.
    assert_eq!(
        application_smirks_variants(smirks).as_slice(),
        &[smirks.to_string()]
    );
}

#[test]
fn load_rules_from_file_keeps_one_logical_rule_per_line_hash_atom_smirks_unchanged() {
    // Root invariant this redesign restores: the loader must not know
    // or care about hash-atom expansion at all -- exactly one
    // RetroRule per raw line, `smirks` byte-identical to the file,
    // `#` and all. Downstream consumers (ONNX template scorer,
    // candidate-pool export) depend on this count and this identity.
    let dir = std::env::temp_dir();
    let path = dir.join(format!(
        "renkin_hash_atom_loader_test_{}.smi",
        std::process::id()
    ));
    let plain = "[N:1][CH2:2][c:3]>>[N:1].[Br][CH2:2][c:3]";
    let hash_atom = "[#7:2]:[c:1](-[NH:4]-[c:5]):[#7:3]>>Cl-[c:1](:[#7:2]):[#7:3].[NH2:4]-[c:5]";
    std::fs::write(&path, format!("{plain}\t10\n{hash_atom}\t167\n")).unwrap();

    let rules = load_rules_from_file(path.to_str().unwrap());
    std::fs::remove_file(&path).ok();

    assert_eq!(rules.len(), 2, "exactly one RetroRule per raw line");
    assert_eq!(rules[0].smirks, plain);
    assert_eq!(rules[0].name, "extracted_0");
    assert_eq!(
        rules[1].smirks, hash_atom,
        "hash-atom SMIRKS must be stored unchanged"
    );
    assert_eq!(rules[1].name, "extracted_1");
    assert_eq!(rules[1].template_id, template_id_for_smirks(hash_atom));

    // The candidate-pool exporter's indexer relies on this: same
    // template_id must always imply the same name/smirks/weight,
    // trivially true here since there is exactly one rule per
    // template_id.
    let mut by_id = std::collections::HashMap::new();
    for r in &rules {
        assert!(
            by_id
                .insert(r.template_id.clone(), (&r.name, &r.smirks))
                .is_none(),
            "template_id must be unique across the loaded rule set"
        );
    }
}

#[test]
fn validate_template_file_accepts_checked_in_corpus() {
    validate_template_file("data/templates_extracted_500.smi")
        .expect("checked-in template corpus must satisfy the loader limits");
}

#[test]
fn validate_template_file_rejects_oversized_line() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!(
        "renkin-template-limit-{}-{}.smi",
        std::process::id(),
        MAX_TEMPLATE_LINE_BYTES
    ));
    std::fs::write(
        &path,
        format!("{}\n", "C".repeat(MAX_TEMPLATE_LINE_BYTES + 1)),
    )
    .unwrap();
    let result = validate_template_file(path.to_str().unwrap());
    let _ = std::fs::remove_file(&path);
    let error = result.expect_err("oversized template line must be rejected");
    assert!(error.to_string().contains("resource_exhausted"));
}

#[test]
fn template_frequency_preflight_rejects_non_finite_negative_and_extra_columns() {
    let dir = std::env::temp_dir();
    let smirks = "[C:1]>>[C:1]";
    for (suffix, line, expected) in [
        ("nan", format!("{smirks}\tNaN\n"), "finite non-negative"),
        (
            "infinite",
            format!("{smirks}\tinf\n"),
            "finite non-negative",
        ),
        ("negative", format!("{smirks}\t-1\n"), "finite non-negative"),
        (
            "extra_column",
            format!("{smirks}\t1\tunexpected\n"),
            "more than two",
        ),
        (
            "empty_extra_column",
            format!("{smirks}\t1\t\n"),
            "more than two",
        ),
        (
            "not_number",
            format!("{smirks}\tnot-a-number\n"),
            "not a number",
        ),
    ] {
        let path = write_templates_file(
            &dir,
            &format!(
                "renkin-template-frequency-{suffix}-{}.smi",
                std::process::id()
            ),
            &line,
        );
        let error = validate_template_file(&path)
            .expect_err("invalid template frequency metadata must fail before search");
        assert!(
            format!("{error:#}").contains(expected),
            "unexpected error for {suffix}: {error:#}"
        );
        assert!(
            load_rules_from_file(&path).is_empty(),
            "lenient loader must never synthesize a rule with invalid frequency metadata"
        );
        std::fs::remove_file(path).ok();
    }
}

#[test]
fn apply_retro_succeeds_end_to_end_on_hash_atom_template_without_changing_rule_identity() {
    // Regression test for the real bug (Issue #88): applying the
    // *unmodified* `[#7:2]`-bearing RetroRule -- exactly what
    // `load_rules_from_file` now produces, byte-for-byte -- must
    // transparently succeed via the internal variant path, without
    // the caller ever seeing a different template_id/name/smirks.
    let hash_atom_retro =
        "[#7:2]:[c:1](-[NH:4]-[c:5]):[#7:3]>>Cl-[c:1](:[#7:2]):[#7:3].[NH2:4]-[c:5]";
    let rule = RetroRule {
        name: "extracted_21".to_string(),
        template_id: template_id_for_smirks(hash_atom_retro),
        smirks: hash_atom_retro.to_string(),
        weight: 1.0,
        required_elements: required_elements_from_smirks(hash_atom_retro),
    };

    // Atom-maps 2 and 3 each appear on both sides of `>>`, bonded to
    // map 1 by the same aromatic (`:`) bond on both sides -- both are
    // genuine spectators (Issue #90's `MappedAtomRole::Spectator`), not
    // reaction centers, so each now gets ONE combined LHS/RHS group
    // instead of two independent ones (2 groups x 2 readings = 4
    // combinations, not the pre-#90 16 -- the previous 16 included
    // spurious cross-side N/n combinations for these same spectator
    // maps that this template's own test simply never happened to
    // exercise as invalid output).
    assert_eq!(
        concrete_application_status(&rule.smirks),
        ConcreteApplicationStatus::HashAtomVariants { variant_count: 4 }
    );

    let target = mol_from_smiles("c1ccc(Nc2ncccn2)cc1").unwrap(); // 2-anilinopyrimidine
    let outcomes = apply_retro(&target, &rule);
    let prepared_rules = PreparedRuleSet::new(std::slice::from_ref(&rule));
    let prepared_outcomes = apply_retro_prepared(&target, &rule, prepared_rules.get(&rule));
    let signatures = |sets: &[Vec<PrecursorMol>]| {
        sets.iter()
            .map(|set| set.iter().map(|p| p.smiles.clone()).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        signatures(&prepared_outcomes),
        signatures(&outcomes),
        "compile-once hash-atom application must preserve outcome order and contents"
    );
    assert!(
        !outcomes.is_empty(),
        "apply_retro must succeed on the unmodified rule via the internal variant path"
    );
    let mut found_expected = false;
    for outcome in &outcomes {
        let smiles: Vec<&str> = outcome.iter().map(|p| p.smiles.as_str()).collect();
        let has_chloropyrimidine = smiles
            .iter()
            .any(|s| s.contains("Cl") && (s.contains('n') || s.contains('N')));
        let has_aniline = smiles.iter().any(|s| {
            mol_from_smiles(s)
                .map(|m| m.atom_count() == 7) // aniline: C6H5NH2 -- 6 C + 1 N heavy atoms
                .unwrap_or(false)
        });
        if has_chloropyrimidine && has_aniline {
            found_expected = true;
        }
    }
    assert!(
        found_expected,
        "expected 2-chloropyrimidine + aniline among outcomes: {:?}",
        outcomes
            .iter()
            .map(|o| o.iter().map(|p| &p.smiles).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );

    // `rule` itself must be untouched by applying it.
    assert_eq!(rule.smirks, hash_atom_retro);
    assert_eq!(rule.name, "extracted_21");
}

#[test]
#[ignore = "explicit checked-in corpus equivalence gate"]
fn prepared_rules_match_legacy_for_500_templates_and_10_targets() {
    let rules = load_rules_from_file("data/templates_extracted_500.smi");
    let prepare_started = std::time::Instant::now();
    let prepared = PreparedRuleSet::new(&rules);
    let prepare_elapsed = prepare_started.elapsed();
    let targets = std::fs::read_to_string("data/uspto50k_test.smi").unwrap();
    let molecules: Vec<Molecule> = targets
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter_map(|smiles| mol_from_smiles(smiles).ok())
        .take(10)
        .collect();
    assert_eq!(molecules.len(), 10);
    let mut legacy_elapsed = std::time::Duration::ZERO;
    let mut ring_perception_elapsed = std::time::Duration::ZERO;
    let mut prepared_elapsed = std::time::Duration::ZERO;

    for (target_index, mol) in molecules.iter().enumerate() {
        let started = std::time::Instant::now();
        let rings = chematic::perception::find_sssr(mol);
        ring_perception_elapsed += started.elapsed();
        for rule in &rules {
            let started = std::time::Instant::now();
            let legacy = apply_retro(mol, rule);
            legacy_elapsed += started.elapsed();
            let started = std::time::Instant::now();
            let compiled = apply_retro_prepared_with_rings(mol, rule, prepared.get(rule), &rings);
            prepared_elapsed += started.elapsed();
            let smiles = |sets: &[Vec<PrecursorMol>]| {
                sets.iter()
                    .map(|set| set.iter().map(|p| p.smiles.clone()).collect::<Vec<_>>())
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                smiles(&compiled),
                smiles(&legacy),
                "target {target_index}, template {} diverged",
                rule.template_id
            );
        }
    }
    eprintln!(
        "prepared-rule gate: prepare={:.6}s legacy_apply={:.6}s shared_rings={:.6}s prepared_apply={:.6}s",
        prepare_elapsed.as_secs_f64(),
        legacy_elapsed.as_secs_f64(),
        ring_perception_elapsed.as_secs_f64(),
        prepared_elapsed.as_secs_f64()
    );
}

#[test]
fn apply_retro_dedupes_identical_outcomes_across_hash_atom_variants() {
    // If two variants happen to produce the exact same precursor set
    // for a given molecule, apply_retro must report it once, not
    // once per matching variant.
    let smirks = "[#7:1]-[CH3:2]>>[#7:1]-[H].[CH3:2]-Cl";
    let target = mol_from_smiles("CNC").unwrap(); // dimethylamine, matches both N-CH3 bonds
    let rule = RetroRule {
        name: "extracted_test".to_string(),
        template_id: template_id_for_smirks(smirks),
        smirks: smirks.to_string(),
        weight: 1.0,
        required_elements: 0,
    };
    let outcomes = apply_retro(&target, &rule);
    let mut signatures: Vec<Vec<String>> = outcomes
        .iter()
        .map(|o| {
            let mut s: Vec<String> = o.iter().map(|p| p.smiles.clone()).collect();
            s.sort_unstable();
            s
        })
        .collect();
    signatures.sort();
    let mut deduped = signatures.clone();
    deduped.dedup();
    assert_eq!(
        signatures, deduped,
        "apply_retro must not report the same precursor set twice: {signatures:?}"
    );
}

#[test]
fn apply_retro_rejects_spectator_atom_aromaticity_flip_with_unrelated_ring() {
    // Issue #90 minimal reproducer. `extracted_45` (real corpus
    // template, data/templates_extracted_500.smi line 50): atom-map 2
    // is a pure spectator, same position on both sides of `>>`. Before
    // the fix, `expand_hash_atom_variants` gave each side an
    // independent aromaticity choice for it, so a variant like
    // `[N:2]-[CH2:1]-[C:3]>>O=[C:1](-[n:2])-[C:3]` would match a real,
    // non-aromatic nitrogen on the LHS (correct) and spell that same
    // atom as aromatic `n` on the RHS (wrong) -- confirmed to produce
    // acyclic aromatic-`n` outcomes (`c1c(cccc1)CCC(=O)nCC` and
    // `c1c(CCCnC(=O)C)cccc1`) when run directly, against real master
    // pre-fix. The pre-existing whole-fragment `has_aromatic &&
    // !has_ring` guard in `split_fragments` didn't catch it because the
    // *fragment* (not the corrupted atom) does contain a real ring --
    // the phenyl below -- which is exactly why this needed an
    // atom-level fix, not a better text heuristic.
    let smirks = "[#7:2]-[CH2:1]-[C:3]>>O=[C:1](-[#7:2])-[C:3]";
    let rule = RetroRule {
        name: "extracted_45".to_string(),
        template_id: template_id_for_smirks(smirks),
        smirks: smirks.to_string(),
        weight: 1.0,
        required_elements: required_elements_from_smirks(smirks),
    };
    let target = mol_from_smiles("c1ccccc1CCCNCC").unwrap();
    let outcomes = apply_retro(&target, &rule);
    assert!(
        !outcomes.is_empty(),
        "the real (non-spectator-corrupted) N->N reading must still succeed"
    );
    for outcome in &outcomes {
        for p in outcome {
            assert_eq!(
                aromaticity_integrity_violation(&p.mol),
                None,
                "outcome {:?} must not contain an aromaticity-integrity violation",
                p.smiles
            );
        }
    }
}

#[test]
fn apply_retro_rejects_spectator_atom_aromaticity_flip_on_real_ring() {
    // Same root cause as above, but the spectator nitrogen this time
    // sits on a *real* ring (a Boc-piperazine), not acyclically. Before
    // the fix this was confirmed to still be flagged internally as
    // `aromatic=true` with zero incident `BondOrder::Aromatic` bonds
    // (i.e. it fails the same atom-level check), even though at least
    // one external SMILES sanitizer (a downstream tool re-parsing the
    // canonical SMILES text) silently repairs `n`->`N` for this
    // specific ring shape instead of rejecting it outright -- unlike
    // the acyclic case above, which such a re-parse rejects outright.
    // A check that only looked at "does this re-parse" would miss this
    // case; this test locks in that it's caught at generation time
    // regardless of whether a downstream parser would happen to notice.
    let smirks = "[#7:2]-[CH2:1]-[C:3]>>O=[C:1](-[#7:2])-[C:3]";
    let rule = RetroRule {
        name: "extracted_45".to_string(),
        template_id: template_id_for_smirks(smirks),
        smirks: smirks.to_string(),
        weight: 1.0,
        required_elements: required_elements_from_smirks(smirks),
    };
    let target = mol_from_smiles("O=C(OC)C1CN(CCN1)C(=O)OC(C)(C)C").unwrap();
    let outcomes = apply_retro(&target, &rule);
    for outcome in &outcomes {
        for p in outcome {
            assert_eq!(
                aromaticity_integrity_violation(&p.mol),
                None,
                "outcome {:?} must not contain an aromaticity-integrity violation",
                p.smiles
            );
        }
    }
}

#[test]
fn aromaticity_integrity_accepts_valid_acetanilide() {
    let mol = mol_from_smiles("CC(=O)Nc1ccccc1").unwrap(); // acetanilide, real, valid
    assert_eq!(aromaticity_integrity_violation(&mol), None);
}

#[test]
fn aromaticity_integrity_accepts_real_heteroaromatic_ring() {
    // Pyridine: a real aromatic ring where every aromatic atom has both
    // ring membership and an incident aromatic bond -- must not be
    // flagged, mirroring the pre-existing 4-bromopyridine concern
    // documented on `split_fragments`.
    let mol = mol_from_smiles("c1ccncc1").unwrap();
    assert_eq!(aromaticity_integrity_violation(&mol), None);
}

#[test]
fn split_fragments_rejects_mixed_ring_and_open_aromatic_chain() {
    // Issue #237 / formal comparison target L4444.  Both strings contain
    // a valid phenyl ring, so the former fragment-wide "has any ring
    // digit" heuristic let the separate acyclic aromatic chain through.
    for smiles in ["ccc(ccCC(O)=O)-c1ccccc1", "c(cC)c(cc)-c1ccccc1"] {
        let mol = mol_from_smiles(smiles).expect("chematic reproducer must parse");
        assert_eq!(
            aromaticity_integrity_violation(&mol),
            Some(AromaticityIntegrityViolation::AromaticAtomNotInRing),
            "mixed valid-ring/open-chain fragment must fail atom-level integrity: {smiles}"
        );
        assert!(
            split_fragments(&mol).is_empty(),
            "invalid mixed aromatic fragment must not enter search: {smiles}"
        );
    }
}

#[test]
fn fragment_valence_guard_rejects_explicit_h_deficit_after_cut() {
    // `[CH]C` is parseable by chematic but the bracketed carbon is one H
    // short for its single bond.  This is the shape produced by the
    // stale-valence retro-fragment bug documented in Phase 32 Track F.
    let radical_like = mol_from_smiles("[CH]C").unwrap();
    assert!(fragment_has_valence_violation(&radical_like));
    assert!(split_fragments(&radical_like).is_empty());
}

#[test]
fn fragment_valence_guard_accepts_closed_shell_and_charged_fragments() {
    for smiles in ["CC", "c1ccccc1", "[NH4+]"] {
        let mol = mol_from_smiles(smiles).unwrap();
        assert!(
            !fragment_has_valence_violation(&mol),
            "valid fragment must not be rejected: {smiles}"
        );
        assert!(
            !split_fragments(&mol).is_empty(),
            "valid fragment must survive splitting: {smiles}"
        );
    }
}

#[test]
fn fragment_valence_guard_rejects_over_hydrogenated_neutral_nitrogen() {
    // This is the exact malformed intermediate emitted by the frozen
    // v1.0.0 route for USPTO-50k test line 1080.  The neutral ring N has
    // three heavy-atom bonds and an additional explicit H; it is not a
    // valid closed-shell molecule even though chematic can round-trip the
    // graph and its bond-only validator does not flag it.
    let malformed = mol_from_smiles("C(C[NH]1CCCC1)OC").unwrap();
    assert!(fragment_has_valence_violation(&malformed));
    assert!(split_fragments(&malformed).is_empty());

    // Aromatic [nH] is a deliberate exception and must remain accepted.
    let pyrrole = mol_from_smiles("c1cc[nH]c1").unwrap();
    assert!(!fragment_has_valence_violation(&pyrrole));
}

#[test]
fn aromaticity_integrity_violation_detects_acyclic_aromatic_atom() {
    // The former raw reproducer is now rejected by chematic itself.
    let bad_variant = "[N:2]-[CH2:1]-[C:3]>>O=[C:1](-[n:2])-[C:3]";
    let target = mol_from_smiles("c1ccccc1CCCNCC").unwrap();
    assert_eq!(
        assert_native_rejection(
            bad_variant,
            &target,
            chematic::rxn::ProductRejectionReason::Aromaticity,
        ),
        2
    );
    // Independently exercise RENKIN's fallback on a malformed graph.
    let mut builder = MoleculeBuilder::new();
    let n = builder.add_atom(Atom::aromatic(Element::N));
    let c = builder.add_atom(Atom::new(Element::C));
    builder.add_bond(n, c, BondOrder::Single).unwrap();
    assert_eq!(
        aromaticity_integrity_violation(&builder.build()),
        Some(AromaticityIntegrityViolation::AromaticAtomNotInRing)
    );
}

#[test]
fn aromaticity_integrity_violation_detects_ring_atom_without_aromatic_bond() {
    // The old raw reaction now emits repaired, non-aromatic products.
    // Construct the malformed ring graph directly so this independent
    // RENKIN guard remains tested even if upstream sanitization changes.
    let bad_variant = "[N:2]-[CH2:1]-[C:3]>>O=[C:1](-[n:2])-[C:3]";
    let target = mol_from_smiles("O=C(OC)C1CN(CCN1)C(=O)OC(C)(C)C").unwrap();
    let results = run_reactants(bad_variant, &[&target]).unwrap_or_default();
    assert!(!results.is_empty());
    for group in &results {
        for product in group {
            assert_eq!(aromaticity_integrity_violation(product), None);
        }
    }
    let mut builder = MoleculeBuilder::new();
    let mut ring = Vec::new();
    ring.push(builder.add_atom(Atom::aromatic(Element::N)));
    for _ in 0..5 {
        ring.push(builder.add_atom(Atom::new(Element::C)));
    }
    for i in 0..ring.len() {
        builder
            .add_bond(ring[i], ring[(i + 1) % ring.len()], BondOrder::Single)
            .unwrap();
    }
    assert_eq!(
        aromaticity_integrity_violation(&builder.build()),
        Some(AromaticityIntegrityViolation::AromaticAtomWithoutAromaticBond)
    );
}

#[test]
fn building_block_recognized_by_exact_match() {
    let env = env_aspirin_bbs();
    let mol = mol_from_smiles("CC(=O)O").unwrap();
    assert!(
        env.is_building_block(&mol),
        "acetic acid should be a building block"
    );
}

#[test]
fn non_building_block_rejected() {
    let env = env_aspirin_bbs();
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O").unwrap();
    assert!(
        !env.is_building_block(&mol),
        "aspirin should not be a building block"
    );
}

#[test]
fn building_block_canonical_form_variant() {
    // Canonical-SMILES lookup must match regardless of input notation
    // (same molecule, different SMILES string) — no substructure
    // matching involved, just canonicalization (L2 in lessons.md).
    let env = ChemEnv::in_memory(&["CC(=O)O"]);
    let mol = mol_from_smiles("OC(C)=O").unwrap(); // different SMILES, same molecule
    assert!(
        env.is_building_block(&mol),
        "OC(C)=O is the same as CC(=O)O"
    );
}

#[test]
fn benzoic_acid_variant_matches() {
    // Different SMILES representations of the *same* benzoic acid
    // molecule must match via canonicalization (L2 in lessons.md).
    let env = ChemEnv::in_memory(&["c1ccccc1C(=O)O"]);
    let mol = mol_from_smiles("c1c(C(=O)O)cccc1").unwrap();
    assert!(
        env.is_building_block(&mol),
        "c1c(C(=O)O)cccc1 is benzoic acid"
    );
}

#[test]
fn stock_membership_requires_exact_identity_not_substructure() {
    // A stock containing a larger molecule must not make a genuine
    // substructure of it register as a stock hit. Guards against
    // reintroducing subgraph/VF2-style matching for stock identity.
    let env = ChemEnv::in_memory(&["Cc1ccccc1"]); // toluene only, no benzene
    let benzene = mol_from_smiles("c1ccccc1").unwrap();
    assert!(
        !env.is_building_block(&benzene),
        "benzene is a substructure of toluene but is not the same molecule"
    );
}

#[test]
#[ignore = "one-off diagnostic for issue #71: sweeps the full 402-compound \
        stock against every one-step retro-fragment of the real 4,903-target \
        corpus. Run explicitly with `cargo test --lib -- --ignored --nocapture \
        issue_71_before_after_stock_identity_diff`."]
fn issue_71_before_after_stock_identity_diff() {
    use chematic::smarts::{QueryMolecule, find_matches, parse_smarts};
    use std::collections::HashSet;

    /// Recreates the pre-fix VF2-inclusive membership check, for
    /// before/after comparison only. Not used anywhere outside this test.
    struct OldEnv {
        canon_set: HashSet<String>,
        vf2_index: FxHashMap<(usize, usize), Vec<QueryMolecule>>,
    }
    impl OldEnv {
        fn load(path: &str) -> Self {
            let content = std::fs::read_to_string(path).unwrap();
            let mut canon_set = HashSet::new();
            let mut vf2_raw = Vec::new();
            for line in content
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                let Some(smiles) = line.split_whitespace().next() else {
                    continue;
                };
                let Ok(mol) = parse(smiles) else { continue };
                let canon = canonical_smiles(&mol);
                if !canon_set.insert(canon) {
                    continue;
                }
                if let Ok(query) = parse_smarts(smiles) {
                    vf2_raw.push((mol.atom_count(), mol.bonds().count(), query));
                }
            }
            let mut vf2_index: FxHashMap<(usize, usize), Vec<QueryMolecule>> = FxHashMap::default();
            for (a, b, q) in vf2_raw {
                vf2_index.entry((a, b)).or_default().push(q);
            }
            Self {
                canon_set,
                vf2_index,
            }
        }
        fn is_building_block(&self, mol: &Molecule) -> bool {
            let canon = canonical_smiles(mol);
            if self.canon_set.contains(&canon) {
                return true;
            }
            let key = (mol.atom_count(), mol.bonds().count());
            if let Some(cands) = self.vf2_index.get(&key) {
                let n = mol.atom_count();
                return cands
                    .iter()
                    .any(|q| find_matches(q, mol).iter().any(|m| m.len() == n));
            }
            false
        }
    }

    let old_env = OldEnv::load("data/building_blocks.smi");
    let new_env = ChemEnv::load("data/building_blocks.smi").unwrap();
    let rules = default_rules();

    // Probe set: every distinct one-step retro-fragment SMILES produced
    // by applying every default rule to every real target in the
    // 4,903-target corpus (data/comparison/sample_full_sorted.jsonl).
    // Single-level apply_retro only (no multi-step search), so this is
    // fast despite the corpus size.
    let corpus = std::fs::read_to_string("data/comparison/sample_full_sorted.jsonl").unwrap();
    let mut probe_smiles: HashSet<String> = HashSet::new();
    for line in corpus.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(smi) = v.get("canonical_smiles").and_then(|s| s.as_str()) else {
            continue;
        };
        let Ok(mol) = mol_from_smiles(smi) else {
            continue;
        };
        for rule in &rules {
            for prec_set in apply_retro(&mol, rule) {
                for p in prec_set {
                    probe_smiles.insert(p.smiles);
                }
            }
        }
    }

    let mut only_old: Vec<&str> = Vec::new();
    let mut only_new: Vec<&str> = Vec::new();
    let mut both = 0usize;
    let mut neither = 0usize;
    for smi in &probe_smiles {
        let Ok(mol) = mol_from_smiles(smi) else {
            continue;
        };
        match (
            old_env.is_building_block(&mol),
            new_env.is_building_block(&mol),
        ) {
            (true, true) => both += 1,
            (true, false) => only_old.push(smi),
            (false, true) => only_new.push(smi),
            (false, false) => neither += 1,
        }
    }
    only_old.sort_unstable();
    only_new.sort_unstable();

    println!("probe set size: {}", probe_smiles.len());
    println!("both accept (real matches, unaffected): {both}");
    println!("neither accepts: {neither}");
    println!(
        "OLD-only accepts (VF2 false positives fixed by this PR): {}",
        only_old.len()
    );
    for s in &only_old {
        println!("  FIXED FALSE POSITIVE: {s}");
    }
    println!(
        "NEW-only accepts (previously-missed true matches, now correct): {}",
        only_new.len()
    );
    for s in &only_new {
        println!("  NEWLY CORRECT MATCH: {s}");
    }
}

#[test]
fn vf2_false_positive_regressions_from_issue_71() {
    // Real false positives found during the #66 benchmark's per-target
    // audit (data/comparison/results_100/per_target_audit.md in
    // renkin-compare-66, "3 common-stock-fail targets"). Before this
    // fix, ChemEnv::is_building_block's VF2 subgraph fallback accepted
    // each of these as a stock hit even though none is present in
    // data/building_blocks.smi under any SMILES notation or
    // canonicalization (independently re-verified via RDKit over the
    // full stock file during the audit).
    let env = ChemEnv::load("data/building_blocks.smi").unwrap();
    let false_positives = [
        (
            "C=C/C/C=C",
            "1,4-pentadiene, via cc_single_cleavage (#L679)",
        ),
        ("O=C/C(=O)O", "glyoxylic acid, via wittig_retro (#L1640)"),
        (
            "c1ccc(cc1)CC=O",
            "phenylacetaldehyde, via co_aliphatic_cleavage (#L4575)",
        ),
    ];
    for (smiles, label) in false_positives {
        let mol = mol_from_smiles(smiles).unwrap();
        assert!(
            !env.is_building_block(&mol),
            "{label} ({smiles}) must not be a stock hit — it is not in data/building_blocks.smi"
        );
    }
}

#[test]
fn ester_cleavage_fires_on_aspirin() {
    // Graph-based ester cleavage: aspirin → acetic acid + salicylic acid
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O").unwrap();
    let rule = rr("ester_cleavage", ""); // graph-based (empty smirks)
    let results = apply_retro(&mol, &rule);
    assert!(!results.is_empty(), "ester_cleavage must match aspirin");
    // All precursor SMILES must parse cleanly.
    for prec_set in &results {
        for p in prec_set {
            assert!(
                mol_from_smiles(&p.smiles).is_ok(),
                "invalid precursor: {}",
                p.smiles
            );
        }
    }
}

#[test]
fn ester_cleavage_skips_free_acid() {
    // Free carboxylic acids should not be split at their terminal OH.
    let mol = mol_from_smiles("CC(=O)O").unwrap(); // acetic acid
    let rule = rr("ester_cleavage", "");
    let results = apply_retro(&mol, &rule);
    // No meaningful split: the only C-O single bond is the terminal OH
    assert!(
        results.is_empty(),
        "free carboxylic acid should not be cleaved"
    );
}

#[test]
#[cfg(not(feature = "perf-instrumentation"))]
fn apply_retro_call_count_is_zero_without_perf_instrumentation() {
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O").unwrap();
    let rule = rr("ester_cleavage", "");
    apply_retro(&mol, &rule);
    assert_eq!(
        apply_retro_call_count(),
        0,
        "without perf-instrumentation the counter must never move"
    );
}

#[test]
#[cfg(feature = "perf-instrumentation")]
fn apply_retro_call_count_tracks_calls_with_perf_instrumentation() {
    // Tests in this module run concurrently and share the same global
    // counter, so this asserts a lower bound after our own known number
    // of calls (>=), not exact equality -- other tests' calls landing in
    // the same window can only push the count higher, never lower.
    reset_apply_retro_call_count();
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O").unwrap();
    let rule = rr("ester_cleavage", "");
    apply_retro(&mol, &rule);
    apply_retro(&mol, &rule);
    assert!(
        apply_retro_call_count() >= 2,
        "two apply_retro calls after reset must be reflected in the counter"
    );
}

#[test]
fn ester_cleavage_ethyl_benzoate() {
    // Ethyl benzoate → benzoic acid + ethanol
    let mol = mol_from_smiles("CCOC(=O)c1ccccc1").unwrap();
    let rule = rr("ester_cleavage", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "ethyl benzoate ester cleavage must fire"
    );
}

#[test]
fn sulfonamide_cleavage_fires_on_aryl_sulfonamide() {
    // N-phenyl benzenesulfonamide → benzenesulfonyl chloride + aniline
    let mol = mol_from_smiles("O=S(=O)(c1ccccc1)Nc1ccccc1").unwrap();
    let rule = rr("sulfonamide_retro", ""); // graph-based
    let results = apply_retro(&mol, &rule);
    assert!(!results.is_empty(), "aryl sulfonamide cleavage must fire");
    // All precursors must parse cleanly (no invalid fragments).
    for prec_set in &results {
        for p in prec_set {
            assert!(
                mol_from_smiles(&p.smiles).is_ok(),
                "invalid precursor: {}",
                p.smiles
            );
        }
    }
}

#[test]
fn sulfonamide_cleavage_skips_non_sulfonyl() {
    // A sulfoxide (one =O) or amine without sulfonyl must not be cleaved as sulfonamide.
    // Sulfanilamide's N-S? Use a plain sulfenamide-like S-N without two =O.
    let mol = mol_from_smiles("CSNc1ccccc1").unwrap(); // S has no =O → not a sulfonyl
    let rule = rr("sulfonamide_retro", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        results.is_empty(),
        "non-sulfonyl S-N must not be cleaved as sulfonamide"
    );
}

#[test]
fn carbamate_cleavage_fires_on_open_chain_carbamate() {
    // Methyl N-methylcarbamate → methyl chloroformate + methylamine.
    let mol = mol_from_smiles("COC(=O)NC").unwrap();
    let rule = rr("carbamate_cleavage", "");
    let results = apply_retro(&mol, &rule);
    assert!(!results.is_empty(), "carbamate cleavage must fire");
    let smiles: std::collections::BTreeSet<&str> = results[0]
        .iter()
        .map(|precursor| precursor.smiles.as_str())
        .collect();
    assert!(
        smiles.contains("ClC(OC)=O"),
        "chloroformate missing: {smiles:?}"
    );
    assert!(smiles.contains("CN"), "amine missing: {smiles:?}");
}

#[test]
fn carbamate_cleavage_skips_plain_amide() {
    let mol = mol_from_smiles("CC(=O)NC").unwrap();
    let rule = rr("carbamate_cleavage", "");
    assert!(
        apply_retro(&mol, &rule).is_empty(),
        "a carbonyl without an O-organic substituent is an amide"
    );
}

#[test]
fn urea_cleavage_fires_on_unsymmetrical_urea() {
    let mol = mol_from_smiles("CNC(=O)NC").unwrap();
    let rule = rr("urea_cleavage", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "urea_cleavage must fire on methyl urea"
    );
    for set in &results {
        assert_eq!(set.len(), 2, "urea cleavage must yield two precursors");
    }
    let flat: Vec<_> = results
        .iter()
        .flat_map(|set| set.iter().map(|p| p.smiles.as_str()))
        .collect();
    assert!(flat.iter().any(|s| s.contains("=O") && s.contains("=N")));
    assert!(flat.contains(&"CN"));
}

#[test]
fn urea_cleavage_skips_plain_amide() {
    let mol = mol_from_smiles("CC(=O)NC").unwrap();
    let rule = rr("urea_cleavage", "");
    assert!(apply_retro(&mol, &rule).is_empty());
}

#[test]
fn aromatic_ring_fragment_filter() {
    use chematic::chem::aromatic_ring_count;
    // Open-chain aromatic fragments (BFS leakage, L4) must be discarded.
    let mol = mol_from_smiles("c1ccc(N)cc1C(=O)O").unwrap();
    let rule = rr(
        "aryl_carboxylation_retro",
        "[c:1][C:2](=O)O>>[c:1].[C:2](=O)O",
    );
    let results = apply_retro(&mol, &rule);
    // All returned fragments must have rings if they contain aromatic atoms.
    for precursor_set in &results {
        for p in precursor_set {
            let smi = &p.smiles;
            let has_lowercase = smi
                .chars()
                .any(|c| matches!(c, 'c' | 'n' | 'o' | 's' | 'p'));
            if has_lowercase {
                let m = mol_from_smiles(smi).unwrap();
                assert!(
                    aromatic_ring_count(&m) > 0,
                    "fragment '{smi}' has aromatic atoms but no ring"
                );
            }
        }
    }
}

#[test]
fn suzuki_retro_4_phenylpyridine_solvable() {
    // 4-Phenylpyridine was returning 0 routes because aromatic_ring_count()
    // returned 0 for pyridine (heteroaromatic), causing the BFS-leakage filter
    // to incorrectly discard the 4-bromopyridine fragment.
    use crate::search::{SearchConfig, find_routes};
    let bbs = [
        "Brc1ccccc1",
        "c1ccccc1",
        "Brc1ccncc1",
        "c1ccncc1",
        "OB(O)c1ccccc1",
        "OB(O)c1ccncc1",
    ];
    let env = ChemEnv::in_memory(&bbs);
    let rules = crate::chem_env::default_rules();
    let config = SearchConfig {
        max_depth: 3,
        max_routes: 5,
        beam_width: 0,
        ..Default::default()
    };
    let (routes, _) = find_routes("c1ccc(-c2ccncc2)cc1", &env, &rules, &config)
        .expect("find_routes must not error");
    assert!(
        !routes.is_empty(),
        "4-phenylpyridine must be solvable via suzuki_retro"
    );
}

#[test]
fn degenerate_route_not_in_precursors() {
    // apply_retro itself does not filter self-referencing; the search does.
    // This test just verifies that for anthranilic acid the aryl_carboxylation
    // rule returns aniline-like and acid-like fragments without crashing.
    let mol = mol_from_smiles("c1ccc(N)cc1C(=O)O").unwrap();
    let rule = rr(
        "aryl_carboxylation_retro",
        "[c:1][C:2](=O)O>>[c:1].[C:2](=O)O",
    );
    let results = apply_retro(&mol, &rule);
    assert!(!results.is_empty());
}

// ── aryl_carboxylation_retro: [OH] restricts to free acids, excludes esters ──
//
// Regression coverage for the ester-overmatch atom-loss bug: the old pattern
// "[c:1][C:2](=O)O" (bare O, no H constraint) matched ester oxygens too, and
// apply_retro then discarded the ester's real alkyl leaving group entirely,
// fabricating free HCOOH instead — e.g. methyl benzoate COC(=O)c1ccccc1
// produced precursors [benzene, formic acid], losing OCH3 without a trace.

fn aryl_carboxylation_rule() -> RetroRule {
    default_rules()
        .into_iter()
        .find(|r| r.name == "aryl_carboxylation_retro")
        .expect("aryl_carboxylation_retro must be in default_rules()")
}

#[test]
fn aryl_carboxylation_fires_on_benzoic_acid() {
    let mol = mol_from_smiles("OC(=O)c1ccccc1").unwrap();
    let results = apply_retro(&mol, &aryl_carboxylation_rule());
    assert!(
        !results.is_empty(),
        "free benzoic acid must still disconnect via aryl_carboxylation_retro"
    );
}

#[test]
fn aryl_carboxylation_fires_on_substituted_benzoic_acid() {
    let mol = mol_from_smiles("OC(=O)c1ccc(Cl)cc1").unwrap(); // 4-chlorobenzoic acid
    let results = apply_retro(&mol, &aryl_carboxylation_rule());
    assert!(
        !results.is_empty(),
        "substituted free acid must still disconnect via aryl_carboxylation_retro"
    );
}

#[test]
fn aryl_carboxylation_skips_methyl_ester() {
    let mol = mol_from_smiles("COC(=O)c1ccccc1").unwrap(); // methyl benzoate
    let results = apply_retro(&mol, &aryl_carboxylation_rule());
    assert!(
        results.is_empty(),
        "methyl benzoate must NOT disconnect via aryl_carboxylation_retro \
             (that would silently drop the OMe group — ester_cleavage is the correct rule)"
    );
}

#[test]
fn aryl_carboxylation_skips_ethyl_ester() {
    let mol = mol_from_smiles("CCOC(=O)c1ccccc1").unwrap(); // ethyl benzoate
    let results = apply_retro(&mol, &aryl_carboxylation_rule());
    assert!(
        results.is_empty(),
        "ethyl benzoate must NOT disconnect via aryl_carboxylation_retro"
    );
}

#[test]
fn aryl_carboxylation_skips_amide() {
    let mol = mol_from_smiles("NC(=O)c1ccccc1").unwrap(); // benzamide
    let results = apply_retro(&mol, &aryl_carboxylation_rule());
    assert!(
        results.is_empty(),
        "benzamide (N, not O) must not match the carboxylation pattern"
    );
}

#[test]
fn aryl_carboxylation_skips_carboxylate_anion() {
    // Documented expected behavior: this rule targets free acids only. A
    // deprotonated carboxylate has 0 H on that oxygen (not 1), so [OH]
    // correctly excludes it — firing here would need a distinct salt-aware
    // rule/step (protonation), not silently treated as equivalent to the
    // free acid.
    let mol = mol_from_smiles("[O-]C(=O)c1ccccc1").unwrap(); // benzoate anion
    let results = apply_retro(&mol, &aryl_carboxylation_rule());
    assert!(
        results.is_empty(),
        "carboxylate anion must not fire aryl_carboxylation_retro (free-acid-only by design)"
    );
}

// ── aryl_ether_retro: [O;!$(OC=O)] restricts to genuine ethers, excludes esters ──
//
// Regression coverage for the ester-mislabeling bug: the old pattern
// "[c:1][O:2]" (bare O, no exclusion) also matched an ester's
// Ar-O-C(=O)-R oxygen, mislabeling an ester cleavage as a retro-Ullmann
// ether disconnection (wrong reaction_family/conditions/procedure_hint
// on a route ester_cleavage already found correctly) -- e.g. aspirin
// produced a spurious duplicate route. See
// docs/design/retro-rule-precision-gaps-v0.md #1.

fn aryl_ether_rule() -> RetroRule {
    default_rules()
        .into_iter()
        .find(|r| r.name == "aryl_ether_retro")
        .expect("aryl_ether_retro must be in default_rules()")
}

#[test]
fn aryl_ether_retro_fires_on_diaryl_ether() {
    let mol = mol_from_smiles("c1ccc(Oc2ccccc2)cc1").unwrap(); // diphenyl ether
    let results = apply_retro(&mol, &aryl_ether_rule());
    assert!(
        !results.is_empty(),
        "genuine diaryl ether must still disconnect via aryl_ether_retro"
    );
}

#[test]
fn aryl_ether_retro_fires_on_aryl_alkyl_ether() {
    let mol = mol_from_smiles("COc1ccccc1").unwrap(); // anisole
    let results = apply_retro(&mol, &aryl_ether_rule());
    assert!(
        !results.is_empty(),
        "genuine aryl alkyl ether must still disconnect via aryl_ether_retro"
    );
}

#[test]
fn aryl_ether_retro_skips_aryl_ester_oxygen() {
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1").unwrap(); // phenyl acetate
    let results = apply_retro(&mol, &aryl_ether_rule());
    assert!(
        results.is_empty(),
        "phenyl acetate's ester oxygen must NOT disconnect via aryl_ether_retro \
             (that mislabels an ester cleavage as an Ullmann ether disconnection -- \
             ester_cleavage is the correct rule)"
    );
}

#[test]
fn aryl_ether_retro_skips_aspirin_ester_oxygen() {
    // The exact repro from docs/design/retro-rule-precision-gaps-v0.md #1:
    // aspirin's ester bond was being double-counted as both ester_cleavage
    // (correct) and aryl_ether_retro (wrong reaction_family/conditions).
    let mol = mol_from_smiles("CC(=O)Oc1ccccc1C(=O)O").unwrap(); // aspirin
    let results = apply_retro(&mol, &aryl_ether_rule());
    assert!(
        results.is_empty(),
        "aspirin must NOT disconnect via aryl_ether_retro -- its only aromatic \
             C-O bond is the ester oxygen, which ester_cleavage already handles correctly"
    );
}

#[test]
fn methyl_benzoate_ester_cleavage_gives_correct_precursors() {
    // Proves this isn't just "candidate removed" but "routed to the correct
    // rule": ester_cleavage must produce benzoic acid + methanol.
    let mol = mol_from_smiles("COC(=O)c1ccccc1").unwrap();
    let rule = rr("ester_cleavage", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "ester_cleavage must fire on methyl benzoate"
    );
    let found_correct_split = results.iter().any(|set| {
        let smiles: Vec<String> = set.iter().map(|p| p.smiles.clone()).collect();
        let has_acid = smiles.iter().any(|s| {
            mol_from_smiles(s)
                .map(|m| {
                    canonical_smiles(&m)
                        == canonical_smiles(&mol_from_smiles("OC(=O)c1ccccc1").unwrap())
                })
                .unwrap_or(false)
        });
        let has_methanol = smiles.iter().any(|s| {
            mol_from_smiles(s)
                .map(|m| canonical_smiles(&m) == canonical_smiles(&mol_from_smiles("CO").unwrap()))
                .unwrap_or(false)
        });
        has_acid && has_methanol
    });
    assert!(
        found_correct_split,
        "ester_cleavage must split methyl benzoate into benzoic acid + methanol, got: {:?}",
        results
            .iter()
            .map(|set| set.iter().map(|p| p.smiles.clone()).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );
}

// ── Substituent-preservation regression suite ────────────────────────────
//
// The aryl_carboxylation_retro bug happened because an UNMAPPED atom
// matched a real target atom but was "recreated fresh" (implicit-H-filled)
// in the precursor fragment, discarding whatever that real atom was really
// bonded to. The audit that found and fixed that bug also empirically
// checked every other rule with a mapped "leaving" atom whose H-count gets
// re-declared between the target and precursor SMIRKS templates (the
// mechanism that could, in principle, hit the same failure mode). All
// checked clean: chematic's reaction engine correctly carries a MAPPED
// atom's real substituents across the reaction. These cases pin that
// finding down as regression coverage — if a future chematic upgrade or
// rule edit breaks substituent preservation, this table catches it without
// requiring the same manual audit to be repeated by hand.
struct SubstituentPreservationCase {
    rule_name: &'static str,
    target: &'static str,
    /// A precursor fragment that must appear (by canonical SMILES) in the
    /// result, proving the target's real substituent beyond the rule's
    /// textbook pattern survived instead of being silently dropped.
    expected_preserved_fragment: &'static str,
}

const SUBSTITUENT_PRESERVATION_CASES: &[SubstituentPreservationCase] = &[
    SubstituentPreservationCase {
        // Ester oxygen (OMe) must survive as part of the acyl fragment,
        // not be replaced outright by the rule's hardcoded Cl.
        rule_name: "friedel_crafts_acylation_retro",
        target: "COC(=O)c1ccccc1",                // methyl benzoate
        expected_preserved_fragment: "COC(=O)Cl", // methyl chloroformate
    },
    // negishi_retro's case was removed here along with the rule itself
    // (v0.36.0 rule-safety census) -- it passed for this plain
    // acyclic substrate (benzyl alcohol -> bromobenzene + methanol),
    // but the rule produces a duplicated split on ring-fused
    // substrates, so it was disabled entirely rather than kept for
    // the subset of inputs it handles correctly. See
    // `negishi_retro_removed_from_default_rules` below.
    SubstituentPreservationCase {
        // C:1's extra branch (isopropyl) must survive into the acid fragment.
        rule_name: "claisen_retro",
        target: "CC(C)C(=O)CC(=O)OCC", // ethyl 4-methyl-3-oxopentanoate
        expected_preserved_fragment: "CC(C)C(=O)O", // isobutyric acid
    },
    // michael_retro's case was removed here along with the rule itself
    // (v0.36.0 rule-safety census) -- it passed for this plain acyclic
    // substrate, but the rule produces a corrupted split on ring-fused
    // targets, so it was disabled entirely rather than kept for the
    // subset of inputs it handles correctly. See
    // `michael_retro_removed_from_default_rules` below.
    SubstituentPreservationCase {
        // C:1's bulky tert-butyl substituent must survive, not vanish
        // when C:1 becomes a carbonyl.
        rule_name: "reductive_amination_retro",
        target: "CC(C)(C)NCC",                    // N-ethyl-tert-butylamine
        expected_preserved_fragment: "CC(C)(C)N", // tert-butylamine
    },
    SubstituentPreservationCase {
        // Both alkene substituents (extra methyls) must survive as two
        // distinct, fully-substituted carbonyl fragments.
        rule_name: "wittig_retro",
        target: "CC(C)=CC",                     // 2-methyl-2-butene
        expected_preserved_fragment: "CC(C)=O", // acetone
    },
    // grignard_addition_retro's case was removed here along with the
    // rule itself (v0.36.0 rule-safety census) -- it passed for this
    // plain acyclic substrate (3-methylpentan-3-ol -> butan-2-one +
    // ethyl), but the rule produces a duplicated split on ring-fused
    // tertiary alcohols, so it was disabled entirely rather than kept
    // for the subset of inputs it handles correctly. See
    // `grignard_addition_retro_removed_from_default_rules` below.
    // aryl_amine_retro's case was removed here along with the rule
    // itself (issue #77) — it passed for this plain acyclic substrate,
    // but the rule loses the nitrogen outright on ring-fused targets,
    // so it was disabled entirely rather than kept for the subset of
    // inputs it handles correctly. See
    // `aryl_amine_retro_removed_from_default_rules` below.
];

/// Molecular formula fingerprint (element -> count, including implicit H).
/// Used instead of canonical-SMILES string equality: chematic's canonical_smiles
/// preserves whether an atom was written with explicit brackets (e.g. `[CH3]`,
/// as the reaction engine emits) vs organic-subset notation (`C`, as a plain
/// reference SMILES parses to) — chemically identical molecules can render as
/// different canonical strings purely from that notational difference.
fn formula_fingerprint(mol: &Molecule) -> std::collections::BTreeMap<Element, i64> {
    let mut counts = std::collections::BTreeMap::new();
    for (_, atom) in mol.atoms() {
        *counts.entry(atom.element).or_insert(0) += 1;
    }
    for h in chematic::chem::implicit_hcount_per_atom(mol) {
        if h > 0 {
            *counts.entry(Element::H).or_insert(0) += h as i64;
        }
    }
    counts
}

#[test]
fn substituent_preservation_regression_suite() {
    let rules = default_rules();
    for case in SUBSTITUENT_PRESERVATION_CASES {
        let rule = rules
            .iter()
            .find(|r| r.name == case.rule_name)
            .unwrap_or_else(|| panic!("{} must be in default_rules()", case.rule_name));
        let mol = mol_from_smiles(case.target)
            .unwrap_or_else(|_| panic!("target must parse: {}", case.target));
        let results = apply_retro(&mol, rule);
        let expected_formula = formula_fingerprint(
            &mol_from_smiles(case.expected_preserved_fragment).unwrap_or_else(|_| {
                panic!(
                    "expected_preserved_fragment must parse: {}",
                    case.expected_preserved_fragment
                )
            }),
        );
        let found = results.iter().any(|set| {
            set.iter()
                .any(|p| formula_fingerprint(&p.mol) == expected_formula)
        });
        assert!(
            found,
            "{}: expected precursor fragment '{}' (preserving the target's real \
                 substituent) not found for target '{}'. Got: {:?}",
            case.rule_name,
            case.expected_preserved_fragment,
            case.target,
            results
                .iter()
                .map(|set| set.iter().map(|p| p.smiles.clone()).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn suzuki_retro_biphenyl_gives_bromobenzene_and_phenylboronic_acid() {
    let mol = mol_from_smiles("c1ccc(-c2ccccc2)cc1").unwrap();
    let rule = rr("suzuki_retro", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "suzuki_retro must find at least one biaryl disconnection"
    );

    let all_smiles: Vec<String> = results
        .iter()
        .flat_map(|set| set.iter().map(|p| p.smiles.clone()))
        .collect();

    // Expect exactly bromobenzene and phenylboronic acid -- a real
    // retro-Suzuki disconnection needs one aryl-halide partner and one
    // boron-containing partner, not "aryl halide + plain arene" (the
    // previous, buggy behavior this test used to pin; see
    // docs/design/retro-rule-precision-gaps-v0.md #2). Compare against
    // canonical forms computed at test time (not a hardcoded string) —
    // the exact canonical SMILES chematic emits for a given molecule is
    // an implementation detail that can change between chematic
    // versions (e.g. 0.4.25 wrote "Brc1ccccc1", 0.4.30 writes
    // "c1ccc(cc1)Br" for the same molecule); what must hold is chemical
    // identity, not a specific string layout.
    let bromobenzene_canon = canonical_smiles(&mol_from_smiles("Brc1ccccc1").unwrap());
    let boronic_acid_canon = canonical_smiles(&mol_from_smiles("OB(O)c1ccccc1").unwrap());
    let has_bromobenzene = all_smiles.contains(&bromobenzene_canon);
    let has_boronic_acid = all_smiles.contains(&boronic_acid_canon);
    assert!(
        has_bromobenzene,
        "expected bromobenzene fragment ({bromobenzene_canon:?}); got {all_smiles:?}"
    );
    assert!(
        has_boronic_acid,
        "expected phenylboronic acid fragment ({boronic_acid_canon:?}); got {all_smiles:?}"
    );
}

#[test]
fn suzuki_retro_biphenyl_solvable_with_bb() {
    // End-to-end: the engine must resolve biphenyl given bromobenzene + phenylboronic acid as BBs.
    use crate::search::{SearchConfig, find_routes};
    let env = ChemEnv::in_memory(&["Brc1ccccc1", "OB(O)c1ccccc1"]);
    let rules = default_rules();
    let cfg = SearchConfig {
        max_depth: 2,
        max_routes: 3,
        beam_width: 0,
        ..Default::default()
    };
    let routes = find_routes("c1ccc(-c2ccccc2)cc1", &env, &rules, &cfg)
        .unwrap()
        .0;
    assert!(
        !routes.is_empty(),
        "biphenyl must be solvable with Br-PhH + PhH BBs"
    );
    assert!(
        routes.iter().any(|r| r.depth == 1),
        "should need only 1 step"
    );
}

#[test]
fn suzuki_retro_4_fluorobiphenyl_solvable() {
    use crate::search::{SearchConfig, find_routes};
    let env = ChemEnv::load("data/building_blocks.smi")
        .unwrap_or_else(|_| ChemEnv::in_memory(&["Brc1ccccc1", "Brc1ccc(F)cc1", "c1ccccc1"]));
    let rules = default_rules();
    let cfg = SearchConfig {
        max_depth: 2,
        max_routes: 3,
        beam_width: 0,
        ..Default::default()
    };
    let routes = find_routes("Fc1ccc(-c2ccccc2)cc1", &env, &rules, &cfg)
        .unwrap()
        .0;
    assert!(!routes.is_empty(), "4-fluorobiphenyl must be solvable");
}

#[test]
fn default_bbs_solve_biphenyl() {
    // Verify that DEFAULT_BUILDING_BLOCKS (the actual WASM runtime set) contains
    // the BBs needed for the Biphenyl (Suzuki) playground preset.
    use crate::search::{SearchConfig, find_routes};
    let env = ChemEnv::in_memory(crate::DEFAULT_BUILDING_BLOCKS);

    // First confirm bromobenzene and benzene are recognized as BBs.
    let bromobenzene = mol_from_smiles("Brc1ccccc1").unwrap();
    let benzene = mol_from_smiles("c1ccccc1").unwrap();
    assert!(
        env.is_building_block(&bromobenzene),
        "DEFAULT_BUILDING_BLOCKS must contain bromobenzene"
    );
    assert!(
        env.is_building_block(&benzene),
        "DEFAULT_BUILDING_BLOCKS must contain benzene"
    );

    let rules = default_rules();
    let cfg = SearchConfig {
        max_depth: 3,
        max_routes: 5,
        beam_width: 0,
        ..Default::default()
    };
    let routes = find_routes("c1ccc(-c2ccccc2)cc1", &env, &rules, &cfg)
        .unwrap()
        .0;
    assert!(
        !routes.is_empty(),
        "biphenyl must be solvable with DEFAULT_BUILDING_BLOCKS"
    );
}

#[test]
fn amide_cleavage_paracetamol() {
    // Verify amide_cleavage rule fires on paracetamol.
    let mol = mol_from_smiles("CC(=O)Nc1ccc(O)cc1").unwrap();
    let rule = rr("amide_cleavage", "[C:1](=[O:2])[N:3]>>[C:1](=[O:2])O.[N:3]");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "amide_cleavage must fire on paracetamol"
    );
}

#[test]
fn default_bbs_solve_playground_presets() {
    // Smoke-test: every playground preset must find at least 1 route
    // using DEFAULT_BUILDING_BLOCKS. Add missing BBs to lib.rs when this fails.
    use crate::search::{SearchConfig, find_routes};
    let env = ChemEnv::in_memory(crate::DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let cfg = SearchConfig {
        max_depth: 3,
        max_routes: 3,
        beam_width: 0,
        ..Default::default()
    };

    let presets = [
        ("CC(=O)Oc1ccccc1C(=O)O", "Aspirin"),
        ("CC(=O)Nc1ccc(O)cc1", "Paracetamol"),
        ("CC(=O)Nc1ccccc1", "Acetanilide"),
        ("c1ccc(-c2ccccc2)cc1", "Biphenyl"),
        ("c1ccc(-c2ccncc2)cc1", "4-Phenylpyridine"),
        ("Fc1ccc(-c2ccccc2)cc1", "4-Fluorobiphenyl"),
        ("O=Cc1ccc(-c2ccco2)nc1", "Pyridine-furan biaryl"),
        ("C=Cc1ccccc1", "Styrene"),
        ("CCOC(=O)c1ccccc1", "Ethyl benzoate"),
    ];

    for (smiles, name) in presets {
        let routes = find_routes(smiles, &env, &rules, &cfg).unwrap().0;
        assert!(
            !routes.is_empty(),
            "{name} ({smiles}) must be solvable with DEFAULT_BUILDING_BLOCKS"
        );
    }
}

#[test]
fn wittig_retro_cleaves_alkene() {
    let mol = mol_from_smiles("C=C").unwrap(); // ethylene
    let rule = rr("wittig_retro", "[C:1]=[C:2]>>[C:1]=O.[C:2]=O");
    let results = apply_retro(&mol, &rule);
    assert!(!results.is_empty(), "wittig_retro must match ethylene");
    // Products must contain oxygen atoms (carbonyls — canonical form may be C=O or O=C).
    let smiles: Vec<_> = results[0].iter().map(|p| p.smiles.as_str()).collect();
    assert!(
        smiles.iter().any(|s| s.contains('O')),
        "products should contain oxygen; got {smiles:?}"
    );
}

#[test]
fn boc_protection_retro_adds_a_boc_group_to_a_secondary_amine() {
    let mol = mol_from_smiles("C1CCNCC1").unwrap();
    let rule = rr("boc_protection_retro", "");
    let results = apply_retro(&mol, &rule);
    let expected = canonical_smiles(&mol_from_smiles("CC(C)(C)OC(=O)N1CCCCC1").unwrap());
    assert!(
        results
            .iter()
            .flatten()
            .any(|precursor| precursor.smiles == expected),
        "complementary Boc rule must produce N-Boc piperidine"
    );
}

#[test]
fn boc_protection_retro_excludes_deactivated_and_tertiary_nitrogens() {
    let rule = rr("boc_protection_retro", "");
    for smiles in ["CC(=O)NCC", "CS(=O)(=O)NCC", "CN(C)C"] {
        let mol = mol_from_smiles(smiles).unwrap();
        assert!(
            apply_retro(&mol, &rule).is_empty(),
            "Boc protection must not fire on {smiles}"
        );
    }
}

// ── Layer 2: graph function unit tests ───────────────────────────────────

fn all_bond_pairs(mol: &Molecule) -> Vec<(AtomIdx, AtomIdx)> {
    mol.bonds().map(|(_, b)| (b.atom1, b.atom2)).collect()
}

#[test]
fn is_bridge_bond_linear_chain() {
    // CCC: both C-C bonds are bridges (removing either disconnects the chain).
    let mol = mol_from_smiles("CCC").unwrap();
    for (a, b) in all_bond_pairs(&mol) {
        assert!(
            is_bridge_bond(&mol, a, b),
            "every bond in CCC must be a bridge"
        );
    }
}

#[test]
fn is_bridge_bond_ring_is_not_bridge() {
    // Benzene: removing any single bond still leaves a path through the ring.
    let mol = mol_from_smiles("c1ccccc1").unwrap();
    for (a, b) in all_bond_pairs(&mol) {
        assert!(!is_bridge_bond(&mol, a, b), "benzene has no bridge bonds");
    }
}

#[test]
fn is_bridge_bond_biphenyl_inter_ring() {
    // Biphenyl: exactly ONE inter-ring bond is a bridge; ring-internal bonds are not.
    let mol = mol_from_smiles("c1ccc(-c2ccccc2)cc1").unwrap();
    let bridges: Vec<_> = all_bond_pairs(&mol)
        .into_iter()
        .filter(|&(a, b)| is_bridge_bond(&mol, a, b))
        .collect();
    assert_eq!(bridges.len(), 1, "biphenyl must have exactly 1 bridge bond");
}

#[test]
fn build_sub_molecule_with_br_gives_bromobenzene() {
    // Split biphenyl at the inter-ring bond; the phenyl component + Br should
    // produce a molecule whose canonical SMILES matches bromobenzene.
    let mol = mol_from_smiles("c1ccc(-c2ccccc2)cc1").unwrap();
    let (a, b) = all_bond_pairs(&mol)
        .into_iter()
        .find(|&(a, b)| is_bridge_bond(&mol, a, b))
        .expect("biphenyl must have a bridge bond");
    let comp = get_component(&mol, a, a, b);
    let frag = build_sub_molecule_with_br(&mol, &comp, a).unwrap();
    let smi = canonical_smiles(&frag);
    // chematic's canonical form for bromobenzene
    let expected = canonical_smiles(&mol_from_smiles("Brc1ccccc1").unwrap());
    assert_eq!(
        smi, expected,
        "phenyl + Br should give bromobenzene; got {smi}"
    );
}

#[test]
fn build_sub_molecule_with_oh_gives_acetic_acid() {
    // Amide cleavage of acetanilide (CC(=O)Nc1ccccc1): C side + OH → acetic acid.
    let mol = mol_from_smiles("CC(=O)Nc1ccccc1").unwrap();
    // Find the amide C-N bond (bridge).
    let (c_idx, n_idx) = all_bond_pairs(&mol)
        .into_iter()
        .find(|&(a, b)| {
            mol.atom(a).element == Element::C
                && mol.atom(b).element == Element::N
                && is_bridge_bond(&mol, a, b)
                && mol.neighbors(a).any(|(nb, bi)| {
                    mol.atom(nb).element == Element::O && mol.bond(bi).order == BondOrder::Double
                })
        })
        .or_else(|| {
            all_bond_pairs(&mol)
                .into_iter()
                .find(|&(a, b)| {
                    mol.atom(b).element == Element::C
                        && mol.atom(a).element == Element::N
                        && is_bridge_bond(&mol, a, b)
                        && mol.neighbors(b).any(|(nb, bi)| {
                            mol.atom(nb).element == Element::O
                                && mol.bond(bi).order == BondOrder::Double
                        })
                })
                .map(|(a, b)| (b, a))
        })
        .expect("acetanilide must have an amide C-N bridge bond");
    let comp_c = get_component(&mol, c_idx, c_idx, n_idx);
    let frag = build_sub_molecule_with_oh(&mol, &comp_c, c_idx).unwrap();
    let smi = canonical_smiles(&frag);
    let expected = canonical_smiles(&mol_from_smiles("CC(=O)O").unwrap());
    assert_eq!(
        smi, expected,
        "acetyl + OH should give acetic acid; got {smi}"
    );
}

// ── Layer 1: retro rule unit tests ───────────────────────────────────────

#[test]
fn friedel_crafts_retro_on_acetophenone() {
    let mol = mol_from_smiles("CC(=O)c1ccccc1").unwrap();
    let rule = rr(
        "friedel_crafts_acylation_retro",
        "[c:1][C:2](=[O:3])>>[c:1].[C:2](=[O:3])Cl",
    );
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "friedel_crafts_retro must fire on acetophenone"
    );
    let flat: Vec<_> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.as_str()))
        .collect();
    assert!(
        flat.iter().any(|s| s.contains("Cl")),
        "products must include acyl chloride; got {flat:?}"
    );
}

#[test]
fn heck_retro_terminal_on_styrene() {
    let mol = mol_from_smiles("C=Cc1ccccc1").unwrap();
    let rule = rr(
        "heck_retro_terminal",
        "[c:1][CH:2]=[CH2:3]>>[c:1][Br].[CH2:2]=[CH2:3]",
    );
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "heck_retro_terminal must fire on styrene"
    );
    let flat: Vec<String> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.clone()))
        .collect();
    assert!(
        flat.iter().any(|s| s.contains("Br")),
        "products must include aryl bromide; got {flat:?}"
    );
    // Note: chematic may serialise ethylene as "C=C" or "[CH2]=[CH2]" depending on
    // internal H-count representation; both are correct for this test.
    assert!(
        flat.iter().any(|s| s == "C=C" || s == "[CH2]=[CH2]"),
        "products must include ethylene; got {flat:?}"
    );
}

#[test]
fn heck_retro_removed_from_default_rules() {
    // Old version of this test ("heck_retro_internal_on_stilbene")
    // asserted the rule's behavior on stilbene by building it directly
    // via `rr(...)` rather than routing through `default_rules()` --
    // exactly the mistake `aryl_chloride_retro_removed_from_default_rules`'s
    // own comment warns about: it would have kept passing even after
    // this removal. Replaced with the same removal-assertion +
    // frozen-fixture pattern every other ring-fusion defect removal
    // uses.
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "heck_retro"),
        "heck_retro must not be present in default_rules(): ring-fusion \
             connectivity-collapse defect on internal alkenes fused to the \
             same aromatic ring the leaving-group Br attaches to (indene-type)"
    );
    assert!(
        rules.iter().any(|r| r.name == "heck_retro_terminal"),
        "heck_retro_terminal must stay active -- its terminal CH2 endpoint \
             is structurally immune to this defect (proven by valence \
             counting, see the removal comment in default_rules())"
    );
}

#[test]
fn heck_retro_would_corrupt_a_ring_fused_target_if_re_enabled() {
    // Indene: cyclopentene fused to benzene, its endocyclic C=C
    // directly attached to the aromatic ring -- the exact shape the
    // removal comment in default_rules() describes.
    let target_smiles = "C1=Cc2ccccc2C1";
    let target = mol_from_smiles(target_smiles).unwrap();
    let rule = rr("heck_retro", "[c:1][CH:2]=[CH:3]>>[c:1][Br].[CH2:2]=[CH:3]");
    let outcomes = apply_retro(&target, &rule);
    if outcomes.is_empty() {
        assert_native_rejection(
            &rule.smirks,
            &target,
            chematic::rxn::ProductRejectionReason::Aromaticity,
        );
        return;
    }
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|o| o.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert!(
        !outcomes.is_empty(),
        "expected at least one outcome on this real ring-fused (indene) target: \
             {outcome_smiles:?}"
    );
    // Correct chemistry: two separate fragments ([Ar-Br], [CH2=CH-...])
    // whose heavy atoms sum to target_atoms + 1 (the new Br). The
    // confirmed defect (verified 2026-08-29 against this exact target:
    // indene has 9 heavy atoms) instead produces a *single* fused
    // fragment of 8 heavy atoms -- fewer fragments than expected AND
    // fewer atoms than the target itself, the opposite direction from
    // negishi_retro/grignard_addition_retro's atom-duplication
    // signature, but the same root cause: a cut bond that's part of a
    // ring, where the SMIRKS's naive 2-fragment assumption can't
    // represent the real cyclic connectivity.
    let target_atoms = target.atom_count();
    let corrupted = outcomes.iter().any(|o| {
        let precursor_atoms: usize = o
            .iter()
            .map(|p| mol_from_smiles(&p.smiles).unwrap().atom_count())
            .sum();
        o.len() < 2 || precursor_atoms < target_atoms
    });
    assert!(
        corrupted,
        "expected at least one outcome with fewer than 2 fragments or fewer heavy atoms \
             than the target itself (connectivity collapse), got only well-formed \
             2-fragment, atom-conserving outcomes -- rule may have been fixed upstream, \
             re-check whether it's still correctly disabled: {outcome_smiles:?}"
    );
}

// v0.36.0 rule-safety census (docs/validation/rule-safety-census-2026-08-24.md):
// same bare-single-atom-RHS shape as aryl_amine_retro/
// buchwald_hartwig_retro/n_benzylation_retro/michael_retro, confirmed
// by direct apply_retro reproduction on a real target with an Ar-CH2
// bond inside a saturated ring fused to the aromatic ring
// (indane/tetralin-type). negishi_retro used to have a simple-case
// test on ethylbenzene (a plain, non-ring-fused benzylic CH2) that
// passed cleanly -- removed along with the rule itself, since the
// defect only shows up on ring-fused substrates and the rule is
// disabled entirely rather than kept for the inputs it handles
// correctly, matching this codebase's established policy for this
// defect class.
#[test]
fn negishi_retro_removed_from_default_rules() {
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "negishi_retro"),
        "negishi_retro must not be present in default_rules(): same ring-fused \
             atom-duplication defect as aryl_amine_retro/buchwald_hartwig_retro/\
             n_benzylation_retro/michael_retro"
    );
}

#[test]
fn negishi_retro_would_corrupt_a_ring_fused_target_if_re_enabled() {
    let target_smiles = "c1ccc2c(c1)CCC2C(=O)N3CCN(CC3)C(=O)c4ccccc4";
    let target = mol_from_smiles(target_smiles).unwrap();
    let rule = rr("negishi_retro", "[c:1][CH2:2]>>[c:1][Br].[CH3:2]");
    let outcomes = apply_retro(&target, &rule);
    if outcomes.is_empty() {
        assert_native_rejection(
            &rule.smirks,
            &target,
            chematic::rxn::ProductRejectionReason::Aromaticity,
        );
        return;
    }
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|o| o.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert!(
        !outcomes.is_empty(),
        "expected at least one outcome on this real ring-fused (indane-type) target: \
             {outcome_smiles:?}"
    );
    // Correct chemistry for this SMIRKS is atom-conserving except for
    // one new heavy atom (the appended leaving-group Br). The
    // confirmed defect's specific signature (verified 2026-08-24
    // against this exact target: target has 25 heavy atoms, the
    // broken outcome's precursors sum to 49 -- 23 atoms more than
    // the chemically correct 26, an ~88% excess well beyond round 1's
    // ~22-25%) is duplication, same direction and defect class as
    // n_benzylation_retro/michael_retro (under-constrained LHS + bare
    // RHS fragment + ring-membership at the cut site) -- consistent
    // with, but not directly traced to, the same BFS carry-through
    // path.
    let target_atoms = target.atom_count();
    let corrupted = outcomes.iter().any(|o| {
        let precursor_atoms: usize = o
            .iter()
            .map(|p| mol_from_smiles(&p.smiles).unwrap().atom_count())
            .sum();
        o.len() != 2 || precursor_atoms > target_atoms + 1
    });
    assert!(
        corrupted,
        "expected at least one outcome with either a dropped declared fragment or \
             atom-duplicating ring carry-through, got only complete two-fragment, \
             atom-conserving outcomes -- rule may have been fixed upstream, re-check \
             whether it's still correctly disabled: {outcome_smiles:?}"
    );
}

// Same v0.36.0 census flag and defect class as negishi_retro above,
// confirmed by direct apply_retro reproduction on a real target with a
// tertiary alcohol carbon that's part of a saturated ring fused to an
// aromatic ring (a 2-substituted indanol). This SMIRKS's RHS declares
// no new atoms (pure cleavage, no leaving-group atom appended), so a
// correct outcome's precursors must sum to exactly the target's own
// heavy-atom count; the atom-conservation violation here is even
// larger in relative terms (~64% excess) than negishi_retro's, and
// whether it's the identical BFS path or a related-but-distinct one
// wasn't traced -- see the removed-rule comment above for detail.
#[test]
fn grignard_addition_retro_removed_from_default_rules() {
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "grignard_addition_retro"),
        "grignard_addition_retro must not be present in default_rules(): same ring-fused \
             atom-duplication defect as negishi_retro/n_benzylation_retro/michael_retro"
    );
}

#[test]
fn grignard_addition_retro_would_corrupt_a_ring_fused_target_if_re_enabled() {
    let target_smiles = "c1ccc2c(c1)C(C)(O)CC2";
    let target = mol_from_smiles(target_smiles).unwrap();
    let rule = rr(
        "grignard_addition_retro",
        "[C:1]([OH:2])([C:3])[C:4]>>[C:1](=O)[C:3].[C:4]",
    );
    let outcomes = apply_retro(&target, &rule);
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|o| o.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert!(
        !outcomes.is_empty(),
        "expected at least one outcome on this real ring-fused (2-substituted indanol) \
             target: {outcome_smiles:?}"
    );
    // Confirmed defect's specific signature (verified 2026-08-24
    // against this exact target: target has 11 heavy atoms, the
    // broken outcome's precursors sum to 18 -- 7 atoms more than the
    // chemically correct 11) is duplication: the atom-matcher bound
    // the "bare" [C:4] leaving-group slot to a ring-continuation bond
    // instead of a genuine exocyclic substituent, and cutting it
    // doesn't actually separate the molecule.
    let target_atoms = target.atom_count();
    let corrupted = outcomes.iter().any(|o| {
        let precursor_atoms: usize = o
            .iter()
            .map(|p| mol_from_smiles(&p.smiles).unwrap().atom_count())
            .sum();
        precursor_atoms > target_atoms
    });
    assert!(
        corrupted,
        "expected at least one outcome with atom-duplicating ring carry-through (more \
             heavy atoms across precursors than the target's own count), got only \
             atom-conserving outcomes -- rule may have been fixed upstream, re-check whether \
             it's still correctly disabled: {outcome_smiles:?}"
    );
}

#[test]
fn alcohol_oxidation_retro_on_ethanol() {
    let mol = mol_from_smiles("CCO").unwrap();
    let rule = rr("alcohol_oxidation_retro", "[C:1][OH:2]>>[C:1]=O");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "alcohol_oxidation_retro must fire on ethanol"
    );
    let flat: Vec<_> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.as_str()))
        .collect();
    assert!(
        flat.iter().any(|s| s.contains("=O") || s.contains("O=")),
        "products must include a carbonyl; got {flat:?}"
    );
}

// 31.11: aryl_chloride_retro, aryl_iodide_retro, and aryl_fluoride_snAr_retro
// were removed from default_rules() — each deleted a halogen from the
// product with no tracked precursor accounting for where it went
// (target MW > precursor MW). The old version of this test asserted the
// buggy behavior (rule fires, benzene is the sole "precursor"); it built
// the rule directly via `rr(...)` rather than routing through
// `default_rules()`, so it would have kept passing even after the rule
// was deleted from the default set. These replacements route through
// `default_rules()` so they fail if the removal is ever reverted.
#[test]
fn aryl_chloride_retro_removed_from_default_rules() {
    let rules = default_rules();
    for removed in [
        "aryl_chloride_retro",
        "aryl_iodide_retro",
        "aryl_fluoride_snAr_retro",
    ] {
        assert!(
            rules.iter().all(|r| r.name != removed),
            "{removed} must not be present in default_rules() (31.11: atom-loss, no tracked reagent)"
        );
    }
}

// Issue #77: aryl_amine_retro deletes a ring-fused nitrogen outright
// instead of returning it as part of a second (amine) precursor
// fragment — a genuine target-atom-loss defect, not the accepted
// reagent-omission class covered by `reagent_omission_template_allowlist`
// (synthesizability/schema.rs). Disabled pending root-cause, same policy
// as the 31.11 halide-rule removals above.
#[test]
fn aryl_amine_retro_removed_from_default_rules() {
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "aryl_amine_retro"),
        "aryl_amine_retro must not be present in default_rules() (issue #77: \
             deletes ring-fused nitrogen with no tracked second precursor)"
    );
}

// Issue #77 root-cause fixture. The defect originates before
// `split_fragments`: applying two bare mapped-atom product templates to
// a fused-ring target asks chematic-rxn to carry target substituents into
// both products. Those carry-through traversals overlap around the still-
// connected ring, so this SMIRKS cannot define a valid two-precursor graph
// partition. `apply_retro` subsequently sanitizes the malformed raw
// products and leaves a single precursor with the target nitrogen gone.
#[test]
fn aryl_amine_retro_bare_rhs_cannot_partition_a_fused_ring_target() {
    let target = mol_from_smiles("c12c(NCCC2)ccc(c1)Br").unwrap();
    let smirks = "[c:1][N:2]>>[c:1].[N:2]";

    let raw = run_reactants(smirks, &[&target]).unwrap();
    if raw.is_empty() {
        assert_native_rejection(
            smirks,
            &target,
            chematic::rxn::ProductRejectionReason::Aromaticity,
        );
        assert!(apply_retro(&target, &rr("aryl_amine_retro", smirks)).is_empty());
        return;
    }
    let raw_smiles: Vec<Vec<String>> = raw
        .iter()
        .map(|outcome| outcome.iter().map(to_canonical).collect())
        .collect();
    assert_eq!(
        raw.len(),
        1,
        "expected one raw matched outcome: {raw_smiles:?}"
    );
    assert_eq!(
        raw[0].len(),
        2,
        "the SMIRKS declares two products: {raw_smiles:?}"
    );
    let malformed_n_products = raw[0]
        .iter()
        .filter(|product| {
            product.atoms().any(|(_, atom)| atom.element == Element::N)
                && aromaticity_integrity_violation(product).is_some()
        })
        .count();
    let valid_n_free_products = raw[0]
        .iter()
        .filter(|product| {
            product.atoms().all(|(_, atom)| atom.element != Element::N)
                && aromaticity_integrity_violation(product).is_none()
        })
        .count();
    assert_eq!(
        malformed_n_products, 1,
        "the N-bearing carry-through product must already be malformed before splitting: \
             {raw_smiles:?}"
    );
    assert_eq!(
        valid_n_free_products, 1,
        "the other raw product is the only fragment sanitization can retain: {raw_smiles:?}"
    );

    let rule = rr("aryl_amine_retro", smirks);
    let outcomes = apply_retro(&target, &rule);
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|outcome| outcome.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert_eq!(
        outcomes.len(),
        1,
        "expected exactly one sanitized broken outcome: {outcome_smiles:?}"
    );
    assert_eq!(
        outcomes[0].len(),
        1,
        "the malformed N-bearing raw product must be dropped: {outcome_smiles:?}"
    );
    assert!(
        outcomes[0][0]
            .mol
            .atoms()
            .all(|(_, atom)| atom.element != Element::N),
        "the surviving broken precursor demonstrates target-N deletion: {outcome_smiles:?}"
    );
}

// Same root cause and mechanism as aryl_amine_retro above, confirmed by
// direct reproduction, not just by analogy: both rules' bare
// single-atom RHS fragments let substituent-carry-through BFS sweep
// unchecked across a ring-fusion boundary. Worse in practice --
// buchwald_hartwig_retro's surviving "aryl" fragment comes back
// corrupted (a spurious extra Br plus a dangling alkyl chain), not
// just missing the amine fragment.
#[test]
fn buchwald_hartwig_retro_removed_from_default_rules() {
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "buchwald_hartwig_retro"),
        "buchwald_hartwig_retro must not be present in default_rules(): same \
             ring-fused-nitrogen atom-loss defect as aryl_amine_retro (issue #77), \
             plus a corrupted surviving aryl fragment"
    );
}

// Direct reproduction of the removed rule's failure on a real,
// deliberately re-added instance -- documents *why* it's gone, not
// just *that* it's gone. Same target shape as the issue #77 repro
// (uspto50k_test#L2263): a fused aromatic/saturated-ring nitrogen.
#[test]
fn buchwald_hartwig_retro_would_corrupt_a_ring_fused_target_if_re_enabled() {
    let target = mol_from_smiles("c12c(NCCC2)ccc(c1)Br").unwrap();
    let rule = rr("buchwald_hartwig_retro", "[c:1][N:2]>>[c:1]Br.[N:2]");
    let outcomes = apply_retro(&target, &rule);
    if outcomes.is_empty() {
        assert_native_rejection(
            &rule.smirks,
            &target,
            chematic::rxn::ProductRejectionReason::Aromaticity,
        );
        return;
    }
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|o| o.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert_eq!(
        outcomes.len(),
        1,
        "expected exactly one (broken) outcome: {outcome_smiles:?}",
    );
    let precursor_smiles: Vec<&str> = outcomes[0].iter().map(|p| p.smiles.as_str()).collect();
    assert_eq!(
        precursor_smiles.len(),
        1,
        "the amine fragment must be silently dropped (split_fragments' aromaticity \
             filter rejects the leaked-ring-remainder fragment): {precursor_smiles:?}"
    );
    // The lone surviving fragment is the corrupted one: it must retain
    // the alkyl chain that leaked in from the far side of the fused
    // ring (real precursor loss) and carry two bromines (the target's
    // own plus the rule's own appended leaving-group Br) rather than
    // one -- proof this is not just a dropped fragment but a wrong one.
    let precursor_mol = mol_from_smiles(precursor_smiles[0]).unwrap();
    let br_count = precursor_mol
        .atoms()
        .filter(|(_, a)| a.element == Element::BR)
        .count();
    assert_eq!(
        br_count, 2,
        "corrupted fragment must carry two bromines, not the real product's one: {}",
        precursor_smiles[0]
    );
}

// v0.36.0 rule-safety census (docs/validation/rule-safety-census-2026-08-24.md):
// same bare-single-atom-RHS shape as aryl_amine_retro/
// buchwald_hartwig_retro, confirmed by direct apply_retro reproduction
// on a real target with a ring N-CH2-Ar bond. Unlike buchwald_hartwig_retro
// (which drops a fragment), the broken output here is atom-accounting
// wrong: the "bare" [N:1] fragment carries through nearly the whole
// molecule via the ring's other path, and the declared Br-CH2-Ar leaving
// group ends up holding an extra piece of the ring backbone that was
// never a real substituent of it -- total heavy atoms across both
// precursors comes out wrong for a bond-cleavage-plus-one-new-Br.
#[test]
fn n_benzylation_retro_removed_from_default_rules() {
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "n_benzylation_retro"),
        "n_benzylation_retro must not be present in default_rules(): same ring-fused \
             atom-accounting defect as aryl_amine_retro/buchwald_hartwig_retro"
    );
}

#[test]
fn n_benzylation_retro_would_corrupt_a_ring_fused_target_if_re_enabled() {
    let target_smiles =
        "C(CC(NC(=O)C(NC(=O)C(N)Cc4ccccc4)C)Cc3c(F)cc(c(F)c3Cl)F)(=O)N1Cc2n(c(C(F)(F)F)nn2)CC1";
    let target = mol_from_smiles(target_smiles).unwrap();
    let rule = rr(
        "n_benzylation_retro",
        "[N:1][CH2:2][c:3]>>[N:1].[Br][CH2:2][c:3]",
    );
    let outcomes = apply_retro(&target, &rule);
    if outcomes.is_empty() {
        assert_native_rejection(
            &rule.smirks,
            &target,
            chematic::rxn::ProductRejectionReason::Aromaticity,
        );
        return;
    }
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|o| o.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert!(
        !outcomes.is_empty(),
        "expected at least one outcome on this real ring-fused target: {outcome_smiles:?}"
    );
    // Correct chemistry for this SMIRKS is atom-conserving except for
    // one new heavy atom (the appended leaving-group Br): total heavy
    // atoms across the outcome's precursors should equal the target's
    // own heavy-atom count plus exactly one. The confirmed defect's
    // specific signature (verified 2026-08-24 against this exact
    // target: target has 45 heavy atoms, the broken outcome's two
    // precursors sum to 56 -- 10 atoms *more* than the chemically
    // correct 46) is duplication, not loss: the "bare" [N:1]
    // fragment's carry-through sweeps around the ring the *other*
    // way and re-collects atoms the declared Br-CH2-Ar fragment
    // already legitimately claims. A dropped-fragment defect (the
    // buchwald_hartwig_retro shape) would show as too *few* atoms
    // instead; asserting a strict excess pins this to the specific
    // duplication mechanism rather than any atom-count mismatch.
    let target_atoms = target.atom_count();
    let corrupted = outcomes.iter().any(|o| {
        let precursor_atoms: usize = o
            .iter()
            .map(|p| mol_from_smiles(&p.smiles).unwrap().atom_count())
            .sum();
        o.len() != 2 || precursor_atoms > target_atoms + 1
    });
    assert!(
        corrupted,
        "expected at least one outcome with either a dropped declared fragment or \
             atom-duplicating ring carry-through, got only complete two-fragment, \
             atom-conserving outcomes -- rule may have been fixed upstream, re-check \
             whether it's still correctly disabled: {outcome_smiles:?}"
    );
}

// Same v0.36.0 census flag and mechanism as n_benzylation_retro above,
// confirmed by direct apply_retro reproduction on a real target with a
// ring C-CH2-C=O bond (a glutarimide). This SMIRKS's RHS declares no
// new atoms (pure cleavage + tautomerization), so a correct outcome's
// precursors must have exactly the target's own heavy-atom count; the
// ring carry-through defect breaks that conservation.
#[test]
fn michael_retro_removed_from_default_rules() {
    let rules = default_rules();
    assert!(
        rules.iter().all(|r| r.name != "michael_retro"),
        "michael_retro must not be present in default_rules(): same ring-fused \
             atom-accounting defect as aryl_amine_retro/buchwald_hartwig_retro"
    );
}

#[test]
fn michael_retro_would_corrupt_a_ring_fused_target_if_re_enabled() {
    let target_smiles = "C(=O)N1C(=O)CC(N2C(C)c3c(c(C#N)cc(F)c3)C2=O)CC1=O";
    let target = mol_from_smiles(target_smiles).unwrap();
    let rule = rr(
        "michael_retro",
        "[C:1][CH2:2][C:3]=[O:4]>>[C:1].[CH2:2]=[C:3][OH:4]",
    );
    let outcomes = apply_retro(&target, &rule);
    let outcome_smiles: Vec<Vec<&str>> = outcomes
        .iter()
        .map(|o| o.iter().map(|p| p.smiles.as_str()).collect())
        .collect();
    assert!(
        !outcomes.is_empty(),
        "expected at least one outcome on this real ring-fused (glutarimide) target: \
             {outcome_smiles:?}"
    );
    // This SMIRKS's RHS declares no new atoms (pure cleavage +
    // tautomerization), so a correct outcome's precursors must sum to
    // exactly the target's own heavy-atom count. The confirmed
    // defect's specific signature (verified 2026-08-24 against this
    // exact target: target has 24 heavy atoms, both broken outcomes'
    // precursors sum to 30 -- 6 atoms *more* than the correct 24) is
    // duplication, same direction and same defect class as
    // n_benzylation_retro above (similar magnitude too: both ~25%
    // excess): the "bare" [C:1] fragment's carry-through sweeps
    // around the ring the other way and re-collects atoms the
    // declared enol fragment already claims. Asserting a strict
    // excess (not just any mismatch) pins this to that duplication
    // direction, though the exact BFS path wasn't traced atom-by-atom.
    let target_atoms = target.atom_count();
    let corrupted = outcomes.iter().any(|o| {
        let precursor_atoms: usize = o
            .iter()
            .map(|p| mol_from_smiles(&p.smiles).unwrap().atom_count())
            .sum();
        precursor_atoms > target_atoms
    });
    assert!(
        corrupted,
        "expected at least one outcome with atom-duplicating ring carry-through (more \
             heavy atoms across precursors than the target's own count), got only \
             atom-conserving outcomes -- rule may have been fixed upstream, re-check whether \
             it's still correctly disabled: {outcome_smiles:?}"
    );
}

// Guards the invariant `search::is_extracted_template` depends on: it
// discriminates hand-crafted rules from extracted templates purely by
// checking for an `"extracted_"` name prefix. (`RetroRule.template_id` is
// a reliable hand-crafted/extracted discriminator too -- `rule:` vs
// `smirks-sha256:` -- but `metadata_source`/`metadata_scope` tagging keeps
// using the name-prefix check unchanged, matching pre-template_id behavior.)
// If a hand-crafted rule ever used the `extracted_` prefix, it would be
// silently mis-tagged as having no metadata provenance.
#[test]
fn default_rule_names_never_use_extracted_prefix() {
    let rules = default_rules();
    for rule in &rules {
        assert!(
            !rule.name.starts_with("extracted_"),
            "hand-crafted rule {:?} must not use the extracted_ name prefix \
                 reserved for load_rules_from_file",
            rule.name
        );
    }
}

fn write_templates_file(dir: &std::path::Path, name: &str, content: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path.to_str().unwrap().to_string()
}

#[test]
fn template_id_stable_across_file_reordering() {
    let dir = std::env::temp_dir();
    let a = "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]";
    let b = "[NH2:1]-[c:2]>>O=[N+:1](-[O-])-[c:2]";
    let path1 = write_templates_file(
        &dir,
        "renkin_tid_order1.smi",
        &format!("{a}\t10\n{b}\t20\n"),
    );
    let path2 = write_templates_file(
        &dir,
        "renkin_tid_order2.smi",
        &format!("{b}\t20\n{a}\t10\n"),
    );
    let rules1 = load_rules_from_file(&path1);
    let rules2 = load_rules_from_file(&path2);
    let id_a_1 = rules1
        .iter()
        .find(|r| r.smirks == a)
        .unwrap()
        .template_id
        .clone();
    let id_a_2 = rules2
        .iter()
        .find(|r| r.smirks == a)
        .unwrap()
        .template_id
        .clone();
    assert_eq!(id_a_1, id_a_2, "template_id must not depend on line order");
    std::fs::remove_file(&path1).ok();
    std::fs::remove_file(&path2).ok();
}

#[test]
fn template_id_stable_when_count_changes() {
    let dir = std::env::temp_dir();
    let smirks = "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]";
    let path1 = write_templates_file(&dir, "renkin_tid_count1.smi", &format!("{smirks}\t1\n"));
    let path2 = write_templates_file(
        &dir,
        "renkin_tid_count2.smi",
        &format!("{smirks}\t999999\n"),
    );
    let id1 = load_rules_from_file(&path1)[0].template_id.clone();
    let id2 = load_rules_from_file(&path2)[0].template_id.clone();
    assert_eq!(id1, id2, "template_id must not depend on count");
    std::fs::remove_file(&path1).ok();
    std::fs::remove_file(&path2).ok();
}

#[test]
fn different_smirks_give_different_template_id() {
    let dir = std::env::temp_dir();
    let path = write_templates_file(
        &dir,
        "renkin_tid_distinct.smi",
        "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]\t1\n[NH2:1]-[c:2]>>O=[N+:1](-[O-])-[c:2]\t1\n",
    );
    let rules = load_rules_from_file(&path);
    assert_eq!(rules.len(), 2);
    assert_ne!(
        rules[0].template_id, rules[1].template_id,
        "different SMIRKS must produce different template_id"
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn extracted_template_id_uses_smirks_sha256_prefix() {
    let dir = std::env::temp_dir();
    let path = write_templates_file(
        &dir,
        "renkin_tid_prefix.smi",
        "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]\t1\n",
    );
    let rules = load_rules_from_file(&path);
    assert!(rules[0].template_id.starts_with("smirks-sha256:"));
    std::fs::remove_file(&path).ok();
}

#[test]
fn hand_crafted_rule_template_id_is_stable_rule_prefix() {
    let rules = default_rules();
    for rule in &rules {
        assert_eq!(
            rule.template_id,
            format!("rule:{}", rule.name),
            "hand-crafted rule {:?} must have template_id `rule:<name>`",
            rule.name
        );
    }
    // Stable across repeated calls (no hidden nondeterminism, e.g. hashing order).
    let rules_again = default_rules();
    for (r1, r2) in rules.iter().zip(rules_again.iter()) {
        assert_eq!(r1.template_id, r2.template_id);
    }
}

#[test]
fn default_rules_never_reduce_halobenzene_to_bare_benzene() {
    // Cl/I/F atoms present in a target must never be silently dropped
    // without a tracked reagent: no rule in default_rules() may turn
    // chlorobenzene/iodobenzene/fluorobenzene into a single-fragment
    // "benzene" precursor set — that's exactly the atom-loss bug these
    // three rules had (retro-applying them "explained" Ar-X as coming
    // from Ar-H with the halogen vanishing into nothing).
    let benzene_smi = canonical_smiles(&mol_from_smiles("c1ccccc1").unwrap());
    let rules = default_rules();
    for (name, smi) in [
        ("chlorobenzene", "Clc1ccccc1"),
        ("iodobenzene", "Ic1ccccc1"),
        ("fluorobenzene", "Fc1ccccc1"),
    ] {
        let mol = mol_from_smiles(smi).unwrap();
        for rule in &rules {
            for set in apply_retro(&mol, rule) {
                let is_bare_benzene = set.len() == 1
                    && canonical_smiles(&mol_from_smiles(&set[0].smiles).unwrap()) == benzene_smi;
                assert!(
                    !is_bare_benzene,
                    "{name}: rule '{}' must not reduce it to bare benzene with no tracked halogen precursor",
                    rule.name
                );
            }
        }
    }
}

#[test]
fn aryl_chloride_to_bromide_unaffected_by_halide_rule_removal() {
    // aryl_chloride_to_bromide is a different, atom-preserving rule
    // (halogen-for-halogen swap) and must keep firing exactly as before.
    let rules = default_rules();
    let rule = rules
        .iter()
        .find(|r| r.name == "aryl_chloride_to_bromide")
        .expect("aryl_chloride_to_bromide must still be in default_rules()");
    let mol = mol_from_smiles("Clc1ccccc1").unwrap();
    let results = apply_retro(&mol, rule);
    assert!(
        !results.is_empty(),
        "aryl_chloride_to_bromide must still fire on chlorobenzene"
    );
    let bromobenzene_smi = canonical_smiles(&mol_from_smiles("Brc1ccccc1").unwrap());
    let flat: Vec<_> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.as_str()))
        .collect();
    assert!(
        flat.iter().any(|s| *s == bromobenzene_smi),
        "products must include bromobenzene; got {flat:?}"
    );
}

#[test]
fn amide_cleavage_graph_gives_clean_two_fragments() {
    // Graph-based amide_cleavage must not produce BFS-leaked extra fragments.
    // Acetanilide: CC(=O)Nc1ccccc1 → acetic acid + aniline (exactly 2 fragments).
    let mol = mol_from_smiles("CC(=O)Nc1ccccc1").unwrap();
    let rule = rr("amide_cleavage", "");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "amide_cleavage must fire on acetanilide"
    );
    // Every candidate precursor set must contain exactly 2 fragments.
    for set in &results {
        assert_eq!(
            set.len(),
            2,
            "amide cleavage must yield exactly 2 fragments (no BFS leakage); got {:?}",
            set.iter().map(|p| p.smiles.as_str()).collect::<Vec<_>>()
        );
    }
    let acetic = canonical_smiles(&mol_from_smiles("CC(=O)O").unwrap());
    let aniline = canonical_smiles(&mol_from_smiles("Nc1ccccc1").unwrap());
    let flat: Vec<_> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.clone()))
        .collect();
    assert!(
        flat.contains(&acetic),
        "must include acetic acid; got {flat:?}"
    );
    assert!(
        flat.contains(&aniline),
        "must include aniline; got {flat:?}"
    );
}

#[test]
fn reductive_amination_retro_on_benzylamine() {
    let mol = mol_from_smiles("NCc1ccccc1").unwrap();
    let rule = rr("reductive_amination_retro", "[C:1][N:2]>>[C:1]=O.[N:2]");
    let results = apply_retro(&mol, &rule);
    assert!(
        !results.is_empty(),
        "reductive_amination_retro must fire on benzylamine"
    );
    let flat: Vec<_> = results
        .iter()
        .flat_map(|s| s.iter().map(|p| p.smiles.as_str()))
        .collect();
    assert!(
        flat.iter().any(|s| s.contains("=O") || s.contains("O=")),
        "products must include aldehyde/ketone; got {flat:?}"
    );
}

#[test]
fn split_fragments_memo_returns_identical_results_on_repeat() {
    // The per-thread fragment memo must be invisible: a cold call, a warm
    // call, and a rejected fragment (radical-like open aromatic chain) must
    // each give the same answer every time.
    let canonical = "CCO.c1ccccc1.cc";
    let cold = split_fragments_from_canonical(canonical);
    let warm = split_fragments_from_canonical(canonical);
    let cold_smiles: Vec<&str> = cold.iter().map(|p| p.smiles.as_str()).collect();
    let warm_smiles: Vec<&str> = warm.iter().map(|p| p.smiles.as_str()).collect();
    assert_eq!(cold_smiles, warm_smiles);
    assert_eq!(
        cold_smiles,
        ["C(C)O", "c1ccccc1"],
        "invalid `cc` must stay rejected"
    );
    for (c, w) in cold.iter().zip(&warm) {
        assert_eq!(canonical_smiles(&c.mol), canonical_smiles(&w.mol));
    }
}

#[test]
fn bridge_bonds_matches_per_bond_bfs() {
    for smiles in [
        "C",
        "CCO",
        "c1ccccc1",
        "c1ccc(-c2ccccc2)cc1",
        "c1ccc2ccccc2c1",
        "C1CC2(C1)CCC2",
        "C1CC2CCC1CC2",
        "C12C3C4C1C5C2C3C45",
        "CC(=O)Oc1ccccc1C(=O)O",
        "CC(C)Cc1ccc(cc1)C(C)C(=O)O",
        "Cn1cnc2c1c(=O)n(C)c(=O)n2C",
        "c1ccccc1CCc1ccncc1.OC(=O)C1CC1",
    ] {
        let mol = parse(smiles).unwrap();
        let bridges = bridge_bonds(&mol);
        for (a, _) in mol.atoms() {
            for (b, _) in mol.neighbors(a) {
                assert_eq!(
                    bridges.contains(&(a.0.min(b.0), a.0.max(b.0))),
                    is_bridge_bond(&mol, a, b),
                    "{smiles}: {}-{}",
                    a.0,
                    b.0
                );
            }
        }
    }
}
