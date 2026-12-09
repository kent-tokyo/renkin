//! Shared validation and evaluation for route-level planning constraints.
//!
//! Historically every surface (CLI constraint files, Python keyword
//! arguments, the MCP `plan_with_constraints` tool) carried its own copy of
//! the same `routes.retain(...)` chain, applied *after* the search had
//! already stopped at `SearchConfig::max_routes` unconstrained routes. An
//! eligible route the search would have accepted next was therefore dropped
//! silently, and a constrained query could return nothing while reporting a
//! completed search. [`RouteConstraints`] is the one implementation of that
//! policy; the search itself evaluates it at its route-acceptance boundary,
//! so a rejected route is replaced by continued search rather than reducing
//! the result set (issue #296, item 1).

use crate::search::Route;

/// Why a complete route was rejected by [`RouteConstraints`]. One variant per
/// clause, so a caller (and the search diagnostics) can say which policy was
/// binding rather than only that the result set came back empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteConstraintRejection {
    MaxSteps,
    MaxRouteCost,
    MinConfidence,
    MinSuccessProbability,
    AvoidBuildingBlocks,
    RequireBuildingBlocks,
    RequireReactionFamilies,
    AvoidReactionFamilies,
    ForbiddenElements,
    RequiredElements,
}

impl RouteConstraintRejection {
    /// Stable label, used by diagnostics output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MaxSteps => "max_steps",
            Self::MaxRouteCost => "max_route_cost",
            Self::MinConfidence => "min_confidence",
            Self::MinSuccessProbability => "min_success_probability",
            Self::AvoidBuildingBlocks => "avoid_building_blocks",
            Self::RequireBuildingBlocks => "require_building_blocks",
            Self::RequireReactionFamilies => "require_reaction_families",
            Self::AvoidReactionFamilies => "avoid_reaction_families",
            Self::ForbiddenElements => "forbidden_elements",
            Self::RequiredElements => "required_elements",
        }
    }
}

/// Route-level eligibility policy, evaluated on complete routes only.
///
/// Every field is "no constraint" when `None`/empty, and a fully default
/// value accepts every route: [`RouteConstraints::is_empty`] is the guard the
/// search uses to keep its default path byte-for-byte unchanged.
///
/// These clauses are deliberately *route*-level, not candidate-level: an
/// intermediate that violates an element or building-block policy may still be
/// consumed by a later step, so rejecting it during expansion would discard
/// valid chemistry. The earliest sound point to apply them is the moment a
/// route has no unsolved frontier entry left, which is exactly where the
/// search evaluates them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteConstraints {
    /// Reject routes with more than this many steps (`max_steps`).
    pub max_steps: Option<usize>,
    /// Reject routes whose `route_cost` exceeds this limit. The unit follows
    /// `route_cost`: price-map units when a BB price map is configured,
    /// otherwise the SA-score-based estimate.
    pub max_route_cost: Option<f64>,
    /// Reject routes whose `confidence` is below this threshold.
    pub min_confidence: Option<f64>,
    /// Reject routes whose `success_probability` is below this threshold.
    pub min_success_probability: Option<f64>,
    /// Reject routes containing any of these building-block leaves.
    pub avoid_building_blocks: Vec<String>,
    /// Keep only routes containing at least one of these building-block
    /// leaves.
    pub require_building_blocks: Vec<String>,
    /// Keep only routes with at least one step from one of these reaction
    /// families.
    pub require_reaction_families: Vec<String>,
    /// Reject routes with any step from one of these reaction families.
    pub avoid_reaction_families: Vec<String>,
    /// Element bitmask (`RetroRule::required_elements` format) that no leaf
    /// building block may contain. `0` = no constraint.
    pub forbidden_elements: u64,
    /// Element bitmask the union of all leaf building blocks must cover.
    /// `0` = no constraint.
    pub required_elements: u64,
}

impl RouteConstraints {
    /// `true` when no clause is set, i.e. every route is eligible.
    pub fn is_empty(&self) -> bool {
        self.max_steps.is_none()
            && self.max_route_cost.is_none()
            && self.min_confidence.is_none()
            && self.min_success_probability.is_none()
            && self.avoid_building_blocks.is_empty()
            && self.require_building_blocks.is_empty()
            && self.require_reaction_families.is_empty()
            && self.avoid_reaction_families.is_empty()
            && self.forbidden_elements == 0
            && self.required_elements == 0
    }

    /// `true` when at least one clause reads a field that only
    /// `populate_route_metadata` fills in (`route_cost`, `confidence`,
    /// `success_probability`). The search uses this to decide whether a
    /// candidate route needs its derived metrics computed before the gate
    /// runs, so a constraint set that needs none pays nothing extra.
    pub fn needs_derived_metrics(&self) -> bool {
        self.max_route_cost.is_some()
            || self.min_confidence.is_some()
            || self.min_success_probability.is_some()
    }

