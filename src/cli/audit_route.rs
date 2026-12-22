//! `renkin audit-route`.

use crate::cli::util::flag_value;
use anyhow::{Context, Result, bail};
use renkin::bridge;
use renkin::chem_env;
use renkin::io_limits::read_bounded_text_file;
use renkin::vendor_stock;

/// Loads a plain `.smi` stock file into the canonical-SMILES set
/// `bridge::audit_route::build_audit_route_report`'s `stock` expects --
/// thin file-reading wrapper around `bridge::parse_stock_text`, which owns
/// the actual line-parsing so the CLI's `--stock <PATH>` and the
/// playground's pasted/uploaded stock text share identical parsing.
pub(crate) fn load_audit_stock(path: &str) -> Result<std::collections::HashSet<String>> {
    let content = read_bounded_text_file(path, "--stock")?;
    Ok(bridge::parse_stock_text(&content))
}

/// `renkin audit-route <PATH> [--format auto|renkin|interchange|aizynthfinder|syntheseus|synplanner] [--stock <PATH>]
/// [--private-stock <CSV|TSV>] [--stock-policy <JSON>] [--route-metrics <JSON>] [--input-artifact <JSON>] [--audit-ranking <JSON>] [--mechanistic-evidence <JSON>] [--receipt-bindings <JSON>] [--policy informational|standard|strict]
/// [--chemical-review] [--interchange] [--interchange-v2] [--output human|json]` --
/// audits every route in a RENKIN `--format json`
/// output file via `bridge::route_graph::normalize_renkin_route` +
/// `bridge::audit::audit`. RENKIN-native input only: no AiZynthFinder
/// adapter, no HTML/DOI/condition/yield output, no alternative-
/// disconnection suggestions -- see `bridge` module docs for why those stay
/// out of scope here. stdout carries only the report (human text or JSON,
/// per `--output`); nothing else is printed to stdout. Exit code matches
/// the rest of this CLI's own convention (`main.rs`'s JSON route-search
/// path): 0 whenever the program ran to completion and produced a report,
/// including a `fail`/`partial` verdict -- that's a completed audit, not a
/// program error -- and non-zero only for usage/input errors (bad flags,
/// unreadable/malformed input).
/// Reads `path`, transparently gzip-decompressing if the content starts
/// with the gzip magic bytes (`1f 8b`) regardless of file extension --
/// `aizynthcli`'s own batch output is `.json.gz` by convention, but nothing
/// enforces the extension actually matches the content, so this sniffs the
/// real bytes rather than trusting the filename.
pub(crate) const MAX_AUDIT_INPUT_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn read_maybe_gzip(path: &str) -> Result<String> {
    use std::io::Read;

    // Audit-route accepts external artifacts, so its compressed input must
    // use the same regular-file, no-symlink, descriptor-bounded boundary as
    // stock, template, and sidecar inputs. Gzip only changes the decoding
    // step below; it must not weaken path validation.
    let bytes = renkin::io_limits::read_bounded_bytes_path_with_limit(
        path,
        "audit input",
        MAX_AUDIT_INPUT_BYTES,
    )?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let decoder = flate2::read::GzDecoder::new(&bytes[..]);
        let mut decompressed = Vec::new();
        decoder
            .take(MAX_AUDIT_INPUT_BYTES + 1)
            .read_to_end(&mut decompressed)
            .with_context(|| format!("{path}: failed to gzip-decompress"))?;
        if decompressed.len() as u64 > MAX_AUDIT_INPUT_BYTES {
            bail!(
                "resource_exhausted: decompressed audit input exceeds {} bytes",
                MAX_AUDIT_INPUT_BYTES
            );
        }
        String::from_utf8(decompressed).with_context(|| format!("{path}: not valid UTF-8"))
    } else {
        String::from_utf8(bytes).with_context(|| format!("{path}: not valid UTF-8"))
    }
}

