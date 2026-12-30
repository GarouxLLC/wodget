//! Isolated, opt-in synthetic browser preview engine (`verify_synthetic_preview`)
//! for `wodget mcp --enable-browser-preview`.
//!
//! Security and isolation invariants:
//! - Compiles Wodget sources strictly in-memory (no writes into the workspace).
//! - Serves compiled bundles and local synthetic fixture responses exclusively
//!   over an ephemeral loopback socket (`127.0.0.1:0`).
//! - Enforces a strict HTTP `Content-Security-Policy` header on every response
//!   AND enables CDP `Fetch.enable` interception that fails (`BlockedByClient`)
//!   any request whose origin is not `http://127.0.0.1:<ephemeral_port>`.
//! - Uses a disposable temporary Chromium profile directory cleaned up on Drop.
//! - Applies bounded wall-clock (30s overall) and per-CDP-call (5s, 10s for
//!   initial `Page.navigate`) timeouts and deterministic teardown (`Browser.close` + `Child::kill` + `wait` +
//!   loopback server shutdown + temp profile removal) so no browser processes
//!   or server threads leak even on error or panic.
//! - Pure Rust (`unsafe_code = "forbid"`), zero external runtime dependencies,
//!   synthetic local data only.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fmt, fs,
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Minimum allowed viewport width in CSS pixels.
pub const MIN_VIEWPORT_WIDTH: u32 = 240;
/// Maximum allowed viewport width in CSS pixels.
pub const MAX_VIEWPORT_WIDTH: u32 = 3840;
/// Default viewport width in CSS pixels when omitted.
pub const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;

/// Minimum allowed viewport height in CSS pixels.
pub const MIN_VIEWPORT_HEIGHT: u32 = 240;
/// Maximum allowed viewport height in CSS pixels.
pub const MAX_VIEWPORT_HEIGHT: u32 = 2160;
/// Default viewport height in CSS pixels when omitted.
pub const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;

/// Maximum number of scripted interactions accepted in one preview request.
pub const MAX_INTERACTIONS: usize = 32;
/// Maximum CSS selector byte length for an interaction.
pub const MAX_SELECTOR_BYTES: usize = 512;
/// Maximum value byte length for `input` / `select` interactions.
pub const MAX_INPUT_VALUE_BYTES: usize = 4096;
/// Deterministic per-step cap for `wait_ms` interactions (milliseconds).
pub const MAX_SINGLE_WAIT_MS: u64 = 2_000;
/// Deterministic cumulative cap for all `wait_ms` interactions combined (milliseconds).
pub const MAX_TOTAL_WAIT_MS: u64 = 5_000;

/// Maximum byte length of `PreviewReport::dom_summary` (16 KiB).
pub const MAX_DOM_SUMMARY_BYTES: usize = 16 * 1024;
/// Maximum number of synthetic fixture response entries per request.
pub const MAX_FIXTURE_RESPONSES: usize = 128;
/// Maximum serialized byte size of a single synthetic fixture JSON response (2 MiB).
pub const MAX_SINGLE_FIXTURE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of diagnostic entries recorded per category in `PreviewReport`.
pub const MAX_DIAGNOSTIC_ENTRIES: usize = 128;
/// Maximum byte length of an individual diagnostic string in `PreviewReport`.
pub const MAX_DIAGNOSTIC_STRING_BYTES: usize = 1024;

/// Strict overall wall-clock budget for a preview run.
pub const OVERALL_PREVIEW_TIMEOUT: Duration = Duration::from_secs(30);
/// Strict per-CDP-call socket timeout.
pub const CDP_CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// Per-call timeout for initial `Page.navigate` (cold Chromium renderer startup).
const CDP_NAVIGATE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time allowed for headless Chromium to expose its DevTools port.
const BROWSER_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time allowed for the compiled app to settle after navigation.
const APP_READY_TIMEOUT: Duration = Duration::from_secs(8);
/// Maximum HTTP request header size accepted by the loopback preview server.
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
/// Maximum HTTP request body drained for synthetic fixture POSTs.
const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
/// Maximum CDP WebSocket message size accepted (16 MiB).
const MAX_CDP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

static PROFILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Requested viewport dimensions for the headless preview.
///
/// Non-zero dimensions are clamped into [`MIN_VIEWPORT_WIDTH`]..=[`MAX_VIEWPORT_WIDTH`]
/// by [`MIN_VIEWPORT_HEIGHT`]..=[`MAX_VIEWPORT_HEIGHT`]. Zero dimensions are rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: DEFAULT_VIEWPORT_WIDTH,
            height: DEFAULT_VIEWPORT_HEIGHT,
        }
    }
}

/// Deterministic scripted UI interaction executed after the preview mounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewInteraction {
    Click { selector: String },
    Input { selector: String, value: String },
    Select { selector: String, value: String },
    WaitMs { ms: u64 },
}

/// Result of executing a single [`PreviewInteraction`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractionOutcome {
    pub index: usize,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Request payload for [`run_synthetic_preview`].
///
/// The caller is responsible for workspace-confined filesystem reads and passes
/// in-memory `sources` and `policy_json` here so the preview runner never reads
/// arbitrary host paths.
///
/// `target` accepts `"web"` (default, self-contained SES web bundle) or `"wasm"`
/// (uses prebuilt `actor_wasm_runtime.wasm` and `fetch_broker_wasm.wasm` when
/// available via `WODGET_WASM_RUNTIME_DIR` or `target/wasm32-wasip1/{release,debug}`,
/// returning a structured [`PreviewError::UnsupportedTarget`] otherwise).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewRequest {
    pub entry: String,
    pub policy: String,
    pub sources: BTreeMap<String, String>,
    pub policy_json: String,
    #[serde(default)]
    pub fixture_responses: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    pub viewport: Option<Viewport>,
    #[serde(default)]
    pub interactions: Vec<PreviewInteraction>,
    #[serde(default)]
    pub include_dom_summary: bool,
    #[serde(default)]
    pub target: Option<String>,
}

/// Structured diagnostic report returned by [`run_synthetic_preview`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewReport {
    pub ok: bool,
    pub target: String,
    pub mounted_actors: Vec<String>,
    pub layout_slots: Vec<String>,
    pub hydration_status: String,
    pub broker_rejections: Vec<String>,
    pub console_errors: Vec<String>,
    pub uncaught_exceptions: Vec<String>,
    pub blocked_external_requests: Vec<String>,
    pub layout_warnings: Vec<String>,
    pub interaction_results: Vec<InteractionOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dom_summary: Option<String>,
}

/// Structured error returned when synthetic preview cannot be prepared or driven.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewError {
    InvalidRequest { message: String },
    PolicyError { message: String },
    CompileError { code: String, message: String },
    UnsupportedTarget { message: String },
    BrowserUnavailable { message: String },
    BrowserLaunchFailed { message: String },
    ProtocolError { message: String },
    Timeout { message: String },
    Io { message: String },
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest { message } => write!(f, "invalid preview request: {message}"),
            Self::PolicyError { message } => write!(f, "invalid preview policy: {message}"),
            Self::CompileError { code, message } => {
                write!(f, "preview compile error ({code}): {message}")
            }
            Self::UnsupportedTarget { message } => {
                write!(f, "unsupported preview target: {message}")
            }
            Self::BrowserUnavailable { message } => {
                write!(f, "headless browser unavailable: {message}")
            }
            Self::BrowserLaunchFailed { message } => {
                write!(f, "headless browser launch failed: {message}")
            }
            Self::ProtocolError { message } => write!(f, "CDP protocol error: {message}"),
            Self::Timeout { message } => write!(f, "preview timeout: {message}"),
            Self::Io { message } => write!(f, "preview IO error: {message}"),
        }
    }
}

impl std::error::Error for PreviewError {}

/// Pre-compiled in-memory preview bundle served exclusively on loopback.
#[derive(Clone, Debug)]
pub struct PreviewBundle {
    pub target: String,
    pub static_files: BTreeMap<String, Vec<u8>>,
    pub fixture_routes: BTreeMap<String, Vec<u8>>,
}

/// Validates and clamps an optional [`Viewport`].
///
/// - `None` returns [`Viewport::default()`] (`1280x800`).
/// - Zero width or zero height returns [`PreviewError::InvalidRequest`].
/// - Non-zero dimensions are clamped into `240..=3840` x `240..=2160`.
pub fn validate_viewport(viewport: Option<Viewport>) -> Result<Viewport, PreviewError> {
    let Some(vp) = viewport else {
        return Ok(Viewport::default());
    };
    if vp.width == 0 || vp.height == 0 {
        return Err(PreviewError::InvalidRequest {
            message: format!(
                "viewport dimensions must be non-zero (got {}x{})",
                vp.width, vp.height
            ),
        });
    }
    Ok(Viewport {
        width: vp.width.clamp(MIN_VIEWPORT_WIDTH, MAX_VIEWPORT_WIDTH),
        height: vp.height.clamp(MIN_VIEWPORT_HEIGHT, MAX_VIEWPORT_HEIGHT),
    })
}

