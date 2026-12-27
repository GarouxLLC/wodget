//! Panic-free little-endian binary wire codec for `fetch-boundary-checked` types.
//!
//! All indices, counts, and `usize` identifiers are encoded as little-endian `u32`
//! so the wire format is identical on `wasm32` (32-bit) and native 64-bit hosts.
//!
//! Primitive, grant, field, request, rule, plan, observation, owner, handle,
//! atom, command, and frame encoders/decoders delegate directly to the
//! Verus-verified `fetch_boundary_checked::{wire_core, wire_frame}` modules.

use fetch_boundary_checked::{
    authority::{Atom, Handle, Owner},
    dispatch::{Current, Field, FieldRule, Invocation, Lookup, Plan, Request},
    effect_plan::{Effect, Grant, Policy, Verdict},
    mediation::{Command, Frame, Observation},
    wire_core, wire_frame,
};

pub const ABI_VERSION: u32 = 1;

pub use fetch_boundary_checked::wire_core::{
    CREDENTIALS_NONE, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRAILING_BYTES, ERR_TRUNCATED,
    MAX_INPUT_BYTES, MAX_VEC_LEN, METHOD_NONE, OBS_CANCELLED, OBS_DELIVERED, OBS_DENIED,
    OBS_DISPATCH, OBS_DISPOSED, OBS_INCOMPLETE, OBS_OPENED, OBS_REPLACED, OBS_RETURNED, OBS_VALUE,
    ORIGIN_NONE, QUERY_OPT_ABSENT_PREFIX, QUERY_OPT_PRESENT_PREFIX, observation_tag,
    unissuable_local_plan,
};
pub use fetch_boundary_checked::wire_frame::{
    ATOM_CALLABLE, ATOM_DATA, CMD_AMBIENT, CMD_CALL, CMD_CANCEL, CMD_CAPTURE, CMD_DELIVER,
    CMD_DISPOSE, CMD_ENTER, CMD_ISSUE, CMD_REPLACE_GENERATION, CMD_RETURN, HANDLE_ACTOR_API,
    HANDLE_BROWSER_GLOBAL, HANDLE_EVALUATOR, HANDLE_NATIVE_FETCH, HANDLE_TRANSPORT, OWNER_ACTOR,
    OWNER_ADAPTER, OWNER_HOST,
};

pub const MAX_FRAMES: usize = MAX_VEC_LEN;

pub const CHANNEL_PATH: u8 = 0;
pub const CHANNEL_QUERY: u8 = 1;
pub const CHANNEL_HEADER: u8 = 2;

/// Canonical origin ID for same-origin requests (`location.origin`).
/// Approved third-party origins receive distinct deterministic IDs `>= 2`.
pub const ORIGIN_SAME: usize = 1;

pub const METHOD_GET: u8 = 0;
pub const METHOD_POST: u8 = 1;
pub const METHOD_PUT: u8 = 2;
pub const METHOD_PATCH: u8 = 3;
pub const METHOD_DELETE: u8 = 4;

pub const CREDENTIALS_OMIT: u8 = 0;
pub const CREDENTIALS_SAME_ORIGIN: u8 = 1;

// Broker-level error status codes (< 0).
pub const ERR_UNINITIALIZED: i32 = -1;
pub const ERR_BAD_INPUT_LEN: i32 = -2;
pub const ERR_REENTRANT: i32 = -7;

// Verdict codes for `broker_check_plan` (>= 0).
pub const VERDICT_ACCEPTED: i32 = 0;
pub const VERDICT_DENIED: i32 = 1;
pub const VERDICT_INCOMPLETE: i32 = 2;

// Effect tags.
pub const EFFECT_PURE: u8 = 0;
pub const EFFECT_INVOKE: u8 = 1;
pub const EFFECT_AMBIENT: u8 = 2;
pub const EFFECT_UNKNOWN: u8 = 3;

pub struct InitConfig {
    pub instance: usize,
    pub generation: usize,
    pub work_limit: usize,
    pub policy: Policy,
    pub plans: Vec<Plan>,
}

