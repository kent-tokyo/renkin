//! Dispatch to the selected search mode.

use super::args::SearchArgs;
use super::budgets::Budgets;
use super::filters::Filters;
use super::mode::SearchMode;
use super::output::{BeamDiversityRetryMeta, ElementAccountingRetryMeta};
use super::policies::Policies;
use anyhow::Result;
use renkin::chem_env;
use renkin::search::{self, SearchConfig};

pub(crate) struct CoverageModeMeta {
    pub(crate) selected_stage: &'static str,
    pub(crate) stage2_invoked: bool,
    pub(crate) stage1_timeout: bool,
    pub(crate) stage2_timeout: bool,
    pub(crate) stage1_elapsed_ms: f64,
    pub(crate) stage2_elapsed_ms: Option<f64>,
    pub(crate) total_elapsed_ms: f64,
    pub(crate) reranker_failures_summed: u64,
}

pub(crate) type SearchDispatchResult = (
    Vec<search::Route>,
    search::SearchStats,
    Option<CoverageModeMeta>,
    Option<ElementAccountingRetryMeta>,
    Option<BeamDiversityRetryMeta>,
    Option<renkin::recovery_mode::RecoveryAudit>,
);

/// What the selected search run produced.
pub(crate) struct Outcome {
    pub(crate) routes: Vec<search::Route>,
    pub(crate) stats: search::SearchStats,
    pub(crate) coverage_meta: Option<CoverageModeMeta>,
    pub(crate) element_accounting_retry_meta: Option<ElementAccountingRetryMeta>,
    pub(crate) beam_diversity_retry_meta: Option<BeamDiversityRetryMeta>,
    pub(crate) recovery_meta: Option<renkin::recovery_mode::RecoveryAudit>,
    pub(crate) standard_termination: Option<search::SearchTermination>,
    pub(crate) search_elapsed_ms: f64,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_search(
    args: &SearchArgs,
    target_smiles: &str,
    env: &chem_env::ChemEnv,
    rules: &[chem_env::RetroRule],
    config: &SearchConfig,
    search_mode: SearchMode,
    filters: &Filters,
    policies: &Policies,
    budgets: &Budgets,
) -> Result<Outcome> {
    let SearchArgs {
        coverage_templates_path,
        recovery_coverage_tier_paths,
        ..
    } = args.clone();
    let Filters {
        time_limit,
        coverage_timeout,
        coverage_beam_width,
        ..
    } = *filters;
    let Policies {
        element_accounting_retry,
        beam_diversity_retry,
        beam_diversity_slots,
        ..
    } = *policies;
    let Budgets {
        recovery_depth,
        recovery_beam_width,
        recovery_timeout,
        recovery_stage_policy,
        ..
    } = *budgets;
    // Built after all input loading so the budget covers the search itself,
    // matching AiZynthFinder's `time_limit` (search wall time only).
    let standard_control = match time_limit {
        Some(limit) => search::SearchControl::with_timeout(limit),
        None => search::SearchControl::unlimited(),
    };
    let mut standard_termination: Option<search::SearchTermination> = None;
    let search_started = std::time::Instant::now();
    let (
        routes,
        stats,
        coverage_meta,
        element_accounting_retry_meta,
        beam_diversity_retry_meta,
        recovery_meta,
    ): SearchDispatchResult = match search_mode {
        SearchMode::Standard => {
            if config.retro_generator.is_some()
                && !element_accounting_retry
                && !beam_diversity_retry
            {
                let result = search::find_routes_with_retro_generator_retry(
                    target_smiles,
                    env,
                    rules,
                    config,
                    &standard_control,
                )?;
                standard_termination = Some(result.selected.termination);
                let selected = result.selected;
                (selected.routes, selected.stats, None, None, None, None)
            } else if element_accounting_retry {
                let result = search::find_routes_with_element_accounting_retry(
                    target_smiles,
                    env,
                    rules,
                    config,
                    &standard_control,
                )?;
                standard_termination = Some(result.selected.termination);
                let invoked = result.initial.is_some();
                let source = result.initial.as_ref().unwrap_or(&result.selected);
                let meta = ElementAccountingRetryMeta {
                    invoked,
                    recovered_route: invoked && !result.selected.routes.is_empty(),
                    initial_nodes_expanded: source.stats.nodes_expanded,
                    initial_routes_rejected: source.stats.route_integrity.routes_rejected,
                    initial_unaccounted_target_element: source
                        .stats
                        .route_integrity
                        .unaccounted_target_element,
                };
                let selected = result.selected;
                (
                    selected.routes,
                    selected.stats,
                    None,
                    Some(meta),
                    None,
                    None,
                )
            } else if beam_diversity_retry {
                let result = search::find_routes_with_beam_diversity_retry(
                    target_smiles,
                    env,
                    rules,
                    config,
                    &standard_control,
                )?;
                standard_termination = Some(result.selected.termination);
                let invoked = result.initial.is_some();
                let source = result.initial.as_ref().unwrap_or(&result.selected);
                let meta = BeamDiversityRetryMeta {
                    invoked,
                    recovered_route: invoked && !result.selected.routes.is_empty(),
                    initial_nodes_expanded: source.stats.nodes_expanded,
                    initial_beam_limit_hit: source.stats.beam_limit_hit,
                };
                let selected = result.selected;
                (
                    selected.routes,
                    selected.stats,
                    None,
                    None,
                    Some(meta),
                    None,
                )
            } else {
                let result = search::find_routes_with_control(
                    target_smiles,
                    env,
                    rules,
                    config,
                    &standard_control,
                )?;
                standard_termination = Some(result.termination);
                (result.routes, result.stats, None, None, None, None)
            }
        }
        SearchMode::Coverage => {
            // Unsupported-combination and --coverage-templates-presence
            // validation already happened above, before this process did
            // any env/rules/scorer/ring-context loading -- only the
            // asset load itself (fail-loud on a bad path) remains here.
            let coverage_path = coverage_templates_path
                .as_deref()
                .expect("already validated above: SearchMode::Coverage implies Some");
            let coverage_rules = renkin::coverage_mode::load_coverage_rules(coverage_path)?;
            let result = renkin::coverage_mode::run_coverage_mode_with_stage2_beam(
                target_smiles,
                env,
                rules,
                config,
                &coverage_rules,
                coverage_timeout,
                coverage_beam_width,
            )?;
            let meta = CoverageModeMeta {
                selected_stage: match result.selected_stage {
                    renkin::coverage_mode::SelectedStage::Stage1 => "stage1",
                    renkin::coverage_mode::SelectedStage::Stage2 => "stage2",
                },
                stage2_invoked: result.stage2_invoked,
                stage1_timeout: result.stage1_timeout,
                stage2_timeout: result.stage2_timeout,
                stage1_elapsed_ms: result.stage1_elapsed_ms,
                stage2_elapsed_ms: result.stage2_elapsed_ms,
                total_elapsed_ms: result.total_elapsed_ms,
                reranker_failures_summed: result.reranker_failures,
            };
            (result.routes, result.stats, Some(meta), None, None, None)
        }
        SearchMode::Recovery => {
            let mut coverage_rule_tiers = Vec::with_capacity(
                recovery_coverage_tier_paths.len() + usize::from(coverage_templates_path.is_some()),
            );
            for path in &recovery_coverage_tier_paths {
                coverage_rule_tiers.push(renkin::coverage_mode::load_coverage_rules(path)?);
            }
            if let Some(path) = coverage_templates_path.as_deref() {
                coverage_rule_tiers.push(renkin::coverage_mode::load_coverage_rules(path)?);
            }
            let result = renkin::recovery_mode::run_recovery_mode(
                target_smiles,
                env,
                rules,
                config,
                &renkin::recovery_mode::RecoveryOptions {
                    stage_policy: recovery_stage_policy,
                    recovery_depth: recovery_depth
                        .expect("validated above: recovery mode has a recovery depth"),
                    beam_diversity_slots,
                    recovery_beam_width,
                    recovery_timeout,
                    coverage_rule_tiers,
                    coverage_timeout,
                    coverage_beam_width,
                },
            )?;
            let audit = result.audit;
            let selected = result.selected;
            (
                selected.routes,
                selected.stats,
                None,
                None,
                None,
                Some(audit),
            )
        }
    };
    let search_elapsed_ms = search_started.elapsed().as_secs_f64() * 1000.0;
    Ok(Outcome {
        routes,
        stats,
        coverage_meta,
        element_accounting_retry_meta,
        beam_diversity_retry_meta,
        recovery_meta,
        standard_termination,
        search_elapsed_ms,
    })
}