    /// `true` when at least one clause reads leaf element masks, so the
    /// search can skip computing them otherwise.
    pub const fn needs_element_masks(&self) -> bool {
        self.forbidden_elements != 0 || self.required_elements != 0
    }

    /// The first clause `route` violates, or `None` when the route is
    /// eligible. `leaf_element_mask` is the union of the route's leaf
    /// building-block element masks; pass `0` when
    /// [`Self::needs_element_masks`] is `false` (it is then never read).
    pub fn rejection(
        &self,
        route: &Route,
        leaf_element_mask: u64,
    ) -> Option<RouteConstraintRejection> {
        use RouteConstraintRejection as R;

        if self
            .max_steps
            .is_some_and(|limit| route.steps.len() > limit)
        {
            return Some(R::MaxSteps);
        }
        if !self.avoid_building_blocks.is_empty()
            && route
                .building_blocks
                .iter()
                .any(|bb| self.avoid_building_blocks.iter().any(|item| item == bb))
        {
            return Some(R::AvoidBuildingBlocks);
        }
        if !self.require_building_blocks.is_empty()
            && !route
                .building_blocks
                .iter()
                .any(|bb| self.require_building_blocks.iter().any(|item| item == bb))
        {
            return Some(R::RequireBuildingBlocks);
        }
        if !self.avoid_reaction_families.is_empty()
            && self.has_family(route, &self.avoid_reaction_families)
        {
            return Some(R::AvoidReactionFamilies);
        }
        if !self.require_reaction_families.is_empty()
            && !self.has_family(route, &self.require_reaction_families)
        {
            return Some(R::RequireReactionFamilies);
        }
        if self.forbidden_elements != 0 && leaf_element_mask & self.forbidden_elements != 0 {
            return Some(R::ForbiddenElements);
        }
        if self.required_elements != 0
            && leaf_element_mask & self.required_elements != self.required_elements
        {
            return Some(R::RequiredElements);
        }
        if self
            .max_route_cost
            .is_some_and(|limit| route.route_cost > limit)
        {
            return Some(R::MaxRouteCost);
        }
        if self
            .min_confidence
            .is_some_and(|minimum| route.confidence < minimum)
        {
            return Some(R::MinConfidence);
        }
        if self
            .min_success_probability
            .is_some_and(|minimum| route.success_probability < minimum)
        {
            return Some(R::MinSuccessProbability);
        }
        None
    }

    /// Drop every ineligible route from `routes`.
    ///
    /// The search already applies this policy at its acceptance boundary
    /// when it is configured through `SearchConfig::route_constraints`, so
    /// for those callers this is a redundant backstop that removes nothing.
    /// It stays available for routes that did not come from one search run
    /// (imported routes, merged result sets) and as the one place the
    /// semantics are defined.
    pub fn retain(&self, routes: &mut Vec<Route>) {
        if self.is_empty() {
            return;
        }
        let needs_mask = self.needs_element_masks();
        routes.retain(|route| {
            let mask = if needs_mask {
                crate::search::route_leaf_element_mask(route)
            } else {
                0
            };
            self.rejection(route, mask).is_none()
        });
    }

    fn has_family(&self, route: &Route, families: &[String]) -> bool {
        route.steps.iter().any(|step| {
            step.reaction_family
                .as_deref()
                .is_some_and(|family| families.iter().any(|wanted| wanted == family))
        })
    }
}

/// Validate numeric route filters before a search starts.
///
/// Keeping this contract in the library makes the CLI, Python, and MCP
/// surfaces reject the same invalid policy instead of silently returning an
/// empty route set. `max_route_cost` uses the non-negative cost domain;
/// confidence and success-probability thresholds are normalized scores.
pub fn validate_route_thresholds(
    max_route_cost: Option<f64>,
    min_confidence: Option<f64>,
    min_success_probability: Option<f64>,
) -> Result<(), String> {
    if let Some(value) = max_route_cost
        && (!value.is_finite() || value < 0.0)
    {
        return Err(format!(
            "max_route_cost must be finite and non-negative (got {value})"
        ));
    }
    for (name, value) in [
        ("min_confidence", min_confidence),
        ("min_success_probability", min_success_probability),
    ] {
        if let Some(value) = value
            && (!value.is_finite() || !(0.0..=1.0).contains(&value))
        {
            return Err(format!("{name} must be finite and in [0,1] (got {value})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_route_thresholds;

    #[test]
    fn accepts_boundary_values() {
        assert!(validate_route_thresholds(Some(0.0), Some(0.0), Some(1.0)).is_ok());
    }

    #[test]
    fn rejects_negative_cost() {
        let error = validate_route_thresholds(Some(-0.1), None, None).unwrap_err();
        assert!(error.contains("max_route_cost"));
    }

    #[test]
    fn rejects_non_finite_and_out_of_range_scores() {
        assert!(validate_route_thresholds(None, Some(f64::NAN), None).is_err());
        assert!(validate_route_thresholds(None, Some(1.01), None).is_err());
        assert!(validate_route_thresholds(None, None, Some(-0.01)).is_err());
    }
}
