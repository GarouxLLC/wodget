//! Filesystem acquisition only. The linker consumes an immutable virtual source map.
use crate::{Diagnostic, modules};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
fn error(path: &str, message: impl Into<String>) -> Diagnostic {
    let mut e = Diagnostic::new("MODULE_IO", message, 1, 1);
    e.source = Some(path.into());
    e
}
pub fn load(entry: &Path, root: Option<&Path>) -> Result<modules::LinkedProgram, Diagnostic> {
    load_with_entry(entry, root, |_| Ok(()), |_| Ok(()))
}

/// Transform only the captured entry, retaining the same path and snapshot guards.
pub(crate) fn load_with_entry(
    entry: &Path,
    root: Option<&Path>,
    transform: impl FnOnce(&mut String) -> Result<(), Diagnostic>,
    declare: impl FnOnce(&mut crate::ast::Program) -> Result<(), Diagnostic>,
) -> Result<modules::LinkedProgram, Diagnostic> {
    let mut transform = Some(transform);
    let entry =
        fs::canonicalize(entry).map_err(|e| error(&entry.display().to_string(), e.to_string()))?;
    let root = fs::canonicalize(root.unwrap_or_else(|| entry.parent().unwrap()))
        .map_err(|e| error("project root", e.to_string()))?;
    let relative = entry
        .strip_prefix(&root)
        .map_err(|_| error("entry", "entry is outside project root"))?
        .to_str()
        .ok_or_else(|| error("entry", "source paths must be UTF-8"))?
        .replace('\\', "/");
    let entry_name = modules::resolve_path("", &format!("./{relative}"))?;
    let mut pending = VecDeque::from([entry_name.clone()]);
    let mut sources = BTreeMap::new();
    let mut guards = vec![];
    let mut bytes = 0;
    while let Some(name) = pending.pop_front() {
        if sources.contains_key(&name) {
            continue;
        }
        if sources.len() >= crate::limits::module_files() {
            return Err(error(&name, "module file limit exceeded"));
        }
        let (captured, guard) = read_snapshot(&root, &name, crate::limits::source_file_bytes())?;
        let mut text = String::from_utf8(captured).map_err(|e| error(&name, e.to_string()))?;
        if name == entry_name
            && let Some(apply) = transform.take()
        {
            apply(&mut text).map_err(|mut e| {
                e.source = Some(name.clone());
                e
            })?;
        }
        guards.push(guard);
        bytes += text.len();
        if text.len() > crate::limits::source_file_bytes()
            || bytes > crate::limits::source_total_bytes()
        {
            return Err(error(&name, "module source byte budget exceeded"));
        }
        // Keep malformed snapshots for the linker to diagnose with canonical
        // file identities and the complete import chain. Parsing cannot yield
        // dependencies for this file, but other queued files remain acquirable.
        let imports = modules::dependencies(&text).unwrap_or_default();
        for specifier in imports {
            pending.push_back(modules::resolve_path(&name, &specifier).map_err(|mut e| {
                e.source = Some(name.clone());
                e
            })?);
        }
        sources.insert(name, text);
    }
    let mut linked = modules::link_with_declarations(&entry_name, &sources, declare)?;
    let inputs = crate::assets::source::inputs(&linked.program)?;
    let mut requests: BTreeMap<String, usize> = BTreeMap::new();
    for input in &inputs {
        let limit = match input.kind {
            crate::assets::bundle::AssetKind::Image => crate::limits::asset_image_bytes(),
            crate::assets::bundle::AssetKind::Font => crate::limits::asset_font_bytes(),
        };
        requests
            .entry(input.path.clone())
            .and_modify(|v| *v = (*v).min(limit))
            .or_insert(limit);
        for license in &input.licenses {
            requests
                .entry(license.clone())
                .and_modify(|v| *v = (*v).min(crate::limits::asset_license_bytes()))
                .or_insert(crate::limits::asset_license_bytes());
        }
    }
    let mut snapshots = BTreeMap::new();
    let mut distinct: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
    let mut total = 0usize;
    for (name, limit) in requests {
        // A source referenced as a license already has an immutable snapshot.
        let captured = if let Some(source) = sources.get(&name) {
            if source.len() > limit {
                return Err(error(&name, "asset byte limit"));
            }
            source.as_bytes().to_vec()
        } else {
            let (captured, guard) = read_snapshot(&root, &name, limit)?;
            guards.push(guard);
            captured
        };
        let hash = crate::artifacts::digest(&captured);
        let value = if let Some(existing) = distinct.get(&hash) {
            existing.clone()
        } else {
            total = total.saturating_add(captured.len());
            if total > crate::limits::asset_bundle_bytes() {
                return Err(error(&name, "distinct asset/license bytes exceed 128 MiB"));
            }
            let value: Arc<[u8]> = captured.into();
            distinct.insert(hash, value.clone());
            value
        };
        snapshots.insert(name, value);
    }
    crate::assets::bundle::build(&inputs, &snapshots)?;
    // Changes to an earlier file while later dependencies were acquired must
    // invalidate the complete capture, not produce a mixed-version program.
    for guard in &guards {
        guard.unchanged(&root)?;
    }
    linked.program.asset_snapshots = Arc::new(snapshots);
    Ok(linked)
}

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}
fn stamp(metadata: &fs::Metadata, name: &str) -> Result<Stamp, Diagnostic> {
    Ok(Stamp {
        len: metadata.len(),
        modified: metadata
            .modified()
            .map_err(|e| error(name, e.to_string()))?,
        created: metadata.created().ok(),
    })
}
struct Guard {
    name: String,
    canonical: PathBuf,
    stamp: Stamp,
}
impl Guard {
    fn unchanged(&self, root: &Path) -> Result<(), Diagnostic> {
        let (path, metadata) = contained_file(root, &self.name)?;
        if path != self.canonical || stamp(&metadata, &self.name)? != self.stamp {
            return Err(error(
                &self.name,
                "file changed during source/asset capture",
            ));
        }
        Ok(())
    }
}
fn contained_file(root: &Path, name: &str) -> Result<(PathBuf, fs::Metadata), Diagnostic> {
    let mut path = root.to_path_buf();
    let parts: Vec<_> = name.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        if !fs::read_dir(&path)
            .map_err(|e| error(name, e.to_string()))?
            .any(|entry| entry.is_ok_and(|entry| entry.file_name() == *part))
        {
            return Err(error(name, "missing file or noncanonical path spelling"));
        }
        path.push(part);
        let metadata = fs::symlink_metadata(&path).map_err(|e| error(name, e.to_string()))?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if metadata.file_type().is_symlink()
            || reparse
            || (index + 1 < parts.len() && !metadata.is_dir())
            || (index + 1 == parts.len() && !metadata.is_file())
        {
            return Err(error(
                name,
                "source/asset paths may not traverse links or special files",
            ));
        }
    }
    let canonical = fs::canonicalize(&path).map_err(|e| error(name, e.to_string()))?;
    if !canonical.starts_with(root) {
        return Err(error(name, "path escapes project root"));
    }
    let metadata = fs::metadata(&canonical).map_err(|e| error(name, e.to_string()))?;
    Ok((canonical, metadata))
}
fn read_snapshot(root: &Path, name: &str, limit: usize) -> Result<(Vec<u8>, Guard), Diagnostic> {
    let (canonical, metadata) = contained_file(root, name)?;
    let before = stamp(&metadata, name)?;
    if before.len > limit as u64 {
        return Err(error(name, "file byte limit exceeded"));
    }
    let mut file = fs::File::open(&canonical).map_err(|e| error(name, e.to_string()))?;
    let mut bytes = vec![];
    file.by_ref()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error(name, e.to_string()))?;
    let after = stamp(
        &file.metadata().map_err(|e| error(name, e.to_string()))?,
        name,
    )?;
    if before != after || bytes.len() > limit || bytes.len() as u64 != after.len {
        return Err(error(name, "file changed during source/asset capture"));
    }
    let guard = Guard {
        name: name.into(),
        canonical,
        stamp: after,
    };
    guard.unchanged(root)?;
    Ok((bytes, guard))
}

