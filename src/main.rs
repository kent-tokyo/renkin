#![forbid(unsafe_code)]

use renkin::DEFAULT_BUILDING_BLOCKS;
use renkin::bridge;
use renkin::chem_env;
use renkin::compiled_stock;
use renkin::display;
use renkin::evidence_match;
use renkin::io_limits::read_bounded_text_file;
use renkin::ring_context;
use renkin::search::{self, SearchConfig};
use renkin::stock_import;
use renkin::vendor_stock;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct Output {
    target: String,
    routes_found: usize,
    routes: Vec<search::Route>,
    /// Combines each route's frequency-derived route_score across all
    /// returned routes: 1 − Π(1 − route.success_probability). Not a
    /// calibrated probability that any route succeeds -- route.success_probability
    /// itself is a template-frequency ranking score, not a measured or
    /// predicted experimental success rate.
    joint_success_probability: f64,
    /// Beam/crowd-out diagnostics (Issue #101). Only present with
    /// `--search-diagnostics`; omitted (not `null`) by default so existing
    /// consumers see byte-identical output.
    #[serde(skip_serializing_if = "Option::is_none")]
    search_diagnostics: Option<search::CrowdOutDiagnostics>,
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
    reranker_failures: Option<u64>,
    /// Phase 41.18B (coverage mode): present only when `--search-mode
    /// coverage` was used -- omitted (not `null`) for standard mode, so
    /// existing consumers see byte-identical output. When a reranker is
    /// also configured, `reranker_failures` above is the sum across every
    /// stage that actually ran, not just this one's.
    #[serde(skip_serializing_if = "Option::is_none")]
    search_mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage2_invoked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage1_timeout: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage2_timeout: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage1_elapsed_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage2_elapsed_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_elapsed_ms: Option<f64>,
    /// Present only for the opt-in integrity-triggered element-accounting
    /// retry. The normal output shape stays unchanged for every existing
    /// policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    element_accounting_retry: Option<ElementAccountingRetryMeta>,
    /// Present only for the opt-in score-first, diversity-on-beam-exhaustion
    /// retry. Existing policies keep the previous output shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    beam_diversity_retry: Option<BeamDiversityRetryMeta>,
    /// Issue #239: present only for `--search-mode recovery`. Contains every
    /// attempted stage and the exact configuration/rule fingerprint it used.
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery: Option<renkin::recovery_mode::RecoveryAudit>,
    /// O5 named budget profile metadata. Omitted for legacy invocations so
    /// standard output remains byte-compatible with pre-profile callers.
    #[serde(skip_serializing_if = "Option::is_none")]
    search_profile: Option<SearchProfileMetadata>,
    /// AiZynthFinder `time_limit` parity: present only when
    /// `--time-limit-secs` was given, so legacy output stays byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    time_limit_secs: Option<u64>,
    /// `completed` or `deadline_exceeded`; present only with
    /// `--time-limit-secs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    termination: Option<&'static str>,
    /// Present (always `true`) only with `--exclude-target-from-stock`.
    #[serde(skip_serializing_if = "Option::is_none")]
    exclude_target_from_stock: Option<bool>,
    /// AiZynthFinder route clustering parity: present only with `--cluster`.
    #[serde(skip_serializing_if = "Option::is_none")]
    route_clusters: Option<renkin::route_distance::RouteClustering>,
    /// Present only with `--max-expansions` (Syntheseus/AiZynthFinder
    /// iteration-limit parity).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_expansions: Option<u64>,
    /// Present only with `--first-route-stats`.
    #[serde(skip_serializing_if = "Option::is_none")]
    first_route: Option<FirstRouteReceipt>,
    /// Present only with `--ban-molecules`/`--ban-smiles`.
    #[serde(skip_serializing_if = "Option::is_none")]
    banned_molecules: Option<BannedMoleculesReceipt>,
    /// Present only with `--max-bb-price`.
    #[serde(skip_serializing_if = "Option::is_none")]
    stock_price_filter: Option<StockPriceFilterReceipt>,
    /// Present only with `--small-molecule-terminal`.
    #[serde(skip_serializing_if = "Option::is_none")]
    small_molecule_terminal: Option<SmallMoleculeTerminalReceipt>,
    /// Present only with `--search-stats`.
    #[serde(skip_serializing_if = "Option::is_none")]
    search_stats: Option<serde_json::Value>,
    /// Present only with `--max-tree-size`.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tree_size: Option<TreeSizeReceipt>,
    /// Present only with `--priority-templates`/`--priority-rules`.
    #[serde(skip_serializing_if = "Option::is_none")]
    priority_templates: Option<PriorityReceipt>,
    /// Present only with `--max-branching`.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_branching: Option<BranchingReceipt>,
    /// Present only with `--route-diversity`/`--diversity-radius`
    /// (Syntheseus packing-number parity).
    #[serde(skip_serializing_if = "Option::is_none")]
    route_set_diversity: Option<renkin::diversity::PackingEstimate>,
}

/// Syntheseus-style "time / calls to first solution" receipt for the
/// selected search run. `elapsed_ms` is wall-clock and machine-dependent;
/// the two counts are deterministic for identical inputs.
#[derive(Clone, Debug, Serialize)]
struct FirstRouteReceipt {
    found: bool,
    nodes_expanded: Option<u64>,
    expansion_calls: Option<u64>,
    elapsed_ms: Option<f64>,
    total_nodes_expanded: u64,
    total_expansion_calls: u64,
}

impl FirstRouteReceipt {
    fn from_stats(stats: &search::SearchStats) -> Self {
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
struct SmallMoleculeTerminalReceipt {
    max_heavy_atoms: usize,
    routes_with_non_stock_leaves: usize,
    /// One entry per returned route, in route order.
    non_stock_leaves: Vec<Vec<String>>,
}

impl SmallMoleculeTerminalReceipt {
    fn build(env: &chem_env::ChemEnv, max_heavy_atoms: usize, routes: &[search::Route]) -> Self {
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
struct TreeSizeReceipt {
    limit: u64,
    reached: bool,
    nodes_generated: u64,
}

/// SynPlanner `use_priority` receipt.
#[derive(Clone, Debug, Serialize)]
struct PriorityReceipt {
    count: usize,
    unknown: Vec<String>,
    candidates_promoted: u64,
}

/// ASKCOS `max_branching` receipt.
#[derive(Clone, Debug, Serialize)]
struct BranchingReceipt {
    limit: usize,
    candidates_pruned: u64,
}

/// ASKCOS banned-chemicals receipt.
#[derive(Clone, Debug, Serialize)]
struct BannedMoleculesReceipt {
    count: usize,
    candidates_removed: u64,
}

/// ASKCOS `max_ppg`-style stock price cap receipt. Prices use the stock
/// CSV's own price column and unit.
#[derive(Clone, Debug, Serialize)]
struct StockPriceFilterReceipt {
    max_price: f64,
    entries_kept: usize,
    entries_excluded: usize,
    unpriced_entries_kept: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct SearchProfileMetadata {
    schema_version: u32,
    name: String,
    effective_search_mode: &'static str,
    baseline_depth: u32,
    baseline_beam_width: usize,
    recovery_depth: Option<u32>,
    recovery_beam_width: Option<usize>,
    recovery_timeout_secs: Option<u64>,
    beam_diversity_slots: usize,
    recovery_stage_policy: Option<&'static str>,
}

#[derive(Clone, Serialize)]
struct ElementAccountingRetryMeta {
    invoked: bool,
    recovered_route: bool,
    initial_nodes_expanded: u64,
    initial_routes_rejected: u64,
    initial_unaccounted_target_element: u64,
}

#[derive(Clone, Serialize)]
struct BeamDiversityRetryMeta {
    invoked: bool,
    recovered_route: bool,
    initial_nodes_expanded: u64,
    initial_beam_limit_hit: bool,
}

fn required_flag_value<'a>(args: &'a [String], index: &mut usize, flag: &str) -> Result<&'a str> {
    *index += 1;
    args.get(*index)
        .map(String::as_str)
        .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))
}

/// Issue #99: which loaded templates are `Unsupported` for concrete
/// application (their `[#N]` hash-atoms have no usable concrete-element
/// reading, so they can never produce a route), grouped by reason. Pure
/// classification, no I/O -- see `report_hash_atom_unsupported` for the
/// load-time stderr summary this backs.
fn count_hash_atom_unsupported(
    rules: &[chem_env::RetroRule],
) -> std::collections::BTreeMap<&'static str, usize> {
    let mut by_reason: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    for rule in rules {
        if let chem_env::ConcreteApplicationStatus::Unsupported { reason } =
            chem_env::concrete_application_status(&rule.smirks)
        {
            let key = match reason {
                chem_env::HashAtomUnsupportedReason::UnhandledSyntax => "unhandled_syntax",
                chem_env::HashAtomUnsupportedReason::InconsistentElement => "inconsistent_element",
                chem_env::HashAtomUnsupportedReason::VariantLimitExceeded { .. } => {
                    "variant_limit_exceeded"
                }
                chem_env::HashAtomUnsupportedReason::NoValidVariant => "no_valid_variant",
            };
            *by_reason.entry(key).or_insert(0) += 1;
        }
    }
    by_reason
}

/// Issue #99: a normal search run had no in-band signal that some loaded
/// templates are unsupported for concrete application — the only way to
/// see this was `examples/hashatom_corpus_stats.rs`, run offline against a
/// template file directly. Silent when there's nothing to report (both
/// checked-in corpora currently have zero unsupported templates); prints a
/// reason-broken-down summary otherwise, right after the existing
/// unconditional "Loaded N templates" line — load-time, not requiring a
/// search to actually run one to completion.
fn report_hash_atom_unsupported(rules: &[chem_env::RetroRule]) {
    let by_reason = count_hash_atom_unsupported(rules);
    let total: usize = by_reason.values().sum();
    if total == 0 {
        return;
    }
    let breakdown = by_reason
        .iter()
        .map(|(reason, count)| format!("{reason}={count}"))
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!(
        "  {total} of {} loaded templates are unsupported for concrete application \
         (will never produce a route): {breakdown}",
        rules.len()
    );
}

/// Issue #72: extracted templates carry no ring-membership information, so
/// applying them without the ring-context guard can silently accept a
/// ring-breaking disconnection whose precursors drop part of the target.
/// The shipped corpus now gets `conservative` by default from the built-in
/// sidecar, but a template file that sidecar was not generated from has no
/// metadata to validate against, so it stays unguarded — and says so here
/// instead of being silently unguarded.
///
/// Diagnostic only: prints to stderr and changes no search behavior.
fn report_unguarded_extracted_templates(rules: &[chem_env::RetroRule], policy_absent: bool) {
    if !policy_absent {
        return;
    }
    let extracted = rules
        .iter()
        .filter(|rule| renkin::search::is_extracted_template(&rule.name))
        .count();
    if extracted == 0 {
        return;
    }
    eprintln!(
        "  warning: {extracted} extracted templates will be applied with the ring-context \
         guard disabled (Issue #72): ring-breaking disconnections are not detected. \
         No built-in sidecar covers this template file; generate one with \
         scripts/generate_ring_context_metadata.py and pass \
         --ring-context-policy conservative --ring-context-sidecar <path>."
    );
}

// ..Default::default() is needed when nn-scoring feature is enabled (adds nn_scorer field).
// When the feature is off, all fields are explicit, making the spread redundant — suppress lint.
#[allow(clippy::needless_update)]
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(result) = dispatch_subcommand(&args) {
        return result;
    }
    run_search_cli(&args)
}

/// Dispatch command-specific surfaces before parsing the backward-compatible
/// root search flags. `None` deliberately means "use root search", not an
/// unknown subcommand: root search retains its historical unknown-option
/// error for all other first arguments.
fn dispatch_subcommand(args: &[String]) -> Option<Result<()>> {
    let command_args = args.get(2..).unwrap_or_default();
    let result = match args.get(1).map(String::as_str) {
        Some("stock") => run_stock(command_args),
        Some("template") => run_template(command_args),
        Some("evidence") => run_evidence(command_args),
        Some("audit-route") => run_audit_route(command_args),
        Some("doctor") => run_doctor(command_args),
        Some("capabilities") => run_capabilities(command_args),
        Some("expand") => run_expand(command_args),
        Some("batch") => run_batch(command_args),
        _ => return None,
    };
    Some(result)
}

