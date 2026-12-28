//! Deterministic WASM bundle manifest, broker policy derivation, and
//! flow-contract / capability metadata.

use crate::{
    Diagnostic,
    ast::{OperationKind, Type},
    backends::wasm::{dom_shell::DomShellFeatures, ir_encode::WIR_VERSION},
    backends::web::{ApplicationBase, navigation, profile::Profile},
    boundary::{admission as boundary, model::FailureCode},
    check::{Checked, Policy},
    providers::{
        Transport,
        neutral::{
            abi::Trust,
            admission::ProviderChecked,
            contract::{Direction, EffectFamily, Kind as NeutralKind},
            fetch_profile::{
                Execution, Reason as FetchProfileReason, Status as FetchProfileStatus,
                WasmClassification, build_wasm_report, classify_wasm_checked, classify_wasm_trusts,
            },
            plans::{
                CheckedPlan, Constraint as NeutralConstraint, Credentials as NeutralCredentials,
                Header as NeutralHeader, Method as NeutralMethod, Segment as NeutralSegment,
                Verdict as NeutralVerdict,
            },
        },
        wire,
    },
};
use fetch_boundary_checked::{
    dispatch::{FieldRule, Plan},
    effect_plan::{Effect, Grant, Policy as BrokerPolicy, Verdict, check_plan},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Schema version for `manifest.json` emitted by the first-class WASM backend.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Actor capability bitflags matching `actor-wasm-runtime/src/ir_bin.rs` and
/// `dom_shell/core.rs`.
pub const ACTOR_CAP_NEEDS_WIR: u32 = 1 << 0;
pub const ACTOR_CAP_SSR_HTML: u32 = 1 << 1;
pub const ACTOR_CAP_HYDRATE: u32 = 1 << 2;
pub const ACTOR_CAP_DOC_ENGINE: u32 = 1 << 3;
pub const ACTOR_CAP_ISOLATED_BIND: u32 = 1 << 4;

/// Computes the exact runtime capability bitmask required for an actor or
/// shared bundle, matching both compiler static validation and `dom-shell.mjs`
/// runtime admission.
pub const fn compute_required_capabilities(
    needs_wir: bool,
    enable_ssr: bool,
    needs_doc_engine: bool,
    per_actor_isolation: bool,
) -> u32 {
    let mut caps = 0u32;
    if needs_wir {
        caps |= ACTOR_CAP_NEEDS_WIR;
    }
    if enable_ssr {
        caps |= ACTOR_CAP_HYDRATE;
    }
    if needs_doc_engine {
        caps |= ACTOR_CAP_DOC_ENGINE;
    }
    if per_actor_isolation {
        caps |= ACTOR_CAP_ISOLATED_BIND;
    }
    caps
}

pub const ORIGIN_NONE: usize = 0;
pub const ORIGIN_SAME: usize = 1;
pub const ACTOR_DEFAULT: usize = 1;

pub const CHANNEL_PATH: u8 = 0;
pub const CHANNEL_QUERY: u8 = 1;
pub const CHANNEL_HEADER: u8 = 2;

pub const METHOD_GET: u8 = 0;
pub const METHOD_POST: u8 = 1;
pub const METHOD_PUT: u8 = 2;
pub const METHOD_PATCH: u8 = 3;
pub const METHOD_DELETE: u8 = 4;
pub const METHOD_NONE: u8 = 255;

pub const CREDENTIALS_NONE: u8 = 255;

const DEFAULT_JSON_RESPONSE_BYTES: usize = 1_048_576;
const WIRE_MAX_ROUTE_URL_BYTES: usize = 8192;

pub const KIND_QUERY: u8 = 0;
pub const KIND_MUTATION: u8 = 1;
pub const KIND_STREAM: u8 = 2;

/// Relay edge kind constants matching `actor_broker_checked::relay` (`AI-06`).
pub const RELAY_KIND_STORE: u8 = 0;
pub const RELAY_KIND_INVALIDATION: u8 = 1;

/// Default monotonic relay-pass bound per unified broker session (`AI-05`).
pub const DEFAULT_MAX_RELAY_PASSES: usize = 65_536;

/// Maximum number of entries in any single relay table passed to
/// `broker_init_relays`, matching `fetch_broker_wasm::unified::MAX_VEC_LEN`.
pub const MAX_RELAY_TABLE_LEN: usize = 4096;

/// Maximum wire-encoded byte length of a `broker_init_relays` payload (1 MiB),
/// matching `fetch_broker_wasm::unified::MAX_INPUT_BYTES`.
pub const MAX_RELAY_INIT_WIRE_BYTES: usize = 1024 * 1024;

/// Fixed wire header byte count for `broker_init_relays`:
/// `actor_count (u32) + max_relay_passes (u32) + 6 table length prefixes (6 * u32)`.
const RELAY_INIT_HEADER_WIRE_BYTES: usize = 8 + 6 * 4;
/// Exact wire byte size of one `RelayStoreWriteGrant` (`4 * u32`).
const RELAY_STORE_WRITE_WIRE_BYTES: usize = 16;
/// Exact wire byte size of one `RelayStoreReadGrant` (`2 * u32`).
const RELAY_STORE_READ_WIRE_BYTES: usize = 8;
/// Exact wire byte size of one `RelayInvalidationEdge` (`5 * u32 + 1 * u8`).
const RELAY_INVALIDATION_WIRE_BYTES: usize = 21;
/// Exact wire byte size of one `RelayFlowEdge` (`1 * u8 + 4 * u32`).
const RELAY_FLOW_EDGE_WIRE_BYTES: usize = 17;

const DOC_ENGINE_HOST_ADAPTERS: &[&str] = &[
    "document_editor",
    "editor_command",
    "editor_state",
    "document_reader",
    "document_reader_v2",
    "document_parse",
    "document_export",
];

/// Store-write grant matching `actor_broker_checked::relay::StoreWriteGrant` (`AI-05`/`AI-06`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RelayStoreWriteGrant {
    pub writer_actor: usize,
    pub cap_id: usize,
    pub store_id: usize,
    pub field_id: usize,
}

/// Store-read grant matching `actor_broker_checked::relay::StoreReadGrant` (`AI-05`/`AI-06`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RelayStoreReadGrant {
    pub reader_actor: usize,
    pub store_id: usize,
}

/// Query invalidation edge matching `actor_broker_checked::relay::InvalidationEdge` (`AI-05`/`AI-06`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RelayInvalidationEdge {
    pub writer_actor: usize,
    pub op_id: usize,
    pub when_tag: usize,
    pub reader_actor: usize,
    pub query_id: usize,
    pub late_allowed: bool,
}

/// Flow-graph relay edge matching `actor_broker_checked::relay::RelayEdge` (`AI-06`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RelayFlowEdge {
    pub kind: u8,
    pub writer_actor: usize,
    pub reader_actor: usize,
    pub channel_id: usize,
    pub sub_id: usize,
}

/// Deterministic cross-actor relay tables emitted in `manifest.json` for the
/// unified broker (`AI-05`/`AI-06`) under per-actor isolation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayManifest {
    pub max_relay_passes: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cap_ids: BTreeMap<String, usize>,
    pub store_ids: BTreeMap<String, usize>,
    pub field_ids: BTreeMap<String, BTreeMap<String, usize>>,
    pub op_ids: BTreeMap<String, usize>,
    pub when_tag_ids: BTreeMap<String, usize>,
    pub query_ids: BTreeMap<String, usize>,
    pub declared_writes: Vec<RelayStoreWriteGrant>,
    pub approved_writes: Vec<RelayStoreWriteGrant>,
    pub approved_reads: Vec<RelayStoreReadGrant>,
    pub declared_invalidations: Vec<RelayInvalidationEdge>,
    pub approved_invalidations: Vec<RelayInvalidationEdge>,
    pub flow_graph_relays: Vec<RelayFlowEdge>,
}

/// Byte length and lowercase hex SHA-256 digest of a single emitted artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDigest {
    pub bytes: usize,
    pub sha256: String,
}

/// Per-actor compiled WASM module reference (P8; omitted when using the shared
/// interpreter runtime module).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorModuleRef {
    pub actor_idx: usize,
    pub actor_name: String,
    pub wasm: String,
    pub sha256: String,
    pub needs_wir: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wir: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_capabilities: Option<u32>,
}

/// Named actor surface binding recorded in `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceManifestEntry {
    pub slot_id: String,
    pub actor_idx: usize,
    pub actor_name: String,
}

/// Static layout skeleton node recorded in `manifest.json` (`layout_tree`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayoutManifestNode {
    Element {
        tag: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attrs: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        children: Vec<LayoutManifestNode>,
    },
    Text {
        text: String,
    },
    Slot {
        slot_id: String,
    },
}

/// Relative URLs/paths to the WASM runtime modules and app artifacts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeRefs {
    pub actor_wasm: String,
    pub broker_wasm: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wir: Option<String>,
    pub css: String,
    pub dom_shell: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_swap: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_modules: Option<Vec<ActorModuleRef>>,
}

/// Flow-contract check status and canonical identity recorded in `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowContractManifest {
    pub schema_version: u32,
    pub contract_identity: String,
    pub status: String,
    pub rule_count: usize,
}

/// Declared or approved capability binding entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityBindingEntry {
    pub binding: String,
    pub operations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actors: Vec<String>,
    pub trust: String,
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_imports: Vec<String>,
}

/// Declared and approved capability bindings for a WASM bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityManifest {
    pub declared: Vec<CapabilityBindingEntry>,
    pub approved: Vec<CapabilityBindingEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireGrant {
    pub actor: usize,
    pub capability: usize,
    pub binding: usize,
    pub export: usize,
    pub plan: usize,
    pub kind: u8,
}

impl From<Grant> for WireGrant {
    fn from(g: Grant) -> Self {
        Self {
            actor: g.actor,
            capability: g.capability,
            binding: g.binding,
            export: g.export,
            plan: g.plan,
            kind: g.kind,
        }
    }
}

/// Per-actor broker grant binding an actor (`actor_idx + 1`) and operation to
/// its exact `declared_slot`, `approved_slot`, and `route_slot`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorGrantEntry {
    pub actor: usize,
    pub actor_name: String,
    pub operation: String,
    pub route_slot: usize,
    pub declared_slot: usize,
    pub approved_slot: usize,
    pub grant: WireGrant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireFieldRule {
    pub name: usize,
    pub channel: u8,
    pub max_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WirePlan {
    pub origin: usize,
    pub method: u8,
    pub credentials: u8,
    pub request_bytes: usize,
    pub fields: Vec<WireFieldRule>,
}

/// Lowered parameter mapping for a `Transport::Wire` route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireParamMapping {
    pub field: String,
    pub location: String,
    pub name: String,
}

/// Lowered request body projection for a `Transport::Wire` route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireBodyPlan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
    pub nonempty: bool,
}

/// Lowered status-to-variant response rule for `Transport::Wire` v2 routes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireResponseRule {
    pub status: u16,
    pub variant: String,
    pub body: String,
    pub effect: String,
}

/// Full lowered `Transport::Wire` request/response plan emitted in `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRequestPlan {
    pub schema_version: u32,
    pub path_template: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<WireParamMapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<WireBodyPlan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<WireResponseRule>,
    pub response_bytes: usize,
}

/// Canonical query parameter specification carried on [`RouteRule`] so both
/// broker `FieldRule`s and `URLSearchParams` derive from one finalized descriptor.
///
/// - Neutral plan query keys and non-optional Wire query keys are `required: true`
///   (missing/`null` rejected before broker `Issue`; present empty `""` sends `b""`
///   and appends `k=`).
/// - Wire `option<T>` query keys are `required: false` (absent sends printable ASCII
///   `b"-"` and omits from URL; present incl. `""` sends `b"=" + utf8(val)` and
///   appends `k=val`; broker `FieldRule.max_bytes = 1 + max_bytes`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryParamSpec {
    pub name: String,
    pub required: bool,
    pub max_bytes: usize,
}

/// Lowered approved neutral response completion constraint matching
/// `crate::providers::neutral::plans::Constraint`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeutralResponseCompletion {
    /// `"ok"`, `"end"`, or `"failed"`.
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// Lowered approved neutral HTTP response evaluator rule matching
/// `crate::providers::neutral::plans::Rule`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeutralResponseRule {
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// `"applied"`, `"not_applied"`, or `"indeterminate"`.
    pub verdict: String,
    pub completion: NeutralResponseCompletion,
}

/// Lowered approved neutral stream bounds matching
/// `crate::providers::neutral::plans::StreamPlan` (transport chunk count & chunk
/// byte limits), optional contract decoded item bound (`max_items`), and total
/// response byte bound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeutralStreamLimits {
    pub max_chunks: usize,
    pub max_chunk_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<usize>,
    pub max_bytes: usize,
    pub staging_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteRule {
    pub slot: usize,
    pub binding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_digest: Option<String>,
    pub path: String,
    pub method: String,
    pub method_code: u8,
    pub kind: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ndjson: bool,
    pub operations: Vec<String>,
    pub request_bytes: usize,
    #[serde(default)]
    pub response_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response_headers: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub query_params: Vec<QueryParamSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_limits: Option<NeutralStreamLimits>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub neutral_responses: Vec<NeutralResponseRule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub credential_headers: BTreeMap<String, usize>,
    pub grant: WireGrant,
    pub plan: WirePlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire_plan: Option<WireRequestPlan>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostOpConfig {
    pub adapter: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<serde_json::Value>,
}

/// Execution confinement mode recorded in `manifest.json`.
///
/// Strictly separate from `fetch_profile`, `runtime_profile`, and `flow_contract`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorIsolationMode {
    PerActor,
    Shared,
    NotApplicable,
}

impl ActorIsolationMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PerActor => "per_actor",
            Self::Shared => "shared",
            Self::NotApplicable => "not_applicable",
        }
    }
}

/// Schema version for [`RuntimeCatalog`].
pub const RUNTIME_CATALOG_SCHEMA_VERSION: u32 = 1;

/// Supported actor/broker WASM runtime ABI version.
pub const RUNTIME_ABI_VERSION: u32 = 1;

/// Pinned runtime binary identity inside a [`RuntimeCatalog`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCatalogEntry {
    pub filename: String,
    pub bytes: usize,
    pub sha256: String,
    pub abi_version: u32,
}

/// Versioned runtime identity catalog used to resolve and pin externally hosted
/// WASM runtimes without filesystem access (`runtime_dir: None`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCatalog {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_core: Option<RuntimeCatalogEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_full: Option<RuntimeCatalogEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker: Option<RuntimeCatalogEntry>,
}

impl RuntimeCatalog {
    /// Built-in release WASM runtime identities matching the workspace
    /// `actor_wasm_runtime_core.wasm`, `actor_wasm_runtime.wasm`, and
    /// `fetch_broker_wasm.wasm` binaries.
    pub fn builtin() -> Self {
        Self {
            schema_version: RUNTIME_CATALOG_SCHEMA_VERSION,
            actor_core: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime_core.wasm".to_owned(),
                bytes: 669_736,
                sha256: "ef4e6929c82d95202fa6a2bfbe6d34ef95e7cf1810cfbffeb13ef7ea74ee70e6"
                    .to_owned(),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            actor_full: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime.wasm".to_owned(),
                bytes: 906_054,
                sha256: "9256553f22e2d31e180a66344703a4334de85e5b5dc8741479f1a7e58d069eae"
                    .to_owned(),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            broker: Some(RuntimeCatalogEntry {
                filename: "fetch_broker_wasm.wasm".to_owned(),
                bytes: 102_770,
                sha256: "443623df95d354a5e35ffa1064ef0af690e7a0381df5371051c1b16f3ab1c8ac"
                    .to_owned(),
                abi_version: RUNTIME_ABI_VERSION,
            }),
        }
    }
}

/// Complete deterministic manifest emitted as `manifest.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WasmManifest {
    pub schema_version: u32,
    pub target: String,
    pub profile: String,
    pub title: String,
    pub layout: String,
    pub base_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_isolation: Option<ActorIsolationMode>,
    pub actor_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actor_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actor_host_ops: Vec<Vec<String>>,
    #[serde(default)]
    pub value_profile: super::ValueProfile,
    pub wir_version: u32,
    pub runtime_profile: String,
    pub needs_doc_engine: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_capabilities: Option<u32>,
    pub dom_shell_features: DomShellFeatures,
    pub ses_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_digest: Option<String>,
    pub artifacts: BTreeMap<String, ArtifactDigest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub published_files: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assets: BTreeMap<String, crate::assets::bundle::AssetEntry>,
    pub runtime: RuntimeRefs,
    pub fetch_profile: WasmClassification,
    pub flow_contract: FlowContractManifest,
    pub capabilities: CapabilityManifest,
    pub op_to_slot: BTreeMap<String, usize>,
    pub op_to_binding: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub origins: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub img_origins: Vec<String>,
    pub routes: Vec<RouteRule>,
    #[serde(default)]
    pub broker_declared: Vec<WireGrant>,
    #[serde(default)]
    pub broker_approved: Vec<WireGrant>,
    #[serde(default)]
    pub actor_grants: Vec<ActorGrantEntry>,
    pub host_ops: BTreeMap<String, HostOpConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub navigation_routes: Vec<navigation::Plan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<SurfaceManifestEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout_tree: Vec<LayoutManifestNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relays: Option<RelayManifest>,
}

/// Derived broker configuration and verified effect plans for a checked program.
pub struct DerivedBroker {
    pub policy: BrokerPolicy,
    pub plans: Vec<Plan>,
    pub op_to_slot: BTreeMap<String, usize>,
    pub op_to_binding: BTreeMap<String, String>,
    pub origins: BTreeMap<String, usize>,
    pub img_origins: BTreeSet<String>,
    pub routes: Vec<RouteRule>,
    pub actor_grants: Vec<ActorGrantEntry>,
    pub actor_names: Vec<String>,
    pub actor_host_ops: Vec<Vec<String>>,
    pub host_ops: BTreeMap<String, HostOpConfig>,
    pub capabilities: CapabilityManifest,
}

#[derive(Clone)]
struct HeaderSpec {
    name: String,
    max_bytes: usize,
    fixed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RouteGroupKey {
    transport: String,
    binding: String,
    export: String,
    origin: String,
    method: String,
    path: String,
    plan_digest: String,
}

struct RouteSpec {
    binding: String,
    export: Option<String>,
    transport: String,
    destination: Option<String>,
    origin: Option<String>,
    local_only: bool,
    plan_digest: Option<String>,
    path: String,
    method_code: u8,
    credentials: u8,
    kind_code: u8,
    is_ndjson: bool,
    request_bytes: usize,
    response_bytes: usize,
    max_response_headers: Option<usize>,
    deadline_ms: Option<u32>,
    stream_limits: Option<NeutralStreamLimits>,
    neutral_responses: Vec<NeutralResponseRule>,
    credential_headers: BTreeMap<String, usize>,
    path_segments: Vec<(bool, String)>, // (is_dynamic, literal_or_placeholder)
    query_rules: Vec<QueryParamSpec>,
    header_rules: Vec<HeaderSpec>,
    wire_plan: Option<WireRequestPlan>,
    ops: BTreeSet<String>,
}

fn failure_code_str(code: FailureCode) -> &'static str {
    match code {
        FailureCode::Denied => "denied",
        FailureCode::Forbidden => "forbidden",
        FailureCode::NotFound => "not_found",
        FailureCode::Conflict => "conflict",
        FailureCode::SessionExpired => "session_expired",
        FailureCode::AuthRequired => "auth_required",
        FailureCode::Protocol => "protocol",
        FailureCode::Budget => "budget",
        FailureCode::Unavailable => "unavailable",
    }
}

fn neutral_verdict_str(verdict: NeutralVerdict) -> &'static str {
    match verdict {
        NeutralVerdict::Applied => "applied",
        NeutralVerdict::NotApplied => "not_applied",
        NeutralVerdict::Indeterminate => "indeterminate",
    }
}

fn http_method_name(code: u8) -> &'static str {
    match code {
        METHOD_GET => "GET",
        METHOD_POST => "POST",
        METHOD_PUT => "PUT",
        METHOD_PATCH => "PATCH",
        METHOD_DELETE => "DELETE",
        METHOD_NONE => "NONE",
        _ => "POST",
    }
}

fn is_canonical_origin(s: &str) -> bool {
    let (https, authority) = if let Some(a) = s.strip_prefix("https://") {
        (true, a)
    } else if let Some(a) = s.strip_prefix("http://") {
        (false, a)
    } else {
        return false;
    };
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('\\')
        || authority.contains('?')
        || authority.contains('#')
        || authority.contains('@')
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

fn parse_method_code(method: &str) -> u8 {
    match method.to_ascii_uppercase().as_str() {
        "GET" => METHOD_GET,
        "POST" => METHOD_POST,
        "PUT" => METHOD_PUT,
        "PATCH" => METHOD_PATCH,
        "DELETE" => METHOD_DELETE,
        _ => METHOD_POST,
    }
}

fn neutral_method_code(method: NeutralMethod) -> u8 {
    match method {
        NeutralMethod::GET => METHOD_GET,
        NeutralMethod::POST => METHOD_POST,
        NeutralMethod::PUT => METHOD_PUT,
        NeutralMethod::PATCH => METHOD_PATCH,
        NeutralMethod::DELETE => METHOD_DELETE,
    }
}

fn op_kind_code(kind: OperationKind) -> u8 {
    match kind {
        OperationKind::Query | OperationKind::View => KIND_QUERY,
        OperationKind::Mutation => KIND_MUTATION,
        OperationKind::Stream => KIND_STREAM,
    }
}

fn neutral_kind_code(kind: NeutralKind) -> u8 {
    match kind {
        NeutralKind::Query => KIND_QUERY,
        NeutralKind::Mutation => KIND_MUTATION,
        NeutralKind::Stream => KIND_STREAM,
    }
}

fn op_kind_str(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::Query => "query",
        OperationKind::Mutation => "mutation",
        OperationKind::Stream => "stream",
        OperationKind::View => "view",
    }
}

fn transport_str(transport: &Transport) -> &'static str {
    match transport {
        Transport::Neutral => "neutral",
        Transport::Wire => "wire",
        Transport::Host => "host",
        Transport::Json => "json",
        Transport::Ndjson => "ndjson",
    }
}

