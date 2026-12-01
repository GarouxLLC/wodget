//! Pure symbol-to-content-addressed asset packaging over acquired byte snapshots.
use super::Dimensions;
use crate::{
    Diagnostic,
    artifacts::{Artifacts, BinaryArtifact, digest},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Image,
    Font,
}

#[derive(Clone, Debug)]
pub struct AssetInput {
    pub symbol: String,
    pub kind: AssetKind,
    pub path: String,
    pub licenses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetEntry {
    pub symbol: String,
    pub kind: AssetKind,
    pub path: String,
    pub sha256: String,
    pub bytes: usize,
    pub mime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub licenses: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetManifest {
    pub schema: u32,
    pub assets: Vec<AssetEntry>,
}
#[derive(Clone)]
pub struct AssetBundle {
    pub manifest: AssetManifest,
    pub payloads: BTreeMap<String, BinaryArtifact>,
    pub licenses: BTreeMap<String, String>,
}

fn error(message: &str) -> Diagnostic {
    super::error("ASSET_BUNDLE", message)
}
pub fn content_path(path: &str, folder: &str, extension: &str) -> bool {
    path.strip_prefix(&format!("{folder}/"))
        .and_then(|p| p.strip_suffix(&format!(".{extension}")))
        .is_some_and(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

impl AssetManifest {
    /// Structural checks precede byte acquisition. Every payload must additionally
    /// pass verify_payload; metadata does not override the acquired bytes.
    pub fn validate(&self) -> Result<(), Diagnostic> {
        if self.schema != 1 || self.assets.len() > crate::limits::asset_count() {
            return Err(error("unsupported asset manifest schema or count"));
        }
        let mut previous: Option<&str> = None;
        for entry in &self.assets {
            if entry.symbol.is_empty()
                || entry.symbol.len() > crate::limits::asset_symbol_bytes()
                || entry.symbol.chars().any(char::is_control)
                || previous.is_some_and(|p| p >= entry.symbol.as_str())
            {
                return Err(error("asset symbols must be unique and lexically sorted"));
            }
            previous = Some(&entry.symbol);
            let extension = match (entry.kind, entry.mime.as_str()) {
                (AssetKind::Image, "image/png") => "png",
                (AssetKind::Image, "image/jpeg") => "jpg",
                (AssetKind::Image, "image/webp") => "webp",
                (AssetKind::Font, "font/ttf") => "ttf",
                (AssetKind::Font, "font/woff2") => "woff2",
                _ => return Err(error("asset kind/MIME mismatch")),
            };
            if !content_path(&entry.path, "assets", extension)
                || entry.path != format!("assets/{}.{extension}", entry.sha256)
            {
                return Err(error("invalid content-addressed asset path/digest"));
            }
            if entry.bytes
                > match entry.kind {
                    AssetKind::Image => crate::limits::asset_image_bytes(),
                    AssetKind::Font => crate::limits::asset_font_bytes(),
                }
            {
                return Err(error("asset byte limit"));
            }
            match entry.kind {
                AssetKind::Image => {
                    super::dimensions(
                        entry
                            .width
                            .ok_or_else(|| error("missing image dimensions"))?,
                        entry
                            .height
                            .ok_or_else(|| error("missing image dimensions"))?,
                    )?;
                }
                AssetKind::Font => {
                    if entry.width.is_some() || entry.height.is_some() {
                        return Err(error("fonts may not declare image dimensions"));
                    }
                }
            }
            if entry.licenses.len() > crate::limits::asset_licenses()
                || entry.licenses.windows(2).any(|p| p[0] >= p[1])
                || entry
                    .licenses
                    .iter()
                    .any(|p| !content_path(p, "licenses", "txt"))
            {
                return Err(error("invalid or unsorted license paths"));
            }
        }
        Ok(())
    }
}
impl AssetEntry {
    pub fn verify_payload(&self, bytes: &[u8]) -> Result<(), Diagnostic> {
        if bytes.len() != self.bytes || digest(bytes) != self.sha256 {
            return Err(error("asset byte length or digest mismatch"));
        }
        let (mime, size) = match self.kind {
            AssetKind::Image => {
                let (format, size) = super::validate_image(bytes)?;
                (format.mime(), Some(size))
            }
            AssetKind::Font => (super::validate_font(bytes)?.mime(), None),
        };
        if mime != self.mime
            || size.map(|d| d.width) != self.width
            || size.map(|d| d.height) != self.height
        {
            return Err(error("asset metadata does not match validated bytes"));
        }
        Ok(())
    }
}

pub fn build<B: AsRef<[u8]>>(
    inputs: &[AssetInput],
    snapshots: &BTreeMap<String, B>,
) -> Result<AssetBundle, Diagnostic> {
    if inputs.len() > crate::limits::asset_count() {
        return Err(error("more than 256 declared assets"));
    }
    let mut bundle = AssetBundle {
        manifest: AssetManifest {
            schema: 1,
            assets: vec![],
        },
        payloads: BTreeMap::new(),
        licenses: BTreeMap::new(),
    };
    let mut distinct = BTreeSet::new();
    let mut total = 0usize;
    let mut facts = BTreeMap::new();
    let mut charge = |hash: &str, length: usize| -> Result<(), Diagnostic> {
        if distinct.insert(hash.to_owned()) {
            total = total.saturating_add(length);
        }
        if total > crate::limits::asset_bundle_bytes() {
            return Err(error("distinct asset/license bytes exceed 128 MiB"));
        }
        Ok(())
    };
    for input in inputs {
        if !crate::artifacts::portable_path(&input.path)
            || input.licenses.len() > crate::limits::asset_licenses()
        {
            return Err(error("invalid asset input path/license count"));
        }
        let bytes = snapshots
            .get(&input.path)
            .ok_or_else(|| error("missing acquired asset snapshot"))?
            .as_ref();
        let key = (input.path.clone(), input.kind);
        if !facts.contains_key(&key) {
            let (mime, extension, size) = match input.kind {
                AssetKind::Image => {
                    let (format, size) = super::validate_image(bytes)?;
                    (format.mime(), format.extension(), Some(size))
                }
                AssetKind::Font => {
                    let format = super::validate_font(bytes)?;
                    (format.mime(), format.extension(), None)
                }
            };
            facts.insert(key.clone(), (mime, extension, size, digest(bytes)));
        }
        let (mime, extension, size, hash) = facts[&key].clone();
        charge(&hash, bytes.len())?;
        let path = format!("assets/{hash}.{extension}");
        let mut licenses = BTreeSet::new();
        for license in &input.licenses {
            if !crate::artifacts::portable_path(license) {
                return Err(error("invalid license input path"));
            }
            let bytes = snapshots
                .get(license)
                .ok_or_else(|| error("missing acquired license snapshot"))?
                .as_ref();
            if bytes.is_empty() || bytes.len() > crate::limits::asset_license_bytes() {
                return Err(error("license must contain 1..262144 UTF-8 bytes"));
            }
            let text = std::str::from_utf8(bytes).map_err(|_| error("license must be UTF-8"))?;
            if text.contains('\0') {
                return Err(error("license contains NUL"));
            }
            let hash = digest(bytes);
            charge(&hash, bytes.len())?;
            let path = format!("licenses/{hash}.txt");
            licenses.insert(path.clone());
            bundle.licenses.entry(path).or_insert_with(|| text.into());
        }
        if !bundle.payloads.contains_key(&path) {
            let payload = match input.kind {
                AssetKind::Image => BinaryArtifact::image(bytes.to_vec())?,
                AssetKind::Font => BinaryArtifact::font(bytes.to_vec())?,
            };
            bundle.payloads.insert(path.clone(), payload);
        }
        bundle.manifest.assets.push(AssetEntry {
            symbol: input.symbol.clone(),
            kind: input.kind,
            path,
            sha256: hash,
            bytes: bytes.len(),
            mime: mime.into(),
            width: size.map(|Dimensions { width, .. }| width),
            height: size.map(|Dimensions { height, .. }| height),
            licenses: licenses.into_iter().collect(),
        });
    }
    bundle
        .manifest
        .assets
        .sort_by(|a, b| a.symbol.cmp(&b.symbol));
    bundle.manifest.validate()?;
    Ok(bundle)
}

impl AssetBundle {
    pub fn insert_into(self, artifacts: &mut Artifacts) -> Result<(), Diagnostic> {
        self.manifest.validate()?;
        let mut payloads = BTreeSet::new();
        let mut licenses = BTreeSet::new();
        for entry in &self.manifest.assets {
            let payload = self
                .payloads
                .get(&entry.path)
                .ok_or_else(|| error("missing asset payload"))?;
            entry.verify_payload(payload.bytes())?;
            payloads.insert(&entry.path);
            licenses.extend(entry.licenses.iter());
        }
        if payloads != self.payloads.keys().collect() || licenses != self.licenses.keys().collect()
        {
            return Err(error("asset bundle contains missing or unlisted content"));
        }
        let mut total = self
            .payloads
            .values()
            .map(|payload| payload.bytes().len())
            .sum::<usize>();
        for (path, text) in &self.licenses {
            if text.is_empty()
                || text.len() > crate::limits::asset_license_bytes()
                || text.contains('\0')
                || path != &format!("licenses/{}.txt", digest(text.as_bytes()))
            {
                return Err(error("invalid retained license bytes"));
            }
            total = total.saturating_add(text.len());
        }
        if total > crate::limits::asset_bundle_bytes() {
            return Err(error("asset bundle byte limit"));
        }
        let manifest =
            serde_json::to_string_pretty(&self.manifest).expect("asset manifest serialization");
        if artifacts.files.contains_key("assets.json")
            || artifacts.binary_files.contains_key("assets.json")
            || self
                .payloads
                .keys()
                .chain(self.licenses.keys())
                .any(|path| {
                    artifacts.files.contains_key(path) || artifacts.binary_files.contains_key(path)
                })
        {
            return Err(error("asset bundle collides with existing artifact paths"));
        }
        // Preflight the combined path namespace before changing the caller's
        // artifacts, including case aliases and file/directory conflicts.
        let mut combined = artifacts.manifest()?;
        for (path, bytes, mime) in self
            .payloads
            .iter()
            .map(|(path, payload)| (path.as_str(), payload.bytes(), Some(payload.mime())))
            .chain(
                self.licenses
                    .iter()
                    .map(|(path, text)| (path.as_str(), text.as_bytes(), None)),
            )
            .chain(std::iter::once(("assets.json", manifest.as_bytes(), None)))
        {
            combined.entries.push(crate::artifacts::BundleEntry {
                path: path.into(),
                bytes: bytes.len(),
                sha256: digest(bytes),
                kind: if mime.is_some() {
                    crate::artifacts::EntryKind::Binary
                } else {
                    crate::artifacts::EntryKind::Text
                },
                mime: mime.map(str::to_owned),
            });
        }
        combined.entries.sort_by(|a, b| a.path.cmp(&b.path));
        combined.validate()?;
        artifacts.files.insert("assets.json".into(), manifest);
        artifacts.files.extend(self.licenses);
        artifacts.binary_files.extend(self.payloads);
        Ok(())
    }
}
