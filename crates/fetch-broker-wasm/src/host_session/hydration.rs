//! Mount-local replay and adoption. The one active inspection is read-only.
//! Never expose a normal command batch until all observed roots validate.
use super::*;
use crate::dom_broker::{
    ERR_DOM_OWNERSHIP_VIOLATION, MAX_SLOT_NAME_BYTES, MAX_WFRM_STR_BYTES, RawDecoder,
};
use crate::host_table::Rows;
use crate::host_wire::ERR_PROTOCOL;
use std::collections::BTreeSet;
use wodget_dom_vocab::host::{MAX_DRAIN_BYTES, MAX_EFFECT_ROWS};

pub(super) struct Inspection {
    ticket: Ticket,
    bytes: Vec<u8>,
    roots: BTreeSet<(String, u32)>,
}

#[derive(Default)]
pub(super) struct Hydrating {
    pub(super) strict: bool,
    pub(super) live: bool,
    pub(super) failed: bool,
    pub(super) ready: BTreeSet<u32>,
    pub(super) replacing: BTreeSet<u32>,
    pub(super) inspection: Option<Inspection>,
    pub(super) held: Rows<u32, Vec<Command>>,
    // Local IDs index held effects. Order uses the monotone insertion
    // serial for replay entries with a permitted missing effect ID.
    pending: Rows<(u32, u32), (usize, Intent)>,
    matched: Option<(u32, u32)>,
    // At most one actor's replay is active. Each accepted response frame
    // consumes one delivery. Inspection cannot skip a scheduled response.
    replay: Option<(u32, usize)>,
    // Cumulative per-mount limits include work superseded before release.
    held_rows: usize,
    held_bytes: usize,
    issued: usize,
    charged: usize,
}

fn invalid(code: i32) -> Fault {
    Fault::InvalidFrame { code, index: 0 }
}

impl Hydrating {
    pub(super) fn forget(&mut self, actor: u32) {
        if self
            .inspection
            .as_ref()
            .is_some_and(|i| i.ticket.binding.actor == actor)
        {
            self.inspection = None;
        }
        if self.matched.is_some_and(|(idx, _)| idx == actor) {
            self.matched = None;
        }
        if self.replay.is_some_and(|(idx, _)| idx == actor) {
            self.replay = None;
        }
        self.pending.retain(|&(idx, _), _| idx != actor);
        self.held.remove(&actor);
        self.ready.remove(&actor);
    }

    pub(super) fn reserve(&mut self, commands: &[Command]) -> Result<(), i32> {
        let rows = self
            .held_rows
            .checked_add(commands.len())
            .filter(|&n| n <= MAX_EFFECT_ROWS * 2)
            .ok_or(ERR_LIMIT_EXCEEDED)?;
        let mut bytes = self.held_bytes;
        for command in commands {
            let cost = match command {
                Command::Host { op, body, .. } => 32 + op.len() + body.len(),
                Command::Timer { .. } | Command::Cancel(_) => 16,
            };
            bytes = bytes
                .checked_add(cost)
                .filter(|&n| n <= MAX_DRAIN_BYTES)
                .ok_or(ERR_LIMIT_EXCEEDED)?;
        }
        self.held_rows = rows;
        self.held_bytes = bytes;
        Ok(())
    }

    fn ingest(&mut self, actor: u32, intents: Vec<Intent>) -> Result<(), i32> {
        for intent in intents {
            self.issued = self
                .issued
                .checked_add(1)
                .filter(|&n| n <= MAX_EFFECT_ROWS)
                .ok_or(ERR_LIMIT_EXCEEDED)?;
            let (local, size) = match &intent {
                Intent::Cancel(id) => {
                    self.pending.remove(&(actor, *id));
                    continue;
                }
                Intent::Timer { local, .. } => (*local, 8),
                Intent::Host {
                    local, op, body, ..
                } => (*local, op.len() + body.len() + 16),
            };
            self.charged = self.charged.checked_add(size).ok_or(ERR_LIMIT_EXCEEDED)?;
            if self.charged > MAX_DRAIN_BYTES {
                return Err(ERR_LIMIT_EXCEEDED);
            }
            self.pending.insert((actor, local), (self.issued, intent));
        }
        Ok(())
    }
    fn take_remaining(&mut self, actor: u32) -> Vec<Intent> {
        let keys: Vec<_> = self
            .pending
            .range((actor, 0)..=(actor, u32::MAX))
            .map(|(k, _)| *k)
            .collect();
        let mut items: Vec<_> = keys.iter().filter_map(|k| self.pending.remove(k)).collect();
        items.sort_unstable_by_key(|(serial, intent)| {
            (matches!(intent, Intent::Timer { .. }), *serial)
        });
        items.into_iter().map(|(_, i)| i).collect()
    }
}