fn profile_str(checked: &Checked<'_>) -> &'static str {
    match checked.features.profile {
        Profile::Legacy => "web-legacy",
        Profile::Uix1 => "web-uix-1",
    }
}

/// Appends the canonical two-field query rule pair (`name` then `value`) on
/// `CHANNEL_QUERY` so `fetch-boundary-checked` binds BOTH query parameter names
/// and query values mathematically.
fn push_query_rules(
    fields: &mut Vec<FieldRule>,
    wire_fields: &mut Vec<WireFieldRule>,
    field_id: &mut usize,
    name: &str,
    max_val_bytes: usize,
) {
    let name_len = name.len();
    fields.push(FieldRule {
        name: *field_id,
        channel: CHANNEL_QUERY,
        max_bytes: name_len,
        fixed: Some(name.as_bytes().to_vec()),
    });
    wire_fields.push(WireFieldRule {
        name: *field_id,
        channel: CHANNEL_QUERY,
        max_bytes: name_len,
        fixed: Some(name.to_owned()),
    });
    *field_id += 1;

    fields.push(FieldRule {
        name: *field_id,
        channel: CHANNEL_QUERY,
        max_bytes: max_val_bytes,
        fixed: None,
    });
    wire_fields.push(WireFieldRule {
        name: *field_id,
        channel: CHANNEL_QUERY,
        max_bytes: max_val_bytes,
        fixed: None,
    });
    *field_id += 1;
}

/// Appends the canonical two-field header rule pair (`name` then `value`) on
/// `CHANNEL_HEADER` so `fetch-boundary-checked` binds BOTH header names and
/// header values mathematically.
fn push_header_rules(
    fields: &mut Vec<FieldRule>,
    wire_fields: &mut Vec<WireFieldRule>,
    field_id: &mut usize,
    name: &str,
    max_val_bytes: usize,
    fixed_val: Option<&str>,
) {
    let lower_name = name.to_ascii_lowercase();
    let name_len = lower_name.len();
    fields.push(FieldRule {
        name: *field_id,
        channel: CHANNEL_HEADER,
        max_bytes: name_len,
        fixed: Some(lower_name.as_bytes().to_vec()),
    });
    wire_fields.push(WireFieldRule {
        name: *field_id,
        channel: CHANNEL_HEADER,
        max_bytes: name_len,
        fixed: Some(lower_name),
    });
    *field_id += 1;

    fields.push(FieldRule {
        name: *field_id,
        channel: CHANNEL_HEADER,
        max_bytes: max_val_bytes,
        fixed: fixed_val.map(|s| s.as_bytes().to_vec()),
    });
    wire_fields.push(WireFieldRule {
        name: *field_id,
        channel: CHANNEL_HEADER,
        max_bytes: max_val_bytes,
        fixed: fixed_val.map(str::to_owned),
    });
    *field_id += 1;
}

fn parse_path_segments(path: &str) -> Vec<(bool, String)> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let dynamic = seg.starts_with(':') || (seg.starts_with('{') && seg.ends_with('}'));
            (dynamic, seg.to_owned())
        })
        .collect()
}

/// Derives and verifies the closed `fetch-boundary-checked` policy, plans,
/// per-actor grants, routes, host ops, and capability manifest for a checked
/// Wodget program.
pub fn derive_broker(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
) -> Result<DerivedBroker, Diagnostic> {
    derive_broker_with_neutral(checked, policy, None, &BTreeMap::new())
}

/// Derives and verifies the closed `fetch-boundary-checked` policy, plans,
/// per-actor grants, routes, host ops, and capability manifest, including full
/// `Transport::Neutral` admission and optional concrete neutral transport plans.
pub fn derive_broker_with_neutral(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    neutral_plans: &BTreeMap<String, CheckedPlan>,
) -> Result<DerivedBroker, Diagnostic> {
    // Reject `Trust::ConfinedAdapter` at compile time on the WebAssembly target:
    // WASM bundles ship zero JS confinement compartment (no SES), so running a
    // confined_adapter in the host realm would violate its confinement boundary.
    if let Some(approved) = &checked.neutral {
        for (binding_name, checked_binding) in &approved.bindings {
            if checked_binding.manifest().trust == Trust::ConfinedAdapter {
                return Err(Diagnostic::new(
                    "WASM_UNSUPPORTED_TRUST",
                    format!(
                        "binding `{binding_name}` uses `confined_adapter`, which is not supported on the WebAssembly target (no JS confinement compartment is shipped); use `confined_wasm` for confined providers or `trusted_host` for explicitly trusted host JS"
                    ),
                    0,
                    0,
                ));
            }
        }
    }
    if let Some(pol) = approval {
        for (binding_name, binding_grant) in &pol.bindings {
            if binding_grant.trust == Trust::ConfinedAdapter {
                return Err(Diagnostic::new(
                    "WASM_UNSUPPORTED_TRUST",
                    format!(
                        "approved binding `{binding_name}` uses `confined_adapter`, which is not supported on the WebAssembly target (no JS confinement compartment is shipped); use `confined_wasm` for confined providers or `trusted_host` for explicitly trusted host JS"
                    ),
                    0,
                    0,
                ));
            }
        }
    }

    let mut grouped: BTreeMap<RouteGroupKey, RouteSpec> = BTreeMap::new();
    let mut host_ops: BTreeMap<String, HostOpConfig> = BTreeMap::new();
    let mut op_to_binding: BTreeMap<String, String> = BTreeMap::new();
    let mut op_to_export: BTreeMap<String, String> = BTreeMap::new();
    let mut op_to_transport: BTreeMap<String, String> = BTreeMap::new();

    for (op_name, binding) in &checked.deployment.operations {
        let op_kind = checked
            .authority
            .operations
            .get(op_name)
            .map_or(OperationKind::Query, |op| op.kind);
        let kind_code = op_kind_code(op_kind);
        let transport_name = transport_str(&binding.transport).to_owned();
        op_to_transport.insert(op_name.clone(), transport_name.clone());

        if binding.transport == Transport::Host {
            let binding_name = policy
                .and_then(|p| p.operations.get(op_name))
                .map(|op| op.binding.clone())
                .unwrap_or_else(|| op_name.clone());
            op_to_binding.insert(op_name.clone(), binding_name);
            op_to_export.insert(op_name.clone(), op_name.clone());
            if let Some(adapter) = &binding.adapter {
                host_ops.insert(
                    op_name.clone(),
                    HostOpConfig {
                        adapter: adapter.clone(),
                        kind: op_kind_str(op_kind).to_owned(),
                        configuration: binding.configuration.clone(),
                    },
                );
            }
            continue;
        }

        if binding.transport == Transport::Neutral {
            let Some(approved) = &checked.neutral else {
                return Err(Diagnostic::new(
                    "WASM_NEUTRAL_UNADMITTED",
                    format!(
                        "operation `{op_name}` uses neutral transport without admitted provider-neutral inputs"
                    ),
                    0,
                    0,
                ));
            };
            let Some(resolution) = approved.resolutions.get(op_name) else {
                // Unused neutral operation: no actor uses it, so confer no route or authority.
                let binding_name = binding
                    .configuration
                    .as_ref()
                    .and_then(|c| c.get("binding"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| op_name.clone());
                op_to_binding.insert(op_name.clone(), binding_name);
                op_to_export.insert(op_name.clone(), op_name.clone());
                continue;
            };
            let checked_binding = approved.bindings.get(&resolution.binding).ok_or_else(|| {
                Diagnostic::new(
                    "WASM_NEUTRAL_BINDING",
                    format!(
                        "missing admitted neutral binding `{}` for operation `{op_name}`",
                        resolution.binding
                    ),
                    0,
                    0,
                )
            })?;
            let manifest = checked_binding.manifest();
            let export = manifest.exports.get(&resolution.export).ok_or_else(|| {
                Diagnostic::new(
                    "WASM_NEUTRAL_EXPORT",
                    format!(
                        "missing export `{}` on neutral binding `{}`",
                        resolution.export, resolution.binding
                    ),
                    0,
                    0,
                )
            })?;
            let contract_limits = approved
                .contracts
                .get(&export.contract_digest)
                .and_then(|c| c.contract().operations.get(&export.operation))
                .map(|o| o.limits);

            op_to_binding.insert(op_name.clone(), resolution.binding.clone());
            op_to_export.insert(op_name.clone(), resolution.export.clone());

            let transport_port = export
                .ports
                .values()
                .find(|p| p.family == EffectFamily::Transport && p.direction == Direction::Egress);

            let (
                path,
                method_code,
                credentials,
                request_bytes,
                response_bytes,
                deadline_ms,
                stream_limits,
                neutral_responses,
                credential_headers,
                path_segments,
                query_rules,
                header_rules,
                is_ndjson,
                destination,
                origin,
                local_only,
                plan_digest,
            ) = if let Some(port) = transport_port {
                let checked_plan = neutral_plans.get(&port.plan_digest).ok_or_else(|| {
                    Diagnostic::new(
                        "WASM_NEUTRAL_PLAN_REQUIRED",
                        format!(
                            "operation `{op_name}` (export `{}` on binding `{}`) requires an explicit approved neutral transport plan with digest `{}`",
                            resolution.export, resolution.binding, port.plan_digest
                        ),
                        0,
                        0,
                    )
                })?;
                if checked_plan.digest() != port.plan_digest {
                    return Err(Diagnostic::new(
                        "WASM_NEUTRAL_PLAN_DIGEST_MISMATCH",
                        format!(
                            "neutral transport plan digest mismatch for operation `{op_name}`: expected `{}`, got `{}`",
                            port.plan_digest,
                            checked_plan.digest()
                        ),
                        0,
                        0,
                    ));
                }
                let t = checked_plan.plan().transport.as_ref().ok_or_else(|| {
                    Diagnostic::new(
                        "WASM_NEUTRAL_PLAN_REQUIRED",
                        format!(
                            "neutral plan `{}` for operation `{op_name}` does not declare a transport section",
                            port.plan_digest
                        ),
                        0,
                        0,
                    )
                })?;
                if !is_canonical_origin(&t.origin) || t.origin != port.destination {
                    return Err(Diagnostic::new(
                        "WASM_NEUTRAL_ORIGIN_INVALID",
                        format!(
                            "neutral transport plan origin `{}` for operation `{op_name}` is invalid or does not match approved destination `{}`",
                            t.origin, port.destination
                        ),
                        0,
                        0,
                    ));
                }
                let mut credential_headers = BTreeMap::new();
                for (k, &v) in &t.credential_headers {
                    let lower = k.to_ascii_lowercase();
                    if v == 0
                        || credential_headers.insert(lower.clone(), v).is_some()
                        || t.headers.keys().any(|hk| hk.eq_ignore_ascii_case(&lower))
                    {
                        return Err(Diagnostic::new(
                            "WASM_NEUTRAL_CREDENTIAL_HEADERS_INVALID",
                            format!(
                                "neutral transport plan for operation `{op_name}` has invalid or conflicting credential header `{lower}`"
                            ),
                            0,
                            0,
                        ));
                    }
                }
                let method_code = neutral_method_code(t.method);
                let credentials = match t.credentials {
                    NeutralCredentials::Omit => 0,
                    NeutralCredentials::SameOrigin => 1,
                };
                let mut segs = Vec::with_capacity(t.path.len());
                let mut path_str = String::new();
                for seg in &t.path {
                    match seg {
                        NeutralSegment::Literal { value } => {
                            path_str.push('/');
                            path_str.push_str(value);
                            segs.push((false, value.clone()));
                        }
                        NeutralSegment::Parameter { name } => {
                            path_str.push_str("/{");
                            path_str.push_str(name);
                            path_str.push('}');
                            segs.push((true, format!("{{{name}}}")));
                        }
                    }
                }
                let query_rules: Vec<QueryParamSpec> = t
                    .query
                    .iter()
                    .map(|(k, &max_val)| QueryParamSpec {
                        name: k.clone(),
                        required: true,
                        max_bytes: max_val,
                    })
                    .collect();
                let header_rules: Vec<HeaderSpec> = t
                    .headers
                    .iter()
                    .map(|(k, h)| match h {
                        NeutralHeader::Fixed { value } => HeaderSpec {
                            name: k.to_ascii_lowercase(),
                            max_bytes: value.len(),
                            fixed: Some(value.clone()),
                        },
                        NeutralHeader::Text { max_bytes } => HeaderSpec {
                            name: k.to_ascii_lowercase(),
                            max_bytes: *max_bytes,
                            fixed: None,
                        },
                    })
                    .collect();
                let complete_buffered_v2 =
                    checked_plan.plan().schema_version == 2 && t.stream.is_none();
                let req_bytes = t.request_bytes;
                let resp_bytes = if complete_buffered_v2 && t.response_bytes == 0 {
                    0
                } else if t.response_bytes > 0 {
                    t.response_bytes
                } else {
                    contract_limits.map(|l| l.bytes).unwrap_or(0)
                };
                let is_ndjson = op_kind == OperationKind::Stream || t.stream.is_some();
                let deadline_ms = Some(t.deadline_ms);
                let max_items = contract_limits.and_then(|l| (l.items > 0).then_some(l.items));
                let stream_limits = t.stream.as_ref().map(|s| NeutralStreamLimits {
                    max_chunks: s.chunks,
                    max_chunk_bytes: s.chunk_bytes,
                    max_items,
                    max_bytes: resp_bytes,
                    staging_bytes: s.staging_bytes,
                });
                let neutral_responses: Vec<NeutralResponseRule> = t
                    .evaluator
                    .rules
                    .iter()
                    .map(|rule| {
                        let completion = match &rule.completion {
                            NeutralConstraint::Ok { variant } => NeutralResponseCompletion {
                                tag: "ok".to_owned(),
                                variant: variant.clone(),
                                code: None,
                            },
                            NeutralConstraint::End {} => NeutralResponseCompletion {
                                tag: "end".to_owned(),
                                variant: None,
                                code: None,
                            },
                            NeutralConstraint::Failed { code } => NeutralResponseCompletion {
                                tag: "failed".to_owned(),
                                variant: None,
                                code: Some(failure_code_str(*code).to_owned()),
                            },
                        };
                        NeutralResponseRule {
                            status: rule.status,
                            body_sha256: rule.body_sha256.clone(),
                            headers: rule.headers.clone(),
                            verdict: neutral_verdict_str(rule.verdict).to_owned(),
                            completion,
                        }
                    })
                    .collect();
                (
                    path_str,
                    method_code,
                    credentials,
                    req_bytes,
                    resp_bytes,
                    deadline_ms,
                    stream_limits,
                    neutral_responses,
                    credential_headers,
                    segs,
                    query_rules,
                    header_rules,
                    is_ndjson,
                    Some(port.destination.clone()),
                    Some(t.origin.clone()),
                    false,
                    Some(port.plan_digest.clone()),
                )
            } else {
                // Local-only neutral capability (no transport port): confer ZERO transport
                // authority using the uninhabited broker plan sentinel (`method=255`,
                // `credentials=255`, `origin=0`, `request_bytes=0`) so Call/Return work
                // while `Issue` is mathematically impossible.
                (
                    String::new(),
                    METHOD_NONE,
                    CREDENTIALS_NONE,
                    0,
                    contract_limits.map(|l| l.bytes).unwrap_or(0),
                    None,
                    None,
                    Vec::new(),
                    BTreeMap::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    op_kind == OperationKind::Stream,
                    None,
                    None,
                    true,
                    None,
                )
            };

            let method_str = http_method_name(method_code).to_owned();
            let origin_key = origin.clone().unwrap_or_default();
            let key = RouteGroupKey {
                transport: "neutral".to_owned(),
                binding: resolution.binding.clone(),
                export: resolution.export.clone(),
                origin: origin_key,
                method: method_str,
                path: path.clone(),
                plan_digest: plan_digest.clone().unwrap_or_default(),
            };
            let entry = grouped.entry(key).or_insert_with(|| RouteSpec {
                binding: resolution.binding.clone(),
                export: Some(resolution.export.clone()),
                transport: "neutral".to_owned(),
                destination,
                origin,
                local_only,
                plan_digest,
                path,
                method_code,
                credentials,
                kind_code,
                is_ndjson,
                request_bytes,
                response_bytes,
                max_response_headers: (!local_only).then(crate::limits::provider_headers),
                deadline_ms,
                stream_limits,
                neutral_responses,
                credential_headers,
                path_segments,
                query_rules,
                header_rules,
                wire_plan: None,
                ops: BTreeSet::new(),
            });
            entry.ops.insert(op_name.clone());
            continue;
        }

        if !matches!(
            binding.transport,
            Transport::Json | Transport::Ndjson | Transport::Wire
        ) {
            continue;
        }

        let binding_name = policy
            .and_then(|p| p.operations.get(op_name))
            .map(|op| op.binding.clone())
            .unwrap_or_else(|| op_name.clone());
        op_to_binding.insert(op_name.clone(), binding_name.clone());
        op_to_export.insert(op_name.clone(), op_name.clone());

        if binding.transport == Transport::Wire {
            let wire_cfg: wire::Plan = binding
                .configuration
                .clone()
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or_else(|| {
                    Diagnostic::new(
                        "WASM_WIRE_PLAN",
                        format!("invalid wire plan configuration for operation `{op_name}`"),
                        0,
                        0,
                    )
                })?;
            let method_code = parse_method_code(&wire_cfg.method);
            let path_segments = parse_path_segments(&binding.path);
            let input_ty = checked
                .authority
                .operations
                .get(op_name)
                .map(|op| &op.input)
                .or_else(|| {
                    checked
                        .program
                        .operations
                        .iter()
                        .find(|op| op.name == *op_name)
                        .map(|op| &op.input)
                });
            let wire_input_fields = input_ty.and_then(|ty| match ty {
                Type::Record(rec_name) => checked.schemas.get(rec_name),
                _ => None,
            });
            let wire_input_record = input_ty.and_then(|ty| match ty {
                Type::Record(rec_name) => {
                    checked.program.records.iter().find(|r| &r.name == rec_name)
                }
                _ => None,
            });
            let query_rules: Vec<QueryParamSpec> = wire_cfg
                .parameters
                .iter()
                .filter(|p| p.location == wire::Location::Query)
                .map(|p| {
                    let field_ty = wire_input_fields
                        .and_then(|fields| fields.get(&p.field))
                        .or_else(|| {
                            wire_input_record.and_then(|rec| {
                                rec.fields.iter().find(|f| f.name == p.field).map(|f| &f.ty)
                            })
                        });
                    let required = !matches!(field_ty, Some(Type::Option(_)));
                    QueryParamSpec {
                        name: p.name.clone(),
                        required,
                        max_bytes: wire_cfg.request_bytes.min(WIRE_MAX_ROUTE_URL_BYTES),
                    }
                })
                .collect();
            let has_body = method_code != METHOD_GET && wire_cfg.body.is_some();
            let mut header_rules = Vec::new();
            if has_body {
                header_rules.push(HeaderSpec {
                    name: "content-type".to_owned(),
                    max_bytes: "application/json".len(),
                    fixed: Some("application/json".to_owned()),
                });
            }
            let request_bytes = wire_cfg.request_bytes;
            let response_bytes = wire_cfg.response_bytes;
            let lowered_wire = WireRequestPlan {
                schema_version: wire_cfg.schema_version,
                path_template: binding.path.clone(),
                parameters: wire_cfg
                    .parameters
                    .iter()
                    .map(|p| WireParamMapping {
                        field: p.field.clone(),
                        location: match p.location {
                            wire::Location::Path => "path".to_owned(),
                            wire::Location::Query => "query".to_owned(),
                        },
                        name: p.name.clone(),
                    })
                    .collect(),
                body: wire_cfg.body.as_ref().map(|b| WireBodyPlan {
                    field: b.field.clone(),
                    root: b.root,
                    nonempty: b.nonempty,
                }),
                responses: wire_cfg
                    .responses
                    .iter()
                    .map(|r| WireResponseRule {
                        status: r.status,
                        variant: r.variant.clone(),
                        body: match r.body {
                            wire::ResponseBody::Json => "json".to_owned(),
                            wire::ResponseBody::Empty => "empty".to_owned(),
                            wire::ResponseBody::Discard => "discard".to_owned(),
                        },
                        effect: match r.effect {
                            wire::Effect::Applied => "applied".to_owned(),
                            wire::Effect::NotApplied => "not_applied".to_owned(),
                        },
                    })
                    .collect(),
                response_bytes: wire_cfg.response_bytes,
            };

            let method_str = http_method_name(method_code).to_owned();
            // Keep each Wire operation's route distinct so query/body/response plans never collide.
            let key = RouteGroupKey {
                transport: "wire".to_owned(),
                binding: binding_name.clone(),
                export: op_name.clone(),
                origin: String::new(),
                method: method_str,
                path: binding.path.clone(),
                plan_digest: String::new(),
            };
            let entry = grouped.entry(key).or_insert_with(|| RouteSpec {
                binding: binding_name,
                export: Some(op_name.clone()),
                transport: "wire".to_owned(),
                destination: None,
                origin: None,
                local_only: false,
                plan_digest: None,
                path: binding.path.clone(),
                method_code,
                credentials: 0,
                kind_code,
                is_ndjson: false,
                request_bytes,
                response_bytes,
                max_response_headers: None,
                deadline_ms: None,
                stream_limits: None,
                neutral_responses: Vec::new(),
                credential_headers: BTreeMap::new(),
                path_segments,
                query_rules,
                header_rules,
                wire_plan: Some(lowered_wire),
                ops: BTreeSet::new(),
            });
            entry.ops.insert(op_name.clone());
            continue;
        }

        // Json / Ndjson (POST same-origin)
        let method_code = METHOD_POST;
        let is_ndjson = binding.transport == Transport::Ndjson || op_kind == OperationKind::Stream;
        let request_bytes = if binding.path.starts_with("/site-api/") {
            524_288
        } else {
            65_536
        };
        let path_segments = parse_path_segments(&binding.path);
        let header_rules = vec![HeaderSpec {
            name: "content-type".to_owned(),
            max_bytes: "application/json".len(),
            fixed: Some("application/json".to_owned()),
        }];
        let method_str = http_method_name(method_code).to_owned();
        let key = RouteGroupKey {
            transport: transport_name.clone(),
            binding: binding_name.clone(),
            export: String::new(),
            origin: String::new(),
            method: method_str,
            path: binding.path.clone(),
            plan_digest: String::new(),
        };
        let entry = grouped.entry(key).or_insert_with(|| RouteSpec {
            binding: binding_name,
            export: None,
            transport: transport_name,
            destination: None,
            origin: None,
            local_only: false,
            plan_digest: None,
            path: binding.path.clone(),
            method_code,
            credentials: 0,
            kind_code,
            is_ndjson,
            request_bytes,
            response_bytes: DEFAULT_JSON_RESPONSE_BYTES,
            max_response_headers: None,
            deadline_ms: None,
            stream_limits: None,
            neutral_responses: Vec::new(),
            credential_headers: BTreeMap::new(),
            path_segments,
            query_rules: Vec::new(),
            header_rules,
            wire_plan: None,
            ops: BTreeSet::new(),
        });
        if kind_code == KIND_MUTATION {
            entry.kind_code = KIND_MUTATION;
        } else if kind_code == KIND_STREAM && entry.kind_code != KIND_MUTATION {
            entry.kind_code = KIND_STREAM;
        }
        if is_ndjson {
            entry.is_ndjson = true;
        }
        if request_bytes > entry.request_bytes {
            entry.request_bytes = request_bytes;
        }
        entry.ops.insert(op_name.clone());
    }

    // Build deterministic injective numeric IDs for operations, bindings, and exports.
    let all_ops: BTreeSet<String> = checked
        .deployment
        .operations
        .keys()
        .cloned()
        .chain(checked.authority.operations.keys().cloned())
        .collect();
    let op_ids: BTreeMap<String, usize> = all_ops
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, 100 + i))
        .collect();

    let mut all_bindings: BTreeSet<String> = op_to_binding.values().cloned().collect();
    if let Some(pol) = approval {
        all_bindings.extend(pol.bindings.keys().cloned());
    }
    let binding_ids: BTreeMap<String, usize> = all_bindings
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, 1000 + i))
        .collect();

    let mut all_exports: BTreeSet<(String, String)> = BTreeSet::new();
    for (op_name, binding_name) in &op_to_binding {
        let exp = op_to_export
            .get(op_name)
            .cloned()
            .unwrap_or_else(|| op_name.clone());
        all_exports.insert((binding_name.clone(), exp));
    }
    if let Some(pol) = approval {
        for (bname, bgrant) in &pol.bindings {
            for ename in bgrant.exports.keys() {
                all_exports.insert((bname.clone(), ename.clone()));
            }
        }
    }
    let export_ids: BTreeMap<(String, String), usize> = all_exports
        .into_iter()
        .enumerate()
        .map(|(i, pair)| (pair, 2000 + i))
        .collect();

    // Assign deterministic injective numeric origin IDs (`2, 3, ...`) for every
    // distinct approved third-party origin. `ORIGIN_SAME = 1` is reserved strictly
    // for same-origin routes, and `ORIGIN_NONE = 0` for unapproved / local-only.
    let distinct_origins: BTreeSet<String> =
        grouped.values().filter_map(|g| g.origin.clone()).collect();
    let origins: BTreeMap<String, usize> = distinct_origins
        .into_iter()
        .enumerate()
        .map(|(i, orig)| (orig, ORIGIN_SAME + 1 + i))
        .collect();

    // Build concrete dispatch Plans and RouteRules.
    let mut plans = Vec::new();
    let mut routes = Vec::new();
    let mut op_to_slot = BTreeMap::new();

    for (slot, (_, group)) in grouped.into_iter().enumerate() {
        let (origin_id, plan_method, plan_credentials, plan_request_bytes, fields, wire_fields) =
            if group.local_only {
                (
                    ORIGIN_NONE,
                    METHOD_NONE,
                    CREDENTIALS_NONE,
                    0usize,
                    Vec::new(),
                    Vec::new(),
                )
            } else {
                let mut fields = Vec::new();
                let mut wire_fields = Vec::new();
                let mut field_id = 0usize;

                for (dynamic_seg, seg) in &group.path_segments {
                    let max_bytes = if *dynamic_seg {
                        if group.transport == "wire" {
                            group.request_bytes.min(WIRE_MAX_ROUTE_URL_BYTES)
                        } else if group.transport == "neutral" {
                            let max_path_val = crate::limits::provider_path_value_bytes();
                            if group.request_bytes > 0 {
                                group.request_bytes.min(max_path_val)
                            } else {
                                max_path_val
                            }
                        } else {
                            group.request_bytes.min(WIRE_MAX_ROUTE_URL_BYTES)
                        }
                    } else {
                        seg.len()
                    };
                    let fixed = (!dynamic_seg).then(|| seg.clone());
                    fields.push(FieldRule {
                        name: field_id,
                        channel: CHANNEL_PATH,
                        max_bytes,
                        fixed: fixed.as_ref().map(|s| s.as_bytes().to_vec()),
                    });
                    wire_fields.push(WireFieldRule {
                        name: field_id,
                        channel: CHANNEL_PATH,
                        max_bytes,
                        fixed,
                    });
                    field_id += 1;
                }

                for qr in &group.query_rules {
                    let broker_max_bytes = if qr.required {
                        qr.max_bytes
                    } else {
                        // Optional Wire query values carry a 1-byte printable ASCII presence
                        // prefix (`'-'` for absent, `'='` for present) so broker admission
                        // distinguishes absent from present-empty.
                        qr.max_bytes.saturating_add(1)
                    };
                    push_query_rules(
                        &mut fields,
                        &mut wire_fields,
                        &mut field_id,
                        &qr.name,
                        broker_max_bytes,
                    );
                }

                for hdr in &group.header_rules {
                    push_header_rules(
                        &mut fields,
                        &mut wire_fields,
                        &mut field_id,
                        &hdr.name,
                        hdr.max_bytes,
                        hdr.fixed.as_deref(),
                    );
                }

                let origin_id = group
                    .origin
                    .as_ref()
                    .and_then(|o| origins.get(o).copied())
                    .unwrap_or(ORIGIN_SAME);

                let plan_request_bytes = if group.transport == "neutral" {
                    if group.request_bytes == 0 {
                        // Revision-2 buffered neutral plans use 0 for uncapped transport
                        // `request_bytes`; use `u32::MAX` for the broker's u32-encoded
                        // `Plan.request_bytes` while `checkRequestByteBudget` still enforces
                        // `NEUTRAL_MAX_TRANSPORT_URL_BYTES = 65536`.
                        u32::MAX as usize
                    } else {
                        group.request_bytes.min(u32::MAX as usize)
                    }
                } else if group.transport == "wire" {
                    // Wire charges `utf8(pathname + search) + utf8(body) <= wire_cfg.request_bytes`
                    // without charging fixed headers (`content-type: application/json`) or absent
                    // optional query presence tags (`name` + `'-'`). Add only that deterministic
                    // broker-field overhead to `Plan.request_bytes` while keeping
                    // `RouteRule.request_bytes` equal to exact `wire_cfg.request_bytes`.
                    let wire_broker_overhead: usize = group
                        .query_rules
                        .iter()
                        .filter(|q| !q.required)
                        .map(|q| q.name.len().saturating_add(1))
                        .sum::<usize>()
                        .saturating_add(
                            group
                                .header_rules
                                .iter()
                                .map(|h| h.name.len().saturating_add(h.max_bytes))
                                .sum::<usize>(),
                        );
                    group
                        .request_bytes
                        .saturating_add(wire_broker_overhead)
                        .min(u32::MAX as usize)
                } else {
                    group.request_bytes.min(u32::MAX as usize)
                };

                (
                    origin_id,
                    group.method_code,
                    group.credentials,
                    plan_request_bytes,
                    fields,
                    wire_fields,
                )
            };

        plans.push(Plan {
            origin: origin_id,
            method: plan_method,
            credentials: plan_credentials,
            request_bytes: plan_request_bytes,
            fields,
        });

        for op in &group.ops {
            op_to_slot.insert(op.clone(), slot);
        }

        let rep_op = group.ops.iter().next().cloned().unwrap_or_default();
        let rep_cap_id = op_ids.get(&rep_op).copied().unwrap_or(100 + slot);
        let rep_binding_id = binding_ids
            .get(&group.binding)
            .copied()
            .unwrap_or(1000 + slot);
        let rep_export_name = group
            .export
            .clone()
            .or_else(|| op_to_export.get(&rep_op).cloned())
            .unwrap_or_else(|| rep_op.clone());
        let rep_export_id = export_ids
            .get(&(group.binding.clone(), rep_export_name))
            .copied()
            .unwrap_or(2000 + slot);

        routes.push(RouteRule {
            slot,
            binding: group.binding,
            export: group.export,
            transport: Some(group.transport),
            destination: group.destination,
            origin: group.origin,
            local_only: group.local_only,
            plan_digest: group.plan_digest,
            path: group.path,
            method: http_method_name(plan_method).to_owned(),
            method_code: plan_method,
            kind: if group.kind_code == KIND_STREAM {
                "stream".to_owned()
            } else if group.kind_code == KIND_MUTATION {
                "mutation".to_owned()
            } else {
                "query".to_owned()
            },
            ndjson: group.is_ndjson,
            operations: group.ops.into_iter().collect(),
            request_bytes: group.request_bytes,
            response_bytes: group.response_bytes,
            max_response_headers: group.max_response_headers,
            query_params: group.query_rules,
            deadline_ms: group.deadline_ms,
            stream_limits: group.stream_limits,
            neutral_responses: group.neutral_responses,
            credential_headers: group.credential_headers,
            // Representative grant updated below once per-actor grants are derived.
            grant: WireGrant {
                actor: ACTOR_DEFAULT,
                capability: rep_cap_id,
                binding: rep_binding_id,
                export: rep_export_id,
                plan: slot,
                kind: group.kind_code,
            },
            plan: WirePlan {
                origin: origin_id,
                method: plan_method,
                credentials: plan_credentials,
                request_bytes: plan_request_bytes,
                fields: wire_fields,
            },
            wire_plan: group.wire_plan,
        });
    }

    // Map actor name -> 1-based actor_id (`actor_idx + 1`).
    let actor_name_to_id: BTreeMap<&str, usize> = checked
        .ir
        .actors
        .iter()
        .enumerate()
        .map(|(idx, actor)| (actor.name.as_str(), idx + 1))
        .collect();

    // 1. Derive `declared` grants strictly from each actor's actual `uses` in the program IR.
    let mut declared: Vec<Grant> = Vec::new();
    let mut declared_meta: Vec<(String, String)> = Vec::new(); // (actor_name, op_name)
    let mut declared_binding_ops: BTreeMap<String, (String, BTreeSet<String>, BTreeSet<String>)> =
        BTreeMap::new();

    for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
        let actor_id = actor_idx + 1;
        let unique_uses: BTreeSet<&str> = actor.uses.iter().map(String::as_str).collect();
        let mut actor_route_ops: Vec<(usize, &str)> = Vec::new();
        for op_name in unique_uses {
            let Some(deployment_binding) = checked.deployment.operations.get(op_name) else {
                continue;
            };
            let binding_name = op_to_binding
                .get(op_name)
                .cloned()
                .unwrap_or_else(|| op_name.to_owned());
            let transport_name = transport_str(&deployment_binding.transport).to_owned();
            let cap_entry = declared_binding_ops
                .entry(binding_name)
                .or_insert_with(|| (transport_name, BTreeSet::new(), BTreeSet::new()));
            cap_entry.1.insert(op_name.to_owned());
            cap_entry.2.insert(actor.name.clone());

            if let Some(&slot) = op_to_slot.get(op_name) {
                actor_route_ops.push((slot, op_name));
            }
        }
        actor_route_ops.sort_unstable();
        for (slot, op_name) in actor_route_ops {
            let binding_name = op_to_binding
                .get(op_name)
                .cloned()
                .unwrap_or_else(|| op_name.to_owned());
            let op_kind = checked
                .program
                .operations
                .iter()
                .find(|o| o.name == op_name)
                .map_or(OperationKind::Query, |o| o.kind);
            let export_name = op_to_export
                .get(op_name)
                .cloned()
                .unwrap_or_else(|| op_name.to_owned());
            let grant = Grant {
                actor: actor_id,
                capability: op_ids[op_name],
                binding: binding_ids[&binding_name],
                export: export_ids[&(binding_name, export_name)],
                plan: slot,
                kind: op_kind_code(op_kind),
            };
            declared.push(grant);
            declared_meta.push((actor.name.clone(), op_name.to_owned()));
        }
    }

    // 2. Derive `approved` grants INDEPENDENTLY from the operator policy (`checked.authority.actors`,
    //    `policy`, and independent neutral `approval` / admitted neutral bindings).
    //    NEVER copy `declared` into `approved`.
    let mut approved: Vec<Grant> = Vec::new();
    let mut approved_binding_ops: BTreeMap<String, (String, BTreeSet<String>, BTreeSet<String>)> =
        BTreeMap::new();

    for (actor_name, actor_policy) in checked.authority.actors {
        let Some(&actor_id) = actor_name_to_id.get(actor_name.as_str()) else {
            continue;
        };
        let unique_approved: BTreeSet<&str> =
            actor_policy.uses.iter().map(String::as_str).collect();
        for op_name in unique_approved {
            let Some(auth_op) = checked.authority.operations.get(op_name) else {
                continue;
            };
            let Some(deployment_binding) = checked.deployment.operations.get(op_name) else {
                continue;
            };
            let transport_name = transport_str(&deployment_binding.transport).to_owned();

            let (binding_name, export_name, approved_kind) = if deployment_binding.transport
                == Transport::Neutral
            {
                if let Some(boundary_pol) = approval {
                    let Some(use_grant) = boundary_pol
                        .actors
                        .get(actor_name)
                        .and_then(|ops| ops.get(op_name))
                    else {
                        // Operator neutral approval did not grant this actor/op.
                        continue;
                    };
                    let Some(binding_grant) = boundary_pol.bindings.get(&use_grant.binding) else {
                        continue;
                    };
                    let Some(export_grant) = binding_grant.exports.get(&use_grant.export) else {
                        continue;
                    };
                    (
                        use_grant.binding.clone(),
                        use_grant.export.clone(),
                        neutral_kind_code(export_grant.kind),
                    )
                } else if let Some(neutral_approved) = &checked.neutral {
                    let Some(req) = neutral_approved
                        .requirements
                        .operations
                        .iter()
                        .find(|r| r.actor == *actor_name && r.capability == op_name)
                    else {
                        continue;
                    };
                    (
                        req.binding.clone(),
                        req.export.clone(),
                        neutral_kind_code(req.kind),
                    )
                } else {
                    continue;
                }
            } else {
                let bname = policy
                    .and_then(|p| p.operations.get(op_name))
                    .map(|o| o.binding.clone())
                    .or_else(|| op_to_binding.get(op_name).cloned())
                    .unwrap_or_else(|| op_name.to_owned());
                (bname, op_name.to_owned(), op_kind_code(auth_op.kind))
            };

            let cap_entry = approved_binding_ops
                .entry(binding_name.clone())
                .or_insert_with(|| (transport_name, BTreeSet::new(), BTreeSet::new()));
            cap_entry.1.insert(op_name.to_owned());
            cap_entry.2.insert(actor_name.clone());

            let Some(&slot) = op_to_slot.get(op_name) else {
                continue;
            };
            let Some(&cap_id) = op_ids.get(op_name) else {
                continue;
            };
            let Some(&bind_id) = binding_ids.get(&binding_name) else {
                continue;
            };
            let Some(&exp_id) = export_ids.get(&(binding_name, export_name)) else {
                continue;
            };
            approved.push(Grant {
                actor: actor_id,
                capability: cap_id,
                binding: bind_id,
                export: exp_id,
                plan: slot,
                kind: approved_kind,
            });
        }
    }

    // 3. Match every declared grant to its independent approved slot and verify
    //    the complete effect plan via Verus-verified `check_plan`.
    let mut effects = Vec::with_capacity(declared.len());
    let mut actor_grants = Vec::with_capacity(declared.len());
    let mut route_first_grant: BTreeMap<usize, WireGrant> = BTreeMap::new();

    for (declared_slot, (&grant, (actor_name, op_name))) in
        declared.iter().zip(declared_meta.iter()).enumerate()
    {
        let approved_slot = approved.iter().position(|g| *g == grant).ok_or_else(|| {
            Diagnostic::new(
                "WASM_BROKER_PLAN",
                format!(
                    "declared grant for actor `{actor_name}` operation `{op_name}` is not approved by operator policy"
                ),
                0,
                0,
            )
        })?;
        effects.push(Effect::Invoke {
            grant,
            declared_slot,
            approved_slot,
        });
        let wire_grant = WireGrant::from(grant);
        route_first_grant
            .entry(grant.plan)
            .or_insert_with(|| wire_grant.clone());
        actor_grants.push(ActorGrantEntry {
            actor: grant.actor,
            actor_name: actor_name.clone(),
            operation: op_name.clone(),
            route_slot: grant.plan,
            declared_slot,
            approved_slot,
            grant: wire_grant,
        });
    }

    for route in &mut routes {
        if let Some(first) = route_first_grant.get(&route.slot) {
            route.grant = first.clone();
        }
    }

    let broker_policy = BrokerPolicy { declared, approved };
    let verdict = check_plan(&broker_policy, &effects, effects.len().saturating_add(16));
    if verdict != Verdict::Accepted {
        return Err(Diagnostic::new(
            "WASM_BROKER_PLAN",
            format!("derived broker policy rejected by verified check_plan: {verdict:?}"),
            0,
            0,
        ));
    }

    // 4. Build declared & approved capability binding manifests independently.
    let build_cap_entries =
        |map: BTreeMap<String, (String, BTreeSet<String>, BTreeSet<String>)>,
         is_approved: bool|
         -> Vec<CapabilityBindingEntry> {
            let mut entries = Vec::with_capacity(map.len());
            for (binding_name, (transport, ops, actors)) in map {
                let mut trust = if transport == "host" {
                    "host_builtin".to_owned()
                } else {
                    "direct_broker".to_owned()
                };
                let mut source_digest = None;
                let mut binding_digest = None;
                let mut allowed_imports = Vec::new();

                if let Some(neutral) = &checked.neutral
                    && let Some(checked_binding) = neutral.bindings.get(&binding_name)
                {
                    let manifest = checked_binding.manifest();
                    let resolved_trust = if is_approved {
                        approval
                            .and_then(|p| p.bindings.get(&binding_name))
                            .map_or(manifest.trust, |bg| bg.trust)
                    } else {
                        manifest.trust
                    };
                    trust = match resolved_trust {
                        Trust::TrustedHost => "trusted_host",
                        Trust::ConfinedAdapter => "confined_adapter",
                        Trust::ConfinedWasm => "confined_wasm",
                    }
                    .to_owned();
                    source_digest = manifest.source_digest.clone();
                    binding_digest = Some(if is_approved {
                        approval
                            .and_then(|p| p.bindings.get(&binding_name))
                            .map_or_else(
                                || checked_binding.digest().to_owned(),
                                |bg| bg.digest.clone(),
                            )
                    } else {
                        checked_binding.digest().to_owned()
                    });
                    allowed_imports = manifest.allowed_imports.clone();
                }

                entries.push(CapabilityBindingEntry {
                    binding: binding_name,
                    operations: ops.into_iter().collect(),
                    actors: actors.into_iter().collect(),
                    trust,
                    transport,
                    source_digest,
                    binding_digest,
                    allowed_imports,
                });
            }
            entries
        };

    let capabilities = CapabilityManifest {
        declared: build_cap_entries(declared_binding_ops, false),
        approved: build_cap_entries(approved_binding_ops, true),
    };

    // 5. Build actor identity & actor-scoped approved host operations tables
    //    indexed by `actor_idx` (for actor-scoped document links and preferences).
    let mut actor_names = Vec::with_capacity(checked.ir.actors.len());
    let mut actor_host_ops = Vec::with_capacity(checked.ir.actors.len());
    for actor in &checked.ir.actors {
        actor_names.push(actor.name.clone());
        let approved_actor_uses: BTreeSet<&str> = checked
            .authority
            .actors
            .get(&actor.name)
            .map(|a| a.uses.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let scoped_ops: BTreeSet<String> = actor
            .uses
            .iter()
            .filter(|op| {
                host_ops.contains_key(op.as_str()) && approved_actor_uses.contains(op.as_str())
            })
            .cloned()
            .collect();
        actor_host_ops.push(scoped_ops.into_iter().collect());
    }

    let img_origins = crate::backends::web::host_adapters::tile_map_img_origins(checked);

    Ok(DerivedBroker {
        policy: broker_policy,
        plans,
        op_to_slot,
        op_to_binding,
        origins,
        img_origins,
        routes,
        actor_grants,
        actor_names,
        actor_host_ops,
        host_ops,
        capabilities,
    })
}

