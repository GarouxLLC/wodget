//! Independent normalized request policy and checked dispatch admission.
//! Converting URLs, headers and PN plans into these atoms remains F-A2/F-A3.
//! Identity atoms denote complete strings, never truncated hashes or prefixes.
//! FM-04 hardening lives here: channel-3 rejection, path delimiters, SSR
//! `query_only` admission, trust admission and credential-header non-override.
use crate::effect_plan::{check_grant, Grant, Policy};
use vstd::prelude::*;

verus! {

/// Untrusted provider/broker fields may only use channels 0=path, 1=query and
/// 2=header. Host credentials (channel 3) are injected by the host strictly
/// after an admitted `Issue`; they are never admissible as broker request fields.
pub const CHANNEL_MAX_UNTRUSTED: u8 = 2;

/// Trust levels for a broker session. Unknown values fail closed.
pub const TRUST_TRUSTED_HOST: u8 = 0;
pub const TRUST_CONFINED_WASM: u8 = 1;
pub const TRUST_CONFINED_ADAPTER: u8 = 2;

/// Rule order is canonical and includes the channel in the identity. Channel
/// 0=path, 1=query, 2=header. Encoding and host custody remain explicit runtime
/// premises; channel 3 (host credential) is rejected for every broker field.
pub struct FieldRule {
    pub name: usize,
    pub channel: u8,
    pub max_bytes: usize,
    pub fixed: Option<Vec<u8>>,
}
pub struct Field {
    pub name: usize,
    pub channel: u8,
    pub value: Vec<u8>,
}
pub struct Plan {
    pub origin: usize,
    /// GET=0, POST=1, PUT=2, PATCH=3, DELETE=4.
    pub method: u8,
    /// omit=0, same-origin=1.
    pub credentials: u8,
    pub request_bytes: usize,
    pub fields: Vec<FieldRule>,
}
pub struct Request {
    pub origin: usize,
    pub method: u8,
    pub credentials: u8,
    pub fields: Vec<Field>,
    pub has_body: bool,
    pub body: Vec<u8>,
}

pub open spec fn bytes_equal(left: &Vec<u8>, right: &Vec<u8>) -> bool { left@ == right@ }

/// Bytes a single path segment may never contain: ASCII space, `/`, `\`, `%`,
/// `?` and `#` (segment, escape, query and fragment delimiters).
pub open spec fn path_delimiter(b: u8) -> bool {
    b == 32 || b == 47 || b == 92 || b == 37 || b == 63 || b == 35
}

/// A field cannot introduce a delimiter/control byte. This is a deliberately
/// weaker overapproximation of the browser's Unicode and header validation;
/// UTF-8 decoding and URL construction are not claimed verified by this model.
/// Only untrusted channels 0..=2 are admissible.
pub open spec fn field_bytes(channel: u8, bytes: Seq<u8>) -> bool {
    channel <= CHANNEL_MAX_UNTRUSTED && (channel != 0 || bytes.len() > 0)
    && (forall|i: int| 0 <= i < bytes.len() ==> {
        let b = #[trigger] bytes[i];
        b >= 32 && b != 127 && (channel != 0 || !path_delimiter(b))
    })
    && (channel != 0 || (bytes != seq![46u8] && bytes != seq![46u8, 46u8]))
}

pub open spec fn field_allowed(rule: &FieldRule, field: &Field) -> bool {
    field.name == rule.name && field.channel == rule.channel
    && field.value@.len() <= rule.max_bytes
    && field_bytes(field.channel, field.value@)
    && match &rule.fixed { None => true, Some(value) => value@ == field.value@ }
}

pub open spec fn field_size(fields: Seq<Field>) -> nat
    decreases fields.len(),
{
    if fields.len() == 0 { 0 }
    else { field_size(fields.drop_last()) + fields.last().value@.len() }
}

/// No executable admission Boolean occurs in this policy. The complete field
/// list must match: extra, missing or reordered identities reject.
pub open spec fn request_allowed(plan: &Plan, request: &Request) -> bool {
    plan.method <= 4 && plan.credentials <= 1
    && request.origin == plan.origin && request.method == plan.method
    && request.credentials == plan.credentials
    && request.fields@.len() == plan.fields@.len()
    && (forall|i: int| 0 <= i < plan.fields@.len() ==>
        field_allowed(&#[trigger] plan.fields@[i], &request.fields@[i]))
    && (request.has_body || request.body@.len() == 0)
    && (plan.method != 0 || !request.has_body)
    && field_size(request.fields@) + request.body@.len() <= plan.request_bytes
}

fn equal_bytes(left: &Vec<u8>, right: &Vec<u8>) -> (equal: bool)
    ensures equal == bytes_equal(left, right),
{
    if left.len() != right.len() { return false; }
    let mut i = 0;
    while i < left.len()
        invariant left.len() == right.len(), i <= left.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] left@[j] == right@[j],
        decreases left.len() - i,
    {
        if left[i] != right[i] { return false; }
        i += 1;
    }
    proof { assert(left@ =~= right@); }
    true
}

fn check_field(rule: &FieldRule, field: &Field) -> (ok: bool)
    ensures ok ==> field_allowed(rule, field),
{
    if field.name != rule.name || field.channel != rule.channel
        || field.channel > CHANNEL_MAX_UNTRUSTED
        || field.value.len() > rule.max_bytes { return false; }
    let value = &field.value;
    if field.channel == 0 && (value.is_empty()
        || value.len() == 1 && value[0] == 46
        || value.len() == 2 && value[0] == 46 && value[1] == 46) { return false; }
    let mut i = 0;
    while i < value.len()
        invariant i <= value.len(),
            forall|j: int| 0 <= j < i ==> {
                let b = #[trigger] value@[j];
                b >= 32 && b != 127 && (field.channel != 0 || !path_delimiter(b))
            },
        decreases value.len() - i,
    {
        let b = value[i];
        if b < 32 || b == 127 { return false; }
        if field.channel == 0 && (b == 32 || b == 47 || b == 92 || b == 37) { return false; }
        if field.channel == 0 && (b == 63 || b == 35) { return false; }
        i += 1;
    }
    match &rule.fixed { None => true, Some(bytes) => equal_bytes(bytes, value) }
}

pub fn check_request(plan: &Plan, request: &Request, work_limit: usize) -> (ok: bool)
    ensures ok ==> request_allowed(plan, request),
{
    if plan.method > 4 || plan.credentials > 1 || request.origin != plan.origin
        || request.method != plan.method || request.credentials != plan.credentials
        || request.fields.len() != plan.fields.len()
        || request.fields.len() > work_limit || request.body.len() > plan.request_bytes
        || !request.has_body && !request.body.is_empty()
        || plan.method == 0 && request.has_body { return false; }
    let mut left = plan.request_bytes - request.body.len();
    let mut work = work_limit - request.fields.len();
    let mut i = 0;
    while i < request.fields.len()
        invariant i <= request.fields.len(), request.fields.len() == plan.fields.len(),
            field_size(request.fields@.take(i as int)) + request.body@.len() + left == plan.request_bytes,
            forall|j: int| 0 <= j < i ==> field_allowed(&#[trigger] plan.fields@[j], &request.fields@[j]),
        decreases request.fields.len() - i,
    {
        let field = &request.fields[i];
        // Byte validation and fixed comparison are both charged, without
        // multiplying untrusted sizes or risking arithmetic overflow.
        if field.value.len() > left || field.value.len() > work / 2 { return false; }
        work -= field.value.len(); work -= field.value.len();
        if !check_field(&plan.fields[i], field) { return false; }
        left -= field.value.len();
        proof {
            let prefix = request.fields@.take(i as int + 1);
            assert(prefix.drop_last() =~= request.fields@.take(i as int));
            assert(prefix.last() == request.fields@[i as int]);
        }
        i += 1;
    }
    proof { assert(request.fields@.take(request.fields.len() as int) =~= request.fields@); }
    true
}

/// Invocation association captured by the trusted reference machine, never
/// created from an adapter-supplied authorization flag.
#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct Invocation {
    pub grant: Grant,
    pub instance: usize,
    pub generation: usize,
    pub invocation: usize,
    pub created_step: usize,
    pub live: bool,
    pub issued: bool,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct Current { pub instance: usize, pub generation: usize, pub alive: bool }
#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct Lookup { pub declared_slot: usize, pub approved_slot: usize }

pub open spec fn dispatch_allowed(policy: &Policy, call: Invocation,
    current_instance: usize, current_generation: usize, alive: bool,
    plan: &Plan, request: &Request) -> bool
{
    crate::effect_plan::permitted(policy, call.grant) && call.live && !call.issued && alive
    && call.instance == current_instance && call.generation == current_generation
    && request_allowed(plan, request)
}

/// This is a decision of the executable reference model, not a network call.
/// It rechecks the actual grant and current lifetime at dispatch, even if call
/// admission already checked them. The machine separately selects the immutable
/// plan at call.grant.plan and checks the caller's owned transport handle.
pub fn admit_dispatch(policy: &Policy, call: Invocation, current: Current,
    plan: &Plan, request: &Request, lookup: Lookup,
    work_limit: usize) -> (ok: bool)
    ensures ok ==> dispatch_allowed(policy, call, current.instance, current.generation, current.alive, plan, request),
{
    if !current.alive || !call.live || call.issued || call.instance != current.instance
        || call.generation != current.generation { return false; }
    check_grant(policy, call.grant, lookup.declared_slot, lookup.approved_slot)
        && check_request(plan, request, work_limit)
}

/// SSR `query_only` mode admits only query (kind 0) grants.
pub open spec fn mode_allowed(query_only: bool, call: Invocation) -> bool {
    !query_only || call.grant.kind == 0
}

/// `admit_dispatch` plus the SSR mode restriction. With `query_only == false`
/// this admits exactly what `admit_dispatch` admits.
#[allow(clippy::too_many_arguments)]
pub fn admit_dispatch_with_mode(policy: &Policy, call: Invocation, current: Current,
    plan: &Plan, request: &Request, lookup: Lookup,
    work_limit: usize, query_only: bool) -> (ok: bool)
    ensures ok ==> dispatch_allowed(policy, call, current.instance, current.generation, current.alive, plan, request)
            && mode_allowed(query_only, call),
{
    if query_only && call.grant.kind != 0 { return false; }
    admit_dispatch(policy, call, current, plan, request, lookup, work_limit)
}

/// Header field channel (untrusted broker request headers).
pub const CHANNEL_HEADER: u8 = 2;

/// FM-04 credential-header non-override: no untrusted header rule of `plan`
/// names a host credential header. Host credentials are injected by the host
/// strictly after an admitted `Issue` (channel 3); this predicate states that
/// a plan cannot even declare a broker-supplied header with a credential name,
/// so a broker field can never override or shadow a host credential.
pub open spec fn credential_headers_disjoint(plan: &Plan, credential_header_names: &Vec<usize>) -> bool {
    forall|i: int, j: int| 0 <= i < plan.fields@.len() && 0 <= j < credential_header_names@.len()
        && (#[trigger] plan.fields@[i]).channel == CHANNEL_HEADER
        ==> plan.fields@[i].name != #[trigger] credential_header_names@[j]
}

/// Executable check of `credential_headers_disjoint`; exact in both directions.
/// `O(fields * names)` comparisons over the immutable plan and name table.
pub fn check_credential_non_override(plan: &Plan, credential_header_names: &Vec<usize>) -> (ok: bool)
    ensures ok == credential_headers_disjoint(plan, credential_header_names),
{
    let mut i = 0;
    while i < plan.fields.len()
        invariant i <= plan.fields.len(),
            forall|a: int, b: int| 0 <= a < i && 0 <= b < credential_header_names@.len()
                && (#[trigger] plan.fields@[a]).channel == CHANNEL_HEADER
                ==> plan.fields@[a].name != #[trigger] credential_header_names@[b],
        decreases plan.fields.len() - i,
    {
        let rule = &plan.fields[i];
        let mut j = 0;
        while j < credential_header_names.len()
            invariant i < plan.fields.len(), j <= credential_header_names.len(),
                *rule == plan.fields@[i as int],
                forall|a: int, b: int| 0 <= a < i && 0 <= b < credential_header_names@.len()
                    && (#[trigger] plan.fields@[a]).channel == CHANNEL_HEADER
                    ==> plan.fields@[a].name != #[trigger] credential_header_names@[b],
                forall|b: int| 0 <= b < j && rule.channel == CHANNEL_HEADER
                    ==> rule.name != #[trigger] credential_header_names@[b],
            decreases credential_header_names.len() - j,
        {
            if rule.channel == CHANNEL_HEADER && rule.name == credential_header_names[j] {
                proof {
                    assert(plan.fields@[i as int].channel == CHANNEL_HEADER
                        && plan.fields@[i as int].name == credential_header_names@[j as int]);
                }
                return false;
            }
            j += 1;
        }
        proof {
            assert forall|a: int, b: int| 0 <= a < i + 1 && 0 <= b < credential_header_names@.len()
                && (#[trigger] plan.fields@[a]).channel == CHANNEL_HEADER
                implies plan.fields@[a].name != #[trigger] credential_header_names@[b] by {
                if a == i as int { assert(plan.fields@[a] == *rule); }
            }
        }
        i += 1;
    }
    true
}

/// Trust admission: only the three known trust levels are admitted, and a
/// WASM-mode session can never run at `TRUST_CONFINED_ADAPTER`.
pub open spec fn trust_admitted(trust: u8, wasm_mode: bool) -> bool {
    trust <= TRUST_CONFINED_ADAPTER && (!wasm_mode || trust != TRUST_CONFINED_ADAPTER)
}

pub fn check_trust_mode(trust: u8, wasm_mode: bool) -> (ok: bool)
    ensures ok == trust_admitted(trust, wasm_mode),
        ok && wasm_mode ==> trust != TRUST_CONFINED_ADAPTER,
        trust > TRUST_CONFINED_ADAPTER ==> !ok,
{
    if trust > TRUST_CONFINED_ADAPTER { return false; }
    if wasm_mode && trust == TRUST_CONFINED_ADAPTER { return false; }
    true
}

}
