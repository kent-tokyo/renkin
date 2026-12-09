//! Self-contained HTML route report with 2D molecule depictions
//! (SynPlanner route-visualisation parity).
//!
//! Each route is drawn as a retrosynthetic tree: molecule cards (2D SVG
//! depiction from `chematic-depict`, canonical SMILES, and a terminal badge)
//! joined by reaction labels (rule name and template ID). Each reaction also
//! lists whatever conditions, reported yields, warnings, and references the
//! step carries (rule-author defaults or a `--template-metadata` evidence
//! sidecar), labelled by provenance and never invented. The page has no
//! scripts and no external resources, so it can be archived or attached as
//! evidence as-is. Leaf badges keep RENKIN's identity policy visible: a leaf
//! is `stock` only when it is an exact stock member; an opt-in small-molecule
//! terminal is labelled `size terminal`, never `stock`.
//!
//! Only compiled with the `depict` feature (on by default for native builds;
//! WASM builds use `--no-default-features`).

use std::collections::HashMap;
use std::fmt::Write as _;

use chematic::depict::{RenderOptions, depict_svg_opts};

use crate::chem_env::{ChemEnv, mol_from_smiles};
use crate::display::{
    format_condition_candidate, format_reference, format_reported_yield, format_warning_severity,
};
use crate::evidence::ExampleMatch;
use crate::search::{ReactionStep, Route};

/// Escape text for HTML element content and double-quoted attributes.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Leaf/intermediate classification shown on each molecule card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Target,
    Intermediate,
    Stock,
    SizeTerminal,
    UnresolvedLeaf,
}

impl Role {
    fn label(self) -> &'static str {
        match self {
            Role::Target => "target",
            Role::Intermediate => "intermediate",
            Role::Stock => "stock",
            Role::SizeTerminal => "size terminal",
            Role::UnresolvedLeaf => "not in stock",
        }
    }
    fn class(self) -> &'static str {
        match self {
            Role::Target => "target",
            Role::Intermediate => "intermediate",
            Role::Stock => "stock",
            Role::SizeTerminal => "size",
            Role::UnresolvedLeaf => "unresolved",
        }
    }
}

struct Renderer<'a> {
    env: Option<&'a ChemEnv>,
    svg_cache: HashMap<String, String>,
    /// Without `env`: leaves of the current route already known to be
    /// non-stock size terminals (from a result's `small_molecule_terminal`).
    size_terminal_leaves: std::collections::HashSet<String>,
}

impl Renderer<'_> {
    fn svg(&mut self, smiles: &str) -> String {
        if let Some(svg) = self.svg_cache.get(smiles) {
            return svg.clone();
        }
        let svg = match mol_from_smiles(smiles) {
            Ok(mol) => {
                // Natural size from the layout bounding box: CSS caps large
                // molecules, and small ones are not blown up.
                let opts = RenderOptions {
                    padding: 12.0,
                    ..RenderOptions::default()
                };
                depict_svg_opts(&mol, &opts)
            }
            Err(_) => format!(
                "<div class=\"nodepict\">no depiction<br><code>{}</code></div>",
                escape(smiles)
            ),
        };
        self.svg_cache.insert(smiles.to_owned(), svg.clone());
        svg
    }

    fn leaf_role(&self, smiles: &str) -> Role {
        let Some(env) = self.env else {
            // Search output: every leaf of a completed route is a terminal;
            // the result itself says which ones are size terminals.
            return if self.size_terminal_leaves.contains(smiles) {
                Role::SizeTerminal
            } else {
                Role::Stock
            };
        };
        let in_stock = env.is_building_block_smiles(smiles)
            || mol_from_smiles(smiles).is_ok_and(|mol| env.is_building_block(&mol));
        if in_stock {
            Role::Stock
        } else if env.is_small_molecule_terminal_smiles(smiles) {
            Role::SizeTerminal
        } else {
            Role::UnresolvedLeaf
        }
    }

    fn card(&mut self, out: &mut String, smiles: &str, role: Role) {
        let svg = self.svg(smiles);
        let _ = write!(
            out,
            "<div class=\"mol {cls}\"><div class=\"pic\">{svg}</div>\
             <code class=\"smi\">{smi}</code><span class=\"badge\">{label}</span></div>",
            cls = role.class(),
            smi = escape(smiles),
            label = role.label(),
        );
    }

    fn node(
        &mut self,
        out: &mut String,
        smiles: &str,
        is_root: bool,
        by_target: &HashMap<&str, &ReactionStep>,
        on_path: &mut Vec<String>,
    ) {
        out.push_str("<div class=\"node\">");
        let step = by_target
            .get(smiles)
            .copied()
            .filter(|_| !on_path.iter().any(|s| s == smiles));
        match step {
            None => {
                let role = if is_root {
                    Role::Target
                } else {
                    self.leaf_role(smiles)
                };
                // A depth-0 route's target is itself the terminal.
                let role = if is_root && by_target.is_empty() {
                    self.leaf_role(smiles)
                } else {
                    role
                };
                self.card(out, smiles, role);
            }
            Some(step) => {
                let role = if is_root {
                    Role::Target
                } else {
                    Role::Intermediate
                };
                self.card(out, smiles, role);
                let _ = write!(
                    out,
                    "<div class=\"rxn\"><span class=\"arrow\">&#8658;</span> \
                     <b>{rule}</b> <code>{tid}</code></div>{details}<div class=\"children\">",
                    rule = escape(&step.rule),
                    tid = escape(&step.template_id),
                    details = step_details_html(step),
                );
                on_path.push(smiles.to_owned());
                for precursor in &step.precursors {
                    self.node(out, precursor, false, by_target, on_path);
                }
                on_path.pop();
                out.push_str("</div>");
            }
        }
        out.push_str("</div>");
    }
}

