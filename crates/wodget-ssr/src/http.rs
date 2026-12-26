//! Loopback HTTP/1.1 chunked HTML streaming server (`Transfer-Encoding: chunked`)
//! for Wodget SSR bundles.
//!
//! Serves:
//! - `/` and matched `manifest.navigation_routes`: streams HTML via [`stream_page`]
//!   with `Transfer-Encoding: chunked`, `Cache-Control: private, no-store`, and
//!   strict validated `Content-Security-Policy`.
//! - Static bundle files (`/dom-shell.mjs`, `/stream-swap.mjs`, `/app.wir`,
//!   `/app.css`, `/manifest.json`, safe root `/*.wasm` as `application/wasm`,
//!   and manifest-declared assets).
//! - Optional synthetic `Fixture` API (`/api/*` and `/demo-api/*`, including
//!   `__slow__` artificial latency) or a custom [`HttpApiHandler`], with an
//!   atomic request counter for zero-double-fetch verification.

use crate::{
    capabilities::SsrCapabilityRegistry,
    engine::{InProcessActorEngine, InProcessBrokerEngine},
    host::{SsrCredentialMode, SsrHostContext, SsrPageOptions, SsrResourceAdmission},
    stream::{
        MAX_SSR_DEADLINE_MS, SsrBundle, SsrRequest, clean_rel_ref, resolve_page_csp,
        safe_root_wasm_filename, stream_page, validate_bundle_actor_module_binaries,
        validate_manifest_actor_modules, validate_manifest_layout_and_surfaces,
        validate_manifest_portable_paths,
    },
    transport::{DeferringSsrTransport, FixtureSsrTransport, SsrTransport},
};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use wodget::{
    fixture::Fixture, providers::wire_fixture::Store as WireFixtureStore, wasm::ActorIsolationMode,
    web::ApplicationBase,
};

/// HTTP/1.1 `Transfer-Encoding: chunked` framing writer.
///
/// Each non-empty [`Write::write`] emits one framed chunk `{hex_len}\r\n{bytes}\r\n`.
/// Call [`ChunkedWriter::finish`] to emit the terminating `0\r\n\r\n` frame.
pub struct ChunkedWriter<W: Write> {
    inner: W,
    finished: bool,
}

impl<W: Write> ChunkedWriter<W> {
    /// Wraps `inner` in a chunked transfer-encoding framing writer.
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            finished: false,
        }
    }

    /// Emits the terminating `0\r\n\r\n` chunk, flushes `inner`, and returns it.
    pub fn finish(mut self) -> io::Result<W> {
        if !self.finished {
            self.inner.write_all(b"0\r\n\r\n")?;
            self.inner.flush()?;
            self.finished = true;
        }
        Ok(self.inner)
    }
}

impl<W: Write> Write for ChunkedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        write!(self.inner, "{:x}\r\n", buf.len())?;
        self.inner.write_all(buf)?;
        self.inner.write_all(b"\r\n")?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn is_safe_http_field(s: &str) -> bool {
    !s.is_empty() && !s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

struct LazyChunkedWriter<'a, W: Write> {
    inner: &'a mut W,
    csp: &'a str,
    headers_sent: bool,
    finished: bool,
}

impl<'a, W: Write> LazyChunkedWriter<'a, W> {
    fn new(inner: &'a mut W, csp: &'a str) -> Self {
        Self {
            inner,
            csp,
            headers_sent: false,
            finished: false,
        }
    }

    fn headers_sent(&self) -> bool {
        self.headers_sent
    }

    fn finish(mut self) -> io::Result<()> {
        if self.headers_sent && !self.finished {
            self.inner.write_all(b"0\r\n\r\n")?;
            self.inner.flush()?;
            self.finished = true;
        }
        Ok(())
    }
}

impl<W: Write> Write for LazyChunkedWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.headers_sent {
            if !is_safe_http_field(self.csp) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Content-Security-Policy header",
                ));
            }
            write!(
                self.inner,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nTransfer-Encoding: chunked\r\nCache-Control: private, no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                self.csp
            )?;
            self.headers_sent = true;
        }
        write!(self.inner, "{:x}\r\n", buf.len())?;
        self.inner.write_all(buf)?;
        self.inner.write_all(b"\r\n")?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.headers_sent {
            self.inner.flush()
        } else {
            Ok(())
        }
    }
}

/// Response returned by an [`HttpApiHandler`].
#[derive(Clone, Debug)]
pub struct ApiResponse {
    pub status: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl ApiResponse {
    pub fn json_ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: "200 OK".to_owned(),
            content_type: "application/json".to_owned(),
            body: body.into(),
        }
    }

    pub fn json_status(status: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: status.into(),
            content_type: "application/json".to_owned(),
            body: body.into(),
        }
    }
}