/// Parse and execute the legacy root search command. Subcommands are
/// dispatched in [`main`] so this function has one coherent public grammar.
#[allow(clippy::needless_update)]
fn run_search_cli(args: &[String]) -> Result<()> {
    let mut target: Option<String> = None;
    let mut max_depth: u32 = 5;
    let mut bb_path: Option<String> = None;
    let mut templates_path: Option<String> = None;
    let mut template_policy_manifest_path: Option<String> = None;
    let mut template_policy_artifact_path: Option<String> = None;
    let mut value_model_manifest_path: Option<String> = None;
    let mut value_model_artifact_path: Option<String> = None;
    let mut retro_generator_manifest_path: Option<String> = None;
    let mut retro_generator_artifact_path: Option<String> = None;
    let mut retro_generator_slots_arg: Option<String> = None;
    let mut template_metadata_path: Option<String> = None;
    let mut top_templates: Option<usize> = None;
    let mut max_routes: usize = 5;
    let mut beam_width: usize = 0;
    let mut search_strategy_arg: Option<String> = None;
    let mut format: String = "json".to_string();
    let mut avoid_elements: String = String::new();
    let mut require_elements: String = String::new();
    let mut verbose = false;
    let mut search_diagnostics = false;
    let mut candidate_trace_limit: Option<usize> = None;
    let mut bond_index = false;
    let mut bb_prices_path: Option<String> = None;
    let mut stock_path: Option<String> = None;
    let mut objectives_spec: String = "cost:min,success_probability:max,steps:min".to_string();
    let mut constraints_path: Option<String> = None;
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let mut scorer_path: Option<String> = None;
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let mut scorer_ordering_only = false;
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let mut scorer_ordering_blend = 1.0_f64;
    let mut ring_context_policy_arg: Option<String> = None;
    let mut ring_context_sidecar_path: Option<String> = None;
    let mut spectator_bond_policy_arg: Option<String> = None;
    let mut element_accounting_policy_arg: Option<String> = None;
    let mut beam_diversity_policy_arg: Option<String> = None;
    let mut beam_diversity_slots_arg: Option<String> = None;
    let mut recovery_beam_width_arg: Option<String> = None;
    let mut recovery_timeout_secs_arg: Option<String> = None;
    let mut recovery_stage_policy_arg: Option<String> = None;
    let mut reranker_model_path: Option<String> = None;
    let mut reranker_freq_table_path: Option<String> = None;
    let mut downstream_selector = false;
    let mut search_mode_arg: Option<String> = None;
    let mut coverage_templates_path: Option<String> = None;
    let mut recovery_coverage_tier_paths: Vec<String> = Vec::new();
    let mut coverage_timeout_secs_arg: Option<String> = None;
    let mut coverage_beam_width_arg: Option<String> = None;
    let mut recovery_depth_arg: Option<String> = None;
    let mut search_profile_arg: Option<String> = None;
    let mut time_limit_secs_arg: Option<String> = None;
    let mut max_expansions: Option<u64> = None;
    let mut first_route_stats = false;
    let mut ban_molecules_path: Option<String> = None;
    let mut ban_smiles_arg: Option<String> = None;
    let mut max_bb_price: Option<f64> = None;
    let mut route_diversity = false;
    let mut max_branching: Option<usize> = None;
    let mut small_molecule_terminal: Option<usize> = None;
    let mut max_tree_size: Option<u64> = None;
    let mut search_stats = false;
    let mut priority_templates_path: Option<String> = None;
    let mut priority_rules_arg: Option<String> = None;
    let mut diversity_radius = renkin::diversity::DEFAULT_PACKING_RADIUS;
    let mut exclude_target_from_stock = false;
    let mut cluster = false;
    let mut n_clusters: Option<usize> = None;
    let mut max_clusters: usize = 5;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--target" | "-t" => {
                target = Some(required_flag_value(args, &mut i, "--target")?.to_owned());
            }
            "--depth" | "-d" => {
                let value = required_flag_value(args, &mut i, "--depth")?;
                max_depth = value.parse().map_err(|_| {
                    anyhow::anyhow!("--depth value must be a non-negative integer, got {value:?}")
                })?;
            }
            "--building-blocks" | "-b" => {
                bb_path = Some(required_flag_value(args, &mut i, "--building-blocks")?.to_owned());
            }
            "--templates" => {
                templates_path = Some(required_flag_value(args, &mut i, "--templates")?.to_owned());
            }
            "--template-policy-manifest" => {
                template_policy_manifest_path = Some(
                    required_flag_value(args, &mut i, "--template-policy-manifest")?.to_owned(),
                );
            }
            "--template-policy-artifact" => {
                template_policy_artifact_path = Some(
                    required_flag_value(args, &mut i, "--template-policy-artifact")?.to_owned(),
                );
            }
            "--value-model-manifest" => {
                value_model_manifest_path =
                    Some(required_flag_value(args, &mut i, "--value-model-manifest")?.to_owned());
            }
            "--value-model-artifact" => {
                value_model_artifact_path =
                    Some(required_flag_value(args, &mut i, "--value-model-artifact")?.to_owned());
            }
            "--retro-generator-manifest" => {
                retro_generator_manifest_path = Some(
                    required_flag_value(args, &mut i, "--retro-generator-manifest")?.to_owned(),
                );
            }
            "--retro-generator-artifact" => {
                retro_generator_artifact_path = Some(
                    required_flag_value(args, &mut i, "--retro-generator-artifact")?.to_owned(),
                );
            }
            "--retro-generator-slots" => {
                retro_generator_slots_arg =
                    Some(required_flag_value(args, &mut i, "--retro-generator-slots")?.to_owned());
            }
            "--template-metadata" => {
                template_metadata_path =
                    Some(required_flag_value(args, &mut i, "--template-metadata")?.to_owned());
            }
            "--top-templates" => {
                let value = required_flag_value(args, &mut i, "--top-templates")?;
                top_templates = Some(value.parse().map_err(|_| {
                    anyhow::anyhow!(
                        "--top-templates value must be a non-negative integer, got {value:?}"
                    )
                })?);
            }
            "--max-routes" | "-n" => {
                let value = required_flag_value(args, &mut i, "--max-routes")?;
                max_routes = value.parse().map_err(|_| {
                    anyhow::anyhow!(
                        "--max-routes value must be a non-negative integer, got {value:?}"
                    )
                })?;
            }
            "--beam-width" | "-w" => {
                let value = required_flag_value(args, &mut i, "--beam-width")?;
                beam_width = value.parse().map_err(|_| {
                    anyhow::anyhow!(
                        "--beam-width value must be a non-negative integer, got {value:?}"
                    )
                })?;
            }
            "--search-strategy" => {
                search_strategy_arg =
                    Some(required_flag_value(args, &mut i, "--search-strategy")?.to_owned());
            }
            "--format" | "-f" => {
                format = required_flag_value(args, &mut i, "--format")?.to_owned();
            }
            "--avoid-elements" | "-e" => {
                avoid_elements = required_flag_value(args, &mut i, "--avoid-elements")?.to_owned();
            }
            "--require-elements" | "-r" => {
                require_elements =
                    required_flag_value(args, &mut i, "--require-elements")?.to_owned();
            }
            "--verbose" | "-v" => {
                verbose = true;
            }
            "--search-diagnostics" => {
                search_diagnostics = true;
            }
            "--candidate-trace-limit" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--candidate-trace-limit requires a <N> value");
                };
                let n: usize = v.parse().map_err(|_| {
                    anyhow::anyhow!(
                        "--candidate-trace-limit value must be a non-negative integer, got {v:?}"
                    )
                })?;
                candidate_trace_limit = Some(n);
                // Self-sufficient: requesting a trace implies wanting to see
                // it, without also having to remember --search-diagnostics.
                search_diagnostics = true;
            }
            "--bond-index" => {
                bond_index = true;
            }
            "--time-limit-secs" => {
                time_limit_secs_arg =
                    Some(required_flag_value(args, &mut i, "--time-limit-secs")?.to_owned());
            }
            "--exclude-target-from-stock" => {
                exclude_target_from_stock = true;
            }
            "--max-expansions" => {
                let raw = required_flag_value(args, &mut i, "--max-expansions")?;
                let n: u64 = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--max-expansions must be a positive integer, got {raw:?}")
                })?;
                if n == 0 {
                    bail!("--max-expansions must be a positive integer (got 0)");
                }
                max_expansions = Some(n);
            }
            "--first-route-stats" => {
                first_route_stats = true;
            }
            "--search-stats" => {
                search_stats = true;
            }
            "--max-tree-size" => {
                let raw = required_flag_value(args, &mut i, "--max-tree-size")?;
                let n: u64 = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--max-tree-size must be a positive integer, got {raw:?}")
                })?;
                if n == 0 {
                    bail!("--max-tree-size must be a positive integer (got 0)");
                }
                max_tree_size = Some(n);
            }
            "--priority-templates" => {
                priority_templates_path =
                    Some(required_flag_value(args, &mut i, "--priority-templates")?.to_owned());
            }
            "--priority-rules" => {
                priority_rules_arg =
                    Some(required_flag_value(args, &mut i, "--priority-rules")?.to_owned());
            }
            "--small-molecule-terminal" => {
                let raw = required_flag_value(args, &mut i, "--small-molecule-terminal")?;
                small_molecule_terminal = Some(raw.parse().map_err(|_| {
                    anyhow::anyhow!(
                        "--small-molecule-terminal must be a non-negative integer, got {raw:?}"
                    )
                })?);
            }
            "--max-branching" => {
                let raw = required_flag_value(args, &mut i, "--max-branching")?;
                let n: usize = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--max-branching must be a positive integer, got {raw:?}")
                })?;
                if n == 0 {
                    bail!("--max-branching must be a positive integer (got 0)");
                }
                max_branching = Some(n);
            }
            "--route-diversity" => {
                route_diversity = true;
            }
            "--diversity-radius" => {
                let raw = required_flag_value(args, &mut i, "--diversity-radius")?;
                let radius: f64 = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--diversity-radius must be a number in [0,1), got {raw:?}")
                })?;
                if !(0.0..1.0).contains(&radius) {
                    bail!("--diversity-radius must be a number in [0,1) (got {raw})");
                }
                diversity_radius = radius;
                route_diversity = true;
            }
            "--ban-molecules" => {
                ban_molecules_path =
                    Some(required_flag_value(args, &mut i, "--ban-molecules")?.to_owned());
            }
            "--ban-smiles" => {
                ban_smiles_arg =
                    Some(required_flag_value(args, &mut i, "--ban-smiles")?.to_owned());
            }
            "--max-bb-price" => {
                let raw = required_flag_value(args, &mut i, "--max-bb-price")?;
                let price: f64 = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--max-bb-price must be a non-negative number, got {raw:?}")
                })?;
                if !price.is_finite() || price < 0.0 {
                    bail!("--max-bb-price must be a finite non-negative number (got {raw})");
                }
                max_bb_price = Some(price);
            }
            "--cluster" => {
                cluster = true;
            }
            "--n-clusters" => {
                let raw = required_flag_value(args, &mut i, "--n-clusters")?;
                let k: usize = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--n-clusters must be a positive integer, got {raw:?}")
                })?;
                if k == 0 {
                    bail!("--n-clusters must be a positive integer (got 0)");
                }
                n_clusters = Some(k);
                cluster = true;
            }
            "--max-clusters" => {
                let raw = required_flag_value(args, &mut i, "--max-clusters")?;
                max_clusters = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--max-clusters must be an integer >= 2, got {raw:?}")
                })?;
                if max_clusters < 2 {
                    bail!("--max-clusters must be an integer >= 2 (got {max_clusters})");
                }
                cluster = true;
            }
            "--speed-profile" => {
                // Explicit speed arm: keep the legacy default unchanged,
                // while enabling the applicability index for users who
                // accept its measured target-dependent trade-off.
                bond_index = true;
            }
            "--ring-context-policy" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!(
                        "--ring-context-policy requires a value \
                         (disabled|audit-only|conservative|ring-only|element-only)"
                    );
                };
                ring_context_policy_arg = Some(v.clone());
            }
            "--ring-context-sidecar" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--ring-context-sidecar requires a <path> value");
                };
                ring_context_sidecar_path = Some(v.clone());
            }
            "--spectator-bond-policy" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--spectator-bond-policy requires a value (off|diagnostics-only|gated)");
                };
                spectator_bond_policy_arg = Some(v.clone());
            }
            "--element-accounting-policy" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!(
                        "--element-accounting-policy requires a value \
                         (off|diagnostics-only|gated|retry-on-integrity-failure)"
                    );
                };
                element_accounting_policy_arg = Some(v.clone());
            }
            "--beam-diversity-policy" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!(
                        "--beam-diversity-policy requires a value (off|diagnostics-only|active|adaptive)"
                    );
                };
                beam_diversity_policy_arg = Some(v.clone());
            }
            "--beam-diversity-slots" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--beam-diversity-slots requires a <N> value");
                };
                beam_diversity_slots_arg = Some(v.clone());
            }
            "--reranker-model" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--reranker-model requires a <path> value");
                };
                reranker_model_path = Some(v.clone());
            }
            "--reranker-freq-table" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--reranker-freq-table requires a <path> value");
                };
                reranker_freq_table_path = Some(v.clone());
            }
            "--downstream-selector" => {
                downstream_selector = true;
            }
            "--search-mode" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--search-mode requires a <standard|coverage|recovery> value");
                };
                search_mode_arg = Some(v.clone());
            }
            "--search-profile" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--search-profile requires a <fast|balanced|deep> value");
                };
                search_profile_arg = Some(v.clone());
            }
            "--coverage-templates" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--coverage-templates requires a <path> value");
                };
                coverage_templates_path = Some(v.clone());
            }
            "--recovery-coverage-tier" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--recovery-coverage-tier requires a <path> value");
                };
                recovery_coverage_tier_paths.push(v.clone());
            }
            "--coverage-timeout-secs" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--coverage-timeout-secs requires an <N> value");
                };
                coverage_timeout_secs_arg = Some(v.clone());
            }
            "--coverage-beam-width" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--coverage-beam-width requires an <N> value");
                };
                coverage_beam_width_arg = Some(v.clone());
            }
            "--recovery-depth" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--recovery-depth requires an <N> value");
                };
                recovery_depth_arg = Some(v.clone());
            }
            "--recovery-beam-width" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--recovery-beam-width requires an <N> value");
                };
                recovery_beam_width_arg = Some(v.clone());
            }
            "--recovery-timeout-secs" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--recovery-timeout-secs requires an <N> value");
                };
                recovery_timeout_secs_arg = Some(v.clone());
            }
            "--recovery-stage-policy" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    bail!("--recovery-stage-policy requires a <full|native> value");
                };
                recovery_stage_policy_arg = Some(v.clone());
            }
            "--bb-prices" => {
                bb_prices_path = Some(required_flag_value(args, &mut i, "--bb-prices")?.to_owned());
            }
            "--stock" => {
                stock_path = Some(required_flag_value(args, &mut i, "--stock")?.to_owned());
            }
            "--objectives" => {
                objectives_spec = required_flag_value(args, &mut i, "--objectives")?.to_owned();
            }
            "--constraints" => {
                constraints_path =
                    Some(required_flag_value(args, &mut i, "--constraints")?.to_owned());
            }
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            "--scorer" => {
                scorer_path = Some(required_flag_value(args, &mut i, "--scorer")?.to_owned());
            }
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            "--scorer-ordering-only" => {
                scorer_ordering_only = true;
            }
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            "--scorer-ordering-blend" => {
                let value = required_flag_value(args, &mut i, "--scorer-ordering-blend")?;
                scorer_ordering_blend = value.parse::<f64>().map_err(|_| {
                    anyhow::anyhow!("--scorer-ordering-blend must be a number in [0,1]")
                })?;
                if !scorer_ordering_blend.is_finite()
                    || !(0.0..=1.0).contains(&scorer_ordering_blend)
                {
                    bail!("--scorer-ordering-blend must be a number in [0,1]");
                }
            }
            other => bail!("unknown option {other:?}"),
        }
        i += 1;
    }

    let Some(target_smiles) = target else {
        bail!(
            "Usage: renkin --target <SMILES> [--depth <N>] [--max-routes <N>] \
             [--beam-width <N>] [--building-blocks <path>] [--templates <path>] \
             [--format json|tree|mermaid]\n\
             \n\
             Options:\n  \
             --target / -t      Target molecule SMILES\n  \
             --depth  / -d      Max retrosynthesis depth (default: 5)\n  \
             --max-routes / -n  Max routes to return (default: 5)\n  \
             --beam-width / -w  Beam search width, 0 = unlimited A* (default: 0)\n  \
             --search-strategy <a-star|beam>  Assert which frontier discipline this run \
             uses; must agree with --beam-width (0 = a-star, >0 = beam). Reporting and \
             validation only -- it never changes which strategy runs\n  \
             --building-blocks  Path to .smi file of commercial starting materials\n  \
             --templates        Path to extracted SMIRKS templates file (tab-separated)\n  \
             --template-metadata <path>  JSON sidecar of curated evidence keyed by template_id\n  \
             --template-policy-manifest <path>  Hash-pinned ordering-only policy manifest\n  \
             --template-policy-artifact <path>  Static policy score-table artifact\n  \
             --value-model-manifest <path>  Hash-pinned value-model manifest\n  \
             --value-model-artifact <path>  Static value-model artifact\n  \
             --retro-generator-slots <N>  Extra beam capacity for direct-generator proposals\n  \
             --format / -f      Output format: json (default), tree, mermaid, aizynth \
             (AiZynthFinder trees.json-shaped route list; unmapped reactions), synplanner \
             (SynPlanner write_routes_json-shaped object; unmapped reactions), html \
             (self-contained route report with 2D depictions; needs the default `depict` feature)\n  \
             --avoid-elements / -e  Comma-separated elements to ban from BBs (e.g. \"Br,I\")\n  \
             --require-elements / -r  Comma-separated elements each route must supply (e.g. \"B\")\n  \
             --verbose / -v         Print search statistics to stderr\n  \
             --search-diagnostics   Add a \"search_diagnostics\" block (beam eviction, \
             cross-template dedup, branching factor -- Issue #101) to JSON output\n  \
             --candidate-trace-limit <N>  Also collect up to N per-candidate trace records \
             (implies --search-diagnostics; offline diagnostic use, competitive program Phase 1B)\n  \
             --time-limit-secs <N>  Standard-search wall-clock budget in seconds (cooperative; \
             routes found before the deadline are kept; JSON reports \"termination\")\n  \
             --exclude-target-from-stock  Never treat the target itself as stock, so an \
             in-stock target still gets synthesis routes (no depth-0 route)\n  \
             --cluster              Add \"route_clusters\" (structural tree-edit distance matrix + \
             average-linkage cluster labels, AiZynthFinder route-clustering parity) to JSON output\n  \
             --n-clusters <K>       Fix the cluster count (implies --cluster); default: silhouette\n  \
             --max-clusters <N>     Upper bound for silhouette selection (default 5; implies --cluster)\n  \
             --max-expansions <N>   Deterministic expansion budget for standard search \
             (Syntheseus/AiZynthFinder iteration limit); JSON reports \"termination\"\n  \
             --first-route-stats    Add a \"first_route\" receipt (expansions, expansion calls, \
             and wall time to the first accepted route; Syntheseus parity)\n  \
             --search-stats         Add \"search_stats\": nodes generated/expanded, cache and \
             stock-lookup counts, first-route receipt, termination, and wall time (SynPlanner \
             Tree.report parity), also when routes are found\n  \
             --max-tree-size <N>    Stop once N search nodes exist (SynPlanner max_tree_size; \
             deterministic memory bound)\n  \
             --priority-templates <path>  Template IDs or rule names (one per line) tried ahead \
             of their siblings in every expansion (SynPlanner use_priority)\n  \
             --priority-rules <a,b> Same, comma-separated\n  \
             --small-molecule-terminal <N>  Treat molecules with <= N heavy atoms as route \
             terminals even when not in stock (SynPlanner min_mol_size; opt-in). JSON reports \
             which leaves are size terminals rather than stock\n  \
             --max-branching <N>    Keep at most N distinct precursor sets per expanded \
             molecule, cheapest first (ASKCOS max_branching / AiZynthFinder cutoff_number)\n  \
             --route-diversity      Add \"route_set_diversity\": the packing number of \
             pairwise-distinct routes under reaction-Jaccard distance (Syntheseus parity)\n  \
             --diversity-radius <r> Distinctness radius in [0,1) (default 0.999 = reaction-\
             disjoint; implies --route-diversity)\n  \
             --ban-molecules <path> SMILES file of molecules that may never appear as a \
             precursor (ASKCOS banned chemicals; exact stock identity)\n  \
             --ban-smiles <A,B,..>  Comma-separated banned molecules (same semantics)\n  \
             --max-bb-price <X>     Drop --stock CSV entries priced above X (ASKCOS max price; \
             same unit as the CSV price column; unpriced entries are kept and counted)\n  \
             --bond-index           Bond-center template index: ~24%% faster, no accuracy loss\n  \
             --speed-profile        Explicit speed arm; currently enables --bond-index\n  \
             --bb-prices <path>     CSV (SMILES,price_per_gram) for route cost scoring\n  \
             --ring-context-policy <policy>  disabled (default) | audit-only | conservative | \
             ring-only | element-only\n  \
             --ring-context-sidecar <path>   Ring-context metadata JSON, required unless policy \
             is disabled\n  \
             --spectator-bond-policy <policy>  off (default) | diagnostics-only | gated -- \
             detects a real target bond a retro-rule's own SMIRKS never declares broken but \
             chematic silently drops from precursors (docs/design/spectator-bond-fail-closed-\
             gating-v0.md). diagnostics-only records findings in --search-diagnostics output \
             only; gated additionally excludes the specific candidate a confident finding \
             applies to (v1: rules with no '#' in their SMIRKS only -- others stay \
             diagnostics-only regardless of this flag)\n  \
             --element-accounting-policy <policy>  off (default) | diagnostics-only | gated | \
             retry-on-integrity-failure -- \
             detects a candidate whose target needs more of some heavy element than its \
             precursors collectively supply (docs/design/candidate-time-element-accounting-\
             gate-v0.md). diagnostics-only records the verdict in --search-diagnostics output \
             only; gated excludes the specific candidate; retry-on-integrity-failure keeps the \
             fast off-policy first pass and retries with gated only if completed routes were \
             rejected for an unaccounted target element\n  \
             --beam-diversity-policy <policy>  off (default) | diagnostics-only | active | adaptive | \
             retry-on-beam-exhaustion -- \
             reserves --beam-diversity-slots beam slots for template-family diversity instead \
             of pure score, so a lower-scoring candidate from an underrepresented rule isn't \
             fully crowded out by many higher-scoring same-rule siblings \
             (docs/design/diversity-reserved-beam-v0.md). adaptive derives a conservative \
             reservation from current family pressure; diagnostics-only records what active \
             would additionally keep without changing selection; active actually reserves the \
             slots; retry-on-beam-exhaustion keeps the score-only first pass and retries \
             with active only after an unsuccessful run actually hits the beam limit\n  \
             --beam-diversity-slots <N>  Beam slots reserved under diagnostics-only/active/\
             retry-on-beam-exhaustion \
             (default 0, i.e. no reservation even if the policy is opted into); ignored under \
             off\n  \
             --reranker-model <path>       Frozen LightGBM model.txt for candidate reranking \
             (Issue #101 Task 35); ordering-only, requires --reranker-freq-table too\n  \
             --reranker-freq-table <path>  TRAIN-frozen template frequency_table.json for the \
             reranker\n  \
             (either flag missing, or the model fails to load, falls back to legacy ordering \
             with a stderr warning -- never a hard error)\n  \
             --downstream-selector          Opt-in one-step stock-reachability ordering; \
             ordering-only and mutually exclusive with --reranker-model/--reranker-freq-table\n  \
             --search-mode standard|coverage|recovery  standard (default): unchanged behavior. \
             coverage: Stage 1 (--templates) runs first; only if it finds nothing does Stage 2 \
             run against --coverage-templates (Phase 41.18B, docs/design/coverage-mode-v0.md). \
             recovery: baseline success is preserved; completed failures conditionally try \
             element-accounting, diversity, one deeper search, then optional coverage (#239)\n  \
             --search-profile fast|balanced|deep  Named budget profile: fast keeps the historical \
             standard search; balanced/deep select bounded recovery with profile-specific depth, \
             beam, diversity, and timeout defaults (explicit low-level flags remain authoritative)\n  \
             --recovery-depth <N>          Recovery mode's deeper-search limit (default: \
             --depth + 1; must be greater than baseline depth)\n  \
             --recovery-beam-width <N>    Recovery mode's bounded wider-beam retry after \
             baseline beam exhaustion; must be greater than --beam-width\n  \
             --recovery-timeout-secs <N> Whole recovery cascade cooperative budget; later \
             stages share the remaining time\n  \
             --recovery-stage-policy full|native  full keeps the complete recovery cascade; \
             native retries only beam width and depth for native route-found optimization\n  \
             --coverage-templates <path>   Stage 2's template set; required with coverage, \
             optional final stage with recovery; validated before any search runs\n  \
             --recovery-coverage-tier <path>  Recovery-only intermediate coverage tier; may be \
             repeated and runs in argument order before --coverage-templates\n  \
             --coverage-timeout-secs <N>   Optional positive-integer wall-clock budget for \
             Stage 2 only (cooperative cancellation, not a hard bound); default: unlimited\n  \
             --coverage-beam-width <N>    Optional Stage-2-only beam width override; 0 means \
             unlimited. Stage 1 keeps --beam-width unchanged; default: same as Stage 1\n  \
             coverage/recovery-with-coverage do not support --bond-index, --scorer, or an active \
             --ring-context-policy (fails loud before Stage 1 runs)"
        );
    };

    if !matches!(
        format.as_str(),
        "json"
            | "tree"
            | "mermaid"
            | "explain"
            | "compare"
            | "table"
            | "compare-json"
            | "pareto"
            | "aizynth"
            | "aizynthfinder"
            | "synplanner"
            | "html"
    ) {
        bail!(
            "unsupported --format {format:?} (expected json|tree|mermaid|explain|compare|table|compare-json|pareto|aizynth|synplanner|html)"
        );
    }

    if route_diversity && format != "json" {
        bail!("--route-diversity/--diversity-radius require --format json");
    }
    if cluster && format != "json" {
        bail!("--cluster/--n-clusters/--max-clusters require --format json");
    }

    let requested_search_profile = search_profile_arg.clone();

    // G5: named search profiles. The absent profile remains byte-for-byte
    // compatible with the historical CLI. Profiles only fill recovery
    // defaults; explicit low-level flags remain authoritative.
    if let Some(profile) = search_profile_arg.as_deref() {
        if !matches!(profile, "fast" | "balanced" | "deep") {
            bail!("invalid --search-profile '{profile}' (expected fast|balanced|deep)");
        }
        if search_mode_arg.is_some() {
            bail!("--search-profile cannot be combined with --search-mode");
        }
        match profile {
            "fast" => {}
            "balanced" | "deep" => {
                search_mode_arg = Some("recovery".to_owned());
                if beam_width == 0 {
                    // Recovery's diversity stage requires a bounded baseline
                    // beam. Keep the historical unlimited default untouched
                    // when no named profile was requested.
                    beam_width = 100;
                }
                if recovery_depth_arg.is_none() {
                    recovery_depth_arg = Some((max_depth + 1).to_string());
                }
                if recovery_beam_width_arg.is_none() {
                    let baseline_beam = if beam_width == 0 { 100 } else { beam_width };
                    let recovery_beam = if profile == "deep" {
                        baseline_beam.saturating_mul(2).max(200)
                    } else {
                        baseline_beam.max(200)
                    };
                    recovery_beam_width_arg = Some(recovery_beam.to_string());
                }
                if recovery_timeout_secs_arg.is_none() {
                    recovery_timeout_secs_arg =
                        // The balanced native arm caps tail latency at 15 s;
                        // deep keeps the larger recovery budget for coverage.
                        Some(if profile == "deep" { 120 } else { 15 }.to_string());
                }
                if beam_diversity_slots_arg.is_none() {
                    beam_diversity_slots_arg =
                        // Diversity selection is intentionally reserved for
                        // deep mode: on large template sets it is materially
                        // more expensive than the bounded beam retry itself.
                        Some(if profile == "deep" { 10 } else { 0 }.to_string());
                }
                if recovery_stage_policy_arg.is_none() {
                    recovery_stage_policy_arg = Some("native".to_owned());
                }
            }
            _ => unreachable!("profile validated above"),
        }
    }

    // Phase 41.18B: coverage mode. `search_mode_arg` absent or "standard"
    // is byte-for-byte the pre-existing path below -- this whole block is
    // additive. Resolved and validated here, before any of the env/rules/
    // scorer/ring-context loading below -- specifically so an unsupported
    // option combination (--bond-index / --scorer / an active
    // --ring-context-policy) is rejected by flag presence alone, before
    // this process attempts to load a real ONNX model or ring-context
    // sidecar file for a combination that's going to be rejected anyway.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SearchMode {
        Standard,
        Coverage,
        Recovery,
    }
    let search_mode = match search_mode_arg.as_deref() {
        None | Some("standard") => SearchMode::Standard,
        Some("coverage") => SearchMode::Coverage,
        Some("recovery") => SearchMode::Recovery,
        Some(other) => {
            bail!("invalid --search-mode '{other}' (expected standard|coverage|recovery)")
        }
    };
    match search_mode {
        SearchMode::Standard => {
            if coverage_templates_path.is_some() {
                bail!("--coverage-templates requires --search-mode coverage or recovery");
            }
            if coverage_timeout_secs_arg.is_some() {
                bail!("--coverage-timeout-secs requires --search-mode coverage or recovery");
            }
            if coverage_beam_width_arg.is_some() {
                bail!("--coverage-beam-width requires --search-mode coverage or recovery");
            }
            if recovery_depth_arg.is_some() {
                bail!("--recovery-depth requires --search-mode recovery");
            }
            if recovery_beam_width_arg.is_some() {
                bail!("--recovery-beam-width requires --search-mode recovery");
            }
            if recovery_timeout_secs_arg.is_some() {
                bail!("--recovery-timeout-secs requires --search-mode recovery");
            }
            if recovery_stage_policy_arg.is_some() {
                bail!("--recovery-stage-policy requires --search-mode recovery");
            }
            if !recovery_coverage_tier_paths.is_empty() {
                bail!("--recovery-coverage-tier requires --search-mode recovery");
            }
        }
        SearchMode::Coverage => {
            if recovery_depth_arg.is_some() {
                bail!("--recovery-depth requires --search-mode recovery");
            }
            if recovery_beam_width_arg.is_some() {
                bail!("--recovery-beam-width requires --search-mode recovery");
            }
            if recovery_timeout_secs_arg.is_some() {
                bail!("--recovery-timeout-secs requires --search-mode recovery");
            }
            if coverage_templates_path.is_none() {
                bail!("--search-mode coverage requires --coverage-templates <path>");
            }
            if !recovery_coverage_tier_paths.is_empty() {
                bail!("--recovery-coverage-tier requires --search-mode recovery");
            }
            if element_accounting_policy_arg.as_deref() == Some("retry-on-integrity-failure") {
                bail!(
                    "--element-accounting-policy retry-on-integrity-failure is currently \
                     supported only with --search-mode standard"
                );
            }
            if beam_diversity_policy_arg.as_deref() == Some("retry-on-beam-exhaustion") {
                bail!(
                    "--beam-diversity-policy retry-on-beam-exhaustion is currently \
                     supported only with --search-mode standard"
                );
            }
            let ring_context_policy_active = ring_context_policy_arg
                .as_deref()
                .is_some_and(|p| p != "disabled");
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            let onnx_scorer_active = scorer_path.is_some();
            #[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
            let onnx_scorer_active = false;
            renkin::coverage_mode::validate_coverage_mode_flags(
                bond_index,
                ring_context_policy_active,
                onnx_scorer_active,
            )?;
        }
        SearchMode::Recovery => {
            if element_accounting_policy_arg
                .as_deref()
                .is_some_and(|p| p != "off")
            {
                bail!(
                    "--search-mode recovery orchestrates element accounting internally; \
                     do not combine it with --element-accounting-policy"
                );
            }
            if beam_diversity_policy_arg
                .as_deref()
                .is_some_and(|p| p != "off")
            {
                bail!(
                    "--search-mode recovery orchestrates beam diversity internally; \
                     use --beam-diversity-slots without --beam-diversity-policy"
                );
            }
            if coverage_templates_path.is_none()
                && recovery_coverage_tier_paths.is_empty()
                && (coverage_timeout_secs_arg.is_some() || coverage_beam_width_arg.is_some())
            {
                bail!(
                    "--coverage-timeout-secs/--coverage-beam-width require \
                     a coverage tier in recovery mode"
                );
            }
            if coverage_templates_path.is_some() || !recovery_coverage_tier_paths.is_empty() {
                let ring_context_policy_active = ring_context_policy_arg
                    .as_deref()
                    .is_some_and(|p| p != "disabled");
                #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
                let onnx_scorer_active = scorer_path.is_some();
                #[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
                let onnx_scorer_active = false;
                renkin::coverage_mode::validate_coverage_mode_flags(
                    bond_index,
                    ring_context_policy_active,
                    onnx_scorer_active,
                )?;
            }
        }
    }
    if max_expansions.is_some() && search_mode != SearchMode::Standard {
        bail!("--max-expansions applies to --search-mode standard only");
    }
    if max_tree_size.is_some() && search_mode != SearchMode::Standard {
        bail!("--max-tree-size applies to --search-mode standard only");
    }
    let priority_templates: Option<std::collections::HashSet<String>> =
        if priority_templates_path.is_some() || priority_rules_arg.is_some() {
            let mut names = std::collections::HashSet::new();
            if let Some(ref path) = priority_templates_path {
                let content = read_bounded_text_file(path, "--priority-templates")?;
                names.extend(
                    content
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('#'))
                        .filter_map(|l| l.split_whitespace().next())
                        .map(str::to_owned),
                );
            }
            if let Some(ref raw) = priority_rules_arg {
                names.extend(
                    raw.split(',')
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned),
                );
            }
            if names.is_empty() {
                bail!("--priority-templates/--priority-rules contained no names");
            }
            Some(names)
        } else {
            None
        };
    if max_bb_price.is_some() && stock_path.is_none() {
        bail!("--max-bb-price requires --stock <csv> (the price column it filters on)");
    }
    let banned_molecules: Option<std::collections::HashSet<String>> =
        if ban_molecules_path.is_some() || ban_smiles_arg.is_some() {
            let mut lines: Vec<String> = Vec::new();
            if let Some(ref path) = ban_molecules_path {
                let content = read_bounded_text_file(path, "--ban-molecules")?;
                lines.extend(content.lines().map(str::to_owned));
            }
            if let Some(ref raw) = ban_smiles_arg {
                lines.extend(raw.split(',').map(|s| s.trim().to_owned()));
            }
            let set = search::banned_molecule_set(lines.iter().map(String::as_str))?;
            if set.is_empty() {
                bail!("--ban-molecules/--ban-smiles contained no molecules");
            }
            let target_key = search::banned_molecule_set([target_smiles.as_str()])?;
            if target_key.iter().any(|key| set.contains(key)) {
                bail!("the target itself is in the banned-molecule list");
            }
            Some(set)
        } else {
            None
        };
    if time_limit_secs_arg.is_some() && search_mode != SearchMode::Standard {
        bail!(
            "--time-limit-secs applies to --search-mode standard; use \
             --coverage-timeout-secs or --recovery-timeout-secs for the other modes"
        );
    }
    let time_limit: Option<std::time::Duration> = match time_limit_secs_arg.as_deref() {
        None => None,
        Some(raw) => {
            let n: u64 = raw.parse().map_err(|_| {
                anyhow::anyhow!("--time-limit-secs must be a positive integer, got {raw:?}")
            })?;
            if n == 0 {
                bail!("--time-limit-secs must be a positive integer (got 0)");
            }
            Some(std::time::Duration::from_secs(n))
        }
    };
    let coverage_timeout: Option<std::time::Duration> = match coverage_timeout_secs_arg {
        None => None,
        Some(ref s) => {
            let n: u64 = s.parse().map_err(|_| {
                anyhow::anyhow!("--coverage-timeout-secs must be a positive integer, got {s:?}")
            })?;
            if n == 0 {
                bail!("--coverage-timeout-secs must be a positive integer (got 0)");
            }
            Some(std::time::Duration::from_secs(n))
        }
    };
    let coverage_beam_width: Option<usize> = coverage_beam_width_arg
        .map(|s| {
            s.parse().map_err(|_| {
                anyhow::anyhow!("--coverage-beam-width must be a non-negative integer, got {s:?}")
            })
        })
        .transpose()?;

    // --stock overrides --building-blocks and --bb-prices
    let mut stock_price_filter: Option<StockPriceFilterReceipt> = None;
    let (env, bb_price_map) = if let Some(ref path) = stock_path {
        let mut entries = load_stock_csv(path)?;
        if let Some(cap) = max_bb_price {
            let before = entries.len();
            let unpriced = entries.iter().filter(|e| e.price_jpy.is_none()).count();
            entries.retain(|e| e.price_jpy.is_none_or(|price| price <= cap));
            stock_price_filter = Some(StockPriceFilterReceipt {
                max_price: cap,
                entries_kept: entries.len(),
                entries_excluded: before - entries.len(),
                unpriced_entries_kept: unpriced,
            });
        }
        let smiles_owned: Vec<String> = entries.iter().map(|e| e.smiles.clone()).collect();
        let smiles_refs: Vec<&str> = smiles_owned.iter().map(|s| s.as_str()).collect();
        let stock_env = chem_env::ChemEnv::in_memory(&smiles_refs);
        let prices: std::collections::HashMap<String, f64> = entries
            .into_iter()
            .filter_map(|e| e.price_jpy.map(|p| (e.smiles, p)))
            .collect();
        (stock_env, Some(prices))
    } else {
        let env = match bb_path {
            Some(ref path) => chem_env::ChemEnv::load(path)?,
            None => chem_env::ChemEnv::load("data/building_blocks.smi")
                .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS)),
        };
        let prices = bb_prices_path.as_deref().map(load_prices).transpose()?;
        (env, prices)
    };
    let env = match small_molecule_terminal {
        Some(max_heavy_atoms) => env.with_small_molecule_terminal(max_heavy_atoms),
        None => env,
    };

    let mut rules = chem_env::default_rules();
    if let Some(ref path) = templates_path {
        chem_env::validate_template_file(path)?;
        let mut extra = chem_env::load_rules_from_file(path);
        if let Some(k) = top_templates {
            extra = chem_env::top_templates_by_weight(extra, k);
        }
        eprintln!("Loaded {} templates from {path}", extra.len());
        report_hash_atom_unsupported(&extra);
        rules.extend(extra);
    }

    // Malformed metadata must fail before any search runs.
    let template_metadata = template_metadata_path
        .as_deref()
        .map(renkin::evidence::load_template_metadata)
        .transpose()?;
    if let Some(ref tm) = template_metadata {
        let known_ids: std::collections::HashSet<&str> =
            rules.iter().map(|r| r.template_id.as_str()).collect();
        renkin::evidence::warn_unknown_templates(tm, &known_ids);
    }
    // Keep the selector's lookahead cache tied to this exact stock/rule
    // snapshot while the search borrows the same loaded inputs.
    let env = std::sync::Arc::new(env);
    let rules_for_selector = std::sync::Arc::new(rules.clone());
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let nn_scorer: Option<std::sync::Arc<renkin::scorer::nn::TemplateScorer>> =
        scorer_path.as_deref().map(|p| {
            let top_k = rules.len();
            let rules_offset = renkin::chem_env::default_rules().len();
            renkin::scorer::nn::TemplateScorer::from_path(p, top_k, rules_offset)
                .map(std::sync::Arc::new)
                .unwrap_or_else(|e| {
                    eprintln!("scorer load error: {e}");
                    std::process::exit(1)
                })
        });
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let nn_scorer_for_search = if scorer_ordering_only {
        None
    } else {
        nn_scorer.clone()
    };

    // Issue #101 Task 35: ordering-only candidate reranker. Unlike --scorer
    // above, a problem here never aborts the run -- both flags are opt-in,
    // and the whole point of a staged rollout is that a bad model file or a
    // missing sibling flag degrades to this crate's pre-existing ordering
    // rather than blocking prediction.
    let reranker: Option<std::sync::Arc<dyn renkin::candidate::CandidateReranker>> =
        if downstream_selector {
            if reranker_model_path.is_some() || reranker_freq_table_path.is_some() {
                bail!(
                    "--downstream-selector cannot be combined with \
                     --reranker-model/--reranker-freq-table"
                );
            }
            eprintln!("Loaded ordering-only downstream reachability selector");
            Some(std::sync::Arc::new(
                renkin::candidate::DownstreamReachabilityReranker::new(
                    std::sync::Arc::clone(&env),
                    std::sync::Arc::clone(&rules_for_selector),
                ),
            ))
        } else {
            match (
                reranker_model_path.as_deref(),
                reranker_freq_table_path.as_deref(),
            ) {
                (Some(model_path), Some(freq_path)) => {
                    match renkin::reranker::RuntimeReranker::from_paths(model_path, freq_path) {
                        Ok(r) => Some(std::sync::Arc::new(r)),
                        Err(e) => {
                            eprintln!(
                                "warning: failed to load --reranker-model/--reranker-freq-table \
                                 ({e:#}); falling back to legacy ordering for this run"
                            );
                            None
                        }
                    }
                }
                (None, None) => None,
                _ => {
                    eprintln!(
                        "warning: --reranker-model and --reranker-freq-table must both be given; \
                         falling back to legacy ordering for this run"
                    );
                    None
                }
            }
        };

    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let reaction_prior: Option<std::sync::Arc<dyn search::ReactionPrior>> = match (
        template_policy_manifest_path.as_deref(),
        template_policy_artifact_path.as_deref(),
    ) {
        (Some(_), _) | (_, Some(_)) if scorer_ordering_only => {
            bail!("--scorer-ordering-only cannot be combined with --template-policy-*")
        }
        (Some(manifest_path), Some(artifact_path)) => {
            let (_, policy) = renkin::template_policy::StaticTemplatePolicy::from_files(
                manifest_path,
                artifact_path,
            )?;
            eprintln!("Loaded ordering-only template policy from {artifact_path}");
            Some(std::sync::Arc::new(search::TemplatePolicyPrior::new(
                policy, &rules,
            )))
        }
        (None, None) if scorer_ordering_only => {
            let scorer = nn_scorer
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("--scorer-ordering-only requires --scorer"))?;
            let policy = renkin::scorer::nn::OnnxTemplatePolicy::new(scorer.clone());
            eprintln!("Loaded ordering-only ONNX template policy from --scorer");
            Some(std::sync::Arc::new(
                search::TemplatePolicyPrior::with_model_weight(
                    std::sync::Arc::new(policy),
                    &rules,
                    scorer_ordering_blend,
                ),
            ))
        }
        (None, None) => None,
        _ => bail!(
            "--template-policy-manifest and --template-policy-artifact must be given together"
        ),
    };

    #[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
    let reaction_prior: Option<std::sync::Arc<dyn search::ReactionPrior>> = match (
        template_policy_manifest_path.as_deref(),
        template_policy_artifact_path.as_deref(),
    ) {
        (Some(manifest_path), Some(artifact_path)) => {
            let (_, policy) = renkin::template_policy::StaticTemplatePolicy::from_files(
                manifest_path,
                artifact_path,
            )?;
            eprintln!("Loaded ordering-only template policy from {artifact_path}");
            Some(std::sync::Arc::new(search::TemplatePolicyPrior::new(
                policy, &rules,
            )))
        }
        (None, None) => None,
        _ => bail!(
            "--template-policy-manifest and --template-policy-artifact must be given together"
        ),
    };

    let value_estimator: Option<std::sync::Arc<dyn search::MoleculeValueEstimator>> = match (
        value_model_manifest_path.as_deref(),
        value_model_artifact_path.as_deref(),
    ) {
        (Some(manifest_path), Some(artifact_path)) => {
            let (_, model) = renkin::static_value_model::StaticValueModel::from_files(
                manifest_path,
                artifact_path,
            )?;
            eprintln!("Loaded hash-pinned value model from {artifact_path}");
            Some(std::sync::Arc::new(
                search::ValueModelEstimatorAdapter::new(model),
            ))
        }
        (None, None) => None,
        _ => bail!("--value-model-manifest and --value-model-artifact must be given together"),
    };

    let retro_generator: Option<std::sync::Arc<dyn renkin::retro_generator::RetroGenerator>> =
        match (
            retro_generator_manifest_path.as_deref(),
            retro_generator_artifact_path.as_deref(),
        ) {
            (Some(manifest_path), Some(artifact_path)) => {
                let (_, generator) =
                    renkin::static_retro_generator::StaticRetroGenerator::from_files(
                        manifest_path,
                        artifact_path,
                    )?;
                eprintln!("Loaded hash-pinned retro generator from {artifact_path}");
                Some(generator)
            }
            (None, None) => None,
            _ => bail!(
                "--retro-generator-manifest and --retro-generator-artifact must be given together"
            ),
        };

    let ring_context_safety_policy = match ring_context_policy_arg.as_deref() {
        None | Some("disabled") => None,
        Some("audit-only") => Some(ring_context::ExtractedTemplateSafetyPolicy::AUDIT_ONLY),
        Some("conservative") => Some(ring_context::ExtractedTemplateSafetyPolicy::CONSERVATIVE),
        Some("ring-only") => Some(ring_context::ExtractedTemplateSafetyPolicy::RING_ONLY),
        Some("element-only") => Some(ring_context::ExtractedTemplateSafetyPolicy::ELEMENT_ONLY),
        Some(other) => {
            eprintln!(
                "error: invalid --ring-context-policy '{other}' \
                 (expected disabled|audit-only|conservative|ring-only|element-only)"
            );
            std::process::exit(1);
        }
    };
    // Issue #72: with no `--ring-context-policy`, extracted templates used
    // to be applied with no ring-topology guard at all. They now default to
    // `conservative` whenever the loaded `--templates` content is the
    // corpus the built-in sidecar was generated from; a user's own template
    // file has no shipped metadata, so it stays unguarded and says so.
    // `--ring-context-policy disabled` remains the explicit opt-out, which
    // reproduction runs of the `Disabled` ablation arm must pass.
    //
    // Coverage tiers are deliberately excluded: `coverage_mode` rejects an
    // active policy outright (Stage 2 would need its own sidecar against
    // the coverage template set), and the early flag check above keys off
    // the flag, so defaulting it on here would turn a working coverage run
    // into a hard error.
    let coverage_tier_in_play =
        coverage_templates_path.is_some() || !recovery_coverage_tier_paths.is_empty();
    let ring_context_config = match ring_context_safety_policy {
        None if ring_context_policy_arg.is_some() || coverage_tier_in_play => {
            ring_context::RingContextConfig::Disabled
        }
        None => match templates_path.as_deref() {
            None => ring_context::RingContextConfig::Disabled,
            Some(templates_path) => {
                let templates_content = read_bounded_text_file(templates_path, "--templates")
                    .unwrap_or_else(|e| {
                        eprintln!("error: could not read --templates file {templates_path}: {e}");
                        std::process::exit(1);
                    });
                match ring_context::RingContextGuard::load_builtin(&templates_content) {
                    Ok(Some(guard)) => {
                        eprintln!(
                            "  ring-context guard: conservative (default), from the built-in \
                             sidecar for this template corpus -- pass \
                             --ring-context-policy disabled to turn it off"
                        );
                        ring_context::RingContextConfig::Guarded {
                            guard: std::sync::Arc::new(guard),
                            policy: ring_context::ExtractedTemplateSafetyPolicy::CONSERVATIVE,
                        }
                    }
                    Ok(None) => ring_context::RingContextConfig::Disabled,
                    Err(e) => {
                        eprintln!("error: failed to load the built-in ring-context sidecar: {e}");
                        std::process::exit(1);
                    }
                }
            }
        },
        Some(policy) => {
            let Some(templates_path) = templates_path.as_deref() else {
                eprintln!(
                    "error: --ring-context-policy requires --templates <path> (the sidecar is validated against the loaded template file's exact content)"
                );
                std::process::exit(1);
            };
            let templates_content = read_bounded_text_file(templates_path, "--templates")
                .unwrap_or_else(|e| {
                    eprintln!("error: could not read --templates file {templates_path}: {e}");
                    std::process::exit(1);
                });
            // An explicit policy with no `--ring-context-sidecar` is served
            // by the built-in one when it matches, so asking for a stricter
            // policy than the default no longer requires a file path. A
            // non-shipped template file still does: there is no metadata to
            // fall back to, and failing closed is the whole contract here.
            let loaded = match ring_context_sidecar_path.as_deref() {
                Some(sidecar_path) => {
                    ring_context::RingContextGuard::load(sidecar_path, &templates_content)
                }
                None => match ring_context::RingContextGuard::load_builtin(&templates_content) {
                    Ok(Some(guard)) => Ok(guard),
                    Ok(None) => {
                        eprintln!(
                            "error: --ring-context-policy requires --ring-context-sidecar <path> \
                             for a template file the built-in sidecar was not generated from"
                        );
                        std::process::exit(1);
                    }
                    Err(e) => Err(e),
                },
            };
            match loaded {
                Ok(g) => ring_context::RingContextConfig::Guarded {
                    guard: std::sync::Arc::new(g),
                    policy,
                },
                Err(e) => {
                    eprintln!("error: failed to load ring-context sidecar: {e}");
                    std::process::exit(1);
                }
            }
        }
    };

    // Reported here rather than at template-load time so it reflects the
    // guard that was actually resolved, including the built-in default.
    if matches!(
        ring_context_config,
        ring_context::RingContextConfig::Disabled
    ) {
        report_unguarded_extracted_templates(&rules, ring_context_policy_arg.is_none());
    }

    let spectator_bond_policy = match spectator_bond_policy_arg.as_deref() {
        None | Some("off") => renkin::spectator_bond::SpectatorBondPolicy::Off,
        Some("diagnostics-only") => renkin::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        Some("gated") => renkin::spectator_bond::SpectatorBondPolicy::Gated,
        Some(other) => {
            eprintln!(
                "error: invalid --spectator-bond-policy '{other}' \
                 (expected off|diagnostics-only|gated)"
            );
            std::process::exit(1);
        }
    };

    let element_accounting_retry =
        element_accounting_policy_arg.as_deref() == Some("retry-on-integrity-failure");
    let beam_diversity_retry =
        beam_diversity_policy_arg.as_deref() == Some("retry-on-beam-exhaustion");
    let element_accounting_policy = match element_accounting_policy_arg.as_deref() {
        None | Some("off") => search::ElementAccountingGatePolicy::Off,
        Some("diagnostics-only") => search::ElementAccountingGatePolicy::DiagnosticsOnly,
        Some("gated") => search::ElementAccountingGatePolicy::Gated,
        Some("retry-on-integrity-failure") => search::ElementAccountingGatePolicy::Off,
        Some(other) => {
            eprintln!(
                "error: invalid --element-accounting-policy '{other}' \
                 (expected off|diagnostics-only|gated|retry-on-integrity-failure)"
            );
            std::process::exit(1);
        }
    };

    let beam_diversity_policy = match beam_diversity_policy_arg.as_deref() {
        None | Some("off") => search::BeamDiversityPolicy::Off,
        Some("diagnostics-only") => search::BeamDiversityPolicy::DiagnosticsOnly,
        Some("active") => search::BeamDiversityPolicy::Active,
        Some("adaptive") => search::BeamDiversityPolicy::Adaptive,
        Some("retry-on-beam-exhaustion") => search::BeamDiversityPolicy::Off,
        Some(other) => {
            eprintln!(
                "error: invalid --beam-diversity-policy '{other}' \
                 (expected off|diagnostics-only|active|adaptive|retry-on-beam-exhaustion)"
            );
            std::process::exit(1);
        }
    };
    let beam_diversity_slots: usize = match beam_diversity_slots_arg.as_deref() {
        None => 0,
        Some(v) => match v.parse() {
            Ok(n) => n,
            Err(_) => {
                eprintln!(
                    "error: --beam-diversity-slots '{v}' is not a valid non-negative integer"
                );
                std::process::exit(1);
            }
        },
    };
    let retro_generator_slots: usize = match retro_generator_slots_arg.as_deref() {
        None => 0,
        Some(v) => match v.parse() {
            Ok(n) => n,
            Err(_) => {
                eprintln!("error: --retro-generator-slots '{v}' must be a non-negative integer");
                std::process::exit(1);
            }
        },
    };
    if element_accounting_retry && beam_diversity_retry {
        bail!(
            "--element-accounting-policy retry-on-integrity-failure cannot be combined with \
             --beam-diversity-policy retry-on-beam-exhaustion; select one auditable retry arm"
        );
    }
    // Issue #296 item 4, step 2: an explicit name for the frontier discipline
    // the search already selects from `--beam-width`. It never changes which
    // strategy runs -- it states the caller's expectation and fails loudly
    // when the two disagree, so a script that means to run a beam cannot
    // silently run unlimited A* because a `--beam-width` was dropped.
    match search_strategy_arg.as_deref() {
        None => {}
        Some("a-star") if beam_width != 0 => {
            bail!(
                "--search-strategy a-star requires --beam-width 0 (got {beam_width}); \
                 a positive width is the beam strategy"
            );
        }
        Some("beam") if beam_width == 0 => {
            bail!(
                "--search-strategy beam requires --beam-width > 0; 0 is the unlimited \
                 A* frontier"
            );
        }
        Some("a-star" | "beam") => {}
        Some(other) => bail!("--search-strategy must be a-star or beam, got {other:?}"),
    }
    if beam_diversity_retry && (beam_width == 0 || beam_diversity_slots == 0) {
        bail!(
            "--beam-diversity-policy retry-on-beam-exhaustion requires --beam-width > 0 and \
             --beam-diversity-slots > 0"
        );
    }

    let constraints: ConstraintSpec = match constraints_path.as_deref() {
        Some(path) => {
            let content = read_bounded_text_file(path, "--constraints")?;
            serde_json::from_str(&content)
                .with_context(|| format!("failed to parse --constraints {path}"))?
        }
        None => ConstraintSpec::default(),
    };

    renkin::constraints::validate_route_thresholds(
        constraints.max_route_cost,
        constraints.min_confidence,
        constraints.min_success_probability,
    )
    .map_err(|message| anyhow::anyhow!(message))?;

    // constraints override CLI flags when present
    let eff_depth = constraints.max_depth.unwrap_or(max_depth);
    let recovery_depth = if search_mode == SearchMode::Recovery {
        let depth = match recovery_depth_arg.as_deref() {
            Some(raw) => raw.parse::<u32>().map_err(|_| {
                anyhow::anyhow!("--recovery-depth must be a non-negative integer, got {raw:?}")
            })?,
            None => eff_depth.checked_add(1).ok_or_else(|| {
                anyhow::anyhow!("cannot derive recovery depth: baseline depth is already u32::MAX")
            })?,
        };
        if depth <= eff_depth {
            bail!(
                "--recovery-depth ({depth}) must be greater than effective baseline depth \
                 ({eff_depth})"
            );
        }
        Some(depth)
    } else {
        None
    };
    let recovery_beam_width = recovery_beam_width_arg
        .as_deref()
        .map(|raw| {
            raw.parse::<usize>().map_err(|_| {
                anyhow::anyhow!("--recovery-beam-width must be a non-negative integer, got {raw:?}")
            })
        })
        .transpose()?;
    if let Some(width) = recovery_beam_width
        && search_mode == SearchMode::Recovery
        && (width == 0 || width <= beam_width)
    {
        bail!(
            "--recovery-beam-width ({width}) must be greater than baseline --beam-width ({beam_width})"
        );
    }
    let recovery_timeout = recovery_timeout_secs_arg
        .as_deref()
        .map(|raw| {
            let seconds = raw.parse::<u64>().map_err(|_| {
                anyhow::anyhow!("--recovery-timeout-secs must be a positive integer, got {raw:?}")
            })?;
            if seconds == 0 {
                return Err(anyhow::anyhow!(
                    "--recovery-timeout-secs must be a positive integer (got 0)"
                ));
            }
            Ok(std::time::Duration::from_secs(seconds))
        })
        .transpose()?;
    let recovery_stage_policy = match recovery_stage_policy_arg.as_deref().unwrap_or("full") {
        "full" => renkin::recovery_mode::RecoveryStagePolicy::Full,
        "native" => renkin::recovery_mode::RecoveryStagePolicy::Native,
        other => bail!("invalid --recovery-stage-policy '{other}' (expected full|native)"),
    };
    let search_profile_metadata =
        requested_search_profile
            .as_deref()
            .map(|name| SearchProfileMetadata {
                schema_version: 1,
                name: name.to_owned(),
                effective_search_mode: match search_mode {
                    SearchMode::Standard => "standard",
                    SearchMode::Coverage => "coverage",
                    SearchMode::Recovery => "recovery",
                },
                baseline_depth: eff_depth,
                baseline_beam_width: beam_width,
                recovery_depth,
                recovery_beam_width,
                recovery_timeout_secs: recovery_timeout.map(|duration| duration.as_secs()),
                beam_diversity_slots,
                recovery_stage_policy: (search_mode == SearchMode::Recovery).then_some(
                    match recovery_stage_policy {
                        renkin::recovery_mode::RecoveryStagePolicy::Full => "full",
                        renkin::recovery_mode::RecoveryStagePolicy::Native => "native",
                    },
                ),
            });
    let avoid_mask = chem_env::elem_symbols_to_mask(&avoid_elements)
        | chem_env::elem_symbols_to_mask(
            &constraints
                .avoid_elements
                .as_deref()
                .unwrap_or(&[])
                .join(","),
        );
    let require_mask = chem_env::elem_symbols_to_mask(&require_elements)
        | chem_env::elem_symbols_to_mask(
            &constraints
                .require_elements
                .as_deref()
                .unwrap_or(&[])
                .join(","),
        );
    chem_env::validate_element_symbols("avoid_elements", &avoid_elements)?;
    chem_env::validate_element_symbols(
        "constraints.avoid_elements",
        &constraints
            .avoid_elements
            .as_deref()
            .unwrap_or(&[])
            .join(","),
    )?;
    chem_env::validate_element_symbols("require_elements", &require_elements)?;
    chem_env::validate_element_symbols(
        "constraints.require_elements",
        &constraints
            .require_elements
            .as_deref()
            .unwrap_or(&[])
            .join(","),
    )?;
    if let Some(ref obj) = constraints.objectives {
        objectives_spec = obj.clone();
    }

    let config = SearchConfig {
        max_depth: eff_depth,
        max_routes,
        beam_width,
        forbidden_elements: avoid_mask,
        required_element_present: require_mask,
        verbose,
        bond_index,
        bb_price_map,
        template_metadata: template_metadata.map(|tm| tm.templates),
        value_estimator,
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
        nn_scorer: nn_scorer_for_search,
        ring_context: ring_context_config,
        candidate_trace_cap: candidate_trace_limit,
        reranker,
        reaction_prior,
        retro_generator,
        retro_generator_slots,
        spectator_bond_policy,
        element_accounting_policy,
        beam_diversity_policy,
        beam_diversity_slots,
        exclude_target_from_stock,
        max_expansions,
        banned_molecules: banned_molecules.clone().map(std::sync::Arc::new),
        max_branching,
        max_tree_size,
        priority_templates: priority_templates.clone().map(std::sync::Arc::new),
        // Issue #296: the route policy goes into the search, so a rejected
        // complete route is replaced by continued search instead of
        // shrinking the result set. `apply_constraints` below stays as a
        // backstop (it removes nothing for standard-mode runs) and still
        // applies the ordering-only `prefer_reaction_families` clause.
        route_constraints: constraints.to_route_constraints(),
        ..Default::default()
    };
    // Built after all input loading so the budget covers the search itself,
    // matching AiZynthFinder's `time_limit` (search wall time only).
    let standard_control = match time_limit {
        Some(limit) => search::SearchControl::with_timeout(limit),
        None => search::SearchControl::unlimited(),
    };
    let mut standard_termination: Option<search::SearchTermination> = None;

    struct CoverageModeMeta {
        selected_stage: &'static str,
        stage2_invoked: bool,
        stage1_timeout: bool,
        stage2_timeout: bool,
        stage1_elapsed_ms: f64,
        stage2_elapsed_ms: Option<f64>,
        total_elapsed_ms: f64,
        reranker_failures_summed: u64,
    }

    type SearchDispatchResult = (
        Vec<search::Route>,
        search::SearchStats,
        Option<CoverageModeMeta>,
        Option<ElementAccountingRetryMeta>,
        Option<BeamDiversityRetryMeta>,
        Option<renkin::recovery_mode::RecoveryAudit>,
    );

    let search_started = std::time::Instant::now();
    let (
        mut routes,
        stats,
        coverage_meta,
        element_accounting_retry_meta,
        beam_diversity_retry_meta,
        recovery_meta,
    ): SearchDispatchResult = match search_mode {
        SearchMode::Standard => {
            if config.retro_generator.is_some()
                && !element_accounting_retry
                && !beam_diversity_retry
            {
                let result = search::find_routes_with_retro_generator_retry(
                    &target_smiles,
                    &env,
                    &rules,
                    &config,
                    &standard_control,
                )?;
                standard_termination = Some(result.selected.termination);
                let selected = result.selected;
                (selected.routes, selected.stats, None, None, None, None)
            } else if element_accounting_retry {
                let result = search::find_routes_with_element_accounting_retry(
                    &target_smiles,
                    &env,
                    &rules,
                    &config,
                    &standard_control,
                )?;
                standard_termination = Some(result.selected.termination);
                let invoked = result.initial.is_some();
                let source = result.initial.as_ref().unwrap_or(&result.selected);
                let meta = ElementAccountingRetryMeta {
                    invoked,
                    recovered_route: invoked && !result.selected.routes.is_empty(),
                    initial_nodes_expanded: source.stats.nodes_expanded,
                    initial_routes_rejected: source.stats.route_integrity.routes_rejected,
                    initial_unaccounted_target_element: source
                        .stats
                        .route_integrity
                        .unaccounted_target_element,
                };
                let selected = result.selected;
                (
                    selected.routes,
                    selected.stats,
                    None,
                    Some(meta),
                    None,
                    None,
                )
            } else if beam_diversity_retry {
                let result = search::find_routes_with_beam_diversity_retry(
                    &target_smiles,
                    &env,
                    &rules,
                    &config,
                    &standard_control,
                )?;
                standard_termination = Some(result.selected.termination);
                let invoked = result.initial.is_some();
                let source = result.initial.as_ref().unwrap_or(&result.selected);
                let meta = BeamDiversityRetryMeta {
                    invoked,
                    recovered_route: invoked && !result.selected.routes.is_empty(),
                    initial_nodes_expanded: source.stats.nodes_expanded,
                    initial_beam_limit_hit: source.stats.beam_limit_hit,
                };
                let selected = result.selected;
                (
                    selected.routes,
                    selected.stats,
                    None,
                    None,
                    Some(meta),
                    None,
                )
            } else {
                let result = search::find_routes_with_control(
                    &target_smiles,
                    &env,
                    &rules,
                    &config,
                    &standard_control,
                )?;
                standard_termination = Some(result.termination);
                (result.routes, result.stats, None, None, None, None)
            }
        }
        SearchMode::Coverage => {
            // Unsupported-combination and --coverage-templates-presence
            // validation already happened above, before this process did
            // any env/rules/scorer/ring-context loading -- only the
            // asset load itself (fail-loud on a bad path) remains here.
            let coverage_path = coverage_templates_path
                .as_deref()
                .expect("already validated above: SearchMode::Coverage implies Some");
            let coverage_rules = renkin::coverage_mode::load_coverage_rules(coverage_path)?;
            let result = renkin::coverage_mode::run_coverage_mode_with_stage2_beam(
                &target_smiles,
                &env,
                &rules,
                &config,
                &coverage_rules,
                coverage_timeout,
                coverage_beam_width,
            )?;
            let meta = CoverageModeMeta {
                selected_stage: match result.selected_stage {
                    renkin::coverage_mode::SelectedStage::Stage1 => "stage1",
                    renkin::coverage_mode::SelectedStage::Stage2 => "stage2",
                },
                stage2_invoked: result.stage2_invoked,
                stage1_timeout: result.stage1_timeout,
                stage2_timeout: result.stage2_timeout,
                stage1_elapsed_ms: result.stage1_elapsed_ms,
                stage2_elapsed_ms: result.stage2_elapsed_ms,
                total_elapsed_ms: result.total_elapsed_ms,
                reranker_failures_summed: result.reranker_failures,
            };
            (result.routes, result.stats, Some(meta), None, None, None)
        }
        SearchMode::Recovery => {
            let mut coverage_rule_tiers = Vec::with_capacity(
                recovery_coverage_tier_paths.len() + usize::from(coverage_templates_path.is_some()),
            );
            for path in &recovery_coverage_tier_paths {
                coverage_rule_tiers.push(renkin::coverage_mode::load_coverage_rules(path)?);
            }
            if let Some(path) = coverage_templates_path.as_deref() {
                coverage_rule_tiers.push(renkin::coverage_mode::load_coverage_rules(path)?);
            }
            let result = renkin::recovery_mode::run_recovery_mode(
                &target_smiles,
                &env,
                &rules,
                &config,
                &renkin::recovery_mode::RecoveryOptions {
                    stage_policy: recovery_stage_policy,
                    recovery_depth: recovery_depth
                        .expect("validated above: recovery mode has a recovery depth"),
                    beam_diversity_slots,
                    recovery_beam_width,
                    recovery_timeout,
                    coverage_rule_tiers,
                    coverage_timeout,
                    coverage_beam_width,
                },
            )?;
            let audit = result.audit;
            let selected = result.selected;
            (
                selected.routes,
                selected.stats,
                None,
                None,
                None,
                Some(audit),
            )
        }
    };
    let search_elapsed_ms = search_started.elapsed().as_secs_f64() * 1000.0;
    apply_constraints(&mut routes, &constraints);
    if standard_termination == Some(search::SearchTermination::DeadlineExceeded) {
        eprintln!(
            "warning: --time-limit-secs budget exhausted; returning the {} route(s) found \
             before the deadline",
            routes.len()
        );
    }
    if stats.tree_size_limit_reached {
        eprintln!(
            "warning: --max-tree-size limit reached; returning the {} route(s) found before \
             the limit",
            routes.len()
        );
    }
    if stats.expansion_limit_reached {
        eprintln!(
            "warning: --max-expansions budget exhausted; returning the {} route(s) found \
             before the limit",
            routes.len()
        );
    }
    let report_termination =
        time_limit.is_some() || max_expansions.is_some() || max_tree_size.is_some();
    let termination_label: Option<&'static str> =
        standard_termination.map(|termination| match termination {
            _ if stats.expansion_limit_reached => "expansion_limit_reached",
            _ if stats.tree_size_limit_reached => "tree_size_limit_reached",
            search::SearchTermination::Completed => "completed",
            search::SearchTermination::DeadlineExceeded => "deadline_exceeded",
        });
    let first_route_receipt = first_route_stats.then(|| FirstRouteReceipt::from_stats(&stats));
    let search_stats_receipt: Option<serde_json::Value> = if search_stats {
        // SynPlanner Tree.report()/TreeStats parity: the full deterministic
        // SearchStats (minus the bulky crowd-out block, which stays behind
        // --search-diagnostics) plus tree size and wall time.
        let mut value = serde_json::to_value(&stats)?;
        if let Some(object) = value.as_object_mut() {
            object.remove("crowd_out");
            object.insert("nodes_generated".into(), stats.nodes_generated.into());
            object.insert("search_elapsed_ms".into(), search_elapsed_ms.into());
            object.insert("routes_returned".into(), routes.len().into());
            object.insert("strategy".into(), config.strategy_name().into());
            if let Some(label) = termination_label {
                object.insert("termination".into(), label.into());
            }
        }
        Some(value)
    } else {
        None
    };
    let small_terminal_receipt = small_molecule_terminal
        .map(|max_heavy_atoms| SmallMoleculeTerminalReceipt::build(&env, max_heavy_atoms, &routes));
    let tree_size_receipt = max_tree_size.map(|limit| TreeSizeReceipt {
        limit,
        reached: stats.tree_size_limit_reached,
        nodes_generated: stats.nodes_generated,
    });
    let priority_receipt = priority_templates.as_ref().map(|names| {
        let mut unknown: Vec<String> = names
            .iter()
            .filter(|name| {
                !rules
                    .iter()
                    .any(|r| r.template_id == **name || r.name == **name)
            })
            .cloned()
            .collect();
        unknown.sort();
        PriorityReceipt {
            count: names.len(),
            unknown,
            candidates_promoted: stats.priority_candidates_promoted,
        }
    });
    if let Some(ref receipt) = priority_receipt
        && !receipt.unknown.is_empty()
    {
        eprintln!(
            "warning: {} priority name(s) match no loaded rule or template: {}",
            receipt.unknown.len(),
            receipt.unknown.join(", ")
        );
    }
    let branching_receipt = max_branching.map(|limit| BranchingReceipt {
        limit,
        candidates_pruned: stats.branching_pruned_candidates,
    });
    let banned_receipt = banned_molecules.as_ref().map(|set| BannedMoleculesReceipt {
        count: set.len(),
        candidates_removed: stats.banned_precursor_candidates,
    });

    match format.as_str() {
        "tree" => {
            println!("Target: {target_smiles}");
            println!("Routes found: {}\n", routes.len());
            for (i, route) in routes.iter().enumerate() {
                print!(
                    "{}",
                    display::format_route_tree(route, &target_smiles, i + 1)
                );
                println!();
            }
        }
        "mermaid" => {
            for (i, route) in routes.iter().enumerate() {
                println!(
                    "{}",
                    display::format_route_mermaid(route, &target_smiles, i + 1)
                );
            }
        }
        "explain" => {
            for (i, route) in routes.iter().enumerate() {
                print!("{}", display::explain_route(route, &target_smiles, i + 1));
            }
        }
        "compare" | "table" => {
            println!("{}", display::format_route_table(&routes));
        }
        "html" => {
            #[cfg(feature = "depict")]
            {
                print!(
                    "{}",
                    renkin::report::routes_html_report(&target_smiles, &routes, Some(&env))
                );
            }
            #[cfg(not(feature = "depict"))]
            bail!("--format html requires a build with the `depict` feature (on by default)");
        }
        "synplanner" => {
            // SynPlanner `write_routes_json` shape: {"<route_id>": RouteNode}.
            let export =
                renkin::bridge::synplanner::routes_to_synplanner_export(&routes, &target_smiles);
            println!("{}", serde_json::to_string_pretty(&export)?);
        }
        "aizynth" | "aizynthfinder" => {
            // Same top-level shape as `aizynthcli --output trees.json`: a
            // JSON array of ReactionTree dicts (empty when nothing solved).
            let trees: Vec<serde_json::Value> = routes
                .iter()
                .map(|route| {
                    renkin::bridge::aizynthfinder::route_to_aizynthfinder_tree(
                        route,
                        &target_smiles,
                    )
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&trees)?);
        }
        "compare-json" => {
            #[derive(serde::Serialize)]
            struct RouteCompare {
                route_num: usize,
                steps: usize,
                depth: u32,
                confidence: f64,
                success_probability: f64,
                route_cost: f64,
                convergency: f64,
                families: Vec<String>,
            }
            let rows: Vec<RouteCompare> = routes
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut families: Vec<String> = Vec::new();
                    for step in &r.steps {
                        if let Some(f) = step.reaction_family.as_deref()
                            && !families.iter().any(|x| x == f)
                        {
                            families.push(f.to_string());
                        }
                    }
                    RouteCompare {
                        route_num: i + 1,
                        steps: r.steps.len(),
                        depth: r.depth,
                        confidence: r.confidence,
                        success_probability: r.success_probability,
                        route_cost: r.route_cost,
                        convergency: r.convergency,
                        families,
                    }
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&rows)?);
        }
        "pareto" => {
            let objs = parse_objectives(&objectives_spec);
            let front = pareto_front_indices(&routes, &objs);
            let obj_labels: Vec<String> = objs
                .iter()
                .map(|(f, d)| format!("{}:{}", f.as_str(), d.as_str()))
                .collect();
            #[derive(serde::Serialize)]
            struct ParetoRoute {
                route_num: usize,
                route_cost: f64,
                success_probability: f64,
                steps: usize,
                depth: u32,
                confidence: f64,
                convergency: f64,
                #[serde(skip_serializing_if = "Option::is_none")]
                tradeoff: Option<String>,
            }
            let front_routes: Vec<ParetoRoute> = front
                .iter()
                .map(|&idx| ParetoRoute {
                    route_num: idx + 1,
                    route_cost: routes[idx].route_cost,
                    success_probability: routes[idx].success_probability,
                    steps: routes[idx].steps.len(),
                    depth: routes[idx].depth,
                    confidence: routes[idx].confidence,
                    convergency: routes[idx].convergency,
                    tradeoff: tradeoff_label(idx, &front, &routes, &objs),
                })
                .collect();
            let out = serde_json::json!({
                "target": target_smiles,
                "routes_searched": routes.len(),
                "objectives": obj_labels,
                "pareto_front_size": front.len(),
                "pareto_front": front_routes,
                "dominated_count": routes.len() - front.len(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        _ => {
            let reranker_failures_for_output = coverage_meta
                .as_ref()
                .map(|m| m.reranker_failures_summed)
                .unwrap_or(stats.reranker_failures);
            if routes.is_empty() {
                let (causes, suggestions) = search::diagnose(&stats, max_depth);
                let mut out = serde_json::json!({
                    "target": target_smiles,
                    "routes_found": 0,
                    "routes": [],
                    "diagnostics": {
                        "nodes_expanded":    stats.nodes_expanded,
                        "max_depth_reached": stats.max_depth_reached,
                        "beam_limit_hit":    stats.beam_limit_hit,
                        "matched_templates": stats.matched_templates,
                        "stock_hits":        stats.stock_hits,
                        "likely_causes":     causes,
                        "suggestions":       suggestions,
                    }
                });
                if search_diagnostics {
                    out["search_diagnostics"] = serde_json::to_value(&stats.crowd_out)?;
                }
                if config.reranker.is_some() {
                    out["reranker_failures"] = serde_json::to_value(reranker_failures_for_output)?;
                }
                if let Some(ref m) = coverage_meta {
                    out["search_mode"] = serde_json::Value::from("coverage");
                    out["selected_stage"] = serde_json::Value::from(m.selected_stage);
                    out["stage2_invoked"] = serde_json::Value::from(m.stage2_invoked);
                    out["stage1_timeout"] = serde_json::Value::from(m.stage1_timeout);
                    out["stage2_timeout"] = serde_json::Value::from(m.stage2_timeout);
                    out["stage1_elapsed_ms"] = serde_json::Value::from(m.stage1_elapsed_ms);
                    out["stage2_elapsed_ms"] = serde_json::to_value(m.stage2_elapsed_ms)?;
                    out["total_elapsed_ms"] = serde_json::Value::from(m.total_elapsed_ms);
                }
                if let Some(ref meta) = element_accounting_retry_meta {
                    out["element_accounting_retry"] = serde_json::to_value(meta)?;
                }
                if let Some(ref meta) = beam_diversity_retry_meta {
                    out["beam_diversity_retry"] = serde_json::to_value(meta)?;
                }
                if let Some(ref meta) = recovery_meta {
                    out["search_mode"] = serde_json::Value::from("recovery");
                    out["recovery"] = serde_json::to_value(meta)?;
                }
                if let Some(ref profile) = search_profile_metadata {
                    out["search_profile"] = serde_json::to_value(profile)?;
                }
                if let Some(limit) = time_limit {
                    out["time_limit_secs"] = serde_json::Value::from(limit.as_secs());
                }
                if report_termination {
                    out["termination"] = serde_json::to_value(termination_label)?;
                }
                if let Some(n) = max_expansions {
                    out["max_expansions"] = serde_json::Value::from(n);
                }
                if let Some(ref receipt) = first_route_receipt {
                    out["first_route"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = banned_receipt {
                    out["banned_molecules"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = stock_price_filter {
                    out["stock_price_filter"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = branching_receipt {
                    out["max_branching"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = tree_size_receipt {
                    out["max_tree_size"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref value) = search_stats_receipt {
                    out["search_stats"] = value.clone();
                }
                if let Some(ref receipt) = priority_receipt {
                    out["priority_templates"] = serde_json::to_value(receipt)?;
                }
                if let Some(ref receipt) = small_terminal_receipt {
                    out["small_molecule_terminal"] = serde_json::to_value(receipt)?;
                }
                if route_diversity {
                    out["route_set_diversity"] = serde_json::to_value(
                        renkin::diversity::route_packing_number(&routes, diversity_radius),
                    )?;
                }
                if exclude_target_from_stock {
                    out["exclude_target_from_stock"] = serde_json::Value::from(true);
                }
                if cluster {
                    out["route_clusters"] =
                        serde_json::to_value(renkin::route_distance::cluster_routes(
                            &routes,
                            &target_smiles,
                            n_clusters,
                            max_clusters,
                        ))?;
                }
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                let joint_success_probability = 1.0
                    - routes
                        .iter()
                        .map(|r| 1.0 - r.success_probability)
                        .product::<f64>();
                let route_set_diversity = route_diversity
                    .then(|| renkin::diversity::route_packing_number(&routes, diversity_radius));
                let route_clusters = cluster.then(|| {
                    renkin::route_distance::cluster_routes(
                        &routes,
                        &target_smiles,
                        n_clusters,
                        max_clusters,
                    )
                });
                let output = Output {
                    target: target_smiles,
                    routes_found: routes.len(),
                    joint_success_probability,
                    search_diagnostics: search_diagnostics.then_some(stats.crowd_out),
                    reranker_failures: config
                        .reranker
                        .is_some()
                        .then_some(reranker_failures_for_output),
                    search_mode: coverage_meta
                        .as_ref()
                        .map(|_| "coverage")
                        .or_else(|| recovery_meta.as_ref().map(|_| "recovery")),
                    selected_stage: coverage_meta.as_ref().map(|m| m.selected_stage),
                    stage2_invoked: coverage_meta.as_ref().map(|m| m.stage2_invoked),
                    stage1_timeout: coverage_meta.as_ref().map(|m| m.stage1_timeout),
                    stage2_timeout: coverage_meta.as_ref().map(|m| m.stage2_timeout),
                    stage1_elapsed_ms: coverage_meta.as_ref().map(|m| m.stage1_elapsed_ms),
                    stage2_elapsed_ms: coverage_meta.as_ref().and_then(|m| m.stage2_elapsed_ms),
                    total_elapsed_ms: coverage_meta.as_ref().map(|m| m.total_elapsed_ms),
                    element_accounting_retry: element_accounting_retry_meta,
                    beam_diversity_retry: beam_diversity_retry_meta,
                    recovery: recovery_meta,
                    search_profile: search_profile_metadata,
                    time_limit_secs: time_limit.map(|d| d.as_secs()),
                    termination: termination_label.filter(|_| report_termination),
                    exclude_target_from_stock: exclude_target_from_stock.then_some(true),
                    route_clusters,
                    max_expansions,
                    first_route: first_route_receipt,
                    banned_molecules: banned_receipt,
                    stock_price_filter,
                    search_stats: search_stats_receipt,
                    max_tree_size: tree_size_receipt,
                    priority_templates: priority_receipt,
                    small_molecule_terminal: small_terminal_receipt,
                    max_branching: branching_receipt,
                    route_set_diversity,
                    routes,
                };
                println!("{}", serde_json::to_string_pretty(&output)?);
            }
        }
    }
    Ok(())
}

const BATCH_USAGE: &str = "Usage: renkin batch --input <targets.smi> --output-dir <dir> \
[--jobs <N>] [--html] [--overwrite] [-- <search options>...]\n\
\n\
Plan every target in a SMILES file (one per line, optional name after whitespace,\n\
'#' comments) with the normal `renkin` search, writing per-target results and a\n\
summary (SynPlanner `synplan planning` parity):\n\
  <dir>/routes/<NNNN>_<name>.json   full JSON result (always with --search-stats)\n\
  <dir>/routes/<NNNN>_<name>.html   depicted route report (with --html)\n\
  <dir>/summary.csv                 one row per target, input order\n\
  <dir>/manifest.json               version, input, search options, counts\n\
Everything after `--` is passed to each search unchanged (e.g. --depth 5\n\
--beam-width 100 --time-limit-secs 60 --building-blocks stock.smi). --target and\n\
--format are set by batch and may not be passed. --jobs defaults to 1 so a batch\n\
does not saturate the machine; each search still uses its own internal parallelism.";

/// One batch target.
struct BatchTarget {
    index: usize,
    smiles: String,
    name: String,
}

/// One summary row, in input order.
struct BatchRow {
    index: usize,
    name: String,
    smiles: String,
    status: String,
    error: String,
    routes_found: Option<u64>,
    best_depth: Option<u64>,
    best_score: Option<f64>,
    best_route_cost: Option<f64>,
    nodes_expanded: Option<u64>,
    first_route_nodes_expanded: Option<u64>,
    search_elapsed_ms: Option<f64>,
    termination: String,
    json_path: String,
    html_path: String,
}

fn batch_file_stem(target: &BatchTarget) -> String {
    let safe: String = target
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if safe.is_empty() {
        format!("{:04}", target.index)
    } else {
        format!("{:04}_{safe}", target.index)
    }
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn run_batch_target(
    exe: &std::path::Path,
    target: &BatchTarget,
    passthrough: &[String],
    routes_dir: &std::path::Path,
    html: bool,
) -> BatchRow {
    let stem = batch_file_stem(target);
    let mut row = BatchRow {
        index: target.index,
        name: target.name.clone(),
        smiles: target.smiles.clone(),
        status: "error".into(),
        error: String::new(),
        routes_found: None,
        best_depth: None,
        best_score: None,
        best_route_cost: None,
        nodes_expanded: None,
        first_route_nodes_expanded: None,
        search_elapsed_ms: None,
        termination: String::new(),
        json_path: String::new(),
        html_path: String::new(),
    };
    let output = std::process::Command::new(exe)
        .arg("--target")
        .arg(&target.smiles)
        .args(["--format", "json", "--search-stats"])
        .args(passthrough)
        .env("RUST_BACKTRACE", "0")
        .output();
    let output = match output {
        Ok(output) => output,
        Err(e) => {
            row.error = format!("failed to start search: {e}");
            return row;
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let line = stderr
            .lines()
            .rev()
            .find(|line| line.starts_with("Error:"))
            .or_else(|| stderr.lines().rev().find(|line| !line.trim().is_empty()))
            .unwrap_or("");
        row.error = line.trim_start_matches("Error:").trim().to_owned();
        if row.error.is_empty() {
            row.error = format!("search exited with {}", output.status);
        }
        return row;
    }
    let json_path = routes_dir.join(format!("{stem}.json"));
    if let Err(e) = std::fs::write(&json_path, &output.stdout) {
        row.error = format!("could not write {}: {e}", json_path.display());
        return row;
    }
    row.json_path = format!("routes/{stem}.json");
    let value: serde_json::Value = match serde_json::from_slice(&output.stdout) {
        Ok(value) => value,
        Err(e) => {
            row.error = format!("search output was not JSON: {e}");
            return row;
        }
    };
    row.status = "ok".into();
    row.routes_found = value["routes_found"].as_u64();
    let best = &value["routes"][0];
    row.best_depth = best["depth"].as_u64();
    row.best_score = best["score"].as_f64();
    row.best_route_cost = best["route_cost"].as_f64();
    let stats = &value["search_stats"];
    row.nodes_expanded = stats["nodes_expanded"].as_u64();
    row.first_route_nodes_expanded = stats["first_route_nodes_expanded"].as_u64();
    row.search_elapsed_ms = stats["search_elapsed_ms"].as_f64();
    row.termination = stats["termination"]
        .as_str()
        .unwrap_or("completed")
        .to_owned();
    if html {
        #[cfg(feature = "depict")]
        {
            let text = String::from_utf8_lossy(&output.stdout);
            match renkin::report::routes_html_from_result_json(&text, None) {
                Ok(page) => {
                    let html_path = routes_dir.join(format!("{stem}.html"));
                    match std::fs::write(&html_path, page) {
                        Ok(()) => row.html_path = format!("routes/{stem}.html"),
                        Err(e) => {
                            row.status = "error".into();
                            row.error = format!("could not write HTML: {e}");
                        }
                    }
                }
                Err(e) => {
                    row.status = "error".into();
                    row.error = format!("could not render HTML: {e:#}");
                }
            }
        }
    }
    row
}

/// `renkin batch`: plan many targets with per-target outputs and a summary.
fn run_batch(args: &[String]) -> Result<()> {
    let (own, passthrough): (&[String], &[String]) = match args.iter().position(|a| a == "--") {
        Some(split) => (&args[..split], &args[split + 1..]),
        None => (args, &[]),
    };
    let mut input: Option<String> = None;
    let mut output_dir: Option<String> = None;
    let mut jobs: usize = 1;
    let mut html = false;
    let mut overwrite = false;
    let mut i = 0;
    while i < own.len() {
        match own[i].as_str() {
            "--help" | "-h" => {
                println!("{BATCH_USAGE}");
                return Ok(());
            }
            "--input" | "-i" => {
                input = Some(required_flag_value(own, &mut i, "--input")?.to_owned())
            }
            "--output-dir" | "-o" => {
                output_dir = Some(required_flag_value(own, &mut i, "--output-dir")?.to_owned())
            }
            "--jobs" | "-j" => {
                let raw = required_flag_value(own, &mut i, "--jobs")?;
                jobs = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--jobs must be a positive integer, got {raw:?}")
                })?;
                if jobs == 0 {
                    bail!("--jobs must be a positive integer (got 0)");
                }
            }
            "--html" => html = true,
            "--overwrite" => overwrite = true,
            other => bail!(
                "renkin batch: unknown option {other:?} (search options go after `--`)\n\n{BATCH_USAGE}"
            ),
        }
        i += 1;
    }
    let Some(input) = input else {
        bail!("renkin batch: --input is required\n\n{BATCH_USAGE}");
    };
    let Some(output_dir) = output_dir else {
        bail!("renkin batch: --output-dir is required\n\n{BATCH_USAGE}");
    };
    for forbidden in ["--target", "-t", "--format", "-f"] {
        if passthrough.iter().any(|a| a == forbidden) {
            bail!("renkin batch: {forbidden} is set by batch and cannot be passed after `--`");
        }
    }
    if html && !cfg!(feature = "depict") {
        bail!("renkin batch: --html requires a build with the `depict` feature (on by default)");
    }

    let content = read_bounded_text_file(&input, "--input")?;
    let targets: Vec<BatchTarget> = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .enumerate()
        .map(|(index, line)| {
            let mut parts = line.split_whitespace();
            let smiles = parts.next().unwrap_or_default().to_owned();
            let name = parts.collect::<Vec<_>>().join(" ");
            BatchTarget {
                index: index + 1,
                smiles,
                name,
            }
        })
        .collect();
    if targets.is_empty() {
        bail!("renkin batch: --input {input} contains no targets");
    }

    let out = std::path::Path::new(&output_dir);
    let summary_path = out.join("summary.csv");
    let manifest_path = out.join("manifest.json");
    let routes_dir = out.join("routes");
    let has_route_artifacts = routes_dir
        .read_dir()
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    if !overwrite && (summary_path.exists() || manifest_path.exists() || has_route_artifacts) {
        bail!(
            "renkin batch: {} already contains batch results (use --overwrite to replace results)",
            out.display()
        );
    }
    std::fs::create_dir_all(&routes_dir)
        .with_context(|| format!("could not create {}", routes_dir.display()))?;
    let exe = std::env::current_exe().context("could not locate the renkin executable")?;

    let started = std::time::Instant::now();
    let rows: Vec<BatchRow> = {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results = std::sync::Mutex::new(Vec::with_capacity(targets.len()));
        std::thread::scope(|scope| {
            for _ in 0..jobs.min(targets.len()) {
                scope.spawn(|| {
                    loop {
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(target) = targets.get(k) else {
                            break;
                        };
                        let row = run_batch_target(&exe, target, passthrough, &routes_dir, html);
                        eprintln!(
                            "  [{}/{}] {} -> {} ({} route(s))",
                            target.index,
                            targets.len(),
                            target.smiles,
                            row.status,
                            row.routes_found.unwrap_or(0)
                        );
                        results.lock().expect("batch results lock").push(row);
                    }
                });
            }
        });
        let mut rows = results.into_inner().expect("batch results lock");
        rows.sort_by_key(|row| row.index);
        rows
    };

    let mut csv = String::from(
        "index,name,smiles,status,routes_found,solved,best_depth,best_score,best_route_cost,\
         nodes_expanded,first_route_nodes_expanded,search_elapsed_ms,termination,json,html,error\n",
    );
    let opt_u = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_default();
    let opt_f = |v: Option<f64>| v.map(|n| format!("{n:.6}")).unwrap_or_default();
    for row in &rows {
        let solved = row
            .routes_found
            .map(|n| (n > 0).to_string())
            .unwrap_or_default();
        let fields = [
            row.index.to_string(),
            csv_field(&row.name),
            csv_field(&row.smiles),
            row.status.clone(),
            opt_u(row.routes_found),
            solved,
            opt_u(row.best_depth),
            opt_f(row.best_score),
            opt_f(row.best_route_cost),
            opt_u(row.nodes_expanded),
            opt_u(row.first_route_nodes_expanded),
            opt_f(row.search_elapsed_ms),
            row.termination.clone(),
            row.json_path.clone(),
            row.html_path.clone(),
            csv_field(&row.error),
        ];
        csv.push_str(&fields.join(","));
        csv.push('\n');
    }
    std::fs::write(&summary_path, csv)
        .with_context(|| format!("could not write {}", summary_path.display()))?;

    let solved = rows
        .iter()
        .filter(|row| row.routes_found.is_some_and(|n| n > 0))
        .count();
    let errors = rows.iter().filter(|row| row.status != "ok").count();
    let manifest = serde_json::json!({
        "schema_version": 1,
        "renkin_version": env!("CARGO_PKG_VERSION"),
        "input": input,
        "targets": rows.len(),
        "solved": solved,
        "errors": errors,
        "jobs": jobs,
        "html": html,
        "search_options": passthrough,
        "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
    });
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
    eprintln!(
        "renkin batch: {solved}/{} solved, {errors} error(s); summary at {}",
        rows.len(),
        summary_path.display()
    );
    println!("{}", serde_json::to_string_pretty(&manifest)?);
    Ok(())
}

const EXPAND_USAGE: &str = "Usage: renkin expand --target <SMILES> [--templates <path>] \
[--top-templates <K>] [--building-blocks <path> | --stock <csv>] [--max-candidates <N>] \
[--bond-index] [--output json|human]\n\
\n\
Single-step retrosynthetic expansion (AiZynthFinder AiZynthExpander parity):\n\
list every one-step disconnection of the target under the loaded rules,\n\
merged by canonical precursor set, with exact stock membership per precursor.\n\
Ordering: ascending heuristic step cost, then more in-stock precursors.\n\
The cost is not a policy probability, feasibility, or yield claim.";

/// `renkin expand`: one-step disconnections without a multi-step search.
fn run_expand(args: &[String]) -> Result<()> {
    let mut target: Option<String> = None;
    let mut templates_path: Option<String> = None;
    let mut top_templates: Option<usize> = None;
    let mut bb_path: Option<String> = None;
    let mut stock_path: Option<String> = None;
    let mut max_candidates: usize = 0;
    let mut bond_index = false;
    let mut output = "json".to_owned();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                println!("{EXPAND_USAGE}");
                return Ok(());
            }
            "--target" | "-t" => {
                target = Some(required_flag_value(args, &mut i, "--target")?.to_owned());
            }
            "--templates" => {
                templates_path = Some(required_flag_value(args, &mut i, "--templates")?.to_owned());
            }
            "--top-templates" => {
                let raw = required_flag_value(args, &mut i, "--top-templates")?;
                top_templates = Some(raw.parse().map_err(|_| {
                    anyhow::anyhow!("--top-templates must be a non-negative integer, got {raw:?}")
                })?);
            }
            "--building-blocks" | "-b" => {
                bb_path = Some(required_flag_value(args, &mut i, "--building-blocks")?.to_owned());
            }
            "--stock" => {
                stock_path = Some(required_flag_value(args, &mut i, "--stock")?.to_owned());
            }
            "--max-candidates" | "-n" => {
                let raw = required_flag_value(args, &mut i, "--max-candidates")?;
                max_candidates = raw.parse().map_err(|_| {
                    anyhow::anyhow!("--max-candidates must be a non-negative integer, got {raw:?}")
                })?;
            }
            "--bond-index" => bond_index = true,
            "--output" | "--format" | "-f" => {
                output = required_flag_value(args, &mut i, "--output")?.to_owned();
            }
            other => bail!("renkin expand: unknown option {other:?}\n\n{EXPAND_USAGE}"),
        }
        i += 1;
    }
    let Some(target) = target else {
        bail!("renkin expand: --target is required\n\n{EXPAND_USAGE}");
    };
    if output != "json" && output != "human" {
        bail!("renkin expand: --output must be json or human (got {output:?})");
    }
    if target.len() > search::MAX_TARGET_SMILES_BYTES {
        bail!(
            "renkin expand: --target exceeds {} bytes",
            search::MAX_TARGET_SMILES_BYTES
        );
    }
    if bb_path.is_some() && stock_path.is_some() {
        bail!("renkin expand: --building-blocks and --stock are mutually exclusive");
    }
    let env = if let Some(ref path) = stock_path {
        let entries = load_stock_csv(path)?;
        let smiles: Vec<&str> = entries.iter().map(|e| e.smiles.as_str()).collect();
        chem_env::ChemEnv::in_memory(&smiles)
    } else {
        match bb_path {
            Some(ref path) => chem_env::ChemEnv::load(path)?,
            None => chem_env::ChemEnv::load("data/building_blocks.smi")
                .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS)),
        }
    };
    let mut rules = chem_env::default_rules();
    if let Some(ref path) = templates_path {
        chem_env::validate_template_file(path)?;
        let mut extra = chem_env::load_rules_from_file(path);
        if let Some(k) = top_templates {
            extra = chem_env::top_templates_by_weight(extra, k);
        }
        eprintln!("Loaded {} templates from {path}", extra.len());
        rules.extend(extra);
    } else if top_templates.is_some() {
        bail!("renkin expand: --top-templates requires --templates");
    }
    let result = renkin::expand::expand_one_step(
        &target,
        &env,
        &rules,
        &renkin::expand::ExpansionOptions {
            max_candidates,
            bond_index,
        },
    )?;
    if output == "json" {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    println!(
        "Target: {}{}",
        result.target,
        if result.target_in_stock {
            "  (in stock)"
        } else {
            ""
        }
    );
    println!(
        "One-step candidates: {} shown / {} total\n",
        result.candidates_returned, result.candidates_total
    );
    for candidate in &result.candidates {
        let precursors = candidate
            .precursors
            .iter()
            .map(|p| {
                if p.in_stock {
                    format!("{} ✓", p.smiles)
                } else {
                    p.smiles.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" + ");
        println!(
            "{:>3}. cost={:.2}  [{}]  {}",
            candidate.rank,
            candidate.step_cost,
            candidate.rule_names.join(","),
            precursors
        );
    }
    Ok(())
}

/// Print the root CLI's machine-readable capability and resource contract.
///
/// This intentionally describes the `renkin` executable rather than the
/// separate `renkin-forward`, `renkin-mcp`, Python, or WASM surfaces. It is
/// a static contract: callers still validate every supplied local path and
/// option at invocation time.
fn run_capabilities(args: &[String]) -> Result<()> {
    if args.len() == 1 && args[0] == "--help" {
        println!("Usage: renkin capabilities [--output json]");
        println!("Print the root CLI's machine-readable capability and resource contract.");
        return Ok(());
    }
    if !(args.is_empty() || args.len() == 2 && args[0] == "--output" && args[1] == "json") {
        bail!("renkin capabilities: only --output json is supported");
    }

    let payload = serde_json::json!({
        "schema_version": 1,
        "surface": "cli",
        "version": env!("CARGO_PKG_VERSION"),
        "network": "never",
        "filesystem": {
            "reads_caller_paths": true,
            "writes": "command_specific",
        },
        "search": {
            "stability": "stable",
            "max_target_smiles_bytes": search::MAX_TARGET_SMILES_BYTES,
            "max_depth": search::MAX_SEARCH_DEPTH,
            "max_routes": search::MAX_ROUTES,
            "max_beam_width": search::MAX_BEAM_WIDTH,
            "max_candidate_trace": search::MAX_CANDIDATE_TRACE,
            "search_modes": ["standard", "coverage", "recovery"],
            "search_strategies": ["a-star", "beam"],
            "cooperative_cancel": false,
            "coverage_stage2_timeout": true,
            "standard_time_limit": true,
            "exclude_target_from_stock": true,
            "max_expansions": true,
            "first_route_stats": true,
            "banned_molecules": true,
            "max_bb_price": true,
            "route_packing_number": "reaction_jaccard",
            "max_branching": true,
            "small_molecule_terminal": true,
            "max_tree_size": true,
            "priority_templates": true,
            "route_clustering": renkin::route_distance::ROUTE_DISTANCE_METHOD,
            "export_formats": ["aizynthfinder", "synplanner"],
            "html_report": cfg!(feature = "depict"),
            "search_stats": true,
            "batch": true,
        },
        "expand": {
            "stability": "experimental",
            "command": "expand",
            "schema_version": renkin::expand::EXPANSION_SCHEMA_VERSION,
            "ordering": "step_cost_then_in_stock_count",
        },
        "audit": {
            "stability": "stable",
            "max_compressed_input_bytes": MAX_AUDIT_INPUT_BYTES,
            "max_decompressed_input_bytes": MAX_AUDIT_INPUT_BYTES,
            "max_stock_text_bytes": bridge::audit_route::MAX_AUDIT_STOCK_TEXT_BYTES,
            "max_stock_line_bytes": bridge::audit_route::MAX_AUDIT_STOCK_LINE_BYTES,
            "max_json_depth": bridge::audit_route::MAX_AUDIT_JSON_DEPTH,
            "max_json_tokens": bridge::audit_route::MAX_AUDIT_JSON_TOKENS,
            "gzip_input": true,
            "accepted_formats": ["auto", "renkin", "interchange", "aizynthfinder", "syntheseus", "synplanner"],
            "policies": ["informational", "standard", "strict"],
            "cooperative_cancel": false,
        },
        "mcp": {
            "stability": "stable",
            "discovery": "tools/list",
            "arbitrary_external_route_import": false,
        },
    });
    println!("{}", serde_json::to_string_pretty(&payload)?);
    Ok(())
}

// ── Constraint DSL ────────────────────────────────────────────────────────

#[derive(serde::Deserialize, Default)]
struct ConstraintSpec {
    avoid_elements: Option<Vec<String>>,
    require_elements: Option<Vec<String>>,
    /// Reject routes containing any of these canonical building-block leaves.
    avoid_building_blocks: Option<Vec<String>>,
    /// Keep routes containing at least one of these canonical building-block leaves.
    require_building_blocks: Option<Vec<String>>,
    max_steps: Option<usize>,
    /// Keep routes whose computed route cost is at or below this limit.
    /// The unit follows `route_cost`: price-map units when `--bb-prices` is
    /// supplied, otherwise the existing SA-score-based estimate.
    max_route_cost: Option<f64>,
    max_depth: Option<u32>,
    min_confidence: Option<f64>,
    min_success_probability: Option<f64>,
    /// Require at least one step from one of these named reaction families.
    require_reaction_families: Option<Vec<String>>,
    /// Reject routes containing a step from one of these named reaction families.
    avoid_reaction_families: Option<Vec<String>>,
    prefer_reaction_families: Option<Vec<String>>,
    objectives: Option<String>,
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
    fn to_route_constraints(&self) -> renkin::constraints::RouteConstraints {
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

fn apply_constraints(routes: &mut Vec<search::Route>, c: &ConstraintSpec) {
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

fn run_template(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 1 {
        &args[1..]
    } else {
        &[] as &[String]
    };
    match cmd {
        "stats" => template_stats(rest),
        "validate" => template_validate(rest),
        "dedup" => template_dedup(rest),
        "explain" => template_explain(rest),
        "coverage" => template_coverage(rest),
        "ids" => template_ids(rest),
        _ => {
            println!("Usage: renkin template <cmd> [args]");
            println!("  stats    <file.smi>                   — count, frequency distribution");
            println!("  validate <file.smi>                   — check SMIRKS validity");
            println!("  dedup    <file.smi>                   — find duplicate SMIRKS");
            println!("  explain  <name> [--templates <path>]  — show one template by name");
            println!("  coverage <targets.smi> [--templates <path>] [--depth N]");
            println!(
                "  ids      <file.smi> [--format tsv|json]  — stable template_id per template"
            );
            Ok(())
        }
    }
}

/// Returns the value following the first occurrence of `--name` in `args`,
/// or `None` if the flag isn't present (or has no following value).
fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].as_str())
}

/// Whether bare boolean flag `name` (e.g. `--force`) appears anywhere in `args`.
fn flag_present(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Lexical same-path check via `std::path::absolute` (pure path
/// normalization, no filesystem access -- works even when one side
/// doesn't exist yet, unlike `std::fs::canonicalize`). Not symlink-aware;
/// just enough to catch the common "--input and --output point at
/// literally the same path" mistake before any file gets truncated.
fn same_path(a: &str, b: &str) -> bool {
    match (std::path::absolute(a), std::path::absolute(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Writes `content_a`/`content_b` to `path_a`/`path_b` with best-effort
/// all-or-nothing semantics: both are first written to a `.stock-import-tmp`
/// sibling file in the SAME directory as their real destination (so the
/// final rename is same-filesystem, hence atomic) and fsynced -- only once
/// both temp writes succeed does either destination get touched. If the
/// first rename succeeds but the second fails, and the first destination
/// did not exist before this call, it's removed again to restore the
/// pre-call state.
///
/// ponytail: if the first destination DID already exist (an allowed
/// `--force` overwrite) and the second rename then fails, the original
/// bytes were never backed up and can't be restored -- that narrow window
/// is a known, documented ceiling, not silently swallowed (the returned
/// error says exactly which artifact is now out of sync). Add a real
/// backup-and-restore only if a user actually hits this.
fn write_two_artifacts_atomically(
    path_a: &str,
    content_a: &[u8],
    path_b: &str,
    content_b: &[u8],
) -> Result<()> {
    fn write_and_sync(path: &str, content: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(path)?;
        f.write_all(content)?;
        f.sync_all()
    }

    let a_existed = std::path::Path::new(path_a).exists();

    let tmp_a = format!("{path_a}.stock-import-tmp");
    let tmp_b = format!("{path_b}.stock-import-tmp");

    write_and_sync(&tmp_a, content_a)
        .with_context(|| format!("failed to write temp file for {path_a:?}"))?;
    write_and_sync(&tmp_b, content_b)
        .with_context(|| format!("failed to write temp file for {path_b:?}"))?;

    std::fs::rename(&tmp_a, path_a)
        .with_context(|| format!("failed to move temp file into place at {path_a:?}"))?;

    if let Err(e) = std::fs::rename(&tmp_b, path_b) {
        std::fs::remove_file(&tmp_b).ok();
        let recovery_note = if a_existed {
            format!(
                "{path_a:?} was pre-existing and has already been overwritten with new \
                 content that now has no matching manifest at {path_b:?} -- re-run the import \
                 to fix"
            )
        } else {
            std::fs::remove_file(path_a).ok();
            format!("{path_a:?} has been removed again to avoid leaving it without a manifest")
        };
        return Err(e).with_context(|| {
            format!("failed to move temp file into place at {path_b:?} -- {recovery_note}")
        });
    }

    Ok(())
}

fn run_evidence(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 1 {
        &args[1..]
    } else {
        &[] as &[String]
    };
    match cmd {
        "match" => evidence_match(rest),
        "validate-sidecar" => evidence_validate_sidecar(rest),
        _ => {
            println!("Usage: renkin evidence <cmd> [args]");
            println!(
                "  match             --input <reactions.jsonl> [--templates <file.smi>] --output <matches.jsonl>"
            );
            println!(
                "  validate-sidecar  --metadata <sidecar.json>  — revalidate an evidence sidecar via RENKIN's own loader"
            );
            Ok(())
        }
    }
}

/// One line of `renkin evidence match --input`: an external reaction record
/// to batch-match against RENKIN's stable `template_id`s (see
/// `renkin::evidence_match::match_reaction_to_templates`).
#[derive(Deserialize)]
struct EvidenceMatchInputRow {
    record_id: String,
    target_smiles: String,
    #[serde(default)]
    precursor_smiles: Vec<String>,
}

/// One line of `renkin evidence match --output`.
#[derive(Serialize)]
struct EvidenceMatchOutputRow {
    record_id: String,
    canonical_target: String,
    canonical_precursors: Vec<String>,
    matching_template_ids: Vec<String>,
    status: evidence_match::TemplateMatchStatus,
}

/// Batch-matches every record in a JSONL file against RENKIN's stable
/// `template_id`s. Input order is preserved in the output. A malformed JSON
/// line is a hard error (whole process aborts, line number reported); a
/// malformed SMILES within an otherwise-valid record instead yields
/// `invalid_input` for that one record only. No network access. No progress
/// output on stdout -- only the JSONL result goes to `--output`; diagnostics
/// go to stderr via the returned `Result`'s error path.
fn evidence_match(args: &[String]) -> Result<()> {
    let input_path = flag_value(args, "--input")
        .context("renkin evidence match: --input <reactions.jsonl> is required")?;
    let output_path = flag_value(args, "--output")
        .context("renkin evidence match: --output <matches.jsonl> is required")?;

    let mut rules = chem_env::default_rules();
    if let Some(path) = flag_value(args, "--templates") {
        chem_env::validate_template_file(path)?;
        rules.extend(chem_env::load_rules_from_file(path));
    }

    let content = read_bounded_text_file(input_path, "--input")?;

    let mut rows: Vec<EvidenceMatchInputRow> = Vec::new();
    for (i, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: EvidenceMatchInputRow = serde_json::from_str(line)
            .with_context(|| format!("{input_path}:{}: malformed JSONL", i + 1))?;
        rows.push(row);
    }

    let mut out = String::new();
    for row in rows {
        let result = evidence_match::match_reaction_to_templates(
            &row.target_smiles,
            &row.precursor_smiles,
            &rules,
        );
        let output_row = EvidenceMatchOutputRow {
            record_id: row.record_id,
            canonical_target: result.target_smiles,
            canonical_precursors: result.precursor_smiles,
            matching_template_ids: result.matching_template_ids,
            status: result.status,
        };
        out.push_str(&serde_json::to_string(&output_row)?);
        out.push('\n');
    }

    std::fs::write(output_path, out)
        .with_context(|| format!("failed to write --output file {output_path}"))?;

    Ok(())
}

/// Revalidates a metadata sidecar file via RENKIN's own loader
/// (`evidence::load_template_metadata`, which validates as part of loading).
/// Exits with an error (non-zero status) if validation fails -- a sidecar
/// that fails validation is never reported as success.
fn evidence_validate_sidecar(args: &[String]) -> Result<()> {
    let path = flag_value(args, "--metadata")
        .context("renkin evidence validate-sidecar: --metadata <sidecar.json> is required")?;
    renkin::evidence::load_template_metadata(path)
        .with_context(|| format!("sidecar {path} failed validation"))?;
    println!("OK: {path}");
    Ok(())
}

/// Loads a plain `.smi` stock file into the canonical-SMILES set
/// `bridge::audit_route::build_audit_route_report`'s `stock` expects --
/// thin file-reading wrapper around `bridge::parse_stock_text`, which owns
/// the actual line-parsing so the CLI's `--stock <PATH>` and the
/// playground's pasted/uploaded stock text share identical parsing.
fn load_audit_stock(path: &str) -> Result<std::collections::HashSet<String>> {
    let content = read_bounded_text_file(path, "--stock")?;
    Ok(bridge::parse_stock_text(&content))
}

/// `renkin audit-route <PATH> [--format auto|renkin|interchange|aizynthfinder|syntheseus|synplanner] [--stock <PATH>]
/// [--private-stock <CSV|TSV>] [--stock-policy <JSON>] [--route-metrics <JSON>] [--input-artifact <JSON>] [--audit-ranking <JSON>] [--mechanistic-evidence <JSON>] [--receipt-bindings <JSON>] [--policy informational|standard|strict]
/// [--chemical-review] [--interchange] [--interchange-v2] [--output human|json]` --
/// audits every route in a RENKIN `--format json`
/// output file via `bridge::route_graph::normalize_renkin_route` +
/// `bridge::audit::audit`. RENKIN-native input only: no AiZynthFinder
/// adapter, no HTML/DOI/condition/yield output, no alternative-
/// disconnection suggestions -- see `bridge` module docs for why those stay
/// out of scope here. stdout carries only the report (human text or JSON,
/// per `--output`); nothing else is printed to stdout. Exit code matches
/// the rest of this CLI's own convention (`main.rs`'s JSON route-search
/// path): 0 whenever the program ran to completion and produced a report,
/// including a `fail`/`partial` verdict -- that's a completed audit, not a
/// program error -- and non-zero only for usage/input errors (bad flags,
/// unreadable/malformed input).
/// Reads `path`, transparently gzip-decompressing if the content starts
/// with the gzip magic bytes (`1f 8b`) regardless of file extension --
/// `aizynthcli`'s own batch output is `.json.gz` by convention, but nothing
/// enforces the extension actually matches the content, so this sniffs the
/// real bytes rather than trusting the filename.
const MAX_AUDIT_INPUT_BYTES: u64 = 64 * 1024 * 1024;

fn read_maybe_gzip(path: &str) -> Result<String> {
    use std::io::Read;

    // Audit-route accepts external artifacts, so its compressed input must
    // use the same regular-file, no-symlink, descriptor-bounded boundary as
    // stock, template, and sidecar inputs. Gzip only changes the decoding
    // step below; it must not weaken path validation.
    let bytes = renkin::io_limits::read_bounded_bytes_path_with_limit(
        path,
        "audit input",
        MAX_AUDIT_INPUT_BYTES,
    )?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let decoder = flate2::read::GzDecoder::new(&bytes[..]);
        let mut decompressed = Vec::new();
        decoder
            .take(MAX_AUDIT_INPUT_BYTES + 1)
            .read_to_end(&mut decompressed)
            .with_context(|| format!("{path}: failed to gzip-decompress"))?;
        if decompressed.len() as u64 > MAX_AUDIT_INPUT_BYTES {
            bail!(
                "resource_exhausted: decompressed audit input exceeds {} bytes",
                MAX_AUDIT_INPUT_BYTES
            );
        }
        String::from_utf8(decompressed).with_context(|| format!("{path}: not valid UTF-8"))
    } else {
        String::from_utf8(bytes).with_context(|| format!("{path}: not valid UTF-8"))
    }
}

fn attach_private_stock_policy(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let private_stock_path = flag_value(args, "--private-stock");
    let stock_policy_path = flag_value(args, "--stock-policy");
    match (private_stock_path, stock_policy_path) {
        (Some(vendor_path), Some(policy_path)) => {
            let vendor_content = read_bounded_text_file(vendor_path, "--private-stock")?;
            let records = vendor_stock::import_vendor_table(&vendor_content, None)
                .with_context(|| format!("failed to parse --private-stock {vendor_path}"))?;
            let index = vendor_stock::VendorStockIndex::from_records(records)
                .with_context(|| format!("failed to index --private-stock {vendor_path}"))?;
            let policy_content = read_bounded_text_file(policy_path, "--stock-policy")?;
            let policy: bridge::PrivateStockPolicy = serde_json::from_str(&policy_content)
                .with_context(|| format!("failed to parse --stock-policy {policy_path}"))?;
            report.attach_private_stock(&index, &policy)?;
        }
        (None, None) => {}
        _ => bail!(
            "renkin audit-route: --private-stock and --stock-policy must be provided together"
        ),
    }
    Ok(())
}

fn attach_route_metrics(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--route-metrics") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--route-metrics")?;
    let ledgers: Vec<bridge::ProcessMassLedger> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --route-metrics {path} as a JSON array"))?;
    report.attach_route_metrics(&ledgers)?;
    Ok(())
}

fn attach_route_metrics_sidecar(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--route-metrics-sidecar") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--route-metrics-sidecar")?;
    let sidecar: bridge::RouteMetricsSidecarInput = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --route-metrics-sidecar {path}"))?;
    report.attach_route_metrics_sidecar(&sidecar)?;
    Ok(())
}

fn attach_input_artifact(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--input-artifact") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--input-artifact")?;
    let artifact: bridge::InputArtifactReceipt = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --input-artifact {path}"))?;
    report.attach_input_artifact(&artifact)?;
    Ok(())
}

fn attach_pareto_ranking(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--audit-ranking") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--audit-ranking")?;
    let candidates: Vec<bridge::RankingCandidate> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --audit-ranking {path} as a JSON array"))?;
    report.attach_pareto_ranking(&candidates)?;
    Ok(())
}

fn attach_weighted_ranking(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--weighted-ranking") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--weighted-ranking")?;
    let input: bridge::WeightedRankingInput = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --weighted-ranking {path}"))?;
    report.attach_weighted_ranking(&input)?;
    Ok(())
}

fn attach_mechanistic_evidence(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--mechanistic-evidence") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--mechanistic-evidence")?;
    let evidence: Vec<bridge::MechanisticEvidenceReceipt> = serde_json::from_str(&content)
        .with_context(|| {
            format!("failed to parse --mechanistic-evidence {path} as a JSON array")
        })?;
    report.attach_mechanistic_evidence(&evidence)?;
    Ok(())
}

fn attach_receipt_bindings(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
    interchange_content: &str,
    stock: Option<&std::collections::HashSet<String>>,
    rules: &[chem_env::RetroRule],
    policy: bridge::AuditPolicy,
) -> Result<()> {
    let Some(path) = flag_value(args, "--receipt-bindings") else {
        return Ok(());
    };
    let stock = stock.context("renkin audit-route: --receipt-bindings requires --stock")?;
    let content = read_bounded_text_file(path, "--receipt-bindings")?;
    let bindings: Vec<bridge::ReceiptBindingInput> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --receipt-bindings {path} as a JSON array"))?;
    let interchange: serde_json::Value = serde_json::from_str(interchange_content)
        .context("receipt bindings require canonical interchange JSON input")?;
    let verified = bridge::verify_evidence_chain_v1(&interchange, stock, rules, policy, &bindings)
        .context("receipt binding verification failed")?;
    report.attach_evidence_chain(verified);
    Ok(())
}

fn run_audit_route(args: &[String]) -> Result<()> {
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .context("renkin audit-route: <PATH> is required (usage: renkin audit-route <PATH> [--format auto|renkin|interchange|aizynthfinder|syntheseus|synplanner] [--stock <PATH>] [--private-stock <CSV|TSV>] [--stock-policy <JSON>] [--route-metrics <JSON>] [--input-artifact <JSON>] [--audit-ranking <JSON>] [--mechanistic-evidence <JSON>] [--receipt-bindings <JSON>] [--policy informational|standard|strict] [--chemical-review] [--interchange] [--interchange-v2] [--output human|json])")?;
    let format = flag_value(args, "--format").unwrap_or("auto");
    if ![
        "auto",
        "renkin",
        "interchange",
        "aizynthfinder",
        "syntheseus",
        "synplanner",
    ]
    .contains(&format)
    {
        bail!(
            "renkin audit-route: unsupported --format {format:?} (only auto|renkin|interchange|aizynthfinder|syntheseus|synplanner supported)"
        );
    }
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        bail!(
            "renkin audit-route: unsupported --output {output_format:?} (only human|json supported)"
        );
    }
    let policy_str = flag_value(args, "--policy").unwrap_or("standard");
    let policy: bridge::AuditPolicy = policy_str.parse().map_err(|_| {
        anyhow::anyhow!(
            "renkin audit-route: unsupported --policy {policy_str:?} (only informational|standard|strict supported)"
        )
    })?;

    let content = read_maybe_gzip(&path)?;
    let stock = flag_value(args, "--stock")
        .map(load_audit_stock)
        .transpose()?;
    let rules = chem_env::default_rules();

    let mut out = bridge::build_audit_route_report_with_options(
        &content,
        format,
        stock.as_ref(),
        &rules,
        policy,
        args.iter().any(|a| a == "--chemical-review"),
    )
    .with_context(|| format!("{path}: audit input rejected"))?;

    attach_private_stock_policy(&mut out, args)?;
    attach_route_metrics(&mut out, args)?;
    attach_route_metrics_sidecar(&mut out, args)?;
    attach_input_artifact(&mut out, args)?;
    attach_pareto_ranking(&mut out, args)?;
    attach_weighted_ranking(&mut out, args)?;
    attach_mechanistic_evidence(&mut out, args)?;
    attach_receipt_bindings(&mut out, args, &content, stock.as_ref(), &rules, policy)?;

    if args.iter().any(|a| a == "--interchange") {
        out.attach_interchange();
    }
    if args.iter().any(|a| a == "--interchange-v2") {
        out.attach_interchange_v2()?;
    }

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "{} routes audited — {} pass, {} fail, {} partial",
            out.summary.routes_total, out.summary.pass, out.summary.fail, out.summary.partial
        );
        for (i, report) in out.routes.iter().enumerate() {
            let status = match report.status {
                bridge::AuditStatus::Pass => "PASS",
                bridge::AuditStatus::Fail => "FAIL",
                bridge::AuditStatus::Partial => "PARTIAL",
            };
            println!("route {}/{}: {status}", i + 1, out.summary.routes_total);
            for finding in &report.findings {
                println!("  - {:?}", finding.code);
            }
            if let Some(stock_validation) = &report.stock_validation
                && let Some(reason) = &stock_validation.reason
            {
                println!("  - stock: {reason:?}");
            }
            for step in &report.steps {
                if let Some(reason) = &step.forward_validation.reason {
                    println!("  - forward: {reason:?}");
                }
            }
        }
    }

    Ok(())
}

/// Print `template_id`, current display name, SMIRKS, and weight for every
/// template in `path`, so users can author a `--template-metadata` sidecar.
/// Uses `chem_env::load_rules_from_file` (not `read_template_lines`) so the
/// reported `template_id`/name match exactly what real search runs assign --
/// that reader validates and filters lines the same way the search engine does.
fn template_ids(args: &[String]) -> Result<()> {
    // Skip `--format <value>` when picking the positional path argument, so
    // `renkin template ids --format json <file>` (or the flag before the
    // path at all) doesn't mistake "--format" itself for the file path.
    let path = args
        .iter()
        .enumerate()
        .find(|(i, a)| !(a.starts_with("--") || *i > 0 && args[*i - 1] == "--format"))
        .map(|(_, a)| a.as_str())
        .unwrap_or("data/templates_extracted_5000.smi");
    // load_rules_from_file warns-and-returns-empty on a read error (matching its
    // use in the main search path); this subcommand must fail loudly instead.
    chem_env::validate_template_file(path)?;
    let format = args
        .windows(2)
        .find(|w| w[0] == "--format")
        .map(|w| w[1].as_str())
        .unwrap_or("tsv");
    let rules = chem_env::load_rules_from_file(path);

    if format == "json" {
        #[derive(Serialize)]
        struct Row<'a> {
            template_id: &'a str,
            name: &'a str,
            smirks: &'a str,
            weight: f64,
            approx_count: f64,
        }
        let rows: Vec<Row> = rules
            .iter()
            .map(|r| Row {
                template_id: &r.template_id,
                name: &r.name,
                smirks: &r.smirks,
                weight: r.weight,
                approx_count: r.weight.exp() - 1.0,
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        println!("template_id\tname\tsmirks\tweight\tapprox_count");
        for r in &rules {
            println!(
                "{}\t{}\t{}\t{:.4}\t{:.1}",
                r.template_id,
                r.name,
                r.smirks,
                r.weight,
                r.weight.exp() - 1.0
            );
        }
    }
    Ok(())
}

/// Read raw template file → Vec<(smirks, count)>, skipping comments and blank lines.
fn read_template_lines(path: &str) -> Result<Vec<(String, f64)>> {
    let content = read_bounded_text_file(path, "template file")?;
    Ok(content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let mut cols = line.splitn(2, '\t');
            let smirks = cols.next()?.trim().to_string();
            let count: f64 = cols
                .next()
                .and_then(|c| c.trim().parse().ok())
                .unwrap_or(1.0);
            Some((smirks, count))
        })
        .collect())
}

fn template_stats(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .map(|s| s.as_str())
        .unwrap_or("data/templates_extracted_5000.smi");
    let raw = read_template_lines(path)?;
    let total = raw.len();

    let valid_count = raw
        .iter()
        .filter(|(smirks, _)| {
            smirks
                .split(">>")
                .next()
                .and_then(|r| chematic::smarts::parse_smarts(r).ok())
                .is_some()
        })
        .count();

    let mut counts: Vec<f64> = raw.iter().map(|(_, c)| *c).collect();
    counts.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut lens: Vec<usize> = raw.iter().map(|(s, _)| s.len()).collect();
    lens.sort_unstable();

    fn pctf(v: &[f64], p: f64) -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        v[((v.len() - 1) as f64 * p) as usize]
    }
    fn pctu(v: &[usize], p: f64) -> usize {
        if v.is_empty() {
            return 0;
        }
        v[((v.len() - 1) as f64 * p) as usize]
    }

    println!("Template file: {path}");
    println!("  Total:    {total}");
    println!("  Valid:    {valid_count}");
    println!("  Invalid:  {}", total - valid_count);
    println!();
    println!("  Frequency (count):");
    println!("    min:    {:.0}", pctf(&counts, 0.0));
    println!("    p25:    {:.0}", pctf(&counts, 0.25));
    println!("    median: {:.0}", pctf(&counts, 0.5));
    println!("    p75:    {:.0}", pctf(&counts, 0.75));
    println!("    p95:    {:.0}", pctf(&counts, 0.95));
    println!("    max:    {:.0}", pctf(&counts, 1.0));
    println!(
        "    mean:   {:.1}",
        if counts.is_empty() {
            0.0
        } else {
            counts.iter().sum::<f64>() / counts.len() as f64
        }
    );
    println!();
    println!("  SMIRKS length:");
    println!("    min:    {}", pctu(&lens, 0.0));
    println!("    median: {}", pctu(&lens, 0.5));
    println!("    p95:    {}", pctu(&lens, 0.95));
    println!("    max:    {}", pctu(&lens, 1.0));
    Ok(())
}

fn template_validate(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .map(|s| s.as_str())
        .unwrap_or("data/templates_extracted_5000.smi");
    let raw = read_template_lines(path)?;
    let mut valid = 0usize;
    let mut invalid: Vec<(usize, String)> = Vec::new();
    for (i, (smirks, _)) in raw.iter().enumerate() {
        if smirks
            .split(">>")
            .next()
            .and_then(|r| chematic::smarts::parse_smarts(r).ok())
            .is_some()
        {
            valid += 1;
        } else {
            invalid.push((i + 1, smirks.clone()));
        }
    }
    println!("Valid: {valid}  Invalid: {}", invalid.len());
    for (line, smirks) in &invalid {
        let short = if smirks.len() > 70 {
            &smirks[..70]
        } else {
            smirks.as_str()
        };
        println!("  line {line:5}: {short}");
    }
    Ok(())
}

fn template_dedup(args: &[String]) -> Result<()> {
    let path = args
        .first()
        .map(|s| s.as_str())
        .unwrap_or("data/templates_extracted_5000.smi");
    let raw = read_template_lines(path)?;
    let total = raw.len();
    let mut seen: std::collections::HashMap<&str, Vec<usize>> = std::collections::HashMap::new();
    for (i, (smirks, _)) in raw.iter().enumerate() {
        seen.entry(smirks.as_str()).or_default().push(i + 1);
    }
    let unique = seen.len();
    let dup_entries = total - unique;
    println!("Total: {total}  Unique: {unique}  Duplicate entries: {dup_entries}");
    if dup_entries > 0 {
        println!();
        let mut groups: Vec<(&str, &Vec<usize>)> = seen
            .iter()
            .filter(|(_, v)| v.len() > 1)
            .map(|(k, v)| (*k, v))
            .collect();
        groups.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        println!("Duplicate groups (up to 20):");
        for (smirks, lines) in groups.iter().take(20) {
            let short = if smirks.len() > 60 {
                &smirks[..60]
            } else {
                smirks
            };
            let line_list: Vec<String> = lines.iter().map(|n| n.to_string()).collect();
            println!(
                "  {}x  {}  (lines: {})",
                lines.len(),
                short,
                line_list.join(", ")
            );
        }
    }
    Ok(())
}

fn template_explain(args: &[String]) -> Result<()> {
    let name = args.first().map(|s| s.as_str()).unwrap_or("");
    let templates_path = args
        .windows(2)
        .find(|w| w[0] == "--templates")
        .map(|w| w[1].as_str());

    let mut all_rules = chem_env::default_rules();
    if let Some(path) = templates_path {
        all_rules.extend(chem_env::load_rules_from_file(path));
    }

    let rule = all_rules
        .iter()
        .find(|r| r.name == name)
        .or_else(|| name.parse::<usize>().ok().and_then(|i| all_rules.get(i)));

    match rule {
        Some(r) => {
            let approx_count = (r.weight.exp() - 1.0).round() as u64;
            println!("Template: {}", r.name);
            println!("  SMIRKS:  {}", r.smirks);
            println!("  Weight:  {:.4}", r.weight);
            println!("  ~Count:  {approx_count}");
            if r.required_elements != 0 {
                println!("  Elem mask: 0x{:016x}", r.required_elements);
            }
        }
        None => {
            eprintln!("Template '{name}' not found.");
            eprintln!("Tip: use --templates <path> to include extracted templates.");
        }
    }
    Ok(())
}

fn template_coverage(args: &[String]) -> Result<()> {
    let targets_path = args
        .first()
        .map(|s| s.as_str())
        .unwrap_or("data/benchmark_targets.smi");
    let templates_path = args
        .windows(2)
        .find(|w| w[0] == "--templates")
        .map(|w| w[1].as_str());
    let depth: u32 = args
        .windows(2)
        .find(|w| w[0] == "--depth")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(1);

    let targets: Vec<String> = read_bounded_text_file(targets_path, "benchmark targets")?
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_whitespace().next().unwrap_or(l).to_string())
        .collect();

    let env = chem_env::ChemEnv::load("data/building_blocks.smi")
        .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS));

    let mut rules = chem_env::default_rules();
    if let Some(path) = templates_path {
        let extra = chem_env::load_rules_from_file(path);
        eprintln!("Loaded {} extra templates from {path}", extra.len());
        rules.extend(extra);
    }

    let config = SearchConfig {
        max_depth: depth,
        max_routes: 1,
        ..Default::default()
    };

    let mut covered = 0usize;
    let mut uncovered: Vec<String> = Vec::new();
    for target in &targets {
        let solved = search::find_routes(target, &env, &rules, &config)
            .map(|(routes, _)| !routes.is_empty())
            .unwrap_or(false);
        if solved {
            covered += 1;
        } else {
            uncovered.push(target.clone());
        }
    }

    let total = targets.len();
    println!("Templates: {}  Depth: {depth}", rules.len());
    println!("Targets:   {total}");
    println!(
        "Covered:   {covered}/{total} ({:.1}%)",
        covered as f64 / total as f64 * 100.0
    );
    if !uncovered.is_empty() {
        let show = uncovered.len().min(20);
        println!(
            "\nUncovered ({}){}:",
            uncovered.len(),
            if uncovered.len() > 20 {
                " — first 20"
            } else {
                ""
            }
        );
        for t in uncovered.iter().take(show) {
            println!("  {t}");
        }
    }
    Ok(())
}

