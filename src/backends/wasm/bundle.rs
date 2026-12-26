//! Deterministic WebAssembly bundle emission (`WasmBundle`) for both standalone
//! (`compile-wasm`) and embeddable (`compile-wasm-embed`) targets.
//!
//! Emits ZERO `app.js` and ZERO `ses.js`.

use crate::{
    Diagnostic,
    artifacts::{Artifacts, digest, portable_path},
    backends::{
        wasm::{
            dom_shell::{self, DomShellFeatures},
            ir_encode,
            manifest::{
                ActorIsolationMode, ActorModuleRef, ArtifactDigest, MAX_RELAY_TABLE_LEN,
                RUNTIME_ABI_VERSION, RUNTIME_CATALOG_SCHEMA_VERSION, RuntimeCatalog,
                RuntimeCatalogEntry, RuntimeRefs, WasmManifest, actor_needs_doc_engine,
                build_manifest_checked, derive_broker_with_neutral,
                derive_relay_manifest_with_lowered, derive_slice_wir_header, parse_wir_header,
                validate_relay_manifest_budget, verify_relay_ai06_coverage,
            },
        },
        web::{ApplicationBase, html, styles::animations},
    },
    boundary::admission as boundary,
    check::{Checked, Policy},
    providers::neutral::{admission::ProviderChecked, plans::CheckedPlan},
};
use fetch_boundary_checked::{dispatch::Plan as BrokerPlan, effect_plan::Policy as BrokerPolicy};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Options controlling WASM target emission.
#[derive(Clone, Debug)]
pub struct WasmEmitOptions {
    /// Explicit application value policy. Omission inherits the admitted build or defaults to bounded.
    pub value_profile: Option<super::ValueProfile>,
    /// Application base URL path (default `"/"`).
    pub base: ApplicationBase,
    /// When `true`, emit an embeddable module bundle (`app.wir`, `app.css`,
    /// `dom-shell.mjs`, `manifest.json`) without `index.html`.
    pub embed: bool,
    /// Optional directory containing prebuilt `actor_wasm_runtime.wasm` and
    /// `fetch_broker_wasm.wasm` to copy into the output bundle.
    pub runtime_dir: Option<PathBuf>,
    /// Optional versioned runtime catalog for resolving externally hosted WASM
    /// runtime digests when `runtime_dir` is `None` (defaults to
    /// [`RuntimeCatalog::builtin()`] for standard runtime URLs).
    pub runtime_catalog: Option<RuntimeCatalog>,
    /// URL/path recorded in `manifest.json` for `actor_wasm_runtime.wasm`.
    pub actor_wasm_url: String,
    /// URL/path recorded in `manifest.json` for `fetch_broker_wasm.wasm`.
    pub broker_wasm_url: String,
    /// Optional approved provider-neutral transport plans keyed by `plan_digest`
    /// for lowering exact `Transport::Neutral` routes into `fetch-boundary-checked`.
    pub neutral_plans: BTreeMap<String, CheckedPlan>,
    /// Optional explicit source-pin inventory JSON override for `fetch_profile`
    /// classification (defaults to the built-in `verification/actor-fetch/runtime-sources.json`).
    pub source_pins: Option<String>,
    /// When `true`, enable SSR hydration support in `dom-shell.mjs` and emit
    /// the standalone CSP-safe streaming swapper (`stream-swap.mjs`).
    pub enable_ssr: bool,
    /// When `true` (default when compiled with the `minify-js` Cargo feature),
    /// minify emitted WASM shell JavaScript (`dom-shell.mjs` and
    /// `stream-swap.mjs`) with Oxc. Explicitly requesting `true` when the
    /// `minify-js` feature is disabled fails closed.
    pub minify_js: bool,
    /// Stage 4.5 per-actor isolation (enabled by default): emits per-actor sliced
    /// `actor-{i}.wir` binaries, `manifest.runtime.actor_modules`, and
    /// `manifest.relays` for the unified broker (`AI-05`/`AI-06`). Set to `false`
    /// (or pass `--no-per-actor-isolation`) for backwards-compatible legacy
    /// shared-VM bundles.
    pub per_actor_isolation: bool,
}

impl Default for WasmEmitOptions {
    fn default() -> Self {
        Self {
            base: ApplicationBase::default(),
            value_profile: None,
            embed: false,
            runtime_dir: None,
            runtime_catalog: None,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            neutral_plans: BTreeMap::new(),
            source_pins: None,
            enable_ssr: false,
            minify_js: dom_shell::JS_MINIFICATION_AVAILABLE,
            per_actor_isolation: true,
        }
    }
}

impl WasmEmitOptions {
    /// Options for an embeddable module bundle (`compile-wasm-embed`).
    pub fn embed() -> Self {
        Self {
            embed: true,
            ..Self::default()
        }
    }
}

/// Complete deterministic output of compiling a checked Wodget program to
/// WebAssembly.
pub struct WasmBundle {
    pub app_wir: Option<Vec<u8>>,
    pub app_css: String,
    pub dom_shell_mjs: String,
    pub index_html: Option<String>,
    pub manifest: WasmManifest,
    pub manifest_json: String,
    pub binary_files: BTreeMap<String, Vec<u8>>,
    pub extra_text_files: BTreeMap<String, String>,
    pub broker_policy: BrokerPolicy,
    pub broker_plans: Vec<BrokerPlan>,
    pub warnings: Vec<Diagnostic>,
}

fn is_compiler_owned_actor_wir(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("actor-") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(".wir") else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn is_valid_wasm_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && &bytes[0..4] == b"\0asm"
}

fn remove_stale_file(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() || meta.file_type().is_symlink() => fs::remove_file(path),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

impl WasmBundle {
    /// Total encoded WIR bytes across `app.wir` (shared mode) or all
    /// `actor-{i}.wir` slices (per-actor mode).
    pub fn total_wir_bytes(&self) -> usize {
        if let Some(app_wir) = &self.app_wir {
            app_wir.len()
        } else {
            self.binary_files
                .iter()
                .filter(|(name, _)| is_compiler_owned_actor_wir(name))
                .map(|(_, bytes)| bytes.len())
                .sum()
        }
    }

    /// Number of emitted per-actor `actor-{i}.wir` slices (`0` in shared or
    /// zero-actor bundles).
    pub fn wir_slice_count(&self) -> usize {
        self.binary_files
            .keys()
            .filter(|name| is_compiler_owned_actor_wir(name))
            .count()
    }

    /// Writes the complete deterministic WASM bundle into `out_dir`, removing
    /// stale compiler-owned `.wir` files (`app.wir` or `actor-<digits>.wir`)
    /// from previous builds while preserving unrelated user files.
    /// Never emits `app.js` or `ses.js`.
    pub fn write_to(&self, out_dir: &Path) -> io::Result<()> {
        for rel in self.extra_text_files.keys().chain(self.binary_files.keys()) {
            if !portable_path(rel) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("non-portable artifact path `{rel}`"),
                ));
            }
        }
        fs::create_dir_all(out_dir)?;

        // Clean stale compiler-owned WIR files before publishing new outputs.
        if self.app_wir.is_none() {
            remove_stale_file(&out_dir.join("app.wir"))?;
        }
        for entry in fs::read_dir(out_dir)? {
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if is_compiler_owned_actor_wir(name) && !self.binary_files.contains_key(name) {
                remove_stale_file(&entry.path())?;
            }
        }

        if let Some(app_wir) = &self.app_wir {
            fs::write(out_dir.join("app.wir"), app_wir)?;
        }
        fs::write(out_dir.join("app.css"), &self.app_css)?;
        fs::write(out_dir.join("dom-shell.mjs"), &self.dom_shell_mjs)?;
        fs::write(out_dir.join("manifest.json"), &self.manifest_json)?;
        if let Some(html) = &self.index_html {
            fs::write(out_dir.join("index.html"), html)?;
        }
        for (rel, text) in &self.extra_text_files {
            write_portable_file(out_dir, rel, text.as_bytes())?;
        }
        for (rel, bytes) in &self.binary_files {
            write_portable_file(out_dir, rel, bytes)?;
        }
        Ok(())
    }

    /// Attaches prebuilt actor runtime (`actor_wasm_runtime_core.wasm` for `"core"`
    /// bundles when available, otherwise `actor_wasm_runtime.wasm`) and
    /// `fetch_broker_wasm.wasm` from `runtime_dir`, validates `\0asm` magic,
    /// fails closed if a required runtime is missing, and updates
    /// `manifest.json` digests consistently.
    ///
    /// When `manifest.runtime.actor_modules` is populated (per-actor isolation),
    /// attaches every distinct actor runtime `.wasm` referenced across all actor
    /// modules (falling back from `actor_wasm_runtime_core.wasm` to
    /// `actor_wasm_runtime.wasm` if the core binary is absent in `runtime_dir`)
    /// and stamps the exact 64-hex SHA-256 digest onto each [`ActorModuleRef`].
    pub fn attach_runtime_dir(&mut self, runtime_dir: &Path) -> io::Result<()> {
        let mut required_filenames: BTreeSet<String> = BTreeSet::new();
        let mut dropped_core = false;

        let broker_fname = local_runtime_filename(&self.manifest.runtime.broker_wasm)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "cannot resolve non-local broker runtime `{}` from --runtime-dir {}",
                        self.manifest.runtime.broker_wasm,
                        runtime_dir.display()
                    ),
                )
            })?
            .to_owned();
        required_filenames.insert(broker_fname);

        if let Some(modules) = self.manifest.runtime.actor_modules.as_mut() {
            for mod_ref in modules.iter_mut() {
                let mut fname = local_runtime_filename(&mod_ref.wasm)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "cannot resolve non-local actor runtime `{}` for actor `{}` from --runtime-dir {}",
                                mod_ref.wasm,
                                mod_ref.actor_name,
                                runtime_dir.display()
                            ),
                        )
                    })?
                    .to_owned();
                if fname == "actor_wasm_runtime_core.wasm"
                    && !runtime_dir.join(&fname).is_file()
                    && runtime_dir.join("actor_wasm_runtime.wasm").is_file()
                {
                    mod_ref.wasm = "./actor_wasm_runtime.wasm".to_owned();
                    fname = "actor_wasm_runtime.wasm".to_owned();
                    dropped_core = true;
                }
                required_filenames.insert(fname);
            }
            if !self.manifest.needs_doc_engine
                && (self.manifest.runtime.actor_wasm == "./actor_wasm_runtime.wasm"
                    || self.manifest.runtime.actor_wasm == "./actor_wasm_runtime_core.wasm")
            {
                if runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
                    self.manifest.runtime.actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                    required_filenames.insert("actor_wasm_runtime_core.wasm".to_owned());
                } else {
                    self.manifest.runtime.actor_wasm = "./actor_wasm_runtime.wasm".to_owned();
                    required_filenames.insert("actor_wasm_runtime.wasm".to_owned());
                    dropped_core = true;
                }
            } else if let Some(fname) = local_runtime_filename(&self.manifest.runtime.actor_wasm) {
                required_filenames.insert(fname.to_owned());
            }
        } else {
            let actor_filename = if !self.manifest.needs_doc_engine
                && (self.manifest.runtime.actor_wasm == "./actor_wasm_runtime.wasm"
                    || self.manifest.runtime.actor_wasm == "./actor_wasm_runtime_core.wasm")
            {
                if runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
                    self.manifest.runtime.actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                    "actor_wasm_runtime_core.wasm".to_owned()
                } else {
                    self.manifest.runtime.actor_wasm = "./actor_wasm_runtime.wasm".to_owned();
                    dropped_core = true;
                    "actor_wasm_runtime.wasm".to_owned()
                }
            } else {
                local_runtime_filename(&self.manifest.runtime.actor_wasm)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "cannot resolve non-local actor runtime `{}` from --runtime-dir {}",
                                self.manifest.runtime.actor_wasm,
                                runtime_dir.display()
                            ),
                        )
                    })?
                    .to_owned()
            };
            required_filenames.insert(actor_filename);
        }

        if dropped_core && !required_filenames.contains("actor_wasm_runtime_core.wasm") {
            self.manifest
                .artifacts
                .remove("actor_wasm_runtime_core.wasm");
            self.binary_files.remove("actor_wasm_runtime_core.wasm");
        }

        let mut digests: BTreeMap<String, String> = BTreeMap::new();
        for filename in required_filenames {
            let src = runtime_dir.join(&filename);
            if !src.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "missing required WASM runtime `{filename}` in `{}` (provide all required runtimes via --runtime-dir or omit --runtime-dir to use a versioned runtime_catalog)",
                        runtime_dir.display()
                    ),
                ));
            }
            let bytes = fs::read(&src)?;
            if !is_valid_wasm_magic(&bytes) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid WASM binary `{}`: missing \\0asm header",
                        src.display()
                    ),
                ));
            }
            let sha256 = digest(&bytes);
            self.manifest.artifacts.insert(
                filename.clone(),
                ArtifactDigest {
                    bytes: bytes.len(),
                    sha256: sha256.clone(),
                },
            );
            self.binary_files.insert(filename.clone(), bytes);
            digests.insert(filename, sha256);
        }

        if let Some(modules) = self.manifest.runtime.actor_modules.as_mut() {
            for mod_ref in modules.iter_mut() {
                let fname = mod_ref.wasm.trim_start_matches("./");
                let sha = digests
                    .get(fname)
                    .or_else(|| self.manifest.artifacts.get(fname).map(|a| &a.sha256))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::NotFound,
                            format!(
                                "missing verified sha256 digest for actor `{}` runtime `{}`",
                                mod_ref.actor_name, mod_ref.wasm
                            ),
                        )
                    })?;
                mod_ref.sha256 = sha.clone();
            }
        }

        self.manifest_json = serde_json::to_string_pretty(&self.manifest)
            .map_err(|e| io::Error::other(format!("manifest serialization failed: {e}")))?;
        Ok(())
    }
}

