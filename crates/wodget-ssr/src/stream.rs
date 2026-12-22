//! Core chunked HTML streaming engine (`stream_page`) for Wodget Option A
//! (bytecode interpreter + `app.wir`) and Option B (AOT `app.wasm` with
//! `CAP_NEEDS_WIR == 0` and `runtime.wir == None`).
//!
//! Strict invariants enforced by this module:
//! - Fresh per-request [`ActorEngine`] and [`BrokerEngine`] instances.
//! - Zero inline `<script>` (only `type="application/json"` data blocks and
//!   external `src=` ES modules) and strict `style-src 'self'` CSP parity.
//! - Every `OP_QUERY` transport call is mediated through the Verus-verified
//!   `fetch-boundary-checked` broker (`Call` -> `Issue` -> `Observation::Dispatch`).
//! - `OP_MUTATION`, `OP_STREAM`, timers, and browser-only host ops are strictly
//!   deferred to the browser client and NEVER executed during `GET` SSR.
//! - Timed-out queries are cancelled in the broker and omitted from replay JSON
//!   so the browser hydrates and fetches them cleanly.

use crate::{
    engine::{ActorEngine, BrokerEngine},
    host::{
        SsrHostContext, is_valid_html_data_attr_name, is_valid_html_data_attr_value,
        is_valid_http_header_name, is_valid_http_header_value,
    },
    transport::{SsrQueryOutcome, SsrQueryRequest, SsrTransport},
};
use actor_wasm_runtime::{
    ir_bin::{
        CAP_NEEDS_WIR, CAP_SSR_HTML, ERR_RUNTIME, EffectIntent, OP_MUTATION, OP_QUERY, OP_STREAM,
        SsrActorExternalOp, SsrChunk, SsrContext, SsrResponseFrame, SsrRouteOp, WIR_CONV_VERSION,
        WIR_MAGIC, WIR_PROFILE_VERSION, WIR_VERSION_V1, WIR_VERSION_V6,
        decode_ssr_frame_with_profile,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_deliver_tagged_response,
            encode_ssr_context,
        },
    },
    ssr::{escape_attr, escape_text},
    value::ValueProfile as RuntimeValueProfile,
};
use fetch_boundary_checked::{
    authority::{Atom, Owner},
    dispatch::{Field, FieldRule, Invocation, Plan, Request as BrokerRequest},
    effect_plan::{Effect as BrokerEffect, Grant, Policy as BrokerPolicy},
    mediation::{Command as BrokerCommand, Frame as BrokerFrame, Observation},
};
use fetch_broker_wasm::wire::{
    CHANNEL_PATH, METHOD_DELETE, METHOD_GET, METHOD_PATCH, METHOD_POST, METHOD_PUT, OBS_DISPATCH,
    ORIGIN_SAME, decode_observation, encode_check_plan, encode_frame, encode_init,
    push_header_fields, push_optional_query_fields, push_query_fields,
};
use serde::Serialize;
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use wodget::{
    assets::bundle::AssetKind,
    wasm::{
        ActorGrantEntry, RouteRule, ValueProfile, WasmBundle, WasmManifest, WireGrant,
        escape_json_for_html_script,
    },
    web::ApplicationBase,
};

const WORK_LIMIT: usize = 500_000;
const MAX_MANIFEST_BYTES: usize = 2_000_000;
const MAX_ASSET_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONCURRENT_SSR_QUERIES: usize = 16;
const MAX_GLOBAL_SSR_QUERY_THREADS: usize = 64;
const MAX_SSR_REPLAY_STEPS: usize = 1024;
const WIRE_MAX_ROUTE_URL_BYTES: usize = 8192;
const NEUTRAL_MAX_TRANSPORT_URL_BYTES: usize = 65_536;
const DEFAULT_SSR_DEADLINE_MS: u64 = 250;
pub(crate) const MAX_SSR_DEADLINE_MS: u64 = 60_000;

static DOM_PREFIX_SEQ: AtomicU64 = AtomicU64::new(1);
static ACTIVE_SSR_QUERY_THREADS: AtomicUsize = AtomicUsize::new(0);

struct WorkerPermit {
    request_active: Option<Arc<AtomicUsize>>,
}

impl WorkerPermit {
    fn try_acquire(request_active: Arc<AtomicUsize>) -> Option<Self> {
        let req_ok = request_active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                (cur < MAX_CONCURRENT_SSR_QUERIES).then_some(cur + 1)
            })
            .is_ok();
        if !req_ok {
            return None;
        }
        let global_ok = ACTIVE_SSR_QUERY_THREADS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                (cur < MAX_GLOBAL_SSR_QUERY_THREADS).then_some(cur + 1)
            })
            .is_ok();
        if !global_ok {
            request_active.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self {
            request_active: Some(request_active),
        })
    }
}

impl Drop for WorkerPermit {
    fn drop(&mut self) {
        ACTIVE_SSR_QUERY_THREADS.fetch_sub(1, Ordering::AcqRel);
        if let Some(req_active) = self.request_active.take() {
            req_active.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Generates a fresh, safe per-request DOM ID prefix accepted by
/// `actor_set_dom_prefix`.
pub fn next_dom_prefix() -> String {
    let seq = DOM_PREFIX_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("wm-ssr-{seq}")
}

/// Static asset bytes and MIME type loaded from a compiled bundle directory.
#[derive(Clone, Debug)]
pub struct ServedAsset {
    pub bytes: Vec<u8>,
    pub mime: String,
}

/// Loaded compiled Wodget WASM bundle ready for SSR streaming and static serving.
#[derive(Clone, Debug)]
pub struct SsrBundle {
    pub manifest: WasmManifest,
    pub manifest_json: String,
    /// `true` when `manifest.json` explicitly declared grant tables
    /// (`actor_grants`, `broker_declared`, or `broker_approved`) or has
    /// `schema_version >= 2`. Explicit empty grant tables always fail closed.
    pub has_explicit_grants: bool,
    pub wir_bytes: Option<Vec<u8>>,
    pub app_css: String,
    pub dom_shell_mjs: String,
    pub stream_swap_mjs: Option<String>,
    pub wasm_files: BTreeMap<String, Vec<u8>>,
    pub assets: BTreeMap<String, ServedAsset>,
    pub csp: String,
}

/// Per-request SSR parameters.
#[derive(Clone, Debug)]
pub struct SsrRequest {
    /// Request URL path (e.g., `"/"` or `"/items/42"`).
    pub path: String,
    /// Raw query string without leading `?` (leading `?` is stripped if present).
    pub query: String,
    /// Fresh per-request DOM ID prefix passed to `actor_set_dom_prefix` and
    /// stamped onto `<main id="app" data-wodget-dom-prefix="...">`.
    pub dom_prefix: String,
    /// Wall-clock SSR query budget in milliseconds (default `250`).
    pub ssr_deadline_ms: u64,
    /// Optional host-supplied per-request SSR context.
    pub host: Option<SsrHostContext>,
}

impl Default for SsrRequest {
    fn default() -> Self {
        Self::new("/", "")
    }
}

impl SsrRequest {
    /// Creates a new SSR request with a fresh per-request `dom_prefix` and the
    /// default 250ms streaming deadline.
    pub fn new(path: impl Into<String>, query: impl Into<String>) -> Self {
        let raw_query = query.into();
        let query = raw_query.strip_prefix('?').unwrap_or(&raw_query).to_owned();
        Self {
            path: path.into(),
            query,
            dom_prefix: next_dom_prefix(),
            ssr_deadline_ms: DEFAULT_SSR_DEADLINE_MS,
            host: None,
        }
    }

    /// Sets the wall-clock SSR query deadline in milliseconds.
    pub fn with_deadline_ms(mut self, deadline_ms: u64) -> Self {
        self.ssr_deadline_ms = deadline_ms;
        self
    }

    /// Sets an explicit DOM ID prefix (must be a valid SVG/DOM identifier <= 64 bytes).
    pub fn with_dom_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.dom_prefix = prefix.into();
        self
    }

    /// Attaches a per-request host context.
    pub fn with_host(mut self, host: SsrHostContext) -> Self {
        self.host = Some(host);
        self
    }
}

/// Summary telemetry produced by [`stream_page`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsrStreamReport {
    /// Total logical flushes written (`1` shell + `update_chunks` + `1` final).
    pub chunks_flushed: usize,
    /// Number of mid-stream update chunks flushed (swap templates + replay scripts).
    pub update_chunks: usize,
    /// Number of `OP_QUERY` effects approved by the broker and dispatched to `SsrTransport`.
    pub queries_dispatched: usize,
    /// Number of queries that completed before `ssr_deadline_ms` and were delivered.
    pub queries_completed: usize,
    /// Number of in-flight queries cancelled in the broker due to `ssr_deadline_ms` expiry.
    pub queries_timed_out: usize,
    /// Number of queries denied by the broker or missing grant/route authority.
    pub queries_denied: usize,
    /// Number of queries deferred to client hydration (e.g., provider-neutral,
    /// streaming/NDJSON, `confined_wasm`, `trusted_host`, `local_only`, or worker saturation).
    pub queries_deferred: usize,
    /// Number of `OP_MUTATION` effects strictly deferred to the browser client.
    pub mutations_deferred: usize,
    /// Number of `OP_STREAM` effects strictly deferred to the browser client.
    pub streams_deferred: usize,
    /// Number of timer effects strictly deferred to the browser client.
    pub timers_deferred: usize,
    /// Number of read-only host ops (`history_watch`, `session_info`) fulfilled on SSR.
    pub host_ops_fulfilled: usize,
    /// Number of browser-only host ops deferred to the browser client.
    pub host_ops_deferred: usize,
    /// Number of replay entries emitted inside `<script type="application/json" data-wodget-replay>`.
    pub replay_entries_emitted: usize,
}

#[derive(Serialize)]
struct ReplayEntry {
    effect_id: u32,
    actor: u32,
    op: String,
    body: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// Validates a canonical CSP `connect-src` origin matching `src/server.rs`
/// byte-for-byte.
pub fn is_valid_csp_origin(s: &str) -> bool {
    let (https, authority) = if let Some(a) = s.strip_prefix("https://") {
        (true, a)
    } else if let Some(a) = s.strip_prefix("http://") {
        (false, a)
    } else {
        return false;
    };
    if authority.is_empty()
        || authority.len() > wodget::limits::provider_origin_bytes()
        || authority.contains(['/', '\\', '?', '#', '@', ';', ',', '\'', '"'])
        || authority.bytes().any(|b| b <= 32 || b >= 127)
    {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if !https && !matches!(host, "localhost" | "127.0.0.1") {
        return false;
    }
    if host.is_empty()
        || host.ends_with('.')
        || host.split('.').any(|p| {
            p.is_empty()
                || p.len() > 63
                || p.starts_with('-')
                || p.ends_with('-')
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return false;
    }
    let last = host.rsplit('.').next().unwrap_or("");
    if (last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit())))
        && !host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.to_string() == host)
    {
        return false;
    }
    if let Some(p) = port {
        let Ok(n) = p.parse::<u16>() else {
            return false;
        };
        if n == 0 || n.to_string() != p || n == if https { 443 } else { 80 } {
            return false;
        }
    }
    true
}

/// Builds the strict Content-Security-Policy header / `<meta>` value matching
/// `src/backends/wasm/bundle.rs` and `src/server.rs` byte-for-byte.
pub fn build_wasm_csp(has_fonts: bool, origins: &BTreeMap<String, usize>) -> io::Result<String> {
    let mut connect_src = String::from("'self'");
    for origin in origins.keys() {
        if !is_valid_csp_origin(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid origin in wasm manifest: {origin:?}"),
            ));
        }
        connect_src.push(' ');
        connect_src.push_str(origin);
    }
    let font_policy = if has_fonts { "'self'" } else { "'none'" };
    Ok(format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src {connect_src}; img-src 'self'; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'"
    ))
}

/// Validates a root-level `.wasm` filename (`/<ASCII [A-Za-z0-9._-]+>.wasm`)
/// without path separators, leading dots, or `..`.
pub fn safe_root_wasm_filename(path: &str) -> Option<&str> {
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

fn is_regular_non_symlink(path: &Path) -> bool {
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

fn is_safe_dom_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || s == "true" {
        return false;
    }
    (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_portable_rel_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path
            .bytes()
            .any(|b| b < 32 || b == 127 || b == b'\\' || b == b':')
    {
        return false;
    }
    path.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn read_regular_bounded(root: &Path, rel: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
    let clean = rel.trim_start_matches("./");
    if !is_portable_rel_path(clean) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("non-portable bundle path `{rel}`"),
        ));
    }
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = clean.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        let meta = fs::symlink_metadata(&cur)?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if meta.file_type().is_symlink()
            || reparse
            || (idx + 1 == parts.len() && !meta.is_file())
            || (idx + 1 < parts.len() && !meta.is_dir())
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("bundle path `{rel}` traverses symlink or special file"),
            ));
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(&cur)?
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("bundle file `{rel}` exceeds {max_bytes} byte limit"),
        ));
    }
    Ok(bytes)
}

