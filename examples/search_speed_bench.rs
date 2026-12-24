//! Fixed-corpus search speed benchmark with per-stage attribution.
//!
//! Runs `find_routes` over a fixed target list under one pinned config and
//! reports, per target and in aggregate: search wall time, expanded nodes,
//! pre/post-dedup candidate counts, the search's own opt-in stage timers
//! (`SearchConfig::timing_diagnostics`), a SHA-256 of the top-1 route, and --
//! when built with `--features perf-instrumentation` -- chematic's
//! `run_reactants` work counters plus RENKIN's split of `apply_retro` time
//! into reaction application vs. precursor post-processing.
//!
//! The top-1 route hashes make it a correctness check as much as a speed
//! one: two builds measured on the same inputs must print the same
//! `route_digest` or the change altered search results.
//!
//! Usage (the configuration used for the v1.0.13 -> v1.0.14 regression):
//!
//! ```text
//! RAYON_NUM_THREADS=1 cargo run --release --features perf-instrumentation \
//!   --example search_speed_bench -- \
//!   --targets data/comparison/sample_full_sorted.jsonl --limit 100 \
//!   --stock data/comparison/shared_stock/shared_stock.smi \
//!   --templates data/templates_extracted_500.smi \
//!   --depth 5 --beam-width 100 --max-expansions 20 --repeat 3
//! ```
//!
//! `--ring-context-policy disabled|conservative` (default `disabled`, the
//! v1.0.13 baseline) selects the ring-context guard; `conservative` loads the
//! built-in sidecar and is what users get by default with the shipped corpus.
//!
//! `--targets` accepts either a `.smi` file (first whitespace token per
//! line, `#` comments skipped) or a JSONL file with `canonical_smiles`.

use std::time::Instant;

use anyhow::{Context, Result, bail};
use renkin::chem_env::{ChemEnv, default_rules, load_rules_from_file};
use renkin::search::{SearchConfig, find_routes};
use sha2::{Digest, Sha256};

#[derive(Debug)]
struct Args {
    targets: String,
    stock: String,
    templates: Option<String>,
    limit: usize,
    depth: u32,
    beam_width: usize,
    max_expansions: Option<u64>,
    repeat: usize,
    per_target: bool,
    ring_context_policy: String,
}

fn parse_args() -> Result<Args> {
    let argv: Vec<String> = std::env::args().collect();
    let mut a = Args {
        targets: String::new(),
        stock: String::new(),
        templates: None,
        limit: usize::MAX,
        depth: 5,
        beam_width: 100,
        max_expansions: None,
        repeat: 1,
        per_target: false,
        ring_context_policy: "disabled".to_string(),
    };
    let mut i = 1;
    while i < argv.len() {
        let flag = argv[i].as_str();
        let mut value = || -> Result<String> {
            i += 1;
            argv.get(i)
                .cloned()
                .with_context(|| format!("{flag} requires a value"))
        };
        match flag {
            "--targets" => a.targets = value()?,
            "--stock" => a.stock = value()?,
            "--templates" => a.templates = Some(value()?),
            "--limit" => a.limit = value()?.parse()?,
            "--depth" => a.depth = value()?.parse()?,
            "--beam-width" => a.beam_width = value()?.parse()?,
            "--max-expansions" => a.max_expansions = Some(value()?.parse()?),
            "--repeat" => a.repeat = value()?.parse::<usize>()?.max(1),
            "--per-target" => a.per_target = true,
            "--ring-context-policy" => a.ring_context_policy = value()?,
            other => bail!("unknown argument {other:?}"),
        }
        i += 1;
    }
    if !matches!(a.ring_context_policy.as_str(), "disabled" | "conservative") {
        bail!("--ring-context-policy must be `disabled` or `conservative`");
    }
    if a.targets.is_empty() || a.stock.is_empty() {
        bail!("--targets and --stock are required");
    }
    Ok(a)
}

