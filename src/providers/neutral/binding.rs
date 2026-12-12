//! Supplier binding declarations. These can request effects but cannot approve
//! themselves. Loading source bytes or constructing JavaScript instances is IO
//! owned by later package/runtime layers, never by this admission module.
use super::{
    Error, Result,
    abi::{Delivery, InstanceScope, Trust},
    codec,
    contract::{ABI, CODEC, CheckedContract, Direction, EffectFamily, Limits, Type},
};
use crate::boundary::admission::PortGrant;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The configuration value is delivered to the provider factory in the
/// browser, so it must not carry a secret.
pub const CUSTODY: &str = "browser";

/// Whether a configuration states browser custody. This reads the declared
/// member only. It inspects no value, cannot recognize a secret in a string and
/// is not a flow check.
pub(crate) fn browser_custody(configuration: &Configuration) -> bool {
    configuration.custody.as_str() == Some(CUSTODY)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub contract_digest: String,
    pub schema: Type,
    /// The producer's statement of where the value is delivered. The one
    /// admitted value is [`CUSTODY`]. A missing member decodes as null and is
    /// rejected by validation with `Error::Value`, as any other value is.
    #[serde(default)]
    pub custody: Value,
    /// A detached PN value, never a runtime override or credential source.
    pub value: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub contract_digest: String,
    pub operation: String,
    pub ports: BTreeMap<String, PortGrant>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub abi: String,
    pub codec: String,
    pub delivery: Delivery,
    pub trust: Trust,
    pub instance_scope: InstanceScope,
    /// Opaque identity attested by the embedding host for trusted runtime
    /// callables; source bytes (or `.wasm` module bytes for `ConfinedWasm`)
    /// are separately pinned for all source-based and confined modes.
    pub implementation_digest: String,
    pub source_digest: Option<String>,
    /// Optional explicit WASM module import allowlist (e.g. `module.name` or
    /// bounded identifiers). Valid only for `Trust::ConfinedWasm`; defaults to
    /// empty (`[]`, zero ambient imports) and is omitted from canonical JSON
    /// when empty so existing non-WASM binding digests remain unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_imports: Vec<String>,
    pub configuration: Configuration,
    pub exports: BTreeMap<String, Export>,
}

/// Validates a bounded WebAssembly import identifier declared in
/// `Manifest::allowed_imports` (ASCII alphanumeric and `_./:-` only).
pub fn wasm_import_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::limits::provider_identifier_bytes()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:-".contains(&b))
}

