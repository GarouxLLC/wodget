use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileSizeEntry {
    pub raw_bytes: u64,
    pub gzip_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleSizeAudit {
    pub runtime_profile: String,
    pub needs_doc_engine: bool,
    pub per_actor_isolation: bool,
    pub has_aggregate_wir: bool,
    pub wir_file_count: usize,
    pub wir_raw_bytes: u64,
    pub wir_gzip_bytes: u64,
    pub dom_shell_raw_bytes: u64,
    pub dom_shell_gzip_bytes: u64,
    pub css_raw_bytes: u64,
    pub css_gzip_bytes: u64,
    pub manifest_raw_bytes: u64,
    pub manifest_gzip_bytes: u64,
    pub assets_raw_bytes: u64,
    pub assets_gzip_bytes: u64,
    pub other_js_raw_bytes: u64,
    pub other_js_gzip_bytes: u64,
    pub app_bundle_raw_bytes: u64,
    pub app_bundle_gzip_bytes: u64,
    pub actor_wasm_file: String,
    pub actor_wasm_raw_bytes: u64,
    pub actor_wasm_gzip_bytes: u64,
    pub broker_wasm_raw_bytes: u64,
    pub broker_wasm_gzip_bytes: u64,
    pub total_with_runtime_raw_bytes: u64,
    pub total_with_runtime_gzip_bytes: u64,
    pub retained_generations_bytes: u64,
    pub per_file: BTreeMap<String, FileSizeEntry>,
}

pub fn gzip_bytes(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).expect("gzip write");
    encoder.finish().expect("gzip finish")
}

pub fn gzip_size(data: &[u8]) -> u64 {
    gzip_bytes(data).len() as u64
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn measure_file(path: &Path) -> Result<FileSizeEntry, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(FileSizeEntry {
        raw_bytes: bytes.len() as u64,
        gzip_bytes: gzip_size(&bytes),
    })
}

/// Parses the WebAssembly binary memory section (section id 5) and returns
/// `(declared_min_pages, declared_max_pages)`.
pub fn wasm_declared_memory_pages(path: &Path) -> Result<(u32, Option<u32>), String> {
    let bytes = fs::read(path).map_err(|e| format!("read wasm {}: {e}", path.display()))?;
    if bytes.len() < 8 || &bytes[..4] != b"\0asm" {
        return Err(format!("invalid wasm magic in {}", path.display()));
    }
    let read_uleb = |pos: &mut usize| -> Result<u32, String> {
        let mut out = 0u32;
        let mut shift = 0u32;
        loop {
            if *pos >= bytes.len() {
                return Err(format!("truncated uleb128 in {}", path.display()));
            }
            let b = bytes[*pos];
            *pos += 1;
            out |= ((b & 0x7f) as u32) << shift;
            if (b & 0x80) == 0 {
                return Ok(out);
            }
            shift += 7;
            if shift >= 35 {
                return Err(format!("overflow uleb128 in {}", path.display()));
            }
        }
    };
    let mut pos = 8usize;
    while pos < bytes.len() {
        let sec_id = bytes[pos];
        pos += 1;
        let sec_len = read_uleb(&mut pos)? as usize;
        let sec_end = pos.saturating_add(sec_len);
        if sec_end > bytes.len() {
            return Err(format!("truncated section {sec_id} in {}", path.display()));
        }
        if sec_id == 5 {
            let mut p = pos;
            let count = read_uleb(&mut p)?;
            if count == 0 {
                return Err(format!("empty memory section in {}", path.display()));
            }
            let flags = bytes[p];
            p += 1;
            let min_pages = read_uleb(&mut p)?;
            let max_pages = if (flags & 0x01) != 0 {
                Some(read_uleb(&mut p)?)
            } else {
                None
            };
            return Ok((min_pages, max_pages));
        }
        pos = sec_end;
    }
    Err(format!("no memory section found in {}", path.display()))
}

/// Reads effective `-zstack-size=...` from `<crate_dir>/.cargo/config.toml` if present.
pub fn read_crate_stack_size(crate_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(crate_dir.join(".cargo/config.toml")).ok()?;
    for token in raw.split(['"', '\'', ' ', '\n', '\r', ',', '[', ']']) {
        if let Some(rest) = token.strip_prefix("-zstack-size=") {
            return Some(format!("-zstack-size={rest}"));
        }
    }
    None
}

fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total = total.saturating_add(dir_bytes(&p));
            } else if let Ok(md) = fs::metadata(&p) {
                total = total.saturating_add(md.len());
            }
        }
    }
    total
}

fn collect_active_files(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, FileSizeEntry>,
) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Skip internal publication lock / generation retention metadata directories.
        if name.starts_with(".wodget-") {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_active_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, measure_file(&path)?);
        }
    }
    Ok(())
}

