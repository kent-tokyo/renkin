"""Type stubs for the ``renkin`` package's compiled functions.

Lives at ``python/renkin/__init__.pyi``, stubbing ``renkin/__init__.py``'s
``from .renkin import *`` re-export of the PyO3 extension submodule
(mixed Rust/Python maturin layout, since v0.30.0 added a pure-Python
``renkin.syntheseus_exporter`` alongside the compiled bindings). Every
compiled function here returns a JSON *string*; parse it yourself with
``json.loads()``. See ``docs/api/python.md`` for the full field-by-field
return-shape documentation this stub deliberately doesn't duplicate.
``audit_route_report`` (v0.32.0, pure Python, defined in
``audit_report.py``) is the one exception -- it returns the typed
``AuditRouteReport`` dataclass directly, and so does
``audit_route_file`` (pure Python, defined in ``route_file.py``), which
reads a route export off disk -- gzip-compressed or not -- before
calling it.
"""

from collections.abc import Callable
from typing import Any

from .audit_report import (
    AuditedStep as AuditedStep,
    AuditFinding as AuditFinding,
    AtomMappingReceipt as AtomMappingReceipt,
    AuditManifest as AuditManifest,
    AuditReport as AuditReport,
    AuditRouteReport as AuditRouteReport,
    AuditRouteSummary as AuditRouteSummary,
    ForwardValidationResult as ForwardValidationResult,
    ProducerConsumerMappingReceipt as ProducerConsumerMappingReceipt,
    StockValidationResult as StockValidationResult,
)
from .route_file import (
    MAX_AUDIT_INPUT_BYTES as MAX_AUDIT_INPUT_BYTES,
    audit_route_file as audit_route_file,
    read_route_text as read_route_text,
)

__version__: str

def find_routes(
    target: str,
    depth: int = 5,
    max_routes: int = 5,
    beam_width: int = 0,
    building_blocks: list[str] | None = None,
    avoid_elements: str = "",
    require_elements: str = "",
    verbose: bool = False,
    bb_prices_path: str | None = None,
    templates_path: str | None = None,
    template_metadata_path: str | None = None,
    reranker_model_path: str | None = None,
    reranker_freq_table_path: str | None = None,
    top_templates: int | None = None,
    search_mode: str = "standard",
    coverage_templates_path: str | None = None,
    coverage_timeout_seconds: int | None = None,
    coverage_beam_width: int | None = None,
    search_diagnostics: bool = False,
    spectator_bond_policy: str = "off",
    element_accounting_policy: str = "off",
    beam_diversity_policy: str = "off",
    beam_diversity_slots: int = 0,
    avoid_building_blocks: str = "",
    require_building_blocks: str = "",
    max_route_cost: float | None = None,
    min_confidence: float | None = None,
    min_success_probability: float | None = None,
    require_reaction_families: str = "",
    avoid_reaction_families: str = "",
    prefer_reaction_families: str = "",
    max_steps: int | None = None,
    candidate_trace_limit: int | None = None,
    time_limit_seconds: int | None = None,
    exclude_target_from_stock: bool = False,
    cluster: bool = False,
    n_clusters: int | None = None,
    max_clusters: int = 5,
    max_expansions: int | None = None,
    first_route_stats: bool = False,
    banned_molecules: list[str] | None = None,
    route_diversity: bool = False,
    diversity_radius: float = 0.999,
    max_branching: int | None = None,
    small_molecule_terminal: int | None = None,
    max_tree_size: int | None = None,
    priority_templates: list[str] | None = None,
    search_stats: bool = False,
    retro_generator: Callable[..., Any] | None = None,
    retro_generator_slots: int = 0,
    retro_generator_id: str = "python-callable",
    retro_generator_version: str = "unversioned",
    retro_generator_sha256: str | None = None,
    ring_context_policy: str | None = None,
    ring_context_sidecar_path: str | None = None,
    rule_set_path: str | None = None,
) -> str: ...
def expand(
    target: str,
    building_blocks: list[str] | None = None,
    templates_path: str | None = None,
    top_templates: int | None = None,
    max_candidates: int = 0,
    bond_index: bool = False,
) -> str: ...
def routes_html(
    result_json: str,
    building_blocks: list[str] | None = None,
    small_molecule_terminal: int | None = None,
) -> str: ...
def predict_forward(
    reactants: list[str],
    templates_path: str | None = None,
    max_results: int = 5,
) -> str: ...
def validate_forward(
    route_json: str,
    templates_path: str | None = None,
    max_results: int = 5,
) -> str: ...
def audit_route(
    content: str,
    format: str = "auto",
    stock_text: str = "",
    policy: str = "standard",
) -> str: ...
def audit_route_report(
    content: str,
    format: str = "auto",
    stock_text: str = "",
    policy: str = "standard",
) -> AuditRouteReport: ...
