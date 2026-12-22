//! Template file loading and validation.

use super::*;

/// Map comma-separated element symbols (e.g. `"Br,I"`) to the same bitmask
/// format as `RetroRule::required_elements`.  Unknown symbols are silently skipped.
pub const MAX_ELEMENT_FILTER_BYTES: usize = 256;

/// Validate an externally supplied comma-separated element filter before it is
/// converted to a bitmask. The legacy mask helper below intentionally remains
/// permissive for internal callers and compatibility; public boundaries should
/// call this function first so malformed filters cannot silently become a
/// different search request.
pub fn validate_element_symbols(name: &str, csv: &str) -> Result<()> {
    if csv.len() > MAX_ELEMENT_FILTER_BYTES {
        bail!("resource_exhausted: {name} exceeds {MAX_ELEMENT_FILTER_BYTES} bytes");
    }
    if csv.trim().is_empty() {
        return Ok(());
    }
    for symbol in csv.split(',') {
        let symbol = symbol.trim();
        if !matches!(
            symbol,
            "H" | "B" | "C" | "N" | "O" | "F" | "Si" | "P" | "S" | "Cl" | "Br" | "I"
        ) {
            bail!("invalid_input: {name} contains unknown element {symbol:?}");
        }
    }
    Ok(())
}

pub fn elem_symbols_to_mask(csv: &str) -> u64 {
    let mut mask = 0u64;
    for sym in csv.split(',') {
        let n: Option<u32> = match sym.trim() {
            "H" => Some(1),
            "B" => Some(5),
            "C" => Some(6),
            "N" => Some(7),
            "O" => Some(8),
            "F" => Some(9),
            "Si" => Some(14),
            "P" => Some(15),
            "S" => Some(16),
            "Cl" => Some(17),
            "Br" => Some(35),
            "I" => Some(53),
            _ => None,
        };
        if let Some(n) = n {
            mask |= 1u64 << n;
        }
    }
    mask
}

/// Keep only the `k` highest-weight (most frequent) templates.
/// Used by `--top-templates N` to trade a little recall for speed and less noise.
/// Hand-crafted rules are loaded separately and are never passed here.
pub fn top_templates_by_weight(mut rules: Vec<RetroRule>, k: usize) -> Vec<RetroRule> {
    if rules.len() <= k {
        return rules;
    }
    rules.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    rules.truncate(k);
    rules
}

/// Limits for explicitly supplied template bundles. The legacy optional
/// loader below intentionally keeps its warning-and-empty behavior, while
/// CLI/Python/coverage/forward entry points call this preflight first so a
/// malformed or oversized bundle cannot silently become an empty rule set.
pub const MAX_TEMPLATE_FILE_BYTES: u64 = 64 * 1024 * 1024;

pub const MAX_TEMPLATE_LINES: usize = 200_000;

pub const MAX_TEMPLATE_LINE_BYTES: usize = 64 * 1024;

/// Parse the optional frequency column shared by the template loader and its
/// public preflight. A missing or blank value retains the long-standing
/// default count of one; a present malformed, non-finite, or negative value
/// is never silently converted into a different ranking weight.
pub(super) fn parse_template_count(value: Option<&str>) -> Result<f64> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(1.0);
    };
    let count: f64 = value
        .parse()
        .with_context(|| format!("template frequency {value:?} is not a number"))?;
    if !count.is_finite() || count < 0.0 {
        bail!("template frequency {value:?} must be a finite non-negative number");
    }
    Ok(count)
}

/// Validate the stable two-column template wire format without judging its
/// chemistry. `template doctor` deliberately retains responsibility for
/// reporting malformed SMIRKS as warnings; this parser only prevents a
/// frequency typo from silently changing search ranking.
pub(super) fn validate_template_columns(content: &str) -> Result<()> {
    for (line_index, raw_line) in content.lines().enumerate() {
        if raw_line.trim().is_empty() || raw_line.trim_start().starts_with('#') {
            continue;
        }
        // Split the untrimmed line so a trailing tab remains an explicit
        // third column instead of being silently erased before validation.
        let mut columns = raw_line.split('\t');
        let Some(smirks) = columns.next() else {
            continue;
        };
        let smirks = smirks.trim();
        if smirks.is_empty() {
            bail!(
                "template line {} has an empty SMIRKS column",
                line_index + 1
            );
        }
        let count = columns.next();
        if columns.next().is_some() {
            bail!(
                "template line {} has more than two tab-separated columns",
                line_index + 1
            );
        }
        parse_template_count(count)
            .with_context(|| format!("invalid template frequency at line {}", line_index + 1))?;
    }
    Ok(())
}

