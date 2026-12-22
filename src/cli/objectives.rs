//! Multi-objective parsing and Pareto front.

use renkin::search;

#[derive(Clone, Copy)]
pub(crate) enum ObjField {
    Cost,
    SuccessProb,
    Steps,
    Depth,
    Confidence,
    Convergency,
    AtomEconomy,
}

#[derive(Clone, Copy)]
pub(crate) enum ObjDir {
    Min,
    Max,
}

impl ObjField {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ObjField::Cost => "cost",
            ObjField::SuccessProb => "success_probability",
            ObjField::Steps => "steps",
            ObjField::Depth => "depth",
            ObjField::Confidence => "confidence",
            ObjField::Convergency => "convergency",
            ObjField::AtomEconomy => "atom_economy",
        }
    }
}

impl ObjDir {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ObjDir::Min => "min",
            ObjDir::Max => "max",
        }
    }
}

pub(crate) fn parse_objectives(spec: &str) -> Vec<(ObjField, ObjDir)> {
    spec.split(',')
        .filter_map(|part| {
            let (field, dir) = part.trim().split_once(':')?;
            let f = match field.trim() {
                "cost" => ObjField::Cost,
                "success_probability" | "success" => ObjField::SuccessProb,
                "steps" => ObjField::Steps,
                "depth" => ObjField::Depth,
                "confidence" => ObjField::Confidence,
                "convergency" => ObjField::Convergency,
                "atom_economy" | "atom_economy_avg" => ObjField::AtomEconomy,
                _ => return None,
            };
            let d = match dir.trim() {
                "min" => ObjDir::Min,
                "max" => ObjDir::Max,
                _ => return None,
            };
            Some((f, d))
        })
        .collect()
}

/// Route-level atom-economy objective: `None` (not evaluable) as soon as
/// any step isn't `Normal`, rather than silently averaging over only the
/// evaluable steps and hiding the rest -- averaging a good step with an
/// omitted bad one would report a route with a real problem as if it had
/// none (Issue #79 review round 2).
pub(crate) fn atom_economy_objective(route: &search::Route) -> Option<f64> {
    if route.steps.is_empty()
        || route
            .steps
            .iter()
            .any(|s| s.atom_economy_status != search::AtomEconomyStatus::Normal)
    {
        return None;
    }
    let sum: f64 = route
        .steps
        .iter()
        .map(|s| s.atom_economy.expect("Normal must carry a value"))
        .sum();
    Some(sum / route.steps.len() as f64)
}

/// `None` for every field means "not evaluable"; only `AtomEconomy` can
/// currently produce one. Every other field is always `Some`.
pub(crate) fn obj_value(route: &search::Route, field: ObjField) -> Option<f64> {
    match field {
        ObjField::Cost => Some(route.route_cost),
        ObjField::SuccessProb => Some(route.success_probability),
        ObjField::Steps => Some(route.steps.len() as f64),
        ObjField::Depth => Some(route.depth as f64),
        ObjField::Confidence => Some(route.confidence),
        ObjField::Convergency => Some(route.convergency),
        ObjField::AtomEconomy => atom_economy_objective(route),
    }
}

/// Compares `b`'s value against `a`'s under `dir`, returning
/// `(b_is_better, b_is_worse)`. A `None` (not-evaluable) value is always
/// worse than any `Some` value on that objective, regardless of `dir` --
/// evaluable beats non-evaluable, never converted to 0 or ±infinity. Two
/// `None`s tie (neither better nor worse).
pub(crate) fn obj_compare(dir: ObjDir, a: Option<f64>, b: Option<f64>) -> (bool, bool) {
    match (a, b) {
        (None, None) => (false, false),
        (Some(_), None) => (false, true),
        (None, Some(_)) => (true, false),
        (Some(va), Some(vb)) => match dir {
            ObjDir::Min => (vb < va, vb > va),
            ObjDir::Max => (vb > va, vb < va),
        },
    }
}

/// Returns true if route `b` dominates route `a`
/// (b is no worse on all objectives, strictly better on at least one).
pub(crate) fn dominates(a: &search::Route, b: &search::Route, objs: &[(ObjField, ObjDir)]) -> bool {
    let mut all_no_worse = true;
    let mut any_better = false;
    for &(field, dir) in objs {
        let va = obj_value(a, field);
        let vb = obj_value(b, field);
        let (b_better, b_worse) = obj_compare(dir, va, vb);
        if b_worse {
            all_no_worse = false;
        }
        if b_better {
            any_better = true;
        }
    }
    all_no_worse && any_better
}

pub(crate) fn pareto_front_indices(
    routes: &[search::Route],
    objs: &[(ObjField, ObjDir)],
) -> Vec<usize> {
    (0..routes.len())
        .filter(|&i| !(0..routes.len()).any(|j| j != i && dominates(&routes[i], &routes[j], objs)))
        .collect()
}

