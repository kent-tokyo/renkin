use wasm_bindgen::prelude::*;

use crate::DEFAULT_BUILDING_BLOCKS;
use crate::chem_env::{self, ChemEnv, default_rules};
use crate::search::{SearchConfig, find_routes as rs_find_routes};

/// Find retrosynthetic routes for a target molecule (WASM entry point).
///
/// Returns a JSON string with the retrosynthesis result.
///
/// # Arguments
/// * `target`      - Target molecule SMILES
/// * `depth`       - Maximum retrosynthesis depth
/// * `max_routes`  - Maximum number of routes
/// * `beam_width`  - Beam search width; 0 = unlimited A*
///
/// # Example (JavaScript)
/// ```js
/// import init, { find_routes } from '@renkin/wasm';
/// await init();
/// const result = JSON.parse(find_routes("CC(=O)Oc1ccccc1C(=O)O", 3, 5, 0));
/// console.log(result.routes_found);
/// ```
#[wasm_bindgen]
pub fn find_routes(target: &str, depth: u32, max_routes: usize, beam_width: usize) -> String {
    if let Err(error) = crate::wasm_limits::validate_search_inputs(
        target, depth, max_routes, beam_width, "", "", 0, None,
    ) {
        return wasm_error(&error.to_string());
    }
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        ..Default::default()
    };

    match rs_find_routes(target, &env, &rules, &config) {
        Ok((routes, stats)) => {
            let output = if routes.is_empty() {
                serde_json::json!({
                    "target": target,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {"nodes_expanded": stats.nodes_expanded}
                })
            } else {
                serde_json::json!({
                    "target": target,
                    "routes_found": routes.len(),
                    "routes": routes,
                })
            };
            serde_json::to_string(&output)
                .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#))
        }
        Err(e) => format!(r#"{{"error":"{e}"}}"#),
    }
}

/// Find retrosynthetic routes with element filtering (WASM entry point).
///
/// Same as [`find_routes`] plus `avoid_elements`/`require_elements`: comma-
/// separated element symbols, identical format and conversion
/// (`chem_env::elem_symbols_to_mask`) as the CLI's own `--avoid-elements`/
/// `--require-elements` flags, so browser filtering behaves exactly like
/// the CLI's, not a separately-maintained copy. A distinct function name
/// rather than optional/extra parameters on `find_routes`, so a caller on
/// an old build gets a real "no such export" `TypeError` instead of a
/// silently-ignored argument -- this playground's own JS previously relied
/// on `try { 6-arg call } catch { 4-arg call }` to bridge this gap, which
/// meant `avoid_elements`/`require_elements` silently never took effect
/// against any WASM build that predates this function.
#[wasm_bindgen]
pub fn find_routes_v2(
    target: &str,
    depth: u32,
    max_routes: usize,
    beam_width: usize,
    avoid_elements: &str,
    require_elements: &str,
) -> String {
    if let Err(error) = crate::wasm_limits::validate_search_inputs(
        target,
        depth,
        max_routes,
        beam_width,
        avoid_elements,
        require_elements,
        0,
        None,
    ) {
        return wasm_error(&error.to_string());
    }
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        forbidden_elements: chem_env::elem_symbols_to_mask(avoid_elements),
        required_element_present: chem_env::elem_symbols_to_mask(require_elements),
        ..Default::default()
    };

    match rs_find_routes(target, &env, &rules, &config) {
        Ok((routes, stats)) => {
            let output = if routes.is_empty() {
                serde_json::json!({
                    "target": target,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {"nodes_expanded": stats.nodes_expanded}
                })
            } else {
                serde_json::json!({
                    "target": target,
                    "routes_found": routes.len(),
                    "routes": routes,
                })
            };
            serde_json::to_string(&output)
                .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#))
        }
        Err(e) => format!(r#"{{"error":"{e}"}}"#),
    }
}

