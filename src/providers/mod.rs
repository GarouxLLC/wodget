pub mod board_fixture;
pub mod crm_app_fixture;
mod document_fixture;
pub mod fixture;
pub mod host;
pub mod neutral;
mod opportunity_fixture;
mod people_fixture;
mod query_fixture;
mod references;
pub mod wire;
pub mod wire_fixture;
use crate::{Diagnostic, ast::OperationKind, check::Policy};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    #[serde(default)]
    pub path: String,
    pub transport: Transport,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Neutral,
    Wire,
    Host,
    Json,
    Ndjson,
}
/// Codec eligibility supplied by a trusted target registry. ActorLocal is not
/// capability or schema admission: the host binding must still pass its full
/// signature check before a Checked program can be emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputPort {
    Portable,
    ActorLocal,
    /// Registered owned views may resolve bundled images, never arbitrary URLs.
    BundledView,
    /// Closed editor input/output values remain in their owning actor.
    EditorView,
}
pub(crate) fn validate(p: &Policy, name: &str) -> Result<(), Diagnostic> {
    let op = &p.operations[name];
    let b = p
        .providers
        .get(&op.binding)
        .ok_or_else(|| Diagnostic::new("PROVIDER_BINDING", "unknown provider binding", 1, 1))?;
    if b.transport == Transport::Neutral {
        if op.kind == OperationKind::View || neutral::admission::selection(b).is_err() {
            return Err(Diagnostic::new(
                "PN_BINDING",
                "expected a portable operation and exact binding/export selection",
                0,
                0,
            ));
        }
        return Ok(());
    }
    if b.transport == Transport::Host {
        if !b.path.is_empty() || b.adapter.is_none() {
            return Err(Diagnostic::new(
                "PROVIDER_BINDING",
                "unknown/mismatched host adapter",
                1,
                1,
            ));
        }
        return Ok(());
    }
    if b.transport == Transport::Wire {
        return if matches!(op.kind, OperationKind::Query | OperationKind::Mutation)
            && b.adapter.is_none()
        {
            Ok(())
        } else {
            Err(Diagnostic::new(
                "WIRE_BINDING",
                "wire plans require a query or mutation",
                1,
                1,
            ))
        };
    }
    if op.kind == OperationKind::View || b.adapter.is_some() || b.configuration.is_some() {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "view operations require a host adapter",
            1,
            1,
        ));
    }
    if !b.path.starts_with('/')
        || b.path.starts_with("//")
        || !b
            .path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-".contains(&c))
        || ((op.kind == OperationKind::Stream) != (b.transport == Transport::Ndjson))
    {
        return Err(Diagnostic::new(
            "PROVIDER_BINDING",
            "expected a fixed same-origin path and matching transport",
            1,
            1,
        ));
    }
    Ok(())
}
/// Concrete IO configuration, admitted separately from language authority.
#[derive(Debug, Serialize)]
pub struct Deployment {
    pub operations: std::collections::BTreeMap<String, Binding>,
}
pub(crate) fn admit(
    program: &crate::ast::Program,
    policy: &Policy,
    host_binding: fn(
        &crate::ast::Program,
        &crate::ast::Operation,
        &Binding,
    ) -> Result<Binding, Diagnostic>,
) -> Result<Deployment, Diagnostic> {
    let mut operations = std::collections::BTreeMap::new();
    for op in &program.operations {
        validate(policy, &op.name)?;
        let binding = &policy.providers[&policy.operations[&op.name].binding];
        if binding.transport == Transport::Wire {
            wire::admit(program, op, binding)?;
        }
        let binding = if binding.transport == Transport::Host {
            host_binding(program, op, binding)?
        } else {
            binding.clone()
        };
        operations.insert(op.name.clone(), binding);
    }
    Ok(Deployment { operations })
}
pub(crate) mod stream_fixture;