fn check_source_inventory_pins_via_report(execution: Execution, source_pins: Option<&str>) -> bool {
    let run_check = |pins: Option<&str>| -> bool {
        let probe_src = "app \"pin\" { layout main; actor main { view { <p></p> } } }";
        let Ok(probe_policy) = Policy::from_json(
            r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"operations":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        ) else {
            return false;
        };
        let Ok(program) = crate::parser::parse(probe_src) else {
            return false;
        };
        let Ok(inputs) = crate::providers::neutral::admission::Inputs::validate(
            crate::providers::neutral::admission::Package {
                schema_version: 1,
                contracts: BTreeMap::new(),
                bindings: BTreeMap::new(),
            },
        ) else {
            return false;
        };
        let Ok(approval) = crate::providers::neutral::admission::parse_policy(
            r#"{"schema_version":2,"actors":{},"bindings":{}}"#,
        ) else {
            return false;
        };
        let Ok(pc) = crate::providers::neutral::admission::check(
            &program,
            &probe_policy,
            Profile::Legacy,
            &inputs,
            &approval,
        ) else {
            return false;
        };
        let probe_artifacts = crate::artifacts::Artifacts {
            limits: crate::limits::CompilerLimits::default(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };
        match build_wasm_report(&pc, execution, &probe_artifacts, pins) {
            Ok(report) => !report
                .reasons
                .contains(&FetchProfileReason::SourceInventory),
            Err(_) => false,
        }
    };
    if source_pins.is_some() {
        return run_check(source_pins);
    }
    static BUILTIN_PINS_VALID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BUILTIN_PINS_VALID.get_or_init(|| run_check(None))
}

fn derive_checked_fetch_profile(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    execution: Execution,
    source_pins: Option<&str>,
) -> WasmClassification {
    let mut fetch_profile = if let Some(pc) = provider_checked {
        let mut cls = classify_wasm_checked(pc, execution).expect("wasm execution mode");
        let probe_artifacts = crate::artifacts::Artifacts {
            limits: checked.limits.clone(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };
        match build_wasm_report(pc, execution, &probe_artifacts, source_pins) {
            Ok(report) => {
                cls.status = report.status;
                cls.reasons = report.reasons;
            }
            Err(_) => {
                cls.reasons.insert(FetchProfileReason::SourceInventory);
                cls.status = if cls
                    .reasons
                    .iter()
                    .all(|r| *r == FetchProfileReason::SourceInventory)
                {
                    FetchProfileStatus::Incomplete
                } else {
                    FetchProfileStatus::Ineligible
                };
            }
        }
        cls
    } else {
        let provider_trusts: Vec<Trust> = checked
            .neutral
            .as_ref()
            .map(|n| n.bindings.values().map(|b| b.manifest().trust).collect())
            .unwrap_or_default();
        let mut host_adapters = Vec::new();
        let mut has_legacy_transport = false;
        for binding in checked.deployment.operations.values() {
            match binding.transport {
                Transport::Neutral => (),
                Transport::Host => host_adapters.push(binding.adapter.as_deref()),
                Transport::Wire | Transport::Json | Transport::Ndjson => {
                    has_legacy_transport = true;
                }
            }
        }
        let mut cls = classify_wasm_trusts(
            execution,
            provider_trusts,
            host_adapters,
            has_legacy_transport,
        )
        .expect("wasm execution mode");
        if !check_source_inventory_pins_via_report(execution, source_pins) {
            cls.reasons.insert(FetchProfileReason::SourceInventory);
        }
        cls.status = if cls.reasons.is_empty() {
            FetchProfileStatus::ApplicableConditional
        } else if cls
            .reasons
            .iter()
            .all(|r| *r == FetchProfileReason::SourceInventory)
        {
            FetchProfileStatus::Incomplete
        } else {
            FetchProfileStatus::Ineligible
        };
        cls
    };

    if fetch_profile.status == FetchProfileStatus::Incomplete {
        fetch_profile.claim_summary = "Incomplete for pn3.embed.wasm.confined.v1: compiler/runtime source-pin inventory is stale or unverified.".to_owned();
    }
    fetch_profile
}

/// Extracts the little-endian WIR version header (`app.wir[4..8]`) when present.
pub(crate) fn wir_version_from_bytes(app_wir: &[u8]) -> Option<u32> {
    app_wir
        .get(4..8)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
}

/// Parses and validates a WIR binary header, returning `(wir_version, value_profile)`.
/// Fails closed with `WASM_SLICE_HEADER` on invalid magic, truncated header, or
/// unknown value profile tag.
pub(crate) fn parse_wir_header(
    wir: &[u8],
    label: &str,
) -> Result<(u32, super::ValueProfile), Diagnostic> {
    if wir.len() < 8 {
        return Err(Diagnostic::new(
            "WASM_SLICE_HEADER",
            format!("{label}: WIR header truncated ({} bytes)", wir.len()),
            0,
            0,
        ));
    }
    if &wir[0..4] != super::ir_encode::WIR_MAGIC {
        return Err(Diagnostic::new(
            "WASM_SLICE_HEADER",
            format!("{label}: invalid WIR magic bytes"),
            0,
            0,
        ));
    }
    let version = u32::from_le_bytes(wir[4..8].try_into().expect("4-byte WIR version"));
    let has_profile_byte = version == 6 || version == 8 || version == 9 || version >= 10;
    let profile = if has_profile_byte {
        let Some(&tag) = wir.get(8) else {
            return Err(Diagnostic::new(
                "WASM_SLICE_HEADER",
                format!("{label}: WIR v{version} header truncated before value profile byte"),
                0,
                0,
            ));
        };
        match tag {
            0 => super::ValueProfile::Bounded,
            1 => super::ValueProfile::Complete,
            other => {
                return Err(Diagnostic::new(
                    "WASM_SLICE_HEADER",
                    format!("{label}: unknown WIR v{version} value profile tag {other}"),
                    0,
                    0,
                ));
            }
        }
    } else {
        super::ValueProfile::Bounded
    };
    Ok((version, profile))
}

/// Derives `(wir_version, value_profile)` from per-actor slice headers and fails
/// closed (`WASM_SLICE_HEADER`) if the slice list is empty, any header is invalid,
/// any two slices disagree, or any slice disagrees with `expected_profile`.
pub(crate) fn derive_slice_wir_header(
    slices: &[(&str, &[u8])],
    expected_profile: super::ValueProfile,
) -> Result<(u32, super::ValueProfile), Diagnostic> {
    let Some((first_label, first_bytes)) = slices.first() else {
        return Err(Diagnostic::new(
            "WASM_SLICE_HEADER",
            "per-actor bundle has no actor WIR slices to derive header metadata from",
            0,
            0,
        ));
    };
    let (expected_version, first_profile) = parse_wir_header(first_bytes, first_label)?;
    if first_profile != expected_profile {
        return Err(Diagnostic::new(
            "WASM_SLICE_HEADER",
            format!(
                "{first_label}: WIR value profile {first_profile:?} disagrees with expected {expected_profile:?}"
            ),
            0,
            0,
        ));
    }
    for &(label, bytes) in &slices[1..] {
        let (version, profile) = parse_wir_header(bytes, label)?;
        if version != expected_version {
            return Err(Diagnostic::new(
                "WASM_SLICE_HEADER",
                format!(
                    "{label}: WIR version v{version} disagrees with {first_label} (v{expected_version})"
                ),
                0,
                0,
            ));
        }
        if profile != first_profile {
            return Err(Diagnostic::new(
                "WASM_SLICE_HEADER",
                format!(
                    "{label}: WIR value profile {profile:?} disagrees with {first_label} ({first_profile:?})"
                ),
                0,
                0,
            ));
        }
    }
    Ok((expected_version, first_profile))
}

fn policy_from_checked(checked: &Checked<'_>) -> Policy {
    Policy {
        formatting: None,
        scalars: checked.authority.scalars.as_ref().clone(),
        unions: checked.authority.unions.as_ref().clone(),
        schema_version: checked.authority.schema_version,
        data: checked.authority.data.as_ref().clone(),
        capabilities: checked
            .authority
            .capabilities
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    crate::check::CapPolicy {
                        store: v.store.clone(),
                        field: v.field.clone(),
                    },
                )
            })
            .collect(),
        actors: checked
            .authority
            .actors
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    crate::check::ActorPolicy {
                        reads: v.reads.clone(),
                        uses: v.uses.clone(),
                    },
                )
            })
            .collect(),
        operations: checked
            .authority
            .operations
            .iter()
            .map(|(k, op)| {
                (
                    k.clone(),
                    crate::check::OperationPolicy {
                        invalidates: op.invalidates.clone(),
                        kind: op.kind,
                        input: op.input.clone(),
                        output: op.output.clone(),
                        binding: k.clone(),
                    },
                )
            })
            .collect(),
        records: checked.authority.records.as_ref().clone(),
        providers: checked.deployment.operations.clone(),
    }
}

