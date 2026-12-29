//! Writes `Cases.antt`: inputs and the verdicts RENKIN gave for them. The
//! models in `verification/rattle/antt` then judge every case.
//!
//! Only RENKIN's public API is used, so no production code is changed for this.
//! `audit_document_with_policy` reduces a report to two flags internally; here
//! the same list of check results is rebuilt from the report's public fields.
//!
//! Usage: `renkin-verify SEED CASES`

#![forbid(unsafe_code)]

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;

use renkin::bridge::audit::{
    AuditFindingCode, AuditPolicy, AuditReport, AuditSeverity, AuditStatus, CheckStatus,
    audit_document_with_policy, audit_with_policy,
};
use renkin::bridge::route_graph::{
    ParseOutcome, ReactionEvidence, RouteDocument, RouteNode, RouteSource,
};
use renkin::chem_env::RetroRule;
use renkin::synthesizability::ElementAccountingStatus;
use renkin::validation::{RouteValidationStatus, StepValidationStatus, aggregate_route};

/// Every step list up to this length is checked, on top of the random ones.
const EXHAUSTIVE_STEPS: u32 = 6;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u64) as usize]
    }
}

fn list(items: &[&str]) -> String {
    let mut s = String::from("(");
    for item in items {
        let _ = write!(s, "{item} ∷ ");
    }
    s.push_str("[])");
    s
}

const SMILES: &[&str] = &["C", "O", "N", "CO", "CC", "CN", "CCO", "[Na+]"];

fn leaf(smiles: &str, is_stock_leaf: Option<bool>) -> RouteNode {
    RouteNode {
        canonical_smiles: smiles.to_string(),
        is_stock_leaf,
        reaction_evidence: None,
        children: Vec::new(),
    }
}

fn evidence() -> ReactionEvidence {
    ReactionEvidence::RenkinTemplate {
        template_id: "t1".to_string(),
        declared_smirks: None,
    }
}

fn random_node(rng: &mut Rng, depth: u32) -> RouteNode {
    let smiles = rng.pick(SMILES);
    if depth == 0 || rng.below(3) == 0 {
        return leaf(
            smiles,
            rng.pick(&[Some(true), Some(true), Some(false), None]),
        );
    }
    let children = (0..1 + rng.below(3))
        .map(|_| random_node(rng, depth - 1))
        .collect();
    RouteNode {
        canonical_smiles: smiles.to_string(),
        is_stock_leaf: Some(false),
        reaction_evidence: (rng.below(3) != 0).then(evidence),
        children,
    }
}

/// A one-step route the test rule reproduces (`good`) or does not.
fn one_step(good: bool) -> RouteNode {
    let second = if good { "O" } else { "N" };
    RouteNode {
        canonical_smiles: "CO".to_string(),
        is_stock_leaf: Some(false),
        reaction_evidence: Some(evidence()),
        children: vec![leaf("C", Some(true)), leaf(second, Some(true))],
    }
}

/// The report's check results as the model's items.
fn items(report: &AuditReport) -> Vec<&'static str> {
    let check = |status| match status {
        CheckStatus::Pass => "clear",
        CheckStatus::Fail => "failed",
        CheckStatus::NotEvaluable => "not_evaluable",
    };
    let mut out: Vec<&'static str> = report
        .findings
        .iter()
        .map(|f| match f.severity {
            AuditSeverity::Gating => "failed",
            AuditSeverity::Informational => "clear",
        })
        .collect();
    if report.reaction_steps_parseable == Some(false) {
        out.push("failed");
    }
    if let Some(stock) = &report.stock_validation {
        out.push(check(stock.status));
    }
    if let Some(element) = report.target_element_accounting_status {
        out.push(match element {
            ElementAccountingStatus::NotEvaluable => "not_evaluable",
            // an unaccounted element is carried by its gating finding
            _ => "clear",
        });
    }
    out.extend(
        report
            .steps
            .iter()
            .map(|s| check(s.forward_validation.status)),
    );
    out
}

struct Cases {
    body: String,
    ids: usize,
}

impl Cases {
    fn push(&mut self, check: String) {
        let _ = writeln!(
            self.body,
            "case{} : Bool\ncase{} = {check}\n",
            self.ids, self.ids
        );
        self.ids += 1;
    }
}

fn audit_case(
    cases: &mut Cases,
    seen: &mut BTreeSet<String>,
    policy: AuditPolicy,
    r: &AuditReport,
) {
    let status = match r.status {
        AuditStatus::Pass => "pass",
        AuditStatus::Partial => "partial",
        AuditStatus::Fail => "fail",
    };
    let items = items(r);
    seen.insert(format!(
        "{} failed={} not_evaluable={}",
        policy.as_str(),
        items.contains(&"failed"),
        items.contains(&"not_evaluable"),
    ));
    cases.push(format!(
        "agree_audit {} {} {status}",
        policy.as_str(),
        list(&items)
    ));
}

const POLICIES: [AuditPolicy; 3] = [
    AuditPolicy::Informational,
    AuditPolicy::Standard,
    AuditPolicy::Strict,
];