// ── Pareto / multi-objective support ──────────────────────────────────────

#[derive(Clone, Copy)]
enum ObjField {
    Cost,
    SuccessProb,
    Steps,
    Depth,
    Confidence,
    Convergency,
    AtomEconomy,
}

#[derive(Clone, Copy)]
enum ObjDir {
    Min,
    Max,
}

impl ObjField {
    fn as_str(self) -> &'static str {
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
    fn as_str(self) -> &'static str {
        match self {
            ObjDir::Min => "min",
            ObjDir::Max => "max",
        }
    }
}

fn parse_objectives(spec: &str) -> Vec<(ObjField, ObjDir)> {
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
fn atom_economy_objective(route: &search::Route) -> Option<f64> {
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
fn obj_value(route: &search::Route, field: ObjField) -> Option<f64> {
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
fn obj_compare(dir: ObjDir, a: Option<f64>, b: Option<f64>) -> (bool, bool) {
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
fn dominates(a: &search::Route, b: &search::Route, objs: &[(ObjField, ObjDir)]) -> bool {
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

fn pareto_front_indices(routes: &[search::Route], objs: &[(ObjField, ObjDir)]) -> Vec<usize> {
    (0..routes.len())
        .filter(|&i| !(0..routes.len()).any(|j| j != i && dominates(&routes[i], &routes[j], objs)))
        .collect()
}

fn tradeoff_label(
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

// ── Stock CSV support ──────────────────────────────────────────────────────

struct StockEntry {
    smiles: String,
    name: Option<String>,
    vendor: Option<String>,
    price_jpy: Option<f64>,
    hazard: Option<String>,
    available: bool,
}

/// Parse a stock CSV file.
/// Header (first non-comment line) and comment lines starting with `#` are skipped.
/// Columns: smiles, name, vendor, price_jpy, amount, hazard, available
fn load_stock_csv(path: &str) -> Result<Vec<StockEntry>> {
    let content = read_bounded_text_file(path, "stock CSV")?;
    let mut first = true;
    Ok(content
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            // skip header row
            if first {
                let is_header = l.to_ascii_lowercase().starts_with("smiles");
                first = false; // won't trigger again; closure captures mut ref
                if is_header {
                    return None;
                }
            }
            let cols: Vec<&str> = l.splitn(8, ',').collect();
            let smiles = cols.first()?.trim().to_string();
            if smiles.is_empty() {
                return None;
            }
            Some(StockEntry {
                smiles,
                name: cols
                    .get(1)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                vendor: cols
                    .get(2)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                price_jpy: cols.get(3).and_then(|s| s.trim().parse::<f64>().ok()),
                hazard: cols
                    .get(5)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                available: cols
                    .get(6)
                    .map(|s| s.trim().eq_ignore_ascii_case("true"))
                    .unwrap_or(true),
            })
        })
        .collect::<Vec<_>>())
}

fn run_stock(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    match cmd {
        "import" => stock_import_cli(&args[1..])?,
        "compile" => stock_compile_cli(&args[1..])?,
        "stats" => {
            let path = args.get(1).map(|s| s.as_str()).unwrap_or("data/stock.csv");
            let entries = load_stock_csv(path)?;
            if entries.is_empty() {
                println!("No entries found in {path}");
                return Ok(());
            }
            let available = entries.iter().filter(|e| e.available).count();
            let priced: Vec<f64> = entries.iter().filter_map(|e| e.price_jpy).collect();
            let (pmin, pmax) = if priced.is_empty() {
                ("—".to_string(), "—".to_string())
            } else {
                let mn = priced.iter().cloned().fold(f64::INFINITY, f64::min);
                let mx = priced.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                (format!("{mn:.0}"), format!("{mx:.0}"))
            };
            let mut hazards: Vec<&str> =
                entries.iter().filter_map(|e| e.hazard.as_deref()).collect();
            hazards.sort_unstable();
            hazards.dedup();
            println!("Stock: {path}");
            println!("  Entries   : {}", entries.len());
            println!("  Available : {available}");
            println!("  Priced    : {} / {}", priced.len(), entries.len());
            println!("  Price JPY : {pmin} – {pmax}");
            println!(
                "  Hazards   : {}",
                if hazards.is_empty() {
                    "none".to_string()
                } else {
                    hazards.join(", ")
                }
            );
            let mut vendors: Vec<&str> =
                entries.iter().filter_map(|e| e.vendor.as_deref()).collect();
            vendors.sort_unstable();
            vendors.dedup();
            if !vendors.is_empty() {
                println!("  Vendors   : {}", vendors.join(", "));
            }
        }
        "validate" => {
            let path = args.get(1).map(|s| s.as_str()).unwrap_or("data/stock.csv");
            let entries = load_stock_csv(path)?;
            let mut valid = 0usize;
            let mut invalid: Vec<String> = Vec::new();
            for e in &entries {
                if chem_env::mol_from_smiles(&e.smiles).is_ok() {
                    valid += 1;
                } else {
                    let label = e.name.as_deref().unwrap_or("?");
                    invalid.push(format!("{} ({})", e.smiles, label));
                }
            }
            println!("Valid: {valid}  Invalid: {}", invalid.len());
            for s in &invalid {
                println!("  INVALID SMILES: {s}");
            }
        }
        "coverage" => {
            let targets_path = args.get(1).map(|s| s.as_str()).unwrap_or("targets.smi");
            let stock_path = args.get(2).map(|s| s.as_str()).unwrap_or("data/stock.csv");
            let entries = load_stock_csv(stock_path)?;
            let stock_set: std::collections::HashSet<&str> =
                entries.iter().map(|e| e.smiles.as_str()).collect();
            let targets_content = read_bounded_text_file(targets_path, "targets file")?;
            let targets: Vec<String> = targets_content
                .lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.split_whitespace().next().unwrap_or(l).to_string())
                .collect();
            let in_stock: Vec<&str> = targets
                .iter()
                .filter(|t| stock_set.contains(t.as_str()))
                .map(|t| t.as_str())
                .collect();
            println!(
                "Targets: {}  In stock: {}  Not in stock: {}",
                targets.len(),
                in_stock.len(),
                targets.len() - in_stock.len()
            );
        }
        "vendor-index" => {
            let path = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("vendor-index requires a CSV/TSV path"))?;
            let content = read_bounded_text_file(path, "vendor table")?;
            let records = vendor_stock::import_vendor_table(&content, None)?;
            let index = vendor_stock::VendorStockIndex::from_records(records)?;
            println!(
                "{{\"schema_version\":{},\"records\":{},\"unique_inchikeys\":{}}}",
                vendor_stock::VENDOR_STOCK_SCHEMA_VERSION,
                index.records().len(),
                index.unique_inchi_keys()
            );
        }
        "vendor-match" => {
            let path = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("vendor-match requires a CSV/TSV path"))?;
            let smiles = args
                .get(2)
                .ok_or_else(|| anyhow::anyhow!("vendor-match requires a query SMILES"))?;
            let max_mode = parse_vendor_match_mode(args.get(3).map(String::as_str))?;
            let content = read_bounded_text_file(path, "vendor table")?;
            let index = vendor_stock::VendorStockIndex::from_records(
                vendor_stock::import_vendor_table(&content, None)?,
            )?;
            match index.lookup(smiles, max_mode)? {
                Some(found) => println!("{}", serde_json::to_string(&found)?),
                None => println!("null"),
            }
        }
        _ => {
            println!(
                "Usage: renkin stock <import|compile|stats|validate|coverage|vendor-index|vendor-match> [args...]"
            );
            println!("  import --input <in.smi> --output <out.smi> --manifest <out.manifest.json>");
            println!(
                "         --source-label <label> [--source-revision <rev>] [--license <license>]"
            );
            println!(
                "         [--fail-on-rejection] [--force] — deterministic .smi import + provenance manifest"
            );
            println!(
                "  compile --input <in.smi> --output <out.rstock> [--fail-on-rejection] [--force]"
            );
            println!(
                "                                      — compile an integrity-checked fast-load snapshot"
            );
            println!("  stats <file.csv>                  — summary statistics");
            println!("  validate <file.csv>               — check SMILES validity");
            println!("  coverage <targets.smi> <file.csv> — check which targets are in stock");
            println!("  vendor-index <file.csv|tsv>       — build and summarize a vendor index");
            println!(
                "  vendor-match <file> <SMILES> [exact|parent-ignoring-salts|stereo-ignored|tautomer-related]"
            );
        }
    }
    Ok(())
}

/// `renkin stock compile --input <path> --output <path>
/// [--fail-on-rejection] [--force]` canonicalizes through the same importer as
/// `stock import`, then stores the identities in a versioned fast-load
/// snapshot. The resulting artifact can be passed anywhere a normal
/// `--building-blocks` path is accepted; `ChemEnv::load` detects its magic.
fn stock_compile_cli(args: &[String]) -> Result<()> {
    let input_path =
        flag_value(args, "--input").context("renkin stock compile: --input <path> is required")?;
    let output_path = flag_value(args, "--output")
        .context("renkin stock compile: --output <path> is required")?;
    let fail_on_rejection = flag_present(args, "--fail-on-rejection");
    let force = flag_present(args, "--force");

    if same_path(input_path, output_path) {
        bail!(
            "renkin stock compile: --input and --output must not be the same path ({input_path:?})"
        );
    }
    if !std::path::Path::new(output_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rstock"))
    {
        bail!("renkin stock compile: --output must use the .rstock extension");
    }
    if !force && std::path::Path::new(output_path).exists() {
        bail!(
            "renkin stock compile: --output {output_path:?} already exists (use --force to overwrite)"
        );
    }

    let options = stock_import::StockImportOptions {
        source_label: "compiled-stock-source".to_string(),
        source_revision: None,
        license: None,
    };
    let (accepted, import_manifest) =
        stock_import::import_stock_from_path(std::path::Path::new(input_path), &options)
            .with_context(|| {
                format!("renkin stock compile: failed to import --input {input_path:?}")
            })?;
    let artifact = compiled_stock::render_compiled_stock(&accepted, &import_manifest.input_sha256)?;

    static COMPILED_STOCK_TMP_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let tmp_id = COMPILED_STOCK_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = format!(
        "{output_path}.compiled-stock-tmp-{}-{tmp_id}",
        std::process::id()
    );
    let write_result = (|| -> Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .with_context(|| format!("failed to create compiled-stock temp file {tmp_path:?}"))?;
        file.write_all(&artifact)
            .with_context(|| format!("failed to write compiled-stock temp file {tmp_path:?}"))?;
        file.sync_all()
            .with_context(|| format!("failed to sync compiled-stock temp file {tmp_path:?}"))?;
        std::fs::rename(&tmp_path, output_path).with_context(|| {
            format!("failed to move compiled stock into place at {output_path:?}")
        })?;
        Ok(())
    })();
    if write_result.is_err() {
        std::fs::remove_file(&tmp_path).ok();
    }
    write_result?;

    if import_manifest.rejected_rows > 0 {
        eprintln!(
            "warning: {} of {} stock rows were rejected while compiling ({:?})",
            import_manifest.rejected_rows,
            import_manifest.input_rows,
            import_manifest.rejection_reasons
        );
    }

    #[derive(Serialize)]
    struct StockCompileSummary<'a> {
        schema_version: u32,
        input_path: &'a str,
        output_path: &'a str,
        source_sha256: &'a str,
        content_sha256: String,
        molecule_count: usize,
        rejected_rows: u64,
        duplicate_rows: u64,
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&StockCompileSummary {
            schema_version: compiled_stock::COMPILED_STOCK_SCHEMA_VERSION,
            input_path,
            output_path,
            source_sha256: &import_manifest.input_sha256,
            content_sha256: compiled_stock::semantic_content_sha256(
                accepted.iter().map(String::as_str)
            ),
            molecule_count: accepted.len(),
            rejected_rows: import_manifest.rejected_rows,
            duplicate_rows: import_manifest.duplicate_rows,
        })?
    );

    if fail_on_rejection && import_manifest.rejected_rows > 0 {
        bail!(
            "renkin stock compile: --fail-on-rejection: {} rows were rejected (compiled artifact was still written to {output_path:?})",
            import_manifest.rejected_rows
        );
    }
    Ok(())
}

