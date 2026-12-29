//! `renkin stock`.

use crate::cli::evidence::write_two_artifacts_atomically;
use crate::cli::util::flag_present;
use crate::cli::util::flag_value;
use crate::cli::util::same_path;
use anyhow::{Context, Result, bail};
use renkin::chem_env;
use renkin::compiled_stock;
use renkin::io_limits::read_bounded_text_file;
use renkin::stock_import;
use renkin::vendor_stock;
use serde::Serialize;

// ── Stock CSV support ──────────────────────────────────────────────────────

pub(crate) struct StockEntry {
    pub(crate) smiles: String,
    pub(crate) name: Option<String>,
    pub(crate) vendor: Option<String>,
    pub(crate) price_jpy: Option<f64>,
    pub(crate) hazard: Option<String>,
    pub(crate) available: bool,
}

/// Parse a stock CSV file.
/// Header (first non-comment line) and comment lines starting with `#` are skipped.
/// Columns: smiles, name, vendor, price_jpy, amount, hazard, available
pub(crate) fn load_stock_csv(path: &str) -> Result<Vec<StockEntry>> {
    let content = read_bounded_text_file(path, "stock CSV")?;
    let mut first = true;
    Ok(content
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            // skip header row
            if first {
                let is_header = l.to_ascii_lowercase().starts_with("smiles");
                first = false; // won't trigger again; closure captures mut ref
                if is_header {
                    return None;
                }
            }
            let cols: Vec<&str> = l.splitn(8, ',').collect();
            let smiles = cols.first()?.trim().to_string();
            if smiles.is_empty() {
                return None;
            }
            Some(StockEntry {
                smiles,
                name: cols
                    .get(1)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                vendor: cols
                    .get(2)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                price_jpy: cols.get(3).and_then(|s| s.trim().parse::<f64>().ok()),
                hazard: cols
                    .get(5)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                available: cols
                    .get(6)
                    .map(|s| s.trim().eq_ignore_ascii_case("true"))
                    .unwrap_or(true),
            })
        })
        .collect::<Vec<_>>())
}

