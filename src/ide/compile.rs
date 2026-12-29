//! Deterministic in-memory compilation & confinement preview (spec Section 4.1E).

use crate::{
    backends::{
        wasm::{
            self, DOM_VOCAB_ABI_VERSION, LayoutManifestNode, WFRM_ABI_VERSION, WIR_VERSION,
            WasmEmitOptions,
        },
        web,
    },
    check::{ContractOptions, Policy},
    flow_contract::{self, Contract},
    ide::{
        cache::AnalysisCache, diagnostics::collect_layout_slots, snapshot::WorkspaceSnapshot,
        types::IdeError,
    },
    language::modules,
    providers::neutral::fetch_profile::{Execution, Status as FetchProfileStatus},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Compilation target supported by [`compile_summary`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompileTarget {
    #[default]
    Wasm,
    Web,
}

impl CompileTarget {
    pub fn parse(raw: &str) -> Result<Self, IdeError> {
        match raw {
            "wasm" => Ok(Self::Wasm),
            "web" => Ok(Self::Web),
            _ => Err(IdeError::new(
                "INVALID_TARGET",
                format!("unknown compile target `{raw}`; expected `wasm` or `web`"),
            )),
        }
    }
}

/// Confinement eligibility projection from `fetch_profile`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchProfileSummary {
    pub scope: String,
    pub status: String,
    pub ses_required: bool,
    pub reasons: Vec<String>,
    pub assumptions: Vec<String>,
    pub claim_summary: String,
}

/// Deterministic in-memory compile preview returned by [`compile_summary`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileSummary {
    pub target: CompileTarget,
    pub profile: String,
    pub per_actor_isolation: bool,
    pub actors: Vec<String>,
    pub headless_actors: Vec<String>,
    pub layout_slots: Vec<String>,
    pub relay_edge_count: usize,
    pub relay_store_write_grants: usize,
    pub relay_store_read_grants: usize,
    pub relay_invalidation_edges: usize,
    pub bundle_bytes: BTreeMap<String, usize>,
    pub total_bundle_bytes: usize,
    pub wir_version: Option<u32>,
    pub wfrm_abi_version: u32,
    pub dom_vocab_abi_version: u32,
    pub runtime_profile: String,
    pub flow_contract_status: String,
    pub flow_contract_identity: String,
    pub fetch_profile: FetchProfileSummary,
}