pub(crate) fn tradeoff_label(
    idx: usize,
    front: &[usize],
    routes: &[search::Route],
    objs: &[(ObjField, ObjDir)],
) -> Option<String> {
    let mut labels: Vec<&'static str> = Vec::new();
    for &(field, dir) in objs {
        let my_val = obj_value(&routes[idx], field);
        // A route whose own value on this objective isn't evaluable is
        // never the unique best on it, even on a singleton front.
        if my_val.is_none() {
            continue;
        }
        let is_unique_best = front.iter().filter(|&&j| j != idx).all(|&j| {
            let other = obj_value(&routes[j], field);
            obj_compare(dir, other, my_val).0
        });
        if is_unique_best {
            labels.push(match (field, dir) {
                (ObjField::Cost, ObjDir::Min) => "cheapest",
                (ObjField::SuccessProb, ObjDir::Max) => "most_reliable",
                (ObjField::Steps, ObjDir::Min) | (ObjField::Depth, ObjDir::Min) => "shortest",
                (ObjField::Confidence, ObjDir::Max) => "highest_confidence",
                (ObjField::Convergency, ObjDir::Max) => "most_convergent",
                (ObjField::AtomEconomy, ObjDir::Max) => "best_atom_economy",
                _ => continue,
            });
        }
    }
    if labels.is_empty() {
        None
    } else {
        Some(labels.join("_and_"))
    }
}

#[cfg(test)]
mod pareto_tests {
    use super::*;
    use crate::cli::constraints::{ConstraintSpec, apply_constraints};

    fn step(
        atom_economy_status: search::AtomEconomyStatus,
        atom_economy: Option<f64>,
    ) -> search::ReactionStep {
        search::ReactionStep {
            rule: "ester_cleavage".to_string(),
            template_id: "rule:ester_cleavage".to_string(),
            target: "CC(=O)Oc1ccccc1".to_string(),
            precursors: vec!["CC(=O)O".to_string(), "Oc1ccccc1".to_string()],
            conditions: None,
            atom_economy,
            atom_economy_raw_percent: atom_economy,
            atom_economy_status,
            step_confidence: 1.0,
            procedure_hint: None,
            reaction_family: None,
            metadata_source: None,
            metadata_scope: None,
            evidence: None,
        }
    }

    fn route(steps: Vec<search::ReactionStep>) -> search::Route {
        search::Route {
            steps,
            depth: 1,
            score: 1.0,
            building_blocks: vec![],
            confidence: 1.0,
            convergency: 1.0,
            success_probability: 1.0,
            route_cost: 1.0,
        }
    }

    #[test]
    fn atom_economy_objective_is_average_when_all_steps_normal() {
        let r = route(vec![
            step(search::AtomEconomyStatus::Normal, Some(90.0)),
            step(search::AtomEconomyStatus::Normal, Some(80.0)),
        ]);
        assert_eq!(atom_economy_objective(&r), Some(85.0));
    }

    #[test]
    fn atom_economy_objective_is_none_when_any_step_is_above_expected_range() {
        // One good step (90%) averaged with one route-defect step must not
        // hide the defect behind a plausible-looking mean.
        let r = route(vec![
            step(search::AtomEconomyStatus::Normal, Some(90.0)),
            step(search::AtomEconomyStatus::AboveExpectedRange, None),
        ]);
        assert_eq!(atom_economy_objective(&r), None);
    }

    #[test]
    fn atom_economy_objective_is_none_when_any_step_is_not_evaluable() {
        let r = route(vec![
            step(search::AtomEconomyStatus::Normal, Some(90.0)),
            step(search::AtomEconomyStatus::NotEvaluable, None),
        ]);
        assert_eq!(atom_economy_objective(&r), None);
    }

    #[test]
    fn atom_economy_objective_is_none_for_a_zero_step_route() {
        assert_eq!(atom_economy_objective(&route(vec![])), None);
    }

