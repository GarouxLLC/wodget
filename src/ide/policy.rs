//! Live policy, operation schema, `ConfinedWasm` capability, and host adapter introspection.

use crate::{
    ast::Type,
    check::Policy,
    flow_contract::{AdapterEffect, host_adapter_effect},
    ide::{
        snapshot::WorkspaceSnapshot,
        types::{IdeError, format_type},
    },
    providers::{Transport, host::HostAdapter},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationSummary {
    pub name: String,
    pub kind: String,
    pub input: String,
    pub output: String,
    pub binding: String,
    pub transport: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalidates: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<BTreeMap<String, SchemaDefinition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<BTreeMap<String, SchemaDefinition>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SchemaDefinition {
    Record {
        fields: BTreeMap<String, String>,
    },
    Union {
        variants: BTreeMap<String, Option<String>>,
    },
    Scalar {
        summary: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreCapabilitySummary {
    pub name: String,
    pub store: String,
    pub field: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorGrantSummary {
    pub actor: String,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfinedWasmCapabilityInfo {
    pub binding: String,
    pub transport: String,
    pub abi_status: String,
    pub import_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostAdapterInfo {
    pub name: String,
    pub boundaries: Vec<String>,
    pub flow_effect: String,
    pub sync_host_supported: bool,
    pub configured_bindings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyDescription {
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_path: Option<String>,
    pub operations: Vec<OperationSummary>,
    pub store_capabilities: Vec<StoreCapabilitySummary>,
    pub actors: Vec<ActorGrantSummary>,
    pub confined_wasm_capabilities: Vec<ConfinedWasmCapabilityInfo>,
    pub host_adapters: Vec<HostAdapterInfo>,
    pub record_names: Vec<String>,
    pub union_names: Vec<String>,
    pub expanded: bool,
}

/// Inspects the effective policy JSON in `snapshot` (or an explicit `policy_override`).
///
/// Compact by default (names + signatures); expands full record & union schemas
/// when `operation_filter` or `adapter_filter` is specified.
pub fn describe_policy(
    snapshot: &WorkspaceSnapshot,
    policy_override: Option<&str>,
    operation_filter: Option<&str>,
    adapter_filter: Option<&str>,
) -> Result<PolicyDescription, IdeError> {
    let raw = policy_override
        .or_else(|| snapshot.effective_policy())
        .ok_or_else(|| {
            IdeError::new(
                "POLICY_MISSING",
                "no policy JSON is configured in the workspace snapshot",
            )
        })?;
    let policy = Policy::from_json(raw).map_err(|d| IdeError::new(d.code, d.message))?;
    let expanded = operation_filter.is_some() || adapter_filter.is_some();

    let mut operations = Vec::new();
    for (name, op) in &policy.operations {
        if let Some(filter) = operation_filter
            && name != filter
        {
            continue;
        }
        let binding_entry = policy.providers.get(&op.binding);
        let transport = binding_entry
            .map(|b| transport_name(&b.transport))
            .unwrap_or("unknown")
            .to_owned();
        let invalidates = op
            .invalidates
            .iter()
            .flat_map(|inv| inv.queries.iter().cloned())
            .collect();
        let (input_schema, output_schema) = if operation_filter.is_some() {
            (
                Some(collect_schemas_for_type(&policy, &op.input)),
                Some(collect_schemas_for_type(&policy, &op.output)),
            )
        } else {
            (None, None)
        };
        operations.push(OperationSummary {
            name: name.clone(),
            kind: format!("{:?}", op.kind).to_lowercase(),
            input: format_type(&op.input),
            output: format_type(&op.output),
            binding: op.binding.clone(),
            transport,
            invalidates,
            input_schema,
            output_schema,
        });
    }

    let store_capabilities = policy
        .capabilities
        .iter()
        .map(|(name, cap)| StoreCapabilitySummary {
            name: name.clone(),
            store: cap.store.clone(),
            field: cap.field.clone(),
        })
        .collect();

    let actors = policy
        .actors
        .iter()
        .map(|(actor, grant)| ActorGrantSummary {
            actor: actor.clone(),
            reads: grant.reads.clone(),
            uses: grant.uses.clone(),
        })
        .collect();

    let mut confined_wasm_capabilities = Vec::new();
    let mut host_bindings_by_adapter: BTreeMap<String, Vec<(String, Option<serde_json::Value>)>> =
        BTreeMap::new();
    for (binding_name, binding) in &policy.providers {
        match binding.transport {
            Transport::Neutral => {
                let selection_ok = crate::providers::neutral::admission::selection(binding).is_ok();
                confined_wasm_capabilities.push(ConfinedWasmCapabilityInfo {
                    binding: binding_name.clone(),
                    transport: "neutral".into(),
                    abi_status: if selection_ok {
                        "provider-neutral-v1-valid".into()
                    } else {
                        "selection-invalid".into()
                    },
                    import_status: "confined_wasm_brokered_imports".into(),
                    configuration: if expanded {
                        binding.configuration.clone()
                    } else {
                        None
                    },
                });
            }
            Transport::Host => {
                if let Some(adapter_name) = &binding.adapter {
                    host_bindings_by_adapter
                        .entry(adapter_name.clone())
                        .or_default()
                        .push((binding_name.clone(), binding.configuration.clone()));
                }
            }
            _ => {}
        }
    }

    let mut host_adapters = Vec::new();
    for &adapter in HostAdapter::ALL {
        let name = adapter.name();
        if let Some(filter) = adapter_filter
            && name != filter
        {
            continue;
        }
        let configured = host_bindings_by_adapter.get(name);
        if adapter_filter.is_none() && operation_filter.is_some() && configured.is_none() {
            continue;
        }
        let flow_effect = match host_adapter_effect(adapter) {
            AdapterEffect::Selectable(eff) => format!("host_effect:{}", eff.name()),
            AdapterEffect::OutsideContract(reason) => format!("outside_contract:{reason}"),
            AdapterEffect::NoOutwardEffect => "no_outward_effect".into(),
        };
        let sync_host_supported = matches!(
            adapter,
            HostAdapter::DocumentEditor
                | HostAdapter::CanvasPoints
                | HostAdapter::CanvasBoard
                | HostAdapter::ForceGraph
                | HostAdapter::TileMap
                | HostAdapter::Focus
                | HostAdapter::ScrollTo
                | HostAdapter::ClipboardWrite
                | HostAdapter::PrintPage
                | HostAdapter::ExternalOpen
                | HostAdapter::PreferenceRead
                | HostAdapter::PreferenceWrite
                | HostAdapter::HistoryWatch
                | HostAdapter::HistoryPush
                | HostAdapter::HistoryReplace
                | HostAdapter::NavigationGuard
                | HostAdapter::TimerOnce
                | HostAdapter::TimerCountdown
                | HostAdapter::RelativeClock
                | HostAdapter::Shortcut
                | HostAdapter::DocumentPreview
                | HostAdapter::Visibility
        );
        let configured_bindings = configured
            .map(|list| list.iter().map(|(b, _)| b.clone()).collect())
            .unwrap_or_default();
        let configuration = if adapter_filter.is_some() {
            configured.and_then(|list| list.first().and_then(|(_, cfg)| cfg.clone()))
        } else {
            None
        };
        host_adapters.push(HostAdapterInfo {
            name: name.to_owned(),
            boundaries: adapter
                .boundaries()
                .iter()
                .map(|b| (*b).to_owned())
                .collect(),
            flow_effect,
            sync_host_supported,
            configured_bindings,
            configuration,
        });
    }

    Ok(PolicyDescription {
        schema_version: policy.schema_version,
        policy_path: snapshot.effective_policy_path().map(str::to_owned),
        operations,
        store_capabilities,
        actors,
        confined_wasm_capabilities,
        host_adapters,
        record_names: policy.records.keys().cloned().collect(),
        union_names: policy.unions.keys().cloned().collect(),
        expanded,
    })
}

fn transport_name(t: &Transport) -> &'static str {
    match t {
        Transport::Neutral => "neutral",
        Transport::Wire => "wire",
        Transport::Host => "host",
        Transport::Json => "json",
        Transport::Ndjson => "ndjson",
    }
}

fn collect_schemas_for_type(policy: &Policy, root: &Type) -> BTreeMap<String, SchemaDefinition> {
    let mut out = BTreeMap::new();
    let mut visited = BTreeSet::new();
    collect_recursive(policy, root, &mut visited, &mut out, 0);
    out
}

fn collect_recursive(
    policy: &Policy,
    ty: &Type,
    visited: &mut BTreeSet<String>,
    out: &mut BTreeMap<String, SchemaDefinition>,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    match ty {
        Type::Record(name) => {
            if !visited.insert(name.clone()) {
                return;
            }
            if let Some(fields) = policy.records.get(name) {
                let formatted: BTreeMap<String, String> = fields
                    .iter()
                    .map(|(k, v)| (k.clone(), format_type(v)))
                    .collect();
                out.insert(name.clone(), SchemaDefinition::Record { fields: formatted });
                for field_ty in fields.values() {
                    collect_recursive(policy, field_ty, visited, out, depth + 1);
                }
            } else if let Some(variants) = policy.unions.get(name) {
                let formatted: BTreeMap<String, Option<String>> = variants
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_ref().map(format_type)))
                    .collect();
                out.insert(
                    name.clone(),
                    SchemaDefinition::Union {
                        variants: formatted,
                    },
                );
                for payload in variants.values().flatten() {
                    collect_recursive(policy, payload, visited, out, depth + 1);
                }
            } else if let Some(scalar) = policy.scalars.get(name) {
                out.insert(
                    name.clone(),
                    SchemaDefinition::Scalar {
                        summary: format!("{scalar:?}"),
                    },
                );
            }
        }
        Type::List(inner)
        | Type::Option(inner)
        | Type::Patch(inner)
        | Type::Outcome(inner)
        | Type::Form(inner)
        | Type::Submission(inner)
        | Type::Issue(inner)
        | Type::Flags(inner)
        | Type::Snapshot(inner)
        | Type::QueryEntry(inner) => {
            collect_recursive(policy, inner, visited, out, depth + 1);
        }
        Type::Application(app) => {
            for arg in &app.arguments {
                collect_recursive(policy, arg, visited, out, depth + 1);
            }
        }
        _ => {}
    }
}
