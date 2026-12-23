//! Pluggable SSR query transport abstraction (`SsrTransport`), synthetic
//! local-only fixture transport (`FixtureSsrTransport`), and closure-backed
//! test transport (`ClosureSsrTransport`).

use crate::host::is_sensitive_header_name;
use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use wodget::{
    fixture::Fixture, providers::wire_fixture::Store as WireFixtureStore, wasm::RouteRule,
};

/// Canonical broker-verified query request handed to [`SsrTransport::execute_query`]
/// and [`SsrTransport::execute_http`].
///
/// Constructed *after* `fetch-broker-wasm` returns `Observation::Dispatch`
/// (tag 4) so unapproved paths, methods, origins, or parameters never reach
/// the transport. [`fmt::Debug`] automatically redacts any header declared in
/// `route.credential_headers` as well as standard sensitive auth/cookie headers.
#[derive(Clone)]
pub struct SsrQueryRequest {
    /// Deterministic actor VM effect identifier for this query invocation.
    pub effect_id: u32,
    /// Canonical broker-verified URL (or relative path + `?query` for same-origin routes).
    pub url: String,
    /// Canonical normalized path component (starts with `/`, no query string).
    pub path: String,
    /// Canonical encoded query string without leading `?` (empty when absent).
    pub query: String,
    /// Uppercase HTTP method derived strictly from the broker-checked numeric method code.
    pub method: String,
    /// Canonical lowercase headers (including any forwarded host headers and
    /// post-broker host-injected credential headers).
    pub headers: BTreeMap<String, String>,
    /// Optional request body bytes (always `None` for `GET` requests).
    pub body: Option<Vec<u8>>,
    /// Approved manifest route rule that authorized this query.
    pub route: RouteRule,
    /// Optional approved third-party origin (`None` for same-origin requests).
    pub origin: Option<String>,
    /// Remaining wall-clock SSR budget in milliseconds for this query.
    pub deadline_ms: u64,
}

/// Product-neutral alias for [`SsrQueryRequest`] used by HTTP transports.
pub type SsrHttpRequest = SsrQueryRequest;

impl fmt::Debug for SsrQueryRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted_headers: BTreeMap<&str, &str> = self
            .headers
            .iter()
            .map(|(k, v)| {
                let is_declared_cred = self
                    .route
                    .credential_headers
                    .keys()
                    .any(|ck| ck.eq_ignore_ascii_case(k));
                let shown = if is_declared_cred || is_sensitive_header_name(k) {
                    "[REDACTED]"
                } else {
                    v.as_str()
                };
                (k.as_str(), shown)
            })
            .collect();
        f.debug_struct("SsrHttpRequest")
            .field("effect_id", &self.effect_id)
            .field("url", &self.url)
            .field("path", &self.path)
            .field("query", &self.query)
            .field("method", &self.method)
            .field("headers", &redacted_headers)
            .field("body_len", &self.body.as_ref().map(Vec::len))
            .field("origin", &self.origin)
            .field("deadline_ms", &self.deadline_ms)
            .finish()
    }
}

/// Outcome returned by [`SsrTransport::execute_query`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SsrQueryOutcome {
    /// Plain JSON payload delivered via `actor_deliver_response`.
    OkJson(String),
    /// Wire v2 tagged union payload delivered via `actor_deliver_tagged_response`.
    Tagged { variant: String, raw_json: String },
    /// Structured error delivered via `actor_deliver_error`.
    Error { code: String, message: String },
    /// Explicitly defer this query to client hydration (cancels broker call,
    /// omits replay entry, and lets the browser execute it after hydrating).
    Defer,
}

/// Raw HTTP response returned by [`SsrTransport::execute_http`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrHttpResponse {
    /// HTTP status code (e.g. `200`, `404`).
    pub status: u16,
    /// Response headers as `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// Raw response body bytes.
    pub body: Vec<u8>,
}