/// Conditions, yields, warnings, and references carried by one step, as an
/// escaped HTML block under its reaction label. Empty when the step carries
/// none: nothing is inferred for templates without curated data.
fn step_details_html(step: &ReactionStep) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(family) = &step.reaction_family {
        lines.push(format!(
            "<span class=\"k\">family</span> {}",
            escape(family)
        ));
    }
    if let Some(c) = &step.conditions {
        let parts: Vec<&str> = [&c.catalyst, &c.solvent, &c.temperature, &c.notes]
            .into_iter()
            .filter_map(|v| v.as_deref())
            .collect();
        if !parts.is_empty() {
            lines.push(format!(
                "<span class=\"k\">default conditions</span> {} \
                 <i>(rule-author default, not literature-derived)</i>",
                escape(&parts.join(", "))
            ));
        }
    }
    if let Some(ev) = &step.evidence {
        for c in &ev.condition_candidates {
            lines.push(format!(
                "<span class=\"k\">template conditions</span> {}",
                escape(&format_condition_candidate(c))
            ));
        }
        for y in &ev.reported_yields {
            lines.push(format!(
                "<span class=\"k\">template reported yield</span> {}",
                escape(&format_reported_yield(y))
            ));
        }
        for resolved in &ev.examples {
            let label = match resolved.match_kind {
                ExampleMatch::ExactSubstrate => "exact-substrate example",
                ExampleMatch::TemplateOnly => "different-substrate precedent",
            };
            let ex = &resolved.example;
            let mut parts: Vec<String> = Vec::new();
            if let Some(c) = &ex.conditions {
                parts.push(format_condition_candidate(c));
            }
            if let Some(y) = &ex.reported_yield {
                parts.push(format!("yield {}", format_reported_yield(y)));
            }
            if let Some(id) = &ex.dataset_record_id {
                parts.push(format!("record {id}"));
            }
            if parts.is_empty() {
                parts.push(ex.id.clone());
            }
            lines.push(format!(
                "<span class=\"k\">{label}</span> {}",
                escape(&parts.join("; "))
            ));
        }
        let remaining = ev.template_examples_total.saturating_sub(ev.examples.len());
        if remaining > 0 {
            lines.push(format!("… and {remaining} more template examples"));
        }
        for w in ev
            .warnings
            .iter()
            .chain(ev.examples.iter().flat_map(|e| e.example.warnings.iter()))
        {
            lines.push(format!(
                "<span class=\"k warn\">warning ({})</span> {}",
                format_warning_severity(w.severity),
                escape(&w.message)
            ));
        }
        if !ev.references.is_empty() {
            let refs: Vec<String> = ev
                .references
                .iter()
                .map(|r| escape(&format_reference(r)))
                .collect();
            lines.push(format!(
                "<span class=\"k\">references</span> {}",
                refs.join("; ")
            ));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("<div class=\"ev\">{}</div>", lines.join("<br>"))
}

fn root_of<'a>(route: &'a Route, fallback: &'a str) -> &'a str {
    let precursors: std::collections::HashSet<&str> = route
        .steps
        .iter()
        .flat_map(|s| s.precursors.iter().map(String::as_str))
        .collect();
    route
        .steps
        .iter()
        .map(|s| s.target.as_str())
        .find(|t| !precursors.contains(t))
        .or_else(|| route.steps.first().map(|s| s.target.as_str()))
        .unwrap_or(fallback)
}

const STYLE: &str = r#"
:root{--bg:#f7f7f5;--fg:#1d1d1b;--muted:#6b6b66;--card:#fff;--line:#c9c9c2;
--stock:#1f7a4d;--size:#9a6b00;--unres:#b3261e;--inter:#3a5a9b;--target:#5b3a9b}
@media (prefers-color-scheme:dark){:root{--bg:#161615;--fg:#ecece8;--muted:#a3a39c;
--card:#232321;--line:#4a4a45}}
*{box-sizing:border-box}body{margin:0;padding:24px 16px;background:var(--bg);color:var(--fg);
font:14px/1.45 system-ui,-apple-system,Segoe UI,sans-serif}
main{max-width:1200px;margin:0 auto}h1{font-size:20px;margin:0 0 4px}
.sub{color:var(--muted);margin:0 0 20px}.note{color:var(--muted);font-size:12px;margin-top:28px}
section.route{background:var(--card);border:1px solid var(--line);border-radius:10px;
padding:14px 16px;margin:0 0 18px;overflow-x:auto}
section.route h2{font-size:16px;margin:0 0 4px}.metrics{color:var(--muted);font-size:12px;margin:0 0 10px}
code{font:12px ui-monospace,SFMono-Regular,Menlo,monospace;word-break:break-all}
.tree{display:flex;align-items:flex-start}
.node{display:flex;flex-direction:column;align-items:flex-start;gap:4px}
.children{display:flex;flex-wrap:nowrap;align-items:flex-start;gap:14px;margin-left:14px;
padding:8px 0 4px 14px;border-left:2px solid var(--line)}
.mol{display:inline-flex;flex-direction:column;gap:4px;margin:6px 0;padding:6px;border-radius:8px;
border:1px solid var(--line);background:#fff;color:#1d1d1b;max-width:230px}
.mol .pic svg{display:block;width:auto;height:auto;max-width:200px;max-height:150px}
.mol.target{max-width:420px}.mol.target .pic svg{max-width:400px;max-height:280px}
.mol .smi{font-size:11px}
.badge{align-self:flex-start;font-size:11px;padding:1px 7px;border-radius:999px;color:#fff}
.stock .badge{background:var(--stock)}.size .badge{background:var(--size)}
.unresolved .badge{background:var(--unres)}.intermediate .badge{background:var(--inter)}
.target .badge{background:var(--target)}
.rxn{margin:0 0 0 6px;white-space:nowrap;color:var(--muted);font-size:12px}.rxn b{color:var(--fg)}
.arrow{font-size:14px}.nodepict{padding:20px;color:#6b6b66}
.ev{margin:0 0 0 6px;max-width:520px;font-size:12px;color:var(--muted)}
.ev .k{color:var(--fg);font-weight:600}.ev .warn{color:var(--unres)}
"#;

/// Render `routes` for `target` as a self-contained HTML page.
///
/// `env`, when given, classifies each leaf as exact `stock`, opt-in
/// `size terminal`, or `not in stock`. Without it every leaf of a completed
/// route is shown as a terminal (`stock`).
pub fn routes_html_report(target: &str, routes: &[Route], env: Option<&ChemEnv>) -> String {
    routes_html_report_with_size_terminals(target, routes, env, &[])
}

/// [`routes_html_report`] with, per route (same order), the leaves already
/// known to be non-stock size terminals. Used when rendering a saved result
/// without its stock (`env = None`).
pub fn routes_html_report_with_size_terminals(
    target: &str,
    routes: &[Route],
    env: Option<&ChemEnv>,
    size_terminals: &[Vec<String>],
) -> String {
    let mut renderer = Renderer {
        env,
        svg_cache: HashMap::new(),
        size_terminal_leaves: std::collections::HashSet::new(),
    };
    let mut body = String::new();
    if routes.is_empty() {
        body.push_str("<p>No route was found.</p>");
    }
    for (index, route) in routes.iter().enumerate() {
        let by_target: HashMap<&str, &ReactionStep> = route
            .steps
            .iter()
            .rev() // the first step for a target wins, matching display::build_tree
            .map(|s| (s.target.as_str(), s))
            .collect();
        let _ = write!(
            body,
            "<section class=\"route\"><h2>Route {n}</h2><p class=\"metrics\">{steps} step(s) · \
             depth {depth} · score {score:.3} · route cost {cost:.3} · success probability \
             {sp:.3} · building blocks {bbs}</p><div class=\"tree\">",
            n = index + 1,
            steps = route.steps.len(),
            depth = route.depth,
            score = route.score,
            cost = route.route_cost,
            sp = route.success_probability,
            bbs = route.building_blocks.len(),
        );
        renderer.size_terminal_leaves = size_terminals
            .get(index)
            .map(|leaves| leaves.iter().cloned().collect())
            .unwrap_or_default();
        let root = root_of(route, target);
        renderer.node(&mut body, root, true, &by_target, &mut Vec::new());
        body.push_str("</div></section>");
    }
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>RENKIN routes</title><style>{STYLE}</style></head><body><main>\
         <h1>RENKIN routes</h1><p class=\"sub\">Target <code>{target}</code> · {count} route(s)</p>\
         {body}<p class=\"note\">Generated by RENKIN {version}. Depictions by chematic-depict. \
         A route is a structural retrosynthetic proposal, not a claim of laboratory \
         feasibility, yield, or safety. Conditions, yields, and references are shown only \
         where a rule author or a supplied evidence sidecar recorded them; they describe \
         cited precedent, not a prediction for this route. Badges: <b>stock</b> = exact standardized \
         stock member; <b>size terminal</b> = opt-in small-molecule terminal, not stock.</p>\
         </main></body></html>",
        target = escape(target),
        count = routes.len(),
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// Render a saved RENKIN search result (the CLI's JSON output or Python
/// `find_routes()` string) without re-running the search. Only the fields
/// the report draws are read; `small_molecule_terminal.non_stock_leaves`,
/// when present, labels size terminals.
pub fn routes_html_from_result_json(
    result_json: &str,
    env: Option<&ChemEnv>,
) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct StepInput {
        rule: String,
        template_id: String,
        target: String,
        precursors: Vec<String>,
        #[serde(default)]
        conditions: Option<crate::search::ReactionConditions>,
        #[serde(default)]
        reaction_family: Option<String>,
        #[serde(default)]
        evidence: Option<crate::evidence::StepEvidence>,
    }
    #[derive(serde::Deserialize)]
    struct RouteInput {
        steps: Vec<StepInput>,
        #[serde(default)]
        depth: u32,
        #[serde(default)]
        score: f64,
        #[serde(default)]
        building_blocks: Vec<String>,
        #[serde(default)]
        route_cost: f64,
        #[serde(default)]
        success_probability: f64,
    }
    #[derive(serde::Deserialize, Default)]
    struct SizeInput {
        #[serde(default)]
        non_stock_leaves: Vec<Vec<String>>,
    }
    #[derive(serde::Deserialize)]
    struct ResultInput {
        target: String,
        #[serde(default)]
        routes: Vec<RouteInput>,
        #[serde(default)]
        small_molecule_terminal: Option<SizeInput>,
    }
    let parsed: ResultInput = serde_json::from_str(result_json)
        .map_err(|e| anyhow::anyhow!("not a RENKIN search result: {e}"))?;
    let routes: Vec<Route> = parsed
        .routes
        .into_iter()
        .map(|route| Route {
            steps: route
                .steps
                .into_iter()
                .map(|step| ReactionStep {
                    rule: step.rule,
                    template_id: step.template_id,
                    target: step.target,
                    precursors: step.precursors,
                    conditions: step.conditions,
                    atom_economy: None,
                    atom_economy_raw_percent: None,
                    atom_economy_status: crate::search::AtomEconomyStatus::NotEvaluable,
                    step_confidence: 0.0,
                    procedure_hint: None,
                    reaction_family: step.reaction_family,
                    metadata_source: None,
                    metadata_scope: None,
                    evidence: step.evidence,
                })
                .collect(),
            depth: route.depth,
            score: route.score,
            building_blocks: route.building_blocks,
            confidence: 0.0,
            convergency: 0.0,
            success_probability: route.success_probability,
            route_cost: route.route_cost,
        })
        .collect();
    let size_terminals = parsed
        .small_molecule_terminal
        .unwrap_or_default()
        .non_stock_leaves;
    Ok(routes_html_report_with_size_terminals(
        &parsed.target,
        &routes,
        env,
        &size_terminals,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::AtomEconomyStatus;

    fn step(target: &str, precursors: &[&str]) -> ReactionStep {
        ReactionStep {
            rule: "ester_cleavage".to_owned(),
            template_id: "rule:ester_cleavage".to_owned(),
            target: target.to_owned(),
            precursors: precursors.iter().map(|p| (*p).to_owned()).collect(),
            conditions: None,
            atom_economy: None,
            atom_economy_raw_percent: None,
            atom_economy_status: AtomEconomyStatus::NotEvaluable,
            step_confidence: 1.0,
            procedure_hint: None,
            reaction_family: None,
            metadata_source: None,
            metadata_scope: None,
            evidence: None,
        }
    }

    fn route(steps: Vec<ReactionStep>, bbs: &[&str]) -> Route {
        Route {
            depth: steps.len() as u32,
            steps,
            score: 1.0,
            building_blocks: bbs.iter().map(|s| (*s).to_owned()).collect(),
            confidence: 1.0,
            convergency: 0.0,
            success_probability: 0.5,
            route_cost: 0.0,
        }
    }

    const ASPIRIN: &str = "CC(=O)Oc1ccccc1C(=O)O";

    #[test]
    fn report_is_self_contained_and_classifies_leaves() {
        let env = ChemEnv::in_memory(&["O=C(O)c1ccccc1O"]).with_small_molecule_terminal(4);
        let routes = vec![route(
            vec![step(ASPIRIN, &["CC(=O)O", "O=C(O)c1ccccc1O"])],
            &["CC(=O)O", "O=C(O)c1ccccc1O"],
        )];
        let html = routes_html_report(ASPIRIN, &routes, Some(&env));
        assert!(html.starts_with("<!doctype html>"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("http://") || html.contains("http://www.w3.org"));
        assert_eq!(html.matches("<svg").count(), 3, "target + two leaves");
        assert!(html.contains("class=\"mol target\""));
        assert!(html.contains("class=\"mol stock\""));
        assert!(
            html.contains("class=\"mol size\""),
            "acetic acid is a size terminal"
        );
        assert!(html.contains("rule:ester_cleavage"));
    }

    #[test]
    fn repeated_molecules_reuse_depictions_and_text_is_escaped() {
        let mut renderer = Renderer {
            env: None,
            svg_cache: HashMap::new(),
            size_terminal_leaves: std::collections::HashSet::new(),
        };
        let first = renderer.svg("CCO");
        let second = renderer.svg("CCO");
        assert_eq!(first, second);
        assert_eq!(renderer.svg_cache.len(), 1);
        assert!(renderer.svg("not((smiles").contains("no depiction"));
        assert_eq!(escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&#39;");
    }

    #[test]
    fn saved_result_json_renders_with_size_terminal_labels() {
        let json = serde_json::json!({
            "target": ASPIRIN,
            "routes_found": 1,
            "routes": [{
                "steps": [{
                    "rule": "ester_cleavage",
                    "template_id": "rule:ester_cleavage",
                    "target": ASPIRIN,
                    "precursors": ["CC(=O)O", "O=C(O)c1ccccc1O"],
                    "step_confidence": 1.0
                }],
                "depth": 1,
                "score": 1.0,
                "building_blocks": ["CC(=O)O", "O=C(O)c1ccccc1O"],
                "route_cost": 0.0,
                "success_probability": 0.5
            }],
            "small_molecule_terminal": {"max_heavy_atoms": 4, "non_stock_leaves": [["CC(=O)O"]]}
        });
        let html = routes_html_from_result_json(&json.to_string(), None).unwrap();
        assert!(html.contains("class=\"mol size\""));
        assert!(html.contains("class=\"mol stock\""));
        assert!(routes_html_from_result_json("{}", None).is_err());
    }

    #[test]
    fn empty_and_depth_zero_routes_render() {
        let empty = routes_html_report(ASPIRIN, &[], None);
        assert!(empty.contains("No route was found."));
        let env = ChemEnv::in_memory(&["CCO"]);
        let buy = routes_html_report("CCO", &[route(Vec::new(), &["CCO"])], Some(&env));
        assert!(buy.contains("class=\"mol stock\""));
        assert_eq!(buy.matches("<svg").count(), 1);
    }

    #[test]
    fn reaction_conditions_yields_and_references_render_escaped() {
        // Issue #41: the HTML report shows what each step carries, labelled by
        // provenance, and survives a round trip through saved JSON output.
        use crate::evidence::{
            ConditionCandidate, EvidenceReference, EvidenceScope, MetadataSource, ReferenceKind,
            ReportedYield, StepEvidence, YieldBasis, YieldPercentage,
        };
        use crate::search::ReactionConditions;
        let mut s = step(ASPIRIN, &["CC(=O)O", "O=C(O)c1ccccc1O"]);
        s.reaction_family = Some("esterification".to_owned());
        s.conditions = Some(ReactionConditions {
            catalyst: Some("H2SO4".to_owned()),
            solvent: None,
            temperature: Some("reflux".to_owned()),
            notes: None,
        });
        s.evidence = Some(StepEvidence {
            condition_candidates: vec![ConditionCandidate {
                catalysts: vec![],
                reagents: vec!["Ac2O".to_owned()],
                bases: vec![],
                solvents: vec!["<toluene>".to_owned()],
                temperature_c: None,
                time_hours: None,
                atmosphere: None,
                notes: None,
                source: MetadataSource::Literature,
                scope: EvidenceScope::Template,
                reference_ids: vec!["r1".to_owned()],
            }],
            reported_yields: vec![ReportedYield {
                percentage: YieldPercentage::Single(78.0),
                basis: YieldBasis::Isolated,
                source: MetadataSource::Literature,
                scope: EvidenceScope::Template,
                reference_ids: vec!["r1".to_owned()],
            }],
            references: vec![EvidenceReference {
                id: "r1".to_owned(),
                kind: ReferenceKind::Patent,
                identifier: "US1234567".to_owned(),
                title: None,
            }],
            examples: vec![crate::evidence::ResolvedReactionExample {
                match_kind: crate::evidence::ExampleMatch::ExactSubstrate,
                example: crate::evidence::ReactionExample {
                    id: "ex-1".to_owned(),
                    target_smiles: ASPIRIN.to_owned(),
                    precursor_smiles: vec!["CC(=O)O".to_owned(), "O=C(O)c1ccccc1O".to_owned()],
                    conditions: None,
                    reported_yield: None,
                    warnings: vec![],
                    reference_ids: vec!["r1".to_owned()],
                    dataset_record_id: Some("ord:ds:rxn-1".to_owned()),
                    notes: None,
                },
            }],
            template_examples_total: 1,
            ..StepEvidence::default()
        });
        let routes = vec![route(vec![s], &["CC(=O)O", "O=C(O)c1ccccc1O"])];
        let html = routes_html_report(ASPIRIN, &routes, None);
        assert!(html.contains("H2SO4, reflux"));
        assert!(html.contains("not literature-derived"));
        assert!(html.contains("Ac2O, &lt;toluene&gt;"));
        assert!(html.contains("78% isolated"));
        assert!(html.contains("Patent US1234567"));
        assert!(!html.contains("<toluene>"));

        let saved = serde_json::json!({"target": ASPIRIN, "routes": routes});
        let round_trip = routes_html_from_result_json(&saved.to_string(), None).unwrap();
        assert!(round_trip.contains("78% isolated"));
        assert!(round_trip.contains("Patent US1234567"));
        assert!(round_trip.contains("H2SO4, reflux"));
        assert!(round_trip.contains("exact-substrate example</span> record ord:ds:rxn-1"));

        let bare = routes_html_report(
            ASPIRIN,
            &[route(
                vec![step(ASPIRIN, &["CC(=O)O", "O=C(O)c1ccccc1O"])],
                &[],
            )],
            None,
        );
        assert!(!bare.contains("class=\"ev\""), "nothing is invented");
    }

    #[test]
    fn precedent_examples_warnings_and_remainder_render() {
        use crate::evidence::{
            ConditionCandidate, EvidenceScope, ExampleMatch, MetadataSource, ReactionExample,
            ReactionWarning, ReportedYield, ResolvedReactionExample, StepEvidence, WarningSeverity,
            YieldBasis, YieldPercentage,
        };
        fn example(id: &str, with_data: bool) -> ReactionExample {
            ReactionExample {
                id: id.to_owned(),
                target_smiles: ASPIRIN.to_owned(),
                precursor_smiles: vec!["CC(=O)O".to_owned()],
                conditions: with_data.then(|| ConditionCandidate {
                    catalysts: vec![],
                    reagents: vec!["AcCl".to_owned()],
                    bases: vec!["pyridine".to_owned()],
                    solvents: vec![],
                    temperature_c: None,
                    time_hours: None,
                    atmosphere: None,
                    notes: None,
                    source: MetadataSource::DatasetRecord,
                    scope: EvidenceScope::SubstrateSpecific,
                    reference_ids: vec![],
                }),
                reported_yield: with_data.then(|| ReportedYield {
                    percentage: YieldPercentage::Single(64.0),
                    basis: YieldBasis::Assay,
                    source: MetadataSource::DatasetRecord,
                    scope: EvidenceScope::SubstrateSpecific,
                    reference_ids: vec![],
                }),
                warnings: if with_data {
                    vec![ReactionWarning {
                        code: "exotherm".to_owned(),
                        severity: WarningSeverity::High,
                        message: "Addition is exothermic.".to_owned(),
                        source: MetadataSource::DatasetRecord,
                        scope: EvidenceScope::SubstrateSpecific,
                        reference_ids: vec![],
                    }]
                } else {
                    vec![]
                },
                reference_ids: vec![],
                dataset_record_id: None,
                notes: None,
            }
        }
        let mut s = step(ASPIRIN, &["CC(=O)O"]);
        s.reaction_family = None;
        s.evidence = Some(StepEvidence {
            warnings: vec![ReactionWarning {
                code: "competing_hydrolysis".to_owned(),
                severity: WarningSeverity::Low,
                message: "Aqueous workup can hydrolyse the ester.".to_owned(),
                source: MetadataSource::Literature,
                scope: EvidenceScope::Template,
                reference_ids: vec![],
            }],
            examples: vec![
                ResolvedReactionExample {
                    match_kind: ExampleMatch::TemplateOnly,
                    example: example("ex-with-data", true),
                },
                ResolvedReactionExample {
                    match_kind: ExampleMatch::TemplateOnly,
                    example: example("ex-bare", false),
                },
            ],
            template_examples_total: 5,
            ..StepEvidence::default()
        });
        let html = routes_html_report(ASPIRIN, &[route(vec![s], &["CC(=O)O"])], None);
        assert!(
            html.contains("different-substrate precedent</span> AcCl, pyridine; yield 64% assay")
        );
        assert!(
            html.contains("different-substrate precedent</span> ex-bare"),
            "an example with no recorded data falls back to its id"
        );
        assert!(html.contains("… and 3 more template examples"));
        assert!(html.contains("warning (high)</span> Addition is exothermic."));
        assert!(html.contains("warning (low)</span> Aqueous workup can hydrolyse the ester."));
        assert!(!html.contains("family</span>"), "no family was assigned");
    }
}