/// Validates scripted interactions and deterministically caps `wait_ms` steps.
pub fn validate_interactions(
    interactions: &[PreviewInteraction],
) -> Result<Vec<PreviewInteraction>, PreviewError> {
    if interactions.len() > MAX_INTERACTIONS {
        return Err(PreviewError::InvalidRequest {
            message: format!(
                "too many interactions: {} exceeds maximum {}",
                interactions.len(),
                MAX_INTERACTIONS
            ),
        });
    }
    let mut normalized = Vec::with_capacity(interactions.len());
    let mut remaining_wait = MAX_TOTAL_WAIT_MS;
    for (idx, step) in interactions.iter().enumerate() {
        match step {
            PreviewInteraction::Click { selector } => {
                validate_selector(selector, idx)?;
                normalized.push(PreviewInteraction::Click {
                    selector: selector.clone(),
                });
            }
            PreviewInteraction::Input { selector, value } => {
                validate_selector(selector, idx)?;
                if value.len() > MAX_INPUT_VALUE_BYTES {
                    return Err(PreviewError::InvalidRequest {
                        message: format!(
                            "interaction {idx}: input value length {} exceeds maximum {}",
                            value.len(),
                            MAX_INPUT_VALUE_BYTES
                        ),
                    });
                }
                normalized.push(PreviewInteraction::Input {
                    selector: selector.clone(),
                    value: value.clone(),
                });
            }
            PreviewInteraction::Select { selector, value } => {
                validate_selector(selector, idx)?;
                if value.len() > MAX_INPUT_VALUE_BYTES {
                    return Err(PreviewError::InvalidRequest {
                        message: format!(
                            "interaction {idx}: select value length {} exceeds maximum {}",
                            value.len(),
                            MAX_INPUT_VALUE_BYTES
                        ),
                    });
                }
                normalized.push(PreviewInteraction::Select {
                    selector: selector.clone(),
                    value: value.clone(),
                });
            }
            PreviewInteraction::WaitMs { ms } => {
                let capped = (*ms).min(MAX_SINGLE_WAIT_MS).min(remaining_wait);
                remaining_wait = remaining_wait.saturating_sub(capped);
                normalized.push(PreviewInteraction::WaitMs { ms: capped });
            }
        }
    }
    Ok(normalized)
}

fn validate_selector(selector: &str, idx: usize) -> Result<(), PreviewError> {
    if selector.trim().is_empty() {
        return Err(PreviewError::InvalidRequest {
            message: format!("interaction {idx}: selector must not be empty"),
        });
    }
    if selector.len() > MAX_SELECTOR_BYTES {
        return Err(PreviewError::InvalidRequest {
            message: format!(
                "interaction {idx}: selector length {} exceeds maximum {}",
                selector.len(),
                MAX_SELECTOR_BYTES
            ),
        });
    }
    if selector.bytes().any(|b| b.is_ascii_control()) {
        return Err(PreviewError::InvalidRequest {
            message: format!("interaction {idx}: selector must not contain control characters"),
        });
    }
    Ok(())
}

/// Returns `true` if and only if `url` targets the exact ephemeral loopback
/// origin `http://127.0.0.1:<allowed_port>`.
///
/// Rejects all external origins, HTTPS, non-numeric hostnames (`localhost`),
/// different ports, userinfo spoofing (`127.0.0.1:<port>@evil.com`), subdomain
/// suffixes (`127.0.0.1:<port>.evil.com`), WebSocket schemes, `file://`, etc.
pub fn is_allowed_loopback_url(url: &str, allowed_port: u16) -> bool {
    if allowed_port == 0 {
        return false;
    }
    let prefix = format!("http://127.0.0.1:{allowed_port}");
    match url.strip_prefix(&prefix) {
        Some(rest) => {
            rest.is_empty()
                || rest.starts_with('/')
                || rest.starts_with('?')
                || rest.starts_with('#')
        }
        None => false,
    }
}

/// Returns the strict HTTP `Content-Security-Policy` header enforced by the
/// loopback preview server for the selected target (`"web"` or `"wasm"`).
pub fn preview_csp_header(target: &str) -> &'static str {
    match target {
        "wasm" => {
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'"
        }
        _ => {
            "default-src 'self'; script-src 'self' 'unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'"
        }
    }
}

/// Truncates `text` cleanly on a UTF-8 character boundary so the returned string
/// is strictly at most `max_bytes` bytes.
pub fn truncate_dom_summary(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    const SUFFIX: &str = "...[truncated]";
    if max_bytes <= SUFFIX.len() {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let mut cut = max_bytes - SUFFIX.len();
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = String::with_capacity(cut + SUFFIX.len());
    out.push_str(&text[..cut]);
    out.push_str(SUFFIX);
    out
}

/// Compiles a [`PreviewRequest`] completely in-memory without writing to the workspace.
pub fn compile_preview_bundle(req: &PreviewRequest) -> Result<PreviewBundle, PreviewError> {
    if req.entry.trim().is_empty() {
        return Err(PreviewError::InvalidRequest {
            message: "entry path must not be empty".into(),
        });
    }
    if req.policy.trim().is_empty() {
        return Err(PreviewError::InvalidRequest {
            message: "policy path must not be empty".into(),
        });
    }
    if req.sources.is_empty() {
        return Err(PreviewError::InvalidRequest {
            message: "sources map must contain at least the entry module".into(),
        });
    }

    let target = match req.target.as_deref() {
        None | Some("web") => "web",
        Some("wasm") => "wasm",
        Some(other) => {
            return Err(PreviewError::UnsupportedTarget {
                message: format!("unsupported preview target '{other}'; expected 'web' or 'wasm'"),
            });
        }
    };

    let policy: crate::check::Policy =
        serde_json::from_str(&req.policy_json).map_err(|e| PreviewError::PolicyError {
            message: format!("failed to parse policy JSON ({}): {e}", req.policy),
        })?;

    let entry = req.entry.trim().trim_start_matches("./").to_owned();
    let mut normalized_sources = BTreeMap::new();
    for (path, content) in &req.sources {
        let key = path.trim().trim_start_matches("./").to_owned();
        if key.is_empty() {
            return Err(PreviewError::InvalidRequest {
                message: "sources contains an empty module path".into(),
            });
        }
        if normalized_sources
            .insert(key.clone(), content.clone())
            .is_some()
        {
            return Err(PreviewError::InvalidRequest {
                message: format!("duplicate normalized source path '{key}'"),
            });
        }
    }

    let linked = crate::modules::link(&entry, &normalized_sources).map_err(|diag| {
        PreviewError::CompileError {
            code: diag.code.clone(),
            message: diag.to_string(),
        }
    })?;
    let checked = linked
        .check(&policy)
        .map_err(|diag| PreviewError::CompileError {
            code: diag.code.clone(),
            message: diag.to_string(),
        })?;

    let fixture_routes = build_fixture_routes(
        req.fixture_responses.as_ref(),
        &checked.deployment.operations,
        &policy.providers,
    )?;

    let static_files = if target == "web" {
        let artifacts =
            linked.emit_checked_at(&checked, false, &crate::web::ApplicationBase::default());
        let mut files = BTreeMap::new();
        for (path, text) in artifacts.files {
            files.insert(path, text.into_bytes());
        }
        for (path, binary) in artifacts.binary_files {
            files.insert(path, binary.bytes().to_vec());
        }
        files
    } else {
        let Some(runtime_dir) = find_wasm_runtime_dir() else {
            return Err(PreviewError::UnsupportedTarget {
                message: "WASM browser preview requires prebuilt 'actor_wasm_runtime.wasm' and 'fetch_broker_wasm.wasm' (set WODGET_WASM_RUNTIME_DIR or build target/wasm32-wasip1/release), or omit target / use target \"web\"".into(),
            });
        };
        let opts = crate::backends::wasm::WasmEmitOptions {
            runtime_dir: Some(runtime_dir),
            staged_isolation: true,
            ..crate::backends::wasm::WasmEmitOptions::default()
        };
        let bundle = crate::backends::wasm::emit_with_options(&checked, Some(&policy), &opts)
            .map_err(|diag| PreviewError::CompileError {
                code: diag.code.clone(),
                message: diag.to_string(),
            })?;
        let mut files = BTreeMap::new();
        if let Some(index_html) = bundle.index_html {
            files.insert("index.html".into(), index_html.into_bytes());
        }
        files.insert("app.css".into(), bundle.app_css.into_bytes());
        files.insert("dom-shell.mjs".into(), bundle.dom_shell_mjs.into_bytes());
        files.insert("manifest.json".into(), bundle.manifest_json.into_bytes());
        if let Some(app_wir) = bundle.app_wir {
            files.insert("app.wir".into(), app_wir);
        }
        for (path, text) in bundle.extra_text_files {
            files.insert(path, text.into_bytes());
        }
        for (path, bytes) in bundle.binary_files {
            files.insert(path, bytes);
        }
        files
    };

    Ok(PreviewBundle {
        target: target.to_owned(),
        static_files,
        fixture_routes,
    })
}

fn find_wasm_runtime_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("WODGET_WASM_RUNTIME_DIR") {
        candidates.push(PathBuf::from(dir));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("target/wasm32-wasip1/release"));
        candidates.push(cwd.join("target/wasm32-wasip1/debug"));
    }
    candidates.into_iter().find(|dir| {
        dir.join("actor_wasm_runtime.wasm").is_file()
            && dir.join("fetch_broker_wasm.wasm").is_file()
    })
}