fn local_runtime_filename(url: &str) -> Option<&str> {
    let name = url.strip_prefix("./").unwrap_or(url);
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.starts_with('.')
        || name.contains("..")
        || !name.ends_with(".wasm")
    {
        return None;
    }
    Some(name)
}

fn validate_runtime_catalog(catalog: &RuntimeCatalog) -> Result<(), Diagnostic> {
    if catalog.schema_version != RUNTIME_CATALOG_SCHEMA_VERSION {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            format!(
                "unsupported runtime_catalog schema_version {} (expected {RUNTIME_CATALOG_SCHEMA_VERSION})",
                catalog.schema_version
            ),
            0,
            0,
        ));
    }
    let mut pins_by_file: BTreeMap<&str, (&str, usize)> = BTreeMap::new();
    for (role, entry) in [
        ("actor_core", catalog.actor_core.as_ref()),
        ("actor_full", catalog.actor_full.as_ref()),
        ("broker", catalog.broker.as_ref()),
    ] {
        let Some(entry) = entry else {
            continue;
        };
        if entry.abi_version != RUNTIME_ABI_VERSION {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "runtime_catalog `{role}` ({}) has incompatible abi_version {} (expected {RUNTIME_ABI_VERSION})",
                    entry.filename, entry.abi_version
                ),
                0,
                0,
            ));
        }
        if entry.filename.is_empty()
            || entry.filename.contains('/')
            || entry.filename.contains('\\')
            || !entry.filename.ends_with(".wasm")
        {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "runtime_catalog `{role}` has invalid runtime filename `{}`",
                    entry.filename
                ),
                0,
                0,
            ));
        }
        if entry.bytes == 0 || !is_valid_sha256_hex(&entry.sha256) {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "runtime_catalog `{role}` ({}) must provide non-zero bytes and a valid 64-hex sha256 digest",
                    entry.filename
                ),
                0,
                0,
            ));
        }
        if let Some(&(prev_sha, prev_bytes)) = pins_by_file.get(entry.filename.as_str())
            && (prev_sha != entry.sha256 || prev_bytes != entry.bytes)
        {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_PIN_CONFLICT",
                format!(
                    "conflicting runtime_catalog pins for `{}` ({prev_sha} vs {})",
                    entry.filename, entry.sha256
                ),
                0,
                0,
            ));
        }
        pins_by_file.insert(
            entry.filename.as_str(),
            (entry.sha256.as_str(), entry.bytes),
        );
    }
    Ok(())
}

fn catalog_url_matches_entry(url: &str, entry: &RuntimeCatalogEntry, custom_catalog: bool) -> bool {
    if url == format!("./{}", entry.filename) {
        return true;
    }
    if custom_catalog {
        return url == entry.filename || url.ends_with(&format!("/{}", entry.filename));
    }
    false
}

fn record_runtime_pin(
    pins: &mut BTreeMap<String, String>,
    artifacts_map: &mut BTreeMap<String, ArtifactDigest>,
    url: &str,
    bytes: usize,
    sha256: &str,
) -> Result<(), Diagnostic> {
    if !is_valid_sha256_hex(sha256) {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            format!("invalid sha256 digest `{sha256}` for runtime `{url}`"),
            0,
            0,
        ));
    }
    let artifact_key = url.trim_start_matches("./").to_owned();
    if let Some(prev) = pins.get(&artifact_key)
        && prev != sha256
    {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_PIN_CONFLICT",
            format!("conflicting sha256 pins for runtime `{url}` (`{prev}` vs `{sha256}`)"),
            0,
            0,
        ));
    }
    if let Some(prev_art) = artifacts_map.get(&artifact_key)
        && (prev_art.sha256 != sha256 || prev_art.bytes != bytes)
    {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_PIN_CONFLICT",
            format!(
                "conflicting artifact pin for runtime `{url}` (`{}` vs `{sha256}`)",
                prev_art.sha256
            ),
            0,
            0,
        ));
    }
    pins.insert(artifact_key.clone(), sha256.to_owned());
    artifacts_map.insert(
        artifact_key,
        ArtifactDigest {
            bytes,
            sha256: sha256.to_owned(),
        },
    );
    Ok(())
}

fn resolve_actor_runtime_from_catalog<'a>(
    actor_wasm_url: &str,
    needs_doc: bool,
    catalog: &'a RuntimeCatalog,
    custom_catalog: bool,
) -> Result<(String, &'a RuntimeCatalogEntry), Diagnostic> {
    if actor_wasm_url == "./actor_wasm_runtime.wasm" {
        if !needs_doc {
            if let Some(core) = catalog.actor_core.as_ref() {
                return Ok((format!("./{}", core.filename), core));
            }
            if let Some(full) = catalog.actor_full.as_ref() {
                return Ok((format!("./{}", full.filename), full));
            }
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                "required actor runtime `actor_wasm_runtime_core.wasm` (or compatible `actor_wasm_runtime.wasm`) is missing from runtime_catalog; pass `--runtime-dir=DIR` or supply a complete `runtime_catalog`",
                0,
                0,
            ));
        }
        if let Some(full) = catalog.actor_full.as_ref() {
            return Ok((format!("./{}", full.filename), full));
        }
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            "required full actor runtime `actor_wasm_runtime.wasm` (document engine) is missing from runtime_catalog; pass `--runtime-dir=DIR` or supply a complete `runtime_catalog`",
            0,
            0,
        ));
    }

    if let Some(core) = catalog.actor_core.as_ref()
        && catalog_url_matches_entry(actor_wasm_url, core, custom_catalog)
    {
        if needs_doc {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "actor runtime `{actor_wasm_url}` is core-only and incompatible with document-engine actors; use `actor_wasm_runtime.wasm` via `--runtime-dir=DIR` or `runtime_catalog`"
                ),
                0,
                0,
            ));
        }
        return Ok((actor_wasm_url.to_owned(), core));
    }
    if let Some(full) = catalog.actor_full.as_ref()
        && catalog_url_matches_entry(actor_wasm_url, full, custom_catalog)
    {
        return Ok((actor_wasm_url.to_owned(), full));
    }

    Err(Diagnostic::new(
        "WASM_RUNTIME_MISSING",
        format!(
            "cannot resolve actor runtime `{actor_wasm_url}` in runtime_catalog; pass `--runtime-dir=DIR` or supply a matching `runtime_catalog` entry"
        ),
        0,
        0,
    ))
}

fn resolve_broker_runtime_from_catalog<'a>(
    broker_wasm_url: &str,
    catalog: &'a RuntimeCatalog,
    custom_catalog: bool,
) -> Result<(String, &'a RuntimeCatalogEntry), Diagnostic> {
    if let Some(broker) = catalog.broker.as_ref()
        && catalog_url_matches_entry(broker_wasm_url, broker, custom_catalog)
    {
        return Ok((broker_wasm_url.to_owned(), broker));
    }
    Err(Diagnostic::new(
        "WASM_RUNTIME_MISSING",
        format!(
            "cannot resolve broker runtime `{broker_wasm_url}` in runtime_catalog; pass `--runtime-dir=DIR` or supply a matching `runtime_catalog` entry"
        ),
        0,
        0,
    ))
}

fn load_runtime_from_dir(
    runtime_dir: &Path,
    filename: &str,
    cache: &mut BTreeMap<String, (Vec<u8>, String)>,
    catalog: Option<&RuntimeCatalog>,
) -> Result<(usize, String), Diagnostic> {
    if let Some((bytes, sha)) = cache.get(filename) {
        return Ok((bytes.len(), sha.clone()));
    }
    let path = runtime_dir.join(filename);
    if !path.is_file() {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            format!(
                "missing required WASM runtime `{filename}` in `--runtime-dir={}`; build/copy the runtime binary into that directory or omit `--runtime-dir` to use a versioned `runtime_catalog`",
                runtime_dir.display()
            ),
            0,
            0,
        ));
    }
    let bytes = fs::read(&path).map_err(|e| {
        Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            format!("failed to read WASM runtime `{}`: {e}", path.display()),
            0,
            0,
        )
    })?;
    if !is_valid_wasm_magic(&bytes) {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_INVALID",
            format!(
                "invalid WASM runtime `{}`: expected `\\0asm` WebAssembly binary header",
                path.display()
            ),
            0,
            0,
        ));
    }
    let sha256 = digest(&bytes);
    if let Some(cat) = catalog {
        for entry in [
            cat.actor_core.as_ref(),
            cat.actor_full.as_ref(),
            cat.broker.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if entry.filename == filename && (entry.sha256 != sha256 || entry.bytes != bytes.len())
            {
                return Err(Diagnostic::new(
                    "WASM_RUNTIME_PIN_CONFLICT",
                    format!(
                        "runtime `{filename}` in `--runtime-dir={}` (sha256={sha256}, {} B) conflicts with runtime_catalog pin (sha256={}, {} B)",
                        runtime_dir.display(),
                        bytes.len(),
                        entry.sha256,
                        entry.bytes
                    ),
                    0,
                    0,
                ));
            }
        }
    }
    let len = bytes.len();
    cache.insert(filename.to_owned(), (bytes, sha256.clone()));
    Ok((len, sha256))
}

