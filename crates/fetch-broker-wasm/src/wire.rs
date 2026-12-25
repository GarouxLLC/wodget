//! Panic-free little-endian binary wire codec for `fetch-boundary-checked` types.
//!
//! All indices, counts, and `usize` identifiers are encoded as little-endian `u32`
//! so the wire format is identical on `wasm32` (32-bit) and native 64-bit hosts.

use fetch_boundary_checked::{
    authority::{Atom, Handle, Owner},
    dispatch::{Current, Field, FieldRule, Invocation, Lookup, Plan, Request},
    effect_plan::{Effect, Grant, Policy, Verdict},
    mediation::{Command, Frame, Observation},
};

pub const ABI_VERSION: u32 = 1;

pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
pub const MAX_VEC_LEN: usize = 4096;
pub const MAX_FRAMES: usize = 4096;

pub const CHANNEL_PATH: u8 = 0;
pub const CHANNEL_QUERY: u8 = 1;
pub const CHANNEL_HEADER: u8 = 2;

/// Printable-ASCII presence-tag prefix (`'-'`, `0x2D`) encoding an omitted
/// optional query parameter value on `CHANNEL_QUERY`.
///
/// `fetch_boundary_checked::dispatch::field_bytes` enforces `b >= 32 && b != 127`
/// on every broker field value byte, so optional query parameters use printable
/// ASCII prefixes (`b"-"` when absent vs `b"=" + utf8` when present, including
/// `b"="` for `?k=`) so absent and present-empty can never be conflated.
pub const QUERY_OPT_ABSENT_PREFIX: u8 = b'-';
/// Printable-ASCII presence-tag prefix (`'='`, `0x3D`) prepended to UTF-8 value
/// bytes for a present optional query parameter on `CHANNEL_QUERY`.
pub const QUERY_OPT_PRESENT_PREFIX: u8 = b'=';

/// Reserved origin sentinel for unapproved / local-only unissuable plans.
pub const ORIGIN_NONE: usize = 0;
/// Canonical origin ID for same-origin requests (`location.origin`).
/// Approved third-party origins receive distinct deterministic IDs `>= 2`.
pub const ORIGIN_SAME: usize = 1;

pub const METHOD_GET: u8 = 0;
pub const METHOD_POST: u8 = 1;
pub const METHOD_PUT: u8 = 2;
pub const METHOD_PATCH: u8 = 3;
pub const METHOD_DELETE: u8 = 4;
/// Uninhabited method sentinel (`> 4`) making a `Plan` mathematically unissuable.
pub const METHOD_NONE: u8 = 255;

pub const CREDENTIALS_OMIT: u8 = 0;
pub const CREDENTIALS_SAME_ORIGIN: u8 = 1;
/// Uninhabited credentials sentinel (`> 1`) paired with `METHOD_NONE` on local-only plans.
pub const CREDENTIALS_NONE: u8 = 255;

// Error status codes (< 0).
pub const ERR_UNINITIALIZED: i32 = -1;
pub const ERR_BAD_INPUT_LEN: i32 = -2;
pub const ERR_TRUNCATED: i32 = -3;
pub const ERR_INVALID_TAG: i32 = -4;
pub const ERR_TRAILING_BYTES: i32 = -5;
pub const ERR_LIMIT_EXCEEDED: i32 = -6;
pub const ERR_REENTRANT: i32 = -7;

// Verdict codes for `broker_check_plan` (>= 0).
pub const VERDICT_ACCEPTED: i32 = 0;
pub const VERDICT_DENIED: i32 = 1;
pub const VERDICT_INCOMPLETE: i32 = 2;

// Observation tag codes for `broker_step` (>= 0).
pub const OBS_DENIED: u8 = 0;
pub const OBS_INCOMPLETE: u8 = 1;
pub const OBS_VALUE: u8 = 2;
pub const OBS_OPENED: u8 = 3;
pub const OBS_DISPATCH: u8 = 4;
pub const OBS_RETURNED: u8 = 5;
pub const OBS_DELIVERED: u8 = 6;
pub const OBS_CANCELLED: u8 = 7;
pub const OBS_DISPOSED: u8 = 8;
pub const OBS_REPLACED: u8 = 9;