/// Runs a deterministic, zero-IO, in-memory compile check and summarizes the
/// emitted actors, layout slots, relay edges, bundle byte breakdown, ABI
/// versions, and `fetch_profile` confinement eligibility.
pub fn compile_summary(
    snapshot: &WorkspaceSnapshot,
    _cache: &mut AnalysisCache,
    target: CompileTarget,
    per_actor_isolation: bool,
) -> Result<CompileSummary, IdeError> {
    let entry = snapshot
        .resolved_entry()
        .ok_or_else(|| IdeError::new("ENTRY_MISSING", "no entrypoint found in workspace"))?;
    let policy_raw = snapshot
        .effective_policy()
        .ok_or_else(|| IdeError::new("POLICY_MISSING", "policy JSON is required"))?;
    let policy = Policy::from_json(policy_raw).map_err(|d| IdeError::new(d.code, d.message))?;
    let contract: Option<Contract> = match snapshot.effective_flow_contract() {
        Some(raw) => Some(
            flow_contract::parse(raw).map_err(|e| IdeError::new(e.code.name(), e.to_string()))?,
        ),
        None => None,
    };

    let wodget_sources = snapshot.effective_source_files();
    let profile = snapshot.profile();
    let profile_str = match profile {
        web::profile::Profile::Legacy => "web-legacy",
        web::profile::Profile::Uix1 => "web-uix-1",
    };

    snapshot.limits().run(|| {
        let linked = modules::link(&entry, &wodget_sources)
            .map_err(|d| IdeError::new(d.code, d.message))?;
        let checked = match &contract {
            Some(c) => linked
                .check_profile_with_contract(&policy, profile, ContractOptions::new(c))
                .map_err(|f| IdeError::new(f.diagnostic.code, f.diagnostic.message))?,
            None => linked
                .check_profile(&policy, profile)
                .map_err(|d| IdeError::new(d.code, d.message))?,
        };

        let headless_actors: Vec<String> = checked
            .program
            .actors
            .iter()
            .filter(|a| a.headless)
            .map(|a| a.name.clone())
            .collect();
        let flow_contract_status = checked
            .flow_contract()
            .status
            .map_or("violated", |s| s.name())
            .to_owned();
        let flow_contract_identity = checked.flow_contract_identity().to_owned();

        match target {
            CompileTarget::Wasm => {
                let options = WasmEmitOptions {
                    per_actor_isolation,
                    ..WasmEmitOptions::default()
                };
                let bundle = wasm::emit_wasm_linked_checked(&linked, &checked, Some(&policy), &options)
                    .map_err(|d| IdeError::new(d.code, d.message))?;
                let manifest = &bundle.manifest;

                let mut slot_set = BTreeSet::new();
                collect_manifest_slots(&manifest.layout_tree, &mut slot_set);
                for s in &manifest.surfaces {
                    slot_set.insert(s.slot_id.clone());
                }

                let (relay_edge_count, writes, reads, invs) = match &manifest.relays {
                    Some(relays) => (
                        relays.flow_graph_relays.len(),
                        relays.approved_writes.len(),
                        relays.approved_reads.len(),
                        relays.approved_invalidations.len(),
                    ),
                    None => (0, 0, 0, 0),
                };

                let mut bundle_bytes: BTreeMap<String, usize> = manifest
                    .artifacts
                    .iter()
                    .map(|(k, v)| (k.clone(), v.bytes))
                    .collect();
                bundle_bytes.insert("manifest.json".into(), bundle.manifest_json.len());
                let total_bundle_bytes: usize = bundle_bytes.values().sum();

                let fp = &manifest.fetch_profile;
                let status_str = match fp.status {
                    FetchProfileStatus::ApplicableConditional => "applicable_conditional",
                    FetchProfileStatus::Ineligible => "ineligible",
                    FetchProfileStatus::Incomplete => "incomplete",
                };
                let reasons: Vec<String> = fp
                    .reasons
                    .iter()
                    .map(|r| serde_json::to_string(r).unwrap_or_default().trim_matches('"').to_owned())
                    .collect();

                Ok(CompileSummary {
                    target,
                    profile: profile_str.to_owned(),
                    per_actor_isolation,
                    actors: manifest.actor_names.clone(),
                    headless_actors,
                    layout_slots: slot_set.into_iter().collect(),
                    relay_edge_count,
                    relay_store_write_grants: writes,
                    relay_store_read_grants: reads,
                    relay_invalidation_edges: invs,
                    bundle_bytes,
                    total_bundle_bytes,
                    wir_version: Some(manifest.wir_version),
                    wfrm_abi_version: manifest.wfrm_abi_version.unwrap_or(WFRM_ABI_VERSION),
                    dom_vocab_abi_version: manifest
                        .dom_vocab_abi_version
                        .unwrap_or(DOM_VOCAB_ABI_VERSION),
                    runtime_profile: manifest.runtime_profile.clone(),
                    flow_contract_status,
                    flow_contract_identity,
                    fetch_profile: FetchProfileSummary {
                        scope: fp.scope.clone(),
                        status: status_str.to_owned(),
                        ses_required: fp.ses_required,
                        reasons,
                        assumptions: fp.assumptions.clone(),
                        claim_summary: fp.claim_summary.clone(),
                    },
                })
            }
            CompileTarget::Web => {
                let artifacts = linked.emit_checked_at(&checked, false, &web::ApplicationBase::default());
                let actors: Vec<String> = checked
                    .program
                    .actors
                    .iter()
                    .map(|a| a.name.clone())
                    .collect();
                let mut raw_slots = Vec::new();
                collect_layout_slots(&checked.program.layout_nodes, &mut raw_slots);
                let mut slot_set: BTreeSet<String> = raw_slots.into_iter().map(|(n, _)| n).collect();
                for a in &checked.program.actors {
                    for s in &a.surfaces {
                        slot_set.insert(s.slot.clone());
                    }
                }
                let bundle_bytes: BTreeMap<String, usize> = artifacts
                    .files
                    .iter()
                    .map(|(k, v)| (k.clone(), v.len()))
                    .collect();
                let total_bundle_bytes: usize = bundle_bytes.values().sum();

                // Estimate cross-actor store relay count deterministically.
                let mut relay_edge_count = 0usize;
                for writer in &checked.program.actors {
                    let written_stores: BTreeSet<&str> = writer
                        .uses
                        .iter()
                        .filter_map(|cap| policy.capabilities.get(cap).map(|c| c.store.as_str()))
                        .collect();
                    for reader in &checked.program.actors {
                        if reader.name == writer.name {
                            continue;
                        }
                        for store in &reader.reads {
                            if written_stores.contains(store.as_str()) {
                                relay_edge_count += 1;
                            }
                        }
                    }
                }

                let has_legacy = checked.deployment.operations.values().any(|b| {
                    matches!(
                        b.transport,
                        crate::providers::Transport::Json
                            | crate::providers::Transport::Ndjson
                            | crate::providers::Transport::Wire
                    )
                });
                let reasons = if has_legacy {
                    vec!["legacy_transport".to_owned()]
                } else {
                    Vec::new()
                };
                let status = if reasons.is_empty() {
                    "applicable_conditional"
                } else {
                    "ineligible"
                };

                Ok(CompileSummary {
                    target,
                    profile: profile_str.to_owned(),
                    per_actor_isolation: false,
                    actors,
                    headless_actors,
                    layout_slots: slot_set.into_iter().collect(),
                    relay_edge_count,
                    relay_store_write_grants: 0,
                    relay_store_read_grants: 0,
                    relay_invalidation_edges: 0,
                    bundle_bytes,
                    total_bundle_bytes,
                    wir_version: Some(WIR_VERSION),
                    wfrm_abi_version: WFRM_ABI_VERSION,
                    dom_vocab_abi_version: DOM_VOCAB_ABI_VERSION,
                    runtime_profile: "web-ses".into(),
                    flow_contract_status,
                    flow_contract_identity,
                    fetch_profile: FetchProfileSummary {
                        scope: Execution::EmbedSes.scope().to_owned(),
                        status: status.to_owned(),
                        ses_required: true,
                        reasons,
                        assumptions: crate::providers::neutral::fetch_profile::SES_ASSUMPTIONS
                            .iter()
                            .map(|s| (*s).to_owned())
                            .collect(),
                        claim_summary: "Web SES bundle; conditional on F-A1..F-A6 when no legacy transports or trusted providers are present.".into(),
                    },
                })
            }
        }
    })
}

fn collect_manifest_slots(nodes: &[LayoutManifestNode], out: &mut BTreeSet<String>) {
    for node in nodes {
        match node {
            LayoutManifestNode::Slot { slot_id } => {
                out.insert(slot_id.clone());
            }
            LayoutManifestNode::Element { children, .. } => collect_manifest_slots(children, out),
            LayoutManifestNode::Text { .. } => {}
        }
    }
}