fn parse_vendor_match_mode(value: Option<&str>) -> Result<vendor_stock::MatchMode> {
    match value.unwrap_or("exact") {
        "exact" => Ok(vendor_stock::MatchMode::Exact),
        "parent-ignoring-salts" => Ok(vendor_stock::MatchMode::ParentIgnoringSalts),
        "stereo-ignored" => Ok(vendor_stock::MatchMode::StereoIgnored),
        "tautomer-related" => Ok(vendor_stock::MatchMode::TautomerRelated),
        other => anyhow::bail!(
            "unknown vendor match mode '{other}' (expected exact, parent-ignoring-salts, stereo-ignored, or tautomer-related)"
        ),
    }
}

/// `renkin stock import --input <path> --output <path> --manifest <path>
/// --source-label <label> [--source-revision <rev>] [--license <license>]
/// [--fail-on-rejection] [--force]` -- CLI wrapper around
/// `stock_import::import_stock_from_path`, the sole source of the actual
/// canonicalize/dedup/manifest logic (never reimplemented here). Writes
/// both the output `.smi` and the manifest JSON to temp files first, then
/// renames both into place (`write_two_artifacts_atomically`), so a crash
/// or write failure never leaves a stale/partial destination pair.
/// Rejected/duplicate rows never abort the import by themselves -- only
/// `--fail-on-rejection` turns a nonzero `rejected_rows` into a nonzero
/// exit code, and even then the artifacts are still written first (a
/// rejected-but-imported run leaves useful output on disk, not nothing).
/// stdout carries only the machine-readable summary JSON; progress
/// warnings go to stderr.
fn stock_import_cli(args: &[String]) -> Result<()> {
    let input_path =
        flag_value(args, "--input").context("renkin stock import: --input <path> is required")?;
    let output_path =
        flag_value(args, "--output").context("renkin stock import: --output <path> is required")?;
    let manifest_path = flag_value(args, "--manifest")
        .context("renkin stock import: --manifest <path> is required")?;
    let source_label = flag_value(args, "--source-label")
        .context("renkin stock import: --source-label <label> is required")?;
    let source_revision = flag_value(args, "--source-revision").map(str::to_string);
    let license = flag_value(args, "--license").map(str::to_string);
    let fail_on_rejection = flag_present(args, "--fail-on-rejection");
    let force = flag_present(args, "--force");

    if same_path(input_path, output_path) {
        bail!(
            "renkin stock import: --input and --output must not be the same path ({input_path:?})"
        );
    }
    if same_path(input_path, manifest_path) {
        bail!(
            "renkin stock import: --input and --manifest must not be the same path ({input_path:?})"
        );
    }
    if same_path(output_path, manifest_path) {
        bail!(
            "renkin stock import: --output and --manifest must not be the same path ({output_path:?})"
        );
    }
    if !force && std::path::Path::new(output_path).exists() {
        bail!(
            "renkin stock import: --output {output_path:?} already exists (use --force to overwrite)"
        );
    }
    if !force && std::path::Path::new(manifest_path).exists() {
        bail!(
            "renkin stock import: --manifest {manifest_path:?} already exists (use --force to overwrite)"
        );
    }

    let options = stock_import::StockImportOptions {
        source_label: source_label.to_string(),
        source_revision,
        license,
    };
    let (accepted, manifest) =
        stock_import::import_stock_from_path(std::path::Path::new(input_path), &options)
            .with_context(|| {
                format!("renkin stock import: failed to import --input {input_path:?}")
            })?;

    let output_bytes = stock_import::render_output(&accepted);
    let manifest_json = serde_json::to_string_pretty(&manifest)?;

    write_two_artifacts_atomically(
        output_path,
        &output_bytes,
        manifest_path,
        manifest_json.as_bytes(),
    )?;

    if manifest.rejected_rows > 0 {
        eprintln!(
            "warning: {} of {} input rows were rejected ({:?}) -- see {manifest_path:?}",
            manifest.rejected_rows, manifest.input_rows, manifest.rejection_reasons
        );
    }
    if manifest.duplicate_rows > 0 {
        eprintln!(
            "warning: {} input rows were in-file duplicates (kept first occurrence only) -- \
             see {manifest_path:?}",
            manifest.duplicate_rows
        );
    }

    #[derive(Serialize)]
    struct StockImportCliSummary<'a> {
        output_path: &'a str,
        manifest_path: &'a str,
        manifest: &'a stock_import::StockManifest,
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&StockImportCliSummary {
            output_path,
            manifest_path,
            manifest: &manifest,
        })?
    );

    if fail_on_rejection && manifest.rejected_rows > 0 {
        bail!(
            "renkin stock import: --fail-on-rejection: {} rows were rejected (artifacts were \
             still written to {output_path:?} / {manifest_path:?})",
            manifest.rejected_rows
        );
    }

    Ok(())
}