/// Optional HTTP API handler served alongside the SSR bundle (e.g., synthetic
/// local-only fixture or test backend).
pub trait HttpApiHandler: Send + Sync {
    /// Handles an incoming API request, returning `Some(ApiResponse)` if this
    /// handler owns `path`, or `None` to fall through to static/document routing.
    fn handle(&self, method: &str, path: &str, query: &str, body: &[u8]) -> Option<ApiResponse>;
}

/// Built-in synthetic local-only HTTP API handler backed by `Fixture` and
/// `WireFixtureStore`, matching `src/server.rs` fixture routes.
pub struct FixtureApiHandler {
    fixture: Arc<Mutex<Fixture>>,
    wire: Arc<Mutex<WireFixtureStore>>,
    request_count: Arc<AtomicUsize>,
}

impl FixtureApiHandler {
    /// Creates a new fixture HTTP API handler sharing state and counter with
    /// a [`FixtureSsrTransport`].
    pub fn from_transport(transport: &FixtureSsrTransport) -> Self {
        Self {
            fixture: transport.fixture(),
            wire: transport.wire(),
            request_count: transport.counter(),
        }
    }

    /// Creates a standalone fixture HTTP API handler with fresh stores.
    pub fn new(
        fixture: Arc<Mutex<Fixture>>,
        wire: Arc<Mutex<WireFixtureStore>>,
        request_count: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            fixture,
            wire,
            request_count,
        }
    }

    /// Returns total API requests handled across both SSR transport and HTTP.
    pub fn request_count(&self) -> usize {
        self.request_count.load(Ordering::SeqCst)
    }
}

impl HttpApiHandler for FixtureApiHandler {
    fn handle(&self, method: &str, path: &str, query: &str, body: &[u8]) -> Option<ApiResponse> {
        if path.starts_with("/api/") {
            self.request_count.fetch_add(1, Ordering::SeqCst);
            let is_write = method == "PATCH"
                || method == "DELETE"
                || (method == "POST" && path.ends_with("/restore"));
            if !is_write {
                if method != "GET" {
                    return Some(ApiResponse::json_status(
                        "405 Method Not Allowed",
                        b"{}".to_vec(),
                    ));
                }
                let Ok(store) = self.wire.lock() else {
                    return Some(ApiResponse::json_status(
                        "500 Internal Server Error",
                        b"{}".to_vec(),
                    ));
                };
                return Some(match store.get(path, query) {
                    Ok(resp) => ApiResponse::json_ok(resp.into_bytes()),
                    Err(code) => {
                        ApiResponse::json_status(format!("{code} Fixture Error"), b"{}".to_vec())
                    }
                });
            }
            let Ok(mut store) = self.wire.lock() else {
                return Some(ApiResponse::json_status(
                    "500 Internal Server Error",
                    b"{}".to_vec(),
                ));
            };
            return Some(match store.invoke(method, path, body) {
                Ok(resp) => {
                    let status = if method == "DELETE" {
                        "204 No Content".to_owned()
                    } else {
                        "200 OK".to_owned()
                    };
                    ApiResponse::json_status(status, resp.into_bytes())
                }
                Err(code) => ApiResponse::json_status(format!("{code} Fixture Error"), Vec::new()),
            });
        }

        if method == "POST" && path.starts_with("/demo-api/") {
            self.request_count.fetch_add(1, Ordering::SeqCst);
            if body.windows(8).any(|w| w == b"__slow__") {
                thread::sleep(Duration::from_millis(250));
            }
            let Ok(mut store) = self.fixture.lock() else {
                return Some(ApiResponse::json_status(
                    "500 Internal Server Error",
                    b"{}".to_vec(),
                ));
            };
            return Some(match store.call(path, body) {
                Ok(value) => ApiResponse::json_ok(value.to_string().into_bytes()),
                Err(code) => {
                    ApiResponse::json_status(format!("{code} Fixture Error"), b"{}".to_vec())
                }
            });
        }

        None
    }
}

/// Optional per-request host context builder invoked on document requests.
pub type HostContextFactory = Arc<dyn Fn(&str, &str) -> Option<SsrHostContext> + Send + Sync>;

/// Configuration for [`spawn_ssr_server`] / [`RunningSsrServer`].
pub struct SsrServerOptions {
    /// Wall-clock SSR query deadline in milliseconds (default `250`).
    pub deadline_ms: u64,
    /// Read-only SSR query transport used during HTML streaming.
    pub transport: Arc<dyn SsrTransport>,
    /// Optional HTTP API handler (e.g., synthetic fixture or test backend).
    pub api_handler: Option<Arc<dyn HttpApiHandler>>,
    /// Optional host context factory `(path, query) -> Option<SsrHostContext>`.
    pub host_context_factory: Option<HostContextFactory>,
    /// Optional registry of host-supplied `trusted_host` and `confined_wasm`
    /// SSR capabilities attached to every streamed document request.
    pub capabilities: Option<Arc<SsrCapabilityRegistry>>,
}