impl HostSession {
    pub(crate) fn begin_hydration(&mut self, count: usize) -> bool {
        if self.hydration.is_some()
            || self.pending.is_some()
            || self.serial != 0
            || count != self.actors.len()
        {
            return false;
        }
        self.hydration = Some(Hydrating {
            strict: self.strict,
            ..Default::default()
        });
        true
    }
    pub(crate) fn holding(&self) -> bool {
        self.hydration.as_ref().is_some_and(|h| !h.live)
    }
    pub(crate) fn can_bind(&self, idx: usize) -> bool {
        self.hydration
            .as_ref()
            .is_some_and(|h| !h.failed && !h.live && h.ready.contains(&(idx as u32)))
            && !self.pending()
    }
    pub(crate) fn confirm_hydration(&mut self, approved: bool) {
        if let Some(h) = self.hydration.as_mut() {
            if h.live {
                return;
            }
            if !approved {
                h.failed = true;
                h.pending.clear();
                h.matched = None;
                h.replay = None;
                h.inspection = None;
                h.held.clear();
                self.pending = None;
                self.effects = Effects::default();
            } else if !h.failed && h.ready.len() == self.actors.len() {
                h.live = true;
            }
        }
    }
    pub(crate) fn take_held(&mut self, owner: Binding) -> Option<Vec<Command>> {
        if self.binding(owner.actor) != Some(owner) {
            return None;
        }
        let h = self.hydration.as_mut()?;
        if !h.live {
            return None;
        }
        h.held.remove(&owner.actor)
    }
    fn require_hold(&self, owner: Binding, turn: u64) -> Result<(), Fault> {
        if self.binding(owner.actor) != Some(owner)
            || self.actors[owner.actor as usize].next_turn != turn
        {
            return Err(Fault::Stale);
        }
        if !self.hydration.as_ref().is_some_and(|h| {
            !h.live
                && !h.failed
                && !h.ready.contains(&owner.actor)
                && !h.replacing.contains(&owner.actor)
        }) {
            return Err(Fault::Busy);
        }
        if self.pending() || self.hydration.as_ref().is_some_and(|h| h.matched.is_some()) {
            return Err(Fault::Busy);
        }
        Ok(())
    }
    pub(crate) fn replace(&mut self, owner: Binding, slot: u32) -> Option<Binding> {
        if self.binding(owner.actor) != Some(owner) || owner.actor != slot || self.pending.is_some()
        {
            return None;
        }
        let h = self.hydration.as_mut()?;
        if h.live
            || h.failed
            || h.strict
            || h.ready.contains(&slot)
            || h.inspection
                .as_ref()
                .is_some_and(|i| i.ticket.binding != owner)
            || !h.replacing.insert(slot)
        {
            return None;
        }
        h.forget(slot);
        self.dom.reset_actor_dom(slot);
        self.effects.retire(owner);
        let actor = &mut self.actors[slot as usize];
        actor.generation = actor.generation.checked_add(1)?;
        actor.next_turn = 1;
        self.binding(slot)
    }
    pub(crate) fn plan_replay(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), i32> {
        self.require_hold(owner, turn).map_err(|_| ERR_PROTOCOL)?;
        let h = self.hydration.as_mut().ok_or(ERR_PROTOCOL)?;
        if h.replay.is_some() {
            return Err(ERR_PROTOCOL);
        }
        let widths = replay_batches(bytes)?;
        out.extend((widths.len() as u32).to_le_bytes());
        h.replay = Some((owner.actor, widths.len()));
        for width in widths {
            out.extend(width.to_le_bytes());
        }
        Ok(())
    }

