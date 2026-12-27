//! Host-neutral SSR request context, credential injection, page shell options,
//! and resource admission hooks.
//!
//! Carries optional per-request authenticated viewer metadata, host-configured
//! read-only viewer operation names, validated `<html data-*>` attributes (such
//! as a host session-binding token for post-hydration session-change detection),
//! vetted forwarding headers propagated to [`crate::transport::SsrTransport`] on
//! same-origin routes, server-side host credential injection, custom page shell
//! options (`SsrPageOptions`), and host resource admission budgets.
//!
//! Any real backend or provider retains full server-side authorization; this
//! context never bypasses broker mediation or server-side access control, and
//! credential values are never serialized into HTML, DOM attributes, manifests,
//! hydration replay, actor state, diagnostic messages, or `Debug` formatting.

use actor_broker_checked::credentials::{
    CredError, DeclaredCredHeader, SuppliedCredHeader,
    prevalidate_credential_policy as verified_prevalidate_credential_policy,
    validate_credential_injection as verified_validate_credential_injection,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    future::Future,
    io,
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use wodget::{wasm::RouteRule, web::ApplicationBase};

const MAX_HTML_DATA_ATTR_NAME_BYTES: usize = 64;

/// Validates an HTTP header token name (RFC 7230 tchar, non-empty, no CR/LF/NUL/whitespace).
pub(crate) fn is_valid_http_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Validates an HTTP header value (rejects CR, LF, NUL, and ASCII control characters).
pub(crate) fn is_valid_http_header_value(value: &str) -> bool {
    !value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Returns `true` when `name` is a standard sensitive HTTP header whose value
/// must be redacted in `Debug` output.
pub(crate) fn is_sensitive_header_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "x-auth-token"
    )
}

/// Validates a host `<html data-*>` attribute name (lowercase ASCII `data-<suffix>`,
/// excluding reserved `data-wodget-*`, `data-app-base`, and `data-ready` attributes).
pub(crate) fn is_valid_html_data_attr_name(name: &str) -> bool {
    if name.len() > MAX_HTML_DATA_ATTR_NAME_BYTES {
        return false;
    }
    let Some(suffix) = name.strip_prefix("data-") else {
        return false;
    };
    if suffix.is_empty()
        || name.starts_with("data-wodget-")
        || matches!(name, "data-app-base" | "data-ready")
    {
        return false;
    }
    let bytes = suffix.as_bytes();
    (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Validates an `<html data-*>` attribute value (rejects ASCII control characters).
pub(crate) fn is_valid_html_data_attr_value(value: &str) -> bool {
    !value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Per-request host metadata passed into SSR streaming.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SsrHostContext {
    /// Serialized JSON payload for `session_info` host adapters and any
    /// explicitly listed [`Self::viewer_operations`] fulfilled during SSR.
    pub viewer_json: Option<String>,
    /// Explicit read-only `OP_QUERY` operation names (beyond the `session_info`
    /// host adapter) that may be fulfilled from [`Self::viewer_json`] when the
    /// calling actor holds an approved read-only grant for that operation.
    pub viewer_operations: BTreeSet<String>,
    /// Validated `data-*` attributes stamped onto the root `<html>` element
    /// (keys normalized to lowercase ASCII; reserved `data-wodget-*`,
    /// `data-app-base`, and `data-ready` attributes are rejected).
    pub html_data_attrs: BTreeMap<String, String>,
    /// Explicit headers forwarded to [`crate::transport::SsrTransport`] same-origin
    /// query requests (keys normalized to lowercase ASCII).
    pub forward_headers: BTreeMap<String, String>,
}

impl fmt::Debug for SsrHostContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted_headers: BTreeMap<&str, &str> = self
            .forward_headers
            .iter()
            .map(|(k, v)| {
                let shown = if is_sensitive_header_name(k) {
                    "[REDACTED]"
                } else {
                    v.as_str()
                };
                (k.as_str(), shown)
            })
            .collect();
        f.debug_struct("SsrHostContext")
            .field("viewer_json", &self.viewer_json)
            .field("viewer_operations", &self.viewer_operations)
            .field("html_data_attrs", &self.html_data_attrs)
            .field("forward_headers", &redacted_headers)
            .finish()
    }
}

impl SsrHostContext {
    /// Creates an empty host context.
    pub const fn new() -> Self {
        Self {
            viewer_json: None,
            viewer_operations: BTreeSet::new(),
            html_data_attrs: BTreeMap::new(),
            forward_headers: BTreeMap::new(),
        }
    }

    /// Sets the serialized JSON viewer payload for `session_info` and any
    /// configured [`Self::viewer_operations`].
    pub fn with_viewer_json(mut self, viewer_json: impl Into<String>) -> Self {
        self.viewer_json = Some(viewer_json.into());
        self
    }

    /// Registers an explicit read-only `OP_QUERY` operation name that may be
    /// fulfilled from [`Self::viewer_json`] when the actor holds an approved
    /// read-only grant for it.
    ///
    /// Fail-closed: empty names or names containing ASCII control characters
    /// are ignored.
    pub fn with_viewer_operation(mut self, operation: impl Into<String>) -> Self {
        let operation = operation.into();
        if !operation.is_empty() && !operation.bytes().any(|b| b < 0x20 || b == 0x7f) {
            self.viewer_operations.insert(operation);
        }
        self
    }

    /// Inserts a validated `<html data-*>` attribute (normalized to lowercase
    /// ASCII name).
    ///
    /// Fail-closed: names that do not start with `data-`, contain invalid
    /// characters, collide with reserved `data-wodget-*` / `data-app-base` /
    /// `data-ready` attributes, or values containing ASCII control characters
    /// are ignored.
    pub fn with_html_data_attr(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let lower = name.into().to_ascii_lowercase();
        let value = value.into();
        if is_valid_html_data_attr_name(&lower) && is_valid_html_data_attr_value(&value) {
            self.html_data_attrs.insert(lower, value);
        }
        self
    }

    /// Fallible variant of [`Self::with_html_data_attr`] that rejects invalid
    /// or reserved attribute names and values containing control characters.
    pub fn try_with_html_data_attr(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> io::Result<Self> {
        let raw_name = name.into();
        let lower = raw_name.to_ascii_lowercase();
        let value = value.into();
        if !is_valid_html_data_attr_name(&lower) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid or reserved HTML data attribute name {raw_name:?}"),
            ));
        }
        if !is_valid_html_data_attr_value(&value) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid HTML data attribute value for {raw_name:?}"),
            ));
        }
        self.html_data_attrs.insert(lower, value);
        Ok(self)
    }

    /// Inserts a validated forwarded header (normalized to lowercase ASCII name).
    ///
    /// Fail-closed: headers with invalid token names or values containing CR, LF,
    /// NUL, or other ASCII control characters are ignored.
    pub fn with_forward_header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        let name = name.into();
        let value = value.into();
        if is_valid_http_header_name(&name) && is_valid_http_header_value(&value) {
            self.forward_headers
                .insert(name.to_ascii_lowercase(), value);
        }
        self
    }

    /// Fallible variant of [`Self::with_forward_header`] that rejects invalid
    /// header names or values containing CR, LF, NUL, or control characters.
    pub fn try_with_forward_header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> io::Result<Self> {
        let name = name.into();
        let value = value.into();
        if !is_valid_http_header_name(&name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid HTTP forward header name {name:?}"),
            ));
        }
        if !is_valid_http_header_value(&value) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid HTTP forward header value for {name:?}"),
            ));
        }
        self.forward_headers
            .insert(name.to_ascii_lowercase(), value);
        Ok(self)
    }
}

