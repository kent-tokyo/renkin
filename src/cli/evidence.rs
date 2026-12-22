//! `renkin evidence`.

use crate::cli::util::flag_value;
use anyhow::{Context, Result};
use renkin::chem_env;
use renkin::evidence_match;
use renkin::io_limits::read_bounded_text_file;
use serde::{Deserialize, Serialize};

/// Writes `content_a`/`content_b` to `path_a`/`path_b` with best-effort
/// all-or-nothing semantics: both are first written to a `.stock-import-tmp`
/// sibling file in the SAME directory as their real destination (so the
/// final rename is same-filesystem, hence atomic) and fsynced -- only once
/// both temp writes succeed does either destination get touched. If the
/// first rename succeeds but the second fails, and the first destination
/// did not exist before this call, it's removed again to restore the
/// pre-call state.
///
/// ponytail: if the first destination DID already exist (an allowed
/// `--force` overwrite) and the second rename then fails, the original
/// bytes were never backed up and can't be restored -- that narrow window
/// is a known, documented ceiling, not silently swallowed (the returned
/// error says exactly which artifact is now out of sync). Add a real
/// backup-and-restore only if a user actually hits this.
pub(crate) fn write_two_artifacts_atomically(
    path_a: &str,
    content_a: &[u8],
    path_b: &str,
    content_b: &[u8],
) -> Result<()> {
    fn write_and_sync(path: &str, content: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(path)?;
        f.write_all(content)?;
        f.sync_all()
    }

    let a_existed = std::path::Path::new(path_a).exists();

    let tmp_a = format!("{path_a}.stock-import-tmp");
    let tmp_b = format!("{path_b}.stock-import-tmp");

    write_and_sync(&tmp_a, content_a)
        .with_context(|| format!("failed to write temp file for {path_a:?}"))?;
    write_and_sync(&tmp_b, content_b)
        .with_context(|| format!("failed to write temp file for {path_b:?}"))?;

    std::fs::rename(&tmp_a, path_a)
        .with_context(|| format!("failed to move temp file into place at {path_a:?}"))?;

    if let Err(e) = std::fs::rename(&tmp_b, path_b) {
        std::fs::remove_file(&tmp_b).ok();
        let recovery_note = if a_existed {
            format!(
                "{path_a:?} was pre-existing and has already been overwritten with new \
                 content that now has no matching manifest at {path_b:?} -- re-run the import \
                 to fix"
            )
        } else {
            std::fs::remove_file(path_a).ok();
            format!("{path_a:?} has been removed again to avoid leaving it without a manifest")
        };
        return Err(e).with_context(|| {
            format!("failed to move temp file into place at {path_b:?} -- {recovery_note}")
        });
    }

    Ok(())
}

pub(crate) fn run_evidence(args: &[String]) -> Result<()> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = if args.len() > 1 {
        &args[1..]
    } else {
        &[] as &[String]
    };
    match cmd {
        "match" => evidence_match(rest),
        "validate-sidecar" => evidence_validate_sidecar(rest),
        _ => {
            println!("Usage: renkin evidence <cmd> [args]");
            println!(
                "  match             --input <reactions.jsonl> [--templates <file.smi>] --output <matches.jsonl>"
            );
            println!(
                "  validate-sidecar  --metadata <sidecar.json>  — revalidate an evidence sidecar via RENKIN's own loader"
            );
            Ok(())
        }
    }
}

/// One line of `renkin evidence match --input`: an external reaction record
/// to batch-match against RENKIN's stable `template_id`s (see
/// `renkin::evidence_match::match_reaction_to_templates`).
#[derive(Deserialize)]
pub(crate) struct EvidenceMatchInputRow {
    pub(crate) record_id: String,
    pub(crate) target_smiles: String,
    #[serde(default)]
    pub(crate) precursor_smiles: Vec<String>,
}

/// One line of `renkin evidence match --output`.
#[derive(Serialize)]
pub(crate) struct EvidenceMatchOutputRow {
    pub(crate) record_id: String,
    pub(crate) canonical_target: String,
    pub(crate) canonical_precursors: Vec<String>,
    pub(crate) matching_template_ids: Vec<String>,
    pub(crate) status: evidence_match::TemplateMatchStatus,
}

/// Batch-matches every record in a JSONL file against RENKIN's stable
/// `template_id`s. Input order is preserved in the output. A malformed JSON
/// line is a hard error (whole process aborts, line number reported); a
/// malformed SMILES within an otherwise-valid record instead yields
/// `invalid_input` for that one record only. No network access. No progress
/// output on stdout -- only the JSONL result goes to `--output`; diagnostics
/// go to stderr via the returned `Result`'s error path.
pub(crate) fn evidence_match(args: &[String]) -> Result<()> {
    let input_path = flag_value(args, "--input")
        .context("renkin evidence match: --input <reactions.jsonl> is required")?;
    let output_path = flag_value(args, "--output")
        .context("renkin evidence match: --output <matches.jsonl> is required")?;

    let mut rules = chem_env::default_rules();
    if let Some(path) = flag_value(args, "--templates") {
        chem_env::validate_template_file(path)?;
        rules.extend(chem_env::load_rules_from_file(path));
    }

    let content = read_bounded_text_file(input_path, "--input")?;

    let mut rows: Vec<EvidenceMatchInputRow> = Vec::new();
    for (i, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: EvidenceMatchInputRow = serde_json::from_str(line)
            .with_context(|| format!("{input_path}:{}: malformed JSONL", i + 1))?;
        rows.push(row);
    }

    let mut out = String::new();
    for row in rows {
        let result = evidence_match::match_reaction_to_templates(
            &row.target_smiles,
            &row.precursor_smiles,
            &rules,
        );
        let output_row = EvidenceMatchOutputRow {
            record_id: row.record_id,
            canonical_target: result.target_smiles,
            canonical_precursors: result.precursor_smiles,
            matching_template_ids: result.matching_template_ids,
            status: result.status,
        };
        out.push_str(&serde_json::to_string(&output_row)?);
        out.push('\n');
    }

    std::fs::write(output_path, out)
        .with_context(|| format!("failed to write --output file {output_path}"))?;

    Ok(())
}

