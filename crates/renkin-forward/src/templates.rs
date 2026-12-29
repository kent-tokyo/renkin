//! Retro-to-forward template reversal, preparation and strict loading.

use super::*;

/// Reverse a retro SMIRKS string to obtain a forward SMIRKS, validating it
/// along the way.
///
/// Retro direction:  `product_pattern >> precursor_pattern`
/// Forward direction: `precursor_pattern >> product_pattern`
///
/// This is a syntactic reversal of a SMIRKS-backed retro template, not a
/// guarantee that the underlying reaction is chemically reversible. It
/// rejects malformed input (not exactly one `>>`, an empty side) and, where
/// possible, verifies the resulting forward SMIRKS via chematic's own
/// reaction parser -- this catches malformed atom-mapping/bracket syntax
/// that a plain string swap cannot.
pub(super) fn reverse_smirks_validated(smirks: &str) -> std::result::Result<String, String> {
    let fwd = hints::reverse_smirks_shape_only(smirks)?;
    if let Err(e) = chematic::rxn::parse_reaction(&fwd) {
        return Err(format!(
            "forward SMIRKS failed to parse as a reaction: {e:?}"
        ));
    }
    Ok(fwd)
}

/// One forward SMIRKS reading of a template, optionally compiled once.
pub(super) struct PreparedForwardVariant {
    smirks: String,
    /// `None` runs through `chematic::rxn::run_reactants`, which keeps its own
    /// bounded cache. `Some` holds the compiled reaction (or the compile error,
    /// as its `Debug` text, replayed on every call exactly as `run_reactants`
    /// would return it).
    compiled: Option<Result<chematic::rxn::PreparedReaction, String>>,
}

impl PreparedForwardVariant {
    pub(super) fn uncompiled(smirks: String) -> Self {
        Self {
            smirks,
            compiled: None,
        }
    }

    fn compile(smirks: String) -> Self {
        let compiled = chematic::rxn::PreparedReaction::new(&smirks).map_err(|e| format!("{e:?}"));
        Self {
            smirks,
            compiled: Some(compiled),
        }
    }

    /// Error text is the `Debug` rendering `run_reactants` failures were
    /// previously reported with.
    pub(super) fn run(
        &self,
        reactants: &[&Molecule],
    ) -> std::result::Result<Vec<Vec<Molecule>>, String> {
        match &self.compiled {
            None => {
                chematic::rxn::run_reactants(&self.smirks, reactants).map_err(|e| format!("{e:?}"))
            }
            Some(Ok(reaction)) => reaction
                .run_reactants(reactants)
                .map_err(|e| format!("{e:?}")),
            Some(Err(e)) => Err(e.clone()),
        }
    }
}

pub(super) struct PreparedForwardRule {
    pub(super) variants: Vec<PreparedForwardVariant>,
}

/// Forward SMIRKS for a rule set, reversed, validated and compiled once.
///
/// `predict_products_detailed` re-derives all of this on every call and relies on
/// chematic's shared compiled-reaction cache, which holds 2,048 entries. A rule
/// set larger than that thrashes the cache and recompiles templates on every
/// prediction (about 20x slower at 5,000 templates). Build this once and call
/// [`predict_products_prepared`] for repeated predictions.
pub struct PreparedForwardRules {
    pub(super) rules: Vec<PreparedForwardRule>,
}

impl PreparedForwardRules {
    pub fn new(rules: &[RetroRule]) -> Self {
        let rules = rules
            .iter()
            .map(|rule| PreparedForwardRule {
                variants: if rule.smirks.is_empty() {
                    Vec::new()
                } else {
                    forward_smirks_variants(&rule.smirks)
                        .into_iter()
                        .map(PreparedForwardVariant::compile)
                        .collect()
                },
            })
            .collect();
        Self { rules }
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

/// Every forward SMIRKS to actually attempt for `retro_smirks`. For a
/// `[#N]`-bearing template (Issue #88), `#N` doesn't say whether the atom
/// is aromatic, so every independently-validated retro-direction reading
/// (`renkin::chem_env::application_smirks_variants`) is reversed and
/// forward-validated in turn -- keeping every one that passes, not
/// guessing a single answer. For an ordinary SMIRKS, behaves exactly like
/// calling [`reverse_smirks_validated`] once: a one-element `Vec` on
/// success, empty on failure. `rule.smirks`/`rule.template_id` are never
/// touched by this -- callers still report the *original* template's
/// identity in every `ForwardCandidateSource`/`ForwardEnumerationSource`,
/// regardless of which variant a given outcome came from.
pub(super) fn forward_smirks_variants(retro_smirks: &str) -> Vec<String> {
    if !retro_smirks.contains('#') {
        return match reverse_smirks_validated(retro_smirks) {
            Ok(fwd) => vec![fwd],
            Err(_) => Vec::new(),
        };
    }
    renkin::chem_env::application_smirks_variants(retro_smirks)
        .iter()
        .filter_map(|retro_variant| reverse_smirks_validated(retro_variant).ok())
        .collect()
}

/// Backward-compatible alias kept for the existing unit test on plain
/// string-level reversal semantics; production code should go through
/// [`reverse_smirks_validated`].
#[cfg(test)]
pub(super) fn reverse_smirks(smirks: &str) -> Option<String> {
    let (lhs, rhs) = smirks.split_once(">>")?;
    Some(format!("{rhs}>>{lhs}"))
}

/// Strict wrapper around `renkin::chem_env::load_rules_from_file` for
/// explicitly-user-supplied template files.
///
/// The underlying loader returns an empty `Vec` and only logs a warning on a
/// missing/unreadable file or a file with zero valid templates -- a
/// reasonable default for an optional corpus, but not for a path the user
/// explicitly asked to use: silently proceeding with 0 templates from a
/// typo'd or empty path must not look like success.
pub fn load_templates_strict(path: &str) -> Result<Vec<RetroRule>> {
    renkin::chem_env::validate_template_file(path)?;
    let rules = renkin::chem_env::load_rules_from_file(path);
    if rules.is_empty() {
        bail!("template file {path:?} contains zero valid templates");
    }
    Ok(rules)
}
