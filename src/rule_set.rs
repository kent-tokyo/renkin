//! A rule set as one shippable, hash-pinned unit: a template corpus, the
//! ring-context sidecar generated for it, and the provenance of both
//! (issue #296 item 5).
//!
//! Everything a rule set is made of already existed. What did not exist
//! was a way to say that *this* sidecar belongs to *that* template file,
//! outside the moment of a planning run. `ring_context::RingContextGuard`
//! refuses a sidecar whose `template_file_sha256` does not match the
//! loaded templates, so the pairing was enforced -- but only at load
//! time, by whoever remembered to pass both paths and a policy. Extract
//! your own rules and the practical outcome was that the guard stayed
//! off: `--templates` alone has no sidecar to find, and the guide's
//! instruction to generate one could not be followed at all, because
//! `scripts/generate_ring_context_metadata.py` read the shipped
//! HuggingFace corpus and nothing else.
//!
//! So a manifest, written by `scripts/build_rule_set_manifest.py`,
//! verified by `renkin doctor rule-set` / `renkin.validate_rule_set`,
//! and loaded by `--rule-set` / `rule_set_path` in one argument. It adds
//! no trust: every hash in it is re-checked here against the files on
//! disk, and the guard re-checks its own invariants afterwards exactly as
//! before. What it adds is that a self-extracted corpus can now be
//! loaded *with* its guard by default, like the shipped one, and that an
//! audit can state which corpus a route's rules came from without
//! re-deriving it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::io_limits::read_bounded_text_file;
use crate::template_doctor::{DoctorCheck, DoctorSeverity, TemplateDoctorReport};

/// The only schema version this build understands. A manifest that
/// declares another one is a `Fail` check rather than a parse error, so
/// the report can say which version it found.
pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

/// A file referenced by a manifest, with the hash it is expected to have.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ManifestFile {
    pub path: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_count: Option<usize>,
}

/// The sidecar entry. `template_file_sha256` is the sidecar's own claim
/// about which template file it was generated from; the guard checks the
/// same field independently, and this module checks that the manifest,
/// the sidecar and the template file all agree.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ManifestSidecar {
    pub path: String,
    pub sha256: String,
    pub template_file_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_count: Option<usize>,
}

/// Where the reaction corpus came from, as recorded by the extraction or
/// curation stage. Kept loose on purpose: the corpus is the user's, and
/// the fields a HuggingFace dataset records are not the fields a local
/// file records.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ManifestCorpus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

impl ManifestCorpus {
    /// Whether this corpus is pinned to something an audit can resolve:
    /// a content hash, or a dataset revision.
    fn is_pinned(&self) -> bool {
        self.sha256.is_some() || self.revision.is_some()
    }

    fn label(&self) -> String {
        match (&self.path, &self.dataset_id) {
            (Some(path), _) => path.clone(),
            (None, Some(dataset)) => dataset.clone(),
            (None, None) => "<unnamed corpus>".to_string(),
        }
    }
}

/// The curation stage's accounting, when the rule set went through it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ManifestCuration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_row_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_row_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reject_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejects: Option<std::collections::BTreeMap<String, u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapper: Option<String>,
}

/// A rule-set manifest, as written by `scripts/build_rule_set_manifest.py`.
///
/// Unknown fields are ignored rather than rejected: a manifest written by
/// a newer pipeline must still load here, and every field this build
/// relies on is verified against the files themselves anyway.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuleSetManifest {
    pub schema_version: u32,
    pub rule_set_id: String,
    pub templates: ManifestFile,
    #[serde(default)]
    pub ring_context_sidecar: Option<ManifestSidecar>,
    #[serde(default)]
    pub corpus: Option<ManifestCorpus>,
    #[serde(default)]
    pub curation: Option<ManifestCuration>,
    #[serde(default)]
    pub reranker: Option<ManifestFile>,
}