fn write_portable_file(root: &Path, rel: &str, bytes: &[u8]) -> io::Result<()> {
    if !portable_path(rel) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("non-portable artifact path `{rel}`"),
        ));
    }
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)
}

/// Emits compiled CSS matching `crate::backends::web::css::emit(checked, "")`
/// without invoking JS or SES emitters.
pub fn emit_css(checked: &Checked<'_>) -> String {
    let mut css = String::from(
        "*{box-sizing:border-box}body{margin:0}input,textarea,button{font:inherit}button:focus-visible,input:focus-visible,textarea:focus-visible{outline:3px solid #6d73ff;outline-offset:3px}[data-compartment]{min-width:0}\n",
    );
    css.push_str("[data-drag-source]{touch-action:none;user-select:none}[data-dragging=true]{opacity:.45}[data-drag-over=true]{outline:2px solid #1961ed;outline-offset:-2px}.lab-drag-overlay{position:fixed!important;z-index:2147483647!important;pointer-events:none!important;opacity:.9;box-shadow:0 8px 24px #0003}.lab-drag-layer{display:contents}.lab-drag-insertion{position:fixed;height:3px;background:#1961ed;z-index:2147483647;pointer-events:none}.lab-drag-fallback{background:#fff;color:#222;padding:8px;border:1px solid #888}.lab-drag-status{position:fixed;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}\n");
    for font in &checked.program.fonts {
        let declaration = checked
            .program
            .assets
            .iter()
            .find(|asset| asset.name == font.regular)
            .expect("checked font reference");
        let symbol = crate::assets::source::symbol(&checked.program, declaration);
        let asset = checked
            .assets
            .manifest
            .assets
            .iter()
            .find(|asset| asset.symbol == symbol)
            .expect("checked font payload");
        css.push_str(&format!(
            "@font-face{{font-family:{};src:url(\"{}\");font-weight:{};font-style:{};font-display:{};}}\n",
            crate::assets::source::font_family(&font.name),
            asset.path,
            font.weight,
            font.style,
            font.display
        ));
    }
    let mut styles = checked.program.styles.iter().peekable();
    while let Some(style) = styles.next() {
        if let Some(p) = &style.parameter {
            css.push_str(&format!(":root{{{}:{}{};}}\n", p.name, p.initial, p.unit));
            continue;
        }
        for condition in &style.media {
            css.push_str("@media ");
            css.push_str(condition);
            css.push('{');
        }
        if let Some(name) = &style.keyframes {
            css.push_str("@keyframes ");
            css.push_str(&animations::emitted_name(name));
            css.push('{');
        }
        css.push_str(&style.selector);
        css.push('{');
        for (key, value) in &style.properties {
            css.push_str(key);
            css.push(':');
            css.push_str(&animations::emitted_value(key, value));
            css.push(';');
        }
        css.push_str("}\n");
        if style.keyframes.is_some() {
            while styles.peek().is_some_and(|next| {
                next.keyframes == style.keyframes
                    && next.media == style.media
                    && next.span == style.span
            }) {
                let next = styles.next().unwrap();
                css.push_str(&next.selector);
                css.push('{');
                for (key, value) in &next.properties {
                    css.push_str(key);
                    css.push(':');
                    css.push_str(value);
                    css.push(';');
                }
                css.push_str("}\n");
            }
            css.push('}');
        }
        for _ in &style.media {
            css.push('}');
        }
    }
    css
}

/// Emits the standalone CSP-safe classic script `stream-swap.mjs` for HTML
/// streaming (minified by default).
pub fn emit_stream_swap_mjs() -> String {
    dom_shell::emit_stream_swap_mjs()
}

/// Emits the standalone CSP-safe classic script `stream-swap.mjs` for HTML
/// streaming, optionally minified.
pub fn emit_stream_swap_mjs_with_options(minify: bool) -> String {
    dom_shell::emit_stream_swap_mjs_with_options(minify)
}

/// Escapes serialized JSON for safe embedding inside a
/// `<script type="application/json">` element (preventing `</script>` breakout,
/// HTML comment parsing, and JS line separator hazards while remaining valid
/// RFC 8259 JSON for `JSON.parse()`).
pub fn escape_json_for_html_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Emits the standalone HTML shell with strict CSP (`script-src 'self' 'wasm-unsafe-eval'`),
/// zero inline scripts, zero `app.js`, and zero `ses.js`.
pub fn emit_index_html(checked: &Checked<'_>, base: &ApplicationBase) -> String {
    emit_index_html_with_origins(checked, base, &BTreeMap::new(), &BTreeSet::new(), None)
}

fn emit_index_html_with_origins(
    checked: &Checked<'_>,
    base: &ApplicationBase,
    origins: &BTreeMap<String, usize>,
    img_origins: &BTreeSet<String>,
    wir_rel: Option<&str>,
) -> String {
    let base_str = base.as_str();
    let connect_src = if origins.is_empty() {
        "'self'".to_owned()
    } else {
        let mut s = String::from("'self'");
        for orig in origins.keys() {
            s.push(' ');
            s.push_str(orig);
        }
        s
    };
    let img_src = if img_origins.is_empty() {
        "'self'".to_owned()
    } else {
        let mut s = String::from("'self'");
        for orig in img_origins {
            s.push(' ');
            s.push_str(orig);
        }
        s
    };
    let font_policy = if checked
        .assets
        .manifest
        .assets
        .iter()
        .any(|asset| asset.kind == crate::assets::bundle::AssetKind::Font)
    {
        "'self'"
    } else {
        "'none'"
    };
    let fonts: String = checked
        .assets
        .manifest
        .assets
        .iter()
        .filter(|asset| asset.kind == crate::assets::bundle::AssetKind::Font)
        .map(|asset| (&asset.path, &asset.mime))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|(path, mime)| {
            format!(
                "<link rel=\"preload\" as=\"font\" href=\"{base_str}{path}\" type=\"{mime}\" crossorigin>"
            )
        })
        .collect();
    let wir_preload = wir_rel
        .map(|rel| rel.trim_start_matches("./"))
        .filter(|rel| !rel.is_empty())
        .map(|rel| {
            format!("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"{base_str}{rel}\">")
        })
        .unwrap_or_default();
    format!(
        r#"<!doctype html>
<html lang="en" data-wodget-autostart="true" data-wodget-manifest="{base}manifest.json" data-app-base="{base}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src {connect_src}; img-src {img_src}; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>{title}</title>{fonts}<link rel="modulepreload" href="{base}dom-shell.mjs">{wir_preload}<link rel="stylesheet" href="{base}app.css">
</head>
<body>
<main id="app" class="{layout}"></main>
<script type="module" src="{base}dom-shell.mjs"></script>
</body>
</html>
"#,
        base = base_str,
        connect_src = connect_src,
        img_src = img_src,
        font_policy = font_policy,
        title = html::escape(&checked.program.title),
        fonts = fonts,
        wir_preload = wir_preload,
        layout = html::escape(&checked.program.layout),
    )
}

/// Emits a complete deterministic [`WasmBundle`] from a checker-issued [`Checked`] program.
pub fn emit_bundle(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle_with_approval(checked, policy, None, options)
}

/// Emits a complete deterministic [`WasmBundle`] from a checker-issued [`Checked`]
/// program and optional independent provider-neutral operator [`boundary::Policy`].
pub fn emit_bundle_with_approval(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle_with_provider_checked(None, checked, policy, approval, options)
}