fn audit_cases(cases: &mut Cases, rng: &mut Rng, count: usize) {
    let rules = [RetroRule {
        name: "co_aliphatic_cleavage".to_string(),
        template_id: "t1".to_string(),
        smirks: "[C:1][O:2]>>[C:1].[O:2]".to_string(),
        ..Default::default()
    }];
    let mut seen = BTreeSet::new();
    // Fixed routes in which each source of a flag can stand alone: a random
    // route rarely has, say, a missing stock as its only open check.
    let every_smiles: HashSet<String> = SMILES.iter().map(|s| s.to_string()).collect();
    for root in [one_step(true), one_step(false), leaf("CO", Some(true))] {
        let document = RouteDocument {
            source: RouteSource::Renkin,
            root,
            step_count_collapsed_edges: 0,
        };
        for stock in [Some(&every_smiles), None] {
            for rules in [Some(&rules[..]), None] {
                for policy in POLICIES {
                    let report = audit_document_with_policy(&document, stock, rules, policy);
                    audit_case(cases, &mut seen, policy, &report);
                }
            }
        }
    }
    for n in 0..count {
        let root = match n % 4 {
            0 => one_step(rng.below(2) == 0),
            _ => random_node(rng, 3),
        };
        let document = RouteDocument {
            source: RouteSource::Renkin,
            root,
            step_count_collapsed_edges: 0,
        };
        let stock: Option<HashSet<String>> = (n % 4 == 0 || rng.below(4) != 0).then(|| {
            SMILES
                .iter()
                .filter(|_| n % 4 == 0 || rng.below(4) != 0)
                .map(|s| s.to_string())
                .collect()
        });
        let rules = (n % 4 == 0 || rng.below(4) != 0).then_some(&rules[..]);
        for policy in POLICIES {
            let report = audit_document_with_policy(&document, stock.as_ref(), rules, policy);
            audit_case(cases, &mut seen, policy, &report);
        }
    }
    // Parse failures: any mix of defect codes, including none at all.
    let codes = [
        AuditFindingCode::MultipleOrZeroRoots,
        AuditFindingCode::CycleDetected,
        AuditFindingCode::ChargeImbalance,
    ];
    for mask in 0..1u32 << codes.len() {
        let outcome = ParseOutcome {
            source: RouteSource::Renkin,
            document: None,
            parseable: false,
            defects: (0..codes.len())
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| codes[i])
                .collect(),
        };
        for policy in POLICIES {
            audit_case(
                cases,
                &mut seen,
                policy,
                &audit_with_policy(&outcome, None, None, policy),
            );
        }
    }
    // 3 policies x failed yes/no x not_evaluable yes/no
    assert_eq!(
        seen.len(),
        12,
        "some combinations were never generated: {seen:?}"
    );
}

const STEPS: [(StepValidationStatus, &str); 3] = [
    (StepValidationStatus::Valid, "V.valid"),
    (StepValidationStatus::Invalid, "V.invalid"),
    (StepValidationStatus::NotEvaluable, "V.unevaluable"),
];

fn route_case(cases: &mut Cases, picks: &[usize]) {
    let statuses: Vec<_> = picks.iter().map(|&i| STEPS[i].0).collect();
    let names: Vec<_> = picks.iter().map(|&i| STEPS[i].1).collect();
    let got = match aggregate_route(&statuses) {
        RouteValidationStatus::Validated => "V.validated",
        RouteValidationStatus::Invalid => "V.rejected",
        RouteValidationStatus::PartiallyValidated => "V.partially",
        RouteValidationStatus::NotEvaluable => "V.unchecked",
    };
    cases.push(format!("agree_route {} {got}", list(&names)));
}

fn route_cases(cases: &mut Cases, rng: &mut Rng, count: usize) {
    for len in 0..=EXHAUSTIVE_STEPS {
        for mut n in 0..3usize.pow(len) {
            let picks: Vec<usize> = (0..len)
                .map(|_| {
                    let digit = n % 3;
                    n /= 3;
                    digit
                })
                .collect();
            route_case(cases, &picks);
        }
    }
    // longer lists; some without `invalid` so the other three verdicts occur
    for _ in 0..count {
        let choices: &[usize] = rng.pick(&[&[0, 1, 2][..], &[0, 2], &[0], &[2]]);
        let picks: Vec<usize> = (0..7 + rng.below(30)).map(|_| rng.pick(choices)).collect();
        route_case(cases, &picks);
    }
}

fn main() {
    let args: Vec<u64> = std::env::args()
        .skip(1)
        .map(|a| a.parse().expect("usage: renkin-verify SEED CASES"))
        .collect();
    let [seed, count] = args[..] else {
        panic!("usage: renkin-verify SEED CASES");
    };
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut cases = Cases {
        body: String::new(),
        ids: 0,
    };
    audit_cases(&mut cases, &mut rng, count as usize);
    route_cases(&mut cases, &mut rng, count as usize);

    let ids: Vec<String> = (0..cases.ids).map(|i| format!("({i}, case{i})")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    println!(
        "from Prim.Native.Nat use ℕ\n\
         from renkin.Audit use clear, fail, failed, informational, not_evaluable, partial, pass, standard, strict\n\
         from renkin.Check use agree_audit, agree_route, rejected_ids\n\
         use renkin.Validation as V\n\
         from std.Bool use Bool\n\
         from std.List use List, [], ◌∷◌\n\n\
         {}result : List ℕ\nresult = rejected_ids {}",
        cases.body,
        list(&ids)
    );
}
