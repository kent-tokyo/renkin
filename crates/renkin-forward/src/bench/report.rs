//! Report and manifest schema.

use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct RunProvenance {
    pub renkin_forward_version: String,
    pub template_source: String,
    /// SHA-256 of the raw `--templates` file bytes -- `None` for `embedded`,
    /// where there is no file to hash (see `rules_content_sha256` for a
    /// mode-independent alternative).
    pub rules_file_sha256: Option<String>,
    /// SHA-256 over the canonical (`template_id`, `smirks`) sequence of the
    /// actually-loaded rule set, sorted for order-independence -- populated
    /// for EVERY `template_source` including `embedded`, unlike
    /// `rules_file_sha256`. Catches "the embedded default rule set changed
    /// between runs" (a rebuild against a different `renkin` version), which
    /// `rules_file_sha256: None` cannot.
    pub rules_content_sha256: String,
    pub rules_loaded: usize,
    pub corpus_path: String,
    pub corpus_sha256: String,
    pub train_max_bucket: u32,
    pub val_max_bucket: u32,
    pub split_protocol_version: u32,
    /// SHA-256 of the currently-running executable's own file on disk.
    /// `None` if `std::env::current_exe()` or reading it failed (never a
    /// hard error for the run). NOT part of `reproducibility_sha256` --
    /// Rust builds are not bit-reproducible, so rebuilding from identical
    /// source still changes this value; folding it into the reproducibility
    /// hash would make "same source, same corpus" register as different.
    pub binary_sha256: Option<String>,
    /// SHA-256 of the workspace `Cargo.lock` at compile time -- pins the
    /// entire resolved dependency graph (including chematic's exact
    /// version/source/checksum) as one number, cheaper and more reliable
    /// than hand-parsing individual package entries out of it.
    pub cargo_lock_sha256: String,
    /// SHA-256 over this run's own deterministic configuration (currently:
    /// `template_source`, `split_protocol_version`, `train_max_bucket`,
    /// `val_max_bucket`) -- deliberately EXCLUDES `corpus_path`, a
    /// filesystem path that can differ across machines/invocations even for
    /// byte-identical corpus *content* (`corpus_sha256` already captures
    /// content identity).
    pub config_sha256: String,
    /// SHA-256 over every row's fields EXCEPT `elapsed_ms` (see
    /// `reproducibility_excludes`), in `source_line` order. Two runs on the
    /// same corpus/rules/`--template-source` MUST produce the same value --
    /// `tests/bench.rs::benchmark_is_deterministic_modulo_timing_fields`
    /// asserts this directly.
    pub reproducibility_sha256: String,
    /// Field names never covered by `reproducibility_sha256` (wherever they
    /// appear in a row or in this provenance block), because they are
    /// expected to vary between two otherwise-identical runs (`elapsed_ms`,
    /// `latency_ms`) or because folding them in would make bit-identical
    /// rebuilds of the same source register as non-reproducible
    /// (`binary_sha256`) or make the same corpus content register as
    /// non-reproducible across machines (`corpus_path`).
    pub reproducibility_excludes: Vec<String>,
}

/// Report-level diagnostic totals, transcribed from already-computed sources
/// rather than re-derived independently (see each field's doc comment for
/// its exact source) -- so this struct can never silently disagree with the
/// numbers it's built from.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DiagnosticCounts {
    /// Corpus-load warning counts keyed by [`CorpusLoadWarning::code`] --
    /// transcribed directly from `corpus_warnings`.
    pub warning_counts_by_code: BTreeMap<String, usize>,
    /// Row-wise sum of `BenchRow::application_error_count`.
    pub template_application_errors: usize,
    /// Transcribed from `overall.invalid_outcomes_rejected` (the same value
    /// `invalid_product_rate`'s numerator already uses).
    pub invalid_outcomes_rejected: usize,
    /// Transcribed from `overall.no_op_outcomes_rejected`.
    pub no_op_outcomes_rejected: usize,
    /// Always empty in this harness: `load_templates_strict`/
    /// `load_rules_for_source` reject the whole rule set on any single
    /// rule's parse failure (a hard error before any row is computed), so a
    /// run that completes at all has zero PARTIAL template-parse rejections
    /// by construction. A non-empty map would require `ForwardStats`/rule
    /// loading to grow a genuine per-rule rejection-reason breakdown first
    /// -- not invented here (same reasoning as C1's `train-extracted` hard
    /// error: an honest empty map beats a populated-looking one with no
    /// real data behind it).
    pub template_parse_rejections_by_reason: BTreeMap<String, usize>,
    /// Row-wise sum of `BenchRow::graph_rules_skipped`.
    pub graph_rules_skipped: usize,
    /// Row-wise sum of `BenchRow::templates_attempted`.
    pub templates_attempted: usize,
    /// Row-wise sum of `BenchRow::templates_matched`.
    pub templates_matched: usize,
    /// Transcribed from `overall.n_raw_outcomes` (already the row-wise sum
    /// of `BenchRow::raw_outcomes` over valid rows).
    pub raw_outcomes: usize,
}

