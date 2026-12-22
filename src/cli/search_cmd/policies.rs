//! Policy flag parsing and constraint loading.

use super::args::SearchArgs;
use crate::cli::constraints::ConstraintSpec;
use anyhow::{Context, Result, bail};
use renkin::io_limits::read_bounded_text_file;
use renkin::search;

/// Search policies, retry arms and `--constraints`.
pub(crate) struct Policies {
    pub(crate) spectator_bond_policy: renkin::spectator_bond::SpectatorBondPolicy,
    pub(crate) element_accounting_retry: bool,
    pub(crate) beam_diversity_retry: bool,
    pub(crate) element_accounting_policy: search::ElementAccountingGatePolicy,
    pub(crate) beam_diversity_policy: search::BeamDiversityPolicy,
    pub(crate) beam_diversity_slots: usize,
    pub(crate) retro_generator_slots: usize,
    pub(crate) constraints: ConstraintSpec,
}

pub(crate) fn resolve_policies(args: &SearchArgs) -> Result<Policies> {
    let SearchArgs {
        retro_generator_slots_arg,
        beam_width,
        search_strategy_arg,
        format: _,
        constraints_path,
        spectator_bond_policy_arg,
        element_accounting_policy_arg,
        beam_diversity_policy_arg,
        beam_diversity_slots_arg,
        ..
    } = args.clone();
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
    // The canonical name is `a_star`, the spelling `search_stats.strategy`,
    // `renkin capabilities` and the MCP contract report, so a value read
    // from any output can be passed straight back. `a-star` is still
    // accepted as an alias.
    match search_strategy_arg.as_deref() {
        None => {}
        Some("a_star" | "a-star") if beam_width != 0 => {
            bail!(
                "--search-strategy a_star requires --beam-width 0 (got {beam_width}); \
                 a positive width is the beam strategy"
            );
        }
        Some("beam") if beam_width == 0 => {
            bail!(
                "--search-strategy beam requires --beam-width > 0; 0 is the unlimited \
                 A* frontier"
            );
        }
        Some("a_star" | "a-star" | "beam") => {}
        Some(other) => bail!("--search-strategy must be a_star or beam, got {other:?}"),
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

    Ok(Policies {
        spectator_bond_policy,
        element_accounting_retry,
        beam_diversity_retry,
        element_accounting_policy,
        beam_diversity_policy,
        beam_diversity_slots,
        retro_generator_slots,
        constraints,
    })
}
