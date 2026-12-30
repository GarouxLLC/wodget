//! Effect identities for one WHST session. Never expose actor-local IDs to
//! asynchronous resources. Publish a delta only with its owning DOM frame.
use crate::host_session::Binding;
use crate::host_transport::{
    Route, Transport,
    response::{Evaluator, Observation, Receipt, Tables},
};
use crate::wire::ERR_LIMIT_EXCEEDED;
use std::collections::BTreeMap;

use crate::host_table::Rows;

type Key = (u32, u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    pub owner: Binding,
    pub local: u32,
    pub kind: Kind,
    next_observation: u64,
    data_seen: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Network(Transport),
    Timer,
    Once,
    Watch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Intent {
    Host {
        resume: bool,
        local: u32,
        op_kind: u8,
        op: String,
        body: String,
    },
    Timer {
        local: u32,
        delay: u32,
    },
    Cancel(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    Host {
        resume: bool,
        route: Option<Route>,
        handle: u32,
        op: String,
        body: String,
    },
    Timer {
        handle: u32,
        delay: u32,
    },
    Cancel(u32),
}

#[derive(Default)]
pub(crate) struct Effects {
    operations: crate::host_table::Table<String, Kind>,
    attempts: crate::host_transport::Attempts,
    tables: Tables,
    issued: u32,
    live: Rows<u32, Target>,
    handles: Rows<Key, u32>,
    readers: crate::host_transport::Readers,
}

#[derive(Default)]
pub(crate) struct Delta {
    issued: u32,
    pub(crate) commands: Vec<Command>,
    removed: Vec<u32>,
    added: Rows<u32, Target>,
}

impl Effects {
    pub fn routes(&mut self, bytes: &[u8], tables: Tables) -> Result<(), i32> {
        for (name, route) in crate::host_transport::read_routes(bytes)? {
            let mut net = Transport::new(route);
            if let Some(table) = tables.get(&route.slot) {
                net.receipt = match table {
                    Evaluator::Neutral(t) if crate::unified::op_kind_tag(t.kind) == route.kind => {
                        Receipt::Waiting
                    }
                    Evaluator::Wire(_) if route.kind == 1 && route.driver == 0 => {
                        Receipt::WireStatus
                    }
                    _ => return Err(crate::host_wire::ERR_PROTOCOL),
                };
            }
            if self.operations.insert(name, Kind::Network(net)).is_some() {
                return Err(crate::host_wire::ERR_PROTOCOL);
            }
        }
        self.tables = tables;
        Ok(())
    }
    pub fn response(
        &mut self,
        id: u32,
        attempt: u32,
        observation: Observation<'_>,
        out: &mut Vec<u8>,
    ) -> Result<(), i32> {
        let Some(Target {
            kind: Kind::Network(net),
            ..
        }) = self.live.get_mut(&id)
        else {
            return Err(crate::host_wire::ERR_PROTOCOL);
        };
        let table = self
            .tables
            .get(&net.route.slot)
            .ok_or(crate::host_wire::ERR_PROTOCOL)?;
        match table {
            Evaluator::Neutral(t) => self.attempts.respond(id, net, attempt, t, observation, out),
            Evaluator::Wire(rules) => {
                self.attempts
                    .wire_response(id, net, attempt, rules, observation, out)
            }
        }
    }
    pub fn register(&mut self, ops: &BTreeMap<usize, (u8, String)>) -> bool {
        for (class, name) in ops.values() {
            let kind = if *class == crate::unified::HOST_OP_REPLAY_HISTORY {
                Kind::Watch
            } else {
                Kind::Once
            };
            if self.operations.insert(name.clone(), kind).is_some() {
                return false;
            }
        }
        true
    }

    pub fn prepare(&self, owner: Binding, intents: &[Intent]) -> Result<Delta, (i32, u32)> {
        let mut delta = Delta {
            issued: self.issued,
            ..Default::default()
        };
        let mut touched = Rows::<Key, Option<u32>>::default();
        for (index, intent) in intents.iter().enumerate() {
            let local = match *intent {
                Intent::Timer { local, .. }
                | Intent::Host { local, .. }
                | Intent::Cancel(local) => local,
            };
            let key = (owner.actor, local);
            let active = touched.or_insert_with(key, || self.handles.get(&key).copied());
            if let Some(handle) = active.take()
                && delta.added.remove(&handle).is_none()
            {
                delta.removed.push(handle);
                delta.commands.push(Command::Cancel(handle));
            }
            if !matches!(intent, Intent::Cancel(_)) {
                if self.live.len() - delta.removed.len() + delta.added.len()
                    >= wodget_dom_vocab::host::MAX_EFFECT_ROWS
                {
                    return Err((ERR_LIMIT_EXCEEDED, index as u32));
                }
                delta.issued = delta
                    .issued
                    .checked_add(1)
                    .ok_or((ERR_LIMIT_EXCEEDED, index as u32))?;
                let handle = delta.issued;
                *active = Some(handle);
                let (kind, cmd) = match intent {
                    Intent::Host {
                        op,
                        body,
                        op_kind,
                        resume,
                        ..
                    } => {
                        let kind = *self
                            .operations
                            .get(op)
                            .ok_or((crate::dom_broker::ERR_DOM_UNSUPPORTED_OP, index as u32))?;
                        if *resume && kind != Kind::Watch {
                            return Err((crate::host_wire::ERR_PROTOCOL, index as u32));
                        }
                        (
                            kind,
                            Command::Host {
                                resume: *resume,
                                route: match kind {
                                    Kind::Network(net) if net.route.kind != *op_kind => {
                                        return Err((crate::host_wire::ERR_PROTOCOL, index as u32));
                                    }
                                    Kind::Network(net) => Some(net.route),
                                    _ => None,
                                },
                                handle,
                                op: op.clone(),
                                body: body.clone(),
                            },
                        )
                    }
                    Intent::Timer { delay, .. } => (
                        Kind::Timer,
                        Command::Timer {
                            handle,
                            delay: *delay,
                        },
                    ),
                    Intent::Cancel(_) => unreachable!(),
                };
                delta.added.insert(
                    handle,
                    Target {
                        owner,
                        local,
                        kind,
                        next_observation: 1,
                        data_seen: None,
                    },
                );
                delta.commands.push(cmd);
            }
        }
        // A cancellation in the same batch suppresses even timer registration.
        delta.commands.retain(|cmd| match cmd {
            Command::Timer { handle, .. } | Command::Host { handle, .. } => {
                delta.added.contains_key(handle)
            }
            Command::Cancel(_) => true,
        });
        Ok(delta)
    }

    pub fn commit(&mut self, delta: Delta) -> Vec<Command> {
        self.issued = delta.issued;
        for handle in delta.removed {
            self.consume(handle);
        }
        for (handle, row) in delta.added.into_rows() {
            self.handles.insert((row.owner.actor, row.local), handle);
            self.live.insert(handle, row);
        }
        delta.commands
    }

    /// No tombstones. Handles are never reused, so a missing handle or an
    /// already consumed ordinal cannot advance the current invocation.
    pub fn accepts(&self, id: u32, seq: u64) -> Result<bool, i32> {
        let Some(row) = self.live.get(&id) else {
            return Ok(false);
        };
        if seq > row.next_observation {
            return Err(crate::host_wire::ERR_PROTOCOL);
        }
        if seq == u64::MAX {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        Ok(seq == row.next_observation)
    }

    pub(crate) fn data_credit(&mut self, id: u32, complete: bool, n: u32) -> Option<u32> {
        let row = self.live.get_mut(&id)?;
        if !matches!(row.kind, Kind::Network(_)) {
            return None;
        }
        let max = if complete { u32::MAX } else { 2048 };
        let remaining = match (row.data_seen, n) {
            (None, 0) => max,
            (Some(remaining), 1..=4096) => remaining.checked_sub(n)?,
            _ => return None,
        };
        row.data_seen = Some(remaining);
        Some(remaining)
    }

    pub fn advance(&mut self, id: u32) {
        if let Some(row) = self.live.get_mut(&id) {
            row.next_observation += 1;
        }
    }

    pub fn body(&mut self, id: u32, phase: u8, data: &[u8], out: &mut Vec<u8>) -> bool {
        let Some(Target {
            kind: Kind::Network(net),
            ..
        }) = self.live.get_mut(&id)
        else {
            return false;
        };
        use wodget_dom_vocab::host::{BUFFER_PACKET, CAP_END, CAP_PACKET};
        if phase == BUFFER_PACKET {
            return self.attempts.buffered(id, net, data, out);
        }
        if net.route.driver == 1 && !net.streaming() {
            return self.attempts.decode_single(id, net, phase, data, out);
        }
        let permitted = match net.route.driver {
            0 => phase <= 1,
            1 => (CAP_PACKET..=CAP_END).contains(&phase),
            _ => false,
        };
        if !permitted
            || !net.streaming()
            || !matches!(net.receipt, Receipt::Plain | Receipt::Streaming)
            || !self.attempts.live_reader(id)
        {
            return false;
        }
        self.readers.observe(id, net.route, phase, data, out);
        true
    }

    pub fn observe(&mut self, handle: u32, event: u8, attempt: u32) -> Option<Target> {
        use wodget_dom_vocab::host::{
            HOST_COMPLETE, HOST_FAILURE, HOST_LIVE, HOST_REFUSED, HOST_SEND, HOST_VALUE,
            OBSERVE_TIMER,
        };
        let target = *self.live.get(&handle)?;
        match (target.kind, event) {
            (Kind::Network(_), HOST_SEND | HOST_REFUSED) => {
                let entry = self.live.get_mut(&handle)?;
                let Kind::Network(net) = &mut entry.kind else {
                    return None;
                };
                let ok = if event == HOST_SEND {
                    self.attempts.send(handle, net)
                } else {
                    self.attempts.refuse(handle, net, attempt)
                };
                ok.then_some(*entry)
            }
            (Kind::Network(_), HOST_LIVE) => Some(target),
            (Kind::Network(net), HOST_VALUE) if net.allows_delivery() && net.permits_value() => {
                if net.streaming() {
                    (net.route.driver == 2 || self.readers.grant(handle, false)).then_some(target)
                } else {
                    self.consume(handle)
                }
            }
            (Kind::Network(net), HOST_COMPLETE)
                if net.streaming()
                    && net.allows_delivery()
                    && matches!(net.receipt, Receipt::Plain | Receipt::End)
                    && (net.route.driver == 2 || self.readers.grant(handle, true)) =>
            {
                self.consume(handle)
            }
            (Kind::Network(_), HOST_FAILURE) => self.consume(handle),
            (Kind::Timer, OBSERVE_TIMER)
            | (Kind::Once, HOST_VALUE)
            | (Kind::Once | Kind::Watch, HOST_FAILURE) => self.consume(handle),
            (Kind::Watch, HOST_VALUE) | (Kind::Once | Kind::Watch, HOST_LIVE) => Some(target),
            _ => None,
        }
    }

    fn consume(&mut self, handle: u32) -> Option<Target> {
        let row = self.live.remove(&handle)?;
        self.attempts.release(handle);
        self.readers.remove(handle);
        self.handles.remove(&(row.owner.actor, row.local));
        Some(row)
    }

    pub fn retire(&mut self, owner: Binding) {
        self.live.retain(|_, t| t.owner != owner);
        self.attempts.retain(|h| self.live.contains_key(&h));
        self.readers.retain(|h| self.live.contains_key(&h));
        self.handles.retain(|_, h| self.live.contains_key(h));
    }

    pub fn contains(&self, handle: u32) -> bool {
        self.live.contains_key(&handle)
    }
    pub fn len(&self) -> usize {
        self.live.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Binding = Binding {
        epoch: 1,
        actor: 0,
        generation: 1,
    };
    const B: Binding = Binding { actor: 1, ..A };
    const TIMER: Intent = Intent::Timer {
        local: 42,
        delay: 10,
    };
    #[test]
    fn staging_replacement_and_late_callbacks() {
        let mut book = Effects::default();
        let delta = book.prepare(A, &[TIMER]).unwrap();
        assert_eq!(book.len(), 0);
        assert_eq!(
            book.commit(delta),
            [Command::Timer {
                handle: 1,
                delay: 10
            }]
        );
        book.commit(book.prepare(B, &[TIMER]).unwrap());
        let discarded = book.prepare(A, &[Intent::Cancel(42)]).unwrap();
        drop(discarded);
        assert_eq!(book.len(), 2);
        let next = book
            .prepare(A, &[TIMER, TIMER, Intent::Cancel(42)])
            .unwrap();
        assert_eq!(book.commit(next), [Command::Cancel(1)]);
        assert_eq!(book.consume(1), None);
        assert_eq!(
            book.consume(2),
            Some(Target {
                owner: B,
                local: 42,
                kind: Kind::Timer,
                next_observation: 1,
                data_seen: None,
            })
        );
        assert_eq!(book.consume(2), None);
        assert_eq!(book.len(), 0);
        book.commit(book.prepare(A, &[TIMER]).unwrap());
        book.retire(A);
        assert_eq!(book.len(), 0);
        assert_eq!(book.handles.len(), 0);
    }

    #[test]
    fn registered_watch_survives_values_and_ends_on_error() {
        use wodget_dom_vocab::host::{HOST_FAILURE, HOST_VALUE, OBSERVE_TIMER};
        let mut book = Effects::default();
        let watch = Intent::Host {
            resume: false,
            op_kind: 2,
            local: 1,
            op: "watch".into(),
            body: "{}".into(),
        };
        assert!(book.prepare(A, std::slice::from_ref(&watch)).is_err());
        assert!(book.register(&BTreeMap::from([(
            1,
            (crate::unified::HOST_OP_REPLAY_HISTORY, "watch".into())
        )])));
        book.commit(book.prepare(A, &[watch]).unwrap());
        assert!(book.observe(1, OBSERVE_TIMER, 0).is_none());
        for seq in 1..=2 {
            assert_eq!(book.accepts(1, seq - 1), Ok(false));
            assert_eq!(
                book.accepts(1, seq + 1),
                Err(crate::host_wire::ERR_PROTOCOL)
            );
            assert_eq!(book.accepts(1, seq), Ok(true));
            assert_eq!(book.observe(1, HOST_VALUE, 0).unwrap().owner, A);
            book.advance(1);
            assert_eq!(book.accepts(1, seq), Ok(false));
        }
        assert_eq!(book.observe(1, HOST_FAILURE, 0).unwrap().local, 1);
        assert!(book.observe(1, HOST_VALUE, 0).is_none());
        assert_eq!(book.len(), 0);
        let resumed = Intent::Host {
            resume: true,
            op_kind: 2,
            local: 1,
            op: "watch".into(),
            body: String::new(),
        };
        let commands = book.commit(book.prepare(A, std::slice::from_ref(&resumed)).unwrap());
        assert!(matches!(
            commands.as_slice(),
            [Command::Host {
                resume: true,
                handle: 2,
                ..
            }]
        ));
        assert_eq!(book.observe(2, HOST_VALUE, 0).unwrap().local, 1);
        book.live.get_mut(&2).unwrap().next_observation = u64::MAX;
        assert_eq!(book.accepts(2, u64::MAX), Err(ERR_LIMIT_EXCEEDED));
        book.commit(book.prepare(A, &[resumed, Intent::Cancel(1)]).unwrap());
        assert_eq!(book.len(), 0);
    }

    #[test]
    fn confined_stream_admission_is_bound_to_send_and_live_handle() {
        use wodget_dom_vocab::host::*;
        let mut book = Effects::default();
        // One confined stream route named s, slot 0, no explicit limits.
        let mut routes = [1u32.to_le_bytes(); 2].concat();
        routes.extend([b's', 0, 0, 0, 0, 2, 1]);
        routes.extend([0; 20]);
        book.routes(&routes, Tables::default()).unwrap();
        let request = Intent::Host {
            resume: false,
            local: 1,
            op_kind: 2,
            op: "s".into(),
            body: "{}".into(),
        };
        book.commit(book.prepare(A, &[request]).unwrap());
        let mut out = Vec::new();
        assert!(!book.body(1, CAP_EOF, &[], &mut out));
        assert!(book.observe(1, HOST_SEND, 0).is_some());
        assert!(!book.body(1, 0, b"direct", &mut out));
        assert!(!book.body(2, CAP_EOF, &[], &mut out));
        assert!(book.observe(1, HOST_VALUE, 0).is_none());
        assert!(book.body(1, CAP_EOF, &[], &mut out));
        assert!(book.observe(1, HOST_COMPLETE, 0).is_none());
        assert!(book.body(1, CAP_ITEM, &[], &mut out));
        assert!(book.observe(1, HOST_VALUE, 0).is_some());
        assert!(book.observe(1, HOST_VALUE, 0).is_none());
        assert!(book.body(1, CAP_END, &[], &mut out));
        assert!(book.observe(1, HOST_COMPLETE, 0).is_some());
        assert!(book.observe(1, HOST_COMPLETE, 0).is_none());
        assert!(!book.body(1, CAP_EOF, &[], &mut out));
        assert_eq!(book.len(), 0);
    }

    #[test]
    fn limits_and_exhaustion_do_not_recycle_handles() {
        let mut book = Effects::default();
        let n = wodget_dom_vocab::host::MAX_EFFECT_ROWS as u32;
        let intents = (0..n)
            .map(|local| Intent::Timer { local, delay: 1 })
            .collect::<Vec<_>>();
        book.commit(book.prepare(A, &intents).unwrap());
        assert_eq!(book.len(), n as usize);
        assert!(book.prepare(B, &[TIMER]).is_err());
        book.retire(A);
        book.issued = u32::MAX;
        assert!(book.prepare(B, &[TIMER]).is_err());
        assert!(book.live.is_empty());
    }
}
