//! Search-mode, search-profile and rule-set resolution.

use super::args::SearchArgs;
use anyhow::{Result, bail};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchMode {
    Standard,
    Coverage,
    Recovery,
}

/// Expand `--search-profile` defaults into `args`, then resolve `--search-mode`
/// and reject unsupported flag combinations before anything is loaded.
pub(crate) fn resolve_mode(args: &mut SearchArgs) -> Result<SearchMode> {
    // G5: named search profiles. The absent profile remains byte-for-byte
    // compatible with the historical CLI. Profiles only fill recovery
    // defaults; explicit low-level flags remain authoritative.
    if let Some(profile) = args.search_profile_arg.as_deref() {
        if !matches!(profile, "fast" | "balanced" | "deep") {
            bail!("invalid --search-profile '{profile}' (expected fast|balanced|deep)");
        }
        if args.search_mode_arg.is_some() {
            bail!("--search-profile cannot be combined with --search-mode");
        }
        match profile {
            "fast" => {}
            "balanced" | "deep" => {
                args.search_mode_arg = Some("recovery".to_owned());
                if args.beam_width == 0 {
                    // Recovery's diversity stage requires a bounded baseline
                    // beam. Keep the historical unlimited default untouched
                    // when no named profile was requested.
                    args.beam_width = 100;
                }
                if args.recovery_depth_arg.is_none() {
                    args.recovery_depth_arg = Some((args.max_depth + 1).to_string());
                }
                if args.recovery_beam_width_arg.is_none() {
                    let baseline_beam = if args.beam_width == 0 {
                        100
                    } else {
                        args.beam_width
                    };
                    let recovery_beam = if profile == "deep" {
                        baseline_beam.saturating_mul(2).max(200)
                    } else {
                        baseline_beam.max(200)
                    };
                    args.recovery_beam_width_arg = Some(recovery_beam.to_string());
                }
                if args.recovery_timeout_secs_arg.is_none() {
                    args.recovery_timeout_secs_arg =
                        // The balanced native arm caps tail latency at 15 s;
                        // deep keeps the larger recovery budget for coverage.
                        Some(if profile == "deep" { 120 } else { 15 }.to_string());
                }
                if args.beam_diversity_slots_arg.is_none() {
                    args.beam_diversity_slots_arg =
                        // Diversity selection is intentionally reserved for
                        // deep mode: on large template sets it is materially
                        // more expensive than the bounded beam retry itself.
                        Some(if profile == "deep" { 10 } else { 0 }.to_string());
                }
                if args.recovery_stage_policy_arg.is_none() {
                    args.recovery_stage_policy_arg = Some("native".to_owned());
                }
            }
            _ => unreachable!("profile validated above"),
        }
    }

    // Phase 41.18B: coverage mode. `args.search_mode_arg` absent or "standard"
    // is byte-for-byte the pre-existing path below -- this whole block is
    // additive. Resolved and validated here, before any of the env/rules/
    // scorer/ring-context loading below -- specifically so an unsupported
    // option combination (--bond-index / --scorer / an active
    // --ring-context-policy) is rejected by flag presence alone, before
    // this process attempts to load a real ONNX model or ring-context
    // sidecar file for a combination that's going to be rejected anyway.
    let search_mode = match args.search_mode_arg.as_deref() {
        None | Some("standard") => SearchMode::Standard,
        Some("coverage") => SearchMode::Coverage,
        Some("recovery") => SearchMode::Recovery,
        Some(other) => {
            bail!("invalid --search-mode '{other}' (expected standard|coverage|recovery)")
        }
    };
    match search_mode {
        SearchMode::Standard => {
            if args.coverage_templates_path.is_some() {
                bail!("--coverage-templates requires --search-mode coverage or recovery");
            }
            if args.coverage_timeout_secs_arg.is_some() {
                bail!("--coverage-timeout-secs requires --search-mode coverage or recovery");
            }
            if args.coverage_beam_width_arg.is_some() {
                bail!("--coverage-beam-width requires --search-mode coverage or recovery");
            }
            if args.recovery_depth_arg.is_some() {
                bail!("--recovery-depth requires --search-mode recovery");
            }
            if args.recovery_beam_width_arg.is_some() {
                bail!("--recovery-beam-width requires --search-mode recovery");
            }
            if args.recovery_timeout_secs_arg.is_some() {
                bail!("--recovery-timeout-secs requires --search-mode recovery");
            }
            if args.recovery_stage_policy_arg.is_some() {
                bail!("--recovery-stage-policy requires --search-mode recovery");
            }
            if !args.recovery_coverage_tier_paths.is_empty() {
                bail!("--recovery-coverage-tier requires --search-mode recovery");
            }
        }
        SearchMode::Coverage => {
            if args.recovery_depth_arg.is_some() {
                bail!("--recovery-depth requires --search-mode recovery");
            }
            if args.recovery_beam_width_arg.is_some() {
                bail!("--recovery-beam-width requires --search-mode recovery");
            }
            if args.recovery_timeout_secs_arg.is_some() {
                bail!("--recovery-timeout-secs requires --search-mode recovery");
            }
            if args.coverage_templates_path.is_none() {
                bail!("--search-mode coverage requires --coverage-templates <path>");
            }
            if !args.recovery_coverage_tier_paths.is_empty() {
                bail!("--recovery-coverage-tier requires --search-mode recovery");
            }
            if args.element_accounting_policy_arg.as_deref() == Some("retry-on-integrity-failure") {
                bail!(
                    "--element-accounting-policy retry-on-integrity-failure is currently \
                     supported only with --search-mode standard"
                );
            }
            if args.beam_diversity_policy_arg.as_deref() == Some("retry-on-beam-exhaustion") {
                bail!(
                    "--beam-diversity-policy retry-on-beam-exhaustion is currently \
                     supported only with --search-mode standard"
                );
            }
            let ring_context_policy_active = args
                .ring_context_policy_arg
                .as_deref()
                .is_some_and(|p| p != "disabled");
            #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
            let onnx_scorer_active = args.scorer_path.is_some();
            #[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
            let onnx_scorer_active = false;
            renkin::coverage_mode::validate_coverage_mode_flags(
                args.bond_index,
                ring_context_policy_active,
                onnx_scorer_active,
            )?;
        }
        SearchMode::Recovery => {
            if args
                .element_accounting_policy_arg
                .as_deref()
                .is_some_and(|p| p != "off")
            {
                bail!(
                    "--search-mode recovery orchestrates element accounting internally; \
                     do not combine it with --element-accounting-policy"
                );
            }
            if args
                .beam_diversity_policy_arg
                .as_deref()
                .is_some_and(|p| p != "off")
            {
                bail!(
                    "--search-mode recovery orchestrates beam diversity internally; \
                     use --beam-diversity-slots without --beam-diversity-policy"
                );
            }
            if args.coverage_templates_path.is_none()
                && args.recovery_coverage_tier_paths.is_empty()
                && (args.coverage_timeout_secs_arg.is_some()
                    || args.coverage_beam_width_arg.is_some())
            {
                bail!(
                    "--coverage-timeout-secs/--coverage-beam-width require \
                     a coverage tier in recovery mode"
                );
            }
            if args.coverage_templates_path.is_some()
                || !args.recovery_coverage_tier_paths.is_empty()
            {
                let ring_context_policy_active = args
                    .ring_context_policy_arg
                    .as_deref()
                    .is_some_and(|p| p != "disabled");
                #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
                let onnx_scorer_active = args.scorer_path.is_some();
                #[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
                let onnx_scorer_active = false;
                renkin::coverage_mode::validate_coverage_mode_flags(
                    args.bond_index,
                    ring_context_policy_active,
                    onnx_scorer_active,
                )?;
            }
        }
    }
    if args.max_expansions.is_some() && search_mode != SearchMode::Standard {
        bail!("--max-expansions applies to --search-mode standard only");
    }
    if args.max_tree_size.is_some() && search_mode != SearchMode::Standard {
        bail!("--max-tree-size applies to --search-mode standard only");
    }
    Ok(search_mode)
}