pub(crate) fn clean_rel_ref(raw: &str) -> &str {
    raw.trim_start_matches("./").trim_start_matches('/')
}

fn validate_asset_mime(mime: &str) -> io::Result<()> {
    if mime.is_empty() || mime.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid MIME type in manifest: {mime:?}"),
        ));
    }
    Ok(())
}

fn validate_wir_header(wir: &[u8], expected_profile: ValueProfile) -> io::Result<()> {
    if wir.len() < 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WIR header truncated (fewer than 8 bytes)",
        ));
    }
    if wir[0..4] != WIR_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WIR magic mismatch (expected WIR1)",
        ));
    }
    let version = u32::from_le_bytes([wir[4], wir[5], wir[6], wir[7]]);
    if !(WIR_VERSION_V1..=WIR_CONV_VERSION).contains(&version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported WIR version {version}"),
        ));
    }
    let has_profile_byte =
        version == WIR_VERSION_V6 || version == WIR_PROFILE_VERSION || version == WIR_CONV_VERSION;
    let profile_byte = if has_profile_byte {
        if wir.len() < 9 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("WIR v{version} profile header truncated"),
            ));
        }
        wir[8]
    } else {
        0
    };
    let wir_profile = match profile_byte {
        0 => ValueProfile::Bounded,
        1 => ValueProfile::Complete,
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid WIR value profile byte {other}"),
            ));
        }
    };
    if wir_profile != expected_profile {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "WIR value profile ({wir_profile:?}) differs from manifest ({expected_profile:?})"
            ),
        ));
    }
    Ok(())
}

fn normalize_manifest_base_path(manifest: &mut WasmManifest) -> io::Result<()> {
    let base_raw = if manifest.base_path.is_empty() {
        "/"
    } else {
        manifest.base_path.as_str()
    };
    let normalized = ApplicationBase::parse(base_raw).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid manifest base_path `{base_raw}`: {e}"),
        )
    })?;
    manifest.base_path = normalized.as_str().to_owned();
    Ok(())
}

impl SsrBundle {
    /// Loads a compiled Wodget WASM bundle directory from disk.
    ///
    /// Supports both Option A bundles (`manifest.runtime.wir = Some("./app.wir")`)
    /// and Option B AOT bundles (`manifest.runtime.wir = None`).
    pub fn load_from_dir(dir: &Path) -> io::Result<Self> {
        let root = dir.canonicalize()?;
        let manifest_bytes = read_regular_bounded(&root, "manifest.json", MAX_MANIFEST_BYTES)?;
        let manifest_json = String::from_utf8(manifest_bytes).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid UTF-8 in manifest.json: {e}"),
            )
        })?;
        let raw_manifest: JsonValue = serde_json::from_str(&manifest_json).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid manifest.json: {e}"),
            )
        })?;
        let mut manifest: WasmManifest = serde_json::from_str(&manifest_json).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid manifest.json: {e}"),
            )
        })?;
        let has_explicit_grants = raw_manifest.as_object().is_some_and(|obj| {
            obj.contains_key("actor_grants")
                || obj.contains_key("broker_declared")
                || obj.contains_key("broker_approved")
        }) || manifest.schema_version >= 2;
        normalize_manifest_base_path(&mut manifest)?;

        let wir_bytes = match manifest.runtime.wir.as_deref() {
            Some(rel) => {
                let bytes = read_regular_bounded(&root, rel, MAX_ASSET_BYTES)?;
                validate_wir_header(&bytes, manifest.value_profile)?;
                Some(bytes)
            }
            None => None,
        };

        let css_rel = if manifest.runtime.css.is_empty() {
            "app.css"
        } else {
            manifest.runtime.css.as_str()
        };
        let app_css = String::from_utf8(read_regular_bounded(&root, css_rel, MAX_ASSET_BYTES)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let shell_rel = if manifest.runtime.dom_shell.is_empty() {
            "dom-shell.mjs"
        } else {
            manifest.runtime.dom_shell.as_str()
        };
        let dom_shell_mjs =
            String::from_utf8(read_regular_bounded(&root, shell_rel, MAX_ASSET_BYTES)?)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let stream_swap_mjs = if let Some(rel) = manifest.runtime.stream_swap.as_deref() {
            let bytes = read_regular_bounded(&root, rel, MAX_ASSET_BYTES)?;
            Some(
                String::from_utf8(bytes)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            )
        } else if is_regular_non_symlink(&root.join("stream-swap.mjs")) {
            let bytes = read_regular_bounded(&root, "stream-swap.mjs", MAX_ASSET_BYTES)?;
            Some(
                String::from_utf8(bytes)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            )
        } else {
            None
        };

        let mut wasm_files = BTreeMap::new();
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            let slash_name = format!("/{name_str}");
            if safe_root_wasm_filename(&slash_name).is_some()
                && is_regular_non_symlink(&entry.path())
            {
                let bytes = read_regular_bounded(&root, name_str, MAX_ASSET_BYTES * 4)?;
                wasm_files.insert(name_str.to_owned(), bytes);
            }
        }

        let mut assets = BTreeMap::new();
        for runtime_wasm in [
            manifest.runtime.actor_wasm.as_str(),
            manifest.runtime.broker_wasm.as_str(),
        ] {
            let clean = clean_rel_ref(runtime_wasm);
            if !clean.is_empty()
                && !wasm_files.contains_key(clean)
                && !assets.contains_key(clean)
                && is_portable_rel_path(clean)
                && is_regular_non_symlink(&root.join(clean))
            {
                let bytes = read_regular_bounded(&root, clean, MAX_ASSET_BYTES * 4)?;
                assets.insert(
                    clean.to_owned(),
                    ServedAsset {
                        bytes,
                        mime: "application/wasm".to_owned(),
                    },
                );
            }
        }
        for asset in manifest.assets.values() {
            validate_asset_mime(&asset.mime)?;
            let asset_key = clean_rel_ref(&asset.path).to_owned();
            if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(asset_key) {
                let bytes = read_regular_bounded(&root, &asset.path, MAX_ASSET_BYTES)?;
                e.insert(ServedAsset {
                    bytes,
                    mime: asset.mime.clone(),
                });
            }
            for lic in &asset.licenses {
                let lic_key = clean_rel_ref(lic).to_owned();
                if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(lic_key) {
                    let bytes = read_regular_bounded(&root, lic, MAX_ASSET_BYTES)?;
                    e.insert(ServedAsset {
                        bytes,
                        mime: "text/plain; charset=utf-8".to_owned(),
                    });
                }
            }
        }
        if is_regular_non_symlink(&root.join("assets.json")) {
            let bytes = read_regular_bounded(&root, "assets.json", MAX_MANIFEST_BYTES)?;
            assets.insert(
                "assets.json".to_owned(),
                ServedAsset {
                    bytes,
                    mime: "application/json; charset=utf-8".to_owned(),
                },
            );
        }

        let has_fonts = manifest
            .assets
            .values()
            .any(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"));
        let csp = build_wasm_csp(has_fonts, &manifest.origins)?;

        Ok(Self {
            manifest,
            manifest_json,
            has_explicit_grants,
            wir_bytes,
            app_css,
            dom_shell_mjs,
            stream_swap_mjs,
            wasm_files,
            assets,
            csp,
        })
    }

    /// Constructs an in-memory [`SsrBundle`] directly from a compiled [`WasmBundle`].
    pub fn from_wasm_bundle(bundle: &WasmBundle) -> io::Result<Self> {
        let mut manifest = bundle.manifest.clone();
        normalize_manifest_base_path(&mut manifest)?;
        for asset in manifest.assets.values() {
            validate_asset_mime(&asset.mime)?;
        }

        let mut wasm_files = BTreeMap::new();
        let mut assets = BTreeMap::new();

        for (rel, bytes) in &bundle.binary_files {
            let clean = clean_rel_ref(rel);
            let slash = format!("/{clean}");
            if safe_root_wasm_filename(&slash).is_some() {
                wasm_files.insert(clean.to_owned(), bytes.clone());
            } else {
                let mime = manifest
                    .assets
                    .values()
                    .find(|a| clean_rel_ref(&a.path) == clean)
                    .map(|a| a.mime.clone())
                    .unwrap_or_else(|| "application/octet-stream".to_owned());
                validate_asset_mime(&mime)?;
                assets.insert(
                    clean.to_owned(),
                    ServedAsset {
                        bytes: bytes.clone(),
                        mime,
                    },
                );
            }
        }

        let swap_ref = manifest
            .runtime
            .stream_swap
            .as_deref()
            .map(clean_rel_ref)
            .filter(|s| !s.is_empty())
            .unwrap_or("stream-swap.mjs");

        for (rel, text) in &bundle.extra_text_files {
            let clean = clean_rel_ref(rel);
            if clean == swap_ref {
                continue;
            }
            let mime = manifest
                .assets
                .values()
                .find(|a| clean_rel_ref(&a.path) == clean)
                .map(|a| a.mime.clone())
                .unwrap_or_else(|| {
                    if clean.ends_with(".json") {
                        "application/json; charset=utf-8".to_owned()
                    } else if clean.ends_with(".svg") {
                        "image/svg+xml".to_owned()
                    } else {
                        "text/plain; charset=utf-8".to_owned()
                    }
                });
            validate_asset_mime(&mime)?;
            assets.insert(
                clean.to_owned(),
                ServedAsset {
                    bytes: text.as_bytes().to_vec(),
                    mime,
                },
            );
        }

        let stream_swap_mjs = bundle
            .extra_text_files
            .iter()
            .find(|(rel, _)| clean_rel_ref(rel) == swap_ref)
            .map(|(_, text)| text.clone());
        let wir_bytes = manifest
            .runtime
            .wir
            .as_ref()
            .map(|_| bundle.app_wir.clone());
        if let Some(ref wir) = wir_bytes {
            validate_wir_header(wir, manifest.value_profile)?;
        }
        let has_fonts = manifest
            .assets
            .values()
            .any(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"));
        let csp = build_wasm_csp(has_fonts, &manifest.origins)?;

        Ok(Self {
            manifest,
            manifest_json: bundle.manifest_json.clone(),
            has_explicit_grants: true,
            wir_bytes,
            app_css: bundle.app_css.clone(),
            dom_shell_mjs: bundle.dom_shell_mjs.clone(),
            stream_swap_mjs,
            wasm_files,
            assets,
            csp,
        })
    }

    /// Returns `true` when this bundle was compiled with `--enable-ssr` so the
    /// browser DOM shell includes in-place SSR hydration instead of appending
    /// duplicate CSR actor roots.
    pub fn supports_ssr_streaming(&self) -> bool {
        self.manifest.dom_shell_features.has_hydration
            && self.dom_shell_mjs.contains("actor_hydrate_prepare")
    }

    /// Rejects CSR-only bundles compiled without `--enable-ssr`.
    pub fn validate_ssr_compatible(&self) -> io::Result<()> {
        if !self.supports_ssr_streaming() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bundle was compiled without --enable-ssr (manifest.dom_shell_features.has_hydration is false); recompile with --enable-ssr before serving with wodget-ssr",
            ));
        }
        Ok(())
    }

    /// Rejects bundles that cannot be served and hydrated by the standalone
    /// HTTP server: requires `--enable-ssr` plus the browser WASM runtime
    /// binaries (`actor_wasm`, `broker_wasm`) and `stream-swap.mjs` when
    /// declared in `manifest.runtime`.
    pub fn validate_http_runnable(&self) -> io::Result<()> {
        self.validate_ssr_compatible()?;
        let mut missing: Vec<String> = Vec::new();
        let has_binary = |rel: &str| {
            let clean = clean_rel_ref(rel);
            !clean.is_empty()
                && (self.wasm_files.contains_key(clean) || self.assets.contains_key(clean))
        };
        let actor_wasm = clean_rel_ref(&self.manifest.runtime.actor_wasm);
        if actor_wasm.is_empty() || !has_binary(actor_wasm) {
            missing.push(if actor_wasm.is_empty() {
                "actor_wasm".to_owned()
            } else {
                actor_wasm.to_owned()
            });
        }
        let broker_wasm = clean_rel_ref(&self.manifest.runtime.broker_wasm);
        if broker_wasm.is_empty() || !has_binary(broker_wasm) {
            missing.push(if broker_wasm.is_empty() {
                "broker_wasm".to_owned()
            } else {
                broker_wasm.to_owned()
            });
        }
        if let Some(swap_rel) = self.manifest.runtime.stream_swap.as_deref() {
            let clean = clean_rel_ref(swap_rel);
            if !clean.is_empty() && self.stream_swap_mjs.is_none() {
                missing.push(clean.to_owned());
            }
        }
        if !missing.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "SSR bundle is missing required browser runtime asset(s): {}. Recompile with `wodget --target=wasm --enable-ssr --runtime-dir=<DIR> compile <SOURCE> <POLICY> <OUT>` (or place the prebuilt WASM runtimes in the bundle directory) before starting the SSR HTTP server.",
                    missing.join(", ")
                ),
            ));
        }
        Ok(())
    }

    /// Returns `true` when `rel_path` (already stripped of `base_path`) matches
    /// `/` or any compiler-emitted navigation route in `manifest.navigation_routes`.
    pub fn matches_document_route(&self, rel_path: &str) -> bool {
        if rel_path == "/" || rel_path == "/index.html" {
            return true;
        }
        self.manifest
            .navigation_routes
            .iter()
            .any(|plan| plan.matches_path(rel_path))
    }
}

