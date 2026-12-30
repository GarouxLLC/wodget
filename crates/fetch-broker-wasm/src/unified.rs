//! Panic-free bounded little-endian binary wire codecs and dispatchers for
//! the Verus-verified `crates/actor-broker-checked` kernels (`FM-06..08`,
//! `AI-02..06`).
//!
//! All indices, counts, and `usize` identifiers are encoded as little-endian
//! `u32` so the wire format is identical on `wasm32` (32-bit) and native
//! 64-bit hosts. Every decoder enforces `MAX_INPUT_BYTES` (1 MiB),
//! `MAX_VEC_LEN` (4096), bounded preallocation, and zero trailing bytes.

use actor_broker_checked::{
    credentials::{self, CredError, DeclaredCredHeader, SuppliedCredHeader},
    host_ops::{self, AppPrefGrant, HostOpGrant, HostOpPolicy},
    neutral_response::{
        self, CompletionSpec, CompletionTag, EvalResult, HeaderMatch, NeutralRule,
        ObservedCompletion, ObservedResponse, OpKind, SettledOutcome, TransportError, Verdict,
    },
    relay::{self, InvalidationEdge, RelayEdge, StoreReadGrant, StoreWriteGrant},
    ssr_mediation,
    surfaces::{self, DomOpKind, NodeOwnership, SlotEntry},
};

use crate::{
    Broker,
    wire::{Decoder, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRAILING_BYTES, ERR_TRUNCATED},
};

pub use crate::wire::{MAX_INPUT_BYTES, MAX_VEC_LEN};
/// Upper wire-frame budget for `broker_evaluate_neutral_response` (20 MiB),
/// sized above `2 * provider_plan_bytes + 4 * provider_headers + overhead`
/// (`> 16.78 MiB`) so even an adversarial 8 MiB single-rule plan with 1,024
/// matching headers succeeds without budget mismatch while batched evaluation
/// keeps multi-rule calls under 512 KiB.
pub const MAX_UNIFIED_NEUTRAL_INPUT_BYTES: usize = 20 * 1024 * 1024;
pub use actor_broker_checked::relay::{
    RELAY_KIND_APP_PREF, RELAY_KIND_INVALIDATION, RELAY_KIND_STORE,
};

// Neutral response verdict tags (`u8`).
pub const VERDICT_APPLIED: u8 = 0;
pub const VERDICT_NOT_APPLIED: u8 = 1;
pub const VERDICT_INDETERMINATE: u8 = 2;
pub const VERDICT_NONE: u8 = 255;

// Neutral response completion tags (`u8`).
pub const COMPLETION_OK: u8 = 0;
pub const COMPLETION_FAILED: u8 = 1;
pub const COMPLETION_END: u8 = 2;

// Operation kind tags (`u8`).
pub const OP_KIND_QUERY: u8 = 0;
pub const OP_KIND_MUTATION: u8 = 1;
pub const OP_KIND_STREAM: u8 = 2;

// Transport error tags (`u8`).
pub const TRANSPORT_ERR_NONE: u8 = 0;
pub const TRANSPORT_ERR_TIMEOUT: u8 = 1;
pub const TRANSPORT_ERR_NETWORK: u8 = 2;
pub const TRANSPORT_ERR_BUDGET: u8 = 3;
pub const TRANSPORT_ERR_PROTOCOL: u8 = 4;
pub const TRANSPORT_ERR_CODELESS: u8 = 5;

// Evaluation result tags (`u8`, also returned as `i32` by `broker_evaluate_neutral_response`).
pub const EVAL_MATCHED: u8 = 0;
pub const EVAL_INDETERMINATE: u8 = 1;
pub const EVAL_PROTOCOL_ERROR: u8 = 2;

// Settled outcome tags (`u8`).
pub const SETTLED_OK: u8 = 0;
pub const SETTLED_FAILED: u8 = 1;
pub const SETTLED_UNKNOWN: u8 = 2;

// Closed numeric `CredError` codes (`u32`, value-oblivious — never echoes secret bytes).
pub const CRED_ERR_ORIGIN_MISMATCH: u32 = 0;
pub const CRED_ERR_NON_CANONICAL_TRANSPORT: u32 = 1;
pub const CRED_ERR_INVALID_PLAN_DIGEST: u32 = 2;
pub const CRED_ERR_INVALID_HEADER_NAME: u32 = 3;
pub const CRED_ERR_DUPLICATE_HEADER: u32 = 4;
pub const CRED_ERR_UNDECLARED_HEADER: u32 = 5;
pub const CRED_ERR_HEADER_CONFLICT: u32 = 6;
pub const CRED_ERR_INVALID_HEADER_VALUE: u32 = 7;
pub const CRED_ERR_HEADER_BUDGET_EXCEEDED: u32 = 8;
pub const CRED_ERR_MISSING_REQUIRED: u32 = 9;
pub const CRED_ERR_REQUEST_BUDGET_EXCEEDED: u32 = 10;

// DOM operation kind tags (`u8`).
pub const DOM_OP_PATCH: u8 = 0;
pub const DOM_OP_FOCUS: u8 = 1;
pub const DOM_OP_SCROLL_TO: u8 = 2;
pub const DOM_OP_DRAG_DROP: u8 = 3;
pub const DOM_OP_POPOVER: u8 = 4;

// Host-op SSR replay classification tags (`u8`).
pub const HOST_OP_REPLAY_NONE: u8 = 0;
pub const HOST_OP_REPLAY_HISTORY: u8 = 1;
pub const HOST_OP_REPLAY_SESSION: u8 = 2;

