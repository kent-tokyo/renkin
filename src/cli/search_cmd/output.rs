//! JSON output and receipt types.

use renkin::chem_env;
use renkin::search;
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Output {
    pub(crate) target: String,
    pub(crate) routes_found: usize,
    pub(crate) routes: Vec<search::Route>,
    /// Combines each route's frequency-derived route_score across all
    /// returned routes: 1 − Π(1 − route.success_probability). Not a
    /// calibrated probability that any route succeeds -- route.success_probability
    /// itself is a template-frequency ranking score, not a measured or
    /// predicted experimental success rate.
    pub(crate) joint_success_probability: f64,
    /// Beam/crowd-out diagnostics (Issue #101). Only present with
    /// `--search-diagnostics`; omitted (not `null`) by default so existing
    /// consumers see byte-identical output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_diagnostics: Option<search::CrowdOutDiagnostics>,
    /// Issue #101 Task 35: only present when `--reranker-model`/
    /// `--reranker-freq-table` were both given and loaded successfully.
    /// A nonzero value means the reranker degraded to legacy ordering
    /// partway through this search (see `SearchStats::reranker_failures`'
    /// doc) -- surfaced unconditionally whenever the reranker was active,
    /// not gated behind `--search-diagnostics`, since a paired ON-vs-OFF
    /// comparison has no other way to tell "reranker ON and healthy for
    /// this whole run" apart from "reranker ON but silently degraded"
    /// (a run that exits 0 either way).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reranker_failures: Option<u64>,
    /// Phase 41.18B (coverage mode): present only when `--search-mode
    /// coverage` was used -- omitted (not `null`) for standard mode, so
    /// existing consumers see byte-identical output. When a reranker is
    /// also configured, `reranker_failures` above is the sum across every
    /// stage that actually ran, not just this one's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) selected_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stage2_invoked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stage1_timeout: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stage2_timeout: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stage1_elapsed_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stage2_elapsed_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) total_elapsed_ms: Option<f64>,
    /// Present only for the opt-in integrity-triggered element-accounting
    /// retry. The normal output shape stays unchanged for every existing
    /// policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) element_accounting_retry: Option<ElementAccountingRetryMeta>,
    /// Present only for the opt-in score-first, diversity-on-beam-exhaustion
    /// retry. Existing policies keep the previous output shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) beam_diversity_retry: Option<BeamDiversityRetryMeta>,
    /// Issue #239: present only for `--search-mode recovery`. Contains every
    /// attempted stage and the exact configuration/rule fingerprint it used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) recovery: Option<renkin::recovery_mode::RecoveryAudit>,
    /// O5 named budget profile metadata. Omitted for legacy invocations so
    /// standard output remains byte-compatible with pre-profile callers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_profile: Option<SearchProfileMetadata>,
    /// AiZynthFinder `time_limit` parity: present only when
    /// `--time-limit-secs` was given, so legacy output stays byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) time_limit_secs: Option<u64>,
    /// `completed` or `deadline_exceeded`; present only with
    /// `--time-limit-secs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) termination: Option<&'static str>,
    /// Present (always `true`) only with `--exclude-target-from-stock`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) exclude_target_from_stock: Option<bool>,
    /// AiZynthFinder route clustering parity: present only with `--cluster`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) route_clusters: Option<renkin::route_distance::RouteClustering>,
    /// Present only with `--max-expansions` (Syntheseus/AiZynthFinder
    /// iteration-limit parity).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_expansions: Option<u64>,
    /// Present only with `--first-route-stats`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) first_route: Option<FirstRouteReceipt>,
    /// Present only with `--ban-molecules`/`--ban-smiles`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) banned_molecules: Option<BannedMoleculesReceipt>,
    /// Present only with `--max-bb-price`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stock_price_filter: Option<StockPriceFilterReceipt>,
    /// Present only with `--small-molecule-terminal`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) small_molecule_terminal: Option<SmallMoleculeTerminalReceipt>,
    /// Present only with `--search-stats`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_stats: Option<serde_json::Value>,
    /// Present only with `--max-tree-size`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_tree_size: Option<TreeSizeReceipt>,
    /// Present only with `--priority-templates`/`--priority-rules`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) priority_templates: Option<PriorityReceipt>,
    /// Present only with `--max-branching`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_branching: Option<BranchingReceipt>,
    /// Present only with `--route-diversity`/`--diversity-radius`
    /// (Syntheseus packing-number parity).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) route_set_diversity: Option<renkin::diversity::PackingEstimate>,
}