#[cfg(test)]
thread_local! {
    static LAST_ACTOR_SLICE_ENCODE_COUNT: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

pub(crate) fn emit_bundle_with_provider_checked(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle_with_provider_checked_and_lowered(
        provider_checked,
        checked,
        policy,
        approval,
        None,
        options,
    )
}

pub(crate) fn emit_bundle_with_provider_checked_and_lowered(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    prelowered: Option<&crate::flow_contract::lower::Lowered>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    checked.limits.run(|| {
        emit_bundle_scoped(
            provider_checked,
            checked,
            policy,
            approval,
            prelowered,
            options,
        )
    })
}

fn emit_bundle_scoped(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    prelowered: Option<&crate::flow_contract::lower::Lowered>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    #[cfg(test)]
    LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.set(0));

    if options.embed {
        crate::backends::web::embed::admit_shared_document(checked)?;
    }
    if options.minify_js && !dom_shell::JS_MINIFICATION_AVAILABLE {
        return Err(Diagnostic::new(
            "WASM_MINIFY_UNAVAILABLE",
            "JS minification was requested, but this compiler was built without the `minify-js` Cargo feature",
            0,
            0,
        ));
    }
    let derived = derive_broker_with_neutral(checked, policy, approval, &options.neutral_plans)?;

    let actor_isolation = if checked.ir.actors.is_empty() {
        ActorIsolationMode::NotApplicable
    } else if options.per_actor_isolation {
        ActorIsolationMode::PerActor
    } else {
        ActorIsolationMode::Shared
    };

    // Admit per-actor relay tables (incremental table-length & wire-byte budget
    // plus independent `AI-06` flow-graph coverage) BEFORE slicing/encoding any
    // per-actor WIR binaries so rejected apps fail fast.
    let relays = if actor_isolation == ActorIsolationMode::PerActor {
        if checked.ir.actors.len() > MAX_RELAY_TABLE_LEN {
            return Err(Diagnostic::new(
                "WASM_RELAY_BUDGET",
                format!(
                    "program has {} actors, exceeding MAX_RELAY_TABLE_LEN ({MAX_RELAY_TABLE_LEN})",
                    checked.ir.actors.len()
                ),
                0,
                0,
            ));
        }
        let relays = derive_relay_manifest_with_lowered(checked, policy, prelowered)?;
        validate_relay_manifest_budget(&relays)?;
        verify_relay_ai06_coverage(&relays)?;
        Some(relays)
    } else {
        None
    };

    let mut dom_shell_features = DomShellFeatures::from_checked(checked, &derived);
    if options.enable_ssr {
        dom_shell_features.has_hydration = true;
    }
    dom_shell_features.has_per_actor_isolation = actor_isolation == ActorIsolationMode::PerActor;
    let requested_profile = options
        .value_profile
        .or_else(|| checked.neutral.as_ref().map(|n| n.value_profile))
        .unwrap_or_default();

    let app_css = emit_css(checked);
    let dom_shell_mjs = dom_shell::emit_for_with_options(dom_shell_features, options.minify_js);
    let index_html = (!options.embed).then(|| {
        emit_index_html_with_origins(
            checked,
            &options.base,
            &derived.origins,
            &derived.img_origins,
            (actor_isolation == ActorIsolationMode::Shared).then_some("app.wir"),
        )
    });

    let mut artifacts_map = BTreeMap::new();
    let mut binary_files = BTreeMap::new();
    let mut extra_text_files = BTreeMap::new();
    let mut warnings = checked.warnings.clone();

    let (app_wir, runtime_wir, actor_modules, effective_profile, wir_version) =
        match actor_isolation {
            ActorIsolationMode::PerActor => {
                let slice_index = ir_encode::ProgramIndex::new(&checked.program, &checked.ir);
                let mut modules = Vec::with_capacity(checked.ir.actors.len());
                let mut slice_records: Vec<(String, Vec<u8>)> =
                    Vec::with_capacity(checked.ir.actors.len());
                for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
                    #[cfg(test)]
                    LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.set(c.get() + 1));

                    let slice_wir = ir_encode::encode_actor_slice_with_index(
                        checked,
                        policy,
                        requested_profile,
                        actor_idx,
                        &slice_index,
                    )?;
                    let wir_filename = format!("actor-{actor_idx}.wir");
                    artifacts_map.insert(
                        wir_filename.clone(),
                        ArtifactDigest {
                            bytes: slice_wir.len(),
                            sha256: digest(&slice_wir),
                        },
                    );
                    slice_records.push((wir_filename.clone(), slice_wir));

                    modules.push(ActorModuleRef {
                        actor_idx,
                        actor_name: actor.name.clone(),
                        wasm: String::new(),
                        sha256: String::new(),
                        needs_wir: true,
                        wir: Some(format!("./{wir_filename}")),
                        headless: actor.headless,
                    });
                }

                let slice_refs: Vec<(&str, &[u8])> = slice_records
                    .iter()
                    .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                    .collect();
                let (slice_wir_version, slice_value_profile) =
                    derive_slice_wir_header(&slice_refs, requested_profile)?;

                for (wir_filename, slice_wir) in slice_records {
                    binary_files.insert(wir_filename, slice_wir);
                }

                (
                    None,
                    None,
                    Some(modules),
                    slice_value_profile,
                    Some(slice_wir_version),
                )
            }
            ActorIsolationMode::Shared => {
                let bytes = ir_encode::encode_with_profile(checked, requested_profile)?;
                let (shared_wir_version, shared_value_profile) =
                    parse_wir_header(&bytes, "app.wir")?;
                if shared_value_profile != requested_profile {
                    return Err(Diagnostic::new(
                        "WASM_SLICE_HEADER",
                        format!(
                            "app.wir: WIR value profile {shared_value_profile:?} disagrees with expected {requested_profile:?}"
                        ),
                        0,
                        0,
                    ));
                }
                artifacts_map.insert(
                    "app.wir".to_owned(),
                    ArtifactDigest {
                        bytes: bytes.len(),
                        sha256: digest(&bytes),
                    },
                );
                warnings.push(Diagnostic::new(
                    "WASM_SHARED_ACTOR_VM",
                    "per-actor confinement disabled (--no-per-actor-isolation / per_actor_isolation=false); actors share a single WASM linear memory",
                    0,
                    0,
                ));
                (
                    Some(bytes),
                    Some("./app.wir".to_owned()),
                    None,
                    shared_value_profile,
                    Some(shared_wir_version),
                )
            }
            ActorIsolationMode::NotApplicable => (None, None, None, requested_profile, None),
        };

    artifacts_map.insert(
        "app.css".to_owned(),
        ArtifactDigest {
            bytes: app_css.len(),
            sha256: digest(app_css.as_bytes()),
        },
    );
    artifacts_map.insert(
        "dom-shell.mjs".to_owned(),
        ArtifactDigest {
            bytes: dom_shell_mjs.len(),
            sha256: digest(dom_shell_mjs.as_bytes()),
        },
    );
    if let Some(html) = &index_html {
        artifacts_map.insert(
            "index.html".to_owned(),
            ArtifactDigest {
                bytes: html.len(),
                sha256: digest(html.as_bytes()),
            },
        );
    }

    if !checked.assets.manifest.assets.is_empty() {
        let mut tmp = Artifacts {
            limits: checked.limits.clone(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };
        checked.assets.clone().insert_into(&mut tmp)?;
        for (path, text) in tmp.files {
            artifacts_map.insert(
                path.clone(),
                ArtifactDigest {
                    bytes: text.len(),
                    sha256: digest(text.as_bytes()),
                },
            );
            extra_text_files.insert(path, text);
        }
        for (path, bin) in tmp.binary_files {
            let bytes = bin.bytes().to_vec();
            artifacts_map.insert(
                path.clone(),
                ArtifactDigest {
                    bytes: bytes.len(),
                    sha256: digest(&bytes),
                },
            );
            binary_files.insert(path, bytes);
        }
    }

    // Record flow-contract.evidence.json alongside manifest.json for parity with web target.
    let status = checked
        .flow_contract()
        .status
        .expect("checked program has a flow contract status");
    let evidence_json = serde_json::json!({
        "schema_version": 2,
        "contract_identity": checked.flow_contract_identity(),
        "status": status.name(),
    })
    .to_string();
    artifacts_map.insert(
        "flow-contract.evidence.json".to_owned(),
        ArtifactDigest {
            bytes: evidence_json.len(),
            sha256: digest(evidence_json.as_bytes()),
        },
    );
    extra_text_files.insert("flow-contract.evidence.json".to_owned(), evidence_json);

    let stream_swap = if options.enable_ssr {
        let swap_mjs = emit_stream_swap_mjs_with_options(options.minify_js);
        artifacts_map.insert(
            "stream-swap.mjs".to_owned(),
            ArtifactDigest {
                bytes: swap_mjs.len(),
                sha256: digest(swap_mjs.as_bytes()),
            },
        );
        extra_text_files.insert("stream-swap.mjs".to_owned(), swap_mjs);
        Some("./stream-swap.mjs".to_owned())
    } else {
        None
    };

    // Resolve and pin every referenced actor & broker WASM runtime BEFORE
    // finalizing the manifest or bundle. Never emit empty sha256 digests and
    // never fall back to shared execution on missing runtimes.
    let mut actor_modules = actor_modules;
    let mut resolved_actor_wasm = options.actor_wasm_url.clone();
    let resolved_broker_wasm;
    let mut runtime_pins: BTreeMap<String, String> = BTreeMap::new();

    if let Some(catalog) = options.runtime_catalog.as_ref() {
        validate_runtime_catalog(catalog)?;
    }

    if let Some(runtime_dir) = &options.runtime_dir {
        let mut loaded_cache: BTreeMap<String, (Vec<u8>, String)> = BTreeMap::new();
        let broker_fname = local_runtime_filename(&options.broker_wasm_url).ok_or_else(|| {
            Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "cannot resolve non-local broker runtime `{}` from `--runtime-dir={}`",
                    options.broker_wasm_url,
                    runtime_dir.display()
                ),
                0,
                0,
            )
        })?;
        let (broker_len, broker_sha) = load_runtime_from_dir(
            runtime_dir,
            broker_fname,
            &mut loaded_cache,
            options.runtime_catalog.as_ref(),
        )?;
        resolved_broker_wasm = format!("./{broker_fname}");
        record_runtime_pin(
            &mut runtime_pins,
            &mut artifacts_map,
            &resolved_broker_wasm,
            broker_len,
            &broker_sha,
        )?;

        if let Some(modules) = actor_modules.as_mut() {
            let mut saw_full = false;
            let mut saw_core = false;
            for mod_ref in modules.iter_mut() {
                let needs_doc = actor_needs_doc_engine(checked, &derived, mod_ref.actor_idx);
                let (selected_url, selected_fname) = if options.actor_wasm_url
                    == "./actor_wasm_runtime.wasm"
                {
                    if !needs_doc && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
                        saw_core = true;
                        (
                            "./actor_wasm_runtime_core.wasm".to_owned(),
                            "actor_wasm_runtime_core.wasm",
                        )
                    } else if runtime_dir.join("actor_wasm_runtime.wasm").is_file() {
                        saw_full = true;
                        (
                            "./actor_wasm_runtime.wasm".to_owned(),
                            "actor_wasm_runtime.wasm",
                        )
                    } else {
                        let missing = if needs_doc {
                            "actor_wasm_runtime.wasm"
                        } else {
                            "actor_wasm_runtime_core.wasm (or compatible actor_wasm_runtime.wasm)"
                        };
                        return Err(Diagnostic::new(
                            "WASM_RUNTIME_MISSING",
                            format!(
                                "missing required actor runtime `{missing}` in `--runtime-dir={}`; build/copy the runtime binary or omit `--runtime-dir` to use a versioned `runtime_catalog`",
                                runtime_dir.display()
                            ),
                            0,
                            0,
                        ));
                    }
                } else {
                    let fname =
                        local_runtime_filename(&options.actor_wasm_url).ok_or_else(|| {
                            Diagnostic::new(
                                "WASM_RUNTIME_MISSING",
                                format!(
                                    "cannot resolve non-local actor runtime `{}` from `--runtime-dir={}`",
                                    options.actor_wasm_url,
                                    runtime_dir.display()
                                ),
                                0,
                                0,
                            )
                        })?;
                    if needs_doc && fname == "actor_wasm_runtime_core.wasm" {
                        return Err(Diagnostic::new(
                            "WASM_RUNTIME_MISSING",
                            format!(
                                "actor `{}` requires the full document-engine runtime `actor_wasm_runtime.wasm`, not core-only `{fname}`",
                                mod_ref.actor_name
                            ),
                            0,
                            0,
                        ));
                    }
                    if fname == "actor_wasm_runtime_core.wasm" {
                        saw_core = true;
                    } else {
                        saw_full = true;
                    }
                    (format!("./{fname}"), fname)
                };
                let (rt_len, rt_sha) = load_runtime_from_dir(
                    runtime_dir,
                    selected_fname,
                    &mut loaded_cache,
                    options.runtime_catalog.as_ref(),
                )?;
                record_runtime_pin(
                    &mut runtime_pins,
                    &mut artifacts_map,
                    &selected_url,
                    rt_len,
                    &rt_sha,
                )?;
                mod_ref.wasm = selected_url;
                mod_ref.sha256 = rt_sha;
            }
            if options.actor_wasm_url == "./actor_wasm_runtime.wasm" && saw_core && !saw_full {
                resolved_actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
            }
        } else {
            let selected_fname = if options.actor_wasm_url == "./actor_wasm_runtime.wasm" {
                if !dom_shell_features.needs_doc_engine()
                    && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file()
                {
                    resolved_actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                    "actor_wasm_runtime_core.wasm"
                } else if runtime_dir.join("actor_wasm_runtime.wasm").is_file() {
                    resolved_actor_wasm = "./actor_wasm_runtime.wasm".to_owned();
                    "actor_wasm_runtime.wasm"
                } else {
                    let missing = if dom_shell_features.needs_doc_engine() {
                        "actor_wasm_runtime.wasm"
                    } else {
                        "actor_wasm_runtime_core.wasm (or compatible actor_wasm_runtime.wasm)"
                    };
                    return Err(Diagnostic::new(
                        "WASM_RUNTIME_MISSING",
                        format!(
                            "missing required actor runtime `{missing}` in `--runtime-dir={}`; build/copy the runtime binary or omit `--runtime-dir` to use a versioned `runtime_catalog`",
                            runtime_dir.display()
                        ),
                        0,
                        0,
                    ));
                }
            } else {
                let fname = local_runtime_filename(&options.actor_wasm_url).ok_or_else(|| {
                    Diagnostic::new(
                        "WASM_RUNTIME_MISSING",
                        format!(
                            "cannot resolve non-local actor runtime `{}` from `--runtime-dir={}`",
                            options.actor_wasm_url,
                            runtime_dir.display()
                        ),
                        0,
                        0,
                    )
                })?;
                if dom_shell_features.needs_doc_engine() && fname == "actor_wasm_runtime_core.wasm"
                {
                    return Err(Diagnostic::new(
                        "WASM_RUNTIME_MISSING",
                        "application requires the full document-engine runtime `actor_wasm_runtime.wasm`, not core-only `actor_wasm_runtime_core.wasm`",
                        0,
                        0,
                    ));
                }
                resolved_actor_wasm = format!("./{fname}");
                fname
            };
            let (rt_len, rt_sha) = load_runtime_from_dir(
                runtime_dir,
                selected_fname,
                &mut loaded_cache,
                options.runtime_catalog.as_ref(),
            )?;
            record_runtime_pin(
                &mut runtime_pins,
                &mut artifacts_map,
                &resolved_actor_wasm,
                rt_len,
                &rt_sha,
            )?;
        }

        for (filename, (bytes, _)) in loaded_cache {
            binary_files.insert(filename, bytes);
        }
    } else {
        let builtin_catalog;
        let (catalog, custom_catalog) = match options.runtime_catalog.as_ref() {
            Some(cat) => (cat, true),
            None => {
                builtin_catalog = RuntimeCatalog::builtin();
                (&builtin_catalog, false)
            }
        };
        validate_runtime_catalog(catalog)?;

        let (broker_url, broker_entry) =
            resolve_broker_runtime_from_catalog(&options.broker_wasm_url, catalog, custom_catalog)?;
        resolved_broker_wasm = broker_url;
        record_runtime_pin(
            &mut runtime_pins,
            &mut artifacts_map,
            &resolved_broker_wasm,
            broker_entry.bytes,
            &broker_entry.sha256,
        )?;

        if let Some(modules) = actor_modules.as_mut() {
            let mut saw_full = false;
            let mut saw_core = false;
            for mod_ref in modules.iter_mut() {
                let needs_doc = actor_needs_doc_engine(checked, &derived, mod_ref.actor_idx);
                let (mod_url, entry) = resolve_actor_runtime_from_catalog(
                    &options.actor_wasm_url,
                    needs_doc,
                    catalog,
                    custom_catalog,
                )?;
                record_runtime_pin(
                    &mut runtime_pins,
                    &mut artifacts_map,
                    &mod_url,
                    entry.bytes,
                    &entry.sha256,
                )?;
                if catalog
                    .actor_core
                    .as_ref()
                    .is_some_and(|c| c.filename == entry.filename)
                {
                    saw_core = true;
                } else {
                    saw_full = true;
                }
                mod_ref.wasm = mod_url;
                mod_ref.sha256 = entry.sha256.clone();
            }
            if options.actor_wasm_url == "./actor_wasm_runtime.wasm"
                && saw_core
                && !saw_full
                && let Some(core) = catalog.actor_core.as_ref()
            {
                resolved_actor_wasm = format!("./{}", core.filename);
            }
        } else {
            let (actor_url, actor_entry) = resolve_actor_runtime_from_catalog(
                &options.actor_wasm_url,
                dom_shell_features.needs_doc_engine(),
                catalog,
                custom_catalog,
            )?;
            resolved_actor_wasm = actor_url;
            record_runtime_pin(
                &mut runtime_pins,
                &mut artifacts_map,
                &resolved_actor_wasm,
                actor_entry.bytes,
                &actor_entry.sha256,
            )?;
        }
    }

    let runtime = RuntimeRefs {
        actor_wasm: resolved_actor_wasm,
        broker_wasm: resolved_broker_wasm,
        wir: runtime_wir,
        css: "./app.css".to_owned(),
        dom_shell: "./dom-shell.mjs".to_owned(),
        stream_swap,
        actor_modules,
    };

    let manifest = build_manifest_checked(
        provider_checked,
        checked,
        &derived,
        dom_shell_features,
        artifacts_map,
        runtime,
        &options.base,
        options.embed,
        actor_isolation,
        effective_profile,
        wir_version,
        options.source_pins.as_deref(),
        relays,
    );
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0))?;

    Ok(WasmBundle {
        app_wir,
        app_css,
        dom_shell_mjs,
        index_html,
        manifest,
        manifest_json,
        binary_files,
        extra_text_files,
        broker_policy: derived.policy,
        broker_plans: derived.plans,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backends::{
            wasm::{
                ValueProfile,
                ir_encode::{WIR_CONV_VERSION, WIR_MAGIC, WIR_PROFILE_VERSION, WIR_VERSION},
                manifest::build_manifest,
            },
            web::profile::Profile,
        },
        check::{ActorPolicy, POLICY_SCHEMA_VERSION, check_profile},
        parser,
    };

    fn minimal_policy(program: &crate::ast::Program) -> Policy {
        let mut actors = BTreeMap::new();
        for actor in &program.actors {
            actors.insert(
                actor.name.clone(),
                ActorPolicy {
                    reads: actor.reads.clone(),
                    uses: actor.uses.clone(),
                },
            );
        }
        Policy {
            formatting: None,
            scalars: program.scalars.clone(),
            unions: BTreeMap::new(),
            schema_version: POLICY_SCHEMA_VERSION,
            data: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            actors,
            operations: BTreeMap::new(),
            records: BTreeMap::new(),
            providers: BTreeMap::new(),
        }
    }

    #[test]
    fn wir_v9_bundle_manifest_and_dom_shell_align_for_bounded_and_complete_profiles() {
        let source = r#"
app "WirV9Alignment" {
  layout workspace;
  type Payload = json;
  actor main {
    state raw: Payload = "\"ok\"";
    derive decoded: option<text> = decode_json::<text>(raw);
    view { <p>{value_or(decoded, "")}</p> }
  }
}
"#;
        let program = parser::parse(source).expect("parse WIR v9 program");
        let policy = minimal_policy(&program);
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        for (profile, expected_tag) in [(ValueProfile::Bounded, 0u8), (ValueProfile::Complete, 1u8)]
        {
            // Shared opt-out emits WIR v9 app.wir with profile byte.
            let opts = WasmEmitOptions {
                value_profile: Some(profile),
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            };
            let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
            let app_wir = bundle.app_wir.as_deref().expect("shared app.wir");
            assert!(app_wir.len() >= 9, "WIR v9 must include profile byte");
            assert_eq!(&app_wir[0..4], WIR_MAGIC);
            let header_version = u32::from_le_bytes(app_wir[4..8].try_into().unwrap());
            assert_eq!(header_version, WIR_CONV_VERSION);
            assert_eq!(app_wir[8], expected_tag);
            assert_eq!(bundle.manifest.wir_version, WIR_CONV_VERSION);
            assert_eq!(bundle.manifest.value_profile, profile);
            assert!(
                dom_shell::emit_for_unminified(bundle.manifest.dom_shell_features)
                    .contains("wirVersion === 9"),
                "DOM shell must recognize WIR v9 profile byte"
            );

            // Default per-actor mode emits WIR v12 actor-0.wir with matching profile byte and NO app.wir.
            let iso_opts = WasmEmitOptions {
                value_profile: Some(profile),
                ..WasmEmitOptions::default()
            };
            let iso_bundle =
                emit_bundle(&checked, Some(&policy), &iso_opts).expect("emit isolated WASM bundle");
            assert!(iso_bundle.app_wir.is_none());
            let slice0 = iso_bundle
                .binary_files
                .get("actor-0.wir")
                .expect("actor-0.wir");
            assert_eq!(&slice0[0..4], WIR_MAGIC);
            assert_eq!(
                u32::from_le_bytes(slice0[4..8].try_into().unwrap()),
                ir_encode::WIR_STORE_SCHEMA_VERSION
            );
            assert_eq!(slice0[8], expected_tag);
            assert_eq!(
                iso_bundle.manifest.wir_version,
                ir_encode::WIR_STORE_SCHEMA_VERSION
            );
            assert_eq!(iso_bundle.manifest.value_profile, profile);
        }

        // Standalone `build_manifest` also derives `wir_version == 9` for a WIR v9 program.
        let derived = derive_broker_with_neutral(&checked, Some(&policy), None, &BTreeMap::new())
            .expect("derive broker");
        let features = DomShellFeatures::from_checked(&checked, &derived);
        let standalone_manifest = build_manifest(
            &checked,
            &derived,
            features,
            BTreeMap::new(),
            RuntimeRefs {
                actor_wasm: "./actor_wasm_runtime.wasm".to_owned(),
                broker_wasm: "./fetch_broker_wasm.wasm".to_owned(),
                wir: Some("./app.wir".to_owned()),
                css: "./app.css".to_owned(),
                dom_shell: "./dom-shell.mjs".to_owned(),
                stream_swap: None,
                actor_modules: None,
            },
            &ApplicationBase::default(),
            false,
        );
        assert_eq!(standalone_manifest.wir_version, WIR_CONV_VERSION);
    }

    #[test]
    fn non_v9_bundle_manifest_preserves_wir_v7_and_v8_versions() {
        let source = r#"
app "WirLegacyVersions" {
  layout workspace;
  actor main {
    state label: text = "hi";
    view { <p>{label}</p> }
  }
}
"#;
        let program = parser::parse(source).expect("parse plain program");
        let policy = minimal_policy(&program);
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        for per_actor_isolation in [false, true] {
            for (profile, shared_expected_version) in [
                (ValueProfile::Bounded, WIR_VERSION),
                (ValueProfile::Complete, WIR_PROFILE_VERSION),
            ] {
                let opts = WasmEmitOptions {
                    value_profile: Some(profile),
                    per_actor_isolation,
                    ..WasmEmitOptions::default()
                };
                let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
                if per_actor_isolation {
                    assert!(bundle.app_wir.is_none());
                    let slice0 = bundle.binary_files.get("actor-0.wir").expect("actor-0.wir");
                    let header_version = u32::from_le_bytes(slice0[4..8].try_into().unwrap());
                    assert_eq!(header_version, ir_encode::WIR_STORE_SCHEMA_VERSION);
                    assert_eq!(
                        bundle.manifest.wir_version,
                        ir_encode::WIR_STORE_SCHEMA_VERSION
                    );
                } else {
                    let app_wir = bundle.app_wir.as_deref().expect("shared app.wir");
                    let header_version = u32::from_le_bytes(app_wir[4..8].try_into().unwrap());
                    assert_eq!(header_version, shared_expected_version);
                    assert_eq!(bundle.manifest.wir_version, shared_expected_version);
                }
            }
        }
    }

    #[test]
    fn enable_ssr_emits_stream_swap_artifact_hydration_shell_and_preloads() {
        let source = r#"
app "SsrBundleTest" {
  layout workspace;
  actor main {
    state label: text = "hello";
    view { <p>{label}</p> }
  }
}
"#;
        let program = parser::parse(source).expect("parse program");
        let policy = minimal_policy(&program);
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        // CSR default omits stream-swap.mjs, keeps has_hydration false, and enables
        // per-actor isolation (omitting the unused monolithic /app.wir preload).
        let csr = emit_bundle(&checked, Some(&policy), &WasmEmitOptions::default())
            .expect("emit CSR bundle");
        assert!(!csr.manifest.dom_shell_features.has_hydration);
        assert!(csr.manifest.dom_shell_features.has_per_actor_isolation);
        assert_eq!(
            csr.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(csr.manifest.runtime.actor_modules.is_some());
        assert_eq!(csr.manifest.runtime.wir, None);
        assert!(csr.app_wir.is_none());
        assert!(!csr.manifest.artifacts.contains_key("app.wir"));
        assert_eq!(csr.manifest.runtime.stream_swap, None);
        assert!(!csr.extra_text_files.contains_key("stream-swap.mjs"));
        assert!(!csr.manifest.artifacts.contains_key("stream-swap.mjs"));
        let csr_html = csr.index_html.as_deref().expect("index.html");
        assert!(csr_html.contains("<link rel=\"modulepreload\" href=\"/dom-shell.mjs\">"));
        assert!(
            !csr_html.contains("href=\"/app.wir\""),
            "per-actor default index.html must omit unused /app.wir preload"
        );

        // Legacy shared-VM CSR (`per_actor_isolation: false`) preloads /app.wir.
        let legacy_csr = emit_bundle(
            &checked,
            Some(&policy),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit legacy CSR bundle");
        let legacy_csr_html = legacy_csr.index_html.as_deref().expect("legacy index.html");
        assert!(
            legacy_csr_html
                .contains("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/app.wir\">")
        );

        // SSR-enabled bundle emits stream-swap.mjs, digest, runtime ref, and hydration shell.
        let ssr = emit_bundle(
            &checked,
            Some(&policy),
            &WasmEmitOptions {
                enable_ssr: true,
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit SSR bundle");
        assert!(ssr.manifest.dom_shell_features.has_hydration);
        assert_eq!(ssr.manifest.runtime.wir, None);
        assert!(ssr.app_wir.is_none());
        assert_eq!(
            ssr.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert_eq!(
            ssr.manifest.runtime.stream_swap.as_deref(),
            Some("./stream-swap.mjs")
        );
        let swap_src = ssr
            .extra_text_files
            .get("stream-swap.mjs")
            .expect("stream-swap.mjs in extra_text_files");
        let swap_digest = ssr
            .manifest
            .artifacts
            .get("stream-swap.mjs")
            .expect("stream-swap.mjs digest in manifest.artifacts");
        assert_eq!(swap_digest.bytes, swap_src.len());
        assert_eq!(swap_digest.sha256, digest(swap_src.as_bytes()));
        assert!(ssr.dom_shell_mjs.contains("HydrationMismatchError"));

        // Option B Precaution P1: RuntimeRefs deserializes cleanly when `wir` is omitted.
        let opt_b_json = r#"{"actor_wasm":"./app.wasm","broker_wasm":"./fetch_broker_wasm.wasm","css":"./app.css","dom_shell":"./dom-shell.mjs"}"#;
        let opt_b_refs: RuntimeRefs =
            serde_json::from_str(opt_b_json).expect("deserialize Option B RuntimeRefs");
        assert_eq!(opt_b_refs.wir, None);
        assert_eq!(opt_b_refs.stream_swap, None);
        let reserialized = serde_json::to_string(&opt_b_refs).expect("serialize RuntimeRefs");
        assert!(!reserialized.contains("\"wir\""));
        assert!(!reserialized.contains("\"stream_swap\""));
    }

    #[test]
    fn escape_json_for_html_script_neutralizes_script_breakout_and_preserves_json() {
        let raw = serde_json::json!({
            "html": "</script><script>alert(1)</script><!--&-->",
            "sep": "\u{2028}\u{2029}"
        })
        .to_string();
        let escaped = escape_json_for_html_script(&raw);
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(!escaped.contains('&'));
        assert!(!escaped.contains('\u{2028}'));
        assert!(!escaped.contains('\u{2029}'));
        let reparsed: serde_json::Value =
            serde_json::from_str(&escaped).expect("escaped JSON must remain valid RFC 8259 JSON");
        assert_eq!(
            reparsed["html"],
            "</script><script>alert(1)</script><!--&-->"
        );
        assert_eq!(reparsed["sep"], "\u{2028}\u{2029}");
    }

    #[test]
    fn per_actor_isolation_default_enabled_and_opt_out_omits_slices_modules_and_relays() {
        let source = r#"
app "PerActorIsolationBundle" {
  layout workspace {
    <div class="shell">
      <actor-slot name="doc_pane" />
      <actor-slot name="list_pane" />
    </div>
  }
  type Format = enum { values: ["markdown", "plain"]; };
  type ErrorCode = enum {
    values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"];
  };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record ExportInput { document: document; format: Format; }
  record Exported { text: doc_text; }
  union ExportReply { Ok(Exported); Error(Problem); }

  data Shared {
    filter: text = "all";
  }
  capability write_filter writes Shared.filter;
  capability export_doc query(ExportInput) -> ExportReply host document_export;
  capability mutate_items mutation(text) -> text invalidates query_items;
  capability query_items query(text) -> text;

  actor doc_writer {
    uses write_filter;
    uses export_doc;
    uses mutate_items;
    state doc_secret: text = "DOC_ACTOR_PRIVATE_STATE";
    action publish() {
      invoke write_filter("published");
      let _r = await mutate_items("go");
    }
    view in doc_pane { <button on:click={publish()}>{doc_secret}</button> }
  }

  actor list_reader {
    reads Shared;
    uses query_items;
    state list_secret: text = "LIST_ACTOR_PRIVATE_STATE";
    resource items: text = query_items(Shared.filter);
    view in list_pane { <p>{list_secret}</p> }
  }

  headless actor bg_worker {
    reads Shared;
    state worker_secret: text = "WORKER_ACTOR_PRIVATE_STATE";
    derive seen_filter: text = Shared.filter;
  }
}
"#;
        let policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "scalars": {
    "Format": { "kind": "enum", "values": ["markdown", "plain"] },
    "ErrorCode": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
    "Retry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
    "Message": { "kind": "text", "max_utf8_bytes": 512 }
  },
  "records": {
    "Problem": { "code": { "record": "ErrorCode" }, "retry": { "record": "Retry" }, "message": { "record": "Message" } },
    "ExportInput": { "document": "document", "format": { "record": "Format" } },
    "Exported": { "text": "doc_text" }
  },
  "unions": {
    "ExportReply": { "Ok": { "record": "Exported" }, "Error": { "record": "Problem" } }
  },
  "data": {
    "Shared": { "fields": { "filter": "text" } }
  },
  "capabilities": {
    "write_filter": { "store": "Shared", "field": "filter" }
  },
  "operations": {
    "export_doc": {
      "kind": "query",
      "input": { "record": "ExportInput" },
      "output": { "record": "ExportReply" },
      "binding": "export"
    },
    "mutate_items": {
      "kind": "mutation",
      "input": "text",
      "output": "text",
      "binding": "api",
      "invalidates": [{ "queries": ["query_items"] }]
    },
    "query_items": {
      "kind": "query",
      "input": "text",
      "output": "text",
      "binding": "api"
    }
  },
  "providers": {
    "export": { "transport": "host", "adapter": "document_export" },
    "api": { "transport": "json", "path": "/api/items" }
  },
  "actors": {
    "doc_writer": { "reads": [], "uses": ["write_filter", "export_doc", "mutate_items"] },
    "list_reader": { "reads": ["Shared"], "uses": ["query_items"] },
    "bg_worker": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .expect("parse policy");
        let program = parser::parse(source).expect("parse program");
        let checked = check_profile(&program, &policy, Profile::Uix1).expect("check program");

        // 1. Explicit opt-out (`per_actor_isolation: false`) leaves actor_modules and relays None,
        // omits JSON keys, tree-shakes Option B shell code, and keeps /app.wir preload.
        let legacy_opts = WasmEmitOptions {
            per_actor_isolation: false,
            minify_js: false,
            ..WasmEmitOptions::default()
        };
        let legacy = emit_bundle(&checked, Some(&policy), &legacy_opts).expect("emit legacy");
        assert!(!legacy.manifest.dom_shell_features.has_per_actor_isolation);
        assert!(!legacy.dom_shell_mjs.contains("drainRelayQueue"));
        assert!(!legacy.dom_shell_mjs.contains("hydrateSsrPerActor"));
        assert!(!legacy.dom_shell_mjs.contains("broker_begin_relay_drain"));
        assert_eq!(legacy.manifest.runtime.actor_modules, None);
        assert_eq!(legacy.manifest.relays, None);
        assert!(!legacy.manifest_json.contains("\"actor_modules\""));
        assert!(!legacy.manifest_json.contains("\"relays\""));
        assert!(!legacy.binary_files.contains_key("actor-0.wir"));
        assert!(
            legacy
                .index_html
                .as_deref()
                .expect("legacy index.html")
                .contains("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/app.wir\">")
        );

        // 2. Default (`WasmEmitOptions::default().per_actor_isolation == true`) emits slices,
        // actor_modules, relays, and Option B shell hooks.
        let default_opts = WasmEmitOptions {
            minify_js: false,
            ..WasmEmitOptions::default()
        };
        assert!(default_opts.per_actor_isolation);
        let mut isolated =
            emit_bundle(&checked, Some(&policy), &default_opts).expect("emit isolated");
        assert!(isolated.manifest.dom_shell_features.has_per_actor_isolation);
        assert!(isolated.dom_shell_mjs.contains("broker_begin_relay_drain"));
        assert!(
            isolated
                .dom_shell_mjs
                .contains("actor_deliver_store_update_batch")
        );
        assert!(
            !isolated
                .index_html
                .as_deref()
                .expect("isolated index.html")
                .contains("href=\"/app.wir\"")
        );

        for i in 0..3 {
            let key = format!("actor-{i}.wir");
            let bytes = isolated
                .binary_files
                .get(&key)
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(&bytes[0..4], WIR_MAGIC);
            assert_eq!(
                u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
                ir_encode::WIR_STORE_SCHEMA_VERSION
            );
            let art = isolated
                .manifest
                .artifacts
                .get(&key)
                .unwrap_or_else(|| panic!("missing artifact digest for {key}"));
            assert_eq!(art.bytes, bytes.len());
            assert_eq!(art.sha256, digest(bytes));
        }

        // Neither slice leaks peer actor names or private state strings.
        let s0 = String::from_utf8_lossy(&isolated.binary_files["actor-0.wir"]);
        let s1 = String::from_utf8_lossy(&isolated.binary_files["actor-1.wir"]);
        let s2 = String::from_utf8_lossy(&isolated.binary_files["actor-2.wir"]);
        assert!(s0.contains("DOC_ACTOR_PRIVATE_STATE"));
        assert!(!s0.contains("LIST_ACTOR_PRIVATE_STATE"));
        assert!(!s0.contains("WORKER_ACTOR_PRIVATE_STATE"));
        assert!(!s0.contains("list_reader"));
        assert!(!s0.contains("bg_worker"));

        assert!(s1.contains("LIST_ACTOR_PRIVATE_STATE"));
        assert!(!s1.contains("DOC_ACTOR_PRIVATE_STATE"));
        assert!(!s1.contains("WORKER_ACTOR_PRIVATE_STATE"));
        assert!(!s1.contains("doc_writer"));
        assert!(!s1.contains("bg_worker"));

        assert!(s2.contains("WORKER_ACTOR_PRIVATE_STATE"));
        assert!(!s2.contains("DOC_ACTOR_PRIVATE_STATE"));
        assert!(!s2.contains("LIST_ACTOR_PRIVATE_STATE"));
        assert!(!s2.contains("doc_writer"));
        assert!(!s2.contains("list_reader"));

        let mods = isolated
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules present");
        assert_eq!(mods.len(), 3);
        assert_eq!(mods[0].actor_idx, 0);
        assert_eq!(mods[0].actor_name, "doc_writer");
        assert_eq!(mods[0].wasm, "./actor_wasm_runtime.wasm");
        assert!(mods[0].needs_wir);
        assert_eq!(mods[0].wir.as_deref(), Some("./actor-0.wir"));
        assert!(!mods[0].headless);

        assert_eq!(mods[1].actor_idx, 1);
        assert_eq!(mods[1].actor_name, "list_reader");
        assert_eq!(mods[1].wasm, "./actor_wasm_runtime_core.wasm");
        assert!(mods[1].needs_wir);
        assert_eq!(mods[1].wir.as_deref(), Some("./actor-1.wir"));
        assert!(!mods[1].headless);

        assert_eq!(mods[2].actor_idx, 2);
        assert_eq!(mods[2].actor_name, "bg_worker");
        assert_eq!(mods[2].wasm, "./actor_wasm_runtime_core.wasm");
        assert!(mods[2].needs_wir);
        assert_eq!(mods[2].wir.as_deref(), Some("./actor-2.wir"));
        assert!(mods[2].headless);

        let relays = isolated.manifest.relays.as_ref().expect("relays present");
        assert_eq!(relays.declared_writes.len(), 1);
        assert_eq!(relays.approved_writes, relays.declared_writes);
        assert_eq!(relays.approved_reads.len(), 2); // actors 1 and 2 read Shared
        assert_eq!(relays.declared_invalidations.len(), 1); // actor 0 -> actor 1
        assert_eq!(relays.approved_invalidations, relays.declared_invalidations);
        assert_eq!(relays.flow_graph_relays.len(), 3); // 2 store edges (0->1, 0->2) + 1 inv edge (0->1)

        // 3. `attach_runtime_dir` attaches BOTH full and core runtimes + broker and stamps exact sha256.
        let tmp_dir =
            std::env::temp_dir().join(format!("wodget_s4_rt_both_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create tmp runtime dir");
        let full_bytes = b"\0asm\x01\0\0\0FULL_RUNTIME_STUB";
        let core_bytes = b"\0asm\x01\0\0\0CORE_RUNTIME_STUB";
        let broker_bytes = b"\0asm\x01\0\0\0BROKER_RUNTIME_STUB";
        fs::write(tmp_dir.join("actor_wasm_runtime.wasm"), full_bytes).unwrap();
        fs::write(tmp_dir.join("actor_wasm_runtime_core.wasm"), core_bytes).unwrap();
        fs::write(tmp_dir.join("fetch_broker_wasm.wasm"), broker_bytes).unwrap();

        isolated
            .attach_runtime_dir(&tmp_dir)
            .expect("attach both runtimes");
        let _ = fs::remove_dir_all(&tmp_dir);

        assert!(
            isolated
                .binary_files
                .contains_key("actor_wasm_runtime.wasm")
        );
        assert!(
            isolated
                .binary_files
                .contains_key("actor_wasm_runtime_core.wasm")
        );
        assert!(isolated.binary_files.contains_key("fetch_broker_wasm.wasm"));
        let mods_after = isolated
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules after attach");
        assert_eq!(mods_after[0].sha256, digest(full_bytes));
        assert_eq!(mods_after[1].sha256, digest(core_bytes));
        assert_eq!(mods_after[2].sha256, digest(core_bytes));
        assert_eq!(mods_after[0].sha256.len(), 64);
        assert_eq!(mods_after[1].sha256.len(), 64);

        // 4. `attach_runtime_dir` falls back from core to full if core wasm is absent.
        let tmp_full_only =
            std::env::temp_dir().join(format!("wodget_s4_rt_full_only_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_full_only);
        fs::create_dir_all(&tmp_full_only).expect("create tmp full-only dir");
        fs::write(tmp_full_only.join("actor_wasm_runtime.wasm"), full_bytes).unwrap();
        fs::write(tmp_full_only.join("fetch_broker_wasm.wasm"), broker_bytes).unwrap();

        let fallback_bundle = emit_bundle(
            &checked,
            Some(&policy),
            &WasmEmitOptions {
                per_actor_isolation: true,
                runtime_dir: Some(tmp_full_only.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit fallback bundle");
        let _ = fs::remove_dir_all(&tmp_full_only);
        let fallback_mods = fallback_bundle
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("fallback actor_modules");
        for m in fallback_mods {
            assert_eq!(m.wasm, "./actor_wasm_runtime.wasm");
            assert_eq!(m.sha256, digest(full_bytes));
        }
    }

    #[test]
    fn verify_relay_ai06_coverage_rejects_uncovered_store_and_invalidation_edges() {
        use crate::backends::wasm::manifest::{
            RELAY_KIND_INVALIDATION, RELAY_KIND_STORE, RelayFlowEdge, RelayInvalidationEdge,
            RelayManifest, RelayStoreReadGrant, RelayStoreWriteGrant,
        };
        let store_write = RelayStoreWriteGrant {
            writer_actor: 0,
            cap_id: 1,
            store_id: 2,
            field_id: 3,
        };
        let store_read = RelayStoreReadGrant {
            reader_actor: 1,
            store_id: 2,
        };
        let inv_edge = RelayInvalidationEdge {
            writer_actor: 0,
            op_id: 4,
            when_tag: 0,
            reader_actor: 1,
            query_id: 5,
            late_allowed: false,
        };
        let covered = RelayManifest {
            max_relay_passes: 8,
            cap_ids: BTreeMap::new(),
            store_ids: BTreeMap::new(),
            field_ids: BTreeMap::new(),
            op_ids: BTreeMap::new(),
            when_tag_ids: BTreeMap::new(),
            query_ids: BTreeMap::new(),
            declared_writes: vec![store_write.clone()],
            approved_writes: vec![store_write],
            approved_reads: vec![store_read],
            declared_invalidations: vec![inv_edge.clone()],
            approved_invalidations: vec![inv_edge],
            flow_graph_relays: vec![
                RelayFlowEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 2,
                    sub_id: 3,
                },
                RelayFlowEdge {
                    kind: RELAY_KIND_INVALIDATION,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 4,
                    sub_id: 5,
                },
            ],
        };
        verify_relay_ai06_coverage(&covered).expect("fully covered relays must pass");

        let mut missing_store = covered.clone();
        missing_store
            .flow_graph_relays
            .retain(|e| e.kind != RELAY_KIND_STORE);
        let err = verify_relay_ai06_coverage(&missing_store)
            .expect_err("missing store flow edge must fail closed");
        assert_eq!(err.code, "WASM_RELAY_AI06");
        assert!(err.message.contains("AI-06"));

        let mut missing_inv = covered;
        missing_inv
            .flow_graph_relays
            .retain(|e| e.kind != RELAY_KIND_INVALIDATION);
        let err = verify_relay_ai06_coverage(&missing_inv)
            .expect_err("missing invalidation flow edge must fail closed");
        assert_eq!(err.code, "WASM_RELAY_AI06");
        assert!(err.message.contains("AI-06"));
    }

    #[test]
    fn per_actor_isolation_rejects_over_budget_relays_before_actor_slice_encoding() {
        let writers = 65usize;
        let readers = 64usize;
        let mut src = String::from("app \"OverBudgetBeforeSlicing\" {\n  layout workspace;\n");
        src.push_str("  data Shared { v: text = \"init\"; }\n");
        src.push_str("  capability write_shared writes Shared.v;\n");
        let mut actors_json = serde_json::Map::new();
        for i in 0..writers {
            let is_reader = i < readers;
            src.push_str(&format!("  actor a{i} {{\n"));
            let mut reads = Vec::new();
            if is_reader {
                src.push_str("    reads Shared;\n");
                reads.push(serde_json::Value::String("Shared".to_owned()));
            }
            src.push_str("    uses write_shared;\n");
            src.push_str("    action run() { invoke write_shared(\"v\"); }\n");
            if is_reader {
                src.push_str("    view { <button on:click={run()}>{Shared.v}</button> }\n");
            } else {
                src.push_str("    view { <button on:click={run()}>{\"w\"}</button> }\n");
            }
            src.push_str("  }\n");
            actors_json.insert(
                format!("a{i}"),
                serde_json::json!({ "reads": reads, "uses": ["write_shared"] }),
            );
        }
        src.push_str("}\n");

        let policy = Policy::from_json(
            &serde_json::json!({
                "schema_version": 3,
                "data": { "Shared": { "fields": { "v": "text" } } },
                "capabilities": { "write_shared": { "store": "Shared", "field": "v" } },
                "operations": {},
                "providers": {},
                "actors": actors_json,
            })
            .to_string(),
        )
        .expect("parse over-budget policy");
        let program = parser::parse(&src).expect("parse 65-actor app");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 65-actor");

        let opts = WasmEmitOptions {
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        };
        let err = match emit_bundle(&checked, Some(&policy), &opts) {
            Ok(_) => panic!("65x64 = 4,160 fan-out must fail closed with WASM_RELAY_BUDGET"),
            Err(err) => err,
        };
        assert_eq!(err.code, "WASM_RELAY_BUDGET");
        assert!(err.message.contains("flow_graph_relays"));
        assert!(err.message.contains("MAX_RELAY_TABLE_LEN"));
        assert_eq!(
            LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.get()),
            0,
            "over-budget relay admission must reject BEFORE encoding any actor WIR slice"
        );

        // Verify a valid pre-lowered bundle path still encodes every actor slice.
        let ok_src = r#"
app "PreloweredOk" {
  layout workspace;
  data Shared { v: text = "init"; }
  capability write_shared writes Shared.v;
  actor writer {
    uses write_shared;
    action run() { invoke write_shared("ok"); }
    view { <button on:click={run()}>{"go"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.v}</p> }
  }
}
"#;
        let ok_policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "v": "text" } } },
  "capabilities": { "write_shared": { "store": "Shared", "field": "v" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_shared"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .expect("parse ok policy");
        let ok_program = parser::parse(ok_src).expect("parse ok program");
        let ok_checked = check_profile(&ok_program, &ok_policy, Profile::Legacy).expect("check ok");
        let prelowered =
            crate::backends::wasm::manifest::lower_flow_graph_for_relays(&ok_checked, &ok_policy);
        let bundle = emit_bundle_with_provider_checked_and_lowered(
            None,
            &ok_checked,
            Some(&ok_policy),
            None,
            Some(&prelowered),
            &opts,
        )
        .expect("emit bundle with prelowered flow graph");
        assert_eq!(LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.get()), 2);
        assert_eq!(
            bundle
                .manifest
                .relays
                .as_ref()
                .expect("relays")
                .flow_graph_relays
                .len(),
            1
        );
    }

    #[test]
    fn phase45_runtime_catalog_shared_warning_emit_checked_and_clean_publish() {
        let two_actor_src = r#"
app "Phase45TwoActor" {
  layout workspace;
  data Shared { note: text = "init"; }
  capability write_note writes Shared.note;
  actor writer {
    uses write_note;
    action send() { invoke write_note("hello"); }
    view { <button on:click={send()}>{"Send"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.note}</p> }
  }
}
"#;
        let two_actor_policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "note": "text" } } },
  "capabilities": { "write_note": { "store": "Shared", "field": "note" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_note"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .expect("parse two-actor policy");
        let two_prog = parser::parse(two_actor_src).expect("parse two-actor app");
        let two_checked =
            check_profile(&two_prog, &two_actor_policy, Profile::Legacy).expect("check two-actor");

        // 1. `emit(checked)` and `emit_embed(checked)` (without explicit `&Policy`)
        //    derive real relays (no fabricated empty graph, no silent downgrade to shared)
        //    and pin real 64-hex catalog digests (zero empty hashes).
        let emitted = crate::backends::wasm::emit(&two_checked).expect("emit(checked)");
        assert_eq!(
            emitted.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(emitted.app_wir.is_none());
        assert_eq!(emitted.manifest.runtime.wir, None);
        assert!(!emitted.manifest.artifacts.contains_key("app.wir"));
        assert_eq!(emitted.wir_slice_count(), 2);
        assert!(emitted.total_wir_bytes() > 0);
        assert!(
            !emitted
                .warnings
                .iter()
                .any(|w| w.code == "WASM_SHARED_ACTOR_VM"),
            "per_actor mode must not emit WASM_SHARED_ACTOR_VM warning"
        );
        let relays = emitted.manifest.relays.as_ref().expect("relays");
        assert_eq!(relays.declared_writes.len(), 1);
        assert_eq!(relays.approved_reads.len(), 1);
        assert_eq!(relays.flow_graph_relays.len(), 1);
        let builtin = RuntimeCatalog::builtin();
        let builtin_core = builtin.actor_core.as_ref().unwrap();
        let builtin_broker = builtin.broker.as_ref().unwrap();
        let mods = emitted
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules");
        assert_eq!(mods.len(), 2);
        for m in mods {
            assert_eq!(m.wasm, "./actor_wasm_runtime_core.wasm");
            assert_eq!(m.sha256, builtin_core.sha256);
            assert_eq!(m.sha256.len(), 64);
        }
        assert_eq!(
            emitted.manifest.artifacts["actor_wasm_runtime_core.wasm"].sha256,
            builtin_core.sha256
        );
        assert_eq!(
            emitted.manifest.artifacts["fetch_broker_wasm.wasm"].sha256,
            builtin_broker.sha256
        );

        let embedded = crate::backends::wasm::emit_embed(&two_checked).expect("emit_embed");
        assert!(embedded.index_html.is_none());
        assert_eq!(
            embedded.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(embedded.app_wir.is_none());
        assert_eq!(
            embedded.manifest.relays.as_ref().unwrap().flow_graph_relays,
            relays.flow_graph_relays
        );

        // 2. Shared opt-out emits exactly one WASM_SHARED_ACTOR_VM warning and app.wir.
        let shared = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit shared");
        assert_eq!(
            shared.manifest.actor_isolation,
            Some(ActorIsolationMode::Shared)
        );
        assert!(shared.app_wir.is_some());
        assert_eq!(shared.wir_slice_count(), 0);
        assert_eq!(
            shared.total_wir_bytes(),
            shared.app_wir.as_ref().unwrap().len()
        );
        let shared_warnings: Vec<_> = shared
            .warnings
            .iter()
            .filter(|w| w.code == "WASM_SHARED_ACTOR_VM")
            .collect();
        assert_eq!(
            shared_warnings.len(),
            1,
            "shared mode must emit exactly one WASM_SHARED_ACTOR_VM warning"
        );

        // 3. Runtime catalog fail-closed checks: custom URL without catalog, incomplete catalog,
        //    conflicting SHA-256 pins, missing runtime in --runtime-dir, bad \0asm magic.
        let err_custom_url = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                actor_wasm_url: "./custom_actor.wasm".to_owned(),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("unresolved custom actor_wasm_url must fail closed");
        assert_eq!(err_custom_url.code, "WASM_RUNTIME_MISSING");

        let incomplete_catalog = RuntimeCatalog {
            schema_version: RUNTIME_CATALOG_SCHEMA_VERSION,
            actor_core: None,
            actor_full: None,
            broker: builtin.broker.clone(),
        };
        let err_incomplete = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_catalog: Some(incomplete_catalog),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("incomplete catalog must fail closed");
        assert_eq!(err_incomplete.code, "WASM_RUNTIME_MISSING");

        let conflicting_catalog = RuntimeCatalog {
            schema_version: RUNTIME_CATALOG_SCHEMA_VERSION,
            actor_core: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime.wasm".to_owned(),
                bytes: 100,
                sha256: "a".repeat(64),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            actor_full: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime.wasm".to_owned(),
                bytes: 100,
                sha256: "b".repeat(64),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            broker: builtin.broker.clone(),
        };
        let err_conflict = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_catalog: Some(conflicting_catalog),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("conflicting pins must fail closed");
        assert_eq!(err_conflict.code, "WASM_RUNTIME_PIN_CONFLICT");

        let bad_rt_dir =
            std::env::temp_dir().join(format!("wodget_p45_bad_rt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&bad_rt_dir);
        fs::create_dir_all(&bad_rt_dir).unwrap();
        // Missing broker fails closed with WASM_RUNTIME_MISSING.
        fs::write(
            bad_rt_dir.join("actor_wasm_runtime_core.wasm"),
            b"\0asm\x01\0\0\0CORE",
        )
        .unwrap();
        let err_missing_broker = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_dir: Some(bad_rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("missing broker in runtime_dir must fail closed");
        assert_eq!(err_missing_broker.code, "WASM_RUNTIME_MISSING");

        // Corrupt non-WASM bytes fail closed with WASM_RUNTIME_INVALID.
        fs::write(bad_rt_dir.join("fetch_broker_wasm.wasm"), b"NOT_WASM_BYTES").unwrap();
        let err_bad_magic = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_dir: Some(bad_rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("invalid wasm magic must fail closed");
        assert_eq!(err_bad_magic.code, "WASM_RUNTIME_INVALID");
        let _ = fs::remove_dir_all(&bad_rt_dir);

        // 4. Slice header agreement check fails closed with WASM_SLICE_HEADER.
        let mut s0 = Vec::from(&b"WIR1"[..]);
        s0.extend_from_slice(&12u32.to_le_bytes());
        s0.push(0);
        let mut s1 = Vec::from(&b"WIR1"[..]);
        s1.extend_from_slice(&11u32.to_le_bytes());
        s1.push(0);
        let err_hdr = derive_slice_wir_header(
            &[("actor-0.wir", &s0), ("actor-1.wir", &s1)],
            ValueProfile::Bounded,
        )
        .expect_err("disagreeing slice versions must fail closed");
        assert_eq!(err_hdr.code, "WASM_SLICE_HEADER");

        // 5. Clean destination publishing: shared -> isolated -> decreasing actors -> shared,
        //    always preserving unrelated user files!
        let one_actor_src = r#"
app "Phase45OneActor" {
  layout workspace;
  actor only {
    state msg: text = "one";
    view { <p>{msg}</p> }
  }
}
"#;
        let one_prog = parser::parse(one_actor_src).unwrap();
        let one_pol = minimal_policy(&one_prog);
        let one_checked = check_profile(&one_prog, &one_pol, Profile::Legacy).unwrap();
        let one_iso =
            emit_bundle(&one_checked, Some(&one_pol), &WasmEmitOptions::default()).unwrap();

        let pub_dir =
            std::env::temp_dir().join(format!("wodget_p45_publish_{}", std::process::id()));
        let _ = fs::remove_dir_all(&pub_dir);
        fs::create_dir_all(&pub_dir).unwrap();
        fs::write(pub_dir.join("user-notes.txt"), "keep me").unwrap();
        fs::write(pub_dir.join("custom.wir"), "user file").unwrap();

        // Step A: shared writes app.wir
        shared.write_to(&pub_dir).unwrap();
        assert!(pub_dir.join("app.wir").is_file());
        assert!(!pub_dir.join("actor-0.wir").exists());
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );

        // Step B: shared -> isolated (2 actors) removes stale app.wir, writes actor-0.wir & actor-1.wir
        emitted.write_to(&pub_dir).unwrap();
        assert!(
            !pub_dir.join("app.wir").exists(),
            "stale app.wir must be removed"
        );
        assert!(pub_dir.join("actor-0.wir").is_file());
        assert!(pub_dir.join("actor-1.wir").is_file());
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("custom.wir")).unwrap(),
            "user file"
        );

        // Step C: decreasing actor count (2 -> 1) removes stale actor-1.wir
        one_iso.write_to(&pub_dir).unwrap();
        assert!(!pub_dir.join("app.wir").exists());
        assert!(pub_dir.join("actor-0.wir").is_file());
        assert!(
            !pub_dir.join("actor-1.wir").exists(),
            "stale actor-1.wir must be removed"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );

        // Step D: isolated -> shared removes stale actor-0.wir and writes app.wir
        shared.write_to(&pub_dir).unwrap();
        assert!(pub_dir.join("app.wir").is_file());
        assert!(
            !pub_dir.join("actor-0.wir").exists(),
            "stale actor-0.wir must be removed"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("custom.wir")).unwrap(),
            "user file"
        );

        let _ = fs::remove_dir_all(&pub_dir);
    }
}