// ============================================================================
// Server-Side Host Credential Injection & In-Process Authorized Mode (Sec. 3)
// ============================================================================

/// Non-sensitive metadata passed to [`SsrCredentialProvider`] and
/// [`AsyncSsrCredentialProvider`] to acquire per-request host credentials for
/// an approved transport route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrCredentialRequest {
    /// Authoritative transport plan digest from `manifest.json`, if present.
    pub plan_digest: Option<String>,
    /// Wodget operation name being executed.
    pub operation: String,
    /// Approved capability binding name from `manifest.json`.
    pub binding: String,
    /// Approved capability export identifier, if declared.
    pub export_id: Option<String>,
    /// Approved third-party origin (`None` for same-origin routes).
    pub origin: Option<String>,
    /// Approved destination identifier, if declared.
    pub destination: Option<String>,
    /// Required credential header names mapped to their declared `max_bytes`.
    pub required_headers: BTreeMap<String, usize>,
    /// Remaining wall-clock SSR deadline budget for acquiring credentials.
    pub remaining_deadline: Duration,
}

/// Redacted container for host-injected HTTP credential headers.
///
/// [`fmt::Debug`] unconditionally renders `"[REDACTED]"` so credential values
/// never leak into logs, diagnostics, panics, or error strings.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SsrCredentialMap {
    entries: Vec<(String, String)>,
}

impl fmt::Debug for SsrCredentialMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl SsrCredentialMap {
    /// Creates an empty credential header map.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Creates a credential map from a `BTreeMap` of `(header_name, value)`.
    pub fn from_map(headers: BTreeMap<String, String>) -> Self {
        Self {
            entries: headers.into_iter().collect(),
        }
    }

    /// Creates a credential map from an arbitrary iterator of `(header_name, value)`.
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            entries: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        }
    }

    /// Appends one `(header_name, value)` credential entry.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.entries.push((name.into(), value.into()));
        self
    }

    /// Inserts one `(header_name, value)` credential entry in place.
    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.entries.push((name.into(), value.into()));
    }

    /// Returns `true` when no credential headers are stored.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the number of stored credential header entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns the raw `(name, value)` entries for internal post-broker injection.
    pub(crate) fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// Returns non-sensitive header names only.
    pub fn header_names(&self) -> Vec<&str> {
        self.entries.iter().map(|(k, _)| k.as_str()).collect()
    }
}

/// Typed error returned by [`SsrCredentialProvider`] / [`AsyncSsrCredentialProvider`].
///
/// Error messages must never contain secret credential values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SsrCredentialError {
    /// Caller lacks required credentials or session authentication.
    AuthRequired(String),
    /// Credential acquisition or policy check was denied.
    Denied(String),
    /// Credential header value exceeded its declared `max_bytes` budget.
    BudgetExceeded(String),
    /// Credential source is temporarily unavailable.
    Unavailable(String),
    /// Acquisition cancelled due to SSR deadline or host cancellation.
    Cancelled,
}

