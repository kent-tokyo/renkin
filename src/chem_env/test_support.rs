//! Assertions shared with other modules' tests.

use super::*;

/// Assert that a formerly malformed raw product is now rejected by chematic
/// before RENKIN can inspect it. Kept test-only: production never turns a
/// rejected match into a route or treats rejection diagnostics as products.
pub(crate) fn assert_native_rejection(
    smirks: &str,
    target: &Molecule,
    reason: chematic::rxn::ProductRejectionReason,
) -> usize {
    let detailed = chematic::rxn::run_reactants_traced_with_rejection_diagnostics(
        smirks,
        &[target],
        &chematic::rxn::ReactionTransformLimits::default(),
    )
    .expect("diagnostic reaction replay");
    let counts = detailed.report.diagnostics;
    assert!(
        counts.accepted_matches > 0,
        "fixture no longer matches the target"
    );
    assert!(
        detailed.report.products.is_empty(),
        "unsafe products escaped native sanitization"
    );
    assert_eq!(counts.applied_products, 0);
    assert_eq!(counts.valence_rejected_matches, counts.accepted_matches);
    assert_eq!(
        detailed.rejection_diagnostics.len(),
        counts.accepted_matches
    );
    assert!(
        detailed
            .rejection_diagnostics
            .iter()
            .all(|set| set.iter().any(|d| d.reason == Some(reason))),
        "expected {reason:?}, got {:?}",
        detailed.rejection_diagnostics
    );
    counts.accepted_matches
}

pub(crate) fn assert_native_no_match(smirks: &str, target: &Molecule) {
    let report = chematic::rxn::run_reactants_with_diagnostics(
        smirks,
        &[target],
        &chematic::rxn::ReactionTransformLimits::default(),
    )
    .expect("diagnostic reaction replay");
    assert!(report.products.is_empty());
    assert_eq!(report.diagnostics.accepted_matches, 0);
    assert_eq!(report.diagnostics.valence_rejected_matches, 0);
}
