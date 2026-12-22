//! Route output formats.

use super::args::SearchArgs;
use super::execute::Outcome;
use super::receipts::Receipts;
use crate::cli::objectives::{pareto_front_indices, parse_objectives, tradeoff_label};
use crate::cli::search_cmd::output::Output;
use crate::cli::search_cmd::output::SearchProfileMetadata;
use crate::cli::search_cmd::output::StockPriceFilterReceipt;
use anyhow::Result;
use renkin::chem_env;
use renkin::display;
use renkin::search::{self, SearchConfig};

/// Everything `render` needs besides the parsed arguments.
pub(crate) struct Rendered<'a> {
    pub(crate) target_smiles: String,
    pub(crate) env: &'a chem_env::ChemEnv,
    pub(crate) config: &'a SearchConfig,
    pub(crate) time_limit: Option<std::time::Duration>,
    pub(crate) search_profile_metadata: Option<SearchProfileMetadata>,
    pub(crate) stock_price_filter: Option<StockPriceFilterReceipt>,
    pub(crate) outcome: Outcome,
    pub(crate) receipts: Receipts,
}

/// Print the routes in the requested `--format`.
pub(crate) fn render(args: &SearchArgs, run: Rendered<'_>) -> Result<()> {
    let SearchArgs {
        max_depth,
        format,
        search_diagnostics,
        objectives_spec,
        max_expansions,
        route_diversity,
        diversity_radius,
        exclude_target_from_stock,
        cluster,
        n_clusters,
        max_clusters,
        ..
    } = args.clone();
    let Rendered {
        target_smiles,
        env,
        config,
        time_limit,
        search_profile_metadata,
        stock_price_filter,
        outcome,
        receipts,
    } = run;
    let Outcome {
        routes,
        stats,
        coverage_meta,
        element_accounting_retry_meta,
        beam_diversity_retry_meta,
        recovery_meta,
        ..
    } = outcome;
    let Receipts {
        report_termination,
        termination_label,
        first_route_receipt,
        search_stats_receipt,
        small_terminal_receipt,
        tree_size_receipt,
        priority_receipt,
        branching_receipt,
        banned_receipt,
    } = receipts;

    match format.as_str() {
        "tree" => {
            println!("Target: {target_smiles}");
            println!("Routes found: {}\n", routes.len());
            for (i, route) in routes.iter().enumerate() {
                print!(
                    "{}",
                    display::format_route_tree(route, &target_smiles, i + 1)
                );
                println!();
            }
        }
        "mermaid" => {
            for (i, route) in routes.iter().enumerate() {
                println!(
                    "{}",
                    display::format_route_mermaid(route, &target_smiles, i + 1)
                );
            }
        }
        "explain" => {
            for (i, route) in routes.iter().enumerate() {
                print!("{}", display::explain_route(route, &target_smiles, i + 1));
            }
        }
        "compare" | "table" => {
            println!("{}", display::format_route_table(&routes));
        }
        "html" => {
            #[cfg(feature = "depict")]
            {
                print!(
                    "{}",
                    renkin::report::routes_html_report(&target_smiles, &routes, Some(env))
                );
            }
            #[cfg(not(feature = "depict"))]
            bail!("--format html requires a build with the `depict` feature (on by default)");
        }
        "synplanner" => {
            // SynPlanner `write_routes_json` shape: {"<route_id>": RouteNode}.
            let export =
                renkin::bridge::synplanner::routes_to_synplanner_export(&routes, &target_smiles);
            println!("{}", serde_json::to_string_pretty(&export)?);
        }
        "aizynth" | "aizynthfinder" => {
            // Same top-level shape as `aizynthcli --output trees.json`: a
            // JSON array of ReactionTree dicts (empty when nothing solved).
            let trees: Vec<serde_json::Value> = routes
                .iter()
                .map(|route| {
                    renkin::bridge::aizynthfinder::route_to_aizynthfinder_tree(
                        route,
                        &target_smiles,
                    )
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&trees)?);
        }
        "compare-json" => {
            #[derive(serde::Serialize)]
            struct RouteCompare {
                route_num: usize,
                steps: usize,
                depth: u32,
                confidence: f64,
                success_probability: f64,
                route_cost: f64,
                convergency: f64,
                families: Vec<String>,
            }
            let rows: Vec<RouteCompare> = routes
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut families: Vec<String> = Vec::new();
                    for step in &r.steps {
                        if let Some(f) = step.reaction_family.as_deref()
                            && !families.iter().any(|x| x == f)
                        {
                            families.push(f.to_string());
                        }
                    }
                    RouteCompare {
                        route_num: i + 1,
                        steps: r.steps.len(),
                        depth: r.depth,
                        confidence: r.confidence,
                        success_probability: r.success_probability,
                        route_cost: r.route_cost,
                        convergency: r.convergency,
                        families,
                    }
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&rows)?);
        }
        "pareto" => {
            let objs = parse_objectives(&objectives_spec);
            let front = pareto_front_indices(&routes, &objs);
            let obj_labels: Vec<String> = objs
                .iter()
                .map(|(f, d)| format!("{}:{}", f.as_str(), d.as_str()))
                .collect();
            #[derive(serde::Serialize)]
            struct ParetoRoute {
                route_num: usize,
                route_cost: f64,
                success_probability: f64,
                steps: usize,
                depth: u32,
                confidence: f64,
                convergency: f64,
                #[serde(skip_serializing_if = "Option::is_none")]
                tradeoff: Option<String>,
            }
            let front_routes: Vec<ParetoRoute> = front
                .iter()
                .map(|&idx| ParetoRoute {
                    route_num: idx + 1,
                    route_cost: routes[idx].route_cost,
                    success_probability: routes[idx].success_probability,
                    steps: routes[idx].steps.len(),
                    depth: routes[idx].depth,
                    confidence: routes[idx].confidence,
                    convergency: routes[idx].convergency,
                    tradeoff: tradeoff_label(idx, &front, &routes, &objs),
                })
                .collect();
            let out = serde_json::json!({
                "target": target_smiles,
                "routes_searched": routes.len(),
                "objectives": obj_labels,
                "pareto_front_size": front.len(),
                "pareto_front": front_routes,
                "dominated_count": routes.len() - front.len(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        _ => {
            let reranker_failures_for_output = coverage_meta
                .as_ref()
                .map(|m| m.reranker_failures_summed)
                .unwrap_or(stats.reranker_failures);
            if routes.is_empty() {
                let (causes, suggestions) = search::diagnose(&stats, max_depth);
                let mut out = serde_json::json!({
                    "target": target_smiles,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {
                        "nodes_expanded":    stats.nodes_expanded,
                        "max_depth_reached": stats.max_depth_reached,
                        "beam_limit_hit":    stats.beam_limit_hit,
                        "matched_templates": stats.matched_templates,
                        "stock_hits":        stats.stock_hits,
                        "likely_causes":     causes,
                        "suggestions":       suggestions,
                    }
                });
                if search_diagnostics {
                    out["search_diagnostics"] = serde_json::to_value(&stats.crowd_out)?;
                }
                if config.reranker.is_some() {
                    out["reranker_failures"] = serde_json::to_value(reranker_failures_for_output)?;
                }
                if let Some(ref m) = coverage_meta {
                    out["search_mode"] = serde_json::Value::from("coverage");
                    out["selected_stage"] = serde_json::Value::from(m.selected_stage);
                    out["stage2_invoked"] = serde_json::Value::from(m.stage2_invoked);
                    out["stage1_timeout"] = serde_json::Value::from(m.stage1_timeout);
                    out["stage2_timeout"] = serde_json::Value::from(m.stage2_timeout);
                    out["stage1_elapsed_ms"] = serde_json::Value::from(m.stage1_elapsed_ms);
                    out["stage2_elapsed_ms"] = serde_json::to_value(m.stage2_elapsed_ms)?;
                    out["total_elapsed_ms"] = serde_json::Value::from(m.total_elapsed_ms);
                }
                if let Some(ref meta) = element_accounting_retry_meta {
                    out["element_accounting_retry"] = serde_json::to_value(meta)?;
                }
                if let Some(ref meta) = beam_diversity_retry_meta {
                    out["beam_diversity_retry"] = serde_json::to_value(meta)?;
                }
                if let Some(ref meta) = recovery_meta {
                    out["search_mode"] = serde_json::Value::from("recovery");
                    out["recovery"] = serde_json::to_value(meta)?;
                }
                if let Some(ref profile) = search_profile_metadata {
                    out["search_profile"] = serde_json::to_value(profile)?;
                }
                if let Some(limit) = time_limit {
                    out["time_limit_secs"] = serde_json::Value::from(limit.as_secs());
                }
                if report_termination {
                    out["termination"] = serde_json::to_value(termination_label)?;
                }
                if let Some(n) = max_expansions {
                    out["max_expansions"] = serde_json::Value::from(n);
                }
                if let Some(ref receipt) = first_route_receipt {
                    out["first_route"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = banned_receipt {
                    out["banned_molecules"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = stock_price_filter {
                    out["stock_price_filter"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = branching_receipt {
                    out["max_branching"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = tree_size_receipt {
                    out["max_tree_size"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref value) = search_stats_receipt {
                    out["search_stats"] = value.clone();
                }
                if let Some(ref receipt) = priority_receipt {
                    out["priority_templates"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = small_terminal_receipt {
                    out["small_molecule_terminal"] = serde_json::to_value(receipt)?;
                }
                if route_diversity {
                    out["route_set_diversity"] = serde_json::to_value(
                        renkin::diversity::route_packing_number(&routes, diversity_radius),
                    )?;
                }
                if exclude_target_from_stock {
                    out["exclude_target_from_stock"] = serde_json::Value::from(true);
                }
                if cluster {
                    out["route_clusters"] =
                        serde_json::to_value(renkin::route_distance::cluster_routes(
                            &routes,
                            &target_smiles,
                            n_clusters,
                            max_clusters,
                        ))?;
                }
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                let joint_success_probability = 1.0
                    - routes
                        .iter()
                        .map(|r| 1.0 - r.success_probability)
                        .product::<f64>();
                let route_set_diversity = route_diversity
                    .then(|| renkin::diversity::route_packing_number(&routes, diversity_radius));
                let route_clusters = cluster.then(|| {
                    renkin::route_distance::cluster_routes(
                        &routes,
                        &target_smiles,
                        n_clusters,
                        max_clusters,
                    )
                });
                let output = Output {
                    target: target_smiles,
                    routes_found: routes.len(),
                    joint_success_probability,
                    search_diagnostics: search_diagnostics.then_some(stats.crowd_out),
                    reranker_failures: config
                        .reranker
                        .is_some()
                        .then_some(reranker_failures_for_output),
                    search_mode: coverage_meta
                        .as_ref()
                        .map(|_| "coverage")
                        .or_else(|| recovery_meta.as_ref().map(|_| "recovery")),
                    selected_stage: coverage_meta.as_ref().map(|m| m.selected_stage),
                    stage2_invoked: coverage_meta.as_ref().map(|m| m.stage2_invoked),
                    stage1_timeout: coverage_meta.as_ref().map(|m| m.stage1_timeout),
                    stage2_timeout: coverage_meta.as_ref().map(|m| m.stage2_timeout),
                    stage1_elapsed_ms: coverage_meta.as_ref().map(|m| m.stage1_elapsed_ms),
                    stage2_elapsed_ms: coverage_meta.as_ref().and_then(|m| m.stage2_elapsed_ms),
                    total_elapsed_ms: coverage_meta.as_ref().map(|m| m.total_elapsed_ms),
                    element_accounting_retry: element_accounting_retry_meta,
                    beam_diversity_retry: beam_diversity_retry_meta,
                    recovery: recovery_meta,
                    search_profile: search_profile_metadata,
                    time_limit_secs: time_limit.map(|d| d.as_secs()),
                    termination: termination_label.filter(|_| report_termination),
                    exclude_target_from_stock: exclude_target_from_stock.then_some(true),
                    route_clusters,
                    max_expansions,
                    first_route: first_route_receipt,
                    banned_molecules: banned_receipt,
                    stock_price_filter,
                    search_stats: search_stats_receipt,
                    max_tree_size: tree_size_receipt,
                    priority_templates: priority_receipt,
                    small_molecule_terminal: small_terminal_receipt,
                    max_branching: branching_receipt,
                    route_set_diversity,
                    routes,
                };
                println!("{}", serde_json::to_string_pretty(&output)?);
            }
        }
    }
    Ok(())
}