impl SsrCredentialError {
    /// Returns the Wodget closed failure code for this credential error.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::AuthRequired(_) => "auth_required",
            Self::Denied(_) => "denied",
            Self::BudgetExceeded(_) => "budget",
            Self::Unavailable(_) => "unavailable",
            Self::Cancelled => "cancelled",
        }
    }

    /// Returns a fixed, non-sensitive static diagnostic message suitable for
    /// actor error delivery and hydration replay without leaking raw provider
    /// error strings.
    pub const fn safe_message(&self) -> &'static str {
        match self {
            Self::AuthRequired(_) => "host credential authentication required",
            Self::Denied(_) => "host credential acquisition denied",
            Self::BudgetExceeded(_) => "host credential exceeded declared byte budget",
            Self::Unavailable(_) => "host credential provider unavailable",
            Self::Cancelled => "host credential acquisition cancelled",
        }
    }
}

impl fmt::Display for SsrCredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthRequired(msg) => write!(f, "auth_required: {msg}"),
            Self::Denied(msg) => write!(f, "denied: {msg}"),
            Self::BudgetExceeded(msg) => write!(f, "budget: {msg}"),
            Self::Unavailable(msg) => write!(f, "unavailable: {msg}"),
            Self::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for SsrCredentialError {}

/// Synchronous host credential provider invoked *after* broker `Issue`
/// authorization to inject declared `route.credential_headers` into outbound
/// SSR HTTP requests.
pub trait SsrCredentialProvider: Send + Sync {
    /// Acquires the declared credential headers for `req`.
    fn acquire(&self, req: &SsrCredentialRequest) -> Result<SsrCredentialMap, SsrCredentialError>;
}

type SyncCredentialClosure = Box<
    dyn Fn(&SsrCredentialRequest) -> Result<SsrCredentialMap, SsrCredentialError> + Send + Sync,
>;

/// Closure adapter implementing [`SsrCredentialProvider`].
pub struct ClosureCredentialProvider {
    handler: SyncCredentialClosure,
}

impl ClosureCredentialProvider {
    /// Wraps a `Send + Sync` closure as an [`SsrCredentialProvider`].
    pub fn new<F>(handler: F) -> Self
    where
        F: Fn(&SsrCredentialRequest) -> Result<SsrCredentialMap, SsrCredentialError>
            + Send
            + Sync
            + 'static,
    {
        Self {
            handler: Box::new(handler),
        }
    }
}

impl SsrCredentialProvider for ClosureCredentialProvider {
    fn acquire(&self, req: &SsrCredentialRequest) -> Result<SsrCredentialMap, SsrCredentialError> {
        (self.handler)(req)
    }
}

/// Executor-agnostic asynchronous host credential provider invoked *after*
/// broker `Issue` authorization in [`crate::async_stream::stream_page_async`].
pub trait AsyncSsrCredentialProvider: Send + Sync {
    /// Acquires the declared credential headers for `req` asynchronously.
    fn acquire_async<'a>(
        &'a self,
        req: &'a SsrCredentialRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SsrCredentialMap, SsrCredentialError>> + Send + 'a>>;
}

/// Adapts any synchronous [`SsrCredentialProvider`] to [`AsyncSsrCredentialProvider`].
#[derive(Clone)]
pub struct SyncCredentialProviderAdapter {
    inner: Arc<dyn SsrCredentialProvider>,
}

impl SyncCredentialProviderAdapter {
    /// Wraps a synchronous credential provider for async SSR use.
    pub fn new(inner: Arc<dyn SsrCredentialProvider>) -> Self {
        Self { inner }
    }
}

impl AsyncSsrCredentialProvider for SyncCredentialProviderAdapter {
    fn acquire_async<'a>(
        &'a self,
        req: &'a SsrCredentialRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SsrCredentialMap, SsrCredentialError>> + Send + 'a>>
    {
        let res = self.inner.acquire(req);
        Box::pin(async move { res })
    }
}

/// Non-sensitive summary of the active SSR credential authorization mode
/// exposed to `trusted_host` capability contexts without handing out a live
/// credential provider handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SsrCredentialModeKind {
    /// No host credential provider configured (fail-closed for routes declaring
    /// `credential_headers`).
    None,
    /// Host injects declared HTTP credential headers post-broker via a provider.
    HttpHeaders,
    /// Explicit opt-in trusted-host in-process authorization mode.
    InProcessAuthorized,
}

/// Credential authorization mode for synchronous SSR streaming.
#[derive(Clone, Default)]
pub enum SsrCredentialMode {
    /// Default fail-closed mode: any route declaring non-empty
    /// `route.credential_headers` is rejected with `auth_required`.
    #[default]
    None,
    /// Host injects declared credential HTTP headers *after* broker `Issue`
    /// authorization, enforcing exact header names, printable ASCII values,
    /// declared `max_bytes`, approved origin/destination, and request byte budget.
    HttpHeaders(Arc<dyn SsrCredentialProvider>),
    /// Explicit opt-in trusted-host mode for embedded hosts executing approved
    /// native Rust `trusted_host` capabilities in-process with host-owned
    /// authorization. Still enforces admitted grants, `kind == query`, broker
    /// mediation, deadlines, and cancellation; never permits uncredentialed
    /// `direct_broker` or `confined_wasm` routes with required credential headers.
    InProcessAuthorized,
}

