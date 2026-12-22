//! The root `renkin --target ...` search command.

use crate::cli::search_cmd::args::SearchArgs;
use anyhow::Result;
use renkin::ring_context;
use renkin::search::SearchConfig;

mod args;
mod budgets;
mod execute;
mod filters;
mod inputs;
mod mode;
mod models;
pub(crate) mod output;
mod policies;
mod receipts;
mod render;
mod ring;

/// Parse and execute the legacy root search command. Subcommands are
/// dispatched in [`super::run`] so this function has one coherent public grammar.
pub(crate) fn run_search_cli(argv: &[String]) -> Result<()> {
    let (mut args, target_smiles) = args::SearchArgs::parse(argv)?;
    let requested_search_profile = args.search_profile_arg.clone();
    let search_mode = mode::resolve_mode(&mut args)?;
    mode::apply_rule_set(&mut args)?;
    let filters = filters::resolve_filters(&args, &target_smiles, search_mode)?;
    let inputs::Inputs {
        env,
        rules,
        rules_for_selector,
        bb_price_map,
        template_metadata,
        stock_price_filter,
    } = inputs::load_inputs(&args)?;
    let models = models::load_models(&args, &env, &rules, &rules_for_selector)?;
    let ring_context_config = ring::resolve_ring_context(&args, &rules)?;
    let policies = policies::resolve_policies(&args)?;
    let budgets = budgets::resolve_budgets(
        &mut args,
        search_mode,
        &policies.constraints,
        policies.beam_diversity_slots,
        requested_search_profile,
    )?;
    let config = build_config(
        &args,
        bb_price_map,
        template_metadata,
        models,
        ring_context_config,
        &filters,
        &policies,
        &budgets,
    );
    let mut outcome = execute::execute_search(
        &args,
        &target_smiles,
        &env,
        &rules,
        &config,
        search_mode,
        &filters,
        &policies,
        &budgets,
    )?;
    let receipts = receipts::build_receipts(
        &args,
        &env,
        &rules,
        &config,
        &filters,
        &policies.constraints,
        &mut outcome,
    )?;
    render::render(
        &args,
        render::Rendered {
            target_smiles,
            env: &env,
            config: &config,
            time_limit: filters.time_limit,
            search_profile_metadata: budgets.search_profile_metadata,
            stock_price_filter,
            outcome,
            receipts,
        },
    )
}

// ..Default::default() is needed when nn-scoring feature is enabled (adds nn_scorer field).
// When the feature is off, all fields are explicit, making the spread redundant — suppress lint.
#[allow(clippy::needless_update, clippy::too_many_arguments)]
fn build_config(
    args: &args::SearchArgs,
    bb_price_map: Option<std::collections::HashMap<String, f64>>,
    template_metadata: Option<renkin::evidence::TemplateMetadataFile>,
    models: models::Models,
    ring_context_config: ring_context::RingContextConfig,
    filters: &filters::Filters,
    policies: &policies::Policies,
    budgets: &budgets::Budgets,
) -> SearchConfig {
    let SearchArgs {
        max_routes,
        beam_width,
        verbose,
        candidate_trace_limit,
        bond_index,
        max_expansions,
        max_branching,
        max_tree_size,
        exclude_target_from_stock,
        ..
    } = args.clone();
    let models::Models {
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            nn_scorer: nn_scorer_for_search,
        reranker,
        reaction_prior,
        value_estimator,
        retro_generator,
    } = models;
    let filters::Filters {
        priority_templates,
        banned_molecules,
        ..
    } = filters;
    let policies::Policies {
        spectator_bond_policy,
        element_accounting_policy,
        beam_diversity_policy,
        beam_diversity_slots,
        retro_generator_slots,
        constraints,
        ..
    } = policies;
    let (spectator_bond_policy, element_accounting_policy, beam_diversity_policy) = (
        *spectator_bond_policy,
        *element_accounting_policy,
        *beam_diversity_policy,
    );
    let (beam_diversity_slots, retro_generator_slots) =
        (*beam_diversity_slots, *retro_generator_slots);
    let budgets::Budgets {
        eff_depth,
        avoid_mask,
        require_mask,
        ..
    } = *budgets;

    SearchConfig {
        max_depth: eff_depth,
        max_routes,
        beam_width,
        forbidden_elements: avoid_mask,
        required_element_present: require_mask,
        verbose,
        bond_index,
        bb_price_map,
        template_metadata: template_metadata.map(|tm| tm.templates),
        value_estimator,
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
        nn_scorer: nn_scorer_for_search,
        ring_context: ring_context_config,
        candidate_trace_cap: candidate_trace_limit,
        reranker,
        reaction_prior,
        retro_generator,
        retro_generator_slots,
        spectator_bond_policy,
        element_accounting_policy,
        beam_diversity_policy,
        beam_diversity_slots,
        exclude_target_from_stock,
        max_expansions,
        banned_molecules: banned_molecules.clone().map(std::sync::Arc::new),
        max_branching,
        max_tree_size,
        priority_templates: priority_templates.clone().map(std::sync::Arc::new),
        // Issue #296: the route policy goes into the search, so a rejected
        // complete route is replaced by continued search instead of
        // shrinking the result set. `apply_constraints` below stays as a
        // backstop (it removes nothing for standard-mode runs) and still
        // applies the ordering-only `prefer_reaction_families` clause.
        route_constraints: constraints.to_route_constraints(),
        ..Default::default()
    }
}