pub(crate) fn run_stock(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    match cmd {
        "import" => stock_import_cli(&args[1..])?,
        "compile" => stock_compile_cli(&args[1..])?,
        "default-info" => {
            // Which default stock this process resolves, and its identity.
            println!(
                "{}",
                serde_json::to_string_pretty(&renkin::default_stock::describe_default())?
            );
        }
        "stats" => {
            let path = args.get(1).map(|s| s.as_str()).unwrap_or("data/stock.csv");
            let entries = load_stock_csv(path)?;
            if entries.is_empty() {
                println!("No entries found in {path}");
                return Ok(());
            }
            let available = entries.iter().filter(|e| e.available).count();
            let priced: Vec<f64> = entries.iter().filter_map(|e| e.price_jpy).collect();
            let (pmin, pmax) = if priced.is_empty() {
                ("—".to_string(), "—".to_string())
            } else {
                let mn = priced.iter().cloned().fold(f64::INFINITY, f64::min);
                let mx = priced.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                (format!("{mn:.0}"), format!("{mx:.0}"))
            };
            let mut hazards: Vec<&str> =
                entries.iter().filter_map(|e| e.hazard.as_deref()).collect();
            hazards.sort_unstable();
            hazards.dedup();
            println!("Stock: {path}");
            println!("  Entries   : {}", entries.len());
            println!("  Available : {available}");
            println!("  Priced    : {} / {}", priced.len(), entries.len());
            println!("  Price JPY : {pmin} – {pmax}");
            println!(
                "  Hazards   : {}",
                if hazards.is_empty() {
                    "none".to_string()
                } else {
                    hazards.join(", ")
                }
            );
            let mut vendors: Vec<&str> =
                entries.iter().filter_map(|e| e.vendor.as_deref()).collect();
            vendors.sort_unstable();
            vendors.dedup();
            if !vendors.is_empty() {
                println!("  Vendors   : {}", vendors.join(", "));
            }
        }
        "validate" => {
            let path = args.get(1).map(|s| s.as_str()).unwrap_or("data/stock.csv");
            let entries = load_stock_csv(path)?;
            let mut valid = 0usize;
            let mut invalid: Vec<String> = Vec::new();
            for e in &entries {
                if chem_env::mol_from_smiles(&e.smiles).is_ok() {
                    valid += 1;
                } else {
                    let label = e.name.as_deref().unwrap_or("?");
                    invalid.push(format!("{} ({})", e.smiles, label));
                }
            }
            println!("Valid: {valid}  Invalid: {}", invalid.len());
            for s in &invalid {
                println!("  INVALID SMILES: {s}");
            }
        }
        "coverage" => {
            let targets_path = args.get(1).map(|s| s.as_str()).unwrap_or("targets.smi");
            let stock_path = args.get(2).map(|s| s.as_str()).unwrap_or("data/stock.csv");
            let entries = load_stock_csv(stock_path)?;
            let stock_set: std::collections::HashSet<&str> =
                entries.iter().map(|e| e.smiles.as_str()).collect();
            let targets_content = read_bounded_text_file(targets_path, "targets file")?;
            let targets: Vec<String> = targets_content
                .lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.split_whitespace().next().unwrap_or(l).to_string())
                .collect();
            let in_stock: Vec<&str> = targets
                .iter()
                .filter(|t| stock_set.contains(t.as_str()))
                .map(|t| t.as_str())
                .collect();
            println!(
                "Targets: {}  In stock: {}  Not in stock: {}",
                targets.len(),
                in_stock.len(),
                targets.len() - in_stock.len()
            );
        }
        "vendor-index" => {
            let path = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("vendor-index requires a CSV/TSV path"))?;
            let content = read_bounded_text_file(path, "vendor table")?;
            let records = vendor_stock::import_vendor_table(&content, None)?;
            let index = vendor_stock::VendorStockIndex::from_records(records)?;
            println!(
                "{{\"schema_version\":{},\"records\":{},\"unique_inchikeys\":{}}}",
                vendor_stock::VENDOR_STOCK_SCHEMA_VERSION,
                index.records().len(),
                index.unique_inchi_keys()
            );
        }
        "vendor-match" => {
            let path = args
                .get(1)
                .ok_or_else(|| anyhow::anyhow!("vendor-match requires a CSV/TSV path"))?;
            let smiles = args
                .get(2)
                .ok_or_else(|| anyhow::anyhow!("vendor-match requires a query SMILES"))?;
            let max_mode = parse_vendor_match_mode(args.get(3).map(String::as_str))?;
            let content = read_bounded_text_file(path, "vendor table")?;
            let index = vendor_stock::VendorStockIndex::from_records(
                vendor_stock::import_vendor_table(&content, None)?,
            )?;
            match index.lookup(smiles, max_mode)? {
                Some(found) => println!("{}", serde_json::to_string(&found)?),
                None => println!("null"),
            }
        }
        _ => {
            println!(
                "Usage: renkin stock <import|compile|default-info|stats|validate|coverage|vendor-index|vendor-match> [args...]"
            );
            println!("  import --input <in.smi> --output <out.smi> --manifest <out.manifest.json>");
            println!(
                "         --source-label <label> [--source-revision <rev>] [--license <license>]"
            );
            println!(
                "         [--fail-on-rejection] [--force] — deterministic .smi import + provenance manifest"
            );
            println!(
                "  compile --input <in.smi> --output <out.rstock> [--fail-on-rejection] [--force]"
            );
            println!(
                "                                      — compile an integrity-checked fast-load snapshot"
            );
            println!(
                "  default-info                      — which default stock this process resolves (source, count, sha256)"
            );
            println!("  stats <file.csv>                  — summary statistics");
            println!("  validate <file.csv>               — check SMILES validity");
            println!("  coverage <targets.smi> <file.csv> — check which targets are in stock");
            println!("  vendor-index <file.csv|tsv>       — build and summarize a vendor index");
            println!(
                "  vendor-match <file> <SMILES> [exact|parent-ignoring-salts|stereo-ignored|tautomer-related]"
            );
        }
    }
    Ok(())
}