/// Apply `--rule-set`: it supplies the template file, its ring-context sidecar
/// and, by default, the conservative guard.
pub(crate) fn apply_rule_set(args: &mut SearchArgs) -> Result<()> {
    // `--rule-set <manifest.json>`: one template corpus plus the
    // ring-context sidecar generated for it, loaded as a single
    // hash-verified unit (issue #296 item 5). Every hash in the manifest is
    // re-checked against the files on disk, and the guard re-checks its own
    // invariants afterwards, so this adds no trust -- what it adds is that
    // a rule set extracted from the user's own data can carry its sidecar,
    // and therefore run guarded by default like the shipped corpus does.
    if let Some(ref manifest_path) = args.rule_set_path {
        if args.templates_path.is_some() || args.ring_context_sidecar_path.is_some() {
            bail!(
                "--rule-set already supplies the template file and its ring-context \
                 sidecar; pass --rule-set or --templates/--ring-context-sidecar, not both"
            );
        }
        let resolved = renkin::rule_set::load_rule_set_for_planning(manifest_path)?;
        eprintln!(
            "Loaded rule set '{}' from {manifest_path}",
            resolved.rule_set_id
        );
        args.templates_path = Some(resolved.templates_path.to_string_lossy().into_owned());
        args.ring_context_sidecar_path = resolved
            .ring_context_sidecar_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        // A rule set's `reranker` entry is provenance, not an input: the
        // reranker needs a frequency table too (`--reranker-freq-table`),
        // and loading half a pair would only degrade to legacy ordering
        // with a warning. So it is recorded and verified, never applied
        // implicitly.
        // Coverage tiers are excluded for the same reason the built-in
        // default excludes them: an active policy is rejected outright
        // there, so defaulting one on would turn a working run into an
        // error.
        let rule_set_coverage_tier_in_play =
            args.coverage_templates_path.is_some() || !args.recovery_coverage_tier_paths.is_empty();
        if args.ring_context_sidecar_path.is_some()
            && args.ring_context_policy_arg.is_none()
            && !rule_set_coverage_tier_in_play
        {
            args.ring_context_policy_arg = Some("conservative".to_string());
            eprintln!(
                "  ring-context guard: conservative (default), from this rule set's own \
                 sidecar -- pass --ring-context-policy disabled to turn it off"
            );
        }
    }
    Ok(())
}