/// Severity of one `renkin doctor stock` check. `Fail` is the only
/// severity that turns the CLI's exit code non-zero; `Warn` is reported
/// but does not fail the run (e.g. an importer-version difference or
/// missing optional provenance is worth flagging, not blocking).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DoctorSeverity {
    Pass,
    Warn,
    Fail,
}

impl DoctorSeverity {
    fn worse(self, other: Self) -> Self {
        use DoctorSeverity::*;
        match (self, other) {
            (Fail, _) | (_, Fail) => Fail,
            (Warn, _) | (_, Warn) => Warn,
            _ => Pass,
        }
    }

    fn label(self) -> &'static str {
        match self {
            DoctorSeverity::Pass => "PASS",
            DoctorSeverity::Warn => "WARN",
            DoctorSeverity::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Serialize)]
struct StockDoctorCheck {
    name: &'static str,
    severity: DoctorSeverity,
    message: String,
}

#[derive(Debug, Serialize)]
struct StockDoctorReport {
    stock_path: String,
    manifest_path: String,
    input_path: Option<String>,
    overall: DoctorSeverity,
    checks: Vec<StockDoctorCheck>,
}

/// Pure report-building logic for `renkin doctor stock`, kept separate
/// from the CLI's exit-code side effects (`doctor_stock` below) so it can
/// be unit-tested directly without spawning a subprocess. Returns `Err`
/// only for invocation-level problems -- missing/unreadable required
/// files, or a manifest that isn't even valid JSON for the current
/// `StockManifest` shape -- the CLI wrapper maps those to exit code 2.
/// Every check the report itself records (schema_version disagreement,
/// hash mismatches, ...) is a findable, reportable condition, not an
/// invocation error, and always yields `Ok(report)` with that check's own
/// severity set to `Fail`/`Warn` rather than aborting the whole report.
fn build_stock_doctor_report(args: &[String]) -> Result<StockDoctorReport> {
    let stock_path =
        flag_value(args, "--stock").context("renkin doctor stock: --stock <path> is required")?;
    let manifest_path = flag_value(args, "--manifest")
        .context("renkin doctor stock: --manifest <path> is required")?;
    let input_path = flag_value(args, "--input");

    let stock_bytes =
        read_bounded_text_file(stock_path, "renkin doctor stock --stock")?.into_bytes();
    let manifest_text = read_bounded_text_file(manifest_path, "renkin doctor stock --manifest")?;
    let manifest: stock_import::StockManifest =
        serde_json::from_str(&manifest_text).with_context(|| {
            format!("renkin doctor stock: {manifest_path:?} is not a valid stock manifest")
        })?;
    let input_bytes = input_path
        .map(|p| read_bounded_text_file(p, "renkin doctor stock --input").map(String::into_bytes))
        .transpose()?;

    let mut checks = Vec::new();

    checks.push(
        if manifest.schema_version == stock_import::STOCK_MANIFEST_SCHEMA_VERSION {
            StockDoctorCheck {
                name: "schema_version",
                severity: DoctorSeverity::Pass,
                message: format!("schema_version {} is supported", manifest.schema_version),
            }
        } else {
            StockDoctorCheck {
                name: "schema_version",
                severity: DoctorSeverity::Fail,
                message: format!(
                    "manifest schema_version {} is not supported by this build (expects {})",
                    manifest.schema_version,
                    stock_import::STOCK_MANIFEST_SCHEMA_VERSION
                ),
            }
        },
    );

    let stock_actual_sha256 = format!(
        "sha256:{}",
        renkin::sha256_hex(Sha256::digest(&stock_bytes))
    );
    checks.push(if stock_actual_sha256 == manifest.output_sha256 {
        StockDoctorCheck {
            name: "output_hash",
            severity: DoctorSeverity::Pass,
            message: "stock file SHA-256 matches manifest.output_sha256".to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "output_hash",
            severity: DoctorSeverity::Fail,
            message: format!(
                "stock file SHA-256 {stock_actual_sha256} does not match manifest.output_sha256 {}",
                manifest.output_sha256
            ),
        }
    });

    if let (Some(input_path), Some(input_bytes)) = (input_path, &input_bytes) {
        let input_actual_sha256 =
            format!("sha256:{}", renkin::sha256_hex(Sha256::digest(input_bytes)));
        checks.push(if input_actual_sha256 == manifest.input_sha256 {
            StockDoctorCheck {
                name: "input_hash",
                severity: DoctorSeverity::Pass,
                message: format!("{input_path} SHA-256 matches manifest.input_sha256"),
            }
        } else {
            StockDoctorCheck {
                name: "input_hash",
                severity: DoctorSeverity::Fail,
                message: format!(
                    "{input_path} SHA-256 {input_actual_sha256} does not match \
                     manifest.input_sha256 {}",
                    manifest.input_sha256
                ),
            }
        });
    }

    let arithmetic_ok = manifest.input_rows == manifest.accepted_rows + manifest.rejected_rows
        && manifest.accepted_rows == manifest.unique_structures + manifest.duplicate_rows;
    checks.push(if arithmetic_ok {
        StockDoctorCheck {
            name: "manifest_arithmetic",
            severity: DoctorSeverity::Pass,
            message: "manifest row counts are internally consistent".to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "manifest_arithmetic",
            severity: DoctorSeverity::Fail,
            message: format!(
                "manifest row counts are NOT internally consistent (input_rows={}, \
                 accepted_rows={}, rejected_rows={}, unique_structures={}, duplicate_rows={})",
                manifest.input_rows,
                manifest.accepted_rows,
                manifest.rejected_rows,
                manifest.unique_structures,
                manifest.duplicate_rows
            ),
        }
    });

    let stock_text = String::from_utf8_lossy(&stock_bytes);
    let stock_line_count = stock_text.lines().filter(|l| !l.trim().is_empty()).count() as u64;
    checks.push(if stock_line_count == manifest.unique_structures {
        StockDoctorCheck {
            name: "stock_line_count",
            severity: DoctorSeverity::Pass,
            message: format!(
                "stock file has {stock_line_count} lines, matching manifest.unique_structures"
            ),
        }
    } else {
        StockDoctorCheck {
            name: "stock_line_count",
            severity: DoctorSeverity::Fail,
            message: format!(
                "stock file has {stock_line_count} lines but manifest.unique_structures is {}",
                manifest.unique_structures
            ),
        }
    });

    let reimport_options = stock_import::StockImportOptions {
        source_label: "doctor-reimport-probe".to_string(),
        source_revision: None,
        license: None,
    };
    let (reimport_accepted, reimport_manifest) =
        stock_import::import_stock(stock_bytes.as_slice(), &reimport_options).with_context(
            || "renkin doctor stock: failed to re-import --stock for the idempotency check",
        )?;
    let reimport_bytes = stock_import::render_output(&reimport_accepted);
    let byte_identical = reimport_bytes == stock_bytes;
    let idempotent = byte_identical
        && reimport_manifest.rejected_rows == 0
        && reimport_manifest.duplicate_rows == 0;
    checks.push(if idempotent {
        StockDoctorCheck {
            name: "reimport_idempotency",
            severity: DoctorSeverity::Pass,
            message: "re-importing the stock file is a no-op (already canonical, deduped, sorted)"
                .to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "reimport_idempotency",
            severity: DoctorSeverity::Fail,
            message: format!(
                "re-importing the stock file is NOT a no-op (byte_identical={byte_identical}, \
                 rejected_rows={}, duplicate_rows={}) -- the stock file may have been \
                 hand-edited after generation",
                reimport_manifest.rejected_rows, reimport_manifest.duplicate_rows
            ),
        }
    });

    let current_normalization = stock_import::current_normalization_contract();
    checks.push(if manifest.normalization == current_normalization {
        StockDoctorCheck {
            name: "normalization_contract",
            severity: DoctorSeverity::Pass,
            message: "manifest normalization policy matches this build's current \
                      STANDARDIZE_OPTS"
                .to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "normalization_contract",
            severity: DoctorSeverity::Fail,
            message: format!(
                "manifest normalization policy does not match this build's current \
                 STANDARDIZE_OPTS (manifest: {:?}, current: {current_normalization:?})",
                manifest.normalization
            ),
        }
    });

    let current_importer_version = env!("CARGO_PKG_VERSION");
    checks.push(if manifest.importer_version == current_importer_version {
        StockDoctorCheck {
            name: "importer_version",
            severity: DoctorSeverity::Pass,
            message: format!(
                "manifest importer_version {} matches this build",
                manifest.importer_version
            ),
        }
    } else {
        StockDoctorCheck {
            name: "importer_version",
            severity: DoctorSeverity::Warn,
            message: format!(
                "manifest importer_version {} differs from this build's \
                 {current_importer_version} (not necessarily a problem)",
                manifest.importer_version
            ),
        }
    });

    let missing_provenance: Vec<&str> = [
        ("source_revision", manifest.source.revision.is_none()),
        ("license", manifest.source.license.is_none()),
    ]
    .into_iter()
    .filter(|(_, missing)| *missing)
    .map(|(name, _)| name)
    .collect();
    checks.push(if missing_provenance.is_empty() {
        StockDoctorCheck {
            name: "source_provenance",
            severity: DoctorSeverity::Pass,
            message: "source label, revision, and license are all recorded".to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "source_provenance",
            severity: DoctorSeverity::Warn,
            message: format!("manifest is missing: {}", missing_provenance.join(", ")),
        }
    });

    let overall = checks
        .iter()
        .fold(DoctorSeverity::Pass, |acc, c| acc.worse(c.severity));

    Ok(StockDoctorReport {
        stock_path: stock_path.to_string(),
        manifest_path: manifest_path.to_string(),
        input_path: input_path.map(str::to_string),
        overall,
        checks,
    })
}

