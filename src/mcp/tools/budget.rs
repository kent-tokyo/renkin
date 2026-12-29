//! Search budget arguments and execution.

use super::*;

pub(super) const MAX_STANDARD_TIMEOUT_SECS: u64 = 3_600;

/// Deterministic search-budget arguments shared by the planning tools
/// (issue #296, item 2).
///
/// The native CLI and the Python binding have carried these budgets for
/// several releases (`--beam-width`, `--max-expansions`, `--max-tree-size`,
/// `--max-branching`, `--exclude-target-from-stock`, `--time-limit-secs`);
/// the MCP surface accepted only `depth` and `max_routes`, so an agent had
/// no way to bound a search except by depth. Parsing lives here once so
/// every tool rejects the same values with the same message, and so the
/// bounds advertised in `tools/list` have exactly one enforcement path.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct SearchBudget {
    /// `0` = unlimited frontier (A*), the default.
    beam_width: usize,
    max_expansions: Option<u64>,
    max_tree_size: Option<u64>,
    max_branching: Option<usize>,
    exclude_target_from_stock: bool,
    pub(super) timeout_secs: Option<u64>,
}

/// Reject a `Some(0)`: these budgets are "unlimited when absent", and a zero
/// would otherwise mean "stop before doing anything", which no caller wants
/// and which the CLI rejects too.
pub(super) fn positive_u64_arg(args: &Value, name: &str) -> Result<Option<u64>, String> {
    match args.get(name).and_then(Value::as_u64) {
        None => Ok(None),
        Some(0) => Err(format!("{name} must be a positive integer")),
        Some(value) => Ok(Some(value)),
    }
}

impl SearchBudget {
    pub(super) fn from_args(args: &Value) -> Result<Self, String> {
        let beam_width = bounded_usize_arg(args, "beam_width", 0)?;
        let max_branching = match positive_u64_arg(args, "max_branching")? {
            None => None,
            Some(value) => Some(
                usize::try_from(value)
                    .map_err(|_| "resource_exhausted: max_branching exceeds platform size range")?,
            ),
        };
        let timeout_secs = match positive_u64_arg(args, "timeout_secs")? {
            Some(seconds) if seconds > MAX_STANDARD_TIMEOUT_SECS => {
                return Err(format!(
                    "resource_exhausted: timeout_secs exceeds {MAX_STANDARD_TIMEOUT_SECS}"
                ));
            }
            other => other,
        };
        Ok(Self {
            beam_width,
            max_expansions: positive_u64_arg(args, "max_expansions")?,
            max_tree_size: positive_u64_arg(args, "max_tree_size")?,
            max_branching,
            exclude_target_from_stock: args["exclude_target_from_stock"].as_bool().unwrap_or(false),
            timeout_secs,
        })
    }

    /// The budgets as applied, for a structured response's
    /// `search.applied` section. Absent budgets are `null` (unlimited).
    pub(super) fn to_json(self) -> Value {
        json!({
            "beam_width": self.beam_width,
            "max_expansions": self.max_expansions,
            "max_tree_size": self.max_tree_size,
            "max_branching": self.max_branching,
            "exclude_target_from_stock": self.exclude_target_from_stock,
            "timeout_secs": self.timeout_secs,
        })
    }

    /// Everything except the wall-clock budget, which is a `SearchControl`
    /// rather than a `SearchConfig` field.
    pub(super) fn apply(&self, config: &mut SearchConfig) {
        config.beam_width = self.beam_width;
        config.max_expansions = self.max_expansions;
        config.max_tree_size = self.max_tree_size;
        config.max_branching = self.max_branching;
        config.exclude_target_from_stock = self.exclude_target_from_stock;
    }

    /// `true` when any budget other than the timeout was requested -- used to
    /// refuse them where the search path cannot honor them (coverage mode).
    pub(super) fn has_config_budget(&self) -> bool {
        self.beam_width != 0
            || self.max_expansions.is_some()
            || self.max_tree_size.is_some()
            || self.max_branching.is_some()
            || self.exclude_target_from_stock
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn control(&self) -> search::SearchControl {
        match self.timeout_secs {
            Some(seconds) => {
                search::SearchControl::with_timeout(std::time::Duration::from_secs(seconds))
            }
            None => search::SearchControl::unlimited(),
        }
    }
}

/// One search call that honors a [`SearchBudget`]'s wall-clock part too.
/// Returns the routes, the stats, and the termination reason, so a caller can
/// report what stopped the search without knowing whether a control was used.
pub(super) fn run_search(
    engine: &crate::search::SearchEngine,
    smiles: &str,
    config: &SearchConfig,
    budget: &SearchBudget,
) -> Result<
    (
        Vec<search::Route>,
        search::SearchStats,
        search::SearchTermination,
    ),
    String,
> {
    note_search();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let result = engine
            .find_routes_with_control(smiles, config, &budget.control())
            .map_err(|error| format!("search error: {error}"))?;
        Ok((result.routes, result.stats, result.termination))
    }
    #[cfg(target_arch = "wasm32")]
    {
        if budget.timeout_secs.is_some() {
            return Err("timeout_secs is unavailable on wasm32".to_string());
        }
        let (routes, stats) = engine
            .find_routes(smiles, config)
            .map_err(|error| format!("search error: {error}"))?;
        Ok((routes, stats, search::SearchTermination::Completed))
    }
}

/// Which budgets, if any, ended the search.
pub(super) fn budget_stop_reasons(
    stats: &search::SearchStats,
    termination: search::SearchTermination,
) -> Vec<&'static str> {
    let mut reasons: Vec<&'static str> = Vec::new();
    if termination == search::SearchTermination::DeadlineExceeded {
        reasons.push("timeout_secs");
    }
    if stats.expansion_limit_reached {
        reasons.push("max_expansions");
    }
    if stats.tree_size_limit_reached {
        reasons.push("max_tree_size");
    }
    reasons
}

/// Which budget, if any, ended the search -- so an agent can tell a complete
/// answer from a truncated one and knows which knob to raise.
pub(super) fn budget_summary(
    stats: &search::SearchStats,
    termination: search::SearchTermination,
) -> String {
    let reasons = budget_stop_reasons(stats, termination);
    if reasons.is_empty() {
        String::new()
    } else {
        format!("Search stopped by budget: {}\n\n", reasons.join(", "))
    }
}
