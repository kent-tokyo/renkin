//! `renkin doctor`.

use crate::cli::util::flag_value;
use anyhow::{Context, Result};
use renkin::io_limits::read_bounded_text_file;
use renkin::stock_import;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// `renkin doctor`'s severity and per-check types now live in the library
/// (`renkin::template_doctor`) so the Python and library surfaces can
/// validate a rule-set file before planning with it (Issue #296 item 5).
/// The stock doctor keeps using them under its original local names.
use renkin::template_doctor::{DoctorCheck as StockDoctorCheck, DoctorSeverity};

#[derive(Debug, Serialize)]
pub(crate) struct StockDoctorReport {
    pub(crate) stock_path: String,
    pub(crate) manifest_path: String,
    pub(crate) input_path: Option<String>,
    pub(crate) overall: DoctorSeverity,
    pub(crate) checks: Vec<StockDoctorCheck>,
}

/// Pure report-building logic for `renkin doctor stock`, kept separate
/// from the CLI's exit-code side effects (`doctor_stock` below) so it can
/// be unit-tested directly without spawning a subprocess. Returns `Err`
/// only for invocation-level problems -- missing/unreadable required
/// files, or a manifest that isn't even valid JSON for the current
/// `StockManifest` shape -- the CLI wrapper maps those to exit code 2.
/// Every check the report itself records (schema_version disagreement,
/// hash mismatches, ...) is a findable, reportable condition, not an
/// invocation error, and always yields `Ok(report)` with that check's own
/// severity set to `Fail`/`Warn` rather than aborting the whole report.
pub(crate) fn build_stock_doctor_report(args: &[String]) -> Result<StockDoctorReport> {
    let stock_path =
        flag_value(args, "--stock").context("renkin doctor stock: --stock <path> is required")?;
    let manifest_path = flag_value(args, "--manifest")
        .context("renkin doctor stock: --manifest <path> is required")?;
    let input_path = flag_value(args, "--input");

    let stock_bytes =
        read_bounded_text_file(stock_path, "renkin doctor stock --stock")?.into_bytes();
    let manifest_text = read_bounded_text_file(manifest_path, "renkin doctor stock --manifest")?;
    let manifest: stock_import::StockManifest =
        serde_json::from_str(&manifest_text).with_context(|| {
            format!("renkin doctor stock: {manifest_path:?} is not a valid stock manifest")
        })?;
    let input_bytes = input_path
        .map(|p| read_bounded_text_file(p, "renkin doctor stock --input").map(String::into_bytes))
        .transpose()?;

    let mut checks = Vec::new();

    checks.push(
        if manifest.schema_version == stock_import::STOCK_MANIFEST_SCHEMA_VERSION {
            StockDoctorCheck {
                name: "schema_version",
                severity: DoctorSeverity::Pass,
                message: format!("schema_version {} is supported", manifest.schema_version),
            }
        } else {
            StockDoctorCheck {
                name: "schema_version",
                severity: DoctorSeverity::Fail,
                message: format!(
                    "manifest schema_version {} is not supported by this build (expects {})",
                    manifest.schema_version,
                    stock_import::STOCK_MANIFEST_SCHEMA_VERSION
                ),
            }
        },
    );

    let stock_actual_sha256 = format!(
        "sha256:{}",
        renkin::sha256_hex(Sha256::digest(&stock_bytes))
    );
    checks.push(if stock_actual_sha256 == manifest.output_sha256 {
        StockDoctorCheck {
            name: "output_hash",
            severity: DoctorSeverity::Pass,
            message: "stock file SHA-256 matches manifest.output_sha256".to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "output_hash",
            severity: DoctorSeverity::Fail,
            message: format!(
                "stock file SHA-256 {stock_actual_sha256} does not match manifest.output_sha256 {}",
                manifest.output_sha256
            ),
        }
    });

    if let (Some(input_path), Some(input_bytes)) = (input_path, &input_bytes) {
        let input_actual_sha256 =
            format!("sha256:{}", renkin::sha256_hex(Sha256::digest(input_bytes)));
        checks.push(if input_actual_sha256 == manifest.input_sha256 {
            StockDoctorCheck {
                name: "input_hash",
                severity: DoctorSeverity::Pass,
                message: format!("{input_path} SHA-256 matches manifest.input_sha256"),
            }
        } else {
            StockDoctorCheck {
                name: "input_hash",
                severity: DoctorSeverity::Fail,
                message: format!(
                    "{input_path} SHA-256 {input_actual_sha256} does not match \
                     manifest.input_sha256 {}",
                    manifest.input_sha256
                ),
            }
        });
    }

    let arithmetic_ok = manifest.input_rows == manifest.accepted_rows + manifest.rejected_rows
        && manifest.accepted_rows == manifest.unique_structures + manifest.duplicate_rows;
    checks.push(if arithmetic_ok {
        StockDoctorCheck {
            name: "manifest_arithmetic",
            severity: DoctorSeverity::Pass,
            message: "manifest row counts are internally consistent".to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "manifest_arithmetic",
            severity: DoctorSeverity::Fail,
            message: format!(
                "manifest row counts are NOT internally consistent (input_rows={}, \
                 accepted_rows={}, rejected_rows={}, unique_structures={}, duplicate_rows={})",
                manifest.input_rows,
                manifest.accepted_rows,
                manifest.rejected_rows,
                manifest.unique_structures,
                manifest.duplicate_rows
            ),
        }
    });

    let stock_text = String::from_utf8_lossy(&stock_bytes);
    let stock_line_count = stock_text.lines().filter(|l| !l.trim().is_empty()).count() as u64;
    checks.push(if stock_line_count == manifest.unique_structures {
        StockDoctorCheck {
            name: "stock_line_count",
            severity: DoctorSeverity::Pass,
            message: format!(
                "stock file has {stock_line_count} lines, matching manifest.unique_structures"
            ),
        }
    } else {
        StockDoctorCheck {
            name: "stock_line_count",
            severity: DoctorSeverity::Fail,
            message: format!(
                "stock file has {stock_line_count} lines but manifest.unique_structures is {}",
                manifest.unique_structures
            ),
        }
    });

    let reimport_options = stock_import::StockImportOptions {
        source_label: "doctor-reimport-probe".to_string(),
        source_revision: None,
        license: None,
    };
    let (reimport_accepted, reimport_manifest) =
        stock_import::import_stock(stock_bytes.as_slice(), &reimport_options).with_context(
            || "renkin doctor stock: failed to re-import --stock for the idempotency check",
        )?;
    let reimport_bytes = stock_import::render_output(&reimport_accepted);
    let byte_identical = reimport_bytes == stock_bytes;
    let idempotent = byte_identical
        && reimport_manifest.rejected_rows == 0
        && reimport_manifest.duplicate_rows == 0;
    checks.push(if idempotent {
        StockDoctorCheck {
            name: "reimport_idempotency",
            severity: DoctorSeverity::Pass,
            message: "re-importing the stock file is a no-op (already canonical, deduped, sorted)"
                .to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "reimport_idempotency",
            severity: DoctorSeverity::Fail,
            message: format!(
                "re-importing the stock file is NOT a no-op (byte_identical={byte_identical}, \
                 rejected_rows={}, duplicate_rows={}) -- the stock file may have been \
                 hand-edited after generation",
                reimport_manifest.rejected_rows, reimport_manifest.duplicate_rows
            ),
        }
    });

    let current_normalization = stock_import::current_normalization_contract();
    checks.push(if manifest.normalization == current_normalization {
        StockDoctorCheck {
            name: "normalization_contract",
            severity: DoctorSeverity::Pass,
            message: "manifest normalization policy matches this build's current \
                      STANDARDIZE_OPTS"
                .to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "normalization_contract",
            severity: DoctorSeverity::Fail,
            message: format!(
                "manifest normalization policy does not match this build's current \
                 STANDARDIZE_OPTS (manifest: {:?}, current: {current_normalization:?})",
                manifest.normalization
            ),
        }
    });

    let current_importer_version = env!("CARGO_PKG_VERSION");
    checks.push(if manifest.importer_version == current_importer_version {
        StockDoctorCheck {
            name: "importer_version",
            severity: DoctorSeverity::Pass,
            message: format!(
                "manifest importer_version {} matches this build",
                manifest.importer_version
            ),
        }
    } else {
        StockDoctorCheck {
            name: "importer_version",
            severity: DoctorSeverity::Warn,
            message: format!(
                "manifest importer_version {} differs from this build's \
                 {current_importer_version} (not necessarily a problem)",
                manifest.importer_version
            ),
        }
    });

    let missing_provenance: Vec<&str> = [
        ("source_revision", manifest.source.revision.is_none()),
        ("license", manifest.source.license.is_none()),
    ]
    .into_iter()
    .filter(|(_, missing)| *missing)
    .map(|(name, _)| name)
    .collect();
    checks.push(if missing_provenance.is_empty() {
        StockDoctorCheck {
            name: "source_provenance",
            severity: DoctorSeverity::Pass,
            message: "source label, revision, and license are all recorded".to_string(),
        }
    } else {
        StockDoctorCheck {
            name: "source_provenance",
            severity: DoctorSeverity::Warn,
            message: format!("manifest is missing: {}", missing_provenance.join(", ")),
        }
    });

    let overall = checks
        .iter()
        .fold(DoctorSeverity::Pass, |acc, c| acc.worse(c.severity));

    Ok(StockDoctorReport {
        stock_path: stock_path.to_string(),
        manifest_path: manifest_path.to_string(),
        input_path: input_path.map(str::to_string),
        overall,
        checks,
    })
}

