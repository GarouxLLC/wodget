//! FM-08: SSR Query-Only Mediation, Monotonic Disposition, Relay Replay & Pin Check.
//!
//! Same-source verified decision kernels for SSR query-only classification,
//! strictly monotonic effect disposition transitions, fail-closed replay error
//! handling, SSR replay store-entry admission, confined WASM capability digest
//! + import pin checks, and same-origin-only forward header admission.
#![allow(clippy::ptr_arg, clippy::manual_range_contains)]

use crate::credentials::{is_hex64_lower, MAX_CRED_HEADER_NAME_BYTES};
use crate::neutral_response::bytes_eq;
use vstd::prelude::*;

verus! {

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum SsrOpKind {
    Query,
    Mutation,
    Stream,
    Timer,
    BrowserHostOp,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum SsrEffectDecision {
    AllowQuery,
    Defer,
}

pub open spec fn classify_ssr_effect_spec(kind: SsrOpKind) -> SsrEffectDecision {
    match kind {
        SsrOpKind::Query => SsrEffectDecision::AllowQuery,
        SsrOpKind::Mutation
        | SsrOpKind::Stream
        | SsrOpKind::Timer
        | SsrOpKind::BrowserHostOp => SsrEffectDecision::Defer,
    }
}

pub fn classify_ssr_effect(kind: SsrOpKind) -> (d: SsrEffectDecision)
    ensures
        d == classify_ssr_effect_spec(kind),
        (d == SsrEffectDecision::AllowQuery) <==> (kind == SsrOpKind::Query),
{
    match kind {
        SsrOpKind::Query => SsrEffectDecision::AllowQuery,
        SsrOpKind::Mutation
        | SsrOpKind::Stream
        | SsrOpKind::Timer
        | SsrOpKind::BrowserHostOp => SsrEffectDecision::Defer,
    }
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum EffectDisposition {
    Queued,
    InFlight,
    Completed,
    Failed,
    Deferred,
    TimedOut,
    Cancelled,
    Denied,
}

pub open spec fn is_terminal_disposition_spec(d: EffectDisposition) -> bool {
    matches!(
        d,
        EffectDisposition::Completed
            | EffectDisposition::Failed
            | EffectDisposition::Deferred
            | EffectDisposition::TimedOut
            | EffectDisposition::Cancelled
            | EffectDisposition::Denied
    )
}

pub fn is_terminal_disposition(d: EffectDisposition) -> (t: bool)
    ensures
        t == is_terminal_disposition_spec(d),
{
    matches!(
        d,
        EffectDisposition::Completed
            | EffectDisposition::Failed
            | EffectDisposition::Deferred
            | EffectDisposition::TimedOut
            | EffectDisposition::Cancelled
            | EffectDisposition::Denied
    )
}

pub open spec fn disposition_rank_spec(d: EffectDisposition) -> nat {
    match d {
        EffectDisposition::Queued => 0,
        EffectDisposition::InFlight => 1,
        EffectDisposition::Completed
        | EffectDisposition::Failed
        | EffectDisposition::Deferred
        | EffectDisposition::TimedOut
        | EffectDisposition::Cancelled
        | EffectDisposition::Denied => 2,
    }
}

pub open spec fn can_transition_disposition_spec(
    from: EffectDisposition,
    to: EffectDisposition,
) -> bool {
    match from {
        EffectDisposition::Queued => matches!(
            to,
            EffectDisposition::InFlight
                | EffectDisposition::Deferred
                | EffectDisposition::TimedOut
                | EffectDisposition::Cancelled
                | EffectDisposition::Denied
        ),
        EffectDisposition::InFlight => matches!(
            to,
            EffectDisposition::Completed
                | EffectDisposition::Failed
                | EffectDisposition::Deferred
                | EffectDisposition::TimedOut
                | EffectDisposition::Cancelled
                | EffectDisposition::Denied
        ),
        EffectDisposition::Completed
        | EffectDisposition::Failed
        | EffectDisposition::Deferred
        | EffectDisposition::TimedOut
        | EffectDisposition::Cancelled
        | EffectDisposition::Denied => false,
    }
}

pub fn can_transition_disposition(
    from: EffectDisposition,
    to: EffectDisposition,
) -> (ok: bool)
    ensures
        ok == can_transition_disposition_spec(from, to),
        is_terminal_disposition_spec(from) ==> !ok,
        ok ==> (from != to && disposition_rank_spec(from) < disposition_rank_spec(to)),
{
    match from {
        EffectDisposition::Queued => matches!(
            to,
            EffectDisposition::InFlight
                | EffectDisposition::Deferred
                | EffectDisposition::TimedOut
                | EffectDisposition::Cancelled
                | EffectDisposition::Denied
        ),
        EffectDisposition::InFlight => matches!(
            to,
            EffectDisposition::Completed
                | EffectDisposition::Failed
                | EffectDisposition::Deferred
                | EffectDisposition::TimedOut
                | EffectDisposition::Cancelled
                | EffectDisposition::Denied
        ),
        EffectDisposition::Completed
        | EffectDisposition::Failed
        | EffectDisposition::Deferred
        | EffectDisposition::TimedOut
        | EffectDisposition::Cancelled
        | EffectDisposition::Denied => false,
    }
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum ReplayErrorClass {
    TransientTimeout,
    TransportDeferred,
    Security,
    Protocol,
    Trust,
    Credential,
    Budget,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum ReplayErrorAction {
    DeferToClient,
    DenyFailClosed,
}

pub open spec fn classify_replay_error_spec(class: ReplayErrorClass) -> ReplayErrorAction {
    match class {
        ReplayErrorClass::TransientTimeout | ReplayErrorClass::TransportDeferred => {
            ReplayErrorAction::DeferToClient
        }
        ReplayErrorClass::Security
        | ReplayErrorClass::Protocol
        | ReplayErrorClass::Trust
        | ReplayErrorClass::Credential
        | ReplayErrorClass::Budget => ReplayErrorAction::DenyFailClosed,
    }
}

pub fn classify_replay_error(class: ReplayErrorClass) -> (a: ReplayErrorAction)
    ensures
        a == classify_replay_error_spec(class),
        matches!(
            class,
            ReplayErrorClass::Security
                | ReplayErrorClass::Protocol
                | ReplayErrorClass::Trust
                | ReplayErrorClass::Credential
                | ReplayErrorClass::Budget
        ) ==> a == ReplayErrorAction::DenyFailClosed,
{
    match class {
        ReplayErrorClass::TransientTimeout | ReplayErrorClass::TransportDeferred => {
            ReplayErrorAction::DeferToClient
        }
        ReplayErrorClass::Security
        | ReplayErrorClass::Protocol
        | ReplayErrorClass::Trust
        | ReplayErrorClass::Credential
        | ReplayErrorClass::Budget => ReplayErrorAction::DenyFailClosed,
    }
}

pub open spec fn admit_ssr_replay_store_entry_spec(
    broker_admitted: bool,
    reader_actor: usize,
    store_id: usize,
    approved_reads: Seq<(usize, usize)>,
) -> bool {
    broker_admitted
        && exists|i: int|
            0 <= i < approved_reads.len()
                && #[trigger] approved_reads[i] == (reader_actor, store_id)
}

pub fn admit_ssr_replay_store_entry(
    broker_admitted: bool,
    reader_actor: usize,
    store_id: usize,
    approved_reads: &Vec<(usize, usize)>,
) -> (ok: bool)
    ensures
        ok == admit_ssr_replay_store_entry_spec(
            broker_admitted,
            reader_actor,
            store_id,
            approved_reads@,
        ),
        ok <==> (broker_admitted
            && exists|i: int|
                0 <= i < approved_reads@.len()
                    && #[trigger] approved_reads@[i] == (reader_actor, store_id)),
{
    if !broker_admitted {
        return false;
    }
    let mut i: usize = 0;
    while i < approved_reads.len()
        invariant
            i <= approved_reads.len(),
            broker_admitted,
            forall|j: int|
                0 <= j < i ==> #[trigger] approved_reads@[j] != (reader_actor, store_id),
        decreases approved_reads.len() - i,
    {
        if approved_reads[i].0 == reader_actor && approved_reads[i].1 == store_id {
            return true;
        }
        i += 1;
    }
    false
}

pub open spec fn import_allowed_spec(import: Seq<u8>, allowed_imports: Seq<Vec<u8>>) -> bool {
    exists|j: int| 0 <= j < allowed_imports.len() && (#[trigger] allowed_imports[j])@ == import
}

pub open spec fn admit_capability_pin_spec(
    expected_digest: Seq<u8>,
    actual_digest: Seq<u8>,
    is_confined_wasm: bool,
    imports: Seq<Vec<u8>>,
    allowed_imports: Seq<Vec<u8>>,
) -> bool {
    crate::credentials::hex64_lower_spec(expected_digest)
        && expected_digest == actual_digest
        && is_confined_wasm
        && forall|i: int|
            0 <= i < imports.len() ==> import_allowed_spec((#[trigger] imports[i])@, allowed_imports)
}

fn import_is_allowed(import: &Vec<u8>, allowed_imports: &Vec<Vec<u8>>) -> (ok: bool)
    ensures
        ok == import_allowed_spec(import@, allowed_imports@),
{
    let mut j: usize = 0;
    while j < allowed_imports.len()
        invariant
            j <= allowed_imports.len(),
            forall|k: int| 0 <= k < j ==> (#[trigger] allowed_imports@[k])@ != import@,
        decreases allowed_imports.len() - j,
    {
        if bytes_eq(&allowed_imports[j], import) {
            return true;
        }
        j += 1;
    }
    false
}

pub fn admit_capability_pin(
    expected_digest: &Vec<u8>,
    actual_digest: &Vec<u8>,
    is_confined_wasm: bool,
    imports: &Vec<Vec<u8>>,
    allowed_imports: &Vec<Vec<u8>>,
) -> (ok: bool)
    ensures
        ok == admit_capability_pin_spec(
            expected_digest@,
            actual_digest@,
            is_confined_wasm,
            imports@,
            allowed_imports@,
        ),
{
    if !is_confined_wasm {
        return false;
    }
    if !is_hex64_lower(expected_digest) {
        return false;
    }
    if !bytes_eq(expected_digest, actual_digest) {
        return false;
    }
    let mut i: usize = 0;
    while i < imports.len()
        invariant
            i <= imports.len(),
            is_confined_wasm,
            crate::credentials::hex64_lower_spec(expected_digest@),
            expected_digest@ == actual_digest@,
            forall|k: int|
                0 <= k < i ==> import_allowed_spec((#[trigger] imports@[k])@, allowed_imports@),
        decreases imports.len() - i,
    {
        if !import_is_allowed(&imports[i], allowed_imports) {
            return false;
        }
        i += 1;
    }
    true
}

pub open spec fn rfc7230_tchar_spec(b: u8) -> bool {
    (b'a' <= b && b <= b'z')
        || (b'A' <= b && b <= b'Z')
        || (b'0' <= b && b <= b'9')
        || b == b'!'
        || b == b'#'
        || b == b'$'
        || b == b'%'
        || b == b'&'
        || b == b'\''
        || b == b'*'
        || b == b'+'
        || b == b'-'
        || b == b'.'
        || b == b'^'
        || b == b'_'
        || b == b'`'
        || b == b'|'
        || b == b'~'
}

fn is_rfc7230_tchar(b: u8) -> (ok: bool)
    ensures
        ok == rfc7230_tchar_spec(b),
{
    (b'a' <= b && b <= b'z')
        || (b'A' <= b && b <= b'Z')
        || (b'0' <= b && b <= b'9')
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
}

pub open spec fn valid_forward_header_name_spec(name: Seq<u8>) -> bool {
    name.len() > 0
        && name.len() <= MAX_CRED_HEADER_NAME_BYTES
        && forall|i: int| 0 <= i < name.len() ==> rfc7230_tchar_spec(#[trigger] name[i])
}

pub open spec fn admit_forward_header_spec(is_same_origin: bool, header_name: Seq<u8>) -> bool {
    is_same_origin && valid_forward_header_name_spec(header_name)
}

pub fn admit_forward_header(is_same_origin: bool, header_name: &Vec<u8>) -> (ok: bool)
    ensures
        ok == admit_forward_header_spec(is_same_origin, header_name@),
        !is_same_origin ==> !ok,
{
    if !is_same_origin {
        return false;
    }
    if header_name.is_empty() || header_name.len() > MAX_CRED_HEADER_NAME_BYTES {
        return false;
    }
    let mut i: usize = 0;
    while i < header_name.len()
        invariant
            i <= header_name.len(),
            is_same_origin,
            header_name.len() > 0 && header_name.len() <= MAX_CRED_HEADER_NAME_BYTES,
            forall|j: int| 0 <= j < i ==> rfc7230_tchar_spec(#[trigger] header_name@[j]),
        decreases header_name.len() - i,
    {
        if !is_rfc7230_tchar(header_name[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// FM-08 theorem: SSR admits only `SsrOpKind::Query`; every mutation, stream,
/// timer, or browser host operation defers to the client.
pub proof fn ssr_effect_query_only(kind: SsrOpKind)
    ensures
        (classify_ssr_effect_spec(kind) == SsrEffectDecision::AllowQuery)
            <==> (kind == SsrOpKind::Query),
{
}

/// FM-08 theorem: effect dispositions are strictly monotonic — once terminal,
/// no further transition is permitted, and every valid transition strictly
/// increases rank so no self-loop or cycle of any length can exist.
pub proof fn disposition_strictly_monotonic(
    from: EffectDisposition,
    to: EffectDisposition,
)
    ensures
        is_terminal_disposition_spec(from) ==> !can_transition_disposition_spec(from, to),
        can_transition_disposition_spec(from, to)
            ==> (from != to && disposition_rank_spec(from) < disposition_rank_spec(to)),
{
}

/// FM-08 trace acyclicity corollary: in any valid disposition transition path,
/// no disposition can ever be revisited.
pub proof fn disposition_trace_acyclic(trace: Seq<EffectDisposition>, i: int, j: int)
    requires
        0 <= i < j < trace.len(),
        forall|k: int|
            0 <= k < trace.len() - 1 ==> can_transition_disposition_spec(
                #[trigger] trace[k],
                trace[k + 1],
            ),
    ensures
        disposition_rank_spec(trace[i]) < disposition_rank_spec(trace[j]),
        trace[i] != trace[j],
    decreases j - i,
{
    if j == i + 1 {
        disposition_strictly_monotonic(trace[i], trace[j]);
    } else {
        disposition_trace_acyclic(trace, i, j - 1);
        disposition_strictly_monotonic(trace[j - 1], trace[j]);
    }
}

/// FM-08 theorem: Security, Protocol, Trust, Credential, and Budget replay
/// errors ALWAYS fail closed (never defer to client hydration).
pub proof fn security_replay_errors_fail_closed(class: ReplayErrorClass)
    requires
        matches!(
            class,
            ReplayErrorClass::Security
                | ReplayErrorClass::Protocol
                | ReplayErrorClass::Trust
                | ReplayErrorClass::Credential
                | ReplayErrorClass::Budget
        ),
    ensures
        classify_replay_error_spec(class) == ReplayErrorAction::DenyFailClosed,
{
}

/// FM-08 theorem: cross-origin forward headers are unconditionally rejected.
pub proof fn forward_header_never_cross_origin(header_name: Seq<u8>)
    ensures
        !admit_forward_header_spec(false, header_name),
{
}

} // verus!
