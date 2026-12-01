//! Deterministic BC06 extraction from checked declarations and inventory endpoints.
//! No operator grants are synthesized here; missing endpoints fail admission.
use super::{Error, Result};
use crate::{
    analysis::inventory::Inventory,
    ast,
    boundary::relay::{Endpoint, Location, Port, RequiredEndpoint, Requirement},
    check::Policy,
};
use std::collections::{BTreeMap, BTreeSet};

fn preference_schema_digest(
    policy: &Policy,
    output: &ast::Type,
    work: &mut usize,
) -> Result<String> {
    let mut records = BTreeMap::new();
    let mut unions = BTreeMap::new();
    let mut scalars = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![output.clone()];
    while let Some(ty) = pending.pop() {
        *work = work.saturating_add(1);
        if *work > crate::limits::provider_schema_work() {
            return Err(Error::Budget);
        }
        // Persistent preferences are ordinary wire values, never local handles.
        super::contract::Type::from_language(&ty)?;
        match ty {
            ast::Type::List(inner) | ast::Type::Option(inner) | ast::Type::Patch(inner) => {
                pending.push(*inner)
            }
            ast::Type::Record(name) if seen.insert(name.clone()) => {
                if let Some(fields) = policy.records.get(&name) {
                    pending.extend(fields.values().cloned());
                    records.insert(name, fields);
                } else if let Some(variants) = policy.unions.get(&name) {
                    pending.extend(variants.values().flatten().cloned());
                    unions.insert(name, variants);
                } else if let Some(scalar) = policy.scalars.get(&name) {
                    scalars.insert(name, scalar);
                } else {
                    return Err(Error::Schema);
                }
            }
            _ => {}
        }
    }
    Ok(crate::artifacts::digest(&super::canonical(&serde_json::json!({"output":output,"records":records,"unions":unions,"scalars":scalars})).map_err(|_|Error::Schema)?))
}

/// Shared deterministic identity of declared preference locations. This reads
/// schemas/configuration only; it never constructs authority from an analysis.
#[derive(Default)]
pub(super) struct PreferenceLocations {
    schemas: BTreeMap<String, String>,
    schema_work: usize,
}
impl PreferenceLocations {
    pub(super) fn location(
        &mut self,
        policy: &Policy,
        output: &ast::Type,
        configuration: &serde_json::Value,
    ) -> Result<Location> {
        let text = |key: &str| {
            configuration
                .get(key)
                .and_then(|value| value.as_str())
                .map(String::from)
                .ok_or(Error::Schema)
        };
        let key = serde_json::to_string(output).map_err(|_| Error::Schema)?;
        let schema_digest = if let Some(digest) = self.schemas.get(&key) {
            digest.clone()
        } else {
            let digest = preference_schema_digest(policy, output, &mut self.schema_work)?;
            self.schemas.insert(key, digest.clone());
            digest
        };
        Ok(Location::ApplicationPreference {
            namespace: text("namespace")?,
            session: text("session")?,
            key: text("key")?,
            version: configuration
                .get("version")
                .and_then(|value| value.as_u64())
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(Error::Schema)?,
            output: output.clone(),
            schema_digest,
        })
    }
}

struct Collector {
    entries: BTreeMap<String, Requirement>,
    count: usize,
    seen: BTreeSet<(String, bool, Endpoint)>,
}
impl Collector {
    fn add(&mut self, location: Location, endpoint: RequiredEndpoint, writing: bool) -> Result<()> {
        self.count = self.count.saturating_add(1);
        if self.count > crate::limits::authority_ports() {
            return Err(Error::Budget);
        }
        let id = location.id();
        if !self
            .seen
            .insert((id.clone(), writing, endpoint.endpoint.clone()))
        {
            return Ok(());
        }
        let entry = self.entries.entry(id).or_insert_with(|| Requirement {
            location,
            writers: vec![],
            readers: vec![],
        });
        let ends = if writing {
            &mut entry.writers
        } else {
            &mut entry.readers
        };
        ends.push(endpoint);
        Ok(())
    }
}

