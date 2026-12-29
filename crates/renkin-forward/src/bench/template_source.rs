//! Which rule set a run uses, and its provenance manifest.

use super::*;

/// Which rule set a benchmark run used. Phase 0 requires four modes to be
/// named by the protocol; the first three are implemented
/// (`ScorerConditioned` has no scorer to condition on until Phase 3/4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateSource {
    Embedded,
    File,
    TrainExtracted,
}

/// Attestation required before a `train-extracted` template file may be
/// benchmarked. Every field is independently checked against the actual
/// benchmark inputs; the source label alone is never trusted.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrainExtractedTemplateManifest {
    pub schema_version: u32,
    pub templates_sha256: String,
    pub source_corpus_sha256: String,
    pub split_protocol_version: u32,
    pub included_split: String,
}

impl TrainExtractedTemplateManifest {
    pub(super) fn validate(
        &self,
        actual_templates_sha256: &str,
        actual_corpus_sha256: &str,
    ) -> Result<()> {
        if self.schema_version != TRAIN_EXTRACTED_TEMPLATE_MANIFEST_SCHEMA_VERSION {
            bail!(
                "unsupported --template-manifest schema_version {}; expected {}",
                self.schema_version,
                TRAIN_EXTRACTED_TEMPLATE_MANIFEST_SCHEMA_VERSION
            );
        }
        validate_sha256_field("templates_sha256", &self.templates_sha256)?;
        validate_sha256_field("source_corpus_sha256", &self.source_corpus_sha256)?;
        if self.templates_sha256 != actual_templates_sha256 {
            bail!(
                "--template-manifest templates_sha256 mismatch: manifest={}, actual={}",
                self.templates_sha256,
                actual_templates_sha256
            );
        }
        if self.source_corpus_sha256 != actual_corpus_sha256 {
            bail!(
                "--template-manifest source_corpus_sha256 mismatch: manifest={}, actual={}",
                self.source_corpus_sha256,
                actual_corpus_sha256
            );
        }
        if self.split_protocol_version != SPLIT_PROTOCOL_VERSION {
            bail!(
                "--template-manifest split_protocol_version mismatch: manifest={}, expected={}",
                self.split_protocol_version,
                SPLIT_PROTOCOL_VERSION
            );
        }
        if self.included_split != "train" {
            bail!(
                "--template-manifest included_split must be exactly \"train\", got {:?}",
                self.included_split
            );
        }
        Ok(())
    }
}

pub(super) fn validate_sha256_field(field: &str, value: &str) -> Result<()> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("--template-manifest {field} must be exactly 64 lowercase hexadecimal characters");
    }
    Ok(())
}

impl TemplateSource {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "embedded" => Ok(Self::Embedded),
            "file" => Ok(Self::File),
            "train-extracted" => Ok(Self::TrainExtracted),
            "scorer-conditioned" => bail!(
                "--template-source scorer-conditioned is named by the frozen Phase 0 protocol as \
                 mode 4, but is not implemented until a scorer exists (issue #61 Phase 3/4) -- not \
                 usable in this PR"
            ),
            other => bail!(
                "unknown --template-source {other:?}; expected 'embedded', 'file', or \
                 'train-extracted' ('scorer-conditioned' is named by the protocol but not yet \
                 implemented)"
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::File => "file",
            Self::TrainExtracted => "train_extracted",
        }
    }
}

/// Loads the rule set for exactly one template source. Modes never mix: an
/// explicit file REPLACES the embedded defaults, it does not extend them.
/// This is the opposite of `main.rs`'s `load_rules` (used by `predict`/
/// `enumerate`, which always extends the embedded set) -- Phase 0 is
/// explicit that the benchmark harness must never "silently substitute the
/// embedded fallback corpus for an intended external template set", which
/// cuts both ways: an explicit file must not be silently diluted by the
/// embedded set either.
/// Backward-compatible loader for `embedded` and `file` callers. The
/// `train-extracted` mode deliberately remains unavailable through this
/// legacy signature because it cannot carry the required manifest and corpus
/// identity; use [`load_rules_for_source_with_manifest`] for that mode.
pub fn load_rules_for_source(
    source: TemplateSource,
    templates_path: Option<&str>,
) -> Result<(Vec<RetroRule>, Option<String>)> {
    load_rules_for_source_with_manifest(source, templates_path, None, "")
}

/// Loads one benchmark rule source, validating the train-only attestation
/// when `source` is [`TemplateSource::TrainExtracted`].
pub fn load_rules_for_source_with_manifest(
    source: TemplateSource,
    templates_path: Option<&str>,
    template_manifest_path: Option<&str>,
    corpus_sha256: &str,
) -> Result<(Vec<RetroRule>, Option<String>)> {
    match source {
        TemplateSource::Embedded => {
            if templates_path.is_some() {
                bail!(
                    "--templates was given but --template-source is 'embedded' (the default); \
                     pass --template-source file or --template-source train-extracted to use it"
                );
            }
            if template_manifest_path.is_some() {
                bail!(
                    "--template-manifest was given but --template-source is 'embedded'; it is \
                     valid only with --template-source train-extracted"
                );
            }
            Ok((default_rules(), None))
        }
        TemplateSource::File => {
            if template_manifest_path.is_some() {
                bail!(
                    "--template-manifest is valid only with --template-source train-extracted, \
                     not 'file'"
                );
            }
            let path = templates_path.ok_or_else(|| {
                anyhow::anyhow!(
                    "--template-source {:?} requires --templates <path>",
                    source.as_str()
                )
            })?;
            let rules = load_templates_strict(path)?;
            let sha = sha256_hex_of_file(path)?;
            Ok((rules, Some(sha)))
        }
        TemplateSource::TrainExtracted => {
            let templates_path = templates_path.ok_or_else(|| {
                anyhow::anyhow!("--template-source train-extracted requires --templates <path>")
            })?;
            let manifest_path = template_manifest_path.ok_or_else(|| {
                anyhow::anyhow!(
                    "--template-source train-extracted requires --template-manifest <path>"
                )
            })?;

            // Validate raw input identities before parsing/loading any rule.
            // This turns `train-extracted` into a verified input contract,
            // rather than `file` mode carrying a more reassuring label.
            let templates_sha256 = sha256_hex_of_file(templates_path)?;
            let manifest_json = read_bounded_text_file(manifest_path, "--template-manifest")?;
            let manifest: TrainExtractedTemplateManifest = serde_json::from_str(&manifest_json)
                .map_err(|e| {
                    anyhow::anyhow!("failed to parse --template-manifest {manifest_path:?}: {e}")
                })?;
            manifest.validate(&templates_sha256, corpus_sha256)?;

            let rules = load_templates_strict(templates_path)?;
            Ok((rules, Some(templates_sha256)))
        }
    }
}
