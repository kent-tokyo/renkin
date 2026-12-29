//! `find_routes`.

use super::*;

pub(super) fn search_engine() -> &'static SearchEngine {
    static ENGINE: OnceLock<SearchEngine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let env = crate::default_stock::load_default().0;
        let mut rules = chem_env::default_rules();
        // Load whichever template file is available (prefer larger set).
        for path in &[
            "data/templates_extracted_50000.smi",
            "data/templates_extracted_5000.smi",
        ] {
            if std::path::Path::new(path).is_file() {
                rules.extend(chem_env::load_rules_from_file(path));
                break;
            }
        }
        SearchEngine::new(env, rules)
    })
}

pub(super) fn handle_find_routes(
    smiles: &str,
    args: &Value,
    store: &mut RouteStore,
) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let avoid = args["avoid_elements"].as_str().unwrap_or("");
    let require = args["require_elements"].as_str().unwrap_or("");
    if let Err(error) = chem_env::validate_element_symbols("avoid_elements", avoid)
        .and_then(|_| chem_env::validate_element_symbols("require_elements", require))
    {
        return ToolOutcome::error(error.to_string());
    }
    let search_mode = args["search_mode"].as_str().unwrap_or("standard");
    if search_mode != "standard" && search_mode != "coverage" {
        return ToolOutcome::error("invalid search_mode (expected standard or coverage)");
    }
    let coverage_path = args["coverage_templates"].as_str();
    let candidate_trace_limit = match bounded_usize_arg(args, "candidate_trace_limit", 0) {
        Ok(0) => None,
        Ok(limit) => Some(limit),
        Err(error) => return ToolOutcome::error(error),
    };
    let coverage_timeout = match args["coverage_timeout_secs"].as_u64() {
        Some(0) => {
            return ToolOutcome::error("coverage_timeout_secs must be a positive integer");
        }
        Some(seconds) => Some(std::time::Duration::from_secs(seconds)),
        None => None,
    };
    let budget = match SearchBudget::from_args(args) {
        Ok(budget) => budget,
        Err(error) => return ToolOutcome::error(error),
    };
    let timeout = budget.timeout_secs.map(std::time::Duration::from_secs);
    if search_mode == "coverage" && timeout.is_some() {
        return ToolOutcome::error(
            "timeout_secs requires search_mode=standard; use coverage_timeout_secs for coverage",
        );
    }
    // Coverage mode runs two staged searches of its own; the deterministic
    // budgets below are a standard-search contract, so refuse them here
    // rather than accept them and silently not apply them.
    if search_mode == "coverage" && budget.has_config_budget() {
        return ToolOutcome::error(
            "beam_width, max_expansions, max_tree_size, max_branching and \
             exclude_target_from_stock require search_mode=standard",
        );
    }
    if search_mode == "standard" && (coverage_path.is_some() || coverage_timeout.is_some()) {
        return ToolOutcome::error(
            "coverage_templates and coverage_timeout_secs require search_mode=coverage",
        );
    }
    let coverage_path = match (search_mode, coverage_path) {
        ("coverage", Some(path)) => path,
        ("coverage", None) => {
            return ToolOutcome::error("search_mode=coverage requires coverage_templates");
        }
        _ => "",
    };

    let engine = search_engine();
    let mut config = SearchConfig {
        max_depth: depth,
        max_routes,
        forbidden_elements: elem_symbols_to_mask(avoid),
        required_element_present: elem_symbols_to_mask(require),
        candidate_trace_cap: candidate_trace_limit,
        ..Default::default()
    };
    budget.apply(&mut config);

    #[cfg(target_arch = "wasm32")]
    let _ = coverage_path;

    note_search();
    let (routes, stats, coverage_summary, stop_reasons) = if search_mode == "coverage" {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let coverage_rules = match coverage_mode::load_coverage_rules(coverage_path) {
                Ok(rules) => rules,
                Err(e) => return ToolOutcome::error(format!("coverage template error: {e}")),
            };
            let result = match coverage_mode::run_coverage_mode(
                smiles,
                engine.env(),
                engine.rules(),
                &config,
                &coverage_rules,
                coverage_timeout,
            ) {
                Ok(result) => result,
                Err(e) => return ToolOutcome::error(format!("coverage search error: {e}")),
            };
            let summary = format!(
                "Search mode: coverage\nSelected stage: {:?}\nStage 2 invoked: {}\nStage 1 timeout: {}\nStage 2 timeout: {}\nStage 1 elapsed: {:.1} ms\nStage 2 elapsed: {}\nTotal elapsed: {:.1} ms\n\n",
                result.selected_stage,
                result.stage2_invoked,
                result.stage1_timeout,
                result.stage2_timeout,
                result.stage1_elapsed_ms,
                result
                    .stage2_elapsed_ms
                    .map(|elapsed| format!("{elapsed:.1} ms"))
                    .unwrap_or_else(|| "not_run".to_string()),
                result.total_elapsed_ms,
            );
            let stop_reasons = if result.stage1_timeout || result.stage2_timeout {
                vec!["coverage_timeout_secs"]
            } else {
                Vec::new()
            };
            (result.routes, result.stats, Some(summary), stop_reasons)
        }
        #[cfg(target_arch = "wasm32")]
        {
            return ToolOutcome::error("coverage search is unavailable on wasm32");
        }
    } else {
        match timeout {
            Some(timeout) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let result = match engine.find_routes_with_control(
                        smiles,
                        &config,
                        &search::SearchControl::with_timeout(timeout),
                    ) {
                        Ok(result) => result,
                        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
                    };
                    let summary = budget_summary(&result.stats, result.termination);
                    let summary = (!summary.is_empty()).then_some(summary);
                    let reasons = budget_stop_reasons(&result.stats, result.termination);
                    (result.routes, result.stats, summary, reasons)
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = timeout;
                    return ToolOutcome::error("timeout_secs is unavailable on wasm32");
                }
            }
            None => {
                // Counted once above, before the mode branch.
                let result = match engine.find_routes(smiles, &config) {
                    Ok(r) => r,
                    Err(e) => return ToolOutcome::error(format!("search error: {e}")),
                };
                let summary = budget_summary(&result.1, search::SearchTermination::Completed);
                let reasons = budget_stop_reasons(&result.1, search::SearchTermination::Completed);
                (
                    result.0,
                    result.1,
                    (!summary.is_empty()).then_some(summary),
                    reasons,
                )
            }
        }
    };

    let (structured_routes, id_lines) = store_routes(
        store,
        smiles,
        "find_routes",
        routes.iter().enumerate().map(|(i, r)| (i + 1, r)),
    );
    let mut text = coverage_summary.unwrap_or_default();
    text.push_str(&format!(
        "Target: {smiles}\nRoutes found: {}\n\n",
        routes.len()
    ));
    if routes.is_empty() {
        text.push_str(&format!(
            "No routes found (nodes expanded: {}). Try increasing depth, or remove element constraints if set.",
            stats.nodes_expanded
        ));
    } else {
        for (i, route) in routes.iter().enumerate() {
            text.push_str(&format_route_tree(route, smiles, i + 1));
            text.push_str(&id_lines[i]);
            text.push_str(&format!(
                "  Building blocks: {}\n\n",
                route.building_blocks.join(", ")
            ));
        }
    }
    let mut applied = budget.to_json();
    applied["depth"] = json!(depth);
    applied["max_routes"] = json!(max_routes);
    applied["search_mode"] = json!(search_mode);
    applied["avoid_elements"] = json!(avoid);
    applied["require_elements"] = json!(require);
    if search_mode == "coverage" {
        applied["coverage_templates"] = json!(coverage_path);
        applied["coverage_timeout_secs"] = json!(coverage_timeout.map(|d| d.as_secs()));
    }
    let structured = json!({
        "target": smiles,
        "routes": structured_routes,
        "search": structured_search(&routes, &stop_reasons, max_routes, stats.nodes_expanded, applied),
    });
    if let Some(limit) = candidate_trace_limit {
        text.push_str(&format!(
            "\nCandidate trace ({} records, limit={}):\n",
            stats.crowd_out.candidate_trace.len(),
            limit
        ));
        for record in &stats.crowd_out.candidate_trace {
            let rank = record
                .rank_before_prune
                .map(|rank| rank.to_string())
                .unwrap_or_else(|| "n/a".to_string());
            text.push_str(&format!(
                "  depth={} template={} provenance={:?} rank={} survived={} later_reached_stock={}\n",
                record.depth,
                record.template_id,
                record.provenance,
                rank,
                record.survived_beam,
                record.later_reached_stock,
            ));
        }
    }
    ToolOutcome::ok_structured(text, structured)
}
