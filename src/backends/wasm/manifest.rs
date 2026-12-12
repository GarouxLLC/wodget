//! Deterministic WASM bundle manifest, broker policy derivation, and
//! flow-contract / capability metadata.

use crate::{
    Diagnostic,
    ast::OperationKind,
    backends::wasm::{dom_shell::DomShellFeatures, ir_encode::WIR_VERSION},
    backends::web::{ApplicationBase, navigation, profile::Profile},
    check::{Checked, Policy},
    providers::{
        Transport,
        neutral::{
            abi::Trust,
            fetch_profile::{Execution, WasmClassification, classify_wasm_trusts},
        },
    },
};
use fetch_boundary_checked::{
    dispatch::{FieldRule, Plan},
    effect_plan::{Effect, Grant, Policy as BrokerPolicy, Verdict, check_plan},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Schema version for `manifest.json` emitted by the first-class WASM backend.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

pub const ORIGIN_SAME: usize = 1;
pub const ACTOR_DEFAULT: usize = 1;

pub const CHANNEL_PATH: u8 = 0;
pub const CHANNEL_QUERY: u8 = 1;
pub const CHANNEL_HEADER: u8 = 2;

pub const METHOD_GET: u8 = 0;
pub const METHOD_POST: u8 = 1;
pub const METHOD_PUT: u8 = 2;
pub const METHOD_PATCH: u8 = 3;
pub const METHOD_DELETE: u8 = 4;

pub const KIND_QUERY: u8 = 0;
pub const KIND_MUTATION: u8 = 1;

/// Byte length and lowercase hex SHA-256 digest of a single emitted artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDigest {
    pub bytes: usize,
    pub sha256: String,
}

/// Relative URLs/paths to the WASM runtime modules and app artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeRefs {
    pub actor_wasm: String,
    pub broker_wasm: String,
    pub wir: String,
    pub css: String,
    pub dom_shell: String,
}

/// Flow-contract check status and canonical identity recorded in `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowContractManifest {
    pub schema_version: u32,
    pub contract_identity: String,
    pub status: String,
    pub rule_count: usize,
}

/// Declared or approved capability binding entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityBindingEntry {
    pub binding: String,
    pub operations: Vec<String>,
    pub trust: String,
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_imports: Vec<String>,
}

/// Declared and approved capability bindings for a WASM bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityManifest {
    pub declared: Vec<CapabilityBindingEntry>,
    pub approved: Vec<CapabilityBindingEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireGrant {
    pub actor: usize,
    pub capability: usize,
    pub binding: usize,
    pub export: usize,
    pub plan: usize,
    pub kind: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireFieldRule {
    pub name: usize,
    pub channel: u8,
    pub max_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WirePlan {
    pub origin: usize,
    pub method: u8,
    pub credentials: u8,
    pub request_bytes: usize,
    pub fields: Vec<WireFieldRule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteRule {
    pub slot: usize,
    pub binding: String,
    pub path: String,
    pub method: String,
    pub method_code: u8,
    pub kind: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ndjson: bool,
    pub operations: Vec<String>,
    pub request_bytes: usize,
    pub grant: WireGrant,
    pub plan: WirePlan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostOpConfig {
    pub adapter: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<serde_json::Value>,
}

/// Complete deterministic manifest emitted as `manifest.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WasmManifest {
    pub schema_version: u32,
    pub target: String,
    pub profile: String,
    pub title: String,
    pub layout: String,
    pub base_path: String,
    pub actor_count: usize,
    pub wir_version: u32,
    pub runtime_profile: String,
    pub needs_doc_engine: bool,
    pub dom_shell_features: DomShellFeatures,
    pub ses_required: bool,
    pub artifacts: BTreeMap<String, ArtifactDigest>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assets: BTreeMap<String, crate::assets::bundle::AssetEntry>,
    pub runtime: RuntimeRefs,
    pub fetch_profile: WasmClassification,
    pub flow_contract: FlowContractManifest,
    pub capabilities: CapabilityManifest,
    pub op_to_slot: BTreeMap<String, usize>,
    pub op_to_binding: BTreeMap<String, String>,
    pub routes: Vec<RouteRule>,
    pub host_ops: BTreeMap<String, HostOpConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub navigation_routes: Vec<navigation::Plan>,
}

/// Derived broker configuration and verified effect plans for a checked program.
pub struct DerivedBroker {
    pub policy: BrokerPolicy,
    pub plans: Vec<Plan>,
    pub op_to_slot: BTreeMap<String, usize>,
    pub op_to_binding: BTreeMap<String, String>,
    pub routes: Vec<RouteRule>,
    pub host_ops: BTreeMap<String, HostOpConfig>,
    pub capabilities: CapabilityManifest,
}

struct GroupedRoute {
    binding: String,
    method_code: u8,
    kind_code: u8,
    is_ndjson: bool,
    request_bytes: usize,
    query_params: usize,
    ops: BTreeSet<String>,
}

fn http_method_name(code: u8) -> &'static str {
    match code {
        METHOD_GET => "GET",
        METHOD_POST => "POST",
        METHOD_PUT => "PUT",
        METHOD_PATCH => "PATCH",
        METHOD_DELETE => "DELETE",
        _ => "POST",
    }
}

fn parse_method_code(method: &str) -> u8 {
    match method.to_ascii_uppercase().as_str() {
        "GET" => METHOD_GET,
        "POST" => METHOD_POST,
        "PUT" => METHOD_PUT,
        "PATCH" => METHOD_PATCH,
        "DELETE" => METHOD_DELETE,
        _ => METHOD_POST,
    }
}

fn op_kind_str(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::Query => "query",
        OperationKind::Mutation => "mutation",
        OperationKind::Stream => "stream",
        OperationKind::View => "view",
    }
}

fn transport_str(transport: &Transport) -> &'static str {
    match transport {
        Transport::Neutral => "neutral",
        Transport::Wire => "wire",
        Transport::Host => "host",
        Transport::Json => "json",
        Transport::Ndjson => "ndjson",
    }
}

