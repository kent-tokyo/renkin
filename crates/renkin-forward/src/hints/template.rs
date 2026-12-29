//! Parsing a retro template into forward query slots.

use super::*;

/// Split a SMIRKS side into top-level (`.`-separated) components, treating
/// `[`/`]` and `(`/`)` as nesting delimiters so a `.` inside a bracket atom
/// or a parenthesized branch (including recursive SMARTS `$(...)`) is never
/// mistaken for a component separator.
///
/// Empirically checked against `chematic-smarts` 0.8.1: a literal `.` inside
/// `$(...)` is rejected outright by its parser (`parse_smarts("[$(C.C)]C")`
/// -> `UnexpectedChar('.', 1)`), so this scanner is defensive rather than
/// guarding an observed silent-misparse case -- but tracking depth costs
/// nothing and removes any doubt.
pub(crate) fn split_top_level_components(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            '.' if depth == 0 => {
                parts.push(s[start..i].to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(s[start..].to_string());
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// One top-level component of a forward SMIRKS side, parsed as a SMARTS
/// query via [`split_top_level_components`] + `chematic::smarts::parse_smarts`.
#[derive(Debug, Clone)]
pub(crate) struct QuerySlot {
    pub(crate) index: usize,
    pub(crate) source_smarts: String,
    pub(crate) query: QueryMolecule,
}

/// Why a template could not be prepared for static hint analysis -- always
/// counted (`stats.template_parse_failed`), never silently dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TemplateParseError {
    /// `reverse_smirks_validated` itself rejected the SMIRKS (wrong `>>`
    /// count, an empty side, or its own internal reaction-parse sanity
    /// check failed).
    ReversalFailed(String),
    /// A top-level LHS (forward reactant slot) component failed
    /// `chematic::smarts::parse_smarts`.
    LhsComponentUnparseable { component: String, message: String },
    /// A top-level RHS (forward product) component failed
    /// `chematic::smarts::parse_smarts`.
    RhsComponentUnparseable { component: String, message: String },
}

/// A reversed, fully-parsed template ready for static slot matching.
#[derive(Debug, Clone)]
pub(crate) struct ParsedHintTemplate {
    pub(crate) template_id: String,
    pub(crate) rule_name: String,
    pub(crate) template_weight: f64,
    pub(crate) lhs_slots: Vec<QuerySlot>,
    pub(crate) rhs_components: Vec<QuerySlot>,
}

pub(super) fn parse_components(
    side: &str,
    on_error: impl Fn(String, String) -> TemplateParseError,
) -> Result<Vec<QuerySlot>, TemplateParseError> {
    split_top_level_components(side)
        .into_iter()
        .enumerate()
        .map(|(index, source_smarts)| {
            smarts::parse_smarts(&source_smarts)
                .map(|query| QuerySlot {
                    index,
                    source_smarts: source_smarts.clone(),
                    query,
                })
                .map_err(|e| on_error(source_smarts, format!("{e:?}")))
        })
        .collect()
}

/// Reverse a retro SMIRKS string's `>>` direction (`product >> precursors`
/// becomes `precursors >> product`), validating only the shape (exactly one
/// `>>`, neither side empty). Shared with `crate::reverse_smirks_validated`,
/// which layers its own additional `chematic::rxn::parse_reaction` sanity
/// check on top for its callers (`predict`/`enumerate`).
///
/// `hints` deliberately uses only this shape-only core, not the full
/// `reverse_smirks_validated`: `parse_reaction` parses each side with
/// `parse_smiles` and empirically rejects legitimate multi-condition SMARTS
/// a reactant slot may need (e.g. `[N;H1,H2:2]` fails with "invalid bracket
/// atom... missing ']'", since `;`/`,` logical operators aren't SMILES
/// syntax). `hints` validates every component with
/// `chematic::smarts::parse_smarts` immediately below instead, which is the
/// correct grammar for this feature and makes that gate both redundant and
/// wrong here.
pub(crate) fn reverse_smirks_shape_only(smirks: &str) -> Result<String, String> {
    let parts: Vec<&str> = smirks.split(">>").collect();
    if parts.len() != 2 {
        return Err(format!(
            "expected exactly one '>>' separator, found {}",
            parts.len().saturating_sub(1)
        ));
    }
    let lhs = parts[0].trim();
    let rhs = parts[1].trim();
    if lhs.is_empty() {
        return Err("left-hand side is empty".to_string());
    }
    if rhs.is_empty() {
        return Err("right-hand side is empty".to_string());
    }
    Ok(format!("{rhs}>>{lhs}"))
}

/// Reverse a retro [`RetroRule`] into a fully-parsed forward template for
/// static hint analysis, or a counted [`TemplateParseError`].
pub(crate) fn parse_hint_template(
    rule: &RetroRule,
) -> Result<ParsedHintTemplate, TemplateParseError> {
    let fwd =
        reverse_smirks_shape_only(&rule.smirks).map_err(TemplateParseError::ReversalFailed)?;
    let parts: Vec<&str> = fwd.split(">>").collect();
    // reverse_smirks_shape_only guarantees exactly one '>>' and non-empty sides.
    let (fwd_lhs, fwd_rhs) = (parts[0], parts[1]);

    let lhs_slots = parse_components(fwd_lhs, |component, message| {
        TemplateParseError::LhsComponentUnparseable { component, message }
    })?;
    let rhs_components = parse_components(fwd_rhs, |component, message| {
        TemplateParseError::RhsComponentUnparseable { component, message }
    })?;

    Ok(ParsedHintTemplate {
        template_id: rule.template_id.clone(),
        rule_name: rule.name.clone(),
        template_weight: rule.weight,
        lhs_slots,
        rhs_components,
    })
}

/// Atom-map numbers appearing anywhere among the product-side components --
/// the set an LHS slot's mapped atoms must intersect to be "contributing"
/// (not a structural spectator).
pub(crate) fn product_side_atom_maps(rhs_components: &[QuerySlot]) -> BTreeSet<u16> {
    rhs_components
        .iter()
        .flat_map(|c| c.query.atoms.iter().filter_map(|a| a.atom_map))
        .collect()
}

/// Whether an LHS slot's query has at least one atom-map number also
/// present on the product side. A slot with zero atom-mapped atoms at all
/// has an empty intersection with anything and is therefore also treated as
/// a spectator -- consistent with `enumerate`'s existing convention (a
/// slot's contribution is established purely by shared atom-map numbers,
/// not by the mere presence of `:N` syntax).
pub(crate) fn slot_is_contributing(slot: &QuerySlot, product_side_maps: &BTreeSet<u16>) -> bool {
    slot.query
        .atoms
        .iter()
        .filter_map(|a| a.atom_map)
        .any(|m| product_side_maps.contains(&m))
}

/// Indices (into `template.lhs_slots`) of slots that are not statically
/// proven spectators.
pub(crate) fn contributing_slot_indices(template: &ParsedHintTemplate) -> Vec<usize> {
    let product_maps = product_side_atom_maps(&template.rhs_components);
    template
        .lhs_slots
        .iter()
        .filter(|s| slot_is_contributing(s, &product_maps))
        .map(|s| s.index)
        .collect()
}
