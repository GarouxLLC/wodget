//! Local delivery acquisition: only manifest-listed, revalidated immutable bytes.
use super::bundle::{AssetManifest, content_path};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

pub(crate) struct ServedAsset {
    pub bytes: Vec<u8>,
    pub mime: String,
}
fn error(message: &str) -> io::Error {
    io::Error::other(message)
}
fn read(root: &Path, path: &str, limit: usize) -> io::Result<Vec<u8>> {
    if !crate::artifacts::portable_path(path) {
        return Err(error("invalid asset delivery path"));
    }
    let mut full = root.to_path_buf();
    let parts: Vec<_> = path.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        full.push(part);
        let metadata = fs::symlink_metadata(&full)?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if metadata.file_type().is_symlink()
            || reparse
            || (index + 1 == parts.len() && !metadata.is_file())
            || (index + 1 < parts.len() && !metadata.is_dir())
        {
            return Err(error(
                "asset delivery does not traverse links or special files",
            ));
        }
    }
    let before = fs::metadata(&full)?;
    if before.len() > limit as u64 {
        return Err(error("asset delivery byte limit"));
    }
    let mut bytes = Vec::new();
    fs::File::open(&full)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    let after = fs::metadata(&full)?;
    if bytes.len() > limit
        || before.len() != after.len()
        || before.modified()? != after.modified()?
        || bytes.len() as u64 != after.len()
    {
        return Err(error("asset changed during delivery capture"));
    }
    Ok(bytes)
}

pub(crate) fn capture(root: &Path) -> io::Result<BTreeMap<String, ServedAsset>> {
    let mut result = BTreeMap::new();
    match fs::symlink_metadata(root.join("assets.json")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(e),
        Ok(_) => (),
    }
    let bytes = read(root, "assets.json", crate::limits::asset_manifest_bytes())?;
    let manifest: AssetManifest = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    manifest.validate().map_err(io::Error::other)?;
    let mut total = 0usize;
    for entry in &manifest.assets {
        if !result.contains_key(&entry.path) {
            let bytes = read(root, &entry.path, entry.bytes)?;
            total = total.saturating_add(bytes.len());
            if total > crate::limits::asset_bundle_bytes() {
                return Err(error("asset delivery bundle byte limit"));
            }
            result.insert(
                entry.path.clone(),
                ServedAsset {
                    bytes,
                    mime: entry.mime.clone(),
                },
            );
        }
        entry
            .verify_payload(&result[&entry.path].bytes)
            .map_err(io::Error::other)?;
        for path in &entry.licenses {
            if result.contains_key(path) {
                continue;
            }
            let bytes = read(root, path, crate::limits::asset_license_bytes())?;
            if bytes.is_empty()
                || std::str::from_utf8(&bytes).is_err()
                || bytes.contains(&0)
                || !content_path(path, "licenses", "txt")
                || path != &format!("licenses/{}.txt", crate::artifacts::digest(&bytes))
            {
                return Err(error("license metadata does not match UTF-8 bytes"));
            }
            total = total.saturating_add(bytes.len());
            if total > crate::limits::asset_bundle_bytes() {
                return Err(error("asset delivery bundle byte limit"));
            }
            result.insert(
                path.clone(),
                ServedAsset {
                    bytes,
                    mime: "text/plain; charset=utf-8".into(),
                },
            );
        }
    }
    result.insert(
        "assets.json".into(),
        ServedAsset {
            bytes,
            mime: "application/json; charset=utf-8".into(),
        },
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delivery_revalidates_bytes_and_does_not_discover_unlisted_files() {
        use crate::assets::bundle::{AssetInput, AssetKind, build};
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join(format!(
                "asset-delivery-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let source = BTreeMap::from([
            (
                "font.ttf".into(),
                include_bytes!("../../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
            ),
            (
                "OFL.txt".into(),
                include_bytes!("../../fixtures/uix-assets/OFL.txt").to_vec(),
            ),
        ]);
        let bundle = build(
            &[AssetInput {
                symbol: "app.ifc::Body".into(),
                kind: AssetKind::Font,
                path: "font.ttf".into(),
                licenses: vec!["OFL.txt".into()],
            }],
            &source,
        )
        .unwrap();
        let path = bundle.manifest.assets[0].path.clone();
        let mut out = crate::artifacts::Artifacts::default();
        bundle.insert_into(&mut out).unwrap();
        out.write_to(&root).unwrap();
        fs::write(root.join("unlisted.ttf"), &source["font.ttf"]).unwrap();
        let captured = capture(&root).unwrap();
        assert_eq!(captured.len(), 3);
        assert!(!captured.contains_key("unlisted.ttf"));
        assert_eq!(captured[&path].mime, "font/ttf");
        fs::write(root.join(&path), "corrupt").unwrap();
        assert!(capture(&root).is_err());
        assert_eq!(captured[&path].bytes, source["font.ttf"]); // already captured snapshot remains immutable
    }
}