impl Default for SsrServerOptions {
    fn default() -> Self {
        Self::static_only(250)
    }
}

impl SsrServerOptions {
    /// Default options that stream the initial HTML shell and defer `OP_QUERY`
    /// effects to browser hydration (no synthetic `"unavailable"` failures).
    pub fn static_only(deadline_ms: u64) -> Self {
        Self {
            deadline_ms,
            transport: Arc::new(DeferringSsrTransport),
            api_handler: None,
            host_context_factory: None,
            capabilities: None,
        }
    }

    /// Options wired to the synthetic local-only `Fixture` (shared between SSR
    /// transport and HTTP `/api/*` + `/demo-api/*` endpoints).
    pub fn with_fixture(deadline_ms: u64) -> (Self, Arc<AtomicUsize>) {
        let fixture_transport = Arc::new(FixtureSsrTransport::new());
        let counter = fixture_transport.counter();
        let api_handler = Arc::new(FixtureApiHandler::from_transport(&fixture_transport));
        let opts = Self {
            deadline_ms,
            transport: fixture_transport,
            api_handler: Some(api_handler),
            host_context_factory: None,
            capabilities: None,
        };
        (opts, counter)
    }

    /// Sets the read-only SSR query transport used during HTML streaming.
    pub fn with_transport(mut self, transport: Arc<dyn SsrTransport>) -> Self {
        self.transport = transport;
        self
    }

    /// Attaches an HTTP API handler served alongside the SSR bundle.
    pub fn with_api_handler(mut self, api_handler: Arc<dyn HttpApiHandler>) -> Self {
        self.api_handler = Some(api_handler);
        self
    }

    /// Attaches a per-request host context factory invoked on document requests.
    pub fn with_host_context_factory(mut self, factory: HostContextFactory) -> Self {
        self.host_context_factory = Some(factory);
        self
    }

    /// Attaches a registry of host-supplied `trusted_host` and `confined_wasm`
    /// SSR capabilities for all streamed document routes.
    pub fn with_capabilities(
        mut self,
        capabilities: impl Into<Arc<SsrCapabilityRegistry>>,
    ) -> Self {
        self.capabilities = Some(capabilities.into());
        self
    }

    /// Converts these options into an [`SsrHttpServerConfig`] with custom
    /// [`SsrPageOptions`] (independent `application_base` / `asset_base`,
    /// `autostart`, `bootstrap_module`, host stylesheets).
    pub fn with_page_options(self, page_options: SsrPageOptions) -> SsrHttpServerConfig {
        SsrHttpServerConfig::from(self).with_page_options(page_options)
    }

    /// Converts these options into an [`SsrHttpServerConfig`] with a custom
    /// [`SsrCredentialMode`].
    pub fn with_credential_mode(self, mode: SsrCredentialMode) -> SsrHttpServerConfig {
        SsrHttpServerConfig::from(self).with_credential_mode(mode)
    }

    /// Converts these options into an [`SsrHttpServerConfig`] with custom
    /// [`SsrResourceAdmission`] limits.
    pub fn with_resource_admission(self, admission: SsrResourceAdmission) -> SsrHttpServerConfig {
        SsrHttpServerConfig::from(self).with_resource_admission(admission)
    }
}

/// Extended HTTP server configuration wrapping [`SsrServerOptions`] with
/// embedded host page options, credential mode, and resource admission.
pub struct SsrHttpServerConfig {
    pub server: SsrServerOptions,
    pub page_options: SsrPageOptions,
    pub credential_mode: SsrCredentialMode,
    pub resource_admission: SsrResourceAdmission,
}

impl Default for SsrHttpServerConfig {
    fn default() -> Self {
        Self::from(SsrServerOptions::default())
    }
}

impl From<SsrServerOptions> for SsrHttpServerConfig {
    fn from(server: SsrServerOptions) -> Self {
        Self {
            server,
            page_options: SsrPageOptions::default(),
            credential_mode: SsrCredentialMode::None,
            resource_admission: SsrResourceAdmission::default(),
        }
    }
}

impl SsrHttpServerConfig {
    pub fn with_transport(mut self, transport: Arc<dyn SsrTransport>) -> Self {
        self.server = self.server.with_transport(transport);
        self
    }

    pub fn with_api_handler(mut self, api_handler: Arc<dyn HttpApiHandler>) -> Self {
        self.server = self.server.with_api_handler(api_handler);
        self
    }

    pub fn with_host_context_factory(mut self, factory: HostContextFactory) -> Self {
        self.server = self.server.with_host_context_factory(factory);
        self
    }

