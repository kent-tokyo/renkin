//! Flag parsing for the root search command.

use crate::cli::required_flag_value;
use anyhow::{Result, bail};

/// Raw values of the root search flags, before validation.
#[derive(Clone)]
pub(crate) struct SearchArgs {
    pub(crate) target: Option<String>,
    pub(crate) max_depth: u32,
    pub(crate) bb_path: Option<String>,
    pub(crate) templates_path: Option<String>,
    pub(crate) template_policy_manifest_path: Option<String>,
    pub(crate) template_policy_artifact_path: Option<String>,
    pub(crate) value_model_manifest_path: Option<String>,
    pub(crate) value_model_artifact_path: Option<String>,
    pub(crate) retro_generator_manifest_path: Option<String>,
    pub(crate) retro_generator_artifact_path: Option<String>,
    pub(crate) retro_generator_slots_arg: Option<String>,
    pub(crate) template_metadata_path: Option<String>,
    pub(crate) top_templates: Option<usize>,
    pub(crate) max_routes: usize,
    pub(crate) beam_width: usize,
    pub(crate) search_strategy_arg: Option<String>,
    pub(crate) format: String,
    pub(crate) avoid_elements: String,
    pub(crate) require_elements: String,
    pub(crate) verbose: bool,
    pub(crate) search_diagnostics: bool,
    pub(crate) candidate_trace_limit: Option<usize>,
    pub(crate) bond_index: bool,
    pub(crate) bb_prices_path: Option<String>,
    pub(crate) stock_path: Option<String>,
    pub(crate) stock_add_default: bool,
    pub(crate) objectives_spec: String,
    pub(crate) constraints_path: Option<String>,
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    pub(crate) scorer_path: Option<String>,
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    pub(crate) scorer_ordering_only: bool,
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    pub(crate) scorer_ordering_blend: f64,
    pub(crate) ring_context_policy_arg: Option<String>,
    pub(crate) ring_context_sidecar_path: Option<String>,
    pub(crate) rule_set_path: Option<String>,
    pub(crate) spectator_bond_policy_arg: Option<String>,
    pub(crate) element_accounting_policy_arg: Option<String>,
    pub(crate) beam_diversity_policy_arg: Option<String>,
    pub(crate) beam_diversity_slots_arg: Option<String>,
    pub(crate) recovery_beam_width_arg: Option<String>,
    pub(crate) recovery_timeout_secs_arg: Option<String>,
    pub(crate) recovery_stage_policy_arg: Option<String>,
    pub(crate) reranker_model_path: Option<String>,
    pub(crate) reranker_freq_table_path: Option<String>,
    pub(crate) downstream_selector: bool,
    pub(crate) search_mode_arg: Option<String>,
    pub(crate) coverage_templates_path: Option<String>,
    pub(crate) recovery_coverage_tier_paths: Vec<String>,
    pub(crate) coverage_timeout_secs_arg: Option<String>,
    pub(crate) coverage_beam_width_arg: Option<String>,
    pub(crate) recovery_depth_arg: Option<String>,
    pub(crate) search_profile_arg: Option<String>,
    pub(crate) time_limit_secs_arg: Option<String>,
    pub(crate) max_expansions: Option<u64>,
    pub(crate) first_route_stats: bool,
    pub(crate) ban_molecules_path: Option<String>,
    pub(crate) ban_smiles_arg: Option<String>,
    pub(crate) max_bb_price: Option<f64>,
    pub(crate) route_diversity: bool,
    pub(crate) max_branching: Option<usize>,
    pub(crate) small_molecule_terminal: Option<usize>,
    pub(crate) max_tree_size: Option<u64>,
    pub(crate) search_stats: bool,
    pub(crate) priority_templates_path: Option<String>,
    pub(crate) priority_rules_arg: Option<String>,
    pub(crate) diversity_radius: f64,
    pub(crate) exclude_target_from_stock: bool,
    pub(crate) cluster: bool,
    pub(crate) n_clusters: Option<usize>,
    pub(crate) max_clusters: usize,
}

