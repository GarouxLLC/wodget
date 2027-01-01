//! Loopback-only static development server, not a production HTTP stack.
use crate::backends::web::host_adapters::is_valid_csp_origin;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// Maximum number of immutable generation metadata/archive indexes retained in
/// `ServeState`'s bounded in-memory cache (Finding 8).
const MAX_CACHED_GENERATIONS: usize = 16;

/// Maximum number of requests served on one persistent HTTP/1.1 keep-alive
/// connection before closing cleanly.
const MAX_KEEPALIVE_REQUESTS: usize = 128;

#[derive(Debug, Default)]
pub struct ServeDiagnostics {
    pub gen_cache_hits: AtomicU64,
    pub gen_cache_misses: AtomicU64,
    pub resource_reads: AtomicU64,
    pub resource_bytes_read: AtomicU64,
    pub asset_bytes_hashed: AtomicU64,
    pub pin_disk_ops: AtomicU64,
    pub pin_refusals: AtomicU64,
}

impl ServeDiagnostics {
    pub fn snapshot(&self) -> ServeDiagnosticsSnapshot {
        ServeDiagnosticsSnapshot {
            gen_cache_hits: self.gen_cache_hits.load(Ordering::Relaxed),
            gen_cache_misses: self.gen_cache_misses.load(Ordering::Relaxed),
            resource_reads: self.resource_reads.load(Ordering::Relaxed),
            resource_bytes_read: self.resource_bytes_read.load(Ordering::Relaxed),
            asset_bytes_hashed: self.asset_bytes_hashed.load(Ordering::Relaxed),
            pin_disk_ops: self.pin_disk_ops.load(Ordering::Relaxed),
            pin_refusals: self.pin_refusals.load(Ordering::Relaxed),
        }
    }

    pub fn reset(&self) {
        self.gen_cache_hits.store(0, Ordering::Relaxed);
        self.gen_cache_misses.store(0, Ordering::Relaxed);
        self.resource_reads.store(0, Ordering::Relaxed);
        self.resource_bytes_read.store(0, Ordering::Relaxed);
        self.asset_bytes_hashed.store(0, Ordering::Relaxed);
        self.pin_disk_ops.store(0, Ordering::Relaxed);
        self.pin_refusals.store(0, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServeDiagnosticsSnapshot {
    pub gen_cache_hits: u64,
    pub gen_cache_misses: u64,
    pub resource_reads: u64,
    pub resource_bytes_read: u64,
    pub asset_bytes_hashed: u64,
    pub pin_disk_ops: u64,
    pub pin_refusals: u64,
}

/// Builds the HTTP `Content-Security-Policy` header for a WASM bundle,
/// matching `crate::backends::wasm::bundle`'s `<meta>` CSP byte-for-byte.
fn build_wasm_csp(
    has_fonts: bool,
    origins: &std::collections::BTreeMap<String, usize>,
    img_origins: &[String],
) -> std::io::Result<String> {
    let mut connect_src = String::from("'self'");
    for origin in origins.keys() {
        if !is_valid_csp_origin(origin) {
            return Err(std::io::Error::other(format!(
                "invalid origin in wasm manifest: {origin:?}"
            )));
        }
        connect_src.push(' ');
        connect_src.push_str(origin);
    }
    let mut sorted_img_origins = std::collections::BTreeSet::new();
    for origin in img_origins {
        if !is_valid_csp_origin(origin) {
            return Err(std::io::Error::other(format!(
                "invalid img origin in wasm manifest: {origin:?}"
            )));
        }
        sorted_img_origins.insert(origin.as_str());
    }
    let mut img_src = String::from("'self'");
    for origin in sorted_img_origins {
        img_src.push(' ');
        img_src.push_str(origin);
    }
    let font_policy = if has_fonts { "'self'" } else { "'none'" };
    Ok(format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src {connect_src}; img-src {img_src}; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'"
    ))
}

fn is_regular_non_symlink(path: &std::path::Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    meta.is_file() && !meta.file_type().is_symlink() && !reparse
}

/// Validates a root-level `.wasm` filename (`/<ASCII [A-Za-z0-9._-]+>.wasm`)
/// without path separators, backslashes, null bytes, leading dots, or `..`.
fn safe_root_wasm_filename(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    let stem = name.strip_suffix(".wasm")?;
    if stem.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.contains("..")
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(name)
}

/// Validates a compiler-owned root-level `.wir` filename: `/app.wir` or
/// `/actor-<u32>.wir` (canonical base-10 index without leading zeros) without
/// path separators, backslashes, null bytes, leading dots, or `..`.
fn safe_root_wir_filename(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    if name == "app.wir" {
        return Some(name);
    }
    let rest = name.strip_prefix("actor-")?;
    let digits = rest.strip_suffix(".wir")?;
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
        || digits.parse::<u32>().is_err()
    {
        return None;
    }
    Some(name)
}

pub fn serve(directory: PathBuf, port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    serve_mode(
        directory,
        listener,
        false,
        Some("Wodget"),
        crate::backends::wasm::DEFAULT_PIN_LEASE_TTL_SECS.saturating_mul(1000),
        Arc::new(ServeDiagnostics::default()),
    )
}
pub fn serve_listener(directory: PathBuf, listener: TcpListener) -> std::io::Result<()> {
    serve_mode(
        directory,
        listener,
        false,
        None,
        crate::backends::wasm::DEFAULT_PIN_LEASE_TTL_SECS.saturating_mul(1000),
        Arc::new(ServeDiagnostics::default()),
    )
}
pub fn serve_listener_with_pin_ttl_ms(
    directory: PathBuf,
    listener: TcpListener,
    pin_ttl_ms: u64,
) -> std::io::Result<()> {
    serve_mode(
        directory,
        listener,
        false,
        None,
        pin_ttl_ms,
        Arc::new(ServeDiagnostics::default()),
    )
}
pub fn serve_listener_with_diagnostics(
    directory: PathBuf,
    listener: TcpListener,
    pin_ttl_ms: u64,
    diagnostics: Arc<ServeDiagnostics>,
) -> std::io::Result<()> {
    serve_mode(directory, listener, false, None, pin_ttl_ms, diagnostics)
}
pub fn serve_fixture_listener(directory: PathBuf, listener: TcpListener) -> std::io::Result<()> {
    serve_mode(
        directory,
        listener,
        true,
        None,
        crate::backends::wasm::DEFAULT_PIN_LEASE_TTL_SECS.saturating_mul(1000),
        Arc::new(ServeDiagnostics::default()),
    )
}
pub fn serve_crm(directory: PathBuf, port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    serve_mode(
        directory,
        listener,
        true,
        Some("Synthetic CRM"),
        crate::backends::wasm::DEFAULT_PIN_LEASE_TTL_SECS.saturating_mul(1000),
        Arc::new(ServeDiagnostics::default()),
    )
}
struct ServeState {
    directory: PathBuf,
    port: u16,
    fixture: Option<Mutex<crate::fixture::Fixture>>,
    is_wasm: bool,
    routes: Vec<crate::web::navigation::Plan>,
    assets: BTreeMap<String, crate::assets::delivery::ServedAsset>,
    base: crate::web::ApplicationBase,
    pin_ttl_ms: u64,
    wasm_cache: Mutex<WasmGenCache>,
    pin_cache: Mutex<BTreeMap<String, u64>>,
    diagnostics: Arc<ServeDiagnostics>,
}

fn server_now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default)]
struct WasmGenCache {
    entries: BTreeMap<String, Arc<CachedWasmGeneration>>,
    order: VecDeque<String>,
}