/// `renkin stock compile --input <path> --output <path>
/// [--fail-on-rejection] [--force]` canonicalizes through the same importer as
/// `stock import`, then stores the identities in a versioned fast-load
/// snapshot. The resulting artifact can be passed anywhere a normal
/// `--building-blocks` path is accepted; `ChemEnv::load` detects its magic.
pub(crate) fn stock_compile_cli(args: &[String]) -> Result<()> {
    let input_path =
        flag_value(args, "--input").context("renkin stock compile: --input <path> is required")?;
    let output_path = flag_value(args, "--output")
        .context("renkin stock compile: --output <path> is required")?;
    let fail_on_rejection = flag_present(args, "--fail-on-rejection");
    let force = flag_present(args, "--force");

    if same_path(input_path, output_path) {
        bail!(
            "renkin stock compile: --input and --output must not be the same path ({input_path:?})"
        );
    }
    if !std::path::Path::new(output_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rstock"))
    {
        bail!("renkin stock compile: --output must use the .rstock extension");
    }
    if !force && std::path::Path::new(output_path).exists() {
        bail!(
            "renkin stock compile: --output {output_path:?} already exists (use --force to overwrite)"
        );
    }

    let options = stock_import::StockImportOptions {
        source_label: "compiled-stock-source".to_string(),
        source_revision: None,
        license: None,
    };
    let (accepted, import_manifest) =
        stock_import::import_stock_from_path(std::path::Path::new(input_path), &options)
            .with_context(|| {
                format!("renkin stock compile: failed to import --input {input_path:?}")
            })?;
    let artifact = compiled_stock::render_compiled_stock(&accepted, &import_manifest.input_sha256)?;

    static COMPILED_STOCK_TMP_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let tmp_id = COMPILED_STOCK_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = format!(
        "{output_path}.compiled-stock-tmp-{}-{tmp_id}",
        std::process::id()
    );
    let write_result = (|| -> Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .with_context(|| format!("failed to create compiled-stock temp file {tmp_path:?}"))?;
        file.write_all(&artifact)
            .with_context(|| format!("failed to write compiled-stock temp file {tmp_path:?}"))?;
        file.sync_all()
            .with_context(|| format!("failed to sync compiled-stock temp file {tmp_path:?}"))?;
        std::fs::rename(&tmp_path, output_path).with_context(|| {
            format!("failed to move compiled stock into place at {output_path:?}")
        })?;
        Ok(())
    })();
    if write_result.is_err() {
        std::fs::remove_file(&tmp_path).ok();
    }
    write_result?;

    if import_manifest.rejected_rows > 0 {
        eprintln!(
            "warning: {} of {} stock rows were rejected while compiling ({:?})",
            import_manifest.rejected_rows,
            import_manifest.input_rows,
            import_manifest.rejection_reasons
        );
    }

    #[derive(Serialize)]
    struct StockCompileSummary<'a> {
        schema_version: u32,
        input_path: &'a str,
        output_path: &'a str,
        source_sha256: &'a str,
        content_sha256: String,
        molecule_count: usize,
        rejected_rows: u64,
        duplicate_rows: u64,
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&StockCompileSummary {
            schema_version: compiled_stock::COMPILED_STOCK_SCHEMA_VERSION,
            input_path,
            output_path,
            source_sha256: &import_manifest.input_sha256,
            content_sha256: compiled_stock::semantic_content_sha256(
                accepted.iter().map(String::as_str)
            ),
            molecule_count: accepted.len(),
            rejected_rows: import_manifest.rejected_rows,
            duplicate_rows: import_manifest.duplicate_rows,
        })?
    );

    if fail_on_rejection && import_manifest.rejected_rows > 0 {
        bail!(
            "renkin stock compile: --fail-on-rejection: {} rows were rejected (compiled artifact was still written to {output_path:?})",
            import_manifest.rejected_rows
        );
    }
    Ok(())
}

