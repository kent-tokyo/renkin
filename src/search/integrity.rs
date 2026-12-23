//! Structural acceptance checks for complete routes.

use super::*;

/// Why a just-completed candidate was rejected at the acceptance boundary
/// (RENKIN Bridge PR1, `fix(routes): reject structurally invalid completed
/// routes`) -- the last check before a candidate becomes a returned
/// [`Route`]. A rejected candidate is discarded, never surfaced; the search
/// continues from the same node exactly as it would have otherwise (see
/// `find_routes_with_control`'s frontier loop, which falls through to
/// further expansion regardless of whether this push happened). Stock-leaf
/// membership is deliberately NOT re-checked here: `n_unsolved == 0` (this
/// gate's only call site) already re-verified every frontier leaf via
/// `is_bb` under the same `env` in the same call, so re-checking it would
/// be tautological, not a real defense.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteIntegrityDefect {
    /// The reconstructed root step's target doesn't canonicalize to the
    /// searched-for target.
    RootMismatch,
    /// A step's target or precursor SMILES fails to parse.
    UnparseableSmiles,
    /// A step recorded zero precursors -- a malformed/degenerate expansion.
    EmptyPrecursorList,
    /// A molecule reappears as its own descendant's precursor when the
    /// flat step list is reconstructed into a tree (target/precursor
    /// string matching, the same convention `display::build_tree` and
    /// `extract_building_blocks` already use). Not prevented by
    /// construction: `find_routes_with_control`'s `closed` set dedupes
    /// whole-frontier states, not per-molecule path membership.
    Cycle,
    /// A step's target is never reachable from the route's root via that
    /// same tree reconstruction -- would otherwise silently corrupt
    /// `extract_building_blocks`/`display::build_tree`'s output rather
    /// than fail loud.
    Disconnected,
    /// `synthesizability::compute_element_accounting` found a step where
    /// the target needs more of some heavy element than its precursors
    /// collectively supply (Issue #72/L984's real, still-reproducible
    /// failure mode with the default `ring_context_policy = disabled`: an
    /// extracted template mis-disconnects a ring bond and drops a whole
    /// ring-fused fragment).
    UnaccountedTargetElement,
}

/// Acceptance-boundary rejections of structurally invalid completed routes
/// (RENKIN Bridge PR1). Always accumulated -- the checks are cheap and run
/// once per completed candidate, not per search node -- so callers can tell
/// "genuinely unsolved" apart from "every candidate found was structurally
/// broken and discarded" even without `--search-diagnostics`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RouteIntegrityDiagnostics {
    pub root_mismatch: u64,
    pub unparseable_smiles: u64,
    pub empty_precursor_list: u64,
    pub cycle: u64,
    pub disconnected: u64,
    pub unaccounted_target_element: u64,
    /// Completed candidates discarded for at least one of the above
    /// reasons (a candidate with multiple defects still counts once here).
    pub routes_rejected: u64,
}

impl RouteIntegrityDiagnostics {
    pub(super) fn record(&mut self, defects: &[RouteIntegrityDefect]) {
        if defects.is_empty() {
            return;
        }
        self.routes_rejected += 1;
        for defect in defects {
            match defect {
                RouteIntegrityDefect::RootMismatch => self.root_mismatch += 1,
                RouteIntegrityDefect::UnparseableSmiles => self.unparseable_smiles += 1,
                RouteIntegrityDefect::EmptyPrecursorList => self.empty_precursor_list += 1,
                RouteIntegrityDefect::Cycle => self.cycle += 1,
                RouteIntegrityDefect::Disconnected => self.disconnected += 1,
                RouteIntegrityDefect::UnaccountedTargetElement => {
                    self.unaccounted_target_element += 1
                }
            }
        }
    }
}

/// Walks the route's implicit tree (target/precursor string matching, same
/// reconstruction convention as `display::build_tree`) from `node`,
/// recording every reachable target in `visited` and flagging `has_cycle`
/// if `node` reappears among its own ancestors on this path.
pub(super) fn walk_route_tree<'a>(
    step_map: &FxHashMap<&'a str, &'a [String]>,
    node: &'a str,
    visited: &mut FxHashSet<&'a str>,
    on_path: &mut FxHashSet<&'a str>,
    has_cycle: &mut bool,
) {
    if on_path.contains(node) {
        *has_cycle = true;
        return;
    }
    if !visited.insert(node) {
        // Already fully explored via another branch (a shared leaf/BB
        // reused by two steps) -- not a cycle.
        return;
    }
    on_path.insert(node);
    if let Some(precursors) = step_map.get(node) {
        for p in *precursors {
            walk_route_tree(step_map, p.as_str(), visited, on_path, has_cycle);
        }
    }
    on_path.remove(node);
}

/// Acceptance-boundary integrity check for a just-completed candidate route
/// (RENKIN Bridge PR1). `target_canonical` is the search's own root target,
/// already canonicalized once at the top of `find_routes_with_control`.
/// A depth-0 route (`route.steps` empty -- the target itself is already a
/// stock leaf) has nothing to validate structurally and always passes.
pub(super) fn route_integrity_defects(
    route: &Route,
    target_canonical: &str,
) -> Vec<RouteIntegrityDefect> {
    let mut defects = Vec::new();

    if route.steps.is_empty() {
        return defects;
    }

    match mol_from_smiles(&route.steps[0].target) {
        Ok(m) if to_canonical(&m) == target_canonical => {}
        _ => defects.push(RouteIntegrityDefect::RootMismatch),
    }

    let mut any_unparseable = false;
    for step in &route.steps {
        match mol_from_smiles(&step.target) {
            Ok(m) if crate::chem_env::aromaticity_integrity_violation(&m).is_some() => {
                any_unparseable = true
            }
            Err(_) => any_unparseable = true,
            Ok(_) => {}
        }
        if step.precursors.is_empty() {
            defects.push(RouteIntegrityDefect::EmptyPrecursorList);
        }
        for p in &step.precursors {
            match mol_from_smiles(p) {
                Ok(m) if crate::chem_env::aromaticity_integrity_violation(&m).is_some() => {
                    any_unparseable = true
                }
                Err(_) => any_unparseable = true,
                Ok(_) => {}
            }
        }
    }
    if any_unparseable {
        defects.push(RouteIntegrityDefect::UnparseableSmiles);
    }

    let step_map: FxHashMap<&str, &[String]> = route
        .steps
        .iter()
        .map(|s| (s.target.as_str(), s.precursors.as_slice()))
        .collect();
    let mut visited: FxHashSet<&str> = FxHashSet::default();
    let mut on_path: FxHashSet<&str> = FxHashSet::default();
    let mut has_cycle = false;
    walk_route_tree(
        &step_map,
        route.steps[0].target.as_str(),
        &mut visited,
        &mut on_path,
        &mut has_cycle,
    );
    if has_cycle {
        defects.push(RouteIntegrityDefect::Cycle);
    }
    // Every step's target must actually have been reached walking down
    // from the root -- `visited` also contains leaf precursors that are
    // never step targets themselves, so this can't be a length comparison.
    if step_map.keys().any(|target| !visited.contains(target)) {
        defects.push(RouteIntegrityDefect::Disconnected);
    }

    if compute_element_accounting(route).status == ElementAccountingStatus::UnaccountedTargetElement
    {
        defects.push(RouteIntegrityDefect::UnaccountedTargetElement);
    }

    defects
}