pub fn validate_template_file(path: &str) -> Result<()> {
    let link_metadata = fs::symlink_metadata(path)
        .with_context(|| format!("template file {path:?} does not exist or is not readable"))?;
    if link_metadata.file_type().is_symlink() {
        anyhow::bail!("template path {path:?} must not be a symlink");
    }
    let metadata = fs::metadata(path)
        .with_context(|| format!("template file {path:?} does not exist or is not readable"))?;
    if !metadata.is_file() {
        anyhow::bail!("template path {path:?} is not a regular file");
    }
    if metadata.len() > MAX_TEMPLATE_FILE_BYTES {
        anyhow::bail!(
            "resource_exhausted: template file {path:?} exceeds {} bytes",
            MAX_TEMPLATE_FILE_BYTES
        );
    }
    let content =
        crate::io_limits::read_bounded_text_file(path, "template file").with_context(|| {
            format!(
                "template file {path:?} could not be read as valid UTF-8 text \
                 (permission error or binary content)"
            )
        })?;
    if content.lines().count() > MAX_TEMPLATE_LINES {
        anyhow::bail!(
            "resource_exhausted: template file {path:?} exceeds {} lines",
            MAX_TEMPLATE_LINES
        );
    }
    if content
        .lines()
        .any(|line| line.len() > MAX_TEMPLATE_LINE_BYTES)
    {
        anyhow::bail!(
            "resource_exhausted: template file {path:?} contains a line exceeding {} bytes",
            MAX_TEMPLATE_LINE_BYTES
        );
    }
    validate_template_columns(&content)?;
    Ok(())
}

/// Load additional SMIRKS templates from a file (tab-separated: SMIRKS\tcount).
/// Lines starting with '#' are treated as comments and skipped.
/// Validates each template by running it against a probe molecule; only templates
/// that chematic's run_reactants can handle (even if they produce no matches) are kept.
pub fn load_rules_from_file(path: &str) -> Vec<RetroRule> {
    // Validate each template by parsing the reactant side with parse_smarts.
    // chematic 0.4.14 fixed issue #19: parse_smarts now accepts atom-map notation (:N),
    // so we can validate SMIRKS reactant patterns directly instead of running them
    // against a probe molecule.
    let content = match crate::io_limits::read_bounded_text_file(path, "template file") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Warning: could not read template file {path}: {e}");
            return vec![];
        }
    };
    load_rules_from_content(&content)
}

/// Parse extracted templates from already-bounded UTF-8 content.
/// Keeping parsing separate lets callers that opened a bounded file descriptor
/// avoid a second path lookup and a TOCTOU-sized reread.
pub fn load_rules_from_content(content: &str) -> Vec<RetroRule> {
    content
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .enumerate()
        .filter_map(|(i, raw_line)| {
            // Keep the legacy loader tolerant of a malformed SMIRKS line
            // (doctor reports those), but never manufacture a weight from an
            // invalid frequency. Public callers run `validate_template_file`
            // first and therefore receive a line-numbered error instead.
            let mut cols = raw_line.split('\t');
            let smirks = cols.next()?.trim();
            let count = parse_template_count(cols.next()).ok()?;
            if cols.next().is_some() {
                return None;
            }
            let weight = (count + 1.0).ln();
            let reactant = smirks.split(">>").next()?;
            // Validate that chematic can parse the reactant SMARTS pattern.
            parse_smarts(reactant).ok()?;
            // Exactly one logical RetroRule per raw line -- unchanged from
            // this function's original contract. Templates containing a
            // `[#N]` bare-atomic-number SMARTS primitive keep their SMIRKS
            // exactly as written here; `apply_retro`/`renkin-forward`
            // transparently try independently-validated concrete-element
            // readings at *apply* time (see
            // `chem_env::{concrete_application_status,
            // application_smirks_variants}`, Issue #88) without changing
            // template identity, count, weight, or scorer/candidate-pool
            // indexing -- none of which this loader touches.
            let required_elements = required_elements_from_smirks(smirks);
            Some(RetroRule {
                name: format!("extracted_{i}"),
                template_id: template_id_for_smirks(smirks),
                smirks: smirks.to_string(),
                weight,
                required_elements,
            })
        })
        .collect()
}