fn build_fixture_routes(
    fixtures: Option<&BTreeMap<String, Value>>,
    operations: &BTreeMap<String, crate::providers::Binding>,
    providers: &BTreeMap<String, crate::providers::Binding>,
) -> Result<BTreeMap<String, Vec<u8>>, PreviewError> {
    let mut routes = BTreeMap::new();
    let Some(fixtures) = fixtures else {
        return Ok(routes);
    };
    if fixtures.len() > MAX_FIXTURE_RESPONSES {
        return Err(PreviewError::InvalidRequest {
            message: format!(
                "fixture_responses count {} exceeds maximum {}",
                fixtures.len(),
                MAX_FIXTURE_RESPONSES
            ),
        });
    }
    for (key, value) in fixtures {
        let trimmed = key.trim();
        if trimmed.is_empty()
            || trimmed.contains("..")
            || trimmed.contains('\\')
            || trimmed.contains('\0')
        {
            return Err(PreviewError::InvalidRequest {
                message: format!("invalid fixture route key '{key}'"),
            });
        }
        let body = serde_json::to_vec(value).map_err(|e| PreviewError::InvalidRequest {
            message: format!("failed to serialize fixture '{key}': {e}"),
        })?;
        if body.len() > MAX_SINGLE_FIXTURE_BYTES {
            return Err(PreviewError::InvalidRequest {
                message: format!(
                    "fixture '{key}' exceeds maximum size of {MAX_SINGLE_FIXTURE_BYTES} bytes"
                ),
            });
        }
        if trimmed.starts_with('/') {
            routes.insert(trimmed.to_owned(), body);
        } else {
            let mut matched_binding = false;
            if let Some(binding) = operations.get(trimmed)
                && binding.path.starts_with('/')
            {
                routes.insert(binding.path.clone(), body.clone());
                matched_binding = true;
            }
            if let Some(binding) = providers.get(trimmed)
                && binding.path.starts_with('/')
            {
                routes.insert(binding.path.clone(), body.clone());
                matched_binding = true;
            }
            if !matched_binding {
                routes.insert(format!("/{trimmed}"), body);
            }
        }
    }
    Ok(routes)
}

/// Ephemeral loopback HTTP server (`127.0.0.1:0`) serving in-memory compiled
/// bundle assets and synthetic JSON fixture responses with strict CSP headers.
///
/// Dropping [`PreviewServer`] signals shutdown, wakes the accept loop, and joins
/// the background server thread cleanly.
pub struct PreviewServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PreviewServer {
    /// Starts a new loopback-only HTTP server on `127.0.0.1:0`.
    pub fn start(bundle: PreviewBundle) -> Result<Self, PreviewError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| PreviewError::Io {
            message: format!("failed to bind loopback preview server: {e}"),
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|e| PreviewError::Io {
                message: format!("failed to configure non-blocking loopback listener: {e}"),
            })?;
        let port = listener
            .local_addr()
            .map_err(|e| PreviewError::Io {
                message: format!("failed to read loopback server address: {e}"),
            })?
            .port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::clone(&shutdown);
        let csp = preview_csp_header(&bundle.target);
        let static_files = Arc::new(bundle.static_files);
        let fixture_routes = Arc::new(bundle.fixture_routes);
        let active_handlers = Arc::new(AtomicU64::new(0));

        let handle = thread::Builder::new()
            .name(format!("wodget-preview-http-{port}"))
            .spawn(move || {
                while !shutdown_flag.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if shutdown_flag.load(Ordering::SeqCst) {
                                break;
                            }
                            let _ = stream.set_nonblocking(false);
                            // Cap concurrent handlers to prevent unbounded thread creation.
                            if active_handlers.load(Ordering::Relaxed) >= 32 {
                                handle_http_connection(
                                    &mut stream,
                                    &static_files,
                                    &fixture_routes,
                                    csp,
                                );
                                continue;
                            }
                            let sf = Arc::clone(&static_files);
                            let fr = Arc::clone(&fixture_routes);
                            let active = Arc::clone(&active_handlers);
                            active.fetch_add(1, Ordering::Relaxed);
                            let spawn_res = thread::Builder::new()
                                .name(format!("wodget-preview-conn-{port}"))
                                .spawn(move || {
                                    handle_http_connection(&mut stream, &sf, &fr, csp);
                                    active.fetch_sub(1, Ordering::Relaxed);
                                });
                            if spawn_res.is_err() {
                                active_handlers.fetch_sub(1, Ordering::Relaxed);
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => {
                            if shutdown_flag.load(Ordering::SeqCst) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                }
            })
            .map_err(|e| PreviewError::Io {
                message: format!("failed to spawn preview server thread: {e}"),
            })?;

        Ok(Self {
            port,
            shutdown,
            handle: Some(handle),
        })
    }

    /// Returns the ephemeral loopback TCP port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns the base loopback origin URL (`http://127.0.0.1:<port>`).
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Explicitly shuts down the loopback server and joins its thread.
    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PreviewServer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn handle_http_connection(
    stream: &mut TcpStream,
    static_files: &BTreeMap<String, Vec<u8>>,
    fixture_routes: &BTreeMap<String, Vec<u8>>,
    csp: &str,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut header_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while header_buf.len() < MAX_HTTP_HEADER_BYTES && !header_buf.ends_with(b"\r\n\r\n") {
        match stream.read_exact(&mut byte) {
            Ok(()) => header_buf.push(byte[0]),
            Err(_) => return,
        }
    }
    if !header_buf.ends_with(b"\r\n\r\n") {
        write_http_response(
            stream,
            "431 Request Header Fields Too Large",
            "text/plain; charset=utf-8",
            csp,
            b"header too large",
            false,
        );
        return;
    }

    let header_text = String::from_utf8_lossy(&header_buf);
    let mut lines = header_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");

    // Drain any declared request body so POST/PUT clients never receive a TCP RST.
    let content_length: usize = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, val)| val.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_HTTP_BODY_BYTES {
        write_http_response(
            stream,
            "413 Payload Too Large",
            "text/plain; charset=utf-8",
            csp,
            b"payload too large",
            false,
        );
        return;
    }
    if content_length > 0 {
        let mut sink = vec![0u8; content_length];
        if stream.read_exact(&mut sink).is_err() {
            return;
        }
    }

    let path = raw_target.split('?').next().unwrap_or("");
    if !path.starts_with('/')
        || path.contains("..")
        || path.contains('\\')
        || path.contains('\0')
        || path.contains("%2e")
        || path.contains("%2E")
    {
        write_http_response(
            stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            csp,
            b"invalid path",
            method == "HEAD",
        );
        return;
    }

    if let Some(body) = fixture_routes.get(path) {
        if matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD") {
            write_http_response(
                stream,
                "200 OK",
                "application/json; charset=utf-8",
                csp,
                body,
                method == "HEAD",
            );
            return;
        }
        write_http_response(
            stream,
            "405 Method Not Allowed",
            "application/json; charset=utf-8",
            csp,
            br#"{"error":"method_not_allowed"}"#,
            false,
        );
        return;
    }

    if matches!(method, "GET" | "HEAD") {
        let rel = path.trim_start_matches('/');
        let rel = if rel.is_empty() { "index.html" } else { rel };
        if let Some(body) = static_files.get(rel) {
            write_http_response(
                stream,
                "200 OK",
                mime_for_path(rel),
                csp,
                body,
                method == "HEAD",
            );
            return;
        }
        // Avoid spurious browser 404 console errors for automatic favicon fetches.
        if rel == "favicon.ico" {
            write_http_response(stream, "204 No Content", "image/x-icon", csp, b"", true);
            return;
        }
    }

    write_http_response(
        stream,
        "404 Not Found",
        "application/json; charset=utf-8",
        csp,
        br#"{"error":"not_found"}"#,
        method == "HEAD",
    );
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    csp: &str,
    body: &[u8],
    head_only: bool,
) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nContent-Security-Policy: {csp}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    if !head_only && !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}

