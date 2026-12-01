//! Source-authored actor and data policy. External export authority remains a
//! separate host input; local relationships are defined only by the source.
//! No supplier metadata, IO, requirement-to-approval conversion or persistence.
use crate::{
    Diagnostic,
    ast::Program,
    boundary::{admission as grants, relay},
    check,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub struct Prepared {
    pub policy: check::Policy,
    pub approval: grants::Policy,
    pub used_bindings: BTreeSet<String>,
}

/// `authorized` is an application-wide export allowance acquired by the trusted
/// host caller from current authorized selections, never the supplier package
/// or caller-authored requirements. Actor names are local to this application.
/// Source-owned data/reads are local memory, not grants over backend rows.
/// The returned policies still require actual admission against the package.
pub fn derive(
    program: &Program,
    selections: &BTreeMap<String, grants::UseGrant>,
    authorized: &BTreeMap<String, grants::BindingGrant>,
) -> Result<Prepared, Diagnostic> {
    // Reuse the compiler's own specialization/lowering stage. Linked source may
    // still contain generic schemas and behavior-owned resources. Admission will
    // independently check generic bodies and the resulting source as usual.
    let concrete;
    let program = if crate::language::generics::present(program) {
        let (expanded, _) = crate::language::generics::expand(program)?;
        concrete = crate::language::behaviors::lower(expanded)?;
        &concrete
    } else {
        program
    };
    let operation_names: BTreeSet<_> = program
        .operations
        .iter()
        .map(|op| op.name.as_str())
        .collect();
    for operation in &program.operations {
        if operation.host.is_some() && selections.contains_key(&operation.name) {
            return Err(Diagnostic::new(
                "PN_SOURCE_SELECTION",
                format!(
                    "Source-owned host capability '{}' cannot also select an external PN export",
                    operation.name
                ),
                1,
                1,
            )
            .with_fallback_span(operation.span));
        }
    }
    let mut actors = BTreeMap::new();
    let mut used_bindings = BTreeSet::new();
    for actor in &program.actors {
        let mut uses = BTreeMap::new();
        for name in &actor.uses {
            if !operation_names.contains(name.as_str()) {
                continue;
            }
            if program
                .operations
                .iter()
                .any(|operation| &operation.name == name && operation.host.is_some())
            {
                continue;
            }
            let selection = selections.get(name).filter(|s| {
                authorized.get(&s.binding).is_some_and(|b| b.exports.contains_key(&s.export))
            }).ok_or_else(|| Diagnostic::new("PN_SOURCE_AUTHORITY",
                format!("Actor '{}' capability '{}' has no authorized application export; select an authorized attachment/export", actor.name, name), 1, 1)
                .with_fallback_span(actor.span))?;
            uses.insert(name.clone(), selection.clone());
            used_bindings.insert(selection.binding.clone());
        }
        actors.insert(actor.name.clone(), uses);
    }
    let mut policy = json!({"schema_version":check::POLICY_SCHEMA_VERSION,"data":{},"capabilities":{},"actors":{},
        "records":{},"scalars":program.scalars,"unions":{},"operations":{},"providers":{}});
    for data in &program.data {
        let fields: BTreeMap<_, _> = data.fields.iter().map(|f| (&f.name, &f.ty)).collect();
        policy["data"][&data.name] = json!({"fields":fields});
    }
    for cap in &program.capabilities {
        policy["capabilities"][&cap.name] = json!({"store":cap.store,"field":cap.field});
    }
    for actor in &program.actors {
        policy["actors"][&actor.name] = json!({"reads":actor.reads,"uses":actor.uses});
    }
    for record in &program.records {
        policy["records"][&record.name] = json!(
            record
                .fields
                .iter()
                .map(|f| (&f.name, &f.ty))
                .collect::<BTreeMap<_, _>>()
        );
    }
    for union in &program.unions {
        policy["unions"][&union.name] = json!(
            union
                .variants
                .iter()
                .map(|(n, t)| (n, t))
                .collect::<BTreeMap<_, _>>()
        );
    }
    for op in &program.operations {
        if let Some(host) = &op.host {
            policy["operations"][&op.name] = json!({"kind":op.kind,"input":op.input,"output":op.output,
                "invalidates":op.invalidates,"binding":op.name});
            let binding = crate::providers::host::source_binding(host)?;
            crate::backends::web::host_adapters::removed_configuration(op, &binding)?;
            policy["providers"][&op.name] = json!(binding);
            continue;
        }
        let selection = selections.get(&op.name).ok_or_else(|| {
            Diagnostic::new(
                "PN_SOURCE_SELECTION",
                format!("Capability '{}' needs a binding/export selection", op.name),
                1,
                1,
            )
            .with_fallback_span(op.span)
        })?;
        // Admission validates even unused declaration signatures, but they
        // install no factory and need no actor grant. Never require
        // authorization solely for an unused declaration. Its later use needs
        // the actor's `uses` entry and an authorized selection, checked above.
        policy["operations"][&op.name] = json!({"kind":op.kind,"input":op.input,"output":op.output,
            "invalidates":op.invalidates,"binding":op.name});
        policy["providers"][&op.name] = json!({"transport":"neutral","configuration":selection});
    }
    let policy = check::Policy::from_value(policy).map_err(|error| {
        if error.code == crate::removed::CODE {
            error
        } else {
            Diagnostic::new("PN_SOURCE_POLICY", error.message, 1, 1)
        }
    })?;
    let relays = local_relays(program, &policy)?;
    Ok(Prepared {
        policy,
        approval: grants::Policy {
            schema_version: grants::SCHEMA_VERSION,
            bindings: authorized.clone(),
            actors,
            relays,
        },
        used_bindings,
    })
}

// This source-authoring entry point treats local data declarations, reads/writes
// and explicit invalidation rules as the author's local wiring. It never grants
// a provider port, destination or export from any analysis.
fn local_relays(
    program: &Program,
    policy: &check::Policy,
) -> Result<Vec<relay::Grant>, Diagnostic> {
    use relay::{Endpoint, Grant, GrantEndpoint, Location, Port};
    let mut grants: BTreeMap<String, Grant> = BTreeMap::new();
    let mut preferences = super::relays::PreferenceLocations::default();
    let mut add = |location: Location, actor: &str, port: Port, name: String, writing: bool| {
        let entry = grants.entry(location.id()).or_insert_with(|| Grant {
            location,
            writers: vec![],
            readers: vec![],
            late_receipt: false,
        });
        let endpoint = GrantEndpoint {
            endpoint: Endpoint {
                actor: actor.into(),
                port,
                name,
            },
        };
        let ends = if writing {
            &mut entry.writers
        } else {
            &mut entry.readers
        };
        if !ends.contains(&endpoint) {
            ends.push(endpoint);
        }
    };
    for actor in &program.actors {
        for store in &actor.reads {
            if let Some(data) = policy.data.get(store) {
                for field in data.fields.keys() {
                    add(
                        Location::SharedField {
                            store: store.clone(),
                            field: field.clone(),
                        },
                        &actor.name,
                        Port::SharedRead,
                        format!("{store}.{field}"),
                        false,
                    );
                }
            }
        }
        for name in &actor.uses {
            if let Some(cap) = policy.capabilities.get(name) {
                if policy.data.contains_key(&cap.store) {
                    add(
                        Location::SharedField {
                            store: cap.store.clone(),
                            field: cap.field.clone(),
                        },
                        &actor.name,
                        Port::SharedWrite,
                        name.clone(),
                        true,
                    );
                }
                continue;
            }
            let Some(op) = policy.operations.get(name) else {
                continue;
            };
            let binding = &policy.providers[&op.binding];
            if binding.transport == crate::providers::Transport::Host
                && matches!(
                    binding.adapter.as_deref(),
                    Some("preference_write" | "preference_read")
                )
                && let Some(configuration) = &binding.configuration
                && configuration.get("scope").and_then(|value| value.as_str())
                    == Some("application")
            {
                let location = preferences
                    .location(policy, &op.output, configuration)
                    .map_err(|error| {
                        let diagnostic = Diagnostic::new(
                            "PN_SOURCE_POLICY",
                            format!("invalid application preference capability '{name}': {error:?}; declare namespace, session, key, an integral version and a wire-value output schema"),
                            1,
                            1,
                        );
                        program.operations.iter().find(|operation| &operation.name == name)
                            .map_or_else(|| diagnostic.clone(), |operation| diagnostic.clone().with_fallback_span(operation.span))
                    })?;
                let writing = binding.adapter.as_deref() == Some("preference_write");
                add(
                    location,
                    &actor.name,
                    if writing {
                        Port::PreferenceWrite
                    } else {
                        Port::PreferenceRead
                    },
                    name.clone(),
                    writing,
                );
            }
            for rule in &op.invalidates {
                for query in &rule.queries {
                    if !policy.operations.contains_key(query) {
                        continue;
                    }
                    for reader in &program.actors {
                        if reader.resources.iter().any(|r| &r.operation == query) {
                            let location = Location::Invalidation {
                                mutation: name.clone(),
                                query: query.clone(),
                                when: rule.when.clone(),
                            };
                            add(
                                location.clone(),
                                &actor.name,
                                Port::InvalidateSend,
                                name.clone(),
                                true,
                            );
                            add(
                                location,
                                &reader.name,
                                Port::InvalidateReceive,
                                query.clone(),
                                false,
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(grants
        .into_values()
        .map(|mut g| {
            g.writers.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
            g.readers.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
            g
        })
        .collect())
}
