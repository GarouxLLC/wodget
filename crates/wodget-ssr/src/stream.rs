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
    capabilities::{
        NeutralEvalResult, NormalizedCapRequest, SsrCapabilityRegistry, SsrMediatedFetchError,
        SsrMediatedFetchRequest, SsrMediatedFetcher, SsrTrustedCapability, SsrTrustedContext,
        WasmCapGuard, WasmCapabilityFactory, build_canonical_cap_request,
        build_canonical_fetch_request, check_canonical_request_byte_budget,
        decode_strict_cap_failure, evaluate_neutral_response, get_route_response_limit,
        has_neutral_evaluator, matches_neutral_completion, measure_response_headers,
        resolve_neutral_query_response, sha256_hex, validate_wasm_cap_pins,
    },
    engine::{ActorEngine, BrokerEngine, InProcessActorEngine},
    host::{
        ResolvedPageOptions, SsrCredentialMode, SsrCredentialProvider, SsrCredentialRequest,
        SsrHostContext, SsrPageOptions, SsrResourceAdmission, SsrResourceAdmissionRequest,
        is_valid_html_data_attr_name, is_valid_html_data_attr_value, is_valid_http_header_value,
        prevalidate_credential_route, validate_and_prepare_credential_headers,
    },
    transport::{
        SsrHttpOutcome, SsrHttpResponse, SsrQueryOutcome, SsrQueryRequest, SsrTransport,
        http_refusal_code,
    },
};
use actor_broker_checked::relay::{InvalidationEdge, RelayEdge, StoreReadGrant, StoreWriteGrant};
use actor_broker_checked::ssr_mediation::{
    EffectDisposition as VerifiedEffectDisposition, ReplayErrorAction, ReplayErrorClass,
    SsrEffectDecision, SsrOpKind, admit_forward_header as verified_admit_forward_header,
    admit_ssr_replay_store_entry_sorted_counted as verified_admit_ssr_replay_store_entry_sorted_counted,
    can_transition_disposition as verified_can_transition_disposition,
    classify_replay_error as verified_classify_replay_error,
    classify_ssr_effect as verified_classify_ssr_effect,
    is_sorted_read_grants_exec as verified_is_sorted_read_grants_exec,
    is_terminal_disposition as verified_is_terminal_disposition,
};
use actor_wasm_runtime::{
    ir_bin::{
        CAP_ISOLATED_BIND, CAP_NEEDS_WIR, CAP_SSR_HTML, ERR_RUNTIME, EffectIntent, OP_MUTATION,
        OP_QUERY, OP_STREAM, SsrActorExternalOp, SsrChunk, SsrContext, SsrResponseFrame,
        SsrRouteOp, StoreUpdateRef, WIR_CONV_VERSION, WIR_MAGIC, WIR_PROFILE_VERSION,
        WIR_STORE_SCHEMA_VERSION, WIR_VERSION_V1, WIR_VERSION_V6, decode_ssr_frame_with_profile,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_deliver_store_update_batch_into,
            encode_deliver_tagged_response, encode_ssr_context,
        },
        is_valid_slot_name,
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
use fetch_broker_wasm::unified::{
    InitRelaysInput, RouteStoreWriteBatchInput, RouteStoreWriteBatchItem,
    decode_route_store_write_batch_output, try_encode_init_relays,
    try_encode_route_store_write_batch,
};
use fetch_broker_wasm::wire::{
    CHANNEL_HEADER, CHANNEL_PATH, METHOD_DELETE, METHOD_GET, METHOD_PATCH, METHOD_POST, METHOD_PUT,
    OBS_DISPATCH, ORIGIN_SAME, decode_observation, encode_check_plan, encode_frame, encode_init,
    push_header_fields, push_optional_query_fields, push_query_fields,
};
use gateway_capability_wasm::engine::{
    ERR_LIMIT_EXCEEDED, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_NEED_TRANSPORT, STATUS_OK,
};
use serde::Serialize;
use serde_json::{Map as JsonMap, Value as JsonValue};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fmt, fs,
    io::{self, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use wodget::{
    assets::bundle::AssetKind,
    wasm::{
        ActorGrantEntry, ActorIsolationMode, ActorModuleRef, CapabilityBindingEntry,
        LayoutManifestNode, RelayManifest, RouteRule, ValueProfile, WasmBundle, WasmManifest,
        WireGrant, escape_json_for_html_script, render_layout_html,
    },
    web::ApplicationBase,
};

const WORK_LIMIT: usize = 500_000;
const MAX_MANIFEST_BYTES: usize = 2_000_000;
const MAX_ASSET_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONCURRENT_SSR_QUERIES: usize = 16;
const MAX_GLOBAL_SSR_QUERY_THREADS: usize = 64;
/// Maximum replay steps admitted for any single actor's SSR hydration replay
/// history (external responses, store updates, and atomic batch items),
/// matching `dom_shell/hydrate.rs` (`1024`).
pub const MAX_ACTOR_REPLAY_STEPS: usize = 1024;
/// Aggregate maximum replay steps admitted across all actors in a single SSR
/// request (bounds total cross-actor fan-out work while allowing individual
/// actors in multi-actor bundles to reach [`MAX_ACTOR_REPLAY_STEPS`]).
pub const MAX_SSR_REPLAY_STEPS: usize = 16 * MAX_ACTOR_REPLAY_STEPS;
const MAX_RETAINED_WIRE_SCRATCH_BYTES: usize = 64 * 1024;
const WIRE_MAX_ROUTE_URL_BYTES: usize = 8192;
const NEUTRAL_MAX_TRANSPORT_URL_BYTES: usize = 65_536;
const DEFAULT_SSR_DEADLINE_MS: u64 = 250;
pub(crate) const MAX_SSR_DEADLINE_MS: u64 = 60_000;
pub(crate) const MAX_ACTOR_REPLAY_STEPS_CRATE: usize = MAX_ACTOR_REPLAY_STEPS;
pub(crate) const MAX_SSR_REPLAY_STEPS_CRATE: usize = MAX_SSR_REPLAY_STEPS;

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

/// Immutable, pre-validated SSR bundle prepared once and shared safely across
/// concurrent requests (Sec. 12).
///
/// Performs bundle loading, SSR compatibility checks, WIR header validation,
/// CSP construction, manifest WASM pin checks, broker init/plan encoding, and
/// deterministic `deployment_digest` computation ONCE at startup while every
/// request still constructs fresh isolated actor, broker, invocation,
/// credential, replay, and cancellation state.
#[derive(Clone, Debug)]
pub struct PreparedBundle {
    inner: Arc<PreparedBundleInner>,
}

#[derive(Debug)]
struct PreparedBundleInner {
    bundle: SsrBundle,
    deployment_digest: String,
    broker_init_bytes: Vec<u8>,
    broker_check_plan_bytes: Vec<u8>,
    broker_init_relays_bytes: Option<Vec<u8>>,
    relay_meta: Option<Arc<RelayRuntimeMeta>>,
    runtime_profile: RuntimeValueProfile,
}

fn compute_deployment_digest(bundle: &SsrBundle) -> String {
    let mut hasher = Sha256::new();
    let feed = |h: &mut Sha256, tag: &[u8], data: &[u8]| {
        h.update(tag);
        h.update((data.len() as u64).to_le_bytes());
        h.update(data);
    };
    feed(&mut hasher, b"manifest:", bundle.manifest_json.as_bytes());
    if let Some(wir) = &bundle.wir_bytes {
        feed(&mut hasher, b"wir:", wir);
    }
    feed(&mut hasher, b"css:", bundle.app_css.as_bytes());
    feed(&mut hasher, b"dom_shell:", bundle.dom_shell_mjs.as_bytes());
    if let Some(swap) = &bundle.stream_swap_mjs {
        feed(&mut hasher, b"stream_swap:", swap.as_bytes());
    }
    for (name, bytes) in &bundle.wasm_files {
        feed(&mut hasher, b"wasm_name:", name.as_bytes());
        feed(&mut hasher, b"wasm_bytes:", bytes);
    }
    for (name, asset) in &bundle.assets {
        feed(&mut hasher, b"asset_name:", name.as_bytes());
        feed(&mut hasher, b"asset_mime:", asset.mime.as_bytes());
        feed(&mut hasher, b"asset_bytes:", &asset.bytes);
    }
    let digest = hasher.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in &digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn pre_encode_broker_startup(bundle: &SsrBundle) -> (Vec<u8>, Vec<u8>) {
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
    (init_bytes, check_bytes)
}

fn validate_manifest_wasm_pins(manifest: &WasmManifest) -> io::Result<()> {
    for cap in &manifest.capabilities.approved {
        if cap.trust == "confined_wasm" {
            let Some(digest) = cap
                .source_digest
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "CAP_DIGEST_MISMATCH: confined_wasm binding {:?} missing manifest source_digest pin",
                        cap.binding
                    ),
                ));
            };
            let lower = digest.to_ascii_lowercase();
            if lower.len() != 64
                || !lower
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "CAP_DIGEST_MISMATCH: confined_wasm binding {:?} has invalid source_digest pin",
                        cap.binding
                    ),
                ));
            }
        }
    }
    Ok(())
}

impl PreparedBundle {
    /// Loads and validates a bundle directory from disk once.
    pub fn from_dir(dir: &Path) -> io::Result<Self> {
        let bundle = SsrBundle::load_from_dir(dir)?;
        Self::from_bundle(bundle)
    }

    /// Compiles/loads an in-memory [`WasmBundle`] into a [`PreparedBundle`] once.
    pub fn from_wasm_bundle(bundle: &WasmBundle) -> io::Result<Self> {
        let ssr = SsrBundle::from_wasm_bundle(bundle)?;
        Self::from_bundle(ssr)
    }

    /// Validates an [`SsrBundle`] once and builds an immutable [`PreparedBundle`].
    pub fn from_bundle(bundle: SsrBundle) -> io::Result<Self> {
        bundle.validate_ssr_compatible()?;
        if let Some(wir) = bundle.wir_bytes.as_deref() {
            validate_wir_header(wir, bundle.manifest.value_profile)?;
        }
        // Re-validate CSP origins in case the bundle was constructed manually.
        let has_fonts = bundle
            .manifest
            .assets
            .values()
            .any(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"));
        let _ = build_wasm_csp(has_fonts, &bundle.manifest.origins)?;
        validate_manifest_portable_paths(&bundle.manifest)?;
        validate_manifest_layout_and_surfaces(&bundle.manifest)?;
        validate_manifest_actor_modules(&bundle.manifest)?;
        validate_bundle_actor_module_binaries(&bundle)?;
        validate_manifest_wasm_pins(&bundle.manifest)?;
        let deployment_digest = compute_deployment_digest(&bundle);
        let (broker_init_bytes, broker_check_plan_bytes) = pre_encode_broker_startup(&bundle);
        let broker_init_relays_bytes = pre_encode_broker_relays(&bundle)?;
        let relay_meta = build_relay_runtime_meta(&bundle)?.map(Arc::new);
        let runtime_profile = match bundle.manifest.value_profile {
            ValueProfile::Complete => RuntimeValueProfile::Complete,
            ValueProfile::Bounded => RuntimeValueProfile::Bounded,
        };
        Ok(Self {
            inner: Arc::new(PreparedBundleInner {
                bundle,
                deployment_digest,
                broker_init_bytes,
                broker_check_plan_bytes,
                broker_init_relays_bytes,
                relay_meta,
                runtime_profile,
            }),
        })
    }

    /// Returns the deterministic lowercase hex SHA-256 digest of this deployment bundle.
    pub fn deployment_digest(&self) -> &str {
        &self.inner.deployment_digest
    }

    /// Returns the underlying immutable [`SsrBundle`].
    pub fn bundle(&self) -> &SsrBundle {
        &self.inner.bundle
    }

    /// Returns the validated [`WasmManifest`].
    pub fn manifest(&self) -> &WasmManifest {
        &self.inner.bundle.manifest
    }

    /// Returns the validated Content-Security-Policy string.
    pub fn csp(&self) -> &str {
        &self.inner.bundle.csp
    }

    /// Validates every registered `confined_wasm` factory in `registry` against
    /// this bundle's authoritative manifest pins up front.
    pub fn validate_capability_registry(&self, registry: &SsrCapabilityRegistry) -> io::Result<()> {
        for approved in &self.inner.bundle.manifest.capabilities.approved {
            if approved.trust != "confined_wasm" {
                continue;
            }
            if let Some(factory) = registry.lookup_wasm(Some(&approved.binding), "") {
                validate_wasm_cap_pins(approved, factory.as_ref())
                    .map_err(|msg| io::Error::new(io::ErrorKind::InvalidData, msg))?;
            }
            for op in &approved.operations {
                if let Some(factory) = registry.lookup_wasm(Some(&approved.binding), op) {
                    validate_wasm_cap_pins(approved, factory.as_ref())
                        .map_err(|msg| io::Error::new(io::ErrorKind::InvalidData, msg))?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn broker_init_bytes(&self) -> &[u8] {
        &self.inner.broker_init_bytes
    }

    pub(crate) fn broker_check_plan_bytes(&self) -> &[u8] {
        &self.inner.broker_check_plan_bytes
    }

    pub(crate) fn broker_init_relays_bytes(&self) -> Option<&[u8]> {
        self.inner.broker_init_relays_bytes.as_deref()
    }

    pub(crate) fn relay_meta(&self) -> Option<Arc<RelayRuntimeMeta>> {
        self.inner.relay_meta.as_ref().map(Arc::clone)
    }

    pub(crate) fn runtime_profile(&self) -> RuntimeValueProfile {
        self.inner.runtime_profile
    }
}

/// Optional host predicate polled during rendering to abort if the request's
/// host session or execution context becomes invalid (Sec. 11).
pub type SsrContextValidator = Arc<dyn Fn() -> bool + Send + Sync>;

/// Per-request SSR parameters.
#[derive(Clone)]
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
    /// Optional registry of host-supplied `trusted_host` and `confined_wasm`
    /// SSR capabilities.
    pub capabilities: Option<Arc<SsrCapabilityRegistry>>,
    /// Host page shell options (custom bootstrap, `autostart`, stylesheets,
    /// independent `application_base` and `asset_base`).
    pub page_options: SsrPageOptions,
    /// Host credential injection / in-process authorization mode.
    pub credential_mode: SsrCredentialMode,
    /// Host SSR response/replay resource admission budgets.
    pub resource_admission: SsrResourceAdmission,
    /// Optional host session/context validity predicate polled during rendering.
    pub context_validator: Option<SsrContextValidator>,
}

impl fmt::Debug for SsrRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SsrRequest")
            .field("path", &self.path)
            .field("query", &self.query)
            .field("dom_prefix", &self.dom_prefix)
            .field("ssr_deadline_ms", &self.ssr_deadline_ms)
            .field("host", &self.host)
            .field("capabilities", &self.capabilities)
            .field("page_options", &self.page_options)
            .field("credential_mode", &self.credential_mode)
            .field("resource_admission", &self.resource_admission)
            .field("has_context_validator", &self.context_validator.is_some())
            .finish()
    }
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
            capabilities: None,
            page_options: SsrPageOptions::default(),
            credential_mode: SsrCredentialMode::None,
            resource_admission: SsrResourceAdmission::default(),
            context_validator: None,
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

    /// Attaches a registry of host-supplied `trusted_host` and `confined_wasm`
    /// SSR capabilities.
    pub fn with_capabilities(
        mut self,
        capabilities: impl Into<Arc<SsrCapabilityRegistry>>,
    ) -> Self {
        self.capabilities = Some(capabilities.into());
        self
    }

    /// Sets the full [`SsrPageOptions`] for this request.
    pub fn with_page_options(mut self, page_options: SsrPageOptions) -> Self {
        self.page_options = page_options;
        self
    }

    /// Sets `data-wodget-autostart` for this request.
    pub fn with_autostart(mut self, autostart: bool) -> Self {
        self.page_options.autostart = autostart;
        self
    }

    /// Sets a custom external ES bootstrap module for this request and disables
    /// `autostart` so `dom-shell.mjs` does not race with the bootstrap module.
    pub fn with_bootstrap_module(mut self, module: impl Into<String>) -> Self {
        self.page_options = self.page_options.with_bootstrap_module(module);
        self
    }

    /// Appends a host-supplied stylesheet to `<head>` for this request.
    pub fn with_stylesheet(mut self, stylesheet: impl Into<String>) -> Self {
        self.page_options.stylesheets.push(stylesheet.into());
        self
    }

    /// Overrides the application navigation base path (`data-app-base`).
    pub fn with_application_base(mut self, base: impl Into<String>) -> Self {
        self.page_options.application_base = Some(base.into());
        self
    }

    /// Sets an independent immutable asset base (`data-wodget-asset-base`).
    pub fn with_asset_base(mut self, base: impl Into<String>) -> Self {
        self.page_options.asset_base = Some(base.into());
        self
    }

    /// Sets the host credential injection / authorization mode.
    pub fn with_credential_mode(mut self, mode: SsrCredentialMode) -> Self {
        self.credential_mode = mode;
        self
    }

    /// Sets a synchronous [`SsrCredentialProvider`] (`SsrCredentialMode::HttpHeaders`).
    pub fn with_credential_provider(mut self, provider: Arc<dyn SsrCredentialProvider>) -> Self {
        self.credential_mode = SsrCredentialMode::HttpHeaders(provider);
        self
    }

    /// Opts into [`SsrCredentialMode::InProcessAuthorized`] for registered
    /// native Rust `trusted_host` capabilities.
    pub fn with_in_process_authorized(mut self) -> Self {
        self.credential_mode = SsrCredentialMode::InProcessAuthorized;
        self
    }

    /// Attaches host SSR response/replay resource admission budgets.
    pub fn with_resource_admission(mut self, admission: SsrResourceAdmission) -> Self {
        self.resource_admission = admission;
        self
    }

    /// Attaches a host session/context validity predicate polled during rendering.
    pub fn with_context_validator<F>(mut self, validator: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.context_validator = Some(Arc::new(validator));
        self
    }
}

/// Summary telemetry produced by [`stream_page`], [`stream_page_prepared`], and
/// [`crate::async_stream::stream_page_async`].
///
/// Strictly non-sensitive metrics (never contains credential values, headers, or
/// user payloads).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SsrStreamReport {
    /// Total logical flushes written (`1` shell + `update_chunks` + `1` final).
    pub chunks_flushed: usize,
    /// Number of mid-stream update chunks flushed (swap templates + replay scripts).
    pub update_chunks: usize,
    /// Number of `OP_QUERY` effects opened in the broker and dispatched to SSR
    /// execution (including `SsrTransport`, `trusted_host`, and `confined_wasm`
    /// capabilities; decremented if execution returns `Defer`).
    pub queries_dispatched: usize,
    /// Number of queries that completed before `ssr_deadline_ms` and were delivered
    /// to the actor (includes both successful deliveries and delivered error queries
    /// also counted in [`Self::queries_failed`]).
    pub queries_completed: usize,
    /// Number of queries that resolved to an error outcome (delivered via
    /// `deliver_error`) or failed actor delivery with a non-zero return code.
    pub queries_failed: usize,
    /// Number of in-flight queries cancelled in the broker due to `ssr_deadline_ms` expiry.
    pub queries_timed_out: usize,
    /// Number of in-flight or queued queries cancelled by actor cancel intent,
    /// host cancellation token, or host context invalidation.
    pub queries_cancelled: usize,
    /// Number of queries denied by the broker or missing grant/route authority.
    pub queries_denied: usize,
    /// Number of queries deferred to client hydration (e.g., streaming/NDJSON,
    /// unregistered `confined_wasm` or `trusted_host`, `direct_broker`
    /// `local_only`, transport `Defer`, resource admission deferral, or worker saturation).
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
    /// Time in microseconds spent preparing the initial HTML shell before first flush.
    pub shell_prep_us: u64,
    /// Time in microseconds from render start until Chunk 1 finished flushing.
    pub time_to_first_flush_us: u64,
    /// Peak simultaneous in-flight SSR queries observed during this render.
    pub max_observed_concurrency: usize,
    /// Total chunks streamed to the output writer/sink.
    pub chunks_streamed: usize,
    /// Total UTF-8 HTML/template/replay bytes emitted for this render.
    pub total_output_bytes: usize,
    /// Total wall-clock render duration in microseconds.
    pub total_render_us: u64,
}

impl SsrStreamReport {
    /// Returns [`Self::shell_prep_us`] in milliseconds.
    pub fn shell_prep_ms(&self) -> f64 {
        self.shell_prep_us as f64 / 1_000.0
    }

    /// Returns [`Self::time_to_first_flush_us`] in milliseconds.
    pub fn time_to_first_flush_ms(&self) -> f64 {
        self.time_to_first_flush_us as f64 / 1_000.0
    }

    /// Returns [`Self::total_render_us`] in milliseconds.
    pub fn total_render_ms(&self) -> f64 {
        self.total_render_us as f64 / 1_000.0
    }
}

#[derive(Serialize)]
pub(crate) struct ReplayEntry {
    pub(crate) effect_id: u32,
    pub(crate) actor: u32,
    pub(crate) op: String,
    pub(crate) body: String,
    pub(crate) kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) payload: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

fn serialize_arc_str<S: serde::Serializer>(
    value: &Arc<str>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(value.as_ref())
}

/// Broker-admitted B06 shared-store update recorded chronologically inside an
/// approved non-writer reader actor's per-actor `entries` list (`P4` + `FM-08`)
/// so hydration replays queries and inbound store updates in exact causal order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ReplayStoreUpdate {
    pub(crate) kind: &'static str,
    #[serde(serialize_with = "serialize_arc_str")]
    pub(crate) store: Arc<str>,
    #[serde(serialize_with = "serialize_arc_str")]
    pub(crate) field: Arc<str>,
    pub(crate) relay_seq: u32,
    #[serde(serialize_with = "serialize_arc_str")]
    pub(crate) value_json: Arc<str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tx_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) relay_batch: Option<u32>,
}

/// Borrowed projection of [`ReplayStoreUpdate`] (with `relay_batch: None`) used
/// for zero-allocation exact HTML-escaped JSON byte accounting prior to fan-out.
#[derive(Serialize)]
struct BorrowedReplayStoreUpdate<'a> {
    kind: &'static str,
    store: &'a str,
    field: &'a str,
    relay_seq: u32,
    value_json: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_id: Option<u32>,
}

/// Chronological replay step in an Option B per-actor replay envelope.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum PerActorReplayStep {
    Effect(ReplayEntry),
    StoreUpdate(ReplayStoreUpdate),
}

/// Exact shared JSON envelope serialized into
/// `<script type="application/json" data-wodget-replay="a{r}" data-wodget-prefix="{dom_prefix}">`.
#[derive(Serialize)]
pub(crate) struct PerActorReplayEnvelope<'a> {
    pub(crate) schema_version: u32,
    pub(crate) actor_idx: usize,
    pub(crate) entries: &'a [PerActorReplayStep],
    pub(crate) store_updates: &'a [ReplayStoreUpdate],
    pub(crate) store_revisions: &'a BTreeMap<String, u32>,
}

/// Per-actor boundary replay accumulator (strictly isolated per actor `r`).
#[derive(Default)]
pub(crate) struct PerActorReplayState {
    pub(crate) entries: Vec<PerActorReplayStep>,
    pub(crate) store_updates: Vec<ReplayStoreUpdate>,
    pub(crate) store_revisions: BTreeMap<String, u32>,
}

impl PerActorReplayState {
    /// Total replay steps charged against [`MAX_ACTOR_REPLAY_STEPS`] (`1024`),
    /// matching `dom_shell/hydrate.rs` across both chronological `entries` and
    /// compatibility `store_updates`.
    #[inline]
    pub(crate) fn step_count(&self) -> usize {
        self.entries.len().saturating_add(self.store_updates.len())
    }

    /// Returns `true` when this actor has no recorded entries, store updates,
    /// or store revisions (so `prerender_route` omits its envelope).
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.store_updates.is_empty() && self.store_revisions.is_empty()
    }
}

/// Replay byte-accounting mode distinguishing streaming `<script>` envelopes
/// (emitted for every actor `0..N-1`) from `prerender_route`'s sparse per-actor
/// escaped JSON envelopes (omitting empty actors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplayAccountingMode {
    /// Streaming HTML mode (`stream_page` / `stream_page_async`):
    /// emits `<script type="application/json" data-wodget-replay="a{r}" data-wodget-prefix="...">...</script>`
    /// for every actor `0..N-1`. Mandatory framing is admitted up front before
    /// the first shell write.
    StreamingScripts,
    /// Prerender mode (`prerender_route`):
    /// omits empty actor envelopes and emits only the HTML-script-escaped JSON
    /// of [`PerActorReplayEnvelope`] for non-empty actors. Never charges for
    /// omitted envelopes; charges the empty JSON envelope lazily on the exact
    /// empty -> non-empty transition before admitting/delivering the entry.
    PrerenderSparseJson,
}

/// Zero-allocation byte counter matching `escape_json_for_html_script(&serde_json::to_string(v))`
/// to the exact byte using checked arithmetic.
struct HtmlScriptJsonCounter {
    bytes: usize,
    utf8_e2_state: u8,
    overflow: bool,
}

impl HtmlScriptJsonCounter {
    const fn new() -> Self {
        Self {
            bytes: 0,
            utf8_e2_state: 0,
            overflow: false,
        }
    }

    #[inline]
    fn add(&mut self, n: usize) {
        match self.bytes.checked_add(n) {
            Some(total) => self.bytes = total,
            None => self.overflow = true,
        }
    }

    fn push_bytes(&mut self, buf: &[u8]) {
        for &b in buf {
            if self.overflow {
                return;
            }
            if self.utf8_e2_state == 2 {
                self.utf8_e2_state = 0;
                if b == 0xA8 || b == 0xA9 {
                    // Completes UTF-8 U+2028/U+2029 (2 bytes already counted; `\u2028`/`\u2029` is 6 bytes).
                    self.add(4);
                    continue;
                }
            } else if self.utf8_e2_state == 1 {
                if b == 0x80 {
                    self.utf8_e2_state = 2;
                    self.add(1);
                    continue;
                }
                self.utf8_e2_state = 0;
            }
            match b {
                b'<' | b'>' | b'&' => self.add(6),
                0xE2 => {
                    self.utf8_e2_state = 1;
                    self.add(1);
                }
                _ => self.add(1),
            }
        }
    }
}

impl io::Write for HtmlScriptJsonCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.push_bytes(buf);
        if self.overflow {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "replay serialized byte count overflow",
            ));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Streaming writer that writes HTML-script-escaped JSON directly into a target
/// `String` without intermediate `raw_json` or `escaped_json` allocations.
struct HtmlScriptJsonStringWriter<'a> {
    out: &'a mut String,
    pending_utf8: [u8; 4],
    pending_len: usize,
}

impl<'a> HtmlScriptJsonStringWriter<'a> {
    fn new(out: &'a mut String) -> Self {
        Self {
            out,
            pending_utf8: [0; 4],
            pending_len: 0,
        }
    }

    fn write_escaped_str(&mut self, s: &str) {
        let mut last = 0usize;
        for (idx, ch) in s.char_indices() {
            let replacement = match ch {
                '<' => Some("\\u003c"),
                '>' => Some("\\u003e"),
                '&' => Some("\\u0026"),
                '\u{2028}' => Some("\\u2028"),
                '\u{2029}' => Some("\\u2029"),
                _ => None,
            };
            if let Some(esc) = replacement {
                if idx > last {
                    self.out.push_str(&s[last..idx]);
                }
                self.out.push_str(esc);
                last = idx + ch.len_utf8();
            }
        }
        if last < s.len() {
            self.out.push_str(&s[last..]);
        }
    }
}

impl io::Write for HtmlScriptJsonStringWriter<'_> {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        let original_len = buf.len();
        if self.pending_len > 0 {
            while !buf.is_empty() && self.pending_len < 4 {
                self.pending_utf8[self.pending_len] = buf[0];
                self.pending_len += 1;
                buf = &buf[1..];
                if let Ok(s) = std::str::from_utf8(&self.pending_utf8[..self.pending_len]) {
                    let owned = s.to_owned();
                    self.pending_len = 0;
                    self.write_escaped_str(&owned);
                    break;
                }
            }
        }
        if !buf.is_empty() {
            match std::str::from_utf8(buf) {
                Ok(s) => {
                    self.write_escaped_str(s);
                }
                Err(err) => {
                    let valid = err.valid_up_to();
                    if valid > 0 {
                        let s = std::str::from_utf8(&buf[..valid]).map_err(|e| {
                            io::Error::new(io::ErrorKind::InvalidData, e.to_string())
                        })?;
                        self.write_escaped_str(s);
                        buf = &buf[valid..];
                    }
                    if err.error_len().is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "non-UTF-8 JSON bytes during replay serialization",
                        ));
                    }
                    self.pending_utf8[..buf.len()].copy_from_slice(buf);
                    self.pending_len = buf.len();
                }
            }
        }
        Ok(original_len)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.pending_len != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete UTF-8 sequence during replay serialization",
            ));
        }
        Ok(())
    }
}

#[inline]
pub(crate) fn counted_escaped_json_bytes<T: Serialize>(value: &T) -> io::Result<usize> {
    let mut counter = HtmlScriptJsonCounter::new();
    serde_json::to_writer(&mut counter, value)
        .map_err(|e| io::Error::other(format!("replay JSON size accounting failed: {e}")))?;
    if counter.overflow {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "replay serialized byte count overflow",
        ));
    }
    Ok(counter.bytes)
}

#[inline]
const fn decimal_digits_usize(mut n: usize) -> usize {
    let mut d = 1usize;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

#[inline]
const fn decimal_digits_u32(mut n: u32) -> usize {
    let mut d = 1usize;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// Exact serialized escaped JSON byte length of an empty [`PerActorReplayEnvelope`]
/// for `actor_idx` (used by `prerender_route` sparse accounting).
pub(crate) fn empty_per_actor_replay_json_bytes(actor_idx: usize) -> io::Result<usize> {
    const JSON_STATIC: usize = "{\"schema_version\":1,\"actor_idx\":".len()
        + ",\"entries\":[],\"store_updates\":[],\"store_revisions\":{}}".len();
    JSON_STATIC
        .checked_add(decimal_digits_usize(actor_idx))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "replay framing byte overflow"))
}

/// Exact serialized HTML byte overhead of `actor_count` empty per-actor replay
/// `<script type="application/json" data-wodget-replay="a{r}" data-wodget-prefix="{dom_prefix}">...</script>`
/// envelopes emitted by [`format_per_actor_replay_scripts`].
pub(crate) fn base_per_actor_replay_framing_bytes(
    dom_prefix: &str,
    actor_count: usize,
) -> io::Result<usize> {
    let escaped_prefix_len = escape_attr(dom_prefix).len();
    const SCRIPT_STATIC: usize = "<script type=\"application/json\" data-wodget-replay=\"a".len()
        + "\" data-wodget-prefix=\"".len()
        + "\">".len()
        + "</script>".len();
    let mut total: usize = 0;
    for actor_idx in 0..actor_count {
        let idx_digits = decimal_digits_usize(actor_idx);
        let json_base = empty_per_actor_replay_json_bytes(actor_idx)?;
        let per_actor = SCRIPT_STATIC
            .checked_add(escaped_prefix_len)
            .and_then(|v| v.checked_add(idx_digits))
            .and_then(|v| v.checked_add(json_base))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "replay framing byte overflow")
            })?;
        total = total.checked_add(per_actor).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "replay framing byte overflow")
        })?;
    }
    Ok(total)
}

/// Exact serialized byte delta when merging `final_revs` into an actor's
/// `store_revisions` map (`{"k":seq,...}`) using checked arithmetic.
fn store_revisions_delta_bytes(
    existing: &BTreeMap<String, u32>,
    final_revs: &BTreeMap<&str, u32>,
) -> io::Result<usize> {
    let mut delta: usize = 0;
    let mut map_len = existing.len();
    for (&rev_key, &new_seq) in final_revs {
        if let Some(&old_seq) = existing.get(rev_key) {
            let old_digits = decimal_digits_u32(old_seq);
            let new_digits = decimal_digits_u32(new_seq);
            if new_digits > old_digits {
                delta = delta.checked_add(new_digits - old_digits).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "replay revision byte overflow")
                })?;
            }
        } else {
            let comma = usize::from(map_len > 0);
            let key_json_bytes = counted_escaped_json_bytes(&rev_key)?;
            let val_digits = decimal_digits_u32(new_seq);
            let entry_bytes = comma
                .checked_add(key_json_bytes)
                .and_then(|v| v.checked_add(1))
                .and_then(|v| v.checked_add(val_digits))
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "replay revision byte overflow")
                })?;
            delta = delta.checked_add(entry_bytes).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "replay revision byte overflow")
            })?;
            map_len += 1;
        }
    }
    Ok(delta)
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
    build_wasm_csp_with_asset_origins(has_fonts, origins, &BTreeSet::new())
}

/// Builds the strict Content-Security-Policy header / `<meta>` value, extending
/// `script-src`, `style-src`, `img-src`, `font-src` (when fonts are present),
/// and `connect-src` with validated cross-origin deployment asset origins from
/// [`SsrPageOptions`] without introducing `'unsafe-inline'` or loosening
/// `'none'` defaults.
pub fn build_wasm_csp_with_asset_origins(
    has_fonts: bool,
    origins: &BTreeMap<String, usize>,
    extra_asset_origins: &BTreeSet<String>,
) -> io::Result<String> {
    build_wasm_csp_with_split_origins(has_fonts, origins, extra_asset_origins, &BTreeSet::new())
}

/// Builds the strict Content-Security-Policy header / `<meta>` value with
/// separate full asset origins (`asset_base` / `bootstrap_module`) and
/// stylesheet-only origins (`stylesheets`), so stylesheet-only origins widen
/// ONLY `style-src` and NEVER `script-src`, `connect-src`, `img-src`, or
/// `font-src`.
pub(crate) fn build_wasm_csp_with_split_origins(
    has_fonts: bool,
    origins: &BTreeMap<String, usize>,
    extra_asset_origins: &BTreeSet<String>,
    extra_style_origins: &BTreeSet<String>,
) -> io::Result<String> {
    let mut connect_origins: BTreeSet<&str> = BTreeSet::new();
    for origin in origins.keys() {
        if !is_valid_csp_origin(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid origin in wasm manifest: {origin:?}"),
            ));
        }
        connect_origins.insert(origin.as_str());
    }
    let mut asset_suffix = String::new();
    for origin in extra_asset_origins {
        if !is_valid_csp_origin(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid asset origin for CSP: {origin:?}"),
            ));
        }
        asset_suffix.push(' ');
        asset_suffix.push_str(origin);
        connect_origins.insert(origin.as_str());
    }
    let mut style_origins: BTreeSet<&str> =
        extra_asset_origins.iter().map(String::as_str).collect();
    for origin in extra_style_origins {
        if !is_valid_csp_origin(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid stylesheet origin for CSP: {origin:?}"),
            ));
        }
        style_origins.insert(origin.as_str());
    }
    let mut style_suffix = String::new();
    for origin in style_origins {
        style_suffix.push(' ');
        style_suffix.push_str(origin);
    }
    let mut connect_src = String::from("'self'");
    for origin in connect_origins {
        connect_src.push(' ');
        connect_src.push_str(origin);
    }
    let script_src = format!("'self' 'wasm-unsafe-eval'{asset_suffix}");
    let style_src = format!("'self'{style_suffix}");
    let img_src = format!("'self'{asset_suffix}");
    let font_policy = if has_fonts {
        format!("'self'{asset_suffix}")
    } else {
        "'none'".to_owned()
    };
    Ok(format!(
        "default-src 'none'; script-src {script_src}; style-src {style_src}; connect-src {connect_src}; img-src {img_src}; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'"
    ))
}

pub(crate) fn resolve_page_csp(
    bundle: &SsrBundle,
    page: &ResolvedPageOptions,
) -> io::Result<String> {
    for origin in bundle.manifest.origins.keys() {
        if !is_valid_csp_origin(origin) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid origin in wasm manifest: {origin:?}"),
            ));
        }
    }
    let extra_assets = page.extra_asset_origins();
    let extra_styles = page.extra_style_origins();
    if extra_assets.is_empty() && extra_styles.is_empty() {
        return Ok(bundle.csp.clone());
    }
    let has_fonts = bundle
        .manifest
        .assets
        .values()
        .any(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"));
    build_wasm_csp_with_split_origins(
        has_fonts,
        &bundle.manifest.origins,
        &extra_assets,
        &extra_styles,
    )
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

pub(crate) fn is_safe_dom_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || s == "true" {
        return false;
    }
    (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn decode_rel_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn has_forbidden_rel_percent_escape(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return true;
            }
            let Some(hi) = decode_rel_hex_nibble(bytes[i + 1]) else {
                return true;
            };
            let Some(lo) = decode_rel_hex_nibble(bytes[i + 2]) else {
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

fn is_portable_rel_path(path: &str) -> bool {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.bytes().any(|b| {
            b <= 0x20
                || b >= 0x7f
                || matches!(
                    b,
                    b'\\' | b':' | b'?' | b'#' | b'<' | b'>' | b'"' | b'\'' | b'`'
                )
        })
        || has_forbidden_rel_percent_escape(path)
    {
        return false;
    }
    path.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn validate_portable_manifest_path(field: &str, raw: &str) -> io::Result<()> {
    let clean = raw.trim_start_matches("./");
    if !is_portable_rel_path(clean) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("non-portable manifest {field} path `{raw}`"),
        ));
    }
    Ok(())
}

pub(crate) fn validate_manifest_portable_paths(manifest: &WasmManifest) -> io::Result<()> {
    if !manifest.runtime.css.is_empty() {
        validate_portable_manifest_path("runtime.css", &manifest.runtime.css)?;
    }
    if !manifest.runtime.dom_shell.is_empty() {
        validate_portable_manifest_path("runtime.dom_shell", &manifest.runtime.dom_shell)?;
    }
    if let Some(rel) = manifest.runtime.stream_swap.as_deref() {
        validate_portable_manifest_path("runtime.stream_swap", rel)?;
    }
    if !manifest.runtime.actor_wasm.is_empty() {
        validate_portable_manifest_path("runtime.actor_wasm", &manifest.runtime.actor_wasm)?;
    }
    if !manifest.runtime.broker_wasm.is_empty() {
        validate_portable_manifest_path("runtime.broker_wasm", &manifest.runtime.broker_wasm)?;
    }
    if let Some(rel) = manifest.runtime.wir.as_deref() {
        validate_portable_manifest_path("runtime.wir", rel)?;
    }
    if let Some(modules) = manifest.runtime.actor_modules.as_deref() {
        for m in modules {
            validate_portable_manifest_path("runtime.actor_modules.wasm", &m.wasm)?;
            if let Some(wir_rel) = m.wir.as_deref() {
                validate_portable_manifest_path("runtime.actor_modules.wir", wir_rel)?;
            }
        }
    }
    for (key, adapter) in &manifest.runtime.adapters {
        if key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "runtime.adapters contains empty adapter key",
            ));
        }
        validate_portable_manifest_path("runtime.adapters.module", &adapter.module)?;
        if adapter.bytes == 0 || !is_strict_sha256_hex(&adapter.sha256) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("runtime.adapters.{key} has invalid bytes or sha256 pin"),
            ));
        }
    }
    for asset in manifest.assets.values() {
        validate_asset_mime(&asset.mime)?;
        validate_portable_manifest_path("asset.path", &asset.path)?;
        for lic in &asset.licenses {
            validate_portable_manifest_path("asset.license", lic)?;
        }
    }
    Ok(())
}

const MAX_LAYOUT_TREE_DEPTH: usize = 32;
const MAX_LAYOUT_TREE_NODES: usize = 512;
const MAX_LAYOUT_TREE_SLOTS: usize = 64;
const MAX_LAYOUT_SLOT_ID_BYTES: usize = 64;
const MAX_SURFACES_PER_ACTOR: usize = 64;
const MAX_TOTAL_SURFACES: usize = 1023;

pub(crate) fn is_safe_slot_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_LAYOUT_SLOT_ID_BYTES
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        && is_valid_slot_name(s)
}

fn is_strict_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_safe_layout_tag(tag: &str) -> bool {
    matches!(
        tag.to_ascii_lowercase().as_str(),
        "div"
            | "section"
            | "main"
            | "header"
            | "footer"
            | "nav"
            | "aside"
            | "article"
            | "span"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "figure"
            | "figcaption"
    )
}

fn is_safe_layout_attr(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    if matches!(name, "class" | "id" | "role") {
        return true;
    }
    if let Some(suffix) = name.strip_prefix("aria-") {
        return !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    }
    if let Some(suffix) = name.strip_prefix("data-") {
        if name == "data-wodget"
            || name.starts_with("data-wodget-")
            || matches!(
                name,
                "data-actor-root" | "data-compartment" | "data-ifc-actor"
            )
        {
            return false;
        }
        return !suffix.is_empty()
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    }
    false
}

fn validate_layout_nodes<'a>(
    nodes: &'a [LayoutManifestNode],
    depth: usize,
    node_count: &mut usize,
    seen_slots: &mut BTreeSet<&'a str>,
) -> io::Result<()> {
    if nodes.is_empty() {
        return Ok(());
    }
    if depth > MAX_LAYOUT_TREE_DEPTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("manifest.layout_tree exceeds maximum nesting depth ({MAX_LAYOUT_TREE_DEPTH})"),
        ));
    }
    for node in nodes {
        *node_count += 1;
        if *node_count > MAX_LAYOUT_TREE_NODES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.layout_tree exceeds maximum node count ({MAX_LAYOUT_TREE_NODES})"
                ),
            ));
        }
        match node {
            LayoutManifestNode::Text { .. } => {}
            LayoutManifestNode::Slot { slot_id } => {
                if !is_safe_slot_id(slot_id) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid slot_id `{slot_id}` in manifest.layout_tree"),
                    ));
                }
                if !seen_slots.insert(slot_id.as_str()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("duplicate slot_id `{slot_id}` in manifest.layout_tree"),
                    ));
                }
                if seen_slots.len() > MAX_LAYOUT_TREE_SLOTS {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "manifest.layout_tree exceeds maximum slot count ({MAX_LAYOUT_TREE_SLOTS})"
                        ),
                    ));
                }
            }
            LayoutManifestNode::Element {
                tag,
                attrs,
                children,
            } => {
                if depth + 1 > MAX_LAYOUT_TREE_DEPTH {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "manifest.layout_tree exceeds maximum nesting depth ({MAX_LAYOUT_TREE_DEPTH})"
                        ),
                    ));
                }
                if !is_safe_layout_tag(tag) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unsafe or invalid tag `{tag}` in manifest.layout_tree"),
                    ));
                }
                for (name, _) in attrs {
                    if !is_safe_layout_attr(name) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("unsafe or invalid attribute `{name}` in manifest.layout_tree"),
                        ));
                    }
                }
                validate_layout_nodes(children, depth + 1, node_count, seen_slots)?;
            }
        }
    }
    Ok(())
}

/// Validates Stage 1 `manifest.surfaces`, `manifest.layout_tree`, and
/// `manifest.layout_html` fail-closed to prevent raw HTML injection or slot
/// spoofing.
pub(crate) fn validate_manifest_layout_and_surfaces(manifest: &WasmManifest) -> io::Result<()> {
    let mut seen_surfaces: BTreeSet<&str> = BTreeSet::new();
    let mut per_actor_surfaces: BTreeMap<usize, usize> = BTreeMap::new();
    for surf in &manifest.surfaces {
        if !is_safe_slot_id(&surf.slot_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid surface slot_id `{}` in manifest", surf.slot_id),
            ));
        }
        if !seen_surfaces.insert(surf.slot_id.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("duplicate surface slot_id `{}` in manifest", surf.slot_id),
            ));
        }
        if seen_surfaces.len() > MAX_TOTAL_SURFACES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.surfaces exceeds maximum total surface count ({MAX_TOTAL_SURFACES})"
                ),
            ));
        }
        if manifest.actor_count == 0 || surf.actor_idx >= manifest.actor_count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "surface `{}` references out-of-range actor_idx {} (actor_count={})",
                    surf.slot_id, surf.actor_idx, manifest.actor_count
                ),
            ));
        }
        let actor_count = per_actor_surfaces.entry(surf.actor_idx).or_insert(0);
        *actor_count += 1;
        if *actor_count > MAX_SURFACES_PER_ACTOR {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.surfaces exceeds maximum slot count ({MAX_SURFACES_PER_ACTOR}) for actor_idx {}",
                    surf.actor_idx
                ),
            ));
        }
    }

    if manifest.layout_tree.is_empty() {
        if manifest.layout_html.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "manifest.layout_html is set without a matching manifest.layout_tree",
            ));
        }
        return Ok(());
    }

    let mut seen_layout_slots: BTreeSet<&str> = BTreeSet::new();
    let mut node_count: usize = 0;
    validate_layout_nodes(
        &manifest.layout_tree,
        0,
        &mut node_count,
        &mut seen_layout_slots,
    )?;
    if seen_layout_slots != seen_surfaces {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "manifest.layout_tree slots must exactly match manifest.surfaces",
        ));
    }
    let expected_html = render_layout_html(&manifest.layout_tree);
    if let Some(actual_html) = manifest.layout_html.as_deref()
        && actual_html != expected_html
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "manifest.layout_html disagrees with safely rendered manifest.layout_tree",
        ));
    }
    Ok(())
}

/// Validates `manifest.actor_isolation` and `manifest.runtime.actor_modules`
/// metadata fail-closed:
/// - `Some(PerActor)`: requires `actor_count > 0`, `runtime.wir.is_none()`,
///   `relays.is_some()`, non-empty `actor_modules` with contiguous `0..N-1`
///   indices, valid 64-hex `sha256` & portable `.wasm`/`.wir` paths, and
///   matching `manifest.artifacts` digests.
/// - `Some(Shared)`: requires `actor_count > 0`, `runtime.wir.is_some()`,
///   `actor_modules.is_none()`, and `relays.is_none()`.
/// - `Some(NotApplicable)`: requires `actor_count == 0`, `runtime.wir.is_none()`,
///   `actor_modules.is_none()`, and `relays.is_none()`.
/// - `None` (pre-4.5 legacy manifests ONLY): preserves backwards-compatible
///   detection while rejecting ambiguous/incomplete metadata fail-closed.
pub(crate) fn validate_manifest_actor_modules(manifest: &WasmManifest) -> io::Result<()> {
    match manifest.actor_isolation {
        Some(ActorIsolationMode::PerActor) => {
            if manifest.actor_count == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.actor_count > 0",
                ));
            }
            if manifest.runtime.wir.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: per_actor mode forbids aggregate manifest.runtime.wir",
                ));
            }
            if manifest.relays.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.relays",
                ));
            }
            let Some(modules) = manifest.runtime.actor_modules.as_deref() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.runtime.actor_modules",
                ));
            };
            if modules.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: per_actor mode requires non-empty manifest.runtime.actor_modules",
                ));
            }
            validate_actor_module_entries(manifest, modules, true)
        }
        Some(ActorIsolationMode::Shared) => {
            if manifest.actor_count == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: shared mode requires manifest.actor_count > 0",
                ));
            }
            if manifest
                .runtime
                .wir
                .as_deref()
                .map(clean_rel_ref)
                .is_none_or(str::is_empty)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: shared mode requires manifest.runtime.wir",
                ));
            }
            if manifest.runtime.actor_modules.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: shared mode forbids manifest.runtime.actor_modules",
                ));
            }
            if manifest.relays.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: shared mode forbids manifest.relays",
                ));
            }
            Ok(())
        }
        Some(ActorIsolationMode::NotApplicable) => {
            if manifest.actor_count != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "ACTOR_ISOLATION_MISMATCH: not_applicable mode requires manifest.actor_count == 0 (got {})",
                        manifest.actor_count
                    ),
                ));
            }
            if manifest.runtime.actor_modules.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.actor_modules",
                ));
            }
            if manifest.relays.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.relays",
                ));
            }
            if manifest.runtime.wir.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.wir",
                ));
            }
            Ok(())
        }
        None => {
            let Some(modules) = manifest.runtime.actor_modules.as_deref() else {
                if manifest.relays.is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ambiguous legacy manifest: manifest.relays present without manifest.runtime.actor_modules",
                    ));
                }
                return Ok(());
            };
            if modules.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incomplete legacy manifest: manifest.runtime.actor_modules is empty",
                ));
            }
            validate_actor_module_entries(manifest, modules, false)
        }
    }
}

fn validate_actor_module_entries(
    manifest: &WasmManifest,
    modules: &[ActorModuleRef],
    strict_per_actor: bool,
) -> io::Result<()> {
    let mut seen_actors: BTreeSet<usize> = BTreeSet::new();
    let mut wasm_sha_pins: BTreeMap<&str, &str> = BTreeMap::new();
    let mut seen_wir_paths: BTreeMap<&str, usize> = BTreeMap::new();
    for (order_idx, m) in modules.iter().enumerate() {
        validate_portable_manifest_path("runtime.actor_modules.wasm", &m.wasm)?;
        let clean_wasm = clean_rel_ref(&m.wasm);
        if !clean_wasm.ends_with(".wasm") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.runtime.actor_modules wasm path `{}` must end with .wasm",
                    m.wasm
                ),
            ));
        }
        if !is_strict_sha256_hex(&m.sha256) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.runtime.actor_modules entry for actor_idx {} has invalid SHA-256 digest",
                    m.actor_idx
                ),
            ));
        }
        if let Some(&prev_sha) = wasm_sha_pins.get(clean_wasm) {
            if prev_sha != m.sha256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "conflicting sha256 digests for shared actor module `{clean_wasm}` in manifest.runtime.actor_modules"
                    ),
                ));
            }
        } else {
            wasm_sha_pins.insert(clean_wasm, m.sha256.as_str());
        }
        if !seen_actors.insert(m.actor_idx) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "duplicate actor_idx {} in manifest.runtime.actor_modules",
                    m.actor_idx
                ),
            ));
        }
        if manifest.actor_count == 0 || m.actor_idx >= manifest.actor_count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "actor_idx {} out of range in manifest.runtime.actor_modules (actor_count={})",
                    m.actor_idx, manifest.actor_count
                ),
            ));
        }
        if m.actor_idx != order_idx {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.runtime.actor_modules must have contiguous actor_idx 0..{}; expected {order_idx}, got {}",
                    manifest.actor_count, m.actor_idx
                ),
            ));
        }
        if m.actor_name.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "empty actor_name for actor_idx {} in manifest.runtime.actor_modules",
                    m.actor_idx
                ),
            ));
        }
        if let Some(expected_name) = manifest.actor_names.get(m.actor_idx)
            && expected_name != &m.actor_name
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "actor_name mismatch for actor_idx {} in manifest.runtime.actor_modules: expected `{expected_name}`, got `{}`",
                    m.actor_idx, m.actor_name
                ),
            ));
        }
        if let Some(art) = manifest.artifacts.get(clean_wasm)
            && (!is_strict_sha256_hex(&art.sha256) || art.sha256 != m.sha256)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "actor_modules sha256 for `{clean_wasm}` disagrees with manifest.artifacts"
                ),
            ));
        }
        if let Some(wir_rel) = m.wir.as_deref() {
            validate_portable_manifest_path("runtime.actor_modules.wir", wir_rel)?;
            let clean_wir = clean_rel_ref(wir_rel);
            if !clean_wir.ends_with(".wir") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "manifest.runtime.actor_modules wir path `{wir_rel}` must end with .wir"
                    ),
                ));
            }
            if strict_per_actor {
                if let Some(&prev_actor) = seen_wir_paths.get(clean_wir) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "ACTOR_ISOLATION_MISMATCH: duplicate per-actor WIR slice path `{clean_wir}` shared by actor_idx {prev_actor} and {}",
                            m.actor_idx
                        ),
                    ));
                }
                seen_wir_paths.insert(clean_wir, m.actor_idx);
                let Some(art) = manifest.artifacts.get(clean_wir) else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "missing manifest.artifacts SHA-256 entry for per-actor WIR slice `{clean_wir}`"
                        ),
                    ));
                };
                if !is_strict_sha256_hex(&art.sha256) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "manifest.artifacts entry for actor_modules wir `{clean_wir}` has invalid SHA-256 digest"
                        ),
                    ));
                }
            } else if let Some(art) = manifest.artifacts.get(clean_wir)
                && !is_strict_sha256_hex(&art.sha256)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "manifest.artifacts entry for actor_modules wir `{clean_wir}` has invalid SHA-256 digest"
                    ),
                ));
            }
        } else if m.needs_wir {
            if strict_per_actor {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "ACTOR_ISOLATION_MISMATCH: per_actor module actor_idx {} (`{}`) with needs_wir requires a portable wir slice path",
                        m.actor_idx, m.actor_name
                    ),
                ));
            } else if manifest
                .runtime
                .wir
                .as_deref()
                .map(clean_rel_ref)
                .is_none_or(str::is_empty)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "incomplete legacy manifest: actor_modules[{}] (`{}`) requires WIR but neither m.wir nor runtime.wir is set",
                        m.actor_idx, m.actor_name
                    ),
                ));
            }
        }
    }
    if modules.len() != manifest.actor_count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "manifest.runtime.actor_modules length ({}) must equal manifest.actor_count ({})",
                modules.len(),
                manifest.actor_count
            ),
        ));
    }
    if !manifest.actor_names.is_empty() && manifest.actor_names.len() != manifest.actor_count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "manifest.actor_names length ({}) must equal manifest.actor_count ({})",
                manifest.actor_names.len(),
                manifest.actor_count
            ),
        ));
    }
    Ok(())
}

/// Verifies that any loaded binary bytes matching a `manifest.runtime.actor_modules`
/// entry match that entry's pinned SHA-256 digest, that every required per-actor
/// `.wir` slice is present and passes `validate_wir_header` + `manifest.artifacts`
/// digest checks, and that `per_actor`/`not_applicable` bundles carry no aggregate
/// `wir_bytes`. Externally hosted `.wasm` binaries (absent from local `wasm_files`/
/// `assets`) remain allowed here and are checked by `validate_http_runnable`.
pub(crate) fn validate_bundle_actor_module_binaries(bundle: &SsrBundle) -> io::Result<()> {
    let is_strict_per_actor = bundle.manifest.actor_isolation == Some(ActorIsolationMode::PerActor);
    if is_strict_per_actor && bundle.wir_bytes.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ACTOR_ISOLATION_MISMATCH: per_actor bundle must not carry aggregate app.wir bytes",
        ));
    }
    if bundle.manifest.actor_isolation == Some(ActorIsolationMode::NotApplicable)
        && bundle.wir_bytes.is_some()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ACTOR_ISOLATION_MISMATCH: not_applicable bundle must not carry aggregate app.wir bytes",
        ));
    }
    let Some(modules) = bundle.manifest.runtime.actor_modules.as_deref() else {
        return Ok(());
    };
    for m in modules {
        let clean_wasm = clean_rel_ref(&m.wasm);
        let bytes_opt = bundle
            .wasm_files
            .get(clean_wasm)
            .map(Vec::as_slice)
            .or_else(|| bundle.assets.get(clean_wasm).map(|a| a.bytes.as_slice()));
        if let Some(bytes) = bytes_opt {
            let actual = sha256_hex(bytes);
            if actual != m.sha256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "actor_modules binary `{clean_wasm}` SHA-256 mismatch (expected {}, got {actual})",
                        m.sha256
                    ),
                ));
            }
        }
        if let Some(wir_rel) = m.wir.as_deref() {
            let clean_wir = clean_rel_ref(wir_rel);
            let wir_bytes_opt = bundle
                .assets
                .get(clean_wir)
                .map(|a| a.bytes.as_slice())
                .or_else(|| {
                    (!is_strict_per_actor)
                        .then(|| {
                            bundle
                                .manifest
                                .runtime
                                .wir
                                .as_deref()
                                .filter(|w| clean_rel_ref(w) == clean_wir)
                                .and(bundle.wir_bytes.as_deref())
                        })
                        .flatten()
                });
            match wir_bytes_opt {
                Some(bytes) => {
                    validate_wir_header(bytes, bundle.manifest.value_profile)?;
                    if let Some(art) = bundle.manifest.artifacts.get(clean_wir) {
                        let actual = sha256_hex(bytes);
                        if actual != art.sha256 {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!(
                                    "actor_modules wir `{clean_wir}` SHA-256 mismatch against manifest.artifacts (expected {}, got {actual})",
                                    art.sha256
                                ),
                            ));
                        }
                        if art.bytes > 0 && bytes.len() != art.bytes {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!(
                                    "actor_modules wir `{clean_wir}` byte length mismatch against manifest.artifacts (expected {}, got {})",
                                    art.bytes,
                                    bytes.len()
                                ),
                            ));
                        }
                    } else if is_strict_per_actor {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "missing manifest.artifacts SHA-256 entry for per-actor WIR slice `{clean_wir}`"
                            ),
                        ));
                    }
                }
                None if is_strict_per_actor || m.needs_wir => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "missing per-actor WIR slice `{clean_wir}` for actor {} (`{}`)",
                            m.actor_idx, m.actor_name
                        ),
                    ));
                }
                None => {}
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_ssr_chunks(manifest: &WasmManifest, chunks: &[SsrChunk]) -> io::Result<()> {
    let has_stage1_layout = !manifest.surfaces.is_empty() || !manifest.layout_tree.is_empty();
    let mut surface_owner: BTreeMap<&str, usize> = BTreeMap::new();
    let mut actors_with_surfaces: BTreeSet<usize> = BTreeSet::new();
    if has_stage1_layout {
        for surf in &manifest.surfaces {
            surface_owner.insert(surf.slot_id.as_str(), surf.actor_idx);
            actors_with_surfaces.insert(surf.actor_idx);
        }
    }
    for chunk in chunks {
        if !is_safe_slot_id(&chunk.slot_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid SSR chunk slot_id `{}`", chunk.slot_id),
            ));
        }
        let aidx = chunk.actor_idx as usize;
        if manifest.actor_count == 0 || aidx >= manifest.actor_count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "SSR chunk actor_idx {} out of range (actor_count={})",
                    aidx, manifest.actor_count
                ),
            ));
        }
        if has_stage1_layout {
            if let Some(&owner_idx) = surface_owner.get(chunk.slot_id.as_str()) {
                if owner_idx != aidx {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "SSR chunk slot_id `{}` owned by actor {} but emitted by actor {}",
                            chunk.slot_id, owner_idx, aidx
                        ),
                    ));
                }
            } else if actors_with_surfaces.contains(&aidx) || !manifest.layout_tree.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "SSR chunk targets undeclared slot_id `{}` for actor {}",
                        chunk.slot_id, aidx
                    ),
                ));
            } else if chunk.slot_id != format!("a{aidx}") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "SSR chunk for non-surface actor {} must use slot_id `a{}`, got `{}`",
                        aidx, aidx, chunk.slot_id
                    ),
                ));
            }
        } else if chunk.slot_id != format!("a{aidx}") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "SSR chunk for actor {} must use slot_id `a{}`, got `{}`",
                    aidx, aidx, chunk.slot_id
                ),
            ));
        }
    }
    Ok(())
}

fn surface_compartment_map(manifest: &WasmManifest) -> BTreeMap<&str, &str> {
    let mut map: BTreeMap<&str, &str> = BTreeMap::new();
    for surf in &manifest.surfaces {
        let owner = if !surf.actor_name.is_empty() {
            Some(surf.actor_name.as_str())
        } else {
            manifest
                .actor_names
                .get(surf.actor_idx)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        };
        if let Some(actor_name) = owner {
            map.insert(surf.slot_id.as_str(), actor_name);
        }
    }
    map
}

fn write_layout_tree_with_chunks(
    nodes: &[LayoutManifestNode],
    chunks_by_slot: &BTreeMap<&str, &SsrChunk>,
    slot_compartments: &BTreeMap<&str, &str>,
    out: &mut String,
) {
    for node in nodes {
        match node {
            LayoutManifestNode::Text { text } => {
                out.push_str(&escape_attr(text));
            }
            LayoutManifestNode::Slot { slot_id } => {
                out.push_str("<div data-wodget-slot=\"");
                out.push_str(&escape_attr(slot_id));
                out.push('"');
                if let Some(&actor_name) = slot_compartments.get(slot_id.as_str()) {
                    out.push_str(" data-compartment=\"");
                    out.push_str(&escape_attr(actor_name));
                    out.push('"');
                }
                out.push('>');
                if let Some(chunk) = chunks_by_slot.get(slot_id.as_str()) {
                    out.push_str(&chunk.html);
                }
                out.push_str("</div>");
            }
            LayoutManifestNode::Element {
                tag,
                attrs,
                children,
            } => {
                let lower_tag = tag.to_ascii_lowercase();
                out.push('<');
                out.push_str(&lower_tag);
                for (name, value) in attrs {
                    out.push(' ');
                    out.push_str(&name.to_ascii_lowercase());
                    out.push_str("=\"");
                    out.push_str(&escape_attr(value));
                    out.push('"');
                }
                out.push('>');
                write_layout_tree_with_chunks(children, chunks_by_slot, slot_compartments, out);
                out.push_str("</");
                out.push_str(&lower_tag);
                out.push('>');
            }
        }
    }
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

pub(crate) fn validate_wir_header(wir: &[u8], expected_profile: ValueProfile) -> io::Result<()> {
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
    if !(WIR_VERSION_V1..=WIR_STORE_SCHEMA_VERSION).contains(&version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported WIR version {version}"),
        ));
    }
    let has_profile_byte =
        version == WIR_VERSION_V6 || version == WIR_PROFILE_VERSION || version >= WIR_CONV_VERSION;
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
    /// Loads a compiled Wodget WASM bundle directory from disk in one
    /// generation-consistent locked snapshot.
    ///
    /// Acquires [`wodget::wasm::acquire_bundle_read_lock`] across the entire
    /// disk read (reading `manifest.json`, `.wir`, `.css`, `dom-shell.mjs`,
    /// `stream-swap.mjs`, `.wasm`, and assets from one consistent generation)
    /// and releases the lock before returning.
    ///
    /// Supports both Option A bundles (`manifest.runtime.wir = Some("./app.wir")`)
    /// and Option B AOT bundles (`manifest.runtime.wir = None`).
    pub fn load_from_dir(dir: &Path) -> io::Result<Self> {
        let root = dir.canonicalize()?;
        let _bundle_lock = wodget::wasm::acquire_bundle_read_lock(&root)?;
        // Finding 1: for managed bundles (`.wodget-generations/state.json`
        // present), the committed generation snapshot is strictly authoritative
        // so HTTP and SSR readers consume one consistent generation and never
        // observe mixed flat files during a crash or rebuild. Flat-only / legacy
        // deployments without generation state continue reading from `root`.
        enum SsrSource {
            Archive(wodget::wasm::GenerationArchive),
            Directory(std::path::PathBuf),
        }
        let (source, pending_cleanup_paths): (SsrSource, BTreeSet<String>) = if let Some(state) =
            wodget::wasm::read_generation_state(&root)?
        {
            let src = match wodget::wasm::open_generation_archive(&root, &state.active_generation) {
                Ok(arch) => SsrSource::Archive(arch),
                Err(arch_err) => {
                    match wodget::wasm::resolve_generation_dir(&root, &state.active_generation) {
                        Ok(gen_dir) => SsrSource::Directory(gen_dir),
                        Err(_) => return Err(arch_err),
                    }
                }
            };
            (
                src,
                state
                    .pending_cleanup
                    .into_iter()
                    .map(|entry| entry.path)
                    .collect(),
            )
        } else {
            (SsrSource::Directory(root.clone()), BTreeSet::new())
        };

        let read_src_bounded = |rel: &str, max_bytes: usize| -> io::Result<Vec<u8>> {
            match &source {
                SsrSource::Archive(arch) => {
                    let clean = rel.trim_start_matches("./");
                    arch.read_entry(clean, max_bytes)?.ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::NotFound,
                            format!("committed generation missing `{clean}`"),
                        )
                    })
                }
                SsrSource::Directory(base_dir) => read_regular_bounded(base_dir, rel, max_bytes),
            }
        };
        let src_has_file = |rel: &str| -> bool {
            match &source {
                SsrSource::Archive(arch) => arch
                    .index
                    .entries
                    .contains_key(rel.trim_start_matches("./")),
                SsrSource::Directory(base_dir) => is_regular_non_symlink(&base_dir.join(rel)),
            }
        };
        let manifest_bytes = read_src_bounded("manifest.json", MAX_MANIFEST_BYTES)?;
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
        validate_manifest_portable_paths(&manifest)?;
        validate_manifest_layout_and_surfaces(&manifest)?;
        validate_manifest_actor_modules(&manifest)?;

        let wir_bytes = match manifest.runtime.wir.as_deref() {
            Some(rel) => {
                let bytes = read_src_bounded(rel, MAX_ASSET_BYTES)?;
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
        let app_css = String::from_utf8(read_src_bounded(css_rel, MAX_ASSET_BYTES)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let shell_rel = if manifest.runtime.dom_shell.is_empty() {
            "dom-shell.mjs"
        } else {
            manifest.runtime.dom_shell.as_str()
        };
        let dom_shell_mjs = String::from_utf8(read_src_bounded(shell_rel, MAX_ASSET_BYTES)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let stream_swap_mjs = if let Some(rel) = manifest.runtime.stream_swap.as_deref() {
            let bytes = read_src_bounded(rel, MAX_ASSET_BYTES)?;
            Some(
                String::from_utf8(bytes)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            )
        } else if manifest.published_files.is_empty()
            && !pending_cleanup_paths.contains("stream-swap.mjs")
            && src_has_file("stream-swap.mjs")
        {
            let bytes = read_src_bounded("stream-swap.mjs", MAX_ASSET_BYTES)?;
            Some(
                String::from_utf8(bytes)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            )
        } else {
            None
        };

        let mut wasm_files = BTreeMap::new();
        match &source {
            SsrSource::Archive(arch) => {
                for name_str in arch.index.entries.keys() {
                    let slash_name = format!("/{name_str}");
                    if safe_root_wasm_filename(&slash_name).is_some()
                        && let Some(bytes) = arch.read_entry(name_str, MAX_ASSET_BYTES * 4)?
                    {
                        wasm_files.insert(name_str.clone(), bytes);
                    }
                }
            }
            SsrSource::Directory(base_dir) => {
                for entry in fs::read_dir(base_dir)? {
                    let entry = entry?;
                    let file_name = entry.file_name();
                    let Some(name_str) = file_name.to_str() else {
                        continue;
                    };
                    if pending_cleanup_paths.contains(name_str)
                        && !manifest.published_files.iter().any(|p| p == name_str)
                        && !manifest.artifacts.contains_key(name_str)
                    {
                        continue;
                    }
                    let slash_name = format!("/{name_str}");
                    if safe_root_wasm_filename(&slash_name).is_some()
                        && is_regular_non_symlink(&entry.path())
                    {
                        let bytes = read_regular_bounded(base_dir, name_str, MAX_ASSET_BYTES * 4)?;
                        wasm_files.insert(name_str.to_owned(), bytes);
                    }
                }
            }
        }

        let mut assets = BTreeMap::new();
        for runtime_wasm in [
            manifest.runtime.actor_wasm.as_str(),
            manifest.runtime.broker_wasm.as_str(),
        ] {
            if runtime_wasm.is_empty() {
                continue;
            }
            let clean = runtime_wasm.trim_start_matches("./");
            if !is_portable_rel_path(clean) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("non-portable manifest runtime wasm path `{runtime_wasm}`"),
                ));
            }
            if !wasm_files.contains_key(clean) && !assets.contains_key(clean) && src_has_file(clean)
            {
                let bytes = read_src_bounded(clean, MAX_ASSET_BYTES * 4)?;
                assets.insert(
                    clean.to_owned(),
                    ServedAsset {
                        bytes,
                        mime: "application/wasm".to_owned(),
                    },
                );
            }
        }
        if let Some(modules) = manifest.runtime.actor_modules.as_deref() {
            for m in modules {
                let clean_wasm = clean_rel_ref(&m.wasm);
                let has_wasm = match &source {
                    SsrSource::Archive(arch) => arch.index.entries.contains_key(clean_wasm),
                    SsrSource::Directory(base_dir) => {
                        fs::symlink_metadata(base_dir.join(clean_wasm)).is_ok()
                    }
                };
                if !wasm_files.contains_key(clean_wasm)
                    && !assets.contains_key(clean_wasm)
                    && has_wasm
                {
                    let bytes = read_src_bounded(clean_wasm, MAX_ASSET_BYTES * 4)?;
                    assets.insert(
                        clean_wasm.to_owned(),
                        ServedAsset {
                            bytes,
                            mime: "application/wasm".to_owned(),
                        },
                    );
                }
                if let Some(wir_rel) = m.wir.as_deref() {
                    let clean_wir = clean_rel_ref(wir_rel);
                    if !assets.contains_key(clean_wir) {
                        let bytes = read_src_bounded(clean_wir, MAX_ASSET_BYTES)?;
                        validate_wir_header(&bytes, manifest.value_profile)?;
                        assets.insert(
                            clean_wir.to_owned(),
                            ServedAsset {
                                bytes,
                                mime: "application/octet-stream".to_owned(),
                            },
                        );
                    }
                }
            }
        }
        for (key, adapter) in &manifest.runtime.adapters {
            let clean_mod = clean_rel_ref(&adapter.module);
            if !assets.contains_key(clean_mod) {
                let bytes = read_src_bounded(clean_mod, MAX_ASSET_BYTES)?;
                if bytes.len() != adapter.bytes || sha256_hex(&bytes) != adapter.sha256 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "ADAPTER_DIGEST_MISMATCH: runtime.adapters.{key} (`{clean_mod}`) does not match manifest digest"
                        ),
                    ));
                }
                assets.insert(
                    clean_mod.to_owned(),
                    ServedAsset {
                        bytes,
                        mime: "text/javascript; charset=utf-8".to_owned(),
                    },
                );
            }
        }
        for asset in manifest.assets.values() {
            validate_asset_mime(&asset.mime)?;
            let asset_key = clean_rel_ref(&asset.path).to_owned();
            if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(asset_key) {
                let bytes = read_src_bounded(&asset.path, MAX_ASSET_BYTES)?;
                e.insert(ServedAsset {
                    bytes,
                    mime: asset.mime.clone(),
                });
            }
            for lic in &asset.licenses {
                let lic_key = clean_rel_ref(lic).to_owned();
                if let std::collections::btree_map::Entry::Vacant(e) = assets.entry(lic_key) {
                    let bytes = read_src_bounded(lic, MAX_ASSET_BYTES)?;
                    e.insert(ServedAsset {
                        bytes,
                        mime: "text/plain; charset=utf-8".to_owned(),
                    });
                }
            }
        }
        if src_has_file("assets.json") {
            let bytes = read_src_bounded("assets.json", MAX_MANIFEST_BYTES)?;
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

        let bundle = Self {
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
        };
        validate_bundle_actor_module_binaries(&bundle)?;
        Ok(bundle)
    }

    /// Constructs an in-memory [`SsrBundle`] directly from a compiled [`WasmBundle`].
    pub fn from_wasm_bundle(bundle: &WasmBundle) -> io::Result<Self> {
        let mut manifest = bundle.manifest.clone();
        normalize_manifest_base_path(&mut manifest)?;
        validate_manifest_portable_paths(&manifest)?;
        validate_manifest_layout_and_surfaces(&manifest)?;
        validate_manifest_actor_modules(&manifest)?;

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
                    .unwrap_or_else(|| {
                        if clean.ends_with(".wasm") {
                            "application/wasm".to_owned()
                        } else {
                            "application/octet-stream".to_owned()
                        }
                    });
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
                    if clean.ends_with(".mjs") || clean.ends_with(".js") {
                        "text/javascript; charset=utf-8".to_owned()
                    } else if clean.ends_with(".json") {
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

        for (key, adapter) in &manifest.runtime.adapters {
            let clean_mod = clean_rel_ref(&adapter.module);
            let Some(served) = assets.get(clean_mod) else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "ADAPTER_MISSING: runtime.adapters.{key} (`{clean_mod}`) missing from bundle extra_text_files"
                    ),
                ));
            };
            if served.bytes.len() != adapter.bytes || sha256_hex(&served.bytes) != adapter.sha256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "ADAPTER_DIGEST_MISMATCH: runtime.adapters.{key} (`{clean_mod}`) does not match manifest digest"
                    ),
                ));
            }
        }

        let stream_swap_mjs = bundle
            .extra_text_files
            .iter()
            .find(|(rel, _)| clean_rel_ref(rel) == swap_ref)
            .map(|(_, text)| text.clone());
        let wir_bytes = match manifest.runtime.wir.as_deref() {
            Some(wir_rel) => {
                let Some(ref wir) = bundle.app_wir else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "manifest declares runtime.wir `{wir_rel}` but WasmBundle.app_wir is absent"
                        ),
                    ));
                };
                validate_wir_header(wir, manifest.value_profile)?;
                Some(wir.clone())
            }
            None => {
                if matches!(
                    manifest.actor_isolation,
                    Some(ActorIsolationMode::PerActor | ActorIsolationMode::NotApplicable)
                ) && bundle.app_wir.is_some()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ACTOR_ISOLATION_MISMATCH: WasmBundle.app_wir must be None when runtime.wir is absent in per_actor/not_applicable mode",
                    ));
                }
                None
            }
        };
        let has_fonts = manifest
            .assets
            .values()
            .any(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"));
        let csp = build_wasm_csp(has_fonts, &manifest.origins)?;

        let ssr = Self {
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
        };
        validate_bundle_actor_module_binaries(&ssr)?;
        Ok(ssr)
    }

    /// Returns `true` when this bundle was compiled with `--enable-ssr` so the
    /// browser DOM shell includes in-place SSR hydration instead of appending
    /// duplicate CSR actor roots.
    pub fn supports_ssr_streaming(&self) -> bool {
        self.manifest.dom_shell_features.has_hydration
            && self.dom_shell_mjs.contains("actor_hydrate_prepare")
    }

    /// Rejects CSR-only bundles compiled without `--enable-ssr` and checks
    /// versioned `dom_vocab_abi_version` / `wfrm_abi_version` agreement.
    pub fn validate_ssr_compatible(&self) -> io::Result<()> {
        if !self.supports_ssr_streaming() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bundle was compiled without --enable-ssr (manifest.dom_shell_features.has_hydration is false); recompile with --enable-ssr before serving with wodget-ssr",
            ));
        }
        if let Some(vocab_ver) = self.manifest.dom_vocab_abi_version
            && vocab_ver != fetch_broker_wasm::DOM_VOCAB_ABI_VERSION
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "DOM_VOCAB_ABI_MISMATCH: manifest dom_vocab_abi_version {vocab_ver} does not match runtime {}",
                    fetch_broker_wasm::DOM_VOCAB_ABI_VERSION
                ),
            ));
        }
        if let Some(wfrm_ver) = self.manifest.wfrm_abi_version
            && wfrm_ver != fetch_broker_wasm::WFRM_BROKER_ABI_VERSION
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "WFRM_ABI_MISMATCH: manifest wfrm_abi_version {wfrm_ver} does not match runtime {}",
                    fetch_broker_wasm::WFRM_BROKER_ABI_VERSION
                ),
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
        validate_manifest_layout_and_surfaces(&self.manifest)?;
        validate_manifest_actor_modules(&self.manifest)?;
        validate_bundle_actor_module_binaries(self)?;
        let mut missing: Vec<String> = Vec::new();
        let has_binary = |rel: &str| {
            let clean = clean_rel_ref(rel);
            !clean.is_empty()
                && (self.wasm_files.contains_key(clean) || self.assets.contains_key(clean))
        };
        if let Some(modules) = self
            .manifest
            .runtime
            .actor_modules
            .as_deref()
            .filter(|m| !m.is_empty())
        {
            for m in modules {
                let clean_wasm = clean_rel_ref(&m.wasm);
                if clean_wasm.is_empty() || !has_binary(clean_wasm) {
                    missing.push(clean_wasm.to_owned());
                }
                if m.needs_wir {
                    if let Some(wir_rel) = m.wir.as_deref() {
                        let clean_wir = clean_rel_ref(wir_rel);
                        let has_slice = !clean_wir.is_empty()
                            && (self.assets.contains_key(clean_wir)
                                || (self.manifest.actor_isolation
                                    != Some(ActorIsolationMode::PerActor)
                                    && self.wir_bytes.is_some()
                                    && self
                                        .manifest
                                        .runtime
                                        .wir
                                        .as_deref()
                                        .is_some_and(|w| clean_rel_ref(w) == clean_wir)));
                        if !has_slice {
                            missing.push(clean_wir.to_owned());
                        }
                    } else if self.manifest.actor_isolation == Some(ActorIsolationMode::PerActor) {
                        missing.push(format!("actor-{}.wir", m.actor_idx));
                    } else if self.wir_bytes.is_none() {
                        missing.push("app.wir".to_owned());
                    }
                }
            }
        } else {
            let actor_wasm = clean_rel_ref(&self.manifest.runtime.actor_wasm);
            if actor_wasm.is_empty() || !has_binary(actor_wasm) {
                missing.push(if actor_wasm.is_empty() {
                    "actor_wasm".to_owned()
                } else {
                    actor_wasm.to_owned()
                });
            }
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
/// - `route_ops` / `actor_route_ops` from `host_ops` with `history_push` / `history_replace`
///   adapters (scoped per actor from `actor_host_ops` when explicit grants are present)
/// - `actor_external_ops` from `actor_host_ops` + `host_ops` with `external_open`
pub fn build_ssr_context(manifest: &WasmManifest) -> SsrContext {
    let base = if manifest.base_path.is_empty() {
        "/"
    } else {
        manifest.base_path.as_str()
    };
    let has_explicit_grants = !manifest.actor_host_ops.is_empty()
        || !manifest.actor_grants.is_empty()
        || manifest.schema_version >= 2;
    build_ssr_context_for_bases(manifest, base, base, has_explicit_grants)
}

/// Builds [`SsrContext`] with independent runtime `application_base` and
/// `asset_base` overrides (Sec. 8).
pub(crate) fn build_ssr_context_for_bases(
    manifest: &WasmManifest,
    application_base: &str,
    asset_base: &str,
    has_explicit_grants: bool,
) -> SsrContext {
    let assets = manifest
        .assets
        .iter()
        .map(|(sym, entry)| {
            let clean = clean_rel_ref(&entry.path);
            let mapped = if asset_base == application_base {
                entry.path.clone()
            } else {
                // `actor-wasm-runtime::ssr` emits both `http(s)://...` URLs and
                // root-relative `/...` (not `//`) paths verbatim without
                // prepending `application_base`.
                format!("{asset_base}{clean}")
            };
            (sym.clone(), mapped)
        })
        .collect();

    let explicit_host_grants = !manifest.actor_host_ops.is_empty() || has_explicit_grants;
    let route_ops = if explicit_host_grants {
        Vec::new()
    } else {
        manifest
            .host_ops
            .iter()
            .filter(|(_, cfg)| matches!(cfg.adapter.as_str(), "history_push" | "history_replace"))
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
            .collect()
    };

    let mut actor_route_ops = if explicit_host_grants {
        Vec::with_capacity(manifest.actor_count)
    } else {
        Vec::new()
    };
    let mut actor_external_ops = Vec::with_capacity(manifest.actor_count);
    for actor_idx in 0..manifest.actor_count {
        let mut r_ops = Vec::new();
        let mut ext_ops = Vec::new();
        if let Some(allowed_ops) = manifest.actor_host_ops.get(actor_idx) {
            for op_name in allowed_ops {
                if let Some(host_op) = manifest.host_ops.get(op_name) {
                    if explicit_host_grants
                        && matches!(host_op.adapter.as_str(), "history_push" | "history_replace")
                    {
                        let cfg_json = host_op
                            .configuration
                            .as_ref()
                            .and_then(|v| serde_json::to_string(v).ok())
                            .unwrap_or_else(|| "{}".to_owned());
                        r_ops.push(SsrRouteOp {
                            op_name: op_name.clone(),
                            cfg_json,
                        });
                    }
                    if host_op.adapter == "external_open" {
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
        }
        if explicit_host_grants {
            actor_route_ops.push(r_ops);
        }
        actor_external_ops.push(ext_ops);
    }

    SsrContext {
        base_path: application_base.to_owned(),
        profile: manifest.profile.clone(),
        assets,
        route_ops,
        actor_external_ops,
        actor_route_ops,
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

pub(crate) struct BrokerSession<'a, B: BrokerEngine> {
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
pub(crate) struct OpenedBrokerCall {
    pub(crate) call: Invocation,
    pub(crate) handle: usize,
    pub(crate) declared_slot: usize,
    pub(crate) approved_slot: usize,
}

impl<'a, B: BrokerEngine> BrokerSession<'a, B> {
    pub(crate) fn initialize(broker: &'a mut B, bundle: &SsrBundle) -> io::Result<Self> {
        let (init_bytes, check_bytes) = pre_encode_broker_startup(bundle);
        Self::initialize_from_encoded(
            broker,
            &init_bytes,
            &check_bytes,
            bundle.manifest.actor_count,
        )
    }

    pub(crate) fn initialize_from_encoded(
        broker: &'a mut B,
        init_bytes: &[u8],
        check_bytes: &[u8],
        actor_count: usize,
    ) -> io::Result<Self> {
        let init_rc = broker.init(init_bytes);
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

        let check_rc = sess.broker.check_plan(check_bytes);
        if check_rc != 0 {
            return Err(io::Error::other(format!(
                "broker_check_plan rejected plan with rc={check_rc}"
            )));
        }

        let actor_count = actor_count.max(1);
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

    pub(crate) fn open_call(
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

    pub(crate) fn issue(
        &mut self,
        opened: &OpenedBrokerCall,
        request: BrokerRequest,
    ) -> io::Result<bool> {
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

    pub(crate) fn complete_return(&mut self, opened: &OpenedBrokerCall) -> io::Result<bool> {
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

    pub(crate) fn cancel(&mut self, opened: &OpenedBrokerCall) -> io::Result<bool> {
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

    pub(crate) fn dispose(&mut self) -> io::Result<()> {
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

    pub(crate) fn init_relays(&mut self, payload: &[u8]) -> io::Result<()> {
        let rc = self.broker.init_relays(payload);
        if rc <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "broker_init_relays rejected manifest.relays (AI-06 uncovered or invalid, rc={rc})"
                ),
            ));
        }
        Ok(())
    }

    pub(crate) fn retire_actor(&mut self, actor_idx: u32) -> i32 {
        self.broker.retire_actor(actor_idx)
    }

    pub(crate) fn begin_relay_drain(&mut self) -> i32 {
        self.broker.begin_relay_drain()
    }

    pub(crate) fn route_store_write_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        self.broker.route_store_write_batch(payload)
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

pub(crate) struct CanonicalBuiltQuery {
    pub(crate) wire_req: BrokerRequest,
    pub(crate) query_req: SsrQueryRequest,
}

pub(crate) fn build_canonical_query_request(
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
    let (canonical_path, canonical_query, has_body, body_bytes) = if let Some(wire_plan) =
        &route.wire_plan
    {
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
        if route.transport.as_deref() == Some("neutral") {
            // Emit fixed header pairs declared in `route.plan.fields` in exact plan order
            // so `fetch-boundary-checked` binds both header names and fixed values.
            let header_rules: Vec<_> = route
                .plan
                .fields
                .iter()
                .filter(|f| f.channel == CHANNEL_HEADER)
                .collect();
            let mut i = 0;
            while i + 1 < header_rules.len() {
                if let (Some(hdr_name), Some(hdr_val)) = (
                    header_rules[i].fixed.as_deref(),
                    header_rules[i + 1].fixed.as_deref(),
                ) {
                    push_header_fields(&mut fields, &mut field_idx, hdr_name, hdr_val.as_bytes());
                    route_headers.insert(hdr_name.to_ascii_lowercase(), hdr_val.to_owned());
                }
                i += 2;
            }
        } else if has_body {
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
            || (route.request_bytes > 0
                && rel_url.len().saturating_add(body_len) > route.request_bytes)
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
        if !is_unbounded_neutral
            && (route.request_bytes > 0 || route.transport.as_deref() == Some("neutral"))
        {
            let hdr_bytes: usize = route_headers.iter().fold(0usize, |acc, (k, v)| {
                acc.saturating_add(k.len()).saturating_add(v.len())
            });
            let field_bytes: usize = fields
                .iter()
                .fold(0usize, |acc, f| acc.saturating_add(f.value.len()));
            if full_url
                .len()
                .saturating_add(hdr_bytes)
                .saturating_add(body_len)
                > route.request_bytes
                || field_bytes.saturating_add(body_len) > route.request_bytes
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

    // Copy host `forward_headers` ONLY for same-origin routes, NEVER to third-party origins,
    // gated by the verified `actor_broker_checked::ssr_mediation::admit_forward_header` kernel.
    let mut headers = BTreeMap::new();
    let is_same_origin = route.origin.is_none();
    if let Some(ctx) = host {
        for (k, v) in &ctx.forward_headers {
            let name_bytes = k.as_bytes().to_vec();
            if verified_admit_forward_header(is_same_origin, &name_bytes)
                && is_valid_http_header_value(v)
            {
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

pub(crate) fn find_actor_grant(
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

pub(crate) fn is_actor_host_op_authorized(
    bundle: &SsrBundle,
    actor_idx: u32,
    operation: &str,
) -> bool {
    if bundle.manifest.actor_host_ops.is_empty() && !bundle.has_explicit_grants {
        return true;
    }
    bundle
        .manifest
        .actor_host_ops
        .get(actor_idx as usize)
        .is_some_and(|ops| ops.iter().any(|op| op == operation))
}

pub(crate) fn find_approved_cap<'a>(
    manifest: &'a WasmManifest,
    route: &RouteRule,
    operation: &str,
) -> Option<&'a CapabilityBindingEntry> {
    let binding_name = manifest
        .op_to_binding
        .get(operation)
        .map(String::as_str)
        .or_else(|| (!route.binding.is_empty()).then_some(route.binding.as_str()));
    manifest.capabilities.approved.iter().find(|c| {
        binding_name.is_some_and(|b| c.binding == b)
            || (!route.binding.is_empty() && c.binding == route.binding)
            || c.operations.iter().any(|op| op == operation)
    })
}

pub(crate) fn find_approved_trust<'a>(
    manifest: &'a WasmManifest,
    route: &RouteRule,
    operation: &str,
) -> Option<&'a str> {
    find_approved_cap(manifest, route, operation).map(|c| c.trust.as_str())
}

pub(crate) fn resolve_binding_name<'a>(
    manifest: &'a WasmManifest,
    route: &'a RouteRule,
    approved_cap: Option<&'a CapabilityBindingEntry>,
    operation: &'a str,
) -> Option<&'a str> {
    approved_cap
        .map(|c| c.binding.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            manifest
                .op_to_binding
                .get(operation)
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| (!route.binding.is_empty()).then_some(route.binding.as_str()))
}

pub(crate) fn resolve_actor_name(
    bundle: &SsrBundle,
    actor_idx: u32,
    operation: &str,
    approved_cap: Option<&CapabilityBindingEntry>,
) -> String {
    let actor_id = (actor_idx as usize).saturating_add(1);
    if let Some(entry) = bundle
        .manifest
        .actor_grants
        .iter()
        .find(|ag| ag.actor == actor_id && ag.operation == operation)
        && !entry.actor_name.is_empty()
    {
        return entry.actor_name.clone();
    }
    if let Some(entry) = bundle
        .manifest
        .actor_grants
        .iter()
        .find(|ag| ag.actor == actor_id && !ag.actor_name.is_empty())
    {
        return entry.actor_name.clone();
    }
    if let Some(cap) = approved_cap
        && let Some(first) = cap.actors.first()
        && !first.is_empty()
    {
        return first.clone();
    }
    format!("actor_{actor_idx}")
}

pub(crate) fn is_ssr_deferred_host_adapter(adapter: &str) -> bool {
    !matches!(adapter, "history_watch" | "session_info")
}

pub(crate) fn format_shell_chunk(
    bundle: &SsrBundle,
    req: &SsrRequest,
    page: &ResolvedPageOptions,
    resolved_csp: &str,
    chunks: &[SsrChunk],
) -> io::Result<String> {
    let manifest = &bundle.manifest;
    validate_manifest_layout_and_surfaces(manifest)?;
    validate_ssr_chunks(manifest, chunks)?;
    let app_base = page.application_base.as_str();
    let asset_base = page.asset_base.as_str();
    let autostart_str = if page.autostart { "true" } else { "false" };

    let mut out = String::with_capacity(4096);
    out.push_str("<!doctype html><html lang=\"en\" data-wodget-autostart=\"");
    out.push_str(autostart_str);
    out.push_str("\" data-wodget-manifest=\"");
    out.push_str(&escape_attr(&format!("{asset_base}manifest.json")));
    out.push_str("\" data-app-base=\"");
    out.push_str(&escape_attr(app_base));
    out.push_str("\" data-wodget-asset-base=\"");
    out.push_str(&escape_attr(asset_base));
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
    out.push_str(&escape_attr(resolved_csp));
    out.push_str("\"><title>");
    out.push_str(&escape_text(&manifest.title));
    out.push_str("</title>");

    // Font preloads (deduplicated & sorted matching bundle.rs), rooted at `asset_base`.
    let font_preloads: BTreeSet<(&str, &str)> = manifest
        .assets
        .values()
        .filter(|a| a.kind == AssetKind::Font || a.mime.starts_with("font/"))
        .map(|a| (a.path.as_str(), a.mime.as_str()))
        .collect();
    for (path, mime) in font_preloads {
        out.push_str("<link rel=\"preload\" as=\"font\" href=\"");
        out.push_str(&escape_attr(&format!(
            "{asset_base}{}",
            clean_rel_ref(path)
        )));
        out.push_str("\" type=\"");
        out.push_str(&escape_attr(mime));
        out.push_str("\" crossorigin>");
    }

    // Stylesheets & modulepreloads rooted at `asset_base`.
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
    out.push_str(&escape_attr(&format!("{asset_base}{css_rel}")));
    out.push_str("\">");
    for stylesheet in &page.stylesheets {
        out.push_str("<link rel=\"stylesheet\" href=\"");
        out.push_str(&escape_attr(stylesheet));
        out.push_str("\">");
    }
    out.push_str("<link rel=\"modulepreload\" href=\"");
    out.push_str(&escape_attr(&format!("{asset_base}{dom_shell_rel}")));
    out.push_str("\">");
    if let Some(ref bootstrap) = page.bootstrap_module {
        out.push_str("<link rel=\"modulepreload\" href=\"");
        out.push_str(&escape_attr(bootstrap));
        out.push_str("\">");
    }

    let stream_swap_rel = manifest
        .runtime
        .stream_swap
        .as_deref()
        .map(clean_rel_ref)
        .filter(|s| !s.is_empty())
        .or_else(|| bundle.stream_swap_mjs.as_ref().map(|_| "stream-swap.mjs"));
    if let Some(swap_rel) = stream_swap_rel {
        out.push_str("<link rel=\"preload\" as=\"script\" href=\"");
        out.push_str(&escape_attr(&format!("{asset_base}{swap_rel}")));
        out.push_str("\">");
    }

    // Fetch preloads for actor_modules (P8) or shared actor_wasm, broker_wasm, and optional wir (Option B P1!), rooted at `asset_base`.
    if let Some(modules) = manifest
        .runtime
        .actor_modules
        .as_deref()
        .filter(|m| !m.is_empty())
    {
        let mut preloaded_fetch: BTreeSet<&str> = BTreeSet::new();
        for m in modules {
            let clean_wasm = clean_rel_ref(&m.wasm);
            if !clean_wasm.is_empty() && preloaded_fetch.insert(clean_wasm) {
                out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
                out.push_str(&escape_attr(&format!("{asset_base}{clean_wasm}")));
                out.push_str("\">");
            }
            if let Some(wir_rel) = m
                .wir
                .as_deref()
                .map(clean_rel_ref)
                .filter(|s| !s.is_empty())
                && preloaded_fetch.insert(wir_rel)
            {
                out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
                out.push_str(&escape_attr(&format!("{asset_base}{wir_rel}")));
                out.push_str("\">");
            }
        }
        let broker_rel = clean_rel_ref(&manifest.runtime.broker_wasm);
        if !broker_rel.is_empty() && preloaded_fetch.insert(broker_rel) {
            out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
            out.push_str(&escape_attr(&format!("{asset_base}{broker_rel}")));
            out.push_str("\">");
        }
        if manifest.actor_isolation != Some(ActorIsolationMode::PerActor)
            && modules.iter().any(|m| m.needs_wir && m.wir.is_none())
            && let Some(wir_rel) = manifest
                .runtime
                .wir
                .as_deref()
                .map(clean_rel_ref)
                .filter(|s| !s.is_empty())
            && preloaded_fetch.insert(wir_rel)
        {
            out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
            out.push_str(&escape_attr(&format!("{asset_base}{wir_rel}")));
            out.push_str("\">");
        }
    } else {
        let actor_rel = clean_rel_ref(&manifest.runtime.actor_wasm);
        if !actor_rel.is_empty() {
            out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
            out.push_str(&escape_attr(&format!("{asset_base}{actor_rel}")));
            out.push_str("\">");
        }
        let broker_rel = clean_rel_ref(&manifest.runtime.broker_wasm);
        if !broker_rel.is_empty() {
            out.push_str("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"");
            out.push_str(&escape_attr(&format!("{asset_base}{broker_rel}")));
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
            out.push_str(&escape_attr(&format!("{asset_base}{wir_rel}")));
            out.push_str("\">");
        }
    }

    // Inline JSON manifest data block (non-executable application/json, scoped to URL, escaped for </script>)
    out.push_str("<script type=\"application/json\" data-wodget-manifest=\"");
    out.push_str(&escape_attr(&format!("{asset_base}manifest.json")));
    out.push_str("\">");
    out.push_str(&escape_json_for_html_script(&bundle.manifest_json));
    out.push_str("</script>");

    // Load stream-swap.mjs synchronously in <head> (CSP script-src 'self', zero
    // inline scripts) so the pre-hydration edit journal and MutationObserver are
    // guaranteed installed before <body> controls are parsed or interactive.
    if let Some(swap_rel) = stream_swap_rel {
        out.push_str("<script src=\"");
        out.push_str(&escape_attr(&format!("{asset_base}{swap_rel}")));
        out.push_str("\"></script>");
    }

    out.push_str("</head><body><main id=\"app\" class=\"");
    out.push_str(&escape_attr(&manifest.layout));
    out.push_str("\" data-wodget-ssr=\"true\" data-wodget-dom-prefix=\"");
    out.push_str(&escape_attr(&req.dom_prefix));
    out.push_str("\">");

    let slot_compartments = surface_compartment_map(manifest);
    if !manifest.layout_tree.is_empty() {
        let mut chunks_by_slot: BTreeMap<&str, &SsrChunk> = BTreeMap::new();
        for chunk in chunks {
            chunks_by_slot.insert(chunk.slot_id.as_str(), chunk);
        }
        write_layout_tree_with_chunks(
            &manifest.layout_tree,
            &chunks_by_slot,
            &slot_compartments,
            &mut out,
        );
    } else if !manifest.surfaces.is_empty() {
        let mut chunks_by_slot: BTreeMap<&str, &SsrChunk> = BTreeMap::new();
        for chunk in chunks {
            chunks_by_slot.insert(chunk.slot_id.as_str(), chunk);
        }
        let mut emitted_slots: BTreeSet<&str> = BTreeSet::new();
        for surf in &manifest.surfaces {
            emitted_slots.insert(surf.slot_id.as_str());
            out.push_str("<div data-wodget-slot=\"");
            out.push_str(&escape_attr(&surf.slot_id));
            out.push('"');
            if let Some(&actor_name) = slot_compartments.get(surf.slot_id.as_str()) {
                out.push_str(" data-compartment=\"");
                out.push_str(&escape_attr(actor_name));
                out.push('"');
            }
            out.push('>');
            if let Some(chunk) = chunks_by_slot.get(surf.slot_id.as_str()) {
                out.push_str(&chunk.html);
            }
            out.push_str("</div>");
        }
        for chunk in chunks {
            if emitted_slots.contains(chunk.slot_id.as_str()) {
                continue;
            }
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
    } else {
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
    }
    out.push_str("</main>");
    Ok(out)
}

/// Exact serialized HTML byte length of an Option A `<script type="application/json" data-wodget-replay="...">...</script>` block.
pub(crate) fn serialized_option_a_replay_script_bytes(
    dom_prefix: &str,
    replay_entries: &[ReplayEntry],
) -> io::Result<usize> {
    if replay_entries.is_empty() {
        return Ok(0);
    }
    const SCRIPT_STATIC: usize = "<script type=\"application/json\" data-wodget-replay=\"".len()
        + "\">".len()
        + "</script>".len();
    let prefix_len = escape_attr(dom_prefix).len();
    let json_bytes = counted_escaped_json_bytes(&replay_entries)?;
    SCRIPT_STATIC
        .checked_add(prefix_len)
        .and_then(|v| v.checked_add(json_bytes))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "replay script byte overflow"))
}

pub(crate) fn format_update_chunk_string(
    manifest: &WasmManifest,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    replay_entries: &[ReplayEntry],
    observe: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<(String, usize)> {
    validate_ssr_chunks(manifest, chunks)?;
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
    let mut replay_bytes = 0usize;
    if !replay_entries.is_empty() {
        let before = out.len();
        out.push_str("<script type=\"application/json\" data-wodget-replay=\"");
        out.push_str(&escaped_prefix);
        out.push_str("\">");
        let json_start = out.len();
        {
            let mut jw = HtmlScriptJsonStringWriter::new(&mut out);
            serde_json::to_writer(&mut jw, replay_entries)
                .map_err(|e| io::Error::other(format!("replay JSON serialization failed: {e}")))?;
            jw.flush()?;
        }
        let json_end = out.len();
        observe(&out[json_start..json_end])?;
        out.push_str("</script>");
        replay_bytes = out.len() - before;
    }
    Ok((out, replay_bytes))
}

fn flush_update_chunk<W: Write>(
    writer: &mut W,
    manifest: &WasmManifest,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    replay_entries: &[ReplayEntry],
    report: &mut SsrStreamReport,
) -> io::Result<usize> {
    if chunks.is_empty() && replay_entries.is_empty() {
        return Ok(0);
    }
    let (out, replay_bytes) =
        format_update_chunk_string(manifest, dom_prefix, chunks, replay_entries, |_| Ok(()))?;
    writer.write_all(out.as_bytes())?;
    writer.flush()?;
    report.replay_entries_emitted += replay_entries.len();
    report.update_chunks += 1;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(out.len());
    Ok(replay_bytes)
}

pub(crate) fn format_final_chunk(bundle: &SsrBundle, page: &ResolvedPageOptions) -> String {
    let asset_base = page.asset_base.as_str();
    let dom_shell_rel = clean_rel_ref(if bundle.manifest.runtime.dom_shell.is_empty() {
        "dom-shell.mjs"
    } else {
        bundle.manifest.runtime.dom_shell.as_str()
    });
    let mut out = String::from("<meta name=\"wodget-stream-complete\" content=\"true\">");
    if let Some(ref bootstrap) = page.bootstrap_module {
        out.push_str("<script type=\"module\" src=\"");
        out.push_str(&escape_attr(bootstrap));
        out.push_str("\"></script>");
    } else if page.autostart {
        out.push_str("<script type=\"module\" src=\"");
        out.push_str(&escape_attr(&format!("{asset_base}{dom_shell_rel}")));
        out.push_str("\"></script>");
    }
    out.push_str("</body></html>");
    out
}

pub(crate) fn route_response_limit(route: &RouteRule) -> Option<usize> {
    if route.local_only {
        return (route.response_bytes > 0).then_some(route.response_bytes);
    }
    get_route_response_limit(route)
}

enum WorkerQueryOutcome {
    Outcome(SsrQueryOutcome),
    TimedOut,
    Cancelled,
}

enum WorkerMsg {
    BrokerIssue {
        dispatch_id: u64,
        wire_req: BrokerRequest,
        reply: mpsc::SyncSender<Result<bool, String>>,
    },
    Completed {
        dispatch_id: u64,
        outcome: WorkerQueryOutcome,
    },
}

enum QueryWork {
    DirectLegacy {
        query_req: SsrQueryRequest,
        operation: String,
        binding: String,
        credential_mode: SsrCredentialMode,
        resource_admission: SsrResourceAdmission,
    },
    DirectNeutral {
        query_req: SsrQueryRequest,
        operation: String,
        binding: String,
        credential_mode: SsrCredentialMode,
        resource_admission: SsrResourceAdmission,
    },
    TrustedHost {
        capability: Arc<dyn SsrTrustedCapability>,
        operation: String,
        binding: String,
        export_id: Option<String>,
        source_digest: Option<String>,
        binding_digest: Option<String>,
        plan_digest: Option<String>,
        actor_name: String,
        arg_json: String,
        route: RouteRule,
        origins: BTreeMap<String, usize>,
        host: Option<SsrHostContext>,
        credential_mode: SsrCredentialMode,
        resource_admission: SsrResourceAdmission,
        cancel_flag: Arc<AtomicBool>,
    },
    ConfinedWasm {
        factory: Arc<dyn WasmCapabilityFactory>,
        operation: String,
        binding: String,
        arg_json: String,
        route: RouteRule,
        origins: BTreeMap<String, usize>,
        host: Option<SsrHostContext>,
        credential_mode: SsrCredentialMode,
        resource_admission: SsrResourceAdmission,
    },
}

impl QueryWork {
    fn route_deadline_ms(&self) -> Option<u32> {
        match self {
            Self::DirectLegacy { query_req, .. } | Self::DirectNeutral { query_req, .. } => {
                query_req.route.deadline_ms
            }
            Self::TrustedHost { route, .. } | Self::ConfinedWasm { route, .. } => route.deadline_ms,
        }
    }

    fn enforces_raw_response_budget(&self) -> bool {
        match self {
            Self::DirectLegacy { .. } => false,
            Self::DirectNeutral { .. } | Self::TrustedHost { .. } | Self::ConfinedWasm { .. } => {
                true
            }
        }
    }
}

pub(crate) fn clamp_remaining_budget(
    rem: Duration,
    route_deadline_ms: Option<u32>,
) -> (Duration, u64) {
    let dur = match route_deadline_ms.filter(|&ms| ms > 0) {
        Some(ms) => rem.min(Duration::from_millis(u64::from(ms))),
        None => rem,
    };
    let ms = dur.as_millis().min(u128::from(u64::MAX)) as u64;
    let clamped_ms = if ms == 0 && !dur.is_zero() { 1 } else { ms };
    (dur, clamped_ms)
}

/// Acquires and injects declared host credential headers into `query_req.headers`
/// ONLY *after* broker `Issue` authorization has succeeded (Sec. 3).
#[allow(clippy::too_many_arguments)]
pub(crate) fn inject_sync_credentials(
    operation: &str,
    binding: &str,
    route: &RouteRule,
    query_req: &mut SsrQueryRequest,
    credential_mode: &SsrCredentialMode,
    remaining_deadline: Duration,
    allow_in_process_authorized: bool,
) -> Result<(), (&'static str, String)> {
    if route.credential_headers.is_empty() {
        return Ok(());
    }
    let existing_pairs: Vec<(String, String)> = query_req
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    match credential_mode {
        SsrCredentialMode::None => Err((
            "auth_required",
            "route requires host credentials (SsrCredentialMode::None)".to_owned(),
        )),
        SsrCredentialMode::InProcessAuthorized => {
            if allow_in_process_authorized {
                prevalidate_credential_route(route, &query_req.url, &existing_pairs)
                    .map_err(|err| (err.code(), err.to_string()))?;
                Ok(())
            } else {
                Err((
                    "auth_required",
                    "route requires HttpHeaders credential provider".to_owned(),
                ))
            }
        }
        SsrCredentialMode::HttpHeaders(provider) => {
            prevalidate_credential_route(route, &query_req.url, &existing_pairs)
                .map_err(|err| (err.code(), err.to_string()))?;
            let cred_req = SsrCredentialRequest {
                plan_digest: route.plan_digest.clone(),
                operation: operation.to_owned(),
                binding: binding.to_owned(),
                export_id: route.export.clone(),
                origin: route.origin.clone(),
                destination: route.destination.clone(),
                required_headers: route.credential_headers.clone(),
                remaining_deadline,
            };
            let creds = provider
                .acquire(&cred_req)
                .map_err(|err| (err.code(), err.safe_message().to_owned()))?;
            let validated = validate_and_prepare_credential_headers(
                route,
                &creds,
                &query_req.headers,
                &query_req.url,
                query_req.body.as_deref().map_or(0, <[u8]>::len),
                query_req.origin.as_deref(),
            )?;
            for (k, v) in validated {
                query_req.headers.insert(k, v);
            }
            Ok(())
        }
    }
}

fn request_broker_issue(
    tx: &mpsc::Sender<WorkerMsg>,
    dispatch_id: u64,
    wire_req: BrokerRequest,
    deadline: Instant,
) -> Result<bool, SsrMediatedFetchError> {
    let Some(rem) = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
    else {
        return Err(SsrMediatedFetchError::Cancelled);
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if tx
        .send(WorkerMsg::BrokerIssue {
            dispatch_id,
            wire_req,
            reply: reply_tx,
        })
        .is_err()
    {
        return Err(SsrMediatedFetchError::Cancelled);
    }
    match reply_rx.recv_timeout(rem) {
        Ok(Ok(approved)) => Ok(approved),
        Ok(Err(msg)) if msg == "EFFECT_CANCELLED" => Err(SsrMediatedFetchError::Cancelled),
        Ok(Err(msg)) => Err(SsrMediatedFetchError::Denied(msg)),
        Err(_) => Err(SsrMediatedFetchError::Cancelled),
    }
}

fn execute_direct_neutral_http<T: SsrTransport + ?Sized>(
    transport: &T,
    req: &SsrQueryRequest,
    resource_admission: &SsrResourceAdmission,
) -> WorkerQueryOutcome {
    let resp = match transport.execute_http(req) {
        SsrHttpOutcome::Response(resp) => resp,
        SsrHttpOutcome::Error { code, message } => {
            if code == "cancelled" {
                return WorkerQueryOutcome::Cancelled;
            }
            return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message });
        }
        SsrHttpOutcome::Defer => return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer),
    };

    let max_resp_bytes = get_route_response_limit(&req.route);
    let remaining_body_bytes =
        match measure_response_headers(&resp.headers, &req.route, max_resp_bytes) {
            Ok(rem) => rem,
            Err(reason) => {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "budget".to_owned(),
                    message: reason,
                });
            }
        };
    if let Some(rem) = remaining_body_bytes
        && resp.body.len() > rem
    {
        let display_max = max_resp_bytes.unwrap_or(rem);
        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
            code: "budget".to_owned(),
            message: format!(
                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                resp.body.len(),
                display_max
            ),
        });
    }

    // Host resource admission deferral for oversized SSR responses (Sec. 10).
    if resource_admission.response_exceeds_ssr_limit(resp.body.len()) {
        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
    }

    if has_neutral_evaluator(&req.route) {
        return WorkerQueryOutcome::Outcome(resolve_neutral_query_response(&req.route, resp));
    }

    if (200..300).contains(&resp.status) {
        match String::from_utf8(resp.body) {
            Ok(body_text) => WorkerQueryOutcome::Outcome(SsrQueryOutcome::OkJson(body_text)),
            Err(_) => WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                code: "protocol".to_owned(),
                message: "neutral response body is not valid UTF-8".to_owned(),
            }),
        }
    } else {
        WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
            code: http_refusal_code(resp.status).to_owned(),
            message: format!("HTTP {}", resp.status),
        })
    }
}

pub(crate) fn is_closed_failure_code(code: &str) -> bool {
    matches!(
        code,
        "denied"
            | "auth_required"
            | "session_expired"
            | "forbidden"
            | "not_found"
            | "conflict"
            | "rate_limited"
            | "unavailable"
            | "timeout"
            | "budget"
            | "protocol"
            | "cancelled"
            | "unknown_completion"
    )
}

#[derive(Default)]
pub(crate) struct MediatedFetchState {
    pub(crate) dispatched: bool,
    pub(crate) deferred: bool,
    pub(crate) cancelled: bool,
    pub(crate) broker_denied: bool,
    pub(crate) auth_required_failure: Option<String>,
    pub(crate) credential_unavailable: Option<String>,
    pub(crate) request_budget_denied: bool,
    pub(crate) budget_failure: Option<String>,
    pub(crate) eval_failure: Option<(String, String)>,
    pub(crate) last_neutral_eval: Option<NeutralEvalResult>,
}

impl MediatedFetchState {
    /// Returns a fail-closed error immediately if any sticky refusal/failure flag
    /// has already been latched on this mediated fetch session.
    pub(crate) fn sticky_failure(&self) -> Option<SsrMediatedFetchError> {
        if let Some(msg) = &self.budget_failure {
            return Some(SsrMediatedFetchError::Budget(msg.clone()));
        }
        if let Some((code, msg)) = &self.eval_failure {
            return Some(match code.as_str() {
                "auth_required" => SsrMediatedFetchError::AuthRequired(msg.clone()),
                "denied" => SsrMediatedFetchError::Denied(msg.clone()),
                "budget" => SsrMediatedFetchError::Budget(msg.clone()),
                "protocol" => SsrMediatedFetchError::Protocol(msg.clone()),
                "cancelled" => SsrMediatedFetchError::Cancelled,
                _ => SsrMediatedFetchError::Unavailable(msg.clone()),
            });
        }
        if let Some(msg) = &self.auth_required_failure {
            return Some(SsrMediatedFetchError::AuthRequired(msg.clone()));
        }
        if self.request_budget_denied {
            return Some(SsrMediatedFetchError::Budget(
                "REQUEST_BUDGET_EXCEEDED: mediated fetch already exceeded budget".to_owned(),
            ));
        }
        if self.broker_denied {
            return Some(SsrMediatedFetchError::Denied(
                "WASM_BROKER_DENIED: mediated fetch already denied".to_owned(),
            ));
        }
        if let Some(msg) = &self.credential_unavailable {
            return Some(SsrMediatedFetchError::Unavailable(msg.clone()));
        }
        None
    }
}

struct WorkerMediatedFetcher<'a, T: SsrTransport + ?Sized> {
    dispatch_id: u64,
    effect_id: u32,
    operation: &'a str,
    binding: &'a str,
    route: &'a RouteRule,
    origins: &'a BTreeMap<String, usize>,
    host: Option<&'a SsrHostContext>,
    credential_mode: &'a SsrCredentialMode,
    resource_admission: &'a SsrResourceAdmission,
    transport: &'a T,
    tx: &'a mpsc::Sender<WorkerMsg>,
    deadline: Instant,
    state: &'a mut MediatedFetchState,
}

impl<T: SsrTransport + ?Sized> SsrMediatedFetcher for WorkerMediatedFetcher<'_, T> {
    fn fetch(
        &mut self,
        req: SsrMediatedFetchRequest,
    ) -> Result<SsrHttpResponse, SsrMediatedFetchError> {
        if self.route.local_only {
            self.state.broker_denied = true;
            return Err(SsrMediatedFetchError::Denied(
                "WASM_BROKER_DENIED: local-only capability has no transport authority".to_owned(),
            ));
        }
        if self.state.dispatched {
            self.state.broker_denied = true;
            return Err(SsrMediatedFetchError::Denied(
                "WASM_BROKER_DENIED: unauthorized or replayed fetch".to_owned(),
            ));
        }
        if let Some(err) = self.state.sticky_failure() {
            return Err(err);
        }
        let mut canonical = build_canonical_fetch_request(
            self.effect_id,
            &req,
            self.route,
            self.origins,
            self.host,
        )
        .map_err(|err| {
            self.state.broker_denied = true;
            SsrMediatedFetchError::Denied(format!("WASM_BROKER_DENIED: {}", err.message))
        })?;

        if let Err(reason) = check_canonical_request_byte_budget(&canonical, self.route) {
            self.state.request_budget_denied = true;
            return Err(SsrMediatedFetchError::Budget(reason));
        }

        let Some(rem) = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            self.state.cancelled = true;
            return Err(SsrMediatedFetchError::Cancelled);
        };
        let (_, rem_ms) = clamp_remaining_budget(rem, self.route.deadline_ms);
        canonical.query_req.deadline_ms = rem_ms;

        if self.route.credential_headers.is_empty() && self.transport.defers_all_queries() {
            self.state.deferred = true;
            return Err(SsrMediatedFetchError::Deferred);
        }

        match request_broker_issue(self.tx, self.dispatch_id, canonical.wire_req, self.deadline) {
            Ok(true) => {}
            Ok(false) => {
                self.state.broker_denied = true;
                return Err(SsrMediatedFetchError::Denied(format!(
                    "WASM_BROKER_DENIED: unauthorized or replayed fetch ({} {})",
                    canonical.query_req.method, canonical.query_req.url
                )));
            }
            Err(SsrMediatedFetchError::Cancelled) => {
                self.state.cancelled = true;
                return Err(SsrMediatedFetchError::Cancelled);
            }
            Err(SsrMediatedFetchError::Denied(msg)) => {
                self.state.broker_denied = true;
                return Err(SsrMediatedFetchError::Denied(msg));
            }
            Err(err) => return Err(err),
        }

        // Recompute remaining transport deadline after broker approval wait so
        // broker latency is deducted from the budget handed to credential
        // acquisition and `execute_http`.
        let Some(post_broker_rem) = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            self.state.cancelled = true;
            return Err(SsrMediatedFetchError::Cancelled);
        };
        let (post_broker_dur, post_broker_rem_ms) =
            clamp_remaining_budget(post_broker_rem, self.route.deadline_ms);
        canonical.query_req.deadline_ms = post_broker_rem_ms;

        // Inject host credential headers ONLY *after* broker `Issue` succeeded (Sec. 3).
        if let Err((code, msg)) = inject_sync_credentials(
            self.operation,
            self.binding,
            self.route,
            &mut canonical.query_req,
            self.credential_mode,
            post_broker_dur,
            true,
        ) {
            return match code {
                "auth_required" => {
                    self.state.auth_required_failure = Some(msg.clone());
                    Err(SsrMediatedFetchError::AuthRequired(msg))
                }
                "budget" => {
                    self.state.request_budget_denied = true;
                    self.state.budget_failure = Some(msg.clone());
                    Err(SsrMediatedFetchError::Budget(msg))
                }
                "cancelled" => {
                    self.state.cancelled = true;
                    Err(SsrMediatedFetchError::Cancelled)
                }
                "denied" => {
                    self.state.broker_denied = true;
                    Err(SsrMediatedFetchError::Denied(msg))
                }
                _ => {
                    self.state.credential_unavailable = Some(msg.clone());
                    Err(SsrMediatedFetchError::Unavailable(msg))
                }
            };
        }

        // Recompute remaining transport deadline after credential acquisition so
        // credential latency is deducted from the budget handed to `execute_http`.
        let Some(post_cred_rem) = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            self.state.cancelled = true;
            return Err(SsrMediatedFetchError::Cancelled);
        };
        let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, self.route.deadline_ms);
        canonical.query_req.deadline_ms = post_cred_ms;

        if self.transport.defers_all_queries() {
            self.state.deferred = true;
            return Err(SsrMediatedFetchError::Deferred);
        }

        self.state.dispatched = true;
        let resp = match self.transport.execute_http(&canonical.query_req) {
            SsrHttpOutcome::Response(resp) => resp,
            SsrHttpOutcome::Defer => {
                self.state.deferred = true;
                return Err(SsrMediatedFetchError::Deferred);
            }
            SsrHttpOutcome::Error { code, message } => {
                return match code.as_str() {
                    "auth_required" => {
                        self.state.auth_required_failure = Some(message.clone());
                        Err(SsrMediatedFetchError::AuthRequired(message))
                    }
                    "budget" => {
                        self.state.budget_failure = Some(message.clone());
                        Err(SsrMediatedFetchError::Budget(message))
                    }
                    "denied" => {
                        self.state.broker_denied = true;
                        Err(SsrMediatedFetchError::Denied(message))
                    }
                    "protocol" => Err(SsrMediatedFetchError::Protocol(message)),
                    "cancelled" => {
                        self.state.cancelled = true;
                        Err(SsrMediatedFetchError::Cancelled)
                    }
                    _ => Err(SsrMediatedFetchError::Unavailable(message)),
                };
            }
        };

        let max_resp_bytes = get_route_response_limit(self.route);
        let remaining_body_bytes =
            match measure_response_headers(&resp.headers, self.route, max_resp_bytes) {
                Ok(rem) => rem,
                Err(reason) => {
                    self.state.budget_failure = Some(reason.clone());
                    return Err(SsrMediatedFetchError::Budget(reason));
                }
            };
        if let Some(rem_bytes) = remaining_body_bytes
            && resp.body.len() > rem_bytes
        {
            let display_max = max_resp_bytes.unwrap_or(rem_bytes);
            let reason = format!(
                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                resp.body.len(),
                display_max
            );
            self.state.budget_failure = Some(reason.clone());
            return Err(SsrMediatedFetchError::Budget(reason));
        }

        if self
            .resource_admission
            .response_exceeds_ssr_limit(resp.body.len())
        {
            self.state.deferred = true;
            return Err(SsrMediatedFetchError::Deferred);
        }

        if has_neutral_evaluator(self.route) {
            let eval_res = evaluate_neutral_response(self.route, &resp, None, None);
            // Only record protocol failure (0 or >1 matching rules) here.
            // `Indeterminate` rules with `completion.tag == "ok"` or `"failed"` are
            // verified against the capability's final decoded completion after `invoke`
            // returns, matching `src/runtime/provider.rs:291-295`.
            if let NeutralEvalResult::ProtocolError { ref reason, .. } = eval_res {
                self.state.eval_failure = Some(("protocol".to_owned(), reason.clone()));
            }
            self.state.last_neutral_eval = Some(eval_res);
        }

        Ok(resp)
    }
}

/// Validates a `trusted_host` capability's final outcome against observed
/// mediated fetch state and `route.neutral_responses` (shared by sync and async SSR).
pub(crate) fn finalize_trusted_host_outcome(
    route: &RouteRule,
    state: MediatedFetchState,
    outcome: SsrQueryOutcome,
    resource_admission: &SsrResourceAdmission,
) -> Option<SsrQueryOutcome> {
    if let Some(budget_msg) = state.budget_failure {
        return Some(SsrQueryOutcome::Error {
            code: "budget".to_owned(),
            message: budget_msg,
        });
    }
    let neutral_eval = has_neutral_evaluator(route);
    if neutral_eval
        && state.dispatched
        && let Some((code, message)) = state.eval_failure
    {
        return Some(SsrQueryOutcome::Error { code, message });
    }
    if let Some(auth_msg) = state.auth_required_failure {
        return Some(SsrQueryOutcome::Error {
            code: "auth_required".to_owned(),
            message: auth_msg,
        });
    }
    if state.request_budget_denied {
        let message = match outcome {
            SsrQueryOutcome::Error { message, .. } if !message.is_empty() => message,
            _ => "REQUEST_BUDGET_EXCEEDED".to_owned(),
        };
        return Some(SsrQueryOutcome::Error {
            code: "budget".to_owned(),
            message,
        });
    }
    if state.broker_denied {
        let message = match outcome {
            SsrQueryOutcome::Error { message, .. } if !message.is_empty() => message,
            _ => "WASM_BROKER_DENIED: mediated fetch denied".to_owned(),
        };
        return Some(SsrQueryOutcome::Error {
            code: "denied".to_owned(),
            message,
        });
    }
    if let Some(unavail_msg) = state.credential_unavailable {
        return Some(SsrQueryOutcome::Error {
            code: "unavailable".to_owned(),
            message: unavail_msg,
        });
    }
    if state.cancelled {
        return None;
    }
    if state.deferred {
        return Some(SsrQueryOutcome::Defer);
    }

    let resolved = match outcome {
        SsrQueryOutcome::Defer => SsrQueryOutcome::Defer,
        SsrQueryOutcome::OkJson(payload) => {
            if resource_admission.response_exceeds_ssr_limit(payload.len()) {
                return Some(SsrQueryOutcome::Defer);
            }
            if neutral_eval && state.dispatched {
                let matched_rule = match state.last_neutral_eval {
                    Some(NeutralEvalResult::Matched(ref rule))
                    | Some(NeutralEvalResult::Indeterminate { ref rule, .. }) => Some(rule),
                    _ => None,
                };
                let valid = matched_rule.is_some_and(|rule| {
                    matches_neutral_completion(rule, "ok", Some(&payload))
                        && serde_json::from_str::<JsonValue>(&payload).is_ok()
                });
                if !valid {
                    return Some(SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: "trusted_host capability completion violates approved neutral evaluator rule".to_owned(),
                    });
                }
            }
            SsrQueryOutcome::OkJson(payload)
        }
        SsrQueryOutcome::Tagged { variant, raw_json } => {
            if resource_admission.response_exceeds_ssr_limit(raw_json.len()) {
                return Some(SsrQueryOutcome::Defer);
            }
            if neutral_eval && state.dispatched {
                return Some(SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: "trusted_host neutral completion must return OkJson, not Tagged"
                        .to_owned(),
                });
            }
            SsrQueryOutcome::Tagged { variant, raw_json }
        }
        SsrQueryOutcome::Error { code, message } => {
            if let Some(auth_msg) = state.auth_required_failure {
                return Some(SsrQueryOutcome::Error {
                    code: "auth_required".to_owned(),
                    message: auth_msg,
                });
            }
            if !state.dispatched && code == "cancelled" {
                return None;
            }
            if neutral_eval && state.dispatched {
                let matched_rule = match state.last_neutral_eval {
                    Some(NeutralEvalResult::Matched(ref rule))
                    | Some(NeutralEvalResult::Indeterminate { ref rule, .. }) => Some(rule),
                    _ => None,
                };
                if let Some(rule) = matched_rule {
                    if rule.verdict != "applied"
                        && rule.completion.tag == "failed"
                        && matches_neutral_completion(rule, "failed", Some(&code))
                    {
                        let out_code = rule
                            .completion
                            .code
                            .clone()
                            .filter(|c| is_closed_failure_code(c))
                            .unwrap_or_else(|| {
                                if is_closed_failure_code(&code) {
                                    code
                                } else {
                                    "denied".to_owned()
                                }
                            });
                        return Some(SsrQueryOutcome::Error {
                            code: out_code,
                            message,
                        });
                    }
                    if state.request_budget_denied {
                        return Some(SsrQueryOutcome::Error {
                            code: "budget".to_owned(),
                            message,
                        });
                    }
                    if state.broker_denied {
                        return Some(SsrQueryOutcome::Error {
                            code: "denied".to_owned(),
                            message,
                        });
                    }
                    return Some(SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: format!(
                            "trusted_host capability error ({code}) violates approved neutral evaluator rule: {message}"
                        ),
                    });
                }
                let normalized_code = if state.request_budget_denied {
                    "budget"
                } else if state.broker_denied {
                    "denied"
                } else {
                    "unavailable"
                };
                return Some(SsrQueryOutcome::Error {
                    code: normalized_code.to_owned(),
                    message,
                });
            }
            let out_code = if state.request_budget_denied {
                "budget".to_owned()
            } else if state.broker_denied {
                "denied".to_owned()
            } else if is_closed_failure_code(&code) {
                code
            } else {
                "unavailable".to_owned()
            };
            SsrQueryOutcome::Error {
                code: out_code,
                message,
            }
        }
    };
    Some(resolved)
}

#[allow(clippy::too_many_arguments)]
fn execute_trusted_host_worker<T: SsrTransport + ?Sized>(
    dispatch_id: u64,
    effect_id: u32,
    capability: &dyn SsrTrustedCapability,
    operation: &str,
    binding: &str,
    export_id: Option<&str>,
    source_digest: Option<&str>,
    binding_digest: Option<&str>,
    plan_digest: Option<&str>,
    actor_name: &str,
    arg_json: &str,
    route: &RouteRule,
    origins: &BTreeMap<String, usize>,
    host: Option<&SsrHostContext>,
    credential_mode: &SsrCredentialMode,
    resource_admission: &SsrResourceAdmission,
    cancel_flag: Arc<AtomicBool>,
    transport: &T,
    tx: &mpsc::Sender<WorkerMsg>,
    deadline: Instant,
    deadline_dur: Duration,
    deadline_ms: u64,
) -> WorkerQueryOutcome {
    // Fail closed BEFORE invoking trusted_host capability if route requires credentials
    // and neither HttpHeaders nor explicit InProcessAuthorized was configured.
    if !route.credential_headers.is_empty() && matches!(credential_mode, SsrCredentialMode::None) {
        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
            code: "auth_required".to_owned(),
            message: "route requires host credentials (SsrCredentialMode::None)".to_owned(),
        });
    }

    let mut state = MediatedFetchState::default();
    let outcome = {
        let mut fetcher = WorkerMediatedFetcher {
            dispatch_id,
            effect_id,
            operation,
            binding,
            route,
            origins,
            host,
            credential_mode,
            resource_admission,
            transport,
            tx,
            deadline,
            state: &mut state,
        };
        let mut ctx = SsrTrustedContext {
            operation,
            binding,
            export_id,
            source_digest,
            binding_digest,
            plan_digest,
            actor_name,
            effect_id,
            arg_json,
            route,
            expected_completions: &route.neutral_responses,
            host,
            host_context: host,
            remaining_deadline: deadline_dur,
            deadline_ms,
            cancelled: Arc::clone(&cancel_flag),
            credential_mode: credential_mode.kind(),
            fetcher: &mut fetcher,
        };
        capability.invoke(&mut ctx)
    };

    let pre_fetch_cancelled = !state.cancelled
        && !state.dispatched
        && matches!(&outcome, SsrQueryOutcome::Error { code, .. } if code == "cancelled");
    match finalize_trusted_host_outcome(route, state, outcome, resource_admission) {
        Some(resolved) => WorkerQueryOutcome::Outcome(resolved),
        None => {
            if pre_fetch_cancelled
                || cancel_flag.load(Ordering::Acquire)
                || Instant::now() < deadline
            {
                WorkerQueryOutcome::Cancelled
            } else {
                WorkerQueryOutcome::TimedOut
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_confined_wasm_worker<T: SsrTransport + ?Sized>(
    dispatch_id: u64,
    effect_id: u32,
    factory: &dyn WasmCapabilityFactory,
    operation: &str,
    binding: &str,
    arg_json: &str,
    route: &RouteRule,
    origins: &BTreeMap<String, usize>,
    host: Option<&SsrHostContext>,
    credential_mode: &SsrCredentialMode,
    resource_admission: &SsrResourceAdmission,
    transport: &T,
    tx: &mpsc::Sender<WorkerMsg>,
    deadline: Instant,
) -> WorkerQueryOutcome {
    let raw_inst = match factory.instantiate() {
        Ok(inst) => inst,
        Err(message) => {
            return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                code: "unavailable".to_owned(),
                message,
            });
        }
    };
    // RAII guard ensures `dispose()` is called unconditionally on every exit path.
    let mut inst = WasmCapGuard::new(raw_inst);

    if inst.abi_version() != 1 {
        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
            code: "protocol".to_owned(),
            message: "WASM capability ABI version mismatch".to_owned(),
        });
    }

    let plan_bytes = factory.plan_json();
    if !plan_bytes.is_empty() {
        let init_rc = inst.init_plan(plan_bytes);
        if init_rc != STATUS_OK {
            let code = if init_rc == ERR_LIMIT_EXCEEDED {
                "budget"
            } else {
                "protocol"
            };
            return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                code: code.to_owned(),
                message: format!("cap_init_plan failed (rc={init_rc})"),
            });
        }
    }

    let Some(op_id) = factory.op_id_for(operation) else {
        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
            code: "protocol".to_owned(),
            message: format!("WASM capability missing op_id for operation `{operation}`"),
        });
    };

    let arg_bytes = if arg_json.is_empty() {
        b"{}".as_slice()
    } else {
        arg_json.as_bytes()
    };
    let start_rc = inst.start(op_id, arg_bytes);

    let outcome = match start_rc {
        STATUS_COMPLETE_OK => match String::from_utf8(inst.output().to_vec()) {
            Ok(out_text) => {
                if resource_admission.response_exceeds_ssr_limit(out_text.len()) {
                    SsrQueryOutcome::Defer
                } else {
                    SsrQueryOutcome::OkJson(out_text)
                }
            }
            Err(_) => SsrQueryOutcome::Error {
                code: "protocol".to_owned(),
                message: "WASM capability output is not valid UTF-8".to_owned(),
            },
        },
        STATUS_COMPLETE_ERR => match decode_strict_cap_failure(inst.output()) {
            Ok((code, msg)) => SsrQueryOutcome::Error {
                code,
                message: if msg.is_empty() {
                    "wasm capability error".to_owned()
                } else {
                    msg
                },
            },
            Err(reason) => SsrQueryOutcome::Error {
                code: "protocol".to_owned(),
                message: format!("malformed capability failure payload: {reason}"),
            },
        },
        STATUS_NEED_TRANSPORT => {
            if route.local_only {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "denied".to_owned(),
                    message: format!("local-only capability {binding} has no transport authority"),
                });
            }
            let norm_req = match NormalizedCapRequest::from_json_bytes(inst.output()) {
                Ok(r) => r,
                Err(err) => {
                    return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                        code: err.code.to_owned(),
                        message: err.message,
                    });
                }
            };
            let mut canonical =
                match build_canonical_cap_request(effect_id, &norm_req, route, origins, host) {
                    Ok(c) => c,
                    Err(err) => {
                        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: err.code.to_owned(),
                            message: err.message,
                        });
                    }
                };
            if let Err(reason) = check_canonical_request_byte_budget(&canonical, route) {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "budget".to_owned(),
                    message: reason,
                });
            }
            if route.credential_headers.is_empty() && transport.defers_all_queries() {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            let Some(rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return WorkerQueryOutcome::TimedOut;
            };
            let (_, rem_ms) = clamp_remaining_budget(rem, route.deadline_ms);
            canonical.query_req.deadline_ms = rem_ms;

            match request_broker_issue(tx, dispatch_id, canonical.wire_req, deadline) {
                Ok(true) => {}
                Ok(false) => {
                    return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                        code: "denied".to_owned(),
                        message: "broker denied WASM capability request".to_owned(),
                    });
                }
                Err(SsrMediatedFetchError::Cancelled) => {
                    return if Instant::now() < deadline {
                        WorkerQueryOutcome::Cancelled
                    } else {
                        WorkerQueryOutcome::TimedOut
                    };
                }
                Err(err) => {
                    return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                        code: err.code().to_owned(),
                        message: err.to_string(),
                    });
                }
            }

            // Recompute remaining transport deadline after broker approval wait so
            // broker latency is deducted from the budget handed to credential
            // acquisition and `execute_http`.
            let Some(post_broker_rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return WorkerQueryOutcome::TimedOut;
            };
            let (post_broker_dur, post_broker_rem_ms) =
                clamp_remaining_budget(post_broker_rem, route.deadline_ms);
            canonical.query_req.deadline_ms = post_broker_rem_ms;

            // Inject host credential headers ONLY *after* broker `Issue` succeeded (Sec. 3).
            // `confined_wasm` requires `HttpHeaders` (never `InProcessAuthorized`).
            if let Err((code, message)) = inject_sync_credentials(
                operation,
                binding,
                route,
                &mut canonical.query_req,
                credential_mode,
                post_broker_dur,
                false,
            ) {
                if code == "cancelled" {
                    return WorkerQueryOutcome::Cancelled;
                }
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: code.to_owned(),
                    message,
                });
            }

            // Recompute remaining transport deadline after credential acquisition so
            // credential latency is deducted from the budget handed to `execute_http`.
            let Some(post_cred_rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return WorkerQueryOutcome::TimedOut;
            };
            let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, route.deadline_ms);
            canonical.query_req.deadline_ms = post_cred_ms;

            if transport.defers_all_queries() {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }

            let resp = match transport.execute_http(&canonical.query_req) {
                SsrHttpOutcome::Response(resp) => resp,
                SsrHttpOutcome::Defer => {
                    return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
                }
                SsrHttpOutcome::Error { code, message } => {
                    if code == "cancelled" {
                        return WorkerQueryOutcome::Cancelled;
                    }
                    return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message });
                }
            };

            let max_resp_bytes = get_route_response_limit(route);
            let remaining_body_bytes =
                match measure_response_headers(&resp.headers, route, max_resp_bytes) {
                    Ok(rem_bytes) => rem_bytes,
                    Err(reason) => {
                        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "budget".to_owned(),
                            message: reason,
                        });
                    }
                };
            if let Some(rem_bytes) = remaining_body_bytes
                && resp.body.len() > rem_bytes
            {
                let display_max = max_resp_bytes.unwrap_or(rem_bytes);
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: "budget".to_owned(),
                    message: format!(
                        "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                        resp.body.len(),
                        display_max
                    ),
                });
            }

            if resource_admission.response_exceeds_ssr_limit(resp.body.len()) {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }

            let neutral_eval = has_neutral_evaluator(route);
            let filtered_headers: Vec<(String, String)> = resp
                .headers
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
                .cloned()
                .collect();
            let on_resp_rc = inst.on_response_with_headers(
                u32::from(resp.status),
                &filtered_headers,
                &resp.body,
            );
            match on_resp_rc {
                STATUS_COMPLETE_OK => {
                    let Ok(out_text) = String::from_utf8(inst.output().to_vec()) else {
                        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "protocol".to_owned(),
                            message: "WASM capability response output is not valid UTF-8"
                                .to_owned(),
                        });
                    };
                    if neutral_eval {
                        match evaluate_neutral_response(route, &resp, Some("ok"), Some(&out_text)) {
                            NeutralEvalResult::Matched(_)
                            | NeutralEvalResult::Indeterminate { .. } => {
                                if serde_json::from_str::<JsonValue>(&out_text).is_err() {
                                    return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                        code: "protocol".to_owned(),
                                        message:
                                            "WASM capability neutral ok payload is not valid JSON"
                                                .to_owned(),
                                    });
                                }
                            }
                            NeutralEvalResult::ProtocolError { reason, .. } => {
                                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                    code: "protocol".to_owned(),
                                    message: reason,
                                });
                            }
                        }
                    }
                    SsrQueryOutcome::OkJson(out_text)
                }
                STATUS_COMPLETE_ERR => {
                    let Ok((cap_code, cap_msg_raw)) = decode_strict_cap_failure(inst.output())
                    else {
                        return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                            code: "protocol".to_owned(),
                            message: "malformed capability failure payload".to_owned(),
                        });
                    };
                    let cap_message = if cap_msg_raw.is_empty() {
                        format!("HTTP {}", resp.status)
                    } else {
                        cap_msg_raw
                    };
                    if neutral_eval {
                        match evaluate_neutral_response(
                            route,
                            &resp,
                            Some("failed"),
                            Some(&cap_code),
                        ) {
                            NeutralEvalResult::Matched(rule) if rule.verdict == "applied" => {
                                SsrQueryOutcome::Error {
                                    code: "protocol".to_owned(),
                                    message: "neutral failed completion cannot use applied verdict"
                                        .to_owned(),
                                }
                            }
                            NeutralEvalResult::Matched(_)
                            | NeutralEvalResult::Indeterminate { .. } => SsrQueryOutcome::Error {
                                code: cap_code,
                                message: cap_message,
                            },
                            NeutralEvalResult::ProtocolError { reason, .. } => {
                                SsrQueryOutcome::Error {
                                    code: "protocol".to_owned(),
                                    message: reason,
                                }
                            }
                        }
                    } else {
                        let code = if !cap_code.is_empty() {
                            cap_code
                        } else {
                            http_refusal_code(resp.status).to_owned()
                        };
                        SsrQueryOutcome::Error {
                            code,
                            message: cap_message,
                        }
                    }
                }
                ERR_LIMIT_EXCEEDED => SsrQueryOutcome::Error {
                    code: "budget".to_owned(),
                    message: format!(
                        "cap_on_response exceeded capability input limit (rc={ERR_LIMIT_EXCEEDED})"
                    ),
                },
                other => SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: format!("cap_on_response unexpected rc={other}"),
                },
            }
        }
        ERR_LIMIT_EXCEEDED => SsrQueryOutcome::Error {
            code: "budget".to_owned(),
            message: format!("cap_start exceeded capability input limit (rc={ERR_LIMIT_EXCEEDED})"),
        },
        other => SsrQueryOutcome::Error {
            code: "protocol".to_owned(),
            message: format!("cap_start unexpected rc={other}"),
        },
    };
    WorkerQueryOutcome::Outcome(outcome)
}

#[allow(clippy::too_many_arguments)]
fn execute_query_work<T: SsrTransport + ?Sized>(
    dispatch_id: u64,
    effect_id: u32,
    work: QueryWork,
    transport: &T,
    tx: &mpsc::Sender<WorkerMsg>,
    deadline: Instant,
    deadline_dur: Duration,
    deadline_ms: u64,
) -> WorkerQueryOutcome {
    match work {
        QueryWork::DirectLegacy {
            mut query_req,
            operation,
            binding,
            credential_mode,
            resource_admission,
        } => {
            query_req.deadline_ms = deadline_ms;
            let route = query_req.route.clone();
            if let Err((code, message)) = inject_sync_credentials(
                &operation,
                &binding,
                &route,
                &mut query_req,
                &credential_mode,
                deadline_dur,
                false,
            ) {
                if code == "cancelled" {
                    return WorkerQueryOutcome::Cancelled;
                }
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: code.to_owned(),
                    message,
                });
            }
            let Some(post_cred_rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return WorkerQueryOutcome::TimedOut;
            };
            let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, route.deadline_ms);
            query_req.deadline_ms = post_cred_ms;
            if transport.defers_all_queries() {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            let outcome = transport.execute_query(&query_req);
            match &outcome {
                SsrQueryOutcome::Error { code, .. } if code == "cancelled" => {
                    WorkerQueryOutcome::Cancelled
                }
                SsrQueryOutcome::OkJson(s)
                    if resource_admission.response_exceeds_ssr_limit(s.len()) =>
                {
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer)
                }
                SsrQueryOutcome::Tagged { raw_json, .. }
                    if resource_admission.response_exceeds_ssr_limit(raw_json.len()) =>
                {
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer)
                }
                _ => WorkerQueryOutcome::Outcome(outcome),
            }
        }
        QueryWork::DirectNeutral {
            mut query_req,
            operation,
            binding,
            credential_mode,
            resource_admission,
        } => {
            query_req.deadline_ms = deadline_ms;
            let route = query_req.route.clone();
            if let Err((code, message)) = inject_sync_credentials(
                &operation,
                &binding,
                &route,
                &mut query_req,
                &credential_mode,
                deadline_dur,
                false,
            ) {
                if code == "cancelled" {
                    return WorkerQueryOutcome::Cancelled;
                }
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                    code: code.to_owned(),
                    message,
                });
            }
            let Some(post_cred_rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return WorkerQueryOutcome::TimedOut;
            };
            let (_, post_cred_ms) = clamp_remaining_budget(post_cred_rem, route.deadline_ms);
            query_req.deadline_ms = post_cred_ms;
            if transport.defers_all_queries() {
                return WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer);
            }
            execute_direct_neutral_http(transport, &query_req, &resource_admission)
        }
        QueryWork::TrustedHost {
            capability,
            operation,
            binding,
            export_id,
            source_digest,
            binding_digest,
            plan_digest,
            actor_name,
            arg_json,
            route,
            origins,
            host,
            credential_mode,
            resource_admission,
            cancel_flag,
        } => execute_trusted_host_worker(
            dispatch_id,
            effect_id,
            capability.as_ref(),
            &operation,
            &binding,
            export_id.as_deref(),
            source_digest.as_deref(),
            binding_digest.as_deref(),
            plan_digest.as_deref(),
            &actor_name,
            &arg_json,
            &route,
            &origins,
            host.as_ref(),
            &credential_mode,
            &resource_admission,
            cancel_flag,
            transport,
            tx,
            deadline,
            deadline_dur,
            deadline_ms,
        ),
        QueryWork::ConfinedWasm {
            factory,
            operation,
            binding,
            arg_json,
            route,
            origins,
            host,
            credential_mode,
            resource_admission,
        } => execute_confined_wasm_worker(
            dispatch_id,
            effect_id,
            factory.as_ref(),
            &operation,
            &binding,
            &arg_json,
            &route,
            &origins,
            host.as_ref(),
            &credential_mode,
            &resource_admission,
            transport,
            tx,
            deadline,
        ),
    }
}

pub(crate) type EffectDisposition = VerifiedEffectDisposition;

pub(crate) fn transition_effect_disposition_for<K: Ord>(
    dispositions: &mut BTreeMap<K, EffectDisposition>,
    key: K,
    next: EffectDisposition,
) -> bool {
    let allowed = match dispositions.get(&key).copied() {
        None => !matches!(
            next,
            EffectDisposition::InFlight | EffectDisposition::Completed
        ),
        Some(prev) => {
            !verified_is_terminal_disposition(prev)
                && verified_can_transition_disposition(prev, next)
        }
    };
    if !allowed {
        return false;
    }
    dispositions.insert(key, next);
    true
}

/// Fail-closed monotonic effect disposition transition helper backed by the
/// verified `actor_broker_checked::ssr_mediation::{is_terminal_disposition, can_transition_disposition}`
/// kernel (`FM-08`).
///
/// Rejects any transition out of a terminal disposition, any non-monotonic
/// rank regression, and invalid initial transitions (`InFlight` / `Completed`
/// without first passing through `Queued`).
pub(crate) fn transition_effect_disposition(
    dispositions: &mut BTreeMap<u32, EffectDisposition>,
    effect_id: u32,
    next: EffectDisposition,
) -> bool {
    transition_effect_disposition_for(dispositions, effect_id, next)
}

/// Classifies a wire `EffectIntent::Fetch` `op_kind` via the verified
/// `actor_broker_checked::ssr_mediation::classify_ssr_effect` kernel (`FM-08`).
pub(crate) fn classify_wire_op_kind(op_kind: u8) -> Option<(SsrOpKind, SsrEffectDecision)> {
    let kind = match op_kind {
        OP_QUERY => SsrOpKind::Query,
        OP_MUTATION => SsrOpKind::Mutation,
        OP_STREAM => SsrOpKind::Stream,
        _ => return None,
    };
    Some((kind, verified_classify_ssr_effect(kind)))
}

struct InFlightQuery {
    actor_idx: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    raw_response_budget_enforced: bool,
    deadline: Instant,
    opened: OpenedBrokerCall,
}

struct QueuedQuery {
    effect_id: u32,
    actor_idx: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    opened: OpenedBrokerCall,
    work: QueryWork,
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
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    }

    fn next_wait_duration(&self, now: Instant) -> Option<Duration> {
        let req_rem = self
            .deadline
            .checked_duration_since(now)
            .filter(|d| !d.is_zero())?;
        let mut min_rem = req_rem;
        for entry in self.in_flight.values() {
            let entry_rem = entry
                .deadline
                .checked_duration_since(now)
                .unwrap_or(Duration::ZERO);
            if entry_rem < min_rem {
                min_rem = entry_rem;
            }
        }
        Some(min_rem)
    }

    fn expire_overdue_in_flight(&mut self, now: Instant) -> usize {
        let overdue_ids: Vec<u32> = self
            .in_flight
            .iter()
            .filter_map(|(&eid, entry)| (now >= entry.deadline).then_some(eid))
            .collect();
        let mut expired = 0;
        for eid in overdue_ids {
            if let Some(entry) = self.in_flight.remove(&eid) {
                let _ = self.broker_sess.cancel(&entry.opened);
                let _ = self.transition(eid, EffectDisposition::TimedOut);
                expired += 1;
            }
        }
        expired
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
    /// `effect_id` via [`transition_effect_disposition`]. Returns `false` if the
    /// transition is illegal (e.g., trying to transition out of an already terminal state).
    fn transition(&mut self, effect_id: u32, next: EffectDisposition) -> bool {
        transition_effect_disposition(&mut self.dispositions, effect_id, next)
    }

    fn queue_query(&mut self, q: QueuedQuery) -> bool {
        if !self.transition(q.effect_id, EffectDisposition::Queued) {
            let _ = self.broker_sess.cancel(&q.opened);
            return false;
        }
        self.queued_queries.push_back(q);
        true
    }

    fn cancel_effect(&mut self, effect_id: u32) -> usize {
        let mut cancelled = 0;
        if let Some(removed) = self.in_flight.remove(&effect_id) {
            let _ = self.broker_sess.cancel(&removed.opened);
            let _ = self.transition(effect_id, EffectDisposition::Cancelled);
            cancelled += 1;
        }
        if let Some(pos) = self
            .queued_queries
            .iter()
            .position(|q| q.effect_id == effect_id)
            && let Some(removed) = self.queued_queries.remove(pos)
        {
            let _ = self.broker_sess.cancel(&removed.opened);
            let _ = self.transition(effect_id, EffectDisposition::Cancelled);
            cancelled += 1;
        }
        cancelled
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

pub(crate) fn is_non_deferrable_error_code(code: &str) -> bool {
    let class = match code {
        "denied" | "forbidden" => ReplayErrorClass::Security,
        "auth_required" => ReplayErrorClass::Credential,
        "budget" => ReplayErrorClass::Budget,
        "protocol" => ReplayErrorClass::Protocol,
        "trust" | "untrusted" => ReplayErrorClass::Trust,
        "timeout" | "timed_out" | "unavailable" | "cancelled" => ReplayErrorClass::TransientTimeout,
        _ => ReplayErrorClass::TransportDeferred,
    };
    verified_classify_replay_error(class) == ReplayErrorAction::DenyFailClosed
}

/// Prepares an error [`ReplayEntry`] under `resource_admission.max_ssr_replay_bytes`.
///
/// Non-deferrable security/protocol/budget errors (`denied`, `auth_required`,
/// `forbidden`, `budget`, `protocol`) MUST NEVER defer to browser hydration:
/// when the full message would exceed `max_ssr_replay_bytes`, its message is
/// replaced with the short static string `"SSR error"` and returned as `Some`
/// for unconditional delivery. Deferrable transient error codes return `None`
/// when the serialized replay entry would exceed `max_ssr_replay_bytes`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_error_replay(
    resource_admission: &SsrResourceAdmission,
    dom_prefix: &str,
    emitted_replay_bytes: usize,
    effect_id: u32,
    actor: u32,
    op: String,
    body: String,
    code: String,
    message: String,
) -> io::Result<Option<(ReplayEntry, String)>> {
    let mut replay = ReplayEntry {
        effect_id,
        actor,
        op,
        body,
        kind: "error",
        variant: None,
        payload: None,
        code: Some(code.clone()),
        message: Some(message.clone()),
    };
    let exact_replay_bytes =
        serialized_option_a_replay_script_bytes(dom_prefix, std::slice::from_ref(&replay))?;
    if resource_admission.replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes) {
        if is_non_deferrable_error_code(&code) {
            const BOUNDED_ERR_MSG: &str = "SSR error";
            if message.len() > BOUNDED_ERR_MSG.len() {
                replay.message = Some(BOUNDED_ERR_MSG.to_owned());
                return Ok(Some((replay, BOUNDED_ERR_MSG.to_owned())));
            }
            return Ok(Some((replay, message)));
        }
        return Ok(None);
    }
    Ok(Some((replay, message)))
}

/// Option B per-actor counterpart to [`admit_error_replay`] using the exact
/// incremental byte delta inside `per_actor_replay[actor].entries`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_per_actor_error_replay(
    resource_admission: &SsrResourceAdmission,
    has_existing_entries: bool,
    emitted_replay_bytes: usize,
    effect_id: u32,
    actor: u32,
    op: String,
    body: String,
    code: String,
    message: String,
) -> io::Result<Option<(ReplayEntry, String)>> {
    let mut replay = ReplayEntry {
        effect_id,
        actor,
        op,
        body,
        kind: "error",
        variant: None,
        payload: None,
        code: Some(code.clone()),
        message: Some(message.clone()),
    };
    let entry_bytes = counted_escaped_json_bytes(&replay)?;
    let exact_delta = entry_bytes
        .checked_add(usize::from(has_existing_entries))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "replay entry byte count overflow",
            )
        })?;
    if resource_admission.replay_would_exceed_limit(emitted_replay_bytes, exact_delta) {
        if is_non_deferrable_error_code(&code) {
            const BOUNDED_ERR_MSG: &str = "SSR error";
            if message.len() > BOUNDED_ERR_MSG.len() {
                replay.message = Some(BOUNDED_ERR_MSG.to_owned());
                let short_bytes = counted_escaped_json_bytes(&replay)?;
                let short_delta = short_bytes
                    .checked_add(usize::from(has_existing_entries))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "replay entry byte count overflow",
                        )
                    })?;
                if !resource_admission.replay_would_exceed_limit(emitted_replay_bytes, short_delta)
                {
                    return Ok(Some((replay, BOUNDED_ERR_MSG.to_owned())));
                }
            }
        }
        return Ok(None);
    }
    Ok(Some((replay, message)))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn deliver_error_effect<A: ActorEngine>(
    actor: &mut A,
    runtime_profile: RuntimeValueProfile,
    effect_id: u32,
    actor_idx: u32,
    operation: String,
    body_json: String,
    code: &str,
    reason: &str,
    replay_steps: &mut usize,
    sync_chunks: &mut Vec<SsrChunk>,
    sync_replays: &mut Vec<ReplayEntry>,
    pending_effects: &mut VecDeque<EffectIntent>,
) -> io::Result<()> {
    let err_bytes = encode_deliver_error(effect_id, code, reason);
    let (rc, out) = actor.deliver_error(&err_bytes);
    if rc == 0 {
        let frame = decode_ssr_frame_with_profile(&out, runtime_profile).map_err(|decode_rc| {
            io::Error::other(format!(
                "decode {code}-error WSRM frame failed with rc={decode_rc}"
            ))
        })?;
        *replay_steps += 1;
        sync_chunks.extend(frame.chunks);
        sync_replays.push(ReplayEntry {
            effect_id,
            actor: actor_idx,
            op: operation,
            body: body_json,
            kind: "error",
            variant: None,
            payload: None,
            code: Some(code.to_owned()),
            message: Some(reason.to_owned()),
        });
        pending_effects.extend(frame.effects);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn deliver_denied_effect<A: ActorEngine>(
    actor: &mut A,
    runtime_profile: RuntimeValueProfile,
    effect_id: u32,
    actor_idx: u32,
    operation: String,
    body_json: String,
    reason: &str,
    replay_steps: &mut usize,
    sync_chunks: &mut Vec<SsrChunk>,
    sync_replays: &mut Vec<ReplayEntry>,
    pending_effects: &mut VecDeque<EffectIntent>,
) -> io::Result<()> {
    deliver_error_effect(
        actor,
        runtime_profile,
        effect_id,
        actor_idx,
        operation,
        body_json,
        "denied",
        reason,
        replay_steps,
        sync_chunks,
        sync_replays,
        pending_effects,
    )
}

/// Streams a complete progressive HTML5 document using a pre-validated
/// [`PreparedBundle`] (Sec. 12) while creating fresh per-request isolated
/// actor, broker, invocation, credential, replay, and cancellation state.
pub fn stream_page_prepared<W, A, B, T>(
    prepared: &PreparedBundle,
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
    stream_page_inner(
        prepared.bundle(),
        Some(prepared),
        req,
        actor,
        broker,
        transport,
        writer,
    )
}

/// Streams a complete progressive HTML5 document for `req` into `writer`.
///
/// Flushes:
/// 1. Chunk 1 immediately after `actor.mount_ssr()` (shell + initial actor roots).
/// 2. Chunk N as each broker-mediated `OP_QUERY` (or immediate read-only host op)
///    settles before `req.ssr_deadline_ms` (`<template data-wodget-swap>` +
///    `<meta data-wodget-swap-end>` + `<script type="application/json" data-wodget-replay>`).
/// 3. Final closing chunk (`<meta name="wodget-stream-complete" content="true">`,
///    bootstrap / `dom-shell.mjs` module script, `</body></html>`),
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
    stream_page_inner(bundle, None, req, actor, broker, transport, writer)
}

fn stream_page_inner<W, A, B, T>(
    bundle: &SsrBundle,
    prepared: Option<&PreparedBundle>,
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
    let render_start = Instant::now();
    if prepared.is_none() {
        bundle.validate_ssr_compatible()?;
        validate_manifest_portable_paths(&bundle.manifest)?;
        validate_manifest_layout_and_surfaces(&bundle.manifest)?;
        validate_manifest_actor_modules(&bundle.manifest)?;
        validate_bundle_actor_module_binaries(bundle)?;
    }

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

    let resolved_page = req
        .page_options
        .resolve(&bundle.manifest.base_path, &bundle.manifest.origins)?;
    let resolved_csp = resolve_page_csp(bundle, &resolved_page)?;

    if let Some(validator) = &req.context_validator
        && !validator()
    {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "SSR host context invalidated before render start",
        ));
    }

    if is_option_b_per_actor(bundle) {
        let res = stream_page_option_b(
            bundle,
            prepared,
            req,
            broker,
            transport,
            writer,
            render_start,
            resolved_page,
            resolved_csp,
        );
        let _ = actor.dispose();
        return res;
    }

    // 1. Initialize BrokerEngine (`broker_init` + `broker_check_plan` + `Enter` per actor).
    let broker_sess = match prepared {
        Some(prep) => BrokerSession::initialize_from_encoded(
            broker,
            prep.broker_init_bytes(),
            prep.broker_check_plan_bytes(),
            bundle.manifest.actor_count,
        ),
        None => BrokerSession::initialize(broker, bundle),
    };
    let broker_sess = match broker_sess {
        Ok(sess) => sess,
        Err(err) => {
            let _ = actor.dispose();
            return Err(err);
        }
    };

    // Guard guarantees unconditional cancel + broker.dispose() + actor.dispose() on ALL exit paths.
    let clamped_deadline_ms = req.ssr_deadline_ms.min(MAX_SSR_DEADLINE_MS);
    let cancel_flag = Arc::new(AtomicBool::new(false));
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
        if prepared.is_none() {
            validate_wir_header(wir, bundle.manifest.value_profile)?;
        }
        let rc = guard.actor.load_program(wir);
        if rc < 0 {
            return Err(io::Error::other(format!(
                "actor_load_program failed with rc={rc}"
            )));
        }
    }

    // 3. Configure per-request DOM prefix and SSR context (with runtime base overrides).
    let prefix_rc = guard.actor.set_dom_prefix(&req.dom_prefix);
    if prefix_rc < 0 {
        return Err(io::Error::other(format!(
            "actor_set_dom_prefix failed with rc={prefix_rc}"
        )));
    }
    let ssr_ctx = build_ssr_context_for_bases(
        &bundle.manifest,
        &resolved_page.application_base,
        &resolved_page.asset_base,
        bundle.has_explicit_grants,
    );
    let ctx_bytes = encode_ssr_context(&ssr_ctx);
    let ctx_rc = guard.actor.set_ssr_context(&ctx_bytes);
    if ctx_rc < 0 {
        return Err(io::Error::other(format!(
            "actor_set_ssr_context failed with rc={ctx_rc}"
        )));
    }

    // 4. Mount in SSR mode and decode WSRM frame using the bundle's ValueProfile.
    let runtime_profile = match prepared {
        Some(prep) => prep.runtime_profile(),
        None => match bundle.manifest.value_profile {
            ValueProfile::Complete => RuntimeValueProfile::Complete,
            ValueProfile::Bounded => RuntimeValueProfile::Bounded,
        },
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
    let shell_html = format_shell_chunk(
        bundle,
        req,
        &resolved_page,
        &resolved_csp,
        &mount_frame.chunks,
    )?;
    report.shell_prep_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    writer.write_all(shell_html.as_bytes())?;
    writer.flush()?;
    report.time_to_first_flush_us =
        render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(shell_html.len());

    // 6. Process emitted effects under strict read-only SSR classification & wall-clock deadline.
    guard.deadline = Instant::now()
        .checked_add(Duration::from_millis(clamped_deadline_ms))
        .unwrap_or_else(Instant::now);
    let (tx, rx) = mpsc::channel::<WorkerMsg>();
    let mut pending_effects: VecDeque<EffectIntent> = mount_frame.effects.into();
    let request_active_workers = Arc::new(AtomicUsize::new(0));
    let mut replay_steps: usize = 0;
    let mut emitted_replay_bytes: usize = 0;

    let context_valid = || {
        req.context_validator
            .as_ref()
            .is_none_or(|validator| validator())
    };

    loop {
        if !context_valid() {
            cancel_flag.store(true, Ordering::Release);
            report.queries_cancelled += guard.cancel_all_pending(EffectDisposition::Cancelled);
            break;
        }

        // Drain newly emitted effects first (immediate host ops + queueing broker-approved queries).
        let mut sync_chunks: Vec<SsrChunk> = Vec::new();
        let mut sync_replays: Vec<ReplayEntry> = Vec::new();

        while let Some(effect) = pending_effects.pop_front() {
            match effect {
                EffectIntent::Cancel { effect_id } => {
                    report.queries_cancelled += guard.cancel_effect(effect_id);
                }
                EffectIntent::Timer { .. } => {
                    if verified_classify_ssr_effect(SsrOpKind::Timer) == SsrEffectDecision::Defer {
                        report.timers_deferred += 1;
                    }
                }
                EffectIntent::RelayStoreWrite { .. } | EffectIntent::RelayInvalidate { .. } => {
                    // Single-VM legacy mode never runs in isolated-actor mode; ignore safely.
                }
                EffectIntent::Fetch {
                    effect_id,
                    actor_idx,
                    op_kind,
                    operation,
                    body_json,
                } => {
                    if replay_steps >= MAX_ACTOR_REPLAY_STEPS {
                        break;
                    }
                    // Host operations
                    if let Some(host_op) = bundle.manifest.host_ops.get(&operation) {
                        if host_op.adapter == "history_watch" {
                            if !matches!(op_kind, OP_STREAM | OP_QUERY)
                                || !is_actor_host_op_authorized(bundle, actor_idx, &operation)
                            {
                                let _ = guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "unauthorized or invalid history_watch host operation",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            }
                            let cfg = host_op
                                .configuration
                                .clone()
                                .unwrap_or_else(|| serde_json::json!({}));
                            let route_val = parse_route_url(
                                &resolved_page.application_base,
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
                            if classify_wire_op_kind(op_kind)
                                != Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                                || !is_actor_host_op_authorized(bundle, actor_idx, &operation)
                            {
                                let _ = guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "unauthorized or invalid session_info host operation",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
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
                        if is_ssr_deferred_host_adapter(&host_op.adapter)
                            && verified_classify_ssr_effect(SsrOpKind::BrowserHostOp)
                                == SsrEffectDecision::Defer
                        {
                            report.host_ops_deferred += 1;
                            continue;
                        }
                    }

                    // Host-configured read-only viewer operations (strictly gated by OP_QUERY + approved read-only grant)
                    let is_host_viewer_op = req
                        .host
                        .as_ref()
                        .is_some_and(|h| h.viewer_operations.contains(&operation));
                    if is_host_viewer_op
                        && classify_wire_op_kind(op_kind)
                            == Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                    {
                        let actor_id = (actor_idx as usize).saturating_add(1);
                        let authorized_query_route = find_actor_grant(bundle, actor_id, &operation)
                            .and_then(|(grant, _declared_slot, _approved_slot, route_slot)| {
                                let route = bundle.manifest.routes.get(route_slot)?;
                                let valid_grant = route_slot == grant.plan
                                    && route.slot == route_slot
                                    && grant.kind == 0
                                    && grant.actor == actor_id
                                    && route.kind == "query";
                                if !valid_grant {
                                    return None;
                                }
                                let trust =
                                    find_approved_trust(&bundle.manifest, route, &operation);
                                if !matches!(
                                    trust,
                                    None | Some("direct_broker" | "trusted_host" | "confined_wasm")
                                ) {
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

                    // Strict SSR effect classification via verified actor_broker_checked::ssr_mediation:
                    // NEVER execute mutations, streams, or unknown op kinds during SSR!
                    match classify_wire_op_kind(op_kind) {
                        Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery)) => {}
                        Some((SsrOpKind::Mutation, SsrEffectDecision::Defer)) => {
                            report.mutations_deferred += 1;
                            continue;
                        }
                        Some((SsrOpKind::Stream, SsrEffectDecision::Defer)) => {
                            report.streams_deferred += 1;
                            continue;
                        }
                        _ => {
                            let _ = guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            deliver_denied_effect(
                                guard.actor,
                                runtime_profile,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "unsupported effect op_kind denied during SSR",
                                &mut replay_steps,
                                &mut sync_chunks,
                                &mut sync_replays,
                                &mut pending_effects,
                            )?;
                            continue;
                        }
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
                        let _ = guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        deliver_denied_effect(
                            guard.actor,
                            runtime_profile,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            "missing actor grant for SSR query",
                            &mut replay_steps,
                            &mut sync_chunks,
                            &mut sync_replays,
                            &mut pending_effects,
                        )?;
                        continue;
                    };
                    let Some(route) = bundle.manifest.routes.get(route_slot) else {
                        let _ = guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        deliver_denied_effect(
                            guard.actor,
                            runtime_profile,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            "missing manifest route for SSR query",
                            &mut replay_steps,
                            &mut sync_chunks,
                            &mut sync_replays,
                            &mut pending_effects,
                        )?;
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
                    if route.kind != "query"
                        || route_slot != grant.plan
                        || route.slot != route_slot
                        || grant.kind != 0
                    {
                        let _ = guard.transition(effect_id, EffectDisposition::Denied);
                        report.queries_denied += 1;
                        deliver_denied_effect(
                            guard.actor,
                            runtime_profile,
                            effect_id,
                            actor_idx,
                            operation,
                            body_json,
                            "invalid query route or grant metadata",
                            &mut replay_steps,
                            &mut sync_chunks,
                            &mut sync_replays,
                            &mut pending_effects,
                        )?;
                        continue;
                    }

                    // Classify provider-neutral trust, streaming, and capability execution modes.
                    let approved_cap = find_approved_cap(&bundle.manifest, route, &operation);
                    let approved_trust = approved_cap.map(|c| c.trust.as_str());
                    match approved_trust {
                        Some("confined_adapter") => {
                            let _ = guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            deliver_denied_effect(
                                guard.actor,
                                runtime_profile,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "confined_adapter trust is not supported on WASM/SSR",
                                &mut replay_steps,
                                &mut sync_chunks,
                                &mut sync_replays,
                                &mut pending_effects,
                            )?;
                            continue;
                        }
                        Some("direct_broker" | "trusted_host" | "confined_wasm") | None => {}
                        Some(_) => {
                            let _ = guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            deliver_denied_effect(
                                guard.actor,
                                runtime_profile,
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                "unsupported capability trust mode denied",
                                &mut replay_steps,
                                &mut sync_chunks,
                                &mut sync_replays,
                                &mut pending_effects,
                            )?;
                            continue;
                        }
                    }

                    // Keep NDJSON and bounded streaming transports deferred to browser hydration.
                    if route.ndjson || route.stream_limits.is_some() {
                        let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_deferred += 1;
                        continue;
                    }

                    let binding_opt =
                        resolve_binding_name(&bundle.manifest, route, approved_cap, &operation);
                    let binding_name = binding_opt.unwrap_or(operation.as_str()).to_owned();

                    // Host resource admission hook (Sec. 10): allow host to cleanly defer.
                    let admission_req = SsrResourceAdmissionRequest {
                        operation: operation.clone(),
                        binding: binding_name.clone(),
                        route_response_bytes: route_response_limit(route),
                        current_replay_bytes: emitted_replay_bytes,
                        active_queries: guard.pending_count(),
                    };
                    if !req.resource_admission.admits_operation(&admission_req) {
                        let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_deferred += 1;
                        continue;
                    }

                    match approved_trust {
                        Some("trusted_host") => {
                            let Some(capability) = req.capabilities.as_ref().and_then(|reg| {
                                reg.lookup_trusted_for_contract(approved_cap, route, &operation)
                            }) else {
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            };

                            if guard.remaining_budget().is_none() {
                                let _ = guard.transition(effect_id, EffectDisposition::TimedOut);
                                report.queries_timed_out += 1;
                                continue;
                            }
                            if guard.pending_count() >= MAX_ACTOR_REPLAY_STEPS {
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
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied trusted_host capability call",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };

                            let actor_name =
                                resolve_actor_name(bundle, actor_idx, &operation, approved_cap);
                            let work = QueryWork::TrustedHost {
                                capability,
                                operation: operation.clone(),
                                binding: binding_name,
                                export_id: route.export.clone(),
                                source_digest: approved_cap.and_then(|c| c.source_digest.clone()),
                                binding_digest: approved_cap.and_then(|c| c.binding_digest.clone()),
                                plan_digest: route.plan_digest.clone(),
                                actor_name,
                                arg_json: body_json.clone(),
                                route: route.clone(),
                                origins: bundle.manifest.origins.clone(),
                                host: req.host.clone(),
                                credential_mode: req.credential_mode.clone(),
                                resource_admission: req.resource_admission.clone(),
                                cancel_flag: Arc::clone(&cancel_flag),
                            };
                            if !guard.queue_query(QueuedQuery {
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                max_response_bytes: route_response_limit(route),
                                opened,
                                work,
                            }) {
                                report.queries_denied += 1;
                                continue;
                            }
                        }
                        Some("confined_wasm") => {
                            let Some(factory) = req
                                .capabilities
                                .as_ref()
                                .and_then(|reg| reg.lookup_wasm(binding_opt, &operation))
                            else {
                                // Unregistered third-party `.wasm` capability: defer cleanly to hydration.
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            };

                            // Validate authoritative manifest digest & import pins fail-closed BEFORE instantiation.
                            let Some(cap_entry) = approved_cap else {
                                let _ = guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "missing approved manifest capability entry for confined_wasm",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };
                            if let Err(pin_err) =
                                validate_wasm_cap_pins(cap_entry, factory.as_ref())
                            {
                                let _ = guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    &pin_err,
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            }

                            if guard.remaining_budget().is_none() {
                                let _ = guard.transition(effect_id, EffectDisposition::TimedOut);
                                report.queries_timed_out += 1;
                                continue;
                            }
                            if guard.pending_count() >= MAX_ACTOR_REPLAY_STEPS {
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
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied confined_wasm capability call",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };

                            let work = QueryWork::ConfinedWasm {
                                factory,
                                operation: operation.clone(),
                                binding: binding_name,
                                arg_json: body_json.clone(),
                                route: route.clone(),
                                origins: bundle.manifest.origins.clone(),
                                host: req.host.clone(),
                                credential_mode: req.credential_mode.clone(),
                                resource_admission: req.resource_admission.clone(),
                            };
                            if !guard.queue_query(QueuedQuery {
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                max_response_bytes: route_response_limit(route),
                                opened,
                                work,
                            }) {
                                report.queries_denied += 1;
                                continue;
                            }
                        }
                        Some("direct_broker") | None => {
                            if route.local_only {
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            // If no credentials are required and transport explicitly defers all
                            // queries (default static-only mode), defer cleanly to hydration.
                            if route.credential_headers.is_empty() && transport.defers_all_queries()
                            {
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
                            if guard.pending_count() >= MAX_ACTOR_REPLAY_STEPS {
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
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied query open_call",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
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
                                Err((err_code, err_msg)) => {
                                    let _ = guard.broker_sess.cancel(&opened);
                                    if err_code == "denied" {
                                        let _ =
                                            guard.transition(effect_id, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                    } else {
                                        let _ =
                                            guard.transition(effect_id, EffectDisposition::Failed);
                                        report.queries_failed += 1;
                                    }
                                    deliver_error_effect(
                                        guard.actor,
                                        runtime_profile,
                                        effect_id,
                                        actor_idx,
                                        operation,
                                        body_json,
                                        err_code,
                                        &err_msg,
                                        &mut replay_steps,
                                        &mut sync_chunks,
                                        &mut sync_replays,
                                        &mut pending_effects,
                                    )?;
                                    continue;
                                }
                            };

                            if !guard.broker_sess.issue(&opened, built.wire_req)? {
                                let _ = guard.broker_sess.cancel(&opened);
                                let _ = guard.transition(effect_id, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                deliver_denied_effect(
                                    guard.actor,
                                    runtime_profile,
                                    effect_id,
                                    actor_idx,
                                    operation,
                                    body_json,
                                    "broker denied query issue",
                                    &mut replay_steps,
                                    &mut sync_chunks,
                                    &mut sync_replays,
                                    &mut pending_effects,
                                )?;
                                continue;
                            }

                            let is_neutral = route.transport.as_deref() == Some("neutral");
                            let work = if is_neutral {
                                QueryWork::DirectNeutral {
                                    query_req: built.query_req,
                                    operation: operation.clone(),
                                    binding: binding_name,
                                    credential_mode: req.credential_mode.clone(),
                                    resource_admission: req.resource_admission.clone(),
                                }
                            } else {
                                QueryWork::DirectLegacy {
                                    query_req: built.query_req,
                                    operation: operation.clone(),
                                    binding: binding_name,
                                    credential_mode: req.credential_mode.clone(),
                                    resource_admission: req.resource_admission.clone(),
                                }
                            };

                            if !guard.queue_query(QueuedQuery {
                                effect_id,
                                actor_idx,
                                operation,
                                body_json,
                                max_response_bytes: route_response_limit(route),
                                opened,
                                work,
                            }) {
                                report.queries_denied += 1;
                                continue;
                            }
                        }
                        Some(_) => unreachable!(),
                    }
                }
            }
        }

        // Flush any synchronous host-op updates immediately before awaiting network/transport I/O.
        if !sync_chunks.is_empty() || !sync_replays.is_empty() {
            emitted_replay_bytes = emitted_replay_bytes.saturating_add(flush_update_chunk(
                writer,
                &bundle.manifest,
                &req.dom_prefix,
                &sync_chunks,
                &sync_replays,
                &mut report,
            )?);
        }

        if replay_steps >= MAX_ACTOR_REPLAY_STEPS {
            cancel_flag.store(true, Ordering::Release);
            report.queries_cancelled += guard.cancel_all_pending(EffectDisposition::Cancelled);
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
            let (worker_dur, dispatch_deadline_ms) =
                clamp_remaining_budget(rem, q.work.route_deadline_ms());
            let worker_deadline = Instant::now()
                .checked_add(worker_dur)
                .map_or(guard.deadline, |d| d.min(guard.deadline));
            let raw_response_budget_enforced = q.work.enforces_raw_response_budget();
            let work = q.work;
            let tx_worker = tx.clone();
            let transport_worker = Arc::clone(&transport);
            match thread::Builder::new()
                .name("wodget-ssr-query".to_owned())
                .spawn(move || {
                    let outcome = {
                        let _permit = permit;
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            execute_query_work(
                                u64::from(effect_id),
                                effect_id,
                                work,
                                transport_worker.as_ref(),
                                &tx_worker,
                                worker_deadline,
                                worker_dur,
                                dispatch_deadline_ms,
                            )
                        })) {
                            Ok(outcome) => outcome,
                            Err(_) => WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: "unavailable".to_owned(),
                                message: "SSR capability worker panicked".to_owned(),
                            }),
                        }
                    };
                    let _ = tx_worker.send(WorkerMsg::Completed {
                        dispatch_id: u64::from(effect_id),
                        outcome,
                    });
                }) {
                Ok(_) => {
                    guard.in_flight.insert(
                        effect_id,
                        InFlightQuery {
                            actor_idx: q.actor_idx,
                            operation: q.operation,
                            body_json: q.body_json,
                            max_response_bytes: q.max_response_bytes,
                            raw_response_budget_enforced,
                            deadline: worker_deadline,
                            opened: q.opened,
                        },
                    );
                    report.queries_dispatched += 1;
                    report.max_observed_concurrency =
                        report.max_observed_concurrency.max(guard.in_flight.len());
                }
                Err(_) => {
                    let _ = guard.broker_sess.cancel(&q.opened);
                    let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                    report.queries_deferred += 1;
                }
            }
        }

        report.queries_timed_out += guard.expire_overdue_in_flight(Instant::now());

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

        let Some(wait_dur) = guard.next_wait_duration(Instant::now()) else {
            cancel_flag.store(true, Ordering::Release);
            report.queries_timed_out += guard.cancel_all_pending(EffectDisposition::TimedOut);
            break;
        };

        match rx.recv_timeout(wait_dur) {
            Ok(WorkerMsg::BrokerIssue {
                dispatch_id,
                wire_req,
                reply,
            }) => {
                let effect_id = dispatch_id as u32;
                let now = Instant::now();
                if !context_valid() {
                    let _ = reply.send(Err("EFFECT_CANCELLED".to_owned()));
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                if guard.remaining_budget().is_none() {
                    let _ = reply.send(Err("EFFECT_CANCELLED".to_owned()));
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_timed_out +=
                        guard.cancel_all_pending(EffectDisposition::TimedOut);
                    break;
                }
                report.queries_timed_out += guard.expire_overdue_in_flight(now);
                let resp = match guard.in_flight.get(&effect_id) {
                    Some(entry) => guard
                        .broker_sess
                        .issue(&entry.opened, wire_req)
                        .map_err(|e| e.to_string()),
                    None => Err("EFFECT_CANCELLED".to_owned()),
                };
                let _ = reply.send(resp);
                continue;
            }
            Ok(WorkerMsg::Completed {
                dispatch_id,
                outcome,
            }) => {
                let effect_id = dispatch_id as u32;
                let now = Instant::now();
                if !context_valid() {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                if guard.remaining_budget().is_none() {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_timed_out +=
                        guard.cancel_all_pending(EffectDisposition::TimedOut);
                    break;
                }
                report.queries_timed_out += guard.expire_overdue_in_flight(now);
                let Some(entry) = guard.in_flight.remove(&effect_id) else {
                    // Already cancelled or expired; ignore stale completion.
                    continue;
                };
                if replay_steps >= MAX_ACTOR_REPLAY_STEPS {
                    let _ = guard.broker_sess.cancel(&entry.opened);
                    let _ = guard.transition(effect_id, EffectDisposition::Cancelled);
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled += 1;
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                match outcome {
                    WorkerQueryOutcome::TimedOut => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(effect_id, EffectDisposition::TimedOut);
                        report.queries_timed_out += 1;
                    }
                    WorkerQueryOutcome::Cancelled => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(effect_id, EffectDisposition::Cancelled);
                        report.queries_cancelled += 1;
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer) => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                        report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                        report.queries_deferred += 1;
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::OkJson(json_payload)) => {
                        if !entry.raw_response_budget_enforced
                            && let Some(limit) = entry.max_response_bytes
                            && json_payload.len() > limit
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                json_payload.len(),
                                limit
                            );
                            let Some((replay, delivered_msg)) = admit_error_replay(
                                &req.resource_admission,
                                &req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                entry.actor_idx,
                                entry.operation,
                                entry.body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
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
                                report.queries_failed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                emitted_replay_bytes =
                                    emitted_replay_bytes.saturating_add(flush_update_chunk(
                                        writer,
                                        &bundle.manifest,
                                        &req.dom_prefix,
                                        &frame.chunks,
                                        &[replay],
                                        &mut report,
                                    )?);
                                pending_effects.extend(frame.effects);
                            } else if guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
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
                        let exact_replay_bytes = serialized_option_a_replay_script_bytes(
                            &req.dom_prefix,
                            std::slice::from_ref(&replay),
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if req
                            .resource_admission
                            .response_exceeds_ssr_limit(raw_payload.len())
                            || req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        if !guard.broker_sess.complete_return(&entry.opened)? {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            let mut denied_replays = Vec::new();
                            deliver_denied_effect(
                                guard.actor,
                                runtime_profile,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "broker denied query return",
                                &mut replay_steps,
                                &mut denied_chunks,
                                &mut denied_replays,
                                &mut pending_effects,
                            )?;
                            emitted_replay_bytes =
                                emitted_replay_bytes.saturating_add(flush_update_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &denied_chunks,
                                    &denied_replays,
                                    &mut report,
                                )?);
                            continue;
                        }
                        let encoded = encode_deliver_response(effect_id, raw_payload);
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
                            emitted_replay_bytes =
                                emitted_replay_bytes.saturating_add(flush_update_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?);
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_response failed (rc={rc})");
                            let Some((err_replay, delivered_msg)) = admit_error_replay(
                                &req.resource_admission,
                                &req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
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
                                report.queries_failed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                emitted_replay_bytes =
                                    emitted_replay_bytes.saturating_add(flush_update_chunk(
                                        writer,
                                        &bundle.manifest,
                                        &req.dom_prefix,
                                        &frame.chunks,
                                        &[err_replay],
                                        &mut report,
                                    )?);
                                pending_effects.extend(frame.effects);
                            } else if guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if guard.transition(effect_id, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Tagged { variant, raw_json }) => {
                        if !entry.raw_response_budget_enforced
                            && let Some(limit) = entry.max_response_bytes
                            && raw_json.len() > limit
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                raw_json.len(),
                                limit
                            );
                            let Some((replay, delivered_msg)) = admit_error_replay(
                                &req.resource_admission,
                                &req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                entry.actor_idx,
                                entry.operation,
                                entry.body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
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
                                report.queries_failed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                emitted_replay_bytes =
                                    emitted_replay_bytes.saturating_add(flush_update_chunk(
                                        writer,
                                        &bundle.manifest,
                                        &req.dom_prefix,
                                        &frame.chunks,
                                        &[replay],
                                        &mut report,
                                    )?);
                                pending_effects.extend(frame.effects);
                            } else if guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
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
                        let exact_replay_bytes = serialized_option_a_replay_script_bytes(
                            &req.dom_prefix,
                            std::slice::from_ref(&replay),
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if req
                            .resource_admission
                            .response_exceeds_ssr_limit(raw_payload.len())
                            || req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        if !guard.broker_sess.complete_return(&entry.opened)? {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(effect_id, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            let mut denied_replays = Vec::new();
                            deliver_denied_effect(
                                guard.actor,
                                runtime_profile,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "broker denied tagged query return",
                                &mut replay_steps,
                                &mut denied_chunks,
                                &mut denied_replays,
                                &mut pending_effects,
                            )?;
                            emitted_replay_bytes =
                                emitted_replay_bytes.saturating_add(flush_update_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &denied_chunks,
                                    &denied_replays,
                                    &mut report,
                                )?);
                            continue;
                        }
                        let encoded = encode_deliver_tagged_response(
                            effect_id,
                            replay.variant.as_deref().unwrap_or(""),
                            raw_payload,
                        );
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
                            emitted_replay_bytes =
                                emitted_replay_bytes.saturating_add(flush_update_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?);
                            pending_effects.extend(frame.effects);
                        } else if rc != ERR_RUNTIME {
                            let err_msg = format!("actor_deliver_tagged_response failed (rc={rc})");
                            let Some((err_replay, delivered_msg)) = admit_error_replay(
                                &req.resource_admission,
                                &req.dom_prefix,
                                emitted_replay_bytes,
                                effect_id,
                                replay.actor,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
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
                                report.queries_failed += 1;
                                let _ = guard.transition(effect_id, EffectDisposition::Completed);
                                emitted_replay_bytes =
                                    emitted_replay_bytes.saturating_add(flush_update_chunk(
                                        writer,
                                        &bundle.manifest,
                                        &req.dom_prefix,
                                        &frame.chunks,
                                        &[err_replay],
                                        &mut report,
                                    )?);
                                pending_effects.extend(frame.effects);
                            } else if guard.transition(effect_id, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if guard.transition(effect_id, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message }) => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let Some((replay, delivered_msg)) = admit_error_replay(
                            &req.resource_admission,
                            &req.dom_prefix,
                            emitted_replay_bytes,
                            effect_id,
                            entry.actor_idx,
                            entry.operation,
                            entry.body_json,
                            code.clone(),
                            message,
                        )?
                        else {
                            let _ = guard.transition(effect_id, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        };
                        let encoded = encode_deliver_error(effect_id, &code, &delivered_msg);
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
                            report.queries_failed += 1;
                            let _ = guard.transition(effect_id, EffectDisposition::Completed);
                            emitted_replay_bytes =
                                emitted_replay_bytes.saturating_add(flush_update_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &[replay],
                                    &mut report,
                                )?);
                            pending_effects.extend(frame.effects);
                        } else if guard.transition(effect_id, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                }
                if replay_steps >= MAX_ACTOR_REPLAY_STEPS {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Expire any overdue per-route deadlines; only break out of the outer SSR
                // loop when the request-level SSR deadline budget itself has expired.
                report.queries_timed_out += guard.expire_overdue_in_flight(Instant::now());
                if guard.remaining_budget().is_none() {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_timed_out +=
                        guard.cancel_all_pending(EffectDisposition::TimedOut);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                cancel_flag.store(true, Ordering::Release);
                report.queries_timed_out += guard.cancel_all_pending(EffectDisposition::TimedOut);
                break;
            }
        }
    }

    // 7. Flush Final Chunk and dispose both engines.
    let final_html = format_final_chunk(bundle, &resolved_page);
    writer.write_all(final_html.as_bytes())?;
    writer.flush()?;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(final_html.len());

    cancel_flag.store(true, Ordering::Release);
    guard.dispose_all();
    report.total_render_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    Ok(report)
}

// ============================================================================
// Option B Per-Actor Isolated SSR Streaming, Unified Broker B06 Relay Pump,
// and Per-Actor Boundary Replay Serialization (`P4`, `AI-05`, `AI-06`, `FM-08`)
// ============================================================================

pub(crate) fn is_option_b_per_actor(bundle: &SsrBundle) -> bool {
    match bundle.manifest.actor_isolation {
        Some(ActorIsolationMode::PerActor) => true,
        Some(ActorIsolationMode::Shared | ActorIsolationMode::NotApplicable) => false,
        None => bundle
            .manifest
            .runtime
            .actor_modules
            .as_deref()
            .is_some_and(|mods| !mods.is_empty()),
    }
}

pub(crate) fn pre_encode_broker_relays(bundle: &SsrBundle) -> io::Result<Option<Vec<u8>>> {
    let Some(relays) = bundle.manifest.relays.as_ref() else {
        return Ok(None);
    };
    let input = InitRelaysInput {
        actor_count: bundle.manifest.actor_count,
        max_relay_passes: relays.max_relay_passes,
        declared_writes: relays
            .declared_writes
            .iter()
            .map(|g| StoreWriteGrant {
                writer_actor: g.writer_actor,
                cap_id: g.cap_id,
                store_id: g.store_id,
                field_id: g.field_id,
            })
            .collect(),
        approved_writes: relays
            .approved_writes
            .iter()
            .map(|g| StoreWriteGrant {
                writer_actor: g.writer_actor,
                cap_id: g.cap_id,
                store_id: g.store_id,
                field_id: g.field_id,
            })
            .collect(),
        approved_reads: relays
            .approved_reads
            .iter()
            .map(|g| StoreReadGrant {
                reader_actor: g.reader_actor,
                store_id: g.store_id,
            })
            .collect(),
        declared_invalidations: relays
            .declared_invalidations
            .iter()
            .map(|e| InvalidationEdge {
                writer_actor: e.writer_actor,
                op_id: e.op_id,
                when_tag: e.when_tag,
                reader_actor: e.reader_actor,
                query_id: e.query_id,
                late_allowed: e.late_allowed,
            })
            .collect(),
        approved_invalidations: relays
            .approved_invalidations
            .iter()
            .map(|e| InvalidationEdge {
                writer_actor: e.writer_actor,
                op_id: e.op_id,
                when_tag: e.when_tag,
                reader_actor: e.reader_actor,
                query_id: e.query_id,
                late_allowed: e.late_allowed,
            })
            .collect(),
        flow_graph_relays: relays
            .flow_graph_relays
            .iter()
            .map(|e| RelayEdge {
                kind: e.kind,
                writer_actor: e.writer_actor,
                reader_actor: e.reader_actor,
                channel_id: e.channel_id,
                sub_id: e.sub_id,
            })
            .collect(),
    };
    let encoded = try_encode_init_relays(&input).map_err(|rc| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("manifest.relays wire encoding failed (rc={rc})"),
        )
    })?;
    Ok(Some(encoded))
}

/// Deterministic work counters for SSR Option B relay queueing and store-write
/// grant lookup (Finding 7 scaling and cleanup verification).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelayWorkCounters {
    /// Total FIFO queue push/pop/peek operations performed.
    pub queue_ops: usize,
    /// Total indexed `(writer_idx, tx_id)` transaction bucket operations.
    pub bucket_lookups: usize,
    /// Total indexed store-write grant lookups (declared + approved).
    pub grant_lookups: usize,
    /// Total Verus-verified binary-search comparisons performed against sorted
    /// `approved_read_pairs` during SSR store-update recipient admission.
    pub read_grant_comparisons: usize,
    /// Peak simultaneously open `(writer_idx, tx_id)` transaction buckets.
    pub max_pending_buckets: usize,
}

type StoreWriteGrantKey = (usize, usize, usize, usize);

#[derive(Debug)]
pub(crate) struct RelayRuntimeMeta {
    pub(crate) max_relay_passes: usize,
    /// Strictly ascending, deduplicated `(reader_actor, store_id)` pairs
    /// validated once via `is_sorted_read_grants_exec` for O(log G) verified
    /// binary search.
    pub(crate) approved_read_pairs: Vec<(usize, usize)>,
    /// Pre-indexed first-matching slot in `relays.declared_writes` keyed by
    /// `(writer_actor, cap_id, store_id, field_id)`.
    pub(crate) declared_write_slots: HashMap<StoreWriteGrantKey, usize>,
    /// Pre-indexed first-matching slot in `relays.approved_writes` keyed by
    /// `(writer_actor, cap_id, store_id, field_id)` — strictly independent from
    /// `declared_write_slots` so independent authorization is preserved.
    pub(crate) approved_write_slots: HashMap<StoreWriteGrantKey, usize>,
}

impl RelayRuntimeMeta {
    pub(crate) fn from_relays(relays: &RelayManifest) -> io::Result<Self> {
        let mut declared_write_slots = HashMap::with_capacity(relays.declared_writes.len());
        for (slot, g) in relays.declared_writes.iter().enumerate() {
            declared_write_slots
                .entry((g.writer_actor, g.cap_id, g.store_id, g.field_id))
                .or_insert(slot);
        }
        let mut approved_write_slots = HashMap::with_capacity(relays.approved_writes.len());
        for (slot, g) in relays.approved_writes.iter().enumerate() {
            approved_write_slots
                .entry((g.writer_actor, g.cap_id, g.store_id, g.field_id))
                .or_insert(slot);
        }
        let mut approved_read_pairs: Vec<(usize, usize)> = relays
            .approved_reads
            .iter()
            .map(|g| (g.reader_actor, g.store_id))
            .collect();
        approved_read_pairs.sort_unstable();
        approved_read_pairs.dedup();
        if !verified_is_sorted_read_grants_exec(&approved_read_pairs) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "approved_read_pairs failed verified strict-order invariant",
            ));
        }
        Ok(Self {
            max_relay_passes: relays.max_relay_passes,
            approved_read_pairs,
            declared_write_slots,
            approved_write_slots,
        })
    }

    /// O(log G) Verus-verified binary-search admission check against sorted
    /// `approved_read_pairs`, accumulating exact comparisons in
    /// `counters.read_grant_comparisons`.
    pub(crate) fn admit_replay_store_read(
        &self,
        broker_admitted: bool,
        reader_actor: usize,
        store_id: usize,
        counters: &mut RelayWorkCounters,
    ) -> bool {
        let (admitted, comparisons) = verified_admit_ssr_replay_store_entry_sorted_counted(
            broker_admitted,
            reader_actor,
            store_id,
            &self.approved_read_pairs,
        );
        counters.read_grant_comparisons =
            counters.read_grant_comparisons.saturating_add(comparisons);
        admitted
    }

    /// O(1) indexed lookup of independent `declared_writes` and `approved_writes`
    /// slots for `(writer_actor, cap_id, store_id, field_id)`, preserving exact
    /// first-matching slot semantics and independent authorization.
    pub(crate) fn find_store_write_route_input(
        &self,
        relays: &RelayManifest,
        writer_actor: usize,
        capability: &str,
        store: &str,
        field: &str,
        counters: &mut RelayWorkCounters,
    ) -> Option<(usize, RouteStoreWriteBatchItem)> {
        counters.grant_lookups = counters.grant_lookups.saturating_add(1);
        let cap_id = relays.cap_ids.get(capability).copied()?;
        let store_id = relays.store_ids.get(store).copied()?;
        let field_id = relays.field_ids.get(store)?.get(field).copied()?;
        let key = (writer_actor, cap_id, store_id, field_id);
        let &declared_slot = self.declared_write_slots.get(&key)?;
        let &approved_slot = self.approved_write_slots.get(&key)?;
        Some((
            store_id,
            RouteStoreWriteBatchItem {
                write: StoreWriteGrant {
                    writer_actor,
                    cap_id,
                    store_id,
                    field_id,
                },
                declared_slot,
                approved_slot,
            },
        ))
    }
}

pub(crate) fn build_relay_runtime_meta(bundle: &SsrBundle) -> io::Result<Option<RelayRuntimeMeta>> {
    match bundle.manifest.relays.as_ref() {
        Some(relays) => Ok(Some(RelayRuntimeMeta::from_relays(relays)?)),
        None => Ok(None),
    }
}

/// Builds an [`SsrContext`] strictly scoped to Actor `actor_idx` so no peer
/// actor's route or external-open host-op configuration enters Actor `actor_idx`'s
/// linear memory.
pub(crate) fn build_ssr_context_for_actor(
    manifest: &WasmManifest,
    application_base: &str,
    asset_base: &str,
    has_explicit_grants: bool,
    actor_idx: usize,
) -> SsrContext {
    let mut full =
        build_ssr_context_for_bases(manifest, application_base, asset_base, has_explicit_grants);
    if !full.actor_route_ops.is_empty() {
        let mut scoped = vec![Vec::new(); actor_idx.saturating_add(1)];
        if let Some(ops) = full.actor_route_ops.get(actor_idx) {
            scoped[actor_idx] = ops.clone();
        }
        full.actor_route_ops = scoped;
    }
    if !full.actor_external_ops.is_empty() {
        let mut scoped = vec![Vec::new(); actor_idx.saturating_add(1)];
        if let Some(ops) = full.actor_external_ops.get(actor_idx) {
            scoped[actor_idx] = ops.clone();
        }
        full.actor_external_ops = scoped;
    }
    full
}

/// Validates physical attribution of every `SsrChunk` emitted by isolated
/// `aInst[expected_actor_idx]`, rejecting any forged peer `actor_idx` fail-closed.
pub(crate) fn validate_actor_chunks_attribution(
    manifest: &WasmManifest,
    expected_actor_idx: usize,
    chunks: &[SsrChunk],
) -> io::Result<()> {
    for chunk in chunks {
        if chunk.actor_idx as usize != expected_actor_idx {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "physical attribution violation: actor instance {expected_actor_idx} emitted chunk claiming actor_idx {}",
                    chunk.actor_idx
                ),
            ));
        }
    }
    validate_ssr_chunks(manifest, chunks)
}

// (Indexed O(1) store-write grant lookup lives on `RelayRuntimeMeta::find_store_write_route_input`.)

/// Serializes one isolated `<script type="application/json" data-wodget-replay="a{r}" data-wodget-prefix="{dom_prefix}">`
/// block per actor `r` in `0..N-1` (`P4` + `FM-08`), strictly partitioned so no
/// peer-actor query data, credentials, or unapproved store updates ever cross
/// actor boundaries.
pub(crate) fn format_swap_only_chunk_string(
    manifest: &WasmManifest,
    dom_prefix: &str,
    chunks: &[SsrChunk],
) -> io::Result<String> {
    validate_ssr_chunks(manifest, chunks)?;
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
    Ok(out)
}

fn flush_swap_only_chunk<W: Write>(
    writer: &mut W,
    manifest: &WasmManifest,
    dom_prefix: &str,
    chunks: &[SsrChunk],
    report: &mut SsrStreamReport,
) -> io::Result<()> {
    if chunks.is_empty() {
        return Ok(());
    }
    let out = format_swap_only_chunk_string(manifest, dom_prefix, chunks)?;
    writer.write_all(out.as_bytes())?;
    writer.flush()?;
    report.update_chunks += 1;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(out.len());
    Ok(())
}

pub(crate) fn format_per_actor_replay_scripts(
    dom_prefix: &str,
    per_actor: &[PerActorReplayState],
) -> io::Result<String> {
    format_per_actor_replay_scripts_with_observer(dom_prefix, per_actor, |_| Ok(()))
}

pub(crate) fn format_per_actor_replay_scripts_with_observer(
    dom_prefix: &str,
    per_actor: &[PerActorReplayState],
    mut observe: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<String> {
    let escaped_prefix = escape_attr(dom_prefix);
    let mut out = String::new();
    for (actor_idx, st) in per_actor.iter().enumerate() {
        let envelope = PerActorReplayEnvelope {
            schema_version: 1,
            actor_idx,
            entries: &st.entries,
            store_updates: &st.store_updates,
            store_revisions: &st.store_revisions,
        };
        out.push_str("<script type=\"application/json\" data-wodget-replay=\"a");
        out.push_str(&actor_idx.to_string());
        out.push_str("\" data-wodget-prefix=\"");
        out.push_str(&escaped_prefix);
        out.push_str("\">");
        let json_start = out.len();
        {
            let mut jw = HtmlScriptJsonStringWriter::new(&mut out);
            serde_json::to_writer(&mut jw, &envelope).map_err(|e| {
                io::Error::other(format!("per-actor replay JSON serialization failed: {e}"))
            })?;
            jw.flush()?;
        }
        let json_end = out.len();
        observe(&out[json_start..json_end])?;
        out.push_str("</script>");
    }
    Ok(out)
}

/// Minimal relay-routing broker interface shared between sync (`BrokerSession`)
/// and async (`OwnedBrokerSession`) Option B relay pumps.
pub(crate) trait BrokerRelayOps {
    fn begin_relay_drain(&mut self) -> i32;
    fn route_store_write_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>);
    fn retire_actor(&mut self, actor_idx: u32) -> i32;
}

impl<B: BrokerEngine> BrokerRelayOps for BrokerSession<'_, B> {
    fn begin_relay_drain(&mut self) -> i32 {
        BrokerSession::begin_relay_drain(self)
    }

    fn route_store_write_batch(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        BrokerSession::route_store_write_batch(self, payload)
    }

    fn retire_actor(&mut self, actor_idx: u32) -> i32 {
        BrokerSession::retire_actor(self, actor_idx)
    }
}

/// One queued B06 shared-store write intent stamped with its physical writer
/// actor index and explicit transaction ID (`tx_id`) for strict `(writer_idx, tx_id)`
/// transactional admission and zero-clone `Arc<str>` fan-out.
pub(crate) struct PendingB06StoreWrite {
    pub(crate) writer_idx: usize,
    pub(crate) tx_id: u32,
    pub(crate) capability: String,
    pub(crate) store: Arc<str>,
    pub(crate) field: Arc<str>,
    pub(crate) value_json: Arc<str>,
}

enum PendingQueueItem {
    /// Non-B06 effect (`Fetch`, `Cancel`, `Timer`, `RelayInvalidate`).
    Other {
        owner_idx: usize,
        effect: EffectIntent,
    },
    /// First-occurrence FIFO marker for a positive-`tx_id` B06 transaction
    /// `(writer_idx, tx_id)`. All writes belonging to `(writer_idx, tx_id)`
    /// are appended in arrival order in `PendingEffectQueue::tx_buckets`.
    B06TxMarker { writer_idx: usize, tx_id: u32 },
    /// Legacy `tx_id == 0` B06 store write kept directly in the FIFO so
    /// contiguous front writes from the same `writer_idx` group in O(k)
    /// without merging across intervening items, other actors, or `tx_id > 0`.
    LegacyB06Write(PendingB06StoreWrite),
}

/// One popped logical work item from [`PendingEffectQueue`].
pub(crate) enum PoppedPendingEffect {
    Other {
        owner_idx: usize,
        effect: EffectIntent,
    },
    B06Transaction {
        writer_idx: usize,
        tx_id: u32,
        writes: Vec<PendingB06StoreWrite>,
    },
}

/// Bounded ordered FIFO effect queue with O(1) indexed `(writer_idx, tx_id)`
/// B06 transaction grouping (Finding 7).
///
/// Preserves exact first-occurrence order, within-transaction write order,
/// legacy `tx_id == 0` contiguous grouping, reentrancy, fault retirement, and
/// prompt removal of completed transaction buckets without any full-queue
/// drains or rebuilds.
#[derive(Default)]
pub(crate) struct PendingEffectQueue {
    fifo: VecDeque<PendingQueueItem>,
    tx_buckets: HashMap<(usize, u32), Vec<PendingB06StoreWrite>>,
    counters: RelayWorkCounters,
}

impl PendingEffectQueue {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.fifo.is_empty()
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn pending_bucket_count(&self) -> usize {
        self.tx_buckets.len()
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn counters(&self) -> RelayWorkCounters {
        self.counters
    }

    /// Enqueues an effect owned by physical `owner_idx` in O(1) amortized time.
    ///
    /// Positive-`tx_id` `RelayStoreWrite` intents are grouped into their indexed
    /// `(owner_idx, tx_id)` bucket while placing only a single FIFO marker at
    /// the transaction's first occurrence.
    pub(crate) fn push_back(&mut self, owner_idx: usize, effect: EffectIntent) {
        self.counters.queue_ops = self.counters.queue_ops.saturating_add(1);
        match effect {
            EffectIntent::RelayStoreWrite {
                actor_idx: _,
                tx_id,
                capability,
                store,
                field,
                value_json,
            } => {
                let write = PendingB06StoreWrite {
                    writer_idx: owner_idx,
                    tx_id,
                    capability,
                    store: Arc::from(store),
                    field: Arc::from(field),
                    value_json: Arc::from(value_json),
                };
                if tx_id > 0 {
                    self.counters.bucket_lookups = self.counters.bucket_lookups.saturating_add(1);
                    let key = (owner_idx, tx_id);
                    match self.tx_buckets.entry(key) {
                        std::collections::hash_map::Entry::Vacant(vacant) => {
                            vacant.insert(vec![write]);
                            let live = self.tx_buckets.len();
                            if live > self.counters.max_pending_buckets {
                                self.counters.max_pending_buckets = live;
                            }
                            self.fifo.push_back(PendingQueueItem::B06TxMarker {
                                writer_idx: owner_idx,
                                tx_id,
                            });
                        }
                        std::collections::hash_map::Entry::Occupied(mut occupied) => {
                            occupied.get_mut().push(write);
                        }
                    }
                } else {
                    self.fifo.push_back(PendingQueueItem::LegacyB06Write(write));
                }
            }
            other => {
                self.fifo.push_back(PendingQueueItem::Other {
                    owner_idx,
                    effect: other,
                });
            }
        }
    }

    /// Pops the next effect or complete B06 transaction in O(1) amortized time,
    /// removing the completed `(writer_idx, tx_id)` bucket promptly.
    pub(crate) fn pop_next(&mut self) -> Option<PoppedPendingEffect> {
        let item = self.fifo.pop_front()?;
        self.counters.queue_ops = self.counters.queue_ops.saturating_add(1);
        match item {
            PendingQueueItem::Other { owner_idx, effect } => {
                Some(PoppedPendingEffect::Other { owner_idx, effect })
            }
            PendingQueueItem::B06TxMarker { writer_idx, tx_id } => {
                self.counters.bucket_lookups = self.counters.bucket_lookups.saturating_add(1);
                let writes = self
                    .tx_buckets
                    .remove(&(writer_idx, tx_id))
                    .unwrap_or_default();
                Some(PoppedPendingEffect::B06Transaction {
                    writer_idx,
                    tx_id,
                    writes,
                })
            }
            PendingQueueItem::LegacyB06Write(first) => {
                let writer_idx = first.writer_idx;
                let mut writes = vec![first];
                while matches!(
                    self.fifo.front(),
                    Some(PendingQueueItem::LegacyB06Write(next)) if next.writer_idx == writer_idx
                ) {
                    if let Some(PendingQueueItem::LegacyB06Write(next)) = self.fifo.pop_front() {
                        self.counters.queue_ops = self.counters.queue_ops.saturating_add(1);
                        writes.push(next);
                    }
                }
                Some(PoppedPendingEffect::B06Transaction {
                    writer_idx,
                    tx_id: 0,
                    writes,
                })
            }
        }
    }
}

/// Fresh per-request isolated pool of `N` [`InProcessActorEngine`] instances
/// (`aInst[0..N-1]`) for Option B per-actor SSR streaming.
pub(crate) struct OptionBActorPool {
    pub(crate) actors: Vec<InProcessActorEngine>,
    pub(crate) faulted: Vec<bool>,
    pub(crate) per_actor_replay: Vec<PerActorReplayState>,
    pub(crate) relay_meta: Option<Arc<RelayRuntimeMeta>>,
    pub(crate) relay_passes: usize,
    pub(crate) next_relay_batch_id: u32,
    pub(crate) work_counters: RelayWorkCounters,
    wire_scratch: Vec<u8>,
    disposed: bool,
}

impl Drop for OptionBActorPool {
    fn drop(&mut self) {
        self.dispose_all();
    }
}

impl OptionBActorPool {
    pub(crate) fn instantiate(
        bundle: &SsrBundle,
        resolved_page: &ResolvedPageOptions,
        dom_prefix: &str,
        prepared_relay_meta: Option<Arc<RelayRuntimeMeta>>,
    ) -> io::Result<Self> {
        let Some(modules) = bundle
            .manifest
            .runtime
            .actor_modules
            .as_deref()
            .filter(|m| !m.is_empty())
        else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Option B per-actor SSR requires non-empty manifest.runtime.actor_modules",
            ));
        };
        let n = bundle.manifest.actor_count;
        if n == 0 || modules.len() != n {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.runtime.actor_modules length ({}) must equal manifest.actor_count ({n})",
                    modules.len()
                ),
            ));
        }
        if !bundle.manifest.actor_names.is_empty() && bundle.manifest.actor_names.len() != n {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "manifest.actor_names length ({}) must equal manifest.actor_count ({n})",
                    bundle.manifest.actor_names.len()
                ),
            ));
        }

        let relay_meta = match prepared_relay_meta {
            Some(meta) => Some(meta),
            None => build_relay_runtime_meta(bundle)?.map(Arc::new),
        };
        let mut pool = Self {
            actors: Vec::with_capacity(n),
            faulted: vec![false; n],
            per_actor_replay: (0..n).map(|_| PerActorReplayState::default()).collect(),
            relay_meta,
            relay_passes: 0,
            next_relay_batch_id: 0,
            work_counters: RelayWorkCounters::default(),
            wire_scratch: Vec::new(),
            disposed: false,
        };

        for (i, m) in modules.iter().enumerate() {
            if m.actor_idx != i {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "manifest.runtime.actor_modules must have contiguous actor_idx 0..{n}; expected {i}, got {}",
                        m.actor_idx
                    ),
                ));
            }
            if let Some(expected_name) = bundle.manifest.actor_names.get(i)
                && &m.actor_name != expected_name
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "actor_modules[{i}].actor_name `{}` disagrees with manifest.actor_names[{i}] `{expected_name}`",
                        m.actor_name
                    ),
                ));
            }

            let mut engine = InProcessActorEngine::new();
            let cap_flags = engine.capabilities_flags();
            if (cap_flags & CAP_SSR_HTML) == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "per-actor engine does not advertise CAP_SSR_HTML",
                ));
            }
            if (cap_flags & CAP_ISOLATED_BIND) == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "per-actor engine does not advertise CAP_ISOLATED_BIND",
                ));
            }

            let actor_idx_u32 = u32::try_from(i)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "actor_idx exceeds u32"))?;

            if let Some(wir_rel) = m.wir.as_deref() {
                let clean_wir = clean_rel_ref(wir_rel);
                let Some(slice_bytes) = bundle
                    .assets
                    .get(clean_wir)
                    .map(|a| a.bytes.as_slice())
                    .or_else(|| {
                        (bundle.manifest.actor_isolation != Some(ActorIsolationMode::PerActor))
                            .then(|| {
                                bundle
                                    .manifest
                                    .runtime
                                    .wir
                                    .as_deref()
                                    .filter(|w| clean_rel_ref(w) == clean_wir)
                                    .and(bundle.wir_bytes.as_deref())
                            })
                            .flatten()
                    })
                else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "missing per-actor WIR slice `{clean_wir}` for actor {i} (`{}`)",
                            m.actor_name
                        ),
                    ));
                };
                let Some(art) = bundle.manifest.artifacts.get(clean_wir) else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "missing manifest.artifacts SHA-256 entry for per-actor WIR slice `{clean_wir}`"
                        ),
                    ));
                };
                let actual_sha = sha256_hex(slice_bytes);
                if actual_sha != art.sha256 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "per-actor WIR slice `{clean_wir}` SHA-256 mismatch (expected {}, got {actual_sha})",
                            art.sha256
                        ),
                    ));
                }
                if art.bytes > 0 && slice_bytes.len() != art.bytes {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "per-actor WIR slice `{clean_wir}` byte length mismatch (expected {}, got {})",
                            art.bytes,
                            slice_bytes.len()
                        ),
                    ));
                }
                validate_wir_header(slice_bytes, bundle.manifest.value_profile)?;
                let load_rc = engine.load_program(slice_bytes);
                if load_rc < 0 {
                    let _ = engine.dispose();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("actor[{i}] load_program(`{clean_wir}`) failed with rc={load_rc}"),
                    ));
                }
                // Bind and verify single-actor slice identity (`actors.len() == 1 && actors[0].name == m.actor_name`)
                // WITHOUT double-decoding, BEFORE any actor mounts or dispatches work!
                let bind_rc = engine.bind_isolated_actor(actor_idx_u32, &m.actor_name);
                if bind_rc < 0 {
                    let _ = engine.dispose();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "ISOLATED_ACTOR_BIND_MISMATCH: actor[{i}] (`{}`) bind_isolated_actor(`{clean_wir}`) failed with rc={bind_rc}",
                            m.actor_name
                        ),
                    ));
                }
            } else if bundle.manifest.actor_isolation == Some(ActorIsolationMode::PerActor) {
                if m.needs_wir || (cap_flags & CAP_NEEDS_WIR) != 0 {
                    let _ = engine.dispose();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "ACTOR_ISOLATION_MISMATCH: per_actor module actor[{i}] (`{}`) is missing per-actor WIR slice path",
                            m.actor_name
                        ),
                    ));
                }
            } else if (cap_flags & CAP_NEEDS_WIR) != 0 {
                let Some(wir) = bundle.wir_bytes.as_deref() else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "actor[{i}] requires WIR (CAP_NEEDS_WIR) but bundle has no app.wir bytes"
                        ),
                    ));
                };
                validate_wir_header(wir, bundle.manifest.value_profile)?;
                let load_rc = engine.load_program_for_actor(wir, actor_idx_u32);
                if load_rc < 0 {
                    let _ = engine.dispose();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("actor[{i}] load_program_for_actor({i}) failed with rc={load_rc}"),
                    ));
                }
                let bind_rc = engine.bind_isolated_actor(actor_idx_u32, &m.actor_name);
                if bind_rc < 0 {
                    let _ = engine.dispose();
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "ISOLATED_ACTOR_BIND_MISMATCH: actor[{i}] (`{}`) bind_isolated_actor failed with rc={bind_rc}",
                            m.actor_name
                        ),
                    ));
                }
            }

            let prefix_rc = engine.set_dom_prefix(dom_prefix);
            if prefix_rc < 0 {
                let _ = engine.dispose();
                return Err(io::Error::other(format!(
                    "actor[{i}] set_dom_prefix failed with rc={prefix_rc}"
                )));
            }
            let actor_ctx = build_ssr_context_for_actor(
                &bundle.manifest,
                &resolved_page.application_base,
                &resolved_page.asset_base,
                bundle.has_explicit_grants,
                i,
            );
            let ctx_bytes = encode_ssr_context(&actor_ctx);
            let ctx_rc = engine.set_ssr_context(&ctx_bytes);
            if ctx_rc < 0 {
                let _ = engine.dispose();
                return Err(io::Error::other(format!(
                    "actor[{i}] set_ssr_context failed with rc={ctx_rc}"
                )));
            }
            pool.actors.push(engine);
        }

        Ok(pool)
    }

    pub(crate) fn mount_all_ssr(
        &mut self,
        manifest: &WasmManifest,
        runtime_profile: RuntimeValueProfile,
    ) -> io::Result<(Vec<SsrChunk>, PendingEffectQueue)> {
        let mut initial_chunks: Vec<SsrChunk> = Vec::new();
        let mut pending_effects = PendingEffectQueue::new();
        for (i, engine) in self.actors.iter_mut().enumerate() {
            let (mount_rc, mount_bytes) = engine.mount_ssr();
            if mount_rc != 0 {
                return Err(io::Error::other(format!(
                    "actor[{i}] mount_ssr failed with rc={mount_rc}"
                )));
            }
            let frame =
                decode_ssr_frame_with_profile(&mount_bytes, runtime_profile).map_err(|rc| {
                    io::Error::other(format!("actor[{i}] decode mount WSRM failed with rc={rc}"))
                })?;
            validate_actor_chunks_attribution(manifest, i, &frame.chunks)?;
            initial_chunks.extend(frame.chunks);
            for eff in frame.effects {
                pending_effects.push_back(i, eff);
            }
        }
        Ok((initial_chunks, pending_effects))
    }

    /// Returns the exact envelope activation overhead when `actor_idx`
    /// transitions from empty to non-empty under `mode`.
    /// - `StreamingScripts`: `0` (empty `<script>` framing was admitted upfront).
    /// - `PrerenderSparseJson`: `empty_per_actor_replay_json_bytes(actor_idx)`
    ///   when currently empty, else `0`.
    #[inline]
    pub(crate) fn actor_envelope_activation_bytes(
        &self,
        actor_idx: usize,
        mode: ReplayAccountingMode,
    ) -> io::Result<usize> {
        match mode {
            ReplayAccountingMode::StreamingScripts => Ok(0),
            ReplayAccountingMode::PrerenderSparseJson => {
                if self.per_actor_replay[actor_idx].is_empty() {
                    empty_per_actor_replay_json_bytes(actor_idx)
                } else {
                    Ok(0)
                }
            }
        }
    }

    /// Checks with checked arithmetic whether `actor_idx` can admit
    /// `additional_steps` replay steps under BOTH the per-actor hydration cap
    /// ([`MAX_ACTOR_REPLAY_STEPS`] = 1024) and the aggregate request cap
    /// ([`MAX_SSR_REPLAY_STEPS`]).
    #[inline]
    pub(crate) fn can_admit_actor_steps(
        &self,
        actor_idx: usize,
        additional_steps: usize,
        aggregate_replay_steps: usize,
    ) -> bool {
        let Some(actor_state) = self.per_actor_replay.get(actor_idx) else {
            return false;
        };
        let Some(next_actor_steps) = actor_state.step_count().checked_add(additional_steps) else {
            return false;
        };
        if next_actor_steps > MAX_ACTOR_REPLAY_STEPS {
            return false;
        }
        let Some(next_agg_steps) = aggregate_replay_steps.checked_add(additional_steps) else {
            return false;
        };
        next_agg_steps <= MAX_SSR_REPLAY_STEPS
    }

    /// Computes the exact incremental HTML-escaped JSON byte delta of appending
    /// `entry` to `per_actor_replay[owner_idx].entries` (including lazy empty
    /// envelope activation in prerender mode and leading `,` when non-empty)
    /// with zero intermediate String allocations.
    pub(crate) fn per_actor_entry_delta_bytes(
        &self,
        owner_idx: usize,
        entry: &ReplayEntry,
        mode: ReplayAccountingMode,
    ) -> io::Result<usize> {
        let activation = self.actor_envelope_activation_bytes(owner_idx, mode)?;
        let entry_bytes = counted_escaped_json_bytes(entry)?;
        let comma = usize::from(!self.per_actor_replay[owner_idx].entries.is_empty());
        activation
            .checked_add(entry_bytes)
            .and_then(|v| v.checked_add(comma))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "replay entry byte count overflow",
                )
            })
    }

    pub(crate) fn record_replay_entry(
        &mut self,
        owner_idx: usize,
        entry: ReplayEntry,
        mode: ReplayAccountingMode,
        emitted_replay_bytes: &mut usize,
        report: &mut SsrStreamReport,
    ) -> io::Result<()> {
        let delta = self.per_actor_entry_delta_bytes(owner_idx, &entry, mode)?;
        *emitted_replay_bytes = emitted_replay_bytes.checked_add(delta).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "replay serialized byte count overflow",
            )
        })?;
        report.replay_entries_emitted += 1;
        self.per_actor_replay[owner_idx]
            .entries
            .push(PerActorReplayStep::Effect(entry));
        Ok(())
    }

    /// Delivers a non-deferrable error into `owner_idx` iff per-actor and
    /// aggregate replay step limits permit it. Returns `Ok(false)` when
    /// `owner_idx` cannot admit the step (so the caller must retire `owner_idx`
    /// fail-closed rather than exceeding [`MAX_ACTOR_REPLAY_STEPS`] or
    /// `max_ssr_replay_bytes`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn deliver_error_for_actor(
        &mut self,
        manifest: &WasmManifest,
        runtime_profile: RuntimeValueProfile,
        resource_admission: &SsrResourceAdmission,
        owner_idx: usize,
        effect_id: u32,
        operation: String,
        body_json: String,
        code: &str,
        reason: &str,
        replay_steps: &mut usize,
        emitted_replay_bytes: &mut usize,
        report: &mut SsrStreamReport,
        sync_chunks: &mut Vec<SsrChunk>,
        pending_effects: &mut PendingEffectQueue,
    ) -> io::Result<bool> {
        if self.faulted.get(owner_idx).copied().unwrap_or(true) {
            return Ok(true);
        }
        if !self.can_admit_actor_steps(owner_idx, 1, *replay_steps) {
            return Ok(false);
        }
        let has_existing_entries = !self.per_actor_replay[owner_idx].entries.is_empty();
        let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
            resource_admission,
            has_existing_entries,
            *emitted_replay_bytes,
            effect_id,
            owner_idx as u32,
            operation,
            body_json,
            code.to_owned(),
            reason.to_owned(),
        )?
        else {
            return Ok(false);
        };
        let err_bytes = encode_deliver_error(effect_id, code, &delivered_msg);
        let (rc, out) = self.actors[owner_idx].deliver_error(&err_bytes);
        if rc == 0 {
            let frame = decode_ssr_frame_with_profile(&out, runtime_profile).map_err(|drc| {
                io::Error::other(format!(
                    "actor[{owner_idx}] decode {code}-error WSRM failed with rc={drc}"
                ))
            })?;
            validate_actor_chunks_attribution(manifest, owner_idx, &frame.chunks)?;
            *replay_steps += 1;
            sync_chunks.extend(frame.chunks);
            self.record_replay_entry(
                owner_idx,
                replay,
                ReplayAccountingMode::StreamingScripts,
                emitted_replay_bytes,
                report,
            )?;
            for eff in frame.effects {
                pending_effects.push_back(owner_idx, eff);
            }
        }
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn deliver_denied_for_actor(
        &mut self,
        manifest: &WasmManifest,
        runtime_profile: RuntimeValueProfile,
        resource_admission: &SsrResourceAdmission,
        owner_idx: usize,
        effect_id: u32,
        operation: String,
        body_json: String,
        reason: &str,
        replay_steps: &mut usize,
        emitted_replay_bytes: &mut usize,
        report: &mut SsrStreamReport,
        sync_chunks: &mut Vec<SsrChunk>,
        pending_effects: &mut PendingEffectQueue,
    ) -> io::Result<bool> {
        self.deliver_error_for_actor(
            manifest,
            runtime_profile,
            resource_admission,
            owner_idx,
            effect_id,
            operation,
            body_json,
            "denied",
            reason,
            replay_steps,
            emitted_replay_bytes,
            report,
            sync_chunks,
            pending_effects,
        )
    }

    pub(crate) fn retire_faulted_actor<B: BrokerRelayOps>(
        &mut self,
        actor_idx: usize,
        broker_ops: &mut B,
    ) {
        if let Some(flag) = self.faulted.get_mut(actor_idx)
            && !*flag
        {
            *flag = true;
            let _ = self.actors[actor_idx].dispose();
            if let Ok(idx_u32) = u32::try_from(actor_idx) {
                let _ = broker_ops.retire_actor(idx_u32);
            }
        }
    }

    pub(crate) fn begin_relay_drain<B: BrokerRelayOps>(&mut self, broker_ops: &mut B) {
        self.relay_passes = 0;
        let _ = broker_ops.begin_relay_drain();
    }

    /// Atomically routes ONE `(writer_idx, tx_id)` B06 shared-store transaction
    /// through the unified broker's Verus-verified `route_store_write_batch`
    /// (`A1`, `A4`), enforces per-actor `MAX_ACTOR_REPLAY_STEPS` (`1024`),
    /// aggregate `MAX_SSR_REPLAY_STEPS`, and exact serialized
    /// `max_ssr_replay_bytes` (`A2`, `B1`, Finding 5) BEFORE per-recipient
    /// allocation or wire encoding, assigns every delivery a unique positive
    /// `relay_batch` ID (Finding 2), and delivers ONE atomic
    /// `deliver_store_update_batch` per admitted recipient using borrowed
    /// `StoreUpdateRef` slices encoded into `self.wire_scratch` with zero
    /// per-recipient payload cloning.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pump_b06_store_write_batch<B, FOnFault>(
        &mut self,
        manifest: &WasmManifest,
        runtime_profile: RuntimeValueProfile,
        resource_admission: &SsrResourceAdmission,
        accounting_mode: ReplayAccountingMode,
        writer_idx: usize,
        tx_id: u32,
        writes: Vec<PendingB06StoreWrite>,
        broker_ops: &mut B,
        mut on_actor_fault: FOnFault,
        replay_steps: &mut usize,
        emitted_replay_bytes: &mut usize,
        report: &mut SsrStreamReport,
        sync_chunks: &mut Vec<SsrChunk>,
        pending_effects: &mut PendingEffectQueue,
    ) -> io::Result<()>
    where
        B: BrokerRelayOps,
        FOnFault: FnMut(usize),
    {
        if writes.is_empty() || self.faulted.get(writer_idx).copied().unwrap_or(true) {
            return Ok(());
        }
        let Some(relays) = manifest.relays.as_ref() else {
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        };
        let Some(relay_meta) = self.relay_meta.as_ref().map(Arc::clone) else {
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        };
        let max_passes = relay_meta.max_relay_passes.min(MAX_SSR_REPLAY_STEPS);

        // Zero-mutation preflight before broker admission: validate every write in
        // `(writer_idx, tx_id)` and check remaining drain pass allowance atomically.
        if self
            .relay_passes
            .checked_add(writes.len())
            .is_none_or(|next| next > max_passes)
        {
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        }

        let mut batch_items: Vec<RouteStoreWriteBatchItem> = Vec::with_capacity(writes.len());
        let mut store_ids: Vec<usize> = Vec::with_capacity(writes.len());
        for write in &writes {
            if write.writer_idx != writer_idx || write.tx_id != tx_id {
                self.retire_faulted_actor(writer_idx, broker_ops);
                on_actor_fault(writer_idx);
                return Ok(());
            }
            let Some((store_id, batch_item)) = relay_meta.find_store_write_route_input(
                relays,
                writer_idx,
                &write.capability,
                write.store.as_ref(),
                write.field.as_ref(),
                &mut self.work_counters,
            ) else {
                self.retire_faulted_actor(writer_idx, broker_ops);
                on_actor_fault(writer_idx);
                return Ok(());
            };
            store_ids.push(store_id);
            batch_items.push(batch_item);
        }

        let Ok(encoded_batch) = try_encode_route_store_write_batch(&RouteStoreWriteBatchInput {
            tx_id,
            writes: batch_items,
        }) else {
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        };

        // Submit the entire `(writer_idx, tx_id)` transaction as ONE atomic broker call.
        let (rc, out) = broker_ops.route_store_write_batch(&encoded_batch);
        if rc != 1 {
            // Broker consumed ZERO `relay_passes` and ZERO `relay_seq`. Retire the
            // writer so its local commit cannot silently diverge from peers.
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        }
        let Ok(routed) = decode_route_store_write_batch_output(&out) else {
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        };
        if !routed.admitted || routed.tx_id != tx_id || routed.entries.len() != writes.len() {
            self.retire_faulted_actor(writer_idx, broker_ops);
            on_actor_fault(writer_idx);
            return Ok(());
        }
        self.relay_passes = self.relay_passes.saturating_add(writes.len());

        // Precompute per-write revision keys and zero-allocation HTML-escaped JSON
        // byte lengths ONCE (`O(W)`, NOT `O(R * W)`).
        let tx_id_opt = (tx_id > 0).then_some(tx_id);
        let mut rev_keys: Vec<String> = Vec::with_capacity(writes.len());
        let mut base_update_bytes: Vec<usize> = Vec::with_capacity(writes.len());
        for (k, write) in writes.iter().enumerate() {
            rev_keys.push(format!("{}.{}", write.store, write.field));
            let base_bytes = counted_escaped_json_bytes(&BorrowedReplayStoreUpdate {
                kind: "store_update",
                store: write.store.as_ref(),
                field: write.field.as_ref(),
                relay_seq: routed.entries[k].relay_seq,
                value_json: write.value_json.as_ref(),
                tx_id: tx_id_opt,
            })?;
            base_update_bytes.push(base_bytes);
        }

        // Partition admitted write indices by live approved recipient `r` without
        // cloning payload strings or allocating `ReplayStoreUpdate` structs yet.
        let mut writer_revisions: BTreeMap<&str, u32> = BTreeMap::new();
        let mut recipient_write_indices: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (k, routed_entry) in routed.entries.iter().enumerate() {
            let store_id = store_ids[k];
            let relay_seq = routed_entry.relay_seq;
            for &r_u32 in &routed_entry.recipients {
                let r = r_u32 as usize;
                if r >= self.actors.len() || self.faulted[r] {
                    continue;
                }
                let admitted =
                    relay_meta.admit_replay_store_read(true, r, store_id, &mut self.work_counters);
                if !admitted {
                    continue;
                }
                if r == writer_idx {
                    // Writer already updated its own local store copy when replaying its own
                    // entries; record only `store_revisions` (not a duplicate replayable update).
                    writer_revisions.insert(rev_keys[k].as_str(), relay_seq);
                    continue;
                }
                recipient_write_indices.entry(r).or_default().push(k);
            }
        }

        // Account for the writer's own `store_revisions` delta (plus sparse
        // prerender envelope activation if currently empty) against
        // `max_ssr_replay_bytes` before mutating its replay map so emitted
        // replay JSON never exceeds the budget.
        if !writer_revisions.is_empty() && !self.faulted[writer_idx] {
            let writer_activation =
                self.actor_envelope_activation_bytes(writer_idx, accounting_mode)?;
            let writer_rev_delta = store_revisions_delta_bytes(
                &self.per_actor_replay[writer_idx].store_revisions,
                &writer_revisions,
            )?;
            let Some(writer_total_delta) = writer_activation.checked_add(writer_rev_delta) else {
                self.retire_faulted_actor(writer_idx, broker_ops);
                on_actor_fault(writer_idx);
                return Ok(());
            };
            if resource_admission
                .replay_would_exceed_limit(*emitted_replay_bytes, writer_total_delta)
            {
                self.retire_faulted_actor(writer_idx, broker_ops);
                on_actor_fault(writer_idx);
            } else {
                for (&rev_key, &seq) in &writer_revisions {
                    self.per_actor_replay[writer_idx]
                        .store_revisions
                        .insert(rev_key.to_owned(), seq);
                }
                *emitted_replay_bytes = emitted_replay_bytes
                    .checked_add(writer_total_delta)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "replay serialized byte count overflow",
                        )
                    })?;
            }
        }

        let mut update_refs: Vec<StoreUpdateRef<'_>> = Vec::new();
        for (r, write_indices) in recipient_write_indices {
            if r >= self.actors.len() || self.faulted[r] || write_indices.is_empty() {
                continue;
            }
            let batch_len = write_indices.len();

            // 1. Checked per-actor (`1024`) and aggregate step admission BEFORE allocation/delivery.
            if !self.can_admit_actor_steps(r, batch_len, *replay_steps) {
                self.retire_faulted_actor(r, broker_ops);
                on_actor_fault(r);
                continue;
            }

            // 2. Checked candidate positive `relay_batch` ID for EVERY delivery
            //    (including singletons!) so hydration never relies on bare
            //    writer-local `tx_id` for grouping (Finding 2). Counter is only
            //    advanced on commit after delivery succeeds.
            let Some(candidate_batch_id) = self.next_relay_batch_id.checked_add(1) else {
                self.retire_faulted_actor(r, broker_ops);
                on_actor_fault(r);
                continue;
            };
            // Adding `,"relay_batch":<id>` appends `15 + digits(id)` exact ASCII bytes.
            let batch_field_overhead = 15usize + decimal_digits_u32(candidate_batch_id);

            // 3. Checked exact serialized replay byte delta (activation + entries + commas + `store_revisions`)
            //    BEFORE allocating per-recipient replay entries or encoding wire buffers!
            let recipient_activation =
                match self.actor_envelope_activation_bytes(r, accounting_mode) {
                    Ok(v) => v,
                    Err(_) => {
                        self.retire_faulted_actor(r, broker_ops);
                        on_actor_fault(r);
                        continue;
                    }
                };
            let existing_entries_len = self.per_actor_replay[r].entries.len();
            let mut entries_delta: usize = 0;
            let mut overflowed = false;
            for (j, &k) in write_indices.iter().enumerate() {
                let comma = usize::from(existing_entries_len + j > 0);
                let Some(next_entries_delta) = comma
                    .checked_add(base_update_bytes[k])
                    .and_then(|v| v.checked_add(batch_field_overhead))
                    .and_then(|v| entries_delta.checked_add(v))
                else {
                    overflowed = true;
                    break;
                };
                entries_delta = next_entries_delta;
            }
            let mut r_revs: BTreeMap<&str, u32> = BTreeMap::new();
            for &k in &write_indices {
                r_revs.insert(rev_keys[k].as_str(), routed.entries[k].relay_seq);
            }
            let revs_delta = match store_revisions_delta_bytes(
                &self.per_actor_replay[r].store_revisions,
                &r_revs,
            ) {
                Ok(d) => d,
                Err(_) => {
                    overflowed = true;
                    0
                }
            };
            let total_delta = if overflowed {
                None
            } else {
                recipient_activation
                    .checked_add(entries_delta)
                    .and_then(|v| v.checked_add(revs_delta))
            };
            let Some(total_delta) = total_delta else {
                self.retire_faulted_actor(r, broker_ops);
                on_actor_fault(r);
                continue;
            };
            if resource_admission.replay_would_exceed_limit(*emitted_replay_bytes, total_delta) {
                // Enforce `max_ssr_replay_bytes` fail-closed before allocating/delivering to `r`
                // so SSR HTML and per-actor replay JSON never diverge.
                self.retire_faulted_actor(r, broker_ops);
                on_actor_fault(r);
                continue;
            }

            // 4. Encode borrowed `StoreUpdateRef` slice into reusable `self.wire_scratch`
            //    with ZERO per-recipient `String` / `Vec<StoreUpdateInput>` cloning.
            update_refs.clear();
            if update_refs.capacity() < batch_len {
                update_refs.reserve(batch_len - update_refs.len());
            }
            for &k in &write_indices {
                update_refs.push(StoreUpdateRef {
                    store: writes[k].store.as_ref(),
                    field: writes[k].field.as_ref(),
                    relay_seq: routed.entries[k].relay_seq,
                    value_json: writes[k].value_json.as_ref(),
                });
            }
            encode_deliver_store_update_batch_into(&mut self.wire_scratch, &update_refs);
            let (drc, dout) = self.actors[r].deliver_store_update_batch(&self.wire_scratch);
            if drc < 0 {
                // Fault isolation: retire ONLY actor `r`, never rolling back writer `w` or siblings.
                self.retire_faulted_actor(r, broker_ops);
                on_actor_fault(r);
                continue;
            }
            let frame = match decode_ssr_frame_with_profile(&dout, runtime_profile) {
                Ok(f) => f,
                Err(_) => {
                    self.retire_faulted_actor(r, broker_ops);
                    on_actor_fault(r);
                    continue;
                }
            };
            if validate_actor_chunks_attribution(manifest, r, &frame.chunks).is_err() {
                self.retire_faulted_actor(r, broker_ops);
                on_actor_fault(r);
                continue;
            }

            // 5. Commit recipient `r` replay history (cloning only `Arc<str>` refcounts).
            self.next_relay_batch_id = candidate_batch_id;
            self.per_actor_replay[r].entries.reserve(batch_len);
            for &k in &write_indices {
                let relay_seq = routed.entries[k].relay_seq;
                self.per_actor_replay[r]
                    .entries
                    .push(PerActorReplayStep::StoreUpdate(ReplayStoreUpdate {
                        kind: "store_update",
                        store: Arc::clone(&writes[k].store),
                        field: Arc::clone(&writes[k].field),
                        relay_seq,
                        value_json: Arc::clone(&writes[k].value_json),
                        tx_id: tx_id_opt,
                        relay_batch: Some(candidate_batch_id),
                    }));
            }
            for (&rev_key, &seq) in &r_revs {
                self.per_actor_replay[r]
                    .store_revisions
                    .insert(rev_key.to_owned(), seq);
            }
            *replay_steps += batch_len;
            *emitted_replay_bytes =
                emitted_replay_bytes
                    .checked_add(total_delta)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "replay serialized byte count overflow",
                        )
                    })?;
            report.replay_entries_emitted += batch_len;
            sync_chunks.extend(frame.chunks);
            for eff in frame.effects {
                pending_effects.push_back(r, eff);
            }
        }

        // Bound retained scratch buffer capacity after large fan-out bursts.
        self.wire_scratch.clear();
        if self.wire_scratch.capacity() > MAX_RETAINED_WIRE_SCRATCH_BYTES {
            self.wire_scratch.shrink_to(MAX_RETAINED_WIRE_SCRATCH_BYTES);
        }
        Ok(())
    }

    pub(crate) fn dispose_all(&mut self) {
        if self.disposed {
            return;
        }
        self.disposed = true;
        for engine in &mut self.actors {
            let _ = engine.dispose();
        }
    }
}

struct OptionBInFlightQuery {
    owner_idx: usize,
    effect_id: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    raw_response_budget_enforced: bool,
    deadline: Instant,
    opened: OpenedBrokerCall,
}

struct OptionBQueuedQuery {
    owner_idx: usize,
    effect_id: u32,
    operation: String,
    body_json: String,
    max_response_bytes: Option<usize>,
    opened: OpenedBrokerCall,
    work: QueryWork,
}

struct OptionBSessionGuard<'a, B: BrokerEngine> {
    pool: OptionBActorPool,
    broker_sess: BrokerSession<'a, B>,
    deadline: Instant,
    next_dispatch_id: u64,
    in_flight: BTreeMap<u64, OptionBInFlightQuery>,
    queued_queries: VecDeque<OptionBQueuedQuery>,
    dispositions: BTreeMap<(usize, u32), EffectDisposition>,
    disposed: bool,
}

impl<B: BrokerEngine> OptionBSessionGuard<'_, B> {
    fn remaining_budget(&self) -> Option<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    }

    fn next_wait_duration(&self, now: Instant) -> Option<Duration> {
        let req_rem = self
            .deadline
            .checked_duration_since(now)
            .filter(|d| !d.is_zero())?;
        let mut min_rem = req_rem;
        for entry in self.in_flight.values() {
            let entry_rem = entry
                .deadline
                .checked_duration_since(now)
                .unwrap_or(Duration::ZERO);
            if entry_rem < min_rem {
                min_rem = entry_rem;
            }
        }
        Some(min_rem)
    }

    fn expire_overdue_in_flight(&mut self, now: Instant) -> usize {
        let overdue_ids: Vec<u64> = self
            .in_flight
            .iter()
            .filter_map(|(&did, entry)| (now >= entry.deadline).then_some(did))
            .collect();
        let mut expired = 0;
        for did in overdue_ids {
            if let Some(entry) = self.in_flight.remove(&did) {
                let _ = self.broker_sess.cancel(&entry.opened);
                let _ = self.transition(
                    (entry.owner_idx, entry.effect_id),
                    EffectDisposition::TimedOut,
                );
                expired += 1;
            }
        }
        expired
    }

    fn has_seen_effect(&self, key: (usize, u32)) -> bool {
        self.dispositions.contains_key(&key)
            || self
                .in_flight
                .values()
                .any(|q| (q.owner_idx, q.effect_id) == key)
            || self
                .queued_queries
                .iter()
                .any(|q| (q.owner_idx, q.effect_id) == key)
    }

    fn pending_count(&self) -> usize {
        self.in_flight.len() + self.queued_queries.len()
    }

    fn transition(&mut self, key: (usize, u32), next: EffectDisposition) -> bool {
        transition_effect_disposition_for(&mut self.dispositions, key, next)
    }

    fn queue_query(&mut self, q: OptionBQueuedQuery) -> bool {
        if !self.transition((q.owner_idx, q.effect_id), EffectDisposition::Queued) {
            let _ = self.broker_sess.cancel(&q.opened);
            return false;
        }
        self.queued_queries.push_back(q);
        true
    }

    fn cancel_effect(&mut self, owner_idx: usize, effect_id: u32) -> usize {
        let key = (owner_idx, effect_id);
        let mut cancelled = 0;
        let matching_did = self
            .in_flight
            .iter()
            .find_map(|(&did, entry)| ((entry.owner_idx, entry.effect_id) == key).then_some(did));
        if let Some(did) = matching_did
            && let Some(removed) = self.in_flight.remove(&did)
        {
            let _ = self.broker_sess.cancel(&removed.opened);
            let _ = self.transition(key, EffectDisposition::Cancelled);
            cancelled += 1;
        }
        if let Some(pos) = self
            .queued_queries
            .iter()
            .position(|q| (q.owner_idx, q.effect_id) == key)
            && let Some(removed) = self.queued_queries.remove(pos)
        {
            let _ = self.broker_sess.cancel(&removed.opened);
            let _ = self.transition(key, EffectDisposition::Cancelled);
            cancelled += 1;
        }
        cancelled
    }

    fn cancel_actor_pending(&mut self, owner_idx: usize) -> usize {
        let mut cancelled = 0;
        let dids: Vec<u64> = self
            .in_flight
            .iter()
            .filter_map(|(&did, entry)| (entry.owner_idx == owner_idx).then_some(did))
            .collect();
        for did in dids {
            if let Some(entry) = self.in_flight.remove(&did) {
                let _ = self.broker_sess.cancel(&entry.opened);
                let _ = self.transition(
                    (entry.owner_idx, entry.effect_id),
                    EffectDisposition::Cancelled,
                );
                cancelled += 1;
            }
        }
        let mut kept = VecDeque::with_capacity(self.queued_queries.len());
        while let Some(q) = self.queued_queries.pop_front() {
            if q.owner_idx == owner_idx {
                let _ = self.broker_sess.cancel(&q.opened);
                let _ = self.transition((q.owner_idx, q.effect_id), EffectDisposition::Cancelled);
                cancelled += 1;
            } else {
                kept.push_back(q);
            }
        }
        self.queued_queries = kept;
        cancelled
    }

    fn retire_actor_and_cancel(&mut self, actor_idx: usize) -> usize {
        {
            let OptionBSessionGuard {
                pool, broker_sess, ..
            } = self;
            pool.retire_faulted_actor(actor_idx, broker_sess);
        }
        self.cancel_actor_pending(actor_idx)
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_error_or_retire(
        &mut self,
        manifest: &WasmManifest,
        runtime_profile: RuntimeValueProfile,
        resource_admission: &SsrResourceAdmission,
        owner_idx: usize,
        effect_id: u32,
        operation: String,
        body_json: String,
        code: &str,
        reason: &str,
        replay_steps: &mut usize,
        emitted_replay_bytes: &mut usize,
        report: &mut SsrStreamReport,
        sync_chunks: &mut Vec<SsrChunk>,
        pending_effects: &mut PendingEffectQueue,
    ) -> io::Result<()> {
        let delivered = self.pool.deliver_error_for_actor(
            manifest,
            runtime_profile,
            resource_admission,
            owner_idx,
            effect_id,
            operation,
            body_json,
            code,
            reason,
            replay_steps,
            emitted_replay_bytes,
            report,
            sync_chunks,
            pending_effects,
        )?;
        if !delivered {
            report.queries_cancelled += self.retire_actor_and_cancel(owner_idx);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_denied_or_retire(
        &mut self,
        manifest: &WasmManifest,
        runtime_profile: RuntimeValueProfile,
        resource_admission: &SsrResourceAdmission,
        owner_idx: usize,
        effect_id: u32,
        operation: String,
        body_json: String,
        reason: &str,
        replay_steps: &mut usize,
        emitted_replay_bytes: &mut usize,
        report: &mut SsrStreamReport,
        sync_chunks: &mut Vec<SsrChunk>,
        pending_effects: &mut PendingEffectQueue,
    ) -> io::Result<()> {
        self.deliver_error_or_retire(
            manifest,
            runtime_profile,
            resource_admission,
            owner_idx,
            effect_id,
            operation,
            body_json,
            "denied",
            reason,
            replay_steps,
            emitted_replay_bytes,
            report,
            sync_chunks,
            pending_effects,
        )
    }

    fn cancel_all_pending(&mut self, final_disp: EffectDisposition) -> usize {
        let mut count = 0;
        for (_, entry) in self.in_flight.drain_first_all() {
            let _ = self.broker_sess.cancel(&entry.opened);
            let _ = self.transition((entry.owner_idx, entry.effect_id), final_disp);
            count += 1;
        }
        while let Some(q) = self.queued_queries.pop_front() {
            let _ = self.broker_sess.cancel(&q.opened);
            let _ = self.transition((q.owner_idx, q.effect_id), final_disp);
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
        self.pool.dispose_all();
    }
}

impl<B: BrokerEngine> Drop for OptionBSessionGuard<'_, B> {
    fn drop(&mut self) {
        self.dispose_all();
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_page_option_b<W, B, T>(
    bundle: &SsrBundle,
    prepared: Option<&PreparedBundle>,
    req: &SsrRequest,
    broker: &mut B,
    transport: Arc<T>,
    writer: &mut W,
    render_start: Instant,
    resolved_page: ResolvedPageOptions,
    resolved_csp: String,
) -> io::Result<SsrStreamReport>
where
    W: Write,
    B: BrokerEngine,
    T: SsrTransport + ?Sized + 'static,
{
    // 1. Initialize unified BrokerEngine (`broker_init` + `broker_check_plan` + `Enter` + `init_relays`).
    let mut broker_sess = match prepared {
        Some(prep) => BrokerSession::initialize_from_encoded(
            broker,
            prep.broker_init_bytes(),
            prep.broker_check_plan_bytes(),
            bundle.manifest.actor_count,
        )?,
        None => BrokerSession::initialize(broker, bundle)?,
    };
    let relay_init_owned = match prepared {
        Some(prep) => prep.broker_init_relays_bytes().map(<[u8]>::to_vec),
        None => pre_encode_broker_relays(bundle)?,
    };
    if let Some(relay_bytes) = relay_init_owned.as_deref() {
        broker_sess.init_relays(relay_bytes)?;
    } else if bundle.manifest.actor_isolation == Some(ActorIsolationMode::PerActor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.relays",
        ));
    }

    // 2. Instantiate fresh isolated per-actor engines (`aInst[0..N-1]`).
    let pool = OptionBActorPool::instantiate(
        bundle,
        &resolved_page,
        &req.dom_prefix,
        prepared.and_then(PreparedBundle::relay_meta),
    )?;
    let clamped_deadline_ms = req.ssr_deadline_ms.min(MAX_SSR_DEADLINE_MS);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let mut guard = OptionBSessionGuard {
        pool,
        broker_sess,
        deadline: Instant::now(),
        next_dispatch_id: 1,
        in_flight: BTreeMap::new(),
        queued_queries: VecDeque::new(),
        dispositions: BTreeMap::new(),
        disposed: false,
    };

    // 2b. Admit mandatory per-actor replay `<script>` framing BEFORE mounting
    //     or writing the first irreversible shell chunk (Finding 5).
    let base_replay_bytes =
        base_per_actor_replay_framing_bytes(&req.dom_prefix, guard.pool.actors.len())?;
    if req
        .resource_admission
        .replay_would_exceed_limit(0, base_replay_bytes)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "SSR_REPLAY_BUDGET_EXCEEDED: mandatory per-actor replay framing ({base_replay_bytes} bytes) exceeds max_ssr_replay_bytes ({})",
                req.resource_admission.max_ssr_replay_bytes.unwrap_or(0)
            ),
        ));
    }

    // 3. Mount each actor `aInst[i].mount_ssr()` in order `0..N-1` with physical attribution checks.
    let runtime_profile = match prepared {
        Some(prep) => prep.runtime_profile(),
        None => match bundle.manifest.value_profile {
            ValueProfile::Complete => RuntimeValueProfile::Complete,
            ValueProfile::Bounded => RuntimeValueProfile::Bounded,
        },
    };
    let (initial_chunks, mut pending_effects) = guard
        .pool
        .mount_all_ssr(&bundle.manifest, runtime_profile)?;

    let mut report = SsrStreamReport::default();

    // 4. Flush Chunk 1 static layout HTML skeleton immediately (`P2`).
    let shell_html =
        format_shell_chunk(bundle, req, &resolved_page, &resolved_csp, &initial_chunks)?;
    report.shell_prep_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    writer.write_all(shell_html.as_bytes())?;
    writer.flush()?;
    report.time_to_first_flush_us =
        render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(shell_html.len());

    // 5. SSR Query & B06 Relay Pump under strict read-only classification and wall-clock deadline.
    guard.deadline = Instant::now()
        .checked_add(Duration::from_millis(clamped_deadline_ms))
        .unwrap_or_else(Instant::now);
    let (tx, rx) = mpsc::channel::<WorkerMsg>();
    let request_active_workers = Arc::new(AtomicUsize::new(0));
    let mut replay_steps: usize = 0;
    let mut emitted_replay_bytes: usize = base_replay_bytes;

    let context_valid = || {
        req.context_validator
            .as_ref()
            .is_none_or(|validator| validator())
    };

    loop {
        if !context_valid() {
            cancel_flag.store(true, Ordering::Release);
            report.queries_cancelled += guard.cancel_all_pending(EffectDisposition::Cancelled);
            break;
        }

        let mut sync_chunks: Vec<SsrChunk> = Vec::new();
        if !pending_effects.is_empty() {
            let OptionBSessionGuard {
                pool, broker_sess, ..
            } = &mut guard;
            pool.begin_relay_drain(broker_sess);
        }
        while let Some(popped) = pending_effects.pop_next() {
            match popped {
                PoppedPendingEffect::B06Transaction {
                    writer_idx,
                    tx_id,
                    writes,
                } => {
                    if guard.pool.faulted.get(writer_idx).copied().unwrap_or(true) {
                        continue;
                    }
                    let mut newly_faulted: Vec<usize> = Vec::new();
                    {
                        let OptionBSessionGuard {
                            pool, broker_sess, ..
                        } = &mut guard;
                        pool.pump_b06_store_write_batch(
                            &bundle.manifest,
                            runtime_profile,
                            &req.resource_admission,
                            ReplayAccountingMode::StreamingScripts,
                            writer_idx,
                            tx_id,
                            writes,
                            broker_sess,
                            |r| newly_faulted.push(r),
                            &mut replay_steps,
                            &mut emitted_replay_bytes,
                            &mut report,
                            &mut sync_chunks,
                            &mut pending_effects,
                        )?;
                    }
                    for faulted_actor in newly_faulted {
                        report.queries_cancelled += guard.cancel_actor_pending(faulted_actor);
                    }
                }
                PoppedPendingEffect::Other { owner_idx, effect } => {
                    if guard.pool.faulted.get(owner_idx).copied().unwrap_or(true) {
                        continue;
                    }
                    let actor_idx = owner_idx as u32;
                    match effect {
                        EffectIntent::Cancel { effect_id } => {
                            report.queries_cancelled += guard.cancel_effect(owner_idx, effect_id);
                        }
                        EffectIntent::Timer { .. } => {
                            if verified_classify_ssr_effect(SsrOpKind::Timer)
                                == SsrEffectDecision::Defer
                            {
                                report.timers_deferred += 1;
                            }
                        }
                        EffectIntent::RelayInvalidate { .. }
                        | EffectIntent::RelayStoreWrite { .. } => {
                            // RelayInvalidate is safely deferred during read-only SSR;
                            // RelayStoreWrite is always delivered via `PoppedPendingEffect::B06Transaction`.
                        }
                        EffectIntent::Fetch {
                            effect_id,
                            actor_idx: _,
                            op_kind,
                            operation,
                            body_json,
                        } => {
                            if replay_steps >= MAX_SSR_REPLAY_STEPS {
                                break;
                            }
                            let key = (owner_idx, effect_id);
                            // Host operations
                            if let Some(host_op) = bundle.manifest.host_ops.get(&operation) {
                                if host_op.adapter == "history_watch" {
                                    if !matches!(op_kind, OP_STREAM | OP_QUERY)
                                        || !is_actor_host_op_authorized(
                                            bundle, actor_idx, &operation,
                                        )
                                    {
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "unauthorized or invalid history_watch host operation",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
                                        continue;
                                    }
                                    let cfg = host_op
                                        .configuration
                                        .clone()
                                        .unwrap_or_else(|| serde_json::json!({}));
                                    let route_val = parse_route_url(
                                        &resolved_page.application_base,
                                        &cfg,
                                        &req.path,
                                        &req.query,
                                    );
                                    let payload_str = route_val.to_string();
                                    let replay = ReplayEntry {
                                        effect_id,
                                        actor: actor_idx,
                                        op: operation,
                                        body: body_json,
                                        kind: "ok",
                                        variant: None,
                                        payload: Some(payload_str),
                                        code: None,
                                        message: None,
                                    };
                                    let exact_delta = guard.pool.per_actor_entry_delta_bytes(
                                        owner_idx,
                                        &replay,
                                        ReplayAccountingMode::StreamingScripts,
                                    )?;
                                    if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                                        || req.resource_admission.replay_would_exceed_limit(
                                            emitted_replay_bytes,
                                            exact_delta,
                                        )
                                    {
                                        report.host_ops_deferred += 1;
                                        continue;
                                    }
                                    let encoded = encode_deliver_response(
                                        effect_id,
                                        replay.payload.as_deref().unwrap_or(""),
                                    );
                                    let (rc, out) =
                                        guard.pool.actors[owner_idx].deliver_response(&encoded);
                                    if rc == 0 {
                                        let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode host-op WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                        validate_actor_chunks_attribution(
                                            &bundle.manifest,
                                            owner_idx,
                                            &frame.chunks,
                                        )?;
                                        replay_steps += 1;
                                        report.host_ops_fulfilled += 1;
                                        sync_chunks.extend(frame.chunks);
                                        guard.pool.record_replay_entry(
                                            owner_idx,
                                            replay,
                                            ReplayAccountingMode::StreamingScripts,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                        )?;
                                        for eff in frame.effects {
                                            pending_effects.push_back(owner_idx, eff);
                                        }
                                    }
                                    continue;
                                }
                                if host_op.adapter == "session_info" {
                                    if classify_wire_op_kind(op_kind)
                                        != Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                                        || !is_actor_host_op_authorized(
                                            bundle, actor_idx, &operation,
                                        )
                                    {
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "unauthorized or invalid session_info host operation",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
                                        continue;
                                    }
                                    let viewer = req
                                        .host
                                        .as_ref()
                                        .and_then(|h| h.viewer_json.clone())
                                        .or_else(|| transport.current_viewer());
                                    if let Some(viewer_json) = viewer {
                                        let replay = ReplayEntry {
                                            effect_id,
                                            actor: actor_idx,
                                            op: operation,
                                            body: body_json,
                                            kind: "ok",
                                            variant: None,
                                            payload: Some(viewer_json),
                                            code: None,
                                            message: None,
                                        };
                                        let exact_delta = guard.pool.per_actor_entry_delta_bytes(
                                            owner_idx,
                                            &replay,
                                            ReplayAccountingMode::StreamingScripts,
                                        )?;
                                        if !guard.pool.can_admit_actor_steps(
                                            owner_idx,
                                            1,
                                            replay_steps,
                                        ) || req.resource_admission.replay_would_exceed_limit(
                                            emitted_replay_bytes,
                                            exact_delta,
                                        ) {
                                            report.host_ops_deferred += 1;
                                            continue;
                                        }
                                        let encoded = encode_deliver_response(
                                            effect_id,
                                            replay.payload.as_deref().unwrap_or(""),
                                        );
                                        let (rc, out) =
                                            guard.pool.actors[owner_idx].deliver_response(&encoded);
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
                                            validate_actor_chunks_attribution(
                                                &bundle.manifest,
                                                owner_idx,
                                                &frame.chunks,
                                            )?;
                                            replay_steps += 1;
                                            report.host_ops_fulfilled += 1;
                                            sync_chunks.extend(frame.chunks);
                                            guard.pool.record_replay_entry(
                                                owner_idx,
                                                replay,
                                                ReplayAccountingMode::StreamingScripts,
                                                &mut emitted_replay_bytes,
                                                &mut report,
                                            )?;
                                            for eff in frame.effects {
                                                pending_effects.push_back(owner_idx, eff);
                                            }
                                        }
                                    } else {
                                        report.host_ops_deferred += 1;
                                    }
                                    continue;
                                }
                                if is_ssr_deferred_host_adapter(&host_op.adapter)
                                    && verified_classify_ssr_effect(SsrOpKind::BrowserHostOp)
                                        == SsrEffectDecision::Defer
                                {
                                    report.host_ops_deferred += 1;
                                    continue;
                                }
                            }

                            // Host-configured read-only viewer operations
                            let is_host_viewer_op = req
                                .host
                                .as_ref()
                                .is_some_and(|h| h.viewer_operations.contains(&operation));
                            if is_host_viewer_op
                                && classify_wire_op_kind(op_kind)
                                    == Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
                            {
                                let actor_id = owner_idx.saturating_add(1);
                                let authorized_query_route = find_actor_grant(
                                    bundle, actor_id, &operation,
                                )
                                .and_then(|(grant, _declared_slot, _approved_slot, route_slot)| {
                                    let route = bundle.manifest.routes.get(route_slot)?;
                                    let valid_grant = route_slot == grant.plan
                                        && route.slot == route_slot
                                        && grant.kind == 0
                                        && grant.actor == actor_id
                                        && route.kind == "query";
                                    if !valid_grant {
                                        return None;
                                    }
                                    let trust =
                                        find_approved_trust(&bundle.manifest, route, &operation);
                                    if !matches!(
                                        trust,
                                        None | Some(
                                            "direct_broker" | "trusted_host" | "confined_wasm"
                                        )
                                    ) {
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
                                        let replay = ReplayEntry {
                                            effect_id,
                                            actor: actor_idx,
                                            op: operation,
                                            body: body_json,
                                            kind: "ok",
                                            variant: None,
                                            payload: Some(viewer_json),
                                            code: None,
                                            message: None,
                                        };
                                        let exact_delta = guard.pool.per_actor_entry_delta_bytes(
                                            owner_idx,
                                            &replay,
                                            ReplayAccountingMode::StreamingScripts,
                                        )?;
                                        if !guard.pool.can_admit_actor_steps(
                                            owner_idx,
                                            1,
                                            replay_steps,
                                        ) || req.resource_admission.replay_would_exceed_limit(
                                            emitted_replay_bytes,
                                            exact_delta,
                                        ) {
                                            report.host_ops_deferred += 1;
                                            continue;
                                        }
                                        let encoded = encode_deliver_response(
                                            effect_id,
                                            replay.payload.as_deref().unwrap_or(""),
                                        );
                                        let (rc, out) =
                                            guard.pool.actors[owner_idx].deliver_response(&encoded);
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
                                            validate_actor_chunks_attribution(
                                                &bundle.manifest,
                                                owner_idx,
                                                &frame.chunks,
                                            )?;
                                            replay_steps += 1;
                                            report.host_ops_fulfilled += 1;
                                            sync_chunks.extend(frame.chunks);
                                            guard.pool.record_replay_entry(
                                                owner_idx,
                                                replay,
                                                ReplayAccountingMode::StreamingScripts,
                                                &mut emitted_replay_bytes,
                                                &mut report,
                                            )?;
                                            for eff in frame.effects {
                                                pending_effects.push_back(owner_idx, eff);
                                            }
                                        }
                                        continue;
                                    }
                                }
                            }

                            // Strict SSR effect classification (`FM-08`)
                            match classify_wire_op_kind(op_kind) {
                                Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery)) => {}
                                Some((SsrOpKind::Mutation, SsrEffectDecision::Defer)) => {
                                    report.mutations_deferred += 1;
                                    continue;
                                }
                                Some((SsrOpKind::Stream, SsrEffectDecision::Defer)) => {
                                    report.streams_deferred += 1;
                                    continue;
                                }
                                _ => {
                                    let _ = guard.transition(key, EffectDisposition::Denied);
                                    report.queries_denied += 1;
                                    guard.deliver_denied_or_retire(
                                        &bundle.manifest,
                                        runtime_profile,
                                        &req.resource_admission,
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        "unsupported effect op_kind denied during SSR",
                                        &mut replay_steps,
                                        &mut emitted_replay_bytes,
                                        &mut report,
                                        &mut sync_chunks,
                                        &mut pending_effects,
                                    )?;
                                    continue;
                                }
                            }

                            if guard.has_seen_effect(key) {
                                report.queries_denied += 1;
                                continue;
                            }

                            // Stamp physical `actor_id = owner_idx + 1` on every broker Call/Issue/Dispatch.
                            let actor_id = owner_idx.saturating_add(1);
                            let Some((grant, declared_slot, approved_slot, route_slot)) =
                                find_actor_grant(bundle, actor_id, &operation)
                            else {
                                let _ = guard.transition(key, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                guard.deliver_denied_or_retire(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "missing actor grant for SSR query",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )?;
                                continue;
                            };
                            let Some(route) = bundle.manifest.routes.get(route_slot) else {
                                let _ = guard.transition(key, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                guard.deliver_denied_or_retire(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "missing manifest route for SSR query",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )?;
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
                            if route.kind != "query"
                                || route_slot != grant.plan
                                || route.slot != route_slot
                                || grant.kind != 0
                            {
                                let _ = guard.transition(key, EffectDisposition::Denied);
                                report.queries_denied += 1;
                                guard.deliver_denied_or_retire(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "invalid query route or grant metadata",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )?;
                                continue;
                            }

                            let approved_cap =
                                find_approved_cap(&bundle.manifest, route, &operation);
                            let approved_trust = approved_cap.map(|c| c.trust.as_str());
                            match approved_trust {
                                Some("confined_adapter") => {
                                    let _ = guard.transition(key, EffectDisposition::Denied);
                                    report.queries_denied += 1;
                                    guard.deliver_denied_or_retire(
                                        &bundle.manifest,
                                        runtime_profile,
                                        &req.resource_admission,
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        "confined_adapter trust is not supported on WASM/SSR",
                                        &mut replay_steps,
                                        &mut emitted_replay_bytes,
                                        &mut report,
                                        &mut sync_chunks,
                                        &mut pending_effects,
                                    )?;
                                    continue;
                                }
                                Some("direct_broker" | "trusted_host" | "confined_wasm") | None => {
                                }
                                Some(_) => {
                                    let _ = guard.transition(key, EffectDisposition::Denied);
                                    report.queries_denied += 1;
                                    guard.deliver_denied_or_retire(
                                        &bundle.manifest,
                                        runtime_profile,
                                        &req.resource_admission,
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        "unsupported capability trust mode denied",
                                        &mut replay_steps,
                                        &mut emitted_replay_bytes,
                                        &mut report,
                                        &mut sync_chunks,
                                        &mut pending_effects,
                                    )?;
                                    continue;
                                }
                            }

                            if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                let _ = guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            if route.ndjson || route.stream_limits.is_some() {
                                let _ = guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            let binding_opt = resolve_binding_name(
                                &bundle.manifest,
                                route,
                                approved_cap,
                                &operation,
                            );
                            let binding_name = binding_opt.unwrap_or(operation.as_str()).to_owned();

                            let admission_req = SsrResourceAdmissionRequest {
                                operation: operation.clone(),
                                binding: binding_name.clone(),
                                route_response_bytes: route_response_limit(route),
                                current_replay_bytes: emitted_replay_bytes,
                                active_queries: guard.pending_count(),
                            };
                            if !req.resource_admission.admits_operation(&admission_req) {
                                let _ = guard.transition(key, EffectDisposition::Deferred);
                                report.queries_deferred += 1;
                                continue;
                            }

                            match approved_trust {
                                Some("trusted_host") => {
                                    let Some(capability) =
                                        req.capabilities.as_ref().and_then(|reg| {
                                            reg.lookup_trusted_for_contract(
                                                approved_cap,
                                                route,
                                                &operation,
                                            )
                                        })
                                    else {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
                                        report.queries_deferred += 1;
                                        continue;
                                    };
                                    if guard.remaining_budget().is_none() {
                                        let _ = guard.transition(key, EffectDisposition::TimedOut);
                                        report.queries_timed_out += 1;
                                        continue;
                                    }
                                    if guard.pending_count() >= MAX_SSR_REPLAY_STEPS {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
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
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied trusted_host capability call",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
                                        continue;
                                    };
                                    let actor_name = resolve_actor_name(
                                        bundle,
                                        actor_idx,
                                        &operation,
                                        approved_cap,
                                    );
                                    let work = QueryWork::TrustedHost {
                                        capability,
                                        operation: operation.clone(),
                                        binding: binding_name,
                                        export_id: route.export.clone(),
                                        source_digest: approved_cap
                                            .and_then(|c| c.source_digest.clone()),
                                        binding_digest: approved_cap
                                            .and_then(|c| c.binding_digest.clone()),
                                        plan_digest: route.plan_digest.clone(),
                                        actor_name,
                                        arg_json: body_json.clone(),
                                        route: route.clone(),
                                        origins: bundle.manifest.origins.clone(),
                                        host: req.host.clone(),
                                        credential_mode: req.credential_mode.clone(),
                                        resource_admission: req.resource_admission.clone(),
                                        cancel_flag: Arc::clone(&cancel_flag),
                                    };
                                    if !guard.queue_query(OptionBQueuedQuery {
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        max_response_bytes: route_response_limit(route),
                                        opened,
                                        work,
                                    }) {
                                        report.queries_denied += 1;
                                        continue;
                                    }
                                }
                                Some("confined_wasm") => {
                                    let Some(factory) = req
                                        .capabilities
                                        .as_ref()
                                        .and_then(|reg| reg.lookup_wasm(binding_opt, &operation))
                                    else {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
                                        report.queries_deferred += 1;
                                        continue;
                                    };
                                    let Some(cap_entry) = approved_cap else {
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                    &bundle.manifest,
                                    runtime_profile,
                                    &req.resource_admission,
                                    owner_idx,
                                    effect_id,
                                    operation,
                                    body_json,
                                    "missing approved manifest capability entry for confined_wasm",
                                    &mut replay_steps,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                    &mut sync_chunks,
                                    &mut pending_effects,
                                )?;
                                        continue;
                                    };
                                    if let Err(pin_err) =
                                        validate_wasm_cap_pins(cap_entry, factory.as_ref())
                                    {
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            &pin_err,
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
                                        continue;
                                    }
                                    if guard.remaining_budget().is_none() {
                                        let _ = guard.transition(key, EffectDisposition::TimedOut);
                                        report.queries_timed_out += 1;
                                        continue;
                                    }
                                    if guard.pending_count() >= MAX_SSR_REPLAY_STEPS {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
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
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied confined_wasm capability call",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
                                        continue;
                                    };
                                    let work = QueryWork::ConfinedWasm {
                                        factory,
                                        operation: operation.clone(),
                                        binding: binding_name,
                                        arg_json: body_json.clone(),
                                        route: route.clone(),
                                        origins: bundle.manifest.origins.clone(),
                                        host: req.host.clone(),
                                        credential_mode: req.credential_mode.clone(),
                                        resource_admission: req.resource_admission.clone(),
                                    };
                                    if !guard.queue_query(OptionBQueuedQuery {
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        max_response_bytes: route_response_limit(route),
                                        opened,
                                        work,
                                    }) {
                                        report.queries_denied += 1;
                                        continue;
                                    }
                                }
                                Some("direct_broker") | None => {
                                    if route.local_only {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
                                        report.queries_deferred += 1;
                                        continue;
                                    }
                                    if route.credential_headers.is_empty()
                                        && transport.defers_all_queries()
                                    {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
                                        report.queries_deferred += 1;
                                        continue;
                                    }
                                    if guard.remaining_budget().is_none() {
                                        let _ = guard.transition(key, EffectDisposition::TimedOut);
                                        report.queries_timed_out += 1;
                                        continue;
                                    }
                                    if guard.pending_count() >= MAX_SSR_REPLAY_STEPS {
                                        let _ = guard.transition(key, EffectDisposition::Deferred);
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
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied query open_call",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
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
                                        Err((err_code, err_msg)) => {
                                            let _ = guard.broker_sess.cancel(&opened);
                                            if err_code == "denied" {
                                                let _ = guard
                                                    .transition(key, EffectDisposition::Denied);
                                                report.queries_denied += 1;
                                            } else {
                                                let _ = guard
                                                    .transition(key, EffectDisposition::Failed);
                                                report.queries_failed += 1;
                                            }
                                            guard.deliver_error_or_retire(
                                                &bundle.manifest,
                                                runtime_profile,
                                                &req.resource_admission,
                                                owner_idx,
                                                effect_id,
                                                operation,
                                                body_json,
                                                err_code,
                                                &err_msg,
                                                &mut replay_steps,
                                                &mut emitted_replay_bytes,
                                                &mut report,
                                                &mut sync_chunks,
                                                &mut pending_effects,
                                            )?;
                                            continue;
                                        }
                                    };
                                    if !guard.broker_sess.issue(&opened, built.wire_req)? {
                                        let _ = guard.broker_sess.cancel(&opened);
                                        let _ = guard.transition(key, EffectDisposition::Denied);
                                        report.queries_denied += 1;
                                        guard.deliver_denied_or_retire(
                                            &bundle.manifest,
                                            runtime_profile,
                                            &req.resource_admission,
                                            owner_idx,
                                            effect_id,
                                            operation,
                                            body_json,
                                            "broker denied query issue",
                                            &mut replay_steps,
                                            &mut emitted_replay_bytes,
                                            &mut report,
                                            &mut sync_chunks,
                                            &mut pending_effects,
                                        )?;
                                        continue;
                                    }
                                    let is_neutral = route.transport.as_deref() == Some("neutral");
                                    let work = if is_neutral {
                                        QueryWork::DirectNeutral {
                                            query_req: built.query_req,
                                            operation: operation.clone(),
                                            binding: binding_name,
                                            credential_mode: req.credential_mode.clone(),
                                            resource_admission: req.resource_admission.clone(),
                                        }
                                    } else {
                                        QueryWork::DirectLegacy {
                                            query_req: built.query_req,
                                            operation: operation.clone(),
                                            binding: binding_name,
                                            credential_mode: req.credential_mode.clone(),
                                            resource_admission: req.resource_admission.clone(),
                                        }
                                    };
                                    if !guard.queue_query(OptionBQueuedQuery {
                                        owner_idx,
                                        effect_id,
                                        operation,
                                        body_json,
                                        max_response_bytes: route_response_limit(route),
                                        opened,
                                        work,
                                    }) {
                                        report.queries_denied += 1;
                                        continue;
                                    }
                                }
                                Some(_) => unreachable!(),
                            }
                        }
                    }
                }
            }
        }

        // Flush any synchronous host-op or B06 relay HTML swap chunks immediately.
        if !sync_chunks.is_empty() {
            flush_swap_only_chunk(
                writer,
                &bundle.manifest,
                &req.dom_prefix,
                &sync_chunks,
                &mut report,
            )?;
        }

        if replay_steps >= MAX_SSR_REPLAY_STEPS {
            cancel_flag.store(true, Ordering::Release);
            report.queries_cancelled += guard.cancel_all_pending(EffectDisposition::Cancelled);
            break;
        }

        // Dispatch queued broker-approved queries up to concurrency caps.
        while guard.in_flight.len() < MAX_CONCURRENT_SSR_QUERIES {
            let Some(q) = guard.queued_queries.pop_front() else {
                break;
            };
            let key = (q.owner_idx, q.effect_id);
            if guard.pool.faulted.get(q.owner_idx).copied().unwrap_or(true) {
                let _ = guard.broker_sess.cancel(&q.opened);
                let _ = guard.transition(key, EffectDisposition::Cancelled);
                report.queries_cancelled += 1;
                continue;
            }
            let Some(rem) = guard.remaining_budget() else {
                let _ = guard.broker_sess.cancel(&q.opened);
                let _ = guard.transition(key, EffectDisposition::TimedOut);
                report.queries_timed_out += 1;
                continue;
            };
            let Some(permit) = WorkerPermit::try_acquire(Arc::clone(&request_active_workers))
            else {
                guard.queued_queries.push_front(q);
                break;
            };
            if !guard.transition(key, EffectDisposition::InFlight) {
                let _ = guard.broker_sess.cancel(&q.opened);
                continue;
            }
            let dispatch_id = guard.next_dispatch_id;
            guard.next_dispatch_id = guard.next_dispatch_id.wrapping_add(1);
            let effect_id = q.effect_id;
            let (worker_dur, dispatch_deadline_ms) =
                clamp_remaining_budget(rem, q.work.route_deadline_ms());
            let worker_deadline = Instant::now()
                .checked_add(worker_dur)
                .map_or(guard.deadline, |d| d.min(guard.deadline));
            let raw_response_budget_enforced = q.work.enforces_raw_response_budget();
            let work = q.work;
            let tx_worker = tx.clone();
            let transport_worker = Arc::clone(&transport);
            match thread::Builder::new()
                .name("wodget-ssr-query".to_owned())
                .spawn(move || {
                    let outcome = {
                        let _permit = permit;
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            execute_query_work(
                                dispatch_id,
                                effect_id,
                                work,
                                transport_worker.as_ref(),
                                &tx_worker,
                                worker_deadline,
                                worker_dur,
                                dispatch_deadline_ms,
                            )
                        })) {
                            Ok(outcome) => outcome,
                            Err(_) => WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error {
                                code: "unavailable".to_owned(),
                                message: "SSR capability worker panicked".to_owned(),
                            }),
                        }
                    };
                    let _ = tx_worker.send(WorkerMsg::Completed {
                        dispatch_id,
                        outcome,
                    });
                }) {
                Ok(_) => {
                    guard.in_flight.insert(
                        dispatch_id,
                        OptionBInFlightQuery {
                            owner_idx: q.owner_idx,
                            effect_id,
                            operation: q.operation,
                            body_json: q.body_json,
                            max_response_bytes: q.max_response_bytes,
                            raw_response_budget_enforced,
                            deadline: worker_deadline,
                            opened: q.opened,
                        },
                    );
                    report.queries_dispatched += 1;
                    report.max_observed_concurrency =
                        report.max_observed_concurrency.max(guard.in_flight.len());
                }
                Err(_) => {
                    let _ = guard.broker_sess.cancel(&q.opened);
                    let _ = guard.transition(key, EffectDisposition::Deferred);
                    report.queries_deferred += 1;
                }
            }
        }

        report.queries_timed_out += guard.expire_overdue_in_flight(Instant::now());

        if guard.in_flight.is_empty() {
            if !pending_effects.is_empty() {
                continue;
            }
            let expired = guard.remaining_budget().is_none();
            while let Some(q) = guard.queued_queries.pop_front() {
                let _ = guard.broker_sess.cancel(&q.opened);
                if expired {
                    let _ =
                        guard.transition((q.owner_idx, q.effect_id), EffectDisposition::TimedOut);
                    report.queries_timed_out += 1;
                } else {
                    let _ =
                        guard.transition((q.owner_idx, q.effect_id), EffectDisposition::Deferred);
                    report.queries_deferred += 1;
                }
            }
            break;
        }

        let Some(wait_dur) = guard.next_wait_duration(Instant::now()) else {
            cancel_flag.store(true, Ordering::Release);
            report.queries_timed_out += guard.cancel_all_pending(EffectDisposition::TimedOut);
            break;
        };

        match rx.recv_timeout(wait_dur) {
            Ok(WorkerMsg::BrokerIssue {
                dispatch_id,
                wire_req,
                reply,
            }) => {
                let now = Instant::now();
                if !context_valid() {
                    let _ = reply.send(Err("EFFECT_CANCELLED".to_owned()));
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                if guard.remaining_budget().is_none() {
                    let _ = reply.send(Err("EFFECT_CANCELLED".to_owned()));
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_timed_out +=
                        guard.cancel_all_pending(EffectDisposition::TimedOut);
                    break;
                }
                report.queries_timed_out += guard.expire_overdue_in_flight(now);
                let resp = match guard.in_flight.get(&dispatch_id) {
                    Some(entry) => guard
                        .broker_sess
                        .issue(&entry.opened, wire_req)
                        .map_err(|e| e.to_string()),
                    None => Err("EFFECT_CANCELLED".to_owned()),
                };
                let _ = reply.send(resp);
                continue;
            }
            Ok(WorkerMsg::Completed {
                dispatch_id,
                outcome,
            }) => {
                let now = Instant::now();
                if !context_valid() {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                if guard.remaining_budget().is_none() {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_timed_out +=
                        guard.cancel_all_pending(EffectDisposition::TimedOut);
                    break;
                }
                report.queries_timed_out += guard.expire_overdue_in_flight(now);
                let Some(entry) = guard.in_flight.remove(&dispatch_id) else {
                    continue;
                };
                let owner_idx = entry.owner_idx;
                let effect_id = entry.effect_id;
                let key = (owner_idx, effect_id);
                if guard.pool.faulted.get(owner_idx).copied().unwrap_or(true) {
                    let _ = guard.broker_sess.cancel(&entry.opened);
                    let _ = guard.transition(key, EffectDisposition::Cancelled);
                    report.queries_cancelled += 1;
                    continue;
                }
                if replay_steps >= MAX_SSR_REPLAY_STEPS {
                    let _ = guard.broker_sess.cancel(&entry.opened);
                    let _ = guard.transition(key, EffectDisposition::Cancelled);
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled += 1;
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
                match outcome {
                    WorkerQueryOutcome::TimedOut => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(key, EffectDisposition::TimedOut);
                        report.queries_timed_out += 1;
                    }
                    WorkerQueryOutcome::Cancelled => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(key, EffectDisposition::Cancelled);
                        report.queries_cancelled += 1;
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Defer) => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        let _ = guard.transition(key, EffectDisposition::Deferred);
                        report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                        report.queries_deferred += 1;
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::OkJson(json_payload)) => {
                        if !entry.raw_response_budget_enforced
                            && let Some(limit) = entry.max_response_bytes
                            && json_payload.len() > limit
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                json_payload.len(),
                                limit
                            );
                            let has_existing_entries =
                                !guard.pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
                                &req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                owner_idx as u32,
                                entry.operation,
                                entry.body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
                            let (erc, eout) =
                                guard.pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = guard.transition(key, EffectDisposition::Completed);
                                guard.pool.record_replay_entry(
                                    owner_idx,
                                    replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                flush_swap_only_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )?;
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        let replay = ReplayEntry {
                            effect_id,
                            actor: owner_idx as u32,
                            op: entry.operation,
                            body: entry.body_json,
                            kind: "ok",
                            variant: None,
                            payload: Some(json_payload),
                            code: None,
                            message: None,
                        };
                        let exact_replay_bytes = guard.pool.per_actor_entry_delta_bytes(
                            owner_idx,
                            &replay,
                            ReplayAccountingMode::StreamingScripts,
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                            || req
                                .resource_admission
                                .response_exceeds_ssr_limit(raw_payload.len())
                            || req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(key, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        if !guard.broker_sess.complete_return(&entry.opened)? {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(key, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            guard.deliver_denied_or_retire(
                                &bundle.manifest,
                                runtime_profile,
                                &req.resource_admission,
                                owner_idx,
                                effect_id,
                                replay.op,
                                replay.body,
                                "broker denied query return",
                                &mut replay_steps,
                                &mut emitted_replay_bytes,
                                &mut report,
                                &mut denied_chunks,
                                &mut pending_effects,
                            )?;
                            flush_swap_only_chunk(
                                writer,
                                &bundle.manifest,
                                &req.dom_prefix,
                                &denied_chunks,
                                &mut report,
                            )?;
                            continue;
                        }
                        let encoded = encode_deliver_response(effect_id, raw_payload);
                        let (rc, out) = guard.pool.actors[owner_idx].deliver_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            validate_actor_chunks_attribution(
                                &bundle.manifest,
                                owner_idx,
                                &frame.chunks,
                            )?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = guard.transition(key, EffectDisposition::Completed);
                            guard.pool.record_replay_entry(
                                owner_idx,
                                replay,
                                ReplayAccountingMode::StreamingScripts,
                                &mut emitted_replay_bytes,
                                &mut report,
                            )?;
                            flush_swap_only_chunk(
                                writer,
                                &bundle.manifest,
                                &req.dom_prefix,
                                &frame.chunks,
                                &mut report,
                            )?;
                            for eff in frame.effects {
                                pending_effects.push_back(owner_idx, eff);
                            }
                        } else if rc != ERR_RUNTIME {
                            if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            }
                            let err_msg = format!("actor_deliver_response failed (rc={rc})");
                            let has_existing_entries =
                                !guard.pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((err_replay, delivered_msg)) = admit_per_actor_error_replay(
                                &req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                owner_idx as u32,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
                            let (erc, eout) =
                                guard.pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = guard.transition(key, EffectDisposition::Completed);
                                guard.pool.record_replay_entry(
                                    owner_idx,
                                    err_replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                flush_swap_only_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )?;
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if guard.transition(key, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Tagged { variant, raw_json }) => {
                        if !entry.raw_response_budget_enforced
                            && let Some(limit) = entry.max_response_bytes
                            && raw_json.len() > limit
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            }
                            let err_msg = format!(
                                "RESPONSE_BUDGET_EXCEEDED: response ({} bytes) exceeded {} bytes",
                                raw_json.len(),
                                limit
                            );
                            let has_existing_entries =
                                !guard.pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
                                &req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                owner_idx as u32,
                                entry.operation,
                                entry.body_json,
                                "budget".to_owned(),
                                err_msg,
                            )?
                            else {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "budget", &delivered_msg);
                            let (erc, eout) =
                                guard.pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode budget-error WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = guard.transition(key, EffectDisposition::Completed);
                                guard.pool.record_replay_entry(
                                    owner_idx,
                                    replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                flush_swap_only_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )?;
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                            continue;
                        }
                        let replay = ReplayEntry {
                            effect_id,
                            actor: owner_idx as u32,
                            op: entry.operation,
                            body: entry.body_json,
                            kind: "tagged",
                            variant: Some(variant),
                            payload: Some(raw_json),
                            code: None,
                            message: None,
                        };
                        let exact_replay_bytes = guard.pool.per_actor_entry_delta_bytes(
                            owner_idx,
                            &replay,
                            ReplayAccountingMode::StreamingScripts,
                        )?;
                        let raw_payload = replay.payload.as_deref().unwrap_or("");
                        if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                            || req
                                .resource_admission
                                .response_exceeds_ssr_limit(raw_payload.len())
                            || req
                                .resource_admission
                                .replay_would_exceed_limit(emitted_replay_bytes, exact_replay_bytes)
                        {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(key, EffectDisposition::Deferred);
                            report.queries_dispatched = report.queries_dispatched.saturating_sub(1);
                            report.queries_deferred += 1;
                            continue;
                        }
                        if !guard.broker_sess.complete_return(&entry.opened)? {
                            let _ = guard.broker_sess.cancel(&entry.opened);
                            let _ = guard.transition(key, EffectDisposition::Denied);
                            report.queries_denied += 1;
                            let mut denied_chunks = Vec::new();
                            guard.deliver_denied_or_retire(
                                &bundle.manifest,
                                runtime_profile,
                                &req.resource_admission,
                                owner_idx,
                                effect_id,
                                replay.op,
                                replay.body,
                                "broker denied tagged query return",
                                &mut replay_steps,
                                &mut emitted_replay_bytes,
                                &mut report,
                                &mut denied_chunks,
                                &mut pending_effects,
                            )?;
                            flush_swap_only_chunk(
                                writer,
                                &bundle.manifest,
                                &req.dom_prefix,
                                &denied_chunks,
                                &mut report,
                            )?;
                            continue;
                        }
                        let encoded = encode_deliver_tagged_response(
                            effect_id,
                            replay.variant.as_deref().unwrap_or(""),
                            raw_payload,
                        );
                        let (rc, out) =
                            guard.pool.actors[owner_idx].deliver_tagged_response(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode tagged-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            validate_actor_chunks_attribution(
                                &bundle.manifest,
                                owner_idx,
                                &frame.chunks,
                            )?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            let _ = guard.transition(key, EffectDisposition::Completed);
                            guard.pool.record_replay_entry(
                                owner_idx,
                                replay,
                                ReplayAccountingMode::StreamingScripts,
                                &mut emitted_replay_bytes,
                                &mut report,
                            )?;
                            flush_swap_only_chunk(
                                writer,
                                &bundle.manifest,
                                &req.dom_prefix,
                                &frame.chunks,
                                &mut report,
                            )?;
                            for eff in frame.effects {
                                pending_effects.push_back(owner_idx, eff);
                            }
                        } else if rc != ERR_RUNTIME {
                            if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            }
                            let err_msg = format!("actor_deliver_tagged_response failed (rc={rc})");
                            let has_existing_entries =
                                !guard.pool.per_actor_replay[owner_idx].entries.is_empty();
                            let Some((err_replay, delivered_msg)) = admit_per_actor_error_replay(
                                &req.resource_admission,
                                has_existing_entries,
                                emitted_replay_bytes,
                                effect_id,
                                owner_idx as u32,
                                replay.op,
                                replay.body,
                                "protocol".to_owned(),
                                err_msg,
                            )?
                            else {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                                continue;
                            };
                            let err_bytes =
                                encode_deliver_error(effect_id, "protocol", &delivered_msg);
                            let (erc, eout) =
                                guard.pool.actors[owner_idx].deliver_error(&err_bytes);
                            if erc == 0 {
                                let frame = decode_ssr_frame_with_profile(&eout, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode protocol-error WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                report.queries_completed += 1;
                                report.queries_failed += 1;
                                let _ = guard.transition(key, EffectDisposition::Completed);
                                guard.pool.record_replay_entry(
                                    owner_idx,
                                    err_replay,
                                    ReplayAccountingMode::StreamingScripts,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                flush_swap_only_chunk(
                                    writer,
                                    &bundle.manifest,
                                    &req.dom_prefix,
                                    &frame.chunks,
                                    &mut report,
                                )?;
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            } else if guard.transition(key, EffectDisposition::Failed) {
                                report.queries_failed += 1;
                            }
                        } else if guard.transition(key, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                    WorkerQueryOutcome::Outcome(SsrQueryOutcome::Error { code, message }) => {
                        let _ = guard.broker_sess.cancel(&entry.opened);
                        if !guard.pool.can_admit_actor_steps(owner_idx, 1, replay_steps) {
                            if is_non_deferrable_error_code(&code) {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                            } else {
                                let _ = guard.transition(key, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                            }
                            continue;
                        }
                        let has_existing_entries =
                            !guard.pool.per_actor_replay[owner_idx].entries.is_empty();
                        let Some((replay, delivered_msg)) = admit_per_actor_error_replay(
                            &req.resource_admission,
                            has_existing_entries,
                            emitted_replay_bytes,
                            effect_id,
                            owner_idx as u32,
                            entry.operation,
                            entry.body_json,
                            code.clone(),
                            message,
                        )?
                        else {
                            if is_non_deferrable_error_code(&code) {
                                report.queries_cancelled +=
                                    guard.retire_actor_and_cancel(owner_idx);
                            } else {
                                let _ = guard.transition(key, EffectDisposition::Deferred);
                                report.queries_dispatched =
                                    report.queries_dispatched.saturating_sub(1);
                                report.queries_deferred += 1;
                            }
                            continue;
                        };
                        let encoded = encode_deliver_error(effect_id, &code, &delivered_msg);
                        let (rc, out) = guard.pool.actors[owner_idx].deliver_error(&encoded);
                        if rc == 0 {
                            let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                .map_err(|decode_rc| {
                                    io::Error::other(format!(
                                        "decode error-delivery WSRM frame failed with rc={decode_rc}"
                                    ))
                                })?;
                            validate_actor_chunks_attribution(
                                &bundle.manifest,
                                owner_idx,
                                &frame.chunks,
                            )?;
                            replay_steps += 1;
                            report.queries_completed += 1;
                            report.queries_failed += 1;
                            let _ = guard.transition(key, EffectDisposition::Completed);
                            guard.pool.record_replay_entry(
                                owner_idx,
                                replay,
                                ReplayAccountingMode::StreamingScripts,
                                &mut emitted_replay_bytes,
                                &mut report,
                            )?;
                            flush_swap_only_chunk(
                                writer,
                                &bundle.manifest,
                                &req.dom_prefix,
                                &frame.chunks,
                                &mut report,
                            )?;
                            for eff in frame.effects {
                                pending_effects.push_back(owner_idx, eff);
                            }
                        } else if guard.transition(key, EffectDisposition::Failed) {
                            report.queries_failed += 1;
                        }
                    }
                }
                if replay_steps >= MAX_SSR_REPLAY_STEPS {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_cancelled +=
                        guard.cancel_all_pending(EffectDisposition::Cancelled);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                report.queries_timed_out += guard.expire_overdue_in_flight(Instant::now());
                if guard.remaining_budget().is_none() {
                    cancel_flag.store(true, Ordering::Release);
                    report.queries_timed_out +=
                        guard.cancel_all_pending(EffectDisposition::TimedOut);
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                cancel_flag.store(true, Ordering::Release);
                report.queries_timed_out += guard.cancel_all_pending(EffectDisposition::TimedOut);
                break;
            }
        }
    }

    // 6. Emit Per-Actor Boundary Replay Scripts (`P4` + `FM-08`) + Final Chunk, then dispose.
    let replay_scripts =
        format_per_actor_replay_scripts(&req.dom_prefix, &guard.pool.per_actor_replay)?;
    debug_assert_eq!(
        replay_scripts.len(),
        emitted_replay_bytes,
        "Option B sync replay byte accounting must match exact serialized HTML byte-for-byte"
    );
    debug_assert!(
        req.resource_admission
            .max_ssr_replay_bytes
            .is_none_or(|lim| replay_scripts.len() <= lim),
        "Option B sync emitted replay bytes ({}) must not exceed max_ssr_replay_bytes ({:?})",
        replay_scripts.len(),
        req.resource_admission.max_ssr_replay_bytes
    );
    let final_tail = format_final_chunk(bundle, &resolved_page);
    let mut final_html = String::with_capacity(replay_scripts.len() + final_tail.len());
    final_html.push_str(&replay_scripts);
    final_html.push_str(&final_tail);
    writer.write_all(final_html.as_bytes())?;
    writer.flush()?;
    report.chunks_flushed += 1;
    report.chunks_streamed += 1;
    report.total_output_bytes = report.total_output_bytes.saturating_add(final_html.len());

    cancel_flag.store(true, Ordering::Release);
    guard.dispose_all();
    report.total_render_us = render_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    Ok(report)
}

/// Output of build-time static prerendering for a single route via
/// [`prerender_route`]. Contains final route-resolved actor HTML ready to place
/// directly inside `<main id="app" data-wodget-ssr="true" data-wodget-dom-prefix="...">`
/// and optional replay JSON for in-place WASM hydration.
///
/// For legacy Option A single-VM bundles, replay entries are placed in
/// [`Self::replay_json`] and [`Self::per_actor_replay_json`] is empty.
/// For Option B per-actor isolated bundles, [`Self::replay_json`] is always
/// `None` so private per-actor replays never mix into a single flat script;
/// instead, [`Self::per_actor_replay_json`] maps each `actor_idx` with
/// non-empty replay entries or `store_revisions` to its HTML-script-escaped
/// `PerActorReplayEnvelope` JSON (identical to [`stream_page`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrerenderedPage {
    pub dom_prefix: String,
    pub root_html: String,
    pub replay_json: Option<String>,
    pub per_actor_replay_json: BTreeMap<usize, String>,
}

fn fold_prerendered_root_html(
    manifest: &WasmManifest,
    slot_order: &[String],
    slots: &BTreeMap<String, SsrChunk>,
) -> String {
    let mut root_html = String::new();
    let slot_compartments = surface_compartment_map(manifest);
    if !manifest.layout_tree.is_empty() {
        let chunks_by_slot: BTreeMap<&str, &SsrChunk> =
            slots.iter().map(|(k, v)| (k.as_str(), v)).collect();
        write_layout_tree_with_chunks(
            &manifest.layout_tree,
            &chunks_by_slot,
            &slot_compartments,
            &mut root_html,
        );
    } else if !manifest.surfaces.is_empty() {
        let mut emitted: BTreeSet<&str> = BTreeSet::new();
        for surf in &manifest.surfaces {
            emitted.insert(surf.slot_id.as_str());
            root_html.push_str("<div data-wodget-slot=\"");
            root_html.push_str(&escape_attr(&surf.slot_id));
            root_html.push('"');
            if let Some(&actor_name) = slot_compartments.get(surf.slot_id.as_str()) {
                root_html.push_str(" data-compartment=\"");
                root_html.push_str(&escape_attr(actor_name));
                root_html.push('"');
            }
            root_html.push('>');
            if let Some(chunk) = slots.get(&surf.slot_id) {
                root_html.push_str(&chunk.html);
            }
            root_html.push_str("</div>");
        }
        for slot_id in slot_order {
            if emitted.contains(slot_id.as_str()) {
                continue;
            }
            if let Some(chunk) = slots.get(slot_id) {
                root_html.push_str("<div data-actor-root=\"");
                root_html.push_str(&escape_attr(&chunk.actor_name));
                root_html.push_str("\" data-wodget-slot=\"");
                root_html.push_str(&escape_attr(&chunk.slot_id));
                root_html.push_str("\">");
                root_html.push_str(&chunk.html);
                root_html.push_str("</div>");
            }
        }
    } else {
        for slot_id in slot_order {
            if let Some(chunk) = slots.get(slot_id) {
                root_html.push_str("<div data-actor-root=\"");
                root_html.push_str(&escape_attr(&chunk.actor_name));
                root_html.push_str("\" data-wodget-slot=\"");
                root_html.push_str(&escape_attr(&chunk.slot_id));
                root_html.push_str("\">");
                root_html.push_str(&chunk.html);
                root_html.push_str("</div>");
            }
        }
    }
    root_html
}

fn prerender_route_option_b(bundle: &SsrBundle, req: &SsrRequest) -> io::Result<PrerenderedPage> {
    let resolved_page = req
        .page_options
        .resolve(&bundle.manifest.base_path, &bundle.manifest.origins)?;
    let _resolved_csp = resolve_page_csp(bundle, &resolved_page)?;

    // 1. Initialize unified BrokerEngine (`broker_init` + `broker_check_plan` + `Enter` + `init_relays`),
    //    failing closed on uncovered `AI-06` relay tables before mounting any actor.
    let mut broker = crate::engine::InProcessBrokerEngine::new();
    let mut broker_sess = BrokerSession::initialize(&mut broker, bundle)?;
    if let Some(relay_bytes) = pre_encode_broker_relays(bundle)? {
        broker_sess.init_relays(&relay_bytes)?;
    } else if bundle.manifest.actor_isolation == Some(ActorIsolationMode::PerActor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.relays",
        ));
    }

    // 2. Instantiate isolated per-actor engines (`aInst[0..N-1]`) verifying per-actor WIR digests
    //    and single-actor slice identity binding before mounting any actor.
    let mut pool = OptionBActorPool::instantiate(bundle, &resolved_page, &req.dom_prefix, None)?;

    // 3. Mount all actors in order `0..N-1` with physical chunk attribution checks.
    let runtime_profile = match bundle.manifest.value_profile {
        ValueProfile::Complete => RuntimeValueProfile::Complete,
        ValueProfile::Bounded => RuntimeValueProfile::Bounded,
    };
    let (initial_chunks, mut pending_effects) =
        pool.mount_all_ssr(&bundle.manifest, runtime_profile)?;

    let mut slot_order: Vec<String> = Vec::new();
    let mut slots: BTreeMap<String, SsrChunk> = BTreeMap::new();
    for chunk in initial_chunks {
        if !slots.contains_key(&chunk.slot_id) {
            slot_order.push(chunk.slot_id.clone());
        }
        slots.insert(chunk.slot_id.clone(), chunk);
    }

    // 4. Synchronously resolve authorized `history_watch` host-ops and broker-admitted
    //    atomic `B06` store-write transactions under `MAX_ACTOR_REPLAY_STEPS`,
    //    `MAX_SSR_REPLAY_STEPS`, and exact sparse `max_ssr_replay_bytes` (never
    //    charging omitted empty actor envelopes).
    let mut replay_steps: usize = 0;
    let mut emitted_replay_bytes: usize = 0;
    let mut report = SsrStreamReport::default();
    let mut sync_chunks: Vec<SsrChunk> = Vec::new();

    if !pending_effects.is_empty() {
        pool.begin_relay_drain(&mut broker_sess);
    }

    while let Some(popped) = pending_effects.pop_next() {
        match popped {
            PoppedPendingEffect::B06Transaction {
                writer_idx,
                tx_id,
                writes,
            } => {
                if pool.faulted.get(writer_idx).copied().unwrap_or(true) {
                    continue;
                }
                pool.pump_b06_store_write_batch(
                    &bundle.manifest,
                    runtime_profile,
                    &req.resource_admission,
                    ReplayAccountingMode::PrerenderSparseJson,
                    writer_idx,
                    tx_id,
                    writes,
                    &mut broker_sess,
                    |_| {},
                    &mut replay_steps,
                    &mut emitted_replay_bytes,
                    &mut report,
                    &mut sync_chunks,
                    &mut pending_effects,
                )?;
                for chunk in sync_chunks.drain(..) {
                    if !slots.contains_key(&chunk.slot_id) {
                        slot_order.push(chunk.slot_id.clone());
                    }
                    slots.insert(chunk.slot_id.clone(), chunk);
                }
            }
            PoppedPendingEffect::Other { owner_idx, effect } => {
                if pool.faulted.get(owner_idx).copied().unwrap_or(true) {
                    continue;
                }
                let actor_idx = owner_idx as u32;
                match effect {
                    EffectIntent::Fetch {
                        effect_id,
                        actor_idx: _,
                        op_kind,
                        operation,
                        body_json,
                    } => {
                        if replay_steps >= MAX_SSR_REPLAY_STEPS {
                            break;
                        }
                        let Some(host_op) = bundle.manifest.host_ops.get(&operation) else {
                            continue;
                        };
                        if host_op.adapter == "history_watch"
                            && matches!(op_kind, OP_STREAM | OP_QUERY)
                            && is_actor_host_op_authorized(bundle, actor_idx, &operation)
                        {
                            let cfg = host_op
                                .configuration
                                .clone()
                                .unwrap_or_else(|| JsonValue::Object(JsonMap::new()));
                            let route_val = parse_route_url(
                                &resolved_page.application_base,
                                &cfg,
                                &req.path,
                                &req.query,
                            );
                            let payload_str = route_val.to_string();
                            let replay = ReplayEntry {
                                effect_id,
                                actor: actor_idx,
                                op: operation,
                                body: body_json,
                                kind: "ok",
                                variant: None,
                                payload: Some(payload_str),
                                code: None,
                                message: None,
                            };
                            let exact_delta = pool.per_actor_entry_delta_bytes(
                                owner_idx,
                                &replay,
                                ReplayAccountingMode::PrerenderSparseJson,
                            )?;
                            if !pool.can_admit_actor_steps(owner_idx, 1, replay_steps)
                                || req
                                    .resource_admission
                                    .replay_would_exceed_limit(emitted_replay_bytes, exact_delta)
                            {
                                continue;
                            }
                            let encoded = encode_deliver_response(
                                effect_id,
                                replay.payload.as_deref().unwrap_or(""),
                            );
                            let (rc, out) = pool.actors[owner_idx].deliver_response(&encoded);
                            if rc == 0 {
                                let frame = decode_ssr_frame_with_profile(&out, runtime_profile)
                                    .map_err(|decode_rc| {
                                        io::Error::other(format!(
                                            "decode prerender host-op WSRM frame failed with rc={decode_rc}"
                                        ))
                                    })?;
                                validate_actor_chunks_attribution(
                                    &bundle.manifest,
                                    owner_idx,
                                    &frame.chunks,
                                )?;
                                replay_steps += 1;
                                for chunk in frame.chunks {
                                    if !slots.contains_key(&chunk.slot_id) {
                                        slot_order.push(chunk.slot_id.clone());
                                    }
                                    slots.insert(chunk.slot_id.clone(), chunk);
                                }
                                pool.record_replay_entry(
                                    owner_idx,
                                    replay,
                                    ReplayAccountingMode::PrerenderSparseJson,
                                    &mut emitted_replay_bytes,
                                    &mut report,
                                )?;
                                for eff in frame.effects {
                                    pending_effects.push_back(owner_idx, eff);
                                }
                            }
                        }
                    }
                    EffectIntent::Cancel { .. }
                    | EffectIntent::Timer { .. }
                    | EffectIntent::RelayInvalidate { .. }
                    | EffectIntent::RelayStoreWrite { .. } => {}
                }
            }
        }
    }

    // 5. Serialize strictly isolated per-actor replay envelopes for every actor
    //    with non-empty replay entries, store_updates, or store_revisions.
    let mut per_actor_replay_json: BTreeMap<usize, String> = BTreeMap::new();
    for (actor_idx, st) in pool.per_actor_replay.iter().enumerate() {
        if st.is_empty() {
            continue;
        }
        let envelope = PerActorReplayEnvelope {
            schema_version: 1,
            actor_idx,
            entries: &st.entries,
            store_updates: &st.store_updates,
            store_revisions: &st.store_revisions,
        };
        let mut escaped = String::new();
        {
            let mut jw = HtmlScriptJsonStringWriter::new(&mut escaped);
            serde_json::to_writer(&mut jw, &envelope).map_err(|e| {
                io::Error::other(format!("per-actor replay JSON serialization failed: {e}"))
            })?;
            jw.flush()?;
        }
        per_actor_replay_json.insert(actor_idx, escaped);
    }

    let actual_prerender_replay_bytes: usize =
        per_actor_replay_json.values().map(String::len).sum();
    debug_assert_eq!(
        actual_prerender_replay_bytes, emitted_replay_bytes,
        "Option B prerender sparse replay byte accounting must match exact serialized JSON byte-for-byte"
    );
    debug_assert!(
        req.resource_admission
            .max_ssr_replay_bytes
            .is_none_or(|lim| actual_prerender_replay_bytes <= lim),
        "Option B prerender emitted replay bytes ({actual_prerender_replay_bytes}) must not exceed max_ssr_replay_bytes ({:?})",
        req.resource_admission.max_ssr_replay_bytes
    );

    let _ = broker_sess.dispose();
    pool.dispose_all();

    let root_html = fold_prerendered_root_html(&bundle.manifest, &slot_order, &slots);
    Ok(PrerenderedPage {
        dom_prefix: req.dom_prefix.clone(),
        root_html,
        replay_json: None,
        per_actor_replay_json,
    })
}

/// Renders a single route to final static HTML + replay JSON using the same
/// deterministic Rust actor runtime and `history_watch` host-op resolution as
/// [`stream_page`], folding synchronous route updates directly into the initial
/// actor slot HTML (zero `<template data-wodget-swap>` chunks needed).
///
/// Supports both Option B per-actor isolated bundles (instantiating
/// `OptionBActorPool` + `InProcessBrokerEngine` with `AI-06` relay validation
/// and atomic `B06` store-write pumping, returning isolated per-actor envelopes
/// in [`PrerenderedPage::per_actor_replay_json`] with `replay_json: None`) and
/// legacy Option A single-VM bundles.
///
/// Network queries, mutations, streams, and timers are deferred to the browser.
pub fn prerender_route(bundle: &SsrBundle, req: &SsrRequest) -> io::Result<PrerenderedPage> {
    bundle.validate_ssr_compatible()?;
    validate_manifest_portable_paths(&bundle.manifest)?;
    validate_manifest_layout_and_surfaces(&bundle.manifest)?;
    validate_manifest_actor_modules(&bundle.manifest)?;
    validate_bundle_actor_module_binaries(bundle)?;
    if !is_safe_dom_prefix(&req.dom_prefix) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid SSR dom_prefix {:?}", req.dom_prefix),
        ));
    }
    if is_option_b_per_actor(bundle) {
        return prerender_route_option_b(bundle, req);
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
    let resolved_page = req
        .page_options
        .resolve(&bundle.manifest.base_path, &bundle.manifest.origins)
        .inspect_err(|_| {
            let _ = actor.dispose();
        })?;
    let _resolved_csp = resolve_page_csp(bundle, &resolved_page).inspect_err(|_| {
        let _ = actor.dispose();
    })?;
    let ssr_ctx = build_ssr_context_for_bases(
        &bundle.manifest,
        &resolved_page.application_base,
        &resolved_page.asset_base,
        bundle.has_explicit_grants,
    );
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

    validate_ssr_chunks(&bundle.manifest, &mount_frame.chunks).inspect_err(|_| {
        let _ = actor.dispose();
    })?;
    let mut slot_order: Vec<String> = Vec::new();
    let mut slots: BTreeMap<String, SsrChunk> = BTreeMap::new();
    for chunk in mount_frame.chunks {
        if !slots.contains_key(&chunk.slot_id) {
            slot_order.push(chunk.slot_id.clone());
        }
        slots.insert(chunk.slot_id.clone(), chunk);
    }

    let mut replays: Vec<ReplayEntry> = Vec::new();
    let mut pending_effects: VecDeque<EffectIntent> = mount_frame.effects.into();
    let mut steps: usize = 0;
    let mut emitted_replay_bytes: usize = 0;

    while let Some(effect) = pending_effects.pop_front() {
        if steps >= MAX_ACTOR_REPLAY_STEPS {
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
            && matches!(op_kind, OP_STREAM | OP_QUERY)
            && is_actor_host_op_authorized(bundle, actor_idx, &operation)
        {
            let cfg = host_op
                .configuration
                .clone()
                .unwrap_or_else(|| JsonValue::Object(JsonMap::new()));
            let route_val =
                parse_route_url(&resolved_page.application_base, &cfg, &req.path, &req.query);
            let payload_str = route_val.to_string();
            let replay = ReplayEntry {
                effect_id,
                actor: actor_idx,
                op: operation,
                body: body_json,
                kind: "ok",
                variant: None,
                payload: Some(payload_str),
                code: None,
                message: None,
            };
            let entry_bytes = counted_escaped_json_bytes(&replay)?;
            // First entry opens `[...]` (+2 bytes); subsequent entries add `,` (+1 byte).
            let framing_overhead = if replays.is_empty() { 2usize } else { 1usize };
            let exact_delta = entry_bytes.checked_add(framing_overhead).ok_or_else(|| {
                let _ = actor.dispose();
                io::Error::new(io::ErrorKind::InvalidData, "replay byte count overflow")
            })?;
            if req
                .resource_admission
                .replay_would_exceed_limit(emitted_replay_bytes, exact_delta)
            {
                continue;
            }
            let encoded =
                encode_deliver_response(effect_id, replay.payload.as_deref().unwrap_or(""));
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
                validate_ssr_chunks(&bundle.manifest, &frame.chunks).inspect_err(|_| {
                    let _ = actor.dispose();
                })?;
                for chunk in frame.chunks {
                    if !slots.contains_key(&chunk.slot_id) {
                        slot_order.push(chunk.slot_id.clone());
                    }
                    slots.insert(chunk.slot_id.clone(), chunk);
                }
                emitted_replay_bytes =
                    emitted_replay_bytes
                        .checked_add(exact_delta)
                        .ok_or_else(|| {
                            let _ = actor.dispose();
                            io::Error::new(io::ErrorKind::InvalidData, "replay byte count overflow")
                        })?;
                replays.push(replay);
                pending_effects.extend(frame.effects);
            }
        }
    }

    let _ = actor.dispose();

    let root_html = fold_prerendered_root_html(&bundle.manifest, &slot_order, &slots);

    let replay_json = if replays.is_empty() {
        None
    } else {
        let raw = serde_json::to_string(&replays).map_err(io::Error::other)?;
        Some(escape_json_for_html_script(&raw))
    };
    debug_assert_eq!(
        replay_json.as_ref().map_or(0, String::len),
        emitted_replay_bytes,
        "Option A prerender replay byte accounting must match exact serialized JSON byte-for-byte"
    );

    Ok(PrerenderedPage {
        dom_prefix: req.dom_prefix.clone(),
        root_html,
        replay_json,
        per_actor_replay_json: BTreeMap::new(),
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

#[cfg(test)]
mod fm08_unit_tests {
    use super::*;

    #[test]
    fn effect_disposition_transitions_are_strictly_monotonic() {
        let all = [
            EffectDisposition::Queued,
            EffectDisposition::InFlight,
            EffectDisposition::Completed,
            EffectDisposition::Failed,
            EffectDisposition::Deferred,
            EffectDisposition::TimedOut,
            EffectDisposition::Cancelled,
            EffectDisposition::Denied,
        ];
        // Cannot start directly in InFlight or Completed without Queued.
        for illegal_init in [EffectDisposition::InFlight, EffectDisposition::Completed] {
            let mut m = BTreeMap::new();
            assert!(!transition_effect_disposition(&mut m, 1, illegal_init));
            assert!(m.is_empty());
        }
        // Valid lifecycle: None -> Queued -> InFlight -> Completed, then terminal blocks everything.
        let mut m = BTreeMap::new();
        assert!(transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::Queued
        ));
        assert!(!transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::Queued
        ));
        assert!(!transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::Completed
        ));
        assert!(!transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::Failed
        ));
        assert!(transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::InFlight
        ));
        assert!(!transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::Queued
        ));
        assert!(!transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::InFlight
        ));
        assert!(transition_effect_disposition(
            &mut m,
            7,
            EffectDisposition::Completed
        ));
        for next in all {
            assert!(
                !transition_effect_disposition(&mut m, 7, next),
                "terminal Completed must reject transition to {next:?}"
            );
        }
        // Every terminal disposition rejects every subsequent transition.
        for terminal in [
            EffectDisposition::Completed,
            EffectDisposition::Failed,
            EffectDisposition::Deferred,
            EffectDisposition::TimedOut,
            EffectDisposition::Cancelled,
            EffectDisposition::Denied,
        ] {
            let mut tm = BTreeMap::from([(1u32, terminal)]);
            for next in all {
                assert!(
                    !transition_effect_disposition(&mut tm, 1, next),
                    "terminal {terminal:?} must reject {next:?}"
                );
            }
        }
    }

    #[test]
    fn wire_op_kind_and_replay_error_classification_delegate_to_verified_kernel() {
        assert_eq!(
            classify_wire_op_kind(OP_QUERY),
            Some((SsrOpKind::Query, SsrEffectDecision::AllowQuery))
        );
        assert_eq!(
            classify_wire_op_kind(OP_MUTATION),
            Some((SsrOpKind::Mutation, SsrEffectDecision::Defer))
        );
        assert_eq!(
            classify_wire_op_kind(OP_STREAM),
            Some((SsrOpKind::Stream, SsrEffectDecision::Defer))
        );
        assert_eq!(classify_wire_op_kind(99), None);

        for code in [
            "denied",
            "forbidden",
            "auth_required",
            "budget",
            "protocol",
            "trust",
            "untrusted",
        ] {
            assert!(
                is_non_deferrable_error_code(code),
                "{code} must fail closed and never defer"
            );
        }
        for code in [
            "timeout",
            "timed_out",
            "unavailable",
            "cancelled",
            "not_found",
        ] {
            assert!(
                !is_non_deferrable_error_code(code),
                "{code} must remain deferrable under replay budget pressure"
            );
        }
    }

    #[test]
    fn replay_byte_accounting_and_streaming_writer_match_exact_serialized_html() {
        let dom_prefix = "wm-ssr-exact-42";
        let actor_count = 12usize;
        let mut states: Vec<PerActorReplayState> = (0..actor_count)
            .map(|_| PerActorReplayState::default())
            .collect();

        // 1. Base framing bytes must equal serialized empty per-actor envelopes to the exact byte.
        let mut tracked = base_per_actor_replay_framing_bytes(dom_prefix, actor_count).unwrap();
        let initial_html = format_per_actor_replay_scripts(dom_prefix, &states).unwrap();
        assert_eq!(tracked, initial_html.len());

        // 2. Append nasty UTF-8 / HTML-breaking query replay entries and store updates across
        //    multiple actors, including `9 -> 10` digit rollover in `store_revisions` and
        //    `relay_batch: Some(1)` + `tx_id: Some(7)`.
        let tricky_payload = format!(
            "{{\"html\":\"</script><script>&\\u2028\\u2029\u{2028}\u{2029}🚀\",\"pad\":\"{}\"}}",
            "A".repeat(4096)
        );
        let q0 = ReplayEntry {
            effect_id: 1,
            actor: 0,
            op: "load_boot".to_owned(),
            body: "{}".to_owned(),
            kind: "ok",
            variant: None,
            payload: Some(tricky_payload.clone()),
            code: None,
            message: None,
        };
        let q0_delta = counted_escaped_json_bytes(&q0).unwrap();
        states[0].entries.push(PerActorReplayStep::Effect(q0));
        tracked += q0_delta;
        assert_eq!(
            tracked,
            format_per_actor_replay_scripts(dom_prefix, &states)
                .unwrap()
                .len()
        );

        // Second entry on actor 0 adds leading comma (+1).
        let q1 = ReplayEntry {
            effect_id: 2,
            actor: 0,
            op: "load_more".to_owned(),
            body: "{\"q\":\"<>&\"}".to_owned(),
            kind: "error",
            variant: None,
            payload: None,
            code: Some("denied".to_owned()),
            message: Some("bad </script>".to_owned()),
        };
        let q1_delta = 1 + counted_escaped_json_bytes(&q1).unwrap();
        states[0].entries.push(PerActorReplayStep::Effect(q1));
        tracked += q1_delta;
        assert_eq!(
            tracked,
            format_per_actor_replay_scripts(dom_prefix, &states)
                .unwrap()
                .len()
        );

        // Atomic 2-write batch on actor 10 with `tx_id: Some(7)` and `relay_batch: Some(1)`
        // + `store_revisions` insert and subsequent `9 -> 10` digit rollover.
        let store: Arc<str> = Arc::from("Shared");
        let f_theme: Arc<str> = Arc::from("theme");
        let f_count: Arc<str> = Arc::from("count");
        let v_theme: Arc<str> = Arc::from(format!("\"</script>\u{2028}&{}\" ", "B".repeat(512)));
        let v_count: Arc<str> = Arc::from("9");

        let base0 = counted_escaped_json_bytes(&BorrowedReplayStoreUpdate {
            kind: "store_update",
            store: &store,
            field: &f_theme,
            relay_seq: 8,
            value_json: &v_theme,
            tx_id: Some(7),
        })
        .unwrap();
        let base1 = counted_escaped_json_bytes(&BorrowedReplayStoreUpdate {
            kind: "store_update",
            store: &store,
            field: &f_count,
            relay_seq: 9,
            value_json: &v_count,
            tx_id: Some(7),
        })
        .unwrap();
        let batch_overhead = 15 + decimal_digits_u32(1);
        let revs_map = BTreeMap::from([("Shared.theme", 8u32), ("Shared.count", 9u32)]);
        let revs_delta =
            store_revisions_delta_bytes(&states[10].store_revisions, &revs_map).unwrap();

        states[10]
            .entries
            .push(PerActorReplayStep::StoreUpdate(ReplayStoreUpdate {
                kind: "store_update",
                store: Arc::clone(&store),
                field: Arc::clone(&f_theme),
                relay_seq: 8,
                value_json: Arc::clone(&v_theme),
                tx_id: Some(7),
                relay_batch: Some(1),
            }));
        states[10]
            .entries
            .push(PerActorReplayStep::StoreUpdate(ReplayStoreUpdate {
                kind: "store_update",
                store: Arc::clone(&store),
                field: Arc::clone(&f_count),
                relay_seq: 9,
                value_json: Arc::clone(&v_count),
                tx_id: Some(7),
                relay_batch: Some(1),
            }));
        states[10]
            .store_revisions
            .insert("Shared.theme".to_owned(), 8);
        states[10]
            .store_revisions
            .insert("Shared.count".to_owned(), 9);
        tracked += (base0 + batch_overhead) + (1 + base1 + batch_overhead) + revs_delta;
        assert_eq!(
            tracked,
            format_per_actor_replay_scripts(dom_prefix, &states)
                .unwrap()
                .len(),
            "batch + revisions delta must match exact serialized HTML byte-for-byte"
        );

        // Digit rollover 9 -> 10 on existing revision key.
        let rollover_map = BTreeMap::from([("Shared.count", 10u32)]);
        let rollover_delta =
            store_revisions_delta_bytes(&states[10].store_revisions, &rollover_map).unwrap();
        assert_eq!(rollover_delta, 1);
        states[10]
            .store_revisions
            .insert("Shared.count".to_owned(), 10);
        tracked += rollover_delta;
        let final_html = format_per_actor_replay_scripts(dom_prefix, &states).unwrap();
        assert_eq!(tracked, final_html.len());
        // Verify streaming writer matches `escape_json_for_html_script(&serde_json::to_string(..))` identically.
        let expected_a10 = format!(
            "<script type=\"application/json\" data-wodget-replay=\"a10\" data-wodget-prefix=\"{}\">{}</script>",
            escape_attr(dom_prefix),
            escape_json_for_html_script(
                &serde_json::to_string(&PerActorReplayEnvelope {
                    schema_version: 1,
                    actor_idx: 10,
                    entries: &states[10].entries,
                    store_updates: &states[10].store_updates,
                    store_revisions: &states[10].store_revisions,
                })
                .unwrap()
            )
        );
        assert!(final_html.contains(&expected_a10));
    }

    #[test]
    fn replay_byte_accounting_handles_escaped_prefixes_and_sparse_prerender_envelopes() {
        // Test prefixes requiring HTML attribute escaping (`"`, `<`, `>`, `&`, `'`) across
        // single-digit and multi-digit actor indices!
        let tricky_prefix = "wm-\"<>&'-ssr";
        let actor_count = 12usize;
        let states: Vec<PerActorReplayState> = (0..actor_count)
            .map(|_| PerActorReplayState::default())
            .collect();
        let base_bytes = base_per_actor_replay_framing_bytes(tricky_prefix, actor_count).unwrap();
        let html = format_per_actor_replay_scripts(tricky_prefix, &states).unwrap();
        assert_eq!(
            base_bytes,
            html.len(),
            "escaped prefix base framing must match exact serialized HTML"
        );
        // Verify empty JSON envelope byte helper matches exact serialized PerActorReplayEnvelope
        // for actor indices 0..=11 (covering 1-digit and 2-digit index widths).
        for actor_idx in 0..actor_count {
            let expected_len = serde_json::to_string(&PerActorReplayEnvelope {
                schema_version: 1,
                actor_idx,
                entries: &[],
                store_updates: &[],
                store_revisions: &BTreeMap::new(),
            })
            .unwrap()
            .len();
            assert_eq!(
                empty_per_actor_replay_json_bytes(actor_idx).unwrap(),
                expected_len
            );
        }
    }

    #[test]
    fn pending_effect_queue_o1_grouping_legacy_zero_id_reentrancy_and_linear_scaling() {
        // 1. Exact first-occurrence order, within-transaction order, and non-merging across writers/tx_ids.
        let mut queue = PendingEffectQueue::new();
        // Interleave: (actor 0, tx 1, a), Fetch(0), (actor 1, tx 1, x),
        // (actor 0, tx 2, c), Cancel(0), (actor 0, tx 1, b), (actor 1, tx 1, y)
        queue.push_back(
            0,
            EffectIntent::RelayStoreWrite {
                actor_idx: 0,
                tx_id: 1,
                capability: "set_a".to_owned(),
                store: "S".to_owned(),
                field: "a".to_owned(),
                value_json: "1".to_owned(),
            },
        );
        queue.push_back(
            0,
            EffectIntent::Fetch {
                effect_id: 10,
                actor_idx: 0,
                op_kind: OP_QUERY,
                operation: "q".to_owned(),
                body_json: "{}".to_owned(),
            },
        );
        queue.push_back(
            1,
            EffectIntent::RelayStoreWrite {
                actor_idx: 1,
                tx_id: 1,
                capability: "set_x".to_owned(),
                store: "S".to_owned(),
                field: "x".to_owned(),
                value_json: "10".to_owned(),
            },
        );
        queue.push_back(
            0,
            EffectIntent::RelayStoreWrite {
                actor_idx: 0,
                tx_id: 2,
                capability: "set_c".to_owned(),
                store: "S".to_owned(),
                field: "c".to_owned(),
                value_json: "3".to_owned(),
            },
        );
        queue.push_back(0, EffectIntent::Cancel { effect_id: 10 });
        queue.push_back(
            0,
            EffectIntent::RelayStoreWrite {
                actor_idx: 0,
                tx_id: 1,
                capability: "set_b".to_owned(),
                store: "S".to_owned(),
                field: "b".to_owned(),
                value_json: "2".to_owned(),
            },
        );
        queue.push_back(
            1,
            EffectIntent::RelayStoreWrite {
                actor_idx: 1,
                tx_id: 1,
                capability: "set_y".to_owned(),
                store: "S".to_owned(),
                field: "y".to_owned(),
                value_json: "20".to_owned(),
            },
        );
        assert_eq!(queue.pending_bucket_count(), 3);

        // Pop 1: (0, tx=1) -> [a, b]
        match queue.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 0,
                tx_id: 1,
                writes,
            }) => {
                let fields: Vec<&str> = writes.iter().map(|w| w.field.as_ref()).collect();
                assert_eq!(fields, vec!["a", "b"]);
            }
            _ => panic!("expected (0, tx=1)"),
        }
        assert_eq!(
            queue.pending_bucket_count(),
            2,
            "completed bucket (0, 1) must be removed promptly"
        );

        // Reentrancy: pushing a fresh (0, tx=1) AFTER (0, tx=1) was popped must enqueue at tail!
        queue.push_back(
            0,
            EffectIntent::RelayStoreWrite {
                actor_idx: 0,
                tx_id: 1,
                capability: "set_reentrant".to_owned(),
                store: "S".to_owned(),
                field: "reentrant".to_owned(),
                value_json: "99".to_owned(),
            },
        );

        // Pop 2: Fetch(0)
        assert!(matches!(
            queue.pop_next(),
            Some(PoppedPendingEffect::Other {
                owner_idx: 0,
                effect: EffectIntent::Fetch { effect_id: 10, .. }
            })
        ));
        // Pop 3: (1, tx=1) -> [x, y]
        match queue.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 1,
                tx_id: 1,
                writes,
            }) => {
                let fields: Vec<&str> = writes.iter().map(|w| w.field.as_ref()).collect();
                assert_eq!(fields, vec!["x", "y"]);
            }
            _ => panic!("expected (1, tx=1)"),
        }
        // Pop 4: (0, tx=2) -> [c]
        match queue.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 0,
                tx_id: 2,
                writes,
            }) => {
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0].field.as_ref(), "c");
            }
            _ => panic!("expected (0, tx=2)"),
        }
        // Pop 5: Cancel(0)
        assert!(matches!(
            queue.pop_next(),
            Some(PoppedPendingEffect::Other {
                owner_idx: 0,
                effect: EffectIntent::Cancel { effect_id: 10 }
            })
        ));
        // Pop 6: reentrant (0, tx=1)
        match queue.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 0,
                tx_id: 1,
                writes,
            }) => {
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0].field.as_ref(), "reentrant");
            }
            _ => panic!("expected reentrant (0, tx=1)"),
        }
        assert!(queue.is_empty());
        assert_eq!(queue.pending_bucket_count(), 0);

        // 2. Legacy `tx_id == 0` contiguous grouping: merges contiguous same-actor tx_id==0 only!
        let mut legacy = PendingEffectQueue::new();
        for (actor, tx_id, field) in [
            (0usize, 0u32, "a"),
            (0, 0, "b"),
            (1, 0, "c"),
            (0, 0, "d"),
            (0, 1, "e"),
        ] {
            legacy.push_back(
                actor,
                EffectIntent::RelayStoreWrite {
                    actor_idx: actor as u32,
                    tx_id,
                    capability: format!("set_{field}"),
                    store: "S".to_owned(),
                    field: field.to_owned(),
                    value_json: "1".to_owned(),
                },
            );
        }
        match legacy.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 0,
                tx_id: 0,
                writes,
            }) => {
                let fields: Vec<&str> = writes.iter().map(|w| w.field.as_ref()).collect();
                assert_eq!(fields, vec!["a", "b"]);
            }
            _ => panic!("expected contiguous legacy (0, 0) [a, b]"),
        }
        match legacy.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 1,
                tx_id: 0,
                writes,
            }) => {
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0].field.as_ref(), "c");
            }
            _ => panic!("expected legacy (1, 0) [c]"),
        }
        match legacy.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 0,
                tx_id: 0,
                writes,
            }) => {
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0].field.as_ref(), "d");
            }
            _ => panic!("expected legacy (0, 0) [d] separated from [a, b] and (0, 1)"),
        }
        match legacy.pop_next() {
            Some(PoppedPendingEffect::B06Transaction {
                writer_idx: 0,
                tx_id: 1,
                writes,
            }) => {
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0].field.as_ref(), "e");
            }
            _ => panic!("expected explicit (0, 1) [e]"),
        }
        assert!(legacy.is_empty());
        assert_eq!(legacy.pending_bucket_count(), 0);

        // 3. Deterministic O(N) scaling proof across N = 64, 256, 512 distinct transactions!
        let run_scaling = |n: usize| -> RelayWorkCounters {
            let mut q = PendingEffectQueue::new();
            // Interleave 2 writes per transaction across 8 writers to exercise indexed buckets.
            for pass in 0..2 {
                for i in 0..n {
                    let writer = i % 8;
                    let tx_id = (i / 8) as u32 + 1;
                    q.push_back(
                        writer,
                        EffectIntent::RelayStoreWrite {
                            actor_idx: writer as u32,
                            tx_id,
                            capability: "set_f".to_owned(),
                            store: "S".to_owned(),
                            field: if pass == 0 { "f0" } else { "f1" }.to_owned(),
                            value_json: i.to_string(),
                        },
                    );
                }
            }
            let mut popped = 0usize;
            while let Some(item) = q.pop_next() {
                match item {
                    PoppedPendingEffect::B06Transaction { writes, .. } => {
                        assert_eq!(writes.len(), 2);
                        popped += 1;
                    }
                    _ => panic!("unexpected non-B06 item"),
                }
            }
            assert_eq!(popped, n);
            assert!(q.is_empty());
            assert_eq!(
                q.pending_bucket_count(),
                0,
                "all buckets must be removed promptly after drain"
            );
            q.counters()
        };

        let c64 = run_scaling(64);
        let c256 = run_scaling(256);
        let c512 = run_scaling(512);
        // Exact O(N): 2*N pushes + N pops = 3*N queue ops; 2*N inserts + N removes = 3*N bucket ops.
        assert_eq!(c64.queue_ops, 3 * 64);
        assert_eq!(c256.queue_ops, 3 * 256);
        assert_eq!(c512.queue_ops, 3 * 512);
        assert_eq!(c64.bucket_lookups, 3 * 64);
        assert_eq!(c256.bucket_lookups, 3 * 256);
        assert_eq!(c512.bucket_lookups, 3 * 512);
        assert_eq!(c64.max_pending_buckets, 64);
        assert_eq!(c256.max_pending_buckets, 256);
        assert_eq!(c512.max_pending_buckets, 512);
        // Strictly linear scaling ratio (512/64 == 8), NOT quadratic (64x)!
        assert_eq!(c512.queue_ops / c64.queue_ops, 8);
    }

    #[test]
    fn relay_runtime_meta_grant_index_is_o1_and_enforces_independent_authorization() {
        use wodget::wasm::RelayStoreWriteGrant;

        let make_relays = |count: usize| -> RelayManifest {
            let mut cap_ids = BTreeMap::new();
            let mut field_map = BTreeMap::new();
            let mut declared_writes = Vec::with_capacity(count + 2);
            let mut approved_writes = Vec::with_capacity(count + 2);
            for i in 0..count {
                let cname = format!("cap_{i}");
                let fname = format!("f_{i}");
                cap_ids.insert(cname, i);
                field_map.insert(fname, i);
                let g = RelayStoreWriteGrant {
                    writer_actor: i % 8,
                    cap_id: i,
                    store_id: 0,
                    field_id: i,
                };
                declared_writes.push(g.clone());
                approved_writes.push(g);
            }
            // Add a declared-only grant (NOT approved) and an approved-only grant (NOT declared).
            cap_ids.insert("declared_only".to_owned(), count);
            field_map.insert("f_decl".to_owned(), count);
            declared_writes.push(RelayStoreWriteGrant {
                writer_actor: 0,
                cap_id: count,
                store_id: 0,
                field_id: count,
            });
            cap_ids.insert("approved_only".to_owned(), count + 1);
            field_map.insert("f_appr".to_owned(), count + 1);
            approved_writes.push(RelayStoreWriteGrant {
                writer_actor: 0,
                cap_id: count + 1,
                store_id: 0,
                field_id: count + 1,
            });
            // Reversed order in approved_writes to verify independent slot numbers!
            approved_writes.reverse();
            RelayManifest {
                max_relay_passes: 1024,
                store_ids: BTreeMap::from([("S".to_owned(), 0)]),
                field_ids: BTreeMap::from([("S".to_owned(), field_map)]),
                cap_ids,
                op_ids: BTreeMap::new(),
                query_ids: BTreeMap::new(),
                when_tag_ids: BTreeMap::new(),
                declared_writes,
                approved_writes,
                approved_reads: Vec::new(),
                declared_invalidations: Vec::new(),
                approved_invalidations: Vec::new(),
                flow_graph_relays: Vec::new(),
            }
        };

        for dense_n in [64usize, 512usize] {
            let relays = make_relays(dense_n);
            let meta = RelayRuntimeMeta::from_relays(&relays).expect("valid relay runtime meta");
            // Memory overhead strictly bounded by actual grant table entries (no Cartesian product).
            assert_eq!(
                meta.declared_write_slots.len(),
                relays.declared_writes.len()
            );
            assert_eq!(
                meta.approved_write_slots.len(),
                relays.approved_writes.len()
            );

            let mut counters = RelayWorkCounters::default();
            for i in 0..dense_n {
                let cname = format!("cap_{i}");
                let fname = format!("f_{i}");
                let (sid, item) = meta
                    .find_store_write_route_input(
                        &relays,
                        i % 8,
                        &cname,
                        "S",
                        &fname,
                        &mut counters,
                    )
                    .expect("declared + approved grant must resolve");
                assert_eq!(sid, 0);
                assert_eq!(item.declared_slot, i);
                // Because `approved_writes` was reversed after pushing `approved_only` at index `dense_n`,
                // grant `i` sits at `dense_n - i`!
                assert_eq!(item.approved_slot, dense_n - i);
            }
            assert_eq!(
                counters.grant_lookups, dense_n,
                "each write must execute exactly 1 O(1) indexed grant lookup regardless of table density"
            );
            // Independent authorization: declared-only and approved-only MUST both return None!
            assert!(
                meta.find_store_write_route_input(
                    &relays,
                    0,
                    "declared_only",
                    "S",
                    "f_decl",
                    &mut counters
                )
                .is_none()
            );
            assert!(
                meta.find_store_write_route_input(
                    &relays,
                    0,
                    "approved_only",
                    "S",
                    "f_appr",
                    &mut counters
                )
                .is_none()
            );
        }
    }

    #[test]
    fn relay_runtime_meta_read_grant_admission_is_o_log_g_and_fail_closed() {
        use wodget::wasm::RelayStoreReadGrant;

        let ceil_log2_plus_1 = |g: usize| -> usize {
            if g == 0 {
                0
            } else {
                (usize::BITS - g.leading_zeros()) as usize
            }
        };

        let make_read_relays = |g: usize| -> RelayManifest {
            // Insert in reverse order with duplicates to verify sorting + deduplication.
            let mut approved_reads = Vec::with_capacity(g + 8);
            for i in (0..g).rev() {
                let reader_actor = i / 8;
                let store_id = (i % 8) * 2 + 2; // even store IDs >= 2 leave odd gaps
                approved_reads.push(RelayStoreReadGrant {
                    reader_actor,
                    store_id,
                });
                if i % 17 == 0 {
                    approved_reads.push(RelayStoreReadGrant {
                        reader_actor,
                        store_id,
                    });
                }
            }
            RelayManifest {
                max_relay_passes: 1024,
                store_ids: BTreeMap::new(),
                field_ids: BTreeMap::new(),
                cap_ids: BTreeMap::new(),
                op_ids: BTreeMap::new(),
                query_ids: BTreeMap::new(),
                when_tag_ids: BTreeMap::new(),
                declared_writes: Vec::new(),
                approved_writes: Vec::new(),
                approved_reads,
                declared_invalidations: Vec::new(),
                approved_invalidations: Vec::new(),
                flow_graph_relays: Vec::new(),
            }
        };

        let mut max_cmp_by_g: BTreeMap<usize, usize> = BTreeMap::new();
        for g in [64usize, 512usize, 1024usize] {
            let relays = make_read_relays(g);
            let meta = RelayRuntimeMeta::from_relays(&relays).expect("sorted deduplicated meta");
            assert_eq!(
                meta.approved_read_pairs.len(),
                g,
                "duplicates must be removed while keeping all {g} distinct grants"
            );
            assert!(verified_is_sorted_read_grants_exec(
                &meta.approved_read_pairs
            ));

            let bound = ceil_log2_plus_1(g);
            let mut counters = RelayWorkCounters::default();
            let mut worst_case = 0usize;

            // Denied by broker must fail closed in 0 comparisons even for an approved grant.
            assert!(!meta.admit_replay_store_read(false, 0, 2, &mut counters));
            assert_eq!(counters.read_grant_comparisons, 0);

            // Check every approved grant (hits) and odd/out-of-range gaps (misses).
            for i in 0..g {
                let reader_actor = i / 8;
                let store_id = (i % 8) * 2 + 2;
                let before = counters.read_grant_comparisons;
                assert!(meta.admit_replay_store_read(true, reader_actor, store_id, &mut counters));
                let delta = counters.read_grant_comparisons - before;
                assert!(
                    delta >= 1 && delta <= bound,
                    "G={g} hit ({reader_actor}, {store_id}): expected 1 <= delta ({delta}) <= {bound}"
                );
                worst_case = worst_case.max(delta);

                // Adjacent unauthorized store_id must be rejected in <= bound comparisons.
                let before_miss = counters.read_grant_comparisons;
                assert!(!meta.admit_replay_store_read(
                    true,
                    reader_actor,
                    store_id + 1,
                    &mut counters
                ));
                let miss_delta = counters.read_grant_comparisons - before_miss;
                assert!(
                    miss_delta >= 1 && miss_delta <= bound,
                    "G={g} miss ({reader_actor}, {}): expected 1 <= delta ({miss_delta}) <= {bound}",
                    store_id + 1
                );
                worst_case = worst_case.max(miss_delta);
            }
            max_cmp_by_g.insert(g, worst_case);
        }

        // Verify logarithmic growth across 16x table expansion (64 -> 1024):
        // O(log G) grows by +4 comparisons (7 -> 11), NEVER 16x linear (64 -> 1024)!
        assert!(max_cmp_by_g[&64] <= 7);
        assert!(max_cmp_by_g[&512] <= 10);
        assert!(max_cmp_by_g[&1024] <= 11);
        assert!(max_cmp_by_g[&1024] < max_cmp_by_g[&64] * 2);
    }

    #[test]
    fn replay_batch_observer_captures_exact_escaped_json_for_option_a_and_option_b() {
        let policy = wodget::check::Policy::from_json(
            r#"{
                "schema_version": 3,
                "data": {},
                "capabilities": {},
                "records": {},
                "providers": {},
                "operations": {},
                "actors": { "demo": { "reads": [], "uses": [] } }
            }"#,
        )
        .expect("minimal policy");
        let manifest = wodget::wasm::compile_wasm(
            "app \"Demo\" { layout shell; actor demo { view { <p class=\"ok\">ok</p> } } }",
            &policy,
            wodget::web::profile::Profile::Uix1,
            &wodget::wasm::WasmEmitOptions::default(),
        )
        .expect("compile minimal manifest")
        .manifest;
        let make_entry = || ReplayEntry {
            effect_id: 7,
            actor: 0,
            op: "notes.load".to_owned(),
            body: "{}".to_owned(),
            kind: "ok",
            variant: None,
            payload: Some(serde_json::json!({"html": "</script><tag>&\u{2028}"}).to_string()),
            code: None,
            message: None,
        };

        let mut observed_a = Vec::new();
        let entry_a = make_entry();
        let (chunk_html, replay_bytes) =
            format_update_chunk_string(&manifest, "p-a", &[], &[entry_a], |j| {
                observed_a.push(j.to_owned());
                Ok(())
            })
            .expect("format Option A update chunk");
        assert_eq!(observed_a.len(), 1);
        assert!(replay_bytes > 0);
        let expected_a = format!(
            "<script type=\"application/json\" data-wodget-replay=\"p-a\">{}</script>",
            observed_a[0]
        );
        assert_eq!(chunk_html, expected_a);
        assert!(!observed_a[0].contains("</script>"));

        let err_a = format_update_chunk_string(&manifest, "p-a", &[], &[make_entry()], |_| {
            Err(io::Error::other("observer rejected Option A"))
        })
        .expect_err("Option A observer error must propagate");
        assert!(err_a.to_string().contains("observer rejected Option A"));

        let mut states = vec![
            PerActorReplayState::default(),
            PerActorReplayState::default(),
        ];
        states[0]
            .entries
            .push(PerActorReplayStep::Effect(make_entry()));
        states[1].store_updates.push(ReplayStoreUpdate {
            kind: "store_update",
            store: Arc::from("shared"),
            field: Arc::from("banner"),
            relay_seq: 1,
            value_json: Arc::from("\"<ok>&\""),
            tx_id: None,
            relay_batch: None,
        });

        let mut observed_b = Vec::new();
        let html_b = format_per_actor_replay_scripts_with_observer("p-b", &states, |j| {
            observed_b.push(j.to_owned());
            Ok(())
        })
        .expect("format Option B per-actor replay scripts");
        assert_eq!(observed_b.len(), 2);
        let expected_b = format!(
            "<script type=\"application/json\" data-wodget-replay=\"a0\" data-wodget-prefix=\"p-b\">{}</script><script type=\"application/json\" data-wodget-replay=\"a1\" data-wodget-prefix=\"p-b\">{}</script>",
            observed_b[0], observed_b[1]
        );
        assert_eq!(html_b, expected_b);
        assert!(!observed_b[0].contains("</script>"));
        assert!(!observed_b[1].contains("<ok>"));

        let err_b = format_per_actor_replay_scripts_with_observer("p-b", &states, |_| {
            Err(io::Error::other("observer rejected Option B"))
        })
        .expect_err("Option B observer error must propagate");
        assert!(err_b.to_string().contains("observer rejected Option B"));
    }

    #[test]
    fn f3_concurrent_ssr_bundle_load_from_dir_never_observes_mixed_generations() {
        let two_actor_src = r#"
app "SsrConcTwo" {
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
        let two_actor_policy = wodget::check::Policy::from_json(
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
        .unwrap();
        let one_actor_policy = wodget::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": { "solo": { "reads": [], "uses": [] } }
}"#,
        )
        .unwrap();

        let iso2 = Arc::new(
            wodget::wasm::compile_wasm(
                two_actor_src,
                &two_actor_policy,
                wodget::web::profile::Profile::Legacy,
                &wodget::wasm::WasmEmitOptions {
                    enable_ssr: true,
                    ..wodget::wasm::WasmEmitOptions::default()
                },
            )
            .unwrap(),
        );
        let shared2 = Arc::new(
            wodget::wasm::compile_wasm(
                two_actor_src,
                &two_actor_policy,
                wodget::web::profile::Profile::Legacy,
                &wodget::wasm::WasmEmitOptions {
                    enable_ssr: true,
                    per_actor_isolation: false,
                    ..wodget::wasm::WasmEmitOptions::default()
                },
            )
            .unwrap(),
        );
        let iso1 = Arc::new(
            wodget::wasm::compile_wasm(
                r#"app "SsrConcOne" { layout workspace; actor solo { state v: text = "one"; view { <p>{v}</p> } } }"#,
                &one_actor_policy,
                wodget::web::profile::Profile::Legacy,
                &wodget::wasm::WasmEmitOptions {
                    enable_ssr: true,
                    ..wodget::wasm::WasmEmitOptions::default()
                },
            )
            .unwrap(),
        );

        let dir = std::env::temp_dir().join(format!("wodget_ssr_f3_conc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        iso2.write_to(&dir).unwrap();

        let done = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicUsize::new(0));
        let mut readers = Vec::new();
        for idx in 0..4 {
            let dir = dir.clone();
            let done = Arc::clone(&done);
            let reads = Arc::clone(&reads);
            readers.push(thread::spawn(move || {
                while !done.load(Ordering::Relaxed) || reads.load(Ordering::Relaxed) < 12 {
                    let loaded = if idx % 2 == 0 {
                        SsrBundle::load_from_dir(&dir)
                            .expect("SsrBundle::load_from_dir must never observe mixed generation")
                    } else {
                        PreparedBundle::from_dir(&dir)
                            .expect("PreparedBundle::from_dir must never observe mixed generation")
                            .bundle()
                            .clone()
                    };
                    match loaded.manifest.actor_isolation {
                        Some(ActorIsolationMode::Shared) => {
                            assert_eq!(loaded.manifest.title, "SsrConcTwo");
                            let wir = loaded.wir_bytes.as_ref().expect("shared wir_bytes");
                            let expected = loaded.manifest.artifacts.get("app.wir").unwrap();
                            assert_eq!(wir.len(), expected.bytes);
                            assert_eq!(sha256_hex(wir), expected.sha256);
                        }
                        Some(ActorIsolationMode::PerActor) => {
                            assert!(loaded.wir_bytes.is_none());
                            let mods = loaded
                                .manifest
                                .runtime
                                .actor_modules
                                .as_ref()
                                .expect("per-actor modules");
                            assert_eq!(mods.len(), loaded.manifest.actor_count);
                            for m in mods {
                                let rel = m.wir.as_deref().unwrap().trim_start_matches("./");
                                let asset = loaded.assets.get(rel).expect("per-actor slice bytes");
                                let expected = loaded.manifest.artifacts.get(rel).unwrap();
                                assert_eq!(asset.bytes.len(), expected.bytes);
                                assert_eq!(sha256_hex(&asset.bytes), expected.sha256);
                            }
                        }
                        other => panic!("unexpected actor_isolation: {other:?}"),
                    }
                    reads.fetch_add(1, Ordering::Relaxed);
                }
            }));
        }

        for i in 0..18 {
            let b = match i % 3 {
                0 => &shared2,
                1 => &iso1,
                _ => &iso2,
            };
            let out = b.write_to_with_outcome(&dir).unwrap();
            assert!(out.cleanup_warnings.is_empty());
        }
        done.store(true, Ordering::Relaxed);
        for h in readers {
            h.join().expect("SSR reader panicked");
        }
        assert!(reads.load(Ordering::Relaxed) >= 12);
        let _ = fs::remove_dir_all(&dir);
    }
}