/// A manifest's file references turned into usable paths.
///
/// Relative paths resolve against the manifest's own directory, so a rule
/// set stays loadable when the directory holding it is copied or moved.
#[derive(Debug, Clone)]
pub struct ResolvedRuleSet {
    pub rule_set_id: String,
    pub templates_path: PathBuf,
    pub ring_context_sidecar_path: Option<PathBuf>,
    pub reranker_model_path: Option<PathBuf>,
}

fn resolve_path(manifest_dir: &Path, path: &str) -> PathBuf {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        manifest_dir.join(candidate)
    }
}

fn sha256_of_file(path: &Path, label: &str) -> Result<String> {
    let content = read_bounded_text_file(&path.to_string_lossy(), label)?;
    Ok(crate::sha256_hex(Sha256::digest(content.as_bytes())))
}

/// Parse a manifest and resolve its paths, without reading the files it
/// points at. Use [`build_rule_set_doctor_report`] to check them.
pub fn parse_rule_set_manifest(manifest_path: &str) -> Result<(RuleSetManifest, ResolvedRuleSet)> {
    let text = read_bounded_text_file(manifest_path, "--rule-set")
        .with_context(|| format!("could not read rule-set manifest {manifest_path:?}"))?;
    let manifest: RuleSetManifest = serde_json::from_str(&text)
        .with_context(|| format!("{manifest_path:?} is not a valid rule-set manifest"))?;
    let manifest_dir = Path::new(manifest_path)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let resolved = ResolvedRuleSet {
        rule_set_id: manifest.rule_set_id.clone(),
        templates_path: resolve_path(&manifest_dir, &manifest.templates.path),
        ring_context_sidecar_path: manifest
            .ring_context_sidecar
            .as_ref()
            .map(|s| resolve_path(&manifest_dir, &s.path)),
        reranker_model_path: manifest
            .reranker
            .as_ref()
            .map(|r| resolve_path(&manifest_dir, &r.path)),
    };
    Ok((manifest, resolved))
}

/// `renkin doctor rule-set`'s report: the manifest's own checks, plus the
/// template file's full `renkin doctor templates` report nested inside
/// it (same checks, same wording -- a rule set's templates are not
/// validated by a second, divergent implementation).
#[derive(Debug, Serialize)]
pub struct RuleSetDoctorReport {
    pub manifest_path: String,
    pub rule_set_id: String,
    pub overall: DoctorSeverity,
    pub checks: Vec<DoctorCheck>,
    pub templates: Option<TemplateDoctorReport>,
}

