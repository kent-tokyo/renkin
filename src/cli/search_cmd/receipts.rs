//! Post-search receipts and warnings.

use super::args::SearchArgs;
use super::execute::Outcome;
use super::filters::Filters;
use crate::cli::constraints::{ConstraintSpec, apply_constraints};
use crate::cli::search_cmd::output::BannedMoleculesReceipt;
use crate::cli::search_cmd::output::BranchingReceipt;
use crate::cli::search_cmd::output::FirstRouteReceipt;
use crate::cli::search_cmd::output::PriorityReceipt;
use crate::cli::search_cmd::output::SmallMoleculeTerminalReceipt;
use crate::cli::search_cmd::output::TreeSizeReceipt;
use anyhow::Result;
use renkin::chem_env;
use renkin::search::{self, SearchConfig};

/// Optional per-flag receipts attached to JSON output.
pub(crate) struct Receipts {
    pub(crate) report_termination: bool,
    pub(crate) termination_label: Option<&'static str>,
    pub(crate) first_route_receipt: Option<FirstRouteReceipt>,
    pub(crate) search_stats_receipt: Option<serde_json::Value>,
    pub(crate) small_terminal_receipt: Option<SmallMoleculeTerminalReceipt>,
    pub(crate) tree_size_receipt: Option<TreeSizeReceipt>,
    pub(crate) priority_receipt: Option<PriorityReceipt>,
    pub(crate) branching_receipt: Option<BranchingReceipt>,
    pub(crate) banned_receipt: Option<BannedMoleculesReceipt>,
}

/// Apply the constraint backstop, emit budget warnings and build receipts.
pub(crate) fn build_receipts(
    args: &SearchArgs,
    env: &chem_env::ChemEnv,
    rules: &[chem_env::RetroRule],
    config: &SearchConfig,
    filters: &Filters,
    constraints: &ConstraintSpec,
    outcome: &mut Outcome,
) -> Result<Receipts> {
    let SearchArgs {
        max_expansions,
        first_route_stats,
        max_branching,
        small_molecule_terminal,
        max_tree_size,
        search_stats,
        ..
    } = args.clone();
    let Filters {
        time_limit,
        priority_templates,
        banned_molecules,
        ..
    } = filters;
    let Outcome {
        routes,
        stats,
        standard_termination,
        search_elapsed_ms,
        ..
    } = outcome;
    let (standard_termination, search_elapsed_ms) = (*standard_termination, *search_elapsed_ms);
    apply_constraints(routes, constraints);
    if standard_termination == Some(search::SearchTermination::DeadlineExceeded) {
        eprintln!(
            "warning: --time-limit-secs budget exhausted; returning the {} route(s) found \
             before the deadline",
            routes.len()
        );
    }
    if stats.tree_size_limit_reached {
        eprintln!(
            "warning: --max-tree-size limit reached; returning the {} route(s) found before \
             the limit",
            routes.len()
        );
    }
    if stats.expansion_limit_reached {
        eprintln!(
            "warning: --max-expansions budget exhausted; returning the {} route(s) found \
             before the limit",
            routes.len()
        );
    }
    let report_termination =
        time_limit.is_some() || max_expansions.is_some() || max_tree_size.is_some();
    let termination_label: Option<&'static str> =
        standard_termination.map(|termination| match termination {
            _ if stats.expansion_limit_reached => "expansion_limit_reached",
            _ if stats.tree_size_limit_reached => "tree_size_limit_reached",
            search::SearchTermination::Completed => "completed",
            search::SearchTermination::DeadlineExceeded => "deadline_exceeded",
        });
    let first_route_receipt = first_route_stats.then(|| FirstRouteReceipt::from_stats(stats));
    let search_stats_receipt: Option<serde_json::Value> = if search_stats {
        // SynPlanner Tree.report()/TreeStats parity: the full deterministic
        // SearchStats (minus the bulky crowd-out block, which stays behind
        // --search-diagnostics) plus tree size and wall time.
        let mut value = serde_json::to_value(&stats)?;
        if let Some(object) = value.as_object_mut() {
            object.remove("crowd_out");
            object.insert("nodes_generated".into(), stats.nodes_generated.into());
            object.insert("search_elapsed_ms".into(), search_elapsed_ms.into());
            object.insert("routes_returned".into(), routes.len().into());
            object.insert("strategy".into(), config.strategy_name().into());
            // Which stock this run actually used (count + order-independent
            // hash), next to what the default would have been, so a result is
            // reproducible without guessing the install-dependent default.
            let mut stock = renkin::default_stock::env_identity(env);
            if let Some(stock) = stock.as_object_mut() {
                stock.insert(
                    "default_stock".into(),
                    renkin::default_stock::describe_default(),
                );
            }
            object.insert("stock".into(), stock);
            if let Some(label) = termination_label {
                object.insert("termination".into(), label.into());
            }
        }
        Some(value)
    } else {
        None
    };
    let small_terminal_receipt = small_molecule_terminal
        .map(|max_heavy_atoms| SmallMoleculeTerminalReceipt::build(env, max_heavy_atoms, routes));
    let tree_size_receipt = max_tree_size.map(|limit| TreeSizeReceipt {
        limit,
        reached: stats.tree_size_limit_reached,
        nodes_generated: stats.nodes_generated,
    });
    let priority_receipt = priority_templates.as_ref().map(|names| {
        let mut unknown: Vec<String> = names
            .iter()
            .filter(|name| {
                !rules
                    .iter()
                    .any(|r| r.template_id == **name || r.name == **name)
            })
            .cloned()
            .collect();
        unknown.sort();
        PriorityReceipt {
            count: names.len(),
            unknown,
            candidates_promoted: stats.priority_candidates_promoted,
        }
    });
    if let Some(ref receipt) = priority_receipt
        && !receipt.unknown.is_empty()
    {
        eprintln!(
            "warning: {} priority name(s) match no loaded rule or template: {}",
            receipt.unknown.len(),
            receipt.unknown.join(", ")
        );
    }
    let branching_receipt = max_branching.map(|limit| BranchingReceipt {
        limit,
        candidates_pruned: stats.branching_pruned_candidates,
    });
    let banned_receipt = banned_molecules.as_ref().map(|set| BannedMoleculesReceipt {
        count: set.len(),
        candidates_removed: stats.banned_precursor_candidates,
    });

    Ok(Receipts {
        report_termination,
        termination_label,
        first_route_receipt,
        search_stats_receipt,
        small_terminal_receipt,
        tree_size_receipt,
        priority_receipt,
        branching_receipt,
        banned_receipt,
    })
}
