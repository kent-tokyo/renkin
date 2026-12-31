//! End-to-end checks of CLI subcommands, flag validation and output formats.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_renkin"))
        .args(args)
        .output()
        .expect("run renkin")
}

fn ok(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn fails(args: &[&str], needle: &str) {
    let out = run(args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
    assert!(stderr.contains(needle), "{args:?}: {stderr}");
}

fn tmp(name: &str, content: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "renkin-cli-sub-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

const ESTER: &str = "[C:1](=[O:2])[O:3][C:4]>>[C:1](=[O:2])[OH].[OH][C:4]";

fn templates() -> PathBuf {
    let long = "not-a-reactant-pattern-".repeat(5);
    tmp(
        "t.smi",
        &format!("# comment\n{ESTER}\t10\n{ESTER}\t3\n[NH2:1]>>[N:1]\n{long}>>C\t2\n{long}>>C\n"),
    )
}

#[test]
fn template_subcommands_report_counts_and_duplicates() {
    let t = templates();
    let t = t.to_str().unwrap();
    assert!(ok(&["template"]).contains("Usage: renkin template"));
    let stats = ok(&["template", "stats", t]);
    assert!(stats.contains("Total:    5"), "{stats}");
    assert!(stats.contains("max:    10"), "{stats}");
    assert!(ok(&["template", "validate", t]).contains("Invalid: 2"));
    assert!(ok(&["template", "dedup", t]).contains("Duplicate groups"));
    let empty = tmp("empty.smi", "# nothing\n");
    let empty = empty.to_str().unwrap();
    assert!(ok(&["template", "stats", empty]).contains("Total:    0"));
    assert!(ok(&["template", "dedup", empty]).contains("Duplicate entries: 0"));
}

#[test]
fn template_ids_explain_and_coverage() {
    let t = templates();
    let t = t.to_str().unwrap();
    assert!(ok(&["template", "ids", t]).starts_with("template_id\tname"));
    let json = ok(&["template", "ids", "--format", "json", t]);
    let rows: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(!rows.as_array().unwrap().is_empty());
    fails(&["template", "ids", "/nonexistent.smi"], "nonexistent");

    let shown = ok(&["template", "explain", "0", "--templates", t]);
    assert!(shown.contains("SMIRKS:"), "{shown}");
    let missing = run(&["template", "explain", "no-such-template"]);
    assert!(String::from_utf8_lossy(&missing.stderr).contains("not found"));

    let targets = tmp("targets.smi", "CC(=O)OCC ethyl-acetate\n[Xe] xenon\n");
    let out = ok(&[
        "template",
        "coverage",
        targets.to_str().unwrap(),
        "--templates",
        t,
        "--depth",
        "1",
    ]);
    assert!(out.contains("Targets:   2"), "{out}");
    assert!(out.contains("Uncovered"), "{out}");
}

#[test]
fn search_flags_reject_bad_values() {
    let cases: &[(&[&str], &str)] = &[
        (&[], "Usage: renkin --target"),
        (&["--nope"], "unknown option"),
        (&["--depth", "x"], "--depth value"),
        (&["--top-templates", "x"], "--top-templates value"),
        (&["--max-routes", "x"], "--max-routes value"),
        (&["--beam-width", "x"], "--beam-width value"),
        (&["--candidate-trace-limit"], "requires a <N>"),
        (&["--candidate-trace-limit", "x"], "non-negative integer"),
        (&["--max-expansions", "0"], "got 0"),
        (&["--max-expansions", "x"], "positive integer"),
        (&["--max-tree-size", "0"], "got 0"),
        (&["--max-tree-size", "x"], "positive integer"),
        (&["--small-molecule-terminal", "x"], "non-negative integer"),
        (&["--max-branching", "0"], "got 0"),
        (&["--max-branching", "x"], "positive integer"),
        (&["--diversity-radius", "x"], "[0,1)"),
        (&["--diversity-radius", "1.5"], "got 1.5"),
        (&["--max-bb-price", "x"], "non-negative number"),
        (&["--max-bb-price", "-1"], "finite"),
        (&["--n-clusters", "0"], "got 0"),
        (&["--n-clusters", "x"], "positive integer"),
        (&["--max-clusters", "1"], ">= 2"),
        (&["--max-clusters", "x"], ">= 2"),
        (&["--ring-context-policy"], "requires a value"),
        (&["--ring-context-sidecar"], "requires a <path>"),
        (&["--rule-set"], "manifest.json"),
        (&["--spectator-bond-policy"], "requires a value"),
        (&["--element-accounting-policy"], "requires a value"),
        (&["--beam-diversity-policy"], "requires a value"),
        (&["--beam-diversity-slots"], "requires a <N>"),
        (&["--reranker-model"], "requires a <path>"),
        (&["--reranker-freq-table"], "requires a <path>"),
        (&["--search-mode"], "requires a"),
        (&["--search-profile"], "requires a"),
        (&["--coverage-templates"], "requires a <path>"),
        (&["--recovery-coverage-tier"], "requires a <path>"),
        (&["--coverage-timeout-secs"], "requires an <N>"),
        (&["--coverage-beam-width"], "requires an <N>"),
        (&["--recovery-depth"], "requires an <N>"),
        (&["--recovery-beam-width"], "requires an <N>"),
        (&["--recovery-timeout-secs"], "requires an <N>"),
        (&["--recovery-stage-policy"], "requires a <full|native>"),
    ];
    for (args, needle) in cases {
        fails(args, needle);
    }
}

#[test]
fn search_mode_combinations_are_rejected() {
    let cases: &[(&[&str], &str)] = &[
        (&["--search-profile", "slow"], "invalid --search-profile"),
        (
            &["--search-profile", "fast", "--search-mode", "standard"],
            "cannot be combined",
        ),
        (&["--search-mode", "x"], "invalid --search-mode"),
        (&["--coverage-templates", "a"], "requires --search-mode"),
        (&["--coverage-timeout-secs", "1"], "requires --search-mode"),
        (&["--coverage-beam-width", "1"], "requires --search-mode"),
        (&["--recovery-depth", "1"], "requires --search-mode"),
        (&["--recovery-beam-width", "1"], "requires --search-mode"),
        (&["--recovery-timeout-secs", "1"], "requires --search-mode"),
        (
            &["--recovery-stage-policy", "full"],
            "requires --search-mode",
        ),
        (&["--recovery-coverage-tier", "a"], "requires --search-mode"),
    ];
    for (extra, needle) in cases {
        let mut args = vec!["--target", "CCO"];
        args.extend_from_slice(extra);
        fails(&args, needle);
    }
    let coverage: &[(&[&str], &str)] = &[
        (&[], "requires --coverage-templates"),
        (
            &["--recovery-depth", "9"],
            "requires --search-mode recovery",
        ),
        (
            &["--recovery-beam-width", "9"],
            "requires --search-mode recovery",
        ),
        (
            &["--recovery-timeout-secs", "9"],
            "requires --search-mode recovery",
        ),
        (
            &["--coverage-templates", "a", "--recovery-coverage-tier", "b"],
            "requires --search-mode recovery",
        ),
        (
            &[
                "--coverage-templates",
                "a",
                "--element-accounting-policy",
                "retry-on-integrity-failure",
            ],
            "only with --search-mode standard",
        ),
        (
            &[
                "--coverage-templates",
                "a",
                "--beam-diversity-policy",
                "retry-on-beam-exhaustion",
            ],
            "only with --search-mode standard",
        ),
    ];
    for (extra, needle) in coverage {
        let mut args = vec!["--target", "CCO", "--search-mode", "coverage"];
        args.extend_from_slice(extra);
        fails(&args, needle);
    }
    let recovery: &[(&[&str], &str)] = &[
        (&["--element-accounting-policy", "gated"], "internally"),
        (&["--beam-diversity-policy", "active"], "internally"),
        (&["--coverage-beam-width", "9"], "coverage tier"),
        (&["--recovery-depth", "x"], "--recovery-depth must be"),
        (&["--recovery-depth", "1"], "must be greater than"),
        (&["--recovery-beam-width", "x"], "non-negative integer"),
        (&["--recovery-beam-width", "0"], "must be greater than"),
        (&["--recovery-timeout-secs", "x"], "positive integer"),
        (&["--recovery-timeout-secs", "0"], "got 0"),
        (&["--recovery-stage-policy", "x"], "full|native"),
        (&["--max-expansions", "5"], "standard only"),
        (&["--max-tree-size", "5"], "standard only"),
    ];
    for (extra, needle) in recovery {
        let mut args = vec!["--target", "CCO", "--search-mode", "recovery"];
        args.extend_from_slice(extra);
        fails(&args, needle);
    }
}

#[test]
fn search_renders_every_output_format() {
    let bb = tmp("bb.smi", "CCO\nCC(=O)O\n");
    let bb = bb.to_str().unwrap();
    let base = |format: &str| {
        ok(&[
            "--target",
            "CC(=O)OCC",
            "--depth",
            "2",
            "--building-blocks",
            bb,
            "--format",
            format,
        ])
    };
    assert!(base("tree").contains("Routes found:"));
    assert!(base("mermaid").contains("graph"));
    for format in ["explain", "compare", "table", "html"] {
        assert!(!base(format).trim().is_empty(), "{format}");
    }
    for format in ["synplanner", "aizynth", "compare-json", "pareto", "json"] {
        let parsed: serde_json::Value = serde_json::from_str(&base(format)).unwrap();
        assert!(parsed.is_object() || parsed.is_array(), "{format}");
    }
}

#[test]
fn search_json_carries_requested_receipts() {
    let bb = tmp("bb.smi", "CCO\nCC(=O)O\n");
    let bb = bb.to_str().unwrap();
    let extra = [
        "--search-diagnostics",
        "--search-stats",
        "--first-route-stats",
        "--route-diversity",
        "--cluster",
        "--exclude-target-from-stock",
        "--max-expansions",
        "1000",
        "--max-branching",
        "50",
        "--max-tree-size",
        "1000",
        "--time-limit-secs",
        "30",
        "--ban-smiles",
        "CCN",
        "--small-molecule-terminal",
        "1",
    ];
    for target in ["CC(=O)OCC", "[Xe]"] {
        let mut args = vec!["--target", target, "--depth", "2", "--building-blocks", bb];
        args.extend_from_slice(&extra);
        let parsed: serde_json::Value = serde_json::from_str(&ok(&args)).unwrap();
        for key in [
            "search_stats",
            "route_set_diversity",
            "route_clusters",
            "max_branching",
            "max_tree_size",
            "banned_molecules",
            "exclude_target_from_stock",
        ] {
            assert!(!parsed[key].is_null(), "{target}: {key} missing");
        }
    }
    let balanced: serde_json::Value = serde_json::from_str(&ok(&[
        "--target",
        "[Xe]",
        "--depth",
        "1",
        "--building-blocks",
        bb,
        "--search-profile",
        "balanced",
    ]))
    .unwrap();
    assert_eq!(balanced["search_mode"], "recovery");
    assert_eq!(balanced["search_profile"]["name"], "balanced");
}

#[test]
fn expand_lists_one_step_candidates() {
    assert!(ok(&["expand", "--help"]).contains("Usage: renkin expand"));
    let t = templates();
    let t = t.to_str().unwrap();
    let stock = tmp(
        "stock.csv",
        "smiles,name\nCCO,ethanol\nCC(=O)O,acetic acid\n",
    );
    let stock = stock.to_str().unwrap();
    let human = ok(&[
        "expand",
        "-t",
        "CC(=O)OCC",
        "--stock",
        stock,
        "--templates",
        t,
        "--top-templates",
        "1",
        "--bond-index",
        "-n",
        "3",
        "--output",
        "human",
    ]);
    assert!(human.contains("One-step candidates:"), "{human}");
    let json = ok(&["expand", "--target", "CCO", "--stock", stock]);
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["target_in_stock"], true);
    let cases: &[(&[&str], &str)] = &[
        (&["expand"], "--target is required"),
        (&["expand", "--bad"], "unknown option"),
        (&["expand", "-t", "C", "-f", "xml"], "json or human"),
        (
            &["expand", "-t", "C", "-b", "a", "--stock", "b"],
            "mutually exclusive",
        ),
        (
            &["expand", "-t", "C", "--top-templates", "x"],
            "non-negative",
        ),
        (
            &["expand", "-t", "C", "--max-candidates", "x"],
            "non-negative",
        ),
        (
            &["expand", "-t", "C", "--top-templates", "1"],
            "requires --templates",
        ),
    ];
    for (args, needle) in cases {
        fails(args, needle);
    }
}

#[test]
fn stock_subcommands_summarize_a_csv() {
    let csv = tmp(
        "s.csv",
        "# c\nsmiles,name,vendor,price_jpy,amount,hazard,available\n\
         CCO,ethanol,acme,100,1g,flammable,true\nnot-smiles,bad,,,,,false\n",
    );
    let csv = csv.to_str().unwrap();
    assert!(ok(&["stock"]).contains("Usage: renkin stock"));
    assert!(!ok(&["stock", "default-info"]).is_empty());
    let stats = ok(&["stock", "stats", csv]);
    assert!(stats.contains("Entries   : 2"), "{stats}");
    assert!(stats.contains("flammable"), "{stats}");
    let empty = tmp("e.csv", "");
    assert!(ok(&["stock", "stats", empty.to_str().unwrap()]).contains("No entries"));
    assert!(ok(&["stock", "validate", csv]).contains("Invalid: 1"));
    let targets = tmp("targets.smi", "CCO\nCCN\n");
    let cov = ok(&["stock", "coverage", targets.to_str().unwrap(), csv]);
    assert!(cov.contains("In stock: 1"), "{cov}");
    fails(&["stock", "vendor-index"], "requires a CSV/TSV path");
    fails(&["stock", "vendor-match"], "requires a CSV/TSV path");
    fails(&["stock", "vendor-match", "a"], "requires a query SMILES");
    fails(
        &["stock", "vendor-match", "a", "C", "fuzzy"],
        "unknown vendor match mode",
    );
}

#[test]
fn stock_import_compile_and_doctor() {
    let input = tmp("in.smi", "CCO\nCCO\nbad(\n");
    let dir = input.parent().unwrap();
    let out = dir.join("out.smi");
    let manifest = dir.join("out.manifest.json");
    let compiled = dir.join("out.rstock");
    let (input, out, manifest, compiled) = (
        input.to_str().unwrap(),
        out.to_str().unwrap(),
        manifest.to_str().unwrap(),
        compiled.to_str().unwrap(),
    );
    let import = [
        "stock",
        "import",
        "--input",
        input,
        "--output",
        out,
        "--manifest",
        manifest,
        "--source-label",
        "test",
    ];
    ok(&import);
    fails(&import, "already exists");
    fails(
        &["stock", "compile", "--input", input, "--output", input],
        "must not be the same",
    );
    fails(
        &["stock", "compile", "--input", input, "--output", out],
        ".rstock",
    );
    let compile = ["stock", "compile", "--input", input, "--output", compiled];
    assert!(ok(&compile).contains("molecule_count"));
    fails(&compile, "already exists");
    fails(
        &[
            "stock",
            "compile",
            "--input",
            input,
            "--output",
            compiled,
            "--force",
            "--fail-on-rejection",
        ],
        "rows were rejected",
    );

    let doctor = [
        "doctor",
        "stock",
        "--stock",
        out,
        "--manifest",
        manifest,
        "--input",
        input,
    ];
    assert!(ok(&doctor).contains("output_hash"));
    let mut json = doctor.to_vec();
    json.extend_from_slice(&["--output", "json"]);
    let report: serde_json::Value = serde_json::from_str(&ok(&json)).unwrap();
    assert!(report["checks"].as_array().unwrap().len() >= 6);

    std::fs::write(out, "CCO\nCCO\n").unwrap();
    let tampered = run(&doctor);
    assert_eq!(tampered.status.code(), Some(1));
    assert_eq!(run(&["doctor", "stock"]).status.code(), Some(2));
    assert!(ok(&["doctor"]).contains("Usage: renkin doctor"));
    for cmd in ["stock", "templates", "rule-set"] {
        assert_eq!(
            run(&["doctor", cmd, "--output", "xml"]).status.code(),
            Some(2)
        );
        assert_eq!(run(&["doctor", cmd]).status.code(), Some(2));
    }
    let t = templates();
    let t = t.to_str().unwrap();
    for format in ["human", "json"] {
        let report = run(&["doctor", "templates", "--templates", t, "--output", format]);
        assert!(!report.stdout.is_empty());
    }
}