    pub fn with_capabilities(
        mut self,
        capabilities: impl Into<Arc<SsrCapabilityRegistry>>,
    ) -> Self {
        self.server = self.server.with_capabilities(capabilities);
        self
    }

    pub fn with_page_options(mut self, page_options: SsrPageOptions) -> Self {
        self.page_options = page_options;
        self
    }

    pub fn with_credential_mode(mut self, credential_mode: SsrCredentialMode) -> Self {
        self.credential_mode = credential_mode;
        self
    }

    pub fn with_resource_admission(mut self, resource_admission: SsrResourceAdmission) -> Self {
        self.resource_admission = resource_admission;
        self
    }
}

struct ServerState {
    bundle: Arc<SsrBundle>,
    base: ApplicationBase,
    asset_base: Option<ApplicationBase>,
    serve_statics_under_base: bool,
    resolved_csp: String,
    port: u16,
    deadline_ms: u64,
    transport: Arc<dyn SsrTransport>,
    api_handler: Option<Arc<dyn HttpApiHandler>>,
    host_context_factory: Option<HostContextFactory>,
    capabilities: Option<Arc<SsrCapabilityRegistry>>,
    page_options: SsrPageOptions,
    credential_mode: SsrCredentialMode,
    resource_admission: SsrResourceAdmission,
    requested_paths: Option<Arc<Mutex<Vec<String>>>>,
}

/// Handle to a background loopback SSR server started via [`spawn_ssr_server`].
pub struct RunningSsrServer {
    port: u16,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    requested_paths: Arc<Mutex<Vec<String>>>,
}

impl RunningSsrServer {
    /// Returns the bound loopback TCP port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns the canonical loopback origin (`http://127.0.0.1:{port}`).
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Returns a snapshot of every HTTP request path received by this server
    /// (ordered chronologically, e.g. `["/", "/manifest.json", "/actor-0.wir"]`).
    pub fn requested_paths(&self) -> Vec<String> {
        match self.requested_paths.lock() {
            Ok(g) => g.clone(),
            Err(e) => e.into_inner().clone(),
        }
    }

    /// Signals the accept loop to stop and joins its thread.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RunningSsrServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn build_server_state(
    bundle: Arc<SsrBundle>,
    port: u16,
    config: SsrHttpServerConfig,
    requested_paths: Option<Arc<Mutex<Vec<String>>>>,
) -> io::Result<Arc<ServerState>> {
    bundle.validate_http_runnable()?;
    validate_manifest_portable_paths(&bundle.manifest)?;
    validate_manifest_layout_and_surfaces(&bundle.manifest)?;
    validate_manifest_actor_modules(&bundle.manifest)?;
    validate_bundle_actor_module_binaries(&bundle)?;
    let resolved_page = config
        .page_options
        .resolve(&bundle.manifest.base_path, &bundle.manifest.origins)?;
    let resolved_csp = resolve_page_csp(&bundle, &resolved_page)?;
    let base = ApplicationBase::parse(&resolved_page.application_base).map_err(io::Error::other)?;
    let serve_statics_under_base = resolved_page.asset_base == resolved_page.application_base;
    let asset_base = if !serve_statics_under_base && resolved_page.asset_base.starts_with('/') {
        Some(ApplicationBase::parse(&resolved_page.asset_base).map_err(io::Error::other)?)
    } else {
        None
    };
    Ok(Arc::new(ServerState {
        bundle,
        base,
        asset_base,
        serve_statics_under_base,
        resolved_csp,
        port,
        deadline_ms: config.server.deadline_ms,
        transport: config.server.transport,
        api_handler: config.server.api_handler,
        host_context_factory: config.server.host_context_factory,
        capabilities: config.server.capabilities,
        page_options: config.page_options,
        credential_mode: config.credential_mode,
        resource_admission: config.resource_admission,
        requested_paths,
    }))
}

/// Runs the loopback chunked SSR HTTP server in the foreground until an error
/// occurs (used by the `wodget-ssr serve` CLI).
pub fn serve_blocking(
    bundle: Arc<SsrBundle>,
    listener: TcpListener,
    options: impl Into<SsrHttpServerConfig>,
) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    let state = build_server_state(bundle, port, options.into(), None)?;
    let (tx, rx) = mpsc::sync_channel::<TcpStream>(32);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..8 {
        let rx_worker = Arc::clone(&rx);
        let state_worker = Arc::clone(&state);
        thread::spawn(move || {
            loop {
                let stream = {
                    let Ok(guard) = rx_worker.lock() else {
                        break;
                    };
                    guard.recv()
                };
                match stream {
                    Ok(stream) => {
                        let _ = handle_connection(stream, Arc::clone(&state_worker));
                    }
                    Err(_) => break,
                }
            }
        });
    }
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let _ = tx.try_send(stream);
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
        }
    }
    Ok(())
}

