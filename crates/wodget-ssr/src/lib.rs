//! Standalone program-agnostic chunked HTML streaming SSR host for Wodget
//! WebAssembly bundles (Option A bytecode interpreter + Option B AOT-ready
//! C-ABI traits and Corollary Platform host hooks).
//!
//! All SSR orchestration lives in `#![forbid(unsafe_code)]` Rust. Per-request
//! isolation is enforced by constructing fresh [`InProcessActorEngine`] and
//! [`InProcessBrokerEngine`] instances for every page request, mediating every
//! read-only `OP_QUERY` through the Verus-verified `fetch-boundary-checked`
//! broker, and strictly deferring mutations, streams, timers, and browser-only
//! host operations to the browser client.

#![forbid(unsafe_code)]

pub mod corollary;
pub mod engine;
pub mod http;
pub mod stream;
pub mod transport;

pub use corollary::CorollaryHostContext;
pub use engine::{ActorEngine, BrokerEngine, InProcessActorEngine, InProcessBrokerEngine};
pub use http::{
    ApiResponse, ChunkedWriter, CorollaryContextFactory, FixtureApiHandler, HttpApiHandler,
    RunningSsrServer, SsrServerOptions, handle_http_bytes, serve_blocking, spawn_ssr_server,
};
pub use stream::{
    PrerenderedPage, ServedAsset, SsrBundle, SsrRequest, SsrStreamReport, build_ssr_context,
    build_wasm_csp, is_valid_csp_origin, next_dom_prefix, parse_route_url, prerender_route,
    safe_root_wasm_filename, stream_page,
};
pub use transport::{
    ClosureSsrTransport, DeferringSsrTransport, FixtureSsrTransport, SsrQueryOutcome,
    SsrQueryRequest, SsrTransport, http_refusal_code,
};