pub(super) fn diagnostic_counts(
    rows: &[BenchRow],
    corpus_warnings: &[CorpusLoadWarning],
    overall: &BenchAggregate,
) -> DiagnosticCounts {
    let mut warning_counts_by_code: BTreeMap<String, usize> = BTreeMap::new();
    for w in corpus_warnings {
        *warning_counts_by_code.entry(w.code.clone()).or_insert(0) += 1;
    }
    DiagnosticCounts {
        warning_counts_by_code,
        template_application_errors: rows.iter().map(|r| r.application_error_count).sum(),
        invalid_outcomes_rejected: overall.invalid_outcomes_rejected,
        no_op_outcomes_rejected: overall.no_op_outcomes_rejected,
        template_parse_rejections_by_reason: BTreeMap::new(),
        graph_rules_skipped: rows.iter().map(|r| r.graph_rules_skipped).sum(),
        templates_attempted: rows.iter().map(|r| r.templates_attempted).sum(),
        templates_matched: rows.iter().map(|r| r.templates_matched).sum(),
        raw_outcomes: overall.n_raw_outcomes,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub schema_version: u32,
    pub provenance: RunProvenance,
    pub corpus_stats: CorpusLoadStats,
    pub corpus_warnings: Vec<CorpusLoadWarning>,
    pub diagnostics: DiagnosticCounts,
    /// All rows, all splits combined.
    pub overall: BenchAggregate,
    /// Keyed `"train"`/`"val"`/`"test"` -- a row with `split == "unknown"`
    /// (an invalid-input row whose group key couldn't be computed) is
    /// counted in `overall` but not in any of these three.
    pub by_split: BTreeMap<String, BenchAggregate>,
    /// Keyed by dimension name: `reaction_class`, `num_reactants`,
    /// `accepted_product_arity`, `stereochemistry_presence`,
    /// `template_source`, `candidate_pool_size`, `failure_reason`,
    /// `input_status`, `proposal_status`, `ranking_status`, `stereo_status`.
    pub breakdowns: BTreeMap<String, Vec<BenchBreakdownBucket>>,
}

/// Portable, compact record of the benchmark inputs and protocol. Unlike
/// `RunProvenance`, this is intended to be shared as the comparison contract
/// without distributing the row-level benchmark output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkManifest {
    pub schema_version: u32,
    pub corpus_schema_version: u32,
    pub report_schema_version: u32,
    pub split_protocol_version: u32,
    pub train_max_bucket: u32,
    pub val_max_bucket: u32,
    pub renkin_forward_version: String,
    pub template_source: String,
    pub rules_content_sha256: String,
    pub rules_file_sha256: Option<String>,
    pub rules_loaded: usize,
    pub corpus_sha256: String,
    pub config_sha256: String,
    pub reproducibility_sha256: String,
}

impl BenchmarkManifest {
    pub fn from_report(report: &BenchReport) -> Self {
        let provenance = &report.provenance;
        Self {
            schema_version: FORWARD_BENCH_MANIFEST_SCHEMA_VERSION,
            corpus_schema_version: FORWARD_BENCH_CORPUS_SCHEMA_VERSION,
            report_schema_version: report.schema_version,
            split_protocol_version: provenance.split_protocol_version,
            train_max_bucket: provenance.train_max_bucket,
            val_max_bucket: provenance.val_max_bucket,
            renkin_forward_version: provenance.renkin_forward_version.clone(),
            template_source: provenance.template_source.clone(),
            rules_content_sha256: provenance.rules_content_sha256.clone(),
            rules_file_sha256: provenance.rules_file_sha256.clone(),
            rules_loaded: provenance.rules_loaded,
            corpus_sha256: provenance.corpus_sha256.clone(),
            config_sha256: provenance.config_sha256.clone(),
            reproducibility_sha256: provenance.reproducibility_sha256.clone(),
        }
    }

    pub fn verify_against_report(&self, report: &BenchReport) -> Result<()> {
        let expected = Self::from_report(report);
        let mut mismatches = Vec::new();

        macro_rules! compare {
            ($field:ident) => {
                if self.$field != expected.$field {
                    mismatches.push(format!(
                        "{}: manifest={:?}, current={:?}",
                        stringify!($field),
                        self.$field,
                        expected.$field
                    ));
                }
            };
        }

        compare!(schema_version);
        compare!(corpus_schema_version);
        compare!(report_schema_version);
        compare!(split_protocol_version);
        compare!(train_max_bucket);
        compare!(val_max_bucket);
        compare!(renkin_forward_version);
        compare!(template_source);
        compare!(rules_content_sha256);
        compare!(rules_file_sha256);
        compare!(rules_loaded);
        compare!(corpus_sha256);
        compare!(config_sha256);
        compare!(reproducibility_sha256);

        if mismatches.is_empty() {
            Ok(())
        } else {
            bail!(
                "benchmark manifest verification failed:\n{}",
                mismatches.join("\n")
            )
        }
    }
}

pub struct BenchOutcome {
    pub rows: Vec<BenchRow>,
    pub report: BenchReport,
}