impl WasmGenCache {
    fn get(&self, gen_id: &str) -> Option<Arc<CachedWasmGeneration>> {
        self.entries.get(gen_id).cloned()
    }

    fn remove(&mut self, gen_id: &str) {
        self.entries.remove(gen_id);
        self.order.retain(|id| id != gen_id);
    }

    fn insert(&mut self, gen_id: String, value: Arc<CachedWasmGeneration>) {
        if let std::collections::btree_map::Entry::Occupied(mut e) =
            self.entries.entry(gen_id.clone())
        {
            e.insert(value);
            return;
        }
        while self.entries.len() >= MAX_CACHED_GENERATIONS {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            } else {
                break;
            }
        }
        self.order.push_back(gen_id.clone());
        self.entries.insert(gen_id, value);
    }
}

enum GenerationReadSource {
    Archive(Arc<crate::backends::wasm::GenerationArchive>),
    Directory(PathBuf),
}

impl GenerationReadSource {
    fn contains_entry(&self, rel: &str) -> bool {
        match self {
            GenerationReadSource::Archive(arch) => arch.index.entries.contains_key(rel),
            GenerationReadSource::Directory(dir) => dir.join(rel).is_file(),
        }
    }

    fn read_entry(
        &self,
        rel_path: &str,
        max_bytes: usize,
        diag: Option<&ServeDiagnostics>,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let clean = rel_path.trim_start_matches("./");
        if !crate::artifacts::portable_path(clean) {
            return Ok(None);
        }
        let res = match self {
            GenerationReadSource::Archive(archive) => archive.read_entry(clean, max_bytes),
            GenerationReadSource::Directory(dir) => {
                let full = dir.join(clean);
                if !is_regular_non_symlink(&full) {
                    return Ok(None);
                }
                read_bounded_regular_file(&full, max_bytes).map(Some)
            }
        };
        if let (Some(d), Ok(Some(bytes))) = (diag, &res) {
            d.resource_reads.fetch_add(1, Ordering::Relaxed);
            d.resource_bytes_read
                .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        res
    }
}

enum IndexedAssetEntry {
    ManifestJson,
    Asset(crate::assets::bundle::AssetEntry),
    License,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ArchiveFileSig {
    len: u64,
    modified: Option<std::time::SystemTime>,
    trailer: [u8; 32],
}

fn read_archive_file_sig(path: &Path) -> Option<ArchiveFileSig> {
    use std::io::Seek as _;
    let meta = fs::symlink_metadata(path).ok()?;
    let len = meta.len();
    if len < 32 {
        return None;
    }
    let mut f = fs::File::open(path).ok()?;
    f.seek(std::io::SeekFrom::End(-32)).ok()?;
    let mut trailer = [0u8; 32];
    f.read_exact(&mut trailer).ok()?;
    Some(ArchiveFileSig {
        len,
        modified: meta.modified().ok(),
        trailer,
    })
}

struct CachedWasmGeneration {
    meta: WasmGenerationMeta,
    source: GenerationReadSource,
    archive_sig: Option<ArchiveFileSig>,
}

#[derive(serde::Deserialize)]
struct WasmServeActorModule {
    #[serde(default)]
    wir: Option<String>,
}

#[derive(serde::Deserialize)]
struct WasmServeAdapterModule {
    #[serde(default)]
    module: String,
    #[serde(default)]
    bytes: usize,
    #[serde(default)]
    sha256: String,
}

#[derive(serde::Deserialize)]
struct WasmServeRuntime {
    #[serde(default)]
    wir: Option<String>,
    #[serde(default)]
    actor_modules: Option<Vec<WasmServeActorModule>>,
    #[serde(default)]
    adapters: BTreeMap<String, WasmServeAdapterModule>,
}

#[derive(serde::Deserialize)]
struct WasmServeAsset {
    #[serde(default)]
    mime: String,
    #[serde(default)]
    path: String,
}

#[derive(serde::Deserialize)]
struct WasmServeManifest {
    #[serde(default)]
    base_path: Option<String>,
    #[serde(default)]
    navigation_routes: Vec<crate::web::navigation::Plan>,
    #[serde(default)]
    origins: std::collections::BTreeMap<String, usize>,
    #[serde(default)]
    img_origins: Vec<String>,
    #[serde(default)]
    host_ops: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    artifacts: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    published_files: Vec<String>,
    #[serde(default)]
    assets: std::collections::BTreeMap<String, WasmServeAsset>,
    #[serde(default)]
    runtime: Option<WasmServeRuntime>,
}

struct WasmGenerationMeta {
    gen_id: Option<String>,
    base: crate::web::ApplicationBase,
    routes: Vec<crate::web::navigation::Plan>,
    wasm_csp: String,
    wir_files: Option<BTreeSet<String>>,
    adapter_files: BTreeMap<String, (usize, String)>,
    published_files: BTreeSet<String>,
    asset_paths: Vec<String>,
    asset_index: BTreeMap<String, IndexedAssetEntry>,
}

fn parse_application_base_bytes(bytes: &[u8]) -> std::io::Result<crate::web::ApplicationBase> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Application {
        schema_version: u32,
        base: String,
    }
    let application: Application = serde_json::from_slice(bytes).map_err(std::io::Error::other)?;
    if application.schema_version != 1 {
        return Err(std::io::Error::other("unsupported application manifest"));
    }
    crate::web::ApplicationBase::parse(&application.base).map_err(std::io::Error::other)
}

fn read_bounded_regular_file(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    if !is_regular_non_symlink(path) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("missing or non-regular file `{}`", path.display()),
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(std::io::Error::other(format!(
            "file `{}` exceeds maximum allowed size",
            path.display()
        )));
    }
    Ok(bytes)
}

fn read_optional_application_base(
    directory: &Path,
) -> std::io::Result<Option<crate::web::ApplicationBase>> {
    let application = directory.join("application.json");
    if !application.exists() {
        return Ok(None);
    }
    let bytes = read_bounded_regular_file(&application, 2048)?;
    parse_application_base_bytes(&bytes).map(Some)
}

fn build_asset_index_from_source(
    source: &GenerationReadSource,
    diag: &ServeDiagnostics,
) -> std::io::Result<(BTreeMap<String, IndexedAssetEntry>, bool)> {
    let mut index = BTreeMap::new();
    let Some(bytes) = source.read_entry(
        "assets.json",
        crate::limits::asset_manifest_bytes(),
        Some(diag),
    )?
    else {
        return Ok((index, false));
    };
    let manifest: crate::assets::bundle::AssetManifest =
        serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
    manifest.validate().map_err(std::io::Error::other)?;
    let mut has_fonts = false;
    for entry in manifest.assets {
        if entry.mime.starts_with("font/") {
            has_fonts = true;
        }
        for lic in &entry.licenses {
            index
                .entry(lic.clone())
                .or_insert(IndexedAssetEntry::License);
        }
        index
            .entry(entry.path.clone())
            .or_insert(IndexedAssetEntry::Asset(entry));
    }
    index.insert("assets.json".to_owned(), IndexedAssetEntry::ManifestJson);
    Ok((index, has_fonts))
}

fn extract_manifest_wir_files(manifest: &WasmServeManifest) -> std::collections::BTreeSet<String> {
    let mut declared = std::collections::BTreeSet::new();
    let mut record = |raw: &str| {
        let cleaned = raw.trim_start_matches("./");
        if crate::artifacts::portable_path(cleaned)
            && safe_root_wir_filename(&format!("/{cleaned}")).is_some()
        {
            declared.insert(cleaned.to_owned());
        }
    };
    for key in manifest.artifacts.keys() {
        if key.ends_with(".wir") {
            record(key);
        }
    }
    if let Some(rt) = &manifest.runtime {
        if let Some(wir) = rt.wir.as_deref() {
            record(wir);
        }
        if let Some(mods) = &rt.actor_modules {
            for m in mods {
                if let Some(wir) = m.wir.as_deref() {
                    record(wir);
                }
            }
        }
    }
    declared
}

