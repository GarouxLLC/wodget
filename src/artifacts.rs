//! Versioned text/binary artifacts and their separately owned write boundary.
mod writer;
use crate::Diagnostic;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const BUNDLE_SCHEMA: u32 = 1;
pub const BUNDLE_MANIFEST: &str = "bundle.json";
// 256 assets can each retain eight distinct notices, plus generated text files.
pub const MAX_BUNDLE_ENTRIES: usize = crate::limits::DEFAULT.bundle_entries;

#[derive(Clone, Debug)]
pub struct BinaryArtifact {
    bytes: Vec<u8>,
    mime: &'static str,
}
impl BinaryArtifact {
    pub fn image(bytes: Vec<u8>) -> Result<Self, Diagnostic> {
        let (format, _) = crate::assets::validate_image(&bytes)?;
        Ok(Self {
            bytes,
            mime: format.mime(),
        })
    }
    pub fn font(bytes: Vec<u8>) -> Result<Self, Diagnostic> {
        let format = crate::assets::validate_font(&bytes)?;
        Ok(Self {
            bytes,
            mime: format.mime(),
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn mime(&self) -> &'static str {
        self.mime
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Text,
    Binary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleEntry {
    pub path: String,
    pub kind: EntryKind,
    pub bytes: usize,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    pub schema: u32,
    pub entries: Vec<BundleEntry>,
}
impl BundleManifest {
    pub fn validate(&self) -> Result<(), Diagnostic> {
        if self.schema != BUNDLE_SCHEMA || self.entries.len() > crate::limits::bundle_entries() {
            return Err(error("unsupported bundle schema or entry limit"));
        }
        let mut names = BTreeSet::new();
        let mut spellings = BTreeMap::new();
        let mut previous: Option<&str> = None;
        let mut binary_bytes = 0usize;
        let mut binary_count = 0usize;
        for entry in &self.entries {
            if !portable_path(&entry.path)
                || entry
                    .path
                    .split('/')
                    .next()
                    .unwrap()
                    .eq_ignore_ascii_case(BUNDLE_MANIFEST)
                || previous.is_some_and(|old| old >= entry.path.as_str())
                || !names.insert(entry.path.to_ascii_lowercase())
                || entry.sha256.len() != 64
                || !entry
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(error("invalid, duplicate or unsorted artifact path/digest"));
            }
            previous = Some(&entry.path);
            for end in entry
                .path
                .match_indices('/')
                .map(|(index, _)| index)
                .chain([entry.path.len()])
            {
                let prefix = &entry.path[..end];
                if spellings
                    .insert(prefix.to_ascii_lowercase(), prefix)
                    .is_some_and(|old| old != prefix)
                {
                    return Err(error("artifact paths use inconsistent directory spelling"));
                }
            }
            match entry.kind {
                EntryKind::Text if entry.mime.is_none() => (),
                EntryKind::Binary
                    if entry.mime.as_deref().is_some_and(|mime| {
                        [
                            "image/png",
                            "image/jpeg",
                            "image/webp",
                            "font/ttf",
                            "font/woff2",
                        ]
                        .contains(&mime)
                    }) =>
                {
                    let maximum = if entry.mime.as_deref().unwrap().starts_with("image/") {
                        crate::limits::asset_image_bytes()
                    } else {
                        crate::limits::asset_font_bytes()
                    };
                    if entry.bytes > maximum {
                        return Err(error("binary entry exceeds its format byte limit"));
                    }
                    binary_bytes = binary_bytes.saturating_add(entry.bytes);
                    binary_count += 1;
                }
                _ => return Err(error("invalid artifact kind/MIME combination")),
            }
        }
        if binary_bytes > crate::limits::asset_bundle_bytes()
            || binary_count > crate::limits::asset_count()
        {
            return Err(error("binary bundle exceeds 128 MiB or 256 payloads"));
        }
        for name in &names {
            for (index, _) in name.match_indices('/') {
                if names.contains(&name[..index]) {
                    return Err(error("artifact file/directory collision"));
                }
            }
        }
        Ok(())
    }
}

/// Existing text callers retain direct access without binary-to-UTF8 conversion.
pub struct Artifacts {
    pub limits: crate::limits::CompilerLimits,
    pub files: BTreeMap<String, String>,
    pub binary_files: BTreeMap<String, BinaryArtifact>,
    pub warnings: Vec<Diagnostic>,
}
impl Default for Artifacts {
    fn default() -> Self {
        Self {
            limits: crate::limits::CompilerLimits::current(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }
}
impl Artifacts {
    pub fn manifest(&self) -> Result<BundleManifest, Diagnostic> {
        self.limits.run(|| self.manifest_scoped())
    }
    fn manifest_scoped(&self) -> Result<BundleManifest, Diagnostic> {
        let mut entries = Vec::new();
        for (path, text) in &self.files {
            entries.push(BundleEntry {
                path: path.clone(),
                kind: EntryKind::Text,
                bytes: text.len(),
                sha256: digest(text.as_bytes()),
                mime: None,
            });
        }
        for (path, binary) in &self.binary_files {
            entries.push(BundleEntry {
                path: path.clone(),
                kind: EntryKind::Binary,
                bytes: binary.bytes.len(),
                sha256: digest(&binary.bytes),
                mime: Some(binary.mime.into()),
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let result = BundleManifest {
            schema: BUNDLE_SCHEMA,
            entries,
        };
        result.validate()?;
        Ok(result)
    }
    pub fn write_to(&self, directory: &Path) -> std::io::Result<()> {
        self.limits.run(|| writer::write(self, directory))
    }
    pub fn bytes(&self, path: &str) -> Option<&[u8]> {
        self.files
            .get(path)
            .map(|text| text.as_bytes())
            .or_else(|| self.binary_files.get(path).map(BinaryArtifact::bytes))
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn error(message: &str) -> Diagnostic {
    Diagnostic::new("BUNDLE", message, 0, 0)
}

/// Portable relative paths, including Windows aliases and device names.
pub(crate) fn portable_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= crate::limits::bundle_path_bytes()
        && path.split('/').count() <= crate::limits::bundle_path_segments()
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && !matches!(
                    part.split('.')
                        .next()
                        .unwrap()
                        .to_ascii_uppercase()
                        .as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                )
        })
}