fn collect_stmt_store_writes(
    stmts: &[crate::ir::Statement],
    out: &mut BTreeSet<(String, String, String)>,
) {
    for stmt in stmts {
        match stmt {
            crate::ir::Statement::Invoke { capability, .. }
            | crate::ir::Statement::InvokeUpdate { capability, .. } => {
                out.insert((
                    capability.name.clone(),
                    capability.store.clone(),
                    capability.field.clone(),
                ));
            }
            crate::ir::Statement::If { yes, no, .. } => {
                collect_stmt_store_writes(yes, out);
                collect_stmt_store_writes(no, out);
            }
            crate::ir::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_stmt_store_writes(&arm.body, out);
                }
            }
            crate::ir::Statement::For { body, .. } => {
                collect_stmt_store_writes(body, out);
            }
            crate::ir::Statement::Emit { .. }
            | crate::ir::Statement::ResourceCommand { .. }
            | crate::ir::Statement::Invalidate { .. }
            | crate::ir::Statement::Update { .. }
            | crate::ir::Statement::Set { .. }
            | crate::ir::Statement::Await { .. }
            | crate::ir::Statement::Refresh(_, _)
            | crate::ir::Statement::Cancel(_, _)
            | crate::ir::Statement::CancelAction(_, _) => {}
        }
    }
}

fn place_actor_name(place: &crate::flow_contract::lower::Place) -> Option<&str> {
    use crate::flow_contract::lower::Place;
    match place {
        Place::State { actor, .. }
        | Place::Member { actor, .. }
        | Place::Request { actor, .. }
        | Place::RequestPayload { actor, .. }
        | Place::RequestListStructure { actor, .. }
        | Place::RequestOccurrence { actor, .. }
        | Place::Port { actor, .. }
        | Place::Called { actor, .. }
        | Place::Parameter { actor, .. }
        | Place::Derived { actor, .. } => Some(actor.as_str()),
        _ => None,
    }
}

/// Collects direct `SourceRef::Data` store reads from an IR expression.
/// Used to supplement `flow_contract::lower::lower` for pure view-only store
/// reads (`Node::Text`, dynamic attributes, etc.), which `flow_contract::lower`
/// intentionally omits because rendering is not a dataflow sink.
fn collect_expr_store_reads(expr: &crate::ir::Expr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        crate::ir::ExprKind::Source(crate::ir::SourceRef::Data { store, .. }) => {
            out.insert(store.clone());
        }
        crate::ir::ExprKind::Call(_, arguments)
        | crate::ir::ExprKind::UserCall { arguments, .. } => {
            for arg in arguments {
                collect_expr_store_reads(arg, out);
            }
        }
        crate::ir::ExprKind::Binary(_, l, r) => {
            collect_expr_store_reads(l, out);
            collect_expr_store_reads(r, out);
        }
        crate::ir::ExprKind::Unary(_, a)
        | crate::ir::ExprKind::Length(a)
        | crate::ir::ExprKind::Field(a, _) => collect_expr_store_reads(a, out),
        crate::ir::ExprKind::If(c, y, n) => {
            collect_expr_store_reads(c, out);
            collect_expr_store_reads(y, out);
            collect_expr_store_reads(n, out);
        }
        crate::ir::ExprKind::Record(fields) => {
            for (_, v) in fields {
                collect_expr_store_reads(v, out);
            }
        }
        crate::ir::ExprKind::List(items) => {
            for v in items {
                collect_expr_store_reads(v, out);
            }
        }
        crate::ir::ExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                collect_expr_store_reads(v, out);
            }
            collect_expr_store_reads(body, out);
        }
        crate::ir::ExprKind::Match { value, arms } => {
            collect_expr_store_reads(value, out);
            for arm in arms {
                collect_expr_store_reads(&arm.body, out);
            }
        }
        crate::ir::ExprKind::Transform { items, body, .. } => {
            collect_expr_store_reads(items, out);
            collect_expr_store_reads(body, out);
        }
        crate::ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            collect_expr_store_reads(items, out);
            if let Some(o) = other.as_deref() {
                collect_expr_store_reads(o, out);
            }
            collect_expr_store_reads(body, out);
        }
        crate::ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            collect_expr_store_reads(items, out);
            collect_expr_store_reads(initial, out);
            collect_expr_store_reads(body, out);
        }
        crate::ir::ExprKind::Reference { owner, key, .. } => {
            if let Some(o) = owner.as_deref() {
                collect_expr_store_reads(o, out);
            }
            if let Some(k) = key.as_deref() {
                collect_expr_store_reads(k, out);
            }
        }
        crate::ir::ExprKind::Literal(_)
        | crate::ir::ExprKind::Source(_)
        | crate::ir::ExprKind::Derived { .. } => {}
    }
}

fn collect_nodes_store_reads(nodes: &[crate::ir::Node], out: &mut BTreeSet<String>) {
    for node in nodes {
        match node {
            crate::ir::Node::Element {
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                if let Some(b) = binding {
                    collect_expr_store_reads(&b.value, out);
                }
                for e in dynamic.values() {
                    collect_expr_store_reads(e, out);
                }
                for ev in events.values() {
                    for a in &ev.arguments {
                        collect_expr_store_reads(a, out);
                    }
                    if let Some(policy) = &ev.policy {
                        for expr in policy.iter() {
                            collect_expr_store_reads(expr, out);
                        }
                    }
                    if let Some(act) = &ev.activation {
                        collect_expr_store_reads(&act.argument, out);
                    }
                }
                collect_nodes_store_reads(children, out);
            }
            crate::ir::Node::Host {
                argument,
                event,
                reference,
                ..
            } => {
                collect_expr_store_reads(argument, out);
                for a in &event.arguments {
                    collect_expr_store_reads(a, out);
                }
                if let Some(policy) = &event.policy {
                    for expr in policy.iter() {
                        collect_expr_store_reads(expr, out);
                    }
                }
                if let Some(act) = &event.activation {
                    collect_expr_store_reads(&act.argument, out);
                }
                if let Some(r) = reference {
                    collect_expr_store_reads(r, out);
                }
            }
            crate::ir::Node::If {
                condition, yes, no, ..
            } => {
                collect_expr_store_reads(condition, out);
                collect_nodes_store_reads(yes, out);
                collect_nodes_store_reads(no, out);
            }
            crate::ir::Node::Each {
                items,
                key,
                children,
                ..
            } => {
                collect_expr_store_reads(items, out);
                collect_expr_store_reads(key, out);
                collect_nodes_store_reads(children, out);
            }
            crate::ir::Node::Fragment { children, .. } => {
                collect_nodes_store_reads(children, out);
            }
            crate::ir::Node::Scope {
                props,
                children,
                reference_aliases,
                ..
            } => {
                for e in props.values() {
                    collect_expr_store_reads(e, out);
                }
                for alias in reference_aliases {
                    collect_expr_store_reads(&alias.consumer, out);
                }
                collect_nodes_store_reads(children, out);
            }
            crate::ir::Node::Slot {
                arguments,
                fallback,
                ..
            } => {
                for e in arguments.values() {
                    collect_expr_store_reads(e, out);
                }
                collect_nodes_store_reads(fallback, out);
            }
            crate::ir::Node::Text { value } => {
                collect_expr_store_reads(value, out);
            }
        }
    }
}

fn collect_stmt_invoked_ops(stmts: &[crate::ir::Statement], out: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            crate::ir::Statement::Await { operation, .. } => {
                out.insert(operation.clone());
            }
            crate::ir::Statement::If { yes, no, .. } => {
                collect_stmt_invoked_ops(yes, out);
                collect_stmt_invoked_ops(no, out);
            }
            crate::ir::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_stmt_invoked_ops(&arm.body, out);
                }
            }
            crate::ir::Statement::For { body, .. } => {
                collect_stmt_invoked_ops(body, out);
            }
            _ => {}
        }
    }
}

fn collect_nodes_invoked_ops(nodes: &[crate::ir::Node], out: &mut BTreeSet<String>) {
    for node in nodes {
        match node {
            crate::ir::Node::Element {
                events, children, ..
            } => {
                for ev in events.values() {
                    if let Some(act) = &ev.activation {
                        out.insert(act.operation.clone());
                    }
                }
                collect_nodes_invoked_ops(children, out);
            }
            crate::ir::Node::Host {
                operation, event, ..
            } => {
                out.insert(operation.clone());
                if let Some(act) = &event.activation {
                    out.insert(act.operation.clone());
                }
            }
            crate::ir::Node::If { yes, no, .. } => {
                collect_nodes_invoked_ops(yes, out);
                collect_nodes_invoked_ops(no, out);
            }
            crate::ir::Node::Each { children, .. }
            | crate::ir::Node::Fragment { children, .. }
            | crate::ir::Node::Scope { children, .. } => {
                collect_nodes_invoked_ops(children, out);
            }
            crate::ir::Node::Slot { fallback, .. } => {
                collect_nodes_invoked_ops(fallback, out);
            }
            crate::ir::Node::Text { .. } => {}
        }
    }
}

fn collect_actor_invoked_ops(actor: &crate::ir::Actor) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for res in &actor.resources {
        out.insert(res.operation.clone());
        if let Some(q) = &res.query {
            out.insert(q.clone());
        }
    }
    for act in &actor.actions {
        collect_stmt_invoked_ops(&act.body, &mut out);
    }
    collect_nodes_invoked_ops(&actor.view, &mut out);
    for surface in &actor.surfaces {
        collect_nodes_invoked_ops(&surface.view, &mut out);
    }
    out
}

#[derive(Clone, Copy, Debug)]
struct RelayBudget {
    max_table_len: usize,
    max_wire_bytes: usize,
}