/// Builds the binary-encodable [`SsrContext`] from a [`WasmManifest`].
///
/// Populates:
/// - `base_path` and `profile`
/// - `assets` (symbol -> relative path)
/// - `route_ops` from `host_ops` with `history_*` adapters
/// - `actor_external_ops` from `actor_host_ops` + `host_ops` with `external_open`
pub fn build_ssr_context(manifest: &WasmManifest) -> SsrContext {
    let assets = manifest
        .assets
        .iter()
        .map(|(sym, entry)| (sym.clone(), entry.path.clone()))
        .collect();

    let route_ops = manifest
        .host_ops
        .iter()
        .filter(|(_, cfg)| cfg.adapter.starts_with("history_"))
        .map(|(op_name, cfg)| {
            let cfg_json = cfg
                .configuration
                .as_ref()
                .and_then(|v| serde_json::to_string(v).ok())
                .unwrap_or_else(|| "{}".to_owned());
            SsrRouteOp {
                op_name: op_name.clone(),
                cfg_json,
            }
        })
        .collect();

    let mut actor_external_ops = Vec::with_capacity(manifest.actor_count);
    for actor_idx in 0..manifest.actor_count {
        let mut ext_ops = Vec::new();
        if let Some(allowed_ops) = manifest.actor_host_ops.get(actor_idx) {
            for op_name in allowed_ops {
                if let Some(host_op) = manifest.host_ops.get(op_name)
                    && host_op.adapter == "external_open"
                {
                    let allowed_hosts = host_op
                        .configuration
                        .as_ref()
                        .and_then(|cfg| cfg.get("hosts"))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| item.as_str().map(str::to_owned))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    ext_ops.push(SsrActorExternalOp {
                        op_name: op_name.clone(),
                        allowed_hosts,
                    });
                }
            }
        }
        actor_external_ops.push(ext_ops);
    }

    SsrContext {
        base_path: manifest.base_path.clone(),
        profile: manifest.profile.clone(),
        assets,
        route_ops,
        actor_external_ops,
    }
}

fn wire_grant_to_grant(g: &WireGrant) -> Grant {
    Grant {
        actor: g.actor,
        capability: g.capability,
        binding: g.binding,
        export: g.export,
        plan: g.plan,
        kind: g.kind,
    }
}

struct BrokerSession<'a, B: BrokerEngine> {
    broker: &'a mut B,
    actor_api_slots: BTreeMap<usize, usize>,
    disposed: bool,
}

impl<B: BrokerEngine> Drop for BrokerSession<'_, B> {
    fn drop(&mut self) {
        let _ = self.dispose();
    }
}

#[derive(Clone)]
struct OpenedBrokerCall {
    call: Invocation,
    handle: usize,
    declared_slot: usize,
    approved_slot: usize,
}

impl<'a, B: BrokerEngine> BrokerSession<'a, B> {
    fn initialize(broker: &'a mut B, bundle: &SsrBundle) -> io::Result<Self> {
        let manifest = &bundle.manifest;
        let explicit = bundle.has_explicit_grants;
        let declared: Vec<Grant> = if explicit {
            manifest
                .broker_declared
                .iter()
                .map(wire_grant_to_grant)
                .collect()
        } else {
            manifest
                .routes
                .iter()
                .map(|r| wire_grant_to_grant(&r.grant))
                .collect()
        };
        let approved: Vec<Grant> = if explicit {
            manifest
                .broker_approved
                .iter()
                .map(wire_grant_to_grant)
                .collect()
        } else {
            manifest
                .routes
                .iter()
                .map(|r| wire_grant_to_grant(&r.grant))
                .collect()
        };
        let plans: Vec<Plan> = manifest
            .routes
            .iter()
            .map(|r| Plan {
                origin: r.plan.origin,
                method: r.plan.method,
                credentials: r.plan.credentials,
                request_bytes: r.plan.request_bytes,
                fields: r
                    .plan
                    .fields
                    .iter()
                    .map(|f| FieldRule {
                        name: f.name,
                        channel: f.channel,
                        max_bytes: f.max_bytes,
                        fixed: f.fixed.as_ref().map(|s| s.as_bytes().to_vec()),
                    })
                    .collect(),
            })
            .collect();

        let policy = BrokerPolicy { declared, approved };
        let init_bytes = encode_init(1, 0, WORK_LIMIT, &policy, &plans);
        let init_rc = broker.init(&init_bytes);
        if init_rc != 0 {
            return Err(io::Error::other(format!(
                "broker_init failed with rc={init_rc}"
            )));
        }

        // Construct session immediately after `broker_init` succeeds so `Drop`
        // unconditionally disposes the broker if `check_plan` or `Enter` fails.
        let mut sess = Self {
            broker,
            actor_api_slots: BTreeMap::new(),
            disposed: false,
        };

        let plan_effects: Vec<BrokerEffect> = if explicit {
            manifest
                .actor_grants
                .iter()
                .map(|ag| BrokerEffect::Invoke {
                    grant: wire_grant_to_grant(&ag.grant),
                    declared_slot: ag.declared_slot,
                    approved_slot: ag.approved_slot,
                })
                .collect()
        } else {
            manifest
                .routes
                .iter()
                .map(|r| BrokerEffect::Invoke {
                    grant: wire_grant_to_grant(&r.grant),
                    declared_slot: r.slot,
                    approved_slot: r.slot,
                })
                .collect()
        };
        let check_bytes = encode_check_plan(plan_effects.len().saturating_add(16), &plan_effects);
        let check_rc = sess.broker.check_plan(&check_bytes);
        if check_rc != 0 {
            return Err(io::Error::other(format!(
                "broker_check_plan rejected plan with rc={check_rc}"
            )));
        }

        let actor_count = manifest.actor_count.max(1);
        for aid in 1..=actor_count {
            sess.ensure_actor_entered(aid)?;
        }
        Ok(sess)
    }

    fn step_frame(&mut self, frame: &BrokerFrame) -> io::Result<(i32, Observation)> {
        if self.disposed {
            return Ok((0, Observation::Denied));
        }
        let mut buf = Vec::with_capacity(64);
        encode_frame(&mut buf, frame);
        let (rc, out) = self.broker.step(&buf);
        if rc < 0 {
            return Err(io::Error::other(format!("broker_step failed rc={rc}")));
        }
        let obs = decode_observation(&out)
            .map_err(|e| io::Error::other(format!("broker observation decode failed rc={e}")))?;
        Ok((rc, obs))
    }

    fn ensure_actor_entered(&mut self, actor_id: usize) -> io::Result<usize> {
        if let Some(&slot) = self.actor_api_slots.get(&actor_id) {
            return Ok(slot);
        }
        let frame = BrokerFrame {
            caller: Owner::Actor {
                actor: actor_id,
                instance: 1,
                generation: 0,
            },
            command: BrokerCommand::Enter,
        };
        let (_, obs) = self.step_frame(&frame)?;
        match obs {
            Observation::Value { slot } => {
                self.actor_api_slots.insert(actor_id, slot);
                Ok(slot)
            }
            other => Err(io::Error::other(format!(
                "broker Enter failed for actor {actor_id}: {other:?}"
            ))),
        }
    }

    fn open_call(
        &mut self,
        actor_id: usize,
        grant: Grant,
        declared_slot: usize,
        approved_slot: usize,
    ) -> io::Result<Option<OpenedBrokerCall>> {
        let api = self.ensure_actor_entered(actor_id)?;
        let frame = BrokerFrame {
            caller: Owner::Actor {
                actor: actor_id,
                instance: 1,
                generation: 0,
            },
            command: BrokerCommand::Call {
                api,
                grant,
                declared_slot,
                approved_slot,
                arguments: vec![Atom::Data],
            },
        };
        let (_, obs) = self.step_frame(&frame)?;
        match obs {
            Observation::Opened { call, slot } => Ok(Some(OpenedBrokerCall {
                call,
                handle: slot,
                declared_slot,
                approved_slot,
            })),
            _ => Ok(None),
        }
    }

    fn issue(&mut self, opened: &OpenedBrokerCall, request: BrokerRequest) -> io::Result<bool> {
        let frame = BrokerFrame {
            caller: Owner::Adapter {
                grant: opened.call.grant,
                instance: opened.call.instance,
                generation: opened.call.generation,
                invocation: opened.call.invocation,
            },
            command: BrokerCommand::Issue {
                handle: opened.handle,
                invocation: opened.call.invocation,
                declared_slot: opened.declared_slot,
                approved_slot: opened.approved_slot,
                request,
            },
        };
        let (rc, obs) = self.step_frame(&frame)?;
        Ok(rc == i32::from(OBS_DISPATCH) && matches!(obs, Observation::Dispatch { .. }))
    }

    fn complete_return(&mut self, opened: &OpenedBrokerCall) -> io::Result<bool> {
        let frame = BrokerFrame {
            caller: Owner::Adapter {
                grant: opened.call.grant,
                instance: opened.call.instance,
                generation: opened.call.generation,
                invocation: opened.call.invocation,
            },
            command: BrokerCommand::Return {
                invocation: opened.call.invocation,
                value: vec![Atom::Data],
            },
        };
        let (_, obs) = self.step_frame(&frame)?;
        Ok(matches!(obs, Observation::Returned { .. }))
    }

    fn cancel(&mut self, opened: &OpenedBrokerCall) -> io::Result<bool> {
        if self.disposed {
            return Ok(false);
        }
        let frame = BrokerFrame {
            caller: Owner::Host,
            command: BrokerCommand::Cancel {
                invocation: opened.call.invocation,
            },
        };
        let (_, obs) = self.step_frame(&frame)?;
        Ok(matches!(obs, Observation::Cancelled { .. }))
    }

    fn dispose(&mut self) -> io::Result<()> {
        if self.disposed {
            return Ok(());
        }
        let frame = BrokerFrame {
            caller: Owner::Host,
            command: BrokerCommand::Dispose,
        };
        let _ = self.step_frame(&frame)?;
        self.disposed = true;
        Ok(())
    }
}

fn method_name_from_code(code: u8) -> Option<&'static str> {
    match code {
        METHOD_GET => Some("GET"),
        METHOD_POST => Some("POST"),
        METHOD_PUT => Some("PUT"),
        METHOD_PATCH => Some("PATCH"),
        METHOD_DELETE => Some("DELETE"),
        _ => None,
    }
}

fn is_safe_wire_path_segment(s: &str) -> bool {
    if s.is_empty() || s == "." || s == ".." {
        return false;
    }
    !s.bytes()
        .any(|b| b < 32 || b == 127 || b == b'/' || b == b'\\' || b == b'%')
}

fn push_percent_encoded(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0x0F) as usize] as char);
}

fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(b as char);
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

fn encode_form_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b == b' ' {
            out.push('+');
        } else if b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_') {
            out.push(b as char);
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