fn profile_str(checked: &Checked<'_>) -> &'static str {
    match checked.features.profile {
        Profile::Legacy => "web-legacy",
        Profile::Uix1 => "web-uix-1",
    }
}

/// Derives and verifies the closed `fetch-boundary-checked` policy, plans,
/// routes, host ops, and capability manifest for a checked Wodget program.
pub fn derive_broker(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
) -> Result<DerivedBroker, Diagnostic> {
    let mut grouped: BTreeMap<(String, String, String), GroupedRoute> = BTreeMap::new();
    let mut host_ops: BTreeMap<String, HostOpConfig> = BTreeMap::new();
    let mut op_to_binding: BTreeMap<String, String> = BTreeMap::new();
    let mut binding_ops: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();

    for (op_name, binding) in &checked.deployment.operations {
        let op_kind = checked
            .authority
            .operations
            .get(op_name)
            .map_or(OperationKind::Query, |op| op.kind);

        let binding_name = if binding.transport == Transport::Neutral {
            binding
                .configuration
                .as_ref()
                .and_then(|c| c.get("binding"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| op_name.clone())
        } else {
            policy
                .and_then(|p| p.operations.get(op_name))
                .map(|op| op.binding.clone())
                .unwrap_or_else(|| op_name.clone())
        };

        op_to_binding.insert(op_name.clone(), binding_name.clone());
        binding_ops
            .entry(binding_name.clone())
            .or_insert_with(|| {
                (
                    transport_str(&binding.transport).to_owned(),
                    BTreeSet::new(),
                )
            })
            .1
            .insert(op_name.clone());

        if binding.transport == Transport::Host {
            if let Some(adapter) = &binding.adapter {
                host_ops.insert(
                    op_name.clone(),
                    HostOpConfig {
                        adapter: adapter.clone(),
                        kind: op_kind_str(op_kind).to_owned(),
                        configuration: binding.configuration.clone(),
                    },
                );
            }
            continue;
        }

        if !matches!(
            binding.transport,
            Transport::Json | Transport::Ndjson | Transport::Wire
        ) {
            continue;
        }

        let method_code = match binding.transport {
            Transport::Json | Transport::Ndjson => METHOD_POST,
            Transport::Wire => binding
                .configuration
                .as_ref()
                .and_then(|c| c.get("method"))
                .and_then(|v| v.as_str())
                .map_or(METHOD_GET, parse_method_code),
            _ => continue,
        };
        let kind_code = match op_kind {
            OperationKind::Mutation => KIND_MUTATION,
            _ => KIND_QUERY,
        };
        let request_bytes = if binding.transport == Transport::Wire {
            binding
                .configuration
                .as_ref()
                .and_then(|c| c.get("request_bytes"))
                .and_then(|v| v.as_u64())
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(65_536)
        } else if binding.path.starts_with("/site-api/") {
            524_288
        } else {
            65_536
        };
        let query_params = if binding.transport == Transport::Wire {
            binding
                .configuration
                .as_ref()
                .and_then(|c| c.get("parameters"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|p| p.get("location").and_then(|l| l.as_str()) == Some("query"))
                        .count()
                })
                .unwrap_or(0)
        } else {
            0
        };

        let method_str = http_method_name(method_code).to_owned();
        let is_ndjson = binding.transport == Transport::Ndjson || op_kind == OperationKind::Stream;
        let key = (binding_name.clone(), method_str, binding.path.clone());
        let entry = grouped.entry(key).or_insert_with(|| GroupedRoute {
            binding: binding_name,
            method_code,
            kind_code,
            is_ndjson,
            request_bytes,
            query_params,
            ops: BTreeSet::new(),
        });
        if kind_code == KIND_MUTATION {
            entry.kind_code = KIND_MUTATION;
        }
        if is_ndjson {
            entry.is_ndjson = true;
        }
        if request_bytes > entry.request_bytes {
            entry.request_bytes = request_bytes;
        }
        if query_params > entry.query_params {
            entry.query_params = query_params;
        }
        entry.ops.insert(op_name.clone());
    }

    let mut declared = Vec::new();
    let mut approved = Vec::new();
    let mut plans = Vec::new();
    let mut routes = Vec::new();
    let mut op_to_slot = BTreeMap::new();

    for (slot, ((_, method_str, path), group)) in grouped.into_iter().enumerate() {
        let grant = Grant {
            actor: ACTOR_DEFAULT,
            capability: 100 + slot,
            binding: 1000 + slot,
            export: 2000 + slot,
            plan: slot,
            kind: group.kind_code,
        };
        declared.push(grant);
        approved.push(grant);

        let mut fields = Vec::new();
        let mut wire_fields = Vec::new();
        let mut field_id = 0usize;
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let dynamic_seg = seg.starts_with(':') || (seg.starts_with('{') && seg.ends_with('}'));
            let max_bytes = if dynamic_seg { 256 } else { seg.len().max(64) };
            let fixed = (!dynamic_seg).then(|| seg.to_owned());
            fields.push(FieldRule {
                name: field_id,
                channel: CHANNEL_PATH,
                max_bytes,
                fixed: fixed.as_ref().map(|s| s.as_bytes().to_vec()),
            });
            wire_fields.push(WireFieldRule {
                name: field_id,
                channel: CHANNEL_PATH,
                max_bytes,
                fixed,
            });
            field_id += 1;
        }
        for _ in 0..group.query_params {
            fields.push(FieldRule {
                name: field_id,
                channel: CHANNEL_QUERY,
                max_bytes: 256,
                fixed: None,
            });
            wire_fields.push(WireFieldRule {
                name: field_id,
                channel: CHANNEL_QUERY,
                max_bytes: 256,
                fixed: None,
            });
            field_id += 1;
        }
        if group.method_code != METHOD_GET {
            fields.push(FieldRule {
                name: field_id,
                channel: CHANNEL_HEADER,
                max_bytes: 64,
                fixed: Some(b"application/json".to_vec()),
            });
            wire_fields.push(WireFieldRule {
                name: field_id,
                channel: CHANNEL_HEADER,
                max_bytes: 64,
                fixed: Some("application/json".to_owned()),
            });
        }

        plans.push(Plan {
            origin: ORIGIN_SAME,
            method: group.method_code,
            credentials: 0,
            request_bytes: group.request_bytes,
            fields,
        });

        for op in &group.ops {
            op_to_slot.insert(op.clone(), slot);
        }

        routes.push(RouteRule {
            slot,
            binding: group.binding,
            path,
            method: method_str,
            method_code: group.method_code,
            kind: if group.is_ndjson {
                "stream".to_owned()
            } else if group.kind_code == KIND_MUTATION {
                "mutation".to_owned()
            } else {
                "query".to_owned()
            },
            ndjson: group.is_ndjson,
            operations: group.ops.into_iter().collect(),
            request_bytes: group.request_bytes,
            grant: WireGrant {
                actor: grant.actor,
                capability: grant.capability,
                binding: grant.binding,
                export: grant.export,
                plan: grant.plan,
                kind: grant.kind,
            },
            plan: WirePlan {
                origin: ORIGIN_SAME,
                method: group.method_code,
                credentials: 0,
                request_bytes: group.request_bytes,
                fields: wire_fields,
            },
        });
    }

    let broker_policy = BrokerPolicy { declared, approved };
    let effects: Vec<Effect> = broker_policy
        .declared
        .iter()
        .enumerate()
        .map(|(slot, &grant)| Effect::Invoke {
            grant,
            declared_slot: slot,
            approved_slot: slot,
        })
        .collect();
    let verdict = check_plan(&broker_policy, &effects, effects.len().saturating_add(16));
    if verdict != Verdict::Accepted {
        return Err(Diagnostic::new(
            "WASM_BROKER_PLAN",
            format!("derived broker policy rejected by verified check_plan: {verdict:?}"),
            0,
            0,
        ));
    }

    // Build declared & approved capability binding manifest.
    let mut cap_entries = Vec::new();
    for (binding_name, (transport, ops)) in binding_ops {
        let mut trust = if transport == "host" {
            "host_builtin".to_owned()
        } else {
            "direct_broker".to_owned()
        };
        let mut source_digest = None;
        let mut binding_digest = None;
        let mut allowed_imports = Vec::new();

        if let Some(neutral) = &checked.neutral
            && let Some(checked_binding) = neutral.bindings.get(&binding_name)
        {
            let manifest = checked_binding.manifest();
            trust = match manifest.trust {
                Trust::TrustedHost => "trusted_host",
                Trust::ConfinedAdapter => "confined_adapter",
                Trust::ConfinedWasm => "confined_wasm",
            }
            .to_owned();
            source_digest = manifest.source_digest.clone();
            binding_digest = Some(checked_binding.digest().to_owned());
            allowed_imports = manifest.allowed_imports.clone();
        }

        cap_entries.push(CapabilityBindingEntry {
            binding: binding_name,
            operations: ops.into_iter().collect(),
            trust,
            transport,
            source_digest,
            binding_digest,
            allowed_imports,
        });
    }

    let capabilities = CapabilityManifest {
        declared: cap_entries.clone(),
        approved: cap_entries,
    };

    Ok(DerivedBroker {
        policy: broker_policy,
        plans,
        op_to_slot,
        op_to_binding,
        routes,
        host_ops,
        capabilities,
    })
}