impl Default for RelayBudget {
    fn default() -> Self {
        Self {
            max_table_len: MAX_RELAY_TABLE_LEN,
            max_wire_bytes: MAX_RELAY_INIT_WIRE_BYTES,
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RelayBuildStats {
    reused_lowered: bool,
    lowered_fresh: bool,
    peak_declared_writes: usize,
    peak_approved_writes: usize,
    peak_approved_reads: usize,
    peak_declared_invalidations: usize,
    peak_approved_invalidations: usize,
    peak_flow_graph_relays: usize,
    wire_bytes: usize,
}

#[cfg(test)]
thread_local! {
    static LAST_RELAY_BUILD_STATS: std::cell::Cell<RelayBuildStats> =
        const { std::cell::Cell::new(RelayBuildStats {
            reused_lowered: false,
            lowered_fresh: false,
            peak_declared_writes: 0,
            peak_approved_writes: 0,
            peak_approved_reads: 0,
            peak_declared_invalidations: 0,
            peak_approved_invalidations: 0,
            peak_flow_graph_relays: 0,
            wire_bytes: 0,
        }) };
}

struct RelayTableBuilder {
    budget: RelayBudget,
    wire_bytes: usize,
    declared_writes: BTreeSet<RelayStoreWriteGrant>,
    approved_writes: BTreeSet<RelayStoreWriteGrant>,
    approved_reads: BTreeSet<RelayStoreReadGrant>,
    declared_invalidations: BTreeSet<RelayInvalidationEdge>,
    approved_invalidations: BTreeSet<RelayInvalidationEdge>,
    flow_graph_relays: BTreeSet<RelayFlowEdge>,
}

impl RelayTableBuilder {
    fn new(budget: RelayBudget) -> Result<Self, Diagnostic> {
        if RELAY_INIT_HEADER_WIRE_BYTES > budget.max_wire_bytes {
            return Err(Diagnostic::new(
                "WASM_RELAY_BUDGET",
                format!(
                    "relay manifest wire payload header is {RELAY_INIT_HEADER_WIRE_BYTES} bytes, exceeding MAX_RELAY_INIT_WIRE_BYTES ({})",
                    budget.max_wire_bytes
                ),
                0,
                0,
            ));
        }
        Ok(Self {
            budget,
            wire_bytes: RELAY_INIT_HEADER_WIRE_BYTES,
            declared_writes: BTreeSet::new(),
            approved_writes: BTreeSet::new(),
            approved_reads: BTreeSet::new(),
            declared_invalidations: BTreeSet::new(),
            approved_invalidations: BTreeSet::new(),
            flow_graph_relays: BTreeSet::new(),
        })
    }

    fn insert_bounded<T: Ord>(
        set: &mut BTreeSet<T>,
        table_name: &'static str,
        entry_wire_bytes: usize,
        wire_bytes: &mut usize,
        budget: RelayBudget,
        item: T,
    ) -> Result<(), Diagnostic> {
        if set.contains(&item) {
            return Ok(());
        }
        let next_len = set.len().checked_add(1);
        if next_len.is_none_or(|len| len > budget.max_table_len) {
            let reported = next_len.unwrap_or(usize::MAX);
            return Err(Diagnostic::new(
                "WASM_RELAY_BUDGET",
                format!(
                    "relay manifest table `{table_name}` reached {reported} entries, exceeding MAX_RELAY_TABLE_LEN ({})",
                    budget.max_table_len
                ),
                0,
                0,
            ));
        }
        let next_wire_bytes = wire_bytes.checked_add(entry_wire_bytes);
        if next_wire_bytes.is_none_or(|bytes| bytes > budget.max_wire_bytes) {
            let reported = next_wire_bytes.unwrap_or(usize::MAX);
            return Err(Diagnostic::new(
                "WASM_RELAY_BUDGET",
                format!(
                    "relay manifest wire payload reached {reported} bytes while inserting into `{table_name}`, exceeding MAX_RELAY_INIT_WIRE_BYTES ({})",
                    budget.max_wire_bytes
                ),
                0,
                0,
            ));
        }
        let inserted = set.insert(item);
        debug_assert!(inserted);
        *wire_bytes = next_wire_bytes.expect("checked_add succeeded");
        Ok(())
    }

    fn insert_declared_write(&mut self, item: RelayStoreWriteGrant) -> Result<(), Diagnostic> {
        Self::insert_bounded(
            &mut self.declared_writes,
            "declared_writes",
            RELAY_STORE_WRITE_WIRE_BYTES,
            &mut self.wire_bytes,
            self.budget,
            item,
        )
    }

    fn insert_approved_write(&mut self, item: RelayStoreWriteGrant) -> Result<(), Diagnostic> {
        Self::insert_bounded(
            &mut self.approved_writes,
            "approved_writes",
            RELAY_STORE_WRITE_WIRE_BYTES,
            &mut self.wire_bytes,
            self.budget,
            item,
        )
    }

    fn insert_approved_read(&mut self, item: RelayStoreReadGrant) -> Result<(), Diagnostic> {
        Self::insert_bounded(
            &mut self.approved_reads,
            "approved_reads",
            RELAY_STORE_READ_WIRE_BYTES,
            &mut self.wire_bytes,
            self.budget,
            item,
        )
    }

    fn insert_declared_invalidation(
        &mut self,
        item: RelayInvalidationEdge,
    ) -> Result<(), Diagnostic> {
        Self::insert_bounded(
            &mut self.declared_invalidations,
            "declared_invalidations",
            RELAY_INVALIDATION_WIRE_BYTES,
            &mut self.wire_bytes,
            self.budget,
            item,
        )
    }

    fn insert_approved_invalidation(
        &mut self,
        item: RelayInvalidationEdge,
    ) -> Result<(), Diagnostic> {
        Self::insert_bounded(
            &mut self.approved_invalidations,
            "approved_invalidations",
            RELAY_INVALIDATION_WIRE_BYTES,
            &mut self.wire_bytes,
            self.budget,
            item,
        )
    }

    fn insert_flow_edge(&mut self, item: RelayFlowEdge) -> Result<(), Diagnostic> {
        Self::insert_bounded(
            &mut self.flow_graph_relays,
            "flow_graph_relays",
            RELAY_FLOW_EDGE_WIRE_BYTES,
            &mut self.wire_bytes,
            self.budget,
            item,
        )
    }

    #[cfg(test)]
    fn record_stats(&self, reused_lowered: bool, lowered_fresh: bool) {
        LAST_RELAY_BUILD_STATS.with(|slot| {
            slot.set(RelayBuildStats {
                reused_lowered,
                lowered_fresh,
                peak_declared_writes: self.declared_writes.len(),
                peak_approved_writes: self.approved_writes.len(),
                peak_approved_reads: self.approved_reads.len(),
                peak_declared_invalidations: self.declared_invalidations.len(),
                peak_approved_invalidations: self.approved_invalidations.len(),
                peak_flow_graph_relays: self.flow_graph_relays.len(),
                wire_bytes: self.wire_bytes,
            });
        });
    }
}

/// Lowers the static flow graph for relay derivation (`AI-06`) using default
/// flow-contract limits. Callers that already hold a compatible [`Lowered`]
/// graph for the same `(program, ir, policy, bindings, schemas)` may pass it to
/// [`derive_relay_manifest_with_lowered`] to avoid lowering a second time.
pub fn lower_flow_graph_for_relays(
    checked: &Checked<'_>,
    policy: &Policy,
) -> crate::flow_contract::lower::Lowered {
    let empty_contract = crate::flow_contract::Contract::empty();
    let empty_sites = crate::flow_contract::sites::Sites::default();
    let reader = |_binding: &crate::providers::Binding, _kind: OperationKind| {
        crate::flow_contract::lower::DocumentUse::default()
    };
    let inputs = crate::flow_contract::analysis::Inputs {
        contract: &empty_contract,
        source: &checked.program,
        ir: &checked.ir,
        policy,
        bindings: &checked.deployment.operations,
        schemas: &checked.schemas,
        sites: &empty_sites,
        reader: &reader,
        asset_files: false,
        #[cfg(feature = "release-evidence")]
        capture: None,
    };
    let limits = crate::flow_contract::analysis::Limits::default();
    crate::flow_contract::lower::lower(&inputs, limits.graph_edges)
}

/// Deterministically derives the unified-broker relay tables (`AI-05`/`AI-06`)
/// for a checked program while enforcing `MAX_RELAY_TABLE_LEN` (4,096) and
/// `MAX_RELAY_INIT_WIRE_BYTES` (1 MiB) incrementally during construction.
///
/// `cap_ids` assigns a unique deterministic ID to every store-write capability
/// (preventing cross-capability collisions), `late_allowed` defaults fail-closed
/// to `false`, and `flow_graph_relays` is derived independently from the lowered
/// static flow graph (`flow_contract::lower::lower`) using indexed store-reader
/// and invalidation maps rather than unbounded Cartesian scans.
pub fn derive_relay_manifest(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
) -> Result<RelayManifest, Diagnostic> {
    derive_relay_manifest_with_lowered(checked, policy, None)
}

/// Derives the unified-broker relay tables (`AI-05`/`AI-06`), optionally reusing
/// an already-lowered flow graph produced for the exact same
/// `(checked.program, checked.ir, policy, checked.deployment.operations, checked.schemas)`
/// with compatible limits so flow-contract runs avoid lowering twice.
pub fn derive_relay_manifest_with_lowered(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    prelowered: Option<&crate::flow_contract::lower::Lowered>,
) -> Result<RelayManifest, Diagnostic> {
    derive_relay_manifest_with_lowered_and_budget(
        checked,
        policy,
        prelowered,
        RelayBudget::default(),
    )
}

fn derive_relay_manifest_with_lowered_and_budget(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    prelowered: Option<&crate::flow_contract::lower::Lowered>,
    budget: RelayBudget,
) -> Result<RelayManifest, Diagnostic> {
    if checked.ir.actors.len() > budget.max_table_len {
        return Err(Diagnostic::new(
            "WASM_RELAY_BUDGET",
            format!(
                "program has {} actors, exceeding MAX_RELAY_TABLE_LEN ({})",
                checked.ir.actors.len(),
                budget.max_table_len
            ),
            0,
            0,
        ));
    }

    let max_relay_passes = checked
        .ir
        .runtime_limits
        .get("max_relay_passes")
        .copied()
        .unwrap_or(DEFAULT_MAX_RELAY_PASSES);

    let mut store_fields: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut cap_names: BTreeSet<String> = BTreeSet::new();
    for store in &checked.program.data {
        let fields = store_fields.entry(store.name.clone()).or_default();
        for f in &store.fields {
            fields.insert(f.name.clone());
        }
    }
    for cap in &checked.program.capabilities {
        cap_names.insert(cap.name.clone());
        store_fields
            .entry(cap.store.clone())
            .or_default()
            .insert(cap.field.clone());
    }
    for (store_name, dp) in checked.authority.data.as_ref() {
        let fields = store_fields.entry(store_name.clone()).or_default();
        for field_name in dp.fields.keys() {
            fields.insert(field_name.clone());
        }
    }
    for (cap_name, cap) in checked.authority.capabilities {
        cap_names.insert(cap_name.clone());
        store_fields
            .entry(cap.store.clone())
            .or_default()
            .insert(cap.field.clone());
    }
    if let Some(pol) = policy {
        for (store_name, dp) in &pol.data {
            let fields = store_fields.entry(store_name.clone()).or_default();
            for field_name in dp.fields.keys() {
                fields.insert(field_name.clone());
            }
        }
        for (cap_name, cap) in &pol.capabilities {
            cap_names.insert(cap_name.clone());
            store_fields
                .entry(cap.store.clone())
                .or_default()
                .insert(cap.field.clone());
        }
    }

    let mut actor_action_writes: Vec<BTreeSet<(String, String, String)>> =
        Vec::with_capacity(checked.ir.actors.len());
    for actor in &checked.ir.actors {
        for store in &actor.reads {
            store_fields.entry(store.clone()).or_default();
        }
        let mut writes = BTreeSet::new();
        for act in &actor.actions {
            collect_stmt_store_writes(&act.body, &mut writes);
        }
        for (cap_name, store, field) in &writes {
            cap_names.insert(cap_name.clone());
            store_fields
                .entry(store.clone())
                .or_default()
                .insert(field.clone());
        }
        actor_action_writes.push(writes);
    }

    let cap_ids: BTreeMap<String, usize> = cap_names
        .into_iter()
        .enumerate()
        .map(|(idx, name)| (name, idx))
        .collect();
    let store_ids: BTreeMap<String, usize> = store_fields
        .keys()
        .enumerate()
        .map(|(idx, name)| (name.clone(), idx))
        .collect();
    let field_ids: BTreeMap<String, BTreeMap<String, usize>> = store_fields
        .into_iter()
        .map(|(store_name, fields)| {
            let fmap = fields
                .into_iter()
                .enumerate()
                .map(|(idx, field_name)| (field_name, idx))
                .collect();
            (store_name, fmap)
        })
        .collect();

    let mut op_names: BTreeSet<String> = BTreeSet::new();
    let mut when_tags: BTreeSet<String> = BTreeSet::new();
    let mut query_names: BTreeSet<String> = BTreeSet::new();
    let mut collect_invs = |invs: &[crate::ast::Invalidation]| {
        for inv in invs {
            if let Some(tag) = &inv.when
                && !tag.is_empty()
            {
                when_tags.insert(tag.clone());
            }
            for q in &inv.queries {
                query_names.insert(q.clone());
            }
        }
    };
    for op in &checked.program.operations {
        op_names.insert(op.name.clone());
        collect_invs(&op.invalidates);
    }
    for (op_name, op) in &checked.authority.operations {
        op_names.insert(op_name.clone());
        collect_invs(&op.invalidates);
    }
    if let Some(pol) = policy {
        for (op_name, op) in &pol.operations {
            op_names.insert(op_name.clone());
            collect_invs(&op.invalidates);
        }
    }

    let op_ids: BTreeMap<String, usize> = op_names
        .into_iter()
        .enumerate()
        .map(|(idx, name)| (name, idx))
        .collect();
    let mut when_tag_ids: BTreeMap<String, usize> = BTreeMap::new();
    when_tag_ids.insert(String::new(), 0);
    for (idx, tag) in when_tags.into_iter().enumerate() {
        when_tag_ids.insert(tag, idx + 1);
    }
    let query_ids: BTreeMap<String, usize> = query_names
        .into_iter()
        .enumerate()
        .map(|(idx, name)| (name, idx))
        .collect();

    let mut builder = RelayTableBuilder::new(budget)?;
    let mut reused_lowered = false;
    let mut lowered_fresh = false;
    #[cfg(test)]
    let finish_err = |b: &RelayTableBuilder, reused: bool, fresh: bool, err: Diagnostic| {
        b.record_stats(reused, fresh);
        Err(err)
    };
    #[cfg(not(test))]
    let finish_err =
        |_b: &RelayTableBuilder, _reused: bool, _fresh: bool, err: Diagnostic| Err(err);

    // Pre-index actor policies and approved `uses` sets once per actor so inner
    // loops never re-scan `pol.uses` or re-lookup `policy.actors`.
    let actor_policies: Vec<Option<&crate::check::ActorPolicy>> = checked
        .ir
        .actors
        .iter()
        .map(|actor| {
            policy
                .and_then(|p| p.actors.get(&actor.name))
                .or_else(|| checked.authority.actors.get(&actor.name))
        })
        .collect();
    let actor_approved_uses: Vec<BTreeSet<&str>> = actor_policies
        .iter()
        .map(|ap| {
            ap.map(|p| p.uses.iter().map(String::as_str).collect())
                .unwrap_or_default()
        })
        .collect();

    // Populate `declared_writes` and `approved_writes` incrementally before
    // lowering the flow graph so over-budget write tables fail fast.
    let approved_caps = policy
        .map(|p| &p.capabilities)
        .unwrap_or(checked.authority.capabilities);
    for (actor_idx, writes) in actor_action_writes.iter().enumerate() {
        for (cap_name, store, field) in writes {
            if let Some(&cap_id) = cap_ids.get(cap_name)
                && let Some(&store_id) = store_ids.get(store)
                && let Some(&field_id) = field_ids.get(store).and_then(|m| m.get(field))
                && let Err(err) = builder.insert_declared_write(RelayStoreWriteGrant {
                    writer_actor: actor_idx,
                    cap_id,
                    store_id,
                    field_id,
                })
            {
                return finish_err(&builder, reused_lowered, lowered_fresh, err);
            }
        }
        if let Some(pol) = actor_policies[actor_idx] {
            for used in &pol.uses {
                if let Some(cap) = approved_caps.get(used)
                    && let Some(&cap_id) = cap_ids.get(used)
                    && let Some(&store_id) = store_ids.get(&cap.store)
                    && let Some(&field_id) =
                        field_ids.get(&cap.store).and_then(|m| m.get(&cap.field))
                    && let Err(err) = builder.insert_approved_write(RelayStoreWriteGrant {
                        writer_actor: actor_idx,
                        cap_id,
                        store_id,
                        field_id,
                    })
                {
                    return finish_err(&builder, reused_lowered, lowered_fresh, err);
                }
            }
        }
    }

    // Pre-index query readers by `query_id` (both declared and policy-approved)
    // and invalidations by `(op_id, when_tag)` to avoid redundant scans and
    // Cartesian products over unrelated operations/queries.
    let mut declared_query_readers: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); query_ids.len()];
    let mut approved_query_readers: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); query_ids.len()];
    for (reader_idx, actor) in checked.ir.actors.iter().enumerate() {
        for res in &actor.resources {
            if let Some(&query_id) = query_ids.get(&res.operation) {
                declared_query_readers[query_id].insert(reader_idx);
                if actor_approved_uses[reader_idx].contains(res.operation.as_str()) {
                    approved_query_readers[query_id].insert(reader_idx);
                }
            }
        }
    }

    let mut declared_invs_by_op_tag: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
    for op in &checked.program.operations {
        let Some(&op_id) = op_ids.get(&op.name) else {
            continue;
        };
        for inv in &op.invalidates {
            let when_key = inv.when.as_deref().unwrap_or("");
            let when_tag = when_tag_ids.get(when_key).copied().unwrap_or(0);
            let entry = declared_invs_by_op_tag
                .entry((op_id, when_tag))
                .or_default();
            for q in &inv.queries {
                if let Some(&query_id) = query_ids.get(q)
                    && !declared_query_readers[query_id].is_empty()
                {
                    entry.insert(query_id);
                }
            }
        }
    }
    declared_invs_by_op_tag.retain(|_, qs| !qs.is_empty());

    let mut approved_invs_by_op_tag: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
    for (op_name, &op_id) in &op_ids {
        let invs = policy
            .and_then(|p| p.operations.get(op_name))
            .map(|o| o.invalidates.as_slice())
            .or_else(|| {
                checked
                    .authority
                    .operations
                    .get(op_name)
                    .map(|o| o.invalidates.as_slice())
            });
        let Some(invs) = invs else {
            continue;
        };
        for inv in invs {
            let when_key = inv.when.as_deref().unwrap_or("");
            let when_tag = when_tag_ids.get(when_key).copied().unwrap_or(0);
            let entry = approved_invs_by_op_tag
                .entry((op_id, when_tag))
                .or_default();
            for q in &inv.queries {
                if let Some(&query_id) = query_ids.get(q)
                    && !approved_query_readers[query_id].is_empty()
                {
                    entry.insert(query_id);
                }
            }
        }
    }
    approved_invs_by_op_tag.retain(|_, qs| !qs.is_empty());

    // Populate `declared_invalidations` and `approved_invalidations` incrementally
    // using the `(op_id, when_tag)` indices before lowering the flow graph.
    for (writer_idx, actor) in checked.ir.actors.iter().enumerate() {
        let invoked_ops = collect_actor_invoked_ops(actor);
        for op_name in &invoked_ops {
            let Some(&op_id) = op_ids.get(op_name) else {
                continue;
            };
            for (&(_, when_tag), queries) in
                declared_invs_by_op_tag.range((op_id, 0)..=(op_id, usize::MAX))
            {
                for &query_id in queries {
                    for &reader_actor in &declared_query_readers[query_id] {
                        if let Err(err) =
                            builder.insert_declared_invalidation(RelayInvalidationEdge {
                                writer_actor: writer_idx,
                                op_id,
                                when_tag,
                                reader_actor,
                                query_id,
                                late_allowed: false,
                            })
                        {
                            return finish_err(&builder, reused_lowered, lowered_fresh, err);
                        }
                    }
                }
            }
        }

        if let Some(pol) = actor_policies[writer_idx] {
            for op_name in &pol.uses {
                let Some(&op_id) = op_ids.get(op_name) else {
                    continue;
                };
                for (&(_, when_tag), queries) in
                    approved_invs_by_op_tag.range((op_id, 0)..=(op_id, usize::MAX))
                {
                    for &query_id in queries {
                        for &reader_actor in &approved_query_readers[query_id] {
                            if let Err(err) =
                                builder.insert_approved_invalidation(RelayInvalidationEdge {
                                    writer_actor: writer_idx,
                                    op_id,
                                    when_tag,
                                    reader_actor,
                                    query_id,
                                    late_allowed: false,
                                })
                            {
                                return finish_err(&builder, reused_lowered, lowered_fresh, err);
                            }
                        }
                    }
                }
            }
        }
    }

    // Lower (or reuse a compatible pre-lowered) static flow graph to derive
    // `flow_graph_relays` (`AI-06`) and index store readers by `store_id`.
    let actor_idx_by_name: BTreeMap<&str, usize> = checked
        .ir
        .actors
        .iter()
        .enumerate()
        .map(|(idx, a)| (a.name.as_str(), idx))
        .collect();
    let mut fg_store_writes: BTreeSet<(usize, usize, usize)> = BTreeSet::new();
    let mut fg_store_readers: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); store_ids.len()];
    let mut flow_graph_valid = false;
    {
        let reconstructed_policy;
        let effective_policy = match policy {
            Some(pol) => pol,
            None => {
                reconstructed_policy = policy_from_checked(checked);
                &reconstructed_policy
            }
        };
        let owned_lowered;
        let lowered = match prelowered {
            Some(existing) => {
                reused_lowered = true;
                existing
            }
            None => {
                lowered_fresh = true;
                owned_lowered = lower_flow_graph_for_relays(checked, effective_policy);
                &owned_lowered
            }
        };
        if !lowered.overflow && lowered.ungranted.is_empty() {
            flow_graph_valid = true;
            let mut id_to_place: Vec<Option<&crate::flow_contract::lower::Place>> =
                vec![None; lowered.graph.nodes];
            for (place, node_id) in &lowered.places {
                if let Some(slot) = id_to_place.get_mut(*node_id) {
                    *slot = Some(place);
                }
            }
            use crate::flow_contract::lower::Place;
            let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); lowered.graph.nodes];
            for edge in &lowered.graph.edges {
                if let Some(adj) = out_edges.get_mut(edge.from) {
                    adj.push(edge.to);
                }
            }
            let mut visited_gen: Vec<u32> = vec![0; lowered.graph.nodes];
            let mut current_gen: u32 = 0;
            let mut dfs_stack: Vec<usize> = Vec::new();
            for edge in &lowered.graph.edges {
                let Some(from_place) = id_to_place.get(edge.from).and_then(|p| *p) else {
                    continue;
                };
                let Some(to_place) = id_to_place.get(edge.to).and_then(|p| *p) else {
                    continue;
                };
                match (from_place, to_place) {
                    (
                        Place::Request {
                            actor: writer_name, ..
                        },
                        Place::Store(sf),
                    ) => {
                        if let Some((store, field)) = sf.split_once('.')
                            && let Some(&writer_idx) = actor_idx_by_name.get(writer_name.as_str())
                            && let Some(&store_id) = store_ids.get(store)
                            && let Some(&field_id) = field_ids.get(store).and_then(|m| m.get(field))
                        {
                            fg_store_writes.insert((writer_idx, store_id, field_id));
                        }
                    }
                    (Place::Store(sf), target) => {
                        let store = sf.split_once('.').map_or(sf.as_str(), |(s, _)| s);
                        if let Some(&store_id) = store_ids.get(store) {
                            if let Some(reader_name) = place_actor_name(target)
                                && let Some(&reader_idx) = actor_idx_by_name.get(reader_name)
                            {
                                fg_store_readers[store_id].insert(reader_idx);
                            } else if matches!(target, Place::Temp(_)) {
                                // Traverse `Place::Temp` compaction hops inserted by
                                // `flow_contract::lower::compact()` until reaching
                                // concrete actor-owned target places, reusing a
                                // generation-stamped scratch buffer across edges.
                                current_gen = current_gen.wrapping_add(1);
                                if current_gen == 0 {
                                    visited_gen.fill(0);
                                    current_gen = 1;
                                }
                                dfs_stack.clear();
                                dfs_stack.push(edge.to);
                                visited_gen[edge.to] = current_gen;
                                while let Some(curr) = dfs_stack.pop() {
                                    for &next in &out_edges[curr] {
                                        if visited_gen[next] == current_gen {
                                            continue;
                                        }
                                        visited_gen[next] = current_gen;
                                        let Some(next_place) =
                                            id_to_place.get(next).and_then(|p| *p)
                                        else {
                                            continue;
                                        };
                                        if matches!(next_place, Place::Temp(_)) {
                                            dfs_stack.push(next);
                                        } else if let Some(reader_name) =
                                            place_actor_name(next_place)
                                            && let Some(&reader_idx) =
                                                actor_idx_by_name.get(reader_name)
                                        {
                                            fg_store_readers[store_id].insert(reader_idx);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    (
                        Place::Port {
                            actor: writer_name,
                            capability: op_name,
                            ..
                        },
                        Place::Request {
                            actor: reader_name,
                            capability: query_name,
                        }
                        | Place::RequestOccurrence {
                            actor: reader_name,
                            capability: query_name,
                        },
                    ) => {
                        if let Some(&writer_idx) = actor_idx_by_name.get(writer_name.as_str())
                            && let Some(&reader_idx) = actor_idx_by_name.get(reader_name.as_str())
                            && let Some(&op_id) = op_ids.get(op_name.as_str())
                            && let Some(&query_id) = query_ids.get(query_name.as_str())
                            && let Err(err) = builder.insert_flow_edge(RelayFlowEdge {
                                kind: RELAY_KIND_INVALIDATION,
                                writer_actor: writer_idx,
                                reader_actor: reader_idx,
                                channel_id: op_id,
                                sub_id: query_id,
                            })
                        {
                            return finish_err(&builder, reused_lowered, lowered_fresh, err);
                        }
                    }
                    _ => {}
                }
            }
            // Supplement flow-contract graph readers with pure view-only store
            // reads (`Node::Text`, dynamic attributes, etc.), which
            // `flow_contract::lower::lower` intentionally omits because
            // rendering is not a dataflow sink.
            for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
                let mut view_reads = BTreeSet::new();
                collect_nodes_store_reads(&actor.view, &mut view_reads);
                for surface in &actor.surfaces {
                    collect_nodes_store_reads(&surface.view, &mut view_reads);
                }
                for store in view_reads {
                    if let Some(&store_id) = store_ids.get(&store) {
                        fg_store_readers[store_id].insert(actor_idx);
                    }
                }
            }
        }
    }

    // Populate `approved_reads` incrementally using the indexed `fg_store_readers` table.
    for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
        if let Some(pol) = actor_policies[actor_idx] {
            let approved_actor_reads: BTreeSet<&str> =
                pol.reads.iter().map(String::as_str).collect();
            for store in &actor.reads {
                if approved_actor_reads.contains(store.as_str())
                    && let Some(&store_id) = store_ids.get(store)
                    && (!flow_graph_valid || fg_store_readers[store_id].contains(&actor_idx))
                    && let Err(err) = builder.insert_approved_read(RelayStoreReadGrant {
                        reader_actor: actor_idx,
                        store_id,
                    })
                {
                    return finish_err(&builder, reused_lowered, lowered_fresh, err);
                }
            }
        }
    }

    // Populate store `flow_graph_relays` via the pre-indexed `fg_store_readers[store_id]`
    // list (no Cartesian scan across unrelated stores) with immediate budget enforcement.
    if flow_graph_valid {
        for &(writer_actor, store_id, field_id) in &fg_store_writes {
            if let Some(readers) = fg_store_readers.get(store_id) {
                for &reader_actor in readers {
                    if let Err(err) = builder.insert_flow_edge(RelayFlowEdge {
                        kind: RELAY_KIND_STORE,
                        writer_actor,
                        reader_actor,
                        channel_id: store_id,
                        sub_id: field_id,
                    }) {
                        return finish_err(&builder, reused_lowered, lowered_fresh, err);
                    }
                }
            }
        }
    }

    #[cfg(test)]
    builder.record_stats(reused_lowered, lowered_fresh);

    let tracked_wire_bytes = builder.wire_bytes;
    let manifest = RelayManifest {
        max_relay_passes,
        cap_ids,
        store_ids,
        field_ids,
        op_ids,
        when_tag_ids,
        query_ids,
        declared_writes: builder.declared_writes.into_iter().collect(),
        approved_writes: builder.approved_writes.into_iter().collect(),
        approved_reads: builder.approved_reads.into_iter().collect(),
        declared_invalidations: builder.declared_invalidations.into_iter().collect(),
        approved_invalidations: builder.approved_invalidations.into_iter().collect(),
        flow_graph_relays: builder.flow_graph_relays.into_iter().collect(),
    };
    debug_assert_eq!(
        checked_relay_init_wire_bytes(&manifest),
        Some(tracked_wire_bytes)
    );
    Ok(manifest)
}

/// Computes the exact `broker_init_relays` binary wire payload size (in bytes)
/// emitted by `dom-shell.mjs` and decoded by `fetch_broker_wasm::unified::decode_init_relays`
/// using checked arithmetic, returning `None` on `usize` overflow.
pub fn checked_relay_init_wire_bytes(relays: &RelayManifest) -> Option<usize> {
    let mut total = RELAY_INIT_HEADER_WIRE_BYTES;
    total = total.checked_add(
        relays
            .declared_writes
            .len()
            .checked_mul(RELAY_STORE_WRITE_WIRE_BYTES)?,
    )?;
    total = total.checked_add(
        relays
            .approved_writes
            .len()
            .checked_mul(RELAY_STORE_WRITE_WIRE_BYTES)?,
    )?;
    total = total.checked_add(
        relays
            .approved_reads
            .len()
            .checked_mul(RELAY_STORE_READ_WIRE_BYTES)?,
    )?;
    total = total.checked_add(
        relays
            .declared_invalidations
            .len()
            .checked_mul(RELAY_INVALIDATION_WIRE_BYTES)?,
    )?;
    total = total.checked_add(
        relays
            .approved_invalidations
            .len()
            .checked_mul(RELAY_INVALIDATION_WIRE_BYTES)?,
    )?;
    total = total.checked_add(
        relays
            .flow_graph_relays
            .len()
            .checked_mul(RELAY_FLOW_EDGE_WIRE_BYTES)?,
    )?;
    Some(total)
}

/// Computes the exact `broker_init_relays` binary wire payload size (in bytes)
/// emitted by `dom-shell.mjs` and decoded by `fetch_broker_wasm::unified::decode_init_relays`:
/// `actor_count (u32) + max_relay_passes (u32) + 6 length-prefixed tables`.
pub fn relay_init_wire_bytes(relays: &RelayManifest) -> usize {
    checked_relay_init_wire_bytes(relays).unwrap_or(usize::MAX)
}

/// Fail-closed compile-time admission check ensuring every relay table fits
/// within `MAX_RELAY_TABLE_LEN` (4096) and the exact `broker_init_relays` wire
/// frame fits within `MAX_RELAY_INIT_WIRE_BYTES` (1 MiB).
pub fn validate_relay_manifest_budget(relays: &RelayManifest) -> Result<(), Diagnostic> {
    let tables = [
        ("declared_writes", relays.declared_writes.len()),
        ("approved_writes", relays.approved_writes.len()),
        ("approved_reads", relays.approved_reads.len()),
        (
            "declared_invalidations",
            relays.declared_invalidations.len(),
        ),
        (
            "approved_invalidations",
            relays.approved_invalidations.len(),
        ),
        ("flow_graph_relays", relays.flow_graph_relays.len()),
    ];
    for (name, len) in tables {
        if len > MAX_RELAY_TABLE_LEN {
            return Err(Diagnostic::new(
                "WASM_RELAY_BUDGET",
                format!(
                    "relay manifest table `{name}` has {len} entries, exceeding MAX_RELAY_TABLE_LEN ({MAX_RELAY_TABLE_LEN})"
                ),
                0,
                0,
            ));
        }
    }
    let wire_bytes = checked_relay_init_wire_bytes(relays).ok_or_else(|| {
        Diagnostic::new(
            "WASM_RELAY_BUDGET",
            format!(
                "relay manifest wire payload size overflowed, exceeding MAX_RELAY_INIT_WIRE_BYTES ({MAX_RELAY_INIT_WIRE_BYTES})"
            ),
            0,
            0,
        )
    })?;
    if wire_bytes > MAX_RELAY_INIT_WIRE_BYTES {
        return Err(Diagnostic::new(
            "WASM_RELAY_BUDGET",
            format!(
                "relay manifest wire payload is {wire_bytes} bytes, exceeding MAX_RELAY_INIT_WIRE_BYTES ({MAX_RELAY_INIT_WIRE_BYTES})"
            ),
            0,
            0,
        ));
    }
    Ok(())
}

/// Compile-time `O(E log E)` `AI-06` coverage check verifying that every
/// dual-approved store relay and invalidation relay edge in `relays` is
/// explicitly covered by `relays.flow_graph_relays`.
pub fn verify_relay_ai06_coverage(relays: &RelayManifest) -> Result<(), Diagnostic> {
    let approved_writes: BTreeSet<&RelayStoreWriteGrant> = relays.approved_writes.iter().collect();
    let approved_invalidations: BTreeSet<&RelayInvalidationEdge> =
        relays.approved_invalidations.iter().collect();
    let flow_edges: BTreeSet<&RelayFlowEdge> = relays.flow_graph_relays.iter().collect();

    let mut reads_by_store: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for r in &relays.approved_reads {
        reads_by_store
            .entry(r.store_id)
            .or_default()
            .push(r.reader_actor);
    }

    for w in &relays.declared_writes {
        if !approved_writes.contains(w) {
            continue;
        }
        if let Some(readers) = reads_by_store.get(&w.store_id) {
            for &reader_actor in readers {
                let edge = RelayFlowEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: w.writer_actor,
                    reader_actor,
                    channel_id: w.store_id,
                    sub_id: w.field_id,
                };
                if !flow_edges.contains(&edge) {
                    return Err(Diagnostic::new(
                        "WASM_RELAY_AI06",
                        format!(
                            "AI-06 coverage violation: dual-approved store relay ({} -> {} on store {} field {}) missing from flow_graph_relays",
                            w.writer_actor, reader_actor, w.store_id, w.field_id
                        ),
                        0,
                        0,
                    ));
                }
            }
        }
    }

    for e in &relays.declared_invalidations {
        if !approved_invalidations.contains(e) {
            continue;
        }
        let edge = RelayFlowEdge {
            kind: RELAY_KIND_INVALIDATION,
            writer_actor: e.writer_actor,
            reader_actor: e.reader_actor,
            channel_id: e.op_id,
            sub_id: e.query_id,
        };
        if !flow_edges.contains(&edge) {
            return Err(Diagnostic::new(
                "WASM_RELAY_AI06",
                format!(
                    "AI-06 coverage violation: dual-approved invalidation relay ({} -> {} on op {} query {}) missing from flow_graph_relays",
                    e.writer_actor, e.reader_actor, e.op_id, e.query_id
                ),
                0,
                0,
            ));
        }
    }

    Ok(())
}

