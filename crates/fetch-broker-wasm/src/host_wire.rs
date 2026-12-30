//! Candidate isolated CSR channel. A single preflighted request is handled per
//! call. Scratch output is never observable during a partially successful walk.
use crate::dom_broker::{DomBrokerState, MAX_WFRM_BYTES, decode_init_dom_slots};
use crate::host_session::{Ack, Binding, Fault, HostSession, Ticket};
use crate::wire::{
    ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRAILING_BYTES, ERR_TRUNCATED,
};
use crate::{
    broker::{HostOps, RelaySession, ReplayAccess},
    host_effects::Command,
    host_relay::{Delivery, Drain},
};
use wodget_dom_vocab::host::*;
mod actors;
mod capability;
mod controls;
mod network;
mod observation;
mod range;
mod render;
mod routes;
mod scripts;
mod services;
mod surfaces;
mod timed;
pub(crate) mod views;

pub const MAX_REQUEST_BYTES: usize = MAX_WFRM_BYTES + 64;
pub const ERR_PROTOCOL: i32 = -101;
pub const ERR_ACK: i32 = -102;

// The browser retains listener identity and snapshots. Its array includes
// the consumed prefix until the outermost drain returns.
fn deferrable(listener: u32, queued: u32, cancelable: bool, name: &[u8]) -> bool {
    listener != 0
        && queued < 256
        && !cancelable
        && matches!(
            name,
            b"focus" | b"blur" | b"focusin" | b"focusout" | b"focuswithin"
        )
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], i32> {
        let (bytes, tail) = self.0.split_at_checked(len).ok_or(ERR_TRUNCATED)?;
        self.0 = tail;
        Ok(bytes)
    }

    fn number<const N: usize>(&mut self) -> Result<[u8; N], i32> {
        let (bytes, tail) = self.0.split_first_chunk().ok_or(ERR_TRUNCATED)?;
        self.0 = tail;
        Ok(*bytes)
    }

    fn byte(&mut self) -> Result<u8, i32> {
        Ok(self.number::<1>()?[0])
    }
    fn text(&mut self) -> Result<&'a str, i32> {
        let len = self.u32()? as usize;
        std::str::from_utf8(self.take(len)?).map_err(|_| ERR_PROTOCOL)
    }
    fn u16(&mut self) -> Result<u16, i32> {
        Ok(u16::from_le_bytes(self.number()?))
    }
    fn u32(&mut self) -> Result<u32, i32> {
        Ok(u32::from_le_bytes(self.number()?))
    }
    fn u64(&mut self) -> Result<u64, i32> {
        Ok(u64::from_le_bytes(self.number()?))
    }
    fn binding(&mut self) -> Result<Binding, i32> {
        let bytes = self.take(20)?;
        Ok(Binding {
            epoch: u64::from_le_bytes(bytes[..8].try_into().map_err(|_| ERR_TRUNCATED)?),
            actor: u32::from_le_bytes(bytes[8..12].try_into().map_err(|_| ERR_TRUNCATED)?),
            generation: u64::from_le_bytes(bytes[12..].try_into().map_err(|_| ERR_TRUNCATED)?),
        })
    }
    fn ticket(&mut self) -> Result<Ticket, i32> {
        let binding = self.binding()?;
        let bytes = self.take(16)?;
        Ok(Ticket {
            binding,
            turn: u64::from_le_bytes(bytes[..8].try_into().map_err(|_| ERR_TRUNCATED)?),
            serial: u64::from_le_bytes(bytes[8..].try_into().map_err(|_| ERR_TRUNCATED)?),
        })
    }
    fn end(self) -> Result<(), i32> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ERR_TRAILING_BYTES)
        }
    }
    fn payload(mut self) -> Result<&'a [u8], i32> {
        let n = self.u32()? as usize;
        let data = self.take(n)?;
        self.end()?;
        Ok(data)
    }
}

const HEADER: usize = 12;
const BATCH_HEADER: usize = HEADER + 36 + 4;

fn start_reply(out: &mut Vec<u8>) {
    out.clear();
    out.extend(MAGIC);
    out.extend(VERSION.to_le_bytes());
    out.resize(HEADER, 0);
}
fn write_binding(dst: &mut [u8], b: Binding) {
    dst[..8].copy_from_slice(&b.epoch.to_le_bytes());
    dst[8..12].copy_from_slice(&b.actor.to_le_bytes());
    dst[12..20].copy_from_slice(&b.generation.to_le_bytes());
}
fn binding(out: &mut Vec<u8>, b: Binding) {
    let start = out.len();
    out.resize(start + 20, 0);
    write_binding(&mut out[start..], b);
}
fn write_batch(out: &mut [u8], ticket: Ticket, count: u32) {
    let dst = &mut out[HEADER..BATCH_HEADER];
    write_binding(dst, ticket.binding);
    dst[20..28].copy_from_slice(&ticket.turn.to_le_bytes());
    dst[28..36].copy_from_slice(&ticket.serial.to_le_bytes());
    dst[36..40].copy_from_slice(&count.to_le_bytes());
}

