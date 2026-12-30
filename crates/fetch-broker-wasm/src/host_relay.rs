//! Scheduler for an isolated host. Actor frames append work to the active
//! drain. Only one recipient may be outstanding. The existing relay router
//! decides admission, recipients and sequence numbers.
use crate::host_table::{Rows, Table};
use crate::{
    broker::RelaySession,
    dom_broker::{MAX_WFRM_STR_BYTES, RawDecoder},
    host_effects::Command,
    host_session::{Binding, HostSession},
    host_wire::ERR_PROTOCOL,
    wire::ERR_LIMIT_EXCEEDED,
};
use actor_broker_checked::relay::StoreWriteGrant;
use std::collections::{BTreeMap, VecDeque};
use wodget_dom_vocab::host::{MAX_DRAIN_BYTES, MAX_DRAIN_ITEMS};

type Key = (usize, usize, usize, usize);
pub(crate) type Slots = Table<Key, (usize, usize)>;
type Names = BTreeMap<String, usize>;
pub(crate) fn slots(declared: &[StoreWriteGrant], approved: &[StoreWriteGrant]) -> Slots {
    let key = |g: &StoreWriteGrant| (g.writer_actor, g.cap_id, g.store_id, g.field_id);
    let mut declared_index = BTreeMap::new();
    for (i, g) in declared.iter().enumerate() {
        declared_index.entry(key(g)).or_insert(i);
    }
    let mut index = Slots::new();
    for (i, g) in approved.iter().enumerate() {
        let key = key(g);
        if let Some(&d) = declared_index.get(&key)
            && index.get(&key).is_none()
        {
            index.insert(key, (d, i));
        }
    }
    index
}

#[derive(Default)]
struct Registry {
    caps: Names,
    stores: Names,
    fields: Table<String, Names>,
    ops: Names,
    tags: Names,
    queries: Table<usize, String>,
}

fn names(d: &mut RawDecoder<'_>, when_tags: bool) -> Result<Names, i32> {
    let mut map = Names::new();
    for _ in 0..d.read_count(MAX_DRAIN_ITEMS)? {
        let name = d.read_str(MAX_WFRM_STR_BYTES)?;
        let id = d.read_u32()? as usize;
        // The compiler reserves exactly the empty name at zero for an
        // unconditional invalidation. No other dictionary accepts it.
        if (name.is_empty() && !when_tags)
            || (when_tags && name.is_empty() != (id == 0))
            || map.insert(name.to_owned(), id).is_some()
        {
            return Err(ERR_PROTOCOL);
        }
    }
    Ok(map)
}

impl Registry {
    fn read(bytes: &[u8]) -> Result<Self, i32> {
        let mut d = RawDecoder::new(bytes);
        let caps = names(&mut d, false)?;
        let stores = names(&mut d, false)?;
        let mut fields = Table::new();
        for _ in 0..d.read_count(MAX_DRAIN_ITEMS)? {
            let store = d.read_str(MAX_WFRM_STR_BYTES)?.to_owned();
            if !stores.contains_key(&store) || fields.insert(store, names(&mut d, false)?).is_some()
            {
                return Err(ERR_PROTOCOL);
            }
        }
        let ops = names(&mut d, false)?;
        let tags = names(&mut d, true)?;
        let mut queries = Table::new();
        for (op, id) in names(&mut d, false)? {
            if queries.insert(id, op).is_some() {
                return Err(ERR_PROTOCOL);
            }
        }
        d.finish()?;
        Ok(Self {
            caps,
            stores,
            fields,
            ops,
            tags,
            queries,
        })
    }