fn build_wasm_generation_meta(
    source: &GenerationReadSource,
    gen_id: Option<String>,
    manifest_bytes: Option<&[u8]>,
    diag: &ServeDiagnostics,
) -> std::io::Result<WasmGenerationMeta> {
    let parsed_manifest = match manifest_bytes {
        Some(bytes) => Some(
            serde_json::from_slice::<WasmServeManifest>(bytes).map_err(std::io::Error::other)?,
        ),
        None => None,
    };

    // Parse ONLY the small `assets.json` metadata index once per generation
    // (never reading or hashing all asset payloads on startup or per request).
    let (asset_index, index_has_fonts) = build_asset_index_from_source(source, diag)?;
    let has_fonts = parsed_manifest
        .as_ref()
        .is_some_and(|m| m.assets.values().any(|a| a.mime.starts_with("font/")))
        || index_has_fonts;

    let empty_origins = BTreeMap::new();
    let origins = parsed_manifest
        .as_ref()
        .map(|manifest| &manifest.origins)
        .unwrap_or(&empty_origins);
    let img_origins = parsed_manifest
        .as_ref()
        .map(|manifest| manifest.img_origins.as_slice())
        .unwrap_or(&[]);
    let mut wasm_csp = build_wasm_csp(has_fonts, origins, img_origins)?;
    if let Some(m) = &parsed_manifest {
        wasm_csp.push_str(&crate::web::document_preview::csp(
            m.host_ops
                .values()
                .filter(|v| v["adapter"] == "document_preview")
                .filter_map(|v| v.get("configuration")),
        ));
    }

    // Read `application.json` and `routes.json` strictly from this generation's
    // immutable snapshot (never substituting mutable root files for an older pin!).
    let base = if let Some(app_bytes) = source.read_entry("application.json", 2048, Some(diag))? {
        parse_application_base_bytes(&app_bytes)?
    } else if let Some(base_path) = parsed_manifest
        .as_ref()
        .and_then(|manifest| manifest.base_path.as_deref())
    {
        crate::web::ApplicationBase::parse(base_path).map_err(std::io::Error::other)?
    } else {
        crate::web::ApplicationBase::default()
    };

    let routes: Vec<crate::web::navigation::Plan> =
        if let Some(route_bytes) = source.read_entry("routes.json", 2_000_000, Some(diag))? {
            serde_json::from_slice(&route_bytes).map_err(std::io::Error::other)?
        } else if let Some(manifest) = parsed_manifest.as_ref() {
            manifest.navigation_routes.clone()
        } else {
            vec![]
        };

    let wir_files = parsed_manifest.as_ref().map(extract_manifest_wir_files);
    let mut adapter_files: BTreeMap<String, (usize, String)> = BTreeMap::new();
    if let Some(rt) = parsed_manifest.as_ref().and_then(|m| m.runtime.as_ref()) {
        for adapter in rt.adapters.values() {
            let cleaned = adapter.module.trim_start_matches("./");
            if crate::artifacts::portable_path(cleaned)
                && cleaned.ends_with(".mjs")
                && adapter.bytes > 0
                && adapter.sha256.len() == 64
                && adapter
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            {
                adapter_files.insert(cleaned.to_owned(), (adapter.bytes, adapter.sha256.clone()));
            }
        }
    }
    let published_files: BTreeSet<String> = parsed_manifest
        .as_ref()
        .map(|m| m.published_files.iter().cloned().collect())
        .unwrap_or_default();
    let asset_paths: Vec<String> = parsed_manifest
        .as_ref()
        .map(|m| {
            m.assets
                .values()
                .filter(|a| !a.path.is_empty() && crate::artifacts::portable_path(&a.path))
                .map(|a| a.path.clone())
                .collect()
        })
        .unwrap_or_default();

    Ok(WasmGenerationMeta {
        gen_id,
        base,
        routes,
        wasm_csp,
        wir_files,
        adapter_files,
        published_files,
        asset_paths,
        asset_index,
    })
}

fn load_or_cache_generation(
    directory: &Path,
    gen_id: &str,
    cache: &Mutex<WasmGenCache>,
    diag: &ServeDiagnostics,
) -> std::io::Result<Arc<CachedWasmGeneration>> {
    let archive_path =
        crate::backends::wasm::resolve_generation_archive_path(directory, gen_id).ok();
    let current_sig = archive_path.as_deref().and_then(read_archive_file_sig);
    {
        let mut guard = cache.lock().expect("wasm_cache lock");
        if let Some(hit) = guard.get(gen_id) {
            if hit.archive_sig == current_sig {
                diag.gen_cache_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(hit);
            }
            guard.remove(gen_id);
        }
    }
    diag.gen_cache_misses.fetch_add(1, Ordering::Relaxed);
    let source =
        if let Ok(archive) = crate::backends::wasm::open_generation_archive(directory, gen_id) {
            GenerationReadSource::Archive(Arc::new(archive))
        } else {
            let gen_dir = crate::backends::wasm::resolve_generation_dir(directory, gen_id)?;
            GenerationReadSource::Directory(gen_dir)
        };
    let manifest_bytes = source
        .read_entry("manifest.json", 2_000_000, Some(diag))?
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("generation `{gen_id}` missing manifest.json"),
            )
        })?;
    let meta = build_wasm_generation_meta(
        &source,
        Some(gen_id.to_owned()),
        Some(&manifest_bytes),
        diag,
    )?;
    let entry = Arc::new(CachedWasmGeneration {
        meta,
        source,
        archive_sig: current_sig,
    });
    cache
        .lock()
        .expect("wasm_cache lock")
        .insert(gen_id.to_owned(), Arc::clone(&entry));
    Ok(entry)
}

/// Loads metadata for the currently active WASM generation under a caller-held
/// `BundleReadLock`.
///
/// For managed bundles (`.wodget-generations/state.json` present), the committed
/// generation snapshot is strictly authoritative — never switching back to
/// mutable flat files when manifests disagree (Finding 1). Flat-only / legacy
/// deployments without generation state continue reading from `directory`.
fn load_active_wasm_generation(
    directory: &Path,
    cache: &Mutex<WasmGenCache>,
    diag: &ServeDiagnostics,
) -> std::io::Result<Arc<CachedWasmGeneration>> {
    if let Some(state) = crate::backends::wasm::read_generation_state(directory)? {
        return load_or_cache_generation(directory, &state.active_generation, cache, diag);
    }

    let root_manifest_path = directory.join("manifest.json");
    let source = GenerationReadSource::Directory(directory.to_path_buf());
    if is_regular_non_symlink(&root_manifest_path) {
        let root_manifest_bytes = read_bounded_regular_file(&root_manifest_path, 2_000_000)?;
        let meta = build_wasm_generation_meta(&source, None, Some(&root_manifest_bytes), diag)?;
        Ok(Arc::new(CachedWasmGeneration {
            meta,
            source,
            archive_sig: None,
        }))
    } else {
        let meta = build_wasm_generation_meta(&source, None, None, diag)?;
        Ok(Arc::new(CachedWasmGeneration {
            meta,
            source,
            archive_sig: None,
        }))
    }
}