fn load_targets(path: &str, limit: usize) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let smiles = if line.starts_with('{') {
            let v: serde_json::Value = serde_json::from_str(line)?;
            v["canonical_smiles"]
                .as_str()
                .context("JSONL target row lacks canonical_smiles")?
                .to_string()
        } else {
            line.split_whitespace().next().unwrap_or(line).to_string()
        };
        out.push(smiles);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

#[cfg(feature = "perf-instrumentation")]
fn reset_counters() {
    chematic_rxn::perf_counters::reset();
    renkin::chem_env::reset_apply_retro_phase_nanos();
}
#[cfg(not(feature = "perf-instrumentation"))]
fn reset_counters() {}

#[cfg(feature = "perf-instrumentation")]
fn counters() -> serde_json::Value {
    let c = chematic_rxn::perf_counters::snapshot();
    let p = renkin::chem_env::apply_retro_phase_nanos();
    serde_json::json!({
        "run_reactants_calls": c.run_reactants_calls,
        "vf2_match_count": c.vf2_match_count,
        "build_product_calls": c.build_product_calls,
        "product_molecules_built": c.product_molecules_built,
        "apply_reaction_ns": p.reaction,
        "apply_postprocess_ns": p.postprocess,
        "apply_product_sets": p.product_sets,
        "apply_product_sets_unique": p.product_sets_unique,
    })
}
#[cfg(not(feature = "perf-instrumentation"))]
fn counters() -> serde_json::Value {
    serde_json::Value::Null
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    // Nearest-rank, matching the benchmark reports in docs/benchmark/.
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn add(sum: &mut serde_json::Value, v: &serde_json::Value) {
    if let (Some(s), Some(v)) = (sum.as_object_mut(), v.as_object()) {
        for (k, x) in v {
            let cur = s.get(k).and_then(|c| c.as_u64()).unwrap_or(0);
            s.insert(k.clone(), (cur + x.as_u64().unwrap_or(0)).into());
        }
    }
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let targets = load_targets(&args.targets, args.limit)?;
    let env = ChemEnv::load(&args.stock)?;
    let mut rules = default_rules();
    if let Some(path) = &args.templates {
        let extra = load_rules_from_file(path);
        if extra.is_empty() {
            bail!("loaded 0 templates from {path}");
        }
        rules.extend(extra);
    }
    // `conservative` is what the CLI selects by default for the shipped
    // template corpus (PR #298), so it is the configuration users actually
    // run. It needs the checked-in sidecar, which only matches the shipped
    // corpus: fail loudly rather than silently measuring `disabled`.
    let ring_context = match args.ring_context_policy.as_str() {
        "conservative" => {
            let path = args
                .templates
                .as_deref()
                .context("--ring-context-policy conservative requires --templates")?;
            let content =
                std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
            let guard = renkin::ring_context::RingContextGuard::load_builtin(&content)?
                .context("no built-in ring-context sidecar matches --templates")?;
            renkin::ring_context::RingContextConfig::Guarded {
                guard: std::sync::Arc::new(guard),
                policy: renkin::ring_context::ExtractedTemplateSafetyPolicy::CONSERVATIVE,
            }
        }
        _ => renkin::ring_context::RingContextConfig::Disabled,
    };
    let config = SearchConfig {
        max_depth: args.depth,
        max_routes: 1,
        beam_width: args.beam_width,
        max_expansions: args.max_expansions,
        timing_diagnostics: true,
        verbose: false,
        // Pinned (default `disabled`), not the library default: the ring-context gate changes which matches
        // survive, so a speed number measured under a different policy is not
        // comparable to the v1.0.13 baseline this bench exists to compare
        // against. Stated explicitly here so a future change of the *default*
        // policy cannot silently move the baseline.
        ring_context,
        ..Default::default()
    };

    // One warmup pass over the first target keeps lazy statics out of row 0.
    if let Some(first) = targets.first() {
        let _ = find_routes(first, &env, &rules, &config);
    }

    let mut best_ms = vec![f64::INFINITY; targets.len()];
    let mut rows: Vec<serde_json::Value> = vec![serde_json::Value::Null; targets.len()];
    let mut route_hasher = Sha256::new();
    for rep in 0..args.repeat {
        // Alternate direction between repeats so drift does not bias one end.
        let order: Vec<usize> = if rep % 2 == 0 {
            (0..targets.len()).collect()
        } else {
            (0..targets.len()).rev().collect()
        };
        for idx in order {
            let smiles = &targets[idx];
            reset_counters();
            let t0 = Instant::now();
            let outcome = find_routes(smiles, &env, &rules, &config);
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let perf = counters();
            best_ms[idx] = best_ms[idx].min(ms);
            if rep > 0 {
                continue;
            }
            rows[idx] = match outcome {
                Ok((routes, stats)) => {
                    let top = routes
                        .first()
                        .map(|r| serde_json::to_string(&r.steps).unwrap_or_default());
                    let solved = routes.first().is_some_and(|r| {
                        r.building_blocks
                            .iter()
                            .all(|bb| env.is_building_block_smiles(bb))
                    });
                    let digest = top
                        .as_deref()
                        .map(|t| renkin::sha256_hex(Sha256::digest(t.as_bytes())));
                    route_hasher.update(format!("{idx}:{}\n", top.as_deref().unwrap_or("-")));
                    let c = &stats.crowd_out;
                    serde_json::json!({
                        "index": idx,
                        "target": smiles,
                        "route_found": top.is_some(),
                        "all_leaves_in_stock": solved,
                        "top1_route_sha256": digest,
                        "nodes_expanded": stats.nodes_expanded,
                        "candidates_before_dedup": c.candidates_generated_before_dedup,
                        "candidates_after_dedup": c.candidates_after_cross_template_dedup,
                        "stage_us": {
                            "retro_expansion": c.retro_expansion_wall_time_us,
                            "retro_proposal": c.retro_proposal_wall_time_us,
                            "materialization": c.candidate_materialization_wall_time_us,
                            "precompute": c.candidate_precompute_wall_time_us,
                            "dedup": c.candidate_dedup_wall_time_us,
                            "postprocess": c.candidate_postprocess_wall_time_us,
                        },
                        "perf": perf,
                    })
                }
                Err(e) => {
                    serde_json::json!({"index": idx, "target": smiles, "error": e.to_string()})
                }
            };
        }
    }

    let mut sorted = best_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut stage_sum = serde_json::json!({});
    let mut perf_sum = serde_json::json!({});
    let (mut nodes, mut before, mut after, mut found, mut solved) = (0u64, 0u64, 0u64, 0, 0);
    for (row, ms) in rows.iter_mut().zip(&best_ms) {
        row["best_elapsed_ms"] = (*ms).into();
        nodes += row["nodes_expanded"].as_u64().unwrap_or(0);
        before += row["candidates_before_dedup"].as_u64().unwrap_or(0);
        after += row["candidates_after_dedup"].as_u64().unwrap_or(0);
        found += usize::from(row["route_found"].as_bool().unwrap_or(false));
        solved += usize::from(row["all_leaves_in_stock"].as_bool().unwrap_or(false));
        add(&mut stage_sum, &row["stage_us"]);
        add(&mut perf_sum, &row["perf"]);
        if args.per_target {
            println!("{row}");
        }
    }
    let summary = serde_json::json!({
        "targets": targets.len(),
        "repeat": args.repeat,
        "ring_context_policy": args.ring_context_policy,
        "threads": rayon::current_num_threads(),
        "p50_ms": percentile(&sorted, 0.50),
        "p95_ms": percentile(&sorted, 0.95),
        "total_ms": best_ms.iter().sum::<f64>(),
        "routes_found": found,
        "routes_all_leaves_in_stock": solved,
        "nodes_expanded": nodes,
        "candidates_before_dedup": before,
        "candidates_after_dedup": after,
        "stage_us": stage_sum,
        "perf": perf_sum,
        "route_digest": renkin::sha256_hex(route_hasher.finalize()),
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}
