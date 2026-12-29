//! Forward validation of retrosynthetic routes.

use super::*;

/// Validate each step in a retrosynthetic route using forward reaction prediction.
///
/// For each step, applies forward prediction to the step's precursors
/// **exactly once** (a single [`predict_products_detailed`] call, not one
/// for `verified` and a separate one for `top_predictions`) and checks
/// whether the canonical SMILES of the step's target appears among any
/// candidate's products. `verified` is computed over the full
/// (untruncated) candidate set -- so the outcome a target actually appears
/// in can never be hidden by an arbitrary display cap. This is a behavior
/// change from versions prior to this fix, which computed `verified` only
/// over an already-`--max-results`-truncated list; a route step that was
/// previously `verified: false` purely because its matching template fell
/// outside the top 5 will now correctly read `verified: true`.
/// `top_predictions` remains the same capped, legacy-shaped list as before.
pub fn validate_route(route: &Route, rules: &[RetroRule]) -> Result<Vec<StepValidation>> {
    let mut validations = Vec::with_capacity(route.steps.len());

    for (i, step) in route.steps.iter().enumerate() {
        let reactant_refs: Vec<&str> = step.precursors.iter().map(|s| s.as_str()).collect();

        let full_config = ForwardPredictConfig {
            max_results: usize::MAX,
            ..Default::default()
        };
        let report = predict_products_detailed(&reactant_refs, rules, &full_config)?;

        let target_canon = mol_from_smiles(&step.target)
            .ok()
            .map(|m| canonical_smiles(&m))
            .unwrap_or_else(|| step.target.clone());

        let verified = report
            .candidates
            .iter()
            .any(|c| c.products.contains(&target_canon));

        let top_predictions = legacy_predictions_from_report(&report, 5);

        validations.push(StepValidation {
            step_index: i,
            target: step.target.clone(),
            verified,
            top_predictions,
        });
    }

    Ok(validations)
}
