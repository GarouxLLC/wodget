//! Filesystem shell for the pure source formatter. No module loading or emission.
use crate::language::formatter;
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const USAGE: &str = "Usage: wodget fmt FILE | fmt --check FILE... | fmt --write FILE...";

pub fn run(args: &[String], root: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let mut mode = None;
    let mut paths = Vec::new();
    let mut options = true;
    for arg in args {
        match arg.as_str() {
            "--" if options => options = false,
            "--check" | "--write" if options => {
                if mode.replace(arg.as_str()).is_some() {
                    return Err(USAGE.into());
                }
            }
            value if options && value.starts_with('-') => return Err(USAGE.into()),
            value => paths.push(root.unwrap_or(Path::new(".")).join(value)),
        }
    }
    if paths.is_empty()
        || paths.len() > crate::limits::module_files()
        || (mode.is_none() && paths.len() != 1)
    {
        return Err(USAGE.into());
    }
    // Validate the entire explicit batch before touching any files.
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    for path in paths {
        let canonical = fs::canonicalize(&path)?;
        if !seen.insert(canonical) {
            continue;
        }
        let source = read(&path, crate::limits::source_file_bytes())?;
        bytes += source.len();
        if bytes > crate::limits::source_total_bytes() {
            return Err("formatter batch exceeds 4 MiB".into());
        }
        let formatted = formatter::format(&source).map_err(|mut e| {
            e.source = Some(path.display().to_string());
            e
        })?;
        files.push((path, source, formatted));
    }
    let mut dirty = false;
    for (path, source, formatted) in files {
        match mode {
            Some("--check") if source != formatted => {
                let common = source
                    .bytes()
                    .zip(formatted.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                let line = 1 + source.as_bytes()[..common]
                    .iter()
                    .filter(|b| **b == b'\n')
                    .count();
                eprintln!(
                    "{}:{line}: FORMAT: run fmt --write to apply standard formatting",
                    path.display()
                );
                dirty = true;
            }
            Some("--write") if source != formatted => {
                replace(
                    &path,
                    &source,
                    &formatted,
                    "fmt",
                    crate::limits::source_file_bytes(),
                )?;
                println!("Formatted {}", path.display());
            }
            None => std::io::stdout().lock().write_all(formatted.as_bytes())?,
            _ => (),
        }
    }
    if dirty {
        return Err("format check failed; no files changed".into());
    }
    Ok(())
}

/// Read a file of at most `limit` bytes as UTF-8.
pub(crate) fn read(path: &Path, limit: usize) -> Result<String, Box<dyn std::error::Error>> {
    let mut source = String::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut source)?;
    if source.len() > limit {
        return Err(format!("{}: file exceeds {} KiB", path.display(), limit / 1024).into());
    }
    Ok(source)
}

/// The metadata of a file `command --write` may replace: a regular file that
/// is not a link and not read-only.
pub(crate) fn writable(
    path: &Path,
    command: &str,
) -> Result<fs::Metadata, Box<dyn std::error::Error>> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if !metadata.is_file() || metadata.file_type().is_symlink() || reparse {
        return Err(format!(
            "{command} --write requires regular files, not symlinks or reparse points"
        )
        .into());
    }
    if metadata.permissions().readonly() {
        return Err(format!("{command} --write cannot replace a read-only file").into());
    }
    Ok(metadata)
}

/// Replace `path`, whose content was `original`, with `formatted`. The new
/// content is written beside the file and renamed over it, and only when the
/// file still holds `original`.
pub(crate) fn replace(
    path: &Path,
    original: &str,
    formatted: &str,
    command: &str,
    limit: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let metadata = writable(path, command)?;
    let mut temporary = PathBuf::from(path);
    let mut file = None;
    for attempt in 0..100 {
        temporary.set_file_name(format!(
            ".wodget-{command}-{}-{attempt}.tmp",
            std::process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(opened) => {
                file = Some(opened);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
    }
    let mut file = file.ok_or("cannot allocate a temporary file")?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        file.write_all(formatted.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::set_permissions(&temporary, metadata.permissions())?;
        if read(path, limit)? != original {
            return Err(format!(
                "{} changed while {command} ran; refusing to overwrite",
                path.display()
            )
            .into());
        }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