pub(crate) fn collect(
    program: &ast::Program,
    policy: &Policy,
    inventory: &Inventory,
) -> Result<Vec<Requirement>> {
    let mut c = Collector {
        entries: BTreeMap::new(),
        count: 0,
        seen: BTreeSet::new(),
    };
    let nodes: BTreeMap<_, _> = inventory
        .nodes
        .iter()
        .map(|n| ((n.actor.as_str(), n.kind, n.name.as_str()), n))
        .collect();
    let end = |actor: &str,
               port: Port,
               name: String,
               node_name: &str,
               kind: &str|
     -> Result<RequiredEndpoint> {
        let node = nodes.get(&(actor, kind, node_name)).ok_or(Error::Schema)?;
        Ok(RequiredEndpoint {
            endpoint: Endpoint {
                actor: actor.into(),
                port,
                name,
            },
            node: node.id,
        })
    };
    let mut preferences = PreferenceLocations::default();
    for actor in &program.actors {
        for store in &actor.reads {
            let data = policy.data.get(store).ok_or(Error::Schema)?;
            for field in data.fields.keys() {
                let name = format!("{store}.{field}");
                c.add(
                    Location::SharedField {
                        store: store.clone(),
                        field: field.clone(),
                    },
                    end(&actor.name, Port::SharedRead, name.clone(), &name, "field")?,
                    false,
                )?;
            }
        }
        for name in &actor.uses {
            if let Some(cap) = policy.capabilities.get(name) {
                c.add(
                    Location::SharedField {
                        store: cap.store.clone(),
                        field: cap.field.clone(),
                    },
                    end(
                        &actor.name,
                        Port::SharedWrite,
                        name.clone(),
                        name,
                        "capability",
                    )?,
                    true,
                )?;
                continue;
            }
            let Some(op) = policy.operations.get(name) else {
                continue;
            };
            let binding = &policy.providers[&op.binding];
            if binding.transport != crate::providers::Transport::Host {
                continue;
            }
            let writing = match binding.adapter.as_deref() {
                Some("preference_write") => true,
                Some("preference_read") => false,
                _ => continue,
            };
            let cfg = binding.configuration.as_ref().ok_or(Error::Schema)?;
            let location = preferences.location(policy, &op.output, cfg)?;
            // A preference of another scope stays inside one actor: its
            // configuration is validated above and it is no shared location.
            if cfg.get("scope").and_then(|v| v.as_str()) != Some("application") {
                continue;
            }
            let node_name = if writing {
                name.clone()
            } else {
                format!("operation:{name}")
            };
            c.add(
                location,
                end(
                    &actor.name,
                    if writing {
                        Port::PreferenceWrite
                    } else {
                        Port::PreferenceRead
                    },
                    name.clone(),
                    &node_name,
                    if writing { "capability" } else { "field" },
                )?,
                writing,
            )?;
        }
    }
    // Index actual resource recipients once; capability permission alone does not
    // make an actor a recipient of automatic resource invalidation.
    let mut recipients: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for actor in &program.actors {
        for resource in &actor.resources {
            recipients
                .entry(&resource.operation)
                .or_default()
                .insert(&actor.name);
        }
    }
    let mut indexed_receivers = BTreeSet::new();
    for actor in &program.actors {
        for name in &actor.uses {
            let Some(op) = policy.operations.get(name) else {
                continue;
            };
            for rule in &op.invalidates {
                for query in &rule.queries {
                    let Some(readers) = recipients.get(query.as_str()) else {
                        continue;
                    };
                    let location = Location::Invalidation {
                        mutation: name.clone(),
                        query: query.clone(),
                        when: rule.when.clone(),
                    };
                    c.add(
                        location.clone(),
                        end(
                            &actor.name,
                            Port::InvalidateSend,
                            name.clone(),
                            &format!("operation:{name}"),
                            "field",
                        )?,
                        true,
                    )?;
                    if indexed_receivers.insert(location.id()) {
                        for reader in readers {
                            c.add(
                                location.clone(),
                                end(
                                    reader,
                                    Port::InvalidateReceive,
                                    query.clone(),
                                    query,
                                    "capability",
                                )?,
                                false,
                            )?;
                        }
                    }
                }
            }
        }
    }
    for req in c.entries.values_mut() {
        req.writers.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
        req.readers.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
    }
    Ok(c.entries.into_values().collect())
}