/// Build the report for one rule-set manifest. Returns `Err` only when
/// the manifest itself cannot be read or parsed; anything wrong with what
/// it describes is a check, so a caller always gets the detail.
pub fn build_rule_set_doctor_report(manifest_path: &str) -> Result<RuleSetDoctorReport> {
    let (manifest, resolved) = parse_rule_set_manifest(manifest_path)?;
    let mut checks = Vec::new();

    checks.push(if manifest.schema_version == SUPPORTED_SCHEMA_VERSION {
        DoctorCheck {
            name: "schema_version",
            severity: DoctorSeverity::Pass,
            message: format!("manifest schema_version is {SUPPORTED_SCHEMA_VERSION}"),
        }
    } else {
        DoctorCheck {
            name: "schema_version",
            severity: DoctorSeverity::Fail,
            message: format!(
                "manifest declares schema_version {} but this build understands only \
                 {SUPPORTED_SCHEMA_VERSION}",
                manifest.schema_version
            ),
        }
    });

    // The template file, by hash. A mismatch means the manifest does not
    // describe the file it points at -- the rule set is not what it says
    // it is, so this is a Fail and not a warning, and every downstream
    // check that depends on the file's identity is skipped.
    let templates_label = resolved.templates_path.to_string_lossy().to_string();
    let templates_sha = match sha256_of_file(&resolved.templates_path, "--rule-set templates") {
        Ok(sha) => {
            if sha == manifest.templates.sha256 {
                checks.push(DoctorCheck {
                    name: "templates_sha256",
                    severity: DoctorSeverity::Pass,
                    message: format!("{templates_label} matches the manifest's sha256 {sha}"),
                });
            } else {
                checks.push(DoctorCheck {
                    name: "templates_sha256",
                    severity: DoctorSeverity::Fail,
                    message: format!(
                        "manifest records sha256 {} for {templates_label}, but it hashes to {sha}",
                        manifest.templates.sha256
                    ),
                });
            }
            Some(sha)
        }
        Err(e) => {
            checks.push(DoctorCheck {
                name: "templates_sha256",
                severity: DoctorSeverity::Fail,
                message: format!("{templates_label} is unreadable: {e:#}"),
            });
            None
        }
    };

    let templates_content = if templates_sha.is_some() {
        read_bounded_text_file(&templates_label, "--rule-set templates").ok()
    } else {
        None
    };
    checks.push(
        match (
            &manifest.ring_context_sidecar,
            &resolved.ring_context_sidecar_path,
        ) {
            (None, _) | (_, None) => DoctorCheck {
                name: "ring_context_sidecar",
                severity: DoctorSeverity::Warn,
                message: "no ring-context sidecar in this rule set: the guard cannot be applied, \
                      so a template that breaks a ring open is not detected (issue #72). \
                      Generate one with scripts/generate_ring_context_metadata.py --templates \
                      <this file> --reactions <corpus>"
                    .to_string(),
            },
            (Some(entry), Some(path)) => sidecar_check(
                entry,
                path,
                templates_sha.as_deref(),
                templates_content.as_deref(),
            ),
        },
    );

    checks.push(match &manifest.corpus {
        Some(corpus) if corpus.is_pinned() => DoctorCheck {
            name: "corpus_provenance",
            severity: DoctorSeverity::Pass,
            message: format!(
                "corpus {} is pinned ({})",
                corpus.label(),
                corpus
                    .sha256
                    .as_ref()
                    .map(|s| format!("sha256 {s}"))
                    .or_else(|| corpus.revision.as_ref().map(|r| format!("revision {r}")))
                    .unwrap_or_default()
            ),
        },
        Some(corpus) => DoctorCheck {
            name: "corpus_provenance",
            severity: DoctorSeverity::Warn,
            message: format!(
                "corpus {} records neither a content hash nor a revision: a route's rules \
                 cannot be traced back to a specific corpus",
                corpus.label()
            ),
        },
        None => DoctorCheck {
            name: "corpus_provenance",
            severity: DoctorSeverity::Warn,
            message: "no corpus recorded: pass --extraction-manifest (or \
                      --curation-manifest) to scripts/build_rule_set_manifest.py so the \
                      rule set records what it was extracted from"
                .to_string(),
        },
    });

    if let Some(curation) = &manifest.curation {
        checks.push(curation_check(curation));
    }

    if let (Some(entry), Some(path)) = (&manifest.reranker, &resolved.reranker_model_path) {
        let label = path.to_string_lossy().to_string();
        checks.push(match sha256_of_file(path, "--rule-set reranker") {
            Ok(sha) if sha == entry.sha256 => DoctorCheck {
                name: "reranker_sha256",
                severity: DoctorSeverity::Pass,
                message: format!("{label} matches the manifest's sha256 {sha}"),
            },
            Ok(sha) => DoctorCheck {
                name: "reranker_sha256",
                severity: DoctorSeverity::Fail,
                message: format!(
                    "manifest records sha256 {} for {label}, but it hashes to {sha}",
                    entry.sha256
                ),
            },
            Err(e) => DoctorCheck {
                name: "reranker_sha256",
                severity: DoctorSeverity::Fail,
                message: format!("{label} is unreadable: {e:#}"),
            },
        });
    }

    // The template file's own report, run only when the file is readable
    // (its hash above already proved that) so a missing file produces one
    // clear failure rather than two.
    let templates_report = if templates_sha.is_some() {
        match crate::template_doctor::build_template_doctor_report(&templates_label) {
            Ok(report) => Some(report),
            Err(e) => {
                checks.push(DoctorCheck {
                    name: "templates_report",
                    severity: DoctorSeverity::Fail,
                    message: format!("could not validate {templates_label}: {e:#}"),
                });
                None
            }
        }
    } else {
        None
    };

    let overall = checks
        .iter()
        .fold(DoctorSeverity::Pass, |acc, c| acc.worse(c.severity))
        .worse(
            templates_report
                .as_ref()
                .map(|r| r.overall)
                .unwrap_or(DoctorSeverity::Pass),
        );

    Ok(RuleSetDoctorReport {
        manifest_path: manifest_path.to_string(),
        rule_set_id: manifest.rule_set_id,
        overall,
        checks,
        templates: templates_report,
    })
}