fn status(out: &mut Vec<u8>, code: i32, index: u32) {
    out.extend(code.to_le_bytes());
    out.extend(index.to_le_bytes());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DeliveryKey {
    recipient: Binding,
    mode: u8,
    cursor: u64,
}

#[derive(Default)]
pub(crate) struct Channel {
    // Only a matching frame or explicit empty/error outcome settles an
    // actor delivery. A cursor alone never acknowledges an actor call.
    issued: Option<DeliveryKey>,
    delivery_serial: u64,
    drain: Option<Drain>,
    early_slots: Option<Box<DomBrokerState>>,
    session: Option<HostSession>,
    planned_names: Option<Vec<String>>,
    disposed: bool,
}

impl Channel {
    pub(crate) const fn new() -> Self {
        Self {
            session: None,
            planned_names: None,
            early_slots: None,
            drain: None,
            issued: None,
            delivery_serial: 0,
            disposed: false,
        }
    }
    pub(crate) fn end_early_swaps(&mut self) {
        self.early_slots = None;
    }

    pub(crate) fn begin(&mut self, count: usize) -> bool {
        self.session
            .as_mut()
            .is_some_and(|s| s.begin_hydration(count))
    }
    pub(crate) fn can_bind(&self, actor: usize) -> bool {
        self.session.as_ref().is_some_and(|s| s.can_bind(actor))
    }
    pub(crate) fn edits_ready(&self) -> bool {
        self.session.as_ref().is_some_and(HostSession::edits_ready)
    }
    pub(crate) fn confirm(&mut self, approved: bool) {
        if let Some(drain) = self.drain.as_mut() {
            drain.forget_snapshots();
        }
        if let Some(session) = self.session.as_mut() {
            session.confirm_hydration(approved)
        }
    }
    pub(crate) fn is_bound(&self) -> bool {
        // The default WASM image has no WHST exports. Fold these branches
        // away without changing the native and opt-in channel implementations.
        cfg!(any(feature = "candidate-host", not(target_arch = "wasm32")))
            && (self.session.is_some() || self.disposed)
    }
    pub(crate) fn dom(&self) -> Option<&DomBrokerState> {
        self.session.as_ref().map(HostSession::dom)
    }

    pub(crate) fn step(
        &mut self,
        bytes: &[u8],
        out: &mut Vec<u8>,
        access: ReplayAccess<'_>,
        router: Option<&mut RelaySession>,
    ) -> i32 {
        out.clear();
        if bytes.len() > MAX_REQUEST_BYTES {
            return ERR_LIMIT_EXCEEDED;
        }
        start_reply(out);
        match self.request(Reader(bytes), out, access, router) {
            Ok(tag) => {
                let len = (out.len() - 12) as u32;
                out[6..8].copy_from_slice(&tag.to_le_bytes());
                out[8..12].copy_from_slice(&len.to_le_bytes());
                1
            }
            Err(code) => {
                out.clear();
                code
            }
        }
    }

    fn request(
        &mut self,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        access: ReplayAccess<'_>,
        router: Option<&mut RelaySession>,
    ) -> Result<u16, i32> {
        if r.number::<4>()? != MAGIC || r.u16()? != VERSION {
            return Err(ERR_PROTOCOL);
        }
        let tag = r.u16()?;
        if r.u32()? as usize != r.0.len() {
            return Err(ERR_BAD_INPUT_LEN);
        }
        if tag == ACTOR_PLAN && !self.is_bound() && !self.disposed {
            let mut payload = Vec::new();
            let tag = actors::plan(r, &mut payload, &mut self.planned_names)?;
            out.extend(payload);
            return Ok(tag);
        }
        if tag == CAPABILITY_PLAN && !self.disposed {
            return capability::pin(r, out);
        }
        if tag == FETCH_TABLES && !self.is_bound() && !self.disposed {
            return network::registration::tables(r, out);
        }
        if tag == NETWORK_PLAN && !self.is_bound() && !self.disposed {
            return network::plan(r, out);
        }
        if tag == BIND {
            self.end_early_swaps();
            return self.bind(r, out, access.operations(), router);
        }
        if matches!(tag, EARLY_SLOTS | EARLY_SWAP) {
            if self.is_bound() {
                return Ok(STALE);
            }
            if tag == EARLY_SLOTS {
                if !access.before_init() || router.is_some() {
                    return Ok(STALE);
                }
                if self.early_slots.is_some() {
                    return Err(ERR_PROTOCOL);
                }
                let table = match surfaces::decode(r.payload()?) {
                    Ok(table) => table,
                    Err(surfaces::Invalid::Wire(code)) => return Err(code),
                    Err(_) => return Ok(REJECT),
                };
                let base = DomBrokerState::new(table.slots).map_err(|_| ERR_PROTOCOL)?;
                self.early_slots = Some(Box::new(base));
                return Ok(WORK);
            }
            let base = self.early_slots.as_ref().ok_or(ERR_PROTOCOL)?;
            let payload = r.payload()?;
            let actor = match base.swap_owner(payload) {
                Ok(actor) => actor,
                Err(code) => {
                    status(out, code, 0);
                    return Ok(REJECT);
                }
            };
            return Self::check_swap(base, actor, payload, out);
        }
        let Some(session) = self.session.as_mut() else {
            return if self.disposed {
                Ok(STALE)
            } else {
                Err(ERR_PROTOCOL)
            };
        };
        match tag {
            ADOPT if session.holding() => {
                let ticket = r.ticket()?;
                let n = r.u32()? as usize;
                if n > crate::wire::MAX_VEC_LEN {
                    return Err(ERR_LIMIT_EXCEEDED);
                }
                let mut roots = Vec::with_capacity(n);
                for _ in 0..n {
                    let len = r.u32()? as usize;
                    roots.push(r.take(len)?);
                }
                if self.planned_names.is_some() {
                    let Some(expected) = session.expected_dom(ticket) else {
                        return Ok(STALE);
                    };
                    if !observation::observed(expected, r)? {
                        if session.strict {
                            session.confirm_hydration(false);
                        }
                        return Ok(REJECT);
                    }
                } else {
                    r.end()?;
                }
                Self::batch(session.adopt(ticket, roots), ticket.binding, APPLY, out)
            }
            PREPARE => Self::prepare(session, r, out, &mut self.issued),
            FINISH => Self::finish(session, r, out, self.drain.as_mut().zip(router)),
            OBSERVE => self.observation(r, out, router, access),
            ORDERED => {
                let mut header = Reader(r.0);
                if !matches!(
                    header.byte()?,
                    OBSERVE_TIMER
                        | HOST_VALUE
                        | HOST_FAILURE
                        | HOST_LIVE
                        | HOST_SEND
                        | HOST_REFUSED
                        | HOST_COMPLETE
                        | HOST_EVALUATE
                        | HOST_MATCH
                        | HOST_STREAM_START
                        | HOST_BODY
                ) {
                    return Err(ERR_INVALID_TAG);
                }
                header.u32()?;
                let seq = header.u64()?;
                let at = out.len();
                out.extend(0u64.to_le_bytes());
                let tag = self.observation(r, out, router, access)?;
                if tag == WORK {
                    out[at..at + 8].copy_from_slice(
                        &seq.checked_add(1).ok_or(ERR_LIMIT_EXCEEDED)?.to_le_bytes(),
                    );
                } else {
                    out.drain(at..at + 8);
                }
                Ok(tag)
            }
            DISPOSE => {
                let scope = match r.byte()? {
                    0 => None,
                    1 => Some(r.binding()?),
                    _ => return Err(ERR_INVALID_TAG),
                };
                let _reason = r.u32()?;
                r.end()?;
                if let Some(owner) = scope {
                    if !session.retire(owner) {
                        return Ok(STALE);
                    }
                    self.issued.take_if(|key| key.recipient == owner);
                    out.push(1);
                    binding(out, owner);
                } else {
                    out.push(0);
                    Self::totals(session, out);
                    self.dispose();
                }
                Ok(CLEANUP)
            }
            _ => Err(ERR_INVALID_TAG),
        }
    }

    fn totals(session: &HostSession, out: &mut Vec<u8>) {
        out.extend_from_slice(
            session
                .published_totals()
                .map(u64::to_le_bytes)
                .as_flattened(),
        );
    }

    fn dispose(&mut self) {
        self.issued = None;
        self.session = None;
        self.drain = None;
        self.disposed = true;
    }

    #[inline(never)]
    fn check_swap(
        base: &DomBrokerState,
        actor: u32,
        payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<u16, i32> {
        let mut scratch = base.adoption_base(actor)?;
        if let Err((code, index)) = scratch.adopt_subtree(actor, payload) {
            status(out, code, index);
            return Ok(REJECT);
        }
        Ok(WORK)
    }

    // Keep registration and observation decoding off the per-frame WASM
    // stack. Both phases can allocate tables or prepare a relay response.
    #[inline(never)]
    fn bind(
        &mut self,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        ops: Option<(usize, &HostOps)>,
        router: Option<&mut RelaySession>,
    ) -> Result<u16, i32> {
        if self.is_bound() {
            return Err(ERR_PROTOCOL);
        }
        let epoch = r.u64()?;
        let flags = r.byte()?;
        let profile = flags & !STRICT;
        let drain = match profile {
            2 => None,
            3 | 4 if router.is_some() => {
                let n = r.u32()? as usize;
                Some(Drain::new(r.take(n)?)?)
            }
            _ => return Err(ERR_INVALID_TAG),
        };
        let mut evaluators = crate::host_table::Table::new();
        let routes = if profile == 4 {
            let n = r.u32()? as usize;
            let mut net = Reader(r.take(n)?);
            let count = net.u32()? as usize;
            if count > MAX_EFFECT_ROWS {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            for _ in 0..count {
                let slot = net.u32()?;
                let size = net.u32()? as usize;
                let table = crate::host_transport::response::Evaluator::decode(net.take(size)?)?;
                if evaluators.insert(slot, table).is_some() {
                    return Err(ERR_PROTOCOL);
                }
            }
            Some(net.0)
        } else {
            None
        };
        let table = match surfaces::decode(r.payload()?) {
            Ok(table) => table,
            Err(surfaces::Invalid::Wire(code)) => return Err(code),
            Err(error) => {
                out.push(u8::from(error == surfaces::Invalid::Conflict));
                return Ok(REJECT);
            }
        };
        if self
            .planned_names
            .as_ref()
            .is_some_and(|names| *names != table.names)
        {
            return Err(ERR_PROTOCOL);
        }
        let surfaces = table.observations();
        let mut session = HostSession::bind(epoch, table.slots)?;
        session.planned = self.planned_names.is_some();
        session.actor_names = table.names;
        session.strict = flags & STRICT != 0;
        if let Some(routes) = routes {
            session.register_routes(routes, evaluators)?;
        }
        if ops.is_some_and(|(actors, ops)| {
            actors != session.dom().actor_count() || !session.register_hosts(ops)
        }) {
            return Err(ERR_PROTOCOL);
        }
        let count = session.dom().actor_count() as u32;
        out.extend(count.to_le_bytes());
        for actor in 0..count {
            binding(out, session.binding(actor).ok_or(ERR_PROTOCOL)?);
        }
        out.extend((MAX_WFRM_BYTES as u32).to_le_bytes());
        out.extend((crate::host_session::MAX_COMMAND_BYTES as u32).to_le_bytes());
        out.extend(surfaces);
        if drain.is_some() && router.as_ref().map(|r| r.actor_count) != Some(count as usize) {
            return Err(ERR_PROTOCOL);
        }
        session.relay_enabled = drain.is_some();
        self.drain = drain;
        self.session = Some(session);
        Ok(BOUND)
    }

    #[inline(never)]
    fn observation(
        &mut self,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        router: Option<&mut RelaySession>,
        access: ReplayAccess<'_>,
    ) -> Result<u16, i32> {
        let session = self.session.as_mut().ok_or(ERR_PROTOCOL)?;
        match r.0.first().copied() {
            Some(EDIT_ORDER) => {
                r.byte()?;
                scripts::edit_order(r, out)
            }
            Some(RECOVER_SCOPE) => {
                r.byte()?;
                let phase = r.byte()?;
                let owner = r.binding()?;
                let faulted = r.byte()?;
                r.end()?;
                if session.strict || faulted != 0 || session.binding(owner.actor) != Some(owner) {
                    return Ok(REJECT);
                }
                match (phase, session.holding()) {
                    (0, false) if !session.pending() => Ok(WORK),
                    (1, true) if session.can_replace(owner) => Ok(WORK),
                    _ => Ok(REJECT),
                }
            }
            Some(LAYOUT | STYLE | ASSET) => render::plan(r, out),
            Some(FAULT_SCOPE) => {
                r.byte()?;
                let owner = r.binding()?;
                let isolated = r.byte()?;
                r.end()?;
                Ok(if isolated == 1 && session.can_quarantine(owner) {
                    RETIRE
                } else {
                    REJECT
                })
            }
            Some(DOM_INPUT | DOM_PREFIX) => controls::event(r, out),
            Some(DATA_CREDIT) => {
                r.byte()?;
                let id = r.u32()?;
                let complete = r.text()? == "complete";
                let neutral = r.byte()?;
                let n = r.u32()?;
                r.end()?;
                if let Some(left) = session.effects.data_credit(id, complete || neutral == 1, n) {
                    out.extend(left.to_le_bytes());
                    out.extend(64u32.to_le_bytes());
                    out.extend(4096u32.to_le_bytes());
                    return Ok(WORK);
                }
                Ok(REJECT)
            }
            Some(CREDENTIAL_ERROR) => {
                r.byte()?;
                network::registration::credential_error(r, out)
            }
            Some(CONTROL) => {
                r.byte()?;
                controls::decide(r, out)
            }
            Some(VIEW) => {
                r.byte()?;
                views::decide(r, out, session)
            }
            Some(PROVIDER_RESULT | PROVIDER_FAILURE | REQUEST_EXCEPTION) => {
                let kind = r.byte()?;
                network::classify(kind, r, out)
            }
            Some(SERVICE) => {
                r.byte()?;
                services::decide(r, out, session)
            }
            // The same read-only snapshot is available during hydration,
            // a pending DOM write and an outstanding actor delivery.
            Some(EFFECT_COUNTS) => {
                r.byte()?;
                r.end()?;
                out.extend((session.effect_count() as u32).to_le_bytes());
                Self::totals(session, out);
                Ok(WORK)
            }
            Some(NESTED_INPUT) if !session.holding() => {
                r.byte()?;
                let ticket = r.ticket()?;
                let target = r.binding()?;
                let listener = r.u32()?;
                let queued = r.u32()?;
                let cancelable = match r.byte()? {
                    0 => false,
                    1 => true,
                    _ => return Err(ERR_INVALID_TAG),
                };
                // A DOM write can transfer focus to a different live actor.
                if !session.applying(ticket) || session.binding(target.actor) != Some(target) {
                    return Ok(STALE);
                }
                if deferrable(listener, queued, cancelable, r.0) {
                    return Ok(WORK);
                }
                // No subsequent FINISH may publish the interrupted frame,
                // even if the browser drops the rejection.
                Self::totals(session, out);
                self.dispose();
                Ok(REJECT)
            }
            Some(RELEASE_HELD) => {
                r.byte()?;
                let owner = r.binding()?;
                r.end()?;
                let Some(commands) = session.take_held(owner) else {
                    return Ok(STALE);
                };
                Self::encode_commands(commands, out);
                Ok(WORK)
            }
            // Registering a swap listener can synchronously flush the stream
            // before the gate begins. Validate in throwaway state in both cases.
            Some(CHECK_SWAP) => {
                r.byte()?;
                let owner = r.binding()?;
                if session.binding(owner.actor) != Some(owner) || session.pending() {
                    return Ok(STALE);
                }
                Self::check_swap(session.dom(), owner.actor, r.payload()?, out)
            }
            _ if session.holding() => {
                Self::while_held(session, r, out, self.drain.as_mut().zip(router), access)
            }
            Some(DELIVERY_RESULT) => {
                r.byte()?;
                let mode = r.byte()?;
                if !matches!(mode, PREPARE_STORE | PREPARE_INVALIDATION | PREPARE_EFFECT) {
                    return Err(ERR_INVALID_TAG);
                }
                let key = DeliveryKey {
                    mode,
                    recipient: r.binding()?,
                    cursor: r.u64()?,
                };
                let outcome = r.byte()?;
                r.end()?;
                if outcome > 2 {
                    return Err(ERR_INVALID_TAG);
                }
                if self.issued != Some(key) {
                    return Ok(STALE);
                }
                self.issued = None;
                if outcome != 0 {
                    session.retire(key.recipient);
                    binding(out, key.recipient);
                    status(out, ERR_PROTOCOL, 0);
                    return Ok(RETIRE);
                }
                Ok(WORK)
            }
            Some(NEXT_RELAY) => {
                if self.issued.is_some() {
                    return Err(ERR_PROTOCOL);
                }
                r.byte()?;
                let cursor = r.u64()?;
                r.end()?;
                let (drain, router) = self.drain.as_mut().zip(router).ok_or(ERR_PROTOCOL)?;
                let next = drain.next(cursor, session, router)?;
                out.extend(std::mem::take(&mut drain.writes).to_le_bytes());
                out.extend(std::mem::take(&mut drain.invalidations).to_le_bytes());
                out.extend(std::mem::take(&mut drain.queue_ops).to_le_bytes());
                out.extend(std::mem::take(&mut drain.lookups).to_le_bytes());
                if let Some((serial, delivery)) = next {
                    let recipient = match &delivery {
                        Delivery::Store(actor, _) => Some((*actor, PREPARE_STORE)),
                        Delivery::Invalidate(actor, _) => Some((*actor, PREPARE_INVALIDATION)),
                        _ => None,
                    };
                    if let Some((actor, mode)) = recipient {
                        self.issued = Some(DeliveryKey {
                            recipient: session.binding(actor).ok_or(ERR_PROTOCOL)?,
                            mode,
                            cursor: serial,
                        });
                    }
                    out.extend(serial.to_le_bytes());
                    Self::delivery(delivery, out);
                } else {
                    out.extend(0u64.to_le_bytes());
                }
                Ok(WORK)
            }
            _ => Self::observe(session, r, out, &mut self.issued, &mut self.delivery_serial),
        }
    }

    fn while_held(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        relay: Option<(&mut Drain, &mut RelaySession)>,
        access: ReplayAccess<'_>,
    ) -> Result<u16, i32> {
        match r.byte()? {
            tag @ (INDEX_REPLAY | READ_REPLAY) => {
                let result = if tag == INDEX_REPLAY {
                    scripts::index(session, r, out)
                } else {
                    scripts::read(session, r, out, relay)
                };
                if session.strict && result != Ok(WORK) {
                    session.confirm_hydration(false);
                }
                result
            }
            CHECK_EDITS => match session.check_edits(r.0) {
                Ok(bytes) => {
                    out.extend(bytes.to_le_bytes());
                    Ok(WORK)
                }
                Err(ERR_LIMIT_EXCEEDED) => Ok(REJECT),
                Err(code) => Err(code),
            },
            event @ (SEED_SNAPSHOT | RESTORE_SNAPSHOTS) => {
                let owner = r.binding()?;
                if session.binding(owner.actor) != Some(owner) || session.pending() {
                    return Ok(STALE);
                }
                let (drain, router) = relay.ok_or(ERR_PROTOCOL)?;
                if event == SEED_SNAPSHOT {
                    drain.seed(router, owner.actor as usize, r.payload()?)?;
                } else {
                    r.end()?;
                    if owner.generation != 2 {
                        return Ok(STALE);
                    }
                    drain.restore(router, owner.actor as usize, out)?;
                }
                Ok(WORK)
            }
            REPLACE_ACTOR => {
                let owner = r.binding()?;
                let slot = r.u32()?;
                r.end()?;
                let Some(new) = session.replace(owner, slot) else {
                    return Ok(STALE);
                };
                binding(out, new);
                Ok(BOUND)
            }
            MATCH_STORES => {
                let owner = r.binding()?;
                let turn = r.u64()?;
                let (drain, router) = relay.ok_or(ERR_PROTOCOL)?;
                Ok(
                    if session.admit_stores(owner, turn, r.payload()?, access, drain, router)? {
                        WORK
                    } else {
                        REJECT
                    },
                )
            }
            MATCH_REPLAY => {
                let owner = r.binding()?;
                let turn = r.u64()?;
                Ok(
                    if session.admit_effect(owner, turn, r.payload()?, access, out)? {
                        WORK
                    } else {
                        REJECT
                    },
                )
            }
            _ => Err(ERR_PROTOCOL),
        }
    }

    #[inline(never)]
    fn prepare(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        issued: &mut Option<DeliveryKey>,
    ) -> Result<u16, i32> {
        let owner = r.binding()?;
        let turn = r.u64()?;
        let mode = r.byte()?;
        if r.byte()? != 0 {
            return Err(ERR_INVALID_TAG);
        }
        let key = if matches!(mode, PREPARE_STORE | PREPARE_INVALIDATION | PREPARE_EFFECT) {
            Some(DeliveryKey {
                recipient: owner,
                mode,
                cursor: r.u64()?,
            })
        } else {
            None
        };
        let bytes = r.payload()?;
        if *issued != key {
            return Ok(STALE);
        }
        match mode {
            0 | PREPARE_STORE | PREPARE_INVALIDATION | PREPARE_EFFECT => {
                // Reuse the broker output allocation for the projection.
                // Neither the ticket nor any command is observable on failure.
                let mut storage = std::mem::take(out);
                storage.resize(BATCH_HEADER, 0);
                let batch = session.prepare_csr(owner, turn, bytes, storage);
                if key.is_some() && (batch.is_ok() || session.binding(owner.actor) != Some(owner)) {
                    // A successful prepare transfers the obligation to the
                    // pending ticket. Drain::next also fences that ticket.
                    *issued = None;
                }
                match batch {
                    Ok(batch) => {
                        *out = batch.commands;
                        write_batch(out, batch.ticket, batch.count);
                        Ok(APPLY)
                    }
                    Err(e) => {
                        start_reply(out);
                        Self::batch(Err(e), owner, APPLY, out)
                    }
                }
            }
            PLAN_REPLAY if session.holding() => {
                Ok(if session.plan_replay(owner, turn, bytes, out)? {
                    WORK
                } else {
                    REJECT
                })
            }
            PREPARE_INSPECT if session.holding() => {
                Self::batch(session.inspect(owner, turn, bytes), owner, INSPECT, out)
            }
            PREPARE_REPLAY if session.holding() => match session.replay_frame(owner, turn, bytes) {
                Ok(counters) => {
                    out.extend_from_slice(counters.map(u32::to_le_bytes).as_flattened());
                    Ok(WORK)
                }
                Err(e) => Self::batch(Err(e), owner, WORK, out),
            },
            _ => Err(ERR_INVALID_TAG),
        }
    }

    fn batch(
        batch: Result<crate::host_session::Batch, Fault>,
        owner: Binding,
        tag: u16,
        out: &mut Vec<u8>,
    ) -> Result<u16, i32> {
        match batch {
            Ok(batch) => {
                out.resize(BATCH_HEADER, 0);
                write_batch(out, batch.ticket, batch.count);
                out.extend(batch.commands);
                Ok(tag)
            }
            Err(Fault::Stale) => Ok(STALE),
            Err(Fault::Busy) => Err(ERR_PROTOCOL),
            Err(Fault::InvalidFrame { code, index }) => {
                binding(out, owner);
                status(out, code, index);
                Ok(if code == crate::dom_broker::ERR_DOM_HYDRATION_MISMATCH {
                    REJECT
                } else {
                    RETIRE
                })
            }
            Err(Fault::Exhausted) => {
                binding(out, owner);
                status(out, ERR_LIMIT_EXCEEDED, 0);
                Ok(RETIRE)
            }
            Err(_) => Err(ERR_PROTOCOL),
        }
    }

    #[inline(never)]
    fn observe(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        issued: &mut Option<DeliveryKey>,
        serial: &mut u64,
    ) -> Result<u16, i32> {
        if issued.is_some() {
            return Ok(STALE);
        }
        match r.byte()? {
            event @ (OBSERVE_TIMER | HOST_VALUE | HOST_FAILURE | HOST_LIVE | HOST_SEND
            | HOST_REFUSED | HOST_COMPLETE) => {
                let handle = r.u32()?;
                let seq = r.u64()?;
                let attempt = if event == HOST_REFUSED { r.u32()? } else { 0 };
                r.end()?;
                // Reserve a cursor before consuming the observation. A stale
                // callback may neither advance the serial nor issue a call.
                let cursor = match event {
                    OBSERVE_TIMER | HOST_VALUE | HOST_FAILURE | HOST_COMPLETE => {
                        Some(serial.checked_add(1).ok_or(ERR_LIMIT_EXCEEDED)?)
                    }
                    _ => None,
                };
                match session.observe_effect(handle, seq, event, attempt)? {
                    Some(t) => {
                        binding(out, t.owner);
                        out.extend(t.local.to_le_bytes());
                        if let Some(cursor) = cursor {
                            *serial = cursor;
                            *issued = Some(DeliveryKey {
                                recipient: t.owner,
                                mode: PREPARE_EFFECT,
                                cursor,
                            });
                            out.extend(cursor.to_le_bytes());
                        }
                        if event != OBSERVE_TIMER {
                            use crate::host_effects::Kind;
                            let repeated = match t.kind {
                                Kind::Watch => true,
                                Kind::Network(net) => net.streaming(),
                                _ => false,
                            };
                            out.push(u8::from(
                                repeated && !matches!(event, HOST_COMPLETE | HOST_FAILURE),
                            ));
                            if event == HOST_SEND {
                                let Kind::Network(net) = t.kind else {
                                    return Err(ERR_PROTOCOL);
                                };
                                out.extend(net.attempts.to_le_bytes());
                            }
                            if event == HOST_FAILURE {
                                out.push(u8::from(
                                    matches!(t.kind,Kind::Network(net) if net.unknown_completion()),
                                ));
                            }
                        }
                    }
                    None => return Ok(STALE),
                }
            }
            event @ (HOST_EVALUATE | HOST_MATCH | HOST_STREAM_START) => {
                use crate::host_transport::response::Observation;
                let id = r.u32()?;
                let seq = r.u64()?;
                let attempt = r.u32()?;
                let observation = if event == HOST_STREAM_START {
                    Observation::StreamStart(r.0)
                } else if event == HOST_EVALUATE {
                    Observation::Response(r.0)
                } else {
                    let tag = r.byte()?;
                    Observation::Completion(tag, r.payload()?)
                };
                if !session.response(id, seq, attempt, observation, out)? {
                    return Ok(STALE);
                }
            }
            HOST_BODY => {
                let id = r.u32()?;
                let seq = r.u64()?;
                let phase = r.byte()?;
                if !session.body(id, seq, phase, r.payload()?, out)? {
                    return Ok(STALE);
                }
            }
            _ => return Err(ERR_INVALID_TAG),
        }
        Ok(WORK)
    }

    fn delivery(delivery: Delivery, out: &mut Vec<u8>) {
        match delivery {
            Delivery::Store(actor, data) => {
                out.push(1);
                out.extend(actor.to_le_bytes());
                out.extend(data);
            }
            Delivery::Invalidate(actor, data) => {
                out.push(2);
                out.extend(actor.to_le_bytes());
                out.extend(data);
            }
            Delivery::Denied(actor, retire) => {
                out.push(if retire { 3 } else { 4 });
                out.extend(actor.to_le_bytes());
            }
            Delivery::Deferred(owner, serial, commands) => {
                out.push(5);
                out.extend(owner.actor.to_le_bytes());
                out.extend(serial.to_le_bytes());
                Self::encode_commands(commands, out);
            }
        }
    }

    fn encode_commands(commands: Vec<Command>, out: &mut Vec<u8>) {
        out.extend((commands.len() as u32).to_le_bytes());
        for cmd in commands {
            match cmd {
                Command::Host {
                    handle,
                    op,
                    body,
                    route,
                    resume,
                } => {
                    let (kind, fixed) = if route.is_some() {
                        (4u16, 18usize)
                    } else {
                        (if resume { 5 } else { 1 }, 12)
                    };
                    out.extend(kind.to_le_bytes());
                    out.extend(((fixed + op.len() + body.len()) as u32).to_le_bytes());
                    out.extend(handle.to_le_bytes());
                    if let Some(route) = route {
                        out.extend(route.slot.to_le_bytes());
                        out.extend([route.kind, route.driver]);
                    }
                    for s in [op, body] {
                        out.extend((s.len() as u32).to_le_bytes());
                        out.extend(s.as_bytes());
                    }
                }
                Command::Timer { handle, delay } => {
                    out.extend([3, 0, 8, 0, 0, 0]);
                    out.extend(handle.to_le_bytes());
                    out.extend(delay.to_le_bytes());
                }
                Command::Cancel(handle) => {
                    out.extend([2, 0, 4, 0, 0, 0]);
                    out.extend(handle.to_le_bytes());
                }
            }
        }
    }

    #[inline(never)]
    fn finish(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        relay: Option<(&mut Drain, &mut RelaySession)>,
    ) -> Result<u16, i32> {
        let ticket = r.ticket()?;
        let applied = r.u32()?;
        let failure = match r.byte()? {
            0 => None,
            1 => Some((r.u32()?, r.u32()? as i32)),
            _ => return Err(ERR_INVALID_TAG),
        };
        r.end()?;
        match session.finish(ticket, Ack { applied, failure }) {
            Ok(mut work) => {
                out.extend(work.count.to_le_bytes());
                out.extend_from_slice(work.telemetry.map(u32::to_le_bytes).as_flattened());
                out.extend(work.effect_count.to_le_bytes());
                let m = work.metrics;
                out.extend(m.render_delta.to_le_bytes());
                out.extend(m.commit_delta.to_le_bytes());
                out.push(u8::from(m.dom_commit) | (u8::from(m.reconcile) << 1));
                if let Some((drain, router)) = relay {
                    let cursor = drain.enqueue(
                        ticket.binding,
                        ticket.serial,
                        work.relays,
                        &mut work.commands,
                        router,
                    )?;
                    out.extend(cursor.unwrap_or_default().to_le_bytes());
                }
                if session.planned {
                    out.extend(session.next_turn(ticket.binding.actor).to_le_bytes());
                }
                Self::encode_commands(work.commands, out);
                Ok(WORK)
            }
            Err(Fault::Stale) => Ok(STALE),
            Err(fault) => {
                binding(out, ticket.binding);
                match fault {
                    Fault::ApplyFailed { index, code } => status(out, code, index),
                    Fault::InvalidAck => status(out, ERR_ACK, applied),
                    _ => return Err(ERR_PROTOCOL),
                }
                Ok(RETIRE)
            }
        }
    }
}
