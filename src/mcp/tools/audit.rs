//! `audit_route`: handler and schemas.

use super::*;

/// `audit_route`: audits an externally produced route export, passed inline.
///
/// Deliberately separate from the route store: an audited route is never
/// stored, so `route_id`-based tools keep operating only on routes this
/// session produced itself. No filesystem access and no default stock: the
/// stock is exactly what the caller supplies, so an absent stock is reported
/// as `StockNotProvided` rather than silently checked against a built-in set.
pub(super) fn handle_audit_route(
    _smiles: &str,
    args: &Value,
    _store: &mut RouteStore,
) -> ToolOutcome {
    let Some(route) = args["route"].as_str() else {
        return ToolOutcome::error("missing required argument: route");
    };
    let format = args["format"].as_str().unwrap_or("auto");
    let policy_name = args["policy"].as_str().unwrap_or("standard");
    let stock_text = args["stock"].as_str().unwrap_or("");
    if let Err(e) = crate::bridge::validate_audit_text_inputs(route, stock_text) {
        return ToolOutcome::error(format!("{e:#}"));
    }
    let policy = match policy_name.parse::<crate::bridge::AuditPolicy>() {
        Ok(policy) => policy,
        Err(e) => return ToolOutcome::error(e),
    };
    let stock =
        (!stock_text.trim().is_empty()).then(|| crate::bridge::parse_stock_text(stock_text));
    let rules = chem_env::default_rules();
    let report = match crate::bridge::build_audit_route_report_with_policy(
        route,
        format,
        stock.as_ref(),
        &rules,
        policy,
    ) {
        Ok(report) => report,
        Err(e) => return ToolOutcome::error(format!("{e:#}")),
    };
    let structured = match serde_json::to_value(&report) {
        Ok(value) => value,
        Err(e) => return ToolOutcome::error(format!("could not serialize audit report: {e}")),
    };
    let summary = &report.summary;
    let mut text = format!(
        "{} routes audited ({} policy): {} pass, {} fail, {} partial",
        summary.routes_total, policy_name, summary.pass, summary.fail, summary.partial
    );
    if stock.is_none() {
        text.push_str("\nNo stock supplied: the stock check was not evaluated.");
    }
    text.push_str(
        "\nAn audit verdict is not a claim that the synthesis will work in the laboratory.",
    );
    ToolOutcome::ok_structured(text, structured)
}

pub(super) fn legacy_schema_audit_route() -> Value {
    json!({
        "type": "object",
        "properties": {
            "route": {"type": "string", "description": "Route-export JSON text from RENKIN, AiZynthFinder, Syntheseus or SynPlanner (not a file path; gzip is not accepted)"},
            "format": {"type": "string", "description": "auto (default), renkin, interchange, aizynthfinder, syntheseus or synplanner"},
            "policy": {"type": "string", "description": "informational, standard (default) or strict"},
            "stock": {"type": "string", "description": "Optional stock as text, one SMILES per line (an optional name may follow). Without it the stock check is not evaluated."}
        },
        "required": ["route"]
    })
}

pub(super) fn modern_schema_audit_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "route": {"type": "string", "description": "Route-export JSON text from RENKIN, AiZynthFinder, Syntheseus or SynPlanner (not a file path; gzip is not accepted)"},
            "format": {"type": "string", "enum": ["auto", "renkin", "interchange", "aizynthfinder", "syntheseus", "synplanner"], "description": "Default auto"},
            "policy": {"type": "string", "enum": ["informational", "standard", "strict"], "description": "Default standard; policy never hides a finding, it only changes how the verdict is derived"},
            "stock": {"type": "string", "description": "Optional stock as text, one SMILES per line (an optional name may follow). Without it the stock check is not evaluated."}
        },
        "required": ["route"],
        "additionalProperties": false
    })
}

pub(super) fn output_schema_audit_route() -> Value {
    json!({
        "$schema": SCHEMA_2020_12,
        "type": "object",
        "properties": {
            "summary": {
                "type": "object",
                "properties": {
                    "routes_total": {"type": "integer"},
                    "pass": {"type": "integer"},
                    "fail": {"type": "integer"},
                    "partial": {"type": "integer"}
                },
                "required": ["routes_total", "pass", "fail", "partial"]
            },
            "routes": {"type": "array", "items": {"type": "object"}},
            "audit_manifest": {"type": "object"}
        },
        "required": ["summary", "routes", "audit_manifest"]
    })
}