pub(crate) fn attach_private_stock_policy(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let private_stock_path = flag_value(args, "--private-stock");
    let stock_policy_path = flag_value(args, "--stock-policy");
    match (private_stock_path, stock_policy_path) {
        (Some(vendor_path), Some(policy_path)) => {
            let vendor_content = read_bounded_text_file(vendor_path, "--private-stock")?;
            let records = vendor_stock::import_vendor_table(&vendor_content, None)
                .with_context(|| format!("failed to parse --private-stock {vendor_path}"))?;
            let index = vendor_stock::VendorStockIndex::from_records(records)
                .with_context(|| format!("failed to index --private-stock {vendor_path}"))?;
            let policy_content = read_bounded_text_file(policy_path, "--stock-policy")?;
            let policy: bridge::PrivateStockPolicy = serde_json::from_str(&policy_content)
                .with_context(|| format!("failed to parse --stock-policy {policy_path}"))?;
            report.attach_private_stock(&index, &policy)?;
        }
        (None, None) => {}
        _ => bail!(
            "renkin audit-route: --private-stock and --stock-policy must be provided together"
        ),
    }
    Ok(())
}

pub(crate) fn attach_route_metrics(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--route-metrics") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--route-metrics")?;
    let ledgers: Vec<bridge::ProcessMassLedger> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --route-metrics {path} as a JSON array"))?;
    report.attach_route_metrics(&ledgers)?;
    Ok(())
}

pub(crate) fn attach_route_metrics_sidecar(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--route-metrics-sidecar") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--route-metrics-sidecar")?;
    let sidecar: bridge::RouteMetricsSidecarInput = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --route-metrics-sidecar {path}"))?;
    report.attach_route_metrics_sidecar(&sidecar)?;
    Ok(())
}

pub(crate) fn attach_input_artifact(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--input-artifact") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--input-artifact")?;
    let artifact: bridge::InputArtifactReceipt = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --input-artifact {path}"))?;
    report.attach_input_artifact(&artifact)?;
    Ok(())
}

pub(crate) fn attach_pareto_ranking(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--audit-ranking") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--audit-ranking")?;
    let candidates: Vec<bridge::RankingCandidate> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --audit-ranking {path} as a JSON array"))?;
    report.attach_pareto_ranking(&candidates)?;
    Ok(())
}

pub(crate) fn attach_weighted_ranking(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--weighted-ranking") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--weighted-ranking")?;
    let input: bridge::WeightedRankingInput = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --weighted-ranking {path}"))?;
    report.attach_weighted_ranking(&input)?;
    Ok(())
}

pub(crate) fn attach_mechanistic_evidence(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
) -> Result<()> {
    let Some(path) = flag_value(args, "--mechanistic-evidence") else {
        return Ok(());
    };
    let content = read_bounded_text_file(path, "--mechanistic-evidence")?;
    let evidence: Vec<bridge::MechanisticEvidenceReceipt> = serde_json::from_str(&content)
        .with_context(|| {
            format!("failed to parse --mechanistic-evidence {path} as a JSON array")
        })?;
    report.attach_mechanistic_evidence(&evidence)?;
    Ok(())
}

pub(crate) fn attach_receipt_bindings(
    report: &mut bridge::audit_route::AuditRouteReport,
    args: &[String],
    interchange_content: &str,
    stock: Option<&std::collections::HashSet<String>>,
    rules: &[chem_env::RetroRule],
    policy: bridge::AuditPolicy,
) -> Result<()> {
    let Some(path) = flag_value(args, "--receipt-bindings") else {
        return Ok(());
    };
    let stock = stock.context("renkin audit-route: --receipt-bindings requires --stock")?;
    let content = read_bounded_text_file(path, "--receipt-bindings")?;
    let bindings: Vec<bridge::ReceiptBindingInput> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse --receipt-bindings {path} as a JSON array"))?;
    let interchange: serde_json::Value = serde_json::from_str(interchange_content)
        .context("receipt bindings require canonical interchange JSON input")?;
    let verified = bridge::verify_evidence_chain_v1(&interchange, stock, rules, policy, &bindings)
        .context("receipt binding verification failed")?;
    report.attach_evidence_chain(verified);
    Ok(())
}