/// The sidecar's three-way agreement: the file's hash matches the
/// manifest, the sidecar's own `template_file_sha256` matches the
/// template file that was actually hashed, and the guard accepts the pair
/// (which is what verifies schema version and per-template coverage --
/// deliberately not reimplemented here).
fn sidecar_check(
    entry: &ManifestSidecar,
    path: &Path,
    templates_sha: Option<&str>,
    templates_content: Option<&str>,
) -> DoctorCheck {
    let label = path.to_string_lossy().to_string();
    let sidecar_sha = match sha256_of_file(path, "--rule-set ring_context_sidecar") {
        Ok(sha) => sha,
        Err(e) => {
            return DoctorCheck {
                name: "ring_context_sidecar",
                severity: DoctorSeverity::Fail,
                message: format!("{label} is unreadable: {e:#}"),
            };
        }
    };
    if sidecar_sha != entry.sha256 {
        return DoctorCheck {
            name: "ring_context_sidecar",
            severity: DoctorSeverity::Fail,
            message: format!(
                "manifest records sha256 {} for {label}, but it hashes to {sidecar_sha}",
                entry.sha256
            ),
        };
    }
    let Some(templates_sha) = templates_sha else {
        return DoctorCheck {
            name: "ring_context_sidecar",
            severity: DoctorSeverity::Fail,
            message: format!(
                "{label} cannot be checked against the template file, which is unreadable"
            ),
        };
    };
    if entry.template_file_sha256 != templates_sha {
        return DoctorCheck {
            name: "ring_context_sidecar",
            severity: DoctorSeverity::Fail,
            message: format!(
                "{label} was generated from a template file with sha256 {}, but this rule \
                 set's template file hashes to {templates_sha}: regenerate the sidecar for \
                 this exact template file",
                entry.template_file_sha256
            ),
        };
    }
    // Finally, load it the way a planning run will. Everything above is
    // about identity; this is the only check that proves the sidecar is
    // *usable* -- its schema version, its per-template coverage and the
    // changed bonds it declares are all verified by the guard's own
    // loader, which is deliberately not reimplemented here. Without this
    // call a manifest could pass the doctor and then fail at search time,
    // which is the one thing validation is for.
    if let Some(content) = templates_content
        && let Err(e) = crate::ring_context::RingContextGuard::load(&label, content)
    {
        return DoctorCheck {
            name: "ring_context_sidecar",
            severity: DoctorSeverity::Fail,
            message: format!("{label} does not load as a ring-context guard: {e:#}"),
        };
    }

    DoctorCheck {
        name: "ring_context_sidecar",
        severity: DoctorSeverity::Pass,
        message: format!(
            "{label} is generated from this exact template file (sha256 {templates_sha}) \
             and loads as a guard{}",
            entry
                .template_count
                .map(|n| format!(" and covers {n} templates"))
                .unwrap_or_default()
        ),
    }
}

