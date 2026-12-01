//! Explicit CLI acquisition, separate from deterministic admission. No provider
//! code execution, dependency resolution or network access.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::Path,
};

pub use super::material::SourceRequest as MaterialRequest;

/// Acquire only the exact bundled selections already admitted by the pure build
/// plan. No material file is read for an unused or runtime-supplied binding.
pub fn load_build_materials(
    root: &Path,
    plan: &super::build::Plan,
    checked: &super::admission::ProviderChecked<'_>,
) -> Result<BTreeMap<String, super::material::CheckedMaterial>, crate::Diagnostic> {
    plan.check(checked)?;
    let mut materials = BTreeMap::new();
    let mut bytes = 0usize;
    for (id, request) in &plan.materials {
        let material = load_material(root, request.clone())?;
        bytes = bytes.saturating_add(material.bytes());
        if bytes > crate::limits::provider_material_bytes() {
            return Err(crate::Diagnostic::new(
                "PN_MATERIAL",
                "aggregate bundled material exceeds 128 MiB",
                0,
                0,
            ));
        }
        materials.insert(id.clone(), material);
    }
    Ok(materials)
}

pub fn load_material(
    root: &Path,
    request: MaterialRequest,
) -> Result<super::material::CheckedMaterial, crate::Diagnostic> {
    use super::material;
    let problem = |message: &str| crate::Diagnostic::new("PN_MATERIAL", message, 0, 0);
    if request.licenses.len() > crate::limits::provider_material_entries()
        || request.dependencies.len() > crate::limits::provider_material_entries()
    {
        return Err(problem("provider inventory count exceeds limit"));
    }
    let source = crate::modules::resolve_asset_path("", &request.source)?;
    let mut requests = BTreeMap::from([(source.clone(), crate::limits::provider_source_bytes())]);
    let mut licenses = BTreeMap::new();
    for (id, path) in request.licenses {
        if !material::name(&id) {
            return Err(problem("invalid provider license identity"));
        }
        let path = crate::modules::resolve_asset_path("", &path)?;
        requests
            .entry(path.clone())
            .and_modify(|n| *n = (*n).min(crate::limits::provider_license_bytes()))
            .or_insert(crate::limits::provider_license_bytes());
        licenses.insert(id, path);
    }
    let snapshots =
        crate::source_files::capture(root, &requests, crate::limits::provider_material_bytes())?;
    // Different inventory identities may point at the same acquired file. Check
    // expanded ownership before cloning those bytes into the pure material.
    let mut bytes = snapshots[&source].len();
    for (id, path) in &licenses {
        bytes = bytes
            .saturating_add(id.len())
            .saturating_add(snapshots[path].len());
        if bytes > crate::limits::provider_material_bytes() {
            return Err(problem(
                "expanded source/license material exceeds byte limit",
            ));
        }
    }
    let text = |path: &str| {
        String::from_utf8(snapshots[path].clone())
            .map_err(|_| problem("provider source and licenses must be UTF-8"))
    };
    let material = material::Material {
        source: text(&source)?,
        licenses: licenses
            .into_iter()
            .map(|(id, path)| Ok((id, text(&path)?)))
            .collect::<Result<_, crate::Diagnostic>>()?,
        dependencies: request.dependencies,
    };
    material::validate(material)
        .map_err(|_| problem("invalid or oversized provider source/license inventory"))
}
pub fn read(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((crate::limits::provider_package_bytes() + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > crate::limits::provider_package_bytes() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "provider metadata exceeds 128 MiB",
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "provider metadata must be UTF-8",
        )
    })
}
