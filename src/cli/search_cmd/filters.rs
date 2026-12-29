//! Priority, ban-list and time-budget flags.

use super::args::SearchArgs;
use super::mode::SearchMode;
use anyhow::{Result, bail};
use renkin::io_limits::read_bounded_text_file;
use renkin::search;

/// Validated per-run limits and candidate filters.
pub(crate) struct Filters {
    pub(crate) priority_templates: Option<std::collections::HashSet<String>>,
    pub(crate) banned_molecules: Option<std::collections::HashSet<String>>,
    pub(crate) time_limit: Option<std::time::Duration>,
    pub(crate) coverage_timeout: Option<std::time::Duration>,
    pub(crate) coverage_beam_width: Option<usize>,
}

pub(crate) fn resolve_filters(
    args: &SearchArgs,
    target_smiles: &str,
    search_mode: SearchMode,
) -> Result<Filters> {
    let SearchArgs {
        stock_path,
        stock_add_default,
        coverage_timeout_secs_arg,
        coverage_beam_width_arg,
        time_limit_secs_arg,
        ban_molecules_path,
        ban_smiles_arg,
        max_bb_price,
        priority_templates_path,
        priority_rules_arg,
        ..
    } = args.clone();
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
    if stock_add_default && stock_path.is_none() {
        bail!(
            "--stock-add-default requires --stock <path> (it merges the default building blocks into that stock)"
        );
    }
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
            let target_key = search::banned_molecule_set([target_smiles])?;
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

    Ok(Filters {
        priority_templates,
        banned_molecules,
        time_limit,
        coverage_timeout,
        coverage_beam_width,
    })
}