impl SsrCredentialMode {
    /// Returns the non-sensitive credential mode kind without exposing any
    /// underlying [`SsrCredentialProvider`] handle.
    pub const fn kind(&self) -> SsrCredentialModeKind {
        match self {
            Self::None => SsrCredentialModeKind::None,
            Self::HttpHeaders(_) => SsrCredentialModeKind::HttpHeaders,
            Self::InProcessAuthorized => SsrCredentialModeKind::InProcessAuthorized,
        }
    }
}

impl fmt::Debug for SsrCredentialMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("SsrCredentialMode::None"),
            Self::HttpHeaders(_) => f.write_str("SsrCredentialMode::HttpHeaders([REDACTED])"),
            Self::InProcessAuthorized => f.write_str("SsrCredentialMode::InProcessAuthorized"),
        }
    }
}

/// Credential authorization mode for asynchronous SSR streaming.
#[derive(Clone, Default)]
pub enum AsyncSsrCredentialMode {
    /// Default fail-closed mode.
    #[default]
    None,
    /// Host acquires and injects declared credential HTTP headers asynchronously
    /// *after* broker `Issue` authorization.
    HttpHeaders(Arc<dyn AsyncSsrCredentialProvider>),
    /// Explicit opt-in trusted-host mode for embedded hosts executing approved
    /// native Rust `trusted_host` capabilities in-process.
    InProcessAuthorized,
}

impl AsyncSsrCredentialMode {
    /// Returns the non-sensitive credential mode kind without exposing any
    /// underlying [`AsyncSsrCredentialProvider`] handle.
    pub const fn kind(&self) -> SsrCredentialModeKind {
        match self {
            Self::None => SsrCredentialModeKind::None,
            Self::HttpHeaders(_) => SsrCredentialModeKind::HttpHeaders,
            Self::InProcessAuthorized => SsrCredentialModeKind::InProcessAuthorized,
        }
    }
}

impl fmt::Debug for AsyncSsrCredentialMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("AsyncSsrCredentialMode::None"),
            Self::HttpHeaders(_) => f.write_str("AsyncSsrCredentialMode::HttpHeaders([REDACTED])"),
            Self::InProcessAuthorized => f.write_str("AsyncSsrCredentialMode::InProcessAuthorized"),
        }
    }
}

impl From<SsrCredentialMode> for AsyncSsrCredentialMode {
    fn from(mode: SsrCredentialMode) -> Self {
        match mode {
            SsrCredentialMode::None => Self::None,
            SsrCredentialMode::HttpHeaders(p) => {
                Self::HttpHeaders(Arc::new(SyncCredentialProviderAdapter::new(p)))
            }
            SsrCredentialMode::InProcessAuthorized => Self::InProcessAuthorized,
        }
    }
}

/// Extracts and validates the `http(s)://<host>[:<port>]` origin from an
/// absolute URL. Returns `None` for relative URLs or malformed origins.
pub(crate) fn extract_url_origin(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let scheme_len = url.len() - rest.len();
    let end = rest
        .find(['/', '?', '#'])
        .map_or(url.len(), |idx| scheme_len + idx);
    let origin = &url[..end];
    if crate::stream::is_valid_csp_origin(origin) {
        Some(origin)
    } else {
        None
    }
}

/// Pre-validates a route's credential binding metadata and outbound URL/headers
/// BEFORE invoking [`SsrCredentialProvider::acquire`] /
/// [`AsyncSsrCredentialProvider::acquire_async`] and unconditionally in
/// `InProcessAuthorized` mode.
///
/// Enforces:
/// - `route.origin` is a valid canonical HTTPS or loopback HTTP origin,
/// - `route.destination == route.origin`,
/// - `route.plan_digest` is non-empty,
/// - `extract_url_origin(request_url) == Some(route.origin)`,
/// - every `route.credential_headers` entry has a valid lowercase RFC 7230
///   header name and `max_bytes > 0` (with no case-conflicting duplicates),
/// - no header in `existing_headers` collides (case-insensitively) with any
///   declared `route.credential_headers` entry.
pub(crate) fn prevalidate_credential_route(
    route: &RouteRule,
    request_url: &str,
    existing_headers: &[(String, String)],
) -> Result<(), SsrCredentialError> {
    let route_origin = route
        .origin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let route_destination = route
        .destination
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let is_canonical_https_or_loopback =
        route_origin.is_some_and(crate::stream::is_valid_csp_origin);
    let origin_matches_dest = route_origin.is_some()
        && route_destination.is_some()
        && route_origin == route_destination
        && extract_url_origin(request_url) == route_origin;
    let plan_digest_bytes = route
        .plan_digest
        .as_deref()
        .map(|d| d.trim().to_ascii_lowercase().into_bytes())
        .unwrap_or_default();
    let declared: Vec<DeclaredCredHeader> = route
        .credential_headers
        .iter()
        .map(|(name, &max_bytes)| DeclaredCredHeader {
            name: name.as_bytes().to_vec(),
            max_bytes,
        })
        .collect();
    let existing_names: Vec<Vec<u8>> = existing_headers
        .iter()
        .map(|(existing, _)| existing.as_bytes().to_vec())
        .collect();

    verified_prevalidate_credential_policy(
        origin_matches_dest,
        is_canonical_https_or_loopback,
        &plan_digest_bytes,
        &declared,
        &existing_names,
    )
    .map_err(|err| match err {
        CredError::OriginMismatch => SsrCredentialError::Denied(
            "credential injection rejected: approved origin, destination, or outbound URL origin mismatch"
                .to_owned(),
        ),
        CredError::NonCanonicalTransport => SsrCredentialError::Denied(
            "credential injection rejected: route is missing a valid canonical HTTPS or loopback origin"
                .to_owned(),
        ),
        CredError::InvalidPlanDigest => SsrCredentialError::Denied(
            "credential injection rejected: route is missing a valid approved plan digest"
                .to_owned(),
        ),
        CredError::InvalidHeaderName => SsrCredentialError::Denied(
            "credential injection rejected: invalid or non-lowercase declared header name"
                .to_owned(),
        ),
        CredError::HeaderBudgetExceeded => SsrCredentialError::Denied(
            "credential injection rejected: declared header has zero max_bytes".to_owned(),
        ),
        CredError::DuplicateHeader => SsrCredentialError::Denied(
            "credential injection rejected: duplicate declared header".to_owned(),
        ),
        CredError::HeaderConflict => SsrCredentialError::Denied(
            "credential injection rejected: declared header conflicts with fixed/provider header"
                .to_owned(),
        ),
        CredError::UndeclaredHeader
        | CredError::InvalidHeaderValue
        | CredError::MissingRequired
        | CredError::RequestBudgetExceeded => SsrCredentialError::Denied(
            "credential injection rejected: credential policy check failed".to_owned(),
        ),
    })
}

