//! Independent compatibility checking of normalized provider requirements and
//! operator grants. This does not discover effects or authenticate a compiler.
use crate::providers::neutral::{
    abi::{Delivery, Trust},
    contract::{Direction, EffectFamily, Kind, Limits},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_REQUIREMENTS: usize = crate::limits::DEFAULT.authority_requirements;
pub const MAX_PORTS: usize = crate::limits::DEFAULT.authority_ports;
/// Version of the approval policy and of the requirements document under
/// `pn2`. Version 1 carried the removed label members (`classification`,
/// `accepts`, `returns`, `disclosures`) and is rejected, never reinterpreted.
pub const SCHEMA_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortGrant {
    pub direction: Direction,
    pub family: EffectFamily,
    pub audience: String,
    pub destination: String,
    /// Digest of the host's concrete, independently installed endowment plan.
    pub plan_digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingGrant {
    pub digest: String,
    pub delivery: Delivery,
    pub trust: Trust,
    pub exports: BTreeMap<String, ExportGrant>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportGrant {
    pub contract_digest: String,
    pub operation: String,
    pub kind: Kind,
    pub limits: Limits,
    pub ports: BTreeMap<String, PortGrant>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseGrant {
    pub binding: String,
    pub export: String,
}

/// Supplied separately by the operator. No requirements-to-policy conversion.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub schema_version: u32,
    pub bindings: BTreeMap<String, BindingGrant>,
    pub actors: BTreeMap<String, BTreeMap<String, UseGrant>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<super::relay::Grant>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationRequirement {
    pub origin: Origin,
    /// The compiler's inventory handle of the capability use this requirement
    /// was collected from. It identifies that use; it is not a node of any
    /// flow report.
    pub sink: usize,
    pub trigger: Trigger,
    pub lifetime: crate::providers::neutral::abi::InstanceScope,
    pub actor: String,
    pub capability: String,
    pub binding: String,
    pub binding_digest: String,
    pub export: String,
    pub contract_digest: String,
    pub operation: String,
    pub kind: Kind,
    pub delivery: Delivery,
    pub trust: Trust,
    pub limits: Limits,
    pub ports: BTreeMap<String, PortGrant>,
    /// Reserved endpoint ID sets. The compiler emits both empty: no artifact
    /// lists the data or control sources of an operation, and the
    /// compatibility checker does not discover them. They count toward the
    /// port budget and state nothing about what reaches the operation; a flow
    /// contract is where a flow rule is stated and checked.
    pub input_sources: BTreeSet<usize>,
    pub control_sources: BTreeSet<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    ActorInvocation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub file: Option<usize>,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    pub schema_version: u32,
    pub operations: Vec<OperationRequirement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<super::relay::Requirement>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    Version,
    Budget,
    Duplicate,
    Actor,
    Binding,
    Export,
    Identity,
    Shape,
    Port,
}

pub fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn text(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::limits::authority_text_bytes()
        && !value.chars().any(char::is_control)
}

/// Check a potentially deserialized artifact against a separate policy. The
/// private approved wrapper is issued only by compilation after this succeeds.
///
/// This compares identities, actor grants, export shapes and port descriptors.
/// It is not a flow check: which value may reach which port is stated in a
/// flow contract and checked by the contract analysis, not here.
pub fn compatible(requirements: &Requirements, policy: &Policy) -> Result<(), Rejection> {
    if requirements.schema_version != SCHEMA_VERSION || policy.schema_version != SCHEMA_VERSION {
        return Err(Rejection::Version);
    }
    super::relay::compatible(&requirements.relays, &policy.relays)?;
    if requirements.operations.len() > crate::limits::authority_requirements()
        || policy.bindings.len() > crate::limits::authority_requirements()
        || policy.actors.len() > crate::limits::authority_requirements()
    {
        return Err(Rejection::Budget);
    }
    let mut count = 0usize;
    let mut seen = BTreeSet::new();
    for op in &requirements.operations {
        count = count
            .saturating_add(op.ports.len())
            .saturating_add(op.input_sources.len())
            .saturating_add(op.control_sources.len());
        if count > crate::limits::authority_ports() {
            return Err(Rejection::Budget);
        }
        if !seen.insert((&op.actor, &op.capability)) {
            return Err(Rejection::Duplicate);
        }
        if [
            &op.actor,
            &op.capability,
            &op.binding,
            &op.export,
            &op.operation,
        ]
        .iter()
        .any(|s| !crate::providers::neutral::contract::identifier(s))
        {
            return Err(Rejection::Shape);
        }
        let use_grant = policy
            .actors
            .get(&op.actor)
            .and_then(|a| a.get(&op.capability))
            .ok_or(Rejection::Actor)?;
        if use_grant.binding != op.binding || use_grant.export != op.export {
            return Err(Rejection::Binding);
        }
        let binding = policy.bindings.get(&op.binding).ok_or(Rejection::Binding)?;
        if !digest(&op.binding_digest)
            || !digest(&op.contract_digest)
            || op.binding_digest != binding.digest
            || op.delivery != binding.delivery
            || op.trust != binding.trust
        {
            return Err(Rejection::Identity);
        }
        let export = binding.exports.get(&op.export).ok_or(Rejection::Export)?;
        if export.contract_digest != op.contract_digest
            || export.operation != op.operation
            || export.kind != op.kind
            || export.limits != op.limits
        {
            return Err(Rejection::Shape);
        }
        // Exact contract digest and limits are already compared above. The PN
        // contract reader owns revision-specific admission; this matcher also
        // accepts revision-2 absent volume budgets, without changing old ones.
        if op.kind == crate::providers::neutral::contract::Kind::Stream {
            op.limits.validate().map_err(|_| Rejection::Budget)?;
        } else {
            op.limits.effective(2).map_err(|_| Rejection::Budget)?;
        }
        if export.ports != op.ports {
            return Err(Rejection::Port);
        }
        for (id, port) in &op.ports {
            if !crate::providers::neutral::contract::port_identifier(id)
                || !text(&port.audience)
                || !text(&port.destination)
                || !digest(&port.plan_digest)
            {
                return Err(Rejection::Port);
            }
        }
    }
    Ok(())
}
