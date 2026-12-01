//! Canonical shared locations and independent endpoint approval. These records
//! confer no authority by themselves; compilation supplies the required ends.
use super::admission::Rejection;
use crate::ast::Type;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Location {
    SharedField {
        store: String,
        field: String,
    },
    ApplicationPreference {
        namespace: String,
        session: String,
        version: u32,
        key: String,
        output: Type,
        schema_digest: String,
    },
    Invalidation {
        mutation: String,
        query: String,
        when: Option<String>,
    },
}
impl Location {
    pub fn id(&self) -> String {
        // serde_json::Value sorts all object keys, including nested type shapes.
        crate::artifacts::digest(
            &serde_json::to_vec(&serde_json::to_value(self).expect("relay location"))
                .expect("relay location"),
        )
    }
    fn validate(&self) -> Result<(), Rejection> {
        let id = crate::providers::neutral::contract::identifier;
        match self {
            Self::SharedField { store, field } if id(store) && id(field) => Ok(()),
            Self::ApplicationPreference {
                namespace,
                session,
                version,
                key,
                schema_digest,
                output,
            } => {
                let token = |s: &str| {
                    !s.is_empty()
                        && s.len() <= crate::limits::preference_name_bytes()
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                };
                if ![namespace, session, key].iter().all(|s| token(s))
                    || *version == 0
                    || !super::admission::digest(schema_digest)
                    || !matches!(output, Type::Record(_))
                {
                    return Err(Rejection::Shape);
                }
                Ok(())
            }
            Self::Invalidation {
                mutation,
                query,
                when,
            } if id(mutation) && id(query) && when.as_ref().is_none_or(|v| id(v)) => Ok(()),
            _ => Err(Rejection::Shape),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Port {
    SharedRead,
    SharedWrite,
    PreferenceRead,
    PreferenceWrite,
    InvalidateSend,
    InvalidateReceive,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub actor: String,
    pub port: Port,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantEndpoint {
    pub endpoint: Endpoint,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequiredEndpoint {
    pub endpoint: Endpoint,
    /// The compiler's inventory handle of this endpoint. It identifies a
    /// declaration or use; it is not a node of any flow report.
    pub node: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub location: Location,
    pub writers: Vec<GrantEndpoint>,
    pub readers: Vec<GrantEndpoint>,
    /// Only a retained validated mutation receipt may use this continuation.
    /// It never revives an actor action or crosses a retired mount/session.
    #[serde(default)]
    pub late_receipt: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub location: Location,
    pub writers: Vec<RequiredEndpoint>,
    pub readers: Vec<RequiredEndpoint>,
}

/// A relay grant must equal its requirement: the same location and every
/// required writer and reader endpoint approved. This compares identities
/// only; it states nothing about which value may be written or read.
pub fn compatible(required: &[Requirement], grants: &[Grant]) -> Result<(), Rejection> {
    if required.len() > crate::limits::authority_requirements()
        || grants.len() > crate::limits::authority_requirements()
    {
        return Err(Rejection::Budget);
    }
    let mut work = 0usize;
    let mut indexed = BTreeMap::new();
    for grant in grants {
        grant.location.validate()?;
        if grant.late_receipt && !matches!(grant.location, Location::Invalidation { .. }) {
            return Err(Rejection::Port);
        }
        let writers = ends(
            &grant.location,
            true,
            grant.writers.iter().map(|e| &e.endpoint),
            &mut work,
        )?;
        let readers = ends(
            &grant.location,
            false,
            grant.readers.iter().map(|e| &e.endpoint),
            &mut work,
        )?;
        if indexed
            .insert(grant.location.id(), (grant, writers, readers))
            .is_some()
        {
            return Err(Rejection::Duplicate);
        }
    }
    let mut seen = BTreeSet::new();
    for req in required {
        req.location.validate()?;
        let id = req.location.id();
        if !seen.insert(id.clone()) {
            return Err(Rejection::Duplicate);
        }
        let (grant, writers, readers) = indexed.get(&id).ok_or(Rejection::Port)?;
        if grant.location != req.location {
            return Err(Rejection::Identity);
        }
        for (writing, requested, approved) in [
            (true, &req.writers, writers),
            (false, &req.readers, readers),
        ] {
            let requested = ends(
                &req.location,
                writing,
                requested.iter().map(|e| &e.endpoint),
                &mut work,
            )?;
            for endpoint in requested {
                if !approved.contains(endpoint) {
                    return Err(Rejection::Port);
                }
            }
        }
    }
    Ok(())
}

fn ends<'a>(
    location: &Location,
    writing: bool,
    items: impl Iterator<Item = &'a Endpoint>,
    work: &mut usize,
) -> Result<BTreeSet<&'a Endpoint>, Rejection> {
    let expected = match (location, writing) {
        (Location::SharedField { .. }, true) => Port::SharedWrite,
        (Location::SharedField { .. }, false) => Port::SharedRead,
        (Location::ApplicationPreference { .. }, true) => Port::PreferenceWrite,
        (Location::ApplicationPreference { .. }, false) => Port::PreferenceRead,
        (Location::Invalidation { .. }, true) => Port::InvalidateSend,
        (Location::Invalidation { .. }, false) => Port::InvalidateReceive,
    };
    let mut result = BTreeSet::new();
    for endpoint in items {
        *work = work.saturating_add(1);
        if *work > crate::limits::authority_ports() {
            return Err(Rejection::Budget);
        }
        let id = crate::providers::neutral::contract::identifier;
        if endpoint.port != expected || !id(&endpoint.actor) || !id(&endpoint.name) {
            return Err(Rejection::Port);
        }
        let expected_name = match location {
            Location::SharedField { store, field } if !writing => Some(format!("{store}.{field}")),
            Location::Invalidation {
                mutation, query, ..
            } => Some(if writing { mutation } else { query }.clone()),
            _ => None,
        };
        if expected_name.is_some_and(|name| name != endpoint.name) {
            return Err(Rejection::Port);
        }
        if !result.insert(endpoint) {
            return Err(Rejection::Duplicate);
        }
    }
    Ok(result)
}
