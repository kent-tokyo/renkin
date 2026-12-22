//! Flag lookup and atomic artifact writing shared by subcommands.

/// Returns the value following the first occurrence of `--name` in `args`,
/// or `None` if the flag isn't present (or has no following value).
pub(crate) fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].as_str())
}

/// Whether bare boolean flag `name` (e.g. `--force`) appears anywhere in `args`.
pub(crate) fn flag_present(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Lexical same-path check via `std::path::absolute` (pure path
/// normalization, no filesystem access -- works even when one side
/// doesn't exist yet, unlike `std::fs::canonicalize`). Not symlink-aware;
/// just enough to catch the common "--input and --output point at
/// literally the same path" mistake before any file gets truncated.
pub(crate) fn same_path(a: &str, b: &str) -> bool {
    match (std::path::absolute(a), std::path::absolute(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
