//! Tool-neutral, multi-route audit report: the shared pipeline behind both
//! `renkin audit-route` (`src/cli/audit_route.rs`, native/CLI) and the playground's
//! `audit_route` WASM export (`src/wasm.rs`, browser). Neither caller
//! duplicates format-detection/parsing/manifest logic -- both call
//! [`build_audit_route_report`] with whatever route-JSON text they already
//! have in hand (a file already read, or a pasted/uploaded string), and get
//! back the identical report shape either way. See `crate::bridge` module
//! docs for the wider parity contract this module participates in.
//!
//! Deliberately excludes anything caller-specific: no filesystem access, no
//! gzip decompression (native-only, via `flate2` -- a real AiZynthFinder
//! `.json.gz` batch export needs it, a browser paste/upload never does), no
//! human-readable text formatting. `src/cli/audit_route.rs::run_audit_route` and
//! `src/wasm.rs::audit_route` each own that on their own side.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bridge::aizynthfinder::{AzfNode, normalize_aizynthfinder_route};
use crate::bridge::audit::{self, AuditPolicy, AuditReport, AuditStatus};
use crate::bridge::route_graph::normalize_renkin_route;
use crate::bridge::synplanner::{
    SynPlannerNode, normalize_synplanner_route, original_step_ids, parse_synplanner_routes,
};
use crate::bridge::syntheseus::{
    SyntheseusRouteV1, normalize_syntheseus_route, original_step_ids as syntheseus_step_ids,
};
use crate::chem_env::RetroRule;
use crate::search;

/// Maximum route-export text accepted by in-memory audit surfaces.
pub const MAX_AUDIT_ROUTE_TEXT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum stock text accepted by in-memory audit surfaces.
pub const MAX_AUDIT_STOCK_TEXT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum line length accepted by the in-memory stock parser.
pub const MAX_AUDIT_STOCK_LINE_BYTES: usize = 64 * 1024;
/// Maximum nesting depth accepted by route JSON preflight.
pub const MAX_AUDIT_JSON_DEPTH: usize = 256;
/// Maximum structural JSON delimiters accepted by route JSON preflight.
pub const MAX_AUDIT_JSON_TOKENS: usize = 1_000_000;

/// Validate text inputs before an in-memory audit parses or scans them.
///
/// File-backed CLI inputs have an equivalent bounded reader in `main.rs`; this
/// shared check keeps Python and WASM callers on the same resource contract.
pub fn validate_audit_text_inputs(content: &str, stock_text: &str) -> anyhow::Result<()> {
    use anyhow::bail;

    if content.len() > MAX_AUDIT_ROUTE_TEXT_BYTES {
        bail!("resource_exhausted: audit route input exceeds {MAX_AUDIT_ROUTE_TEXT_BYTES} bytes");
    }
    if stock_text.len() > MAX_AUDIT_STOCK_TEXT_BYTES {
        bail!("resource_exhausted: audit stock input exceeds {MAX_AUDIT_STOCK_TEXT_BYTES} bytes");
    }
    if stock_text
        .lines()
        .any(|line| line.len() > MAX_AUDIT_STOCK_LINE_BYTES)
    {
        bail!("resource_exhausted: audit stock line exceeds {MAX_AUDIT_STOCK_LINE_BYTES} bytes");
    }
    Ok(())
}

/// Bound JSON nesting and structural complexity before invoking serde_json.
///
/// This is a lexical preflight, not a JSON parser: malformed syntax is still
/// reported by serde_json with its normal diagnostics. Brackets inside JSON
/// strings are ignored so valid route content is not misclassified.
pub fn validate_json_structure(content: &str) -> anyhow::Result<()> {
    use anyhow::bail;

    let mut depth = 0usize;
    let mut tokens = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for byte in content.bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                tokens += 1;
                depth += 1;
                if depth > MAX_AUDIT_JSON_DEPTH {
                    bail!("resource_exhausted: audit JSON nesting exceeds {MAX_AUDIT_JSON_DEPTH}");
                }
            }
            b'}' | b']' => {
                tokens += 1;
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        if tokens > MAX_AUDIT_JSON_TOKENS {
            bail!(
                "resource_exhausted: audit JSON structure exceeds {MAX_AUDIT_JSON_TOKENS} tokens"
            );
        }
    }
    Ok(())
}

/// Minimal `#[derive(Deserialize)]` view of RENKIN's own `--format json`
/// route output (`main.rs`'s `Output` struct is `Serialize`-only, by
/// design -- see `crate::bridge` module docs for why round-tripping through
/// a purpose-built partial type is preferred over adding `Deserialize` to
/// the search-output types themselves). Declares only the fields
/// [`normalize_renkin_route`] actually reads (including `rule`, which it
/// reads indirectly via `chem_env::declared_forward_smirks` to recover
/// forward-replay evidence for graph-based default rules -- see
/// `ReactionEvidence::RenkinTemplate`); every other field in a real RENKIN
/// JSON file (`score`, `confidence`, `atom_economy`, ...) is silently
/// ignored by serde, not an error.
#[derive(Deserialize)]
struct AuditRouteInput {
    target: String,
    #[serde(default)]
    routes: Vec<AuditRouteEntry>,
}

#[derive(Deserialize)]
struct AuditRouteEntry {
    steps: Vec<AuditRouteStepInput>,
    #[serde(default)]
    building_blocks: Vec<String>,
}

#[derive(Deserialize)]
struct AuditRouteStepInput {
    #[serde(default)]
    rule: String,
    target: String,
    precursors: Vec<String>,
    template_id: String,
}

/// Rebuilds a `search::Route` from the minimal parsed input -- every field
/// [`normalize_renkin_route`] doesn't read (`depth`, `score`, `confidence`,
/// `atom_economy_status`, ...) is defaulted, mirroring the same defaulting
/// convention `bridge::route_graph`'s and `bridge::audit`'s own test
/// fixtures already use for hand-built routes. `rule` defaults to `""` when
/// absent (older RENKIN route JSON, or a hand-authored fixture) rather than
/// erroring -- `declared_forward_smirks("", ...)` correctly resolves that to
/// `None`, matching the pre-existing behavior for such inputs.
fn route_from_audit_input(entry: AuditRouteEntry) -> search::Route {
    search::Route {
        steps: entry
            .steps
            .into_iter()
            .map(|s| search::ReactionStep {
                rule: s.rule,
                template_id: s.template_id,
                target: s.target,
                precursors: s.precursors,
                conditions: None,
                atom_economy: None,
                atom_economy_raw_percent: None,
                atom_economy_status: search::AtomEconomyStatus::NotEvaluable,
                step_confidence: 1.0,
                procedure_hint: None,
                reaction_family: None,
                metadata_source: None,
                metadata_scope: None,
                evidence: None,
            })
            .collect(),
        depth: 0,
        score: 0.0,
        building_blocks: entry.building_blocks,
        confidence: 0.0,
        convergency: 0.0,
        success_probability: 0.0,
        route_cost: 0.0,
    }
}