fn run_doctor(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 1 {
        &args[1..]
    } else {
        &[] as &[String]
    };
    match cmd {
        "stock" => doctor_stock(rest),
        "templates" => doctor_templates(rest),
        _ => {
            println!("Usage: renkin doctor <cmd> [args]");
            println!(
                "  stock      --stock <normalized.smi> --manifest <normalized.manifest.json> \
                 [--input <original.smi>] [--output human|json]"
            );
            println!(
                "             — verifies a renkin stock import output/manifest pair; exit 0 \
                 PASS (warnings allowed), 1 a check FAILed, 2 invocation/input error"
            );
            println!("  templates  --templates <file.smi> [--output human|json]");
            println!(
                "             — reports an extracted-template corpus's own SHA-256, whether \
                 its header records a revision-pinned source, and load/concrete-application \
                 counts (issue #100); same exit-code contract as `stock` above"
            );
            Ok(())
        }
    }
}

/// CLI wrapper around `build_stock_doctor_report`: prints the report
/// (human text by default, or `--output json`) and terminates with a
/// stable exit code -- 0 when every check is Pass/Warn, 1 when any check
/// is Fail, 2 for an invocation-level problem (bad flags, unreadable
/// files, a manifest that doesn't even parse). Never returns normally;
/// every path ends in `std::process::exit`, matching this file's existing
/// convention for CLI-level fatal control flow (see the `ring-context`/
/// `spectator-bond` flag handling above).
fn doctor_stock(args: &[String]) -> Result<()> {
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        eprintln!(
            "error: renkin doctor stock: unsupported --output {output_format:?} (only \
             human|json supported)"
        );
        std::process::exit(2);
    }

    let report = match build_stock_doctor_report(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    };

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "renkin doctor stock: {} ({})",
            report.overall.label(),
            report.stock_path
        );
        for check in &report.checks {
            println!(
                "  [{}] {}: {}",
                check.severity.label(),
                check.name,
                check.message
            );
        }
    }

    std::process::exit(match report.overall {
        DoctorSeverity::Fail => 1,
        DoctorSeverity::Warn | DoctorSeverity::Pass => 0,
    });
}

