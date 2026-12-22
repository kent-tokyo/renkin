//! `--constraints` file handling.

use renkin::search;

#[derive(serde::Deserialize, Default)]
pub(crate) struct ConstraintSpec {
    pub(crate) avoid_elements: Option<Vec<String>>,
    pub(crate) require_elements: Option<Vec<String>>,
    /// Reject routes containing any of these canonical building-block leaves.
    pub(crate) avoid_building_blocks: Option<Vec<String>>,
    /// Keep routes containing at least one of these canonical building-block leaves.
    pub(crate) require_building_blocks: Option<Vec<String>>,
    pub(crate) max_steps: Option<usize>,
    /// Keep routes whose computed route cost is at or below this limit.
    /// The unit follows `route_cost`: price-map units when `--bb-prices` is
    /// supplied, otherwise the existing SA-score-based estimate.
    pub(crate) max_route_cost: Option<f64>,
    pub(crate) max_depth: Option<u32>,
    pub(crate) min_confidence: Option<f64>,
    pub(crate) min_success_probability: Option<f64>,
    /// Require at least one step from one of these named reaction families.
    pub(crate) require_reaction_families: Option<Vec<String>>,
    /// Reject routes containing a step from one of these named reaction families.
    pub(crate) avoid_reaction_families: Option<Vec<String>>,
    pub(crate) prefer_reaction_families: Option<Vec<String>>,
    pub(crate) objectives: Option<String>,
}

impl ConstraintSpec {
    /// The eligibility clauses of this spec, in the library's own
    /// representation, so the search enforces them during the run instead of
    /// the CLI filtering the finished result set (issue #296). Element
    /// clauses are not included here: they are already merged into the
    /// config's `forbidden_elements`/`required_element_present` masks, which
    /// the search folds into the same gate.
    /// `prefer_reaction_families` is ordering-only and stays in
    /// `apply_constraints`.
    pub(crate) fn to_route_constraints(&self) -> renkin::constraints::RouteConstraints {
        renkin::constraints::RouteConstraints {
            max_steps: self.max_steps,
            max_route_cost: self.max_route_cost,
            min_confidence: self.min_confidence,
            min_success_probability: self.min_success_probability,
            avoid_building_blocks: self.avoid_building_blocks.clone().unwrap_or_default(),
            require_building_blocks: self.require_building_blocks.clone().unwrap_or_default(),
            require_reaction_families: self.require_reaction_families.clone().unwrap_or_default(),
            avoid_reaction_families: self.avoid_reaction_families.clone().unwrap_or_default(),
            forbidden_elements: 0,
            required_elements: 0,
        }
    }
}

pub(crate) fn apply_constraints(routes: &mut Vec<search::Route>, c: &ConstraintSpec) {
    c.to_route_constraints().retain(routes);
    if let Some(ref fams) = c.prefer_reaction_families {
        routes.sort_by_key(|r| {
            let has = r.steps.iter().any(|s| {
                s.reaction_family
                    .as_deref()
                    .is_some_and(|f| fams.iter().any(|p| p == f))
            });
            u8::from(!has) // preferred first (0), others after (1)
        });
    }
}

// ── Template quality tools ────────────────────────────────────────────────
