//! Content hashes recorded for reproducibility.

use super::*;

/// SHA-256 over the canonical (`template_id`, `smirks`) sequence of `rules`,
/// sorted first so file/embedded declaration order never affects the
/// result. Populated for every `TemplateSource`, unlike `rules_file_sha256`
/// (which only exists for `File`/`TrainExtracted`).
pub(super) fn rules_content_hash(rules: &[RetroRule]) -> String {
    let mut pairs: Vec<String> = rules
        .iter()
        .map(|r| format!("{}\0{}", r.template_id, r.smirks))
        .collect();
    pairs.sort_unstable();
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-bench-rules-content-v1\0");
    hash_string_sequence(&mut hasher, &pairs);
    renkin::sha256_hex(hasher.finalize())
}

/// SHA-256 of the currently-running executable's own bytes on disk. `None`
/// (never a hard error) if the current executable's path or contents can't
/// be read.
pub(super) fn binary_sha256() -> Option<String> {
    let path = std::env::current_exe().ok()?;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Some(renkin::sha256_hex(hasher.finalize()))
}

/// SHA-256 of the workspace `Cargo.lock` at compile time -- pins the entire
/// resolved dependency graph (chematic's exact version/source/checksum
/// included) as one number. Embedded via `include_str!` rather than a
/// runtime read: an installed/copied binary has no reliable relative path
/// back to the source tree's `Cargo.lock`, but the compiled-in content is
/// always available. (`renkin-forward` has a `path`-only dependency on the
/// workspace root and is not independently packaged -- confirmed via
/// `cargo package -p renkin-forward`, which already fails for that reason
/// today -- so this reaching outside the crate directory does not affect
/// publishing.)
pub(super) fn cargo_lock_sha256() -> String {
    const CARGO_LOCK: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"));
    let mut hasher = Sha256::new();
    hasher.update(CARGO_LOCK.as_bytes());
    renkin::sha256_hex(hasher.finalize())
}

/// SHA-256 over this run's own deterministic configuration values --
/// deliberately excludes any filesystem path (see `RunProvenance::
/// config_sha256`'s doc comment).
pub(super) fn config_hash(
    template_source: &str,
    train_max_bucket: u32,
    val_max_bucket: u32,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-bench-config-v1\0");
    hash_string_sequence(&mut hasher, &[template_source.to_string()]);
    hasher.update(train_max_bucket.to_be_bytes());
    hasher.update(val_max_bucket.to_be_bytes());
    hasher.update(SPLIT_PROTOCOL_VERSION.to_be_bytes());
    renkin::sha256_hex(hasher.finalize())
}

/// Field names published as `RunProvenance::reproducibility_excludes` --
/// every one a reader should expect to legitimately differ between two
/// otherwise-identical runs (`elapsed_ms`/`latency_ms`: real wall-clock
/// timing; `binary_sha256`: Rust builds aren't bit-reproducible;
/// `corpus_path`: a filesystem path, not corpus content). Only `elapsed_ms`
/// is actually stripped by `reproducibility_hash` below -- the other three
/// never appear inside a `BenchRow` in the first place (they live in
/// `RunProvenance`/`BenchAggregate`, outside this hash's scope), so listing
/// them here is purely documentation of the wider "reproducible modulo
/// what" contract, not something this specific hash needs to strip.
pub(super) const REPRODUCIBILITY_EXCLUDES: &[&str] =
    &["elapsed_ms", "latency_ms", "binary_sha256", "corpus_path"];

/// SHA-256 over every row's fields except `elapsed_ms`, in the rows'
/// existing (already source_line-sorted) order. Deliberately scoped to rows
/// only, not the full report: `overall`/`by_split`/`breakdowns` are pure,
/// deterministic functions of `rows` (no hidden per-run state), so hashing
/// rows alone already implies the whole report is reproducible -- and
/// avoids the self-reference problem of hashing a `BenchReport` that would
/// need to contain this very hash. Two runs against the same corpus/rules/
/// `--template-source` must produce byte-identical rows modulo `elapsed_ms`
/// (see `docs/guides/forward-benchmark.md`'s "Determinism" section) --
/// `tests/bench.rs::benchmark_is_deterministic_modulo_timing_fields`
/// asserts this hash matches across two independent runs directly.
pub(super) fn reproducibility_hash(rows: &[BenchRow]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-forward-bench-reproducibility-v1\0");
    for row in rows {
        let mut value = serde_json::to_value(row).expect("BenchRow always serializes");
        if let Some(obj) = value.as_object_mut() {
            obj.remove("elapsed_ms");
        }
        let bytes = serde_json::to_vec(&value).expect("serde_json::Value always serializes");
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(&bytes);
    }
    renkin::sha256_hex(hasher.finalize())
}