/// Maximum UTF-8 byte length of a host operation name in `broker_init_host_grants`.
pub const MAX_HOST_OP_NAME_BYTES: usize = 256;

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct EvaluateNeutralResponseInput {
    pub rules: Vec<NeutralRule>,
    pub resp: ObservedResponse,
    pub completion: ObservedCompletion,
    pub op_kind: OpKind,
    pub dispatched: bool,
    pub transport_err: TransportError,
    pub has_failure_code: bool,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct NeutralResponseOutput {
    pub eval_tag: u8,
    pub rule_index_or_count: u32,
    pub verdict: u8,
    pub settled_outcome: u8,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ValidateCredentialsInput {
    pub origin_matches_dest: bool,
    pub is_canonical_https_or_loopback: bool,
    pub plan_digest: Vec<u8>,
    pub declared: Vec<DeclaredCredHeader>,
    pub existing_header_names: Vec<Vec<u8>>,
    pub check_injection: bool,
    pub supplied: Vec<SuppliedCredHeader>,
    pub base_request_bytes: usize,
    pub max_request_bytes: usize,
    pub unbounded_complete_neutral: bool,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct ValidateCredentialsOutput {
    pub ok: bool,
    pub code_or_total_bytes: u32,
}

#[derive(Debug)]
pub struct AdmitHostOpInput {
    pub policy: HostOpPolicy,
    pub actor_live: bool,
    pub grant: HostOpGrant,
    pub declared_slot: usize,
    pub approved_slot: usize,
}

/// Immutable host-op metadata binding an `op_kind` ID to its canonical name and
/// SSR replay eligibility class (`HOST_OP_REPLAY_NONE | HISTORY | SESSION`).
#[derive(PartialEq, Eq, Clone, Debug)]
pub struct HostOpMeta {
    pub op_kind: usize,
    pub replay_class: u8,
    pub op_name: String,
}

/// One-time initialization payload for cached host-operation grant admission
/// (`broker_init_host_grants`) and host-op SSR replay verification.
#[derive(Debug)]
pub struct InitHostGrantsInput {
    pub actor_count: usize,
    pub declared: Vec<HostOpGrant>,
    pub approved: Vec<HostOpGrant>,
    pub op_meta: Vec<HostOpMeta>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ValidateSlotTableInput {
    pub actor_count: usize,
    pub slots: Vec<SlotEntry>,
    pub nested_pairs: Vec<(usize, usize)>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct AdmitDomOpInput {
    pub slots: Vec<SlotEntry>,
    pub nodes: Vec<NodeOwnership>,
    pub acting_actor: usize,
    pub actor_live: bool,
    pub op: DomOpKind,
    pub target_node_id: usize,
    pub target_node_slot: usize,
    pub owner_slot_idx: usize,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct CheckRelayCoverageInput {
    pub broker_relays: Vec<RelayEdge>,
    pub flow_graph_relays: Vec<RelayEdge>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct CheckRoutingTablesInput {
    pub declared_writes: Vec<StoreWriteGrant>,
    pub approved_writes: Vec<StoreWriteGrant>,
    pub approved_reads: Vec<StoreReadGrant>,
    pub declared_invalidations: Vec<InvalidationEdge>,
    pub approved_invalidations: Vec<InvalidationEdge>,
    pub declared_prefs: Vec<AppPrefGrant>,
    pub approved_prefs: Vec<AppPrefGrant>,
    pub flow_graph_relays: Vec<RelayEdge>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct AdmitCapabilityPinInput {
    pub expected_digest: Vec<u8>,
    pub actual_digest: Vec<u8>,
    pub is_confined_wasm: bool,
    pub imports: Vec<Vec<u8>>,
    pub allowed_imports: Vec<Vec<u8>>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct InitRelaysInput {
    pub actor_count: usize,
    pub max_relay_passes: usize,
    pub declared_writes: Vec<StoreWriteGrant>,
    pub approved_writes: Vec<StoreWriteGrant>,
    pub approved_reads: Vec<StoreReadGrant>,
    pub declared_invalidations: Vec<InvalidationEdge>,
    pub approved_invalidations: Vec<InvalidationEdge>,
    pub flow_graph_relays: Vec<RelayEdge>,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct RouteStoreWriteInput {
    pub write: StoreWriteGrant,
    pub declared_slot: usize,
    pub approved_slot: usize,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct RouteStoreWriteOutput {
    pub admitted: bool,
    pub relay_seq: u32,
    pub recipients: Vec<u32>,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct RouteStoreWriteBatchItem {
    pub write: StoreWriteGrant,
    pub declared_slot: usize,
    pub approved_slot: usize,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct RouteStoreWriteBatchInput {
    pub tx_id: u32,
    pub writes: Vec<RouteStoreWriteBatchItem>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct RoutedStoreWriteEntry {
    pub relay_seq: u32,
    pub recipients: Vec<u32>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct RouteStoreWriteBatchOutput {
    pub admitted: bool,
    pub tx_id: u32,
    pub entries: Vec<RoutedStoreWriteEntry>,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct RouteInvalidationInput {
    pub writer_actor: usize,
    pub op_id: usize,
    pub when_tag: usize,
    pub is_late: bool,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct RouteInvalidationOutput {
    pub admitted: bool,
    pub relay_seq: u32,
    pub targets: Vec<(u32, u32)>,
}

// ---------------------------------------------------------------------------
// Tag conversion helpers

pub fn verdict_tag(v: Verdict) -> u8 {
    match v {
        Verdict::Applied => VERDICT_APPLIED,
        Verdict::NotApplied => VERDICT_NOT_APPLIED,
        Verdict::Indeterminate => VERDICT_INDETERMINATE,
    }
}

pub fn decode_verdict(tag: u8) -> Result<Verdict, i32> {
    match tag {
        VERDICT_APPLIED => Ok(Verdict::Applied),
        VERDICT_NOT_APPLIED => Ok(Verdict::NotApplied),
        VERDICT_INDETERMINATE => Ok(Verdict::Indeterminate),
        _ => Err(ERR_INVALID_TAG),
    }
}

pub fn completion_tag(t: CompletionTag) -> u8 {
    match t {
        CompletionTag::Ok => COMPLETION_OK,
        CompletionTag::Failed => COMPLETION_FAILED,
        CompletionTag::End => COMPLETION_END,
    }
}

pub fn decode_completion_tag(tag: u8) -> Result<CompletionTag, i32> {
    match tag {
        COMPLETION_OK => Ok(CompletionTag::Ok),
        COMPLETION_FAILED => Ok(CompletionTag::Failed),
        COMPLETION_END => Ok(CompletionTag::End),
        _ => Err(ERR_INVALID_TAG),
    }
}

pub fn op_kind_tag(k: OpKind) -> u8 {
    match k {
        OpKind::Query => OP_KIND_QUERY,
        OpKind::Mutation => OP_KIND_MUTATION,
        OpKind::Stream => OP_KIND_STREAM,
    }
}

pub fn decode_op_kind(tag: u8) -> Result<OpKind, i32> {
    match tag {
        OP_KIND_QUERY => Ok(OpKind::Query),
        OP_KIND_MUTATION => Ok(OpKind::Mutation),
        OP_KIND_STREAM => Ok(OpKind::Stream),
        _ => Err(ERR_INVALID_TAG),
    }
}

pub fn transport_err_tag(e: TransportError) -> u8 {
    match e {
        TransportError::None => TRANSPORT_ERR_NONE,
        TransportError::Timeout => TRANSPORT_ERR_TIMEOUT,
        TransportError::Network => TRANSPORT_ERR_NETWORK,
        TransportError::Budget => TRANSPORT_ERR_BUDGET,
        TransportError::Protocol => TRANSPORT_ERR_PROTOCOL,
        TransportError::Codeless => TRANSPORT_ERR_CODELESS,
    }
}

pub fn decode_transport_err(tag: u8) -> Result<TransportError, i32> {
    match tag {
        TRANSPORT_ERR_NONE => Ok(TransportError::None),
        TRANSPORT_ERR_TIMEOUT => Ok(TransportError::Timeout),
        TRANSPORT_ERR_NETWORK => Ok(TransportError::Network),
        TRANSPORT_ERR_BUDGET => Ok(TransportError::Budget),
        TRANSPORT_ERR_PROTOCOL => Ok(TransportError::Protocol),
        TRANSPORT_ERR_CODELESS => Ok(TransportError::Codeless),
        _ => Err(ERR_INVALID_TAG),
    }
}

pub fn settled_outcome_tag(s: SettledOutcome) -> u8 {
    match s {
        SettledOutcome::Ok => SETTLED_OK,
        SettledOutcome::Failed => SETTLED_FAILED,
        SettledOutcome::Unknown => SETTLED_UNKNOWN,
    }
}

pub fn cred_error_code(err: CredError) -> u32 {
    match err {
        CredError::OriginMismatch => CRED_ERR_ORIGIN_MISMATCH,
        CredError::NonCanonicalTransport => CRED_ERR_NON_CANONICAL_TRANSPORT,
        CredError::InvalidPlanDigest => CRED_ERR_INVALID_PLAN_DIGEST,
        CredError::InvalidHeaderName => CRED_ERR_INVALID_HEADER_NAME,
        CredError::DuplicateHeader => CRED_ERR_DUPLICATE_HEADER,
        CredError::UndeclaredHeader => CRED_ERR_UNDECLARED_HEADER,
        CredError::HeaderConflict => CRED_ERR_HEADER_CONFLICT,
        CredError::InvalidHeaderValue => CRED_ERR_INVALID_HEADER_VALUE,
        CredError::HeaderBudgetExceeded => CRED_ERR_HEADER_BUDGET_EXCEEDED,
        CredError::MissingRequired => CRED_ERR_MISSING_REQUIRED,
        CredError::RequestBudgetExceeded => CRED_ERR_REQUEST_BUDGET_EXCEEDED,
    }
}

pub fn dom_op_tag(op: DomOpKind) -> u8 {
    match op {
        DomOpKind::Patch => DOM_OP_PATCH,
        DomOpKind::Focus => DOM_OP_FOCUS,
        DomOpKind::ScrollTo => DOM_OP_SCROLL_TO,
        DomOpKind::DragDrop => DOM_OP_DRAG_DROP,
        DomOpKind::Popover => DOM_OP_POPOVER,
    }
}

pub fn decode_dom_op(tag: u8) -> Result<DomOpKind, i32> {
    match tag {
        DOM_OP_PATCH => Ok(DomOpKind::Patch),
        DOM_OP_FOCUS => Ok(DomOpKind::Focus),
        DOM_OP_SCROLL_TO => Ok(DomOpKind::ScrollTo),
        DOM_OP_DRAG_DROP => Ok(DomOpKind::DragDrop),
        DOM_OP_POPOVER => Ok(DomOpKind::Popover),
        _ => Err(ERR_INVALID_TAG),
    }
}

// ---------------------------------------------------------------------------
// Bounded primitive helpers

fn check_input_budget(bytes: &[u8]) -> Result<(), i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    Ok(())
}

fn check_neutral_input_budget(bytes: &[u8]) -> Result<(), i32> {
    if bytes.len() > MAX_UNIFIED_NEUTRAL_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    Ok(())
}

fn check_output_budget_with(out: &[u8], add: usize, max_bytes: usize) -> Result<(), i32> {
    match out.len().checked_add(add) {
        Some(total) if total <= max_bytes => Ok(()),
        _ => Err(ERR_LIMIT_EXCEEDED),
    }
}

fn check_output_budget(out: &[u8], add: usize) -> Result<(), i32> {
    check_output_budget_with(out, add, MAX_INPUT_BYTES)
}

fn push_u8_budget(out: &mut Vec<u8>, v: u8, max_bytes: usize) -> Result<(), i32> {
    check_output_budget_with(out, 1, max_bytes)?;
    out.push(v);
    Ok(())
}

fn push_bool_budget(out: &mut Vec<u8>, v: bool, max_bytes: usize) -> Result<(), i32> {
    push_u8_budget(out, u8::from(v), max_bytes)
}

fn push_u32_val_budget(out: &mut Vec<u8>, v: u32, max_bytes: usize) -> Result<(), i32> {
    check_output_budget_with(out, 4, max_bytes)?;
    out.extend_from_slice(&v.to_le_bytes());
    Ok(())
}

fn push_usize_budget(out: &mut Vec<u8>, v: usize, max_bytes: usize) -> Result<(), i32> {
    let u = u32::try_from(v).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    push_u32_val_budget(out, u, max_bytes)
}

fn push_count_budget(out: &mut Vec<u8>, len: usize, max_bytes: usize) -> Result<(), i32> {
    if len > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    push_usize_budget(out, len, max_bytes)
}

fn push_bytes_budget(out: &mut Vec<u8>, bytes: &[u8], max_bytes: usize) -> Result<(), i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    check_output_budget_with(out, 4usize.saturating_add(bytes.len()), max_bytes)?;
    let len = u32::try_from(bytes.len()).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn push_u8(out: &mut Vec<u8>, v: u8) -> Result<(), i32> {
    check_output_budget(out, 1)?;
    out.push(v);
    Ok(())
}

fn push_bool(out: &mut Vec<u8>, v: bool) -> Result<(), i32> {
    push_u8(out, u8::from(v))
}

fn push_u32_val(out: &mut Vec<u8>, v: u32) -> Result<(), i32> {
    check_output_budget(out, 4)?;
    out.extend_from_slice(&v.to_le_bytes());
    Ok(())
}

fn push_usize(out: &mut Vec<u8>, v: usize) -> Result<(), i32> {
    let u = u32::try_from(v).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    push_u32_val(out, u)
}

fn push_count(out: &mut Vec<u8>, len: usize) -> Result<(), i32> {
    if len > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    push_usize(out, len)
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), i32> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    check_output_budget(out, 4usize.saturating_add(bytes.len()))?;
    let len = u32::try_from(bytes.len()).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn read_u16_status(dec: &mut Decoder<'_>) -> Result<u16, i32> {
    let raw = dec.read_u32()?;
    u16::try_from(raw).map_err(|_| ERR_LIMIT_EXCEEDED)
}

fn read_header_matches(dec: &mut Decoder<'_>) -> Result<Vec<HeaderMatch>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 8));
    for _ in 0..len {
        let name = dec.read_bytes()?;
        let value = dec.read_bytes()?;
        out.push(HeaderMatch { name, value });
    }
    Ok(out)
}

fn read_bytes_vec(dec: &mut Decoder<'_>) -> Result<Vec<Vec<u8>>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 4));
    for _ in 0..len {
        out.push(dec.read_bytes()?);
    }
    Ok(out)
}

fn read_host_op_grant(dec: &mut Decoder<'_>) -> Result<HostOpGrant, i32> {
    Ok(HostOpGrant {
        actor_id: dec.read_usize()?,
        op_kind: dec.read_usize()?,
        target_id: dec.read_usize()?,
    })
}

fn read_slot_entries(dec: &mut Decoder<'_>) -> Result<Vec<SlotEntry>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 9));
    for _ in 0..len {
        let slot_id = dec.read_usize()?;
        let actor_idx = dec.read_usize()?;
        let has_parent = dec.read_bool()?;
        let parent_slot = if has_parent {
            Some(dec.read_usize()?)
        } else {
            None
        };
        out.push(SlotEntry {
            slot_id,
            actor_idx,
            parent_slot,
        });
    }
    Ok(out)
}

fn read_relay_edges(dec: &mut Decoder<'_>) -> Result<Vec<RelayEdge>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 17));
    for _ in 0..len {
        let kind = dec.read_u8()?;
        if kind > RELAY_KIND_APP_PREF {
            return Err(ERR_INVALID_TAG);
        }
        let writer_actor = dec.read_usize()?;
        let reader_actor = dec.read_usize()?;
        let channel_id = dec.read_usize()?;
        let sub_id = dec.read_usize()?;
        out.push(RelayEdge {
            kind,
            writer_actor,
            reader_actor,
            channel_id,
            sub_id,
        });
    }
    Ok(out)
}

fn push_header_matches_budget(
    out: &mut Vec<u8>,
    headers: &[HeaderMatch],
    max_bytes: usize,
) -> Result<(), i32> {
    push_count_budget(out, headers.len(), max_bytes)?;
    for h in headers {
        push_bytes_budget(out, &h.name, max_bytes)?;
        push_bytes_budget(out, &h.value, max_bytes)?;
    }
    Ok(())
}

fn push_host_op_grant(out: &mut Vec<u8>, g: &HostOpGrant) -> Result<(), i32> {
    push_usize(out, g.actor_id)?;
    push_usize(out, g.op_kind)?;
    push_usize(out, g.target_id)
}

fn push_slot_entries(out: &mut Vec<u8>, slots: &[SlotEntry]) -> Result<(), i32> {
    push_count(out, slots.len())?;
    for s in slots {
        push_usize(out, s.slot_id)?;
        push_usize(out, s.actor_idx)?;
        match s.parent_slot {
            Some(parent) => {
                push_bool(out, true)?;
                push_usize(out, parent)?;
            }
            None => push_bool(out, false)?,
        }
    }
    Ok(())
}

fn push_relay_edges(out: &mut Vec<u8>, edges: &[RelayEdge]) -> Result<(), i32> {
    push_count(out, edges.len())?;
    for e in edges {
        if e.kind > RELAY_KIND_APP_PREF {
            return Err(ERR_INVALID_TAG);
        }
        push_u8(out, e.kind)?;
        push_usize(out, e.writer_actor)?;
        push_usize(out, e.reader_actor)?;
        push_usize(out, e.channel_id)?;
        push_usize(out, e.sub_id)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. Neutral Response Evaluation & Mutation Settlement (FM-06)

fn read_rules(dec: &mut Decoder<'_>, limit: usize) -> Result<Vec<NeutralRule>, i32> {
    let rules_len = dec.read_count(limit)?;
    let mut rules = Vec::with_capacity(rules_len.min(dec.remaining() / 24));
    for _ in 0..rules_len {
        let status = read_u16_status(dec)?;
        let has_body_hash = dec.read_bool()?;
        let body_hash = dec.read_bytes()?;
        let headers = read_header_matches(dec)?;
        let verdict = decode_verdict(dec.read_u8()?)?;
        let comp_tag = decode_completion_tag(dec.read_u8()?)?;
        let has_variant = dec.read_bool()?;
        let variant = dec.read_bytes()?;
        let code = dec.read_bytes()?;
        rules.push(NeutralRule {
            status,
            has_body_hash,
            body_hash,
            headers,
            verdict,
            completion: CompletionSpec {
                tag: comp_tag,
                has_variant,
                variant,
                code,
            },
        });
    }

    Ok(rules)
}

pub(crate) struct RuleTable {
    pub(crate) kind: OpKind,
    pub(crate) rules: Vec<NeutralRule>,
}

impl RuleTable {
    pub fn decode(bytes: &[u8]) -> Result<Self, i32> {
        check_neutral_input_budget(bytes)?;
        let mut dec = Decoder::new(bytes);
        let kind = decode_op_kind(dec.read_u8()?)?;
        let rules = read_rules(&mut dec, wodget_dom_vocab::host::MAX_EFFECT_ROWS)?;
        dec.finish()?;
        if rules.is_empty() {
            return Err(ERR_INVALID_TAG);
        }
        Ok(Self { kind, rules })
    }

    pub(crate) fn stream_start(
        &self,
        bytes: &[u8],
    ) -> Result<crate::transport::StreamStartMatchOutput, i32> {
        use crate::transport::{StreamStartRule, match_stream_start_rules};
        check_neutral_input_budget(bytes)?;
        let mut dec = Decoder::new(bytes);
        let status = read_u16_status(&mut dec)?;
        let observed = read_header_matches(&mut dec)?;
        dec.finish()?;
        let pairs: Vec<_> = observed.into_iter().map(|h| (h.name, h.value)).collect();
        let rules: Vec<_> = self
            .rules
            .iter()
            .map(|rule| StreamStartRule {
                valid_rule: true,
                headers_valid: true,
                status: rule.status.into(),
                completion_tag: completion_tag(rule.completion.tag),
                has_body_sha256: rule.has_body_hash,
                headers: rule
                    .headers
                    .iter()
                    .map(|h| (h.name.clone(), h.value.clone()))
                    .collect(),
            })
            .collect();
        Ok(match_stream_start_rules(status.into(), &pairs, &rules))
    }

    pub fn evaluate(
        &self,
        observation: &EvaluateNeutralResponseInput,
    ) -> Result<NeutralResponseOutput, i32> {
        if !observation.rules.is_empty()
            || observation.op_kind != self.kind
            || !observation.dispatched
        {
            return Err(ERR_INVALID_TAG);
        }
        evaluate_rules(&self.rules, observation, true)
    }
}

pub fn decode_evaluate_neutral_response(bytes: &[u8]) -> Result<EvaluateNeutralResponseInput, i32> {
    check_neutral_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let rules = read_rules(&mut dec, MAX_VEC_LEN)?;
    let resp = ObservedResponse {
        status: read_u16_status(&mut dec)?,
        has_body_hash: dec.read_bool()?,
        body_hash: dec.read_bytes()?,
        headers: read_header_matches(&mut dec)?,
    };

    let completion = ObservedCompletion {
        present: dec.read_bool()?,
        tag: decode_completion_tag(dec.read_u8()?)?,
        variant_or_code: dec.read_bytes()?,
    };

    let op_kind = decode_op_kind(dec.read_u8()?)?;
    let dispatched = dec.read_bool()?;
    let transport_err = decode_transport_err(dec.read_u8()?)?;
    let has_failure_code = dec.read_bool()?;
    dec.finish()?;

    Ok(EvaluateNeutralResponseInput {
        rules,
        resp,
        completion,
        op_kind,
        dispatched,
        transport_err,
        has_failure_code,
    })
}

fn try_encode_evaluate_neutral_response_with_limit(
    input: &EvaluateNeutralResponseInput,
    max_bytes: usize,
) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_count_budget(&mut out, input.rules.len(), max_bytes)?;
    for r in &input.rules {
        push_u32_val_budget(&mut out, u32::from(r.status), max_bytes)?;
        push_bool_budget(&mut out, r.has_body_hash, max_bytes)?;
        push_bytes_budget(&mut out, &r.body_hash, max_bytes)?;
        push_header_matches_budget(&mut out, &r.headers, max_bytes)?;
        push_u8_budget(&mut out, verdict_tag(r.verdict), max_bytes)?;
        push_u8_budget(&mut out, completion_tag(r.completion.tag), max_bytes)?;
        push_bool_budget(&mut out, r.completion.has_variant, max_bytes)?;
        push_bytes_budget(&mut out, &r.completion.variant, max_bytes)?;
        push_bytes_budget(&mut out, &r.completion.code, max_bytes)?;
    }
    push_u32_val_budget(&mut out, u32::from(input.resp.status), max_bytes)?;
    push_bool_budget(&mut out, input.resp.has_body_hash, max_bytes)?;
    push_bytes_budget(&mut out, &input.resp.body_hash, max_bytes)?;
    push_header_matches_budget(&mut out, &input.resp.headers, max_bytes)?;
    push_bool_budget(&mut out, input.completion.present, max_bytes)?;
    push_u8_budget(&mut out, completion_tag(input.completion.tag), max_bytes)?;
    push_bytes_budget(&mut out, &input.completion.variant_or_code, max_bytes)?;
    push_u8_budget(&mut out, op_kind_tag(input.op_kind), max_bytes)?;
    push_bool_budget(&mut out, input.dispatched, max_bytes)?;
    push_u8_budget(&mut out, transport_err_tag(input.transport_err), max_bytes)?;
    push_bool_budget(&mut out, input.has_failure_code, max_bytes)?;
    Ok(out)
}

pub fn try_encode_evaluate_neutral_response(
    input: &EvaluateNeutralResponseInput,
) -> Result<Vec<u8>, i32> {
    try_encode_evaluate_neutral_response_with_limit(input, MAX_UNIFIED_NEUTRAL_INPUT_BYTES)
}

fn rule_wire_bytes(rule: &NeutralRule) -> usize {
    let mut total = 24usize
        .saturating_add(rule.body_hash.len())
        .saturating_add(rule.completion.variant.len())
        .saturating_add(rule.completion.code.len());
    for h in &rule.headers {
        total = total
            .saturating_add(8)
            .saturating_add(h.name.len())
            .saturating_add(h.value.len());
    }
    total
}

fn output_to_eval_result(out: NeutralResponseOutput) -> Result<EvalResult, i32> {
    match out.eval_tag {
        EVAL_MATCHED => Ok(EvalResult::Matched {
            rule_index: out.rule_index_or_count as usize,
            verdict: decode_verdict(out.verdict)?,
        }),
        EVAL_INDETERMINATE => Ok(EvalResult::Indeterminate {
            rule_index: out.rule_index_or_count as usize,
        }),
        EVAL_PROTOCOL_ERROR => Ok(EvalResult::ProtocolError {
            matched_count: out.rule_index_or_count as usize,
        }),
        _ => Err(ERR_INVALID_TAG),
    }
}

fn batch_filtered_resp_headers(
    batch_rules: &[NeutralRule],
    resp_headers: &[HeaderMatch],
) -> Vec<HeaderMatch> {
    let mut out = Vec::new();
    for oh in resp_headers {
        let mut max_req_len: Option<usize> = None;
        for rule in batch_rules {
            for rh in &rule.headers {
                if rh.name == oh.name {
                    max_req_len =
                        Some(max_req_len.map_or(rh.value.len(), |m| m.max(rh.value.len())));
                }
            }
        }
        if let Some(limit) = max_req_len
            && oh.value.len() <= limit
        {
            out.push(oh.clone());
        }
    }
    out
}

fn batch_filtered_completion(
    batch_rules: &[NeutralRule],
    completion: &ObservedCompletion,
) -> ObservedCompletion {
    if !completion.present || completion.variant_or_code.is_empty() {
        return completion.clone();
    }
    let max_expected_len = match completion.tag {
        CompletionTag::Ok => batch_rules
            .iter()
            .filter(|r| r.completion.tag == CompletionTag::Ok && r.completion.has_variant)
            .map(|r| r.completion.variant.len())
            .max(),
        CompletionTag::Failed => batch_rules
            .iter()
            .filter(|r| r.completion.tag == CompletionTag::Failed)
            .map(|r| r.completion.code.len())
            .max(),
        CompletionTag::End => None,
    };
    let keep = max_expected_len.is_some_and(|m| completion.variant_or_code.len() <= m);
    if keep {
        completion.clone()
    } else {
        ObservedCompletion {
            present: completion.present,
            tag: completion.tag,
            variant_or_code: Vec::new(),
        }
    }
}

/// Evaluates an arbitrarily large compiler-admitted `EvaluateNeutralResponseInput`
/// across bounded broker requests (`<= max_batch_bytes`, clamped to
/// `MAX_UNIFIED_NEUTRAL_INPUT_BYTES`, and `<= MAX_VEC_LEN` rules per batch),
/// filtering guaranteed-unmatchable oversized observed headers and completion
/// tags per batch and folding all batch results with the Verus-verified
/// `actor_broker_checked::neutral_response::{empty_eval_batch_acc,
/// combine_eval_batch, finalize_eval_batches, settle_outcome}` accumulator.
pub fn evaluate_neutral_response_batched(
    broker: &mut Broker,
    input: &EvaluateNeutralResponseInput,
    max_batch_bytes: usize,
) -> Result<NeutralResponseOutput, i32> {
    let target_batch_bytes = max_batch_bytes.clamp(1, MAX_UNIFIED_NEUTRAL_INPUT_BYTES);
    let base_bytes = 27usize.saturating_add(input.resp.body_hash.len());
    let mut acc = neutral_response::empty_eval_batch_acc();
    let mut start = 0usize;

    loop {
        let mut end = start;
        let mut batch_bytes = base_bytes;
        while end < input.rules.len() && (end - start) < MAX_VEC_LEN {
            let next_bytes = batch_bytes.saturating_add(rule_wire_bytes(&input.rules[end]));
            if end > start && next_bytes > target_batch_bytes {
                break;
            }
            batch_bytes = next_bytes;
            end += 1;
        }

        let batch_slice = &input.rules[start..end];
        let batch_input = EvaluateNeutralResponseInput {
            rules: batch_slice.to_vec(),
            resp: ObservedResponse {
                status: input.resp.status,
                has_body_hash: input.resp.has_body_hash,
                body_hash: input.resp.body_hash.clone(),
                headers: batch_filtered_resp_headers(batch_slice, &input.resp.headers),
            },
            completion: batch_filtered_completion(batch_slice, &input.completion),
            op_kind: input.op_kind,
            dispatched: input.dispatched,
            transport_err: input.transport_err,
            has_failure_code: input.has_failure_code,
        };
        let wire_bytes = try_encode_evaluate_neutral_response(&batch_input)?;
        let rc = broker.evaluate_neutral_response_bytes(&wire_bytes);
        if rc < 0 {
            return Err(rc);
        }
        let batch_out = decode_neutral_response_output(broker.output())?;
        let batch_eval = output_to_eval_result(batch_out)?;
        acc = neutral_response::combine_eval_batch(&acc, start, &batch_eval);
        if end >= input.rules.len() {
            break;
        }
        start = end;
    }

    let final_eval = neutral_response::finalize_eval_batches(&acc);
    let settled = neutral_response::settle_outcome(
        input.op_kind,
        input.dispatched,
        &final_eval,
        input.transport_err,
        input.has_failure_code,
    );
    let (eval_tag, idx_or_count_usize, verdict) = match final_eval {
        EvalResult::Matched {
            rule_index,
            verdict,
        } => (EVAL_MATCHED, rule_index, verdict_tag(verdict)),
        EvalResult::Indeterminate { rule_index } => {
            (EVAL_INDETERMINATE, rule_index, VERDICT_INDETERMINATE)
        }
        EvalResult::ProtocolError { matched_count } => {
            (EVAL_PROTOCOL_ERROR, matched_count, VERDICT_NONE)
        }
    };
    let rule_index_or_count = u32::try_from(idx_or_count_usize).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    Ok(NeutralResponseOutput {
        eval_tag,
        rule_index_or_count,
        verdict,
        settled_outcome: settled_outcome_tag(settled),
    })
}

pub fn encode_evaluate_neutral_response(input: &EvaluateNeutralResponseInput) -> Vec<u8> {
    try_encode_evaluate_neutral_response(input).expect("unified wire encode overflow")
}

pub fn decode_neutral_response_output(bytes: &[u8]) -> Result<NeutralResponseOutput, i32> {
    if bytes.len() < 7 {
        return Err(ERR_TRUNCATED);
    }
    if bytes.len() > 7 {
        return Err(ERR_TRAILING_BYTES);
    }
    let eval_tag = bytes[0];
    if eval_tag > EVAL_PROTOCOL_ERROR {
        return Err(ERR_INVALID_TAG);
    }
    let rule_index_or_count = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let verdict = bytes[5];
    if !matches!(
        verdict,
        VERDICT_APPLIED | VERDICT_NOT_APPLIED | VERDICT_INDETERMINATE | VERDICT_NONE
    ) {
        return Err(ERR_INVALID_TAG);
    }
    let settled_outcome = bytes[6];
    if settled_outcome > SETTLED_UNKNOWN {
        return Err(ERR_INVALID_TAG);
    }
    Ok(NeutralResponseOutput {
        eval_tag,
        rule_index_or_count,
        verdict,
        settled_outcome,
    })
}

pub fn dispatch_evaluate_neutral_response(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_evaluate_neutral_response(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    match evaluate_rules(&input.rules, &input, false) {
        Ok(result) => {
            out.push(result.eval_tag);
            out.extend_from_slice(&result.rule_index_or_count.to_le_bytes());
            out.push(result.verdict);
            out.push(result.settled_outcome);
            i32::from(result.eval_tag)
        }
        Err(code) => code,
    }
}

fn evaluate_rules(
    rules: &Vec<NeutralRule>,
    input: &EvaluateNeutralResponseInput,
    registered: bool,
) -> Result<NeutralResponseOutput, i32> {
    let eval = neutral_response::evaluate_response(rules, &input.resp, &input.completion);
    let rule_code = registered
        && match &eval {
            EvalResult::Matched { rule_index, .. } | EvalResult::Indeterminate { rule_index } => {
                rules
                    .get(*rule_index)
                    .is_some_and(|r| !r.completion.code.is_empty())
            }
            _ => false,
        };
    let settled = neutral_response::settle_outcome(
        input.op_kind,
        input.dispatched,
        &eval,
        input.transport_err,
        input.has_failure_code || rule_code,
    );
    let (eval_tag, idx_or_count_usize, verdict) = match eval {
        EvalResult::Matched {
            rule_index,
            verdict,
        } => (EVAL_MATCHED, rule_index, verdict_tag(verdict)),
        EvalResult::Indeterminate { rule_index } => {
            (EVAL_INDETERMINATE, rule_index, VERDICT_INDETERMINATE)
        }
        EvalResult::ProtocolError { matched_count } => {
            (EVAL_PROTOCOL_ERROR, matched_count, VERDICT_NONE)
        }
    };
    Ok(NeutralResponseOutput {
        eval_tag,
        rule_index_or_count: u32::try_from(idx_or_count_usize).map_err(|_| ERR_LIMIT_EXCEEDED)?,
        verdict,
        settled_outcome: settled_outcome_tag(settled),
    })
}

// ---------------------------------------------------------------------------
// 2. Credential Policy & Injection Validation (FM-07)

pub fn decode_validate_credentials(bytes: &[u8]) -> Result<ValidateCredentialsInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let origin_matches_dest = dec.read_bool()?;
    let is_canonical_https_or_loopback = dec.read_bool()?;
    let plan_digest = dec.read_bytes()?;

    let declared_len = dec.read_count(MAX_VEC_LEN)?;
    let mut declared = Vec::with_capacity(declared_len.min(dec.remaining() / 8));
    for _ in 0..declared_len {
        let name = dec.read_bytes()?;
        let max_bytes = dec.read_usize()?;
        declared.push(DeclaredCredHeader { name, max_bytes });
    }

    let existing_header_names = read_bytes_vec(&mut dec)?;
    let check_injection = dec.read_bool()?;

    let supplied_len = dec.read_count(MAX_VEC_LEN)?;
    let mut supplied = Vec::with_capacity(supplied_len.min(dec.remaining() / 8));
    for _ in 0..supplied_len {
        let name = dec.read_bytes()?;
        let value = dec.read_bytes()?;
        supplied.push(SuppliedCredHeader { name, value });
    }

    let base_request_bytes = dec.read_usize()?;
    let max_request_bytes = dec.read_usize()?;
    let unbounded_complete_neutral = dec.read_bool()?;
    dec.finish()?;

    Ok(ValidateCredentialsInput {
        origin_matches_dest,
        is_canonical_https_or_loopback,
        plan_digest,
        declared,
        existing_header_names,
        check_injection,
        supplied,
        base_request_bytes,
        max_request_bytes,
        unbounded_complete_neutral,
    })
}

pub fn try_encode_validate_credentials(input: &ValidateCredentialsInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_bool(&mut out, input.origin_matches_dest)?;
    push_bool(&mut out, input.is_canonical_https_or_loopback)?;
    push_bytes(&mut out, &input.plan_digest)?;

    push_count(&mut out, input.declared.len())?;
    for d in &input.declared {
        push_bytes(&mut out, &d.name)?;
        push_usize(&mut out, d.max_bytes)?;
    }

    push_count(&mut out, input.existing_header_names.len())?;
    for h in &input.existing_header_names {
        push_bytes(&mut out, h)?;
    }

    push_bool(&mut out, input.check_injection)?;

    push_count(&mut out, input.supplied.len())?;
    for s in &input.supplied {
        push_bytes(&mut out, &s.name)?;
        push_bytes(&mut out, &s.value)?;
    }

    push_usize(&mut out, input.base_request_bytes)?;
    push_usize(&mut out, input.max_request_bytes)?;
    push_bool(&mut out, input.unbounded_complete_neutral)?;
    Ok(out)
}

pub fn encode_validate_credentials(input: &ValidateCredentialsInput) -> Vec<u8> {
    try_encode_validate_credentials(input).expect("unified wire encode overflow")
}

pub fn decode_validate_credentials_output(bytes: &[u8]) -> Result<ValidateCredentialsOutput, i32> {
    if bytes.len() < 5 {
        return Err(ERR_TRUNCATED);
    }
    if bytes.len() > 5 {
        return Err(ERR_TRAILING_BYTES);
    }
    let ok = match bytes[0] {
        0 => false,
        1 => true,
        _ => return Err(ERR_INVALID_TAG),
    };
    let code_or_total_bytes = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    Ok(ValidateCredentialsOutput {
        ok,
        code_or_total_bytes,
    })
}

pub fn dispatch_validate_credentials(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_validate_credentials(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    if let Err(err) = credentials::prevalidate_credential_policy(
        input.origin_matches_dest,
        input.is_canonical_https_or_loopback,
        &input.plan_digest,
        &input.declared,
        &input.existing_header_names,
    ) {
        out.push(0);
        out.extend_from_slice(&cred_error_code(err).to_le_bytes());
        return 0;
    }
    if !input.check_injection {
        out.push(1);
        out.extend_from_slice(&0u32.to_le_bytes());
        return 1;
    }
    match credentials::validate_credential_injection(
        &input.declared,
        &input.existing_header_names,
        &input.supplied,
        input.base_request_bytes,
        input.max_request_bytes,
        input.unbounded_complete_neutral,
    ) {
        Ok(injected_bytes) => {
            let Ok(total) = u32::try_from(injected_bytes) else {
                return ERR_LIMIT_EXCEEDED;
            };
            out.push(1);
            out.extend_from_slice(&total.to_le_bytes());
            1
        }
        Err(err) => {
            out.push(0);
            out.extend_from_slice(&cred_error_code(err).to_le_bytes());
            0
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Per-Actor Host-Operation Admission (AI-02)

pub fn decode_admit_host_op(bytes: &[u8]) -> Result<AdmitHostOpInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let declared_len = dec.read_count(MAX_VEC_LEN)?;
    let mut declared = Vec::with_capacity(declared_len.min(dec.remaining() / 12));
    for _ in 0..declared_len {
        declared.push(read_host_op_grant(&mut dec)?);
    }

    let approved_len = dec.read_count(MAX_VEC_LEN)?;
    let mut approved = Vec::with_capacity(approved_len.min(dec.remaining() / 12));
    for _ in 0..approved_len {
        approved.push(read_host_op_grant(&mut dec)?);
    }

    let actor_live = dec.read_bool()?;
    let grant = read_host_op_grant(&mut dec)?;
    let declared_slot = dec.read_usize()?;
    let approved_slot = dec.read_usize()?;
    dec.finish()?;

    Ok(AdmitHostOpInput {
        policy: HostOpPolicy { declared, approved },
        actor_live,
        grant,
        declared_slot,
        approved_slot,
    })
}

pub fn try_encode_admit_host_op(input: &AdmitHostOpInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_count(&mut out, input.policy.declared.len())?;
    for g in &input.policy.declared {
        push_host_op_grant(&mut out, g)?;
    }
    push_count(&mut out, input.policy.approved.len())?;
    for g in &input.policy.approved {
        push_host_op_grant(&mut out, g)?;
    }
    push_bool(&mut out, input.actor_live)?;
    push_host_op_grant(&mut out, &input.grant)?;
    push_usize(&mut out, input.declared_slot)?;
    push_usize(&mut out, input.approved_slot)?;
    Ok(out)
}

pub fn encode_admit_host_op(input: &AdmitHostOpInput) -> Vec<u8> {
    try_encode_admit_host_op(input).expect("unified wire encode overflow")
}

pub fn dispatch_admit_host_op(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_admit_host_op(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ok = host_ops::admit_host_op(
        &input.policy,
        input.actor_live,
        &input.grant,
        input.declared_slot,
        input.approved_slot,
    );
    out.push(u8::from(ok));
    i32::from(ok)
}

// ---------------------------------------------------------------------------
// 4. Surface Slot Table Validation (AI-03)

pub fn decode_validate_slot_table(bytes: &[u8]) -> Result<ValidateSlotTableInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let actor_count = dec.read_usize()?;
    let slots = read_slot_entries(&mut dec)?;

    let nested_len = dec.read_count(MAX_VEC_LEN)?;
    let mut nested_pairs = Vec::with_capacity(nested_len.min(dec.remaining() / 8));
    for _ in 0..nested_len {
        let a = dec.read_usize()?;
        let b = dec.read_usize()?;
        nested_pairs.push((a, b));
    }
    dec.finish()?;

    Ok(ValidateSlotTableInput {
        actor_count,
        slots,
        nested_pairs,
    })
}

pub fn try_encode_validate_slot_table(input: &ValidateSlotTableInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_usize(&mut out, input.actor_count)?;
    push_slot_entries(&mut out, &input.slots)?;
    push_count(&mut out, input.nested_pairs.len())?;
    for &(a, b) in &input.nested_pairs {
        push_usize(&mut out, a)?;
        push_usize(&mut out, b)?;
    }
    Ok(out)
}

pub fn encode_validate_slot_table(input: &ValidateSlotTableInput) -> Vec<u8> {
    try_encode_validate_slot_table(input).expect("unified wire encode overflow")
}

pub fn dispatch_validate_slot_table(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_validate_slot_table(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ok = surfaces::validate_slot_table(input.actor_count, &input.slots, &input.nested_pairs);
    out.push(u8::from(ok));
    i32::from(ok)
}

// ---------------------------------------------------------------------------
// 5. DOM Operation Ownership Admission (AI-03)

pub fn decode_admit_dom_op(bytes: &[u8]) -> Result<AdmitDomOpInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let slots = read_slot_entries(&mut dec)?;

    let nodes_len = dec.read_count(MAX_VEC_LEN)?;
    let mut nodes = Vec::with_capacity(nodes_len.min(dec.remaining() / 12));
    for _ in 0..nodes_len {
        let node_id = dec.read_usize()?;
        let slot_id = dec.read_usize()?;
        let actor_idx = dec.read_usize()?;
        nodes.push(NodeOwnership {
            node_id,
            slot_id,
            actor_idx,
        });
    }

    let acting_actor = dec.read_usize()?;
    let actor_live = dec.read_bool()?;
    let op = decode_dom_op(dec.read_u8()?)?;
    let target_node_id = dec.read_usize()?;
    let target_node_slot = dec.read_usize()?;
    let owner_slot_idx = dec.read_usize()?;
    dec.finish()?;

    Ok(AdmitDomOpInput {
        slots,
        nodes,
        acting_actor,
        actor_live,
        op,
        target_node_id,
        target_node_slot,
        owner_slot_idx,
    })
}

pub fn try_encode_admit_dom_op(input: &AdmitDomOpInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_slot_entries(&mut out, &input.slots)?;
    push_count(&mut out, input.nodes.len())?;
    for n in &input.nodes {
        push_usize(&mut out, n.node_id)?;
        push_usize(&mut out, n.slot_id)?;
        push_usize(&mut out, n.actor_idx)?;
    }
    push_usize(&mut out, input.acting_actor)?;
    push_bool(&mut out, input.actor_live)?;
    push_u8(&mut out, dom_op_tag(input.op))?;
    push_usize(&mut out, input.target_node_id)?;
    push_usize(&mut out, input.target_node_slot)?;
    push_usize(&mut out, input.owner_slot_idx)?;
    Ok(out)
}

pub fn encode_admit_dom_op(input: &AdmitDomOpInput) -> Vec<u8> {
    try_encode_admit_dom_op(input).expect("unified wire encode overflow")
}

pub fn dispatch_admit_dom_op(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_admit_dom_op(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ok = surfaces::admit_dom_op(
        &input.slots,
        &input.nodes,
        input.acting_actor,
        input.actor_live,
        input.op,
        input.target_node_id,
        input.target_node_slot,
        input.owner_slot_idx,
    );
    out.push(u8::from(ok));
    i32::from(ok)
}

// ---------------------------------------------------------------------------
// 6. Broker-to-Flow-Graph Relay Coverage Bridge (AI-06)

pub fn decode_check_relay_coverage(bytes: &[u8]) -> Result<CheckRelayCoverageInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let broker_relays = read_relay_edges(&mut dec)?;
    let flow_graph_relays = read_relay_edges(&mut dec)?;
    dec.finish()?;

    Ok(CheckRelayCoverageInput {
        broker_relays,
        flow_graph_relays,
    })
}

pub fn try_encode_check_relay_coverage(input: &CheckRelayCoverageInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_relay_edges(&mut out, &input.broker_relays)?;
    push_relay_edges(&mut out, &input.flow_graph_relays)?;
    Ok(out)
}

pub fn encode_check_relay_coverage(input: &CheckRelayCoverageInput) -> Vec<u8> {
    try_encode_check_relay_coverage(input).expect("unified wire encode overflow")
}

pub fn dispatch_check_relay_coverage(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_check_relay_coverage(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ok = relay::check_relay_table_covered(&input.broker_relays, &input.flow_graph_relays);
    out.push(u8::from(ok));
    i32::from(ok)
}

// ---------------------------------------------------------------------------
// 6b. End-to-End Grant-Table Routing Coverage Check (AI-06)

fn read_store_write_grant(dec: &mut Decoder<'_>) -> Result<StoreWriteGrant, i32> {
    Ok(StoreWriteGrant {
        writer_actor: dec.read_usize()?,
        cap_id: dec.read_usize()?,
        store_id: dec.read_usize()?,
        field_id: dec.read_usize()?,
    })
}

fn read_store_write_grants(dec: &mut Decoder<'_>) -> Result<Vec<StoreWriteGrant>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 16));
    for _ in 0..len {
        out.push(read_store_write_grant(dec)?);
    }
    Ok(out)
}

fn read_store_read_grants(dec: &mut Decoder<'_>) -> Result<Vec<StoreReadGrant>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 8));
    for _ in 0..len {
        let reader_actor = dec.read_usize()?;
        let store_id = dec.read_usize()?;
        out.push(StoreReadGrant {
            reader_actor,
            store_id,
        });
    }
    Ok(out)
}

fn read_invalidation_edges(dec: &mut Decoder<'_>) -> Result<Vec<InvalidationEdge>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 21));
    for _ in 0..len {
        let writer_actor = dec.read_usize()?;
        let op_id = dec.read_usize()?;
        let when_tag = dec.read_usize()?;
        let reader_actor = dec.read_usize()?;
        let query_id = dec.read_usize()?;
        let late_allowed = dec.read_bool()?;
        out.push(InvalidationEdge {
            writer_actor,
            op_id,
            when_tag,
            reader_actor,
            query_id,
            late_allowed,
        });
    }
    Ok(out)
}

fn read_app_pref_grants(dec: &mut Decoder<'_>) -> Result<Vec<AppPrefGrant>, i32> {
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut out = Vec::with_capacity(len.min(dec.remaining() / 9));
    for _ in 0..len {
        let actor_id = dec.read_usize()?;
        let key_id = dec.read_usize()?;
        let write = dec.read_bool()?;
        out.push(AppPrefGrant {
            actor_id,
            key_id,
            write,
        });
    }
    Ok(out)
}

fn push_store_write_grant(out: &mut Vec<u8>, g: &StoreWriteGrant) -> Result<(), i32> {
    push_usize(out, g.writer_actor)?;
    push_usize(out, g.cap_id)?;
    push_usize(out, g.store_id)?;
    push_usize(out, g.field_id)
}

fn push_store_write_grants(out: &mut Vec<u8>, grants: &[StoreWriteGrant]) -> Result<(), i32> {
    push_count(out, grants.len())?;
    for g in grants {
        push_store_write_grant(out, g)?;
    }
    Ok(())
}

fn push_store_read_grants(out: &mut Vec<u8>, grants: &[StoreReadGrant]) -> Result<(), i32> {
    push_count(out, grants.len())?;
    for g in grants {
        push_usize(out, g.reader_actor)?;
        push_usize(out, g.store_id)?;
    }
    Ok(())
}

fn push_invalidation_edges(out: &mut Vec<u8>, edges: &[InvalidationEdge]) -> Result<(), i32> {
    push_count(out, edges.len())?;
    for e in edges {
        push_usize(out, e.writer_actor)?;
        push_usize(out, e.op_id)?;
        push_usize(out, e.when_tag)?;
        push_usize(out, e.reader_actor)?;
        push_usize(out, e.query_id)?;
        push_bool(out, e.late_allowed)?;
    }
    Ok(())
}

fn push_app_pref_grants(out: &mut Vec<u8>, grants: &[AppPrefGrant]) -> Result<(), i32> {
    push_count(out, grants.len())?;
    for g in grants {
        push_usize(out, g.actor_id)?;
        push_usize(out, g.key_id)?;
        push_bool(out, g.write)?;
    }
    Ok(())
}

pub fn decode_check_routing_tables(bytes: &[u8]) -> Result<CheckRoutingTablesInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let declared_writes = read_store_write_grants(&mut dec)?;
    let approved_writes = read_store_write_grants(&mut dec)?;
    let approved_reads = read_store_read_grants(&mut dec)?;
    let declared_invalidations = read_invalidation_edges(&mut dec)?;
    let approved_invalidations = read_invalidation_edges(&mut dec)?;
    let declared_prefs = read_app_pref_grants(&mut dec)?;
    let approved_prefs = read_app_pref_grants(&mut dec)?;
    let flow_graph_relays = read_relay_edges(&mut dec)?;
    dec.finish()?;

    Ok(CheckRoutingTablesInput {
        declared_writes,
        approved_writes,
        approved_reads,
        declared_invalidations,
        approved_invalidations,
        declared_prefs,
        approved_prefs,
        flow_graph_relays,
    })
}

pub fn try_encode_check_routing_tables(input: &CheckRoutingTablesInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_store_write_grants(&mut out, &input.declared_writes)?;
    push_store_write_grants(&mut out, &input.approved_writes)?;
    push_store_read_grants(&mut out, &input.approved_reads)?;
    push_invalidation_edges(&mut out, &input.declared_invalidations)?;
    push_invalidation_edges(&mut out, &input.approved_invalidations)?;
    push_app_pref_grants(&mut out, &input.declared_prefs)?;
    push_app_pref_grants(&mut out, &input.approved_prefs)?;
    push_relay_edges(&mut out, &input.flow_graph_relays)?;
    Ok(out)
}

pub fn encode_check_routing_tables(input: &CheckRoutingTablesInput) -> Vec<u8> {
    try_encode_check_routing_tables(input).expect("unified wire encode overflow")
}

pub fn dispatch_check_routing_tables(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_check_routing_tables(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ok = relay::check_store_grants_covered(
        &input.declared_writes,
        &input.approved_writes,
        &input.approved_reads,
        &input.flow_graph_relays,
    ) && relay::check_invalidation_grants_covered(
        &input.declared_invalidations,
        &input.approved_invalidations,
        &input.flow_graph_relays,
    ) && relay::check_app_pref_grants_covered(
        &input.declared_prefs,
        &input.approved_prefs,
        &input.flow_graph_relays,
    );
    out.push(u8::from(ok));
    i32::from(ok)
}

// ---------------------------------------------------------------------------
// 7. Confined WASM Capability Digest & Import Pin Check (FM-08)

pub fn decode_admit_capability_pin(bytes: &[u8]) -> Result<AdmitCapabilityPinInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let expected_digest = dec.read_bytes()?;
    let actual_digest = dec.read_bytes()?;
    let is_confined_wasm = dec.read_bool()?;
    let imports = read_bytes_vec(&mut dec)?;
    let allowed_imports = read_bytes_vec(&mut dec)?;
    dec.finish()?;

    Ok(AdmitCapabilityPinInput {
        expected_digest,
        actual_digest,
        is_confined_wasm,
        imports,
        allowed_imports,
    })
}

pub fn try_encode_admit_capability_pin(input: &AdmitCapabilityPinInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_bytes(&mut out, &input.expected_digest)?;
    push_bytes(&mut out, &input.actual_digest)?;
    push_bool(&mut out, input.is_confined_wasm)?;
    push_count(&mut out, input.imports.len())?;
    for imp in &input.imports {
        push_bytes(&mut out, imp)?;
    }
    push_count(&mut out, input.allowed_imports.len())?;
    for imp in &input.allowed_imports {
        push_bytes(&mut out, imp)?;
    }
    Ok(out)
}

pub fn encode_admit_capability_pin(input: &AdmitCapabilityPinInput) -> Vec<u8> {
    try_encode_admit_capability_pin(input).expect("unified wire encode overflow")
}

pub fn dispatch_admit_capability_pin(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    let input = match decode_admit_capability_pin(bytes) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ok = ssr_mediation::admit_capability_pin(
        &input.expected_digest,
        &input.actual_digest,
        input.is_confined_wasm,
        &input.imports,
        &input.allowed_imports,
    );
    out.push(u8::from(ok));
    i32::from(ok)
}

// ---------------------------------------------------------------------------
// 8. Stateful Flow-Graph-Checked Relay Session (AI-05 + AI-06)

pub fn decode_init_relays(bytes: &[u8]) -> Result<InitRelaysInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let actor_count = dec.read_count(MAX_VEC_LEN)?;
    let max_relay_passes = dec.read_usize()?;
    let declared_writes = read_store_write_grants(&mut dec)?;
    let approved_writes = read_store_write_grants(&mut dec)?;
    let approved_reads = read_store_read_grants(&mut dec)?;
    let declared_invalidations = read_invalidation_edges(&mut dec)?;
    let approved_invalidations = read_invalidation_edges(&mut dec)?;
    let flow_graph_relays = read_relay_edges(&mut dec)?;
    dec.finish()?;

    Ok(InitRelaysInput {
        actor_count,
        max_relay_passes,
        declared_writes,
        approved_writes,
        approved_reads,
        declared_invalidations,
        approved_invalidations,
        flow_graph_relays,
    })
}

pub fn try_encode_init_relays(input: &InitRelaysInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_count(&mut out, input.actor_count)?;
    push_usize(&mut out, input.max_relay_passes)?;
    push_store_write_grants(&mut out, &input.declared_writes)?;
    push_store_write_grants(&mut out, &input.approved_writes)?;
    push_store_read_grants(&mut out, &input.approved_reads)?;
    push_invalidation_edges(&mut out, &input.declared_invalidations)?;
    push_invalidation_edges(&mut out, &input.approved_invalidations)?;
    push_relay_edges(&mut out, &input.flow_graph_relays)?;
    Ok(out)
}

pub fn encode_init_relays(input: &InitRelaysInput) -> Vec<u8> {
    try_encode_init_relays(input).expect("unified wire encode overflow")
}

pub fn decode_route_store_write(bytes: &[u8]) -> Result<RouteStoreWriteInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let write = read_store_write_grant(&mut dec)?;
    let declared_slot = dec.read_usize()?;
    let approved_slot = dec.read_usize()?;
    dec.finish()?;

    Ok(RouteStoreWriteInput {
        write,
        declared_slot,
        approved_slot,
    })
}

pub fn try_encode_route_store_write(input: &RouteStoreWriteInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_store_write_grant(&mut out, &input.write)?;
    push_usize(&mut out, input.declared_slot)?;
    push_usize(&mut out, input.approved_slot)?;
    Ok(out)
}

pub fn encode_route_store_write(input: &RouteStoreWriteInput) -> Vec<u8> {
    try_encode_route_store_write(input).expect("unified wire encode overflow")
}

pub(crate) fn encode_route_store_write_output_into(
    out: &mut Vec<u8>,
    relay_seq: usize,
    recipients: &[usize],
) -> Result<(), i32> {
    push_u8(out, 1)?;
    push_usize(out, relay_seq)?;
    push_count(out, recipients.len())?;
    for &r in recipients {
        push_usize(out, r)?;
    }
    Ok(())
}

pub fn decode_route_store_write_output(bytes: &[u8]) -> Result<RouteStoreWriteOutput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let admitted = dec.read_bool()?;
    if !admitted {
        dec.finish()?;
        return Ok(RouteStoreWriteOutput {
            admitted: false,
            relay_seq: 0,
            recipients: Vec::new(),
        });
    }

    let relay_seq = dec.read_u32()?;
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut recipients = Vec::with_capacity(len.min(dec.remaining() / 4));
    for _ in 0..len {
        recipients.push(dec.read_u32()?);
    }
    dec.finish()?;

    Ok(RouteStoreWriteOutput {
        admitted: true,
        relay_seq,
        recipients,
    })
}

pub fn decode_route_store_write_batch(bytes: &[u8]) -> Result<RouteStoreWriteBatchInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let tx_id = dec.read_u32()?;
    let count = dec.read_count(MAX_VEC_LEN)?;
    let mut writes = Vec::with_capacity(count.min(dec.remaining() / 24));
    for _ in 0..count {
        let write = read_store_write_grant(&mut dec)?;
        let declared_slot = dec.read_usize()?;
        let approved_slot = dec.read_usize()?;
        writes.push(RouteStoreWriteBatchItem {
            write,
            declared_slot,
            approved_slot,
        });
    }
    dec.finish()?;

    Ok(RouteStoreWriteBatchInput { tx_id, writes })
}

pub fn try_encode_route_store_write_batch(
    input: &RouteStoreWriteBatchInput,
) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_u32_val(&mut out, input.tx_id)?;
    push_count(&mut out, input.writes.len())?;
    for item in &input.writes {
        push_store_write_grant(&mut out, &item.write)?;
        push_usize(&mut out, item.declared_slot)?;
        push_usize(&mut out, item.approved_slot)?;
    }
    Ok(out)
}

pub fn encode_route_store_write_batch(input: &RouteStoreWriteBatchInput) -> Vec<u8> {
    try_encode_route_store_write_batch(input).expect("unified wire encode overflow")
}

pub(crate) fn encode_route_store_write_batch_denied_into(
    out: &mut Vec<u8>,
    tx_id: u32,
) -> Result<(), i32> {
    push_u8(out, 0)?;
    push_u32_val(out, tx_id)?;
    push_u32_val(out, 0)
}

pub(crate) fn encode_route_store_write_batch_output_into(
    out: &mut Vec<u8>,
    tx_id: u32,
    routed: &[(usize, Vec<usize>)],
) -> Result<(), i32> {
    push_u8(out, 1)?;
    push_u32_val(out, tx_id)?;
    push_count(out, routed.len())?;
    for (relay_seq, recipients) in routed {
        push_usize(out, *relay_seq)?;
        push_count(out, recipients.len())?;
        for &r in recipients {
            push_usize(out, r)?;
        }
    }
    Ok(())
}

pub fn decode_route_store_write_batch_output(
    bytes: &[u8],
) -> Result<RouteStoreWriteBatchOutput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let admitted = dec.read_bool()?;
    let tx_id = dec.read_u32()?;
    let count = dec.read_count(MAX_VEC_LEN)?;
    if !admitted {
        if count != 0 {
            return Err(ERR_INVALID_TAG);
        }
        dec.finish()?;
        return Ok(RouteStoreWriteBatchOutput {
            admitted: false,
            tx_id,
            entries: Vec::new(),
        });
    }
    if count == 0 {
        return Err(ERR_INVALID_TAG);
    }

    let mut entries = Vec::with_capacity(count.min(dec.remaining() / 8));
    for _ in 0..count {
        let relay_seq = dec.read_u32()?;
        let recipient_count = dec.read_count(MAX_VEC_LEN)?;
        let mut recipients = Vec::with_capacity(recipient_count.min(dec.remaining() / 4));
        for _ in 0..recipient_count {
            recipients.push(dec.read_u32()?);
        }
        entries.push(RoutedStoreWriteEntry {
            relay_seq,
            recipients,
        });
    }
    dec.finish()?;

    Ok(RouteStoreWriteBatchOutput {
        admitted: true,
        tx_id,
        entries,
    })
}

pub fn decode_route_invalidation(bytes: &[u8]) -> Result<RouteInvalidationInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let writer_actor = dec.read_usize()?;
    let op_id = dec.read_usize()?;
    let when_tag = dec.read_usize()?;
    let is_late = dec.read_bool()?;
    dec.finish()?;

    Ok(RouteInvalidationInput {
        writer_actor,
        op_id,
        when_tag,
        is_late,
    })
}

pub fn try_encode_route_invalidation(input: &RouteInvalidationInput) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_usize(&mut out, input.writer_actor)?;
    push_usize(&mut out, input.op_id)?;
    push_usize(&mut out, input.when_tag)?;
    push_bool(&mut out, input.is_late)?;
    Ok(out)
}

pub fn encode_route_invalidation(input: &RouteInvalidationInput) -> Vec<u8> {
    try_encode_route_invalidation(input).expect("unified wire encode overflow")
}

pub(crate) fn encode_route_invalidation_output_into(
    out: &mut Vec<u8>,
    relay_seq: usize,
    targets: &[(usize, usize)],
) -> Result<(), i32> {
    push_u8(out, 1)?;
    push_usize(out, relay_seq)?;
    push_count(out, targets.len())?;
    for &(reader, query_id) in targets {
        push_usize(out, reader)?;
        push_usize(out, query_id)?;
    }
    Ok(())
}

pub fn decode_route_invalidation_output(bytes: &[u8]) -> Result<RouteInvalidationOutput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let admitted = dec.read_bool()?;
    if !admitted {
        dec.finish()?;
        return Ok(RouteInvalidationOutput {
            admitted: false,
            relay_seq: 0,
            targets: Vec::new(),
        });
    }

    let relay_seq = dec.read_u32()?;
    let len = dec.read_count(MAX_VEC_LEN)?;
    let mut targets = Vec::with_capacity(len.min(dec.remaining() / 8));
    for _ in 0..len {
        let reader = dec.read_u32()?;
        let query_id = dec.read_u32()?;
        targets.push((reader, query_id));
    }
    dec.finish()?;

    Ok(RouteInvalidationOutput {
        admitted: true,
        relay_seq,
        targets,
    })
}

// ---------------------------------------------------------------------------
// 9. Cached Per-Actor Host-Operation Grant Table (Finding 8 + Finding 5d)

/// Only one grant list crosses the staged registration boundary.
#[derive(Debug)]
pub struct ScopedHostOperations {
    pub actor_count: usize,
    pub grants: Vec<HostOpGrant>,
    pub op_meta: Vec<HostOpMeta>,
}

/// Staged manifests contain only the compiler's intersection of declared
/// and approved host uses. The browser supplies names, never grant slots,
/// numeric IDs or replay permissions. Keep metadata in input order so the
/// result can return one broker ID for each supplied operation.
pub fn decode_host_registration(bytes: &[u8]) -> Result<ScopedHostOperations, i32> {
    use wodget_dom_vocab::host::{HostReplay, host_replay};
    check_input_budget(bytes)?;
    let mut dec = crate::dom_broker::RawDecoder::new(bytes);
    let actor_count = dec.read_count(MAX_VEC_LEN)?;
    if actor_count == 0 {
        return Err(ERR_INVALID_TAG);
    }
    let count = dec.read_count(MAX_VEC_LEN)?;
    let mut names = std::collections::BTreeMap::new();
    let mut op_meta = Vec::with_capacity(count.min(dec.remaining() / 8));
    for index in 0..count {
        let name = dec.read_str(MAX_HOST_OP_NAME_BYTES)?;
        let adapter = dec.read_str(MAX_HOST_OP_NAME_BYTES)?;
        if name.is_empty() || names.insert(name.to_owned(), index).is_some() {
            return Err(ERR_INVALID_TAG);
        }
        let replay_class = match host_replay(adapter).ok_or(ERR_INVALID_TAG)? {
            HostReplay::History => HOST_OP_REPLAY_HISTORY,
            HostReplay::Session => HOST_OP_REPLAY_SESSION,
            HostReplay::Never => HOST_OP_REPLAY_NONE,
        };
        op_meta.push(HostOpMeta {
            op_kind: 0,
            replay_class,
            op_name: name.to_owned(),
        });
    }
    // BTreeMap order agrees with compiler-side identifiers, regardless
    // of JSON object enumeration order. Zero is never a valid ID.
    for (offset, &index) in names.values().enumerate() {
        op_meta[index].op_kind = offset + 1;
    }
    let mut declared = Vec::new();
    let mut seen = vec![usize::MAX; count];
    for actor_id in 0..actor_count {
        let n = dec.read_count(MAX_VEC_LEN - declared.len())?;
        for _ in 0..n {
            let name = dec.read_str(MAX_HOST_OP_NAME_BYTES)?;
            let &index = names.get(name).ok_or(ERR_INVALID_TAG)?;
            if seen[index] == actor_id {
                return Err(ERR_INVALID_TAG);
            }
            seen[index] = actor_id;
            declared.push(HostOpGrant {
                actor_id,
                op_kind: op_meta[index].op_kind,
                target_id: 0,
            });
        }
    }
    dec.finish()?;
    Ok(ScopedHostOperations {
        actor_count,
        grants: declared,
        op_meta,
    })
}

pub fn decode_init_host_grants(bytes: &[u8]) -> Result<InitHostGrantsInput, i32> {
    check_input_budget(bytes)?;
    let mut dec = Decoder::new(bytes);

    let actor_count = dec.read_count(MAX_VEC_LEN)?;
    if actor_count == 0 {
        return Err(ERR_INVALID_TAG);
    }

    let declared_len = dec.read_count(MAX_VEC_LEN)?;
    let mut declared = Vec::with_capacity(declared_len.min(dec.remaining() / 12));
    for _ in 0..declared_len {
        declared.push(read_host_op_grant(&mut dec)?);
    }

    let approved_len = dec.read_count(MAX_VEC_LEN)?;
    let mut approved = Vec::with_capacity(approved_len.min(dec.remaining() / 12));
    for _ in 0..approved_len {
        approved.push(read_host_op_grant(&mut dec)?);
    }

    let meta_len = dec.read_count(MAX_VEC_LEN)?;
    let mut op_meta = Vec::with_capacity(meta_len.min(dec.remaining() / 9));
    for _ in 0..meta_len {
        let op_kind = dec.read_usize()?;
        let replay_class = dec.read_u8()?;
        if replay_class > HOST_OP_REPLAY_SESSION {
            return Err(ERR_INVALID_TAG);
        }
        let raw_name = dec.read_bytes()?;
        if raw_name.is_empty() || raw_name.len() > MAX_HOST_OP_NAME_BYTES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let op_name = String::from_utf8(raw_name).map_err(|_| ERR_INVALID_TAG)?;
        op_meta.push(HostOpMeta {
            op_kind,
            replay_class,
            op_name,
        });
    }
    dec.finish()?;

    Ok(InitHostGrantsInput {
        actor_count,
        declared,
        approved,
        op_meta,
    })
}

pub fn try_encode_init_host_grants(input: &InitHostGrantsInput) -> Result<Vec<u8>, i32> {
    if input.actor_count == 0 || input.actor_count > MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut out = Vec::new();
    push_usize(&mut out, input.actor_count)?;
    push_count(&mut out, input.declared.len())?;
    for g in &input.declared {
        push_host_op_grant(&mut out, g)?;
    }
    push_count(&mut out, input.approved.len())?;
    for g in &input.approved {
        push_host_op_grant(&mut out, g)?;
    }
    push_count(&mut out, input.op_meta.len())?;
    for m in &input.op_meta {
        if m.replay_class > HOST_OP_REPLAY_SESSION {
            return Err(ERR_INVALID_TAG);
        }
        if m.op_name.is_empty() || m.op_name.len() > MAX_HOST_OP_NAME_BYTES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        push_usize(&mut out, m.op_kind)?;
        push_u8(&mut out, m.replay_class)?;
        push_bytes(&mut out, m.op_name.as_bytes())?;
    }
    Ok(out)
}

pub fn encode_init_host_grants(input: &InitHostGrantsInput) -> Vec<u8> {
    try_encode_init_host_grants(input).expect("unified wire encode overflow")
}
#[cfg(test)]
mod registered_rules {
    use super::*;
    #[test]
    fn static_rules_and_observations_have_same_result_as_immediate() {
        let mut input = EvaluateNeutralResponseInput {
            rules: vec![NeutralRule {
                status: 403,
                has_body_hash: false,
                body_hash: vec![],
                headers: vec![],
                verdict: decode_verdict(1).unwrap(),
                completion: CompletionSpec {
                    tag: decode_completion_tag(1).unwrap(),
                    has_variant: false,
                    variant: vec![],
                    code: b"denied".to_vec(),
                },
            }],
            resp: ObservedResponse {
                status: 403,
                has_body_hash: false,
                body_hash: vec![],
                headers: vec![],
            },
            completion: ObservedCompletion {
                present: true,
                tag: decode_completion_tag(1).unwrap(),
                variant_or_code: b"denied".to_vec(),
            },
            op_kind: decode_op_kind(1).unwrap(),
            dispatched: true,
            transport_err: decode_transport_err(0).unwrap(),
            has_failure_code: true,
        };
        let mut expected = vec![];
        let full = encode_evaluate_neutral_response(&input);
        assert_eq!(dispatch_evaluate_neutral_response(&full, &mut expected), 0);
        input.rules.clear();
        input.has_failure_code = false;
        let dynamics = encode_evaluate_neutral_response(&input);
        let mut table = vec![1];
        table.extend(&full[..full.len() - dynamics.len() + 4]);
        let registered = RuleTable::decode(&table).unwrap();
        let actual = registered
            .evaluate(&decode_evaluate_neutral_response(&dynamics).unwrap())
            .unwrap();
        assert_eq!(actual, decode_neutral_response_output(&expected).unwrap());
        assert!(
            registered
                .evaluate(&decode_evaluate_neutral_response(&full).unwrap())
                .is_err()
        );
        input.op_kind = decode_op_kind(0).unwrap();
        assert!(registered.evaluate(&input).is_err());
        table.push(0);
        assert!(RuleTable::decode(&table).is_err());
    }
}
