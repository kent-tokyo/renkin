//! Stock, template and metadata loading.

use super::args::SearchArgs;
use super::output::StockPriceFilterReceipt;
use crate::cli::load_prices;
use crate::cli::stock::load_stock_csv;
use anyhow::Result;
use renkin::DEFAULT_BUILDING_BLOCKS;
use renkin::chem_env;

/// Stock, templates and template metadata loaded from disk.
pub(crate) struct Inputs {
    pub(crate) env: std::sync::Arc<chem_env::ChemEnv>,
    pub(crate) rules: Vec<chem_env::RetroRule>,
    pub(crate) rules_for_selector: std::sync::Arc<Vec<chem_env::RetroRule>>,
    pub(crate) bb_price_map: Option<std::collections::HashMap<String, f64>>,
    pub(crate) template_metadata: Option<renkin::evidence::TemplateMetadataFile>,
    pub(crate) stock_price_filter: Option<StockPriceFilterReceipt>,
}

pub(crate) fn load_inputs(args: &SearchArgs) -> Result<Inputs> {
    let SearchArgs {
        bb_path,
        templates_path,
        template_metadata_path,
        top_templates,
        bb_prices_path,
        stock_path,
        stock_add_default,
        max_bb_price,
        small_molecule_terminal,
        ..
    } = args.clone();
    // --stock overrides --building-blocks and --bb-prices
    let mut stock_price_filter: Option<StockPriceFilterReceipt> = None;
    // A large vendor stock (`.smi`, or a compiled `.rstock`) is streamed by
    // `ChemEnv::load` instead of being read whole as a priced CSV. Streaming
    // carries no price column, so `--max-bb-price` keeps the CSV path.
    let stream_stock = stock_path.as_deref().filter(|path| {
        max_bb_price.is_none()
            && (path.to_ascii_lowercase().ends_with(".smi")
                || path.to_ascii_lowercase().ends_with(".rstock"))
    });
    let (env, bb_price_map) = if let Some(path) = stream_stock {
        let mut stock_env = chem_env::ChemEnv::load(path)?;
        if stock_add_default {
            let default_env = match bb_path {
                Some(ref bb) => chem_env::ChemEnv::load(bb)?,
                None => chem_env::ChemEnv::load("data/building_blocks.smi")
                    .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS)),
            };
            stock_env.merge(default_env);
        }
        (stock_env, None)
    } else if let Some(ref path) = stock_path {
        let mut entries = load_stock_csv(path)?;
        if let Some(cap) = max_bb_price {
            let before = entries.len();
            let unpriced = entries.iter().filter(|e| e.price_jpy.is_none()).count();
            entries.retain(|e| e.price_jpy.is_none_or(|price| price <= cap));
            stock_price_filter = Some(StockPriceFilterReceipt {
                max_price: cap,
                entries_kept: entries.len(),
                entries_excluded: before - entries.len(),
                unpriced_entries_kept: unpriced,
            });
        }
        let smiles_owned: Vec<String> = entries.iter().map(|e| e.smiles.clone()).collect();
        let smiles_refs: Vec<&str> = smiles_owned.iter().map(|s| s.as_str()).collect();
        let mut stock_env = chem_env::ChemEnv::in_memory(&smiles_refs);
        if stock_add_default {
            let default_env = match bb_path {
                Some(ref bb) => chem_env::ChemEnv::load(bb)?,
                None => chem_env::ChemEnv::load("data/building_blocks.smi")
                    .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS)),
            };
            stock_env.merge(default_env);
        }
        let prices: std::collections::HashMap<String, f64> = entries
            .into_iter()
            .filter_map(|e| e.price_jpy.map(|p| (e.smiles, p)))
            .collect();
        (stock_env, Some(prices))
    } else {
        let env = match bb_path {
            Some(ref path) => chem_env::ChemEnv::load(path)?,
            None => chem_env::ChemEnv::load("data/building_blocks.smi")
                .unwrap_or_else(|_| chem_env::ChemEnv::in_memory(DEFAULT_BUILDING_BLOCKS)),
        };
        let prices = bb_prices_path.as_deref().map(load_prices).transpose()?;
        (env, prices)
    };
    let env = match small_molecule_terminal {
        Some(max_heavy_atoms) => env.with_small_molecule_terminal(max_heavy_atoms),
        None => env,
    };

    let mut rules = chem_env::default_rules();
    if let Some(ref path) = templates_path {
        chem_env::validate_template_file(path)?;
        let mut extra = chem_env::load_rules_from_file(path);
        if let Some(k) = top_templates {
            extra = chem_env::top_templates_by_weight(extra, k);
        }
        eprintln!("Loaded {} templates from {path}", extra.len());
        report_hash_atom_unsupported(&extra);
        rules.extend(extra);
    }

    // Malformed metadata must fail before any search runs.
    let template_metadata = template_metadata_path
        .as_deref()
        .map(renkin::evidence::load_template_metadata)
        .transpose()?;
    if let Some(ref tm) = template_metadata {
        let known_ids: std::collections::HashSet<&str> =
            rules.iter().map(|r| r.template_id.as_str()).collect();
        renkin::evidence::warn_unknown_templates(tm, &known_ids);
    }
    // Keep the selector's lookahead cache tied to this exact stock/rule
    // snapshot while the search borrows the same loaded inputs.
    let env = std::sync::Arc::new(env);
    let rules_for_selector = std::sync::Arc::new(rules.clone());
    Ok(Inputs {
        env,
        rules,
        rules_for_selector,
        bb_price_map,
        template_metadata,
        stock_price_filter,
    })
}