pub(crate) fn parse_vendor_match_mode(value: Option<&str>) -> Result<vendor_stock::MatchMode> {
    match value.unwrap_or("exact") {
        "exact" => Ok(vendor_stock::MatchMode::Exact),
        "parent-ignoring-salts" => Ok(vendor_stock::MatchMode::ParentIgnoringSalts),
        "stereo-ignored" => Ok(vendor_stock::MatchMode::StereoIgnored),
        "tautomer-related" => Ok(vendor_stock::MatchMode::TautomerRelated),
        other => anyhow::bail!(
            "unknown vendor match mode '{other}' (expected exact, parent-ignoring-salts, stereo-ignored, or tautomer-related)"
        ),
    }
}

/// `renkin stock import --input <path> --output <path> --manifest <path>
/// --source-label <label> [--source-revision <rev>] [--license <license>]
/// [--fail-on-rejection] [--force]` -- CLI wrapper around
/// `stock_import::import_stock_from_path`, the sole source of the actual
/// canonicalize/dedup/manifest logic (never reimplemented here). Writes
/// both the output `.smi` and the manifest JSON to temp files first, then
/// renames both into place (`write_two_artifacts_atomically`), so a crash
/// or write failure never leaves a stale/partial destination pair.
/// Rejected/duplicate rows never abort the import by themselves -- only
/// `--fail-on-rejection` turns a nonzero `rejected_rows` into a nonzero
/// exit code, and even then the artifacts are still written first (a
/// rejected-but-imported run leaves useful output on disk, not nothing).
/// stdout carries only the machine-readable summary JSON; progress
/// warnings go to stderr.
pub(crate) fn stock_import_cli(args: &[String]) -> Result<()> {
    let input_path =
        flag_value(args, "--input").context("renkin stock import: --input <path> is required")?;
    let output_path =
        flag_value(args, "--output").context("renkin stock import: --output <path> is required")?;
    let manifest_path = flag_value(args, "--manifest")
        .context("renkin stock import: --manifest <path> is required")?;
    let source_label = flag_value(args, "--source-label")
        .context("renkin stock import: --source-label <label> is required")?;
    let source_revision = flag_value(args, "--source-revision").map(str::to_string);
    let license = flag_value(args, "--license").map(str::to_string);
    let fail_on_rejection = flag_present(args, "--fail-on-rejection");
    let force = flag_present(args, "--force");

    if same_path(input_path, output_path) {
        bail!(
            "renkin stock import: --input and --output must not be the same path ({input_path:?})"
        );
    }
    if same_path(input_path, manifest_path) {
        bail!(
            "renkin stock import: --input and --manifest must not be the same path ({input_path:?})"
        );
    }
    if same_path(output_path, manifest_path) {
        bail!(
            "renkin stock import: --output and --manifest must not be the same path ({output_path:?})"
        );
    }
    if !force && std::path::Path::new(output_path).exists() {
        bail!(
            "renkin stock import: --output {output_path:?} already exists (use --force to overwrite)"
        );
    }
    if !force && std::path::Path::new(manifest_path).exists() {
        bail!(
            "renkin stock import: --manifest {manifest_path:?} already exists (use --force to overwrite)"
        );
    }

    let options = stock_import::StockImportOptions {
        source_label: source_label.to_string(),
        source_revision,
        license,
    };
    let (accepted, manifest) =
        stock_import::import_stock_from_path(std::path::Path::new(input_path), &options)
            .with_context(|| {
                format!("renkin stock import: failed to import --input {input_path:?}")
            })?;

    let output_bytes = stock_import::render_output(&accepted);
    let manifest_json = serde_json::to_string_pretty(&manifest)?;

    write_two_artifacts_atomically(
        output_path,
        &output_bytes,
        manifest_path,
        manifest_json.as_bytes(),
    )?;

    if manifest.rejected_rows > 0 {
        eprintln!(
            "warning: {} of {} input rows were rejected ({:?}) -- see {manifest_path:?}",
            manifest.rejected_rows, manifest.input_rows, manifest.rejection_reasons
        );
    }
    if manifest.duplicate_rows > 0 {
        eprintln!(
            "warning: {} input rows were in-file duplicates (kept first occurrence only) -- \
             see {manifest_path:?}",
            manifest.duplicate_rows
        );
    }

    #[derive(Serialize)]
    struct StockImportCliSummary<'a> {
        output_path: &'a str,
        manifest_path: &'a str,
        manifest: &'a stock_import::StockManifest,
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&StockImportCliSummary {
            output_path,
            manifest_path,
            manifest: &manifest,
        })?
    );

    if fail_on_rejection && manifest.rejected_rows > 0 {
        bail!(
            "renkin stock import: --fail-on-rejection: {} rows were rejected (artifacts were \
             still written to {output_path:?} / {manifest_path:?})",
            manifest.rejected_rows
        );
    }

    Ok(())
}