fn decode_uri_component_strict(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(());
            }
            let Some(hi) = hex_val(bytes[i + 1]) else {
                return Err(());
            };
            let Some(lo) = hex_val(bytes[i + 2]) else {
                return Err(());
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn decode_form_component_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_form_component_strict(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(());
            }
            let Some(hi) = hex_val(bytes[i + 1]) else {
                return Err(());
            };
            let Some(lo) = hex_val(bytes[i + 2]) else {
                return Err(());
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses a URL path + query string using the exact route-spec matching rules of
/// `src/backends/wasm/dom_shell/history.rs::parseRouteUrl`.
pub fn parse_route_url(
    base_path: &str,
    cfg: &JsonValue,
    pathname: &str,
    search: &str,
) -> JsonValue {
    let base = if base_path.is_empty() { "/" } else { base_path };
    let trim_base = base.strip_suffix('/').unwrap_or(base);
    let mut rel = if !trim_base.is_empty() && pathname.starts_with(trim_base) {
        pathname[trim_base.len()..].to_owned()
    } else {
        pathname.to_owned()
    };
    if rel.is_empty() || rel == "/index.html" {
        rel = "/".to_owned();
    }
    if !rel.starts_with('/') {
        rel.insert(0, '/');
    }
    if rel.len() > 1 && rel.ends_with('/') {
        rel.pop();
    }
    let parts: Vec<String> = if rel == "/" {
        Vec::new()
    } else {
        rel[1..]
            .split('/')
            .map(|p| decode_uri_component_strict(p).unwrap_or_else(|()| p.to_owned()))
            .collect()
    };

    let raw_query = search.strip_prefix('?').unwrap_or(search);
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    if !raw_query.is_empty() {
        for pair in raw_query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = decode_form_component_lossy(k);
            let v = decode_form_component_lossy(v);
            params.entry(k).or_insert(v);
        }
    }

    struct SpecEntry<'a> {
        tag: String,
        has_declared_payload: Option<bool>,
        query: Option<&'a JsonMap<String, JsonValue>>,
        segs: Vec<String>,
        literals: usize,
    }

    let mut specs: Vec<SpecEntry<'_>> = Vec::new();
    if let Some(routes_val) = cfg.get("routes") {
        if let Some(arr) = routes_val.as_array() {
            for spec in arr {
                let Some(tag) = spec.get("tag").and_then(JsonValue::as_str) else {
                    continue;
                };
                let segs: Vec<String> = spec
                    .get("segments")
                    .and_then(JsonValue::as_array)
                    .map(|list| {
                        list.iter()
                            .map(|seg| {
                                if let Some(field) = seg
                                    .get("field")
                                    .filter(|v| !v.is_null())
                                    .and_then(JsonValue::as_str)
                                {
                                    format!(":{field}")
                                } else {
                                    seg.get("literal")
                                        .and_then(JsonValue::as_str)
                                        .unwrap_or("")
                                        .to_owned()
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let literals = segs.iter().filter(|s| !s.starts_with(':')).count();
                specs.push(SpecEntry {
                    tag: tag.to_owned(),
                    has_declared_payload: Some(
                        spec.get("payload")
                            .and_then(JsonValue::as_bool)
                            .unwrap_or(false),
                    ),
                    query: spec.get("query").and_then(JsonValue::as_object),
                    segs,
                    literals,
                });
            }
        } else if let Some(obj) = routes_val.as_object() {
            for (tag, spec) in obj {
                let path_str = spec.get("path").and_then(JsonValue::as_str).unwrap_or("");
                let segs: Vec<String> = if path_str.is_empty() || path_str == "/" {
                    Vec::new()
                } else {
                    path_str
                        .strip_prefix('/')
                        .unwrap_or(path_str)
                        .split('/')
                        .map(str::to_owned)
                        .collect()
                };
                let literals = segs.iter().filter(|s| !s.starts_with(':')).count();
                specs.push(SpecEntry {
                    tag: tag.clone(),
                    has_declared_payload: None,
                    query: spec.get("query").and_then(JsonValue::as_object),
                    segs,
                    literals,
                });
            }
            specs.sort_by_key(|a| std::cmp::Reverse(a.literals));
        }
    }

    for spec in specs {
        if spec.segs.len() != parts.len() {
            continue;
        }
        let mut payload = JsonMap::new();
        let mut ok = true;
        for (seg, part) in spec.segs.iter().zip(&parts) {
            if let Some(field) = seg.strip_prefix(':') {
                payload.insert(field.to_owned(), JsonValue::String(part.clone()));
            } else if seg != part {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        if let Some(q_spec) = spec.query {
            for (qk, q_def) in q_spec {
                let (field, kind) = if let Some(obj) = q_def.as_object() {
                    (
                        obj.get("field").and_then(JsonValue::as_str).unwrap_or(""),
                        obj.get("kind")
                            .and_then(JsonValue::as_str)
                            .unwrap_or("text"),
                    )
                } else {
                    (q_def.as_str().unwrap_or(""), "text")
                };
                if field.is_empty() {
                    continue;
                }
                let Some(raw) = params.get(qk) else {
                    payload.insert(field.to_owned(), JsonValue::Null);
                    continue;
                };
                match kind {
                    "number" => {
                        let Ok(parsed) = serde_json::from_str::<JsonValue>(raw) else {
                            ok = false;
                            break;
                        };
                        let Some(num) = parsed.as_f64() else {
                            ok = false;
                            break;
                        };
                        if !num.is_finite() {
                            ok = false;
                            break;
                        }
                        payload.insert(field.to_owned(), parsed);
                    }
                    "bool" => {
                        if raw == "true" {
                            payload.insert(field.to_owned(), JsonValue::Bool(true));
                        } else if raw == "false" {
                            payload.insert(field.to_owned(), JsonValue::Bool(false));
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    _ => {
                        payload.insert(field.to_owned(), JsonValue::String(raw.clone()));
                    }
                }
            }
        }
        if !ok {
            continue;
        }
        let use_payload = spec.has_declared_payload.unwrap_or(!payload.is_empty());
        let val = if use_payload {
            JsonValue::Object(payload)
        } else {
            JsonValue::Null
        };
        return serde_json::json!({
            "route": { "tag": spec.tag, "value": val }
        });
    }

    if let Some(fallback) = cfg
        .get("fallback")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
    {
        return serde_json::json!({
            "route": { "tag": fallback, "value": JsonValue::Null }
        });
    }
    serde_json::json!({ "route": JsonValue::Null })
}

fn json_scalar_to_string(val: &JsonValue) -> Option<String> {
    match val {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Number(n) => Some(n.to_string()),
        JsonValue::Bool(b) => Some(if *b { "true" } else { "false" }.to_owned()),
        JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => None,
    }
}

struct CanonicalBuiltQuery {
    wire_req: BrokerRequest,
    query_req: SsrQueryRequest,
}

fn build_canonical_query_request(
    effect_id: u32,
    body_json: &str,
    route: &RouteRule,
    origins: &BTreeMap<String, usize>,
    host: Option<&SsrHostContext>,
) -> Result<CanonicalBuiltQuery, (&'static str, String)> {
    if route.local_only {
        return Err((
            "denied",
            "local-only capability has no transport authority".to_owned(),
        ));
    }
    let method_code = route.plan.method;
    let Some(method_name) = method_name_from_code(method_code) else {
        return Err(("denied", format!("invalid route method code {method_code}")));
    };

    // Derive `origin_id` strictly from `route.origin` + `manifest.origins` (never trust `route.plan.origin`!).
    let origin_id = match route.origin.as_deref() {
        Some(orig) => {
            if !is_valid_csp_origin(orig) {
                return Err(("denied", format!("invalid third-party origin {orig:?}")));
            }
            match origins.get(orig).copied() {
                Some(id) if id >= 2 => id,
                _ => {
                    return Err(("denied", format!("unapproved third-party origin {orig:?}")));
                }
            }
        }
        None => ORIGIN_SAME,
    };

    let mut fields: Vec<Field> = Vec::new();
    let mut field_idx: usize = 0;
    let mut route_headers: BTreeMap<String, String> = BTreeMap::new();
    let (canonical_path, canonical_query, has_body, body_bytes) =
        if let Some(wire_plan) = &route.wire_plan {
            let arg: JsonValue = if body_json.trim().is_empty() {
                JsonValue::Object(JsonMap::new())
            } else {
                serde_json::from_str(body_json)
                    .map_err(|_| ("protocol", "malformed wire argument JSON".to_owned()))?
            };
            let arg_obj = arg.as_object();
            let template = if wire_plan.path_template.is_empty() {
                route.path.as_str()
            } else {
                wire_plan.path_template.as_str()
            };
            let mut url_segs = Vec::new();
            for seg in template.split('/').filter(|s| !s.is_empty()) {
                if let Some(param_name) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                    let mapping = wire_plan
                        .parameters
                        .iter()
                        .find(|p| p.location == "path" && p.name == param_name)
                        .ok_or_else(|| {
                            (
                                "protocol",
                                format!("missing wire path parameter {param_name}"),
                            )
                        })?;
                    let raw_val = arg_obj.and_then(|o| o.get(&mapping.field)).ok_or_else(|| {
                        (
                            "protocol",
                            format!("missing wire path parameter {param_name}"),
                        )
                    })?;
                    let str_val = json_scalar_to_string(raw_val).ok_or_else(|| {
                        (
                            "protocol",
                            format!("invalid wire path parameter {param_name}"),
                        )
                    })?;
                    if !is_safe_wire_path_segment(&str_val) {
                        return Err((
                            "denied",
                            format!("unsafe wire path segment for {param_name}"),
                        ));
                    }
                    fields.push(Field {
                        name: field_idx,
                        channel: CHANNEL_PATH,
                        value: str_val.as_bytes().to_vec(),
                    });
                    field_idx += 1;
                    url_segs.push(encode_uri_component(&str_val));
                } else {
                    fields.push(Field {
                        name: field_idx,
                        channel: CHANNEL_PATH,
                        value: seg.as_bytes().to_vec(),
                    });
                    field_idx += 1;
                    url_segs.push(encode_uri_component(seg));
                }
            }

            let mut qs = String::new();
            for p in wire_plan
                .parameters
                .iter()
                .filter(|p| p.location == "query")
            {
                let required = route
                    .query_params
                    .iter()
                    .find(|q| q.name == p.name)
                    .is_some_and(|q| q.required);
                let raw_val = arg_obj.and_then(|o| o.get(&p.field));
                if let Some(v) = raw_val
                    && (v.is_object() || v.is_array())
                {
                    return Err((
                        "protocol",
                        format!("invalid wire query parameter {}", p.name),
                    ));
                }
                if required {
                    let v = raw_val.filter(|v| !v.is_null()).ok_or_else(|| {
                        (
                            "protocol",
                            format!("missing required wire query parameter {}", p.name),
                        )
                    })?;
                    let str_val = json_scalar_to_string(v).ok_or_else(|| {
                        (
                            "protocol",
                            format!("invalid wire query parameter {}", p.name),
                        )
                    })?;
                    push_query_fields(&mut fields, &mut field_idx, &p.name, str_val.as_bytes());
                    if !qs.is_empty() {
                        qs.push('&');
                    }
                    qs.push_str(&encode_form_component(&p.name));
                    qs.push('=');
                    qs.push_str(&encode_form_component(&str_val));
                } else {
                    let opt_str = raw_val
                        .filter(|v| !v.is_null())
                        .and_then(json_scalar_to_string);
                    push_optional_query_fields(
                        &mut fields,
                        &mut field_idx,
                        &p.name,
                        opt_str.as_deref().map(str::as_bytes),
                    );
                    if let Some(str_val) = opt_str {
                        if !qs.is_empty() {
                            qs.push('&');
                        }
                        qs.push_str(&encode_form_component(&p.name));
                        qs.push('=');
                        qs.push_str(&encode_form_component(&str_val));
                    }
                }
            }

            let mut has_body = false;
            let mut body_bytes = Vec::new();
            if method_code != METHOD_GET
                && let Some(body_plan) = &wire_plan.body
            {
                let body_val = if let Some(field) = &body_plan.field {
                    arg_obj
                        .and_then(|o| o.get(field))
                        .ok_or_else(|| ("protocol", format!("missing wire body field {field}")))?
                } else {
                    &arg
                };
                if body_plan.nonempty && !body_val.as_object().is_some_and(|o| !o.is_empty()) {
                    return Err(("budget", "empty wire body rejected".to_owned()));
                }
                has_body = true;
                body_bytes = body_val.to_string().into_bytes();
                push_header_fields(
                    &mut fields,
                    &mut field_idx,
                    "content-type",
                    b"application/json",
                );
                route_headers.insert("content-type".to_owned(), "application/json".to_owned());
            }

            let canonical_path = format!("/{}", url_segs.join("/"));
            (canonical_path, qs, has_body, body_bytes)
        } else {
            let raw_path = route.path.as_str();
            if raw_path.is_empty()
                || raw_path.starts_with("//")
                || raw_path.contains('#')
                || raw_path.bytes().any(|b| b < 32 || b == 127 || b == b'\\')
            {
                return Err(("denied", "unsafe route path rejected".to_owned()));
            }
            let (path_only, query_part) = raw_path.split_once('?').unwrap_or((raw_path, ""));
            let trimmed = path_only.strip_prefix('/').unwrap_or(path_only);
            let segs: Vec<&str> = if trimmed.is_empty() {
                Vec::new()
            } else {
                trimmed.split('/').collect()
            };
            for &s in &segs {
                if s.is_empty() || s == "." || s == ".." || s.contains('\\') {
                    return Err((
                        "denied",
                        "empty, dot, or backslash path segment rejected".to_owned(),
                    ));
                }
                fields.push(Field {
                    name: field_idx,
                    channel: CHANNEL_PATH,
                    value: s.as_bytes().to_vec(),
                });
                field_idx += 1;
            }
            if !query_part.is_empty() {
                if query_part.contains('#') {
                    return Err((
                        "denied",
                        "fragment rejected in route query string".to_owned(),
                    ));
                }
                for pair in query_part.split('&').filter(|p| !p.is_empty()) {
                    let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                    let Ok(dk) = decode_form_component_strict(k) else {
                        return Err((
                            "denied",
                            "invalid percent-encoding in route query key".to_owned(),
                        ));
                    };
                    let Ok(dv) = decode_form_component_strict(v) else {
                        return Err((
                            "denied",
                            "invalid percent-encoding in route query value".to_owned(),
                        ));
                    };
                    push_query_fields(&mut fields, &mut field_idx, &dk, dv.as_bytes());
                }
            }
            let has_body = method_code != METHOD_GET;
            let body_bytes = if has_body {
                if body_json.is_empty() {
                    b"{}".to_vec()
                } else {
                    body_json.as_bytes().to_vec()
                }
            } else {
                Vec::new()
            };
            if has_body {
                push_header_fields(
                    &mut fields,
                    &mut field_idx,
                    "content-type",
                    b"application/json",
                );
                route_headers.insert("content-type".to_owned(), "application/json".to_owned());
            }
            let canonical_path = if segs.is_empty() {
                "/".to_owned()
            } else {
                format!("/{}", segs.join("/"))
            };
            (canonical_path, query_part.to_owned(), has_body, body_bytes)
        };

    let rel_url = if canonical_query.is_empty() {
        canonical_path.clone()
    } else {
        format!("{canonical_path}?{canonical_query}")
    };
    let full_url = match &route.origin {
        Some(orig) => format!("{orig}{rel_url}"),
        None => rel_url.clone(),
    };

    // Enforce request byte budget matching `dom_shell/caps.rs::checkRequestByteBudget`.
    let body_len = body_bytes.len();
    if route.transport.as_deref() == Some("wire") {
        if rel_url.len() > WIRE_MAX_ROUTE_URL_BYTES
            || (route.request_bytes > 0 && rel_url.len() + body_len > route.request_bytes)
        {
            return Err(("budget", "REQUEST_BUDGET_EXCEEDED".to_owned()));
        }
    } else {
        if route.transport.as_deref() == Some("neutral")
            && full_url.len() > NEUTRAL_MAX_TRANSPORT_URL_BYTES
        {
            return Err(("budget", "REQUEST_BUDGET_EXCEEDED".to_owned()));
        }
        let is_unbounded_neutral = route.transport.as_deref() == Some("neutral")
            && !route.local_only
            && route.stream_limits.is_none()
            && route.request_bytes == 0;
        if !is_unbounded_neutral && route.request_bytes > 0 {
            let hdr_bytes: usize = route_headers.iter().map(|(k, v)| k.len() + v.len()).sum();
            let field_bytes: usize = fields.iter().map(|f| f.value.len()).sum();
            if full_url.len() + hdr_bytes + body_len > route.request_bytes
                || field_bytes + body_len > route.request_bytes
            {
                return Err(("budget", "REQUEST_BUDGET_EXCEEDED".to_owned()));
            }
        }
    }

    let wire_req = BrokerRequest {
        origin: origin_id,
        method: method_code,
        credentials: route.plan.credentials,
        fields,
        has_body,
        body: body_bytes.clone(),
    };

    // Copy host `forward_headers` ONLY for same-origin routes, NEVER to third-party origins!
    let mut headers = BTreeMap::new();
    if route.origin.is_none()
        && let Some(ctx) = host
    {
        for (k, v) in &ctx.forward_headers {
            if is_valid_http_header_name(k) && is_valid_http_header_value(v) {
                headers.insert(k.to_ascii_lowercase(), v.clone());
            }
        }
    }
    for (k, v) in route_headers {
        headers.insert(k, v);
    }

    let query_req = SsrQueryRequest {
        effect_id,
        url: full_url,
        path: canonical_path,
        query: canonical_query,
        method: method_name.to_owned(),
        headers,
        body: if has_body { Some(body_bytes) } else { None },
        route: route.clone(),
        origin: route.origin.clone(),
        deadline_ms: 0,
    };

    Ok(CanonicalBuiltQuery {
        wire_req,
        query_req,
    })
}

fn find_actor_grant(
    bundle: &SsrBundle,
    actor_id: usize,
    op_name: &str,
) -> Option<(Grant, usize, usize, usize)> {
    let manifest = &bundle.manifest;
    if bundle.has_explicit_grants {
        let entry: &ActorGrantEntry = manifest
            .actor_grants
            .iter()
            .find(|ag| ag.actor == actor_id && ag.operation == op_name)?;
        Some((
            wire_grant_to_grant(&entry.grant),
            entry.declared_slot,
            entry.approved_slot,
            entry.route_slot,
        ))
    } else {
        let &slot = manifest.op_to_slot.get(op_name)?;
        let route = manifest.routes.get(slot)?;
        Some((
            wire_grant_to_grant(&route.grant),
            route.slot,
            route.slot,
            route.slot,
        ))
    }
}

fn is_actor_host_op_authorized(bundle: &SsrBundle, actor_idx: u32, operation: &str) -> bool {
    if bundle.manifest.actor_host_ops.is_empty() && !bundle.has_explicit_grants {
        return true;
    }
    bundle
        .manifest
        .actor_host_ops
        .get(actor_idx as usize)
        .is_some_and(|ops| ops.iter().any(|op| op == operation))
}

fn find_approved_trust<'a>(
    manifest: &'a WasmManifest,
    route: &RouteRule,
    operation: &str,
) -> Option<&'a str> {
    let binding_name = manifest
        .op_to_binding
        .get(operation)
        .map(String::as_str)
        .or_else(|| (!route.binding.is_empty()).then_some(route.binding.as_str()));
    manifest
        .capabilities
        .approved
        .iter()
        .find(|c| {
            binding_name.is_some_and(|b| c.binding == b)
                || (!route.binding.is_empty() && c.binding == route.binding)
                || c.operations.iter().any(|op| op == operation)
        })
        .map(|c| c.trust.as_str())
}

fn is_ssr_deferred_host_adapter(adapter: &str) -> bool {
    !matches!(adapter, "history_watch" | "session_info")
}

fn format_shell_chunk(bundle: &SsrBundle, req: &SsrRequest, chunks: &[SsrChunk]) -> String {
    let manifest = &bundle.manifest;
    let base = if manifest.base_path.is_empty() {
        "/"
    } else {
        manifest.base_path.as_str()
    };

    let mut out = String::with_capacity(4096);
    out.push_str(
        "<!doctype html><html lang=\"en\" data-wodget-autostart=\"true\" data-wodget-manifest=\"",
    );
    out.push_str(&escape_attr(&format!("{base}manifest.json")));
    out.push_str("\" data-app-base=\"");
    out.push_str(&escape_attr(base));
    out.push('"');
    if let Some(host) = req.host.as_ref() {
        for (name, value) in &host.html_data_attrs {
            let lower = name.to_ascii_lowercase();
            if is_valid_html_data_attr_name(&lower) && is_valid_html_data_attr_value(value) {
                out.push(' ');
                out.push_str(&lower);
                out.push_str("=\"");
                out.push_str(&escape_attr(value));
                out.push('"');
            }
        }
    }
    out.push_str("><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"referrer\" content=\"no-referrer\"><meta http-equiv=\"Content-Security-Policy\" content=\"");
    out.push_str(&escape_attr(&bundle.csp));
    out.push_str("\"><title>");
    out.push_str(&escape_text(&manifest.title));
    out.push_str("</title>");

    // Font preloads (deduplicated & sorted matching bundle.rs)
    let font_preloads: BTreeSet<(&str, &str)> = manifest
        .assets
        .values()
        .filter(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"))
        .map(|a| (a.path.as_str(), a.mime.as_str()))
        .collect();
    for (path, mime) in font_preloads {
        out.push_str("<link rel=\"preload\" as=\"font\" href=\"");
        out.push_str(&escape_attr(&format!("{base}{}", clean_rel_ref(path))));
        out.push_str("\" type=\"");
        out.push_str(&escape_attr(mime));
        out.push_str("\" crossorigin>");
    }

    // Stylesheet & modulepreloads
    let css_rel = clean_rel_ref(if manifest.runtime.css.is_empty() {
        "app.css"
    } else {
        manifest.runtime.css.as_str()
    });
    let dom_shell_rel = clean_rel_ref(if manifest.runtime.dom_shell.is_empty() {
        "dom-shell.mjs"
    } else {
        manifest.runtime.dom_shell.as_str()
    });
    out.push_str("<link rel=\"stylesheet\" href=\"");
    out.push_str(&escape_attr(&format!("{base}{css_rel}")));
    out.push_str("\"><link rel=\"modulepreload\" href=\"");
    out.push_str(&escape_attr(&format!("{base}{dom_shell_rel}")));
    out.push_str("\">");

    let stream_swap_rel = manifest
        .runtime
        .stream_swap
        .as_deref()
        .map(clean_rel_ref)
        .filter(|s| !s.is_empty())
        .or_else(|| bundle.stream_swap_mjs.as_ref().map(|_| "stream-swap.mjs"));
    if let Some(swap_rel) = stream_swap_rel {
        out.push_str("<link rel=\"preload\" as=\"script\" href=\"");
        out.push_str(&escape_attr(&format!("{base}{swap_rel}")));
        out.push_str("\">");
    }

    // Fetch preloads for actor_wasm, broker_wasm, and optional wir (Option B P1!)
    let actor_rel = clean_rel_ref(&manifest.runtime.actor_wasm);
    if !actor_rel.is_empty() {
        out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
        out.push_str(&escape_attr(&format!("{base}{actor_rel}")));
        out.push_str("\">");
    }
    let broker_rel = clean_rel_ref(&manifest.runtime.broker_wasm);
    if !broker_rel.is_empty() {
        out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
        out.push_str(&escape_attr(&format!("{base}{broker_rel}")));
        out.push_str("\">");
    }
    if let Some(wir_rel) = manifest
        .runtime
        .wir
        .as_deref()
        .map(clean_rel_ref)
        .filter(|s| !s.is_empty())
    {
        out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
        out.push_str(&escape_attr(&format!("{base}{wir_rel}")));
        out.push_str("\">");
    }

    // Inline JSON manifest data block (non-executable application/json, scoped to URL, escaped for </script>)
    out.push_str("<script type=\"application/json\" data-wodget-manifest=\"");
    out.push_str(&escape_attr(&format!("{base}manifest.json")));
    out.push_str("\">");
    out.push_str(&escape_json_for_html_script(&bundle.manifest_json));
    out.push_str("</script>");

    // Load stream-swap.mjs synchronously in <head> (CSP script-src 'self', zero
    // inline scripts) so the pre-hydration edit journal and MutationObserver are
    // guaranteed installed before <body> controls are parsed or interactive.
    if let Some(swap_rel) = stream_swap_rel {
        out.push_str("<script src=\"");
        out.push_str(&escape_attr(&format!("{base}{swap_rel}")));
        out.push_str("\"></script>");
    }

    out.push_str("</head><body><main id=\"app\" class=\"");
    out.push_str(&escape_attr(&manifest.layout));
    out.push_str("\" data-wodget-ssr=\"true\" data-wodget-dom-prefix=\"");
    out.push_str(&escape_attr(&req.dom_prefix));
    out.push_str("\">");

    for chunk in chunks {
        out.push_str("<div data-actor-root=\"");
        out.push_str(&escape_attr(&chunk.actor_name));
        out.push_str("\" data-compartment=\"");
        out.push_str(&escape_attr(&chunk.actor_name));
        out.push('"');
        if manifest.profile == "web-uix-1" {
            out.push_str(" data-ifc-actor=\"");
            out.push_str(&escape_attr(&chunk.actor_name));
            out.push('"');
        }
        out.push_str(" data-wodget-slot=\"");
        out.push_str(&escape_attr(&chunk.slot_id));
        out.push_str("\">");
        out.push_str(&chunk.html);
        out.push_str("</div>");
    }
    out.push_str("</main>");
    out
}

fn flush_update_chunk<W: Write>(
    writer: &mut W,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    replay_entries: &[ReplayEntry],
    report: &mut SsrStreamReport,
) -> io::Result<()> {
    if chunks.is_empty() && replay_entries.is_empty() {
        return Ok(());
    }
    let escaped_prefix = escape_attr(dom_prefix);
    let mut out = String::with_capacity(512);
    for chunk in chunks {
        let escaped_slot = escape_attr(&chunk.slot_id);
        out.push_str("<template data-wodget-swap=\"");
        out.push_str(&escaped_slot);
        out.push_str("\" data-wodget-prefix=\"");
        out.push_str(&escaped_prefix);
        out.push_str("\">");
        out.push_str(&chunk.html);
        out.push_str("</template><meta data-wodget-swap-end=\"");
        out.push_str(&escaped_slot);
        out.push_str("\" data-wodget-prefix=\"");
        out.push_str(&escaped_prefix);
        out.push_str("\">");
    }
    if !replay_entries.is_empty() {
        let raw_json = serde_json::to_string(replay_entries)
            .map_err(|e| io::Error::other(format!("replay JSON serialization failed: {e}")))?;
        out.push_str("<script type=\"application/json\" data-wodget-replay=\"");
        out.push_str(&escaped_prefix);
        out.push_str("\">");
        out.push_str(&escape_json_for_html_script(&raw_json));
        out.push_str("</script>");
        report.replay_entries_emitted += replay_entries.len();
    }
    writer.write_all(out.as_bytes())?;
    writer.flush()?;
    report.update_chunks += 1;
    report.chunks_flushed += 1;
    Ok(())
}

fn format_final_chunk(bundle: &SsrBundle) -> String {
    let base = if bundle.manifest.base_path.is_empty() {
        "/"
    } else {
        bundle.manifest.base_path.as_str()
    };
    let dom_shell_rel = clean_rel_ref(if bundle.manifest.runtime.dom_shell.is_empty() {
        "dom-shell.mjs"
    } else {
        bundle.manifest.runtime.dom_shell.as_str()
    });
    format!(
        "<meta name=\"wodget-stream-complete\" content=\"true\"><script type=\"module\" src=\"{}\"></script></body></html>",
        escape_attr(&format!("{base}{dom_shell_rel}"))
    )
}

fn route_response_limit(route: &RouteRule) -> Option<usize> {
    if route.transport.as_deref() == Some("neutral")
        && !route.local_only
        && route.stream_limits.is_none()
        && route.response_bytes == 0
    {
        return None;
    }
    let wire_limit = route
        .wire_plan
        .as_ref()
        .map(|w| w.response_bytes)
        .filter(|&n| n > 0);
    if route.response_bytes > 0 {
        return Some(match wire_limit {
            Some(w) => route.response_bytes.min(w),
            None => route.response_bytes,
        });
    }
    if let Some(w) = wire_limit {
        return Some(w);
    }
    Some(route.response_bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EffectDisposition {
    Queued,
    InFlight,
    Completed,
    Deferred,
    TimedOut,
    Cancelled,
    Denied,
}

impl EffectDisposition {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Deferred | Self::TimedOut | Self::Cancelled | Self::Denied
        )
    }
}

struct InFlightQuery {
    actor_idx: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    opened: OpenedBrokerCall,
}

struct QueuedQuery {
    effect_id: u32,
    actor_idx: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    opened: OpenedBrokerCall,
    query_req: SsrQueryRequest,
}

struct SsrSessionGuard<'a, A: ActorEngine, B: BrokerEngine> {
    actor: &'a mut A,
    broker_sess: BrokerSession<'a, B>,
    deadline: Instant,
    in_flight: BTreeMap<u32, InFlightQuery>,
    queued_queries: VecDeque<QueuedQuery>,
    dispositions: BTreeMap<u32, EffectDisposition>,
    disposed: bool,
}

impl<A: ActorEngine, B: BrokerEngine> SsrSessionGuard<'_, A, B> {
    fn remaining_budget(&self) -> Option<Duration> {
        self.deadline.checked_duration_since(Instant::now())
    }

    fn has_seen_effect(&self, effect_id: u32) -> bool {
        self.dispositions.contains_key(&effect_id)
            || self.in_flight.contains_key(&effect_id)
            || self.queued_queries.iter().any(|q| q.effect_id == effect_id)
    }

    fn pending_count(&self) -> usize {
        self.in_flight.len() + self.queued_queries.len()
    }

    /// Enforces monotonic single-terminal-state lifecycle transitions for every
    /// `effect_id`. Returns `false` if the transition is illegal (e.g., trying
    /// to transition out of an already terminal state).
    fn transition(&mut self, effect_id: u32, next: EffectDisposition) -> bool {
        let allowed = match self.dispositions.get(&effect_id).copied() {
            None => !matches!(
                next,
                EffectDisposition::InFlight | EffectDisposition::Completed
            ),
            Some(prev) if prev.is_terminal() => false,
            Some(EffectDisposition::Queued) => !matches!(
                next,
                EffectDisposition::Queued | EffectDisposition::Completed
            ),
            Some(EffectDisposition::InFlight) => next.is_terminal(),
            Some(_) => false,
        };
        if !allowed {
            return false;
        }
        self.dispositions.insert(effect_id, next);
        true
    }

    fn queue_query(&mut self, q: QueuedQuery) -> bool {
        if !self.transition(q.effect_id, EffectDisposition::Queued) {
            return false;
        }
        self.queued_queries.push_back(q);
        true
    }

    fn cancel_effect(&mut self, effect_id: u32) {
        if let Some(removed) = self.in_flight.remove(&effect_id) {
            let _ = self.broker_sess.cancel(&removed.opened);
            let _ = self.transition(effect_id, EffectDisposition::Cancelled);
        }
        if let Some(pos) = self
            .queued_queries
            .iter()
            .position(|q| q.effect_id == effect_id)
            && let Some(removed) = self.queued_queries.remove(pos)
        {
            let _ = self.broker_sess.cancel(&removed.opened);
            let _ = self.transition(effect_id, EffectDisposition::Cancelled);
        }
    }

    fn cancel_all_pending(&mut self, final_disp: EffectDisposition) -> usize {
        let mut count = 0;
        for (eid, entry) in self.in_flight.drain_first_all() {
            let _ = self.broker_sess.cancel(&entry.opened);
            let _ = self.transition(eid, final_disp);
            count += 1;
        }
        while let Some(q) = self.queued_queries.pop_front() {
            let _ = self.broker_sess.cancel(&q.opened);
            let _ = self.transition(q.effect_id, final_disp);
            count += 1;
        }
        count
    }

    fn dispose_all(&mut self) {
        if self.disposed {
            return;
        }
        self.disposed = true;
        let _ = self.cancel_all_pending(EffectDisposition::Cancelled);
        let _ = self.broker_sess.dispose();
        let _ = self.actor.dispose();
    }
}

impl<A: ActorEngine, B: BrokerEngine> Drop for SsrSessionGuard<'_, A, B> {
    fn drop(&mut self) {
        self.dispose_all();
    }
}

/// Streams a complete progressive HTML5 document for `req` into `writer`.
///
/// Flushes:
/// 1. Chunk 1 immediately after `actor.mount_ssr()` (shell + initial actor roots).
/// 2. Chunk N as each broker-mediated `OP_QUERY` (or immediate read-only host op)
///    settles before `req.ssr_deadline_ms` (`<template data-wodget-swap>` +
///    `<meta data-wodget-swap-end>` + `<script type="application/json" data-wodget-replay>`).
/// 3. Final closing chunk (`<meta name="wodget-stream-complete" content="true">`,
///    `<script type="module" src="{base}dom-shell.mjs"></script></body></html>`),
///    then disposes both `broker` and `actor`.
pub fn stream_page<W, A, B, T>(
    bundle: &SsrBundle,
    req: &SsrRequest,
    actor: &mut A,
    broker: &mut B,
    transport: Arc<T>,
    writer: &mut W,
) -> io::Result<SsrStreamReport>
where
    W: Write,
    A: ActorEngine,
    B: BrokerEngine,
    T: SsrTransport + ?Sized + 'static,
{
    bundle.validate_ssr_compatible()?;

    let cap_flags = actor.capabilities_flags();
    if (cap_flags & CAP_SSR_HTML) == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "actor engine does not advertise CAP_SSR_HTML",
        ));
    }

    if !is_safe_dom_prefix(&req.dom_prefix) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid SSR dom_prefix `{}`", req.dom_prefix),
        ));
    }

    // 1. Initialize BrokerEngine (`broker_init` + `broker_check_plan` + `Enter` per actor).
    let broker_sess = match BrokerSession::initialize(broker, bundle) {
        Ok(sess) => sess,
        Err(err) => {
            let _ = actor.dispose();
            return Err(err);
        }
    };

    // Guard guarantees unconditional cancel + broker.dispose() + actor.dispose() on ALL exit paths.
    let clamped_deadline_ms = req.ssr_deadline_ms.min(MAX_SSR_DEADLINE_MS);
    let mut guard = SsrSessionGuard {
        actor,
        broker_sess,
        deadline: Instant::now(),
        in_flight: BTreeMap::new(),
        queued_queries: VecDeque::new(),
        dispositions: BTreeMap::new(),
        disposed: false,
    };

    // 2. Load WIR ONLY when `CAP_NEEDS_WIR` is set (Option B Precaution P1).
    if (cap_flags & CAP_NEEDS_WIR) != 0 {
        let Some(wir) = bundle.wir_bytes.as_deref() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "actor engine requires app.wir (CAP_NEEDS_WIR) but bundle has no wir bytes",
            ));
        };
        validate_wir_header(wir, bundle.manifest.value_profile)?;
        let rc = guard.actor.load_program(wir);
        if rc < 0 {
            return Err(io::Error::other(format!(
                "actor_load_program failed with rc={rc}"
            )));
        }
    }

    // 3. Configure per-request DOM prefix and SSR context.
    let prefix_rc = guard.actor.set_dom_prefix(&req.dom_prefix);
    if prefix_rc < 0 {
        return Err(io::Error::other(format!(
            "actor_set_dom_prefix failed with rc={prefix_rc}"
        )));
    }
    let ssr_ctx = build_ssr_context(&bundle.manifest);
    let ctx_bytes = encode_ssr_context(&ssr_ctx);
    let ctx_rc = guard.actor.set_ssr_context(&ctx_bytes);
    if ctx_rc < 0 {
        return Err(io::Error::other(format!(
            "actor_set_ssr_context failed with rc={ctx_rc}"
        )));
    }

    // 4. Mount in SSR mode and decode WSRM frame using the bundle's ValueProfile.
    let runtime_profile = match bundle.manifest.value_profile {
        ValueProfile::Complete => RuntimeValueProfile::Complete,
        ValueProfile::Bounded => RuntimeValueProfile::Bounded,
    };
    let (mount_rc, mount_bytes) = guard.actor.mount_ssr();
    if mount_rc != 0 {
        return Err(io::Error::other(format!(
            "actor_mount_ssr failed with rc={mount_rc}"
        )));
    }
    let mount_frame: SsrResponseFrame =
        decode_ssr_frame_with_profile(&mount_bytes, runtime_profile)
            .map_err(|e| io::Error::other(format!("decode mount WSRM frame failed with rc={e}")))?;

    let mut report = SsrStreamReport::default();

    // 5. Flush Chunk 1 immediately.
    let shell_html = format_shell_chunk(bundle, req, &mount_frame.chunks);
    writer.write_all(shell_html.as_bytes())?;
    writer.flush()?;
    report.chunks_flushed += 1;

    // 6. Process emitted effects under strict read-only SSR classification & wall-clock deadline.
    guard.deadline = Instant::now()
        .checked_add(Duration::from_millis(clamped_deadline_ms))
        .unwrap_or_else(Instant::now);
    let (tx, rx) = mpsc::channel::<(u32, SsrQueryOutcome)>();
    let mut pending_effects: VecDeque<EffectIntent> = mount_frame.effects.into();
    let request_active_workers = Arc::new(AtomicUsize::new(0));
    let mut replay_steps: usize = 0;

    loop {
        // Drain newly emitted effects first (immediate host ops + queueing broker-approved queries).
        let mut sync_chunks: Vec<SsrChunk> = Vec::new();
        let mut sync_replays: Vec<ReplayEntry> = Vec::new();

        while let Some(effect) = pending_effects.pop_front() {
            match effect {
                EffectIntent::Cancel { effect_id } => {
                    guard.cancel_effect(effect_id);
                }
                EffectIntent::Timer { .. } => {
                    report.timers_deferred += 1;
                }
                EffectIntent::Fetch {
                    effect_id,
                    actor_idx,
                    op_kind,
                    operation,
                    body_json,
                } => {
                    if replay_steps >= MAX_SSR_REPLAY_STEPS {
                        break;
                    }
                    // Host operations
                    if let Some(host_op) = bundle.manifest.host_ops.get(&operation) {
                        if host_op.adapter == "history_watch" {
                            if op_kind == OP_MUTATION {
                                report.mutations_deferred += 1;
                                continue;
                            }
                            if !is_actor_host_op_authorized(bundle, actor_idx, &operation) {
                                report.queries_denied += 1;
                                continue;
                            }
                            let cfg = host_op
                                .configuration
                                .clone()
                                .unwrap_or_else(|| serde_json::json!({}));
                            let route_val = parse_route_url(
                                &bundle.manifest.base_path,
                                &cfg,
                                &req.path,
                                &req.query,
                            );
                            let payload_str = route_val.to_string();
                            let encoded = encode_deliver_response(effect_id, &payload_str);
                            let (rc, out) = guard.actor.deliver_response(&encoded);
                            if rc == 0 {
                                let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode host-op WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                replay_steps += 1;
                                report.host_ops_fulfilled += 1;
                                sync_chunks.extend(frame.chunks);
                                sync_replays.push(ReplayEntry {
                                    effect_id,
                                    actor: actor_idx,
                                    op: operation,
                                    body: body_json,
                                    kind: "ok",
                                    variant: None,
                                    payload: Some(payload_str),
                                    code: None,
                                    message: None,
                                });
                                pending_effects.extend(frame.effects);
                            }
                            continue;
                        }
                        if host_op.adapter == "session_info" {
                            if op_kind == OP_MUTATION {
                                report.mutations_deferred += 1;
                                continue;
                            }
                            if op_kind != OP_QUERY
                                || !is_actor_host_op_authorized(bundle, actor_idx, &operation)
                            {
                                report.queries_denied += 1;
                                continue;
                            }
                            let viewer = req
                                .host
                                .as_ref()
                                .and_then(|h| h.viewer_json.clone())
                                .or_else(|| transport.current_viewer());
                            if let Some(viewer_json) = viewer {
                                let encoded = encode_deliver_response(effect_id, &viewer_json);
                                let (rc, out) = guard.actor.deliver_response(&encoded);
                                if rc == 0 {
                                    let frame = decode_ssr_frame_with_profile(
                                        &out,
                                        runtime_profile,
                                    )
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode viewer WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                    replay_steps += 1;
                                    report.host_ops_fulfilled += 1;
                                    sync_chunks.extend(frame.chunks);
                                    sync_replays.push(ReplayEntry {
                                        effect_id,
                                        actor: actor_idx,
                                        op: operation,
                                        body: body_json,
                                        kind: "ok",
                                        variant: None,
                                        payload: Some(viewer_json),
                                        code: None,
                                        message: None,
                                    });
                                    pending_effects.extend(frame.effects);
                                }
                            } else {
                                report.host_ops_deferred += 1;
                            }
                            continue;
                        }
                        if is_ssr_deferred_host_adapter(&host_op.adapter) {
                            report.host_ops_deferred += 1;
                            continue;
                        }
                    }

                    // Host-configured read-only viewer operations (strictly gated by OP_QUERY + approved read-only grant)
                    let is_host_viewer_op = req
                        .host
                        .as_ref()
                        .is_some_and(|h| h.viewer_operations.contains(&operation));
                    if is_host_viewer_op && op_kind == OP_QUERY {
                        let actor_id = (actor_idx as usize).saturating_add(1);
                        let authorized_query_route = find_actor_grant(bundle, actor_id, &operation)
                            .and_then(|(grant, _declared_slot, _approved_slot, route_slot)| {
                                let route = bundle.manifest.routes.get(route_slot)?;
                                let valid_grant = route_slot == grant.plan
                                    && route.slot == route_slot
                                    && grant.kind == 0
                                    && grant.actor == actor_id
                                    && route.kind != "mutation"
                                    && route.kind != "stream";
                                if !valid_grant {
                                    return None;
                                }
                                let trust =
                                    find_approved_trust(&bundle.manifest, route, &operation);
                                if matches!(trust, Some("confined_adapter")) {
                                    return None;
                                }
                                Some(route)
                            });
                        if authorized_query_route.is_some() {
                            let viewer = req
                                .host
                                .as_ref()
                                .and_then(|h| h.viewer_json.clone())
                                .or_else(|| transport.current_viewer());
                            if let Some(viewer_json) = viewer {
                                let encoded = encode_deliver_response(effect_id, &viewer_json);
                                let (rc, out) = guard.actor.deliver_response(&encoded);
                                if rc == 0 {
                                    let frame = decode_ssr_frame_with_profile(
                                        &out,
                                        runtime_profile,
                                    )
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode viewer WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                    replay_steps += 1;
                                    report.host_ops_fulfilled += 1;
                                    sync_chunks.extend(frame.chunks);
                                    sync_replays.push(ReplayEntry {
                                        effect_id,
                                        actor: actor_idx,
                                        op: operation,
                                        body: body_json,
                                        kind: "ok",
                                        variant: None,
                                        payload: Some(viewer_json),
                                        code: None,
                                        message: None,
                                    });
                                    pending_effects.extend(frame.effects);
                                }
                                continue;
                            }
                            // `viewer_json` is None while a legitimate brokered route exists:
                            // fall through to the brokered query path below.
                        }
                    }

                    // Strict SSR effect classification: NEVER execute mutations, streams, or views!
                    if op_kind == OP_MUTATION {
                        report.mutations_deferred += 1;
                        continue;
                    }
                    if op_kind == OP_STREAM {
                        report.streams_deferred += 1;
                        continue;
                    }
                    if op_kind != OP_QUERY {
                        report.queries_denied += 1;
                        continue;
                    }

                    // Reject duplicate `effect_id` (active or already terminal) instead of overwriting.
                    if guard.has_seen_effect(effect_id) {
                        report.queries_denied += 1;
                        continue;
                    }

                    // Mediate OP_QUERY strictly through BrokerEngine.
                    let actor_id = (actor_idx as usize).saturating_add(1);
                    let Some((grant, declared_slot, approved_slot, route_slot)) =
                        find_actor_grant(bundle, actor_id, &operation)
                    else {
                        report.queries_denied += 1;
                        continue;
                    };
                    let Some(route) = bundle.manifest.routes.get(route_slot) else {
                        report.queries_denied += 1;
                        continue;
                    };
                    if route.kind == "mutation" {
                        report.mutations_deferred += 1;
                        continue;
                    }
                    if route.kind == "stream" {
                        report.streams_deferred += 1;
                        continue;
                    }
                    if route_slot != grant.plan || route.slot != route_slot || grant.kind != 0 {
                        report.queries_denied += 1;
                        continue;
                    }

                    // Respect provider-neutral trust, evaluators, streaming, and local_only routes.
                    match find_approved_trust(&bundle.manifest, route, &operation) {
                        Some("confined_adapter") => {
                            report.queries_denied += 1;
                            continue;
                        }
                        Some("confined_wasm" | "trusted_host") => {
                            report.queries_deferred += 1;
                            continue;
                        }
                        Some("direct_broker") | None => {
                            if route.transport.as_deref() == Some("neutral")
                                || route.ndjson
                                || route.stream_limits.is_some()
                                || !route.neutral_responses.is_empty()
                                || route.local_only
                            {
                                report.queries_deferred += 1;
                                continue;
                            }
                        }
                        Some(_) => {
                            report.queries_denied += 1;
                            continue;
                        }
                    }

                    // If the transport explicitly defers all queries (e.g., default static-only
                    // server mode), defer cleanly to browser hydration without emitting errors.
                    if transport.defers_all_queries() {
                        let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_deferred += 1;
                        continue;
                    }

                    // Enforce deadline and pending queue step guards before opening broker call.
                    if guard.remaining_budget().is_none() {
                        let _ = guard.transition(effect_id, EffectDisposition::TimedOut);
                        report.queries_timed_out += 1;
                        continue;
                    }
                    if guard.pending_count() >= MAX_SSR_REPLAY_STEPS {
                        let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_deferred += 1;
                        continue;
                    }

                    let Some(opened) = guard.broker_sess.open_call(
                        actor_id,
                        grant,
                        declared_slot,
                        approved_slot,
                    )?
                    else {
                        let _ = guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        continue;
                    };

                    let built = match build_canonical_query_request(
                        effect_id,
                        &body_json,
                        route,
                        &bundle.manifest.origins,
                        req.host.as_ref(),
                    ) {
                        Ok(b) => b,
                        Err(_) => {
                            let _ = guard.broker_sess.cancel(&opened);
                            let _ = guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            continue;
                        }
                    };

                    if !guard.broker_sess.issue(&opened, built.wire_req)? {
                        let _ = guard.broker_sess.cancel(&opened);
                        let _ = guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        continue;
                    }

                    if !guard.queue_query(QueuedQuery {
                        effect_id,
                        actor_idx,
                        operation,
                        body_json,
                        max_response_bytes: route_response_limit(route),
                        opened,
                        query_req: built.query_req,
                    }) {
                        report.queries_denied += 1;
                        continue;
                    }
                }
            }
        }

        // Flush any synchronous host-op updates immediately before awaiting network/transport I/O.
        if !sync_chunks.is_empty() || !sync_replays.is_empty() {
            flush_update_chunk(
                writer,
                &req.dom_prefix,
                &sync_chunks,
                &sync_replays,
                &mut report,
            )?;
        }

        if replay_steps >= MAX_SSR_REPLAY_STEPS {
            let _ = guard.cancel_all_pending(EffectDisposition::Cancelled);
            break;
        }

        // Dispatch queued broker-approved queries up to per-request and process-wide thread caps,
        // recalculating each query's remaining deadline budget at actual dispatch time.
        while guard.in_flight.len() < MAX_CONCURRENT_SSR_QUERIES {
            let Some(q) = guard.queued_queries.pop_front() else {
                break;
            };
            let Some(rem) = guard.remaining_budget() else {
                let _ = guard.broker_sess.cancel(&q.opened);
                let _ = guard.transition(q.effect_id, EffectDisposition::TimedOut);
                report.queries_timed_out += 1;
                continue;
            };
            let Some(permit) = WorkerPermit::try_acquire(Arc::clone(&request_active_workers))
            else {
                guard.queued_queries.push_front(q);
                break;
            };
            let effect_id = q.effect_id;
            if !guard.transition(effect_id, EffectDisposition::InFlight) {
                let _ = guard.broker_sess.cancel(&q.opened);
                continue;
            }
            let mut req_for_worker = q.query_req;
            let mut dispatch_deadline_ms = rem.as_millis().min(u128::from(u64::MAX)) as u64;
            if let Some(route_dl) = req_for_worker.route.deadline_ms {
                dispatch_deadline_ms = dispatch_deadline_ms.min(u64::from(route_dl));
            }
            req_for_worker.deadline_ms = dispatch_deadline_ms;
            let tx_worker = tx.clone();
            let transport_worker = Arc::clone(&transport);
            match thread::Builder::new()
                .name("wodget-ssr-query".to_owned())
                .spawn(move || {
                    let _permit = permit;
                    let outcome = transport_worker.execute_query(&req_for_worker);
                    let _ = tx_worker.send((effect_id, outcome));
                }) {
                Ok(_) => {
                    guard.in_flight.insert(
                        effect_id,
                        InFlightQuery {
                            actor_idx: q.actor_idx,
                            operation: q.operation,
                            body_json: q.body_json,
                            max_response_bytes: q.max_response_bytes,
                            opened: q.opened,
                        },
                    );
                    report.queries_dispatched += 1;
                }
                Err(_) => {
                    let _ = guard.broker_sess.cancel(&q.opened);
                    let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                    report.queries_deferred += 1;
                }
            }
        }

        if guard.in_flight.is_empty() {
            // Cancel any remaining queued queries if deadline elapsed or worker cap is saturated.
            let expired = guard.remaining_budget().is_none();
            while let Some(q) = guard.queued_queries.pop_front() {
                let _ = guard.broker_sess.cancel(&q.opened);
                if expired {
                    let _ = guard.transition(q.effect_id, EffectDisposition::TimedOut);
                    report.queries_timed_out += 1;
                } else {
                    let _ = guard.transition(q.effect_id, EffectDisposition::Deferred);
                    report.queries_deferred += 1;
                }
            }
            break;
        }

        let Some(remaining) = guard.remaining_budget() else {
            report.queries_timed_out += guard.cancel_all_pending(EffectDisposition::TimedOut);
            break;
        };

        match rx.recv_timeout(remaining) {
            Ok((effect_id, outcome)) => {
                let Some(entry) = guard.in_flight.remove(&effect_id) else {
                    // Already cancelled; ignore stale completion.
                    continue;
                };
                if replay_steps >= MAX_SSR_REPLAY_STEPS {
                    let _ = guard.broker_sess.cancel(&entry.opened);
                    let _ = guard.transition(effect_id, EffectDisposition::Cancelled);
                    let _ = guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                match outcome {
                    SsrQueryOutcome::Defer => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_deferred += 1;
                    }
                    SsrQueryOutcome::OkJson(json_payload) => {
                        if let Some(limit) = entry.max_response_bytes
                            && json_payload.len() > limit
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                json_payload.len(),
                                limit
                            );
                            let err_bytes = encode_deliver_error(effect_id, "budget", &err_msg);
                            let (erc, eout) = guard.actor.deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                let replay = ReplayEntry {
                                    effect_id,
                                    actor: entry.actor_idx,
                                    op: entry.operation,
                                    body: entry.body_json,
                                    kind: "error",
                                    variant: None,
                                    payload: None,
                                    code: Some("budget".to_owned()),
                                    message: Some(err_msg),
                                };
                                flush_update_chunk(
                                    writer,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?;
                                pending_effects.extend(frame.effects);
                            }
                            continue;
                        }
                        if !guard.broker_sess.complete_return(&entry.opened)? {
                            report.queries_denied += 1;
                            continue;
                        }
                        let encoded = encode_deliver_response(effect_id, &json_payload);
                        let (rc, out) = guard.actor.deliver_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = guard.transition(effect_id, EffectDisposition::Completed);
                            let replay = ReplayEntry {
                                effect_id,
                                actor: entry.actor_idx,
                                op: entry.operation,
                                body: entry.body_json,
                                kind: "ok",
                                variant: None,
                                payload: Some(json_payload),
                                code: None,
                                message: None,
                            };
                            flush_update_chunk(
                                writer,
                                &req.dom_prefix,
                                &frame.chunks,
                                &[replay],
                                &mut report,
                            )?;
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_response failed (rc={rc})");
                            let err_bytes = encode_deliver_error(effect_id, "protocol", &err_msg);
                            let (erc, eout) = guard.actor.deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                let replay = ReplayEntry {
                                    effect_id,
                                    actor: entry.actor_idx,
                                    op: entry.operation,
                                    body: entry.body_json,
                                    kind: "error",
                                    variant: None,
                                    payload: None,
                                    code: Some("protocol".to_owned()),
                                    message: Some(err_msg),
                                };
                                flush_update_chunk(
                                    writer,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?;
                                pending_effects.extend(frame.effects);
                            }
                        }
                    }
                    SsrQueryOutcome::Tagged { variant, raw_json } => {
                        if let Some(limit) = entry.max_response_bytes
                            && raw_json.len() > limit
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                raw_json.len(),
                                limit
                            );
                            let err_bytes = encode_deliver_error(effect_id, "budget", &err_msg);
                            let (erc, eout) = guard.actor.deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                let replay = ReplayEntry {
                                    effect_id,
                                    actor: entry.actor_idx,
                                    op: entry.operation,
                                    body: entry.body_json,
                                    kind: "error",
                                    variant: None,
                                    payload: None,
                                    code: Some("budget".to_owned()),
                                    message: Some(err_msg),
                                };
                                flush_update_chunk(
                                    writer,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?;
                                pending_effects.extend(frame.effects);
                            }
                            continue;
                        }
                        if !guard.broker_sess.complete_return(&entry.opened)? {
                            report.queries_denied += 1;
                            continue;
                        }
                        let encoded =
                            encode_deliver_tagged_response(effect_id, &variant, &raw_json);
                        let (rc, out) = guard.actor.deliver_tagged_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode tagged-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = guard.transition(effect_id, EffectDisposition::Completed);
                            let replay = ReplayEntry {
                                effect_id,
                                actor: entry.actor_idx,
                                op: entry.operation,
                                body: entry.body_json,
                                kind: "tagged",
                                variant: Some(variant),
                                payload: Some(raw_json),
                                code: None,
                                message: None,
                            };
                            flush_update_chunk(
                                writer,
                                &req.dom_prefix,
                                &frame.chunks,
                                &[replay],
                                &mut report,
                            )?;
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_tagged_response failed (rc={rc})");
                            let err_bytes = encode_deliver_error(effect_id, "protocol", &err_msg);
                            let (erc, eout) = guard.actor.deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                let replay = ReplayEntry {
                                    effect_id,
                                    actor: entry.actor_idx,
                                    op: entry.operation,
                                    body: entry.body_json,
                                    kind: "error",
                                    variant: None,
                                    payload: None,
                                    code: Some("protocol".to_owned()),
                                    message: Some(err_msg),
                                };
                                flush_update_chunk(
                                    writer,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?;
                                pending_effects.extend(frame.effects);
                            }
                        }
                    }
                    SsrQueryOutcome::Error { code, message } => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let encoded = encode_deliver_error(effect_id, &code, &message);
                        let (rc, out) = guard.actor.deliver_error(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode error-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = guard.transition(effect_id, EffectDisposition::Completed);
                            let replay = ReplayEntry {
                                effect_id,
                                actor: entry.actor_idx,
                                op: entry.operation,
                                body: entry.body_json,
                                kind: "error",
                                variant: None,
                                payload: None,
                                code: Some(code),
                                message: Some(message),
                            };
                            flush_update_chunk(
                                writer,
                                &req.dom_prefix,
                                &frame.chunks,
                                &[replay],
                                &mut report,
                            )?;
                            pending_effects.extend(frame.effects);
                        }
                    }
                }
                if replay_steps >= MAX_SSR_REPLAY_STEPS {
                    let _ = guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Deadline expired: cancel all remaining in-flight & queued calls in broker
                // and do NOT emit replay entries so the browser hydrates and fetches them cleanly.
                report.queries_timed_out += guard.cancel_all_pending(EffectDisposition::TimedOut);
                break;
            }
        }
    }

    // 7. Flush Final Chunk and dispose both engines.
    let final_html = format_final_chunk(bundle);
    writer.write_all(final_html.as_bytes())?;
    writer.flush()?;
    report.chunks_flushed += 1;

    guard.dispose_all();
    Ok(report)
}