/// Parses a plain `.smi`-style stock listing (`SMILES<whitespace>name` per
/// line, `#`-comments and blank lines skipped -- the same convention as
/// `data/building_blocks.smi`, mirrored from `ChemEnv::load`'s own
/// line-parsing) into the canonical-SMILES set [`audit::audit`]'s
/// `configured_stock` expects. Uses plain `to_canonical`
/// (`chem_env::canonical_smiles`), NOT `ChemEnv`'s specialized
/// `canonical_stock_identity` -- `bridge::route_graph::canonicalize` (which
/// produces every `RouteNode::canonical_smiles` this gets compared against)
/// uses plain `to_canonical` too, and the two canonicalizations are a
/// documented non-invariant of each other, so this must match whichever one
/// `bridge` itself uses internally, not `ChemEnv`'s. Unparseable lines are
/// skipped, not a hard error -- an audit should still run against whatever
/// of the stock text *did* parse, rather than refusing to audit at all over
/// one bad line. Operates on an in-memory string (not a path) so both the
/// CLI's `--stock <PATH>` (after reading the file) and the browser's
/// pasted/uploaded stock text share this exact parsing, not two copies of
/// it.
pub fn parse_stock_text(content: &str) -> HashSet<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|smi| crate::chem_env::mol_from_smiles(smi).ok())
        .map(|m| crate::chem_env::to_canonical(&m))
        .collect()
}

/// v0.27.0 "Reproducible Route Audit": records what was audited and under
/// what conditions, so the same audit can be reproduced/verified later.
/// `report_schema_version`/`source_format` duplicate the pre-existing flat
/// [`AuditRouteReport`] fields of the same meaning below -- an explicit
/// design choice (both were named in the v0.27.0 spec), not an oversight;
/// the flat fields are kept for backward compatibility, not deprecated yet.
#[derive(Debug, Serialize)]
pub struct AuditManifest {
    renkin_version: &'static str,
    report_schema_version: u32,
    source_format: &'static str,
    /// The source tool's self-reported version when the input format exposes
    /// one (currently Syntheseus); otherwise genuinely unknown, not a
    /// placeholder for a future removal.
    source_version: Option<String>,
    input_sha256: String,
    /// `None` when no stock was given -- distinct from "unknown", stock
    /// validation genuinely did not run.
    stock_sha256: Option<String>,
    /// The actual [`AuditPolicy`] this report was derived under (v0.29.0
    /// Audit Policy Profiles). Policy only ever changes how `status` is
    /// derived -- every finding is reported in full regardless, matching
    /// what `audit-route`/the playground's Audit tab have always done.
    policy: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    chemical_review_rubric_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chemical_review_judge_id: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    private_stock_policy_sha256: Option<String>,
}

/// Hashes the route-input text actually parsed and audited (already
/// decompressed/decoded by whichever caller owns that), not any incidental
/// on-disk encoding -- a gzip vs. plain copy of identical JSON content
/// hashes identically. Mirrors `ChemEnv::content_sha256`'s own "hash what
/// was actually used, not incidental encoding" reasoning.
fn input_content_sha256(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    format!("sha256:{}", crate::sha256_hex(digest))
}

/// Hashes the canonicalized stock set actually loaded and checked against
/// (sorted + length-prefixed, so it's order-independent and unambiguous) --
/// same recipe as `ChemEnv::content_sha256`.
fn stock_set_sha256(stock: &HashSet<String>) -> String {
    let mut sorted: Vec<&str> = stock.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    hasher.update(b"renkin-audit-manifest-stock-v1\0");
    hasher.update((sorted.len() as u64).to_be_bytes());
    for smi in sorted {
        hasher.update((smi.len() as u64).to_be_bytes());
        hasher.update(smi.as_bytes());
    }
    format!("sha256:{}", crate::sha256_hex(hasher.finalize()))
}

#[derive(Debug, Serialize)]
pub struct AuditRouteReport {
    /// Pre-existing field, kept for backward compatibility -- see
    /// [`AuditManifest`]'s doc comment for why this duplicates
    /// `audit_manifest.report_schema_version`.
    schema_version: u32,
    /// Pre-existing field, kept for backward compatibility -- see
    /// [`AuditManifest`]'s doc comment for why this duplicates
    /// `audit_manifest.source_format`.
    source_format: &'static str,
    pub audit_manifest: AuditManifest,
    pub summary: AuditRouteSummary,
    pub routes: Vec<AuditReport>,
    /// Present only when explicitly requested; omitted by default for JSON compatibility.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chemical_review: Option<Vec<crate::bridge::review::ChemicalReview>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_stock: Option<Vec<crate::bridge::private_stock::PrivateStockReport>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_interchange: Option<Vec<crate::bridge::interchange::RouteInterchange>>,
    /// Explicit-tree canonical interchange v2.  Emitted only by the opt-in
    /// `--interchange-v2` surface; v1 remains the compatibility default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_interchange_v2: Option<Vec<crate::bridge::interchange::RouteInterchangeV2>>,
    /// Local process-mass receipts supplied explicitly by the caller. They
    /// are independent of the route's structural verdict and are absent by
    /// default so existing audit JSON remains unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_metrics: Option<Vec<Vec<crate::bridge::route_metrics::RouteMetricsReceipt>>>,
    /// Hash-only proof that the route-metrics ledgers were checked against a
    /// caller-local source artifact before their receipts were attached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_metrics_sidecar: Option<crate::bridge::route_metrics::RouteMetricsSidecarBinding>,
    /// Redacted provenance for an image/PDF/text-derived target. The full
    /// local receipt remains with the caller; this report never emits a URL,
    /// raw OCR prediction, normalized structure, or reviewer identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_artifact: Option<crate::bridge::input_artifact::RedactedInputArtifactReceipt>,
    /// Optional post-audit Pareto result. Audit failures and partial verdicts
    /// constrain candidate eligibility before the ranker sees objective values.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_ranking: Option<crate::bridge::audit_ranking::ParetoReceipt>,
    /// Fixed-profile weighted ranking and ± sensitivity analysis. It is
    /// post-audit only and cannot alter search or audit verdicts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weighted_ranking: Option<crate::bridge::audit_ranking::WeightedRankingReceipt>,
    /// External mechanistic evidence, retained as provenance only. It does
    /// not change the structural audit verdict or search ordering.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mechanistic_evidence:
        Option<Vec<Vec<crate::bridge::mechanistic_evidence::MechanisticEvidenceReceipt>>>,
    /// Locally verified MCP execution receipts bound to an exact canonical
    /// interchange document and its final structural audit.  Raw tool
    /// arguments/results stay in the caller-side sidecar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_chain: Option<crate::bridge::receipt_binding::EvidenceChainVerification>,
    /// Adapter provenance kept out of the legacy audit JSON. These vectors
    /// align with `routes` and are consumed only by canonical interchange.
    #[serde(skip)]
    route_source_versions: Vec<Option<String>>,
    #[serde(skip)]
    route_source_ids: Vec<Option<String>>,
    #[serde(skip)]
    route_original_node_ids: Vec<Vec<Option<String>>>,
    #[serde(skip)]
    route_documents: Vec<Option<crate::bridge::route_graph::RouteDocument>>,
}

#[derive(Debug, Serialize, Default)]
pub struct AuditRouteSummary {
    pub routes_total: usize,
    pub pass: usize,
    pub fail: usize,
    pub partial: usize,
}

impl AuditRouteSummary {
    fn record(&mut self, status: AuditStatus) {
        match status {
            AuditStatus::Pass => self.pass += 1,
            AuditStatus::Fail => self.fail += 1,
            AuditStatus::Partial => self.partial += 1,
        }
        self.routes_total += 1;
    }
}