fn mime_for_path(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") || path.ends_with(".mjs") {
        "text/javascript; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if path.ends_with(".wasm") {
        "application/wasm"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        "image/jpeg"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else if path.ends_with(".woff2") {
        "font/woff2"
    } else if path.ends_with(".ttf") {
        "font/ttf"
    } else {
        "application/octet-stream"
    }
}

/// Discovers a locally installed Chromium/Chrome/Edge executable.
pub fn discover_chromium_binary() -> Option<PathBuf> {
    for env_key in ["BROWSER_BIN", "CHROME_BIN", "CHROMIUM_BIN"] {
        if let Some(val) = std::env::var_os(env_key) {
            let p = PathBuf::from(val);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let mut candidates: Vec<PathBuf> = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();

    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        candidates
            .push(PathBuf::from(local_app_data).join(r"Google\Chrome\Application\chrome.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Compiles `req` in-memory and runs an isolated, loopback-only headless
/// Chromium preview against local synthetic fixture data.
pub fn run_synthetic_preview(req: &PreviewRequest) -> Result<PreviewReport, PreviewError> {
    let viewport = validate_viewport(req.viewport)?;
    let interactions = validate_interactions(&req.interactions)?;
    let bundle = compile_preview_bundle(req)?;
    run_synthetic_bundle_preview(&bundle, viewport, &interactions, req.include_dom_summary)
}

/// Runs a pre-compiled in-memory [`PreviewBundle`] in an isolated headless
/// Chromium instance with strict loopback CSP and CDP `Fetch` interception.
///
/// Exposed for internal/integration negative-control testing (e.g., verifying
/// that external fetches, console errors, and uncaught exceptions are captured
/// and blocked) as well as backing [`run_synthetic_preview`].
pub fn run_synthetic_bundle_preview(
    bundle: &PreviewBundle,
    viewport: Viewport,
    interactions: &[PreviewInteraction],
    include_dom_summary: bool,
) -> Result<PreviewReport, PreviewError> {
    let viewport = validate_viewport(Some(viewport))?;
    let interactions = validate_interactions(interactions)?;
    let deadline = Instant::now() + OVERALL_PREVIEW_TIMEOUT;

    let browser_bin = discover_chromium_binary().ok_or_else(|| PreviewError::BrowserUnavailable {
        message: "no Chromium/Chrome/Edge executable found; set BROWSER_BIN to enable synthetic browser preview".into(),
    })?;

    let server = PreviewServer::start(bundle.clone())?;
    let port = server.port();
    let target_url = format!("http://127.0.0.1:{port}/");

    let temp_dir = create_disposable_profile_dir()?;
    let profile_dir = temp_dir.join("profile");
    fs::create_dir_all(&profile_dir).map_err(|e| PreviewError::Io {
        message: format!("failed to create temporary Chromium profile directory: {e}"),
    })?;
    let stderr_path = temp_dir.join("browser.stderr.log");
    let stderr_file = fs::File::create(&stderr_path).map_err(|e| PreviewError::Io {
        message: format!("failed to create temporary browser log: {e}"),
    })?;

    let child = Command::new(&browser_bin)
        .arg(format!(
            "--window-size={},{}",
            viewport.width, viewport.height
        ))
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--disable-client-side-phishing-detection",
            "--disable-domain-reliability",
            "--metrics-recording-only",
            "--mute-audio",
            "--no-proxy-server",
            "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
            "--disk-cache-size=1048576",
            "--media-cache-size=1048576",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .map_err(|e| PreviewError::BrowserLaunchFailed {
            message: format!("failed to spawn {}: {e}", browser_bin.display()),
        })?;

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let mut guard = BrowserGuard {
        child: Some(child),
        active_port_file: active_port_file.clone(),
        temp_dir,
    };

    let mut cdp = connect_page_cdp(&mut guard, &active_port_file, port, deadline)?;

    // Configure viewport and enable security/diagnostic domains BEFORE navigation.
    cdp.call("Runtime.enable", json!({}), deadline)?;
    cdp.call("Log.enable", json!({}), deadline)?;
    cdp.call("Network.enable", json!({ "maxPostDataSize": 0 }), deadline)?;
    cdp.call("Page.enable", json!({}), deadline)?;
    cdp.call(
        "Fetch.enable",
        json!({ "patterns": [{ "urlPattern": "*" }] }),
        deadline,
    )?;
    cdp.call(
        "Emulation.setFocusEmulationEnabled",
        json!({ "enabled": true }),
        deadline,
    )?;
    cdp.call(
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": viewport.width,
            "height": viewport.height,
            "deviceScaleFactor": 1,
            "mobile": false
        }),
        deadline,
    )?;

    // Capture CSP securitypolicyviolation events even when Blink blocks external
    // requests before they reach CDP Fetch.requestPaused.
    cdp.call(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({
            "source": r#"
                document.addEventListener('securitypolicyviolation', (e) => {
                    try {
                        console.info('__WODGET_PREVIEW_SPV__' + (e.blockedURI || ''));
                    } catch (_) {}
                }, true);
            "#
        }),
        deadline,
    )?;

    cdp.call_with_timeout(
        "Page.navigate",
        json!({ "url": target_url }),
        CDP_NAVIGATE_TIMEOUT,
        deadline,
    )?;
    wait_for_app_ready(&mut cdp, &bundle.target, deadline)?;

    // Give initial async microtasks / synthetic fixture queries a brief settle window.
    cdp.pump_events(Duration::from_millis(120), deadline)?;

    // Execute scripted interactions deterministically.
    let mut interaction_results = Vec::with_capacity(interactions.len());
    for (index, step) in interactions.iter().enumerate() {
        check_deadline(deadline, "before interaction")?;
        let outcome = execute_interaction(&mut cdp, index, step, deadline)?;
        interaction_results.push(outcome);
    }

    // Final settle & drain of any events emitted during the last interaction.
    cdp.pump_events(Duration::from_millis(80), deadline)?;

    // Inspect mounted DOM, actors, layout slots, broker/hydration state, and layout warnings.
    let dom_inspection = inspect_page_state(&mut cdp, include_dom_summary, deadline)?;

    // Explicitly close socket before BrowserGuard runs Browser.close + kill + cleanup.
    let collected = cdp.into_collected();
    drop(guard);
    server.stop();

    let mut broker_rejections = collected.broker_rejections;
    for entry in dom_inspection.broker_rejections {
        push_unique_bounded(&mut broker_rejections, entry);
    }

    let ok = dom_inspection.hydration_status != "rejected"
        && dom_inspection.hydration_status != "pending"
        && broker_rejections.is_empty()
        && collected.console_errors.is_empty()
        && collected.uncaught_exceptions.is_empty()
        && collected.blocked_external_requests.is_empty()
        && interaction_results.iter().all(|r| r.ok);

    Ok(PreviewReport {
        ok,
        target: bundle.target.clone(),
        mounted_actors: dom_inspection.mounted_actors,
        layout_slots: dom_inspection.layout_slots,
        hydration_status: dom_inspection.hydration_status,
        broker_rejections,
        console_errors: collected.console_errors,
        uncaught_exceptions: collected.uncaught_exceptions,
        blocked_external_requests: collected.blocked_external_requests,
        layout_warnings: dom_inspection.layout_warnings,
        interaction_results,
        dom_summary: dom_inspection.dom_summary,
    })
}

fn create_disposable_profile_dir() -> Result<PathBuf, PreviewError> {
    let pid = std::process::id();
    let seq = PROFILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("wodget-preview-{pid}-{seq}-{nanos}"));
    fs::create_dir_all(&dir).map_err(|e| PreviewError::Io {
        message: format!(
            "failed to create temporary preview dir {}: {e}",
            dir.display()
        ),
    })?;
    Ok(dir)
}

fn check_deadline(deadline: Instant, context: &str) -> Result<(), PreviewError> {
    if Instant::now() >= deadline {
        return Err(PreviewError::Timeout {
            message: format!("overall preview timeout exceeded ({context})"),
        });
    }
    Ok(())
}

/// Deterministic RAII teardown for the spawned Chromium process and temp profile.
struct BrowserGuard {
    child: Option<Child>,
    active_port_file: PathBuf,
    temp_dir: PathBuf,
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        // 1. Attempt graceful CDP Browser.close (covers relaunched browser processes).
        let _ = send_browser_close(&self.active_port_file);

        // 2. Wait briefly for graceful exit, then force-kill and confirm exit.
        if let Some(mut child) = self.child.take() {
            let start = Instant::now();
            let mut exited = false;
            while start.elapsed() < Duration::from_millis(1500) {
                match child.try_wait() {
                    Ok(Some(_)) => {
                        exited = true;
                        break;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(25)),
                    Err(_) => break,
                }
            }
            if !exited {
                let _ = child.kill();
                let (tx, rx) = std::sync::mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(child.wait());
                });
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        }

        // 3. Remove disposable temp profile directory (retry briefly on Windows file locks).
        for attempt in 0..5 {
            if !self.temp_dir.exists() {
                break;
            }
            if fs::remove_dir_all(&self.temp_dir).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(40 * (attempt + 1)));
        }
    }
}

