//! `SearchEngine`: reuse prepared rules across searches.

use super::*;

/// Reusable, immutable search assets for repeated queries against one stock
/// and rule set.
///
/// The free-standing [`find_routes`] API remains the compatibility entry point
/// for one-off calls. Long-lived callers should keep one `SearchEngine`: it
/// compiles reaction templates once and lazily builds the optional bond index
/// once, instead of repeating target-independent setup for every molecule.
pub struct SearchEngine {
    pub(super) env: ChemEnv,
    pub(super) rules: Vec<RetroRule>,
    pub(super) prepared_rules: crate::chem_env::PreparedRuleSet,
    pub(super) bond_index: OnceLock<TemplateBondIndex>,
}

impl SearchEngine {
    pub fn new(env: ChemEnv, rules: Vec<RetroRule>) -> Self {
        let prepared_rules = crate::chem_env::PreparedRuleSet::new(&rules);
        Self {
            env,
            rules,
            prepared_rules,
            bond_index: OnceLock::new(),
        }
    }

    pub fn env(&self) -> &ChemEnv {
        &self.env
    }

    pub fn rules(&self) -> &[RetroRule] {
        &self.rules
    }

    pub fn find_routes(
        &self,
        target_smiles: &str,
        config: &SearchConfig,
    ) -> Result<(Vec<Route>, SearchStats)> {
        let result =
            self.find_routes_with_control(target_smiles, config, &SearchControl::unlimited())?;
        Ok((result.routes, result.stats))
    }

    pub fn find_routes_with_control(
        &self,
        target_smiles: &str,
        config: &SearchConfig,
        control: &SearchControl,
    ) -> Result<SearchRunResult> {
        let bond_index = config.bond_index.then(|| {
            self.bond_index
                .get_or_init(|| TemplateBondIndex::build(&self.rules))
        });
        find_routes_with_control_prepared(
            target_smiles,
            &self.env,
            &self.rules,
            config,
            control,
            &self.prepared_rules,
            bond_index,
        )
    }
}

/// Lower every priority entry's step cost to the cheapest sibling cost (see
/// [`SearchConfig::priority_templates`]). Returns how many entries were
/// promoted (cost actually lowered).
pub(super) fn promote_priority_entries(
    entries: &mut [RetroEntry],
    priority: &std::collections::HashSet<String>,
) -> u64 {
    let Some(min_cost) = entries
        .iter()
        .map(|e| e.step_cost)
        .filter(|c| c.is_finite())
        .min_by(f64::total_cmp)
    else {
        return 0;
    };
    let mut promoted = 0;
    for entry in entries.iter_mut() {
        if (priority.contains(&entry.template_id) || priority.contains(&entry.rule_name))
            && entry.step_cost > min_cost
        {
            entry.step_cost = min_cost;
            promoted += 1;
        }
    }
    promoted
}

/// Keep the `limit` cheapest distinct precursor sets of one expansion (see
/// [`SearchConfig::max_branching`]). Entries sharing a kept precursor set are
/// all retained; surviving entries keep their original relative order, so
/// the downstream child loop sees the same sequence minus pruned entries.
pub(super) fn cap_branching(entries: &mut Vec<RetroEntry>, limit: usize) {
    fn signature(entry: &RetroEntry) -> SmallVec<[&str; 4]> {
        let mut sig: SmallVec<[&str; 4]> =
            entry.precursor_smiles.iter().map(|s| s.as_ref()).collect();
        sig.sort_unstable();
        sig
    }
    let mut order: Vec<usize> = (0..entries.len()).collect();
    // Stable: equal costs keep proposal order.
    order.sort_by(|&a, &b| entries[a].step_cost.total_cmp(&entries[b].step_cost));
    let mut kept: FxHashSet<SmallVec<[&str; 4]>> = FxHashSet::default();
    for &index in &order {
        if kept.len() >= limit {
            break;
        }
        kept.insert(signature(&entries[index]));
    }
    let keep: Vec<bool> = entries
        .iter()
        .map(|entry| kept.contains(&signature(entry)))
        .collect();
    drop(kept);
    let mut index = 0;
    entries.retain(|_| {
        let retain = keep[index];
        index += 1;
        retain
    });
}