impl AuditRouteReport {
    /// Attach local vendor-policy decisions after normal route auditing. The
    /// vendor table and policy never leave the caller's machine.
    pub fn attach_private_stock(
        &mut self,
        index: &crate::vendor_stock::VendorStockIndex,
        policy: &crate::bridge::private_stock::PrivateStockPolicy,
    ) -> anyhow::Result<()> {
        policy.validate()?;
        let policy_bytes = serde_json::to_vec(policy)?;
        self.audit_manifest.private_stock_policy_sha256 = Some(format!(
            "sha256:{}",
            crate::sha256_hex(Sha256::digest(&policy_bytes))
        ));
        let mut private_stock = self
            .routes
            .iter()
            .map(|report| crate::bridge::private_stock::assess_report(report, index, policy))
            .collect::<Vec<_>>();
        crate::bridge::private_stock::assign_route_ranks(&mut private_stock);
        self.private_stock = Some(private_stock);
        Ok(())
    }

    /// Attach the versioned canonical route interchange export. Only source
    /// metadata explicitly retained by an adapter is copied into it.
    pub fn attach_interchange(&mut self) {
        self.route_interchange = Some(
            self.routes
                .iter()
                .enumerate()
                .map(|(index, report)| {
                    let private_stock = self
                        .private_stock
                        .as_ref()
                        .and_then(|reports| reports.get(index).cloned());
                    let stock = if self.audit_manifest.stock_sha256.is_some()
                        || self.audit_manifest.private_stock_policy_sha256.is_some()
                        || private_stock.is_some()
                    {
                        Some(crate::bridge::interchange::StockProvenance {
                            configured_stock_sha256: self.audit_manifest.stock_sha256.clone(),
                            private_stock_policy_sha256: self
                                .audit_manifest
                                .private_stock_policy_sha256
                                .clone(),
                            private_stock,
                        })
                    } else {
                        None
                    };
                    crate::bridge::interchange::from_audit_report(
                        source_tool_for_report(report),
                        self.route_source_versions.get(index).cloned().flatten(),
                        self.route_source_ids.get(index).cloned().flatten(),
                        self.route_original_node_ids
                            .get(index)
                            .map_or(&[], Vec::as_slice),
                        report,
                        stock,
                    )
                })
                .collect(),
        );
    }

    /// Attach explicit-tree v2 interchange records.  A route that could not
    /// be normalized has no trustworthy topology to export, so this fails
    /// rather than fabricating one from a flat audit report.
    pub fn attach_interchange_v2(&mut self) -> anyhow::Result<()> {
        let mut output = Vec::with_capacity(self.routes.len());
        for (index, report) in self.routes.iter().enumerate() {
            let document = self
                .route_documents
                .get(index)
                .and_then(Option::as_ref)
                .ok_or_else(|| {
                    anyhow::anyhow!("route {index} has no normalized tree for v2 export")
                })?;
            let private_stock = self
                .private_stock
                .as_ref()
                .and_then(|reports| reports.get(index).cloned());
            let stock = if self.audit_manifest.stock_sha256.is_some()
                || self.audit_manifest.private_stock_policy_sha256.is_some()
                || private_stock.is_some()
            {
                Some(crate::bridge::interchange::StockProvenance {
                    configured_stock_sha256: self.audit_manifest.stock_sha256.clone(),
                    private_stock_policy_sha256: self
                        .audit_manifest
                        .private_stock_policy_sha256
                        .clone(),
                    private_stock,
                })
            } else {
                None
            };
            output.push(crate::bridge::interchange::from_document_v2(
                source_tool_for_report(report),
                self.route_source_versions.get(index).cloned().flatten(),
                self.route_source_ids.get(index).cloned().flatten(),
                document,
                report,
                stock,
            ));
        }
        self.route_interchange_v2 = Some(output);
        Ok(())
    }

    /// Attach a verified local MCP receipt chain.  Use
    /// [`crate::bridge::receipt_binding::verify_evidence_chain_v1`] to build
    /// this value; accepting only the verifier's output prevents a caller
    /// from labelling unverified receipt hashes as audit evidence.
    pub fn attach_evidence_chain(
        &mut self,
        verification: crate::bridge::receipt_binding::EvidenceChainVerification,
    ) {
        self.evidence_chain = Some(verification);
    }

    /// Attach a fixed-profile weighted comparison after audit. This rejects
    /// partial, ineligible, missing, or contract-mismatched axes rather than
    /// silently ranking a subset of available values.
    pub fn attach_weighted_ranking(
        &mut self,
        input: &crate::bridge::audit_ranking::WeightedRankingInput,
    ) -> anyhow::Result<()> {
        self.weighted_ranking = Some(
            crate::bridge::audit_ranking::weighted_rank_with_sensitivity(
                &input.candidates,
                &input.profile,
                input.sensitivity_fraction,
            )?,
        );
        Ok(())
    }