fn send_browser_close(active_port_file: &Path) -> Result<(), PreviewError> {
    let active = fs::read_to_string(active_port_file).map_err(|e| PreviewError::Io {
        message: format!("read DevToolsActivePort: {e}"),
    })?;
    let mut lines = active.lines();
    let port: u16 = lines
        .next()
        .ok_or_else(|| PreviewError::ProtocolError {
            message: "missing debugger port".into(),
        })?
        .trim()
        .parse()
        .map_err(|_| PreviewError::ProtocolError {
            message: "invalid debugger port".into(),
        })?;
    let path = lines
        .next()
        .ok_or_else(|| PreviewError::ProtocolError {
            message: "missing browser endpoint".into(),
        })?
        .trim();
    if !path.starts_with("/devtools/browser/") {
        return Err(PreviewError::ProtocolError {
            message: "invalid browser endpoint path".into(),
        });
    }
    let mut socket = CdpSocket::connect(&format!("ws://127.0.0.1:{port}{path}"), 0)?;
    let close_deadline = Instant::now() + Duration::from_secs(2);
    let _ = socket.call("Browser.close", json!({}), close_deadline);
    Ok(())
}

fn connect_page_cdp(
    guard: &mut BrowserGuard,
    active_port_file: &Path,
    allowed_port: u16,
    deadline: Instant,
) -> Result<CdpSocket, PreviewError> {
    let startup_deadline = deadline.min(Instant::now() + BROWSER_STARTUP_TIMEOUT);
    loop {
        if Instant::now() >= startup_deadline {
            let stderr =
                fs::read_to_string(guard.temp_dir.join("browser.stderr.log")).unwrap_or_default();
            let snippet: String = stderr.chars().take(400).collect();
            return Err(PreviewError::Timeout {
                message: format!(
                    "timed out waiting for Chromium DevTools endpoint (stderr: {snippet})"
                ),
            });
        }
        if let Some(child) = guard.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            // Chromium on Windows occasionally spawns a child and exits with 0,
            // so only fail immediately on non-zero exit when DevToolsActivePort is absent.
            if !status.success() && !active_port_file.exists() {
                let stderr = fs::read_to_string(guard.temp_dir.join("browser.stderr.log"))
                    .unwrap_or_default();
                let snippet: String = stderr.chars().take(400).collect();
                return Err(PreviewError::BrowserLaunchFailed {
                    message: format!("Chromium exited early with {status} (stderr: {snippet})"),
                });
            }
        }
        if let Ok(active) = fs::read_to_string(active_port_file)
            && let Some(port) = active
                .lines()
                .next()
                .and_then(|s| s.trim().parse::<u16>().ok())
            && let Ok(list) = fetch_cdp_targets(port)
            && let Some(ws_url) = list
                .as_array()
                .and_then(|arr| arr.iter().find(|p| p["type"] == "page"))
                .and_then(|p| p["webSocketDebuggerUrl"].as_str())
            && let Ok(socket) = CdpSocket::connect(ws_url, allowed_port)
        {
            return Ok(socket);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn fetch_cdp_targets(port: u16) -> Result<Value, PreviewError> {
    let mut stream = TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(2),
    )
    .map_err(|e| PreviewError::ProtocolError {
        message: format!("connect CDP /json/list: {e}"),
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    write!(
        stream,
        "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| PreviewError::ProtocolError {
        message: format!("write CDP /json/list: {e}"),
    })?;

    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        stream
            .read_exact(&mut byte)
            .map_err(|e| PreviewError::ProtocolError {
                message: format!("read CDP /json/list header: {e}"),
            })?;
        header.push(byte[0]);
        if header.len() > 8192 {
            return Err(PreviewError::ProtocolError {
                message: "CDP /json/list response headers too large".into(),
            });
        }
    }
    let header_str = String::from_utf8(header).map_err(|_| PreviewError::ProtocolError {
        message: "non-UTF-8 CDP /json/list header".into(),
    })?;
    let length = header_str
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok());

    let body = if let Some(len) = length {
        if len > 1_000_000 {
            return Err(PreviewError::ProtocolError {
                message: "CDP /json/list payload too large".into(),
            });
        }
        let mut buf = vec![0u8; len];
        stream
            .read_exact(&mut buf)
            .map_err(|e| PreviewError::ProtocolError {
                message: format!("read CDP /json/list body: {e}"),
            })?;
        buf
    } else {
        let mut buf = Vec::new();
        stream
            .take(1_000_000)
            .read_to_end(&mut buf)
            .map_err(|e| PreviewError::ProtocolError {
                message: format!("read CDP /json/list body: {e}"),
            })?;
        buf
    };
    serde_json::from_slice(&body).map_err(|e| PreviewError::ProtocolError {
        message: format!("parse CDP /json/list JSON: {e}"),
    })
}

struct CollectedEvents {
    console_errors: Vec<String>,
    uncaught_exceptions: Vec<String>,
    blocked_external_requests: Vec<String>,
    broker_rejections: Vec<String>,
}

struct CdpSocket {
    stream: TcpStream,
    next_id: u64,
    allowed_port: u16,
    ignored_response_ids: HashSet<u64>,
    request_urls: HashMap<String, String>,
    recent_events: VecDeque<String>,
    console_errors: Vec<String>,
    uncaught_exceptions: Vec<String>,
    blocked_external_requests: Vec<String>,
    broker_rejections: Vec<String>,
}