/// Validates host-supplied credential headers against `route.credential_headers`,
/// approved `origin` / `destination` / `plan_digest`, outbound `request_url`
/// origin, existing headers, printable-ASCII value rules, declared `max_bytes > 0`,
/// and bounded `route.request_bytes` via the verified
/// `actor_broker_checked::credentials::validate_credential_injection` kernel (`FM-07`).
///
/// Returns lowercase `(header_name, header_value)` pairs ready to inject into
/// outbound `SsrHttpRequest.headers` ONLY *after* broker `Issue` authorization.
/// Error strings are strictly value-oblivious and NEVER contain any credential value.
#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_and_prepare_credential_headers(
    route: &RouteRule,
    creds: &SsrCredentialMap,
    existing_headers: &BTreeMap<String, String>,
    request_url: &str,
    request_body_len: usize,
    expected_origin: Option<&str>,
) -> Result<Vec<(String, String)>, (&'static str, String)> {
    let existing_pairs: Vec<(String, String)> = existing_headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    prevalidate_credential_route(route, request_url, &existing_pairs)
        .map_err(|err| (err.code(), err.to_string()))?;

    let route_origin = route.origin.as_deref().map(str::trim);
    if expected_origin != route_origin {
        return Err((
            "denied",
            "credential injection rejected: approved origin mismatch".to_owned(),
        ));
    }

    let declared: Vec<DeclaredCredHeader> = route
        .credential_headers
        .iter()
        .map(|(name, &max_bytes)| DeclaredCredHeader {
            name: name.as_bytes().to_vec(),
            max_bytes,
        })
        .collect();
    let existing_names: Vec<Vec<u8>> = existing_headers
        .keys()
        .map(|k| k.as_bytes().to_vec())
        .collect();
    let mut validated: Vec<(String, String)> = Vec::with_capacity(creds.entries().len());
    let mut supplied: Vec<SuppliedCredHeader> = Vec::with_capacity(creds.entries().len());
    for (raw_name, value) in creds.entries() {
        let lower = raw_name.to_ascii_lowercase();
        supplied.push(SuppliedCredHeader {
            name: lower.as_bytes().to_vec(),
            value: value.as_bytes().to_vec(),
        });
        validated.push((lower, value.clone()));
    }

    // Charge injected credential header bytes against `route.request_bytes` whenever
    // the route is NOT an unbounded Complete-profile buffered neutral route.
    let is_unbounded_complete_neutral = route.transport.as_deref() == Some("neutral")
        && !route.local_only
        && route.stream_limits.is_none()
        && route.request_bytes == 0;
    let existing_hdr_bytes: usize = existing_headers.iter().fold(0usize, |acc, (k, v)| {
        acc.saturating_add(k.len()).saturating_add(v.len())
    });
    let base_request_bytes = request_url
        .len()
        .saturating_add(existing_hdr_bytes)
        .saturating_add(request_body_len);

    verified_validate_credential_injection(
        &declared,
        &existing_names,
        &supplied,
        base_request_bytes,
        route.request_bytes,
        is_unbounded_complete_neutral,
    )
    .map_err(|err| match err {
        CredError::MissingRequired => (
            "auth_required",
            "missing required credential header".to_owned(),
        ),
        CredError::HeaderBudgetExceeded => {
            let err = SsrCredentialError::BudgetExceeded(
                "REQUEST_BUDGET_EXCEEDED: credential header exceeded declared byte limit"
                    .to_owned(),
            );
            (err.code(), err.to_string())
        }
        CredError::RequestBudgetExceeded => (
            "budget",
            format!(
                "REQUEST_BUDGET_EXCEEDED: credential-injected request exceeded {} bytes",
                route.request_bytes
            ),
        ),
        CredError::InvalidHeaderName => (
            "denied",
            "credential injection rejected: invalid credential header name".to_owned(),
        ),
        CredError::DuplicateHeader => (
            "denied",
            "credential injection rejected: duplicate or case-conflicting credential header"
                .to_owned(),
        ),
        CredError::UndeclaredHeader => (
            "denied",
            "credential injection rejected: undeclared credential header".to_owned(),
        ),
        CredError::HeaderConflict => (
            "denied",
            "credential injection rejected: header conflicts with fixed/provider header".to_owned(),
        ),
        CredError::InvalidHeaderValue => (
            "denied",
            "credential injection rejected: non-printable-ASCII credential header value".to_owned(),
        ),
        CredError::OriginMismatch
        | CredError::NonCanonicalTransport
        | CredError::InvalidPlanDigest => (
            "denied",
            "credential injection rejected: credential policy check failed".to_owned(),
        ),
    })?;

    Ok(validated)
}

