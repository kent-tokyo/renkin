//! Command-line interface of the `renkin` binary.

use crate::cli::audit_route::run_audit_route;
use crate::cli::batch::run_batch;
use crate::cli::capabilities::run_capabilities;
use crate::cli::doctor::run_doctor;
use crate::cli::evidence::run_evidence;
use crate::cli::expand::run_expand;
use crate::cli::stock::run_stock;
use crate::cli::template::run_template;
use anyhow::Result;
use renkin::io_limits::read_bounded_text_file;

mod audit_route;
mod batch;
mod capabilities;
mod constraints;
mod doctor;
mod evidence;
mod expand;
mod objectives;
mod search_cmd;
mod stock;
mod template;
mod util;

pub(crate) fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(result) = dispatch_subcommand(&args) {
        return result;
    }
    search_cmd::run_search_cli(&args)
}

/// Dispatch command-specific surfaces before parsing the backward-compatible
/// root search flags. `None` deliberately means "use root search", not an
/// unknown subcommand: root search retains its historical unknown-option
/// error for all other first arguments.
fn dispatch_subcommand(args: &[String]) -> Option<Result<()>> {
    let command_args = args.get(2..).unwrap_or_default();
    let result = match args.get(1).map(String::as_str) {
        Some("stock") => run_stock(command_args),
        Some("template") => run_template(command_args),
        Some("evidence") => run_evidence(command_args),
        Some("audit-route") => run_audit_route(command_args),
        Some("doctor") => run_doctor(command_args),
        Some("capabilities") => run_capabilities(command_args),
        Some("expand") => run_expand(command_args),
        Some("batch") => run_batch(command_args),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn required_flag_value<'a>(
    args: &'a [String],
    index: &mut usize,
    flag: &str,
) -> Result<&'a str> {
    *index += 1;
    args.get(*index)
        .map(String::as_str)
        .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))
}

pub(crate) fn load_prices(path: &str) -> Result<std::collections::HashMap<String, f64>> {
    let content = read_bounded_text_file(path, "building-block prices")?;
    Ok(content
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (smiles, price) = l.split_once(',')?;
            let price: f64 = price.trim().parse().ok()?;
            Some((smiles.trim().to_string(), price))
        })
        .collect())
}