impl CdpSocket {
    fn connect(url: &str, allowed_port: u16) -> Result<Self, PreviewError> {
        let rest =
            url.strip_prefix("ws://127.0.0.1:")
                .ok_or_else(|| PreviewError::ProtocolError {
                    message: format!("refusing non-loopback CDP debugger URL: {url}"),
                })?;
        let (port_str, path) = rest
            .split_once('/')
            .ok_or_else(|| PreviewError::ProtocolError {
                message: "malformed CDP debugger URL".into(),
            })?;
        let port: u16 = port_str.parse().map_err(|_| PreviewError::ProtocolError {
            message: "invalid CDP debugger port".into(),
        })?;
        let mut stream = TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_secs(2),
        )
        .map_err(|e| PreviewError::ProtocolError {
            message: format!("connect CDP WebSocket: {e}"),
        })?;
        let _ = stream.set_read_timeout(Some(CDP_CALL_TIMEOUT));
        let _ = stream.set_write_timeout(Some(CDP_CALL_TIMEOUT));

        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        .map_err(|e| PreviewError::ProtocolError {
            message: format!("write CDP handshake: {e}"),
        })?;

        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream
                .read_exact(&mut byte)
                .map_err(|e| PreviewError::ProtocolError {
                    message: format!("read CDP handshake: {e}"),
                })?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err(PreviewError::ProtocolError {
                    message: "CDP handshake header too large".into(),
                });
            }
        }
        if !header.starts_with(b"HTTP/1.1 101 ") {
            return Err(PreviewError::ProtocolError {
                message: "CDP WebSocket upgrade rejected".into(),
            });
        }

        Ok(Self {
            stream,
            next_id: 0,
            allowed_port,
            ignored_response_ids: HashSet::new(),
            request_urls: HashMap::new(),
            recent_events: VecDeque::with_capacity(16),
            console_errors: Vec::new(),
            uncaught_exceptions: Vec::new(),
            blocked_external_requests: Vec::new(),
            broker_rejections: Vec::new(),
        })
    }

    fn note_event(&mut self, entry: String) {
        if self.recent_events.len() >= 16 {
            self.recent_events.pop_front();
        }
        self.recent_events.push_back(entry);
    }

    fn recent_trace(&self) -> String {
        self.recent_events
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn into_collected(self) -> CollectedEvents {
        CollectedEvents {
            console_errors: self.console_errors,
            uncaught_exceptions: self.uncaught_exceptions,
            blocked_external_requests: self.blocked_external_requests,
            broker_rejections: self.broker_rejections,
        }
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), PreviewError> {
        let mut header = Vec::with_capacity(14);
        header.push(0x80 | (opcode & 0x0f));
        if payload.len() < 126 {
            header.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 65535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream
            .write_all(&header)
            .map_err(|e| PreviewError::ProtocolError {
                message: format!("write CDP frame header: {e}"),
            })?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream
            .write_all(&masked)
            .map_err(|e| PreviewError::ProtocolError {
                message: format!("write CDP frame payload: {e}"),
            })?;
        Ok(())
    }

    fn send_fire_and_forget(&mut self, method: &str, params: Value) -> Result<(), PreviewError> {
        self.next_id += 1;
        let id = self.next_id;
        self.ignored_response_ids.insert(id);
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "method": method,
            "params": params
        }))
        .map_err(|e| PreviewError::ProtocolError {
            message: format!("serialize CDP {method}: {e}"),
        })?;
        self.send_frame(0x1, &payload)
    }

    /// Reads one complete JSON WebSocket message. If `poll_timeout` is `Some`,
    /// returns `Ok(None)` when no frame begins before that short timeout.
    fn receive_message(
        &mut self,
        poll_timeout: Option<Duration>,
    ) -> Result<Option<Value>, PreviewError> {
        let mut message = Vec::new();
        loop {
            let mut first = [0u8; 1];
            if message.is_empty()
                && let Some(t) = poll_timeout
            {
                let _ = self.stream.set_read_timeout(Some(t));
                match self.stream.read_exact(&mut first) {
                    Ok(()) => {
                        let _ = self.stream.set_read_timeout(Some(CDP_CALL_TIMEOUT));
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                        let _ = self.stream.set_read_timeout(Some(CDP_CALL_TIMEOUT));
                        return Ok(None);
                    }
                    Err(e) => {
                        let _ = self.stream.set_read_timeout(Some(CDP_CALL_TIMEOUT));
                        return Err(PreviewError::ProtocolError {
                            message: format!("read CDP frame: {e}"),
                        });
                    }
                }
            } else {
                self.stream
                    .read_exact(&mut first)
                    .map_err(|e| match e.kind() {
                        ErrorKind::WouldBlock | ErrorKind::TimedOut => PreviewError::Timeout {
                            message: "CDP call timed out waiting for browser response".into(),
                        },
                        _ => PreviewError::ProtocolError {
                            message: format!("read CDP frame: {e}"),
                        },
                    })?;
            }

            let mut second = [0u8; 1];
            self.stream
                .read_exact(&mut second)
                .map_err(|e| PreviewError::ProtocolError {
                    message: format!("read CDP frame length byte: {e}"),
                })?;

            let mut length = (second[0] & 0x7f) as u64;
            if length == 126 {
                let mut b = [0u8; 2];
                self.stream
                    .read_exact(&mut b)
                    .map_err(|e| PreviewError::ProtocolError {
                        message: format!("read CDP 16-bit length: {e}"),
                    })?;
                length = u16::from_be_bytes(b) as u64;
            } else if length == 127 {
                let mut b = [0u8; 8];
                self.stream
                    .read_exact(&mut b)
                    .map_err(|e| PreviewError::ProtocolError {
                        message: format!("read CDP 64-bit length: {e}"),
                    })?;
                length = u64::from_be_bytes(b);
            }
            if length > MAX_CDP_MESSAGE_BYTES as u64 || (second[0] & 0x80) != 0 {
                return Err(PreviewError::ProtocolError {
                    message: format!("invalid CDP frame header (length={length})"),
                });
            }
            let mut body = vec![0u8; length as usize];
            self.stream
                .read_exact(&mut body)
                .map_err(|e| PreviewError::ProtocolError {
                    message: format!("read CDP frame body: {e}"),
                })?;

            let opcode = first[0] & 0x0f;
            let fin = (first[0] & 0x80) != 0;
            match opcode {
                0x8 => {
                    return Err(PreviewError::ProtocolError {
                        message: "CDP WebSocket closed by browser".into(),
                    });
                }
                0x9 => {
                    // Reply to Ping with Pong.
                    let _ = self.send_frame(0xA, &body);
                    continue;
                }
                0x0 | 0x1 => {
                    message.extend_from_slice(&body);
                    if message.len() > MAX_CDP_MESSAGE_BYTES {
                        return Err(PreviewError::ProtocolError {
                            message: "CDP message exceeded size limit".into(),
                        });
                    }
                    if fin {
                        let parsed = serde_json::from_slice(&message).map_err(|e| {
                            PreviewError::ProtocolError {
                                message: format!("parse CDP JSON message: {e}"),
                            }
                        })?;
                        return Ok(Some(parsed));
                    }
                }
                _ => continue,
            }
        }
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, PreviewError> {
        self.call_with_timeout(method, params, CDP_CALL_TIMEOUT, deadline)
    }

    fn call_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        call_timeout: Duration,
        deadline: Instant,
    ) -> Result<Value, PreviewError> {
        check_deadline(deadline, method)?;
        self.next_id += 1;
        let id = self.next_id;
        let payload = serde_json::to_vec(&json!({
            "id": id,
            "method": method,
            "params": params
        }))
        .map_err(|e| PreviewError::ProtocolError {
            message: format!("serialize CDP {method}: {e}"),
        })?;
        self.send_frame(0x1, &payload)?;

        let call_deadline = deadline.min(Instant::now() + call_timeout);
        loop {
            let now = Instant::now();
            if now >= call_deadline {
                return Err(PreviewError::Timeout {
                    message: format!("CDP {method} timed out (recent: [{}])", self.recent_trace()),
                });
            }
            let remaining = call_deadline.saturating_duration_since(now);
            let _ = self
                .stream
                .set_read_timeout(Some(remaining.min(call_timeout)));
            let Some(msg) = self.receive_message(None).map_err(|e| match e {
                PreviewError::Timeout { .. } => PreviewError::Timeout {
                    message: format!(
                        "CDP {method} timed out waiting for browser response (recent: [{}])",
                        self.recent_trace()
                    ),
                },
                other => other,
            })?
            else {
                continue;
            };
            if let Some(resp_id) = msg["id"].as_u64() {
                if self.ignored_response_ids.remove(&resp_id) {
                    if !msg["error"].is_null() {
                        self.note_event(format!("bg_err#{resp_id}:{}", msg["error"]));
                    }
                    continue;
                }
                if resp_id == id {
                    if !msg["error"].is_null() {
                        return Err(PreviewError::ProtocolError {
                            message: format!("CDP {method} error: {}", msg["error"]),
                        });
                    }
                    return Ok(msg["result"].clone());
                }
                continue;
            }
            self.handle_event(&msg)?;
        }
    }

    fn pump_events(&mut self, duration: Duration, deadline: Instant) -> Result<(), PreviewError> {
        let end = deadline.min(Instant::now() + duration);
        while Instant::now() < end {
            let remaining = end.saturating_duration_since(Instant::now());
            let slice = remaining.min(Duration::from_millis(25));
            if let Some(msg) = self.receive_message(Some(slice))? {
                if let Some(resp_id) = msg["id"].as_u64() {
                    self.ignored_response_ids.remove(&resp_id);
                } else {
                    self.handle_event(&msg)?;
                }
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, msg: &Value) -> Result<(), PreviewError> {
        let Some(method) = msg["method"].as_str() else {
            return Ok(());
        };
        let params = &msg["params"];
        match method {
            "Fetch.requestPaused" => {
                let req_id = params["requestId"].as_str().unwrap_or_default();
                let url = params["request"]["url"].as_str().unwrap_or_default();
                self.note_event(format!("Fetch.requestPaused({url})"));
                if req_id.is_empty() {
                    return Ok(());
                }
                if url == "about:blank" || is_allowed_loopback_url(url, self.allowed_port) {
                    self.send_fire_and_forget(
                        "Fetch.continueRequest",
                        json!({ "requestId": req_id }),
                    )?;
                } else {
                    push_unique_bounded(&mut self.blocked_external_requests, url.to_owned());
                    self.send_fire_and_forget(
                        "Fetch.failRequest",
                        json!({
                            "requestId": req_id,
                            "errorReason": "BlockedByClient"
                        }),
                    )?;
                }
            }
            "Network.requestWillBeSent" => {
                if let (Some(req_id), Some(url)) = (
                    params["requestId"].as_str(),
                    params["request"]["url"].as_str(),
                ) && self.request_urls.len() < 2048
                {
                    self.request_urls.insert(req_id.to_owned(), url.to_owned());
                }
            }
            "Network.loadingFailed" => {
                if let Some(req_id) = params["requestId"].as_str()
                    && let Some(url) = self.request_urls.get(req_id)
                    && url != "about:blank"
                    && !is_allowed_loopback_url(url, self.allowed_port)
                {
                    push_unique_bounded(&mut self.blocked_external_requests, url.clone());
                }
            }
            "Runtime.consoleAPICalled" => {
                let kind = params["type"].as_str().unwrap_or_default();
                let text = format_console_args(params["args"].as_array());
                if kind == "info"
                    && let Some(blocked_uri) = text.strip_prefix("__WODGET_PREVIEW_SPV__")
                {
                    let uri = blocked_uri.trim();
                    if !uri.is_empty()
                        && uri != "inline"
                        && uri != "eval"
                        && !is_allowed_loopback_url(uri, self.allowed_port)
                    {
                        push_unique_bounded(&mut self.blocked_external_requests, uri.to_owned());
                    }
                    return Ok(());
                }
                if kind == "error" && !text.is_empty() {
                    if looks_like_broker_rejection(&text) {
                        push_unique_bounded(&mut self.broker_rejections, text.clone());
                    }
                    push_unique_bounded(&mut self.console_errors, text);
                }
            }
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                let text = details["exception"]["description"]
                    .as_str()
                    .or_else(|| details["text"].as_str())
                    .unwrap_or("Uncaught exception")
                    .trim()
                    .to_owned();
                if !text.is_empty() {
                    if looks_like_broker_rejection(&text) {
                        push_unique_bounded(&mut self.broker_rejections, text.clone());
                    }
                    push_unique_bounded(&mut self.uncaught_exceptions, text);
                }
            }
            "Log.entryAdded" => {
                let entry = &params["entry"];
                let level = entry["level"].as_str().unwrap_or_default();
                let source = entry["source"].as_str().unwrap_or_default();
                let text = entry["text"].as_str().unwrap_or_default().trim();
                let url = entry["url"].as_str().unwrap_or_default().trim();

                if (source == "security" || text.contains("Content Security Policy"))
                    && !url.is_empty()
                    && !is_allowed_loopback_url(url, self.allowed_port)
                {
                    push_unique_bounded(&mut self.blocked_external_requests, url.to_owned());
                }
                if level == "error" && !text.is_empty() {
                    if looks_like_broker_rejection(text) {
                        push_unique_bounded(&mut self.broker_rejections, text.to_owned());
                    }
                    push_unique_bounded(&mut self.console_errors, text.to_owned());
                }
            }
            other => {
                self.note_event(other.to_owned());
            }
        }
        Ok(())
    }
}

