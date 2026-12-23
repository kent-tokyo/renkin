//! Public entry points and retry wrappers.

use super::*;

/// Run the native search first and augment only an unsuccessful, completed
/// target with direct-generator proposals. This is intentionally separate
/// from `SearchConfig::retro_generator`'s low-level augmentation seam so the
/// caller can choose a regression-safe staged policy.
pub fn find_routes_with_retro_generator_retry(
    target_smiles: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    config: &SearchConfig,
    control: &SearchControl,
) -> Result<RetroGeneratorRetryRunResult> {
    if config.retro_generator.is_none() {
        return Ok(RetroGeneratorRetryRunResult {
            selected: find_routes_with_control(target_smiles, env, rules, config, control)?,
            initial: None,
        });
    }
    let prepared_rules = crate::chem_env::PreparedRuleSet::new(rules);
    let mut native_config = config.clone();
    native_config.retro_generator = None;
    let initial = find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        &native_config,
        control,
        &prepared_rules,
        None,
    )?;
    if !initial.routes.is_empty()
        || initial.termination != SearchTermination::Completed
        || initial.stats.expansion_limit_reached
        || initial.stats.tree_size_limit_reached
    {
        return Ok(RetroGeneratorRetryRunResult {
            selected: initial,
            initial: None,
        });
    }
    let retry = find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        &{
            let mut staged_config = config.clone();
            if staged_config.retro_generator_slots == 0 && staged_config.beam_width > 0 {
                staged_config.retro_generator_slots = (staged_config.beam_width / 5).max(1);
            }
            staged_config
        },
        control,
        &prepared_rules,
        None,
    )?;
    Ok(RetroGeneratorRetryRunResult {
        selected: retry,
        initial: Some(initial),
    })
}

/// Same search as [`find_routes`], with an explicit cooperative-cancellation
/// budget (`control`). [`find_routes`] is a thin wrapper over this function
/// using [`SearchControl::unlimited`] -- this is the one place the frontier
/// loop actually lives; there is no separate/duplicated search
/// implementation for the timed and untimed paths.
pub fn find_routes_with_control(
    target_smiles: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    config: &SearchConfig,
    control: &SearchControl,
) -> Result<SearchRunResult> {
    let prepared_rules = crate::chem_env::PreparedRuleSet::new(rules);
    find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        config,
        control,
        &prepared_rules,
        None,
    )
}

/// Run the normal search first and retry with strict candidate-time element
/// accounting only after a concrete integrity rejection proves it useful.
///
/// This preserves the normal fast path for successful and genuinely-unsolved
/// targets. The caller's `element_accounting_policy` is intentionally ignored:
/// pass 1 is always [`ElementAccountingGatePolicy::Off`] and the conditional
/// pass 2 is always [`ElementAccountingGatePolicy::Gated`]. Every other search
/// setting is preserved. A retry is never started after cooperative deadline
/// termination.
pub fn find_routes_with_element_accounting_retry(
    target_smiles: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    config: &SearchConfig,
    control: &SearchControl,
) -> Result<ElementAccountingRetryRunResult> {
    let prepared_rules = crate::chem_env::PreparedRuleSet::new(rules);
    let mut initial_config = config.clone();
    initial_config.element_accounting_policy = ElementAccountingGatePolicy::Off;
    let initial = find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        &initial_config,
        control,
        &prepared_rules,
        None,
    )?;

    let should_retry = initial.routes.is_empty()
        && initial.termination == SearchTermination::Completed
        && !initial.stats.expansion_limit_reached
        && !initial.stats.tree_size_limit_reached
        && initial.stats.route_integrity.unaccounted_target_element > 0;
    if !should_retry {
        return Ok(ElementAccountingRetryRunResult {
            selected: initial,
            initial: None,
        });
    }

    let mut retry_config = config.clone();
    retry_config.element_accounting_policy = ElementAccountingGatePolicy::Gated;
    let retry = find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        &retry_config,
        control,
        &prepared_rules,
        None,
    )?;
    Ok(ElementAccountingRetryRunResult {
        selected: retry,
        initial: Some(initial),
    })
}

/// Run score-only search first and retry with a diversity-reserved beam only
/// after a completed, unsuccessful run demonstrably hit the beam limit.
///
/// The caller's `beam_diversity_policy` is intentionally ignored: pass 1 is
/// always [`BeamDiversityPolicy::Off`] and the conditional pass 2 is always
/// [`BeamDiversityPolicy::Active`]. `beam_diversity_slots` and every other
/// search setting are preserved. A zero-width (unlimited) beam, zero reserved
/// slots, or cooperative deadline termination cannot trigger a retry.
pub fn find_routes_with_beam_diversity_retry(
    target_smiles: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    config: &SearchConfig,
    control: &SearchControl,
) -> Result<BeamDiversityRetryRunResult> {
    let prepared_rules = crate::chem_env::PreparedRuleSet::new(rules);
    let mut initial_config = config.clone();
    initial_config.beam_diversity_policy = BeamDiversityPolicy::Off;
    let initial = find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        &initial_config,
        control,
        &prepared_rules,
        None,
    )?;

    let should_retry = initial.routes.is_empty()
        && initial.termination == SearchTermination::Completed
        && !initial.stats.expansion_limit_reached
        && !initial.stats.tree_size_limit_reached
        && initial.stats.beam_limit_hit
        && config.beam_width > 0
        && config.beam_diversity_slots > 0;
    if !should_retry {
        return Ok(BeamDiversityRetryRunResult {
            selected: initial,
            initial: None,
        });
    }

    let mut retry_config = config.clone();
    retry_config.beam_diversity_policy = BeamDiversityPolicy::Active;
    let retry = find_routes_with_control_prepared(
        target_smiles,
        env,
        rules,
        &retry_config,
        control,
        &prepared_rules,
        None,
    )?;
    Ok(BeamDiversityRetryRunResult {
        selected: retry,
        initial: Some(initial),
    })
}