/// Same as [`find_routes_v2`], plus `spectator_bond_policy`
/// (`docs/design/spectator-bond-fail-closed-gating-v0.md`): `"off"`
/// (default) | `"diagnostics_only"` | `"gated"`, same vocabulary as the
/// CLI's `--spectator-bond-policy` flag and the Python binding's
/// `spectator_bond_policy` kwarg. `"gated"` can change which candidates
/// (and therefore which `routes`) come back -- v1 scope only: rules with
/// no `#` in their SMIRKS, others stay diagnostics-only regardless of this
/// setting. A distinct function name rather than a 5th parameter on
/// `find_routes_v2`, matching that function's own stated reasoning (a
/// caller on an older build gets a real "no such export" `TypeError`
/// instead of a silently-ignored argument). Findings/gated-out records
/// themselves aren't surfaced in this output yet -- WASM has no
/// `search_diagnostics`-equivalent block at all today, for any
/// `CrowdOutDiagnostics` field, not just this one; only the policy control
/// itself (and its effect on `routes`) is in scope here.
#[wasm_bindgen]
pub fn find_routes_v3(
    target: &str,
    depth: u32,
    max_routes: usize,
    beam_width: usize,
    avoid_elements: &str,
    require_elements: &str,
    spectator_bond_policy: &str,
) -> String {
    if let Err(error) = crate::wasm_limits::validate_search_inputs(
        target,
        depth,
        max_routes,
        beam_width,
        avoid_elements,
        require_elements,
        0,
        None,
    ) {
        return wasm_error(&error.to_string());
    }
    let policy = match spectator_bond_policy {
        "off" => crate::spectator_bond::SpectatorBondPolicy::Off,
        "diagnostics_only" => crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        "gated" => crate::spectator_bond::SpectatorBondPolicy::Gated,
        other => {
            return serde_json::to_string(&serde_json::json!({
                "error": format!(
                    "invalid spectator_bond_policy {other:?} (expected \"off\", \
                     \"diagnostics_only\", or \"gated\")"
                )
            }))
            .unwrap_or_else(|_| r#"{"error":"invalid spectator_bond_policy"}"#.to_string());
        }
    };
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        forbidden_elements: chem_env::elem_symbols_to_mask(avoid_elements),
        required_element_present: chem_env::elem_symbols_to_mask(require_elements),
        spectator_bond_policy: policy,
        ..Default::default()
    };

    match rs_find_routes(target, &env, &rules, &config) {
        Ok((routes, stats)) => {
            let output = if routes.is_empty() {
                serde_json::json!({
                    "target": target,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {"nodes_expanded": stats.nodes_expanded}
                })
            } else {
                serde_json::json!({
                    "target": target,
                    "routes_found": routes.len(),
                    "routes": routes,
                })
            };
            serde_json::to_string(&output)
                .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#))
        }
        Err(e) => format!(r#"{{"error":"{e}"}}"#),
    }
}

/// Same as [`find_routes_v3`], plus `beam_diversity_policy`/
/// `beam_diversity_slots` (`docs/design/diversity-reserved-beam-v0.md`):
/// `"off"` (default) | `"diagnostics_only"` | `"active"`, same vocabulary
/// as the CLI's `--beam-diversity-policy` flag and the Python binding's
/// `beam_diversity_policy` kwarg. `"active"` can change which candidates
/// (and therefore which `routes`) come back, same caveat as
/// `spectator_bond_policy`'s own `"gated"`. A distinct function name
/// rather than extending `find_routes_v3`'s signature, matching that
/// function's own stated reasoning. `beam_diversity_stats` isn't surfaced
/// in this output either, for the same reason `spectator_bond`'s findings
/// aren't -- WASM has no `search_diagnostics`-equivalent block at all
/// today, for any `CrowdOutDiagnostics` field; only the policy control
/// itself (and its effect on `routes`) is in scope here.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn find_routes_v4(
    target: &str,
    depth: u32,
    max_routes: usize,
    beam_width: usize,
    avoid_elements: &str,
    require_elements: &str,
    spectator_bond_policy: &str,
    beam_diversity_policy: &str,
    beam_diversity_slots: usize,
) -> String {
    if let Err(error) = crate::wasm_limits::validate_search_inputs(
        target,
        depth,
        max_routes,
        beam_width,
        avoid_elements,
        require_elements,
        beam_diversity_slots,
        None,
    ) {
        return wasm_error(&error.to_string());
    }
    let spectator_policy = match spectator_bond_policy {
        "off" => crate::spectator_bond::SpectatorBondPolicy::Off,
        "diagnostics_only" => crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        "gated" => crate::spectator_bond::SpectatorBondPolicy::Gated,
        other => {
            return serde_json::to_string(&serde_json::json!({
                "error": format!(
                    "invalid spectator_bond_policy {other:?} (expected \"off\", \
                     \"diagnostics_only\", or \"gated\")"
                )
            }))
            .unwrap_or_else(|_| r#"{"error":"invalid spectator_bond_policy"}"#.to_string());
        }
    };
    let diversity_policy = match beam_diversity_policy {
        "off" => crate::search::BeamDiversityPolicy::Off,
        "diagnostics_only" => crate::search::BeamDiversityPolicy::DiagnosticsOnly,
        "active" => crate::search::BeamDiversityPolicy::Active,
        other => {
            return serde_json::to_string(&serde_json::json!({
                "error": format!(
                    "invalid beam_diversity_policy {other:?} (expected \"off\", \
                     \"diagnostics_only\", or \"active\")"
                )
            }))
            .unwrap_or_else(|_| r#"{"error":"invalid beam_diversity_policy"}"#.to_string());
        }
    };
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        forbidden_elements: chem_env::elem_symbols_to_mask(avoid_elements),
        required_element_present: chem_env::elem_symbols_to_mask(require_elements),
        spectator_bond_policy: spectator_policy,
        beam_diversity_policy: diversity_policy,
        beam_diversity_slots,
        ..Default::default()
    };

    match rs_find_routes(target, &env, &rules, &config) {
        Ok((routes, stats)) => {
            let output = if routes.is_empty() {
                serde_json::json!({
                    "target": target,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {"nodes_expanded": stats.nodes_expanded}
                })
            } else {
                serde_json::json!({
                    "target": target,
                    "routes_found": routes.len(),
                    "routes": routes,
                })
            };
            serde_json::to_string(&output)
                .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#))
        }
        Err(e) => format!(r#"{{"error":"{e}"}}"#),
    }
}

/// Same as [`find_routes_v4`], plus `element_accounting_policy`
/// (`docs/design/candidate-time-element-accounting-gate-v0.md`): `"off"`
/// (default) | `"diagnostics_only"` | `"gated"`, same vocabulary as the
/// CLI's `--element-accounting-policy` flag and the Python binding's
/// `element_accounting_policy` kwarg -- an independent axis from
/// `spectator_bond_policy`, never folded together. `"gated"` can change
/// which candidates (and therefore which `routes`) come back, same caveat
/// as `spectator_bond_policy`'s own `"gated"`. A distinct function name
/// rather than extending `find_routes_v4`'s signature, matching that
/// function's own stated reasoning. `element_accounting_gated_out` isn't
/// surfaced in this output either, for the same reason `spectator_bond`'s
/// findings aren't -- WASM has no `search_diagnostics`-equivalent block at
/// all today, for any `CrowdOutDiagnostics` field; only the policy control
/// itself (and its effect on `routes`) is in scope here.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn find_routes_v5(
    target: &str,
    depth: u32,
    max_routes: usize,
    beam_width: usize,
    avoid_elements: &str,
    require_elements: &str,
    spectator_bond_policy: &str,
    element_accounting_policy: &str,
    beam_diversity_policy: &str,
    beam_diversity_slots: usize,
) -> String {
    if let Err(error) = crate::wasm_limits::validate_search_inputs(
        target,
        depth,
        max_routes,
        beam_width,
        avoid_elements,
        require_elements,
        beam_diversity_slots,
        None,
    ) {
        return wasm_error(&error.to_string());
    }
    let spectator_policy = match spectator_bond_policy {
        "off" => crate::spectator_bond::SpectatorBondPolicy::Off,
        "diagnostics_only" => crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        "gated" => crate::spectator_bond::SpectatorBondPolicy::Gated,
        other => {
            return serde_json::to_string(&serde_json::json!({
                "error": format!(
                    "invalid spectator_bond_policy {other:?} (expected \"off\", \
                     \"diagnostics_only\", or \"gated\")"
                )
            }))
            .unwrap_or_else(|_| r#"{"error":"invalid spectator_bond_policy"}"#.to_string());
        }
    };
    let element_accounting_gate_policy = match element_accounting_policy {
        "off" => crate::search::ElementAccountingGatePolicy::Off,
        "diagnostics_only" => crate::search::ElementAccountingGatePolicy::DiagnosticsOnly,
        "gated" => crate::search::ElementAccountingGatePolicy::Gated,
        other => {
            return serde_json::to_string(&serde_json::json!({
                "error": format!(
                    "invalid element_accounting_policy {other:?} (expected \"off\", \
                     \"diagnostics_only\", or \"gated\")"
                )
            }))
            .unwrap_or_else(|_| r#"{"error":"invalid element_accounting_policy"}"#.to_string());
        }
    };
    let diversity_policy = match beam_diversity_policy {
        "off" => crate::search::BeamDiversityPolicy::Off,
        "diagnostics_only" => crate::search::BeamDiversityPolicy::DiagnosticsOnly,
        "active" => crate::search::BeamDiversityPolicy::Active,
        other => {
            return serde_json::to_string(&serde_json::json!({
                "error": format!(
                    "invalid beam_diversity_policy {other:?} (expected \"off\", \
                     \"diagnostics_only\", or \"active\")"
                )
            }))
            .unwrap_or_else(|_| r#"{"error":"invalid beam_diversity_policy"}"#.to_string());
        }
    };
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        forbidden_elements: chem_env::elem_symbols_to_mask(avoid_elements),
        required_element_present: chem_env::elem_symbols_to_mask(require_elements),
        spectator_bond_policy: spectator_policy,
        element_accounting_policy: element_accounting_gate_policy,
        beam_diversity_policy: diversity_policy,
        beam_diversity_slots,
        ..Default::default()
    };

    match rs_find_routes(target, &env, &rules, &config) {
        Ok((routes, stats)) => {
            let output = if routes.is_empty() {
                serde_json::json!({
                    "target": target,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {"nodes_expanded": stats.nodes_expanded}
                })
            } else {
                serde_json::json!({
                    "target": target,
                    "routes_found": routes.len(),
                    "routes": routes,
                })
            };
            serde_json::to_string(&output)
                .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#))
        }
        Err(e) => format!(r#"{{"error":"{e}"}}"#),
    }
}

/// Same as [`find_routes_v5`], plus bounded candidate-level diagnostics.
/// `candidate_trace_limit` is an explicit collection cap; `0` collects no
/// records while still returning the aggregate `search_diagnostics` block.
/// The diagnostics are read-only and do not affect route selection. A new
/// export preserves the fail-loud compatibility behavior of the earlier
/// versioned WASM functions.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn find_routes_v6(
    target: &str,
    depth: u32,
    max_routes: usize,
    beam_width: usize,
    avoid_elements: &str,
    require_elements: &str,
    spectator_bond_policy: &str,
    element_accounting_policy: &str,
    beam_diversity_policy: &str,
    beam_diversity_slots: usize,
    candidate_trace_limit: usize,
) -> String {
    if let Err(error) = crate::wasm_limits::validate_search_inputs(
        target,
        depth,
        max_routes,
        beam_width,
        avoid_elements,
        require_elements,
        beam_diversity_slots,
        Some(candidate_trace_limit),
    ) {
        return wasm_error(&error.to_string());
    }
    let spectator_policy = match spectator_bond_policy {
        "off" => crate::spectator_bond::SpectatorBondPolicy::Off,
        "diagnostics_only" => crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        "gated" => crate::spectator_bond::SpectatorBondPolicy::Gated,
        other => {
            return wasm_error(&format!(
                "invalid spectator_bond_policy {other:?} (expected \"off\", \"diagnostics_only\", or \"gated\")"
            ));
        }
    };
    let element_policy = match element_accounting_policy {
        "off" => crate::search::ElementAccountingGatePolicy::Off,
        "diagnostics_only" => crate::search::ElementAccountingGatePolicy::DiagnosticsOnly,
        "gated" => crate::search::ElementAccountingGatePolicy::Gated,
        other => {
            return wasm_error(&format!(
                "invalid element_accounting_policy {other:?} (expected \"off\", \"diagnostics_only\", or \"gated\")"
            ));
        }
    };
    let diversity_policy = match beam_diversity_policy {
        "off" => crate::search::BeamDiversityPolicy::Off,
        "diagnostics_only" => crate::search::BeamDiversityPolicy::DiagnosticsOnly,
        "active" => crate::search::BeamDiversityPolicy::Active,
        other => {
            return wasm_error(&format!(
                "invalid beam_diversity_policy {other:?} (expected \"off\", \"diagnostics_only\", or \"active\")"
            ));
        }
    };
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    let rules = default_rules();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        forbidden_elements: chem_env::elem_symbols_to_mask(avoid_elements),
        required_element_present: chem_env::elem_symbols_to_mask(require_elements),
        spectator_bond_policy: spectator_policy,
        element_accounting_policy: element_policy,
        beam_diversity_policy: diversity_policy,
        beam_diversity_slots,
        candidate_trace_cap: Some(candidate_trace_limit),
        ..Default::default()
    };

    match rs_find_routes(target, &env, &rules, &config) {
        Ok((routes, stats)) => {
            let mut output = if routes.is_empty() {
                serde_json::json!({
                    "target": target,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {"nodes_expanded": stats.nodes_expanded}
                })
            } else {
                serde_json::json!({
                    "target": target,
                    "routes_found": routes.len(),
                    "routes": routes,
                })
            };
            output["search_diagnostics"] = serde_json::to_value(stats.crowd_out)
                .unwrap_or_else(|e| serde_json::json!({"serialization_error": e.to_string()}));
            serde_json::to_string(&output)
                .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#))
        }
        Err(e) => wasm_error(&e.to_string()),
    }
}

fn wasm_error(message: &str) -> String {
    serde_json::to_string(&serde_json::json!({"error": message}))
        .unwrap_or_else(|_| r#"{"error":"WASM error"}"#.to_string())
}

/// Return the crate version string.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Static capabilities and enforced resource limits of this WASM build, as
/// JSON. Counts and limits come from the same compiled-in constants the
/// exports enforce; callers can therefore select a tool without treating a
/// UI hint as an authorization to submit an unbounded request.
///
/// This describes this WASM module only. It does not claim that native CLI,
/// Python, or MCP have identical cancellation or filesystem contracts.
#[wasm_bindgen]
pub fn capabilities() -> String {
    let env = ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS);
    serde_json::json!({
        "schema_version": 1,
        "surface": "wasm",
        "network": "never",
        "building_blocks": env.bb_count(),
        "default_stock": crate::default_stock::describe_default(),
        "reaction_rules": default_rules().len(),
        "search": {
            "stability": "stable",
            "max_target_smiles_bytes": crate::search::MAX_TARGET_SMILES_BYTES,
            "max_depth": crate::wasm_limits::MAX_WASM_SEARCH_DEPTH,
            "max_routes": crate::wasm_limits::MAX_WASM_ROUTES,
            "max_beam_width": crate::wasm_limits::MAX_WASM_BEAM_WIDTH,
            "max_candidate_trace": crate::wasm_limits::MAX_WASM_CANDIDATE_TRACE,
            "cooperative_cancel": false,
        },
        "audit": {
            "stability": "stable",
            "max_route_text_bytes": crate::bridge::audit_route::MAX_AUDIT_ROUTE_TEXT_BYTES,
            "max_stock_text_bytes": crate::bridge::audit_route::MAX_AUDIT_STOCK_TEXT_BYTES,
            "max_stock_line_bytes": crate::bridge::audit_route::MAX_AUDIT_STOCK_LINE_BYTES,
            "max_json_depth": crate::bridge::audit_route::MAX_AUDIT_JSON_DEPTH,
            "max_json_tokens": crate::bridge::audit_route::MAX_AUDIT_JSON_TOKENS,
            "cooperative_cancel": false,
            "accepted_formats": ["auto", "renkin", "aizynthfinder", "syntheseus", "synplanner"],
            "policies": ["informational", "standard", "strict"],
        },
    })
    .to_string()
}

/// Audit a pasted/uploaded route export (WASM entry point) -- the browser
/// counterpart to `renkin audit-route`, calling the identical
/// `bridge::build_audit_route_report` pipeline so a route audited in the
/// playground gets exactly the same pass/fail/partial verdict the CLI would
/// produce for the same input, not a separately-maintained copy.
///
/// # Arguments
/// * `content`    - Route export JSON text (RENKIN `--format json` output,
///                   or an AiZynthFinder single-route/batch export). Plain
///                   JSON only -- unlike the CLI, this has no gzip support;
///                   a browser paste/upload never needs it.
/// * `format`     - `"auto" | "renkin" | "aizynthfinder"`, same vocabulary
///                   as the CLI's `--format` flag.
/// * `stock_text` - Optional `.smi`-style stock listing (one SMILES per
///                   line, `#`-comments allowed), or `""` for "no stock to
///                   check against".
///
/// Returns a JSON string: either the `AuditRouteReport` shape (same as
/// `renkin audit-route --output json`) or `{"error": "..."}` on a bad
/// input (malformed JSON, unrecognized format, ...).
#[wasm_bindgen]
pub fn audit_route(content: &str, format: &str, stock_text: &str) -> String {
    audit_route_v2(content, format, stock_text, "standard")
}

/// Same as [`audit_route`], plus `policy` (v0.29.0 Audit Policy Profiles):
/// `"informational" | "standard" | "strict"`, same vocabulary as the CLI's
/// `--policy` flag -- controls only how each route's `status` is derived
/// from findings already collected, never which findings are detected or
/// reported. A distinct function name rather than a 4th parameter on
/// `audit_route`, so a caller on a pre-v0.29.0 build gets a real "no such
/// export" `TypeError` instead of a silently-ignored argument -- the same
/// reasoning `find_routes_v2` already established in this codebase.
/// `audit_route` itself is now a thin `"standard"` wrapper around this.
#[wasm_bindgen]
pub fn audit_route_v2(content: &str, format: &str, stock_text: &str, policy: &str) -> String {
    if let Err(e) = crate::bridge::validate_audit_text_inputs(content, stock_text) {
        return serde_json::to_string(&serde_json::json!({ "error": format!("{e:#}") }))
            .unwrap_or_else(|_| r#"{"error":"audit input rejected"}"#.to_string());
    }
    let policy = match policy.parse::<crate::bridge::AuditPolicy>() {
        Ok(p) => p,
        Err(e) => {
            return serde_json::to_string(&serde_json::json!({ "error": e }))
                .unwrap_or_else(|_| r#"{"error":"invalid policy"}"#.to_string());
        }
    };
    let stock =
        (!stock_text.trim().is_empty()).then(|| crate::bridge::parse_stock_text(stock_text));
    let rules = default_rules();
    match crate::bridge::build_audit_route_report_with_policy(
        content,
        format,
        stock.as_ref(),
        &rules,
        policy,
    ) {
        Ok(report) => serde_json::to_string(&report)
            .unwrap_or_else(|e| format!(r#"{{"error":"serialization: {e}"}}"#)),
        Err(e) => serde_json::to_string(&serde_json::json!({ "error": format!("{e:#}") }))
            .unwrap_or_else(|_| r#"{"error":"audit failed"}"#.to_string()),
    }
}