/// Spawns a background loopback chunked SSR HTTP server on `listener` and
/// returns a [`RunningSsrServer`] handle that cleanly stops on drop.
pub fn spawn_ssr_server(
    bundle: Arc<SsrBundle>,
    listener: TcpListener,
    options: impl Into<SsrHttpServerConfig>,
) -> io::Result<RunningSsrServer> {
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let requested_paths = Arc::new(Mutex::new(Vec::new()));
    let state = build_server_state(
        bundle,
        port,
        options.into(),
        Some(Arc::clone(&requested_paths)),
    )?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_accept = Arc::clone(&stop);

    let accept_thread = thread::spawn(move || {
        let (tx, rx) = mpsc::sync_channel::<TcpStream>(32);
        let rx = Arc::new(Mutex::new(rx));
        let mut workers = Vec::new();
        for _ in 0..8 {
            let rx_worker = Arc::clone(&rx);
            let state_worker = Arc::clone(&state);
            workers.push(thread::spawn(move || {
                loop {
                    let stream = {
                        let Ok(guard) = rx_worker.lock() else {
                            break;
                        };
                        guard.recv()
                    };
                    match stream {
                        Ok(stream) => {
                            let _ = handle_connection(stream, Arc::clone(&state_worker));
                        }
                        Err(_) => break,
                    }
                }
            }));
        }
        while !stop_accept.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = tx.try_send(stream);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
            }
        }
        drop(tx);
        for w in workers {
            let _ = w.join();
        }
    });

    Ok(RunningSsrServer {
        port,
        stop,
        accept_thread: Some(accept_thread),
        requested_paths,
    })
}

/// Processes a single raw HTTP/1.1 request from `reader` and writes the full
/// HTTP/1.1 response (including `Transfer-Encoding: chunked` streaming for
/// matched document routes) into `writer`, without opening any OS socket.
pub fn handle_http_bytes<R: Read, W: Write>(
    bundle: Arc<SsrBundle>,
    port: u16,
    options: impl Into<SsrHttpServerConfig>,
    reader: &mut R,
    writer: &mut W,
) -> io::Result<()> {
    let state = build_server_state(bundle, port, options.into(), None)?;
    handle_http_io(reader, writer, &state)
}

fn strip_base_path<'a>(base: &ApplicationBase, path: &'a str) -> Option<&'a str> {
    let base_str = base.as_str();
    if !path.starts_with('/') {
        return None;
    }
    if base_str == "/" {
        return Some(path);
    }
    let trimmed = base_str.trim_end_matches('/');
    if path == trimmed {
        return Some("/");
    }
    path.strip_prefix(trimmed)
        .filter(|rest| rest.starts_with('/'))
}

fn handle_connection(stream: TcpStream, state: Arc<ServerState>) -> io::Result<()> {
    let clamped_ms = state.deadline_ms.min(MAX_SSR_DEADLINE_MS);
    let io_timeout = Duration::from_millis(clamped_ms.saturating_add(5000).max(5000));
    stream.set_read_timeout(Some(io_timeout))?;
    stream.set_write_timeout(Some(io_timeout))?;
    let mut reader = stream.try_clone()?;
    let mut writer = stream;
    handle_http_io(&mut reader, &mut writer, &state)
}

fn request_starts_with_head(header: &[u8]) -> bool {
    header.starts_with(b"HEAD ") || header.starts_with(b"HEAD\t")
}