#[derive(Debug, Serialize)]
struct TemplateDoctorReport {
    templates_path: String,
    overall: DoctorSeverity,
    checks: Vec<StockDoctorCheck>,
}

/// Pure report-building logic for `renkin doctor templates` (issue #100).
/// Unlike `renkin doctor stock`, there is no separate manifest file to
/// compare against -- extracted templates are generated by
/// `scripts/extract_templates.py`, a Python tool this crate doesn't
/// control the output of, and that script already writes its own
/// provenance (`# Source: {dataset}@{revision}`) directly into the file's
/// header comment rather than a sidecar JSON. So every check here is
/// computed fresh from the template file itself: its own SHA-256 (for a
/// caller to record externally), whether its header records a
/// revision-pinned source, and the load/classification counts
/// `examples/hashatom_corpus_stats.rs` already computes per-file --
/// reusing that exact logic (`load_rules_from_file`/
/// `concrete_application_status`) rather than a second implementation, so
/// the two can never silently disagree.
fn build_template_doctor_report(args: &[String]) -> Result<TemplateDoctorReport> {
    let templates_path = flag_value(args, "--templates")
        .context("renkin doctor templates: --templates <path> is required")?;

    let content = read_bounded_text_file(templates_path, "--templates").with_context(|| {
        format!("renkin doctor templates: failed to read --templates {templates_path:?}")
    })?;

    let mut checks = Vec::new();

    let sha256 = format!(
        "sha256:{}",
        renkin::sha256_hex(Sha256::digest(content.as_bytes()))
    );
    checks.push(StockDoctorCheck {
        name: "sha256",
        severity: DoctorSeverity::Pass,
        message: format!("{templates_path} content hash is {sha256}"),
    });

    let source_line = content
        .lines()
        .find(|l| l.trim_start().starts_with("# Source:"));
    checks.push(match source_line {
        Some(line) if line.contains('@') => StockDoctorCheck {
            name: "source_header",
            severity: DoctorSeverity::Pass,
            message: format!("revision-pinned source header found: {}", line.trim()),
        },
        Some(line) => StockDoctorCheck {
            name: "source_header",
            severity: DoctorSeverity::Warn,
            message: format!(
                "source header present but not revision-pinned (no '@revision'): {}",
                line.trim()
            ),
        },
        None => StockDoctorCheck {
            name: "source_header",
            severity: DoctorSeverity::Warn,
            message: "no '# Source:' header line found -- generation provenance is unrecorded"
                .to_string(),
        },
    });

    let raw_template_lines = content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .count();
    let rules = chem_env::load_rules_from_file(templates_path);
    let logical_rules_loaded = rules.len();
    let load_rejected = raw_template_lines.saturating_sub(logical_rules_loaded);

    checks.push(if raw_template_lines == 0 {
        StockDoctorCheck {
            name: "load_success",
            severity: DoctorSeverity::Fail,
            message: "0 raw template lines found in file".to_string(),
        }
    } else if logical_rules_loaded == 0 {
        StockDoctorCheck {
            name: "load_success",
            severity: DoctorSeverity::Fail,
            message: format!(
                "0 of {raw_template_lines} raw template lines loaded as a usable RetroRule"
            ),
        }
    } else if load_rejected > 0 {
        StockDoctorCheck {
            name: "load_success",
            severity: DoctorSeverity::Warn,
            message: format!(
                "{logical_rules_loaded}/{raw_template_lines} raw lines loaded \
                 ({load_rejected} rejected by load_rules_from_file, reasons not further \
                 classified here -- unrelated to hash-atom support, see Issue #88)"
            ),
        }
    } else {
        StockDoctorCheck {
            name: "load_success",
            severity: DoctorSeverity::Pass,
            message: format!("all {raw_template_lines} raw template lines loaded"),
        }
    });

    let mut direct = 0usize;
    let mut hash_atom_supported = 0usize;
    let mut unsupported_by_reason: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    for rule in &rules {
        match chem_env::concrete_application_status(&rule.smirks) {
            chem_env::ConcreteApplicationStatus::Direct => direct += 1,
            chem_env::ConcreteApplicationStatus::HashAtomVariants { .. } => {
                hash_atom_supported += 1
            }
            chem_env::ConcreteApplicationStatus::Unsupported { reason } => {
                let key = match reason {
                    chem_env::HashAtomUnsupportedReason::UnhandledSyntax => "unhandled_syntax",
                    chem_env::HashAtomUnsupportedReason::InconsistentElement => {
                        "inconsistent_element"
                    }
                    chem_env::HashAtomUnsupportedReason::VariantLimitExceeded { .. } => {
                        "variant_limit_exceeded"
                    }
                    chem_env::HashAtomUnsupportedReason::NoValidVariant => "no_valid_variant",
                };
                *unsupported_by_reason.entry(key).or_insert(0) += 1;
            }
        }
    }
    let unsupported: usize = unsupported_by_reason.values().sum();
    let applicable = direct + hash_atom_supported;
    checks.push(if logical_rules_loaded == 0 {
        StockDoctorCheck {
            name: "concrete_application",
            severity: DoctorSeverity::Warn,
            message: "no loaded templates to classify".to_string(),
        }
    } else if unsupported > 0 {
        StockDoctorCheck {
            name: "concrete_application",
            severity: DoctorSeverity::Warn,
            message: format!(
                "{applicable}/{logical_rules_loaded} loaded templates are concretely \
                 applicable ({unsupported} unsupported: {unsupported_by_reason:?})"
            ),
        }
    } else {
        StockDoctorCheck {
            name: "concrete_application",
            severity: DoctorSeverity::Pass,
            message: format!(
                "all {logical_rules_loaded} loaded templates are concretely applicable \
                 ({direct} direct, {hash_atom_supported} via hash-atom variant expansion)"
            ),
        }
    });

    let overall = checks
        .iter()
        .fold(DoctorSeverity::Pass, |acc, c| acc.worse(c.severity));

    Ok(TemplateDoctorReport {
        templates_path: templates_path.to_string(),
        overall,
        checks,
    })
}