/// Builds a complete [`WasmManifest`] from a checked program, derived broker
/// configuration, artifact digests, and target options.
pub fn build_manifest(
    checked: &Checked<'_>,
    derived: &DerivedBroker,
    dom_shell_features: DomShellFeatures,
    artifacts: BTreeMap<String, ArtifactDigest>,
    runtime: RuntimeRefs,
    base: &ApplicationBase,
    embed: bool,
) -> WasmManifest {
    let report = checked.flow_contract();
    let status = report
        .status
        .expect("checked program has a flow contract status");
    let flow_contract = FlowContractManifest {
        schema_version: 2,
        contract_identity: checked.flow_contract_identity().to_owned(),
        status: status.name().to_owned(),
        rule_count: report.rules.len(),
    };

    let execution = if embed {
        Execution::WasmEmbed
    } else {
        Execution::WasmStandalone
    };
    let provider_trusts: Vec<Trust> = checked
        .neutral
        .as_ref()
        .map(|n| n.bindings.values().map(|b| b.manifest().trust).collect())
        .unwrap_or_default();
    let mut host_adapters = Vec::new();
    let mut has_legacy_transport = false;
    for binding in checked.deployment.operations.values() {
        match binding.transport {
            Transport::Neutral => (),
            Transport::Host => host_adapters.push(binding.adapter.as_deref()),
            Transport::Wire | Transport::Json | Transport::Ndjson => {
                has_legacy_transport = true;
            }
        }
    }
    let fetch_profile = classify_wasm_trusts(
        execution,
        provider_trusts,
        host_adapters,
        has_legacy_transport,
    )
    .expect("wasm execution mode");

    let assets: BTreeMap<String, crate::assets::bundle::AssetEntry> = checked
        .assets
        .manifest
        .assets
        .iter()
        .map(|entry| (entry.symbol.clone(), entry.clone()))
        .collect();

    WasmManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        target: if embed {
            "wasm-embed".to_owned()
        } else {
            "wasm-standalone".to_owned()
        },
        profile: profile_str(checked).to_owned(),
        title: checked.program.title.clone(),
        layout: checked.program.layout.clone(),
        base_path: base.as_str().to_owned(),
        actor_count: checked.ir.actors.len(),
        wir_version: WIR_VERSION,
        runtime_profile: dom_shell_features.runtime_profile().to_owned(),
        needs_doc_engine: dom_shell_features.needs_doc_engine(),
        dom_shell_features,
        ses_required: false,
        artifacts,
        assets,
        runtime,
        fetch_profile,
        flow_contract,
        capabilities: derived.capabilities.clone(),
        op_to_slot: derived.op_to_slot.clone(),
        op_to_binding: derived.op_to_binding.clone(),
        routes: derived.routes.clone(),
        host_ops: derived.host_ops.clone(),
        navigation_routes: navigation::plans(checked),
    }
}