/// Capture explicit non-module inputs using the same containment, link and
/// change guards as language/assets. No dependency discovery or execution.
pub(crate) fn capture(
    root: &Path,
    requests: &BTreeMap<String, usize>,
    total_limit: usize,
) -> Result<BTreeMap<String, Vec<u8>>, Diagnostic> {
    if requests.len() > crate::limits::provider_material_entries() {
        return Err(error("capture", "explicit input count exceeds limit"));
    }
    let root = fs::canonicalize(root).map_err(|e| error("capture root", e.to_string()))?;
    let mut snapshots = BTreeMap::new();
    let mut guards = Vec::new();
    let mut bytes = 0usize;
    for (name, limit) in requests {
        if modules::resolve_asset_path("", &format!("./{name}"))? != *name {
            return Err(error(name, "explicit paths must be canonical and relative"));
        }
        let remaining = total_limit.saturating_sub(bytes);
        let (snapshot, guard) = read_snapshot(&root, name, (*limit).min(remaining))?;
        bytes = bytes.saturating_add(snapshot.len());
        snapshots.insert(name.clone(), snapshot);
        guards.push(guard);
    }
    for guard in guards {
        guard.unchanged(&root)?;
    }
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_guards_reject_changed_files_and_bounded_reads_reject_large_inputs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join(format!(
                "capture-guard-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fs::write(root.join("first.bin"), b"first snapshot").unwrap();
        let (bytes, guard) = read_snapshot(&root, "first.bin", 32).unwrap();
        guard.unchanged(&root).unwrap();
        assert!(read_snapshot(&root, "first.bin", 4).is_err());
        fs::write(root.join("second.bin"), b"another snapshot").unwrap();
        read_snapshot(&root, "second.bin", 32).unwrap();
        fs::write(
            root.join("first.bin"),
            b"changed while capturing another dependency",
        )
        .unwrap();
        assert!(guard.unchanged(&root).is_err());
        assert_eq!(bytes, b"first snapshot");
        fs::remove_file(root.join("first.bin")).unwrap();
        fs::create_dir(root.join("first.bin")).unwrap();
        assert!(guard.unchanged(&root).is_err());
    }
}