/// Ensures a valid navigation pin lease exists for `gen_id`, renewing on disk
/// only when needed (or when `force_disk_check` is true on a document
/// navigation) and failing closed on BOTH capacity refusal and I/O errors
/// (Finding 3).
fn ensure_generation_lease(state: &ServeState, gen_id: &str, force_disk_check: bool) -> bool {
    let now = server_now_unix_ms();
    let half_ttl = state.pin_ttl_ms / 2;
    if !force_disk_check
        && let Some(&valid_until) = state.pin_cache.lock().expect("pin_cache lock").get(gen_id)
        && valid_until >= now.saturating_add(half_ttl).saturating_add(1)
    {
        return true;
    }
    state
        .diagnostics
        .pin_disk_ops
        .fetch_add(1, Ordering::Relaxed);
    match crate::backends::wasm::pin_generation_ms(&state.directory, gen_id, state.pin_ttl_ms) {
        Ok(true) => {
            let mut cache = state.pin_cache.lock().expect("pin_cache lock");
            if cache.len() >= 32 && !cache.contains_key(gen_id) {
                cache.retain(|_, exp| *exp > now);
            }
            cache.insert(gen_id.to_owned(), now.saturating_add(state.pin_ttl_ms));
            true
        }
        Ok(false) | Err(_) => {
            state
                .pin_cache
                .lock()
                .expect("pin_cache lock")
                .remove(gen_id);
            state
                .diagnostics
                .pin_refusals
                .fetch_add(1, Ordering::Relaxed);
            false
        }
    }
}

/// Parses a generation-pinned URL path `<base>_wodget_gen/<gen_id>/<rel_path>`.
/// Returns `Ok(None)` if the path is not a generation-scoped request, `Ok(Some(...))`
/// if well-formed, or `Err(())` if it targets `_wodget_gen` with malformed id/path.
fn parse_generation_request(path: &str) -> Result<Option<(String, &str, &str)>, ()> {
    const MARKER: &str = "/_wodget_gen/";
    let Some(idx) = path.find(MARKER) else {
        if path == "/_wodget_gen" || path.ends_with("/_wodget_gen") {
            return Err(());
        }
        return Ok(None);
    };
    let prefix = &path[..idx];
    let rest = &path[idx + MARKER.len()..];
    let Some((gen_id, rel_path)) = rest.split_once('/') else {
        return Err(());
    };
    if !crate::backends::wasm::is_valid_generation_id(gen_id)
        || rel_path.is_empty()
        || !crate::artifacts::portable_path(rel_path)
    {
        return Err(());
    }
    let prefix_base = format!("{prefix}/");
    Ok(Some((prefix_base, gen_id, rel_path)))
}

/// Rewrites an HTML document so all generation-scoped resource references
/// (`manifest.json`, `dom-shell.mjs`, `app.css`, `stream-swap.mjs`, `app.wir`,
/// and bundled font preloads) resolve under `<base>_wodget_gen/<gen_id>/...`
/// while preserving `data-app-base="<base>"` and `<meta>` CSP unchanged.
fn pin_html_to_generation(html: &str, meta: &WasmGenerationMeta, gen_id: &str) -> String {
    let base = meta.base.as_str();
    let gen_prefix = format!("{base}_wodget_gen/{gen_id}/");
    let mut out = html.to_owned();

    let fixed_replacements = [
        (
            format!("data-wodget-manifest=\"{base}manifest.json\""),
            format!("data-wodget-manifest=\"{gen_prefix}manifest.json\""),
        ),
        (
            "data-wodget-manifest=\"./manifest.json\"".to_owned(),
            format!("data-wodget-manifest=\"{gen_prefix}manifest.json\""),
        ),
        (
            format!("href=\"{base}dom-shell.mjs\""),
            format!("href=\"{gen_prefix}dom-shell.mjs\""),
        ),
        (
            "href=\"./dom-shell.mjs\"".to_owned(),
            format!("href=\"{gen_prefix}dom-shell.mjs\""),
        ),
        (
            format!("src=\"{base}dom-shell.mjs\""),
            format!("src=\"{gen_prefix}dom-shell.mjs\""),
        ),
        (
            "src=\"./dom-shell.mjs\"".to_owned(),
            format!("src=\"{gen_prefix}dom-shell.mjs\""),
        ),
        (
            format!("href=\"{base}app.css\""),
            format!("href=\"{gen_prefix}app.css\""),
        ),
        (
            "href=\"./app.css\"".to_owned(),
            format!("href=\"{gen_prefix}app.css\""),
        ),
        (
            format!("href=\"{base}stream-swap.mjs\""),
            format!("href=\"{gen_prefix}stream-swap.mjs\""),
        ),
        (
            "href=\"./stream-swap.mjs\"".to_owned(),
            format!("href=\"{gen_prefix}stream-swap.mjs\""),
        ),
        (
            format!("src=\"{base}stream-swap.mjs\""),
            format!("src=\"{gen_prefix}stream-swap.mjs\""),
        ),
        (
            "src=\"./stream-swap.mjs\"".to_owned(),
            format!("src=\"{gen_prefix}stream-swap.mjs\""),
        ),
        (
            format!("href=\"{base}app.wir\""),
            format!("href=\"{gen_prefix}app.wir\""),
        ),
        (
            "href=\"./app.wir\"".to_owned(),
            format!("href=\"{gen_prefix}app.wir\""),
        ),
    ];
    for (from, to) in fixed_replacements {
        if out.contains(&from) {
            out = out.replace(&from, &to);
        }
    }
    for asset_path in &meta.asset_paths {
        for from in [
            format!("href=\"{base}{asset_path}\""),
            format!("href=\"./{asset_path}\""),
        ] {
            let to = format!("href=\"{gen_prefix}{asset_path}\"");
            if out.contains(&from) {
                out = out.replace(&from, &to);
            }
        }
    }
    out
}

fn serve_mode(
    directory: PathBuf,
    listener: TcpListener,
    crm: bool,
    announce: Option<&str>,
    pin_ttl_ms: u64,
    diagnostics: Arc<ServeDiagnostics>,
) -> std::io::Result<()> {
    let fixture = if crm {
        Some(Mutex::new(crate::fixture::Fixture::default()))
    } else {
        None
    };
    let directory = directory.canonicalize()?;
    // Finding 1: run safe restart recovery on startup if an interrupted
    // publication left `publish-intent.json`, `flat_sync_pending`, or pending
    // cleanups. Clean bundles skip the write lock completely.
    if crate::backends::wasm::needs_managed_recovery(&directory)? {
        let _ = crate::backends::wasm::recover_managed_bundle(&directory)?;
    }
    let wasm_cache = Mutex::new(WasmGenCache::default());
    let (is_wasm, assets, base, routes) = {
        let _bundle_lock = crate::backends::wasm::acquire_bundle_read_lock(&directory)?;
        let has_gen_state = crate::backends::wasm::read_generation_state(&directory)?.is_some();
        let wasm_manifest_file = directory.join("manifest.json");
        let is_wasm = (has_gen_state
            || is_regular_non_symlink(&directory.join("dom-shell.mjs"))
            || is_regular_non_symlink(&wasm_manifest_file))
            && !directory.join("app.js").is_file();
        if is_wasm {
            // Fail closed before dispatch if manifest.json, state.json, origins,
            // base_path, or assets.json are malformed/tampered at startup.
            let initial = load_active_wasm_generation(&directory, &wasm_cache, &diagnostics)?;
            (true, BTreeMap::new(), initial.meta.base.clone(), vec![])
        } else {
            let assets = crate::assets::delivery::capture(&directory)?;
            let base = read_optional_application_base(&directory)?.unwrap_or_default();
            let feature_file = directory.join("features.json");
            if feature_file.exists() {
                let bytes = read_bounded_regular_file(&feature_file, 16_384).map_err(|_| {
                    std::io::Error::other("UIX_PROFILE: feature manifest too large")
                })?;
                let features: crate::web::profile::Features =
                    serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
                features.validate().map_err(std::io::Error::other)?;
            }
            let route_file = directory.join("routes.json");
            let routes: Vec<crate::web::navigation::Plan> = if route_file.is_file() {
                if fs::metadata(&route_file)?.len() > 2_000_000 {
                    return Err(std::io::Error::other("route manifest too large"));
                }
                serde_json::from_slice(&fs::read(route_file)?).map_err(std::io::Error::other)?
            } else {
                vec![]
            };
            (false, assets, base, routes)
        }
    };
    let port = listener.local_addr()?.port();
    if let Some(name) = announce {
        println!(
            "{name}: http://{}{} (Ctrl+C to stop)",
            listener.local_addr()?,
            base.as_str()
        );
    }
    let state = Arc::new(ServeState {
        directory,
        port,
        fixture,
        is_wasm,
        routes,
        assets,
        base,
        pin_ttl_ms,
        wasm_cache,
        pin_cache: Mutex::new(BTreeMap::new()),
        diagnostics,
    });
    let (tx, rx) = std::sync::mpsc::sync_channel::<TcpStream>(32);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..8 {
        let rx = rx.clone();
        let state = state.clone();
        std::thread::spawn(move || {
            loop {
                let stream = { rx.lock().expect("receiver lock").recv() };
                match stream {
                    Ok(stream) => {
                        let _ = handle(stream, state.clone());
                    }
                    Err(_) => break,
                }
            }
        });
    }
    for stream in listener.incoming() {
        let _ = tx.try_send(stream?);
    }
    Ok(())
}