pub(crate) fn run_audit_route(args: &[String]) -> Result<()> {
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .context("renkin audit-route: <PATH> is required (usage: renkin audit-route <PATH> [--format auto|renkin|interchange|aizynthfinder|syntheseus|synplanner] [--stock <PATH>] [--private-stock <CSV|TSV>] [--stock-policy <JSON>] [--route-metrics <JSON>] [--input-artifact <JSON>] [--audit-ranking <JSON>] [--mechanistic-evidence <JSON>] [--receipt-bindings <JSON>] [--policy informational|standard|strict] [--chemical-review] [--interchange] [--interchange-v2] [--output human|json])")?;
    let format = flag_value(args, "--format").unwrap_or("auto");
    if ![
        "auto",
        "renkin",
        "interchange",
        "aizynthfinder",
        "syntheseus",
        "synplanner",
    ]
    .contains(&format)
    {
        bail!(
            "renkin audit-route: unsupported --format {format:?} (only auto|renkin|interchange|aizynthfinder|syntheseus|synplanner supported)"
        );
    }
    let output_format = flag_value(args, "--output").unwrap_or("human");
    if output_format != "human" && output_format != "json" {
        bail!(
            "renkin audit-route: unsupported --output {output_format:?} (only human|json supported)"
        );
    }
    let policy_str = flag_value(args, "--policy").unwrap_or("standard");
    let policy: bridge::AuditPolicy = policy_str.parse().map_err(|_| {
        anyhow::anyhow!(
            "renkin audit-route: unsupported --policy {policy_str:?} (only informational|standard|strict supported)"
        )
    })?;

    let content = read_maybe_gzip(&path)?;
    let stock = flag_value(args, "--stock")
        .map(load_audit_stock)
        .transpose()?;
    let rules = chem_env::default_rules();

    let mut out = bridge::build_audit_route_report_with_options(
        &content,
        format,
        stock.as_ref(),
        &rules,
        policy,
        args.iter().any(|a| a == "--chemical-review"),
    )
    .with_context(|| format!("{path}: audit input rejected"))?;

    attach_private_stock_policy(&mut out, args)?;
    attach_route_metrics(&mut out, args)?;
    attach_route_metrics_sidecar(&mut out, args)?;
    attach_input_artifact(&mut out, args)?;
    attach_pareto_ranking(&mut out, args)?;
    attach_weighted_ranking(&mut out, args)?;
    attach_mechanistic_evidence(&mut out, args)?;
    attach_receipt_bindings(&mut out, args, &content, stock.as_ref(), &rules, policy)?;

    if args.iter().any(|a| a == "--interchange") {
        out.attach_interchange();
    }
    if args.iter().any(|a| a == "--interchange-v2") {
        out.attach_interchange_v2()?;
    }

    if output_format == "json" {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "{} routes audited — {} pass, {} fail, {} partial",
            out.summary.routes_total, out.summary.pass, out.summary.fail, out.summary.partial
        );
        for (i, report) in out.routes.iter().enumerate() {
            let status = match report.status {
                bridge::AuditStatus::Pass => "PASS",
                bridge::AuditStatus::Fail => "FAIL",
                bridge::AuditStatus::Partial => "PARTIAL",
            };
            println!("route {}/{}: {status}", i + 1, out.summary.routes_total);
            for finding in &report.findings {
                println!("  - {:?}", finding.code);
            }
            if let Some(stock_validation) = &report.stock_validation
                && let Some(reason) = &stock_validation.reason
            {
                println!("  - stock: {reason:?}");
            }
            for step in &report.steps {
                if let Some(reason) = &step.forward_validation.reason {
                    println!("  - forward: {reason:?}");
                }
            }
        }
    }

    Ok(())
}