/// Issue #99: which loaded templates are `Unsupported` for concrete
/// application (their `[#N]` hash-atoms have no usable concrete-element
/// reading, so they can never produce a route), grouped by reason. Pure
/// classification, no I/O -- see `report_hash_atom_unsupported` for the
/// load-time stderr summary this backs.
pub(crate) fn count_hash_atom_unsupported(
    rules: &[chem_env::RetroRule],
) -> std::collections::BTreeMap<&'static str, usize> {
    let mut by_reason: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    for rule in rules {
        if let chem_env::ConcreteApplicationStatus::Unsupported { reason } =
            chem_env::concrete_application_status(&rule.smirks)
        {
            let key = match reason {
                chem_env::HashAtomUnsupportedReason::UnhandledSyntax => "unhandled_syntax",
                chem_env::HashAtomUnsupportedReason::InconsistentElement => "inconsistent_element",
                chem_env::HashAtomUnsupportedReason::VariantLimitExceeded { .. } => {
                    "variant_limit_exceeded"
                }
                chem_env::HashAtomUnsupportedReason::NoValidVariant => "no_valid_variant",
            };
            *by_reason.entry(key).or_insert(0) += 1;
        }
    }
    by_reason
}

/// Issue #99: a normal search run had no in-band signal that some loaded
/// templates are unsupported for concrete application — the only way to
/// see this was `examples/hashatom_corpus_stats.rs`, run offline against a
/// template file directly. Silent when there's nothing to report (both
/// checked-in corpora currently have zero unsupported templates); prints a
/// reason-broken-down summary otherwise, right after the existing
/// unconditional "Loaded N templates" line — load-time, not requiring a
/// search to actually run one to completion.
pub(crate) fn report_hash_atom_unsupported(rules: &[chem_env::RetroRule]) {
    let by_reason = count_hash_atom_unsupported(rules);
    let total: usize = by_reason.values().sum();
    if total == 0 {
        return;
    }
    let breakdown = by_reason
        .iter()
        .map(|(reason, count)| format!("{reason}={count}"))
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!(
        "  {total} of {} loaded templates are unsupported for concrete application \
         (will never produce a route): {breakdown}",
        rules.len()
    );
}

#[cfg(test)]
mod hash_atom_unsupported_report_tests {
    use super::*;

    fn rule(name: &str, smirks: &str) -> chem_env::RetroRule {
        chem_env::RetroRule {
            name: name.to_string(),
            template_id: chem_env::template_id_for_smirks(smirks),
            smirks: smirks.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn no_unsupported_templates_yields_empty_map() {
        let rules = vec![rule(
            "ester_cleavage",
            "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]",
        )];
        assert!(count_hash_atom_unsupported(&rules).is_empty());
    }

    #[test]
    fn inconsistent_element_is_classified_and_counted() {
        // Same atom-map number (1) resolves to carbon on the reactant side
        // and nitrogen on the product side -- internally inconsistent.
        let rules = vec![rule("bad", "[#6:1]>>[#7:1]")];
        let by_reason = count_hash_atom_unsupported(&rules);
        assert_eq!(by_reason.get("inconsistent_element"), Some(&1));
        assert_eq!(by_reason.values().sum::<usize>(), 1);
    }

    #[test]
    fn multiple_unsupported_rules_of_the_same_reason_accumulate() {
        let rules = vec![
            rule("bad1", "[#6:1]>>[#7:1]"),
            rule("bad2", "[#8:2]>>[#9:2]"),
            rule("ok", "[O:3]=[C:2]-[OH:1]>>C-[O:1]-[C:2]=[O:3]"),
        ];
        let by_reason = count_hash_atom_unsupported(&rules);
        assert_eq!(by_reason.get("inconsistent_element"), Some(&2));
        assert_eq!(by_reason.values().sum::<usize>(), 2);
    }
}