/// Outcome returned by [`SsrTransport::execute_http`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SsrHttpOutcome {
    /// Complete raw HTTP response (status, headers, and body bytes).
    Response(SsrHttpResponse),
    /// Transport-level failure before a complete HTTP response was received.
    Error { code: String, message: String },
    /// Explicitly defer this HTTP request to client hydration.
    Defer,
}

/// Pluggable read-only SSR query transport.
///
/// Only broker-approved `OP_QUERY` (`op_kind == 0`) effects are ever passed to
/// `execute_query` or `execute_http`. Mutations (`OP_MUTATION`) and streams
/// (`OP_STREAM`) are strictly deferred to the browser client.
pub trait SsrTransport: Send + Sync {
    /// Executes a single broker-approved query request synchronously on a
    /// bounded SSR worker thread.
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome;

    /// Executes a single broker-approved raw HTTP request synchronously on a
    /// bounded SSR worker thread, returning raw HTTP status, headers, and body
    /// bytes for provider-neutral evaluation and capability mediation.
    ///
    /// Defaults to [`SsrHttpOutcome::Defer`] for backwards compatibility with
    /// transports that only implement [`Self::execute_query`].
    fn execute_http(&self, _req: &SsrQueryRequest) -> SsrHttpOutcome {
        SsrHttpOutcome::Defer
    }

    /// Returns `true` when this transport intentionally defers all SSR queries
    /// to browser hydration (e.g., default static-only server mode without a
    /// configured SSR backend transport).
    fn defers_all_queries(&self) -> bool {
        false
    }

    /// Optional viewer JSON fallback for `session_info` and configured host
    /// viewer operations when [`crate::host::SsrHostContext::viewer_json`] is
    /// not explicitly provided.
    fn current_viewer(&self) -> Option<String> {
        None
    }
}

/// Default SSR transport that defers all `OP_QUERY` effects to browser
/// hydration instead of synthesizing artificial `"unavailable"` errors.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeferringSsrTransport;

impl SsrTransport for DeferringSsrTransport {
    fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
        SsrQueryOutcome::Defer
    }

    fn defers_all_queries(&self) -> bool {
        true
    }
}

/// Maps HTTP refusal status codes to Wodget error codes matching
/// `dom_shell/caps.rs::httpRefusalCode`.
pub fn http_refusal_code(status: u16) -> &'static str {
    match status {
        401 => "auth_required",
        403 => "forbidden",
        404 => "not_found",
        409 => "conflict",
        400 | 405 | 412 | 413 | 415 | 422 | 429 => "denied",
        _ => "unavailable",
    }
}

/// Synthetic local-only SSR transport backed by `Arc<Mutex<wodget::fixture::Fixture>>`
/// and `Arc<Mutex<wodget::providers::wire_fixture::Store>>`.
///
/// Supports:
/// - `/api/*` Wire GET routes (with v2 status-to-variant tagged response mapping)
/// - `/demo-api/*` JSON routes (including `__slow__` 250ms artificial latency)
pub struct FixtureSsrTransport {
    fixture: Arc<Mutex<Fixture>>,
    wire: Arc<Mutex<WireFixtureStore>>,
    request_count: Arc<AtomicUsize>,
    viewer_json: Option<String>,
}

impl Default for FixtureSsrTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl FixtureSsrTransport {
    /// Creates a new synthetic fixture transport with fresh in-memory stores.
    pub fn new() -> Self {
        Self {
            fixture: Arc::new(Mutex::new(Fixture::default())),
            wire: Arc::new(Mutex::new(WireFixtureStore::default())),
            request_count: Arc::new(AtomicUsize::new(0)),
            viewer_json: None,
        }
    }