/// Syntheseus-style "time / calls to first solution" receipt for the
/// selected search run. `elapsed_ms` is wall-clock and machine-dependent;
/// the two counts are deterministic for identical inputs.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct FirstRouteReceipt {
    pub(crate) found: bool,
    pub(crate) nodes_expanded: Option<u64>,
    pub(crate) expansion_calls: Option<u64>,
    pub(crate) elapsed_ms: Option<f64>,
    pub(crate) total_nodes_expanded: u64,
    pub(crate) total_expansion_calls: u64,
}

impl FirstRouteReceipt {
    pub(crate) fn from_stats(stats: &search::SearchStats) -> Self {
        Self {
            found: stats.first_route_nodes_expanded.is_some(),
            nodes_expanded: stats.first_route_nodes_expanded,
            expansion_calls: stats.first_route_expansion_calls,
            elapsed_ms: stats.first_route_elapsed_us.map(|us| us as f64 / 1000.0),
            total_nodes_expanded: stats.nodes_expanded,
            total_expansion_calls: stats.retro_cache_misses,
        }
    }
}

/// SynPlanner `min_mol_size` receipt: which leaves of each returned route are
/// size terminals rather than purchasable stock.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SmallMoleculeTerminalReceipt {
    pub(crate) max_heavy_atoms: usize,
    pub(crate) routes_with_non_stock_leaves: usize,
    /// One entry per returned route, in route order.
    pub(crate) non_stock_leaves: Vec<Vec<String>>,
}

impl SmallMoleculeTerminalReceipt {
    pub(crate) fn build(
        env: &chem_env::ChemEnv,
        max_heavy_atoms: usize,
        routes: &[search::Route],
    ) -> Self {
        let non_stock_leaves: Vec<Vec<String>> = routes
            .iter()
            .map(|route| {
                route
                    .building_blocks
                    .iter()
                    .filter(|smiles| {
                        !env.is_building_block_smiles(smiles)
                            && !chem_env::mol_from_smiles(smiles)
                                .is_ok_and(|mol| env.is_building_block(&mol))
                    })
                    .cloned()
                    .collect()
            })
            .collect();
        Self {
            max_heavy_atoms,
            routes_with_non_stock_leaves: non_stock_leaves.iter().filter(|l| !l.is_empty()).count(),
            non_stock_leaves,
        }
    }
}

/// SynPlanner `max_tree_size` receipt.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct TreeSizeReceipt {
    pub(crate) limit: u64,
    pub(crate) reached: bool,
    pub(crate) nodes_generated: u64,
}

/// SynPlanner `use_priority` receipt.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct PriorityReceipt {
    pub(crate) count: usize,
    pub(crate) unknown: Vec<String>,
    pub(crate) candidates_promoted: u64,
}

/// ASKCOS `max_branching` receipt.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct BranchingReceipt {
    pub(crate) limit: usize,
    pub(crate) candidates_pruned: u64,
}

/// ASKCOS banned-chemicals receipt.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct BannedMoleculesReceipt {
    pub(crate) count: usize,
    pub(crate) candidates_removed: u64,
}

/// ASKCOS `max_ppg`-style stock price cap receipt. Prices use the stock
/// CSV's own price column and unit.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct StockPriceFilterReceipt {
    pub(crate) max_price: f64,
    pub(crate) entries_kept: usize,
    pub(crate) entries_excluded: usize,
    pub(crate) unpriced_entries_kept: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct SearchProfileMetadata {
    pub(crate) schema_version: u32,
    pub(crate) name: String,
    pub(crate) effective_search_mode: &'static str,
    pub(crate) baseline_depth: u32,
    pub(crate) baseline_beam_width: usize,
    pub(crate) recovery_depth: Option<u32>,
    pub(crate) recovery_beam_width: Option<usize>,
    pub(crate) recovery_timeout_secs: Option<u64>,
    pub(crate) beam_diversity_slots: usize,
    pub(crate) recovery_stage_policy: Option<&'static str>,
}

#[derive(Clone, Serialize)]
pub(crate) struct ElementAccountingRetryMeta {
    pub(crate) invoked: bool,
    pub(crate) recovered_route: bool,
    pub(crate) initial_nodes_expanded: u64,
    pub(crate) initial_routes_rejected: u64,
    pub(crate) initial_unaccounted_target_element: u64,
}

#[derive(Clone, Serialize)]
pub(crate) struct BeamDiversityRetryMeta {
    pub(crate) invoked: bool,
    pub(crate) recovered_route: bool,
    pub(crate) initial_nodes_expanded: u64,
    pub(crate) initial_beam_limit_hit: bool,
}