fn format_console_args(args: Option<&Vec<Value>>) -> String {
    let Some(args) = args else {
        return String::new();
    };
    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        if let Some(s) = arg["value"].as_str() {
            parts.push(s.to_owned());
        } else if !arg["value"].is_null() {
            parts.push(arg["value"].to_string());
        } else if let Some(desc) = arg["description"].as_str() {
            parts.push(desc.to_owned());
        } else if let Some(kind) = arg["type"].as_str() {
            parts.push(kind.to_owned());
        }
    }
    parts.join(" ")
}

fn looks_like_broker_rejection(text: &str) -> bool {
    const MARKERS: &[&str] = &[
        "dom_broker",
        "HydrationGate",
        "WASM_BROKER_DENIED",
        "WFRM_",
        "CAP_PIN_DENIED",
        "CREDENTIAL_BROKER_REJECTED",
        "CREDENTIAL_UNDECLARED_HEADER",
        "SES_AMBIENT_AUTHORITY",
        "SURFACE_MISSING",
        "SURFACE_NESTING",
        "Startup rejected:",
        "DOM_VOCAB_ABI_MISMATCH",
    ];
    MARKERS.iter().any(|m| text.contains(m))
}

fn push_unique_bounded(list: &mut Vec<String>, item: String) {
    if list.len() >= MAX_DIAGNOSTIC_ENTRIES {
        return;
    }
    let bounded = truncate_dom_summary(&item, MAX_DIAGNOSTIC_STRING_BYTES);
    if !list.iter().any(|existing| existing == &bounded) {
        list.push(bounded);
    }
}

fn is_transient_navigation_error(err: &PreviewError) -> bool {
    let PreviewError::ProtocolError { message } = err else {
        return false;
    };
    message.contains("Inspected target navigated or closed")
        || message.contains("Cannot find context with specified id")
        || message.contains("Execution context was destroyed")
}

fn wait_for_app_ready(
    cdp: &mut CdpSocket,
    target: &str,
    deadline: Instant,
) -> Result<(), PreviewError> {
    let ready_deadline = deadline.min(Instant::now() + APP_READY_TIMEOUT);
    let mut complete_since: Option<Instant> = None;

    while Instant::now() < ready_deadline {
        let eval = cdp.call(
            "Runtime.evaluate",
            json!({
                "expression": r#"(() => ({
                    href: String(location.href || ''),
                    readyState: document.readyState,
                    webReady: document.documentElement?.dataset?.ready || '',
                    actorCount: document.querySelectorAll('[data-compartment], [data-actor-root], [data-ifc-actor]').length
                }))()"#,
                "returnByValue": true
            }),
            deadline,
        );
        match eval {
            Ok(res) => {
                let val = &res["result"]["value"];
                let href = val["href"].as_str().unwrap_or_default();
                let ready_state = val["readyState"].as_str().unwrap_or_default();
                let web_ready = val["webReady"].as_str().unwrap_or_default();
                let actor_count = val["actorCount"].as_u64().unwrap_or(0);

                if href.starts_with("http://127.0.0.1:") && ready_state == "complete" {
                    if target == "web" && (web_ready == "true" || web_ready == "false") {
                        return Ok(());
                    }
                    if actor_count > 0 {
                        return Ok(());
                    }
                    // Allow synthetic non-Wodget bundles (negative controls) or
                    // apps with zero DOM actors to settle cleanly once loaded.
                    let since = *complete_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(350) {
                        return Ok(());
                    }
                }
            }
            Err(err) if is_transient_navigation_error(&err) => {}
            Err(err) => return Err(err),
        }
        cdp.pump_events(Duration::from_millis(25), deadline)?;
    }

    Err(PreviewError::Timeout {
        message: "timed out waiting for preview document to become ready".into(),
    })
}