/// CLI wrapper around `build_template_doctor_report`, matching
/// `doctor_stock`'s output/exit-code contract exactly (0 PASS/WARN, 1 a
/// check FAILed, 2 invocation error) for consistency across `renkin
/// doctor` subcommands.
fn doctor_templates(args: &[String]) -> Result<()> {
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        eprintln!(
            "error: renkin doctor templates: unsupported --output {output_format:?} (only \
             human|json supported)"
        );
        std::process::exit(2);
    }

    let report = match build_template_doctor_report(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    };

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "renkin doctor templates: {} ({})",
            report.overall.label(),
            report.templates_path
        );
        for check in &report.checks {
            println!(
                "  [{}] {}: {}",
                check.severity.label(),
                check.name,
                check.message
            );
        }
    }

    std::process::exit(match report.overall {
        DoctorSeverity::Fail => 1,
        DoctorSeverity::Warn | DoctorSeverity::Pass => 0,
    });
}

fn load_prices(path: &str) -> Result<std::collections::HashMap<String, f64>> {
    let content = read_bounded_text_file(path, "building-block prices")?;
    Ok(content
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (smiles, price) = l.split_once(',')?;
            let price: f64 = price.trim().parse().ok()?;
            Some((smiles.trim().to_string(), price))
        })
        .collect())
}

#[cfg(test)]
mod evidence_cli_tests {
    use super::*;

    fn write_temp(name: &str, content: &str) -> String {
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_string()
    }

    fn read_output_rows(path: &str) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn evidence_match_preserves_jsonl_input_order() {
        let input = write_temp(
            "evidence_match_order_input.jsonl",
            concat!(
                r#"{"record_id": "zzz", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
                r#"{"record_id": "aaa", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
                r#"{"record_id": "mmm", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
            ),
        );
        let output = std::env::temp_dir()
            .join("evidence_match_order_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        evidence_match(&args).unwrap();

        let rows = read_output_rows(&output);
        let ids: Vec<&str> = rows
            .iter()
            .map(|r| r["record_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["zzz", "aaa", "mmm"]);

        std::fs::remove_file(&input).ok();
        std::fs::remove_file(&output).ok();
    }

    #[test]
    fn evidence_match_malformed_json_line_is_hard_error_with_line_number() {
        let input = write_temp(
            "evidence_match_malformed_json_input.jsonl",
            concat!(
                r#"{"record_id": "ok-1", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
                "{ this is not valid json",
                "\n",
            ),
        );
        let output = std::env::temp_dir()
            .join("evidence_match_malformed_json_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        let err = evidence_match(&args).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains(":2:"),
            "error should cite line 2: {message}"
        );
        assert!(!std::path::Path::new(&output).exists());

        std::fs::remove_file(&input).ok();
    }

    #[test]
    fn evidence_match_malformed_smiles_yields_invalid_input_without_aborting() {
        let input = write_temp(
            "evidence_match_malformed_smiles_input.jsonl",
            concat!(
                r#"{"record_id": "good", "target_smiles": "CC(=O)OCC", "precursor_smiles": ["CC(=O)O", "CCO"]}"#,
                "\n",
                r#"{"record_id": "bad-smiles", "target_smiles": "not(a smiles", "precursor_smiles": ["CCO"]}"#,
                "\n",
            ),
        );
        let output = std::env::temp_dir()
            .join("evidence_match_malformed_smiles_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        evidence_match(&args).unwrap();

        let rows = read_output_rows(&output);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["record_id"], "good");
        assert_eq!(rows[0]["status"], "unique");
        assert_eq!(rows[1]["record_id"], "bad-smiles");
        assert_eq!(rows[1]["status"], "invalid_input");

        std::fs::remove_file(&input).ok();
        std::fs::remove_file(&output).ok();
    }

    #[test]
    fn evidence_match_rejects_oversized_input_before_jsonl_parsing() {
        let input = write_temp("evidence_match_oversized_input.jsonl", "{}");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap();
        file.set_len(renkin::io_limits::MAX_TEXT_FILE_BYTES + 1)
            .unwrap();
        let output = std::env::temp_dir()
            .join("evidence_match_oversized_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        let err = evidence_match(&args).unwrap_err();
        assert!(format!("{err:#}").contains("resource_exhausted"));
        assert!(!std::path::Path::new(&output).exists());

        std::fs::remove_file(&input).ok();
    }

    #[test]
    fn evidence_validate_sidecar_ok_on_valid_file() {
        let path = write_temp(
            "evidence_validate_sidecar_valid.json",
            r#"{"schema_version": 2, "templates": {}}"#,
        );
        let args = vec!["--metadata".to_string(), path.clone()];
        assert!(evidence_validate_sidecar(&args).is_ok());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn evidence_validate_sidecar_errs_on_invalid_file() {
        let path = write_temp(
            "evidence_validate_sidecar_invalid.json",
            r#"{"schema_version": 99, "templates": {}}"#,
        );
        let args = vec!["--metadata".to_string(), path.clone()];
        assert!(evidence_validate_sidecar(&args).is_err());
        std::fs::remove_file(&path).ok();
    }
}

#[cfg(test)]
mod hash_atom_unsupported_report_tests {
    use super::*;

    fn rule(name: &str, smirks: &str) -> chem_env::RetroRule {
        chem_env::RetroRule {
            name: name.to_string(),
            template_id: chem_env::template_id_for_smirks(smirks),
            smirks: smirks.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn no_unsupported_templates_yields_empty_map() {
        let rules = vec![rule(
            "ester_cleavage",
            "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]",
        )];
        assert!(count_hash_atom_unsupported(&rules).is_empty());
    }

    #[test]
    fn inconsistent_element_is_classified_and_counted() {
        // Same atom-map number (1) resolves to carbon on the reactant side
        // and nitrogen on the product side -- internally inconsistent.
        let rules = vec![rule("bad", "[#6:1]>>[#7:1]")];
        let by_reason = count_hash_atom_unsupported(&rules);
        assert_eq!(by_reason.get("inconsistent_element"), Some(&1));
        assert_eq!(by_reason.values().sum::<usize>(), 1);
    }

    #[test]
    fn multiple_unsupported_rules_of_the_same_reason_accumulate() {
        let rules = vec![
            rule("bad1", "[#6:1]>>[#7:1]"),
            rule("bad2", "[#8:2]>>[#9:2]"),
            rule("ok", "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]"),
        ];
        let by_reason = count_hash_atom_unsupported(&rules);
        assert_eq!(by_reason.get("inconsistent_element"), Some(&2));
        assert_eq!(by_reason.values().sum::<usize>(), 2);
    }
}

#[cfg(test)]
mod stock_import_cli_tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "renkin_stock_import_cli_unit_{label}_{}_{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // ── write_two_artifacts_atomically ──────────────────────────────────

    #[test]
    fn atomic_write_rolls_back_output_when_second_rename_fails() {
        let dir = unique_temp_dir("atomicity");
        let path_a = dir.join("out.smi");
        // A pre-existing directory at path_b makes `fs::rename(tmp_b, path_b)`
        // fail deterministically (can't rename a file onto a directory).
        let path_b = dir.join("out.manifest.json");
        std::fs::create_dir_all(&path_b).unwrap();

        let result = write_two_artifacts_atomically(
            path_a.to_str().unwrap(),
            b"content-a",
            path_b.to_str().unwrap(),
            b"content-b",
        );
        assert!(result.is_err(), "{result:?}");
        assert!(
            !path_a.exists(),
            "output must be rolled back to 'did not exist' when the manifest rename fails \
             and output didn't exist before this call"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atomic_write_succeeds_when_both_renames_succeed() {
        let dir = unique_temp_dir("atomicity_ok");
        let path_a = dir.join("out.smi");
        let path_b = dir.join("out.manifest.json");
        write_two_artifacts_atomically(
            path_a.to_str().unwrap(),
            b"content-a",
            path_b.to_str().unwrap(),
            b"content-b",
        )
        .unwrap();
        assert_eq!(std::fs::read(&path_a).unwrap(), b"content-a");
        assert_eq!(std::fs::read(&path_b).unwrap(), b"content-b");
        // No leftover temp files.
        assert!(!dir.join("out.smi.stock-import-tmp").exists());
        assert!(!dir.join("out.manifest.json.stock-import-tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── build_stock_doctor_report ────────────────────────────────────────

    /// Writes a real stock/manifest pair (via the actual `import_stock`
    /// core, not hand-authored JSON) into a fresh temp dir and returns
    /// (stock_path, manifest_path, input_path, the manifest). Each
    /// "altered" test below tampers with the written files, not this
    /// helper's output, so the untampered baseline always matches what
    /// `stock_import` itself would really produce.
    fn setup_stock_and_manifest(
        dir: &std::path::Path,
        source_revision: Option<&str>,
        license: Option<&str>,
    ) -> (String, String, String, stock_import::StockManifest) {
        let input = "CCO ethanol\nCC(=O)O acetic\n";
        let input_path = dir.join("input.smi");
        std::fs::write(&input_path, input).unwrap();

        let options = stock_import::StockImportOptions {
            source_label: "unit-test".to_string(),
            source_revision: source_revision.map(str::to_string),
            license: license.map(str::to_string),
        };
        let (accepted, manifest) = stock_import::import_stock(input.as_bytes(), &options).unwrap();

        let stock_path = dir.join("stock.smi");
        let manifest_path = dir.join("stock.manifest.json");
        std::fs::write(&stock_path, stock_import::render_output(&accepted)).unwrap();
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        (
            stock_path.to_str().unwrap().to_string(),
            manifest_path.to_str().unwrap().to_string(),
            input_path.to_str().unwrap().to_string(),
            manifest,
        )
    }

    fn find_check<'a>(report: &'a StockDoctorReport, name: &str) -> &'a StockDoctorCheck {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no check named {name:?} in {report:?}"))
    }

    #[test]
    fn doctor_report_all_consistent_is_pass() {
        let dir = unique_temp_dir("all_consistent");
        let (stock_path, manifest_path, input_path, _) =
            setup_stock_and_manifest(&dir, Some("rev-1"), Some("CC0"));
        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
            "--input".to_string(),
            input_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Pass, "{report:?}");
        for check in &report.checks {
            assert_eq!(check.severity, DoctorSeverity::Pass, "{report:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_altered_stock_hash_is_fail() {
        let dir = unique_temp_dir("altered_hash");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut bytes = std::fs::read(&stock_path).unwrap();
        bytes.push(b'\n');
        std::fs::write(&stock_path, bytes).unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "output_hash").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_altered_manifest_counts_is_fail() {
        let dir = unique_temp_dir("altered_counts");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        value["input_rows"] = serde_json::json!(999);
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "manifest_arithmetic").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_normalization_mismatch_is_fail() {
        let dir = unique_temp_dir("norm_mismatch");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        let current = !value["normalization"]["remove_explicit_h"]
            .as_bool()
            .unwrap();
        value["normalization"]["remove_explicit_h"] = serde_json::json!(current);
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "normalization_contract").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_importer_version_difference_is_warn_only() {
        let dir = unique_temp_dir("version_diff");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        value["importer_version"] = serde_json::json!("0.0.1-fake");
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(
            find_check(&report, "importer_version").severity,
            DoctorSeverity::Warn,
            "{report:?}"
        );
        assert_eq!(
            report.overall,
            DoctorSeverity::Warn,
            "an importer_version-only difference must not escalate the overall verdict to \
             Fail: {report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_missing_revision_and_license_is_warn_only() {
        let dir = unique_temp_dir("missing_provenance");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        let check = find_check(&report, "source_provenance");
        assert_eq!(check.severity, DoctorSeverity::Warn, "{report:?}");
        assert!(check.message.contains("source_revision"), "{check:?}");
        assert!(check.message.contains("license"), "{check:?}");
        assert_eq!(
            report.overall,
            DoctorSeverity::Warn,
            "missing optional provenance must not escalate the overall verdict to Fail: \
             {report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_input_hash_mismatch_is_fail() {
        let dir = unique_temp_dir("input_hash_mismatch");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let wrong_input_path = dir.join("wrong_input.smi");
        std::fs::write(&wrong_input_path, "CCCC not the original input\n").unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
            "--input".to_string(),
            wrong_input_path.to_str().unwrap().to_string(),
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "input_hash").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_unsupported_schema_version_is_fail() {
        let dir = unique_temp_dir("bad_schema");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        value["schema_version"] = serde_json::json!(999);
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "schema_version").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_missing_required_flag_is_invocation_error() {
        let err =
            build_stock_doctor_report(&["--manifest".to_string(), "x".to_string()]).unwrap_err();
        assert!(format!("{err:#}").contains("--stock"), "{err:#}");
    }

    #[test]
    fn doctor_report_malformed_manifest_json_is_invocation_error() {
        let dir = unique_temp_dir("malformed_manifest");
        let (stock_path, _, _, _) = setup_stock_and_manifest(&dir, None, None);
        let manifest_path = dir.join("not_json.manifest.json");
        std::fs::write(&manifest_path, "not valid json").unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path.to_str().unwrap().to_string(),
        ];
        assert!(build_stock_doctor_report(&args).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn find_template_check<'a>(
        report: &'a TemplateDoctorReport,
        name: &str,
    ) -> &'a StockDoctorCheck {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no {name} check in {report:?}"))
    }

    #[test]
    fn template_doctor_pinned_source_and_all_applicable_is_pass() {
        let dir = unique_temp_dir("template_doctor_pass");
        let path = dir.join("templates.smi");
        std::fs::write(
            &path,
            "# Source: bisectgroup/USPTO_50K@08a575f0546b2be57242997fd45f684d6814d5a9\n\
             [C:1][OH:2]>>[C:1]=O\t5\n",
        )
        .unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Pass, "{report:?}");
        assert_eq!(
            find_template_check(&report, "source_header").severity,
            DoctorSeverity::Pass
        );
        assert_eq!(
            find_template_check(&report, "load_success").severity,
            DoctorSeverity::Pass
        );
        assert_eq!(
            find_template_check(&report, "concrete_application").severity,
            DoctorSeverity::Pass
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_unpinned_source_is_warn_not_fail() {
        let dir = unique_temp_dir("template_doctor_unpinned");
        let path = dir.join("templates.smi");
        std::fs::write(
            &path,
            "# Source: bisectgroup/USPTO_50K (train split)\n[C:1][OH:2]>>[C:1]=O\t5\n",
        )
        .unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Warn, "{report:?}");
        assert_eq!(
            find_template_check(&report, "source_header").severity,
            DoctorSeverity::Warn
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_missing_source_header_is_warn() {
        let dir = unique_temp_dir("template_doctor_no_header");
        let path = dir.join("templates.smi");
        std::fs::write(&path, "[C:1][OH:2]>>[C:1]=O\t5\n").unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(
            find_template_check(&report, "source_header").severity,
            DoctorSeverity::Warn
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_unparseable_line_is_warn_not_fail() {
        let dir = unique_temp_dir("template_doctor_rejected_line");
        let path = dir.join("templates.smi");
        std::fs::write(
            &path,
            "[C:1][OH:2]>>[C:1]=O\t5\nthis is not valid smirks at all\t1\n",
        )
        .unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(
            find_template_check(&report, "load_success").severity,
            DoctorSeverity::Warn,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_empty_file_is_fail() {
        let dir = unique_temp_dir("template_doctor_empty");
        let path = dir.join("templates.smi");
        std::fs::write(&path, "# Source: nothing here\n").unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_template_check(&report, "load_success").severity,
            DoctorSeverity::Fail
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_missing_required_flag_is_invocation_error() {
        let err = build_template_doctor_report(&[]).unwrap_err();
        assert!(format!("{err:#}").contains("--templates"));
    }

    #[test]
    fn template_doctor_missing_file_is_invocation_error() {
        let args = vec![
            "--templates".to_string(),
            "/nonexistent/path/templates.smi".to_string(),
        ];
        assert!(build_template_doctor_report(&args).is_err());
    }

    #[test]
    fn search_profile_metadata_serializes_effective_budget_contract() {
        let metadata = SearchProfileMetadata {
            schema_version: 1,
            name: "balanced".to_owned(),
            effective_search_mode: "recovery",
            baseline_depth: 5,
            baseline_beam_width: 100,
            recovery_depth: Some(6),
            recovery_beam_width: Some(200),
            recovery_timeout_secs: Some(15),
            beam_diversity_slots: 0,
            recovery_stage_policy: Some("native"),
        };

        let value = serde_json::to_value(metadata).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["name"], "balanced");
        assert_eq!(value["baseline_depth"], 5);
        assert_eq!(value["recovery_beam_width"], 200);
        assert_eq!(value["recovery_stage_policy"], "native");
    }
}