    /// Creates a synthetic fixture transport sharing state and hit counter with
    /// an HTTP server (useful for end-to-end zero-double-fetch verification).
    pub fn from_shared(
        fixture: Arc<Mutex<Fixture>>,
        wire: Arc<Mutex<WireFixtureStore>>,
        request_count: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            fixture,
            wire,
            request_count,
            viewer_json: None,
        }
    }

    /// Attaches an optional synthetic viewer JSON payload returned by [`SsrTransport::current_viewer`].
    pub fn with_viewer_json(mut self, viewer_json: impl Into<String>) -> Self {
        self.viewer_json = Some(viewer_json.into());
        self
    }

    /// Returns the shared `Fixture` handle.
    pub fn fixture(&self) -> Arc<Mutex<Fixture>> {
        Arc::clone(&self.fixture)
    }

    /// Returns the shared `WireFixtureStore` handle.
    pub fn wire(&self) -> Arc<Mutex<WireFixtureStore>> {
        Arc::clone(&self.wire)
    }

    /// Returns the total number of queries executed through this transport.
    pub fn request_count(&self) -> usize {
        self.request_count.load(Ordering::SeqCst)
    }

    /// Returns a handle to the atomic query counter.
    pub fn counter(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.request_count)
    }
}

fn map_wire_response(route: &RouteRule, status: u16, raw_body: &str) -> SsrQueryOutcome {
    if let Some(wire_plan) = &route.wire_plan
        && wire_plan.schema_version == 2
        && !wire_plan.responses.is_empty()
    {
        let Some(receipt) = wire_plan.responses.iter().find(|r| r.status == status) else {
            return SsrQueryOutcome::Error {
                code: "protocol".to_owned(),
                message: format!("unmatched wire status {status}"),
            };
        };
        let payload = match receipt.body.as_str() {
            "empty" => {
                if !raw_body.trim().is_empty() {
                    return SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: "expected empty wire response body".to_owned(),
                    };
                }
                "null".to_owned()
            }
            "json" => raw_body.to_owned(),
            _ => "null".to_owned(),
        };
        return SsrQueryOutcome::Tagged {
            variant: receipt.variant.clone(),
            raw_json: payload,
        };
    }

    if (200..300).contains(&status) {
        SsrQueryOutcome::OkJson(raw_body.to_owned())
    } else {
        SsrQueryOutcome::Error {
            code: http_refusal_code(status).to_owned(),
            message: format!("HTTP {status}"),
        }
    }
}