// ============================================================================
// Page Shell Options: Custom Bootstrap, autostart, Independent Bases (Sec. 7/8)
// ============================================================================

/// Host-configurable HTML shell options for embedded streaming SSR.
///
/// [`Default`] preserves standalone SSR behavior (`autostart: true`, manifest
/// `base_path` for both navigation and assets, no custom bootstrap module or
/// extra stylesheets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrPageOptions {
    /// Emits `data-wodget-autostart="true"` or `"false"` on `<html>`.
    /// When `false` and [`Self::bootstrap_module`] is set, the page emits
    /// `<script type="module" src="...">` for the custom bootstrap module while
    /// still preloading `dom-shell.mjs`, WASM runtimes, and WIR.
    pub autostart: bool,
    /// Optional external ES module path or authorized URL emitted instead of
    /// standalone `dom-shell.mjs` auto-execution (zero inline executable JS).
    pub bootstrap_module: Option<String>,
    /// Optional host-supplied external stylesheets emitted in `<head>`.
    pub stylesheets: Vec<String>,
    /// Optional runtime override for the application navigation base path
    /// (`data-app-base`, `history_watch` route parsing, and `<a href>` links)
    /// without recompiling the bundle.
    pub application_base: Option<String>,
    /// Optional independent immutable asset base path or authorized origin for
    /// CSS, JS, bootstrap, WASM, WIR, `manifest.json`, `stream-swap.mjs`,
    /// fonts, and images (`data-wodget-asset-base`).
    pub asset_base: Option<String>,
}

impl Default for SsrPageOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl SsrPageOptions {
    /// Creates default standalone page options (`autostart: true`).
    pub const fn new() -> Self {
        Self {
            autostart: true,
            bootstrap_module: None,
            stylesheets: Vec::new(),
            application_base: None,
            asset_base: None,
        }
    }

    /// Sets `data-wodget-autostart`.
    pub const fn with_autostart(mut self, autostart: bool) -> Self {
        self.autostart = autostart;
        self
    }

    /// Sets an external ES bootstrap module path/URL and disables `autostart`
    /// so `dom-shell.mjs` does not race with the custom bootstrap module.
    pub fn with_bootstrap_module(mut self, module: impl Into<String>) -> Self {
        self.autostart = false;
        self.bootstrap_module = Some(module.into());
        self
    }

    /// Appends a host-supplied stylesheet path/URL.
    pub fn with_stylesheet(mut self, stylesheet: impl Into<String>) -> Self {
        self.stylesheets.push(stylesheet.into());
        self
    }

    /// Appends multiple host-supplied stylesheet paths/URLs.
    pub fn with_stylesheets<I, S>(mut self, stylesheets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.stylesheets
            .extend(stylesheets.into_iter().map(Into::into));
        self
    }

    /// Overrides the application navigation base path (`data-app-base`).
    pub fn with_application_base(mut self, base: impl Into<String>) -> Self {
        self.application_base = Some(base.into());
        self
    }

    /// Sets an independent immutable asset base path/origin (`data-wodget-asset-base`).
    pub fn with_asset_base(mut self, base: impl Into<String>) -> Self {
        self.asset_base = Some(base.into());
        self
    }
}

/// Validated, normalized page shell parameters resolved from [`SsrPageOptions`]
/// and `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedPageOptions {
    pub autostart: bool,
    pub application_base: String,
    pub asset_base: String,
    pub bootstrap_module: Option<String>,
    pub stylesheets: Vec<String>,
}

impl ResolvedPageOptions {
    /// Collects any validated cross-origin `http(s)://...` origins configured via
    /// `asset_base` or `bootstrap_module` so emitted CSP headers and `<meta>` tags
    /// allow loading those authorized script/bundle deployment assets.
    pub(crate) fn extra_asset_origins(&self) -> BTreeSet<String> {
        let mut origins = BTreeSet::new();
        if let Some(orig) = extract_url_origin(&self.asset_base) {
            origins.insert(orig.to_owned());
        }
        if let Some(orig) = self
            .bootstrap_module
            .as_deref()
            .and_then(extract_url_origin)
        {
            origins.insert(orig.to_owned());
        }
        origins
    }

