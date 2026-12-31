//! The best-first search loop.

use super::*;

pub(crate) fn find_routes_with_control_prepared(
    target_smiles: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    config: &SearchConfig,
    control: &SearchControl,
    prepared_rules: &crate::chem_env::PreparedRuleSet,
    prepared_bond_index: Option<&TemplateBondIndex>,
) -> Result<SearchRunResult> {
    validate_search_budget(target_smiles, config)?;
    validate_rule_weights(rules)?;
    let target_mol = mol_from_smiles(target_smiles)?;
    let target_canonical = to_canonical(&target_mol);

    // Default rule order when no scorer/bond-index retrieval narrows it down.
    // Phase D (2026-07): the NN scorer used to rank ONCE against the root target
    // and reuse that order for every deeper intermediate. Measurement (986 solved
    // targets, 994 depth>=1 ground-truth steps) showed that's a poor proxy for
    // what's actually applicable at an intermediate: top-100 recall of the
    // ground-truth rule was 37.1% under root-only ranking vs 64.1% re-ranked
    // fresh on the intermediate (median rank 304 -> 27). So scoring now happens
    // per-node, right below in the retro_cache-miss branch — which already keys
    // on canonical intermediate SMILES, so each unique intermediate still gets
    // exactly one ONNX call for the whole search (cache hits skip it entirely).
    let ranked_rules: Vec<&RetroRule> = rules.iter().collect();
    let max_rule_weight = rules.iter().map(|r| r.weight).fold(1.0_f64, f64::max);

    // Phase 1B: template_id -> smirks, built once, used only when
    // candidate-trace collection is active (`config.candidate_trace_cap`)
    // to classify each traced candidate's provenance.
    let template_smirks: FxHashMap<&str, &str> = if config.candidate_trace_cap.is_some() {
        rules
            .iter()
            .map(|r| (r.template_id.as_str(), r.smirks.as_str()))
            .collect()
    } else {
        FxHashMap::default()
    };

    // Bond-center template index — built once, queried per-expansion (O(bonds) per node).
    let local_bond_idx = (config.bond_index && prepared_bond_index.is_none())
        .then(|| TemplateBondIndex::build(rules));
    let bond_idx = config
        .bond_index
        .then(|| prepared_bond_index.or(local_bond_idx.as_ref()))
        .flatten();

    // Local, mutable "is the reranker still usable this run" handle,
    // separate from `config.reranker` (which is immutable for the whole
    // call): a mid-run inference error disables it for the remainder of
    // this search rather than retrying every subsequent expansion, and
    // `reranker_failures` records that it happened (expected value: 0).
    let mut active_reranker = config.reranker.as_deref();
    let mut reranker_failures: u64 = 0;

    // Issue #101 Task 35: template_id -> &RetroRule, built once, used only
    // when a reranker is configured (extract_features needs it to compute
    // reaction-center features from each source's SMIRKS). This setup step
    // is itself fallible -- index_rules_by_template_id hard-errors on a
    // corpus with a conflicting duplicate template_id -- and must degrade
    // exactly like a mid-run inference failure does (warn, disable the
    // reranker for this whole run, never a hard error), not propagate via
    // `?` and abort the search entirely just because the reranker happened
    // to be turned on.
    let templates_by_id: std::collections::HashMap<String, &RetroRule> =
        if active_reranker.is_some() {
            match crate::candidate::index_rules_by_template_id(rules) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!(
                        "warning: reranker setup failed ({e:#}); falling back to legacy \
                         ordering for this run"
                    );
                    reranker_failures += 1;
                    active_reranker = None;
                    std::collections::HashMap::new()
                }
            }
        } else {
            std::collections::HashMap::new()
        };

    #[cfg(not(target_arch = "wasm32"))]
    let t0 = std::time::Instant::now();
    #[cfg(not(target_arch = "wasm32"))]
    let mut nodes_popped: u64 = 0;
    let mut nodes_expanded: u64 = 0;
    let mut max_depth_reached = false;
    let mut beam_limit_hit = false;
    // Issue #296: the route policy this run enforces, resolved once
    // (element masks folded in) rather than per accepted route.
    let route_constraints = config.effective_route_constraints();
    let mut route_constraint_diagnostics = RouteConstraintDiagnostics::default();
    let mut matched_templates: u64 = 0;
    let mut stock_hits: u64 = 0;
    let mut stock_lookup_diagnostics = StockLookupDiagnostics::default();
    let mut retro_cache_hits: u64 = 0;
    let mut ring_context_diagnostics = crate::ring_context::RingContextDiagnostics::default();
    let mut retro_cache_misses: u64 = 0;
    let mut crowd_out = CrowdOutDiagnostics::default();
    let mut route_integrity = RouteIntegrityDiagnostics::default();
    let mut termination = SearchTermination::Completed;
    let mut first_route_nodes_expanded: Option<u64> = None;
    let mut first_route_expansion_calls: Option<u64> = None;
    #[allow(unused_mut)]
    let mut first_route_elapsed_us: Option<u64> = None;
    let mut banned_precursor_candidates: u64 = 0;
    let mut branching_pruned_candidates: u64 = 0;
    let mut expansion_limit_reached = false;
    let mut tree_size_limit_reached = false;
    let mut priority_candidates_promoted: u64 = 0;
    // The root node below counts as the first generated node.
    let mut nodes_generated: u64 = 1;

    let mut routes: Vec<Route> = Vec::new();
    let mut best_g_by_frontier: FxHashMap<FrontierKey, f64> = FxHashMap::default();
    // The frontier lives behind `SearchStrategy` (issue #296 item 4): this
    // loop never touches a heap directly, so a different frontier discipline
    // is a new implementation rather than a new branch in here.
    let mut strategy = BestFirstStrategy::new();
    let mut sa_cache: FxHashMap<String, f64> = FxHashMap::default();
    let mut bb_cache: FxHashMap<String, bool> = FxHashMap::default();
    // The root comes from external text and may be canonical but not yet
    // standardized according to the stock identity policy. Resolve it once
    // from the already-parsed molecule; every generated descendant is
    // standardized before it enters the frontier.
    //
    // `exclude_target_from_stock` pins the root to "not stock" in the same
    // per-search cache every later lookup consults, so the target can never
    // become a terminal anywhere in this search (root or a cyclic
    // re-occurrence). No stock lookup is performed for it in that case.
    let target_is_building_block = if config.exclude_target_from_stock {
        false
    } else {
        let in_stock = env.is_search_terminal(&target_mol);
        stock_lookup_diagnostics.cache_misses += 1;
        if in_stock {
            stock_lookup_diagnostics.positive_results += 1;
        } else {
            stock_lookup_diagnostics.negative_results += 1;
        }
        in_stock
    };
    bb_cache.insert(target_canonical.clone(), target_is_building_block);
    let target_smiles_arc: Arc<str> = Arc::from(target_canonical.as_str());
    let target_mol_arc = Arc::new(target_mol);
    let mut molecule_cache: FxHashMap<Arc<str>, Arc<Molecule>> = FxHashMap::default();
    molecule_cache.insert(Arc::clone(&target_smiles_arc), Arc::clone(&target_mol_arc));
    // Opt-D: per-search memoization of apply_retro results.
    // Key: canonical target SMILES. Value: Arc-wrapped filtered expansions.
    // Arc avoids full-Vec cloning on both hit (O(1) Arc::clone) and miss (no extra clone).
    let mut retro_cache: RetroCache = FxHashMap::default();

    let initial: SmallVec<[FEntry; 6]> = smallvec![FEntry {
        smiles: target_smiles_arc,
        mol: target_mol_arc,
    }];
    let h0 = compute_h(
        &initial,
        env,
        &mut sa_cache,
        &mut bb_cache,
        &mut stock_lookup_diagnostics,
        config.value_estimator.as_ref(),
    );
    strategy.push(Node {
        frontier: initial,
        path: None,
        depth: 0,
        g: 0.0,
        h: h0,
        trace_id: None,
        family_key: None,
    });

    'frontier: while let Some(node) = strategy.pop() {
        #[cfg(not(target_arch = "wasm32"))]
        {
            nodes_popped += 1;
        }
        // `max_routes` completion is checked *before* the deadline
        // (checkpoint 1 below): a search that already has everything it
        // was asked for is `Completed`, never `DeadlineExceeded`, even if
        // the clock happens to have also passed in the same instant --
        // the work genuinely finished, and callers auditing `termination`
        // should be able to tell "got what it needed" apart from "ran out
        // of time" without a race on which check happened to run first.
        if routes.len() >= config.max_routes {
            break;
        }
        // Checkpoint 1/3 (main frontier-loop top): cheapest, most frequent
        // check -- before any work happens for this popped node. The only
        // checkpoint reached on this loop's several `continue` paths
        // (depth cap, closed-set hit, empty/unparseable frontier entry)
        // that never reach checkpoint 2 or the child-processing check at
        // all -- not just a redundant early copy of them.
        if control.is_expired() {
            termination = SearchTermination::DeadlineExceeded;
            break;
        }

        // Single pass: count unsolved + find first unsolved entry simultaneously.
        let mut n_unsolved = 0usize;
        let mut first_unsolved: Option<&FEntry> = None;
        for e in node.frontier.iter() {
            if !is_bb_cached(&e.smiles, env, &mut bb_cache, &mut stock_lookup_diagnostics) {
                n_unsolved += 1;
                if first_unsolved.is_none() {
                    first_unsolved = Some(e);
                }
                crowd_out.non_stock_candidates += 1;
            } else {
                stock_hits += 1;
                crowd_out.stock_terminal_candidates += 1;
            }
        }

        if n_unsolved == 0 {
            let steps = collect_path(node.path.as_ref());
            let building_blocks = extract_building_blocks(&steps);
            #[allow(unused_mut)]
            let mut candidate = Route {
                steps,
                depth: node.depth,
                score: node.g,
                building_blocks,
                confidence: 0.0,          // computed below
                convergency: 0.0,         // computed below
                success_probability: 0.0, // computed below
                route_cost: 0.0,          // computed below
            };
            // Acceptance boundary (RENKIN Bridge PR1): a structurally
            // invalid candidate is discarded here and only here -- the
            // search itself is untouched, so it falls through to the same
            // depth-cap/expansion logic below exactly as an accepted
            // candidate would, and keeps looking for a valid one.
            let defects = route_integrity_defects(&candidate, &target_canonical);
            // Route-constraint gate (issue #296). Evaluated here, after the
            // integrity boundary and before the route takes one of the
            // `max_routes` slots, so an ineligible route costs the caller
            // nothing but continued search. Skipped entirely when no clause
            // is set, which keeps the default path byte-for-byte unchanged.
            let constraint_rejection = if defects.is_empty() && !route_constraints.is_empty() {
                if route_constraints.needs_derived_metrics() {
                    // `route_cost`/`confidence`/`success_probability` are
                    // filled in after the search for presentation; a clause
                    // that reads one needs it now, for this candidate only.
                    populate_route_metadata(
                        std::slice::from_mut(&mut candidate),
                        rules,
                        max_rule_weight,
                        config,
                    );
                }
                let leaf_mask = if route_constraints.needs_element_masks() {
                    route_leaf_element_mask(&candidate)
                } else {
                    0
                };
                route_constraints.rejection(&candidate, leaf_mask)
            } else {
                None
            };
            if let Some(clause) = constraint_rejection {
                route_constraint_diagnostics.record(clause);
            } else if defects.is_empty() {
                if routes.is_empty() {
                    first_route_nodes_expanded = Some(nodes_expanded);
                    first_route_expansion_calls = Some(retro_cache_misses);
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        first_route_elapsed_us =
                            Some(u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX));
                    }
                }
                routes.push(candidate);
            } else {
                route_integrity.record(&defects);
            }
        }

        if node.depth >= config.max_depth {
            max_depth_reached = true;
            continue;
        }

        if !should_expand_frontier(&node.frontier, node.g, &mut best_g_by_frontier) {
            continue;
        }
        // Deterministic budget: checked immediately before an expansion
        // would be counted, so `nodes_expanded` never exceeds the limit.
        if config
            .max_expansions
            .is_some_and(|limit| nodes_expanded >= limit)
        {
            expansion_limit_reached = true;
            break;
        }
        // This is part of the serialized search contract, including WASM;
        // only the separate `nodes_popped` timing counter is native-only.
        nodes_expanded += 1;

        let Some(target_entry) = first_unsolved.or_else(|| node.frontier.first()) else {
            continue;
        };
        // FEntry already stores canonical SMILES. Borrow it through the hot
        // frontier loop; allocating an owned String here on every popped node
        // was unnecessary, especially on retro-cache hits. Clone only at the
        // cache insertion and route/path fields that actually require owned data.
        let target_smi = target_entry.smiles.as_ref();
        let target_mol = Arc::clone(&target_entry.mol);

        // Opt-D: look up the memoized expansion for this target molecule.
        // On cache miss: run apply_retro in parallel (native) / sequential (WASM),
        // filter invalid results, precompute net step cost, and store.
        // On cache hit: O(1) Arc::clone — no Vec data is copied.
        let expansions: Arc<Vec<RetroEntry>> = if let Some(cached) = retro_cache.get(target_smi) {
            retro_cache_hits += 1;
            Arc::clone(cached) // O(1): pointer copy only, no Vec clone
        } else {
            retro_cache_misses += 1;
            #[cfg(not(target_arch = "wasm32"))]
            let expansion_t0 = config.timing_diagnostics.then(std::time::Instant::now);
            // Bond-center retrieval: filter ranked_rules to those relevant to this molecule's bonds.
            // Else, per-node NN ranking (Phase D) — scored fresh against THIS intermediate,
            // not the root; this whole branch only runs once per unique canonical
            // `target_smi` (retro_cache dedupes repeat visits), so it's exactly one ONNX
            // inference call per unique intermediate for the whole search, same as a
            // dedicated SMILES-keyed cache would give, with no extra cache to maintain.
            // Falls back to ranked_rules unchanged when neither is configured.
            let retrieved: Vec<&RetroRule>;
            let per_node: Vec<&RetroRule>;
            let active_rules: &[&RetroRule] = if let Some(idx) = bond_idx {
                let retrieval = idx.retrieve_with_diagnostics(&target_mol, 0, rules);
                crowd_out.bond_index_candidates_before_element_filter +=
                    retrieval.candidates_before_element_filter as u64;
                crowd_out.bond_index_candidates_after_element_filter +=
                    retrieval.candidates_after_element_filter as u64;
                retrieved = if retrieval.indices.is_empty() {
                    // An empty indexed result is a strong signal that the
                    // coarse bond signature missed the target, not that no
                    // chemistry is applicable. Retry the complete rule set
                    // only in this case. Existing non-empty indexed runs
                    // retain their exact candidate set and ordering.
                    crowd_out.bond_index_empty_fallbacks += 1;
                    ranked_rules.clone()
                } else {
                    retrieval
                        .indices
                        .into_iter()
                        .filter_map(|i| rules.get(i))
                        .collect()
                };
                &retrieved
            } else if let Some(v) = nn_rank(config, rules, target_smi) {
                per_node = v;
                &per_node
            } else {
                &ranked_rules
            };
            crowd_out.rules_attempted_total += active_rules.len() as u64;

            // Shared with the standalone `propose_one_step` candidate-pool API
            // (`crate::candidate::raw_propose`) so route search and offline
            // candidate generation apply the exact same rule-application
            // logic -- this must stay a call, not a re-inlined copy.
            // find_routes' own active-rule selection (above) is *not* a
            // ProposalMode -- it has its own bond_idx/nn_rank/ranked_rules
            // fallback chain, including per-node NN re-ranking that
            // ProposalMode::ScorerConditioned deliberately does not
            // reproduce (see candidate module doc) -- so these scores are
            // marked NotApplicable rather than reusing UpstreamScoreStatus's
            // Available variant, which is reserved for candidate-pool
            // generation going through an explicit ProposalMode.
            let scored_active_rules: Vec<crate::candidate::ScoredRuleRef<'_>> = active_rules
                .iter()
                .enumerate()
                .map(|(rank, &rule)| crate::candidate::ScoredRuleRef {
                    rule,
                    source_rank: rank,
                    upstream_score: None,
                    upstream_score_status: crate::candidate::UpstreamScoreStatus::NotApplicable,
                })
                .collect();
            let (
                mut raw_proposals,
                step_ring_diag,
                step_sbl_findings,
                step_gated_out,
                step_element_accounting_gated_out,
            ) = {
                #[cfg(not(target_arch = "wasm32"))]
                let proposal_t0 = config.timing_diagnostics.then(std::time::Instant::now);
                let result = crate::candidate::raw_propose(
                    &target_mol,
                    target_smi,
                    &scored_active_rules,
                    Some(prepared_rules),
                    crate::ring_context::RingContextArgs {
                        config: config.ring_context.clone(),
                    },
                    config.spectator_bond_policy,
                    config.element_accounting_policy,
                );
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(t0) = proposal_t0 {
                    crowd_out.retro_proposal_wall_time_us += t0.elapsed().as_micros() as u64;
                }
                result
            };
            #[cfg(not(target_arch = "wasm32"))]
            let postprocess_t0 = config.timing_diagnostics.then(std::time::Instant::now);
            let mut step_ring_diag = step_ring_diag;
            let mut step_sbl_findings = step_sbl_findings;
            let mut step_gated_out = step_gated_out;
            let mut step_element_accounting_gated_out = step_element_accounting_gated_out;

            // A coarse bond index can return a non-empty rule set whose
            // applicable set is suspiciously small: a relevant reaction
            // center may share only a coarse element-pair signature with
            // the target. Retry the complete rule set for zero or one
            // indexed proposal, then merge only proposals not already
            // present. Larger indexed pools retain the fast path and exact
            // candidate set. This is an opt-in recall guard and never runs
            // when bond-index retrieval is disabled.
            if raw_proposals.len() <= 1
                && bond_idx.is_some()
                && active_rules.len() < ranked_rules.len()
            {
                let full_scored_rules: Vec<crate::candidate::ScoredRuleRef<'_>> = ranked_rules
                    .iter()
                    .enumerate()
                    .map(|(rank, &rule)| crate::candidate::ScoredRuleRef {
                        rule,
                        source_rank: rank,
                        upstream_score: None,
                        upstream_score_status: crate::candidate::UpstreamScoreStatus::NotApplicable,
                    })
                    .collect();
                let (
                    full_proposals,
                    full_ring_diag,
                    full_sbl_findings,
                    full_gated_out,
                    full_element_accounting_gated_out,
                ) = crate::candidate::raw_propose(
                    &target_mol,
                    target_smi,
                    &full_scored_rules,
                    Some(prepared_rules),
                    crate::ring_context::RingContextArgs {
                        config: config.ring_context.clone(),
                    },
                    config.spectator_bond_policy,
                    config.element_accounting_policy,
                );
                if !full_proposals.is_empty() {
                    crowd_out.bond_index_no_proposal_fallbacks += 1;
                    // Candidate-level canonical merging below already
                    // deduplicates identical precursor multisets while
                    // retaining all source provenance. Keep both raw pools
                    // here so a full-rule proposal that shares a precursor
                    // set with an indexed proposal cannot lose provenance.
                    raw_proposals.extend(full_proposals);
                    step_ring_diag.merge(&full_ring_diag);
                    step_sbl_findings.extend(full_sbl_findings);
                    step_gated_out.extend(full_gated_out);
                    step_element_accounting_gated_out.extend(full_element_accounting_gated_out);
                }
            }
            if let Some(banned) = config.banned_molecules.as_deref() {
                let before = raw_proposals.len();
                raw_proposals.retain(|proposal| {
                    !proposal.precursors.iter().any(|precursor| {
                        banned.contains(precursor.smiles.as_str())
                            || banned.contains(&crate::chem_env::canonical_stock_identity(
                                &precursor.mol,
                            ))
                    })
                });
                banned_precursor_candidates += (before - raw_proposals.len()) as u64;
            }
            ring_context_diagnostics.merge(&step_ring_diag);
            crowd_out
                .spectator_bond_loss_findings
                .extend(step_sbl_findings);
            crowd_out.spectator_bond_gated_out.extend(step_gated_out);
            crowd_out
                .element_accounting_gated_out
                .extend(step_element_accounting_gated_out);

            // Issue #101 Task 35: score this expansion's candidate pool once
            // (not per-proposal) when a reranker is still active. A failure
            // here disables the reranker for the rest of this search (see
            // `active_reranker`'s doc) and falls back to legacy ordering for
            // this expansion and every later one -- never a hard error.
            let reranker_bonus_by_id: Option<FxHashMap<String, f64>> =
                if let Some(reranker) = active_reranker {
                    let cached_lookup =
                        |smiles: &str| cached_one_step_stock_terminal(smiles, &retro_cache, env);
                    let ranking_context = crate::candidate::CandidateRankingContext {
                        one_step_stock_terminal: Some(&cached_lookup),
                    };
                    match reranker_rank_bonuses(
                        reranker,
                        target_smi,
                        &target_mol,
                        &raw_proposals,
                        &templates_by_id,
                        &ranking_context,
                    ) {
                        Ok(map) => Some(map),
                        Err(e) => {
                            eprintln!(
                                "warning: reranker inference failed ({e:#}); falling back to \
                                 legacy ordering for the remainder of this search"
                            );
                            reranker_failures += 1;
                            active_reranker = None;
                            None
                        }
                    }
                } else {
                    None
                };

            #[cfg(not(target_arch = "wasm32"))]
            let materialization_t0 = config.timing_diagnostics.then(std::time::Instant::now);
            let mut entries: Vec<RetroEntry> = raw_proposals
                .into_iter()
                .map(|p| {
                    let fallback_bonus = template_bonus(p.rule_weight, max_rule_weight);
                    let bonus = if let Some(ref map) = reranker_bonus_by_id {
                        let mut key: Vec<String> =
                            p.precursors.iter().map(|pm| pm.smiles.clone()).collect();
                        key.sort_unstable();
                        // A miss here would mean this exact raw_proposals
                        // slice produced a different candidate_id set when
                        // merged for scoring above than when re-keyed here
                        // -- an internal inconsistency between this
                        // function and merge_into_candidates/
                        // candidate_id_for, not a runtime/data condition to
                        // degrade gracefully from (unlike a genuinely
                        // external reranker failure, which IS handled by
                        // falling back). 0.0 would be silently
                        // indistinguishable from a legitimate worst-rank
                        // bonus (rank_bonus(count-1, count) == 0.0), so
                        // fail loudly instead of masking it.
                        *map.get(&crate::candidate::candidate_id_for(target_smi, &key))
                            .unwrap_or_else(|| {
                                panic!(
                                    "candidate_id for proposal (rule {:?}, precursors {:?}) \
                                     missing from reranker_bonus_by_id -- this is a bug in \
                                     reranker_rank_bonuses/candidate_id_for consistency, not a \
                                     reranker failure",
                                    p.rule_name, key
                                )
                            })
                    } else if let Some(ref prior) = config.reaction_prior {
                        prior.prior_for_template(&p.template_id, &p.rule_name, target_smi)
                    } else {
                        fallback_bonus
                    };
                    // A third-party prior is advisory ordering input, not a
                    // trusted numerical source. Keep a malformed model
                    // response from injecting NaN/Infinity into `g` and the
                    // BinaryHeap; falling back is equivalent to running
                    // without that prior for this proposal.
                    let bonus = if bonus.is_finite() {
                        bonus.max(0.0)
                    } else {
                        fallback_bonus
                    };
                    let step_c = step_cost_iter(p.precursors.iter().map(|pm| &pm.mol)) - bonus;
                    let mut precursor_smiles = Vec::with_capacity(p.precursors.len());
                    for precursor in p.precursors {
                        let smiles: Arc<str> = Arc::from(precursor.smiles);
                        molecule_cache
                            .entry(Arc::clone(&smiles))
                            .or_insert_with(|| Arc::new(precursor.mol));
                        precursor_smiles.push(smiles);
                    }
                    RetroEntry {
                        rule_name: p.rule_name,
                        template_id: p.template_id,
                        step_cost: step_c,
                        precursor_smiles,
                    }
                })
                .collect();
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(t0) = materialization_t0 {
                crowd_out.candidate_materialization_wall_time_us += t0.elapsed().as_micros() as u64;
            }

            // Default unlimited native searches can score the independent
            // unseen precursor molecules concurrently. This leaves every
            // score and the later frontier-order summation unchanged; it only
            // moves the expensive molecule-local SA/ring work off the serial
            // child loop. Timed searches retain their per-candidate
            // cancellation cadence, and custom estimators retain their
            // historical call behavior.
            #[cfg(not(target_arch = "wasm32"))]
            if config.value_estimator.is_none()
                && config.forbidden_elements == 0
                && control.deadline.is_none()
            {
                #[cfg(not(target_arch = "wasm32"))]
                let precompute_t0 = config.timing_diagnostics.then(std::time::Instant::now);
                let precomputed = precompute_default_sa_scores(
                    &entries,
                    &molecule_cache,
                    env,
                    &mut sa_cache,
                    &mut bb_cache,
                    &mut stock_lookup_diagnostics,
                );
                crowd_out.sa_precompute_molecules += precomputed as u64;
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(t0) = precompute_t0 {
                    crowd_out.candidate_precompute_wall_time_us += t0.elapsed().as_micros() as u64;
                }
            }

            // Optional direct-generator arm. It augments, rather than
            // replaces, native rule proposals so an external model cannot
            // silently narrow RENKIN's established candidate space.
            if let Some(generator) = config.retro_generator.as_deref() {
                let (direct_entries, direct_diagnostics) = direct_generator_entries(
                    generator,
                    target_smi,
                    node.depth,
                    &mut molecule_cache,
                );
                crowd_out.direct_generator_proposals += direct_diagnostics.proposals;
                crowd_out.direct_generator_admitted += direct_diagnostics.admitted;
                crowd_out.direct_generator_integrity_rejected +=
                    direct_diagnostics.integrity_rejected;
                crowd_out.direct_generator_parse_rejected += direct_diagnostics.parse_rejected;
                crowd_out.direct_generator_same_target_rejected +=
                    direct_diagnostics.same_target_rejected;
                entries.extend(direct_entries);
            }

            // Account for duplicate outcomes before the child loop. Exact
            // repeats from one template are skipped there before heuristic,
            // path, and heap work; cross-template collisions remain intact so
            // distinct provenance/evidence is never discarded.
            #[cfg(not(target_arch = "wasm32"))]
            let dedup_t0 = config.timing_diagnostics.then(std::time::Instant::now);
            let (cross_dup, after_same_template, after_cross_template) = dedup_counts(&entries);
            crowd_out.cross_template_duplicate_precursor_signatures += cross_dup;
            crowd_out.candidates_generated_before_dedup += entries.len() as u64;
            crowd_out.candidates_after_same_template_dedup += after_same_template;
            crowd_out.candidates_after_cross_template_dedup += after_cross_template;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(t0) = dedup_t0 {
                crowd_out.candidate_dedup_wall_time_us += t0.elapsed().as_micros() as u64;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(t0) = postprocess_t0 {
                crowd_out.candidate_postprocess_wall_time_us += t0.elapsed().as_micros() as u64;
            }

            if let Some(priority) = config.priority_templates.as_deref() {
                priority_candidates_promoted += promote_priority_entries(&mut entries, priority);
            }

            if let Some(limit) = config.max_branching {
                let before = entries.len();
                cap_branching(&mut entries, limit);
                branching_pruned_candidates += (before - entries.len()) as u64;
            }

            let arc = Arc::new(entries);
            retro_cache.insert(target_smi.to_owned(), Arc::clone(&arc));
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(t0) = expansion_t0 {
                crowd_out.retro_expansion_wall_time_us += t0.elapsed().as_micros() as u64;
            }
            arc // no extra clone: Arc move
        };

        // Checkpoint 2/3 (right after the expansion block completes): on a
        // cache miss this follows template application (`raw_propose`),
        // NN scoring (`nn_rank`), and -- when a reranker is configured --
        // `CandidateReranker::score_pool`, none of which are individually
        // interruptible mid-call (see `SearchTermination::DeadlineExceeded`'s
        // doc for the full list this checkpoint can trail). On a cache hit
        // this check is nearly free, same as checkpoint 1.
        if control.is_expired() {
            termination = SearchTermination::DeadlineExceeded;
            break;
        }

        matched_templates += expansions.len() as u64;
        {
            let depth_entry = crowd_out.branching_by_depth.entry(node.depth).or_default();
            depth_entry.nodes_expanded += 1;
            depth_entry.children_produced += expansions.len() as u64;
        }

        // Every child keeps the same parent-frontier entries except the
        // molecule being expanded. Their heuristic contribution is therefore
        // invariant across this whole expansion batch. Compute that prefix
        // once, then continue the exact same left-to-right floating-point fold
        // over each child's appended precursors.
        //
        // This holds for a custom `value_estimator` too: `accumulate_h` sums
        // one independent per-molecule value, and `new_frontier` below is
        // built as "retained entries in parent order, then this child's
        // precursors" -- the identical addition sequence, so the result is
        // bit-identical to recomputing over the whole frontier. The estimator
        // is simply no longer asked for the retained molecules once per child
        // (O(children x frontier) calls) but once per expansion batch. See
        // [`MoleculeValueEstimator`]: estimates must depend only on the
        // SMILES they are given.
        let retained_h = accumulate_h(
            node.frontier
                .iter()
                .filter(|entry| entry.smiles.as_ref() != target_smi)
                .map(|entry| (entry.smiles.as_ref(), entry.mol.as_ref())),
            0.0,
            env,
            &mut sa_cache,
            &mut bb_cache,
            &mut stock_lookup_diagnostics,
            config.value_estimator.as_ref(),
        );

        let mut seen_same_template: FxHashSet<(&str, SmallVec<[&str; 4]>)> = FxHashSet::default();
        let mut seen_cross_template: FxHashSet<SmallVec<[&str; 4]>> = FxHashSet::default();
        for (entry_index, entry) in expansions.iter().enumerate() {
            // Checkpoint 3/3 (per child, before its heavier processing):
            // `expansions` can hold thousands of raw proposals at high
            // template counts, and each one below does real work (a fresh
            // `compute_h` heuristic call, path-node allocation, an
            // optional trace record) before ever reaching the next outer
            // iteration's checkpoint 1 -- checked per entry, not once
            // before the loop, so this loop itself stays boundable rather
            // than being the one place nothing gets checked between
            // outer-loop iterations. A labeled break is required here
            // (plain `break` would only exit this inner `for`) to actually
            // stop the search, not just this one node's expansion.
            if control.is_expired() {
                termination = SearchTermination::DeadlineExceeded;
                break 'frontier;
            }

            if !insert_same_template_signature(&mut seen_same_template, entry) {
                continue;
            }
            if config.cross_template_dedup
                && !insert_cross_template_signature(&mut seen_cross_template, entry)
            {
                continue;
            }

            // Reject constrained dead ends before frontier construction,
            // heuristic evaluation, and path allocation. This branch is
            // inactive for the default unconstrained search.
            if config.forbidden_elements != 0 {
                let mask = config.forbidden_elements;
                if entry
                    .precursor_smiles
                    .iter()
                    .filter(|p| is_bb_cached(p, env, &mut bb_cache, &mut stock_lookup_diagnostics))
                    .any(|p| (elem_mask_from_smiles(p) & mask) != 0)
                {
                    continue;
                }
            }

            let new_frontier: SmallVec<[FEntry; 6]> = node
                .frontier
                .iter()
                .filter(|e| e.smiles.as_ref() != target_smi)
                .cloned()
                .chain(entry.precursor_smiles.iter().map(|smiles| {
                    FEntry {
                        smiles: Arc::clone(smiles),
                        mol: Arc::clone(
                            molecule_cache
                                .get(smiles)
                                .expect("every generated precursor must be interned"),
                        ),
                    }
                }))
                .collect();

            let new_h = accumulate_h(
                entry.precursor_smiles.iter().map(|smiles| {
                    let molecule = molecule_cache
                        .get(smiles)
                        .expect("every generated precursor must be interned");
                    (smiles.as_ref(), molecule.as_ref())
                }),
                retained_h,
                env,
                &mut sa_cache,
                &mut bb_cache,
                &mut stock_lookup_diagnostics,
                config.value_estimator.as_ref(),
            );

            // Retain only a compact reference to the proposal here. Most
            // children are later evicted by the beam, so materializing their
            // full ReactionStep (and cloning rule/template/precursor strings)
            // at push time is wasted work. `collect_path` builds steps only
            // for nodes that actually reach stock.
            let new_path = Some(Arc::new(PathNode {
                target: target_smi.to_owned(),
                expansions: Arc::clone(&expansions),
                entry_index,
                prev: node.path.clone(),
            }));

            // Phase 1B: opt-in candidate-level trace record. `trace_id`
            // stays `None` (no record, no lookup) whenever
            // `candidate_trace_cap` is `None` or has already been reached --
            // the common case, costing one `Option` check.
            let trace_id = config.candidate_trace_cap.and_then(|cap| {
                if crowd_out.candidate_trace.len() >= cap {
                    return None;
                }
                let mut precursor_signature: Vec<String> = entry
                    .precursor_smiles
                    .iter()
                    .map(|precursor| precursor.to_string())
                    .collect();
                precursor_signature.sort_unstable();
                let smirks = template_smirks
                    .get(entry.template_id.as_str())
                    .copied()
                    .unwrap_or("");
                let id = crowd_out.candidate_trace.len() as u64;
                crowd_out.candidate_trace.push(CandidateTraceRecord {
                    depth: node.depth + 1,
                    parent_smiles: target_smi.to_owned(),
                    template_id: entry.template_id.clone(),
                    rule_name: entry.rule_name.clone(),
                    provenance: classify_provenance(&entry.template_id, smirks),
                    precursor_signature,
                    f_score: node.g + entry.step_cost + new_h,
                    rank_before_prune: None,
                    survived_beam: true,
                    later_reached_stock: false,
                });
                Some(id)
            });

            if config
                .max_tree_size
                .is_some_and(|limit| nodes_generated >= limit)
            {
                tree_size_limit_reached = true;
                break 'frontier;
            }
            nodes_generated += 1;
            strategy.push(Node {
                frontier: new_frontier,
                path: new_path,
                depth: node.depth + 1,
                g: node.g + entry.step_cost,
                h: new_h,
                trace_id,
                family_key: Some(entry.template_id.clone()),
            });
        }

        // --- Phase 3.2: frontier bookkeeping (beam pruning today) ---
        let FrontierPrune {
            limit_hit,
            eviction: eviction_stats,
            trace_ranks,
            diversity: diversity_stats,
        } = strategy.after_expansion(config);
        if limit_hit {
            beam_limit_hit = true;
        }
        if let Some((evicted_n, evicted_min, evicted_max, boundary)) = eviction_stats {
            crowd_out.beam_prune_invocations += 1;
            crowd_out.candidates_evicted_total += evicted_n as u64;
            crowd_out.evicted_f_min = Some(
                crowd_out
                    .evicted_f_min
                    .map_or(evicted_min, |m| m.min(evicted_min)),
            );
            crowd_out.evicted_f_max = Some(
                crowd_out
                    .evicted_f_max
                    .map_or(evicted_max, |m| m.max(evicted_max)),
            );
            crowd_out.final_beam_boundary_f = Some(boundary);
            crowd_out.beam_diversity_stats += diversity_stats;
        }
        for (trace_id, rank, survived) in trace_ranks {
            if let Some(record) = crowd_out.candidate_trace.get_mut(trace_id as usize) {
                record.rank_before_prune = Some(rank);
                record.survived_beam = survived;
            }
        }
    }

    // Phase 1B post-processing: mark each traced candidate that ended up
    // part of a route this search actually returned. Cheap even for a full
    // trace (`candidate_trace_cap` records against `routes.len() <=
    // config.max_routes` steps) -- skipped entirely when nothing was traced.
    if !crowd_out.candidate_trace.is_empty() {
        // Keyed on owned, *sorted* precursor signatures -- `ReactionStep::precursors`
        // preserves the template's original ordering, while
        // `CandidateTraceRecord::precursor_signature` is sorted at creation, so
        // both sides must be normalized the same way to compare equal.
        let mut solved_steps: FxHashSet<(String, String, Vec<String>)> = FxHashSet::default();
        for route in &routes {
            for step in &route.steps {
                let mut sig = step.precursors.clone();
                sig.sort_unstable();
                solved_steps.insert((step.target.clone(), step.template_id.clone(), sig));
            }
        }
        for record in &mut crowd_out.candidate_trace {
            let key = (
                record.parent_smiles.clone(),
                record.template_id.clone(),
                record.precursor_signature.clone(),
            );
            record.later_reached_stock = solved_steps.contains(&key);
        }
    }

    populate_route_metadata(&mut routes, rules, max_rule_weight, config);
    apply_route_element_constraints(&mut routes, config);

    #[cfg(not(target_arch = "wasm32"))]
    if config.verbose {
        eprintln!(
            "[renkin] search complete\n  nodes popped   : {}\n  nodes expanded : {}\n  routes found   : {}\n  retro cache    : {}/{} hits ({:.0}%)\n  elapsed        : {:.2} s",
            nodes_popped,
            nodes_expanded,
            routes.len(),
            retro_cache_hits,
            retro_cache_hits + retro_cache_misses,
            if retro_cache_hits + retro_cache_misses > 0 {
                retro_cache_hits as f64 / (retro_cache_hits + retro_cache_misses) as f64 * 100.0
            } else {
                0.0
            },
            t0.elapsed().as_secs_f64()
        );
        if !matches!(
            config.ring_context,
            crate::ring_context::RingContextConfig::Disabled
        ) {
            eprintln!(
                "[renkin] ring_context_diagnostics: {}",
                serde_json::to_string(&ring_context_diagnostics).unwrap_or_default()
            );
        }
    }

    Ok(SearchRunResult {
        routes,
        stats: SearchStats {
            nodes_expanded,
            max_depth_reached,
            beam_limit_hit,
            matched_templates,
            stock_hits,
            stock_lookup_diagnostics,
            retro_cache_hits,
            retro_cache_misses,
            ring_context_diagnostics,
            crowd_out,
            route_integrity,
            reranker_failures,
            first_route_nodes_expanded,
            first_route_expansion_calls,
            first_route_elapsed_us,
            banned_precursor_candidates,
            branching_pruned_candidates,
            expansion_limit_reached,
            tree_size_limit_reached,
            nodes_generated,
            priority_candidates_promoted,
            route_constraints: route_constraint_diagnostics,
        },
        termination,
    })
}

/// Find retrosynthetic routes for `target_smiles`, unchanged since before
/// [`find_routes_with_control`] existed -- this signature, and every byte of
/// its output, is untouched by the addition of cooperative cancellation.
/// A thin wrapper over [`find_routes_with_control`] with
/// [`SearchControl::unlimited`]; there is no separate search implementation
/// behind this name.
pub fn find_routes(
    target_smiles: &str,
    env: &ChemEnv,
    rules: &[RetroRule],
    config: &SearchConfig,
) -> Result<(Vec<Route>, SearchStats)> {
    let result = find_routes_with_control(
        target_smiles,
        env,
        rules,
        config,
        &SearchControl::unlimited(),
    )?;
    Ok((result.routes, result.stats))
}
