//! `estimate_diversity` and `diagnose_failure`.

use super::*;

pub(super) fn route_diversity(routes: &[Route]) -> f64 {
    if routes.len() < 2 {
        return 0.0;
    }
    let mut total_sim = 0.0;
    let mut count = 0usize;
    for i in 0..routes.len() {
        for j in (i + 1)..routes.len() {
            let a: std::collections::HashSet<&str> = routes[i]
                .building_blocks
                .iter()
                .map(|s| s.as_str())
                .collect();
            let b: std::collections::HashSet<&str> = routes[j]
                .building_blocks
                .iter()
                .map(|s| s.as_str())
                .collect();
            let inter = a.intersection(&b).count();
            let union = a.len() + b.len() - inter;
            total_sim += if union == 0 {
                1.0
            } else {
                inter as f64 / union as f64
            };
            count += 1;
        }
    }
    1.0 - (total_sim / count as f64)
}

pub(super) fn handle_estimate_diversity(
    smiles: &str,
    args: &Value,
    _store: &mut RouteStore,
) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let engine = search_engine();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        ..Default::default()
    };

    note_search();
    let (routes, _) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };

    if routes.is_empty() {
        return ToolOutcome::ok_structured(
            format!("No routes found for {smiles}."),
            json!({"routes_found": 0}),
        );
    }
    let diversity = route_diversity(&routes);
    let chemical_idea_cds = crate::diversity::template_disconnection_cds(&routes);
    let mut text = format!(
        "Target: {smiles}\nRoutes found: {}  Route diversity: {:.3}\nChemical-idea CDS (template proxy): {:.3}\n\n",
        routes.len(),
        diversity,
        chemical_idea_cds
    );
    text.push_str(if diversity > 0.5 {
        "High diversity — multiple distinct synthetic strategies available.\n"
    } else if diversity > 0.0 {
        "Moderate diversity — routes share some building blocks.\n"
    } else {
        "Low diversity — all routes use the same building blocks.\n"
    });
    text.push_str("\nBuilding block sets per route:\n");
    let mut bb_sets = Vec::with_capacity(routes.len());
    for (i, route) in routes.iter().enumerate() {
        text.push_str(&format!(
            "  Route {}: [{}]\n",
            i + 1,
            route.building_blocks.join(", ")
        ));
        bb_sets.push(route.building_blocks.clone());
    }
    ToolOutcome::ok_structured(
        text,
        json!({
            "routes_found": routes.len(),
            "diversity": diversity,
            "chemical_idea_cds": chemical_idea_cds,
            "building_block_sets": bb_sets,
        }),
    )
}

pub(super) fn handle_diagnose_failure(
    smiles: &str,
    args: &Value,
    _store: &mut RouteStore,
) -> ToolOutcome {
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let engine = search_engine();
    let config = SearchConfig {
        max_depth: depth,
        max_routes: 1,
        ..Default::default()
    };
    note_search();
    let (routes, stats) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };

    if !routes.is_empty() {
        return ToolOutcome::ok_structured(
            format!(
                "Routes found for {smiles} — no failure to diagnose. Use find_routes to see them."
            ),
            json!({"routes_found": routes.len()}),
        );
    }

    let mut causes: Vec<&str> = Vec::new();
    let mut suggestions: Vec<String> = Vec::new();

    if stats.stock_hits == 0 {
        causes.push("no building block in the default stock matched any search node");
        suggestions
            .push("provide a larger stock file via the building_blocks server config".to_string());
    }
    if stats.max_depth_reached {
        causes.push("search depth exhausted before reaching building blocks");
        suggestions.push(format!("retry with depth={}", depth + 2));
    }
    if stats.beam_limit_hit {
        causes.push("beam width was too narrow — promising nodes were pruned");
        suggestions.push("retry find_routes with a larger beam_width (e.g. 200)".to_string());
    }
    if stats.matched_templates < 5 {
        causes.push("very few templates matched the target structure");
        suggestions.push(
            "the target may contain unusual functional groups not covered by current templates"
                .to_string(),
        );
    }
    if causes.is_empty() {
        causes.push("unknown — search exhausted without finding a route");
        suggestions.push("try increasing depth, or check whether the SMILES is valid".to_string());
    }

    let text = format!(
        "Diagnosis for: {smiles}\nSearch stats: nodes_expanded={}, matched_templates={}, stock_hits={}\n\nLikely causes:\n{}\n\nSuggestions:\n{}",
        stats.nodes_expanded,
        stats.matched_templates,
        stats.stock_hits,
        causes
            .iter()
            .map(|c| format!("  • {c}"))
            .collect::<Vec<_>>()
            .join("\n"),
        suggestions
            .iter()
            .enumerate()
            .map(|(i, s)| format!("  {}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    ToolOutcome::ok_structured(
        text,
        json!({
            "routes_found": 0,
            "nodes_expanded": stats.nodes_expanded,
            "matched_templates": stats.matched_templates,
            "stock_hits": stats.stock_hits,
            "causes": causes,
            "suggestions": suggestions,
        }),
    )
}