/// How much of the corpus curation threw away. A high rate is not an
/// error -- a raw corpus can legitimately be mostly unusable -- but it is
/// the single number that most often explains a disappointing rule set,
/// so it is surfaced rather than left in a manifest nobody opens.
fn curation_check(curation: &ManifestCuration) -> DoctorCheck {
    let (Some(input), Some(output)) = (curation.input_row_count, curation.output_row_count) else {
        return DoctorCheck {
            name: "curation",
            severity: DoctorSeverity::Pass,
            message: "curation stage recorded without row counts".to_string(),
        };
    };
    if input == 0 {
        return DoctorCheck {
            name: "curation",
            severity: DoctorSeverity::Warn,
            message: "curation recorded 0 input rows".to_string(),
        };
    }
    let kept_percent = (output as f64) * 100.0 / (input as f64);
    let top_reason = curation
        .rejects
        .as_ref()
        .and_then(|rejects| {
            rejects
                .iter()
                .filter(|(_, count)| **count > 0)
                .max_by_key(|(reason, count)| (**count, (*reason).clone()))
                .map(|(reason, count)| format!(", largest reject reason: {reason} ({count})"))
        })
        .unwrap_or_default();
    let message = format!("curation kept {output}/{input} rows ({kept_percent:.1}%){top_reason}");
    if kept_percent < 50.0 {
        DoctorCheck {
            name: "curation",
            severity: DoctorSeverity::Warn,
            message: format!("{message} -- most of the corpus was discarded"),
        }
    } else {
        DoctorCheck {
            name: "curation",
            severity: DoctorSeverity::Pass,
            message,
        }
    }
}