pub fn audit_bundle(
    bundle_dir: &Path,
    runtime_dir: Option<&Path>,
    per_actor_isolation: bool,
) -> Result<BundleSizeAudit, String> {
    let mut per_file = BTreeMap::new();
    collect_active_files(bundle_dir, bundle_dir, &mut per_file)?;
    let retained_generations_bytes = dir_bytes(&bundle_dir.join(".wodget-generations"));

    let manifest_text = fs::read_to_string(bundle_dir.join("manifest.json"))
        .map_err(|e| format!("read manifest.json: {e}"))?;
    let manifest_val: serde_json::Value =
        serde_json::from_str(&manifest_text).map_err(|e| format!("parse manifest.json: {e}"))?;
    let runtime_profile = manifest_val
        .get("runtime_profile")
        .and_then(|v| v.as_str())
        .unwrap_or("core")
        .to_owned();
    let needs_doc_engine = manifest_val
        .get("needs_doc_engine")
        .and_then(|v| v.as_bool())
        .unwrap_or(runtime_profile == "full");
    let has_aggregate_wir = per_file.contains_key("app.wir");

    let mut wir_file_count = 0usize;
    let mut wir_raw = 0u64;
    let mut wir_gz = 0u64;
    let mut dom_raw = 0u64;
    let mut dom_gz = 0u64;
    let mut css_raw = 0u64;
    let mut css_gz = 0u64;
    let mut manifest_raw = 0u64;
    let mut manifest_gz = 0u64;
    let mut assets_raw = 0u64;
    let mut assets_gz = 0u64;
    let mut other_js_raw = 0u64;
    let mut other_js_gz = 0u64;

    for (rel, sz) in &per_file {
        if rel.ends_with(".wir") {
            wir_file_count += 1;
            wir_raw += sz.raw_bytes;
            wir_gz += sz.gzip_bytes;
        } else if rel == "dom-shell.mjs" {
            dom_raw += sz.raw_bytes;
            dom_gz += sz.gzip_bytes;
        } else if rel.ends_with(".mjs") || rel.ends_with(".js") {
            other_js_raw += sz.raw_bytes;
            other_js_gz += sz.gzip_bytes;
        } else if rel.ends_with(".css") {
            css_raw += sz.raw_bytes;
            css_gz += sz.gzip_bytes;
        } else if rel == "manifest.json" {
            manifest_raw += sz.raw_bytes;
            manifest_gz += sz.gzip_bytes;
        } else if rel.starts_with("assets/") {
            assets_raw += sz.raw_bytes;
            assets_gz += sz.gzip_bytes;
        }
    }

    let app_bundle_raw_bytes =
        wir_raw + dom_raw + css_raw + manifest_raw + other_js_raw + assets_raw;
    let app_bundle_gzip_bytes = wir_gz + dom_gz + css_gz + manifest_gz + other_js_gz + assets_gz;

    let actor_wasm_file = if needs_doc_engine || runtime_profile == "full" {
        "actor_wasm_runtime.wasm".to_owned()
    } else {
        "actor_wasm_runtime_core.wasm".to_owned()
    };

    let (actor_wasm_raw, actor_wasm_gz, broker_wasm_raw, broker_wasm_gz) = if let Some(rdir) =
        runtime_dir
    {
        let a_sz = measure_file(&rdir.join(&actor_wasm_file))
            .or_else(|_| measure_file(&rdir.join("actor_wasm_runtime.wasm")))
            .unwrap_or(FileSizeEntry {
                raw_bytes: 0,
                gzip_bytes: 0,
            });
        let b_sz = measure_file(&rdir.join("fetch_broker_wasm.wasm")).unwrap_or(FileSizeEntry {
            raw_bytes: 0,
            gzip_bytes: 0,
        });
        (
            a_sz.raw_bytes,
            a_sz.gzip_bytes,
            b_sz.raw_bytes,
            b_sz.gzip_bytes,
        )
    } else {
        (0, 0, 0, 0)
    };

    Ok(BundleSizeAudit {
        runtime_profile,
        needs_doc_engine,
        per_actor_isolation,
        has_aggregate_wir,
        wir_file_count,
        wir_raw_bytes: wir_raw,
        wir_gzip_bytes: wir_gz,
        dom_shell_raw_bytes: dom_raw,
        dom_shell_gzip_bytes: dom_gz,
        css_raw_bytes: css_raw,
        css_gzip_bytes: css_gz,
        manifest_raw_bytes: manifest_raw,
        manifest_gzip_bytes: manifest_gz,
        assets_raw_bytes: assets_raw,
        assets_gzip_bytes: assets_gz,
        other_js_raw_bytes: other_js_raw,
        other_js_gzip_bytes: other_js_gz,
        app_bundle_raw_bytes,
        app_bundle_gzip_bytes,
        actor_wasm_file,
        actor_wasm_raw_bytes: actor_wasm_raw,
        actor_wasm_gzip_bytes: actor_wasm_gz,
        broker_wasm_raw_bytes: broker_wasm_raw,
        broker_wasm_gzip_bytes: broker_wasm_gz,
        total_with_runtime_raw_bytes: app_bundle_raw_bytes + actor_wasm_raw + broker_wasm_raw,
        total_with_runtime_gzip_bytes: app_bundle_gzip_bytes + actor_wasm_gz + broker_wasm_gz,
        retained_generations_bytes,
        per_file,
    })
}