/// Rejects `allowed_imports` in raw JSON for non-WASM bindings even when set to
/// an explicit empty array (`[]`), before typed deserialization defaults it.
pub(crate) fn expect_wasm_fields(tree: &Value) -> Result<()> {
    if tree.get("allowed_imports").is_some()
        && tree.get("trust").and_then(Value::as_str) != Some("confined_wasm")
    {
        return Err(Error::Schema);
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct CheckedBinding {
    manifest: Manifest,
    digest: String,
}
impl CheckedBinding {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

pub fn parse(raw: &str, contracts: &BTreeMap<String, CheckedContract>) -> Result<CheckedBinding> {
    if raw.len() > crate::limits::provider_contract_bytes() {
        return Err(Error::Budget);
    }
    let value = super::parse_tree(
        raw,
        crate::limits::provider_metadata_nodes(),
        crate::limits::provider_schema_work(),
    )?;
    super::expect_abi(&value)?;
    expect_wasm_fields(&value)?;
    validate(
        serde_json::from_value(value).map_err(|_| Error::Schema)?,
        contracts,
    )
}
fn resolve<'a>(
    id: &str,
    contracts: &'a BTreeMap<String, CheckedContract>,
) -> Result<&'a CheckedContract> {
    let contract = contracts.get(id).ok_or(Error::Schema)?;
    if id != contract.digest() {
        return Err(Error::Identity);
    }
    Ok(contract)
}
pub fn validate(
    mut manifest: Manifest,
    contracts: &BTreeMap<String, CheckedContract>,
) -> Result<CheckedBinding> {
    if manifest.schema_version != 1 || manifest.abi != ABI || manifest.codec != CODEC {
        return Err(Error::Version);
    }
    if !super::contract::identifier(&manifest.id)
        || !crate::boundary::admission::digest(&manifest.implementation_digest)
    {
        return Err(Error::Identity);
    }
    if manifest.delivery == Delivery::Bundled || manifest.trust.requires_source_digest() {
        if !manifest
            .source_digest
            .as_deref()
            .is_some_and(crate::boundary::admission::digest)
        {
            return Err(Error::Identity);
        }
    } else if manifest.source_digest.is_some() {
        // A function.toString/source hash is not trusted callable attestation.
        return Err(Error::Identity);
    }
    if manifest.trust.is_confined_wasm() {
        if manifest.allowed_imports.len() > crate::limits::provider_declarations() {
            return Err(Error::Budget);
        }
        let mut seen = std::collections::BTreeSet::new();
        for import in &manifest.allowed_imports {
            if !wasm_import_identifier(import) || !seen.insert(import.as_str()) {
                return Err(Error::Schema);
            }
        }
    } else if !manifest.allowed_imports.is_empty() {
        return Err(Error::Schema);
    }
    if manifest.exports.is_empty()
        || manifest.exports.len() > crate::limits::provider_declarations()
    {
        return Err(Error::Budget);
    }
    // Secret custody, in every compilation: the configuration must state that
    // it is delivered to the provider factory in the browser.
    if !browser_custody(&manifest.configuration) {
        return Err(Error::Value);
    }
    let configuration = resolve(&manifest.configuration.contract_digest, contracts)?;
    configuration.validate_type(&manifest.configuration.schema)?;
    let value = codec::decode_node(
        configuration,
        &manifest.configuration.schema,
        &manifest.configuration.value,
        Limits::default(),
    )?;
    // Schema-directed canonicalization ensures optional/default spelling and
    // number representation cannot manufacture a second configuration identity.
    manifest.configuration.value = serde_json::from_str(&codec::encode(
        configuration,
        &manifest.configuration.schema,
        &value,
        Limits::default(),
    )?)
    .map_err(|_| Error::Encoding)?;
    let mut work = 0usize;
    for (name, export) in &manifest.exports {
        if !super::contract::identifier(name) {
            return Err(Error::Schema);
        }
        let contract = resolve(&export.contract_digest, contracts)?;
        let operation = contract
            .contract()
            .operations
            .get(&export.operation)
            .ok_or(Error::Schema)?;
        work = work.saturating_add(export.ports.len());
        if work > crate::limits::provider_schema_work() {
            return Err(Error::Budget);
        }
        if export.ports.len() != operation.ports.len() {
            return Err(Error::Schema);
        }
        for port in &operation.ports {
            let builtin = match port.family {
                EffectFamily::Identity => Some(("pn.identity", Type::Text)),
                EffectFamily::Completion => Some(("pn.completion", Type::Bool)),
                EffectFamily::Clock => Some(("pn.clock", Type::Number)),
                EffectFamily::Session => Some(("pn.session", Type::Bool)),
                EffectFamily::Transport => None,
            };
            if builtin.is_some_and(|(id, ty)| {
                port.id != id || port.schema != ty || port.direction != Direction::Ingress
            }) {
                return Err(Error::Schema);
            }
            let implementation = export.ports.get(&port.id).ok_or(Error::Schema)?;
            if implementation.family != port.family || implementation.direction != port.direction {
                return Err(Error::Schema);
            }
            if implementation.audience.is_empty()
                || implementation.audience.len() > crate::limits::provider_plan_identity_bytes()
                || implementation.destination.is_empty()
                || implementation.destination.len() > crate::limits::provider_plan_identity_bytes()
                || implementation.audience.chars().any(char::is_control)
                || implementation.destination.chars().any(char::is_control)
                || !crate::boundary::admission::digest(&implementation.plan_digest)
            {
                return Err(Error::Identity);
            }
        }
        // The invocation context always exposes an opaque identity and a
        // cancellation/completion observation. They must have explicit ports.
        for (id, family, schema) in [
            ("pn.identity", EffectFamily::Identity, Type::Text),
            ("pn.completion", EffectFamily::Completion, Type::Bool),
        ] {
            if !operation.ports.iter().any(|p| {
                p.id == id
                    && p.direction == Direction::Ingress
                    && p.family == family
                    && p.schema == schema
            }) {
                return Err(Error::Schema);
            }
        }
        if operation
            .ports
            .iter()
            .any(|p| p.family != EffectFamily::Transport && p.direction == Direction::Egress)
        {
            return Err(Error::Schema);
        }
        let transport: Vec<_> = operation
            .ports
            .iter()
            .filter(|p| p.family == EffectFamily::Transport)
            .collect();
        if !transport.is_empty() {
            if transport.len() != 2
                || transport
                    .iter()
                    .filter(|p| p.direction == Direction::Egress)
                    .count()
                    != 1
            {
                return Err(Error::Schema);
            }
            let first = &export.ports[&transport[0].id];
            let second = &export.ports[&transport[1].id];
            if first.audience != second.audience
                || first.destination != second.destination
                || first.plan_digest != second.plan_digest
            {
                return Err(Error::Schema);
            }
        }
    }
    let canonical = super::canonical(&manifest)?;
    if canonical.len() > crate::limits::provider_contract_bytes() {
        return Err(Error::Budget);
    }
    Ok(CheckedBinding {
        digest: crate::artifacts::digest(&canonical),
        manifest,
    })
}
