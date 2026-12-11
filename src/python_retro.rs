//! A single-step retrosynthesis model supplied from Python (issue #296,
//! item 5).
//!
//! RENKIN's [`RetroGenerator`](crate::retro_generator::RetroGenerator)
//! boundary -- transport validation, chemistry validation, provenance,
//! explicit abstention -- has existed for several releases, but the only way
//! to reach it from outside the crate was
//! [`StaticRetroGenerator`](crate::static_retro_generator::StaticRetroGenerator),
//! a hash-pinned file of *precomputed* proposals. That is right for fixtures
//! and useless for a real model: it requires knowing every intermediate the
//! search will reach before the search runs.
//!
//! This module closes that gap with the smallest possible surface: a Python
//! callable is asked for precursors, one intermediate at a time, during the
//! search. Everything after the call is RENKIN's existing pipeline, unchanged
//! -- parse checks, stock semantics, route integrity, the route-constraint
//! gate, forward-model audit. A model can therefore be swapped without
//! touching the search, which is how Syntheseus and SynPlanner let a user
//! justify a model choice on their own targets.
//!
//! Fail-closed, deliberately: a Python exception, a return value that is not
//! iterable, a malformed proposal, or output that fails RENKIN's own
//! validation becomes an *abstention*, never a hard error and never an
//! accepted proposal. The staged retry
//! ([`crate::search::find_routes_with_retro_generator_retry`]) keeps the
//! native rule result in that case, so a broken model degrades to today's
//! behavior instead of failing the run.

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString};

use crate::retro_generator::{
    GeneratorProvenance, RetroGenerationContext, RetroGenerator, RetroGeneratorDecision,
    RetroProposal,
};

/// Identity a caller attaches to its model, so a proposal's provenance says
/// which model produced it.
///
/// `artifact_sha256` is not a hash this crate computes: a live callable has
/// no artifact to hash. It defaults to `"unpinned:python-callable"`, which is
/// an honest statement that the audit trail cannot prove which weights ran.
/// A caller that *can* pin its model should pass the real digest.
#[derive(Debug, Clone)]
pub struct PyGeneratorIdentity {
    pub generator_id: String,
    pub generator_version: String,
    pub artifact_sha256: String,
}

impl Default for PyGeneratorIdentity {
    fn default() -> Self {
        Self {
            generator_id: "python-callable".to_owned(),
            generator_version: "unversioned".to_owned(),
            artifact_sha256: "unpinned:python-callable".to_owned(),
        }
    }
}

/// A `RetroGenerator` backed by a Python callable.
///
/// The callable is invoked as `callable(target_smiles, depth, max_proposals)`
/// and may return any iterable of proposals, each either:
///
/// - a sequence of precursor SMILES strings (`["CCO", "CC(=O)Cl"]`), or
/// - a mapping with `"precursors"` and an optional `"confidence"` in `[0, 1]`.
///
/// Anything else is an abstention. Order is preserved and becomes
/// `GeneratorProvenance::source_rank`, so a model's own ranking is what the
/// search sees.
pub struct PyRetroGenerator {
    callable: Py<PyAny>,
    identity: PyGeneratorIdentity,
}

impl PyRetroGenerator {
    pub fn new(callable: Py<PyAny>, identity: PyGeneratorIdentity) -> Self {
        Self { callable, identity }
    }

    /// Convert one returned item into a proposal. `None` whenever the item is
    /// not something this contract accepts -- the caller turns that into an
    /// abstention for the whole decision rather than silently dropping one
    /// proposal, because a partially understood model response is not
    /// evidence about which precursors the model actually ranked first.
    fn proposal_from(
        &self,
        py: Python<'_>,
        target: &str,
        rank: usize,
        item: &Bound<'_, PyAny>,
    ) -> Option<RetroProposal> {
        let (precursors, confidence) = if let Ok(mapping) = item.cast::<PyDict>() {
            let precursors = mapping.get_item("precursors").ok().flatten()?;
            let confidence = match mapping.get_item("confidence").ok().flatten() {
                Some(value) => Some(value.extract::<f64>().ok()?),
                None => None,
            };
            (string_list(py, &precursors)?, confidence)
        } else {
            (string_list(py, item)?, None)
        };
        if precursors.is_empty() {
            return None;
        }
        Some(RetroProposal {
            candidate_id: format!("{rank}:{target}"),
            target: target.to_owned(),
            precursors,
            // A callable that wants to carry atom mapping should go through
            // the artifact path: mapping is evidence, and accepting it over
            // this boundary without a pinned model would let unverifiable
            // mapping into audit output.
            atom_mapping: None,
            provenance: GeneratorProvenance {
                generator_id: self.identity.generator_id.clone(),
                generator_version: self.identity.generator_version.clone(),
                artifact_sha256: self.identity.artifact_sha256.clone(),
                source_rank: rank,
                model_confidence: confidence
                    .filter(|value| value.is_finite() && (0.0..=1.0).contains(value)),
            },
        })
    }
}

/// Extract a list of non-empty SMILES strings, or `None` when the object is
/// not a sequence of strings.
fn string_list(py: Python<'_>, object: &Bound<'_, PyAny>) -> Option<Vec<String>> {
    // A bare string is a sequence of characters in Python, which would
    // silently become one-atom "precursors"; reject it explicitly.
    if object.cast::<PyString>().is_ok() {
        return None;
    }
    let mut items = Vec::new();
    for item in object.try_iter().ok()? {
        let item = item.ok()?;
        let smiles: String = item.extract().ok()?;
        let smiles = smiles.trim().to_owned();
        if smiles.is_empty() {
            return None;
        }
        items.push(smiles);
    }
    let _ = py;
    Some(items)
}

const ABSTAIN: RetroGeneratorDecision = RetroGeneratorDecision {
    proposals: Vec::new(),
    abstained: true,
};

impl RetroGenerator for PyRetroGenerator {
    fn propose(&self, target: &str, context: &RetroGenerationContext) -> RetroGeneratorDecision {
        Python::attach(|py| {
            let returned = match self
                .callable
                .call1(py, (target, context.depth, context.max_proposals))
            {
                Ok(value) => value,
                Err(error) => {
                    // The model's own failure is information for the caller,
                    // not for stdout: the search keeps going on native rules.
                    eprintln!("warning: retro generator raised {error}; abstaining for {target}");
                    return ABSTAIN;
                }
            };
            let returned = returned.bind(py);
            let Ok(iterator) = returned.try_iter() else {
                eprintln!(
                    "warning: retro generator returned a non-iterable value; abstaining for \
                     {target}"
                );
                return ABSTAIN;
            };
            let mut proposals = Vec::new();
            for (rank, item) in iterator.enumerate() {
                // `max_proposals` is the search's own budget for this call;
                // honoring it here means a chatty model cannot make
                // `propose_checked` reject the whole decision.
                if context.max_proposals != 0 && proposals.len() >= context.max_proposals {
                    break;
                }
                let Ok(item) = item else {
                    return ABSTAIN;
                };
                match self.proposal_from(py, target, rank, &item) {
                    Some(proposal) => proposals.push(proposal),
                    None => {
                        eprintln!(
                            "warning: retro generator proposal {rank} for {target} is not a \
                             sequence of precursor SMILES or a mapping with \"precursors\"; \
                             abstaining"
                        );
                        return ABSTAIN;
                    }
                }
            }
            RetroGeneratorDecision {
                proposals,
                abstained: false,
            }
        })
    }
}