    pub(crate) fn replay_frame(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
    ) -> Result<[u32; 7], Fault> {
        self.require_hold(owner, turn)?;
        let mut p = Projection {
            csr: true,
            relay_enabled: true,
            ..Default::default()
        };
        let frame = self
            .dom
            .prepare_frame(owner.actor, bytes, false, Some(&mut p))
            .map_err(|(code, index)| Fault::InvalidFrame { code, index })?;
        if frame.patch_count != 0 {
            return Err(invalid(ERR_PROTOCOL));
        }
        let h = self.hydration.as_mut().ok_or(Fault::Busy)?;
        if let Some((actor, remaining)) = &mut h.replay {
            if *actor != owner.actor || *remaining == 0 {
                return Err(Fault::Busy);
            }
            *remaining -= 1;
        }
        h.ingest(owner.actor, p.intents).map_err(invalid)?;
        Ok(frame.telemetry)
    }

    pub(crate) fn match_replay(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
    ) -> Result<Option<(u32, u8)>, i32> {
        if self.hydration.as_ref().is_some_and(|h| h.matched.is_some()) {
            return Ok(None);
        }
        self.require_hold(owner, turn).map_err(|_| ERR_PROTOCOL)?;
        let mut r = RawDecoder::new(bytes);
        let local = r.read_u32()?;
        let op = r.read_str(MAX_WFRM_STR_BYTES)?;
        let body = r.read_str(MAX_WFRM_STR_BYTES)?;
        r.finish()?;
        let h = self.hydration.as_mut().ok_or(ERR_PROTOCOL)?;
        let interval = if local == 0 {
            0..=u32::MAX
        } else {
            local..=local
        };
        let matched = h
            .pending
            .range((owner.actor, *interval.start())..=(owner.actor, *interval.end()))
            .filter_map(|(&(actor, id), (serial, intent))| {
                if let Intent::Host {
                    resume: false,
                    op: expected,
                    body: arg,
                    op_kind,
                    ..
                } = intent
                    && op == expected
                    && body == arg
                {
                    Some((*serial, actor, id, *op_kind))
                } else {
                    None
                }
            })
            .min();
        let Some((_, actor, id, kind)) = matched else {
            return Ok(None);
        };
        h.matched = Some((actor, id));
        Ok(Some((id, kind)))
    }

    // Consume only the exact match after the ordinary replay gate admits it.
    // A successful history response leaves a subscription, never a new request.
    pub(crate) fn consume_replay(&mut self, actor: u32, id: u32, name: &str, resume: bool) -> bool {
        let Some(h) = self.hydration.as_mut() else {
            return false;
        };
        let key = (actor, id);
        if h.failed || h.live || h.matched != Some(key) {
            return false;
        }
        let Some((
            _,
            Intent::Host {
                op,
                body,
                resume: watch,
                ..
            },
        )) = h.pending.get_mut(&key)
        else {
            return false;
        };
        if name != op {
            return false;
        }
        h.matched = None;
        if resume {
            *watch = true;
            body.clear();
        } else {
            h.pending.remove(&key);
        }
        true
    }

    pub(crate) fn inspect(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
    ) -> Result<Batch, Fault> {
        self.require_hold(owner, turn)?;
        let h = self.hydration.as_mut().ok_or(Fault::Busy)?;
        if h.replay
            .is_some_and(|(actor, n)| actor != owner.actor || n != 0)
        {
            return Err(Fault::Busy);
        }
        h.replay = None;
        let mut p = Projection {
            inspect: true,
            ..Default::default()
        };
        self.dom
            .prepare_frame(owner.actor, bytes, false, Some(&mut p))
            .map_err(|(code, index)| Fault::InvalidFrame { code, index })?;
        self.serial = self.serial.checked_add(1).ok_or(Fault::Exhausted)?;
        let ticket = Ticket {
            binding: owner,
            turn,
            serial: self.serial,
        };
        let h = self.hydration.as_mut().ok_or(Fault::Busy)?;
        h.inspection = Some(Inspection {
            ticket,
            bytes: bytes.to_vec(),
            roots: p.roots,
        });
        Ok(Batch {
            ticket,
            count: p.binds,
            commands: p.bytes,
        })
    }

