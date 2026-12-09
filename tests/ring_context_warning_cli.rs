//! Issue #72: extracted templates carry no ring-membership information, so
//! applying them unguarded can silently accept a ring-breaking
//! disconnection. The checked-in corpus now gets `conservative` by default
//! from the built-in sidecar; a template file that sidecar was not generated
//! from has no metadata, stays unguarded, and says so.

use std::fs;
use std::process::Command;

const SHIPPED_TEMPLATES: &str = "data/templates_extracted_500.smi";
const WARNING_NEEDLE: &str = "will be applied with the ring-context guard disabled";
const DEFAULT_ON_NEEDLE: &str = "ring-context guard: conservative (default)";

fn run(args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_renkin"))
        .args(["--target", "CCO", "--max-routes", "1"])
        .args(args)
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A template file the built-in sidecar was not generated from: the shipped
/// file's header plus its first data row, which is enough to load one
/// extracted template and to hash differently from the full corpus.
fn custom_template_file(tag: &str) -> std::path::PathBuf {
    let shipped = fs::read_to_string(SHIPPED_TEMPLATES).unwrap();
    let head: String = shipped
        .lines()
        .take(5)
        .map(|l| format!("{l}\n"))
        .collect::<Vec<_>>()
        .concat();
    let path = std::env::temp_dir().join(format!(
        "renkin-ring-context-cli-{}-{tag}.smi",
        std::process::id()
    ));
    fs::write(&path, head).unwrap();
    path
}

#[test]
fn shipped_corpus_is_guarded_by_default() {
    let (ok, stderr) = run(&["--templates", SHIPPED_TEMPLATES]);
    assert!(ok, "search should succeed; stderr: {stderr}");
    assert!(
        stderr.contains(DEFAULT_ON_NEEDLE),
        "the built-in sidecar should resolve for the shipped corpus; stderr: {stderr}"
    );
    assert!(
        !stderr.contains(WARNING_NEEDLE),
        "nothing is unguarded here, so no warning; stderr: {stderr}"
    );
}

#[test]
fn explicit_disabled_turns_the_default_off_without_nagging() {
    let (ok, stderr) = run(&[
        "--templates",
        SHIPPED_TEMPLATES,
        "--ring-context-policy",
        "disabled",
    ]);
    assert!(ok, "search should succeed; stderr: {stderr}");
    assert!(
        !stderr.contains(DEFAULT_ON_NEEDLE),
        "an explicit opt-out must not be overridden; stderr: {stderr}"
    );
    assert!(
        !stderr.contains(WARNING_NEEDLE),
        "the caller asked for this, so it is not a warning; stderr: {stderr}"
    );
}

#[test]
fn explicit_policy_resolves_the_built_in_sidecar_without_a_path() {
    let (ok, stderr) = run(&[
        "--templates",
        SHIPPED_TEMPLATES,
        "--ring-context-policy",
        "conservative",
    ]);
    assert!(
        ok,
        "--ring-context-sidecar should no longer be required for the shipped corpus; \
         stderr: {stderr}"
    );
    assert!(
        !stderr.contains(WARNING_NEEDLE),
        "the guard is active; stderr: {stderr}"
    );
}

#[test]
fn warns_for_a_template_file_with_no_built_in_sidecar() {
    let path = custom_template_file("warn");
    let (ok, stderr) = run(&["--templates", path.to_str().unwrap()]);
    let _ = fs::remove_file(&path);
    assert!(ok, "search should still succeed; stderr: {stderr}");
    assert!(
        stderr.contains(WARNING_NEEDLE),
        "expected the Issue #72 warning; stderr: {stderr}"
    );
    assert!(
        stderr.contains("Issue #72"),
        "the warning should cite the issue; stderr: {stderr}"
    );
    assert!(
        !stderr.contains(DEFAULT_ON_NEEDLE),
        "the built-in sidecar must not be applied to another template set; stderr: {stderr}"
    );
}

#[test]
fn explicit_policy_without_a_sidecar_is_refused_for_an_unknown_template_set() {
    let path = custom_template_file("refuse");
    let (ok, stderr) = run(&[
        "--templates",
        path.to_str().unwrap(),
        "--ring-context-policy",
        "conservative",
    ]);
    let _ = fs::remove_file(&path);
    assert!(!ok, "must fail closed; stderr: {stderr}");
    assert!(
        stderr.contains("requires --ring-context-sidecar"),
        "the error should name the missing flag; stderr: {stderr}"
    );
}

#[test]
fn stays_quiet_when_no_extracted_templates_are_loaded() {
    let (ok, stderr) = run(&[]);
    assert!(ok, "search should succeed; stderr: {stderr}");
    assert!(
        !stderr.contains(WARNING_NEEDLE),
        "default_rules() has no extracted template; stderr: {stderr}"
    );
    assert!(
        !stderr.contains(DEFAULT_ON_NEEDLE),
        "no --templates means no guard to resolve; stderr: {stderr}"
    );
}
