//! `--stock` replaces the default building blocks; `--stock-add-default` merges them.

use std::process::Command;

fn routes_found(extra: &[&str]) -> u64 {
    let dir = std::env::temp_dir().join(format!("renkin-stock-add-default-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stock = dir.join("stock.csv");
    std::fs::write(&stock, "smiles\nCCO\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_renkin"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--target",
            "CC(C)CCC(C)C=O",
            "--depth",
            "5",
            "--beam-width",
            "100",
            "--stock",
        ])
        .arg(&stock)
        .args(extra)
        .output()
        .expect("run renkin");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["routes_found"].as_u64().unwrap()
}

#[test]
fn stock_replaces_default_unless_add_default_is_given() {
    assert_eq!(
        routes_found(&[]),
        0,
        "--stock alone must replace the default stock"
    );
    assert!(
        routes_found(&["--stock-add-default"]) > 0,
        "--stock-add-default must keep the default building blocks"
    );
}

#[test]
fn stock_add_default_requires_stock() {
    let out = Command::new(env!("CARGO_BIN_EXE_renkin"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--target", "CCO", "--stock-add-default"])
        .output()
        .expect("run renkin");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--stock-add-default requires --stock"));
}

#[test]
fn smi_stock_is_streamed_and_merges_with_default() {
    let dir = std::env::temp_dir().join(format!("renkin-stock-smi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stock = dir.join("stock.smi");
    // Whitespace-separated name column: the CSV reader could not parse this row.
    std::fs::write(&stock, "CCO ethanol\n").unwrap();
    let run = |extra: &[&str]| -> u64 {
        let out = Command::new(env!("CARGO_BIN_EXE_renkin"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "--target",
                "CC(C)CCC(C)C=O",
                "--depth",
                "5",
                "--beam-width",
                "100",
                "--stock",
            ])
            .arg(&stock)
            .args(extra)
            .output()
            .expect("run renkin");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["routes_found"].as_u64().unwrap()
    };
    assert_eq!(run(&[]), 0);
    assert!(run(&["--stock-add-default"]) > 0);
}