/// Resolves a single resource from `source` using validated generation metadata.
///
/// For pinned generations (`.wgen` archive or generation dir), NEVER falls back
/// to mutable root bundle bytes (Finding 2), and reads/verifies ONLY the
/// requested asset rather than rescanning the full asset directory (Finding 8).
fn resolve_wasm_resource_locked(
    source: &GenerationReadSource,
    meta: &WasmGenerationMeta,
    rel_path: &str,
    diag: &ServeDiagnostics,
) -> Option<(String, Vec<u8>)> {
    const MAX_WASM_BYTES: usize = 32 * 1024 * 1024;
    const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
    const MAX_WIR_BYTES: usize = 16 * 1024 * 1024;

    if !crate::artifacts::portable_path(rel_path) {
        return None;
    }
    let slash_path = format!("/{rel_path}");

    // 1. Safe root `.wasm` modules — strictly from this generation's source.
    if let Some(wasm_file) = safe_root_wasm_filename(&slash_path) {
        if let Ok(Some(body)) = source.read_entry(wasm_file, MAX_WASM_BYTES, Some(diag)) {
            return Some(("application/wasm".to_owned(), body));
        }
        return None;
    }

    // 2. Safe root `.wir` files, gated strictly by this generation's manifest allowlist.
    if let Some(wir_file) = safe_root_wir_filename(&slash_path) {
        let allowed = meta
            .wir_files
            .as_ref()
            .is_none_or(|declared| declared.contains(wir_file));
        if !allowed {
            return None;
        }
        if let Ok(Some(body)) = source.read_entry(wir_file, MAX_WIR_BYTES, Some(diag)) {
            return Some(("application/octet-stream".to_owned(), body));
        }
        return None;
    }

    // 3. Explicit compiler-emitted text/JSON/HTML artifacts.
    match rel_path {
        "index.html" => {
            let raw_bytes = source
                .read_entry("index.html", MAX_TEXT_BYTES, Some(diag))
                .ok()??;
            let raw = String::from_utf8(raw_bytes).ok()?;
            let body = if let Some(gen_id) = meta.gen_id.as_deref() {
                pin_html_to_generation(&raw, meta, gen_id).into_bytes()
            } else {
                raw.into_bytes()
            };
            return Some(("text/html; charset=utf-8".to_owned(), body));
        }
        "dom-shell.mjs" => {
            let body = source
                .read_entry("dom-shell.mjs", MAX_TEXT_BYTES, Some(diag))
                .ok()??;
            return Some(("text/javascript; charset=utf-8".to_owned(), body));
        }
        "stream-swap.mjs" => {
            if !meta.published_files.is_empty() && !meta.published_files.contains("stream-swap.mjs")
            {
                return None;
            }
            let body = source
                .read_entry("stream-swap.mjs", MAX_TEXT_BYTES, Some(diag))
                .ok()??;
            return Some(("text/javascript; charset=utf-8".to_owned(), body));
        }
        "manifest.json" => {
            let body = source
                .read_entry("manifest.json", MAX_TEXT_BYTES, Some(diag))
                .ok()??;
            return Some(("application/json; charset=utf-8".to_owned(), body));
        }
        "app.css" => {
            let body = source
                .read_entry("app.css", MAX_TEXT_BYTES, Some(diag))
                .ok()??;
            return Some(("text/css; charset=utf-8".to_owned(), body));
        }
        "modules.json" => {
            let body = source
                .read_entry("modules.json", MAX_TEXT_BYTES, Some(diag))
                .ok()??;
            return Some(("application/json; charset=utf-8".to_owned(), body));
        }
        _ => {}
    }

    // 3b. Manifest-declared lazy adapter ES modules (e.g. `adapters/*.mjs`),
    //     verified against manifest byte length and SHA-256 digest.
    if let Some((expected_bytes, expected_sha)) = meta.adapter_files.get(rel_path) {
        let body = source
            .read_entry(rel_path, MAX_TEXT_BYTES, Some(diag))
            .ok()??;
        if body.len() != *expected_bytes || crate::artifacts::digest(&body) != *expected_sha {
            return None;
        }
        return Some(("text/javascript; charset=utf-8".to_owned(), body));
    }

    // 4. Cached-index single-asset read + single-asset integrity verification (Finding 8):
    //    never calls `assets::delivery::capture` to scan or hash unrelated assets.
    if let Some(indexed) = meta.asset_index.get(rel_path) {
        match indexed {
            IndexedAssetEntry::ManifestJson => {
                let body = source
                    .read_entry(
                        "assets.json",
                        crate::limits::asset_manifest_bytes(),
                        Some(diag),
                    )
                    .ok()??;
                return Some(("application/json; charset=utf-8".to_owned(), body));
            }
            IndexedAssetEntry::Asset(record) => {
                let body = source
                    .read_entry(&record.path, record.bytes, Some(diag))
                    .ok()??;
                diag.asset_bytes_hashed
                    .fetch_add(body.len() as u64, Ordering::Relaxed);
                if record.verify_payload(&body).is_err() {
                    return None;
                }
                return Some((record.mime.clone(), body));
            }
            IndexedAssetEntry::License => {
                let body = source
                    .read_entry(rel_path, crate::limits::asset_license_bytes(), Some(diag))
                    .ok()??;
                diag.asset_bytes_hashed
                    .fetch_add(body.len() as u64, Ordering::Relaxed);
                if body.is_empty()
                    || std::str::from_utf8(&body).is_err()
                    || body.contains(&0)
                    || !crate::assets::bundle::content_path(rel_path, "licenses", "txt")
                    || rel_path != format!("licenses/{}.txt", crate::artifacts::digest(&body))
                {
                    return None;
                }
                return Some(("text/plain; charset=utf-8".to_owned(), body));
            }
        }
    }

    None
}

