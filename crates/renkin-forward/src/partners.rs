//! Partner library loading for enumeration.

use super::*;

/// One row of an explicit `--partners` SMILES library, used by
/// [`enumerate_products_detailed`] to fill the missing reactant slot of a
/// binary forward template.
#[derive(Debug, Clone, Serialize)]
pub struct PartnerRecord {
    /// 1-based physical line number in the partners file -- always present,
    /// unambiguous, and independent of `label` (which may be missing or
    /// repeated).
    pub row_index: usize,
    /// Optional second whitespace-delimited token on the line (e.g. a
    /// human-readable name), present only when the file supplies one.
    pub label: Option<String>,
    pub input_smiles: String,
    pub canonical_smiles: String,
}

/// Maximum [`PartnerLoadWarning`] entries retained per [`PartnerLoadOutcome`]
/// -- bounded so a partners file with many malformed lines can't inflate the
/// enumeration report unboundedly. `skipped_malformed`/`diagnostics_truncated`
/// always report the true totals even once this cap is hit.
pub(super) const MAX_PARTNER_LOAD_DIAGNOSTICS: usize = 20;

/// One malformed line encountered while loading a `--partners` file.
#[derive(Debug, Clone, Serialize)]
pub struct PartnerLoadWarning {
    /// 1-based physical line number, same numbering as [`PartnerRecord::row_index`].
    pub row_index: usize,
    pub code: String,
    /// The raw SMILES-position token that failed to parse (not the whole line).
    pub input: String,
    pub message: String,
}

/// Outcome of loading a `--partners` file: valid records, plus a count of
/// lines that failed to parse as SMILES. A malformed *line* is not a hard
/// error by itself -- only a missing/unreadable file or a file with zero
/// valid records is (see [`load_partners_strict`]).
#[derive(Debug, Clone, Default)]
pub struct PartnerLoadOutcome {
    pub records: Vec<PartnerRecord>,
    /// True total count of malformed lines -- never capped, unlike `diagnostics`.
    pub skipped_malformed: usize,
    /// Up to [`MAX_PARTNER_LOAD_DIAGNOSTICS`] per-line diagnostics, in file order.
    pub diagnostics: Vec<PartnerLoadWarning>,
    /// True once `skipped_malformed` exceeds `diagnostics.len()` -- i.e. more
    /// malformed lines existed than fit in the bounded `diagnostics` list.
    pub diagnostics_truncated: bool,
}

/// Strict loader for an explicit `--partners` SMILES file.
///
/// Same line shape as `data/building_blocks.smi` (`#`-prefixed and blank
/// lines skipped, first whitespace-delimited token is SMILES, optional
/// second token retained as `label`), but unlike
/// `renkin::chem_env::ChemEnv::load` this never deduplicates by canonical
/// SMILES: partner multiplicity and row identity must be preserved (two
/// lines with the same SMILES are two distinct partners).
pub fn load_partners_strict(path: &str) -> Result<PartnerLoadOutcome> {
    let content = renkin::io_limits::read_bounded_text_file(path, "partners file")
        .with_context(|| format!("partners file {path:?} does not exist or is not accessible"))?;

    let mut records = Vec::new();
    let mut skipped_malformed = 0usize;
    let mut diagnostics = Vec::new();
    let mut diagnostics_truncated = false;
    for (line_idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut tokens = trimmed.split_whitespace();
        let Some(smiles) = tokens.next() else {
            continue;
        };
        let label = tokens.next().map(|s| s.to_string());
        match mol_from_smiles(smiles) {
            Ok(mol) => records.push(PartnerRecord {
                row_index: line_idx + 1,
                label,
                input_smiles: smiles.to_string(),
                canonical_smiles: canonical_smiles(&mol),
            }),
            Err(e) => {
                skipped_malformed += 1;
                if diagnostics.len() < MAX_PARTNER_LOAD_DIAGNOSTICS {
                    diagnostics.push(PartnerLoadWarning {
                        row_index: line_idx + 1,
                        code: "invalid_partner_smiles".to_string(),
                        input: smiles.to_string(),
                        message: e.to_string(),
                    });
                } else {
                    diagnostics_truncated = true;
                }
            }
        }
    }

    if records.is_empty() {
        bail!("partners file {path:?} contains zero valid partner records");
    }

    Ok(PartnerLoadOutcome {
        records,
        skipped_malformed,
        diagnostics,
        diagnostics_truncated,
    })
}

/// For a forward-direction reaction, determines for each left-hand-side
/// (reactant) component whether any of its atom-map numbers appear anywhere
/// among the right-hand-side (product) components' atom-map numbers.
///
/// `chematic::rxn::run_reactants`'s outcomes carry no atom-map information
/// (every output atom has its map cleared), so whether a molecule bound to a
/// given LHS slot could ever contribute an atom to the product cannot be
/// read off a real outcome after the fact -- it must be decided from the
/// template itself: a slot whose atom-map numbers share zero overlap with
/// the union of every RHS atom-map number can never contribute an atom to
/// any outcome, for any molecule bound to it, independent of which real
/// molecule is tried there.
pub(super) fn contributing_lhs_slots(reaction: &chematic::rxn::Reaction) -> Vec<bool> {
    let product_maps: std::collections::HashSet<u16> = reaction
        .products
        .iter()
        .flat_map(|p| p.atoms())
        .filter_map(|(_, atom)| atom.atom_map)
        .collect();
    reaction
        .reactants
        .iter()
        .map(|component| {
            component
                .atoms()
                .any(|(_, atom)| atom.atom_map.is_some_and(|m| product_maps.contains(&m)))
        })
        .collect()
}