/// Load a rule set for a planning run: parse, verify, and return the
/// resolved paths. Fail-closed -- a manifest whose report contains any
/// `Fail` check is refused here rather than silently planned with, so
/// `--rule-set` can never load a template/sidecar pair that
/// `renkin doctor rule-set` would reject.
pub fn load_rule_set_for_planning(manifest_path: &str) -> Result<ResolvedRuleSet> {
    let report = build_rule_set_doctor_report(manifest_path)?;
    if report.overall == DoctorSeverity::Fail {
        let failures: Vec<String> = report
            .checks
            .iter()
            .chain(report.templates.iter().flat_map(|r| r.checks.iter()))
            .filter(|c| c.severity == DoctorSeverity::Fail)
            .map(|c| format!("{}: {}", c.name, c.message))
            .collect();
        anyhow::bail!(
            "rule-set manifest {manifest_path} failed validation: {}. Run `renkin doctor \
             rule-set --manifest {manifest_path}` for the full report",
            failures.join("; ")
        );
    }
    let (_, resolved) = parse_rule_set_manifest(manifest_path)?;
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const TEMPLATES: &str = "# Source: curated.smi@sha256:abc\n[C:1]-[C:2](=[O:3])-[NH:6]-[C:5]>>[C:1]-[C:2](=[O:3])-[OH:4].[C:5]-[NH2:6]\t7\n";

    fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(content.as_bytes()).unwrap();
        path
    }

    fn sha(content: &str) -> String {
        crate::sha256_hex(Sha256::digest(content.as_bytes()))
    }

    fn tempdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "renkin-rule-set-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A sidecar the guard actually accepts: keyed by RENKIN's own
    /// template id, and declaring exactly the bonds LHS-minus-RHS gives
    /// for the template (the guard re-derives them and refuses a sidecar
    /// that disagrees).
    fn sidecar_json(template_file_sha256: &str, smirks: &str) -> String {
        format!(
            r#"{{"schema_version": 2, "template_file_sha256": "{template_file_sha256}",
                "templates": {{"smirks-sha256:{tid}": {{
                "smirks_sha256": "smirks-sha256:{tid}",
                "simplified_smirks": "{smirks}", "count": 7,
                "source_occurrences_matched": 7,
                "changed_bonds": [
                    {{"map_a": 2, "map_b": 6, "operation": "delete",
                      "intent": "non_ring", "ring_observations": 0,
                      "non_ring_observations": 7, "ambiguous_observations": 0,
                      "unknown_observations": 0}}
                ]}}}}}}"#,
            tid = sha(smirks),
        )
    }

    fn manifest_json(dir: &Path, with_sidecar: bool) -> PathBuf {
        let templates_sha = sha(TEMPLATES);
        let smirks = TEMPLATES
            .lines()
            .nth(1)
            .unwrap()
            .split('\t')
            .next()
            .unwrap();
        let sidecar_block = if with_sidecar {
            let sidecar = sidecar_json(&templates_sha, smirks);
            write(dir, "sidecar.json", &sidecar);
            format!(
                r#""ring_context_sidecar": {{"path": "sidecar.json", "sha256": "{}",
                   "template_file_sha256": "{templates_sha}", "schema_version": 2,
                   "template_count": 1}},"#,
                sha(&sidecar)
            )
        } else {
            r#""ring_context_sidecar": null,"#.to_string()
        };
        let manifest = format!(
            r#"{{"schema_version": 1, "rule_set_id": "test-rules",
               "templates": {{"path": "templates.smi", "sha256": "{templates_sha}",
                              "line_count": 1}},
               {sidecar_block}
               "corpus": {{"kind": "local_reactions_file", "path": "curated.smi",
                           "sha256": "abc"}},
               "curation": {{"input_row_count": 10, "output_row_count": 8,
                             "reject_count": 2,
                             "rejects": {{"duplicate": 2, "unmapped": 0}},
                             "mapper": "none"}},
               "unknown_future_field": 1}}"#
        );
        write(dir, "rules.json", &manifest)
    }

    #[test]
    fn a_consistent_manifest_passes_and_resolves_relative_paths() {
        let dir = tempdir();
        write(&dir, "templates.smi", TEMPLATES);
        let manifest = manifest_json(&dir, true);
        let report =
            build_rule_set_doctor_report(manifest.to_str().unwrap()).expect("report builds");
        assert_eq!(report.rule_set_id, "test-rules");
        assert_eq!(
            report.overall,
            DoctorSeverity::Pass,
            "unexpected checks: {:?}",
            report.checks
        );
        assert!(report.templates.is_some(), "templates report is nested");
        let resolved = load_rule_set_for_planning(manifest.to_str().unwrap()).unwrap();
        assert_eq!(resolved.templates_path, dir.join("templates.smi"));
        assert_eq!(
            resolved.ring_context_sidecar_path,
            Some(dir.join("sidecar.json"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_sidecar_warns_but_still_loads() {
        let dir = tempdir();
        write(&dir, "templates.smi", TEMPLATES);
        let manifest = manifest_json(&dir, false);
        let report =
            build_rule_set_doctor_report(manifest.to_str().unwrap()).expect("report builds");
        assert_eq!(report.overall, DoctorSeverity::Warn);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.name == "ring_context_sidecar" && c.severity == DoctorSeverity::Warn),
        );
        load_rule_set_for_planning(manifest.to_str().unwrap())
            .expect("a warning must not block planning");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_edited_template_file_fails_closed() {
        let dir = tempdir();
        let manifest = manifest_json(&dir, true);
        // Written after the manifest recorded the original content's hash.
        write(&dir, "templates.smi", &format!("{TEMPLATES}# edited\n"));
        let report =
            build_rule_set_doctor_report(manifest.to_str().unwrap()).expect("report builds");
        assert_eq!(report.overall, DoctorSeverity::Fail);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.name == "templates_sha256" && c.severity == DoctorSeverity::Fail)
        );
        let err = load_rule_set_for_planning(manifest.to_str().unwrap()).unwrap_err();
        assert!(
            format!("{err:#}").contains("templates_sha256"),
            "error must name the failing check: {err:#}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_sidecar_for_another_template_file_fails_closed() {
        let dir = tempdir();
        write(&dir, "templates.smi", TEMPLATES);
        let templates_sha = sha(TEMPLATES);
        // A sidecar that is internally fine, and hashed correctly in the
        // manifest, but was generated from a different template file.
        let sidecar = sidecar_json("0".repeat(64).as_str(), "[C:1]>>[C:1]");
        write(&dir, "other.json", &sidecar);
        let manifest = format!(
            r#"{{"schema_version": 1, "rule_set_id": "mismatched",
               "templates": {{"path": "templates.smi", "sha256": "{templates_sha}"}},
               "ring_context_sidecar": {{"path": "other.json", "sha256": "{}",
                   "template_file_sha256": "{}"}}}}"#,
            sha(&sidecar),
            "0".repeat(64)
        );
        let path = write(&dir, "rules.json", &manifest);
        let report = build_rule_set_doctor_report(path.to_str().unwrap()).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.name == "ring_context_sidecar"
                    && c.severity == DoctorSeverity::Fail
                    && c.message.contains("regenerate"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_sidecar_that_the_guard_rejects_fails_rather_than_passing_the_doctor() {
        // Identity is not usability: this sidecar is hashed correctly and
        // names the right template file, but declares no changed bonds for
        // a template that disconnects one. The guard's own loader refuses
        // it, and validation has to say so here rather than let a planning
        // run discover it.
        let dir = tempdir();
        write(&dir, "templates.smi", TEMPLATES);
        let templates_sha = sha(TEMPLATES);
        let smirks = TEMPLATES
            .lines()
            .nth(1)
            .unwrap()
            .split('\t')
            .next()
            .unwrap();
        let sidecar = format!(
            r#"{{"schema_version": 2, "template_file_sha256": "{templates_sha}",
                "templates": {{"smirks-sha256:{tid}": {{
                "simplified_smirks": "{smirks}", "changed_bonds": []}}}}}}"#,
            tid = sha(smirks),
        );
        write(&dir, "sidecar.json", &sidecar);
        let manifest = format!(
            r#"{{"schema_version": 1, "rule_set_id": "unusable",
               "templates": {{"path": "templates.smi", "sha256": "{templates_sha}"}},
               "ring_context_sidecar": {{"path": "sidecar.json", "sha256": "{}",
                   "template_file_sha256": "{templates_sha}"}}}}"#,
            sha(&sidecar)
        );
        let path = write(&dir, "rules.json", &manifest);
        let report = build_rule_set_doctor_report(path.to_str().unwrap()).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.name == "ring_context_sidecar"
                    && c.severity == DoctorSeverity::Fail
                    && c.message.contains("does not load as a ring-context guard")),
            "unexpected checks: {:?}",
            report.checks
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unsupported_schema_version_fails() {
        let dir = tempdir();
        write(&dir, "templates.smi", TEMPLATES);
        let manifest = format!(
            r#"{{"schema_version": 99, "rule_set_id": "future",
               "templates": {{"path": "templates.smi", "sha256": "{}"}}}}"#,
            sha(TEMPLATES)
        );
        let path = write(&dir, "rules.json", &manifest);
        let report = build_rule_set_doctor_report(path.to_str().unwrap()).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.name == "schema_version" && c.severity == DoctorSeverity::Fail)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_manifest_that_is_not_json_is_an_error_not_a_report() {
        let dir = tempdir();
        let path = write(&dir, "rules.json", "not json at all");
        let err = build_rule_set_doctor_report(path.to_str().unwrap()).unwrap_err();
        assert!(format!("{err:#}").contains("not a valid rule-set manifest"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn curation_that_discarded_most_of_the_corpus_warns() {
        let curation = ManifestCuration {
            input_row_count: Some(1000),
            output_row_count: Some(100),
            reject_count: Some(900),
            rejects: Some(
                [
                    ("unmapped".to_string(), 900u64),
                    ("duplicate".to_string(), 0),
                ]
                .into_iter()
                .collect(),
            ),
            mapper: Some("none".to_string()),
        };
        let check = curation_check(&curation);
        assert_eq!(check.severity, DoctorSeverity::Warn);
        assert!(check.message.contains("unmapped"), "{}", check.message);
        assert!(check.message.contains("10.0%"), "{}", check.message);
    }

    #[test]
    fn an_absolute_path_in_a_manifest_is_used_as_is() {
        let dir = tempdir();
        let templates = write(&dir, "templates.smi", TEMPLATES);
        let manifest = format!(
            r#"{{"schema_version": 1, "rule_set_id": "absolute",
               "templates": {{"path": "{}", "sha256": "{}"}}}}"#,
            templates.to_string_lossy(),
            sha(TEMPLATES)
        );
        let other_dir = tempdir();
        let path = write(&other_dir, "rules.json", &manifest);
        let (_, resolved) = parse_rule_set_manifest(path.to_str().unwrap()).unwrap();
        assert_eq!(resolved.templates_path, templates);
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&other_dir).ok();
    }
}
