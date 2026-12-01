//! Staged publication. Existing directories must be empty or a verified bundle.
//! Resolve caller-selected parents; never follow links inside a managed bundle
//! or recursively remove an arbitrary destination. Replacement uses two renames,
//! not an atomic directory exchange.
//! The caller must trust the resolved parent and its ancestors throughout
//! publication. Path checks do not prevent a concurrent parent junction swap;
//! this writer does not use handle-relative filesystem operations.
use super::{Artifacts, BUNDLE_MANIFEST, BundleManifest};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

fn fail(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
fn ordinary(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if metadata.file_type().is_symlink()
        || reparse
        || metadata.is_dir() != directory
        || (!directory && !metadata.is_file())
    {
        return Err(fail(
            "bundle paths must be ordinary files/directories, without symlinks or reparse points",
        ));
    }
    Ok(())
}

fn destination(directory: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(directory)?;
    let mut path = PathBuf::new();
    let parts: Vec<_> = absolute.components().collect();
    if parts
        .last()
        .is_none_or(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(fail(
            "bundle destination must name a directory below a root",
        ));
    }
    for (index, part) in parts.iter().enumerate() {
        if matches!(part, Component::ParentDir) {
            return Err(fail("bundle destination must not contain parent traversal"));
        }
        path.push(part.as_os_str());
        // A Windows drive prefix (C:) is drive-relative until RootDir is
        // appended. Never inspect it as a directory in isolation.
        if matches!(part, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if index + 1 == parts.len() {
            break;
        }
        // The caller selects the output parent, which may be reached through a
        // junction/symlink. Resolve it once below. The destination itself and
        // every managed descendant still go through ordinary()/inventory().
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => return Err(fail("bundle parent must be a directory")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&path)?,
            Err(error) => return Err(error),
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| fail("missing bundle parent"))?
        .canonicalize()?;
    Ok(parent.join(
        path.file_name()
            .ok_or_else(|| fail("missing bundle name"))?,
    ))
}

fn inventory(root: &Path) -> io::Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    let mut pending = vec![root.to_path_buf()];
    let mut directories = 0;
    while let Some(directory) = pending.pop() {
        ordinary(&directory, true)?;
        directories += 1;
        if directories > crate::limits::bundle_existing_directories() {
            return Err(fail("too many existing bundle directories"));
        }
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(|_| fail("bundle containment failure"))?
                .to_str()
                .ok_or_else(|| fail("bundle paths must be UTF-8"))?
                .replace('\\', "/");
            if !super::portable_path(&relative) {
                return Err(fail("invalid existing bundle path/depth"));
            }
            if entry.file_type()?.is_dir() {
                ordinary(&path, true)?;
                pending.push(path);
            } else {
                ordinary(&path, false)?;
                let name = path
                    .strip_prefix(root)
                    .map_err(|_| fail("bundle containment failure"))?
                    .to_str()
                    .ok_or_else(|| fail("bundle paths must be UTF-8"))?
                    .replace('\\', "/");
                if !super::portable_path(&name)
                    || !files.insert(name)
                    || files.len() > crate::limits::bundle_entries() + 1
                {
                    return Err(fail("invalid existing bundle path/limit"));
                }
            }
        }
    }
    Ok(files)
}