fn handle_http_io<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    state: &ServerState,
) -> io::Result<()> {
    let mut header = Vec::new();
    let mut buf = [0u8; 1024];
    while !header.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        header.extend_from_slice(&buf[..n]);
        if header.len() > 8192 {
            return send_response(
                writer,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"Header too large",
                request_starts_with_head(&header),
                None,
                "no-store",
            );
        }
    }

    let end = header.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let Ok(request_head) = std::str::from_utf8(&header[..end]) else {
        return send_response(
            writer,
            "400 Bad Request",
            "text/plain",
            b"Invalid header encoding",
            request_starts_with_head(&header),
            None,
            "no-store",
        );
    };

    let mut lines = request_head.lines();
    let mut parts = lines.next().unwrap_or_default().split_whitespace();
    let method = parts.next().unwrap_or_default();
    let is_head = method == "HEAD";
    let target = parts.next().unwrap_or_default();
    let (raw_path, raw_query) = target.split_once('?').unwrap_or((target, ""));
    if let Some(log) = &state.requested_paths
        && let Ok(mut guard) = log.lock()
        && guard.len() < 4096
    {
        guard.push(raw_path.to_owned());
    }

    let headers: Vec<(String, &str)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim()))
        .collect();

    let hosts: Vec<&str> = headers
        .iter()
        .filter(|(k, _)| k == "host")
        .map(|(_, v)| *v)
        .collect();
    let expected_ip = format!("127.0.0.1:{}", state.port);
    let expected_local = format!("localhost:{}", state.port);
    if hosts.len() != 1 || (hosts[0] != expected_ip && hosts[0] != expected_local) {
        return send_response(
            writer,
            "403 Forbidden",
            "text/plain",
            b"Loopback host required",
            is_head,
            None,
            "no-store",
        );
    }

    // Optional API handler (fixture or test backend)
    if let Some(api_handler) = &state.api_handler {
        let is_body_method = matches!(method, "POST" | "PUT" | "PATCH" | "DELETE");
        let is_api_path = raw_path.starts_with("/api/") || raw_path.starts_with("/demo-api/");
        if is_api_path {
            let mut body = Vec::new();
            if is_body_method {
                let origins: Vec<&str> = headers
                    .iter()
                    .filter(|(k, _)| k == "origin")
                    .map(|(_, v)| *v)
                    .collect();
                let lengths: Vec<&str> = headers
                    .iter()
                    .filter(|(k, _)| k == "content-length")
                    .map(|(_, v)| *v)
                    .collect();
                let expected_origin = format!("http://{}", hosts[0]);
                if origins.len() != 1
                    || origins[0] != expected_origin
                    || headers.iter().any(|(k, _)| k == "transfer-encoding")
                    || lengths.len() != 1
                {
                    return send_response(
                        writer,
                        "403 Forbidden",
                        "text/plain",
                        b"Same-origin JSON required",
                        false,
                        None,
                        "no-store",
                    );
                }
                let length: usize = lengths[0].parse().unwrap_or(usize::MAX);
                let max_body = if raw_path.starts_with("/demo-api/p7_") {
                    2_000_000
                } else {
                    65_536
                };
                if length > max_body {
                    return send_response(
                        writer,
                        "413 Payload Too Large",
                        "text/plain",
                        b"Body too large",
                        false,
                        None,
                        "no-store",
                    );
                }
                if length > 0
                    && !headers
                        .iter()
                        .any(|(k, v)| k == "content-type" && *v == "application/json")
                {
                    return send_response(
                        writer,
                        "403 Forbidden",
                        "text/plain",
                        b"Same-origin JSON required",
                        false,
                        None,
                        "no-store",
                    );
                }
                body = header[end..].to_vec();
                while body.len() < length {
                    let n = reader.read(&mut buf)?;
                    if n == 0 {
                        return Ok(());
                    }
                    body.extend_from_slice(&buf[..n]);
                }
                body.truncate(length);
            }
            if let Some(resp) = api_handler.handle(method, raw_path, raw_query, &body) {
                return send_response(
                    writer,
                    &resp.status,
                    &resp.content_type,
                    &resp.body,
                    is_head,
                    None,
                    "no-store",
                );
            }
        }
    }

    if method != "GET" && method != "HEAD" {
        return send_response(
            writer,
            "405 Method Not Allowed",
            "text/plain",
            b"Read only",
            is_head,
            None,
            "no-store",
        );
    }

    let csp = Some(state.resolved_csp.as_str());

    // Helper to serve static bundle assets under a stripped relative path.
    let try_serve_static = |rel_path: &str, writer: &mut W| -> io::Result<bool> {
        // P8 per-actor WASM / WIR modules explicitly allowlisted from `manifest.runtime.actor_modules`
        if let Some(rel_no_slash) = rel_path.strip_prefix('/')
            && let Some(modules) = state.bundle.manifest.runtime.actor_modules.as_deref()
        {
            for m in modules {
                let clean_wasm = clean_rel_ref(&m.wasm);
                if clean_wasm.ends_with(".wasm") && rel_no_slash == clean_wasm {
                    let bytes_opt = state
                        .bundle
                        .wasm_files
                        .get(clean_wasm)
                        .map(Vec::as_slice)
                        .or_else(|| {
                            state
                                .bundle
                                .assets
                                .get(clean_wasm)
                                .map(|a| a.bytes.as_slice())
                        });
                    if let Some(bytes) = bytes_opt {
                        send_response(
                            writer,
                            "200 OK",
                            "application/wasm",
                            bytes,
                            is_head,
                            csp,
                            "no-store",
                        )?;
                    } else {
                        send_response(
                            writer,
                            "404 Not Found",
                            "text/plain",
                            b"Not found",
                            is_head,
                            None,
                            "no-store",
                        )?;
                    }
                    return Ok(true);
                }
                if let Some(wir_rel) = m.wir.as_deref().map(clean_rel_ref)
                    && !wir_rel.is_empty()
                    && wir_rel.ends_with(".wir")
                    && rel_no_slash == wir_rel
                {
                    let bytes_opt = state
                        .bundle
                        .assets
                        .get(wir_rel)
                        .map(|a| a.bytes.as_slice())
                        .or_else(|| {
                            (state.bundle.manifest.actor_isolation
                                != Some(ActorIsolationMode::PerActor))
                            .then(|| {
                                state
                                    .bundle
                                    .manifest
                                    .runtime
                                    .wir
                                    .as_deref()
                                    .filter(|w| clean_rel_ref(w) == wir_rel)
                                    .and_then(|_| state.bundle.wir_bytes.as_deref())
                            })
                            .flatten()
                        });
                    if let Some(bytes) = bytes_opt {
                        send_response(
                            writer,
                            "200 OK",
                            "application/octet-stream",
                            bytes,
                            is_head,
                            csp,
                            "no-store",
                        )?;
                    } else {
                        send_response(
                            writer,
                            "404 Not Found",
                            "text/plain",
                            b"Not found",
                            is_head,
                            None,
                            "no-store",
                        )?;
                    }
                    return Ok(true);
                }
            }
        }

        // Static manifest-declared assets (never serve undeclared `.wir` files here;
        // `.wir` paths are strictly allowlisted via `manifest.runtime.actor_modules`
        // or `manifest.runtime.wir`).
        if let Some(asset) = rel_path
            .strip_prefix('/')
            .filter(|p| !p.ends_with(".wir"))
            .and_then(|p| state.bundle.assets.get(p))
        {
            send_response(
                writer,
                "200 OK",
                &asset.mime,
                &asset.bytes,
                is_head,
                csp,
                "no-store",
            )?;
            return Ok(true);
        }

        // Safe root `/*.wasm` files as `application/wasm`
        if let Some(wasm_name) = safe_root_wasm_filename(rel_path) {
            if let Some(bytes) = state.bundle.wasm_files.get(wasm_name) {
                send_response(
                    writer,
                    "200 OK",
                    "application/wasm",
                    bytes,
                    is_head,
                    csp,
                    "no-store",
                )?;
            } else {
                send_response(
                    writer,
                    "404 Not Found",
                    "text/plain",
                    b"Not found",
                    is_head,
                    None,
                    "no-store",
                )?;
            }
            return Ok(true);
        }

        // Static bundle core files (supporting custom `manifest.runtime.*` relative paths)
        let rel_no_slash = rel_path.strip_prefix('/').unwrap_or("");
        let runtime = &state.bundle.manifest.runtime;
        let dom_shell_rel = clean_rel_ref(if runtime.dom_shell.is_empty() {
            "dom-shell.mjs"
        } else {
            runtime.dom_shell.as_str()
        });
        let stream_swap_rel = runtime
            .stream_swap
            .as_deref()
            .map(clean_rel_ref)
            .filter(|s| !s.is_empty())
            .unwrap_or("stream-swap.mjs");
        let wir_rel = (state.bundle.manifest.actor_isolation != Some(ActorIsolationMode::PerActor)
            && state.bundle.manifest.actor_isolation != Some(ActorIsolationMode::NotApplicable))
        .then(|| {
            runtime
                .wir
                .as_deref()
                .map(clean_rel_ref)
                .filter(|s| !s.is_empty())
        })
        .flatten();
        let css_rel = clean_rel_ref(if runtime.css.is_empty() {
            "app.css"
        } else {
            runtime.css.as_str()
        });

        if rel_no_slash == dom_shell_rel {
            send_response(
                writer,
                "200 OK",
                "text/javascript; charset=utf-8",
                state.bundle.dom_shell_mjs.as_bytes(),
                is_head,
                csp,
                "no-store",
            )?;
            return Ok(true);
        }
        if rel_no_slash == stream_swap_rel {
            if let Some(swap) = &state.bundle.stream_swap_mjs {
                send_response(
                    writer,
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    swap.as_bytes(),
                    is_head,
                    csp,
                    "no-store",
                )?;
            } else {
                send_response(
                    writer,
                    "404 Not Found",
                    "text/plain",
                    b"Not found",
                    is_head,
                    None,
                    "no-store",
                )?;
            }
            return Ok(true);
        }
        if let Some(wir_rel) = wir_rel
            && rel_no_slash == wir_rel
        {
            if let Some(wir) = &state.bundle.wir_bytes {
                send_response(
                    writer,
                    "200 OK",
                    "application/octet-stream",
                    wir,
                    is_head,
                    csp,
                    "no-store",
                )?;
            } else {
                send_response(
                    writer,
                    "404 Not Found",
                    "text/plain",
                    b"Not found",
                    is_head,
                    None,
                    "no-store",
                )?;
            }
            return Ok(true);
        }
        if rel_no_slash == css_rel {
            send_response(
                writer,
                "200 OK",
                "text/css; charset=utf-8",
                state.bundle.app_css.as_bytes(),
                is_head,
                csp,
                "no-store",
            )?;
            return Ok(true);
        }
        if rel_no_slash == "manifest.json" {
            send_response(
                writer,
                "200 OK",
                "application/json; charset=utf-8",
                state.bundle.manifest_json.as_bytes(),
                is_head,
                csp,
                "no-store",
            )?;
            return Ok(true);
        }
        Ok(false)
    };

    // Independent `asset_base` routing (Sec. 8): any request under `asset_base`
    // serves ONLY static bundle assets and returns 404 on unknown paths
    // (NEVER falling back to document HTML!).
    if let Some(asset_base) = &state.asset_base
        && let Some(asset_rel_path) = strip_base_path(asset_base, raw_path)
    {
        if try_serve_static(asset_rel_path, writer)? {
            return Ok(());
        }
        return send_response(
            writer,
            "404 Not Found",
            "text/plain",
            b"Not found",
            is_head,
            None,
            "no-store",
        );
    }

    let Some(rel_path) = strip_base_path(&state.base, raw_path) else {
        return send_response(
            writer,
            "404 Not Found",
            "text/plain",
            b"Not found",
            is_head,
            None,
            "no-store",
        );
    };

    // Only serve static bundle files under `application_base` when `asset_base`
    // is NOT separated (neither a separate local path nor a cross-origin URL).
    if state.serve_statics_under_base && try_serve_static(rel_path, writer)? {
        return Ok(());
    }

    // Document routes: `/` and matched `manifest.navigation_routes` -> stream HTML!
    if state.bundle.matches_document_route(rel_path) {
        if is_head {
            return send_streamed_head_response(
                writer,
                "200 OK",
                "text/html; charset=utf-8",
                csp,
                "private, no-store",
            );
        }

        let mut req = SsrRequest::new(raw_path, raw_query)
            .with_deadline_ms(state.deadline_ms)
            .with_page_options(state.page_options.clone())
            .with_credential_mode(state.credential_mode.clone())
            .with_resource_admission(state.resource_admission.clone());
        if let Some(factory) = &state.host_context_factory
            && let Some(ctx) = factory(raw_path, raw_query)
        {
            req = req.with_host(ctx);
        }
        if let Some(caps) = &state.capabilities {
            req = req.with_capabilities(Arc::clone(caps));
        }

        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut lazy = LazyChunkedWriter::new(writer, &state.resolved_csp);
        let res = stream_page(
            &state.bundle,
            &req,
            &mut actor,
            &mut broker,
            Arc::clone(&state.transport),
            &mut lazy,
        );
        match res {
            Ok(_) => {
                lazy.finish()?;
                return Ok(());
            }
            Err(err) => {
                if !lazy.headers_sent() {
                    return send_response(
                        writer,
                        "500 Internal Server Error",
                        "text/plain",
                        b"Internal Server Error",
                        false,
                        None,
                        "no-store",
                    );
                }
                return Err(err);
            }
        }
    }

    // Unmatched path -> 404 Not Found before streaming
    send_response(
        writer,
        "404 Not Found",
        "text/plain",
        b"Not found",
        is_head,
        None,
        "no-store",
    )
}