    fn grant(
        &self,
        session: &RelaySession,
        writer_actor: usize,
        w: &Write,
    ) -> Option<(StoreWriteGrant, usize, usize)> {
        let cap_id = *self.caps.get(&w.cap)?;
        let store_id = *self.stores.get(&w.store)?;
        let field_id = *self.fields.get(&w.store)?.get(&w.field)?;
        let (d, a) = *session
            .write_slots
            .get(&(writer_actor, cap_id, store_id, field_id))?;
        Some((
            StoreWriteGrant {
                writer_actor,
                cap_id,
                store_id,
                field_id,
            },
            d,
            a,
        ))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Write {
    pub cap: String,
    pub store: String,
    pub field: String,
    pub value: String,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Relay {
    Write(u32, Write),
    Invalidate(String, String),
}

enum Group {
    Writes(Vec<Write>),
    Invalidate(String, String),
}

pub(crate) enum Delivery {
    Store(u32, Vec<u8>),
    Invalidate(u32, Vec<u8>),
    Denied(u32, bool),
    Deferred(Binding, u64, Vec<Command>),
}

#[derive(Default)]
pub(crate) struct Drain {
    registry: Registry,
    snapshots: Table<String, Snapshot>,
    snapshot_bytes: usize,
    offsets: BTreeMap<usize, u32>,
    groups: VecDeque<(Binding, Group)>,
    ready: VecDeque<Delivery>,
    deferred: VecDeque<(Binding, u64, Vec<Command>)>,
    charged: usize,
    items: usize,
    active: bool,
    cursor: u64,
    pub(crate) writes: u32,
    pub(crate) invalidations: u32,
    pub(crate) queue_ops: u32,
    pub(crate) lookups: u32,
}

fn string(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u32).to_le_bytes());
    out.extend(s.as_bytes());
}

struct Snapshot {
    store: String,
    field: String,
    value: String,
    seq: u32,
    order: usize,
}

impl Drain {
    pub(crate) fn store_id(&self, store: &str) -> Option<usize> {
        self.registry.stores.get(store).copied()
    }
    fn readable(&self, router: &RelaySession, actor: usize, store: &str) -> bool {
        self.store_id(store).is_some_and(|id| {
            router
                .approved_reads
                .iter()
                .any(|g| g.reader_actor == actor && g.store_id == id)
        })
    }
    pub fn forget_snapshots(&mut self) {
        self.snapshots.clear();
        self.snapshot_bytes = 0;
    }
    pub fn seed(&mut self, router: &RelaySession, actor: usize, bytes: &[u8]) -> Result<(), i32> {
        let mut r = RawDecoder::new(bytes);
        let store = r.read_str(4096)?;
        let field = r.read_str(4096)?;
        let seq = r.read_u32()?;
        let value = r.read_str(MAX_WFRM_STR_BYTES)?;
        r.finish()?;
        if store.is_empty() {
            if self
                .snapshots
                .get(field)
                .is_some_and(|s| self.readable(router, actor, &s.store))
                && let Some(s) = self.snapshots.get_mut(field)
            {
                s.seq = s.seq.max(seq);
            }
            return Ok(());
        }
        if !self.readable(router, actor, store) {
            return Ok(());
        }
        crate::hydration::parse_and_check_json_atoms(value)?;
        let key = format!("{store}.{field}");
        let old = self.snapshots.get(&key);
        if old.is_some_and(|s| s.seq > seq) {
            return Ok(());
        }
        let order = old.map_or(self.snapshots.len(), |s| s.order);
        if order >= MAX_DRAIN_ITEMS || bytes.len() > MAX_DRAIN_BYTES - self.snapshot_bytes {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        self.snapshot_bytes += bytes.len();
        self.snapshots.insert(
            key,
            Snapshot {
                store: store.into(),
                field: field.into(),
                value: value.into(),
                seq,
                order,
            },
        );
        Ok(())
    }
    pub fn restore(
        &mut self,
        router: &RelaySession,
        actor: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), i32> {
        if self.offsets.contains_key(&actor) {
            return Err(ERR_PROTOCOL);
        }
        let mut approved: Vec<_> = self
            .snapshots
            .values()
            .filter(|s| self.readable(router, actor, &s.store))
            .collect();
        approved.sort_by_key(|s| (s.seq, s.order));
        let count = approved.len() as u32;
        let start = out.len();
        out.extend([0; 4]);
        if count != 0 {
            out.extend(count.to_le_bytes());
            for (i, row) in approved.iter().enumerate() {
                string(out, &row.store);
                string(out, &row.field);
                out.extend((i as u32 + 1).to_le_bytes());
                string(out, &row.value);
            }
            let n = out.len() - start - 4;
            if n > crate::dom_broker::MAX_WFRM_BYTES {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            out[start..start + 4].copy_from_slice(&(n as u32).to_le_bytes());
        }
        self.offsets.insert(actor, count);
        Ok(())
    }

    pub fn new(bytes: &[u8]) -> Result<Self, i32> {
        Ok(Self {
            registry: Registry::read(bytes)?,
            ..Default::default()
        })
    }
    fn charge(&mut self, items: usize, bytes: usize) -> Result<(), i32> {
        if items > MAX_DRAIN_ITEMS - self.items || bytes > MAX_DRAIN_BYTES - self.charged {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        self.charged += bytes;
        self.items += items;
        Ok(())
    }

    pub fn enqueue(
        &mut self,
        owner: Binding,
        serial: u64,
        relays: Vec<Relay>,
        commands: &mut Vec<Command>,
        router: &mut RelaySession,
    ) -> Result<Option<u64>, i32> {
        if relays.is_empty() && !self.active {
            return Ok(None);
        }
        let mut transactions: BTreeMap<u32, usize> = BTreeMap::new();
        for relay in relays {
            self.queue_ops += 1;
            match relay {
                Relay::Write(tx, w) => {
                    self.charge(
                        1,
                        w.store.len() + w.cap.len() + w.field.len() + w.value.len() + 32,
                    )?;
                    if let Some(&index) = transactions.get(&tx) {
                        let Group::Writes(group) = &mut self.groups[index].1 else {
                            return Err(ERR_PROTOCOL);
                        };
                        group.push(w);
                    } else {
                        transactions.insert(tx, self.groups.len());
                        self.groups.push_back((owner, Group::Writes(vec![w])));
                    }
                }
                Relay::Invalidate(op, tag) => {
                    transactions.remove(&0);
                    self.charge(1, op.len() + tag.len() + 16)?;
                    self.groups.push_back((owner, Group::Invalidate(op, tag)));
                }
            }
        }
        if !commands.is_empty() {
            for c in commands.iter() {
                self.charge(
                    1,
                    match c {
                        Command::Host { op, body, .. } => op.len() + body.len() + 32,
                        _ => 16,
                    },
                )?;
            }
            self.deferred
                .push_back((owner, serial, std::mem::take(commands)));
        }
        if self.active {
            return Ok(None);
        }
        router.router.reset_drain_passes();
        self.cursor = self.cursor.checked_add(1).ok_or(ERR_LIMIT_EXCEEDED)?;
        self.active = true;
        Ok(Some(self.cursor))
    }

    pub fn next(
        &mut self,
        ack: u64,
        session: &HostSession,
        router: &mut RelaySession,
    ) -> Result<Option<(u64, Delivery)>, i32> {
        if !self.active || ack != self.cursor || session.pending() {
            return Err(ERR_PROTOCOL);
        }
        self.cursor = self.cursor.checked_add(1).ok_or(ERR_LIMIT_EXCEEDED)?;
        loop {
            if let Some(delivery) = self.ready.pop_front() {
                if let Delivery::Store(actor, _) | Delivery::Invalidate(actor, _) = &delivery
                    && session.binding(*actor).is_none()
                {
                    continue;
                }
                return Ok(Some((self.cursor, delivery)));
            }
            if let Some((owner, group)) = self.groups.pop_front() {
                self.queue_ops += 1;
                if session.binding(owner.actor) != Some(owner) {
                    continue;
                }
                match group {
                    Group::Writes(writes) => self.route_writes(router, owner.actor, writes)?,
                    Group::Invalidate(op, tag) => self.invalidate(router, owner.actor, op, tag)?,
                }
                continue;
            }
            if let Some((owner, serial, mut commands)) = self.deferred.pop_front() {
                if session.binding(owner.actor) != Some(owner) {
                    continue;
                }
                commands.retain(|cmd| match cmd {
                    Command::Cancel(_) => true,
                    Command::Timer { handle, .. } | Command::Host { handle, .. } => {
                        session.live_effect(*handle)
                    }
                });
                if !commands.is_empty() {
                    return Ok(Some((
                        self.cursor,
                        Delivery::Deferred(owner, serial, commands),
                    )));
                }
                continue;
            }
            self.active = false;
            self.items = 0;
            self.charged = 0;
            return Ok(None);
        }
    }

    fn route_writes(
        &mut self,
        r: &mut RelaySession,
        actor: u32,
        writes: Vec<Write>,
    ) -> Result<(), i32> {
        let matched = writes
            .iter()
            .map(|w| {
                self.lookups += 1;
                self.registry.grant(r, actor as usize, w)
            })
            .collect::<Option<Vec<_>>>();
        let Some(routed) = matched.and_then(|batch| {
            r.router
                .route_store_write_batch(r.actor_count, &r.live_actors, &batch)
        }) else {
            self.ready.push_back(Delivery::Denied(actor, true));
            return Ok(());
        };
        if routed.len() != writes.len() {
            return Err(ERR_PROTOCOL);
        }
        self.writes += writes.len() as u32;
        let mut batches = Rows::<usize, (u32, Vec<u8>)>::default();
        for (w, (seq, recipients)) in writes.iter().zip(routed) {
            let seq = u32::try_from(seq).map_err(|_| ERR_LIMIT_EXCEEDED)?;
            for reader in recipients {
                if reader == actor as usize {
                    continue;
                }
                self.charge(1, w.store.len() + w.field.len() + w.value.len() + 20)?;
                let (count, buf) = batches.or_insert_with(reader, || (0, vec![0; 4]));
                *count += 1;
                string(buf, &w.store);
                string(buf, &w.field);
                let effective = if seq == 0 {
                    0
                } else {
                    seq.checked_add(*self.offsets.get(&reader).unwrap_or(&0))
                        .ok_or(ERR_LIMIT_EXCEEDED)?
                };
                buf.extend(effective.to_le_bytes());
                string(buf, &w.value);
            }
        }
        // Preserve ascending recipient order independently of write order.
        for (reader, (count, mut buf)) in batches.into_ordered() {
            buf[..4].copy_from_slice(&count.to_le_bytes());
            self.ready.push_back(Delivery::Store(reader as u32, buf));
        }
        Ok(())
    }

    fn invalidate(
        &mut self,
        r: &mut RelaySession,
        actor: u32,
        op: String,
        tag: String,
    ) -> Result<(), i32> {
        let ids = self.registry.ops.get(&op).zip(if tag.is_empty() {
            Some(&0)
        } else {
            self.registry.tags.get(&tag)
        });
        let Some((seq, targets)) = ids.and_then(|(&op, &tag)| {
            r.router.route_invalidation(
                r.actor_count,
                &r.live_actors,
                actor as usize,
                op,
                tag,
                false,
            )
        }) else {
            self.ready.push_back(Delivery::Denied(actor, false));
            return Ok(());
        };
        self.invalidations += 1;
        let seq = u32::try_from(seq).map_err(|_| ERR_LIMIT_EXCEEDED)?;
        for (actor_idx, query) in targets {
            if actor_idx == actor as usize {
                continue;
            }
            let n = self.registry.queries.get(&query).ok_or(ERR_PROTOCOL)?.len();
            self.charge(1, n + 9)?;
            let mut buf = Vec::with_capacity(n + 9);
            string(
                &mut buf,
                self.registry.queries.get(&query).ok_or(ERR_PROTOCOL)?,
            );
            buf.extend(seq.to_le_bytes());
            buf.push(0);
            self.ready
                .push_back(Delivery::Invalidate(actor_idx as u32, buf));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_require_both_grants_and_use_first_matching_indices() {
        let grant = |field_id| StoreWriteGrant {
            writer_actor: 0,
            cap_id: 2,
            store_id: 3,
            field_id,
        };
        let index = slots(
            &[grant(8), grant(4), grant(4)],
            &[grant(4), grant(7), grant(4)],
        );
        assert_eq!(index.len(), 1);
        assert_eq!(index.get(&(0, 2, 3, 4)), Some(&(1, 0)));
    }

    #[test]
    fn exact_item_and_byte_budgets() {
        let mut drain = Drain::default();
        assert_eq!(drain.charge(MAX_DRAIN_ITEMS, MAX_DRAIN_BYTES), Ok(()));
        assert_eq!(drain.charge(1, 0), Err(ERR_LIMIT_EXCEEDED));
        assert_eq!(drain.charge(0, 1), Err(ERR_LIMIT_EXCEEDED));
    }
}