pub(crate) fn run_doctor(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 1 {
        &args[1..]
    } else {
        &[] as &[String]
    };
    match cmd {
        "stock" => doctor_stock(rest),
        "templates" => doctor_templates(rest),
        "rule-set" | "rule_set" => doctor_rule_set(rest),
        _ => {
            println!("Usage: renkin doctor <cmd> [args]");
            println!(
                "  stock      --stock <normalized.smi> --manifest <normalized.manifest.json> \
                 [--input <original.smi>] [--output human|json]"
            );
            println!(
                "             — verifies a renkin stock import output/manifest pair; exit 0 \
                 PASS (warnings allowed), 1 a check FAILed, 2 invocation/input error"
            );
            println!("  templates  --templates <file.smi> [--output human|json]");
            println!(
                "             — reports an extracted-template corpus's own SHA-256, whether \
                 its header records a revision-pinned source, and load/concrete-application \
                 counts (issue #100); same exit-code contract as `stock` above"
            );
            println!("  rule-set   --manifest <rule_set.json> [--output human|json]");
            println!(
                "             — verifies a rule set as one unit: every file's hash against \
                 the manifest, the ring-context sidecar against the exact template file it \
                 was generated from, the corpus's provenance, and the template report \
                 above; same exit-code contract"
            );
            Ok(())
        }
    }
}

