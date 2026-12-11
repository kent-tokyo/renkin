use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::bridge;
use crate::chem_env::{
    ChemEnv, default_rules, elem_symbols_to_mask, load_rules_from_file, mol_from_smiles,
};
use crate::search::{SearchConfig, diagnose};

const MAX_FORWARD_INPUT_BYTES: usize = 64 * 1024;
const MAX_FORWARD_REACTANTS: usize = 32;
const MAX_FORWARD_RESULTS: usize = 1_000;
const MAX_ROUTE_JSON_BYTES: usize = 64 * 1024 * 1024;
const MAX_ROUTE_JSON_STEPS: usize = 10_000;

fn validate_forward_inputs(reactants: &[&str], max_results: usize) -> Result<(), String> {
    if reactants.len() > MAX_FORWARD_REACTANTS {
        return Err(format!(
            "resource_exhausted: forward prediction accepts at most {MAX_FORWARD_REACTANTS} reactants"
        ));
    }
    let total_bytes: usize = reactants.iter().map(|s| s.len()).sum();
    if total_bytes > MAX_FORWARD_INPUT_BYTES {
        return Err(format!(
            "resource_exhausted: forward reactants exceed {MAX_FORWARD_INPUT_BYTES} bytes"
        ));
    }
    if max_results > MAX_FORWARD_RESULTS {
        return Err(format!(
            "resource_exhausted: max_results exceeds {MAX_FORWARD_RESULTS}"
        ));
    }
    Ok(())
}