/// Output of build-time static prerendering for a single route via
/// [`prerender_route`]. Contains final route-resolved actor HTML ready to place
/// directly inside `<main id="app" data-wodget-ssr="true" data-wodget-dom-prefix="...">`
/// and optional replay JSON for in-place WASM hydration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrerenderedPage {
    pub dom_prefix: String,
    pub root_html: String,
    pub replay_json: Option<String>,
}

/// Renders a single route to final static HTML + replay JSON using the same
/// deterministic Rust actor runtime and `history_watch` host-op resolution as
/// [`stream_page`], folding synchronous route updates directly into the initial
/// actor slot HTML (zero `<template data-wodget-swap>` chunks needed).
///
/// Network queries, mutations, streams, and timers are deferred to the browser.
pub fn prerender_route(bundle: &SsrBundle, req: &SsrRequest) -> io::Result<PrerenderedPage> {
    bundle.validate_ssr_compatible()?;
    if !is_safe_dom_prefix(&req.dom_prefix) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid SSR dom_prefix {:?}", req.dom_prefix),
        ));
    }
    let Some(wir) = bundle.wir_bytes.as_deref() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "prerender_route requires app.wir bytes in SsrBundle",
        ));
    };
    validate_wir_header(wir, bundle.manifest.value_profile)?;

    let mut actor = crate::engine::InProcessActorEngine::new();
    let caps = actor.capabilities_flags();
    if (caps & CAP_SSR_HTML) == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "ActorEngine does not support CAP_SSR_HTML",
        ));
    }
    if (caps & CAP_NEEDS_WIR) != 0 {
        let rc = actor.load_program(wir);
        if rc < 0 {
            let _ = actor.dispose();
            return Err(io::Error::other(format!(
                "actor_load_program failed with rc={rc}"
            )));
        }
    }
    let prefix_rc = actor.set_dom_prefix(&req.dom_prefix);
    if prefix_rc < 0 {
        let _ = actor.dispose();
        return Err(io::Error::other(format!(
            "actor_set_dom_prefix failed with rc={prefix_rc}"
        )));
    }
    let ssr_ctx = build_ssr_context(&bundle.manifest);
    let ctx_bytes = encode_ssr_context(&ssr_ctx);
    let ctx_rc = actor.set_ssr_context(&ctx_bytes);
    if ctx_rc < 0 {
        let _ = actor.dispose();
        return Err(io::Error::other(format!(
            "actor_set_ssr_context failed with rc={ctx_rc}"
        )));
    }

    let runtime_profile = match bundle.manifest.value_profile {
        ValueProfile::Complete => RuntimeValueProfile::Complete,
        ValueProfile::Bounded => RuntimeValueProfile::Bounded,
    };
    let (mount_rc, mount_bytes) = actor.mount_ssr();
    if mount_rc != 0 {
        let _ = actor.dispose();
        return Err(io::Error::other(format!(
            "actor_mount_ssr failed with rc={mount_rc}"
        )));
    }
    let mount_frame =
        decode_ssr_frame_with_profile(&mount_bytes, runtime_profile).map_err(|e| {
            let _ = actor.dispose();
            io::Error::other(format!("decode mount WSRM frame failed with rc={e}"))
        })?;

    let mut slots: BTreeMap<u32, SsrChunk> = BTreeMap::new();
    for chunk in mount_frame.chunks {
        slots.insert(chunk.actor_idx, chunk);
    }

    let mut replays: Vec<ReplayEntry> = Vec::new();
    let mut pending_effects: VecDeque<EffectIntent> = mount_frame.effects.into();
    let mut steps: usize = 0;

    while let Some(effect) = pending_effects.pop_front() {
        if steps >= MAX_SSR_REPLAY_STEPS {
            break;
        }
        let EffectIntent::Fetch {
            effect_id,
            actor_idx,
            op_kind,
            operation,
            body_json,
        } = effect
        else {
            continue;
        };
        let Some(host_op) = bundle.manifest.host_ops.get(&operation) else {
            continue;
        };
        if host_op.adapter == "history_watch"
            && op_kind != OP_MUTATION
            && is_actor_host_op_authorized(bundle, actor_idx, &operation)
        {
            let cfg = host_op
                .configuration
                .clone()
                .unwrap_or_else(|| JsonValue::Object(JsonMap::new()));
            let route_val =
                parse_route_url(&bundle.manifest.base_path, &cfg, &req.path, &req.query);
            let payload_str = route_val.to_string();
            let encoded = encode_deliver_response(effect_id, &payload_str);
            let (rc, out) = actor.deliver_response(&encoded);
            if rc == 0 {
                let frame =
                    decode_ssr_frame_with_profile(&out, runtime_profile).map_err(|decode_rc| {
                        let _ = actor.dispose();
                        io::Error::other(format!(
                            "decode prerender host-op WSRM frame failed with rc={decode_rc}"
                        ))
                    })?;
                steps += 1;
                for chunk in frame.chunks {
                    slots.insert(chunk.actor_idx, chunk);
                }
                replays.push(ReplayEntry {
                    effect_id,
                    actor: actor_idx,
                    op: operation,
                    body: body_json,
                    kind: "ok",
                    variant: None,
                    payload: Some(payload_str),
                    code: None,
                    message: None,
                });
                pending_effects.extend(frame.effects);
            }
        }
    }

    let _ = actor.dispose();

    let mut root_html = String::new();
    for chunk in slots.into_values() {
        root_html.push_str("<div data-actor-root=\"");
        root_html.push_str(&escape_attr(&chunk.actor_name));
        root_html.push_str("\" data-wodget-slot=\"");
        root_html.push_str(&escape_attr(&chunk.slot_id));
        root_html.push_str("\">");
        root_html.push_str(&chunk.html);
        root_html.push_str("</div>");
    }

    let replay_json = if replays.is_empty() {
        None
    } else {
        let raw = serde_json::to_string(&replays).map_err(io::Error::other)?;
        Some(escape_json_for_html_script(&raw))
    };

    Ok(PrerenderedPage {
        dom_prefix: req.dom_prefix.clone(),
        root_html,
        replay_json,
    })
}

trait DrainAll<K, V> {
    fn drain_first_all(&mut self) -> Vec<(K, V)>;
}

impl<K: Ord, V> DrainAll<K, V> for BTreeMap<K, V> {
    fn drain_first_all(&mut self) -> Vec<(K, V)> {
        std::mem::take(self).into_iter().collect()
    }
}