impl Default for SearchArgs {
    fn default() -> Self {
        Self {
            target: None,
            max_depth: 5,
            bb_path: None,
            templates_path: None,
            template_policy_manifest_path: None,
            template_policy_artifact_path: None,
            value_model_manifest_path: None,
            value_model_artifact_path: None,
            retro_generator_manifest_path: None,
            retro_generator_artifact_path: None,
            retro_generator_slots_arg: None,
            template_metadata_path: None,
            top_templates: None,
            max_routes: 5,
            beam_width: 0,
            search_strategy_arg: None,
            format: "json".to_string(),
            avoid_elements: String::new(),
            require_elements: String::new(),
            verbose: false,
            search_diagnostics: false,
            candidate_trace_limit: None,
            bond_index: false,
            bb_prices_path: None,
            stock_path: None,
            stock_add_default: false,
            objectives_spec: "cost:min,success_probability:max,steps:min".to_string(),
            constraints_path: None,
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            scorer_path: None,
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            scorer_ordering_only: false,
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            scorer_ordering_blend: 1.0_f64,
            ring_context_policy_arg: None,
            ring_context_sidecar_path: None,
            rule_set_path: None,
            spectator_bond_policy_arg: None,
            element_accounting_policy_arg: None,
            beam_diversity_policy_arg: None,
            beam_diversity_slots_arg: None,
            recovery_beam_width_arg: None,
            recovery_timeout_secs_arg: None,
            recovery_stage_policy_arg: None,
            reranker_model_path: None,
            reranker_freq_table_path: None,
            downstream_selector: false,
            search_mode_arg: None,
            coverage_templates_path: None,
            recovery_coverage_tier_paths: Vec::new(),
            coverage_timeout_secs_arg: None,
            coverage_beam_width_arg: None,
            recovery_depth_arg: None,
            search_profile_arg: None,
            time_limit_secs_arg: None,
            max_expansions: None,
            first_route_stats: false,
            ban_molecules_path: None,
            ban_smiles_arg: None,
            max_bb_price: None,
            route_diversity: false,
            max_branching: None,
            small_molecule_terminal: None,
            max_tree_size: None,
            search_stats: false,
            priority_templates_path: None,
            priority_rules_arg: None,
            diversity_radius: renkin::diversity::DEFAULT_PACKING_RADIUS,
            exclude_target_from_stock: false,
            cluster: false,
            n_clusters: None,
            max_clusters: 5,
        }
    }
}