fn execute_interaction(
    cdp: &mut CdpSocket,
    index: usize,
    step: &PreviewInteraction,
    deadline: Instant,
) -> Result<InteractionOutcome, PreviewError> {
    match step {
        PreviewInteraction::WaitMs { ms } => {
            cdp.pump_events(Duration::from_millis(*ms), deadline)?;
            Ok(InteractionOutcome {
                index,
                kind: "wait_ms".into(),
                selector: None,
                ok: true,
                detail: Some(format!("waited {ms}ms")),
            })
        }
        PreviewInteraction::Click { selector } => {
            let sel_json = serde_json::to_string(selector).expect("string JSON serialization");
            let expr = format!(
                r#"(() => {{
                    const el = document.querySelector({sel_json});
                    if (!el) return {{ ok: false, detail: 'element not found' }};
                    if (typeof el.scrollIntoView === 'function') el.scrollIntoView({{ block: 'center', inline: 'center' }});
                    if (typeof el.focus === 'function') el.focus();
                    if (typeof el.click === 'function') el.click();
                    else el.dispatchEvent(new MouseEvent('click', {{ bubbles: true, cancelable: true }}));
                    return {{ ok: true, detail: null }};
                }})()"#
            );
            let res = cdp.call(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
                deadline,
            )?;
            cdp.pump_events(Duration::from_millis(35), deadline)?;
            let val = &res["result"]["value"];
            Ok(InteractionOutcome {
                index,
                kind: "click".into(),
                selector: Some(selector.clone()),
                ok: val["ok"].as_bool().unwrap_or(false),
                detail: val["detail"].as_str().map(str::to_owned),
            })
        }
        PreviewInteraction::Input { selector, value } => {
            let sel_json = serde_json::to_string(selector).expect("string JSON serialization");
            let val_json = serde_json::to_string(value).expect("string JSON serialization");
            let expr = format!(
                r#"(() => {{
                    const el = document.querySelector({sel_json});
                    if (!el) return {{ ok: false, detail: 'element not found' }};
                    const tag = (el.tagName || '').toUpperCase();
                    if (tag !== 'INPUT' && tag !== 'TEXTAREA' && !el.isContentEditable) {{
                        return {{ ok: false, detail: 'element is not an input or textarea' }};
                    }}
                    if (typeof el.focus === 'function') el.focus();
                    if (tag === 'INPUT' || tag === 'TEXTAREA') {{
                        el.value = {val_json};
                    }} else {{
                        el.textContent = {val_json};
                    }}
                    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                    return {{ ok: true, detail: null }};
                }})()"#
            );
            let res = cdp.call(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
                deadline,
            )?;
            cdp.pump_events(Duration::from_millis(35), deadline)?;
            let val = &res["result"]["value"];
            Ok(InteractionOutcome {
                index,
                kind: "input".into(),
                selector: Some(selector.clone()),
                ok: val["ok"].as_bool().unwrap_or(false),
                detail: val["detail"].as_str().map(str::to_owned),
            })
        }
        PreviewInteraction::Select { selector, value } => {
            let sel_json = serde_json::to_string(selector).expect("string JSON serialization");
            let val_json = serde_json::to_string(value).expect("string JSON serialization");
            let expr = format!(
                r#"(() => {{
                    const el = document.querySelector({sel_json});
                    if (!el) return {{ ok: false, detail: 'element not found' }};
                    if ((el.tagName || '').toUpperCase() !== 'SELECT') {{
                        return {{ ok: false, detail: 'element is not a <select>' }};
                    }}
                    const target = {val_json};
                    const hasOption = Array.from(el.options || []).some(o => o.value === target);
                    if (!hasOption) return {{ ok: false, detail: 'option value not found' }};
                    if (typeof el.focus === 'function') el.focus();
                    el.value = target;
                    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                    return {{ ok: true, detail: null }};
                }})()"#
            );
            let res = cdp.call(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
                deadline,
            )?;
            cdp.pump_events(Duration::from_millis(35), deadline)?;
            let val = &res["result"]["value"];
            Ok(InteractionOutcome {
                index,
                kind: "select".into(),
                selector: Some(selector.clone()),
                ok: val["ok"].as_bool().unwrap_or(false),
                detail: val["detail"].as_str().map(str::to_owned),
            })
        }
    }
}

struct DomInspection {
    mounted_actors: Vec<String>,
    layout_slots: Vec<String>,
    hydration_status: String,
    broker_rejections: Vec<String>,
    layout_warnings: Vec<String>,
    dom_summary: Option<String>,
}

fn inspect_page_state(
    cdp: &mut CdpSocket,
    include_dom_summary: bool,
    deadline: Instant,
) -> Result<DomInspection, PreviewError> {
    let include_flag = if include_dom_summary { "true" } else { "false" };
    let expr = format!(
        r#"(() => {{
            const actors = new Set();
            for (const el of document.querySelectorAll('[data-compartment]')) {{
                const name = el.getAttribute('data-compartment');
                if (name) actors.add(name);
            }}
            for (const el of document.querySelectorAll('[data-actor-root]')) {{
                const name = el.getAttribute('data-actor-root');
                if (name) actors.add(name);
            }}
            for (const el of document.querySelectorAll('[data-ifc-actor]')) {{
                const name = el.getAttribute('data-ifc-actor');
                if (name) actors.add(name);
            }}

            const slots = new Set();
            for (const el of document.querySelectorAll('[data-wodget-slot]')) {{
                const name = el.getAttribute('data-wodget-slot');
                if (name) slots.add(name);
            }}
            for (const el of document.querySelectorAll('[data-wodget-surface]')) {{
                const name = el.getAttribute('data-wodget-surface');
                if (name) slots.add(name);
            }}

            const brokerRejections = [];
            const seenRej = new Set();
            const addRej = (msg) => {{
                const s = String(msg || '').trim();
                if (s && !seenRej.has(s) && brokerRejections.length < 64) {{
                    seenRej.add(s);
                    brokerRejections.push(s);
                }}
            }};
            for (const el of document.querySelectorAll('[data-runtime-error]')) {{
                const code = el.getAttribute('data-runtime-error') || '';
                const actor = el.getAttribute('data-compartment') || el.getAttribute('data-actor-root') || 'actor';
                if (code) addRej(actor + ': ' + code);
            }}
            for (const el of document.querySelectorAll('[data-session-status]')) {{
                const text = (el.textContent || '').trim();
                if (text && (!el.hidden || text.includes('Rejected') || text.includes('rejected'))) {{
                    addRej(text);
                }}
            }}
            for (const el of document.querySelectorAll('[data-runtime-status]')) {{
                const text = (el.textContent || '').trim();
                if (text.startsWith('Rejected:')) addRej(text);
            }}

            const readyFlag = document.documentElement?.dataset?.ready || '';
            const hydrationAttr = document.documentElement?.dataset?.wodgetHydration || '';
            let hydrationStatus = 'pending';
            if (readyFlag === 'false' || brokerRejections.some(r => r.includes('Startup rejected:'))) {{
                hydrationStatus = 'rejected';
            }} else if (hydrationAttr) {{
                hydrationStatus = hydrationAttr;
            }} else if (readyFlag === 'true' || actors.size > 0) {{
                hydrationStatus = document.querySelector('[data-wodget-cid]') ? 'hydrated' : 'mounted';
            }} else if (document.readyState === 'complete') {{
                hydrationStatus = 'loaded';
            }}

            const layoutWarnings = [];
            const addWarn = (w) => {{
                if (layoutWarnings.length < 32 && !layoutWarnings.includes(w)) layoutWarnings.push(w);
            }};
            const docEl = document.documentElement;
            if (docEl && docEl.scrollWidth > window.innerWidth + 1) {{
                addWarn('horizontal overflow: document scrollWidth ' + docEl.scrollWidth + 'px exceeds viewport width ' + window.innerWidth + 'px');
            }}
            for (const el of document.querySelectorAll('[data-compartment], [data-actor-root]')) {{
                const style = window.getComputedStyle(el);
                if (style.display === 'none' || style.display === 'contents' || el.hidden) continue;
                const rect = el.getBoundingClientRect();
                const name = el.getAttribute('data-compartment') || el.getAttribute('data-actor-root') || 'actor';
                if (rect.width <= 0 || rect.height <= 0) {{
                    addWarn('zero-size actor container: ' + name + ' (' + Math.round(rect.width) + 'x' + Math.round(rect.height) + ')');
                }}
                if (rect.right > window.innerWidth + 2 || rect.left < -2) {{
                    addWarn('actor container overflows viewport horizontally: ' + name);
                }}
            }}
            for (const el of document.querySelectorAll('button, input, select, textarea, a')) {{
                const style = window.getComputedStyle(el);
                if (style.display === 'none' || style.visibility === 'hidden' || el.hidden) continue;
                if ((style.overflowX === 'hidden' || style.overflow === 'hidden') && el.scrollWidth > el.clientWidth + 2 && el.clientWidth > 0) {{
                    const tag = (el.tagName || '').toLowerCase();
                    const cls = el.className && typeof el.className === 'string' ? '.' + el.className.trim().split(/\s+/)[0] : '';
                    addWarn('horizontally clipped control: ' + tag + cls);
                }}
            }}

            const domSummary = {include_flag}
                ? (document.body ? document.body.innerHTML : (document.documentElement ? document.documentElement.outerHTML : ''))
                : null;

            return {{
                mountedActors: Array.from(actors),
                layoutSlots: Array.from(slots),
                hydrationStatus,
                brokerRejections,
                layoutWarnings,
                domSummary
            }};
        }})()"#
    );

    let res = cdp.call(
        "Runtime.evaluate",
        json!({ "expression": expr, "returnByValue": true }),
        deadline,
    )?;
    let val = &res["result"]["value"];

    let extract_vec = |field: &str| -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        if let Some(arr) = val[field].as_array() {
            for item in arr {
                if let Some(s) = item.as_str()
                    && seen.insert(s.to_owned())
                {
                    out.push(truncate_dom_summary(s, MAX_DIAGNOSTIC_STRING_BYTES));
                }
            }
        }
        out
    };

    let dom_summary = if include_dom_summary {
        val["domSummary"]
            .as_str()
            .map(|s| truncate_dom_summary(s, MAX_DOM_SUMMARY_BYTES))
    } else {
        None
    };

    Ok(DomInspection {
        mounted_actors: extract_vec("mountedActors"),
        layout_slots: extract_vec("layoutSlots"),
        hydration_status: val["hydrationStatus"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned(),
        broker_rejections: extract_vec("brokerRejections"),
        layout_warnings: extract_vec("layoutWarnings"),
        dom_summary,
    })
}