fn handle(mut stream: TcpStream, state: Arc<ServeState>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut leftover: Vec<u8> = Vec::new();
    for req_idx in 0..MAX_KEEPALIVE_REQUESTS {
        let keep_alive = handle_one(
            &mut stream,
            &state,
            &mut leftover,
            req_idx + 1 < MAX_KEEPALIVE_REQUESTS,
        )?;
        if !keep_alive {
            break;
        }
    }
    Ok(())
}

fn handle_one(
    stream: &mut TcpStream,
    state: &Arc<ServeState>,
    leftover: &mut Vec<u8>,
    allow_keepalive: bool,
) -> std::io::Result<bool> {
    let directory = &state.directory;
    let port = state.port;
    let fixture = state.fixture.as_ref();
    let routes = &state.routes;
    let assets = &state.assets;
    let base = &state.base;
    let mut header = std::mem::take(leftover);
    let mut buffer = [0_u8; 4096];
    while !header.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = match stream.read(&mut buffer) {
            Ok(0) => return Ok(false),
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        header.extend_from_slice(&buffer[..n]);
        if header.len() > 8192 {
            response(
                stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"Header too large",
                false,
            )?;
            return Ok(false);
        }
    }
    // The terminator is a byte offset. Isolate the header before decoding: a
    // lossy replacement can change lengths and the buffered body is not headers.
    let end = header.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let Ok(request) = std::str::from_utf8(&header[..end]) else {
        response(
            stream,
            "400 Bad Request",
            "text/plain",
            b"Invalid header encoding",
            false,
        )?;
        return Ok(false);
    };
    let mut lines = request.lines();
    let mut parts = lines.next().unwrap_or_default().split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut hosts: Vec<&str> = Vec::new();
    let mut client_requested_keepalive = false;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("host") {
                hosts.push(val.trim());
            } else if name.eq_ignore_ascii_case("connection")
                && val.to_ascii_lowercase().contains("keep-alive")
            {
                client_requested_keepalive = true;
            }
        }
    }
    // Keep persistent HTTP/1.1 connections only when the client explicitly
    // requests `Connection: keep-alive` (browsers send it; one-shot test
    // sockets that call `read_to_end()` without it close immediately).
    let keep_alive =
        allow_keepalive && client_requested_keepalive && (method == "GET" || method == "HEAD");
    if hosts.len() != 1
        || ![format!("127.0.0.1:{port}"), format!("localhost:{port}")]
            .contains(&hosts[0].to_owned())
    {
        response(
            stream,
            "403 Forbidden",
            "text/plain",
            b"Loopback host required",
            false,
        )?;
        return Ok(false);
    }
    if path.starts_with("/api/")
        && !(method == "PATCH"
            || method == "DELETE"
            || method == "POST" && path.ends_with("/restore"))
        && let Some(fixture) = fixture
    {
        if method != "GET" {
            response(
                stream,
                "405 Method Not Allowed",
                "application/json",
                b"{}",
                false,
            )?;
            return Ok(false);
        }
        match fixture.lock().unwrap().wire.get(path, query) {
            Ok(body) => response(stream, "200 OK", "application/json", body.as_bytes(), false)?,
            Err(code) => response(
                stream,
                &format!("{code} Fixture Error"),
                "application/json",
                b"{}",
                false,
            )?,
        };
        return Ok(false);
    }
    if (method == "POST" && path.starts_with("/demo-api/")
        || ["PATCH", "DELETE", "POST"].contains(&method)
            && path.starts_with("/api/")
            && query.is_empty())
        && let Some(fixture) = fixture
    {
        let headers: Vec<_> = request
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.to_ascii_lowercase(), v.trim()))
            .collect();
        let origins: Vec<_> = headers.iter().filter(|(k, _)| k == "origin").collect();
        let lengths: Vec<_> = headers
            .iter()
            .filter(|(k, _)| k == "content-length")
            .collect();
        if origins.len() != 1
            || origins[0].1 != format!("http://{}", hosts[0])
            || headers.iter().any(|(k, _)| k == "transfer-encoding")
            || !headers
                .iter()
                .any(|(k, v)| k == "content-type" && *v == "application/json")
            || lengths.len() != 1
        {
            response(
                stream,
                "403 Forbidden",
                "text/plain",
                b"Same-origin JSON required",
                false,
            )?;
            return Ok(false);
        }
        let length: usize = lengths[0].1.parse().unwrap_or(usize::MAX);
        // Body-bearing P7 operations use the bounded language JSON budget.
        let max_body = if path.starts_with("/demo-api/p7_") {
            2_000_000
        } else {
            65_536
        };
        if length > max_body {
            response(
                stream,
                "413 Payload Too Large",
                "text/plain",
                b"Body too large",
                false,
            )?;
            return Ok(false);
        }
        let path = path.to_owned();
        let mut body = header[end..].to_vec();
        while body.len() < length {
            let n = stream.read(&mut buffer)?;
            if n == 0 {
                return Ok(false);
            }
            body.extend_from_slice(&buffer[..n]);
        }
        body.truncate(length);
        if path.starts_with("/api/") {
            match fixture.lock().unwrap().wire.invoke(method, &path, &body) {
                Ok(body) => response(
                    stream,
                    if method == "DELETE" {
                        "204 No Content"
                    } else {
                        "200 OK"
                    },
                    "application/json",
                    body.as_bytes(),
                    false,
                )?,
                Err(code) => response(
                    stream,
                    &format!("{code} Fixture Error"),
                    "application/json",
                    b"",
                    false,
                )?,
            };
            return Ok(false);
        }
        if path == "/demo-api/chat" {
            crate::providers::stream_fixture::respond(stream, &body)?;
            return Ok(false);
        }
        // Explicit synthetic failure/race fixtures, never enabled by the static server.
        if body.windows(8).any(|w| w == b"__slow__") {
            std::thread::sleep(Duration::from_millis(250));
        }
        let result = fixture.lock().unwrap().call(&path, &body);
        match result {
            Ok(value) => response(
                stream,
                "200 OK",
                "application/json",
                &serde_json::to_vec(&value)?,
                false,
            )?,
            Err(code) => response(
                stream,
                &format!("{code} Fixture Error"),
                "application/json",
                b"{}",
                false,
            )?,
        };
        return Ok(false);
    }
    if method != "GET" && method != "HEAD" {
        response(
            stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Read only",
            false,
        )?;
        return Ok(false);
    }
    // Preserve any pipelined bytes for subsequent keep-alive iteration.
    if keep_alive && end < header.len() {
        leftover.extend_from_slice(&header[end..]);
    }
    if state.is_wasm {
        let head = method == "HEAD";
        // 1. Generation-pinned immutable resource path: `<base>_wodget_gen/<gen_id>/<rel_path>`.
        match parse_generation_request(path) {
            Err(()) => {
                response_with_options(
                    stream,
                    "404 Not Found",
                    "text/plain",
                    b"Not found",
                    head,
                    None,
                    keep_alive,
                )?;
                return Ok(keep_alive);
            }
            Ok(Some((prefix_base, gen_id, rel_path))) => {
                // Hold the shared bundle read lock ONLY across local disk reads,
                // NEVER across TCP network writes!
                enum GenFetchResult {
                    Ok(String, Vec<u8>, String),
                    NotFound,
                    LeaseUnavailable,
                }
                let resolved: GenFetchResult = {
                    let _lock = crate::backends::wasm::acquire_bundle_read_lock(directory)?;
                    let accessible =
                        crate::backends::wasm::is_generation_accessible(directory, gen_id)
                            .unwrap_or(false);
                    if !accessible {
                        GenFetchResult::NotFound
                    } else if let Ok(cached) = load_or_cache_generation(
                        directory,
                        gen_id,
                        &state.wasm_cache,
                        &state.diagnostics,
                    ) && cached.meta.base.as_str() == prefix_base
                    {
                        let renewed = ensure_generation_lease(state, gen_id, false);
                        let allow_serve = if renewed {
                            true
                        } else {
                            crate::backends::wasm::read_generation_state(directory)
                                .ok()
                                .flatten()
                                .is_some_and(|st| {
                                    st.retained_generations.iter().any(|id| id == gen_id)
                                })
                        };
                        if !allow_serve {
                            GenFetchResult::LeaseUnavailable
                        } else {
                            match resolve_wasm_resource_locked(
                                &cached.source,
                                &cached.meta,
                                rel_path,
                                &state.diagnostics,
                            ) {
                                Some((mime, body)) => {
                                    GenFetchResult::Ok(mime, body, cached.meta.wasm_csp.clone())
                                }
                                None => {
                                    state
                                        .wasm_cache
                                        .lock()
                                        .expect("wasm_cache lock")
                                        .remove(gen_id);
                                    GenFetchResult::NotFound
                                }
                            }
                        }
                    } else {
                        GenFetchResult::NotFound
                    }
                };
                match resolved {
                    GenFetchResult::Ok(mime, body, csp) => {
                        response_with_options(
                            stream,
                            "200 OK",
                            &mime,
                            &body,
                            head,
                            Some(&csp),
                            keep_alive,
                        )?;
                    }
                    GenFetchResult::LeaseUnavailable => {
                        response_with_options(
                            stream,
                            "503 Service Unavailable",
                            "text/plain",
                            b"Generation pin lease unavailable",
                            head,
                            None,
                            keep_alive,
                        )?;
                    }
                    GenFetchResult::NotFound => {
                        response_with_options(
                            stream,
                            "404 Not Found",
                            "text/plain",
                            b"Not found",
                            head,
                            None,
                            keep_alive,
                        )?;
                    }
                }
                return Ok(keep_alive);
            }
            Ok(None) => {}
        }

        // 2. Active-generation navigation and unpinned root resource requests.
        //    Briefly acquire the shared read lock to inspect active metadata,
        //    acquire a mandatory bounded pin lease on document navigations
        //    (Finding 3: NEVER issue a pinned document without a valid lease!),
        //    and read strictly from the authoritative committed snapshot for
        //    managed bundles (Finding 1).
        enum ActiveFetchResult {
            Ok(String, Vec<u8>, String),
            NotFound,
            LeaseUnavailable,
            Error,
        }
        let active_resolved: ActiveFetchResult = {
            let _lock = crate::backends::wasm::acquire_bundle_read_lock(directory)?;
            match load_active_wasm_generation(directory, &state.wasm_cache, &state.diagnostics) {
                Err(_) => ActiveFetchResult::Error,
                Ok(cached) => {
                    if let Some(rel_with_slash) = cached.meta.base.strip(path) {
                        let is_document = rel_with_slash == "/"
                            || rel_with_slash == "/index.html"
                            || cached
                                .meta
                                .routes
                                .iter()
                                .any(|r| r.matches_path(rel_with_slash));
                        if is_document {
                            if let Some(gen_id) = cached.meta.gen_id.as_deref()
                                && !ensure_generation_lease(state, gen_id, true)
                            {
                                ActiveFetchResult::LeaseUnavailable
                            } else {
                                match resolve_wasm_resource_locked(
                                    &cached.source,
                                    &cached.meta,
                                    "index.html",
                                    &state.diagnostics,
                                ) {
                                    Some((mime, body)) => ActiveFetchResult::Ok(
                                        mime,
                                        body,
                                        cached.meta.wasm_csp.clone(),
                                    ),
                                    None => {
                                        if let Some(gid) = cached.meta.gen_id.as_deref() {
                                            state
                                                .wasm_cache
                                                .lock()
                                                .expect("wasm_cache lock")
                                                .remove(gid);
                                        }
                                        ActiveFetchResult::NotFound
                                    }
                                }
                            }
                        } else {
                            let rel = rel_with_slash.trim_start_matches('/');
                            match resolve_wasm_resource_locked(
                                &cached.source,
                                &cached.meta,
                                rel,
                                &state.diagnostics,
                            ) {
                                Some((mime, body)) => {
                                    ActiveFetchResult::Ok(mime, body, cached.meta.wasm_csp.clone())
                                }
                                None => {
                                    // Unpinned root requests may still serve externally provisioned
                                    // capability/runtime `.wasm` modules placed at bundle root after
                                    // publish, ONLY when they are neither compiler-published nor
                                    // present in the committed generation archive (Finding 1/2).
                                    if let Some(wasm_file) = safe_root_wasm_filename(rel_with_slash)
                                        && !cached.meta.published_files.contains(wasm_file)
                                        && !cached.source.contains_entry(wasm_file)
                                        && is_regular_non_symlink(&directory.join(wasm_file))
                                        && let Ok(body) = read_bounded_regular_file(
                                            &directory.join(wasm_file),
                                            32 * 1024 * 1024,
                                        )
                                    {
                                        ActiveFetchResult::Ok(
                                            "application/wasm".to_owned(),
                                            body,
                                            cached.meta.wasm_csp.clone(),
                                        )
                                    } else {
                                        ActiveFetchResult::NotFound
                                    }
                                }
                            }
                        }
                    } else {
                        ActiveFetchResult::NotFound
                    }
                }
            }
        };
        match active_resolved {
            ActiveFetchResult::Ok(mime, body, csp) => {
                response_with_options(
                    stream,
                    "200 OK",
                    &mime,
                    &body,
                    head,
                    Some(&csp),
                    keep_alive,
                )?;
            }
            ActiveFetchResult::LeaseUnavailable => {
                response_with_options(
                    stream,
                    "503 Service Unavailable",
                    "text/plain",
                    b"Generation pin lease unavailable",
                    head,
                    None,
                    keep_alive,
                )?;
            }
            ActiveFetchResult::NotFound => {
                response_with_options(
                    stream,
                    "404 Not Found",
                    "text/plain",
                    b"Not found",
                    head,
                    None,
                    keep_alive,
                )?;
            }
            ActiveFetchResult::Error => {
                response_with_options(
                    stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"Invalid bundle metadata",
                    head,
                    None,
                    false,
                )?;
                return Ok(false);
            }
        }
        return Ok(keep_alive);
    }

    // Classic (non-WASM) bundle serving path remains unchanged.
    let Some(path) = base.strip(path) else {
        response_with_options(
            stream,
            "404 Not Found",
            "text/plain",
            b"Not found",
            method == "HEAD",
            None,
            keep_alive,
        )?;
        return Ok(keep_alive);
    };
    if let Some(asset) = path.strip_prefix('/').and_then(|path| assets.get(path)) {
        response_with_options(
            stream,
            "200 OK",
            &asset.mime,
            &asset.bytes,
            method == "HEAD",
            None,
            keep_alive,
        )?;
        return Ok(keep_alive);
    }
    let (file, mime) = match path {
        "/" | "/index.html" => ("index.html", "text/html; charset=utf-8"),
        "/app.js" => ("app.js", "text/javascript; charset=utf-8"),
        "/app.mjs" if directory.join("app.mjs").is_file() => {
            ("app.mjs", "text/javascript; charset=utf-8")
        }
        "/ir.json" => ("ir.json", "application/json; charset=utf-8"),
        "/modules.json" => ("modules.json", "application/json; charset=utf-8"),
        "/ses.js" => ("ses.js", "text/javascript; charset=utf-8"),
        "/app.css" => ("app.css", "text/css; charset=utf-8"),
        "/ast.json" => ("ast.json", "application/json"),
        // Only present in the isolated real-browser test build.
        "/browser-test.js" => ("browser-test.js", "text/javascript; charset=utf-8"),
        "/routes.json" => ("routes.json", "application/json"),
        "/features.json" => ("features.json", "application/json"),
        _ if routes.iter().any(|r| r.matches_path(path)) => {
            ("index.html", "text/html; charset=utf-8")
        }
        _ => {
            response_with_options(
                stream,
                "404 Not Found",
                "text/plain",
                b"Not found",
                method == "HEAD",
                None,
                keep_alive,
            )?;
            return Ok(keep_alive);
        }
    };
    let full = directory.join(file);
    match fs::read(full) {
        Ok(body) => response_with_options(
            stream,
            "200 OK",
            mime,
            &body,
            method == "HEAD",
            None,
            keep_alive,
        )?,
        Err(_) => response_with_options(
            stream,
            "404 Not Found",
            "text/plain",
            b"Not found",
            method == "HEAD",
            None,
            keep_alive,
        )?,
    }
    Ok(keep_alive)
}
fn response(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
    head: bool,
) -> std::io::Result<()> {
    response_with_options(stream, status, mime, body, head, None, false)
}
fn response_with_options(
    stream: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
    head: bool,
    csp: Option<&str>,
    keep_alive: bool,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n",
        body.len()
    )?;
    if let Some(policy) = csp {
        write!(stream, "Content-Security-Policy: {policy}\r\n")?;
    }
    if keep_alive {
        write!(
            stream,
            "Connection: keep-alive\r\nKeep-Alive: timeout=3, max={MAX_KEEPALIVE_REQUESTS}\r\n\r\n"
        )?;
    } else {
        write!(stream, "Connection: close\r\n\r\n")?;
    }
    if !head {
        stream.write_all(body)?;
    }
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        build_wasm_csp, is_valid_csp_origin, safe_root_wasm_filename, safe_root_wir_filename,
    };
    use std::collections::BTreeMap;

    #[test]
    fn root_wir_filename_validation_accepts_canonical_names_and_rejects_traversal() {
        for valid in [
            "/app.wir",
            "/actor-0.wir",
            "/actor-1.wir",
            "/actor-42.wir",
            "/actor-4095.wir",
        ] {
            assert_eq!(safe_root_wir_filename(valid), Some(&valid[1..]), "{valid}");
        }
        for rejected in [
            "",
            "app.wir",
            "actor-0.wir",
            "/.wir",
            "/secret.wir",
            "/actor-.wir",
            "/actor-00.wir",
            "/actor-01.wir",
            "/actor-abc.wir",
            "/actor-999999999999999999999.wir",
            "/nested/actor-0.wir",
            "/../app.wir",
            "/../actor-0.wir",
            "/..\\app.wir",
            "//app.wir",
            "/app.WIR",
            "/actor-0.wir.js",
            "/actor-0\0.wir",
        ] {
            assert_eq!(safe_root_wir_filename(rejected), None, "{rejected:?}");
        }
    }

    #[test]
    fn root_wasm_filename_validation_accepts_safe_ascii_and_rejects_traversal() {
        for valid in [
            "/actor_wasm_runtime.wasm",
            "/fetch_broker_wasm.wasm",
            "/doc_markdown_v1.wasm",
            "/gateway_capability_wasm.wasm",
            "/cap-v1.0.wasm",
            "/A9_z-0.1.wasm",
        ] {
            assert_eq!(safe_root_wasm_filename(valid), Some(&valid[1..]), "{valid}");
        }
        let too_long = format!("/{}.wasm", "a".repeat(251));
        for rejected in [
            "",
            "actor_wasm_runtime.wasm",
            "/.wasm",
            "/.hidden.wasm",
            "/..wasm",
            "/a..b.wasm",
            "/a..wasm",
            "/nested/secret.wasm",
            "//actor_wasm_runtime.wasm",
            "/../secret.wasm",
            "/..\\secret.wasm",
            "/sub\\secret.wasm",
            "/evil\0.wasm",
            "/%2e%2e/secret.wasm",
            "/space name.wasm",
            "/evil.WASM",
            "/evil.wasm.js",
            "/café.wasm",
            too_long.as_str(),
        ] {
            assert_eq!(safe_root_wasm_filename(rejected), None, "{rejected:?}");
        }
    }

    #[test]
    fn csp_origin_validation_accepts_canonical_origins_and_rejects_injection() {
        for valid in [
            "http://127.0.0.1",
            "http://127.0.0.1:43211",
            "http://localhost",
            "http://localhost:8080",
            "https://api.example.com",
            "https://api.example.com:8443",
            "https://127.0.0.1:8443",
            "https://sub-1.api2.example.invalid",
        ] {
            assert!(is_valid_csp_origin(valid), "should accept {valid:?}");
        }
        let overlong = format!("https://{}.example.com", "a".repeat(1025));
        for rejected in [
            "",
            "*",
            "'self'",
            "https://",
            "http://",
            "http://evil.com",
            "http://evil.com:8080",
            "ws://127.0.0.1:8080",
            "wss://api.example.com",
            "javascript:alert(1)",
            "data:text/html,hi",
            "https://evil.com; script-src 'unsafe-inline'",
            "https://evil.com/path",
            "https://evil.com/",
            "https://evil.com?query=1",
            "https://evil.com#frag",
            "https://user@evil.com",
            "https://user:pass@evil.com",
            "https://evil.com,https://other.com",
            "https://evil.com https://other.com",
            "https://evil.com\r\nX-Injected: 1",
            "https://evil.com\0",
            "https://API.EXAMPLE.COM",
            "https://api.example.com:443",
            "http://127.0.0.1:80",
            "http://127.0.0.1:0",
            "http://127.0.0.1:08080",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:+8080",
            "http://127.0.0.1:8080:9090",
            "https://api.example.com.",
            "https://-bad.example.com",
            "https://bad-.example.com",
            "https://a..b.com",
            "https://127.1",
            "https://0x7f000001",
            "https://127.0.0.01",
            "https://[::1]:8443",
            overlong.as_str(),
        ] {
            assert!(!is_valid_csp_origin(rejected), "should reject {rejected:?}");
        }
    }

    #[test]
    fn build_wasm_csp_emits_sorted_validated_origins_and_fails_closed() {
        let empty = BTreeMap::new();
        assert_eq!(
            build_wasm_csp(false, &empty, &[]).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );
        assert_eq!(
            build_wasm_csp(true, &empty, &[]).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );

        let origins = BTreeMap::from([
            ("https://z-api.example.com".to_owned(), 3),
            ("http://127.0.0.1:43211".to_owned(), 2),
        ]);
        assert_eq!(
            build_wasm_csp(false, &origins, &[]).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' http://127.0.0.1:43211 https://z-api.example.com; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );

        let img_origins = vec![
            "https://tile.openstreetmap.org".to_owned(),
            "http://127.0.0.1:8080".to_owned(),
            "https://tile.openstreetmap.org".to_owned(),
        ];
        assert_eq!(
            build_wasm_csp(false, &empty, &img_origins).unwrap(),
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' http://127.0.0.1:8080 https://tile.openstreetmap.org; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'"
        );

        let bad = BTreeMap::from([("https://evil.com; script-src 'unsafe-inline'".to_owned(), 2)]);
        assert!(build_wasm_csp(false, &bad, &[]).is_err());

        let bad_img = vec!["https://tile.openstreetmap.org; script-src 'unsafe-inline'".to_owned()];
        assert!(build_wasm_csp(false, &empty, &bad_img).is_err());
    }
}
