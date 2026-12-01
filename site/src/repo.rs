//! Read-only, case-exact access to repository files by `/`-separated path.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Repo {
    root: PathBuf,
    listings: RefCell<BTreeMap<String, Vec<(String, bool)>>>,
}

impl Repo {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            listings: RefCell::new(BTreeMap::new()),
        }
    }

    fn native(&self, path: &str) -> PathBuf {
        path.split('/')
            .filter(|s| !s.is_empty())
            .fold(self.root.clone(), |p, s| p.join(s))
    }

    /// Entries of a directory as `(name, is_dir)`, sorted by name.
    fn listing(&self, dir: &str) -> Vec<(String, bool)> {
        if let Some(entries) = self.listings.borrow().get(dir) {
            return entries.clone();
        }
        let mut entries: Vec<(String, bool)> = fs::read_dir(self.native(dir))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let is_dir = entry.file_type().ok()?.is_dir();
                Some((name, is_dir))
            })
            .collect();
        entries.sort();
        self.listings
            .borrow_mut()
            .insert(dir.to_owned(), entries.clone());
        entries
    }

    /// `Some(is_dir)` when the path exists with exactly this spelling. Hosts
    /// that serve the site are case-sensitive even when the checkout is not.
    pub fn kind(&self, path: &str) -> Option<bool> {
        if path.is_empty() {
            return Some(true);
        }
        let mut dir = String::new();
        let mut is_dir = true;
        for segment in path.split('/') {
            if !is_dir {
                return None;
            }
            let (_, entry_is_dir) = self
                .listing(&dir)
                .into_iter()
                .find(|(name, _)| name == segment)?;
            is_dir = entry_is_dir;
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(segment);
        }
        Some(is_dir)
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        if self.kind(path) != Some(false) {
            return Err(format!("{path} is not a file in the repository"));
        }
        fs::read(self.native(path)).map_err(|e| format!("cannot read {path}: {e}"))
    }

    /// UTF-8 text with CRLF line endings normalized to LF, so a Windows
    /// checkout produces the same pages as a Unix one.
    pub fn read_text(&self, path: &str) -> Result<String, String> {
        String::from_utf8(self.read(path)?)
            .map(|text| text.replace("\r\n", "\n"))
            .map_err(|_| format!("{path} is not UTF-8 text"))
    }

    /// Every file below a directory, recursively, sorted; hidden entries and
    /// build outputs are skipped.
    pub fn files_below(&self, dir: &str) -> Vec<String> {
        let mut out = Vec::new();
        for (name, is_dir) in self.listing(dir) {
            if name.starts_with('.') || name == "target" {
                continue;
            }
            let path = format!("{dir}/{name}");
            if is_dir {
                out.extend(self.files_below(&path));
            } else {
                out.push(path);
            }
        }
        out
    }
}

/// Join a relative reference to a directory, rejecting escapes from the root.
pub fn normalize(base_dir: &str, reference: &str) -> Result<String, String> {
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    for segment in reference.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts
                    .pop()
                    .ok_or_else(|| format!("`{reference}` leaves the repository"))?;
            }
            other => parts.push(other),
        }
    }
    Ok(parts.join("/"))
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}
