//! Pure snapshots of self-contained provider source and its legal inventory.
//! This checks bytes and inventory, not JavaScript syntax or authority. The
//! emitter must additionally match source identity to independent PN admission.
use super::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_SOURCE_BYTES: usize = crate::limits::DEFAULT.provider_source_bytes;
pub const MAX_LICENSE_BYTES: usize = crate::limits::DEFAULT.provider_license_bytes;
pub const MAX_MATERIAL_BYTES: usize = crate::limits::DEFAULT.provider_material_bytes;
pub const MAX_ENTRIES: usize = crate::limits::DEFAULT.provider_material_entries;

/// Explicit relative file requests, interpreted only by the acquisition layer.
/// Dependencies describe code already included in source, never imports to load.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRequest {
    pub source: String,
    pub licenses: BTreeMap<String, String>,
    pub dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub name: String,
    pub version: String,
    pub sha256: String,
    pub licenses: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Material {
    pub source: String,
    pub licenses: BTreeMap<String, String>,
    /// Informational inventory of code already included in source. No resolver
    /// loads these dependencies, and this metadata grants no authority.
    pub dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Serialize)]
pub struct License {
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Inventory {
    pub schema_version: u32,
    pub source_sha256: String,
    pub source_bytes: usize,
    pub licenses: BTreeMap<String, License>,
    pub dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug)]
pub struct CheckedMaterial {
    material: Material,
    inventory: Inventory,
    bytes: usize,
}

pub(super) fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::limits::provider_dependency_name()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@/._-+".contains(&b))
}

impl CheckedMaterial {
    pub fn source(&self) -> &str {
        &self.material.source
    }
    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }
    pub fn licenses(&self) -> &BTreeMap<String, String> {
        &self.material.licenses
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

pub fn validate(mut material: Material) -> Result<CheckedMaterial> {
    if material.source.trim().is_empty() || material.source.contains('\0') {
        return Err(Error::Encoding);
    }
    if material.source.len() > crate::limits::provider_source_bytes()
        || material.licenses.len() > crate::limits::provider_material_entries()
        || material.dependencies.len() > crate::limits::provider_material_entries()
    {
        return Err(Error::Budget);
    }
    if material.licenses.is_empty() {
        return Err(Error::Schema);
    }
    let mut bytes = material.source.len();
    let mut licenses = BTreeMap::new();
    for (id, text) in &material.licenses {
        if !name(id) || text.trim().is_empty() || text.contains('\0') {
            return Err(Error::Schema);
        }
        bytes = bytes.saturating_add(id.len()).saturating_add(text.len());
        if text.len() > crate::limits::provider_license_bytes()
            || bytes > crate::limits::provider_material_bytes()
        {
            return Err(Error::Budget);
        }
        licenses.insert(
            id.clone(),
            License {
                sha256: crate::artifacts::digest(text.as_bytes()),
                bytes: text.len(),
            },
        );
    }
    let mut identities = BTreeSet::new();
    let mut references = 0usize;
    for dependency in &mut material.dependencies {
        if !name(&dependency.name)
            || dependency.version.is_empty()
            || dependency.version.len() > crate::limits::provider_dependency_version()
            || dependency.version.chars().any(char::is_control)
            || !crate::boundary::admission::digest(&dependency.sha256)
            || !identities.insert((dependency.name.clone(), dependency.version.clone()))
            || dependency.licenses.is_empty()
        {
            return Err(Error::Schema);
        }
        references = references.saturating_add(dependency.licenses.len());
        if references > crate::limits::provider_material_entries() {
            return Err(Error::Budget);
        }
        dependency.licenses.sort();
        if dependency.licenses.windows(2).any(|v| v[0] == v[1])
            || dependency
                .licenses
                .iter()
                .any(|id| !licenses.contains_key(id))
        {
            return Err(Error::Schema);
        }
        bytes = bytes
            .saturating_add(dependency.name.len())
            .saturating_add(dependency.version.len())
            .saturating_add(dependency.sha256.len());
        for id in &dependency.licenses {
            bytes = bytes.saturating_add(id.len());
        }
        if bytes > crate::limits::provider_material_bytes() {
            return Err(Error::Budget);
        }
    }
    material
        .dependencies
        .sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let inventory = Inventory {
        schema_version: 1,
        source_sha256: crate::artifacts::digest(material.source.as_bytes()),
        source_bytes: material.source.len(),
        licenses,
        dependencies: material.dependencies.clone(),
    };
    Ok(CheckedMaterial {
        material,
        inventory,
        bytes,
    })
}