#[cfg(test)]
mod stock_import_cli_tests {
    use super::*;
    use crate::cli::doctor::{
        StockDoctorReport, build_stock_doctor_report, build_template_doctor_report,
    };
    use crate::cli::search_cmd::output::SearchProfileMetadata;
    use renkin::template_doctor::{DoctorCheck as StockDoctorCheck, DoctorSeverity};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "renkin_stock_import_cli_unit_{label}_{}_{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // ── write_two_artifacts_atomically ──────────────────────────────────

    #[test]
    fn atomic_write_rolls_back_output_when_second_rename_fails() {
        let dir = unique_temp_dir("atomicity");
        let path_a = dir.join("out.smi");
        // A pre-existing directory at path_b makes `fs::rename(tmp_b, path_b)`
        // fail deterministically (can't rename a file onto a directory).
        let path_b = dir.join("out.manifest.json");
        std::fs::create_dir_all(&path_b).unwrap();

        let result = write_two_artifacts_atomically(
            path_a.to_str().unwrap(),
            b"content-a",
            path_b.to_str().unwrap(),
            b"content-b",
        );
        assert!(result.is_err(), "{result:?}");
        assert!(
            !path_a.exists(),
            "output must be rolled back to 'did not exist' when the manifest rename fails \
             and output didn't exist before this call"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atomic_write_succeeds_when_both_renames_succeed() {
        let dir = unique_temp_dir("atomicity_ok");
        let path_a = dir.join("out.smi");
        let path_b = dir.join("out.manifest.json");
        write_two_artifacts_atomically(
            path_a.to_str().unwrap(),
            b"content-a",
            path_b.to_str().unwrap(),
            b"content-b",
        )
        .unwrap();
        assert_eq!(std::fs::read(&path_a).unwrap(), b"content-a");
        assert_eq!(std::fs::read(&path_b).unwrap(), b"content-b");
        // No leftover temp files.
        assert!(!dir.join("out.smi.stock-import-tmp").exists());
        assert!(!dir.join("out.manifest.json.stock-import-tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── build_stock_doctor_report ────────────────────────────────────────

    /// Writes a real stock/manifest pair (via the actual `import_stock`
    /// core, not hand-authored JSON) into a fresh temp dir and returns
    /// (stock_path, manifest_path, input_path, the manifest). Each
    /// "altered" test below tampers with the written files, not this
    /// helper's output, so the untampered baseline always matches what
    /// `stock_import` itself would really produce.
    fn setup_stock_and_manifest(
        dir: &std::path::Path,
        source_revision: Option<&str>,
        license: Option<&str>,
    ) -> (String, String, String, stock_import::StockManifest) {
        let input = "CCO ethanol\nCC(=O)O acetic\n";
        let input_path = dir.join("input.smi");
        std::fs::write(&input_path, input).unwrap();

        let options = stock_import::StockImportOptions {
            source_label: "unit-test".to_string(),
            source_revision: source_revision.map(str::to_string),
            license: license.map(str::to_string),
        };
        let (accepted, manifest) = stock_import::import_stock(input.as_bytes(), &options).unwrap();

        let stock_path = dir.join("stock.smi");
        let manifest_path = dir.join("stock.manifest.json");
        std::fs::write(&stock_path, stock_import::render_output(&accepted)).unwrap();
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        (
            stock_path.to_str().unwrap().to_string(),
            manifest_path.to_str().unwrap().to_string(),
            input_path.to_str().unwrap().to_string(),
            manifest,
        )
    }

    fn find_check<'a>(report: &'a StockDoctorReport, name: &str) -> &'a StockDoctorCheck {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no check named {name:?} in {report:?}"))
    }

    #[test]
    fn doctor_report_all_consistent_is_pass() {
        let dir = unique_temp_dir("all_consistent");
        let (stock_path, manifest_path, input_path, _) =
            setup_stock_and_manifest(&dir, Some("rev-1"), Some("CC0"));
        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
            "--input".to_string(),
            input_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Pass, "{report:?}");
        for check in &report.checks {
            assert_eq!(check.severity, DoctorSeverity::Pass, "{report:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_altered_stock_hash_is_fail() {
        let dir = unique_temp_dir("altered_hash");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut bytes = std::fs::read(&stock_path).unwrap();
        bytes.push(b'\n');
        std::fs::write(&stock_path, bytes).unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "output_hash").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_altered_manifest_counts_is_fail() {
        let dir = unique_temp_dir("altered_counts");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        value["input_rows"] = serde_json::json!(999);
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "manifest_arithmetic").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_normalization_mismatch_is_fail() {
        let dir = unique_temp_dir("norm_mismatch");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        let current = !value["normalization"]["remove_explicit_h"]
            .as_bool()
            .unwrap();
        value["normalization"]["remove_explicit_h"] = serde_json::json!(current);
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "normalization_contract").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_importer_version_difference_is_warn_only() {
        let dir = unique_temp_dir("version_diff");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        value["importer_version"] = serde_json::json!("0.0.1-fake");
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(
            find_check(&report, "importer_version").severity,
            DoctorSeverity::Warn,
            "{report:?}"
        );
        assert_eq!(
            report.overall,
            DoctorSeverity::Warn,
            "an importer_version-only difference must not escalate the overall verdict to \
             Fail: {report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_missing_revision_and_license_is_warn_only() {
        let dir = unique_temp_dir("missing_provenance");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        let check = find_check(&report, "source_provenance");
        assert_eq!(check.severity, DoctorSeverity::Warn, "{report:?}");
        assert!(check.message.contains("source_revision"), "{check:?}");
        assert!(check.message.contains("license"), "{check:?}");
        assert_eq!(
            report.overall,
            DoctorSeverity::Warn,
            "missing optional provenance must not escalate the overall verdict to Fail: \
             {report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_input_hash_mismatch_is_fail() {
        let dir = unique_temp_dir("input_hash_mismatch");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let wrong_input_path = dir.join("wrong_input.smi");
        std::fs::write(&wrong_input_path, "CCCC not the original input\n").unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
            "--input".to_string(),
            wrong_input_path.to_str().unwrap().to_string(),
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "input_hash").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_unsupported_schema_version_is_fail() {
        let dir = unique_temp_dir("bad_schema");
        let (stock_path, manifest_path, _, _) = setup_stock_and_manifest(&dir, None, None);
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        value["schema_version"] = serde_json::json!(999);
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path,
        ];
        let report = build_stock_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_check(&report, "schema_version").severity,
            DoctorSeverity::Fail,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn doctor_report_missing_required_flag_is_invocation_error() {
        let err =
            build_stock_doctor_report(&["--manifest".to_string(), "x".to_string()]).unwrap_err();
        assert!(format!("{err:#}").contains("--stock"), "{err:#}");
    }

    #[test]
    fn doctor_report_malformed_manifest_json_is_invocation_error() {
        let dir = unique_temp_dir("malformed_manifest");
        let (stock_path, _, _, _) = setup_stock_and_manifest(&dir, None, None);
        let manifest_path = dir.join("not_json.manifest.json");
        std::fs::write(&manifest_path, "not valid json").unwrap();

        let args = vec![
            "--stock".to_string(),
            stock_path,
            "--manifest".to_string(),
            manifest_path.to_str().unwrap().to_string(),
        ];
        assert!(build_stock_doctor_report(&args).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn find_template_check<'a>(
        report: &'a renkin::template_doctor::TemplateDoctorReport,
        name: &str,
    ) -> &'a StockDoctorCheck {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no {name} check in {report:?}"))
    }

    #[test]
    fn template_doctor_pinned_source_and_all_applicable_is_pass() {
        let dir = unique_temp_dir("template_doctor_pass");
        let path = dir.join("templates.smi");
        std::fs::write(
            &path,
            "# Source: bisectgroup/USPTO_50K@08a575f0546b2be57242997fd45f684d6814d5a9\n\
             [C:1][OH:2]>>[C:1]=O\t5\n",
        )
        .unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Pass, "{report:?}");
        assert_eq!(
            find_template_check(&report, "source_header").severity,
            DoctorSeverity::Pass
        );
        assert_eq!(
            find_template_check(&report, "load_success").severity,
            DoctorSeverity::Pass
        );
        assert_eq!(
            find_template_check(&report, "concrete_application").severity,
            DoctorSeverity::Pass
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_unpinned_source_is_warn_not_fail() {
        let dir = unique_temp_dir("template_doctor_unpinned");
        let path = dir.join("templates.smi");
        std::fs::write(
            &path,
            "# Source: bisectgroup/USPTO_50K (train split)\n[C:1][OH:2]>>[C:1]=O\t5\n",
        )
        .unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Warn, "{report:?}");
        assert_eq!(
            find_template_check(&report, "source_header").severity,
            DoctorSeverity::Warn
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_missing_source_header_is_warn() {
        let dir = unique_temp_dir("template_doctor_no_header");
        let path = dir.join("templates.smi");
        std::fs::write(&path, "[C:1][OH:2]>>[C:1]=O\t5\n").unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(
            find_template_check(&report, "source_header").severity,
            DoctorSeverity::Warn
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_unparseable_line_is_warn_not_fail() {
        let dir = unique_temp_dir("template_doctor_rejected_line");
        let path = dir.join("templates.smi");
        std::fs::write(
            &path,
            "[C:1][OH:2]>>[C:1]=O\t5\nthis is not valid smirks at all\t1\n",
        )
        .unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(
            find_template_check(&report, "load_success").severity,
            DoctorSeverity::Warn,
            "{report:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_empty_file_is_fail() {
        let dir = unique_temp_dir("template_doctor_empty");
        let path = dir.join("templates.smi");
        std::fs::write(&path, "# Source: nothing here\n").unwrap();

        let args = vec![
            "--templates".to_string(),
            path.to_str().unwrap().to_string(),
        ];
        let report = build_template_doctor_report(&args).unwrap();
        assert_eq!(report.overall, DoctorSeverity::Fail, "{report:?}");
        assert_eq!(
            find_template_check(&report, "load_success").severity,
            DoctorSeverity::Fail
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn template_doctor_missing_required_flag_is_invocation_error() {
        let err = build_template_doctor_report(&[]).unwrap_err();
        assert!(format!("{err:#}").contains("--templates"));
    }

    #[test]
    fn template_doctor_missing_file_is_invocation_error() {
        let args = vec![
            "--templates".to_string(),
            "/nonexistent/path/templates.smi".to_string(),
        ];
        assert!(build_template_doctor_report(&args).is_err());
    }

    #[test]
    fn search_profile_metadata_serializes_effective_budget_contract() {
        let metadata = SearchProfileMetadata {
            schema_version: 1,
            name: "balanced".to_owned(),
            effective_search_mode: "recovery",
            baseline_depth: 5,
            baseline_beam_width: 100,
            recovery_depth: Some(6),
            recovery_beam_width: Some(200),
            recovery_timeout_secs: Some(15),
            beam_diversity_slots: 0,
            recovery_stage_policy: Some("native"),
        };

        let value = serde_json::to_value(metadata).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["name"], "balanced");
        assert_eq!(value["baseline_depth"], 5);
        assert_eq!(value["recovery_beam_width"], 200);
        assert_eq!(value["recovery_stage_policy"], "native");
    }
}