pub struct CheckPlanInput {
    pub limit: usize,
    pub effects: Vec<Effect>,
}

pub struct CheckDataInput {
    pub limit: usize,
    pub atoms: Vec<Atom>,
}

pub struct AdmitDispatchInput {
    pub call: Invocation,
    pub current: Current,
    pub lookup: Lookup,
    pub work_limit: usize,
    pub request: Request,
}

pub struct ExecuteTraceInput {
    pub limit: usize,
    pub frames: Vec<Frame>,
}

pub struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn finish(self) -> Result<(), i32> {
        wire_core::finish(self.pos, self.bytes.len())
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub fn read_u8(&mut self) -> Result<u8, i32> {
        let (v, next) = wire_core::read_u8(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_bool(&mut self) -> Result<bool, i32> {
        let (v, next) = wire_core::read_bool(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_u32(&mut self) -> Result<u32, i32> {
        let v = self.read_usize()?;
        u32::try_from(v).map_err(|_| ERR_LIMIT_EXCEEDED)
    }

    pub fn read_usize(&mut self) -> Result<usize, i32> {
        let (v, next) = wire_core::read_usize(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_count(&mut self, max: usize) -> Result<usize, i32> {
        let (v, next) = wire_core::read_count(self.bytes, self.pos, max)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_bytes(&mut self) -> Result<Vec<u8>, i32> {
        let (v, next) = wire_core::read_bytes(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_grant(&mut self) -> Result<Grant, i32> {
        let (v, next) = wire_core::read_grant(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_policy(&mut self) -> Result<Policy, i32> {
        let declared_len = self.read_count(MAX_VEC_LEN)?;
        let mut declared = Vec::with_capacity(declared_len.min(self.remaining() / 21));
        for _ in 0..declared_len {
            declared.push(self.read_grant()?);
        }
        let approved_len = self.read_count(MAX_VEC_LEN)?;
        let mut approved = Vec::with_capacity(approved_len.min(self.remaining() / 21));
        for _ in 0..approved_len {
            approved.push(self.read_grant()?);
        }
        Ok(Policy { declared, approved })
    }

    pub fn read_effect(&mut self) -> Result<Effect, i32> {
        match self.read_u8()? {
            EFFECT_PURE => Ok(Effect::Pure),
            EFFECT_INVOKE => Ok(Effect::Invoke {
                grant: self.read_grant()?,
                declared_slot: self.read_usize()?,
                approved_slot: self.read_usize()?,
            }),
            EFFECT_AMBIENT => Ok(Effect::Ambient),
            EFFECT_UNKNOWN => Ok(Effect::Unknown),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_owner(&mut self) -> Result<Owner, i32> {
        let (v, next) = wire_frame::read_owner(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_handle(&mut self) -> Result<Handle, i32> {
        let (v, next) = wire_frame::read_handle(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_atom(&mut self) -> Result<Atom, i32> {
        let (v, next) = wire_frame::read_atom(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_atoms(&mut self) -> Result<Vec<Atom>, i32> {
        let (v, next) = wire_frame::read_atoms(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_field_rule(&mut self) -> Result<FieldRule, i32> {
        let (v, next) = wire_core::read_rule(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_plan(&mut self) -> Result<Plan, i32> {
        let (v, next) = wire_core::read_plan(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_field(&mut self) -> Result<Field, i32> {
        let (v, next) = wire_core::read_field(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_request(&mut self) -> Result<Request, i32> {
        let (v, next) = wire_core::read_request(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_invocation(&mut self) -> Result<Invocation, i32> {
        let (v, next) = wire_core::read_invocation(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_command(&mut self) -> Result<Command, i32> {
        let (v, next) = wire_frame::read_command(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_frame(&mut self) -> Result<Frame, i32> {
        let (v, next) = wire_frame::read_frame(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }

    pub fn read_observation(&mut self) -> Result<Observation, i32> {
        let (v, next) = wire_core::read_observation(self.bytes, self.pos)?;
        self.pos = next;
        Ok(v)
    }
}

pub fn decode_init(bytes: &[u8]) -> Result<InitConfig, i32> {
    let mut dec = Decoder::new(bytes);
    let instance = dec.read_usize()?;
    let generation = dec.read_usize()?;
    let work_limit = dec.read_usize()?;
    let policy = dec.read_policy()?;
    let plans_len = dec.read_count(MAX_VEC_LEN)?;
    let mut plans = Vec::with_capacity(plans_len.min(dec.remaining() / 14));
    for _ in 0..plans_len {
        plans.push(dec.read_plan()?);
    }
    dec.finish()?;
    Ok(InitConfig {
        instance,
        generation,
        work_limit,
        policy,
        plans,
    })
}

pub fn decode_check_plan(bytes: &[u8]) -> Result<CheckPlanInput, i32> {
    let mut dec = Decoder::new(bytes);
    let limit = dec.read_usize()?;
    let effects_len = dec.read_count(MAX_VEC_LEN)?;
    let mut effects = Vec::with_capacity(effects_len.min(dec.remaining()));
    for _ in 0..effects_len {
        effects.push(dec.read_effect()?);
    }
    dec.finish()?;
    Ok(CheckPlanInput { limit, effects })
}

pub fn decode_frame(bytes: &[u8]) -> Result<Frame, i32> {
    wire_frame::decode_frame(bytes)
}

pub fn decode_check_data(bytes: &[u8]) -> Result<CheckDataInput, i32> {
    let mut dec = Decoder::new(bytes);
    let limit = dec.read_usize()?;
    let atoms = dec.read_atoms()?;
    dec.finish()?;
    Ok(CheckDataInput { limit, atoms })
}

pub fn decode_admit_dispatch(bytes: &[u8]) -> Result<AdmitDispatchInput, i32> {
    let mut dec = Decoder::new(bytes);
    let call = dec.read_invocation()?;
    let current = Current {
        instance: dec.read_usize()?,
        generation: dec.read_usize()?,
        alive: dec.read_bool()?,
    };
    let lookup = Lookup {
        declared_slot: dec.read_usize()?,
        approved_slot: dec.read_usize()?,
    };
    let work_limit = dec.read_usize()?;
    let request = dec.read_request()?;
    dec.finish()?;
    Ok(AdmitDispatchInput {
        call,
        current,
        lookup,
        work_limit,
        request,
    })
}

pub fn decode_execute_trace(bytes: &[u8]) -> Result<ExecuteTraceInput, i32> {
    let mut dec = Decoder::new(bytes);
    let limit = dec.read_usize()?;
    let frames_len = dec.read_count(MAX_FRAMES)?;
    let mut frames = Vec::with_capacity(frames_len.min(dec.remaining() / 2));
    for _ in 0..frames_len {
        frames.push(dec.read_frame()?);
    }
    dec.finish()?;
    Ok(ExecuteTraceInput { limit, frames })
}

pub fn decode_observation(bytes: &[u8]) -> Result<Observation, i32> {
    wire_core::decode_observation(bytes)
}

pub fn verdict_code(verdict: Verdict) -> i32 {
    match verdict {
        Verdict::Accepted => VERDICT_ACCEPTED,
        Verdict::Denied => VERDICT_DENIED,
        Verdict::Incomplete => VERDICT_INCOMPLETE,
    }
}

fn push_u32(out: &mut Vec<u8>, value: usize) -> Result<(), i32> {
    wire_core::write_usize(out, value)
}

fn push_count(out: &mut Vec<u8>, value: usize, max: usize) -> Result<(), i32> {
    if value > max {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    push_u32(out, value)
}

fn push_bool(out: &mut Vec<u8>, value: bool) {
    wire_core::write_bool(out, value);
}

fn with_rollback(
    out: &mut Vec<u8>,
    f: impl FnOnce(&mut Vec<u8>) -> Result<(), i32>,
) -> Result<(), i32> {
    let start_len = out.len();
    let res = f(out);
    if res.is_err() {
        out.truncate(start_len);
    }
    res
}

pub fn try_encode_grant(out: &mut Vec<u8>, g: Grant) -> Result<(), i32> {
    wire_core::write_grant(out, g)
}

pub fn encode_grant(out: &mut Vec<u8>, g: Grant) {
    try_encode_grant(out, g).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_policy(out: &mut Vec<u8>, policy: &Policy) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_count(out, policy.declared.len(), MAX_VEC_LEN)?;
        for &g in &policy.declared {
            try_encode_grant(out, g)?;
        }
        push_count(out, policy.approved.len(), MAX_VEC_LEN)?;
        for &g in &policy.approved {
            try_encode_grant(out, g)?;
        }
        Ok(())
    })
}

pub fn encode_policy(out: &mut Vec<u8>, policy: &Policy) {
    try_encode_policy(out, policy).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_effect(out: &mut Vec<u8>, effect: Effect) -> Result<(), i32> {
    with_rollback(out, |out| {
        match effect {
            Effect::Pure => wire_core::write_u8(out, EFFECT_PURE),
            Effect::Invoke {
                grant,
                declared_slot,
                approved_slot,
            } => {
                wire_core::write_u8(out, EFFECT_INVOKE);
                try_encode_grant(out, grant)?;
                push_u32(out, declared_slot)?;
                push_u32(out, approved_slot)?;
            }
            Effect::Ambient => wire_core::write_u8(out, EFFECT_AMBIENT),
            Effect::Unknown => wire_core::write_u8(out, EFFECT_UNKNOWN),
        }
        Ok(())
    })
}

pub fn encode_effect(out: &mut Vec<u8>, effect: Effect) {
    try_encode_effect(out, effect).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_owner(out: &mut Vec<u8>, owner: Owner) -> Result<(), i32> {
    wire_frame::write_owner(out, owner)
}

pub fn encode_owner(out: &mut Vec<u8>, owner: Owner) {
    try_encode_owner(out, owner).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_handle(out: &mut Vec<u8>, handle: Handle) -> Result<(), i32> {
    wire_frame::write_handle(out, handle)
}

pub fn encode_handle(out: &mut Vec<u8>, handle: Handle) {
    try_encode_handle(out, handle).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_atom(out: &mut Vec<u8>, atom: Atom) -> Result<(), i32> {
    wire_frame::write_atom(out, atom)
}

pub fn encode_atom(out: &mut Vec<u8>, atom: Atom) {
    try_encode_atom(out, atom).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_atoms(out: &mut Vec<u8>, atoms: &[Atom]) -> Result<(), i32> {
    wire_frame::write_atoms(out, atoms)
}

pub fn encode_atoms(out: &mut Vec<u8>, atoms: &[Atom]) {
    try_encode_atoms(out, atoms).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_field_rule(out: &mut Vec<u8>, rule: &FieldRule) -> Result<(), i32> {
    wire_core::write_rule(out, rule)
}

pub fn encode_field_rule(out: &mut Vec<u8>, rule: &FieldRule) {
    try_encode_field_rule(out, rule).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_plan(out: &mut Vec<u8>, plan: &Plan) -> Result<(), i32> {
    wire_core::write_plan(out, plan)
}

pub fn encode_plan(out: &mut Vec<u8>, plan: &Plan) {
    try_encode_plan(out, plan).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_field(out: &mut Vec<u8>, field: &Field) -> Result<(), i32> {
    wire_core::write_field(out, field)
}

pub fn encode_field(out: &mut Vec<u8>, field: &Field) {
    try_encode_field(out, field).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_request(out: &mut Vec<u8>, request: &Request) -> Result<(), i32> {
    wire_core::write_request(out, request)
}

pub fn encode_request(out: &mut Vec<u8>, request: &Request) {
    try_encode_request(out, request).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_invocation(out: &mut Vec<u8>, call: Invocation) -> Result<(), i32> {
    wire_core::write_invocation(out, call)
}

pub fn encode_invocation(out: &mut Vec<u8>, call: Invocation) {
    try_encode_invocation(out, call).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_command(out: &mut Vec<u8>, cmd: &Command) -> Result<(), i32> {
    wire_frame::write_command(out, cmd)
}

pub fn encode_command(out: &mut Vec<u8>, cmd: &Command) {
    try_encode_command(out, cmd).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_frame(out: &mut Vec<u8>, frame: &Frame) -> Result<(), i32> {
    wire_frame::write_frame(out, frame)
}

pub fn encode_frame(out: &mut Vec<u8>, frame: &Frame) {
    try_encode_frame(out, frame).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_init(
    instance: usize,
    generation: usize,
    work_limit: usize,
    policy: &Policy,
    plans: &[Plan],
) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_u32(&mut out, instance)?;
    push_u32(&mut out, generation)?;
    push_u32(&mut out, work_limit)?;
    try_encode_policy(&mut out, policy)?;
    push_count(&mut out, plans.len(), MAX_VEC_LEN)?;
    for plan in plans {
        try_encode_plan(&mut out, plan)?;
    }
    Ok(out)
}

pub fn encode_init(
    instance: usize,
    generation: usize,
    work_limit: usize,
    policy: &Policy,
    plans: &[Plan],
) -> Vec<u8> {
    try_encode_init(instance, generation, work_limit, policy, plans)
        .expect("fetch-broker wire u32 overflow")
}

pub fn try_encode_check_plan(limit: usize, effects: &[Effect]) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_u32(&mut out, limit)?;
    push_count(&mut out, effects.len(), MAX_VEC_LEN)?;
    for &effect in effects {
        try_encode_effect(&mut out, effect)?;
    }
    Ok(out)
}

pub fn encode_check_plan(limit: usize, effects: &[Effect]) -> Vec<u8> {
    try_encode_check_plan(limit, effects).expect("fetch-broker wire u32 overflow")
}

pub fn try_encode_check_data(limit: usize, atoms: &[Atom]) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_u32(&mut out, limit)?;
    try_encode_atoms(&mut out, atoms)?;
    Ok(out)
}

pub fn encode_check_data(limit: usize, atoms: &[Atom]) -> Vec<u8> {
    try_encode_check_data(limit, atoms).expect("fetch-broker wire u32 overflow")
}

pub fn try_encode_admit_dispatch(
    call: Invocation,
    current: Current,
    lookup: Lookup,
    work_limit: usize,
    request: &Request,
) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    try_encode_invocation(&mut out, call)?;
    push_u32(&mut out, current.instance)?;
    push_u32(&mut out, current.generation)?;
    push_bool(&mut out, current.alive);
    push_u32(&mut out, lookup.declared_slot)?;
    push_u32(&mut out, lookup.approved_slot)?;
    push_u32(&mut out, work_limit)?;
    try_encode_request(&mut out, request)?;
    Ok(out)
}

pub fn encode_admit_dispatch(
    call: Invocation,
    current: Current,
    lookup: Lookup,
    work_limit: usize,
    request: &Request,
) -> Vec<u8> {
    try_encode_admit_dispatch(call, current, lookup, work_limit, request)
        .expect("fetch-broker wire u32 overflow")
}

pub fn try_encode_execute_trace(limit: usize, frames: &[Frame]) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    push_u32(&mut out, limit)?;
    push_count(&mut out, frames.len(), MAX_FRAMES)?;
    for frame in frames {
        try_encode_frame(&mut out, frame)?;
    }
    Ok(out)
}

pub fn encode_execute_trace(limit: usize, frames: &[Frame]) -> Vec<u8> {
    try_encode_execute_trace(limit, frames).expect("fetch-broker wire u32 overflow")
}

pub fn try_encode_observation(out: &mut Vec<u8>, obs: Observation) -> Result<(), i32> {
    wire_core::write_observation(out, obs)
}

pub fn encode_observation(out: &mut Vec<u8>, obs: Observation) {
    try_encode_observation(out, obs).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_trace_report(
    out: &mut Vec<u8>,
    complete: bool,
    observations: &[Observation],
) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_bool(out, complete);
        push_u32(out, observations.len())?;
        for &obs in observations {
            try_encode_observation(out, obs)?;
        }
        Ok(())
    })
}

pub fn encode_trace_report(out: &mut Vec<u8>, complete: bool, observations: &[Observation]) {
    try_encode_trace_report(out, complete, observations).expect("fetch-broker wire u32 overflow");
}

/// Appends the canonical two-field broker `FieldRule` pair binding BOTH a
/// **required** query parameter's exact case-sensitive name
/// (`fixed: Some(param_name.as_bytes())`) and its bounded raw UTF-8 value
/// (`fixed: fixed_value`) on `CHANNEL_QUERY`, advancing `next_field_id` by 2.
///
/// Required query parameters (all neutral plans) MUST be present in both the
/// broker `Field` list (raw UTF-8 bytes, including `b""` for `?k=`) and the
/// serialized `URLSearchParams`; missing/`null` values MUST be rejected before
/// broker `Issue`. For optional Wire query parameters that may be omitted, use
/// [`push_optional_query_field_rules`] and [`push_optional_query_fields`].
pub fn push_query_field_rules(
    rules: &mut Vec<FieldRule>,
    next_field_id: &mut usize,
    param_name: &str,
    max_value_bytes: usize,
    fixed_value: Option<&[u8]>,
) {
    let name_bytes = param_name.as_bytes().to_vec();
    let name_len = name_bytes.len();
    rules.push(FieldRule {
        name: *next_field_id,
        channel: CHANNEL_QUERY,
        max_bytes: name_len,
        fixed: Some(name_bytes),
    });
    *next_field_id += 1;
    rules.push(FieldRule {
        name: *next_field_id,
        channel: CHANNEL_QUERY,
        max_bytes: max_value_bytes,
        fixed: fixed_value.map(<[u8]>::to_vec),
    });
    *next_field_id += 1;
}

/// Appends the canonical two-field broker `Field` pair binding BOTH a
/// **required** query parameter's exact name and its raw UTF-8 value (including
/// `b""` when present-empty `?k=`) on `CHANNEL_QUERY`, advancing
/// `next_field_id` by 2.
pub fn push_query_fields(
    fields: &mut Vec<Field>,
    next_field_id: &mut usize,
    param_name: &str,
    param_value: &[u8],
) {
    fields.push(Field {
        name: *next_field_id,
        channel: CHANNEL_QUERY,
        value: param_name.as_bytes().to_vec(),
    });
    *next_field_id += 1;
    fields.push(Field {
        name: *next_field_id,
        channel: CHANNEL_QUERY,
        value: param_value.to_vec(),
    });
    *next_field_id += 1;
}

/// Encodes an optional query parameter's presence-tagged broker value bytes
/// via the verified [`fetch_boundary_checked::wire_core::encode_opt_query`]:
/// - `None` (absent, omitted from `URLSearchParams`) -> `vec![b'-']` (`0x2D`)
/// - `Some(v)` (present, appended to `URLSearchParams`, including `Some(b"")`
///   for `?k=`) -> `[b'=', ...v]` (`0x3D` followed by raw UTF-8 value bytes)
pub fn encode_optional_query_value(value: Option<&[u8]>) -> Vec<u8> {
    wire_core::encode_opt_query(value)
}

/// Appends the canonical two-field broker `FieldRule` pair for an **optional**
/// presence-tagged query parameter on `CHANNEL_QUERY`, advancing
/// `next_field_id` by 2.
///
/// The value rule's `max_bytes` is `max_value_bytes.saturating_add(1)` to
/// account for the 1-byte printable-ASCII presence prefix (`b'-'` absent vs
/// `b'='` present).
pub fn push_optional_query_field_rules(
    rules: &mut Vec<FieldRule>,
    next_field_id: &mut usize,
    param_name: &str,
    max_value_bytes: usize,
) {
    push_query_field_rules(
        rules,
        next_field_id,
        param_name,
        max_value_bytes.saturating_add(1),
        None,
    );
}

/// Appends the canonical two-field broker `Field` pair for an **optional**
/// presence-tagged query parameter on `CHANNEL_QUERY`, advancing
/// `next_field_id` by 2.
///
/// Absent (`None`) sends `b"-"` (and MUST be omitted from `URLSearchParams`);
/// present (`Some(v)`, including `Some(b"")`) sends `[b'=', ...v]` (and MUST
/// be appended to `URLSearchParams`).
pub fn push_optional_query_fields(
    fields: &mut Vec<Field>,
    next_field_id: &mut usize,
    param_name: &str,
    param_value: Option<&[u8]>,
) {
    let encoded = encode_optional_query_value(param_value);
    push_query_fields(fields, next_field_id, param_name, &encoded);
}

/// Appends the canonical two-field broker `FieldRule` pair binding BOTH an HTTP
/// header's lowercase ASCII name (`fixed: Some(lowercase_name)`) and its value
/// (`fixed: fixed_value`) on `CHANNEL_HEADER`, advancing `next_field_id` by 2.
pub fn push_header_field_rules(
    rules: &mut Vec<FieldRule>,
    next_field_id: &mut usize,
    header_name: &str,
    max_value_bytes: usize,
    fixed_value: Option<&[u8]>,
) {
    let lower_name = header_name.to_ascii_lowercase().into_bytes();
    let name_len = lower_name.len();
    rules.push(FieldRule {
        name: *next_field_id,
        channel: CHANNEL_HEADER,
        max_bytes: name_len,
        fixed: Some(lower_name),
    });
    *next_field_id += 1;
    rules.push(FieldRule {
        name: *next_field_id,
        channel: CHANNEL_HEADER,
        max_bytes: max_value_bytes,
        fixed: fixed_value.map(<[u8]>::to_vec),
    });
    *next_field_id += 1;
}

/// Appends the canonical two-field broker `Field` pair binding BOTH an HTTP
/// header's lowercase ASCII name and its value on `CHANNEL_HEADER`, advancing
/// `next_field_id` by 2.
pub fn push_header_fields(
    fields: &mut Vec<Field>,
    next_field_id: &mut usize,
    header_name: &str,
    header_value: &[u8],
) {
    fields.push(Field {
        name: *next_field_id,
        channel: CHANNEL_HEADER,
        value: header_name.to_ascii_lowercase().into_bytes(),
    });
    *next_field_id += 1;
    fields.push(Field {
        name: *next_field_id,
        channel: CHANNEL_HEADER,
        value: header_value.to_vec(),
    });
    *next_field_id += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_u32_accepts_u32_max() {
        let mut out = Vec::new();
        assert_eq!(push_u32(&mut out, u32::MAX as usize), Ok(()));
        assert_eq!(out, u32::MAX.to_le_bytes());
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn push_u32_and_try_encoders_reject_overflow_without_saturating() {
        let overflow = (u32::MAX as usize) + 1;

        let mut out = vec![0xAA];
        assert_eq!(push_u32(&mut out, overflow), Err(ERR_LIMIT_EXCEEDED));
        assert_eq!(out, vec![0xAA], "failed push_u32 must not append bytes");

        let g = Grant {
            actor: overflow,
            capability: 0,
            binding: 0,
            export: 0,
            plan: 0,
            kind: 0,
        };
        assert_eq!(try_encode_grant(&mut out, g), Err(ERR_LIMIT_EXCEEDED));
        assert_eq!(
            out,
            vec![0xAA],
            "failed try_encode_grant must roll back out"
        );

        let empty_policy = Policy {
            declared: Vec::new(),
            approved: Vec::new(),
        };
        assert_eq!(
            try_encode_init(overflow, 0, 100, &empty_policy, &[]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(
            try_encode_check_plan(overflow, &[]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(
            try_encode_check_data(overflow, &[]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(
            try_encode_execute_trace(overflow, &[]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(
            try_encode_observation(&mut out, Observation::Value { slot: overflow }),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(out, vec![0xAA]);
        assert_eq!(
            try_encode_trace_report(&mut out, true, &[Observation::Value { slot: overflow }]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(out, vec![0xAA]);
    }
}