    pub(crate) fn adopt(&mut self, ticket: Ticket, roots: Vec<&[u8]>) -> Result<Batch, Fault> {
        let owner = ticket.binding;
        if self.binding(owner.actor) != Some(owner) {
            return Err(Fault::Stale);
        }
        let h = self.hydration.as_mut().ok_or(Fault::Busy)?;
        let mut inspection = h
            .inspection
            .take_if(|i| i.ticket == ticket)
            .ok_or(Fault::Stale)?;
        if roots.len() != inspection.roots.len() {
            return Err(invalid(ERR_DOM_OWNERSHIP_VIOLATION));
        }
        let mut base = self.dom.adoption_base(owner.actor).map_err(invalid)?;
        for root in roots {
            let mut r = RawDecoder::new(root);
            let name = r.read_str(MAX_SLOT_NAME_BYTES).map_err(invalid)?;
            let id = r.read_u32().map_err(invalid)?;
            if !inspection.roots.remove(&(name.to_owned(), id)) {
                return Err(invalid(ERR_DOM_OWNERSHIP_VIOLATION));
            }
            base.adopt_subtree(owner.actor, root)
                .map_err(|(code, index)| Fault::InvalidFrame { code, index })?;
        }
        let mut p = Projection {
            adoption: Some(Box::new(base)),
            csr: true,
            relay_enabled: true,
            ..Default::default()
        };
        p.intents = h.take_remaining(owner.actor);
        self.prepare_with(owner, ticket.turn, &inspection.bytes, p)
    }
}

// Zero denotes an effect. Positive widths describe contiguous store updates.
// A change of source list always ends a batch, even with the same batch ID.
fn replay_batches(bytes: &[u8]) -> Result<Vec<u32>, i32> {
    use wodget_dom_vocab::host::MAX_REPLAY_STEPS;
    let mut d = RawDecoder::new(bytes);
    let mut widths = Vec::new();
    let mut remaining = MAX_REPLAY_STEPS;
    for list in 0..2 {
        let count = d.read_count(remaining)?;
        remaining -= count;
        let mut last = 0;
        for _ in 0..count {
            match d.read_u8()? {
                0 if list == 1 => {
                    last = 0;
                    widths.push(0);
                }
                1 => {
                    let id = d.read_u32()?;
                    if id != 0 && last == id {
                        *widths.last_mut().ok_or(ERR_PROTOCOL)? += 1;
                    } else {
                        widths.push(1);
                    }
                    last = id;
                }
                _ => return Err(ERR_PROTOCOL),
            }
        }
    }
    d.finish()?;
    Ok(widths)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_order_breaks_at_effects_unnumbered_updates_and_source_boundaries() {
        let mut wire = vec![];
        for list in [&[1u32, 1][..], &[1, 1, 0, 0, u32::MAX, 1][..]] {
            wire.extend((list.len() as u32).to_le_bytes());
            for &id in list {
                if id == u32::MAX {
                    wire.push(0);
                } else {
                    wire.push(1);
                    wire.extend(id.to_le_bytes());
                }
            }
        }
        assert_eq!(replay_batches(&wire).unwrap(), [2, 2, 1, 1, 0, 1]);
        wire.push(0);
        assert!(replay_batches(&wire).is_err());
        assert!(replay_batches(&1025u32.to_le_bytes()).is_err());
    }
    #[test]
    fn held_budget_counts_cancellation_and_rejects_without_partial_charge() {
        let mut h = Hydrating {
            issued: MAX_EFFECT_ROWS - 1,
            held_bytes: MAX_DRAIN_BYTES - 16,
            ..Default::default()
        };
        h.ingest(0, vec![Intent::Cancel(9)]).unwrap();
        assert_eq!(
            h.ingest(0, vec![Intent::Cancel(10)]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(
            h.reserve(&[Command::Cancel(1), Command::Cancel(2)]),
            Err(ERR_LIMIT_EXCEEDED)
        );
        assert_eq!(h.held_rows, 0);
        h.reserve(&[Command::Cancel(1)]).unwrap();
        assert_eq!(h.held_bytes, MAX_DRAIN_BYTES);
        assert_eq!(h.reserve(&[Command::Cancel(2)]), Err(ERR_LIMIT_EXCEEDED));
    }
}
