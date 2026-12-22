//! Pluggable SSR query transport abstraction (`SsrTransport`), synthetic
//! local-only fixture transport (`FixtureSsrTransport`), and closure-backed
//! test transport (`ClosureSsrTransport`).

use std::{
    collections::BTreeMap,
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

/// Canonical broker-verified query request handed to [`SsrTransport::execute_query`].
///
/// Constructed *after* `fetch-broker-wasm` returns `Observation::Dispatch`
/// (tag 4) so unapproved paths, methods, origins, or parameters never reach
/// the transport.
#[derive(Clone, Debug)]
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
    /// Canonical lowercase headers (including any forwarded host headers).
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

/// Pluggable read-only SSR query transport.
///
/// Only broker-approved `OP_QUERY` (`op_kind == 0`) effects are ever passed to
/// `execute_query`. Mutations (`OP_MUTATION`) and streams (`OP_STREAM`) are
/// strictly deferred to the browser client.
pub trait SsrTransport: Send + Sync {
    /// Executes a single broker-approved query request synchronously on a
    /// bounded SSR worker thread.
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome;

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

    fn current_viewer(&self) -> Option<String> {
        self.viewer_json.clone()
    }
}

type QueryClosure = Box<dyn Fn(&SsrQueryRequest) -> SsrQueryOutcome + Send + Sync>;

/// Deterministic closure-backed [`SsrTransport`] for unit and integration tests.
pub struct ClosureSsrTransport {
    handler: QueryClosure,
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
            viewer_json: None,
        }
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

    fn current_viewer(&self) -> Option<String> {
        self.viewer_json.clone()
    }
}
