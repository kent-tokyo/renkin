//! Ring-context guard resolution.

use super::args::SearchArgs;
use anyhow::Result;
use renkin::chem_env;
use renkin::io_limits::read_bounded_text_file;
use renkin::ring_context;

/// Resolve the ring-context guard for the loaded templates (Issue #72).
pub(crate) fn resolve_ring_context(
    args: &SearchArgs,
    rules: &[chem_env::RetroRule],
) -> Result<ring_context::RingContextConfig> {
    let SearchArgs {
        templates_path,
        ring_context_policy_arg,
        ring_context_sidecar_path,
        coverage_templates_path,
        recovery_coverage_tier_paths,
        ..
    } = args.clone();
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
        report_unguarded_extracted_templates(rules, ring_context_policy_arg.is_none());
    }

    Ok(ring_context_config)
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
pub(crate) fn report_unguarded_extracted_templates(
    rules: &[chem_env::RetroRule],
    policy_absent: bool,
) {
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