// Effect tags.
pub const EFFECT_PURE: u8 = 0;
pub const EFFECT_INVOKE: u8 = 1;
pub const EFFECT_AMBIENT: u8 = 2;
pub const EFFECT_UNKNOWN: u8 = 3;

// Owner tags.
pub const OWNER_HOST: u8 = 0;
pub const OWNER_ACTOR: u8 = 1;
pub const OWNER_ADAPTER: u8 = 2;

// Handle tags.
pub const HANDLE_ACTOR_API: u8 = 0;
pub const HANDLE_TRANSPORT: u8 = 1;
pub const HANDLE_NATIVE_FETCH: u8 = 2;
pub const HANDLE_BROWSER_GLOBAL: u8 = 3;
pub const HANDLE_EVALUATOR: u8 = 4;

// Atom tags.
pub const ATOM_DATA: u8 = 0;
pub const ATOM_CALLABLE: u8 = 1;

// Command tags.
pub const CMD_ENTER: u8 = 0;
pub const CMD_CALL: u8 = 1;
pub const CMD_ISSUE: u8 = 2;
pub const CMD_RETURN: u8 = 3;
pub const CMD_DELIVER: u8 = 4;
pub const CMD_CAPTURE: u8 = 5;
pub const CMD_CANCEL: u8 = 6;
pub const CMD_DISPOSE: u8 = 7;
pub const CMD_REPLACE_GENERATION: u8 = 8;
pub const CMD_AMBIENT: u8 = 9;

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
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(ERR_TRAILING_BYTES)
        }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub fn read_u8(&mut self) -> Result<u8, i32> {
        let Some(&b) = self.bytes.get(self.pos) else {
            return Err(ERR_TRUNCATED);
        };
        self.pos += 1;
        Ok(b)
    }

    pub fn read_bool(&mut self) -> Result<bool, i32> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_u32(&mut self) -> Result<u32, i32> {
        let end = self.pos.checked_add(4).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        let arr: [u8; 4] = slice.try_into().map_err(|_| ERR_TRUNCATED)?;
        self.pos = end;
        Ok(u32::from_le_bytes(arr))
    }

    pub fn read_usize(&mut self) -> Result<usize, i32> {
        let v = self.read_u32()?;
        usize::try_from(v).map_err(|_| ERR_LIMIT_EXCEEDED)
    }

    pub fn read_count(&mut self, max: usize) -> Result<usize, i32> {
        let count = self.read_usize()?;
        if count > max {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        Ok(count)
    }

    pub fn read_bytes(&mut self) -> Result<Vec<u8>, i32> {
        let len = self.read_usize()?;
        if len > self.remaining() {
            return Err(ERR_TRUNCATED);
        }
        if len > MAX_INPUT_BYTES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        let end = self.pos.checked_add(len).ok_or(ERR_TRUNCATED)?;
        let slice = self.bytes.get(self.pos..end).ok_or(ERR_TRUNCATED)?;
        self.pos = end;
        Ok(slice.to_vec())
    }

    pub fn read_grant(&mut self) -> Result<Grant, i32> {
        Ok(Grant {
            actor: self.read_usize()?,
            capability: self.read_usize()?,
            binding: self.read_usize()?,
            export: self.read_usize()?,
            plan: self.read_usize()?,
            kind: self.read_u8()?,
        })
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
        match self.read_u8()? {
            OWNER_HOST => Ok(Owner::Host),
            OWNER_ACTOR => Ok(Owner::Actor {
                actor: self.read_usize()?,
                instance: self.read_usize()?,
                generation: self.read_usize()?,
            }),
            OWNER_ADAPTER => Ok(Owner::Adapter {
                grant: self.read_grant()?,
                instance: self.read_usize()?,
                generation: self.read_usize()?,
                invocation: self.read_usize()?,
            }),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_handle(&mut self) -> Result<Handle, i32> {
        match self.read_u8()? {
            HANDLE_ACTOR_API => Ok(Handle::ActorApi {
                actor: self.read_usize()?,
                instance: self.read_usize()?,
                generation: self.read_usize()?,
            }),
            HANDLE_TRANSPORT => Ok(Handle::Transport {
                grant: self.read_grant()?,
                instance: self.read_usize()?,
                generation: self.read_usize()?,
                invocation: self.read_usize()?,
            }),
            HANDLE_NATIVE_FETCH => Ok(Handle::NativeFetch),
            HANDLE_BROWSER_GLOBAL => Ok(Handle::BrowserGlobal),
            HANDLE_EVALUATOR => Ok(Handle::Evaluator),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_atom(&mut self) -> Result<Atom, i32> {
        match self.read_u8()? {
            ATOM_DATA => Ok(Atom::Data),
            ATOM_CALLABLE => Ok(Atom::Callable(self.read_handle()?)),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_atoms(&mut self) -> Result<Vec<Atom>, i32> {
        let len = self.read_count(MAX_VEC_LEN)?;
        let mut atoms = Vec::with_capacity(len.min(self.remaining()));
        for _ in 0..len {
            atoms.push(self.read_atom()?);
        }
        Ok(atoms)
    }

    pub fn read_field_rule(&mut self) -> Result<FieldRule, i32> {
        let name = self.read_usize()?;
        let channel = self.read_u8()?;
        let max_bytes = self.read_usize()?;
        let fixed = if self.read_bool()? {
            Some(self.read_bytes()?)
        } else {
            None
        };
        Ok(FieldRule {
            name,
            channel,
            max_bytes,
            fixed,
        })
    }

    pub fn read_plan(&mut self) -> Result<Plan, i32> {
        let origin = self.read_usize()?;
        let method = self.read_u8()?;
        let credentials = self.read_u8()?;
        let request_bytes = self.read_usize()?;
        let fields_len = self.read_count(MAX_VEC_LEN)?;
        let mut fields = Vec::with_capacity(fields_len.min(self.remaining() / 10));
        for _ in 0..fields_len {
            fields.push(self.read_field_rule()?);
        }
        Ok(Plan {
            origin,
            method,
            credentials,
            request_bytes,
            fields,
        })
    }

    pub fn read_field(&mut self) -> Result<Field, i32> {
        let name = self.read_usize()?;
        let channel = self.read_u8()?;
        let value = self.read_bytes()?;
        Ok(Field {
            name,
            channel,
            value,
        })
    }

    pub fn read_request(&mut self) -> Result<Request, i32> {
        let origin = self.read_usize()?;
        let method = self.read_u8()?;
        let credentials = self.read_u8()?;
        let fields_len = self.read_count(MAX_VEC_LEN)?;
        let mut fields = Vec::with_capacity(fields_len.min(self.remaining() / 9));
        for _ in 0..fields_len {
            fields.push(self.read_field()?);
        }
        let has_body = self.read_bool()?;
        let body = self.read_bytes()?;
        Ok(Request {
            origin,
            method,
            credentials,
            fields,
            has_body,
            body,
        })
    }

    pub fn read_invocation(&mut self) -> Result<Invocation, i32> {
        Ok(Invocation {
            grant: self.read_grant()?,
            instance: self.read_usize()?,
            generation: self.read_usize()?,
            invocation: self.read_usize()?,
            created_step: self.read_usize()?,
            live: self.read_bool()?,
            issued: self.read_bool()?,
        })
    }

    pub fn read_command(&mut self) -> Result<Command, i32> {
        match self.read_u8()? {
            CMD_ENTER => Ok(Command::Enter),
            CMD_CALL => Ok(Command::Call {
                api: self.read_usize()?,
                grant: self.read_grant()?,
                declared_slot: self.read_usize()?,
                approved_slot: self.read_usize()?,
                arguments: self.read_atoms()?,
            }),
            CMD_ISSUE => Ok(Command::Issue {
                handle: self.read_usize()?,
                invocation: self.read_usize()?,
                declared_slot: self.read_usize()?,
                approved_slot: self.read_usize()?,
                request: self.read_request()?,
            }),
            CMD_RETURN => Ok(Command::Return {
                invocation: self.read_usize()?,
                value: self.read_atoms()?,
            }),
            CMD_DELIVER => Ok(Command::Deliver {
                invocation: self.read_usize()?,
                value: self.read_atoms()?,
            }),
            CMD_CAPTURE => {
                let len = self.read_count(MAX_VEC_LEN)?;
                let mut sources = Vec::with_capacity(len.min(self.remaining() / 4));
                for _ in 0..len {
                    sources.push(self.read_usize()?);
                }
                Ok(Command::Capture { sources })
            }
            CMD_CANCEL => Ok(Command::Cancel {
                invocation: self.read_usize()?,
            }),
            CMD_DISPOSE => Ok(Command::Dispose),
            CMD_REPLACE_GENERATION => Ok(Command::ReplaceGeneration),
            CMD_AMBIENT => Ok(Command::Ambient),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    pub fn read_frame(&mut self) -> Result<Frame, i32> {
        let caller = self.read_owner()?;
        let command = self.read_command()?;
        Ok(Frame { caller, command })
    }

    pub fn read_observation(&mut self) -> Result<Observation, i32> {
        match self.read_u8()? {
            OBS_DENIED => Ok(Observation::Denied),
            OBS_INCOMPLETE => Ok(Observation::Incomplete),
            OBS_VALUE => Ok(Observation::Value {
                slot: self.read_usize()?,
            }),
            OBS_OPENED => Ok(Observation::Opened {
                call: self.read_invocation()?,
                slot: self.read_usize()?,
            }),
            OBS_DISPATCH => Ok(Observation::Dispatch {
                call: self.read_invocation()?,
                instance: self.read_usize()?,
                generation: self.read_usize()?,
                alive: self.read_bool()?,
            }),
            OBS_RETURNED => Ok(Observation::Returned {
                invocation: self.read_usize()?,
            }),
            OBS_DELIVERED => Ok(Observation::Delivered {
                invocation: self.read_usize()?,
            }),
            OBS_CANCELLED => Ok(Observation::Cancelled {
                invocation: self.read_usize()?,
            }),
            OBS_DISPOSED => Ok(Observation::Disposed),
            OBS_REPLACED => Ok(Observation::Replaced),
            _ => Err(ERR_INVALID_TAG),
        }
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
    let mut dec = Decoder::new(bytes);
    let frame = dec.read_frame()?;
    dec.finish()?;
    Ok(frame)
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
    let mut dec = Decoder::new(bytes);
    let obs = dec.read_observation()?;
    dec.finish()?;
    Ok(obs)
}

pub fn verdict_code(verdict: Verdict) -> i32 {
    match verdict {
        Verdict::Accepted => VERDICT_ACCEPTED,
        Verdict::Denied => VERDICT_DENIED,
        Verdict::Incomplete => VERDICT_INCOMPLETE,
    }
}

pub fn observation_tag(obs: Observation) -> u8 {
    match obs {
        Observation::Denied => OBS_DENIED,
        Observation::Incomplete => OBS_INCOMPLETE,
        Observation::Value { .. } => OBS_VALUE,
        Observation::Opened { .. } => OBS_OPENED,
        Observation::Dispatch { .. } => OBS_DISPATCH,
        Observation::Returned { .. } => OBS_RETURNED,
        Observation::Delivered { .. } => OBS_DELIVERED,
        Observation::Cancelled { .. } => OBS_CANCELLED,
        Observation::Disposed => OBS_DISPOSED,
        Observation::Replaced => OBS_REPLACED,
    }
}

fn push_u32(out: &mut Vec<u8>, value: usize) -> Result<(), i32> {
    let v = u32::try_from(value).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    out.extend_from_slice(&v.to_le_bytes());
    Ok(())
}

fn push_bool(out: &mut Vec<u8>, value: bool) {
    out.push(u8::from(value));
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), i32> {
    push_u32(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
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
    with_rollback(out, |out| {
        push_u32(out, g.actor)?;
        push_u32(out, g.capability)?;
        push_u32(out, g.binding)?;
        push_u32(out, g.export)?;
        push_u32(out, g.plan)?;
        out.push(g.kind);
        Ok(())
    })
}

pub fn encode_grant(out: &mut Vec<u8>, g: Grant) {
    try_encode_grant(out, g).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_policy(out: &mut Vec<u8>, policy: &Policy) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_u32(out, policy.declared.len())?;
        for &g in &policy.declared {
            try_encode_grant(out, g)?;
        }
        push_u32(out, policy.approved.len())?;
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
            Effect::Pure => out.push(EFFECT_PURE),
            Effect::Invoke {
                grant,
                declared_slot,
                approved_slot,
            } => {
                out.push(EFFECT_INVOKE);
                try_encode_grant(out, grant)?;
                push_u32(out, declared_slot)?;
                push_u32(out, approved_slot)?;
            }
            Effect::Ambient => out.push(EFFECT_AMBIENT),
            Effect::Unknown => out.push(EFFECT_UNKNOWN),
        }
        Ok(())
    })
}

pub fn encode_effect(out: &mut Vec<u8>, effect: Effect) {
    try_encode_effect(out, effect).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_owner(out: &mut Vec<u8>, owner: Owner) -> Result<(), i32> {
    with_rollback(out, |out| {
        match owner {
            Owner::Host => out.push(OWNER_HOST),
            Owner::Actor {
                actor,
                instance,
                generation,
            } => {
                out.push(OWNER_ACTOR);
                push_u32(out, actor)?;
                push_u32(out, instance)?;
                push_u32(out, generation)?;
            }
            Owner::Adapter {
                grant,
                instance,
                generation,
                invocation,
            } => {
                out.push(OWNER_ADAPTER);
                try_encode_grant(out, grant)?;
                push_u32(out, instance)?;
                push_u32(out, generation)?;
                push_u32(out, invocation)?;
            }
        }
        Ok(())
    })
}

pub fn encode_owner(out: &mut Vec<u8>, owner: Owner) {
    try_encode_owner(out, owner).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_handle(out: &mut Vec<u8>, handle: Handle) -> Result<(), i32> {
    with_rollback(out, |out| {
        match handle {
            Handle::ActorApi {
                actor,
                instance,
                generation,
            } => {
                out.push(HANDLE_ACTOR_API);
                push_u32(out, actor)?;
                push_u32(out, instance)?;
                push_u32(out, generation)?;
            }
            Handle::Transport {
                grant,
                instance,
                generation,
                invocation,
            } => {
                out.push(HANDLE_TRANSPORT);
                try_encode_grant(out, grant)?;
                push_u32(out, instance)?;
                push_u32(out, generation)?;
                push_u32(out, invocation)?;
            }
            Handle::NativeFetch => out.push(HANDLE_NATIVE_FETCH),
            Handle::BrowserGlobal => out.push(HANDLE_BROWSER_GLOBAL),
            Handle::Evaluator => out.push(HANDLE_EVALUATOR),
        }
        Ok(())
    })
}

pub fn encode_handle(out: &mut Vec<u8>, handle: Handle) {
    try_encode_handle(out, handle).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_atom(out: &mut Vec<u8>, atom: Atom) -> Result<(), i32> {
    with_rollback(out, |out| {
        match atom {
            Atom::Data => out.push(ATOM_DATA),
            Atom::Callable(handle) => {
                out.push(ATOM_CALLABLE);
                try_encode_handle(out, handle)?;
            }
        }
        Ok(())
    })
}

pub fn encode_atom(out: &mut Vec<u8>, atom: Atom) {
    try_encode_atom(out, atom).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_atoms(out: &mut Vec<u8>, atoms: &[Atom]) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_u32(out, atoms.len())?;
        for &atom in atoms {
            try_encode_atom(out, atom)?;
        }
        Ok(())
    })
}

pub fn encode_atoms(out: &mut Vec<u8>, atoms: &[Atom]) {
    try_encode_atoms(out, atoms).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_field_rule(out: &mut Vec<u8>, rule: &FieldRule) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_u32(out, rule.name)?;
        out.push(rule.channel);
        push_u32(out, rule.max_bytes)?;
        match &rule.fixed {
            None => push_bool(out, false),
            Some(bytes) => {
                push_bool(out, true);
                push_bytes(out, bytes)?;
            }
        }
        Ok(())
    })
}

pub fn encode_field_rule(out: &mut Vec<u8>, rule: &FieldRule) {
    try_encode_field_rule(out, rule).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_plan(out: &mut Vec<u8>, plan: &Plan) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_u32(out, plan.origin)?;
        out.push(plan.method);
        out.push(plan.credentials);
        push_u32(out, plan.request_bytes)?;
        push_u32(out, plan.fields.len())?;
        for rule in &plan.fields {
            try_encode_field_rule(out, rule)?;
        }
        Ok(())
    })
}

pub fn encode_plan(out: &mut Vec<u8>, plan: &Plan) {
    try_encode_plan(out, plan).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_field(out: &mut Vec<u8>, field: &Field) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_u32(out, field.name)?;
        out.push(field.channel);
        push_bytes(out, &field.value)?;
        Ok(())
    })
}

pub fn encode_field(out: &mut Vec<u8>, field: &Field) {
    try_encode_field(out, field).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_request(out: &mut Vec<u8>, request: &Request) -> Result<(), i32> {
    with_rollback(out, |out| {
        push_u32(out, request.origin)?;
        out.push(request.method);
        out.push(request.credentials);
        push_u32(out, request.fields.len())?;
        for field in &request.fields {
            try_encode_field(out, field)?;
        }
        push_bool(out, request.has_body);
        push_bytes(out, &request.body)?;
        Ok(())
    })
}

pub fn encode_request(out: &mut Vec<u8>, request: &Request) {
    try_encode_request(out, request).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_invocation(out: &mut Vec<u8>, call: Invocation) -> Result<(), i32> {
    with_rollback(out, |out| {
        try_encode_grant(out, call.grant)?;
        push_u32(out, call.instance)?;
        push_u32(out, call.generation)?;
        push_u32(out, call.invocation)?;
        push_u32(out, call.created_step)?;
        push_bool(out, call.live);
        push_bool(out, call.issued);
        Ok(())
    })
}

pub fn encode_invocation(out: &mut Vec<u8>, call: Invocation) {
    try_encode_invocation(out, call).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_command(out: &mut Vec<u8>, cmd: &Command) -> Result<(), i32> {
    with_rollback(out, |out| {
        match cmd {
            Command::Enter => out.push(CMD_ENTER),
            Command::Call {
                api,
                grant,
                declared_slot,
                approved_slot,
                arguments,
            } => {
                out.push(CMD_CALL);
                push_u32(out, *api)?;
                try_encode_grant(out, *grant)?;
                push_u32(out, *declared_slot)?;
                push_u32(out, *approved_slot)?;
                try_encode_atoms(out, arguments)?;
            }
            Command::Issue {
                handle,
                invocation,
                declared_slot,
                approved_slot,
                request,
            } => {
                out.push(CMD_ISSUE);
                push_u32(out, *handle)?;
                push_u32(out, *invocation)?;
                push_u32(out, *declared_slot)?;
                push_u32(out, *approved_slot)?;
                try_encode_request(out, request)?;
            }
            Command::Return { invocation, value } => {
                out.push(CMD_RETURN);
                push_u32(out, *invocation)?;
                try_encode_atoms(out, value)?;
            }
            Command::Deliver { invocation, value } => {
                out.push(CMD_DELIVER);
                push_u32(out, *invocation)?;
                try_encode_atoms(out, value)?;
            }
            Command::Capture { sources } => {
                out.push(CMD_CAPTURE);
                push_u32(out, sources.len())?;
                for &s in sources {
                    push_u32(out, s)?;
                }
            }
            Command::Cancel { invocation } => {
                out.push(CMD_CANCEL);
                push_u32(out, *invocation)?;
            }
            Command::Dispose => out.push(CMD_DISPOSE),
            Command::ReplaceGeneration => out.push(CMD_REPLACE_GENERATION),
            Command::Ambient => out.push(CMD_AMBIENT),
        }
        Ok(())
    })
}

pub fn encode_command(out: &mut Vec<u8>, cmd: &Command) {
    try_encode_command(out, cmd).expect("fetch-broker wire u32 overflow");
}

pub fn try_encode_frame(out: &mut Vec<u8>, frame: &Frame) -> Result<(), i32> {
    with_rollback(out, |out| {
        try_encode_owner(out, frame.caller)?;
        try_encode_command(out, &frame.command)?;
        Ok(())
    })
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
    push_u32(&mut out, plans.len())?;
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
    push_u32(&mut out, effects.len())?;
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
    push_u32(&mut out, frames.len())?;
    for frame in frames {
        try_encode_frame(&mut out, frame)?;
    }
    Ok(out)
}

pub fn encode_execute_trace(limit: usize, frames: &[Frame]) -> Vec<u8> {
    try_encode_execute_trace(limit, frames).expect("fetch-broker wire u32 overflow")
}

pub fn try_encode_observation(out: &mut Vec<u8>, obs: Observation) -> Result<(), i32> {
    with_rollback(out, |out| {
        out.push(observation_tag(obs));
        match obs {
            Observation::Denied
            | Observation::Incomplete
            | Observation::Disposed
            | Observation::Replaced => {}
            Observation::Value { slot } => push_u32(out, slot)?,
            Observation::Opened { call, slot } => {
                try_encode_invocation(out, call)?;
                push_u32(out, slot)?;
            }
            Observation::Dispatch {
                call,
                instance,
                generation,
                alive,
            } => {
                try_encode_invocation(out, call)?;
                push_u32(out, instance)?;
                push_u32(out, generation)?;
                push_bool(out, alive);
            }
            Observation::Returned { invocation }
            | Observation::Delivered { invocation }
            | Observation::Cancelled { invocation } => push_u32(out, invocation)?,
        }
        Ok(())
    })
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

/// Returns the canonical uninhabited local-only broker [`Plan`] sentinel
/// (`origin = 0`, `method = 255`, `credentials = 255`, `request_bytes = 0`,
/// `fields = []`).
///
/// Local-only capabilities retain mediated `Call` / `Return` / `Deliver` /
/// `Cancel` grants pointing at this plan while
/// `fetch_boundary_checked::dispatch::check_request` unconditionally denies
/// every `Issue` attempt (`plan.method > 4 || plan.credentials > 1`).
pub fn unissuable_local_plan() -> Plan {
    Plan {
        origin: ORIGIN_NONE,
        method: METHOD_NONE,
        credentials: CREDENTIALS_NONE,
        request_bytes: 0,
        fields: Vec::new(),
    }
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

/// Encodes an optional query parameter's presence-tagged broker value bytes:
/// - `None` (absent, omitted from `URLSearchParams`) -> `vec![b'-']` (`0x2D`)
/// - `Some(v)` (present, appended to `URLSearchParams`, including `Some(b"")`
///   for `?k=`) -> `[b'=', ...v]` (`0x3D` followed by raw UTF-8 value bytes)
pub fn encode_optional_query_value(value: Option<&[u8]>) -> Vec<u8> {
    match value {
        None => vec![QUERY_OPT_ABSENT_PREFIX],
        Some(bytes) => {
            let mut out = Vec::with_capacity(1 + bytes.len());
            out.push(QUERY_OPT_PRESENT_PREFIX);
            out.extend_from_slice(bytes);
            out
        }
    }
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