/// Revalidates a metadata sidecar file via RENKIN's own loader
/// (`evidence::load_template_metadata`, which validates as part of loading).
/// Exits with an error (non-zero status) if validation fails -- a sidecar
/// that fails validation is never reported as success.
pub(crate) fn evidence_validate_sidecar(args: &[String]) -> Result<()> {
    let path = flag_value(args, "--metadata")
        .context("renkin evidence validate-sidecar: --metadata <sidecar.json> is required")?;
    renkin::evidence::load_template_metadata(path)
        .with_context(|| format!("sidecar {path} failed validation"))?;
    println!("OK: {path}");
    Ok(())
}

#[cfg(test)]
mod evidence_cli_tests {
    use super::*;

    fn write_temp(name: &str, content: &str) -> String {
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_string()
    }

    fn read_output_rows(path: &str) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn evidence_match_preserves_jsonl_input_order() {
        let input = write_temp(
            "evidence_match_order_input.jsonl",
            concat!(
                r#"{"record_id": "zzz", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
                r#"{"record_id": "aaa", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
                r#"{"record_id": "mmm", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
            ),
        );
        let output = std::env::temp_dir()
            .join("evidence_match_order_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        evidence_match(&args).unwrap();

        let rows = read_output_rows(&output);
        let ids: Vec<&str> = rows
            .iter()
            .map(|r| r["record_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["zzz", "aaa", "mmm"]);

        std::fs::remove_file(&input).ok();
        std::fs::remove_file(&output).ok();
    }

    #[test]
    fn evidence_match_malformed_json_line_is_hard_error_with_line_number() {
        let input = write_temp(
            "evidence_match_malformed_json_input.jsonl",
            concat!(
                r#"{"record_id": "ok-1", "target_smiles": "CCO", "precursor_smiles": []}"#,
                "\n",
                "{ this is not valid json",
                "\n",
            ),
        );
        let output = std::env::temp_dir()
            .join("evidence_match_malformed_json_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        let err = evidence_match(&args).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains(":2:"),
            "error should cite line 2: {message}"
        );
        assert!(!std::path::Path::new(&output).exists());

        std::fs::remove_file(&input).ok();
    }

    #[test]
    fn evidence_match_malformed_smiles_yields_invalid_input_without_aborting() {
        let input = write_temp(
            "evidence_match_malformed_smiles_input.jsonl",
            concat!(
                r#"{"record_id": "good", "target_smiles": "CC(=O)OCC", "precursor_smiles": ["CC(=O)O", "CCO"]}"#,
                "\n",
                r#"{"record_id": "bad-smiles", "target_smiles": "not(a smiles", "precursor_smiles": ["CCO"]}"#,
                "\n",
            ),
        );
        let output = std::env::temp_dir()
            .join("evidence_match_malformed_smiles_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        evidence_match(&args).unwrap();

        let rows = read_output_rows(&output);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["record_id"], "good");
        assert_eq!(rows[0]["status"], "unique");
        assert_eq!(rows[1]["record_id"], "bad-smiles");
        assert_eq!(rows[1]["status"], "invalid_input");

        std::fs::remove_file(&input).ok();
        std::fs::remove_file(&output).ok();
    }

    #[test]
    fn evidence_match_rejects_oversized_input_before_jsonl_parsing() {
        let input = write_temp("evidence_match_oversized_input.jsonl", "{}");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .unwrap();
        file.set_len(renkin::io_limits::MAX_TEXT_FILE_BYTES + 1)
            .unwrap();
        let output = std::env::temp_dir()
            .join("evidence_match_oversized_output.jsonl")
            .to_str()
            .unwrap()
            .to_string();

        let args = vec![
            "--input".to_string(),
            input.clone(),
            "--output".to_string(),
            output.clone(),
        ];
        let err = evidence_match(&args).unwrap_err();
        assert!(format!("{err:#}").contains("resource_exhausted"));
        assert!(!std::path::Path::new(&output).exists());

        std::fs::remove_file(&input).ok();
    }

    #[test]
    fn evidence_validate_sidecar_ok_on_valid_file() {
        let path = write_temp(
            "evidence_validate_sidecar_valid.json",
            r#"{"schema_version": 2, "templates": {}}"#,
        );
        let args = vec!["--metadata".to_string(), path.clone()];
        assert!(evidence_validate_sidecar(&args).is_ok());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn evidence_validate_sidecar_errs_on_invalid_file() {
        let path = write_temp(
            "evidence_validate_sidecar_invalid.json",
            r#"{"schema_version": 99, "templates": {}}"#,
        );
        let args = vec!["--metadata".to_string(), path.clone()];
        assert!(evidence_validate_sidecar(&args).is_err());
        std::fs::remove_file(&path).ok();
    }
}