impl SsrTransport for FixtureSsrTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        self.request_count.fetch_add(1, Ordering::SeqCst);

        if req.path.starts_with("/api/") {
            if req.method != "GET" {
                return SsrQueryOutcome::Error {
                    code: "denied".to_owned(),
                    message: format!("SSR fixture rejects non-GET wire method {}", req.method),
                };
            }
            let result = match self.wire.lock() {
                Ok(store) => store.get(&req.path, &req.query),
                Err(_) => {
                    return SsrQueryOutcome::Error {
                        code: "unavailable".to_owned(),
                        message: "wire fixture lock poisoned".to_owned(),
                    };
                }
            };
            return match result {
                Ok(body) => map_wire_response(&req.route, 200, &body),
                Err(status) => map_wire_response(&req.route, status, ""),
            };
        }

        if req.path.starts_with("/demo-api/") {
            if req.method != "POST" {
                return SsrQueryOutcome::Error {
                    code: "denied".to_owned(),
                    message: format!(
                        "SSR fixture rejects non-POST demo-api method {}",
                        req.method
                    ),
                };
            }
            let body = req.body.as_deref().unwrap_or(b"{}");
            if body.windows(8).any(|w| w == b"__slow__") {
                thread::sleep(Duration::from_millis(250));
            }
            let result = match self.fixture.lock() {
                Ok(store) => store.query_readonly(&req.path, body),
                Err(_) => {
                    return SsrQueryOutcome::Error {
                        code: "unavailable".to_owned(),
                        message: "fixture lock poisoned".to_owned(),
                    };
                }
            };
            return match result {
                Ok(value) => SsrQueryOutcome::OkJson(value.to_string()),
                Err(status) => SsrQueryOutcome::Error {
                    code: http_refusal_code(status).to_owned(),
                    message: format!("HTTP {status}"),
                },
            };
        }

        SsrQueryOutcome::Error {
            code: "not_found".to_owned(),
            message: format!("no synthetic fixture route for {}", req.path),
        }
    }

    fn execute_http(&self, req: &SsrQueryRequest) -> SsrHttpOutcome {
        self.request_count.fetch_add(1, Ordering::SeqCst);
        let json_headers = || vec![("content-type".to_owned(), "application/json".to_owned())];

        if req.path.starts_with("/api/") {
            if req.method != "GET" {
                return SsrHttpOutcome::Error {
                    code: "denied".to_owned(),
                    message: format!("SSR fixture rejects non-GET wire method {}", req.method),
                };
            }
            let result = match self.wire.lock() {
                Ok(store) => store.get(&req.path, &req.query),
                Err(_) => {
                    return SsrHttpOutcome::Error {
                        code: "unavailable".to_owned(),
                        message: "wire fixture lock poisoned".to_owned(),
                    };
                }
            };
            return match result {
                Ok(body) => SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: json_headers(),
                    body: body.into_bytes(),
                }),
                Err(status) => SsrHttpOutcome::Response(SsrHttpResponse {
                    status,
                    headers: json_headers(),
                    body: Vec::new(),
                }),
            };
        }

        if req.path.starts_with("/demo-api/") {
            if req.method != "POST" {
                return SsrHttpOutcome::Error {
                    code: "denied".to_owned(),
                    message: format!(
                        "SSR fixture rejects non-POST demo-api method {}",
                        req.method
                    ),
                };
            }
            let body = req.body.as_deref().unwrap_or(b"{}");
            if body.windows(8).any(|w| w == b"__slow__") {
                thread::sleep(Duration::from_millis(250));
            }
            let result = match self.fixture.lock() {
                Ok(store) => store.query_readonly(&req.path, body),
                Err(_) => {
                    return SsrHttpOutcome::Error {
                        code: "unavailable".to_owned(),
                        message: "fixture lock poisoned".to_owned(),
                    };
                }
            };
            return match result {
                Ok(value) => SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: json_headers(),
                    body: value.to_string().into_bytes(),
                }),
                Err(status) => SsrHttpOutcome::Response(SsrHttpResponse {
                    status,
                    headers: json_headers(),
                    body: Vec::new(),
                }),
            };
        }

        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 404,
            headers: json_headers(),
            body: Vec::new(),
        })
    }

    fn current_viewer(&self) -> Option<String> {
        self.viewer_json.clone()
    }
}

type QueryClosure = Box<dyn Fn(&SsrQueryRequest) -> SsrQueryOutcome + Send + Sync>;
type HttpClosure = Box<dyn Fn(&SsrQueryRequest) -> SsrHttpOutcome + Send + Sync>;

/// Deterministic closure-backed [`SsrTransport`] for unit and integration tests.
pub struct ClosureSsrTransport {
    handler: QueryClosure,
    http_handler: Option<HttpClosure>,
    viewer_json: Option<String>,
}

impl ClosureSsrTransport {
    /// Creates a new closure-backed transport.
    pub fn new<F>(handler: F) -> Self
    where
        F: Fn(&SsrQueryRequest) -> SsrQueryOutcome + Send + Sync + 'static,
    {
        Self {
            handler: Box::new(handler),
            http_handler: None,
            viewer_json: None,
        }
    }

    /// Attaches an optional raw HTTP handler returned by [`SsrTransport::execute_http`].
    pub fn with_http_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(&SsrQueryRequest) -> SsrHttpOutcome + Send + Sync + 'static,
    {
        self.http_handler = Some(Box::new(handler));
        self
    }

    /// Attaches an optional viewer JSON payload returned by [`SsrTransport::current_viewer`].
    pub fn with_viewer_json(mut self, viewer_json: impl Into<String>) -> Self {
        self.viewer_json = Some(viewer_json.into());
        self
    }
}

impl SsrTransport for ClosureSsrTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        (self.handler)(req)
    }

    fn execute_http(&self, req: &SsrQueryRequest) -> SsrHttpOutcome {
        match &self.http_handler {
            Some(handler) => handler(req),
            None => SsrHttpOutcome::Defer,
        }
    }

    fn current_viewer(&self) -> Option<String> {
        self.viewer_json.clone()
    }
}