    #[test]
    fn max_route_cost_constraint_keeps_boundary_and_filters_expensive_routes() {
        let mut affordable = route(vec![]);
        affordable.route_cost = 10.0;
        let mut expensive = route(vec![]);
        expensive.route_cost = 10.01;
        let mut routes = vec![expensive, affordable];

        apply_constraints(
            &mut routes,
            &ConstraintSpec {
                max_route_cost: Some(10.0),
                ..Default::default()
            },
        );

        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].route_cost, 10.0);
    }

    #[test]
    fn required_reaction_family_constraint_filters_routes_without_a_matching_step() {
        let mut matching = route(vec![step(search::AtomEconomyStatus::Normal, Some(90.0))]);
        matching.steps[0].reaction_family = Some("suzuki_coupling".to_string());
        let non_matching = route(vec![step(search::AtomEconomyStatus::Normal, Some(90.0))]);
        let mut routes = vec![non_matching, matching];

        apply_constraints(
            &mut routes,
            &ConstraintSpec {
                require_reaction_families: Some(vec!["suzuki_coupling".to_string()]),
                ..Default::default()
            },
        );

        assert_eq!(routes.len(), 1);
        assert_eq!(
            routes[0].steps[0].reaction_family.as_deref(),
            Some("suzuki_coupling")
        );
    }

    #[test]
    fn avoided_reaction_family_constraint_filters_routes_with_a_matching_step() {
        let mut avoided = route(vec![step(search::AtomEconomyStatus::Normal, Some(90.0))]);
        avoided.steps[0].reaction_family = Some("heck_reaction".to_string());
        let allowed = route(vec![step(search::AtomEconomyStatus::Normal, Some(90.0))]);
        let mut routes = vec![avoided, allowed];

        apply_constraints(
            &mut routes,
            &ConstraintSpec {
                avoid_reaction_families: Some(vec!["heck_reaction".to_string()]),
                ..Default::default()
            },
        );

        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].steps[0].reaction_family, None);
    }

    #[test]
    fn avoided_building_block_constraint_filters_routes_with_a_matching_leaf() {
        let mut blocked = route(vec![]);
        blocked.building_blocks = vec!["Brc1ccccc1".to_string()];
        let mut allowed = route(vec![]);
        allowed.building_blocks = vec!["c1ccccc1".to_string()];
        let mut routes = vec![blocked, allowed];

        apply_constraints(
            &mut routes,
            &ConstraintSpec {
                avoid_building_blocks: Some(vec!["Brc1ccccc1".to_string()]),
                ..Default::default()
            },
        );

        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].building_blocks[0], "c1ccccc1");
    }

    #[test]
    fn required_building_block_constraint_filters_routes_without_a_matching_leaf() {
        let mut matching = route(vec![]);
        matching.building_blocks = vec!["Brc1ccccc1".to_string()];
        let mut non_matching = route(vec![]);
        non_matching.building_blocks = vec!["c1ccccc1".to_string()];
        let mut routes = vec![non_matching, matching];

        apply_constraints(
            &mut routes,
            &ConstraintSpec {
                require_building_blocks: Some(vec!["Brc1ccccc1".to_string()]),
                ..Default::default()
            },
        );

        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].building_blocks[0], "Brc1ccccc1");
    }

    #[test]
    fn dominates_prefers_evaluable_atom_economy_over_not_evaluable() {
        // Same on every other objective; b evaluates cleanly, a doesn't.
        let a = route(vec![step(search::AtomEconomyStatus::NotEvaluable, None)]);
        let b = route(vec![step(search::AtomEconomyStatus::Normal, Some(90.0))]);
        let objs = vec![(ObjField::AtomEconomy, ObjDir::Max)];
        assert!(
            dominates(&a, &b, &objs),
            "b (evaluable) must dominate a (not evaluable)"
        );
        assert!(!dominates(&b, &a, &objs));
    }

    #[test]
    fn dominates_ties_when_both_atom_economy_not_evaluable() {
        let a = route(vec![step(search::AtomEconomyStatus::NotEvaluable, None)]);
        let b = route(vec![step(
            search::AtomEconomyStatus::AboveExpectedRange,
            None,
        )]);
        let objs = vec![(ObjField::AtomEconomy, ObjDir::Max)];
        assert!(!dominates(&a, &b, &objs));
        assert!(!dominates(&b, &a, &objs));
    }

    #[test]
    fn tradeoff_label_never_tags_a_not_evaluable_route_best_atom_economy_even_alone_on_front() {
        let routes = vec![route(vec![step(
            search::AtomEconomyStatus::NotEvaluable,
            None,
        )])];
        let objs = vec![(ObjField::AtomEconomy, ObjDir::Max)];
        let front = pareto_front_indices(&routes, &objs);
        assert_eq!(front, vec![0]);
        assert_eq!(tradeoff_label(0, &front, &routes, &objs), None);
    }

    #[test]
    fn tradeoff_label_tags_the_evaluable_route_best_atom_economy_against_a_not_evaluable_rival() {
        let routes = vec![
            route(vec![step(search::AtomEconomyStatus::NotEvaluable, None)]),
            route(vec![step(search::AtomEconomyStatus::Normal, Some(90.0))]),
        ];
        let objs = vec![(ObjField::AtomEconomy, ObjDir::Max)];
        let front = pareto_front_indices(&routes, &objs);
        assert_eq!(
            front,
            vec![1],
            "the not-evaluable route must be dominated off the front"
        );
        assert_eq!(
            tradeoff_label(1, &front, &routes, &objs),
            Some("best_atom_economy".to_string())
        );
    }
}