const DOC_ENGINE_BUILTINS: &[&str] = &["document_outline", "document_range_valid"];

/// Pre-indexed declaration and transitive-function facts for classifying
/// whether actors require the full in-WASM document engine
/// (`actor_wasm_runtime.wasm`).
///
/// Built once per `(Checked, DerivedBroker)` program in linear time over global
/// operations, host-op bindings, and pure helper functions, then reused across
/// every actor so classification avoids repeated scans of
/// `checked.program.operations`, `derived.host_ops`, and `checked.ir.functions`.
pub struct DocEngineIndex<'a> {
    doc_engine_host_ops: HashSet<&'a str>,
    doc_engine_ops: HashSet<&'a str>,
    doc_engine_functions: HashSet<&'a str>,
    #[cfg(test)]
    build_declaration_scans: usize,
    #[cfg(test)]
    query_lookups: std::cell::Cell<usize>,
}

fn collect_fn_doc_edges<'a>(
    expr: &'a crate::ir::Expr,
    fn_idx_by_name: &HashMap<&'a str, usize>,
    caller_idx: usize,
    direct_doc: &mut bool,
    reverse_callers: &mut [Vec<usize>],
) {
    match &expr.kind {
        crate::ir::ExprKind::Call(name, args) => {
            if DOC_ENGINE_BUILTINS.contains(&name.as_str()) {
                *direct_doc = true;
            }
            for arg in args {
                collect_fn_doc_edges(arg, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
        }
        crate::ir::ExprKind::UserCall { name, arguments } => {
            if let Some(&callee_idx) = fn_idx_by_name.get(name.as_str()) {
                reverse_callers[callee_idx].push(caller_idx);
            }
            for arg in arguments {
                collect_fn_doc_edges(arg, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
        }
        crate::ir::ExprKind::Binary(_, l, r) => {
            collect_fn_doc_edges(l, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            collect_fn_doc_edges(r, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
        }
        crate::ir::ExprKind::Unary(_, a)
        | crate::ir::ExprKind::Length(a)
        | crate::ir::ExprKind::Field(a, _) => {
            collect_fn_doc_edges(a, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
        }
        crate::ir::ExprKind::If(c, y, n) => {
            collect_fn_doc_edges(c, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            collect_fn_doc_edges(y, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            collect_fn_doc_edges(n, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
        }
        crate::ir::ExprKind::Record(fields) => {
            for (_, v) in fields {
                collect_fn_doc_edges(v, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
        }
        crate::ir::ExprKind::List(items) => {
            for v in items {
                collect_fn_doc_edges(v, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
        }
        crate::ir::ExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                collect_fn_doc_edges(v, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
            collect_fn_doc_edges(
                body,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
        }
        crate::ir::ExprKind::Match { value, arms } => {
            collect_fn_doc_edges(
                value,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
            for arm in arms {
                collect_fn_doc_edges(
                    &arm.body,
                    fn_idx_by_name,
                    caller_idx,
                    direct_doc,
                    reverse_callers,
                );
            }
        }
        crate::ir::ExprKind::Transform { items, body, .. } => {
            collect_fn_doc_edges(
                items,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
            collect_fn_doc_edges(
                body,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
        }
        crate::ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            collect_fn_doc_edges(
                items,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
            if let Some(o) = other.as_deref() {
                collect_fn_doc_edges(o, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
            collect_fn_doc_edges(
                body,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
        }
        crate::ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            collect_fn_doc_edges(
                items,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
            collect_fn_doc_edges(
                initial,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
            collect_fn_doc_edges(
                body,
                fn_idx_by_name,
                caller_idx,
                direct_doc,
                reverse_callers,
            );
        }
        crate::ir::ExprKind::Reference { owner, key, .. } => {
            if let Some(o) = owner.as_deref() {
                collect_fn_doc_edges(o, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
            if let Some(k) = key.as_deref() {
                collect_fn_doc_edges(k, fn_idx_by_name, caller_idx, direct_doc, reverse_callers);
            }
        }
        crate::ir::ExprKind::Literal(_)
        | crate::ir::ExprKind::Source(_)
        | crate::ir::ExprKind::Derived { .. } => {}
    }
}

#[cfg(test)]
thread_local! {
    static DOC_ENGINE_INDEX_BUILD_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_doc_engine_index_build_count() {
    DOC_ENGINE_INDEX_BUILD_COUNT.with(|c| c.set(0));
}

#[cfg(test)]
pub(crate) fn doc_engine_index_build_count() -> usize {
    DOC_ENGINE_INDEX_BUILD_COUNT.with(std::cell::Cell::get)
}

impl<'a> DocEngineIndex<'a> {
    /// Pre-indexes global host operations, declared operations, and pure helper
    /// function call reachability once for a checked program.
    pub fn new(checked: &'a Checked<'_>, derived: &'a DerivedBroker) -> Self {
        #[cfg(test)]
        DOC_ENGINE_INDEX_BUILD_COUNT.with(|c| c.set(c.get() + 1));

        let mut doc_engine_host_ops = HashSet::new();
        let mut doc_engine_ops = HashSet::new();
        #[cfg(test)]
        let mut build_declaration_scans = 0usize;

        for (op_name, cfg) in &derived.host_ops {
            #[cfg(test)]
            {
                build_declaration_scans += 1;
            }
            if DOC_ENGINE_HOST_ADAPTERS.contains(&cfg.adapter.as_str()) {
                doc_engine_host_ops.insert(op_name.as_str());
                doc_engine_ops.insert(op_name.as_str());
            }
        }
        for op in &checked.program.operations {
            #[cfg(test)]
            {
                build_declaration_scans += 1;
            }
            if op
                .host
                .as_ref()
                .is_some_and(|h| DOC_ENGINE_HOST_ADAPTERS.contains(&h.adapter.name()))
            {
                doc_engine_ops.insert(op.name.as_str());
            }
        }

        let functions = &checked.ir.functions;
        let mut fn_idx_by_name: HashMap<&'a str, usize> = HashMap::with_capacity(functions.len());
        for (idx, func) in functions.iter().enumerate() {
            #[cfg(test)]
            {
                build_declaration_scans += 1;
            }
            fn_idx_by_name.entry(func.name.as_str()).or_insert(idx);
        }

        let mut fn_needs_doc = vec![false; functions.len()];
        let mut reverse_callers: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
        for (idx, func) in functions.iter().enumerate() {
            collect_fn_doc_edges(
                &func.body,
                &fn_idx_by_name,
                idx,
                &mut fn_needs_doc[idx],
                &mut reverse_callers,
            );
        }

        // Propagate doc-engine reachability backwards over the function call graph
        // in O(V + E), handling arbitrary recursion and mutual-recursion cycles.
        let mut worklist: Vec<usize> = fn_needs_doc
            .iter()
            .enumerate()
            .filter_map(|(idx, &direct)| direct.then_some(idx))
            .collect();
        while let Some(callee) = worklist.pop() {
            for &caller in &reverse_callers[callee] {
                if !fn_needs_doc[caller] {
                    fn_needs_doc[caller] = true;
                    worklist.push(caller);
                }
            }
        }

        let mut doc_engine_functions = HashSet::new();
        for (idx, &needs) in fn_needs_doc.iter().enumerate() {
            if needs {
                doc_engine_functions.insert(functions[idx].name.as_str());
            }
        }

        Self {
            doc_engine_host_ops,
            doc_engine_ops,
            doc_engine_functions,
            #[cfg(test)]
            build_declaration_scans,
            #[cfg(test)]
            query_lookups: std::cell::Cell::new(0),
        }
    }

    #[inline]
    fn is_doc_host_op(&self, op_name: &str) -> bool {
        #[cfg(test)]
        self.query_lookups.set(self.query_lookups.get() + 1);
        self.doc_engine_host_ops.contains(op_name)
    }

    #[inline]
    fn is_doc_op(&self, op_name: &str) -> bool {
        #[cfg(test)]
        self.query_lookups.set(self.query_lookups.get() + 1);
        self.doc_engine_ops.contains(op_name)
    }

    #[inline]
    fn is_doc_function(&self, fn_name: &str) -> bool {
        #[cfg(test)]
        self.query_lookups.set(self.query_lookups.get() + 1);
        self.doc_engine_functions.contains(fn_name)
    }

    /// Classifies whether Actor `actor_idx` requires the full in-WASM document
    /// engine using pre-indexed O(1) lookups.
    pub fn actor_needs_doc_engine(
        &self,
        checked: &Checked<'_>,
        derived: &DerivedBroker,
        actor_idx: usize,
    ) -> bool {
        let Some(actor) = checked.ir.actors.get(actor_idx) else {
            return false;
        };
        if let Some(host_op_names) = derived.actor_host_ops.get(actor_idx)
            && host_op_names
                .iter()
                .any(|op_name| self.is_doc_host_op(op_name.as_str()))
        {
            return true;
        }
        if actor
            .uses
            .iter()
            .any(|op_name| self.is_doc_op(op_name.as_str()))
        {
            return true;
        }
        if actor
            .derived
            .iter()
            .any(|d| expr_needs_doc_engine(&d.value, self))
        {
            return true;
        }
        if actor.resources.iter().any(|r| {
            expr_needs_doc_engine(&r.argument, self)
                || r.when
                    .as_ref()
                    .is_some_and(|w| expr_needs_doc_engine(w, self))
                || r.watch
                    .as_ref()
                    .is_some_and(|w| expr_needs_doc_engine(w, self))
        }) {
            return true;
        }
        if actor.interactions.iter().any(|i| {
            expr_needs_doc_engine(&i.accept, self)
                || i.arguments.iter().any(|a| expr_needs_doc_engine(a, self))
        }) {
            return true;
        }
        if actor
            .actions
            .iter()
            .any(|a| stmts_need_doc_engine(&a.body, self))
        {
            return true;
        }
        if nodes_need_doc_engine(&actor.view, self) {
            return true;
        }
        actor
            .surfaces
            .iter()
            .any(|surface| nodes_need_doc_engine(&surface.view, self))
    }
}

fn expr_needs_doc_engine(expr: &crate::ir::Expr, index: &DocEngineIndex<'_>) -> bool {
    match &expr.kind {
        crate::ir::ExprKind::Call(name, args) => {
            if DOC_ENGINE_BUILTINS.contains(&name.as_str()) {
                return true;
            }
            args.iter().any(|a| expr_needs_doc_engine(a, index))
        }
        crate::ir::ExprKind::UserCall { name, arguments } => {
            arguments.iter().any(|a| expr_needs_doc_engine(a, index))
                || index.is_doc_function(name.as_str())
        }
        crate::ir::ExprKind::Binary(_, l, r) => {
            expr_needs_doc_engine(l, index) || expr_needs_doc_engine(r, index)
        }
        crate::ir::ExprKind::Unary(_, a)
        | crate::ir::ExprKind::Length(a)
        | crate::ir::ExprKind::Field(a, _) => expr_needs_doc_engine(a, index),
        crate::ir::ExprKind::If(c, y, n) => {
            expr_needs_doc_engine(c, index)
                || expr_needs_doc_engine(y, index)
                || expr_needs_doc_engine(n, index)
        }
        crate::ir::ExprKind::Record(fields) => {
            fields.iter().any(|(_, v)| expr_needs_doc_engine(v, index))
        }
        crate::ir::ExprKind::List(items) => items.iter().any(|v| expr_needs_doc_engine(v, index)),
        crate::ir::ExprKind::Let { bindings, body } => {
            bindings
                .iter()
                .any(|(_, v)| expr_needs_doc_engine(v, index))
                || expr_needs_doc_engine(body, index)
        }
        crate::ir::ExprKind::Match { value, arms } => {
            expr_needs_doc_engine(value, index)
                || arms
                    .iter()
                    .any(|arm| expr_needs_doc_engine(&arm.body, index))
        }
        crate::ir::ExprKind::Transform { items, body, .. } => {
            expr_needs_doc_engine(items, index) || expr_needs_doc_engine(body, index)
        }
        crate::ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            expr_needs_doc_engine(items, index)
                || other
                    .as_deref()
                    .is_some_and(|o| expr_needs_doc_engine(o, index))
                || expr_needs_doc_engine(body, index)
        }
        crate::ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            expr_needs_doc_engine(items, index)
                || expr_needs_doc_engine(initial, index)
                || expr_needs_doc_engine(body, index)
        }
        crate::ir::ExprKind::Reference { owner, key, .. } => {
            owner
                .as_deref()
                .is_some_and(|o| expr_needs_doc_engine(o, index))
                || key
                    .as_deref()
                    .is_some_and(|k| expr_needs_doc_engine(k, index))
        }
        crate::ir::ExprKind::Literal(_)
        | crate::ir::ExprKind::Source(_)
        | crate::ir::ExprKind::Derived { .. } => false,
    }
}

fn stmts_need_doc_engine(stmts: &[crate::ir::Statement], index: &DocEngineIndex<'_>) -> bool {
    for stmt in stmts {
        let hit = match stmt {
            crate::ir::Statement::Set { value, .. } => expr_needs_doc_engine(value, index),
            crate::ir::Statement::Update { current, value, .. } => {
                expr_needs_doc_engine(current, index) || expr_needs_doc_engine(value, index)
            }
            crate::ir::Statement::If {
                condition, yes, no, ..
            } => {
                expr_needs_doc_engine(condition, index)
                    || stmts_need_doc_engine(yes, index)
                    || stmts_need_doc_engine(no, index)
            }
            crate::ir::Statement::Match { value, arms, .. } => {
                expr_needs_doc_engine(value, index)
                    || arms
                        .iter()
                        .any(|arm| stmts_need_doc_engine(&arm.body, index))
            }
            crate::ir::Statement::For { items, body, .. } => {
                expr_needs_doc_engine(items, index) || stmts_need_doc_engine(body, index)
            }
            crate::ir::Statement::Await { argument, .. }
            | crate::ir::Statement::Invoke { argument, .. } => {
                expr_needs_doc_engine(argument, index)
            }
            crate::ir::Statement::InvokeUpdate { current, value, .. } => {
                expr_needs_doc_engine(current, index) || expr_needs_doc_engine(value, index)
            }
            crate::ir::Statement::Invalidate { predicate, .. } => {
                expr_needs_doc_engine(predicate, index)
            }
            crate::ir::Statement::ResourceCommand { key: Some(k), .. } => {
                expr_needs_doc_engine(k, index)
            }
            crate::ir::Statement::Emit {
                argument,
                arguments,
                ..
            } => {
                expr_needs_doc_engine(argument, index)
                    || arguments.iter().any(|a| expr_needs_doc_engine(a, index))
            }
            crate::ir::Statement::ResourceCommand { key: None, .. }
            | crate::ir::Statement::Refresh(_, _)
            | crate::ir::Statement::Cancel(_, _)
            | crate::ir::Statement::CancelAction(_, _) => false,
        };
        if hit {
            return true;
        }
    }
    false
}

fn nodes_need_doc_engine(nodes: &[crate::ir::Node], index: &DocEngineIndex<'_>) -> bool {
    for node in nodes {
        match node {
            crate::ir::Node::Element {
                tag,
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                if tag.eq_ignore_ascii_case("document")
                    || binding
                        .as_ref()
                        .is_some_and(|b| expr_needs_doc_engine(&b.value, index))
                    || dynamic.values().any(|e| expr_needs_doc_engine(e, index))
                    || events.values().any(|ev| {
                        ev.arguments.iter().any(|a| expr_needs_doc_engine(a, index))
                            || ev
                                .policy
                                .as_ref()
                                .is_some_and(|p| p.iter().any(|e| expr_needs_doc_engine(e, index)))
                            || ev
                                .activation
                                .as_ref()
                                .is_some_and(|a| expr_needs_doc_engine(&a.argument, index))
                    })
                    || nodes_need_doc_engine(children, index)
                {
                    return true;
                }
            }
            crate::ir::Node::Host {
                operation,
                argument,
                event,
                reference,
                ..
            } => {
                if index.is_doc_host_op(operation.as_str())
                    || expr_needs_doc_engine(argument, index)
                    || event
                        .arguments
                        .iter()
                        .any(|a| expr_needs_doc_engine(a, index))
                    || event
                        .policy
                        .as_ref()
                        .is_some_and(|p| p.iter().any(|e| expr_needs_doc_engine(e, index)))
                    || event
                        .activation
                        .as_ref()
                        .is_some_and(|a| expr_needs_doc_engine(&a.argument, index))
                    || reference
                        .as_ref()
                        .is_some_and(|r| expr_needs_doc_engine(r, index))
                {
                    return true;
                }
            }
            crate::ir::Node::If {
                condition, yes, no, ..
            } => {
                if expr_needs_doc_engine(condition, index)
                    || nodes_need_doc_engine(yes, index)
                    || nodes_need_doc_engine(no, index)
                {
                    return true;
                }
            }
            crate::ir::Node::Each {
                items,
                key,
                children,
                ..
            } => {
                if expr_needs_doc_engine(items, index)
                    || expr_needs_doc_engine(key, index)
                    || nodes_need_doc_engine(children, index)
                {
                    return true;
                }
            }
            crate::ir::Node::Fragment { children, .. } => {
                if nodes_need_doc_engine(children, index) {
                    return true;
                }
            }
            crate::ir::Node::Scope {
                props, children, ..
            } => {
                if props.values().any(|e| expr_needs_doc_engine(e, index))
                    || nodes_need_doc_engine(children, index)
                {
                    return true;
                }
            }
            crate::ir::Node::Slot {
                arguments,
                fallback,
                ..
            } => {
                if arguments.values().any(|e| expr_needs_doc_engine(e, index))
                    || nodes_need_doc_engine(fallback, index)
                {
                    return true;
                }
            }
            crate::ir::Node::Text { value } => {
                if expr_needs_doc_engine(value, index) {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` when Actor `actor_idx` requires the full in-WASM document
/// engine (`actor_wasm_runtime.wasm`), checking whether it uses any document
/// host op (`document_editor`, `editor_command`, `editor_state`,
/// `document_reader`, `document_reader_v2`, `document_parse`,
/// `document_export`), renders a `<document>` node, or calls
/// `document_outline` / `document_range_valid` (directly or via helper functions).
/// Non-document actors can run on `actor_wasm_runtime_core.wasm`.
pub fn actor_needs_doc_engine(
    checked: &Checked<'_>,
    derived: &DerivedBroker,
    actor_idx: usize,
) -> bool {
    DocEngineIndex::new(checked, derived).actor_needs_doc_engine(checked, derived, actor_idx)
}

/// Classifies Actor `actor_idx` using a prebuilt [`DocEngineIndex`].
pub fn actor_needs_doc_engine_with_index(
    checked: &Checked<'_>,
    derived: &DerivedBroker,
    actor_idx: usize,
    index: &DocEngineIndex<'_>,
) -> bool {
    index.actor_needs_doc_engine(checked, derived, actor_idx)
}

/// Builds a complete [`WasmManifest`] from a checked program, derived broker
/// configuration, artifact digests, and target options.
pub fn build_manifest(
    checked: &Checked<'_>,
    derived: &DerivedBroker,
    dom_shell_features: DomShellFeatures,
    artifacts: BTreeMap<String, ArtifactDigest>,
    runtime: RuntimeRefs,
    base: &ApplicationBase,
    embed: bool,
) -> WasmManifest {
    let value_profile = checked
        .neutral
        .as_ref()
        .map(|n| n.value_profile)
        .unwrap_or_default();
    let actor_isolation = if checked.ir.actors.is_empty() {
        ActorIsolationMode::NotApplicable
    } else if dom_shell_features.has_per_actor_isolation || runtime.actor_modules.is_some() {
        ActorIsolationMode::PerActor
    } else {
        ActorIsolationMode::Shared
    };
    let wir_version = match actor_isolation {
        ActorIsolationMode::PerActor => Some(super::ir_encode::WIR_STORE_SCHEMA_VERSION),
        ActorIsolationMode::NotApplicable => None,
        ActorIsolationMode::Shared => super::ir_encode::encode_with_profile(checked, value_profile)
            .ok()
            .and_then(|bytes| wir_version_from_bytes(&bytes)),
    };
    let doc_index = DocEngineIndex::new(checked, derived);
    build_manifest_checked(
        None,
        checked,
        derived,
        &doc_index,
        None,
        dom_shell_features,
        artifacts,
        runtime,
        base,
        embed,
        actor_isolation,
        value_profile,
        wir_version,
        None,
        None,
    )
}

fn lower_layout_nodes(nodes: &[crate::ast::LayoutNode]) -> Vec<LayoutManifestNode> {
    nodes
        .iter()
        .map(|node| match node {
            crate::ast::LayoutNode::Element {
                tag,
                attributes,
                children,
                ..
            } => LayoutManifestNode::Element {
                tag: tag.clone(),
                attrs: attributes.clone(),
                children: lower_layout_nodes(children),
            },
            crate::ast::LayoutNode::Text { value, .. } => LayoutManifestNode::Text {
                text: value.clone(),
            },
            crate::ast::LayoutNode::ActorSlot { name, .. } => LayoutManifestNode::Slot {
                slot_id: name.clone(),
            },
        })
        .collect()
}

const MAX_LAYOUT_DEPTH: usize = 32;
const MAX_LAYOUT_NODES: usize = 512;
const MAX_LAYOUT_SLOTS: usize = 64;

fn is_valid_layout_slot_id(slot_id: &str) -> bool {
    let bytes = slot_id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn is_allowed_layout_tag(tag: &str) -> bool {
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

fn is_allowed_layout_attr(name: &str) -> bool {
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

fn write_layout_html_nodes<'a>(
    nodes: &'a [LayoutManifestNode],
    depth: usize,
    node_count: &mut usize,
    seen_slots: &mut std::collections::BTreeSet<&'a str>,
    out: &mut String,
) {
    if depth > MAX_LAYOUT_DEPTH {
        return;
    }
    for node in nodes {
        if *node_count >= MAX_LAYOUT_NODES {
            return;
        }
        *node_count += 1;
        match node {
            LayoutManifestNode::Text { text } => {
                out.push_str(&crate::backends::web::html::escape(text));
            }
            LayoutManifestNode::Slot { slot_id } => {
                if !is_valid_layout_slot_id(slot_id)
                    || seen_slots.len() >= MAX_LAYOUT_SLOTS
                    || !seen_slots.insert(slot_id.as_str())
                {
                    continue;
                }
                out.push_str("<div data-wodget-slot=\"");
                out.push_str(&crate::backends::web::html::escape(slot_id));
                out.push_str("\"></div>");
            }
            LayoutManifestNode::Element {
                tag,
                attrs,
                children,
            } => {
                if !is_allowed_layout_tag(tag) || depth + 1 > MAX_LAYOUT_DEPTH {
                    continue;
                }
                let lower_tag = tag.to_ascii_lowercase();
                out.push('<');
                out.push_str(&lower_tag);
                for (name, value) in attrs {
                    if !is_allowed_layout_attr(name) {
                        continue;
                    }
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    out.push_str(&crate::backends::web::html::escape(value));
                    out.push('"');
                }
                out.push('>');
                write_layout_html_nodes(children, depth + 1, node_count, seen_slots, out);
                out.push_str("</");
                out.push_str(&lower_tag);
                out.push('>');
            }
        }
    }
}

/// Renders a deterministic, HTML-escaped static layout skeleton string using
/// only the closed 21-tag structural allowlist, closed attribute allowlist,
/// strict slot IDs, and bounded depth/node/slot limits, with
/// `<div data-wodget-slot="<slot_id>"></div>` placeholders.
pub fn render_layout_html(nodes: &[LayoutManifestNode]) -> String {
    let mut out = String::new();
    let mut node_count = 0usize;
    let mut seen_slots = std::collections::BTreeSet::new();
    write_layout_html_nodes(nodes, 0, &mut node_count, &mut seen_slots, &mut out);
    out
}

/// Builds a complete [`WasmManifest`] deriving `fetch_profile` through
/// `fetch_profile::build_wasm_report` (including source-pin inventory checks).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_manifest_checked(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    derived: &DerivedBroker,
    doc_index: &DocEngineIndex<'_>,
    precomputed_any_actor_needs_doc: Option<bool>,
    dom_shell_features: DomShellFeatures,
    artifacts: BTreeMap<String, ArtifactDigest>,
    runtime: RuntimeRefs,
    base: &ApplicationBase,
    embed: bool,
    actor_isolation: ActorIsolationMode,
    value_profile: super::ValueProfile,
    wir_version: Option<u32>,
    source_pins: Option<&str>,
    relays: Option<RelayManifest>,
) -> WasmManifest {
    let report = checked.flow_contract();
    let status = report
        .status
        .expect("checked program has a flow contract status");
    let flow_contract = FlowContractManifest {
        schema_version: 2,
        contract_identity: checked.flow_contract_identity().to_owned(),
        status: status.name().to_owned(),
        rule_count: report.rules.len(),
    };

    let execution = if embed {
        Execution::WasmEmbed
    } else {
        Execution::WasmStandalone
    };
    let fetch_profile =
        derive_checked_fetch_profile(provider_checked, checked, execution, source_pins);

    let assets: BTreeMap<String, crate::assets::bundle::AssetEntry> = checked
        .assets
        .manifest
        .assets
        .iter()
        .map(|entry| (entry.symbol.clone(), entry.clone()))
        .collect();

    let broker_declared: Vec<WireGrant> = derived
        .policy
        .declared
        .iter()
        .copied()
        .map(WireGrant::from)
        .collect();
    let broker_approved: Vec<WireGrant> = derived
        .policy
        .approved
        .iter()
        .copied()
        .map(WireGrant::from)
        .collect();

    let mut surfaces = Vec::new();
    for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
        for surf in &actor.surfaces {
            surfaces.push(SurfaceManifestEntry {
                slot_id: surf.slot.clone(),
                actor_idx,
                actor_name: actor.name.clone(),
            });
        }
    }
    let layout_tree = lower_layout_nodes(&checked.program.layout_nodes);
    let layout_html = (!layout_tree.is_empty()).then(|| render_layout_html(&layout_tree));

    let any_actor_needs_doc = precomputed_any_actor_needs_doc.unwrap_or_else(|| {
        (0..checked.ir.actors.len())
            .any(|idx| doc_index.actor_needs_doc_engine(checked, derived, idx))
    });
    let needs_doc_engine = dom_shell_features.needs_doc_engine() || any_actor_needs_doc;
    let enable_ssr = dom_shell_features.has_hydration || runtime.stream_swap.is_some();
    let required_capabilities = match actor_isolation {
        ActorIsolationMode::PerActor => {
            let needs_wir = runtime
                .actor_modules
                .as_ref()
                .map(|mods| mods.iter().any(|m| m.needs_wir))
                .unwrap_or(true);
            Some(compute_required_capabilities(
                needs_wir,
                enable_ssr,
                needs_doc_engine,
                true,
            ))
        }
        ActorIsolationMode::Shared => Some(compute_required_capabilities(
            runtime.wir.is_some(),
            enable_ssr,
            needs_doc_engine,
            false,
        )),
        ActorIsolationMode::NotApplicable => Some(compute_required_capabilities(
            true,
            enable_ssr,
            needs_doc_engine,
            false,
        )),
    };
    let runtime_profile = if needs_doc_engine {
        "full".to_owned()
    } else {
        dom_shell_features.runtime_profile().to_owned()
    };

    WasmManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        target: if embed {
            "wasm-embed".to_owned()
        } else {
            "wasm-standalone".to_owned()
        },
        profile: profile_str(checked).to_owned(),
        title: checked.program.title.clone(),
        layout: checked.program.layout.clone(),
        base_path: base.as_str().to_owned(),
        actor_isolation: Some(actor_isolation),
        actor_count: checked.ir.actors.len(),
        actor_names: derived.actor_names.clone(),
        actor_host_ops: derived.actor_host_ops.clone(),
        value_profile,
        wir_version: wir_version.unwrap_or(match value_profile {
            super::ValueProfile::Bounded => WIR_VERSION,
            super::ValueProfile::Complete => super::ir_encode::WIR_PROFILE_VERSION,
        }),
        runtime_profile,
        needs_doc_engine,
        required_capabilities,
        dom_shell_features,
        ses_required: false,
        approval_digest: checked.neutral.as_ref().map(|n| n.approval_digest.clone()),
        artifacts,
        published_files: Vec::new(),
        assets,
        runtime,
        fetch_profile,
        flow_contract,
        capabilities: derived.capabilities.clone(),
        op_to_slot: derived.op_to_slot.clone(),
        op_to_binding: derived.op_to_binding.clone(),
        origins: derived.origins.clone(),
        img_origins: derived.img_origins.iter().cloned().collect(),
        routes: derived.routes.clone(),
        broker_declared,
        broker_approved,
        actor_grants: derived.actor_grants.clone(),
        host_ops: derived.host_ops.clone(),
        navigation_routes: navigation::plans(checked),
        surfaces,
        layout_tree,
        layout_html,
        relays,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backends::web::profile::Profile, check::check_profile, parser};

    #[test]
    fn derive_relay_manifest_produces_deterministic_store_and_invalidation_tables() {
        let source = r#"
app "RelayDerivationTest" {
  layout workspace;
  union SaveOutcome {
    Saved(text);
    Skipped(text);
  }
  data Shared {
    status: text = "idle";
    counter: number = 0;
  }
  capability set_status writes Shared.status;
  capability save_all mutation(text) -> text invalidates list_items;
  capability save_cond mutation(text) -> SaveOutcome invalidates list_items when Saved;
  capability list_items query(text) -> text;

  actor writer {
    uses set_status;
    uses save_all;
    uses save_cond;
    action run() {
      invoke set_status("busy");
      let _a = await save_all("x");
      let _b = await save_cond("y");
    }
    view { <button on:click={run()}>Run</button> }
  }

  actor reader {
    reads Shared;
    uses list_items;
    resource items: text = list_items(Shared.status);
    view { <p>{Shared.status}</p> }
  }
}
"#;
        let policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "unions": {
    "SaveOutcome": { "Saved": "text", "Skipped": "text" }
  },
  "data": {
    "Shared": { "fields": { "status": "text", "counter": "number" } }
  },
  "capabilities": {
    "set_status": { "store": "Shared", "field": "status" }
  },
  "operations": {
    "save_all": {
      "kind": "mutation",
      "input": "text",
      "output": "text",
      "binding": "api",
      "invalidates": [{ "queries": ["list_items"] }]
    },
    "save_cond": {
      "kind": "mutation",
      "input": "text",
      "output": { "record": "SaveOutcome" },
      "binding": "api",
      "invalidates": [{ "queries": ["list_items"], "when": "Saved" }]
    },
    "list_items": {
      "kind": "query",
      "input": "text",
      "output": "text",
      "binding": "api"
    }
  },
  "providers": {
    "api": { "transport": "json", "path": "/api/relay" }
  },
  "actors": {
    "writer": { "reads": [], "uses": ["set_status", "save_all", "save_cond"] },
    "reader": { "reads": ["Shared"], "uses": ["list_items"] }
  }
}"#,
        )
        .expect("parse policy");
        let program = parser::parse(source).expect("parse program");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        let relays = derive_relay_manifest(&checked, Some(&policy)).expect("derive relay manifest");
        assert_eq!(relays.max_relay_passes, DEFAULT_MAX_RELAY_PASSES);
        assert_eq!(relays.store_ids.get("Shared"), Some(&0));
        assert_eq!(relays.field_ids["Shared"].get("counter"), Some(&0));
        assert_eq!(relays.field_ids["Shared"].get("status"), Some(&1));
        assert_eq!(relays.op_ids.get("list_items"), Some(&0));
        assert_eq!(relays.op_ids.get("save_all"), Some(&1));
        assert_eq!(relays.op_ids.get("save_cond"), Some(&2));
        assert_eq!(relays.when_tag_ids.get(""), Some(&0));
        assert_eq!(relays.when_tag_ids.get("Saved"), Some(&1));
        assert_eq!(relays.query_ids.get("list_items"), Some(&0));

        let expected_write = RelayStoreWriteGrant {
            writer_actor: 0,
            cap_id: 0,
            store_id: 0,
            field_id: 1,
        };
        assert_eq!(relays.declared_writes, vec![expected_write.clone()]);
        assert_eq!(relays.approved_writes, vec![expected_write]);
        assert_eq!(
            relays.approved_reads,
            vec![RelayStoreReadGrant {
                reader_actor: 1,
                store_id: 0,
            }]
        );

        let expected_invs = vec![
            RelayInvalidationEdge {
                writer_actor: 0,
                op_id: 1,
                when_tag: 0,
                reader_actor: 1,
                query_id: 0,
                late_allowed: false,
            },
            RelayInvalidationEdge {
                writer_actor: 0,
                op_id: 2,
                when_tag: 1,
                reader_actor: 1,
                query_id: 0,
                late_allowed: false,
            },
        ];
        assert_eq!(relays.declared_invalidations, expected_invs);
        assert_eq!(relays.approved_invalidations, expected_invs);

        assert_eq!(
            relays.flow_graph_relays,
            vec![
                RelayFlowEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 0,
                    sub_id: 1,
                },
                RelayFlowEdge {
                    kind: RELAY_KIND_INVALIDATION,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 1,
                    sub_id: 0,
                },
                RelayFlowEdge {
                    kind: RELAY_KIND_INVALIDATION,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 2,
                    sub_id: 0,
                },
            ]
        );

        // Serde round-trip stability.
        let json = serde_json::to_string(&relays).expect("serialize RelayManifest");
        let decoded: RelayManifest =
            serde_json::from_str(&json).expect("deserialize RelayManifest");
        assert_eq!(decoded, relays);
    }

    #[test]
    fn actor_needs_doc_engine_distinguishes_document_and_core_actors() {
        let source = r#"
app "DocVsCoreActors" {
  layout workspace;
  type Format = enum { values: ["markdown", "plain"]; };
  type ErrorCode = enum {
    values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"];
  };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record ExportInput { document: document; format: Format; }
  record Exported { text: doc_text; }
  record Heading { node: text; level: number; text: text; }
  union ExportReply { Ok(Exported); Error(Problem); }
  capability export_doc query(ExportInput) -> ExportReply host document_export;

  actor doc_actor {
    uses export_doc;
    view { <p>{"doc"}</p> }
  }

  actor core_actor {
    view { <p>{"core"}</p> }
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
  "data": {},
  "capabilities": {},
  "operations": {
    "export_doc": {
      "kind": "query",
      "input": { "record": "ExportInput" },
      "output": { "record": "ExportReply" },
      "binding": "export"
    }
  },
  "providers": {
    "export": { "transport": "host", "adapter": "document_export" }
  },
  "actors": {
    "doc_actor": { "reads": [], "uses": ["export_doc"] },
    "core_actor": { "reads": [], "uses": [] }
  }
}"#,
        )
        .expect("parse policy");
        let program = parser::parse(source).expect("parse program");
        let checked = check_profile(&program, &policy, Profile::Uix1).expect("check program");
        let derived = derive_broker(&checked, Some(&policy)).expect("derive broker");

        assert!(actor_needs_doc_engine(&checked, &derived, 0));
        assert!(!actor_needs_doc_engine(&checked, &derived, 1));
        assert!(!actor_needs_doc_engine(&checked, &derived, 99));
    }

    #[test]
    fn derive_relay_manifest_omits_uninvoked_uses_invalidations_preserving_ai06_coverage() {
        let source = r#"
app "UnusedOpAI06" {
  layout workspace;
  capability save_unused mutation(text) -> text invalidates list_items;
  capability list_items query(text) -> text;

  actor writer {
    uses save_unused;
    view { <p>{"idle"}</p> }
  }

  actor reader {
    uses list_items;
    resource items: text = list_items("q");
    view { <p>{"items"}</p> }
  }
}
"#;
        let policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "operations": {
    "save_unused": {
      "kind": "mutation",
      "input": "text",
      "output": "text",
      "binding": "api",
      "invalidates": [{ "queries": ["list_items"] }]
    },
    "list_items": {
      "kind": "query",
      "input": "text",
      "output": "text",
      "binding": "api"
    }
  },
  "providers": {
    "api": { "transport": "json", "path": "/api/test" }
  },
  "actors": {
    "writer": { "reads": [], "uses": ["save_unused"] },
    "reader": { "reads": [], "uses": ["list_items"] }
  }
}"#,
        )
        .expect("parse policy");
        let program = parser::parse(source).expect("parse program");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");
        let relays = derive_relay_manifest(&checked, Some(&policy)).expect("derive relay manifest");

        // `writer` never invokes `save_unused`, so `declared_invalidations` must stay empty
        // and every `declared ∩ approved` edge remains covered by `flow_graph_relays`.
        assert!(relays.declared_invalidations.is_empty());
        assert!(relays.flow_graph_relays.is_empty());
        validate_relay_manifest_budget(&relays).expect("empty relay manifest fits budget");
        verify_relay_ai06_coverage(&relays).expect("empty relay manifest satisfies AI-06");
    }

    #[test]
    fn relay_manifest_budget_rejects_oversized_flow_graph_relays_and_checks_ai06() {
        let mut relays = RelayManifest {
            max_relay_passes: DEFAULT_MAX_RELAY_PASSES,
            cap_ids: BTreeMap::new(),
            store_ids: BTreeMap::new(),
            field_ids: BTreeMap::new(),
            op_ids: BTreeMap::new(),
            when_tag_ids: BTreeMap::new(),
            query_ids: BTreeMap::new(),
            declared_writes: Vec::new(),
            approved_writes: Vec::new(),
            approved_reads: Vec::new(),
            declared_invalidations: Vec::new(),
            approved_invalidations: Vec::new(),
            flow_graph_relays: (0..=MAX_RELAY_TABLE_LEN)
                .map(|i| RelayFlowEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 0,
                    sub_id: i,
                })
                .collect(),
        };

        let err = validate_relay_manifest_budget(&relays)
            .expect_err("flow_graph_relays exceeding MAX_RELAY_TABLE_LEN must fail closed");
        assert_eq!(err.code, "WASM_RELAY_BUDGET");
        assert!(err.message.contains("flow_graph_relays"));

        // Exact boundary (4096 entries) succeeds and reports exact wire byte count.
        relays.flow_graph_relays.pop();
        assert_eq!(relays.flow_graph_relays.len(), MAX_RELAY_TABLE_LEN);
        assert_eq!(
            relay_init_wire_bytes(&relays),
            8 + 6 * 4 + MAX_RELAY_TABLE_LEN * 17
        );
        validate_relay_manifest_budget(&relays).expect("boundary table len must pass");

        // AI-06 coverage rejects an uncovered dual-approved store write and accepts when covered.
        let write = RelayStoreWriteGrant {
            writer_actor: 0,
            cap_id: 0,
            store_id: 2,
            field_id: 7,
        };
        relays.declared_writes.push(write.clone());
        relays.approved_writes.push(write);
        relays.approved_reads.push(RelayStoreReadGrant {
            reader_actor: 1,
            store_id: 2,
        });
        let cov_err = verify_relay_ai06_coverage(&relays)
            .expect_err("uncovered store write must fail AI-06 coverage");
        assert_eq!(cov_err.code, "WASM_RELAY_AI06");

        relays.flow_graph_relays[0] = RelayFlowEdge {
            kind: RELAY_KIND_STORE,
            writer_actor: 0,
            reader_actor: 1,
            channel_id: 2,
            sub_id: 7,
        };
        verify_relay_ai06_coverage(&relays).expect("covered store write must satisfy AI-06");
    }

    fn build_store_fanout_program(
        writers: usize,
        readers: usize,
        extra_edge: bool,
    ) -> (String, Policy) {
        let total_actors = writers.max(readers);
        let mut src = String::from("app \"StoreFanout\" {\n  layout workspace;\n");
        src.push_str("  data Shared { v: text = \"init\"; }\n");
        src.push_str("  capability write_shared writes Shared.v;\n");
        if extra_edge {
            src.push_str("  data Extra { v: text = \"e\"; }\n");
            src.push_str("  capability write_extra writes Extra.v;\n");
        }

        let mut actors_json = serde_json::Map::new();
        for i in 0..total_actors {
            let is_writer = i < writers;
            let is_reader = i < readers;
            let writes_extra = extra_edge && i == 0;
            let reads_extra = extra_edge && i == 1.min(total_actors.saturating_sub(1));

            src.push_str(&format!("  actor a{i} {{\n"));
            let mut reads = Vec::new();
            let mut uses = Vec::new();
            if is_reader {
                src.push_str("    reads Shared;\n");
                reads.push(serde_json::Value::String("Shared".to_owned()));
            }
            if reads_extra {
                src.push_str("    reads Extra;\n");
                reads.push(serde_json::Value::String("Extra".to_owned()));
            }
            if is_writer {
                src.push_str("    uses write_shared;\n");
                uses.push(serde_json::Value::String("write_shared".to_owned()));
            }
            if writes_extra {
                src.push_str("    uses write_extra;\n");
                uses.push(serde_json::Value::String("write_extra".to_owned()));
            }
            if is_writer || writes_extra {
                src.push_str("    action run() {\n");
                if is_writer {
                    src.push_str("      invoke write_shared(\"v\");\n");
                }
                if writes_extra {
                    src.push_str("      invoke write_extra(\"e\");\n");
                }
                src.push_str("    }\n");
            }
            match (is_writer || writes_extra, is_reader, reads_extra) {
                (true, true, true) => {
                    src.push_str(
                        "    view { <button on:click={run()}>{Shared.v}{Extra.v}</button> }\n",
                    );
                }
                (true, true, false) => {
                    src.push_str("    view { <button on:click={run()}>{Shared.v}</button> }\n");
                }
                (true, false, true) => {
                    src.push_str("    view { <button on:click={run()}>{Extra.v}</button> }\n");
                }
                (true, false, false) => {
                    src.push_str("    view { <button on:click={run()}>{\"w\"}</button> }\n");
                }
                (false, true, true) => {
                    src.push_str("    view { <p>{Shared.v}{Extra.v}</p> }\n");
                }
                (false, true, false) => {
                    src.push_str("    view { <p>{Shared.v}</p> }\n");
                }
                (false, false, true) => {
                    src.push_str("    view { <p>{Extra.v}</p> }\n");
                }
                (false, false, false) => {
                    src.push_str("    view { <p>{\"idle\"}</p> }\n");
                }
            }
            src.push_str("  }\n");
            actors_json.insert(
                format!("a{i}"),
                serde_json::json!({ "reads": reads, "uses": uses }),
            );
        }
        src.push_str("}\n");

        let mut data_json = serde_json::Map::new();
        data_json.insert(
            "Shared".to_owned(),
            serde_json::json!({ "fields": { "v": "text" } }),
        );
        let mut caps_json = serde_json::Map::new();
        caps_json.insert(
            "write_shared".to_owned(),
            serde_json::json!({ "store": "Shared", "field": "v" }),
        );
        if extra_edge {
            data_json.insert(
                "Extra".to_owned(),
                serde_json::json!({ "fields": { "v": "text" } }),
            );
            caps_json.insert(
                "write_extra".to_owned(),
                serde_json::json!({ "store": "Extra", "field": "v" }),
            );
        }

        let policy_val = serde_json::json!({
            "schema_version": 3,
            "data": data_json,
            "capabilities": caps_json,
            "operations": {},
            "providers": {},
            "actors": actors_json,
        });
        let policy = Policy::from_json(&policy_val.to_string()).expect("parse fanout policy");
        (src, policy)
    }

    #[test]
    fn derive_relay_manifest_enforces_exact_4095_4096_4097_and_aborts_dense_65x64_early() {
        // 1. Exact 4,095 store relay edges (65 writers x 63 readers) passes.
        {
            let (src, policy) = build_store_fanout_program(65, 63, false);
            let program = parser::parse(&src).expect("parse 65x63");
            let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 65x63");
            let relays = derive_relay_manifest(&checked, Some(&policy))
                .expect("4,095 flow_graph_relays must pass");
            assert_eq!(relays.declared_writes.len(), 65);
            assert_eq!(relays.approved_writes.len(), 65);
            assert_eq!(relays.approved_reads.len(), 63);
            assert_eq!(relays.flow_graph_relays.len(), 4095);
            let expected_bytes = 32 + 65 * 16 + 65 * 16 + 63 * 8 + 4095 * 17;
            assert_eq!(checked_relay_init_wire_bytes(&relays), Some(expected_bytes));
            assert_eq!(relay_init_wire_bytes(&relays), expected_bytes);
            validate_relay_manifest_budget(&relays).expect("4,095 budget passes");
            verify_relay_ai06_coverage(&relays).expect("4,095 AI-06 coverage passes");
        }

        // 2. Exact 4,096 store relay edges (64 writers x 64 readers) passes.
        {
            let (src, policy) = build_store_fanout_program(64, 64, false);
            let program = parser::parse(&src).expect("parse 64x64");
            let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 64x64");
            let relays = derive_relay_manifest(&checked, Some(&policy))
                .expect("4,096 flow_graph_relays must pass");
            assert_eq!(relays.declared_writes.len(), 64);
            assert_eq!(relays.approved_writes.len(), 64);
            assert_eq!(relays.approved_reads.len(), 64);
            assert_eq!(relays.flow_graph_relays.len(), 4096);
            let expected_bytes = 32 + 64 * 16 + 64 * 16 + 64 * 8 + 4096 * 17;
            assert_eq!(checked_relay_init_wire_bytes(&relays), Some(expected_bytes));
            validate_relay_manifest_budget(&relays).expect("4,096 budget passes");
            verify_relay_ai06_coverage(&relays).expect("4,096 AI-06 coverage passes");
        }

        // 3. Exact 4,097 store relay edges (64x64 + 1 extra store edge) fails incrementally.
        {
            let (src, policy) = build_store_fanout_program(64, 64, true);
            let program = parser::parse(&src).expect("parse 4097");
            let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 4097");
            let err = derive_relay_manifest(&checked, Some(&policy))
                .expect_err("4,097 flow_graph_relays must fail with WASM_RELAY_BUDGET");
            assert_eq!(err.code, "WASM_RELAY_BUDGET");
            assert!(err.message.contains("flow_graph_relays"));
            let stats = LAST_RELAY_BUILD_STATS.with(|s| s.get());
            assert_eq!(
                stats.peak_flow_graph_relays, MAX_RELAY_TABLE_LEN,
                "builder must reject on the 4,097th edge without allocating past MAX_RELAY_TABLE_LEN"
            );
        }

        // 4. Dense 65 x 64 = 4,160 fan-out aborts early at 4,096 (never materializing 4,160).
        {
            let (src, policy) = build_store_fanout_program(65, 64, false);
            let program = parser::parse(&src).expect("parse 65x64");
            let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 65x64");
            let err = derive_relay_manifest(&checked, Some(&policy))
                .expect_err("65x64 = 4,160 fan-out must fail early with WASM_RELAY_BUDGET");
            assert_eq!(err.code, "WASM_RELAY_BUDGET");
            assert!(err.message.contains("flow_graph_relays"));
            let stats = LAST_RELAY_BUILD_STATS.with(|s| s.get());
            assert_eq!(
                stats.peak_flow_graph_relays, MAX_RELAY_TABLE_LEN,
                "65x64 fan-out must abort at 4,096 materialized edges, never 4,160"
            );
        }
    }

    #[test]
    fn derive_relay_manifest_rejects_dense_invalidation_fanout_before_flow_lowering() {
        let writers = 65usize;
        let readers = 64usize;
        let mut src = String::from("app \"InvFanout\" {\n  layout workspace;\n");
        src.push_str("  capability mutate_all mutation(text) -> text invalidates query_all;\n");
        src.push_str("  capability query_all query(text) -> text;\n");
        let mut actors_json = serde_json::Map::new();
        for i in 0..writers {
            let is_reader = i < readers;
            src.push_str(&format!("  actor a{i} {{\n"));
            let mut uses = vec![serde_json::Value::String("mutate_all".to_owned())];
            src.push_str("    uses mutate_all;\n");
            if is_reader {
                src.push_str("    uses query_all;\n");
                uses.push(serde_json::Value::String("query_all".to_owned()));
                src.push_str("    resource items: text = query_all(\"q\");\n");
            }
            src.push_str("    action run() { let _r = await mutate_all(\"x\"); }\n");
            src.push_str("    view { <button on:click={run()}>{\"go\"}</button> }\n");
            src.push_str("  }\n");
            actors_json.insert(
                format!("a{i}"),
                serde_json::json!({ "reads": [], "uses": uses }),
            );
        }
        src.push_str("}\n");
        let policy = Policy::from_json(
            &serde_json::json!({
                "schema_version": 3,
                "data": {},
                "capabilities": {},
                "operations": {
                    "mutate_all": {
                        "kind": "mutation",
                        "input": "text",
                        "output": "text",
                        "binding": "api",
                        "invalidates": [{ "queries": ["query_all"] }]
                    },
                    "query_all": {
                        "kind": "query",
                        "input": "text",
                        "output": "text",
                        "binding": "api"
                    }
                },
                "providers": {
                    "api": { "transport": "json", "path": "/api/inv" }
                },
                "actors": actors_json,
            })
            .to_string(),
        )
        .expect("parse inv fanout policy");
        let program = parser::parse(&src).expect("parse inv fanout");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check inv fanout");

        let err = derive_relay_manifest(&checked, Some(&policy))
            .expect_err("65x64 invalidation fan-out must fail early");
        assert_eq!(err.code, "WASM_RELAY_BUDGET");
        assert!(err.message.contains("declared_invalidations"));
        let stats = LAST_RELAY_BUILD_STATS.with(|s| s.get());
        assert_eq!(stats.peak_declared_invalidations, MAX_RELAY_TABLE_LEN);
        assert!(
            !stats.lowered_fresh && !stats.reused_lowered,
            "over-budget declared_invalidations must reject before invoking flow_contract::lower::lower"
        );
    }

    #[test]
    fn derive_relay_manifest_enforces_wire_byte_budget_and_reuses_compatible_lowered_graph() {
        let (src, policy) = build_store_fanout_program(4, 4, false);
        let program = parser::parse(&src).expect("parse 4x4");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 4x4");

        let fresh = derive_relay_manifest(&checked, Some(&policy)).expect("fresh derive");
        let fresh_stats = LAST_RELAY_BUILD_STATS.with(|s| s.get());
        assert!(fresh_stats.lowered_fresh && !fresh_stats.reused_lowered);
        let exact_wire = checked_relay_init_wire_bytes(&fresh).expect("exact wire bytes");
        assert_eq!(fresh_stats.wire_bytes, exact_wire);

        // Reusing a compatible pre-lowered graph skips fresh lowering and matches identically.
        let prelowered = lower_flow_graph_for_relays(&checked, &policy);
        let reused = derive_relay_manifest_with_lowered(&checked, Some(&policy), Some(&prelowered))
            .expect("reused derive");
        let reused_stats = LAST_RELAY_BUILD_STATS.with(|s| s.get());
        assert!(reused_stats.reused_lowered && !reused_stats.lowered_fresh);
        assert_eq!(reused, fresh);

        // Exact wire-byte budget passes; 1 byte tighter fails incrementally with WASM_RELAY_BUDGET.
        let exact_budget = RelayBudget {
            max_table_len: MAX_RELAY_TABLE_LEN,
            max_wire_bytes: exact_wire,
        };
        let at_limit = derive_relay_manifest_with_lowered_and_budget(
            &checked,
            Some(&policy),
            Some(&prelowered),
            exact_budget,
        )
        .expect("exact wire-byte ceiling must pass");
        assert_eq!(at_limit, fresh);

        let tight_budget = RelayBudget {
            max_table_len: MAX_RELAY_TABLE_LEN,
            max_wire_bytes: exact_wire - 1,
        };
        let err = derive_relay_manifest_with_lowered_and_budget(
            &checked,
            Some(&policy),
            Some(&prelowered),
            tight_budget,
        )
        .expect_err("wire-byte ceiling exceeded by 1 byte must fail closed");
        assert_eq!(err.code, "WASM_RELAY_BUDGET");
        assert!(err.message.contains("MAX_RELAY_INIT_WIRE_BYTES"));
        let tight_stats = LAST_RELAY_BUILD_STATS.with(|s| s.get());
        assert!(tight_stats.wire_bytes < exact_wire);
    }

    #[test]
    fn derive_relay_manifest_admits_sparse_64_actor_graph_quickly() {
        let pairs = 32usize;
        let mut src = String::from("app \"Sparse64\" {\n  layout workspace;\n");
        let mut data_json = serde_json::Map::new();
        let mut caps_json = serde_json::Map::new();
        let mut actors_json = serde_json::Map::new();
        for p in 0..pairs {
            src.push_str(&format!("  data S{p} {{ v: text = \"init\"; }}\n"));
            src.push_str(&format!("  capability w{p} writes S{p}.v;\n"));
            src.push_str(&format!(
                "  actor writer{p} {{\n    uses w{p};\n    action run() {{ invoke w{p}(\"x\"); }}\n    view {{ <button on:click={{run()}}>{{\"w\"}}</button> }}\n  }}\n"
            ));
            src.push_str(&format!(
                "  actor reader{p} {{\n    reads S{p};\n    view {{ <p>{{S{p}.v}}</p> }}\n  }}\n"
            ));
            data_json.insert(
                format!("S{p}"),
                serde_json::json!({ "fields": { "v": "text" } }),
            );
            caps_json.insert(
                format!("w{p}"),
                serde_json::json!({ "store": format!("S{p}"), "field": "v" }),
            );
            actors_json.insert(
                format!("writer{p}"),
                serde_json::json!({ "reads": [], "uses": [format!("w{p}")] }),
            );
            actors_json.insert(
                format!("reader{p}"),
                serde_json::json!({ "reads": [format!("S{p}")], "uses": [] }),
            );
        }
        src.push_str("}\n");
        let policy = Policy::from_json(
            &serde_json::json!({
                "schema_version": 3,
                "data": data_json,
                "capabilities": caps_json,
                "operations": {},
                "providers": {},
                "actors": actors_json,
            })
            .to_string(),
        )
        .expect("parse sparse policy");
        let program = parser::parse(&src).expect("parse sparse64");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check sparse64");

        let relays = derive_relay_manifest(&checked, Some(&policy)).expect("sparse64 derives");
        assert_eq!(checked.ir.actors.len(), 64);
        assert_eq!(relays.declared_writes.len(), pairs);
        assert_eq!(relays.approved_writes.len(), pairs);
        assert_eq!(relays.approved_reads.len(), pairs);
        assert_eq!(relays.flow_graph_relays.len(), pairs);
        validate_relay_manifest_budget(&relays).expect("sparse64 budget passes");
        verify_relay_ai06_coverage(&relays).expect("sparse64 AI-06 passes");
    }

    #[test]
    fn doc_engine_index_matches_classification_and_scales_linearly() {
        // Build a program with many operations, a chain of pure helper functions
        // (including one reaching `document_outline` transitively), and 64 actors:
        // - actor 0 uses a doc host op
        // - actor 1 calls a transitive helper reaching `document_outline`
        // - actors 2..64 use non-doc ops and non-doc helpers
        let num_ops = 96usize;
        let num_helpers = 48usize;
        let num_actors = 64usize;

        let mut src = String::from(
            r#"app "DocIndexScaling" {
  layout workspace;
  type Format = enum { values: ["markdown", "plain"]; };
  type ErrorCode = enum {
    values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"];
  };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record ExportInput { document: document; format: Format; }
  record Exported { text: doc_text; }
  record Heading { node: text; level: number; text: text; }
  union ExportReply { Ok(Exported); Error(Problem); }
  capability export_doc query(ExportInput) -> ExportReply host document_export;
"#,
        );
        let mut ops_json = serde_json::Map::new();
        ops_json.insert(
            "export_doc".to_owned(),
            serde_json::json!({
                "kind": "query",
                "input": { "record": "ExportInput" },
                "output": { "record": "ExportReply" },
                "binding": "export"
            }),
        );
        for i in 0..num_ops {
            src.push_str(&format!("  capability op_{i} query(text) -> text;\n"));
            ops_json.insert(
                format!("op_{i}"),
                serde_json::json!({
                    "kind": "query",
                    "input": "text",
                    "output": "text",
                    "binding": "api"
                }),
            );
        }
        // 48 pure helper functions organized as 12 shallow chains of depth 4
        // (respecting Wodget's bounded call-depth limit while exercising many declarations).
        for i in 0..num_helpers {
            if i % 4 < 3 && i + 1 < num_helpers {
                src.push_str(&format!(
                    "  fn plain_{i}(x: text) -> text = plain_{}(x);\n",
                    i + 1
                ));
            } else {
                src.push_str(&format!("  fn plain_{i}(x: text) -> text = x;\n"));
            }
        }
        // Transitive doc helper chain: doc_top -> doc_mid -> document_outline
        src.push_str(
            "  fn doc_mid(d: document) -> list<Heading> = document_outline::<Heading>(d);\n",
        );
        src.push_str("  fn doc_top(d: document) -> number = length(doc_mid(d));\n");

        let mut actors_json = serde_json::Map::new();
        // Actor 0: doc host op
        src.push_str("  actor a0 {\n    uses export_doc;\n    view { <p>{\"doc\"}</p> }\n  }\n");
        actors_json.insert(
            "a0".to_owned(),
            serde_json::json!({ "reads": [], "uses": ["export_doc"] }),
        );
        // Actor 1: transitive doc builtin via doc_top(d)
        src.push_str(
            "  actor a1 {\n    state doc: option<document> = null;\n    derive h: number = match(doc) { Some(d) => doc_top(d); None => 0; };\n    view { <p>{h}</p> }\n  }\n",
        );
        actors_json.insert(
            "a1".to_owned(),
            serde_json::json!({ "reads": [], "uses": [] }),
        );
        // Actors 2..num_actors: each uses 2 non-doc ops and calls one of the 12 helper chains.
        for a in 2..num_actors {
            let op_a = format!("op_{}", a % num_ops);
            let op_b = format!("op_{}", (a + 1) % num_ops);
            let helper_root = (a % (num_helpers / 4)) * 4;
            src.push_str(&format!(
                "  actor a{a} {{\n    uses {op_a};\n    uses {op_b};\n    derive lbl: text = plain_{helper_root}(\"ok\");\n    view {{ <p>{{lbl}}</p> }}\n  }}\n"
            ));
            actors_json.insert(
                format!("a{a}"),
                serde_json::json!({ "reads": [], "uses": [op_a, op_b] }),
            );
        }
        src.push_str("}\n");

        let policy = Policy::from_json(
            &serde_json::json!({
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
                    "Exported": { "text": "doc_text" },
                    "Heading": { "node": "text", "level": "number", "text": "text" }
                },
                "unions": {
                    "ExportReply": { "Ok": { "record": "Exported" }, "Error": { "record": "Problem" } }
                },
                "data": {},
                "capabilities": {},
                "operations": ops_json,
                "providers": {
                    "export": { "transport": "host", "adapter": "document_export" },
                    "api": { "transport": "json", "path": "/api/items" }
                },
                "actors": actors_json,
            })
            .to_string(),
        )
        .expect("parse scaling policy");
        let program = parser::parse(&src).expect("parse scaling program");
        let checked = check_profile(&program, &policy, Profile::Uix1).expect("check scaling");
        let derived = derive_broker(&checked, Some(&policy)).expect("derive broker");

        let index = DocEngineIndex::new(&checked, &derived);
        let mut results = Vec::with_capacity(num_actors);
        for actor_idx in 0..num_actors {
            let classified =
                actor_needs_doc_engine_with_index(&checked, &derived, actor_idx, &index);
            // Must agree identically with the standalone convenience wrapper.
            assert_eq!(
                classified,
                actor_needs_doc_engine(&checked, &derived, actor_idx)
            );
            results.push(classified);
        }
        assert!(results[0], "actor 0 uses document_export host op");
        assert!(
            results[1],
            "actor 1 calls doc_top -> doc_mid -> document_outline"
        );
        for (idx, &needs) in results.iter().enumerate().skip(2) {
            assert!(!needs, "core actor a{idx} must not require doc engine");
        }
        assert!(!index.actor_needs_doc_engine(&checked, &derived, num_actors + 5));

        // Non-quadratic work bound:
        // - Global declarations (host_ops + operations + functions) are scanned ONCE during build.
        // - Per-actor queries perform only O(uses + direct calls) O(1) index lookups,
        //   NOT O(actors * uses * operations + actors * functions^2).
        let expected_build_scans =
            derived.host_ops.len() + checked.program.operations.len() + checked.ir.functions.len();
        assert_eq!(index.build_declaration_scans, expected_build_scans);
        let total_lookups = index.query_lookups.get();
        // 62 core actors * (2 uses + 1 UserCall) + actor 0 (1-2) + actor 1 (1) <= ~200 lookups,
        // whereas naive scanning would exceed 62 * (2 * 97 + 48 * 24) > 80,000 comparisons.
        assert!(
            total_lookups <= num_actors * 5,
            "expected linear O(actors * uses) lookups, got {total_lookups}"
        );
    }

    #[test]
    fn runtime_catalog_builtin_matches_8b560cd_release_digests() {
        let builtin = RuntimeCatalog::builtin();
        let core = builtin.actor_core.as_ref().expect("builtin actor_core");
        assert_eq!(core.filename, "actor_wasm_runtime_core.wasm");
        assert_eq!(core.bytes, 669_736);
        assert_eq!(
            core.sha256,
            "ef4e6929c82d95202fa6a2bfbe6d34ef95e7cf1810cfbffeb13ef7ea74ee70e6"
        );
        assert_eq!(core.abi_version, RUNTIME_ABI_VERSION);

        let full = builtin.actor_full.as_ref().expect("builtin actor_full");
        assert_eq!(full.filename, "actor_wasm_runtime.wasm");
        assert_eq!(full.bytes, 906_054);
        assert_eq!(
            full.sha256,
            "9256553f22e2d31e180a66344703a4334de85e5b5dc8741479f1a7e58d069eae"
        );
        assert_eq!(full.abi_version, RUNTIME_ABI_VERSION);

        let broker = builtin.broker.as_ref().expect("builtin broker");
        assert_eq!(broker.filename, "fetch_broker_wasm.wasm");
        assert_eq!(broker.bytes, 102_770);
        assert_eq!(
            broker.sha256,
            "443623df95d354a5e35ffa1064ef0af690e7a0381df5371051c1b16f3ab1c8ac"
        );
        assert_eq!(broker.abi_version, RUNTIME_ABI_VERSION);
    }
}