impl SearchArgs {
    /// Parse the root search flags. Returns the arguments together with the
    /// required target after the flag-only format checks have passed.
    pub(crate) fn parse(args: &[String]) -> Result<(Self, String)> {
        let mut parsed = SearchArgs::default();

        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--target" | "-t" => {
                    parsed.target = Some(required_flag_value(args, &mut i, "--target")?.to_owned());
                }
                "--depth" | "-d" => {
                    let value = required_flag_value(args, &mut i, "--depth")?;
                    parsed.max_depth = value.parse().map_err(|_| {
                        anyhow::anyhow!(
                            "--depth value must be a non-negative integer, got {value:?}"
                        )
                    })?;
                }
                "--building-blocks" | "-b" => {
                    parsed.bb_path =
                        Some(required_flag_value(args, &mut i, "--building-blocks")?.to_owned());
                }
                "--templates" => {
                    parsed.templates_path =
                        Some(required_flag_value(args, &mut i, "--templates")?.to_owned());
                }
                "--template-policy-manifest" => {
                    parsed.template_policy_manifest_path = Some(
                        required_flag_value(args, &mut i, "--template-policy-manifest")?.to_owned(),
                    );
                }
                "--template-policy-artifact" => {
                    parsed.template_policy_artifact_path = Some(
                        required_flag_value(args, &mut i, "--template-policy-artifact")?.to_owned(),
                    );
                }
                "--value-model-manifest" => {
                    parsed.value_model_manifest_path = Some(
                        required_flag_value(args, &mut i, "--value-model-manifest")?.to_owned(),
                    );
                }
                "--value-model-artifact" => {
                    parsed.value_model_artifact_path = Some(
                        required_flag_value(args, &mut i, "--value-model-artifact")?.to_owned(),
                    );
                }
                "--retro-generator-manifest" => {
                    parsed.retro_generator_manifest_path = Some(
                        required_flag_value(args, &mut i, "--retro-generator-manifest")?.to_owned(),
                    );
                }
                "--retro-generator-artifact" => {
                    parsed.retro_generator_artifact_path = Some(
                        required_flag_value(args, &mut i, "--retro-generator-artifact")?.to_owned(),
                    );
                }
                "--retro-generator-slots" => {
                    parsed.retro_generator_slots_arg = Some(
                        required_flag_value(args, &mut i, "--retro-generator-slots")?.to_owned(),
                    );
                }
                "--template-metadata" => {
                    parsed.template_metadata_path =
                        Some(required_flag_value(args, &mut i, "--template-metadata")?.to_owned());
                }
                "--top-templates" => {
                    let value = required_flag_value(args, &mut i, "--top-templates")?;
                    parsed.top_templates = Some(value.parse().map_err(|_| {
                        anyhow::anyhow!(
                            "--top-templates value must be a non-negative integer, got {value:?}"
                        )
                    })?);
                }
                "--max-routes" | "-n" => {
                    let value = required_flag_value(args, &mut i, "--max-routes")?;
                    parsed.max_routes = value.parse().map_err(|_| {
                        anyhow::anyhow!(
                            "--max-routes value must be a non-negative integer, got {value:?}"
                        )
                    })?;
                }
                "--beam-width" | "-w" => {
                    let value = required_flag_value(args, &mut i, "--beam-width")?;
                    parsed.beam_width = value.parse().map_err(|_| {
                        anyhow::anyhow!(
                            "--beam-width value must be a non-negative integer, got {value:?}"
                        )
                    })?;
                }
                "--search-strategy" => {
                    parsed.search_strategy_arg =
                        Some(required_flag_value(args, &mut i, "--search-strategy")?.to_owned());
                }
                "--format" | "-f" => {
                    parsed.format = required_flag_value(args, &mut i, "--format")?.to_owned();
                }
                "--avoid-elements" | "-e" => {
                    parsed.avoid_elements =
                        required_flag_value(args, &mut i, "--avoid-elements")?.to_owned();
                }
                "--require-elements" | "-r" => {
                    parsed.require_elements =
                        required_flag_value(args, &mut i, "--require-elements")?.to_owned();
                }
                "--verbose" | "-v" => {
                    parsed.verbose = true;
                }
                "--search-diagnostics" => {
                    parsed.search_diagnostics = true;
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
                    parsed.candidate_trace_limit = Some(n);
                    // Self-sufficient: requesting a trace implies wanting to see
                    // it, without also having to remember --search-diagnostics.
                    parsed.search_diagnostics = true;
                }
                "--bond-index" => {
                    parsed.bond_index = true;
                }
                "--time-limit-secs" => {
                    parsed.time_limit_secs_arg =
                        Some(required_flag_value(args, &mut i, "--time-limit-secs")?.to_owned());
                }
                "--exclude-target-from-stock" => {
                    parsed.exclude_target_from_stock = true;
                }
                "--max-expansions" => {
                    let raw = required_flag_value(args, &mut i, "--max-expansions")?;
                    let n: u64 = raw.parse().map_err(|_| {
                        anyhow::anyhow!("--max-expansions must be a positive integer, got {raw:?}")
                    })?;
                    if n == 0 {
                        bail!("--max-expansions must be a positive integer (got 0)");
                    }
                    parsed.max_expansions = Some(n);
                }
                "--first-route-stats" => {
                    parsed.first_route_stats = true;
                }
                "--search-stats" => {
                    parsed.search_stats = true;
                }
                "--max-tree-size" => {
                    let raw = required_flag_value(args, &mut i, "--max-tree-size")?;
                    let n: u64 = raw.parse().map_err(|_| {
                        anyhow::anyhow!("--max-tree-size must be a positive integer, got {raw:?}")
                    })?;
                    if n == 0 {
                        bail!("--max-tree-size must be a positive integer (got 0)");
                    }
                    parsed.max_tree_size = Some(n);
                }
                "--priority-templates" => {
                    parsed.priority_templates_path =
                        Some(required_flag_value(args, &mut i, "--priority-templates")?.to_owned());
                }
                "--priority-rules" => {
                    parsed.priority_rules_arg =
                        Some(required_flag_value(args, &mut i, "--priority-rules")?.to_owned());
                }
                "--small-molecule-terminal" => {
                    let raw = required_flag_value(args, &mut i, "--small-molecule-terminal")?;
                    parsed.small_molecule_terminal = Some(raw.parse().map_err(|_| {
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
                    parsed.max_branching = Some(n);
                }
                "--route-diversity" => {
                    parsed.route_diversity = true;
                }
                "--diversity-radius" => {
                    let raw = required_flag_value(args, &mut i, "--diversity-radius")?;
                    let radius: f64 = raw.parse().map_err(|_| {
                        anyhow::anyhow!("--diversity-radius must be a number in [0,1), got {raw:?}")
                    })?;
                    if !(0.0..1.0).contains(&radius) {
                        bail!("--diversity-radius must be a number in [0,1) (got {raw})");
                    }
                    parsed.diversity_radius = radius;
                    parsed.route_diversity = true;
                }
                "--ban-molecules" => {
                    parsed.ban_molecules_path =
                        Some(required_flag_value(args, &mut i, "--ban-molecules")?.to_owned());
                }
                "--ban-smiles" => {
                    parsed.ban_smiles_arg =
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
                    parsed.max_bb_price = Some(price);
                }
                "--cluster" => {
                    parsed.cluster = true;
                }
                "--n-clusters" => {
                    let raw = required_flag_value(args, &mut i, "--n-clusters")?;
                    let k: usize = raw.parse().map_err(|_| {
                        anyhow::anyhow!("--n-clusters must be a positive integer, got {raw:?}")
                    })?;
                    if k == 0 {
                        bail!("--n-clusters must be a positive integer (got 0)");
                    }
                    parsed.n_clusters = Some(k);
                    parsed.cluster = true;
                }
                "--max-clusters" => {
                    let raw = required_flag_value(args, &mut i, "--max-clusters")?;
                    parsed.max_clusters = raw.parse().map_err(|_| {
                        anyhow::anyhow!("--max-clusters must be an integer >= 2, got {raw:?}")
                    })?;
                    if parsed.max_clusters < 2 {
                        bail!(
                            "--max-clusters must be an integer >= 2 (got {})",
                            parsed.max_clusters
                        );
                    }
                    parsed.cluster = true;
                }
                "--speed-profile" => {
                    // Explicit speed arm: keep the legacy default unchanged,
                    // while enabling the applicability index for users who
                    // accept its measured parsed.target-dependent trade-off.
                    parsed.bond_index = true;
                }
                "--ring-context-policy" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!(
                            "--ring-context-policy requires a value \
                         (disabled|audit-only|conservative|ring-only|element-only)"
                        );
                    };
                    parsed.ring_context_policy_arg = Some(v.clone());
                }
                "--ring-context-sidecar" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--ring-context-sidecar requires a <path> value");
                    };
                    parsed.ring_context_sidecar_path = Some(v.clone());
                }
                "--rule-set" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--rule-set requires a <manifest.json> path");
                    };
                    parsed.rule_set_path = Some(v.clone());
                }
                "--spectator-bond-policy" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!(
                            "--spectator-bond-policy requires a value (off|diagnostics-only|gated)"
                        );
                    };
                    parsed.spectator_bond_policy_arg = Some(v.clone());
                }
                "--element-accounting-policy" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!(
                            "--element-accounting-policy requires a value \
                         (off|diagnostics-only|gated|retry-on-integrity-failure)"
                        );
                    };
                    parsed.element_accounting_policy_arg = Some(v.clone());
                }
                "--beam-diversity-policy" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!(
                            "--beam-diversity-policy requires a value (off|diagnostics-only|active|adaptive)"
                        );
                    };
                    parsed.beam_diversity_policy_arg = Some(v.clone());
                }
                "--beam-diversity-slots" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--beam-diversity-slots requires a <N> value");
                    };
                    parsed.beam_diversity_slots_arg = Some(v.clone());
                }
                "--reranker-model" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--reranker-model requires a <path> value");
                    };
                    parsed.reranker_model_path = Some(v.clone());
                }
                "--reranker-freq-table" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--reranker-freq-table requires a <path> value");
                    };
                    parsed.reranker_freq_table_path = Some(v.clone());
                }
                "--downstream-selector" => {
                    parsed.downstream_selector = true;
                }
                "--search-mode" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--search-mode requires a <standard|coverage|recovery> value");
                    };
                    parsed.search_mode_arg = Some(v.clone());
                }
                "--search-profile" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--search-profile requires a <fast|balanced|deep> value");
                    };
                    parsed.search_profile_arg = Some(v.clone());
                }
                "--coverage-templates" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--coverage-templates requires a <path> value");
                    };
                    parsed.coverage_templates_path = Some(v.clone());
                }
                "--recovery-coverage-tier" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--recovery-coverage-tier requires a <path> value");
                    };
                    parsed.recovery_coverage_tier_paths.push(v.clone());
                }
                "--coverage-timeout-secs" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--coverage-timeout-secs requires an <N> value");
                    };
                    parsed.coverage_timeout_secs_arg = Some(v.clone());
                }
                "--coverage-beam-width" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--coverage-beam-width requires an <N> value");
                    };
                    parsed.coverage_beam_width_arg = Some(v.clone());
                }
                "--recovery-depth" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--recovery-depth requires an <N> value");
                    };
                    parsed.recovery_depth_arg = Some(v.clone());
                }
                "--recovery-beam-width" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--recovery-beam-width requires an <N> value");
                    };
                    parsed.recovery_beam_width_arg = Some(v.clone());
                }
                "--recovery-timeout-secs" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--recovery-timeout-secs requires an <N> value");
                    };
                    parsed.recovery_timeout_secs_arg = Some(v.clone());
                }
                "--recovery-stage-policy" => {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        bail!("--recovery-stage-policy requires a <full|native> value");
                    };
                    parsed.recovery_stage_policy_arg = Some(v.clone());
                }
                "--bb-prices" => {
                    parsed.bb_prices_path =
                        Some(required_flag_value(args, &mut i, "--bb-prices")?.to_owned());
                }
                "--stock" => {
                    parsed.stock_path =
                        Some(required_flag_value(args, &mut i, "--stock")?.to_owned());
                }
                "--stock-add-default" => {
                    parsed.stock_add_default = true;
                }
                "--objectives" => {
                    parsed.objectives_spec =
                        required_flag_value(args, &mut i, "--objectives")?.to_owned();
                }
                "--constraints" => {
                    parsed.constraints_path =
                        Some(required_flag_value(args, &mut i, "--constraints")?.to_owned());
                }
                #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
                "--scorer" => {
                    parsed.scorer_path =
                        Some(required_flag_value(args, &mut i, "--scorer")?.to_owned());
                }
                #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
                "--scorer-ordering-only" => {
                    parsed.scorer_ordering_only = true;
                }
                #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
                "--scorer-ordering-blend" => {
                    let value = required_flag_value(args, &mut i, "--scorer-ordering-blend")?;
                    parsed.scorer_ordering_blend = value.parse::<f64>().map_err(|_| {
                        anyhow::anyhow!("--scorer-ordering-blend must be a number in [0,1]")
                    })?;
                    if !parsed.scorer_ordering_blend.is_finite()
                        || !(0.0..=1.0).contains(&parsed.scorer_ordering_blend)
                    {
                        bail!("--scorer-ordering-blend must be a number in [0,1]");
                    }
                }
                other => bail!("unknown option {other:?}"),
            }
            i += 1;
        }

        let Some(target_smiles) = parsed.target.clone() else {
            bail!(
                "Usage: renkin --target <SMILES> [--depth <N>] [--max-routes <N>] \
             [--beam-width <N>] [--building-blocks <path>] [--templates <path>] \
             [--format json|tree|mermaid]\n\
             \n\
             Options:\n  \
             --target / -t      Target molecule SMILES\n  \
             --depth  / -d      Max retrosynthesis depth (default: 5)\n  \
             --max-routes / -n  Max routes to return (default: 5)\n  \
             --beam-width / -w  Beam search width, 0 = unlimited A* (default: 0). \
             Prefer a bounded beam (100 is a good start) or --search-profile balanced: \
             measured on 100 USPTO targets, the unlimited default did 64x the frontier \
             expansions and took 11x the wall time to return the same routes for the \
             same targets\n  \
             --search-strategy <a_star|beam>  Assert which frontier discipline this run \
             uses; must agree with --beam-width (0 = a_star, >0 = beam). The same name \
             search_stats.strategy reports; a-star is accepted as an alias. Reporting and \
             validation only -- it never changes which strategy runs\n  \
             --building-blocks  Path to .smi file of commercial starting materials\n  \
             --stock <path>     Stock CSV, or a .smi/.rstock streamed at load (million-row \
             vendor stocks: ~190 s to load 9.5M rows, so compile to .rstock; no prices); REPLACES the default building blocks \
             (the embedded data/building_blocks.smi) and --building-blocks. A large vendor sample alone \
             can lose targets the default stock solves; add --stock-add-default to merge\n  \
             --stock-add-default  Union the default building blocks (or --building-blocks \
             when given) into --stock instead of replacing them; requires --stock\n  \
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
             --ring-context-policy <policy>  disabled | audit-only | conservative | \
             ring-only | element-only. Default: conservative when --templates is the shipped \
             corpus (built-in sidecar), otherwise disabled with a stderr warning\n  \
             --rule-set <manifest.json>      Template corpus + its ring-context sidecar as one \
                                             hash-verified unit (scripts/build_rule_set_manifest.py); \
                                             mutually exclusive with --templates/--ring-context-sidecar\n    \
             --ring-context-sidecar <path>   Ring-context metadata JSON for the exact --templates \
             file; optional for the shipped corpus, required otherwise unless policy is \
             disabled\n  \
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
            parsed.format.as_str(),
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
                "unsupported --format {:?} (expected json|tree|mermaid|explain|compare|table|compare-json|pareto|aizynth|synplanner|html)",
                parsed.format
            );
        }

        if parsed.route_diversity && parsed.format != "json" {
            bail!("--route-diversity/--diversity-radius require --format json");
        }
        if parsed.cluster && parsed.format != "json" {
            bail!("--cluster/--n-clusters/--max-clusters require --format json");
        }

        Ok((parsed, target_smiles))
    }
}
