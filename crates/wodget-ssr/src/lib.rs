//! Standalone and embedded provider-neutral chunked HTML streaming SSR library
//! for Wodget WebAssembly bundles (Option A bytecode interpreter + Option B
//! AOT-ready C-ABI traits, host credential injection, trusted-host & confined
//! WASM capabilities, and executor-agnostic async streaming).
//!
//! All SSR orchestration lives in `#![forbid(unsafe_code)]` Rust. Per-request
//! isolation is enforced by constructing fresh [`InProcessActorEngine`] and
//! [`InProcessBrokerEngine`] instances for every page request, mediating every
//! read-only `OP_QUERY` through the Verus-verified `fetch-boundary-checked`
//! broker, and strictly deferring mutations, streams, timers, and browser-only
//! host operations to the browser client.

#![forbid(unsafe_code)]

pub mod async_stream;
pub mod capabilities;
pub mod engine;
pub mod host;
pub mod http;
pub mod stream;
pub mod transport;

pub use async_stream::{
    AcquirePermitFuture, AsyncSsrCapabilityRegistry, AsyncSsrMediatedFetcher, AsyncSsrOutput,
    AsyncSsrRequest, AsyncSsrTransport, AsyncSsrTrustedCapability, AsyncSsrTrustedContext,
    BoundedChunkReceiver, BoundedChunkSender, CancelledFuture, SsrCancellationToken,
    SsrConcurrencyLimiter, SsrConcurrencyPermit, SyncTransportAdapter, VecAsyncOutput,
    bounded_chunk_channel, stream_page_async, stream_page_async_with_engines,
    stream_page_prepared_async,
};
pub use capabilities::{
    CachedWasmCapabilityFactory, CanonicalCapRequest, CanonicalRequestError,
    ClosureTrustedCapability, CompiledWasmCapabilityModule, DEFAULT_MAX_RESPONSE_HEADERS,
    DEFAULT_WASM_CAP_IMPORTS, DeclarativeHttpCapability, HttpCapabilityPlan,
    InProcessGatewayCapability, NEUTRAL_MAX_TRANSPORT_URL_BYTES, NeutralEvalResult,
    NormalizedCapRequest, ProviderCapabilityFactory, SsrCapabilityRegistry, SsrMediatedFetchError,
    SsrMediatedFetchRequest, SsrMediatedFetcher, SsrTrustedCapability, SsrTrustedContext,
    TrustedContractKey, WIRE_MAX_ROUTE_URL_BYTES, WasmCapGuard, WasmCapabilityBackend,
    WasmCapabilityFactory, WasmCapabilityInstance, WasmCapabilityModuleCache,
    WasmCapabilityModuleKey, build_canonical_cap_request, build_canonical_fetch_request,
    check_canonical_request_byte_budget, check_request_byte_budget, decode_strict_cap_failure,
    evaluate_neutral_response, get_response_header, get_route_response_limit,
    has_complete_neutral_response, has_neutral_evaluator, is_safe_wire_path_segment,
    matches_neutral_completion, measure_response_headers, neutral_headers_match,
    resolve_neutral_query_response, sha256_hex, validate_wasm_cap_pins,
};
pub use engine::{ActorEngine, BrokerEngine, InProcessActorEngine, InProcessBrokerEngine};
pub use host::{
    AsyncSsrCredentialMode, AsyncSsrCredentialProvider, ClosureCredentialProvider,
    ResourceAdmissionHook, SsrCredentialError, SsrCredentialMap, SsrCredentialMode,
    SsrCredentialModeKind, SsrCredentialProvider, SsrCredentialRequest, SsrHostContext,
    SsrPageOptions, SsrResourceAdmission, SsrResourceAdmissionRequest,
    SyncCredentialProviderAdapter,
};
pub use http::{
    ApiResponse, ChunkedWriter, FixtureApiHandler, HostContextFactory, HttpApiHandler,
    RunningSsrServer, SsrHttpServerConfig, SsrServerOptions, handle_http_bytes, serve_blocking,
    spawn_ssr_server,
};
pub use stream::{
    MAX_ACTOR_REPLAY_STEPS, MAX_SSR_REPLAY_STEPS, PreparedBundle, PrerenderedPage,
    RelayWorkCounters, ServedAsset, SsrBundle, SsrContextValidator, SsrRequest, SsrStreamReport,
    build_ssr_context, build_wasm_csp, build_wasm_csp_with_asset_origins, is_valid_csp_origin,
    next_dom_prefix, parse_route_url, prerender_route, safe_root_wasm_filename, stream_page,
    stream_page_prepared,
};
pub use transport::{
    ClosureHttpSsrTransport, ClosureSsrTransport, DeferringSsrTransport, FixtureSsrTransport,
    SsrHttpOutcome, SsrHttpRequest, SsrHttpResponse, SsrQueryOutcome, SsrQueryRequest,
    SsrTransport, http_refusal_code,
};