    /// Collects any validated cross-origin `http(s)://...` origins configured ONLY
    /// via `stylesheets` (not already present in [`Self::extra_asset_origins`]),
    /// so stylesheet-only origins widen ONLY `style-src` and never `script-src`
    /// or `connect-src`.
    pub(crate) fn extra_style_origins(&self) -> BTreeSet<String> {
        let asset_origins = self.extra_asset_origins();
        let mut origins = BTreeSet::new();
        for css in &self.stylesheets {
            if let Some(orig) = extract_url_origin(css)
                && !asset_origins.contains(orig)
            {
                origins.insert(orig.to_owned());
            }
        }
        origins
    }
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn has_forbidden_percent_escape(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return true;
            }
            let Some(hi) = decode_hex_nibble(bytes[i + 1]) else {
                return true;
            };
            let Some(lo) = decode_hex_nibble(bytes[i + 2]) else {
                return true;
            };
            let decoded = (hi << 4) | lo;
            if matches!(decoded, b'.' | b'/' | b'\\' | b'%' | b'?' | b'#')
                || decoded <= 0x20
                || decoded >= 0x7f
            {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

fn has_forbidden_url_chars(s: &str) -> bool {
    s.is_empty()
        || s.bytes().any(|b| {
            b <= 0x20 || b >= 0x7f || matches!(b, b'\\' | b'<' | b'>' | b'"' | b'\'' | b'`')
        })
        || has_forbidden_percent_escape(s)
}

fn validate_path_segments_safe(path: &str) -> bool {
    if !path.starts_with('/') || path.starts_with("//") || path.contains('?') || path.contains('#')
    {
        return false;
    }
    if path == "/" {
        return true;
    }
    let trimmed = path.trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    trimmed
        .split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Normalizes and validates an `application_base` path using [`ApplicationBase`].
pub(crate) fn normalize_application_base(raw: &str) -> io::Result<String> {
    if has_forbidden_url_chars(raw) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid application_base {raw:?}"),
        ));
    }
    let parsed = ApplicationBase::parse(raw).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid application_base {raw:?}: {e}"),
        )
    })?;
    Ok(parsed.as_str().to_owned())
}

/// Normalizes and validates an `asset_base` path or authorized origin + path.
pub(crate) fn normalize_asset_base(
    raw: &str,
    allowed_origins: &BTreeMap<String, usize>,
) -> io::Result<String> {
    if has_forbidden_url_chars(raw) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid asset_base {raw:?}"),
        ));
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let after_scheme = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .unwrap_or("");
        let (origin, path_part) = match after_scheme.find('/') {
            Some(idx) => {
                let scheme_len = raw.len() - after_scheme.len();
                (&raw[..scheme_len + idx], &after_scheme[idx..])
            }
            None => (raw, "/"),
        };
        if !crate::stream::is_valid_csp_origin(origin) || !allowed_origins.contains_key(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unauthorized or invalid asset_base origin {origin:?}"),
            ));
        }
        if !validate_path_segments_safe(path_part) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid asset_base path {path_part:?}"),
            ));
        }
        let norm_path = if path_part.ends_with('/') {
            path_part.to_owned()
        } else {
            format!("{path_part}/")
        };
        return Ok(format!("{origin}{norm_path}"));
    }
    if !validate_path_segments_safe(raw) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid relative asset_base {raw:?}"),
        ));
    }
    let norm = if raw.ends_with('/') {
        raw.to_owned()
    } else {
        format!("{raw}/")
    };
    Ok(norm)
}

/// Validates and resolves an external script or stylesheet reference against `asset_base`.
pub(crate) fn resolve_page_asset_ref(
    raw: &str,
    asset_base: &str,
    allowed_origins: &BTreeMap<String, usize>,
) -> io::Result<String> {
    if has_forbidden_url_chars(raw)
        || raw.starts_with("//")
        || raw.contains('?')
        || raw.contains('#')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid page asset reference {raw:?}"),
        ));
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let after_scheme = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .unwrap_or("");
        let Some(slash_idx) = after_scheme.find('/') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("page asset URL missing path {raw:?}"),
            ));
        };
        let scheme_len = raw.len() - after_scheme.len();
        let origin = &raw[..scheme_len + slash_idx];
        let path_part = &after_scheme[slash_idx..];
        if !crate::stream::is_valid_csp_origin(origin) || !allowed_origins.contains_key(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unauthorized page asset origin {origin:?}"),
            ));
        }
        if path_part == "/" || path_part.ends_with('/') || !validate_path_segments_safe(path_part) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid page asset URL path {path_part:?}"),
            ));
        }
        return Ok(raw.to_owned());
    }
    // Reject any non-http(s) scheme such as `javascript:`, `data:`, `blob:`, `file:`.
    if raw.contains(':') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("disallowed scheme in page asset reference {raw:?}"),
        ));
    }
    if raw.starts_with('/') {
        if raw == "/" || raw.ends_with('/') || !validate_path_segments_safe(raw) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid root-relative page asset reference {raw:?}"),
            ));
        }
        return Ok(raw.to_owned());
    }
    // Bundle-relative reference (e.g. "bootstrap.mjs" or "./styles/host.css"):
    let clean = raw.trim_start_matches("./");
    if clean.is_empty()
        || clean.ends_with('/')
        || !clean
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid relative page asset reference {raw:?}"),
        ));
    }
    Ok(format!("{asset_base}{clean}"))
}