/// Deterministic closure-backed raw HTTP [`SsrTransport`] for provider-neutral
/// and capability unit/integration tests.
pub struct ClosureHttpSsrTransport {
    http_handler: HttpClosure,
    query_handler: Option<QueryClosure>,
    viewer_json: Option<String>,
}

impl ClosureHttpSsrTransport {
    /// Creates a new closure-backed raw HTTP transport.
    pub fn new<F>(http_handler: F) -> Self
    where
        F: Fn(&SsrQueryRequest) -> SsrHttpOutcome + Send + Sync + 'static,
    {
        Self {
            http_handler: Box::new(http_handler),
            query_handler: None,
            viewer_json: None,
        }
    }

    /// Attaches an optional structured query handler returned by [`SsrTransport::execute_query`].
    pub fn with_query_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(&SsrQueryRequest) -> SsrQueryOutcome + Send + Sync + 'static,
    {
        self.query_handler = Some(Box::new(handler));
        self
    }

    /// Attaches an optional viewer JSON payload returned by [`SsrTransport::current_viewer`].
    pub fn with_viewer_json(mut self, viewer_json: impl Into<String>) -> Self {
        self.viewer_json = Some(viewer_json.into());
        self
    }
}

impl SsrTransport for ClosureHttpSsrTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        match &self.query_handler {
            Some(handler) => handler(req),
            None => SsrQueryOutcome::Defer,
        }
    }

    fn execute_http(&self, req: &SsrQueryRequest) -> SsrHttpOutcome {
        (self.http_handler)(req)
    }

    fn current_viewer(&self) -> Option<String> {
        self.viewer_json.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wodget::wasm::{WireGrant, WirePlan};

    fn dummy_req(method: &str, path: &str, body: Option<Vec<u8>>) -> SsrQueryRequest {
        SsrQueryRequest {
            effect_id: 1,
            url: path.to_owned(),
            path: path.to_owned(),
            query: String::new(),
            method: method.to_owned(),
            headers: BTreeMap::new(),
            body,
            route: RouteRule {
                slot: 0,
                binding: "test".to_owned(),
                export: None,
                transport: Some("neutral".to_owned()),
                destination: None,
                origin: None,
                local_only: false,
                plan_digest: None,
                path: path.to_owned(),
                method: method.to_owned(),
                method_code: 0,
                kind: "query".to_owned(),
                ndjson: false,
                operations: vec!["op".to_owned()],
                request_bytes: 1024,
                response_bytes: 4096,
                max_response_headers: None,
                query_params: Vec::new(),
                deadline_ms: None,
                stream_limits: None,
                neutral_responses: Vec::new(),
                credential_headers: BTreeMap::new(),
                grant: WireGrant {
                    actor: 1,
                    capability: 0,
                    binding: 0,
                    export: 0,
                    plan: 0,
                    kind: 0,
                },
                plan: WirePlan {
                    origin: 1,
                    method: 0,
                    credentials: 0,
                    request_bytes: 1024,
                    fields: Vec::new(),
                },
                wire_plan: None,
            },
            origin: None,
            deadline_ms: 250,
        }
    }

    #[test]
    fn default_execute_http_defers() {
        let req = dummy_req("GET", "/api/items", None);
        assert_eq!(
            DeferringSsrTransport.execute_http(&req),
            SsrHttpOutcome::Defer
        );
        let closure = ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer);
        assert_eq!(closure.execute_http(&req), SsrHttpOutcome::Defer);
    }

    #[test]
    fn closure_http_and_builder_return_raw_responses() {
        let req = dummy_req("GET", "/v1/items", None);
        let t1 = ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer).with_http_handler(|r| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: format!("{{\"path\":\"{}\"}}", r.path).into_bytes(),
            })
        });
        assert!(matches!(
            t1.execute_http(&req),
            SsrHttpOutcome::Response(SsrHttpResponse { status: 200, .. })
        ));

        let t2 = ClosureHttpSsrTransport::new(|_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 201,
                headers: vec![("x-custom".to_owned(), "ok".to_owned())],
                body: b"{\"ok\":true}".to_vec(),
            })
        });
        assert_eq!(t2.execute_query(&req), SsrQueryOutcome::Defer);
        assert!(matches!(
            t2.execute_http(&req),
            SsrHttpOutcome::Response(SsrHttpResponse { status: 201, .. })
        ));
    }

    #[test]
    fn fixture_execute_http_handles_api_and_demo_api_routes() {
        let fixture = FixtureSsrTransport::new();
        // /api/* non-GET rejected
        let bad_api = dummy_req("POST", "/api/todos", Some(b"{}".to_vec()));
        assert!(matches!(
            fixture.execute_http(&bad_api),
            SsrHttpOutcome::Error { code, .. } if code == "denied"
        ));
        // /demo-api/* non-POST rejected
        let bad_demo = dummy_req("GET", "/demo-api/projects", None);
        assert!(matches!(
            fixture.execute_http(&bad_demo),
            SsrHttpOutcome::Error { code, .. } if code == "denied"
        ));
        // Unknown path returns raw 404 response
        let unknown = dummy_req("GET", "/unknown", None);
        assert!(matches!(
            fixture.execute_http(&unknown),
            SsrHttpOutcome::Response(SsrHttpResponse { status: 404, .. })
        ));
        assert_eq!(fixture.request_count(), 3);
    }

    #[test]
    fn fixture_execute_http_happy_paths_and_readonly_refusal() {
        let fixture = FixtureSsrTransport::new();

        // Happy path: GET /api/* wire fixture route
        let api_req = dummy_req("GET", "/api/companies", None);
        match fixture.execute_http(&api_req) {
            SsrHttpOutcome::Response(resp) => {
                assert_eq!(resp.status, 200);
                assert!(
                    resp.headers
                        .iter()
                        .any(|(k, v)| k == "content-type" && v == "application/json")
                );
                let body = String::from_utf8(resp.body).expect("utf8 api response");
                assert!(
                    body.contains("Synthetic Company"),
                    "expected synthetic company JSON, got: {body}"
                );
            }
            other => panic!("expected 200 Response for GET /api/companies, got {other:?}"),
        }

        // Happy path: POST /demo-api/* read-only fixture route
        let demo_get = dummy_req(
            "POST",
            "/demo-api/get_company",
            Some(br#"{"id":"company-01"}"#.to_vec()),
        );
        match fixture.execute_http(&demo_get) {
            SsrHttpOutcome::Response(resp) => {
                assert_eq!(resp.status, 200);
                assert!(
                    resp.headers
                        .iter()
                        .any(|(k, v)| k == "content-type" && v == "application/json")
                );
                let body = String::from_utf8(resp.body).expect("utf8 demo-api response");
                assert!(
                    body.contains("company-01"),
                    "expected company-01 payload, got: {body}"
                );
            }
            other => panic!("expected 200 Response for POST /demo-api/get_company, got {other:?}"),
        }

        // Read-only refusal: POST /demo-api/delete_company must return HTTP 405 and NOT mutate state
        let demo_del = dummy_req(
            "POST",
            "/demo-api/delete_company",
            Some(br#"{"id":"company-01"}"#.to_vec()),
        );
        match fixture.execute_http(&demo_del) {
            SsrHttpOutcome::Response(resp) => {
                assert_eq!(
                    resp.status, 405,
                    "read-only execute_http must refuse delete_company with HTTP 405"
                );
            }
            other => panic!("expected 405 Response for delete_company, got {other:?}"),
        }

        // Confirm company-01 still exists after refused delete_company
        match fixture.execute_http(&demo_get) {
            SsrHttpOutcome::Response(resp) => {
                assert_eq!(
                    resp.status, 200,
                    "company-01 must remain intact after read-only delete_company refusal"
                );
            }
            other => panic!("expected 200 Response confirming company-01 intact, got {other:?}"),
        }
        assert_eq!(fixture.request_count(), 4);
    }
}
