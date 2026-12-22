//! Depth, recovery and element-mask resolution.

use super::args::SearchArgs;
use super::mode::SearchMode;
use super::output::SearchProfileMetadata;
use crate::cli::constraints::ConstraintSpec;
use anyhow::{Result, bail};
use renkin::chem_env;

/// Effective depth, recovery budgets and element masks, with `--constraints`
/// overriding the matching CLI flags.
pub(crate) struct Budgets {
    pub(crate) eff_depth: u32,
    pub(crate) recovery_depth: Option<u32>,
    pub(crate) recovery_beam_width: Option<usize>,
    pub(crate) recovery_timeout: Option<std::time::Duration>,
    pub(crate) recovery_stage_policy: renkin::recovery_mode::RecoveryStagePolicy,
    pub(crate) search_profile_metadata: Option<SearchProfileMetadata>,
    pub(crate) avoid_mask: u64,
    pub(crate) require_mask: u64,
}

pub(crate) fn resolve_budgets(
    args: &mut SearchArgs,
    search_mode: SearchMode,
    constraints: &ConstraintSpec,
    beam_diversity_slots: usize,
    requested_search_profile: Option<String>,
) -> Result<Budgets> {
    let SearchArgs {
        max_depth,
        beam_width,
        avoid_elements,
        require_elements,
        recovery_beam_width_arg,
        recovery_timeout_secs_arg,
        recovery_stage_policy_arg,
        recovery_depth_arg,
        ..
    } = args.clone();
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
        args.objectives_spec = obj.clone();
    }

    Ok(Budgets {
        eff_depth,
        recovery_depth,
        recovery_beam_width,
        recovery_timeout,
        recovery_stage_policy,
        search_profile_metadata,
        avoid_mask,
        require_mask,
    })
}