fn previous(root: &Path) -> io::Result<Option<BundleManifest>> {
    let files = inventory(root)?;
    if files.is_empty() {
        return Ok(None);
    }
    if !files.contains(BUNDLE_MANIFEST) {
        return Err(fail(
            "refusing to replace a nonempty directory without a compiler bundle manifest",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(root.join(BUNDLE_MANIFEST))?
        .take(crate::limits::bundle_manifest_bytes().saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > crate::limits::bundle_manifest_bytes() {
        return Err(fail("existing bundle manifest exceeds size limit"));
    }
    let manifest: BundleManifest = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    manifest.validate().map_err(io::Error::other)?;
    let expected: BTreeSet<_> = manifest
        .entries
        .iter()
        .map(|entry| entry.path.clone())
        .chain([BUNDLE_MANIFEST.into()])
        .collect();
    if files != expected {
        return Err(fail(
            "existing output contains files outside its bundle; refusing replacement",
        ));
    }
    for entry in &manifest.entries {
        let path = root.join(&entry.path);
        if fs::metadata(&path)?.len() != entry.bytes as u64 {
            return Err(fail("existing bundle was modified; refusing replacement"));
        }
        // Streaming digest avoids trusting declared lengths for allocation.
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut file = fs::File::open(path)?;
        let mut buffer = [0; 65536];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        if format!("{:x}", hash.finalize()) != entry.sha256 {
            return Err(fail("existing bundle was modified; refusing replacement"));
        }
    }
    Ok(Some(manifest))
}

fn stage_directory(parent: &Path) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for _ in 0..100 {
        let path = parent.join(format!(
            ".ifc-stage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    Err(fail("unable to reserve a bundle staging directory"))
}

fn put(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap())?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Only remove descendants of the staging directory we created, after rejecting
/// links. Files added outside the recorded inventory prevent cleanup.
fn cleanup(root: &Path, expected: &BTreeSet<String>) -> io::Result<()> {
    if inventory(root)? != *expected {
        return Err(fail("staging directory changed; retained for inspection"));
    }
    for name in expected {
        ordinary(&root.join(name), false)?;
        fs::remove_file(root.join(name))?;
    }
    fn empty_directories(path: &Path) -> io::Result<()> {
        ordinary(path, true)?;
        for entry in fs::read_dir(path)? {
            let path = entry?.path();
            ordinary(&path, true)?;
            empty_directories(&path)?;
        }
        fs::remove_dir(path)
    }
    empty_directories(root)
}

pub(super) fn write(artifacts: &Artifacts, directory: &Path) -> io::Result<()> {
    write_with(artifacts, directory, put)
}

// Windows scanners can briefly hold files in a newly closed staging tree.
// Retry only candidate lock errors, for at most 310 ms per rename. Persistent
// denial and all other errors retain the normal publication/rollback behavior.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    retry_lock(|| fs::rename(from, to), std::thread::sleep)
}
fn retry_lock(
    mut operation: impl FnMut() -> io::Result<()>,
    mut wait: impl FnMut(std::time::Duration),
) -> io::Result<()> {
    for attempt in 0..6 {
        match operation() {
            Err(error)
                if cfg!(windows)
                    && attempt < 5
                    && matches!(error.raw_os_error(), Some(5 | 32 | 33)) =>
            {
                wait(std::time::Duration::from_millis(10 << attempt));
            }
            result => return result,
        }
    }
    unreachable!("last attempt always returns")
}

fn write_with(
    artifacts: &Artifacts,
    directory: &Path,
    write_file: impl Fn(&Path, &str, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let manifest = artifacts.manifest().map_err(io::Error::other)?;
    let destination = destination(directory)?;
    let exists = match fs::symlink_metadata(&destination) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let old = if exists {
        previous(&destination)?
    } else {
        None
    };
    let stage = stage_directory(destination.parent().unwrap())?;
    let fresh = stage.join("new");
    fs::create_dir(&fresh)?;
    let mut written = BTreeSet::new();
    let result = (|| {
        for entry in &manifest.entries {
            let bytes = artifacts
                .bytes(&entry.path)
                .expect("validated artifact entry");
            write_file(&fresh, &entry.path, bytes)?;
            written.insert(entry.path.clone());
        }
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?;
        write_file(&fresh, BUNDLE_MANIFEST, &bytes)?;
        written.insert(BUNDLE_MANIFEST.into());
        // Recheck the complete previous snapshot after staging and before moving it.
        if exists && previous(&destination)? != old {
            return Err(fail("output bundle changed during publication"));
        }
        if !exists && fs::symlink_metadata(&destination).is_ok() {
            return Err(fail("output appeared during publication"));
        }
        let backup = stage.join("old");
        if exists {
            rename(&destination, &backup)
                .map_err(|error| fail(format!("moving previous bundle: {error}")))?;
        }
        if let Err(error) = rename(&fresh, &destination) {
            if exists && let Err(rollback) = rename(&backup, &destination) {
                return Err(fail(format!(
                    "publish failed: {error}; rollback failed: {rollback}; previous bundle retained at {}",
                    backup.display()
                )));
            }
            return Err(fail(format!("publishing staged bundle: {error}")));
        }
        if exists {
            let expected = old
                .as_ref()
                .map(|manifest| {
                    manifest
                        .entries
                        .iter()
                        .map(|entry| entry.path.clone())
                        .chain([BUNDLE_MANIFEST.into()])
                        .collect()
                })
                .unwrap_or_default();
            cleanup(&backup, &expected).map_err(|e| {
                fail(format!(
                    "new bundle published completely; previous output retained at {}: {e}",
                    backup.display()
                ))
            })?;
        }
        fs::remove_dir(&stage)
            .map_err(|error| fail(format!("removing empty staging directory: {error}")))?;
        Ok(())
    })();
    if let Err(error) = result {
        // A partially written file can exist even when its write returned an
        // error. Retain that staging tree rather than deleting unrecorded data.
        if fresh.exists() && cleanup(&fresh, &written).is_ok() {
            let _ = fs::remove_dir(&stage);
        }
        return Err(fail(format!(
            "{error}; output/staging location: {}",
            stage.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn publication_lock_retry_is_bounded_and_does_not_swallow_errors() {
        for code in [5, 32, 33] {
            let mut attempts = 0;
            let mut delays = Vec::new();
            retry_lock(
                || {
                    attempts += 1;
                    if attempts < 4 {
                        Err(io::Error::from_raw_os_error(code))
                    } else {
                        Ok(())
                    }
                },
                |duration| delays.push(duration.as_millis()),
            )
            .unwrap();
            assert_eq!(attempts, 4);
            assert_eq!(delays, vec![10, 20, 40]);
        }
        let mut attempts = 0;
        let mut elapsed = 0;
        let error = retry_lock(
            || {
                attempts += 1;
                Err(io::Error::from_raw_os_error(5))
            },
            |duration| elapsed += duration.as_millis(),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
        assert_eq!(attempts, 6);
        assert_eq!(elapsed, 310);
        retry_lock(
            || Err(io::Error::from_raw_os_error(2)),
            |_| panic!("non-lock error retried"),
        )
        .unwrap_err();
    }
    #[test]
    fn staging_failure_keeps_previous_complete_output() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join(format!(
                "bundle-fault-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let mut old = Artifacts::default();
        old.files.insert("index.html".into(), "old".into());
        old.write_to(&root).unwrap();
        let original = fs::read(root.join(BUNDLE_MANIFEST)).unwrap();
        let mut new = Artifacts::default();
        new.files.insert("app.js".into(), "new script".into());
        new.files.insert("index.html".into(), "new".into());
        for partial in [false, true] {
            let result = write_with(&new, &root, |directory, name, bytes| {
                if name == "index.html" {
                    if partial {
                        put(directory, name, b"partial")?;
                    }
                    return Err(fail("injected write failure"));
                }
                put(directory, name, bytes)
            });
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("injected write failure")
            );
            assert_eq!(fs::read_to_string(root.join("index.html")).unwrap(), "old");
            assert_eq!(fs::read(root.join(BUNDLE_MANIFEST)).unwrap(), original);
            assert!(!root.join("app.js").exists());
            assert!(previous(&root).unwrap().is_some());
        }
    }
}
