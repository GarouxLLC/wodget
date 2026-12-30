//! Candidate isolated CSR channel. A single preflighted request is handled per
//! call. Scratch output is never observable during a partially successful walk.
use crate::dom_broker::{DomBrokerState, EFFECT_TIMER, MAX_WFRM_BYTES, decode_init_dom_slots};
use crate::host_session::{Ack, Binding, Fault, HostSession, Ticket};
use crate::wire::{
    ERR_BAD_INPUT_LEN, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED, ERR_TRAILING_BYTES, ERR_TRUNCATED,
};
use crate::{
    broker::RelaySession,
    host_effects::Command,
    host_relay::{Delivery, Drain},
};
use wodget_dom_vocab::host::*;
type HostOps = std::collections::BTreeMap<usize, (u8, String)>;

pub const MAX_REQUEST_BYTES: usize = MAX_WFRM_BYTES + 64;
pub const ERR_PROTOCOL: i32 = -101;
pub const ERR_ACK: i32 = -102;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], i32> {
        let (bytes, tail) = self.0.split_at_checked(len).ok_or(ERR_TRUNCATED)?;
        self.0 = tail;
        Ok(bytes)
    }

    fn number<const N: usize>(&mut self) -> Result<[u8; N], i32> {
        self.take(N)?.try_into().map_err(|_| ERR_TRUNCATED)
    }

    fn byte(&mut self) -> Result<u8, i32> {
        Ok(self.number::<1>()?[0])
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
        Ok(Binding {
            epoch: self.u64()?,
            actor: self.u32()?,
            generation: self.u64()?,
        })
    }
    fn ticket(&mut self) -> Result<Ticket, i32> {
        Ok(Ticket {
            binding: self.binding()?,
            turn: self.u64()?,
            serial: self.u64()?,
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

fn binding(out: &mut Vec<u8>, b: Binding) {
    out.extend(b.epoch.to_le_bytes());
    out.extend(b.actor.to_le_bytes());
    out.extend(b.generation.to_le_bytes());
}

fn status(out: &mut Vec<u8>, code: i32, index: u32) {
    out.extend(code.to_le_bytes());
    out.extend(index.to_le_bytes());
}

#[derive(Default)]
pub(crate) struct Channel {
    drain: Option<Drain>,
    evaluators: std::collections::BTreeMap<u32, crate::unified::RuleTable>,
    session: Option<HostSession>,
    disposed: bool,
    fixture: bool,
}

impl Channel {
    pub(crate) const fn new() -> Self {
        Self {
            session: None,
            drain: None,
            evaluators: std::collections::BTreeMap::new(),
            disposed: false,
            fixture: false,
        }
    }
    pub(crate) fn is_bound(&self) -> bool {
        self.session.is_some() || self.disposed
    }
    pub(crate) fn dom(&self) -> Option<&DomBrokerState> {
        self.session.as_ref().map(HostSession::dom)
    }

    pub(crate) fn step(
        &mut self,
        bytes: &[u8],
        out: &mut Vec<u8>,
        ops: Option<&HostOps>,
        router: Option<&mut RelaySession>,
    ) -> i32 {
        out.clear();
        if bytes.len() > MAX_REQUEST_BYTES {
            return ERR_LIMIT_EXCEEDED;
        }
        out.extend(MAGIC);
        out.extend(VERSION.to_le_bytes());
        out.extend([0; 6]);
        match self.request(Reader(bytes), out, ops, router) {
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
        ops: Option<&HostOps>,
        router: Option<&mut RelaySession>,
    ) -> Result<u16, i32> {
        if r.number::<4>()? != MAGIC || r.u16()? != VERSION {
            return Err(ERR_PROTOCOL);
        }
        let tag = r.u16()?;
        if r.u32()? as usize != r.0.len() {
            return Err(ERR_BAD_INPUT_LEN);
        }
        if tag == BIND {
            if self.is_bound() {
                return Err(ERR_PROTOCOL);
            }
            let epoch = r.u64()?;
            let profile = r.byte()?;
            let fixture = profile == 1;
            let drain = match profile {
                1 | 2 => None,
                3 | 4 if router.is_some() => {
                    let n = r.u32()? as usize;
                    Some(Drain::new(r.take(n)?)?)
                }
                _ => return Err(ERR_INVALID_TAG),
            };
            let mut evaluators = std::collections::BTreeMap::new();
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
                    let table = crate::unified::RuleTable::decode(net.take(size)?)?;
                    if evaluators.insert(slot, table).is_some() {
                        return Err(ERR_PROTOCOL);
                    }
                }
                Some(net.0)
            } else {
                None
            };
            let slots = decode_init_dom_slots(r.payload()?)?;
            let mut session = HostSession::bind(epoch, slots)?;
            if let Some(routes) = routes {
                session.register_routes(routes)?;
            }
            if ops.is_some_and(|ops| !session.register_hosts(ops)) {
                return Err(ERR_PROTOCOL);
            }
            let count = session.dom().actor_count() as u32;
            out.extend(count.to_le_bytes());
            for actor in 0..count {
                binding(out, session.binding(actor).ok_or(ERR_PROTOCOL)?);
            }
            out.extend((MAX_WFRM_BYTES as u32).to_le_bytes());
            out.extend((crate::host_session::MAX_COMMAND_BYTES as u32).to_le_bytes());
            self.fixture = fixture;
            if drain.is_some() && router.as_ref().map(|r| r.actor_count) != Some(count as usize) {
                return Err(ERR_PROTOCOL);
            }
            session.relay_enabled = drain.is_some();
            self.evaluators = evaluators;
            self.drain = drain;
            self.session = Some(session);
            return Ok(BOUND);
        }
        let Some(session) = self.session.as_mut() else {
            return if self.disposed {
                Ok(STALE)
            } else {
                Err(ERR_PROTOCOL)
            };
        };
        match tag {
            PREPARE => Self::prepare(session, r, out, self.fixture),
            FINISH => Self::finish(
                session,
                r,
                out,
                self.fixture,
                self.drain.as_mut().zip(router),
            ),
            OBSERVE if r.0.first() == Some(&NEXT_RELAY) => {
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
                    out.extend(serial.to_le_bytes());
                    Self::delivery(delivery, out);
                } else {
                    out.extend(0u64.to_le_bytes());
                }
                Ok(WORK)
            }
            OBSERVE if r.0.first() == Some(&HOST_EVALUATE) && !session.pending() => {
                r.byte()?;
                let table = self.evaluators.get(&r.u32()?).ok_or(ERR_PROTOCOL)?;
                table.evaluate(r.0, out)?;
                Ok(WORK)
            }
            OBSERVE if !self.fixture => Self::observe(session, r, out),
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
                    out.push(1);
                    binding(out, owner);
                } else {
                    self.session = None;
                    self.drain = None;
                    self.evaluators.clear();
                    self.disposed = true;
                    out.push(0);
                }
                Ok(CLEANUP)
            }
            _ => Err(ERR_INVALID_TAG),
        }
    }

    fn prepare(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        fixture: bool,
    ) -> Result<u16, i32> {
        let owner = r.binding()?;
        let turn = r.u64()?;
        // Only live, unsolicited CSR frames in this fixture build.
        if r.byte()? != 0 || r.byte()? != 0 {
            return Err(ERR_INVALID_TAG);
        }
        let bytes = r.payload()?;
        match session.prepare_csr(owner, turn, bytes, fixture) {
            Ok(batch) => {
                binding(out, batch.ticket.binding);
                out.extend(batch.ticket.turn.to_le_bytes());
                out.extend(batch.ticket.serial.to_le_bytes());
                out.extend(batch.count.to_le_bytes());
                out.extend(batch.commands);
                Ok(APPLY)
            }
            Err(Fault::Stale) => Ok(STALE),
            Err(Fault::Busy) => Err(ERR_PROTOCOL),
            Err(Fault::InvalidFrame { code, index }) => {
                binding(out, owner);
                status(out, code, index);
                Ok(RETIRE)
            }
            Err(Fault::Exhausted) => {
                binding(out, owner);
                status(out, ERR_LIMIT_EXCEEDED, 0);
                Ok(RETIRE)
            }
            Err(_) => Err(ERR_PROTOCOL),
        }
    }

    fn observe(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
    ) -> Result<u16, i32> {
        match r.byte()? {
            event @ (OBSERVE_TIMER | HOST_VALUE | HOST_FAILURE | HOST_LIVE | HOST_SEND
            | HOST_REFUSED | HOST_COMPLETE) => {
                let handle = r.u32()?;
                let attempt = if event == HOST_REFUSED { r.u32()? } else { 0 };
                r.end()?;
                match session.observe_effect(handle, event, attempt) {
                    Ok(t) => {
                        binding(out, t.owner);
                        out.extend(t.local.to_le_bytes());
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
                    Err(Fault::Stale) => return Ok(STALE),
                    Err(_) => return Err(ERR_PROTOCOL),
                }
            }
            HOST_BODY => {
                let id = r.u32()?;
                let phase = r.byte()?;
                if !session.body(id, phase, r.payload()?, out) {
                    return Ok(STALE);
                }
            }
            EFFECT_COUNTS => {
                r.end()?;
                out.extend((session.effect_count() as u32).to_le_bytes());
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
                } => {
                    let (kind, fixed) = if route.is_some() {
                        (4u16, 18usize)
                    } else {
                        (1, 12)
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

    fn finish(
        session: &mut HostSession,
        mut r: Reader<'_>,
        out: &mut Vec<u8>,
        fixture: bool,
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
                for n in work.telemetry {
                    out.extend(n.to_le_bytes());
                }
                out.extend(work.effect_count.to_le_bytes());
                if !fixture {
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
                    Self::encode_commands(work.commands, out);
                    return Ok(WORK);
                }
                // The fixture sink only records timer releases. Never hand raw
                // privileged fetch or relay intents to a browser callback.
                let mut intents = Reader(&work.intents);
                for _ in 0..work.effect_count {
                    if intents.byte()? != EFFECT_TIMER {
                        return Err(ERR_PROTOCOL);
                    }
                    out.extend(u16::from(EFFECT_TIMER).to_le_bytes());
                    out.extend(8u32.to_le_bytes());
                    out.extend(intents.take(8)?);
                }
                intents.end()?;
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