fn send_streamed_head_response<W: Write>(
    stream: &mut W,
    status: &str,
    mime: &str,
    csp: Option<&str>,
    cache_control: &str,
) -> io::Result<()> {
    if !is_safe_http_field(status)
        || !is_safe_http_field(mime)
        || !is_safe_http_field(cache_control)
        || csp.is_some_and(|policy| !is_safe_http_field(policy))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid control character in HTTP response header",
        ));
    }
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nCache-Control: {cache_control}\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n"
    )?;
    if let Some(policy) = csp {
        write!(stream, "Content-Security-Policy: {policy}\r\n")?;
    }
    write!(stream, "Connection: close\r\n\r\n")?;
    stream.flush()
}

fn send_response<W: Write>(
    stream: &mut W,
    status: &str,
    mime: &str,
    body: &[u8],
    head: bool,
    csp: Option<&str>,
    cache_control: &str,
) -> io::Result<()> {
    if !is_safe_http_field(status)
        || !is_safe_http_field(mime)
        || !is_safe_http_field(cache_control)
        || csp.is_some_and(|policy| !is_safe_http_field(policy))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid control character in HTTP response header",
        ));
    }
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: {cache_control}\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n",
        body.len()
    )?;
    if let Some(policy) = csp {
        write!(stream, "Content-Security-Policy: {policy}\r\n")?;
    }
    write!(stream, "Connection: close\r\n\r\n")?;
    if !head {
        stream.write_all(body)?;
    }
    stream.flush()
}
