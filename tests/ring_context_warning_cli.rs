//! Issue #72: a run that loads extracted templates with no
//! `--ring-context-policy` applies them with the ring-topology guard
//! disabled. That used to be silent; it now says so on stderr. Diagnostic
//! only — these tests assert the message's presence/absence, never a change
//! in search behavior.

use std::process::Command;

const WARNING_NEEDLE: &str = "will be applied with the ring-context guard disabled";

#[test]
fn warns_when_extracted_templates_load_without_a_ring_context_policy() {
    let output = Command::new(env!("CARGO_BIN_EXE_renkin"))
        .args([
            "--target",
            "CCO",
            "--max-routes",
            "1",
            "--templates",
            "data/templates_extracted_500.smi",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "search should still succeed; stderr: {stderr}"
    );
    assert!(
        stderr.contains(WARNING_NEEDLE),
        "expected the Issue #72 warning; stderr: {stderr}"
    );
    assert!(
        stderr.contains("Issue #72"),
        "the warning should cite the issue; stderr: {stderr}"
    );
}

#[test]
fn stays_quiet_when_no_extracted_templates_are_loaded() {
    let output = Command::new(env!("CARGO_BIN_EXE_renkin"))
        .args(["--target", "CCO", "--max-routes", "1"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "search should succeed; stderr: {stderr}"
    );
    assert!(
        !stderr.contains(WARNING_NEEDLE),
        "default_rules() has no extracted template, so nothing to warn about; stderr: {stderr}"
    );
}