    /// Attach and evaluate local process-mass ledgers. A ledger must name an
    /// exact normalized route ID from this report; metrics never get attached
    /// to an arbitrary route by list position.
    pub fn attach_route_metrics(
        &mut self,
        ledgers: &[crate::bridge::route_metrics::ProcessMassLedger],
    ) -> anyhow::Result<()> {
        let mut metrics = vec![Vec::new(); self.routes.len()];
        for ledger in ledgers {
            let matching = self
                .routes
                .iter()
                .enumerate()
                .filter_map(|(index, report)| {
                    (report.normalized_route_sha256.as_deref() == Some(&ledger.route_id))
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            let [index] = matching.as_slice() else {
                anyhow::bail!(
                    "route metrics route_id {:?} must match exactly one audited route (matched {})",
                    ledger.route_id,
                    matching.len()
                );
            };
            metrics[*index].push(ledger.evaluate()?);
        }
        self.route_metrics = Some(metrics);
        Ok(())
    }

    /// Verify a local source artifact plus its ledgers, then attach the
    /// resulting receipts. The raw source artifact is intentionally not kept
    /// in this public report.
    pub fn attach_route_metrics_sidecar(
        &mut self,
        sidecar: &crate::bridge::route_metrics::RouteMetricsSidecarInput,
    ) -> anyhow::Result<()> {
        let verified = sidecar.verify()?;
        let mut metrics = vec![Vec::new(); self.routes.len()];
        for receipt in verified.receipts {
            let matching = self
                .routes
                .iter()
                .enumerate()
                .filter_map(|(index, report)| {
                    (report.normalized_route_sha256.as_deref() == Some(&receipt.route_id))
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            let [index] = matching.as_slice() else {
                anyhow::bail!(
                    "route metrics route_id {:?} must match exactly one audited route (matched {})",
                    receipt.route_id,
                    matching.len()
                );
            };
            metrics[*index].push(receipt);
        }
        self.route_metrics = Some(metrics);
        self.route_metrics_sidecar = Some(verified.binding);
        Ok(())
    }

    /// Bind a local input-artifact receipt to the one audited target and keep
    /// only its redacted public view in this report.
    pub fn attach_input_artifact(
        &mut self,
        artifact: &crate::bridge::input_artifact::InputArtifactReceipt,
    ) -> anyhow::Result<()> {
        let targets = self
            .routes
            .iter()
            .filter_map(|report| report.steps.first().map(|step| step.target.as_str()))
            .collect::<BTreeSet<_>>();
        let targets = targets.into_iter().collect::<Vec<_>>();
        let [target] = targets.as_slice() else {
            anyhow::bail!(
                "input artifact requires exactly one auditable route target; this report has no unique non-leaf target"
            );
        };
        artifact.validate_for_target(target)?;
        self.input_artifact = Some(artifact.redacted());
        Ok(())
    }

    /// Attach a Pareto ranking after applying the existing audit verdict as a
    /// non-overridable hard gate. User-supplied objective values cannot make a
    /// failed route eligible or turn a partial route into a clean pass.
    pub fn attach_pareto_ranking(
        &mut self,
        candidates: &[crate::bridge::audit_ranking::RankingCandidate],
    ) -> anyhow::Result<()> {
        let mut gated = candidates.to_vec();
        for candidate in &mut gated {
            let matching = self
                .routes
                .iter()
                .filter(|report| {
                    report.normalized_route_sha256.as_deref() == Some(&candidate.route_id)
                })
                .collect::<Vec<_>>();
            let [report] = matching.as_slice() else {
                anyhow::bail!(
                    "audit ranking route_id {:?} must match exactly one audited route (matched {})",
                    candidate.route_id,
                    matching.len()
                );
            };
            candidate.eligibility = match (report.status, candidate.eligibility) {
                (AuditStatus::Fail, _)
                | (_, crate::bridge::audit_ranking::AuditEligibility::Rejected) => {
                    crate::bridge::audit_ranking::AuditEligibility::Rejected
                }
                (AuditStatus::Partial, _) => {
                    crate::bridge::audit_ranking::AuditEligibility::NeedsReview
                }
                (AuditStatus::Pass, eligibility) => eligibility,
            };
        }
        self.audit_ranking = Some(crate::bridge::audit_ranking::pareto_rank(&gated)?);
        Ok(())
    }

    /// Attach externally computed/reported mechanistic evidence only when it
    /// identifies an exact audited route and existing step index.
    pub fn attach_mechanistic_evidence(
        &mut self,
        evidence: &[crate::bridge::mechanistic_evidence::MechanisticEvidenceReceipt],
    ) -> anyhow::Result<()> {
        let mut attached = vec![Vec::new(); self.routes.len()];
        for receipt in evidence {
            receipt.validate()?;
            let matching = self
                .routes
                .iter()
                .enumerate()
                .filter_map(|(index, report)| {
                    (report.normalized_route_sha256.as_deref() == Some(&receipt.route_id))
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            let [index] = matching.as_slice() else {
                anyhow::bail!(
                    "mechanistic evidence route_id {:?} must match exactly one audited route (matched {})",
                    receipt.route_id,
                    matching.len()
                );
            };
            if receipt.step_index >= self.routes[*index].steps.len() {
                anyhow::bail!(
                    "mechanistic evidence step_index {} is outside audited route {:?} with {} steps",
                    receipt.step_index,
                    receipt.route_id,
                    self.routes[*index].steps.len()
                );
            }
            attached[*index].push(receipt.clone());
        }
        self.mechanistic_evidence = Some(attached);
        Ok(())
    }
}

fn source_tool_for_report(report: &AuditReport) -> &'static str {
    match report.source {
        crate::bridge::route_graph::RouteSource::Renkin => "renkin",
        crate::bridge::route_graph::RouteSource::AiZynthFinder => "aizynthfinder",
        crate::bridge::route_graph::RouteSource::Syntheseus => "syntheseus",
        crate::bridge::route_graph::RouteSource::SynPlanner => "synplanner",
    }
}

/// One row of a real `aizynthcli` batch output file (`--output out.json.gz`
/// over a multi-target `--smiles targets.smi` run): Pandas
/// `to_json(orient="table")`, `{"schema": {...}, "data": [...]}`, one row
/// per target. `trees` is declared `"type": "string"` in the `schema`
/// block (a Pandas quirk for object-dtype columns) but is a real nested
/// JSON array in `data` itself, confirmed against a real capture -- see
/// `tests/fixtures/aizynthfinder/v4.4.1/PROVENANCE.md`. Every other schema
/// column (`search_time`, `is_solved`, `profiling`, ...) is ignored here,
/// same forward-compatible convention as [`AzfNode`].
#[derive(Deserialize)]
struct AzfBatchOutput {
    data: Vec<AzfBatchRow>,
}

#[derive(Deserialize)]
struct AzfBatchRow {
    #[serde(default)]
    trees: Vec<AzfNode>,
}

enum AuditRouteFormat {
    Renkin,
    Interchange,
    AiZynthFinderSingle,
    AiZynthFinderBatch,
    Syntheseus,
    SynPlanner,
    /// SynPlanner `--export_routes` public contract (`results.json[.gz]`):
    /// `{target_smiles: [RouteNode, ...]}`.
    SynPlannerExport,
}

/// A real SynPlanner `write_routes_json` export: a top-level JSON object
/// whose keys all parse as non-negative integers (route IDs) and whose
/// values are themselves objects with `"type": "mol"` at their root --
/// confirmed against real SynPlanner 1.6.0 output (both hand-constructed
/// and real MCTS-searched, see `docs/design/synplanner-adapter-v1.md` §3.2
/// and §7 item 1). The separate `--export_routes` public-contract wrapper
/// (`{target_smiles: [RouteNode, ...]}`) is recognized by
/// [`looks_like_synplanner_public_export`] instead.
fn looks_like_synplanner_export(map: &serde_json::Map<String, serde_json::Value>) -> bool {
    !map.is_empty()
        && map.keys().all(|k| k.parse::<u64>().is_ok())
        && map
            .values()
            .all(|v| v.get("type").and_then(|t| t.as_str()) == Some("mol"))
}

/// SynPlanner's `--export_routes` public-contract results
/// (`results.json.gz`, schema `synplan-routes/1`): a top-level object keyed
/// by target SMILES whose values are arrays of `"type": "mol"` route roots.
/// Confirmed against `tests/fixtures/synplanner/v1.6.0/
/// real_planning_export.results.json` (real SynPlanner 1.6.0 output). Keys
/// must not parse as route-ID integers, which keeps this disjoint from
/// [`looks_like_synplanner_export`]; RENKIN's own `{"target": "...",
/// "routes": [...]}` has a non-array value and never matches.
fn looks_like_synplanner_public_export(map: &serde_json::Map<String, serde_json::Value>) -> bool {
    !map.is_empty()
        && map.keys().all(|k| k.parse::<u64>().is_err())
        && map.values().all(|v| {
            v.as_array().is_some_and(|routes| {
                routes
                    .iter()
                    .all(|r| r.get("type").and_then(|t| t.as_str()) == Some("mol"))
            })
        })
}

/// `format: "auto"`'s sniff: RENKIN's own shape is a top-level object with
/// `target`+`routes`; a real AiZynthFinder single-target `aizynthcli
/// --output trees.json` is a top-level array of route dicts (each a `"type":
/// "mol"` root node); a real batch output is Pandas' `"schema"`+`"data"`
/// object; a `syntheseus-route-v1` document is a top-level object with
/// `"source_tool": "syntheseus"`; a real SynPlanner export is a top-level
/// object keyed by route-ID integers, each value a `"type": "mol"` root
/// node -- checked ahead of the RENKIN `target`+`routes` check and the
/// AiZynthFinder-batch check since all are top-level objects and this is a
/// more specific signal (per `docs/design/synplanner-adapter-v1.md` §3.2).
/// Anything else is an error, never a guess.
fn detect_audit_route_format(value: &serde_json::Value) -> anyhow::Result<AuditRouteFormat> {
    use anyhow::bail;
    match value {
        serde_json::Value::Array(items) => {
            if items.is_empty() || items[0].get("type").and_then(|t| t.as_str()) == Some("mol") {
                Ok(AuditRouteFormat::AiZynthFinderSingle)
            } else {
                bail!(
                    "renkin audit-route: --format auto could not identify this top-level JSON array (expected AiZynthFinder route dicts, each with \"type\": \"mol\")"
                )
            }
        }
        serde_json::Value::Object(map) if looks_like_synplanner_export(map) => {
            Ok(AuditRouteFormat::SynPlanner)
        }
        serde_json::Value::Object(map) if looks_like_synplanner_public_export(map) => {
            Ok(AuditRouteFormat::SynPlannerExport)
        }
        serde_json::Value::Object(map)
            if map.contains_key("schema") && map.contains_key("data") =>
        {
            Ok(AuditRouteFormat::AiZynthFinderBatch)
        }
        serde_json::Value::Object(map)
            if map.contains_key("schema_version")
                && map.contains_key("route_id")
                && map.contains_key("loss_report") =>
        {
            Ok(AuditRouteFormat::Interchange)
        }
        serde_json::Value::Object(map)
            if map.get("source_tool").and_then(|v| v.as_str()) == Some("syntheseus") =>
        {
            Ok(AuditRouteFormat::Syntheseus)
        }
        serde_json::Value::Object(map)
            if map.contains_key("target") && map.contains_key("routes") =>
        {
            Ok(AuditRouteFormat::Renkin)
        }
        _ => bail!(
            "renkin audit-route: --format auto could not identify this input -- recognized shapes are RENKIN (\"target\"+\"routes\" object), canonical interchange (\"schema_version\"+\"route_id\"+\"loss_report\" object), AiZynthFinder single-target (top-level array), AiZynthFinder batch (Pandas \"schema\"+\"data\" object), Syntheseus (\"source_tool\": \"syntheseus\" object), SynPlanner (top-level object keyed by route-ID integers, or the --export_routes object keyed by target SMILES with route arrays). Pass --format explicitly if this is a supported shape auto-detection doesn't recognize."
        ),
    }
}

/// Audits every route found in `content` (already-decoded JSON text) and
/// returns the same report shape `renkin audit-route --output json` and the
/// playground's Audit tab both produce -- the single shared entry point
/// described in this module's own doc comment.
///
/// `format`: `"auto" | "renkin" | "interchange" | "aizynthfinder"`, same vocabulary as the
/// CLI's `--format` flag. `stock`: canonical SMILES of the stock actually
/// configured for this audit, or `None` for "no stock to check against"
/// (left `not_evaluable`, never force-passed -- see [`audit::audit`]'s own
/// doc comment). `rules`: RENKIN's own rule corpus, needed to resolve a
/// RENKIN-sourced step's `template_id` for forward validation.
///
/// Backward-compatible `AuditPolicy::Standard` wrapper around
/// [`build_audit_route_report_with_policy`] -- this function's signature
/// was already published (crates.io v0.28.0) by the time v0.29.0 Audit
/// Policy Profiles added the policy parameter, so it stays unchanged.
pub fn build_audit_route_report(
    content: &str,
    format: &str,
    stock: Option<&HashSet<String>>,
    rules: &[RetroRule],
) -> anyhow::Result<AuditRouteReport> {
    build_audit_route_report_with_options(
        content,
        format,
        stock,
        rules,
        AuditPolicy::Standard,
        false,
    )
}

/// Same as [`build_audit_route_report`], with an explicit [`AuditPolicy`]
/// controlling only how each route's `status` is derived -- every route's
/// `findings` stay the full, undiminished result regardless of policy; see
/// [`audit::audit_with_policy`]'s doc comment.
pub fn build_audit_route_report_with_policy(
    content: &str,
    format: &str,
    stock: Option<&HashSet<String>>,
    rules: &[RetroRule],
    policy: AuditPolicy,
) -> anyhow::Result<AuditRouteReport> {
    build_audit_route_report_with_options(content, format, stock, rules, policy, false)
}

pub fn build_audit_route_report_with_options(
    content: &str,
    format: &str,
    stock: Option<&HashSet<String>>,
    rules: &[RetroRule],
    policy: AuditPolicy,
    chemical_review: bool,
) -> anyhow::Result<AuditRouteReport> {
    use anyhow::{Context, bail};

    // Keep the library entry point fail-closed as well as its CLI/Python/WASM
    // wrappers. Callers that already hold a parsed stock set have no stock
    // text to validate here, so only the route-content bound applies.
    validate_audit_text_inputs(content, "")?;
    validate_json_structure(content)?;

    if ![
        "auto",
        "renkin",
        "interchange",
        "aizynthfinder",
        "syntheseus",
        "synplanner",
    ]
    .contains(&format)
    {
        bail!(
            "renkin audit-route: unsupported --format {format:?} (only auto|renkin|aizynthfinder|syntheseus|synplanner supported)"
        );
    }

    let value: serde_json::Value =
        serde_json::from_str(content).context("input: not valid JSON")?;

    let resolved_format = match format {
        "renkin" => AuditRouteFormat::Renkin,
        "interchange" => AuditRouteFormat::Interchange,
        "aizynthfinder" => match &value {
            serde_json::Value::Array(_) => AuditRouteFormat::AiZynthFinderSingle,
            serde_json::Value::Object(map) if map.contains_key("data") => {
                AuditRouteFormat::AiZynthFinderBatch
            }
            _ => bail!(
                "renkin audit-route: --format aizynthfinder given but input isn't a recognized AiZynthFinder shape (top-level array, or Pandas \"schema\"+\"data\" object)"
            ),
        },
        "syntheseus" => AuditRouteFormat::Syntheseus,
        "synplanner" => match &value {
            serde_json::Value::Object(map) if looks_like_synplanner_public_export(map) => {
                AuditRouteFormat::SynPlannerExport
            }
            _ => AuditRouteFormat::SynPlanner,
        },
        _ => detect_audit_route_format(&value)?,
    };

    let mut summary = AuditRouteSummary::default();
    let mut reports = Vec::new();
    let mut route_source_versions = Vec::new();
    let mut route_source_ids = Vec::new();
    let mut route_original_node_ids = Vec::new();
    let mut route_documents = Vec::new();
    let source_format = match resolved_format {
        AuditRouteFormat::Renkin => {
            let input: AuditRouteInput = serde_json::from_value(value)
                .context("input: not a recognized RENKIN route JSON")?;
            for entry in input.routes {
                let route = route_from_audit_input(entry);
                let outcome = normalize_renkin_route(&route, &input.target);
                let report = audit::audit_with_policy(&outcome, stock, Some(rules), policy);
                route_documents.push(outcome.document.clone());
                summary.record(report.status);
                reports.push(report);
                route_source_versions.push(None);
                route_source_ids.push(None);
                route_original_node_ids.push(Vec::new());
            }
            "renkin"
        }
        AuditRouteFormat::Interchange => {
            let stock = stock.ok_or_else(|| {
                anyhow::anyhow!(
                    "canonical interchange v1 re-audit requires configured stock; pass --stock"
                )
            })?;
            let reaudited =
                crate::bridge::interchange::reauditable_import_v1(&value, stock, rules, policy)?;
            summary.record(reaudited.audit.status);
            route_documents.push(Some(reaudited.document.clone()));
            reports.push(reaudited.audit);
            route_source_versions.push(None);
            route_source_ids.push(None);
            route_original_node_ids.push(Vec::new());
            "interchange"
        }
        AuditRouteFormat::AiZynthFinderSingle => {
            let routes: Vec<AzfNode> = serde_json::from_value(value)
                .context("input: not a recognized AiZynthFinder route JSON")?;
            for node in &routes {
                let outcome = normalize_aizynthfinder_route(node);
                let report = audit::audit_with_policy(&outcome, stock, Some(rules), policy);
                route_documents.push(outcome.document.clone());
                summary.record(report.status);
                reports.push(report);
                route_source_versions.push(None);
                route_source_ids.push(None);
                route_original_node_ids.push(Vec::new());
            }
            "aizynthfinder"
        }
        AuditRouteFormat::AiZynthFinderBatch => {
            let batch: AzfBatchOutput = serde_json::from_value(value)
                .context("input: not a recognized AiZynthFinder batch output")?;
            for row in &batch.data {
                for node in &row.trees {
                    let outcome = normalize_aizynthfinder_route(node);
                    let report = audit::audit_with_policy(&outcome, stock, Some(rules), policy);
                    route_documents.push(outcome.document.clone());
                    summary.record(report.status);
                    reports.push(report);
                    route_source_versions.push(None);
                    route_source_ids.push(None);
                    route_original_node_ids.push(Vec::new());
                }
            }
            "aizynthfinder"
        }
        AuditRouteFormat::Syntheseus => {
            let input: SyntheseusRouteV1 = serde_json::from_value(value)
                .context("input: not a recognized syntheseus-route-v1 JSON")?;
            let outcome = normalize_syntheseus_route(&input);
            let report = audit::audit_with_policy(&outcome, stock, Some(rules), policy);
            route_documents.push(outcome.document.clone());
            let targets: Vec<String> = report
                .steps
                .iter()
                .map(|step| step.target.clone())
                .collect();
            summary.record(report.status);
            reports.push(report);
            route_source_versions.push(input.source_version.clone());
            route_source_ids.push(None);
            route_original_node_ids.push(syntheseus_step_ids(&input, &targets));
            "syntheseus"
        }
        AuditRouteFormat::SynPlanner => {
            let routes = parse_synplanner_routes(value)
                .context("input: not a recognized SynPlanner write_routes_json export")?;
            for (source_route_id, node) in &routes {
                let outcome = normalize_synplanner_route(node);
                let report = audit::audit_with_policy(&outcome, stock, Some(rules), policy);
                route_documents.push(outcome.document.clone());
                summary.record(report.status);
                reports.push(report);
                route_source_versions.push(None);
                route_source_ids.push(Some(source_route_id.clone()));
                let ids = original_step_ids(node);
                route_original_node_ids.push(
                    if reports.last().is_some_and(|r| r.steps.len() == ids.len()) {
                        ids
                    } else {
                        Vec::new()
                    },
                );
            }
            "synplanner"
        }
        AuditRouteFormat::SynPlannerExport => {
            let targets: BTreeMap<String, Vec<SynPlannerNode>> = serde_json::from_value(value)
                .context("input: not a recognized SynPlanner --export_routes results object")?;
            for (target, routes) in &targets {
                for (index, node) in routes.iter().enumerate() {
                    let outcome = normalize_synplanner_route(node);
                    let report = audit::audit_with_policy(&outcome, stock, Some(rules), policy);
                    route_documents.push(outcome.document.clone());
                    summary.record(report.status);
                    reports.push(report);
                    route_source_versions.push(None);
                    // No route IDs exist in this shape: identify the route by
                    // its target key and position, stable for a given file.
                    route_source_ids.push(Some(format!("{target}#{index}")));
                    let ids = original_step_ids(node);
                    route_original_node_ids.push(
                        if reports.last().is_some_and(|r| r.steps.len() == ids.len()) {
                            ids
                        } else {
                            Vec::new()
                        },
                    );
                }
            }
            "synplanner"
        }
    };

    let manifest = AuditManifest {
        renkin_version: env!("CARGO_PKG_VERSION"),
        report_schema_version: 1,
        source_format,
        source_version: route_source_versions.iter().flatten().next().cloned(),
        input_sha256: input_content_sha256(content),
        stock_sha256: stock.map(stock_set_sha256),
        policy: policy.as_str(),
        chemical_review_rubric_version: chemical_review
            .then_some(crate::bridge::review::CHEMICAL_REVIEW_RUBRIC_VERSION),
        chemical_review_judge_id: chemical_review.then_some("renkin-deterministic"),
        private_stock_policy_sha256: None,
    };

    Ok(AuditRouteReport {
        schema_version: 1,
        source_format,
        audit_manifest: manifest,
        summary,
        chemical_review: chemical_review.then(|| {
            reports
                .iter()
                .map(crate::bridge::review::review_report)
                .collect()
        }),
        private_stock: None,
        route_interchange: None,
        route_interchange_v2: None,
        route_metrics: None,
        route_metrics_sidecar: None,
        input_artifact: None,
        audit_ranking: None,
        weighted_ranking: None,
        mechanistic_evidence: None,
        evidence_chain: None,
        route_source_versions,
        route_source_ids,
        route_original_node_ids,
        route_documents,
        routes: reports,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RENKIN_FIXTURE: &str = r#"{
        "target": "CCOC(=O)c1ccccc1",
        "routes": [{
            "steps": [{
                "target": "CCOC(=O)c1ccccc1",
                "precursors": ["CCO", "O=C(O)c1ccccc1"],
                "template_id": "t1"
            }],
            "building_blocks": ["CCO", "O=C(O)c1ccccc1"]
        }]
    }"#;

    #[test]
    fn renkin_fixture_audits_as_partial_without_stock() {
        let rules: Vec<RetroRule> = Vec::new();
        let report =
            build_audit_route_report(RENKIN_FIXTURE, "auto", None, &rules).expect("audits");
        assert_eq!(report.summary.routes_total, 1);
        assert_eq!(report.summary.partial, 1);
        assert_eq!(report.audit_manifest.source_format, "renkin");
        assert!(report.audit_manifest.stock_sha256.is_none());
        assert!(report.chemical_review.is_none());
        assert!(
            report
                .audit_manifest
                .chemical_review_rubric_version
                .is_none()
        );
    }

    #[test]
    fn chemical_review_is_opt_in_and_marks_missing_evidence_honestly() {
        let rules: Vec<RetroRule> = Vec::new();
        let report = build_audit_route_report_with_options(
            RENKIN_FIXTURE,
            "auto",
            None,
            &rules,
            AuditPolicy::Standard,
            true,
        )
        .expect("audits");
        let review = &report.chemical_review.as_ref().expect("review")[0];
        assert_eq!(review.rubric_version, 1);
        assert_eq!(review.judge_id, "renkin-deterministic");
        assert_eq!(
            review.status,
            crate::bridge::review::ReviewStatus::NotEvaluable
        );
        assert_eq!(
            report.audit_manifest.chemical_review_rubric_version,
            Some(1)
        );
        assert_eq!(
            report.audit_manifest.chemical_review_judge_id,
            Some("renkin-deterministic")
        );
        assert!(
            review
                .findings
                .iter()
                .any(|f| f.code == "condition_evidence_not_provided")
        );
    }

    #[test]
    fn unsupported_format_is_rejected() {
        let rules: Vec<RetroRule> = Vec::new();
        let err = build_audit_route_report(RENKIN_FIXTURE, "bogus", None, &rules).unwrap_err();
        assert!(err.to_string().contains("unsupported --format"));
    }

    #[test]
    fn ambiguous_input_is_rejected_not_guessed() {
        let rules: Vec<RetroRule> = Vec::new();
        let err = build_audit_route_report("{}", "auto", None, &rules).unwrap_err();
        assert!(err.to_string().contains("could not identify"));
    }

    #[test]
    fn parse_stock_text_skips_comments_and_blanks() {
        let stock = parse_stock_text("# comment\nCCO ethanol\n\nO=C(O)c1ccccc1 benzoic\n");
        assert_eq!(stock.len(), 2);
    }

    #[test]
    fn audit_text_input_limits_reject_oversized_route_and_stock() {
        let oversized_route = "x".repeat(MAX_AUDIT_ROUTE_TEXT_BYTES + 1);
        let err = validate_audit_text_inputs(&oversized_route, "").unwrap_err();
        assert!(err.to_string().contains("audit route input"));

        let err = build_audit_route_report(&oversized_route, "auto", None, &[]).unwrap_err();
        assert!(err.to_string().contains("audit route input"));

        let oversized_stock = "x".repeat(MAX_AUDIT_STOCK_TEXT_BYTES + 1);
        let err = validate_audit_text_inputs("{}", &oversized_stock).unwrap_err();
        assert!(err.to_string().contains("audit stock input"));
    }

    #[test]
    fn audit_text_input_limits_reject_oversized_stock_line() {
        let stock = format!("{}\n", "C".repeat(MAX_AUDIT_STOCK_LINE_BYTES + 1));
        let err = validate_audit_text_inputs("{}", &stock).unwrap_err();
        assert!(err.to_string().contains("audit stock line"));
    }

    #[test]
    fn audit_text_input_limits_accept_declared_inclusive_boundaries() {
        let route = "x".repeat(MAX_AUDIT_ROUTE_TEXT_BYTES);
        validate_audit_text_inputs(&route, "").expect("route byte maximum is inclusive");

        let stock = format!("{}\n", "C".repeat(MAX_AUDIT_STOCK_LINE_BYTES));
        validate_audit_text_inputs("{}", &stock).expect("stock line maximum is inclusive");
    }

    #[test]
    fn audit_json_structure_limits_ignore_brackets_in_strings() {
        validate_json_structure(r#"{"text":"[[[["}"#).expect("string content is safe");
    }

    #[test]
    fn audit_json_structure_limits_reject_depth_and_token_storms() {
        let at_depth_limit = format!(
            "{}{}",
            "[".repeat(MAX_AUDIT_JSON_DEPTH),
            "]".repeat(MAX_AUDIT_JSON_DEPTH)
        );
        validate_json_structure(&at_depth_limit).expect("JSON depth maximum is inclusive");

        let at_token_limit = "[]".repeat(MAX_AUDIT_JSON_TOKENS / 2);
        validate_json_structure(&at_token_limit).expect("JSON token maximum is inclusive");

        let deeply_nested = "[".repeat(MAX_AUDIT_JSON_DEPTH + 1);
        let err = validate_json_structure(&deeply_nested).unwrap_err();
        assert!(err.to_string().contains("nesting"));

        let token_storm = "[]".repeat((MAX_AUDIT_JSON_TOKENS / 2) + 1);
        let err = validate_json_structure(&token_storm).unwrap_err();
        assert!(err.to_string().contains("tokens"));
    }

    fn load_synplanner_fixture(name: &str) -> String {
        let path = format!(
            "{}/tests/fixtures/synplanner/v1.6.0/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    #[test]
    fn synplanner_public_export_results_auto_detect_and_audit() {
        let content = load_synplanner_fixture("real_planning_export.results.json");
        let rules: Vec<RetroRule> = Vec::new();
        for format in ["auto", "synplanner"] {
            let mut report =
                build_audit_route_report(&content, format, None, &rules).expect("audits");
            assert_eq!(report.audit_manifest.source_format, "synplanner");
            assert_eq!(report.summary.routes_total, 2);
            assert!(report.routes.iter().all(|r| r.route_tree_parseable));
            report.attach_interchange();
            let ids: Vec<Option<String>> = report
                .route_interchange
                .as_ref()
                .expect("interchange")
                .iter()
                .map(|route| route.source_route_id.clone())
                .collect();
            assert_eq!(
                ids,
                vec![
                    Some("CC(=O)Oc1ccccc1C(=O)O#0".to_owned()),
                    Some("CC(=O)Oc1ccccc1C(=O)O#1".to_owned()),
                ]
            );
        }
    }

    #[test]
    fn synplanner_public_export_detection_is_disjoint_from_other_shapes() {
        let export: serde_json::Value = serde_json::from_str(
            r#"{"CCO": [{"type": "mol", "smiles": "CCO", "in_stock": true}]}"#,
        )
        .unwrap();
        let route_ids: serde_json::Value =
            serde_json::from_str(r#"{"1": {"type": "mol", "smiles": "CCO", "in_stock": true}}"#)
                .unwrap();
        let renkin: serde_json::Value =
            serde_json::from_str(r#"{"target": "CCO", "routes": []}"#).unwrap();
        assert!(matches!(
            detect_audit_route_format(&export).unwrap(),
            AuditRouteFormat::SynPlannerExport
        ));
        assert!(matches!(
            detect_audit_route_format(&route_ids).unwrap(),
            AuditRouteFormat::SynPlanner
        ));
        assert!(matches!(
            detect_audit_route_format(&renkin).unwrap(),
            AuditRouteFormat::Renkin
        ));
    }

    #[test]
    fn synplanner_real_fixture_auto_detects_and_audits() {
        let content = load_synplanner_fixture("real_planning_route_2step.json");
        let rules: Vec<RetroRule> = Vec::new();
        let mut report = build_audit_route_report(&content, "auto", None, &rules).expect("audits");
        assert_eq!(report.audit_manifest.source_format, "synplanner");
        assert!(report.audit_manifest.source_version.is_none());
        assert_eq!(report.summary.routes_total, 1);
        report.attach_interchange();
        let interchange = &report.route_interchange.as_ref().expect("interchange")[0];
        assert_eq!(interchange.source_tool, "synplanner");
        assert_eq!(interchange.source_route_id.as_deref(), Some("33"));
        assert_eq!(interchange.steps.len(), 2);
        assert!(
            interchange
                .steps
                .iter()
                .all(|step| step.reaction_provenance.reaction_evidence.is_some())
        );
    }

    #[test]
    fn synplanner_real_fixture_reports_map_and_boundary_receipts_without_status_change() {
        let content = load_synplanner_fixture("real_planning_route_2step.json");
        let rules: Vec<RetroRule> = Vec::new();
        let report =
            build_audit_route_report(&content, "synplanner", None, &rules).expect("audits");
        let route = &report.routes[0];
        // No configured stock keeps the established route verdict partial;
        // mapping diagnostics are evidence only and must not harden it.
        assert_eq!(route.status, crate::bridge::audit::AuditStatus::Partial);
        assert_eq!(route.steps.len(), 2);
        assert!(route.steps.iter().all(|step| {
            step.atom_mapping.status == crate::bridge::atom_mapping::AtomMappingStatus::Valid
                && step.atom_mapping.reasons.is_empty()
        }));
        assert_eq!(
            route.steps[1].atom_mapping.producer_consumer,
            Some(
                crate::bridge::atom_mapping::ProducerConsumerMappingReceipt {
                    consumer_step_index: 0,
                    status: crate::bridge::atom_mapping::AtomMappingStatus::Valid,
                    reasons: vec![],
                }
            )
        );
        assert!(route.steps[0].atom_mapping.producer_consumer.is_none());
    }

    #[test]
    fn synplanner_full_fields_fixture_retains_original_tree_node_id() {
        let content = load_synplanner_fixture("route_3_full_fields.json");
        let rules: Vec<RetroRule> = Vec::new();
        let mut report =
            build_audit_route_report(&content, "synplanner", None, &rules).expect("audits");
        report.attach_interchange();
        let interchange = &report.route_interchange.as_ref().expect("interchange")[0];
        assert_eq!(interchange.source_route_id.as_deref(), Some("7"));
        assert_eq!(interchange.steps.len(), 1);
        assert_eq!(interchange.steps[0].original_node_id.as_deref(), Some("42"));
    }

    #[test]
    fn explicit_v2_interchange_exports_the_normalized_tree() {
        let mut report =
            build_audit_route_report(RENKIN_FIXTURE, "renkin", None, &[]).expect("audits");
        report.attach_interchange_v2().expect("exports v2");
        let interchange = &report
            .route_interchange_v2
            .as_ref()
            .expect("v2 interchange")[0];
        assert_eq!(interchange.schema_version, 2);
        assert_eq!(
            interchange.root.canonical_smiles,
            report.routes[0].steps[0].target
        );
        assert_eq!(interchange.root.children.len(), 2);
        assert!(interchange.root.canonical_node_id.ends_with(":node:root"));
    }

    #[test]
    fn synplanner_explicit_format_matches_auto_detected_result() {
        let content = load_synplanner_fixture("route_3_full_fields.json");
        let rules: Vec<RetroRule> = Vec::new();
        let auto = build_audit_route_report(&content, "auto", None, &rules).expect("auto audits");
        let explicit = build_audit_route_report(&content, "synplanner", None, &rules)
            .expect("explicit format audits");
        assert_eq!(auto.audit_manifest.source_format, "synplanner");
        assert_eq!(
            auto.routes[0].normalized_route_sha256,
            explicit.routes[0].normalized_route_sha256
        );
    }

    #[test]
    fn synplanner_detection_does_not_collide_with_renkin_shape() {
        // RENKIN's own {"target": ..., "routes": [...]} object must never be
        // misdetected as a SynPlanner {route_id: RouteNode} export, and vice
        // versa -- looks_like_synplanner_export requires every key to parse
        // as an integer, which "target"/"routes" never do.
        let rules: Vec<RetroRule> = Vec::new();
        let report =
            build_audit_route_report(RENKIN_FIXTURE, "auto", None, &rules).expect("audits");
        assert_eq!(report.audit_manifest.source_format, "renkin");
    }

    #[test]
    fn renkin_step_with_graph_based_rule_reaches_forward_validation_pass() {
        // Regression for docs/design/retro-rule-precision-gaps-v0.md #5:
        // route_from_audit_input used to hardcode `rule: String::new()`,
        // silently dropping the JSON's own "rule" field -- so
        // declared_forward_smirks("", ...) always returned None and every
        // graph-based-rule step audited via the CLI/WASM route-JSON path
        // (as opposed to a route built in-process by find_routes) could
        // never reach forward_validation: pass, even after
        // declared_forward_smirks itself was implemented and unit-tested.
        let fixture = r#"{
            "target": "CC(=O)Oc1ccccc1C(=O)O",
            "routes": [{
                "steps": [{
                    "rule": "ester_cleavage",
                    "target": "CC(=O)Oc1ccccc1C(=O)O",
                    "precursors": ["CC(=O)O", "Oc1ccccc1C(=O)O"],
                    "template_id": "rule:ester_cleavage"
                }],
                "building_blocks": ["CC(=O)O", "Oc1ccccc1C(=O)O"]
            }]
        }"#;
        let rules: Vec<RetroRule> = Vec::new();
        let report = build_audit_route_report(fixture, "renkin", None, &rules).expect("audits");
        assert_eq!(
            report.routes[0].steps[0].forward_validation.status,
            crate::bridge::audit::CheckStatus::Pass,
            "{:?}",
            report.routes[0].steps[0].forward_validation
        );
        assert_eq!(
            report.routes[0].steps[0].forward_validation.evidence_basis,
            Some(crate::bridge::forward::EvidenceBasis::DerivedGraphRuleRoundtrip),
            "a graph-based rule's real pass must report the round-trip basis, not the declared-template one: {:?}",
            report.routes[0].steps[0].forward_validation
        );
    }

    #[test]
    fn renkin_step_with_graph_based_rule_but_wrong_precursors_is_not_evaluable_not_fail() {
        // A fabricated step claiming ester_cleavage produced a precursor set
        // ester_cleavage never actually produces for this target.
        // declared_forward_smirks correctly returns None (it never fabricates
        // a "close enough" match -- see chem_env's own
        // declared_forward_smirks_returns_none_for_a_precursor_set_that_was_never_produced),
        // so this must fall through to not_evaluable, the same honest
        // "can't confirm" verdict a step with no reaction evidence at all
        // gets -- never a false `fail`, which would wrongly imply the route
        // itself is chemically broken.
        let fixture = r#"{
            "target": "CC(=O)Oc1ccccc1C(=O)O",
            "routes": [{
                "steps": [{
                    "rule": "ester_cleavage",
                    "target": "CC(=O)Oc1ccccc1C(=O)O",
                    "precursors": ["C", "O"],
                    "template_id": "rule:ester_cleavage"
                }],
                "building_blocks": ["C", "O"]
            }]
        }"#;
        let rules: Vec<RetroRule> = Vec::new();
        let report = build_audit_route_report(fixture, "renkin", None, &rules).expect("audits");
        assert_eq!(
            report.routes[0].steps[0].forward_validation.status,
            crate::bridge::audit::CheckStatus::NotEvaluable,
            "{:?}",
            report.routes[0].steps[0].forward_validation
        );
        // No SMIRKS was ever resolved for this step (declared_forward_smirks
        // returned None, and the corpus fallback finds nothing either) -- an
        // evidence_basis here would assert something untrue about this row,
        // so it must stay None, not silently default to declared_rule_template.
        assert_eq!(
            report.routes[0].steps[0].forward_validation.evidence_basis, None,
            "{:?}",
            report.routes[0].steps[0].forward_validation
        );
    }

    #[test]
    fn synplanner_detection_requires_every_key_to_parse_as_an_integer() {
        let mixed_keys = r#"{"1": {"type": "mol", "smiles": "CCO", "in_stock": true}, "route_a": {"type": "mol", "smiles": "CCO", "in_stock": true}}"#;
        let value: serde_json::Value = serde_json::from_str(mixed_keys).unwrap();
        let map = value.as_object().unwrap();
        assert!(!looks_like_synplanner_export(map));
    }
}