/// CLI wrapper around `build_stock_doctor_report`: prints the report
/// (human text by default, or `--output json`) and terminates with a
/// stable exit code -- 0 when every check is Pass/Warn, 1 when any check
/// is Fail, 2 for an invocation-level problem (bad flags, unreadable
/// files, a manifest that doesn't even parse). Never returns normally;
/// every path ends in `std::process::exit`, matching this file's existing
/// convention for CLI-level fatal control flow (see the `ring-context`/
/// `spectator-bond` flag handling above).
pub(crate) fn doctor_stock(args: &[String]) -> Result<()> {
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        eprintln!(
            "error: renkin doctor stock: unsupported --output {output_format:?} (only \
             human|json supported)"
        );
        std::process::exit(2);
    }

    let report = match build_stock_doctor_report(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    };

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "renkin doctor stock: {} ({})",
            report.overall.label(),
            report.stock_path
        );
        for check in &report.checks {
            println!(
                "  [{}] {}: {}",
                check.severity.label(),
                check.name,
                check.message
            );
        }
    }

    std::process::exit(match report.overall {
        DoctorSeverity::Fail => 1,
        DoctorSeverity::Warn | DoctorSeverity::Pass => 0,
    });
}

/// Flag parsing for `renkin doctor templates`; every check lives in
/// `renkin::template_doctor` so other surfaces can run the same report.
pub(crate) fn build_template_doctor_report(
    args: &[String],
) -> Result<renkin::template_doctor::TemplateDoctorReport> {
    let templates_path = flag_value(args, "--templates")
        .context("renkin doctor templates: --templates <path> is required")?;
    renkin::template_doctor::build_template_doctor_report(templates_path)
}

/// CLI wrapper around `build_template_doctor_report`, matching
/// `doctor_stock`'s output/exit-code contract exactly (0 PASS/WARN, 1 a
/// check FAILed, 2 invocation error) for consistency across `renkin
/// doctor` subcommands.
pub(crate) fn doctor_templates(args: &[String]) -> Result<()> {
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        eprintln!(
            "error: renkin doctor templates: unsupported --output {output_format:?} (only \
             human|json supported)"
        );
        std::process::exit(2);
    }

    let report = match build_template_doctor_report(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    };

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "renkin doctor templates: {} ({})",
            report.overall.label(),
            report.templates_path
        );
        for check in &report.checks {
            println!(
                "  [{}] {}: {}",
                check.severity.label(),
                check.name,
                check.message
            );
        }
    }

    std::process::exit(match report.overall {
        DoctorSeverity::Fail => 1,
        DoctorSeverity::Warn | DoctorSeverity::Pass => 0,
    });
}

/// CLI wrapper around `renkin::rule_set::build_rule_set_doctor_report`,
/// matching `doctor_stock`/`doctor_templates`'s output and exit-code
/// contract exactly (0 PASS/WARN, 1 a check FAILed, 2 invocation error).
/// The nested template report is printed under its own heading rather than
/// flattened, so a reader can tell a problem with the rule set apart from
/// a problem with the templates themselves.
pub(crate) fn doctor_rule_set(args: &[String]) -> Result<()> {
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        eprintln!(
            "error: renkin doctor rule-set: unsupported --output {output_format:?} (only \
             human|json supported)"
        );
        std::process::exit(2);
    }
    let manifest_path = match flag_value(args, "--manifest") {
        Some(path) => path,
        None => {
            eprintln!("error: renkin doctor rule-set: --manifest <path> is required");
            std::process::exit(2);
        }
    };

    let report = match renkin::rule_set::build_rule_set_doctor_report(manifest_path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        }
    };

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "renkin doctor rule-set: {} ({}, rule_set_id {})",
            report.overall.label(),
            report.manifest_path,
            report.rule_set_id
        );
        for check in &report.checks {
            println!(
                "  [{}] {}: {}",
                check.severity.label(),
                check.name,
                check.message
            );
        }
        if let Some(templates) = &report.templates {
            println!("  templates ({}):", templates.templates_path);
            for check in &templates.checks {
                println!(
                    "    [{}] {}: {}",
                    check.severity.label(),
                    check.name,
                    check.message
                );
            }
        }
    }

    std::process::exit(match report.overall {
        DoctorSeverity::Fail => 1,
        DoctorSeverity::Warn | DoctorSeverity::Pass => 0,
    });
}
