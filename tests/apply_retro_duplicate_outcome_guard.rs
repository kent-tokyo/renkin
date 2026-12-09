//! Guard against the v1.0.13 -> v1.0.14 search-speed regression.
//!
//! chematic deliberately does not uniquify reaction matches by target atom
//! set (swapping template atoms may produce distinct products), and from
//! chematic 1.0.31 it also preserves different atom-map orientations over the
//! same atom set. Both are correct, and both mean `run_reactants` can hand
//! RENKIN several product sets that are the *same product graphs*. Deriving
//! precursors from each of them separately is what made search ~52% slower
//! for byte-identical routes: on the fixed 100-target corpus, pre-dedup
//! candidates rose from 99,259 to 171,002 while the selected routes and the
//! expanded-node count (1,895) did not move at all.
//!
//! These tests pin the two halves of the fix that must both stay true:
//! duplicate product sets cost nothing beyond recognizing them, and product
//! sets that differ -- including only in stereochemistry -- all survive.
//! They assert counts, never wall-clock time, so they are deterministic on
//! any machine.

use chematic::rxn::run_reactants;
use chematic::smiles::canonical_smiles;
use renkin::chem_env::{RetroRule, apply_retro, load_rules_from_content, mol_from_smiles};
use renkin::search::{SearchConfig, find_routes};

/// Distinct product sets chematic returned for `smirks` on `target`, keyed
/// the way two outcomes are genuinely indistinguishable: by the canonical
/// SMILES of every product in the set.
fn distinct_product_sets(target: &str, smirks: &str) -> (usize, usize) {
    let mol = mol_from_smiles(target).expect("target must parse");
    let raw = run_reactants(smirks, &[&mol]).expect("template must apply");
    let mut keys: Vec<Vec<String>> = raw
        .iter()
        .map(|set| set.iter().map(canonical_smiles).collect())
        .collect();
    let total = keys.len();
    keys.sort();
    keys.dedup();
    (total, keys.len())
}

fn rule_from_smirks(smirks: &str) -> RetroRule {
    let rules = load_rules_from_content(&format!("{smirks}\t1000\n"));
    assert_eq!(rules.len(), 1, "one SMIRKS line must load as one rule");
    rules.into_iter().next().unwrap()
}

#[test]
fn apply_retro_derives_precursors_once_per_distinct_product_set() {
    // N-acyl amide cleavage on a 2-aminobenzamide: the pyrrolidine nitrogen's
    // two ring carbons are interchangeable, so chematic reports the match
    // more than once. Every one of those matches builds the same two product
    // graphs, so there is exactly one real disconnection here.
    let target = "Nc1ccccc1C(=O)N1CCCC1";
    let smirks =
        "[C:4]-[N:5](-[C:1](=[O:2])-[c:3])-[C:6]>>O-[C:1](=[O:2])-[c:3].[C:4]-[NH:5]-[C:6]";
    let (raw_sets, distinct) = distinct_product_sets(target, smirks);
    assert_eq!(
        distinct, 1,
        "this target/template pair has exactly one distinct product set \
         (got {distinct} from {raw_sets} raw sets) -- if chematic's product \
         graphs genuinely changed, re-derive this fixture rather than \
         relaxing the assertion below"
    );

    let mol = mol_from_smiles(target).unwrap();
    let outcomes = apply_retro(&mol, &rule_from_smirks(smirks));
    assert_eq!(
        outcomes.len(),
        distinct,
        "apply_retro must derive precursors once per distinct product set, \
         not once per raw match ({raw_sets} raw sets here)"
    );
}

#[test]
fn apply_retro_keeps_every_distinct_product_set_including_stereochemistry() {
    // Aromatic chlorination retro on benzyl alaninate: ortho/meta/para are
    // three genuinely different products, and the alanine stereocentre must
    // survive all three. chematic reports ten matches for them, so this is
    // the case that proves the dedup keys on the product graphs and not on
    // the matched atom set.
    let target = "C[C@H](N)C(=O)OCc1ccccc1";
    let smirks = "[c:2]:[cH:1]:[c:3]>>Cl-[c:1](:[c:2]):[c:3]";
    let (raw_sets, distinct) = distinct_product_sets(target, smirks);
    assert!(
        raw_sets > distinct && distinct == 3,
        "fixture expects three distinct products from more than three raw \
         matches, got {distinct} from {raw_sets}"
    );

    let mol = mol_from_smiles(target).unwrap();
    let outcomes = apply_retro(&mol, &rule_from_smirks(smirks));
    assert_eq!(
        outcomes.len(),
        distinct,
        "every distinct product set must still produce its own outcome"
    );
    for outcome in &outcomes {
        assert!(
            outcome.iter().any(|p| p.smiles.contains('@')),
            "the target's stereocentre must survive into the precursors: {:?}",
            outcome.iter().map(|p| &p.smiles).collect::<Vec<_>>()
        );
    }
    let mut signatures: Vec<Vec<String>> = outcomes
        .iter()
        .map(|o| {
            let mut s: Vec<String> = o.iter().map(|p| p.smiles.clone()).collect();
            s.sort();
            s
        })
        .collect();
    signatures.sort();
    let before = signatures.len();
    signatures.dedup();
    assert_eq!(
        signatures.len(),
        before,
        "no two surviving outcomes may carry the same precursor set"
    );
}

/// Search-level ceiling on the work that reaches candidate dedup. This is
/// the number that moved (99,259 -> 171,002 over the 100-target corpus)
/// while the routes stayed byte-identical, so it is the one a future change
/// could inflate again without any test noticing.
#[test]
fn search_candidate_generation_stays_below_duplicate_regression_ceiling() {
    let env = renkin::chem_env::ChemEnv::load("data/building_blocks.smi")
        .expect("checked-in stock must load");
    let mut rules = renkin::chem_env::default_rules();
    let extracted = renkin::chem_env::load_rules_from_file("data/templates_extracted_500.smi");
    assert!(
        extracted.len() > 400,
        "guard needs the checked-in 500-template corpus, loaded {}",
        extracted.len()
    );
    rules.extend(extracted);

    let config = SearchConfig {
        max_depth: 3,
        max_routes: 1,
        beam_width: 50,
        max_expansions: Some(10),
        timing_diagnostics: false,
        // Pinned: the ring-context gate changes which matches survive, so a
        // default change must not silently move this ceiling.
        ring_context: renkin::ring_context::RingContextConfig::Disabled,
        ..Default::default()
    };
    let (_routes, stats) = find_routes("Nc1ccccc1C(=O)N1CCCC1", &env, &rules, &config)
        .expect("fixed target must search cleanly");

    let before = stats.crowd_out.candidates_generated_before_dedup;
    let after = stats.crowd_out.candidates_after_cross_template_dedup;
    assert!(after > 0, "fixture must generate candidates at all");
    // Measured at 113 raw / 84 surviving (1.35x) with the fix in place; the
    // same fixture gave 239 raw for the same 84 surviving (2.85x) before it.
    // A ceiling of 1.8x leaves room for genuinely new distinct candidates
    // while still failing if per-match re-processing comes back.
    let ratio = before as f64 / after as f64;
    eprintln!("candidates: {before} raw / {after} surviving ({ratio:.2}x)");
    assert!(
        ratio < 1.8,
        "candidate generation produced {before} raw candidates for {after} \
         surviving ones ({ratio:.2}x). Duplicate product sets are being \
         re-processed again -- see apply_retro's product-set dedup."
    );
}