/// Return the Python binding's stable capabilities and enforced resource
/// limits as JSON.
///
/// This payload describes this extension module only. In particular, Python
/// can read caller-selected local paths while the in-memory audit function
/// never reads files itself; it has no network path and no general cooperative
/// cancellation API. Coverage mode's optional timeout applies only to Stage 2.
#[pyfunction]
#[pyo3(name = "capabilities")]
pub fn capabilities_py() -> PyResult<String> {
    serde_json::to_string(&serde_json::json!({
        "schema_version": 1,
        "surface": "python",
        "version": env!("CARGO_PKG_VERSION"),
        "network": "never",
        "filesystem": {
            "reads_caller_paths": true,
            "writes": false,
        },
        "search": {
            "stability": "stable",
            "max_target_smiles_bytes": crate::search::MAX_TARGET_SMILES_BYTES,
            "max_depth": crate::search::MAX_SEARCH_DEPTH,
            "max_routes": crate::search::MAX_ROUTES,
            "max_beam_width": crate::search::MAX_BEAM_WIDTH,
            "max_candidate_trace": crate::search::MAX_CANDIDATE_TRACE,
            "search_modes": ["standard", "coverage"],
            "cooperative_cancel": false,
            "coverage_stage2_timeout": true,
        },
        "audit": {
            "stability": "stable",
            "max_route_text_bytes": crate::bridge::audit_route::MAX_AUDIT_ROUTE_TEXT_BYTES,
            "max_stock_text_bytes": crate::bridge::audit_route::MAX_AUDIT_STOCK_TEXT_BYTES,
            "max_stock_line_bytes": crate::bridge::audit_route::MAX_AUDIT_STOCK_LINE_BYTES,
            "max_json_depth": crate::bridge::audit_route::MAX_AUDIT_JSON_DEPTH,
            "max_json_tokens": crate::bridge::audit_route::MAX_AUDIT_JSON_TOKENS,
            "accepted_formats": ["auto", "renkin", "aizynthfinder", "syntheseus", "synplanner"],
            "policies": ["informational", "standard", "strict"],
            "cooperative_cancel": false,
        },
        "forward": {
            "stability": "stable",
            "max_reactant_text_bytes": MAX_FORWARD_INPUT_BYTES,
            "max_reactants": MAX_FORWARD_REACTANTS,
            "max_results": MAX_FORWARD_RESULTS,
            "max_route_json_bytes": MAX_ROUTE_JSON_BYTES,
            "max_route_steps": MAX_ROUTE_JSON_STEPS,
            "cooperative_cancel": false,
        },
    }))
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Split a comma-separated keyword argument into trimmed, non-empty items.
/// Issue #72, Python side of the CLI's default ring-context guard: the same
/// resolution `renkin --templates` applies, so a script and a shell command
/// on the same template file search the same way.
///
/// - No `ring_context_policy`: `conservative` when `templates_path` is the
///   shipped corpus the built-in sidecar was generated from; otherwise
///   unguarded, with a `UserWarning` when extracted templates are loaded.
/// - `ring_context_policy="disabled"`: the explicit opt-out, no warning.
/// - Any other policy: guarded, from `ring_context_sidecar_path` or, when
///   that is absent, the built-in sidecar; a template file the built-in
///   sidecar does not cover then needs an explicit sidecar (fail closed).
/// - Coverage mode is excluded from the default, as in the CLI: it rejects
///   an active policy, so turning one on implicitly would break the run.
fn resolve_ring_context(
    policy: Option<&str>,
    sidecar_path: Option<&str>,
    templates_path: Option<&str>,
    coverage_mode: bool,
    verbose: bool,
    rules: &[crate::chem_env::RetroRule],
) -> PyResult<crate::ring_context::RingContextConfig> {
    use crate::ring_context::{ExtractedTemplateSafetyPolicy, RingContextConfig, RingContextGuard};

    // Accept the CLI spelling (`audit-only`) and the Python one (`audit_only`).
    let normalized = policy.map(|p| p.trim().replace('_', "-"));
    let explicit: Option<Option<ExtractedTemplateSafetyPolicy>> = match normalized.as_deref() {
        None => None,
        Some("disabled") => Some(None),
        Some("audit-only") => Some(Some(ExtractedTemplateSafetyPolicy::AUDIT_ONLY)),
        Some("conservative") => Some(Some(ExtractedTemplateSafetyPolicy::CONSERVATIVE)),
        Some("ring-only") => Some(Some(ExtractedTemplateSafetyPolicy::RING_ONLY)),
        Some("element-only") => Some(Some(ExtractedTemplateSafetyPolicy::ELEMENT_ONLY)),
        Some(_) => {
            return Err(PyValueError::new_err(format!(
                "invalid ring_context_policy {:?} (expected \"disabled\", \"audit_only\", \
                 \"conservative\", \"ring_only\", or \"element_only\")",
                policy.unwrap_or_default()
            )));
        }
    };
    if sidecar_path.is_some() && !matches!(explicit, Some(Some(_))) {
        return Err(PyValueError::new_err(
            "ring_context_sidecar_path requires an active ring_context_policy \
             (e.g. \"conservative\")",
        ));
    }
    let read_templates = |path: &str| {
        crate::io_limits::read_bounded_text_file(path, "templates_path")
            .map_err(|e| PyValueError::new_err(e.to_string()))
    };
    let builtin = |content: &str| {
        RingContextGuard::load_builtin(content).map_err(|e| {
            PyValueError::new_err(format!(
                "failed to load the built-in ring-context sidecar: {e}"
            ))
        })
    };

    let resolved = match explicit {
        Some(None) => return Ok(RingContextConfig::Disabled),
        Some(Some(policy)) => {
            let Some(path) = templates_path else {
                return Err(PyValueError::new_err(
                    "ring_context_policy requires templates_path (the sidecar is validated \
                     against the template file's exact content)",
                ));
            };
            let content = read_templates(path)?;
            let guard = match sidecar_path {
                Some(sidecar) => RingContextGuard::load(sidecar, &content).map_err(|e| {
                    PyValueError::new_err(format!("failed to load ring-context sidecar: {e}"))
                })?,
                None => builtin(&content)?.ok_or_else(|| {
                    PyValueError::new_err(
                        "ring_context_policy requires ring_context_sidecar_path for a template \
                         file the built-in sidecar was not generated from",
                    )
                })?,
            };
            RingContextConfig::Guarded {
                guard: std::sync::Arc::new(guard),
                policy,
            }
        }
        None => match templates_path {
            Some(path) if !coverage_mode => match builtin(&read_templates(path)?)? {
                Some(guard) => {
                    if verbose {
                        eprintln!(
                            "  ring-context guard: conservative (default), from the built-in \
                             sidecar for this template corpus -- pass \
                             ring_context_policy=\"disabled\" to turn it off"
                        );
                    }
                    RingContextConfig::Guarded {
                        guard: std::sync::Arc::new(guard),
                        policy: ExtractedTemplateSafetyPolicy::CONSERVATIVE,
                    }
                }
                None => RingContextConfig::Disabled,
            },
            _ => RingContextConfig::Disabled,
        },
    };

    if explicit.is_none() && matches!(resolved, RingContextConfig::Disabled) {
        let extracted = rules
            .iter()
            .filter(|rule| crate::search::is_extracted_template(&rule.name))
            .count();
        if extracted > 0 {
            let message = format!(
                "{extracted} extracted templates will be applied with the ring-context guard \
                 disabled (Issue #72): ring-breaking disconnections are not detected. No \
                 built-in sidecar covers this template file; generate one with \
                 scripts/generate_ring_context_metadata.py and pass \
                 ring_context_policy=\"conservative\", ring_context_sidecar_path=<path>, or pass \
                 ring_context_policy=\"disabled\" to silence this warning."
            );
            Python::attach(|py| {
                let message = std::ffi::CString::new(message)
                    .map_err(|e| PyValueError::new_err(e.to_string()))?;
                PyErr::warn(
                    py,
                    &py.get_type::<pyo3::exceptions::PyUserWarning>(),
                    &message,
                    1,
                )
            })?;
        }
    }
    Ok(resolved)
}

fn comma_separated(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

/// Find retrosynthetic routes for a target molecule.
///
/// Args:
///     target (str): Target molecule as SMILES string.
///     depth (int): Maximum retrosynthesis depth. Default: 5.
///     max_routes (int): Maximum number of routes to return. Default: 5.
///     beam_width (int): Beam search width; 0 = unlimited A*. Default: 0.
///     building_blocks (list[str] | None): Custom list of commercial starting
///         materials as SMILES. If None, uses the built-in default set.
///     avoid_elements (str): Comma-separated element symbols to ban from building
///         blocks (e.g. ``"Br,I"``). Routes whose leaf BBs contain any forbidden
///         element are dropped. Default: ``""`` (no constraint).
///     require_elements (str): Comma-separated element symbols that must each appear
///         in at least one leaf BB (e.g. ``"B"`` for Suzuki-type routes).
///         Default: ``""`` (no constraint).
///     avoid_building_blocks (str): Comma-separated canonical SMILES of leaf BBs
///         to exclude from returned routes. Default: ``""`` (no constraint).
///     require_building_blocks (str): Comma-separated canonical SMILES of leaf BBs;
///         each returned route must contain at least one. Default: ``""`` (no constraint).
///     max_route_cost (float | None): Keep routes whose computed route cost is at
///         or below this inclusive limit. Default: ``None``.
///     min_confidence (float | None): Keep routes at or above this template-confidence
///         threshold. Default: ``None``.
///     min_success_probability (float | None): Keep routes at or above this
///         frequency-derived route score threshold. Default: ``None``.
///     require_reaction_families (str): Comma-separated reaction families; each
///         route must contain at least one. Default: ``""``.
///     avoid_reaction_families (str): Comma-separated reaction families; routes
///         containing any are excluded. Default: ``""``.
///     prefer_reaction_families (str): Comma-separated reaction families to rank
///         first without excluding other routes. Default: ``""``.
///     max_steps (int | None): Keep routes with at most this many reaction steps;
///         distinct from the search-depth limit. Default: ``None``.
///     candidate_trace_limit (int | None): Collect up to this many candidate
///         trace records for crowd-out diagnostics. Setting it also enables the
///         ``search_diagnostics`` output block. Default: ``None``.
///     verbose (bool): Print search statistics (nodes expanded, elapsed time) to
///         stderr after the search completes. Default: ``False``.
///     templates_path (str | None): Path to an extracted SMIRKS templates .smi
///         file (tab-separated). None = hand-crafted rules only. The shipped
///         corpus gets the ring-context guard (``"conservative"``) by default;
///         a file of your own runs unguarded with a ``UserWarning``.
///         Default: ``None``.
///     ring_context_policy (str | None): ``"disabled"``, ``"audit_only"``,
///         ``"conservative"``, ``"ring_only"`` or ``"element_only"`` (CLI
///         spellings such as ``"audit-only"`` also accepted). ``None`` applies
///         the default above; ``"disabled"`` is the silent opt-out. Default:
///         ``None``.
///     ring_context_sidecar_path (str | None): Ring-context metadata JSON for
///         a template file the built-in sidecar does not cover; requires an
///         active ``ring_context_policy``. Default: ``None``.
///     rule_set_path (str | None): Path to a rule-set manifest JSON
///         (``scripts/build_rule_set_manifest.py``), supplying a template
///         corpus and the ring-context sidecar generated for it as one
///         hash-verified unit. Every hash in the manifest is re-checked
///         against the files on disk and a mismatch raises, so a rule set
///         built from your own reactions runs with the ring-context guard
///         on by default, as the shipped corpus does. Mutually exclusive
///         with ``templates_path``/``ring_context_sidecar_path``. Validate
///         one up front with ``renkin.validate_rule_set``. Default:
///         ``None``.
///     template_metadata_path (str | None): Path to a JSON metadata sidecar
///         (curated conditions/yields/warnings/references keyed by
///         `template_id`, see ``renkin template ids``). Matching steps get an
///         ``evidence`` field; unmatched templates get none -- nothing is
///         fabricated. Default: ``None``.
///     reranker_model_path (str | None): Path to a frozen LightGBM
///         ``model.txt`` for candidate reranking (Issue #101 Task 35);
///         ordering-only, requires ``reranker_freq_table_path`` too. Default:
///         ``None``.
///     reranker_freq_table_path (str | None): Path to the TRAIN-frozen
///         template ``frequency_table.json`` for the reranker. Default:
///         ``None``.
///     top_templates (int | None): If given, keep only the top-N
///         ``templates_path`` templates by frequency weight. Applies only
///         to Stage 1 (``templates_path``) -- coverage mode's Stage 2
///         (``coverage_templates_path``) always uses its full template set
///         unfiltered, matching the ``renkin`` CLI's ``--top-templates``
///         exactly. Default: ``None`` (no filtering).
///     search_mode (str): ``"standard"`` (default, unchanged behavior) or
///         ``"coverage"``. In coverage mode, Stage 1 (``templates_path``)
///         runs first; only if it finds nothing does Stage 2 run against
///         ``coverage_templates_path`` (Phase 41.18B,
///         ``docs/design/coverage-mode-v0.md``). A Stage-1 valid route is
///         never overwritten.
///     coverage_templates_path (str | None): Stage 2's template set;
///         required when ``search_mode="coverage"``, validated (existence,
///         readability, non-empty) before Stage 1 even runs. Default:
///         ``None``.
///     coverage_timeout_seconds (int | None): Optional positive-integer
///         wall-clock budget for Stage 2 only (cooperative cancellation,
///         not a hard real-time bound -- see ``SearchTermination::
///         DeadlineExceeded``'s doc in ``src/search.rs``). ``0`` raises.
///         Default: ``None`` (unlimited).
///     time_limit_seconds (int | None): Standard-mode wall-clock budget
///         (AiZynthFinder ``time_limit`` parity; cooperative, routes found
///         before the deadline are kept). Adds ``time_limit_secs`` and
///         ``termination`` (``"completed"``/``"deadline_exceeded"``) to the
///         output. ``0`` raises. Default: ``None`` (unlimited).
///     exclude_target_from_stock (bool): Never treat the target itself as
///         stock (AiZynthFinder parity), so an in-stock target still gets
///         synthesis routes and no depth-0 route. Default: ``False``.
///     max_expansions (int | None): Deterministic expansion budget
///         (Syntheseus ``limit_iterations`` / AiZynthFinder ``iteration_limit``
///         parity; standard mode only). Adds ``max_expansions`` and
///         ``termination`` (``"expansion_limit_reached"`` when hit).
///     first_route_stats (bool): Add a ``first_route`` receipt: expansions,
///         expansion calls, and wall time to the first accepted route.
///     banned_molecules (list[str] | None): Molecules that may never appear
///         as a precursor (ASKCOS banned chemicals; exact stock identity).
///         Adds ``banned_molecules`` with ``count``/``candidates_removed``.
///     search_stats (bool): Add ``search_stats`` (SynPlanner ``Tree.report``
///         parity): nodes generated/expanded, cache and stock-lookup counts,
///         first-route receipt, and wall time, also when routes are found.
///     max_tree_size (int | None): Stop once this many search nodes exist
///         (SynPlanner ``max_tree_size``; standard mode only). Adds
///         ``max_tree_size`` and ``termination``.
///     priority_templates (list[str] | None): Template IDs or rule names
///         tried ahead of their siblings in every expansion (SynPlanner
///         ``use_priority``). Adds ``priority_templates``.
///     small_molecule_terminal (int | None): Treat molecules with at most N
///         heavy atoms as route terminals even when not in stock (SynPlanner
///         ``min_mol_size``; opt-in). Adds ``small_molecule_terminal`` with
///         the non-stock leaves of each returned route.
///     max_branching (int | None): Keep at most N distinct precursor sets per
///         expanded molecule, cheapest first (ASKCOS ``max_branching`` /
///         AiZynthFinder ``cutoff_number``). Adds ``max_branching``.
///     route_diversity (bool): Add ``route_set_diversity``: the packing
///         number of pairwise-distinct routes under reaction-Jaccard distance
///         (Syntheseus parity). Default ``False``.
///     diversity_radius (float): Distinctness radius in [0,1); the default
///         0.999 counts reaction-disjoint routes.
///     cluster (bool): Add ``route_clusters`` (structural tree-edit
///         distance matrix + average-linkage labels; AiZynthFinder route
///         clustering parity, see ``src/route_distance.rs``). Default ``False``.
///     n_clusters (int | None): Fix the cluster count (implies ``cluster``);
///         ``None`` selects it by silhouette.
///     max_clusters (int): Upper bound for silhouette selection (>= 2).
///     coverage_beam_width (int | None): Optional Stage-2-only beam width;
///         ``0`` means unlimited. Stage 1 keeps ``beam_width`` unchanged.
///         Default: ``None`` (same beam width as Stage 1).
///     search_diagnostics (bool): When ``True``, adds a
///         ``search_diagnostics`` block (beam eviction, cross-template
///         dedup, branching factor -- Issue #101) to the JSON output,
///         identical field names/shape to the ``renkin`` CLI's own
///         ``--search-diagnostics`` flag. Always accumulated internally
///         regardless of this flag (negligible bookkeeping cost); this
///         only controls whether it's serialized. Present on both the
///         route-found and empty-route branches when requested. Default:
///         ``False`` (omitted from the output, not present as ``null``).
///     spectator_bond_policy (str): ``"off"`` (default), ``"diagnostics_only"``,
///         or ``"gated"`` -- detects a real target bond a retro-rule's own
///         SMIRKS never declares broken but chematic silently drops from
///         precursors (``docs/design/spectator-bond-fail-closed-gating-v0.md``).
///         ``"diagnostics_only"`` records findings in the
///         ``search_diagnostics`` block's ``spectator_bond_loss_findings``
///         (requires ``search_diagnostics=True`` to see them) without
///         excluding any candidate. ``"gated"`` additionally excludes the
///         specific candidate a confident finding applies to, recording
///         each exclusion in ``spectator_bond_gated_out`` -- v1 scope only:
///         rules with no ``#`` in their SMIRKS; others stay
///         diagnostics-only regardless of this setting. Unrecognized
///         values raise ``ValueError``.
///     element_accounting_policy (str): ``"off"`` (default), ``"diagnostics_only"``,
///         or ``"gated"`` -- detects a candidate whose target needs more of
///         some heavy element than its precursors collectively supply
///         (``docs/design/candidate-time-element-accounting-gate-v0.md``),
///         an independent axis from ``spectator_bond_policy`` above.
///         ``"diagnostics_only"`` records the verdict in the
///         ``search_diagnostics`` block (requires ``search_diagnostics=True``
///         to see it) without excluding any candidate. ``"gated"``
///         additionally excludes the specific candidate, recording each
///         exclusion in ``element_accounting_gated_out``. Unrecognized
///         values raise ``ValueError``.
///     beam_diversity_policy (str): ``"off"`` (default), ``"diagnostics_only"``,
///         or ``"active"`` -- reserves ``beam_diversity_slots`` beam slots
///         for template-family diversity instead of pure score, so a
///         lower-scoring candidate from an underrepresented rule isn't
///         fully crowded out by many higher-scoring same-rule siblings
///         (``docs/design/diversity-reserved-beam-v0.md``).
///         ``"diagnostics_only"`` records what ``"active"`` would
///         additionally keep in the ``search_diagnostics`` block's
///         ``beam_diversity_stats`` (requires ``search_diagnostics=True``
///         to see them) without changing selection. ``"active"`` actually
///         reserves the slots. Unrecognized values raise ``ValueError``.
///     beam_diversity_slots (int): Beam slots reserved under
///         ``"diagnostics_only"``/``"active"`` above; ignored under
///         ``"off"``. Default: ``0`` (no reservation even if the policy is
///         opted into).
///
///     Passing only one of the two reranker paths, or the model failing to
///     load, falls back to legacy ordering with a message printed to
///     stderr -- never a hard error, matching the ``renkin`` CLI's
///     ``--reranker-model``/``--reranker-freq-table`` flags exactly. When a
///     reranker is configured (either path given), the JSON output gains a
///     ``reranker_failures`` integer field -- ``0`` for a fully healthy
///     run, nonzero if inference degraded mid-search; the field is absent
///     entirely (not ``null``) when no reranker was configured. In coverage
///     mode this is the sum across every stage that actually ran.
///
///     Coverage mode does not support ``--bond-index``/an ONNX
///     ``--scorer``/an active ring-context policy in v0 -- none of these
///     are exposed as Python parameters today, so this restriction has no
///     practical effect from Python yet, but the same shared validation
///     the ``renkin`` CLI uses (``renkin::coverage_mode::
///     validate_coverage_mode_config``) still runs.
///
/// Returns:
///     str: JSON string with retrosynthesis routes -- identical top-level
///     field set to the ``renkin`` CLI's own ``--format json`` output (the
///     two share the same underlying search code and JSON-assembly shape).
///     When ``routes_found > 0``: also has ``joint_success_probability``
///     (``1 - Π(1 - route.success_probability)`` across every returned
///     route -- a frequency-derived score, not a calibrated experimental
///     probability). When ``routes_found == 0``: ``diagnostics`` has
///     ``nodes_expanded``, ``max_depth_reached``, ``beam_limit_hit``,
///     ``matched_templates``, ``stock_hits``, ``likely_causes``,
///     ``suggestions``. In coverage mode, gains ``search_mode``,
///     ``selected_stage``, ``stage2_invoked``, ``stage1_timeout``,
///     ``stage2_timeout``, ``stage1_elapsed_ms``, ``stage2_elapsed_ms``,
///     ``total_elapsed_ms`` -- identical field names and shapes to the
///     ``renkin`` CLI's own coverage-mode JSON output. Absent (not
///     ``null``) in standard mode, byte-for-byte the same output as before
///     these fields existed.
///
/// Example::
///
///     import renkin, json
///     routes = json.loads(renkin.find_routes("CC(=O)Oc1ccccc1C(=O)O", depth=3))
///     print(routes["routes_found"])
#[pyfunction]
#[pyo3(name = "find_routes", signature = (target, depth=5, max_routes=5, beam_width=0, building_blocks=None, avoid_elements="", require_elements="", verbose=false, bb_prices_path=None, templates_path=None, template_metadata_path=None, reranker_model_path=None, reranker_freq_table_path=None, top_templates=None, search_mode="standard", coverage_templates_path=None, coverage_timeout_seconds=None, coverage_beam_width=None, search_diagnostics=false, spectator_bond_policy="off", element_accounting_policy="off", beam_diversity_policy="off", beam_diversity_slots=0, avoid_building_blocks="", require_building_blocks="", max_route_cost=None, min_confidence=None, min_success_probability=None, require_reaction_families="", avoid_reaction_families="", prefer_reaction_families="", max_steps=None, candidate_trace_limit=None, time_limit_seconds=None, exclude_target_from_stock=false, cluster=false, n_clusters=None, max_clusters=5, max_expansions=None, first_route_stats=false, banned_molecules=None, route_diversity=false, diversity_radius=0.999, max_branching=None, small_molecule_terminal=None, max_tree_size=None, priority_templates=None, search_stats=false, retro_generator=None, retro_generator_slots=0, retro_generator_id="python-callable", retro_generator_version="unversioned", retro_generator_sha256=None, ring_context_policy=None, ring_context_sidecar_path=None, rule_set_path=None))]
#[allow(clippy::too_many_arguments)]
pub fn find_routes_py(
    target: &str,
    depth: u32,
    max_routes: usize,
    beam_width: usize,
    building_blocks: Option<Vec<String>>,
    avoid_elements: &str,
    require_elements: &str,
    verbose: bool,
    bb_prices_path: Option<&str>,
    templates_path: Option<&str>,
    template_metadata_path: Option<&str>,
    reranker_model_path: Option<&str>,
    reranker_freq_table_path: Option<&str>,
    top_templates: Option<usize>,
    search_mode: &str,
    coverage_templates_path: Option<&str>,
    coverage_timeout_seconds: Option<u64>,
    coverage_beam_width: Option<usize>,
    search_diagnostics: bool,
    spectator_bond_policy: &str,
    element_accounting_policy: &str,
    beam_diversity_policy: &str,
    beam_diversity_slots: usize,
    avoid_building_blocks: &str,
    require_building_blocks: &str,
    max_route_cost: Option<f64>,
    min_confidence: Option<f64>,
    min_success_probability: Option<f64>,
    require_reaction_families: &str,
    avoid_reaction_families: &str,
    prefer_reaction_families: &str,
    max_steps: Option<usize>,
    candidate_trace_limit: Option<usize>,
    time_limit_seconds: Option<u64>,
    exclude_target_from_stock: bool,
    cluster: bool,
    n_clusters: Option<usize>,
    max_clusters: usize,
    max_expansions: Option<u64>,
    first_route_stats: bool,
    banned_molecules: Option<Vec<String>>,
    route_diversity: bool,
    diversity_radius: f64,
    max_branching: Option<usize>,
    small_molecule_terminal: Option<usize>,
    max_tree_size: Option<u64>,
    priority_templates: Option<Vec<String>>,
    search_stats: bool,
    retro_generator: Option<Py<PyAny>>,
    retro_generator_slots: usize,
    retro_generator_id: &str,
    retro_generator_version: &str,
    retro_generator_sha256: Option<String>,
    ring_context_policy: Option<&str>,
    ring_context_sidecar_path: Option<&str>,
    rule_set_path: Option<&str>,
) -> PyResult<String> {
    let search_started = std::time::Instant::now();
    if max_tree_size == Some(0) {
        return Err(PyValueError::new_err(
            "max_tree_size must be a positive integer (got 0)",
        ));
    }
    if max_tree_size.is_some() && search_mode != "standard" {
        return Err(PyValueError::new_err(
            "max_tree_size requires search_mode=\"standard\"",
        ));
    }
    let priority_set: Option<std::collections::HashSet<String>> =
        priority_templates.as_ref().map(|names| {
            names
                .iter()
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .collect()
        });
    if max_branching == Some(0) {
        return Err(PyValueError::new_err(
            "max_branching must be a positive integer (got 0)",
        ));
    }
    if !(0.0..1.0).contains(&diversity_radius) {
        return Err(PyValueError::new_err(format!(
            "diversity_radius must be in [0,1) (got {diversity_radius})"
        )));
    }
    if max_expansions == Some(0) {
        return Err(PyValueError::new_err(
            "max_expansions must be a positive integer (got 0)",
        ));
    }
    if max_expansions.is_some() && search_mode != "standard" {
        return Err(PyValueError::new_err(
            "max_expansions requires search_mode=\"standard\"",
        ));
    }
    let banned_set = match banned_molecules {
        Some(ref list) => {
            let set = crate::search::banned_molecule_set(list.iter().map(String::as_str))
                .map_err(|e| PyValueError::new_err(format!("{e:#}")))?;
            let target_key = crate::search::banned_molecule_set([target])
                .map_err(|e| PyValueError::new_err(format!("{e:#}")))?;
            if target_key.iter().any(|key| set.contains(key)) {
                return Err(PyValueError::new_err(
                    "the target itself is in banned_molecules",
                ));
            }
            Some(set)
        }
        None => None,
    };
    if n_clusters == Some(0) {
        return Err(PyValueError::new_err(
            "n_clusters must be a positive integer (got 0)",
        ));
    }
    if max_clusters < 2 {
        return Err(PyValueError::new_err(format!(
            "max_clusters must be an integer >= 2 (got {max_clusters})"
        )));
    }
    let cluster = cluster || n_clusters.is_some();
    crate::constraints::validate_route_thresholds(
        max_route_cost,
        min_confidence,
        min_success_probability,
    )
    .map_err(|error| PyValueError::new_err(error.to_string()))?;
    crate::chem_env::validate_element_symbols("avoid_elements", avoid_elements)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    crate::chem_env::validate_element_symbols("require_elements", require_elements)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    if search_mode != "standard" && search_mode != "coverage" {
        return Err(PyValueError::new_err(format!(
            "invalid search_mode {search_mode:?} (expected \"standard\" or \"coverage\")"
        )));
    }
    let spectator_bond_policy = match spectator_bond_policy {
        "off" => crate::spectator_bond::SpectatorBondPolicy::Off,
        "diagnostics_only" => crate::spectator_bond::SpectatorBondPolicy::DiagnosticsOnly,
        "gated" => crate::spectator_bond::SpectatorBondPolicy::Gated,
        other => {
            return Err(PyValueError::new_err(format!(
                "invalid spectator_bond_policy {other:?} (expected \"off\", \"diagnostics_only\", \
                 or \"gated\")"
            )));
        }
    };
    let element_accounting_policy = match element_accounting_policy {
        "off" => crate::search::ElementAccountingGatePolicy::Off,
        "diagnostics_only" => crate::search::ElementAccountingGatePolicy::DiagnosticsOnly,
        "gated" => crate::search::ElementAccountingGatePolicy::Gated,
        other => {
            return Err(PyValueError::new_err(format!(
                "invalid element_accounting_policy {other:?} (expected \"off\", \
                 \"diagnostics_only\", or \"gated\")"
            )));
        }
    };
    let beam_diversity_policy = match beam_diversity_policy {
        "off" => crate::search::BeamDiversityPolicy::Off,
        "diagnostics_only" => crate::search::BeamDiversityPolicy::DiagnosticsOnly,
        "active" => crate::search::BeamDiversityPolicy::Active,
        other => {
            return Err(PyValueError::new_err(format!(
                "invalid beam_diversity_policy {other:?} (expected \"off\", \"diagnostics_only\", \
                 or \"active\")"
            )));
        }
    };
    let search_diagnostics = search_diagnostics || candidate_trace_limit.is_some();
    if search_mode == "standard" {
        if coverage_templates_path.is_some() {
            return Err(PyValueError::new_err(
                "coverage_templates_path requires search_mode=\"coverage\"",
            ));
        }
        if coverage_timeout_seconds.is_some() {
            return Err(PyValueError::new_err(
                "coverage_timeout_seconds requires search_mode=\"coverage\"",
            ));
        }
        if coverage_beam_width.is_some() {
            return Err(PyValueError::new_err(
                "coverage_beam_width requires search_mode=\"coverage\"",
            ));
        }
    }
    if time_limit_seconds.is_some() && search_mode != "standard" {
        return Err(PyValueError::new_err(
            "time_limit_seconds requires search_mode=\"standard\"; use \
             coverage_timeout_seconds in coverage mode",
        ));
    }
    if time_limit_seconds == Some(0) {
        return Err(PyValueError::new_err(
            "time_limit_seconds must be a positive integer (got 0)",
        ));
    }
    if search_mode == "coverage" && coverage_timeout_seconds == Some(0) {
        return Err(PyValueError::new_err(
            "coverage_timeout_seconds must be a positive integer (got 0)",
        ));
    }

    let env = match building_blocks {
        Some(ref bbs) => {
            let refs: Vec<&str> = bbs.iter().map(|s| s.as_str()).collect();
            ChemEnv::in_memory(&refs)
        }
        None => ChemEnv::load("data/building_blocks.smi")
            .unwrap_or_else(|_| ChemEnv::in_memory(crate::DEFAULT_BUILDING_BLOCKS)),
    };
    let env = match small_molecule_terminal {
        Some(max_heavy_atoms) => env.with_small_molecule_terminal(max_heavy_atoms),
        None => env,
    };

    // Issue #296 item 5: `rule_set_path` is one hash-verified unit -- a
    // template corpus plus the ring-context sidecar generated for it. It
    // resolves to exactly the arguments a caller could pass by hand, so
    // nothing downstream of here behaves differently; what it buys is that
    // a rule set extracted from the caller's own data arrives with its
    // sidecar, and so runs guarded by default like the shipped corpus does.
    let rule_set = match rule_set_path {
        None => None,
        Some(path) => {
            if templates_path.is_some() || ring_context_sidecar_path.is_some() {
                return Err(PyValueError::new_err(
                    "rule_set_path already supplies templates_path and \
                     ring_context_sidecar_path; pass rule_set_path or those two, not both",
                ));
            }
            Some(
                crate::rule_set::load_rule_set_for_planning(path)
                    .map_err(|e| PyValueError::new_err(format!("{e:#}")))?,
            )
        }
    };
    let rule_set_templates = rule_set
        .as_ref()
        .map(|r| r.templates_path.to_string_lossy().into_owned());
    let rule_set_sidecar = rule_set.as_ref().and_then(|r| {
        r.ring_context_sidecar_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    });
    let templates_path = templates_path.or(rule_set_templates.as_deref());
    // `ring_context_policy="disabled"` is the explicit opt-out and must
    // keep working for a rule set too (reproduction runs of the unguarded
    // arm depend on it). A sidecar with no active policy is an error, so
    // the rule set's own sidecar is withheld in that case rather than
    // turning the opt-out into a rejected call. Coverage mode is excluded
    // for the same reason the built-in sidecar's default excludes it: an
    // active policy is rejected there outright.
    let ring_context_disabled = ring_context_policy
        .map(|p| p.trim().replace('_', "-"))
        .as_deref()
        == Some("disabled");
    let rule_set_sidecar_usable = !ring_context_disabled && search_mode != "coverage";
    let ring_context_sidecar_path = ring_context_sidecar_path.or(if rule_set_sidecar_usable {
        rule_set_sidecar.as_deref()
    } else {
        None
    });
    let ring_context_policy = match (ring_context_policy, &rule_set_sidecar) {
        (None, Some(_)) if rule_set_sidecar_usable => Some("conservative"),
        (explicit, _) => explicit,
    };

    let mut rules = default_rules();
    if let Some(path) = templates_path {
        crate::chem_env::validate_template_file(path)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let mut extra = load_rules_from_file(path);
        if let Some(k) = top_templates {
            extra = crate::chem_env::top_templates_by_weight(extra, k);
        }
        rules.extend(extra);
    }

    let ring_context = resolve_ring_context(
        ring_context_policy,
        ring_context_sidecar_path,
        templates_path,
        search_mode == "coverage",
        verbose,
        &rules,
    )?;

    // Malformed metadata must fail before any search runs.
    let template_metadata = template_metadata_path
        .map(crate::evidence::load_template_metadata)
        .transpose()
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    if let Some(ref tm) = template_metadata {
        let known_ids: std::collections::HashSet<&str> =
            rules.iter().map(|r| r.template_id.as_str()).collect();
        crate::evidence::warn_unknown_templates(tm, &known_ids);
    }

    let bb_price_map = bb_prices_path
        .map(|path| {
            crate::io_limits::read_bounded_text_file(path, "building-block prices")
                .map(|content| {
                    content
                        .lines()
                        .filter(|l| !l.is_empty() && !l.starts_with('#'))
                        .filter_map(|l| {
                            let (smiles, price) = l.split_once(',')?;
                            let price: f64 = price.trim().parse().ok()?;
                            Some((smiles.trim().to_string(), price))
                        })
                        .collect::<std::collections::HashMap<String, f64>>()
                })
                .map_err(|e| PyValueError::new_err(e.to_string()))
        })
        .transpose()?;

    // Issue #101 Task 35: ordering-only candidate reranker, mirroring the
    // `renkin` CLI's --reranker-model/--reranker-freq-table exactly -- a
    // missing/mismatched pair or a load failure degrades to this crate's
    // pre-existing ordering rather than raising, never a hard error.
    let reranker: Option<std::sync::Arc<dyn crate::candidate::CandidateReranker>> =
        match (reranker_model_path, reranker_freq_table_path) {
            (Some(model_path), Some(freq_path)) => {
                match crate::reranker::RuntimeReranker::from_paths(model_path, freq_path) {
                    Ok(r) => Some(std::sync::Arc::new(r)),
                    Err(e) => {
                        eprintln!(
                            "warning: failed to load reranker_model_path/reranker_freq_table_path \
                             ({e:#}); falling back to legacy ordering for this run"
                        );
                        None
                    }
                }
            }
            (None, None) => None,
            _ => {
                eprintln!(
                    "warning: reranker_model_path and reranker_freq_table_path must both be \
                     given; falling back to legacy ordering for this run"
                );
                None
            }
        };
    // Issue #296 item 5: a single-step model supplied from Python. The
    // search path is the same staged retry the CLI uses for a file-backed
    // generator (native rules first; the model is consulted only when they
    // find nothing), so a model can be swapped without the rest of the run
    // changing.
    if retro_generator.is_none() && retro_generator_slots != 0 {
        return Err(PyValueError::new_err(
            "retro_generator_slots requires retro_generator",
        ));
    }
    if retro_generator.is_some() && search_mode != "standard" {
        return Err(PyValueError::new_err(
            "retro_generator requires search_mode=\"standard\"",
        ));
    }
    if retro_generator_id.trim().is_empty() || retro_generator_version.trim().is_empty() {
        return Err(PyValueError::new_err(
            "retro_generator_id and retro_generator_version must not be blank: a proposal's \
             provenance has to say which model produced it",
        ));
    }
    let retro_generator: Option<std::sync::Arc<dyn crate::retro_generator::RetroGenerator>> =
        retro_generator.map(|callable| {
            let identity = crate::python_retro::PyGeneratorIdentity {
                generator_id: retro_generator_id.to_owned(),
                generator_version: retro_generator_version.to_owned(),
                artifact_sha256: retro_generator_sha256
                    .unwrap_or_else(|| "unpinned:python-callable".to_owned()),
            };
            std::sync::Arc::new(crate::python_retro::PyRetroGenerator::new(
                callable, identity,
            )) as std::sync::Arc<dyn crate::retro_generator::RetroGenerator>
        });

    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        beam_width,
        forbidden_elements: elem_symbols_to_mask(avoid_elements),
        required_element_present: elem_symbols_to_mask(require_elements),
        verbose,
        bb_price_map,
        template_metadata: template_metadata.map(|tm| tm.templates),
        reranker,
        spectator_bond_policy,
        element_accounting_policy,
        beam_diversity_policy,
        beam_diversity_slots,
        candidate_trace_cap: candidate_trace_limit,
        exclude_target_from_stock,
        max_expansions,
        banned_molecules: banned_set.clone().map(std::sync::Arc::new),
        max_branching,
        max_tree_size,
        priority_templates: priority_set.clone().map(std::sync::Arc::new),
        retro_generator,
        retro_generator_slots,
        // Issue #296: route eligibility is enforced by the search at its
        // acceptance boundary, so a rejected complete route is replaced by
        // continued search rather than reducing the returned set. The
        // post-search `retain` below is a backstop that removes nothing for
        // routes this config produced.
        route_constraints: crate::constraints::RouteConstraints {
            max_steps,
            max_route_cost,
            min_confidence,
            min_success_probability,
            avoid_building_blocks: comma_separated(avoid_building_blocks),
            require_building_blocks: comma_separated(require_building_blocks),
            require_reaction_families: comma_separated(require_reaction_families),
            avoid_reaction_families: comma_separated(avoid_reaction_families),
            forbidden_elements: 0,
            required_elements: 0,
        },
        ring_context,
        ..Default::default()
    };
    let mut standard_termination: Option<crate::search::SearchTermination> = None;

    struct CoverageModeMeta {
        selected_stage: &'static str,
        stage2_invoked: bool,
        stage1_timeout: bool,
        stage2_timeout: bool,
        stage1_elapsed_ms: f64,
        stage2_elapsed_ms: Option<f64>,
        total_elapsed_ms: f64,
        reranker_failures_summed: u64,
    }

    let (mut routes, stats, coverage_meta) = if search_mode == "coverage" {
        let coverage_path = coverage_templates_path.ok_or_else(|| {
            PyValueError::new_err("search_mode=\"coverage\" requires coverage_templates_path")
        })?;
        // Fail-loud validation before Stage 1 runs at all -- same contract
        // as the renkin CLI's --search-mode coverage.
        crate::coverage_mode::validate_coverage_mode_config(&config)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let coverage_rules = crate::coverage_mode::load_coverage_rules(coverage_path)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let coverage_timeout = coverage_timeout_seconds.map(std::time::Duration::from_secs);
        let result = crate::coverage_mode::run_coverage_mode_with_stage2_beam(
            target,
            &env,
            &rules,
            &config,
            &coverage_rules,
            coverage_timeout,
            coverage_beam_width,
        )
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let meta = CoverageModeMeta {
            selected_stage: match result.selected_stage {
                crate::coverage_mode::SelectedStage::Stage1 => "stage1",
                crate::coverage_mode::SelectedStage::Stage2 => "stage2",
            },
            stage2_invoked: result.stage2_invoked,
            stage1_timeout: result.stage1_timeout,
            stage2_timeout: result.stage2_timeout,
            stage1_elapsed_ms: result.stage1_elapsed_ms,
            stage2_elapsed_ms: result.stage2_elapsed_ms,
            total_elapsed_ms: result.total_elapsed_ms,
            reranker_failures_summed: result.reranker_failures,
        };
        (result.routes, result.stats, Some(meta))
    } else {
        let control = match time_limit_seconds {
            Some(secs) => {
                crate::search::SearchControl::with_timeout(std::time::Duration::from_secs(secs))
            }
            None => crate::search::SearchControl::unlimited(),
        };
        if config.retro_generator.is_some() {
            let result = crate::search::find_routes_with_retro_generator_retry(
                target, &env, &rules, &config, &control,
            )
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
            standard_termination = Some(result.selected.termination);
            let selected = result.selected;
            (selected.routes, selected.stats, None)
        } else {
            let result =
                crate::search::find_routes_with_control(target, &env, &rules, &config, &control)
                    .map_err(|e| PyValueError::new_err(e.to_string()))?;
            standard_termination = Some(result.termination);
            (result.routes, result.stats, None)
        }
    };

    // Backstop for the clauses the search already enforced (issue #296):
    // identical semantics, one implementation, and a no-op here for every
    // route this run produced.
    crate::constraints::RouteConstraints {
        max_steps,
        max_route_cost,
        min_confidence,
        min_success_probability,
        avoid_building_blocks: comma_separated(avoid_building_blocks),
        require_building_blocks: comma_separated(require_building_blocks),
        require_reaction_families: comma_separated(require_reaction_families),
        avoid_reaction_families: comma_separated(avoid_reaction_families),
        forbidden_elements: 0,
        required_elements: 0,
    }
    .retain(&mut routes);
    let preferred_families: Vec<&str> = prefer_reaction_families
        .split(',')
        .map(str::trim)
        .filter(|family| !family.is_empty())
        .collect();
    if !preferred_families.is_empty() {
        routes.sort_by_key(|route| {
            let preferred = route.steps.iter().any(|step| {
                step.reaction_family
                    .as_deref()
                    .is_some_and(|family| preferred_families.contains(&family))
            });
            u8::from(!preferred)
        });
    }

    let reranker_failures_for_output = coverage_meta
        .as_ref()
        .map(|m| m.reranker_failures_summed)
        .unwrap_or(stats.reranker_failures);

    let mut output = if routes.is_empty() {
        let (causes, suggestions) = diagnose(&stats, depth);
        serde_json::json!({
            "target": target,
            "routes_found": 0,
            "routes": [],
            "diagnostics": {
                "nodes_expanded":    stats.nodes_expanded,
                "max_depth_reached": stats.max_depth_reached,
                "beam_limit_hit":    stats.beam_limit_hit,
                "matched_templates": stats.matched_templates,
                "stock_hits":        stats.stock_hits,
                "likely_causes":     causes,
                "suggestions":       suggestions,
            }
        })
    } else {
        let joint_success_probability = 1.0
            - routes
                .iter()
                .map(|r| 1.0 - r.success_probability)
                .product::<f64>();
        serde_json::json!({
            "target": target,
            "routes_found": routes.len(),
            "routes": routes,
            "joint_success_probability": joint_success_probability,
        })
    };
    if search_diagnostics {
        output["search_diagnostics"] = serde_json::to_value(&stats.crowd_out)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
    }
    // Mirrors the `renkin` CLI's exact contract (src/main.rs) -- surfaced
    // unconditionally whenever a reranker was configured, since a graceful
    // mid-run degrade (never a hard error) has no other way to be detected
    // by the caller. In coverage mode this is the sum across every stage
    // that actually ran, not just the selected one's.
    if config.reranker.is_some() {
        output["reranker_failures"] = serde_json::Value::from(reranker_failures_for_output);
    }
    if let Some(ref m) = coverage_meta {
        output["search_mode"] = serde_json::Value::from("coverage");
        output["selected_stage"] = serde_json::Value::from(m.selected_stage);
        output["stage2_invoked"] = serde_json::Value::from(m.stage2_invoked);
        output["stage1_timeout"] = serde_json::Value::from(m.stage1_timeout);
        output["stage2_timeout"] = serde_json::Value::from(m.stage2_timeout);
        output["stage1_elapsed_ms"] = serde_json::Value::from(m.stage1_elapsed_ms);
        output["stage2_elapsed_ms"] = serde_json::to_value(m.stage2_elapsed_ms)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        output["total_elapsed_ms"] = serde_json::Value::from(m.total_elapsed_ms);
    }
    // AiZynthFinder-parity fields: absent unless requested, so legacy
    // callers keep byte-identical output.
    if let Some(secs) = time_limit_seconds {
        output["time_limit_secs"] = serde_json::Value::from(secs);
    }
    if time_limit_seconds.is_some() || max_expansions.is_some() || max_tree_size.is_some() {
        output["termination"] = match standard_termination {
            None => serde_json::Value::Null,
            Some(_) if stats.expansion_limit_reached => {
                serde_json::Value::from("expansion_limit_reached")
            }
            Some(_) if stats.tree_size_limit_reached => {
                serde_json::Value::from("tree_size_limit_reached")
            }
            Some(termination) => serde_json::to_value(termination)
                .map_err(|e| PyValueError::new_err(e.to_string()))?,
        };
    }
    if let Some(n) = max_expansions {
        output["max_expansions"] = serde_json::Value::from(n);
    }
    if first_route_stats {
        output["first_route"] = serde_json::json!({
            "found": stats.first_route_nodes_expanded.is_some(),
            "nodes_expanded": stats.first_route_nodes_expanded,
            "expansion_calls": stats.first_route_expansion_calls,
            "elapsed_ms": stats.first_route_elapsed_us.map(|us| us as f64 / 1000.0),
            "total_nodes_expanded": stats.nodes_expanded,
            "total_expansion_calls": stats.retro_cache_misses,
        });
    }
    if search_stats {
        let mut value =
            serde_json::to_value(&stats).map_err(|e| PyValueError::new_err(e.to_string()))?;
        if let Some(object) = value.as_object_mut() {
            object.remove("crowd_out");
            object.insert("nodes_generated".into(), stats.nodes_generated.into());
            object.insert(
                "search_elapsed_ms".into(),
                (search_started.elapsed().as_secs_f64() * 1000.0).into(),
            );
            object.insert("routes_returned".into(), routes.len().into());
            object.insert("strategy".into(), config.strategy_name().into());
        }
        output["search_stats"] = value;
    }
    if let Some(limit) = max_tree_size {
        output["max_tree_size"] = serde_json::json!({
            "limit": limit,
            "reached": stats.tree_size_limit_reached,
            "nodes_generated": stats.nodes_generated,
        });
    }
    if let Some(ref names) = priority_set {
        let mut unknown: Vec<&String> = names
            .iter()
            .filter(|name| {
                !rules
                    .iter()
                    .any(|r| r.template_id == **name || r.name == **name)
            })
            .collect();
        unknown.sort();
        output["priority_templates"] = serde_json::json!({
            "count": names.len(),
            "unknown": unknown,
            "candidates_promoted": stats.priority_candidates_promoted,
        });
    }
    if let Some(max_heavy_atoms) = small_molecule_terminal {
        let non_stock_leaves: Vec<Vec<String>> = routes
            .iter()
            .map(|route| {
                route
                    .building_blocks
                    .iter()
                    .filter(|smiles| {
                        !env.is_building_block_smiles(smiles)
                            && !mol_from_smiles(smiles).is_ok_and(|mol| env.is_building_block(&mol))
                    })
                    .cloned()
                    .collect()
            })
            .collect();
        output["small_molecule_terminal"] = serde_json::json!({
            "max_heavy_atoms": max_heavy_atoms,
            "routes_with_non_stock_leaves": non_stock_leaves.iter().filter(|l| !l.is_empty()).count(),
            "non_stock_leaves": non_stock_leaves,
        });
    }
    if let Some(limit) = max_branching {
        output["max_branching"] = serde_json::json!({
            "limit": limit,
            "candidates_pruned": stats.branching_pruned_candidates,
        });
    }
    if route_diversity {
        output["route_set_diversity"] = serde_json::to_value(
            crate::diversity::route_packing_number(&routes, diversity_radius),
        )
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    }
    if let Some(ref set) = banned_set {
        output["banned_molecules"] = serde_json::json!({
            "count": set.len(),
            "candidates_removed": stats.banned_precursor_candidates,
        });
    }
    if exclude_target_from_stock {
        output["exclude_target_from_stock"] = serde_json::Value::from(true);
    }
    if cluster {
        output["route_clusters"] = serde_json::to_value(crate::route_distance::cluster_routes(
            &routes,
            target,
            n_clusters,
            max_clusters,
        ))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    }

    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Single-step retrosynthetic expansion (AiZynthFinder ``AiZynthExpander``
/// parity): every one-step disconnection of ``target`` under the default
/// rules (plus ``templates_path``), merged by canonical precursor set.
///
/// Args:
///     target (str): Target SMILES.
///     building_blocks (list[str] | None): Stock SMILES; ``None`` uses the
///         repository stock file or the compiled-in fallback.
///     templates_path (str | None): Extra extracted SMIRKS templates.
///     top_templates (int | None): Keep only the K highest-weight extra
///         templates.
///     max_candidates (int): Candidates to return after ordering; ``0`` = all.
///     bond_index (bool): Select rules with the reaction-center bond index.
///
/// Returns:
///     str: JSON with ``schema_version``, ``target``, ``target_in_stock``,
///     ``candidates_total``, ``candidates_returned``, ``candidates`` (each
///     with ``rank``, ``reaction_smiles``, ``precursors[{smiles,in_stock}]``,
///     ``all_in_stock``, ``step_cost``, ``template_ids``, ``rule_names``) and
///     ``stats``. Ordering is ascending heuristic step cost, then more
///     in-stock precursors; it is not a feasibility or yield claim.
#[pyfunction]
#[pyo3(name = "expand", signature = (target, building_blocks=None, templates_path=None, top_templates=None, max_candidates=0, bond_index=false))]
pub fn expand_py(
    target: &str,
    building_blocks: Option<Vec<String>>,
    templates_path: Option<&str>,
    top_templates: Option<usize>,
    max_candidates: usize,
    bond_index: bool,
) -> PyResult<String> {
    if target.len() > crate::search::MAX_TARGET_SMILES_BYTES {
        return Err(PyValueError::new_err(format!(
            "target exceeds {} bytes",
            crate::search::MAX_TARGET_SMILES_BYTES
        )));
    }
    let env = match building_blocks {
        Some(ref list) => {
            let refs: Vec<&str> = list.iter().map(String::as_str).collect();
            ChemEnv::in_memory(&refs)
        }
        None => ChemEnv::load("data/building_blocks.smi")
            .unwrap_or_else(|_| ChemEnv::in_memory(crate::DEFAULT_BUILDING_BLOCKS)),
    };
    let mut rules = crate::chem_env::default_rules();
    if let Some(path) = templates_path {
        crate::chem_env::validate_template_file(path)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let mut extra = crate::chem_env::load_rules_from_file(path);
        if let Some(k) = top_templates {
            extra = crate::chem_env::top_templates_by_weight(extra, k);
        }
        rules.extend(extra);
    } else if top_templates.is_some() {
        return Err(PyValueError::new_err(
            "top_templates requires templates_path",
        ));
    }
    let result = crate::expand::expand_one_step(
        target,
        &env,
        &rules,
        &crate::expand::ExpansionOptions {
            max_candidates,
            bond_index,
        },
    )
    .map_err(|e| PyValueError::new_err(e.to_string()))?;
    serde_json::to_string(&result).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Render a ``find_routes()`` JSON result as a self-contained HTML route
/// report with 2D molecule depictions (SynPlanner route-visualisation parity).
///
/// Args:
///     result_json (str): The string returned by ``find_routes()``.
///     building_blocks (list[str] | None): Stock used to badge each leaf as
///         exact ``stock``/``not in stock``; ``None`` shows every leaf of a
///         completed route as a terminal.
///     small_molecule_terminal (int | None): Label leaves with at most N
///         heavy atoms that are not stock as ``size terminal``.
///
/// Returns:
///     str: One HTML document with no scripts or external resources.
#[cfg(feature = "depict")]
#[pyfunction]
#[pyo3(name = "routes_html", signature = (result_json, building_blocks=None, small_molecule_terminal=None))]
pub fn routes_html_py(
    result_json: &str,
    building_blocks: Option<Vec<String>>,
    small_molecule_terminal: Option<usize>,
) -> PyResult<String> {
    let env = building_blocks.map(|list| {
        let refs: Vec<&str> = list.iter().map(String::as_str).collect();
        let env = ChemEnv::in_memory(&refs);
        match small_molecule_terminal {
            Some(n) => env.with_small_molecule_terminal(n),
            None => env,
        }
    });
    crate::report::routes_html_from_result_json(result_json, env.as_ref())
        .map_err(|e| PyValueError::new_err(format!("{e:#}")))
}

// ── Forward prediction helpers (inlined to avoid circular dep with renkin-forward) ──────

fn py_reverse_smirks(s: &str) -> Option<String> {
    let (lhs, rhs) = s.split_once(">>")?;
    Some(format!("{rhs}>>{lhs}"))
}

fn py_is_valid_smiles(s: &str) -> bool {
    let has_aromatic = s
        .bytes()
        .any(|b| matches!(b, b'c' | b'n' | b'o' | b's' | b'p'));
    !has_aromatic || s.bytes().any(|b| b.is_ascii_digit())
}

fn py_predict_forward_core(
    reactants: &[&str],
    rules: &[crate::chem_env::RetroRule],
    max_results: usize,
) -> Result<Vec<serde_json::Value>, String> {
    use chematic::rxn::run_reactants;
    use chematic::smiles::canonical_smiles as canon;

    validate_forward_inputs(reactants, max_results)?;

    let mols: Vec<_> = reactants
        .iter()
        .filter_map(|s| mol_from_smiles(s).ok())
        .collect();
    if mols.len() != reactants.len() {
        return Err("one or more reactant SMILES failed to parse".into());
    }
    let mol_refs: Vec<_> = mols.iter().collect();

    let mut preds: Vec<serde_json::Value> = rules
        .iter()
        .filter(|r| !r.smirks.is_empty())
        .filter_map(|rule| {
            let fwd = py_reverse_smirks(&rule.smirks)?;
            let outcomes = run_reactants(&fwd, &mol_refs).ok()?;
            if outcomes.is_empty() { return None; }
            let products: Vec<String> = outcomes
                .into_iter()
                .flat_map(|ms| ms.iter().map(canon).collect::<Vec<_>>())
                .filter(|s| py_is_valid_smiles(s))
                .collect();
            if products.is_empty() { return None; }
            Some(serde_json::json!({ "template": rule.name, "products": products, "weight": rule.weight }))
        })
        .collect();

    preds.sort_unstable_by(|a, b| {
        b["weight"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["weight"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    preds.truncate(max_results);
    Ok(preds)
}

/// Predict forward reaction products from a list of reactant SMILES.
///
/// Uses reversed SMIRKS templates (retro templates applied in forward direction).
/// Graph-based rules are not supported and are silently skipped.
///
/// Args:
///     reactants (list[str]): Reactant SMILES strings.
///     templates_path (str | None): Path to a templates .smi file. None = hand-crafted rules only.
///     max_results (int): Maximum number of predictions to return. Default: 5.
///
/// Returns:
///     str: JSON list of ``{"template": str, "products": [str], "weight": float}``.
#[pyfunction]
#[pyo3(name = "predict_forward", signature = (reactants, templates_path=None, max_results=5))]
pub fn predict_forward_py(
    reactants: Vec<String>,
    templates_path: Option<&str>,
    max_results: usize,
) -> PyResult<String> {
    let mut rules = default_rules();
    if let Some(path) = templates_path {
        crate::chem_env::validate_template_file(path)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        rules.extend(load_rules_from_file(path));
    }
    let refs: Vec<&str> = reactants.iter().map(|s| s.as_str()).collect();
    let preds = py_predict_forward_core(&refs, &rules, max_results)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    serde_json::to_string(&preds).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Validate each step of a retrosynthetic route using forward reaction prediction.
///
/// Args:
///     route_json (str): A single route object (JSON) from ``find_routes()["routes"][0]``.
///     templates_path (str | None): Path to a templates .smi file. None = hand-crafted rules only.
///     max_results (int): Max forward predictions per step. Default: 5.
///
/// Returns:
///     str: JSON list of ``{"step_index": int, "target": str, "verified": bool, "top_predictions": [...]}``.
#[pyfunction]
#[pyo3(name = "validate_forward", signature = (route_json, templates_path=None, max_results=5))]
pub fn validate_forward_py(
    route_json: &str,
    templates_path: Option<&str>,
    max_results: usize,
) -> PyResult<String> {
    use chematic::smiles::canonical_smiles as canon;

    if route_json.len() > MAX_ROUTE_JSON_BYTES {
        return Err(PyValueError::new_err(format!(
            "resource_exhausted: route JSON exceeds {MAX_ROUTE_JSON_BYTES} bytes"
        )));
    }
    bridge::validate_json_structure(route_json)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;

    let v: serde_json::Value = serde_json::from_str(route_json)
        .map_err(|e| PyValueError::new_err(format!("invalid JSON: {e}")))?;
    let steps = v["steps"]
        .as_array()
        .ok_or_else(|| PyValueError::new_err("route JSON must have a 'steps' array"))?;
    if steps.len() > MAX_ROUTE_JSON_STEPS {
        return Err(PyValueError::new_err(format!(
            "resource_exhausted: route JSON exceeds {MAX_ROUTE_JSON_STEPS} steps"
        )));
    }

    let mut rules = default_rules();
    if let Some(path) = templates_path {
        crate::chem_env::validate_template_file(path)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        rules.extend(load_rules_from_file(path));
    }

    let mut results: Vec<serde_json::Value> = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        let target = step["target"].as_str().unwrap_or("");
        let prec_refs: Vec<&str> = step["precursors"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let preds = py_predict_forward_core(&prec_refs, &rules, max_results)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let target_canon = mol_from_smiles(target)
            .ok()
            .map(|m| canon(&m))
            .unwrap_or_else(|| target.to_string());
        let verified = preds.iter().any(|p| {
            p["products"]
                .as_array()
                .map(|a| a.iter().any(|v| v.as_str() == Some(&target_canon)))
                .unwrap_or(false)
        });
        results.push(serde_json::json!({
            "step_index": idx, "target": target, "verified": verified, "top_predictions": preds
        }));
    }
    serde_json::to_string(&results).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Validate a rule-set file before planning with it (Issue #296 item 5).
///
/// ``templates_path`` is the same file ``find_routes(templates_path=...)``
/// takes. Checking it first answers what a planning run cannot: how many
/// of its lines load as usable rules, what generation provenance it
/// records, and how many loaded rules are concretely applicable. This is
/// the exact report ``renkin doctor templates`` prints, so a training or
/// extraction pipeline and the CLI can never disagree about a file.
///
/// Args:
///     templates_path: Path to a template file (one SMIRKS per line,
///         ``#`` comments allowed).
///
/// Returns:
///     A JSON string with ``templates_path``, ``overall``
///     (``pass``/``warn``/``fail``) and ``checks``, each check carrying
///     ``name``, ``severity`` and ``message``.
///
/// Raises:
///     ValueError: the file cannot be read or exceeds the I/O bound. A
///         file that reads but is unusable as a rule set is reported as
///         a failing *check* instead, so the detail is never lost.
///
/// Example::
///
///     import json, renkin
///     report = json.loads(renkin.validate_templates("data/templates_extracted.smi"))
///     if report["overall"] == "fail":
///         raise SystemExit(report["checks"])
#[pyfunction]
#[pyo3(name = "validate_templates", signature = (templates_path))]
pub fn validate_templates_py(templates_path: &str) -> PyResult<String> {
    let report = crate::template_doctor::build_template_doctor_report(templates_path)
        .map_err(|e| PyValueError::new_err(format!("{e:#}")))?;
    serde_json::to_string(&report).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Validate a rule set -- a template corpus plus the ring-context sidecar
/// generated for it -- as one unit (Issue #296 item 5).
///
/// This is the report ``renkin doctor rule-set`` prints, from the same
/// code, so an extraction pipeline can gate on a rule set before shipping
/// it rather than discover a mismatched sidecar during a planning run. It
/// re-hashes every file the manifest names: a manifest that passes here
/// is one ``find_routes(rule_set_path=...)`` will accept.
///
/// Args:
///     manifest_path: Path to a rule-set manifest JSON, as written by
///         ``scripts/build_rule_set_manifest.py``.
///
/// Returns:
///     A JSON string with ``manifest_path``, ``rule_set_id``, ``overall``
///     (``pass``/``warn``/``fail``), ``checks``, and ``templates`` -- the
///     nested ``validate_templates`` report for the rule set's own
///     template file (``null`` when that file could not be read).
///
/// Raises:
///     ValueError: the manifest itself cannot be read or is not a valid
///         rule-set manifest. Anything wrong with what it *describes* is
///         reported as a failing check instead.
///
/// Example::
///
///     import json, renkin
///     report = json.loads(renkin.validate_rule_set("data/my_rules.rule_set.json"))
///     if report["overall"] == "fail":
///         raise SystemExit(report["checks"])
#[pyfunction]
#[pyo3(name = "validate_rule_set", signature = (manifest_path))]
pub fn validate_rule_set_py(manifest_path: &str) -> PyResult<String> {
    let report = crate::rule_set::build_rule_set_doctor_report(manifest_path)
        .map_err(|e| PyValueError::new_err(format!("{e:#}")))?;
    serde_json::to_string(&report).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Audit an already-completed retrosynthesis route (RENKIN or AiZynthFinder
/// export) for structural integrity, stock coverage, element accounting,
/// and forward-reaction reproducibility -- the first Python binding for
/// ``renkin audit-route`` (v0.29.0 Audit Policy Profiles), calling the
/// identical ``bridge::build_audit_route_report_with_policy`` pipeline the
/// CLI and WASM ``audit_route_v2`` use, so the same input+policy gets the
/// same verdict from every surface.
///
/// A thin binding on purpose: the caller reads any file (including a
/// gzip-compressed AiZynthFinder batch export) and passes the decoded
/// text in -- this function never touches the filesystem itself, matching
/// ``find_routes``'s own "pass data in, get a JSON string back" contract.
///
/// Args:
///     content (str): Route export JSON text -- a RENKIN ``--format json``
///         output, an AiZynthFinder single-route/batch export, a
///         ``renkin.syntheseus_exporter``-produced ``syntheseus-route-v1``
///         document, or a real SynPlanner ``write_routes_json`` export.
///     format (str): ``"auto"`` (default), ``"renkin"``, ``"aizynthfinder"``,
///         ``"syntheseus"``, or ``"synplanner"`` -- same vocabulary as the
///         CLI's ``--format`` flag.
///     stock_text (str): Optional ``.smi``-style stock listing (one SMILES
///         per line, ``#``-comments allowed). Default: ``""`` (no stock
///         configured -- stock validation reports ``not_evaluable``, never
///         a silent pass).
///     policy (str): ``"informational"``, ``"standard"`` (default), or
///         ``"strict"`` -- controls only how each route's ``status`` is
///         derived from findings already collected; never which findings
///         are detected or reported. See
///         ``docs/guides/audit-reproducibility-contract.md``.
///
/// Returns:
///     str: JSON string, the same ``AuditRouteReport`` shape
///     ``renkin audit-route --output json`` and the playground's
///     ``audit_route_v2`` WASM export both produce, including
///     ``audit_manifest.policy`` recording the policy actually used.
///
/// Raises:
///     ValueError: malformed JSON, an unrecognized route shape, or an
///         invalid ``format``/``policy`` value -- fail-loud, never a
///         partial or guessed result.
///
/// Example::
///
///     import json, renkin
///     with open("trees.json", encoding="utf-8") as f:
///         report = json.loads(
///             renkin.audit_route(f.read(), format="aizynthfinder", policy="strict")
///         )
///     print(report["summary"])
#[pyfunction]
#[pyo3(name = "audit_route", signature = (content, format="auto", stock_text="", policy="standard"))]
pub fn audit_route_py(
    content: &str,
    format: &str,
    stock_text: &str,
    policy: &str,
) -> PyResult<String> {
    bridge::validate_audit_text_inputs(content, stock_text)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let policy: bridge::AuditPolicy = policy
        .parse::<bridge::AuditPolicy>()
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let stock = (!stock_text.trim().is_empty()).then(|| bridge::parse_stock_text(stock_text));
    let rules = default_rules();
    let report = bridge::build_audit_route_report_with_policy(
        content,
        format,
        stock.as_ref(),
        &rules,
        policy,
    )
    .map_err(|e| PyValueError::new_err(format!("{e:#}")))?;
    serde_json::to_string(&report).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// RENKIN Python module.
#[pymodule]
pub fn renkin(_py: Python, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(capabilities_py, m)?)?;
    m.add_function(wrap_pyfunction!(find_routes_py, m)?)?;
    m.add_function(wrap_pyfunction!(predict_forward_py, m)?)?;
    m.add_function(wrap_pyfunction!(validate_forward_py, m)?)?;
    m.add_function(wrap_pyfunction!(audit_route_py, m)?)?;
    m.add_function(wrap_pyfunction!(validate_templates_py, m)?)?;
    m.add_function(wrap_pyfunction!(validate_rule_set_py, m)?)?;
    m.add_function(wrap_pyfunction!(expand_py, m)?)?;
    #[cfg(feature = "depict")]
    m.add_function(wrap_pyfunction!(routes_html_py, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