impl SsrPageOptions {
    /// Resolves and strictly validates page options against the bundle's default
    /// `manifest.base_path` and authorized `manifest.origins`.
    pub(crate) fn resolve(
        &self,
        manifest_base_path: &str,
        allowed_origins: &BTreeMap<String, usize>,
    ) -> io::Result<ResolvedPageOptions> {
        if self.autostart && self.bootstrap_module.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SsrPageOptions cannot enable autostart together with bootstrap_module (set autostart = false)",
            ));
        }
        let default_base = if manifest_base_path.is_empty() {
            "/"
        } else {
            manifest_base_path
        };
        let application_base = match self.application_base.as_deref() {
            Some(raw) => normalize_application_base(raw)?,
            None => normalize_application_base(default_base)?,
        };
        let asset_base = match self.asset_base.as_deref() {
            Some(raw) => normalize_asset_base(raw, allowed_origins)?,
            None => application_base.clone(),
        };
        let bootstrap_module = match self.bootstrap_module.as_deref() {
            Some(raw) => Some(resolve_page_asset_ref(raw, &asset_base, allowed_origins)?),
            None => None,
        };
        let mut stylesheets = Vec::with_capacity(self.stylesheets.len());
        for raw in &self.stylesheets {
            stylesheets.push(resolve_page_asset_ref(raw, &asset_base, allowed_origins)?);
        }
        Ok(ResolvedPageOptions {
            autostart: self.autostart,
            application_base,
            asset_base,
            bootstrap_module,
            stylesheets,
        })
    }
}

// ============================================================================
// Host Resource Admission Hook (Sec. 10)
// ============================================================================

/// Non-sensitive admission context handed to [`SsrResourceAdmission::allow_operation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrResourceAdmissionRequest {
    /// Wodget operation name requesting SSR execution.
    pub operation: String,
    /// Approved capability binding name.
    pub binding: String,
    /// Declared route response byte limit (`None` for Complete-profile unbounded routes).
    pub route_response_bytes: Option<usize>,
    /// Cumulative replay bytes emitted so far for this page render.
    pub current_replay_bytes: usize,
    /// Number of currently active queries for this page render.
    pub active_queries: usize,
}

/// Optional host callback deciding whether an operation may run during SSR
/// (`true`) or should be deferred cleanly to browser hydration (`false`).
pub type ResourceAdmissionHook = Arc<dyn Fn(&SsrResourceAdmissionRequest) -> bool + Send + Sync>;

/// Host-controlled SSR resource admission budgets (Sec. 10).
///
/// Enables hosts to preserve v2 Complete-profile `request_bytes == 0` /
/// `response_bytes == 0` semantics while cleanly deferring oversized SSR
/// responses or excess replay payloads to browser hydration without
/// synthesizing invalid protocol or budget errors.
#[derive(Clone, Default)]
pub struct SsrResourceAdmission {
    /// Optional host ceiling on individual SSR response sizes; responses
    /// exceeding this ceiling defer cleanly to browser hydration.
    pub max_ssr_response_bytes: Option<usize>,
    /// Optional host ceiling on cumulative hydration replay JSON bytes per
    /// page render; queries that would exceed it defer cleanly to hydration.
    pub max_ssr_replay_bytes: Option<usize>,
    /// Optional host admission predicate called before dispatching a query.
    pub allow_operation: Option<ResourceAdmissionHook>,
}

impl fmt::Debug for SsrResourceAdmission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SsrResourceAdmission")
            .field("max_ssr_response_bytes", &self.max_ssr_response_bytes)
            .field("max_ssr_replay_bytes", &self.max_ssr_replay_bytes)
            .field("has_allow_operation", &self.allow_operation.is_some())
            .finish()
    }
}

impl SsrResourceAdmission {
    /// Creates an unrestricted resource admission policy.
    pub const fn new() -> Self {
        Self {
            max_ssr_response_bytes: None,
            max_ssr_replay_bytes: None,
            allow_operation: None,
        }
    }

    /// Sets the host ceiling on individual SSR response sizes before deferral.
    pub const fn with_max_ssr_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_ssr_response_bytes = Some(max_bytes);
        self
    }

    /// Sets the host ceiling on cumulative hydration replay bytes per render.
    pub const fn with_max_ssr_replay_bytes(mut self, max_bytes: usize) -> Self {
        self.max_ssr_replay_bytes = Some(max_bytes);
        self
    }

    /// Attaches an admission hook invoked before dispatching each SSR query.
    pub fn with_admission_hook<F>(mut self, hook: F) -> Self
    where
        F: Fn(&SsrResourceAdmissionRequest) -> bool + Send + Sync + 'static,
    {
        self.allow_operation = Some(Arc::new(hook));
        self
    }

    /// Evaluates the admission hook if installed.
    pub(crate) fn admits_operation(&self, req: &SsrResourceAdmissionRequest) -> bool {
        self.allow_operation.as_ref().is_none_or(|hook| hook(req))
    }

    /// Returns `true` when `response_bytes` exceeds the host SSR deferral ceiling.
    pub(crate) fn response_exceeds_ssr_limit(&self, response_bytes: usize) -> bool {
        self.max_ssr_response_bytes
            .is_some_and(|limit| response_bytes > limit)
    }

    /// Returns `true` when adding `additional_bytes` to `current_replay_bytes`
    /// would overflow or exceed the host replay ceiling.
    pub(crate) fn replay_would_exceed_limit(
        &self,
        current_replay_bytes: usize,
        additional_bytes: usize,
    ) -> bool {
        self.max_ssr_replay_bytes.is_some_and(|limit| {
            current_replay_bytes
                .checked_add(additional_bytes)
                .is_none_or(|total| total > limit)
        })
    }
}
