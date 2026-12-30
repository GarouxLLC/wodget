//! Mount-local replay and adoption. The one active inspection is read-only.
//! Never expose a normal command batch until all observed roots validate.
mod replay;
use super::*;
use crate::dom_broker::{ERR_DOM_OWNERSHIP_VIOLATION, MAX_SLOT_NAME_BYTES, RawDecoder};
use crate::host_table::Rows;
use crate::host_wire::ERR_PROTOCOL;
use std::collections::BTreeSet;
use wodget_dom_vocab::host::{MAX_DRAIN_BYTES, MAX_EDIT_BYTES, MAX_EDIT_ROWS, MAX_EFFECT_ROWS};

pub(super) struct Inspection {
    ticket: Ticket,
    bytes: Vec<u8>,
    roots: Rows<u32, String>,
    expected: Vec<u8>,
}

struct ReplayPlan {
    actor: u32,
    widths: Vec<u32>,
    next: usize,
    admitted: bool,
}

#[derive(Default)]
pub(super) struct Hydrating {
    pub(super) strict: bool,
    pub(super) live: bool,
    pub(super) failed: bool,
    // Each observation replaces the prior journal. Only the final snapshot
    // taken after preload can authorize a strict release.
    edit_phase: u8,
    pub(super) ready: BTreeSet<u32>,
    pub(super) replacing: BTreeSet<u32>,
    pub(super) inspection: Option<Inspection>,
    pub(super) held: Rows<u32, Vec<Command>>,
    // Local IDs index held effects. Order uses the monotone insertion
    // serial for replay entries with a permitted missing effect ID.
    pending: Rows<(u32, u32), (usize, Intent)>,
    // At most one actor's replay is active. Each accepted response frame
    // consumes one delivery. Inspection cannot skip a scheduled response.
    replay: Option<ReplayPlan>,
    // Strict mounts preflight every actor before accepting the first
    // prepare frame. Each slot contributes at most MAX_REPLAY_STEPS widths.
    // Move the widths into the active cursor as each actor starts.
    strict_plans: Vec<Option<Vec<u32>>>,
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
        if self.replay.as_ref().is_some_and(|p| p.actor == actor) {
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
    pub(crate) fn edits_ready(&self) -> bool {
        !self.strict
            || self
                .hydration
                .as_ref()
                .is_some_and(|h| !h.failed && h.edit_phase == 3)
    }

    /// The browser owns the live controls and supplies UTF-8 byte lengths.
    /// Rejecting any stage is terminal even if the host drops the reply.
    pub(crate) fn check_edits(&mut self, input: &[u8]) -> Result<u32, i32> {
        let h = self.hydration.as_mut().ok_or(ERR_PROTOCOL)?;
        if !h.strict || h.live || h.failed {
            return Err(ERR_PROTOCOL);
        }
        h.failed = true;
        let [phase, a, b, c, d, rows @ ..] = input else {
            return Err(ERR_PROTOCOL);
        };
        if *phase != h.edit_phase + 1 || *phase > 3 || h.ready.len() != self.actors.len() {
            return Err(ERR_PROTOCOL);
        }
        let count = u32::from_le_bytes([*a, *b, *c, *d]);
        if count > MAX_EDIT_ROWS {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        if rows.len() != count as usize * 5 {
            return Err(ERR_PROTOCOL);
        }
        let mut total = 0u32;
        for &[kind, a, b, c, d] in rows.as_chunks::<5>().0 {
            let len = u32::from_le_bytes([a, b, c, d]);
            let cost = match kind {
                0 => len.max(16),            // text
                1 => len.saturating_add(16), // selected option values
                2 if len == 0 => 32,         // radio or checkbox
                _ => return Err(ERR_PROTOCOL),
            };
            total = total.saturating_add(cost);
        }
        if total > MAX_EDIT_BYTES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        h.edit_phase = *phase;
        h.failed = false;
        Ok(total)
    }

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
                h.replay = None;
                h.strict_plans.clear();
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
        if self.pending() {
            return Err(Fault::Busy);
        }
        Ok(())
    }
    pub(crate) fn can_replace(&self, owner: Binding) -> bool {
        self.pending.is_none()
            && self.binding(owner.actor) == Some(owner)
            && self.hydration.as_ref().is_some_and(|h| {
                !h.live
                    && !h.failed
                    && !h.strict
                    && !h.ready.contains(&owner.actor)
                    && !h.replacing.contains(&owner.actor)
                    && h.inspection
                        .as_ref()
                        .is_none_or(|i| i.ticket.binding == owner)
            })
    }
    pub(crate) fn replace(&mut self, owner: Binding, slot: u32) -> Option<Binding> {
        if owner.actor != slot || !self.can_replace(owner) {
            return None;
        }
        let h = self.hydration.as_mut()?;
        h.replacing.insert(slot);
        h.forget(slot);
        self.dom.reset_actor_dom(slot);
        self.effects.retire(owner);
        let actor = &mut self.actors[slot as usize];
        actor.generation = actor.generation.checked_add(1)?;
        actor.next_turn = 1;
        // Replacement precedes readiness. A replay observation alone
        // must never have contributed to the published totals.
        debug_assert_eq!(actor.published, [0; 4]);
        self.binding(slot)
    }
    pub(crate) fn plan_replay(
        &mut self,
        owner: Binding,
        turn: u64,
        bytes: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<bool, i32> {
        self.require_hold(owner, turn).map_err(|_| ERR_PROTOCOL)?;
        let h = self.hydration.as_mut().ok_or(ERR_PROTOCOL)?;
        if h.replay.is_some() || (h.strict && h.strict_plans.len() != owner.actor as usize) {
            return Err(ERR_PROTOCOL);
        }
        let widths = match replay_batches(bytes, h.strict) {
            Ok(widths) => widths,
            Err(PlanError::Wire(code)) => return Err(code),
            Err(PlanError::Batch {
                id,
                inconsistent_tx,
            }) => {
                out.push(u8::from(inconsistent_tx));
                out.extend(id.to_le_bytes());
                return Ok(false);
            }
        };
        out.extend((widths.len() as u32).to_le_bytes());
        for width in &widths {
            out.extend(width.to_le_bytes());
        }
        if h.strict {
            h.strict_plans.push(Some(widths));
        } else {
            h.replay = Some(ReplayPlan::new(owner.actor, widths));
        }
        Ok(true)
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
        if h.replay
            .as_ref()
            .is_some_and(|plan| plan.actor != owner.actor || !plan.admitted)
        {
            return Err(Fault::Busy);
        }
        let initial = if h.strict && h.replay.is_none() {
            if h.strict_plans.len() != self.actors.len() || h.ready.len() != owner.actor as usize {
                return Err(Fault::Busy);
            }
            Some(
                h.strict_plans[owner.actor as usize]
                    .take()
                    .ok_or(Fault::Busy)?,
            )
        } else {
            None
        };
        h.ingest(owner.actor, p.intents).map_err(invalid)?;
        if let Some(plan) = &mut h.replay {
            plan.next += 1;
            plan.admitted = false;
        } else if let Some(widths) = initial {
            h.replay = Some(ReplayPlan::new(owner.actor, widths));
        }
        Ok(frame.telemetry)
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
            .as_ref()
            .is_none_or(|p| p.actor != owner.actor || p.next != p.widths.len())
        {
            return Err(Fault::Busy);
        }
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
        h.replay = None;
        h.inspection = Some(Inspection {
            ticket,
            bytes: bytes.to_vec(),
            roots: p.roots,
            expected: p.bytes.clone(),
        });
        Ok(Batch {
            ticket,
            count: p.binds,
            commands: p.bytes,
        })
    }

    pub(crate) fn expected_dom(&self, ticket: Ticket) -> Option<&[u8]> {
        let inspection = self.hydration.as_ref()?.inspection.as_ref()?;
        (inspection.ticket == ticket).then_some(&inspection.expected)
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
            if inspection.roots.remove(&id).as_deref() != Some(name) {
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

impl ReplayPlan {
    fn new(actor: u32, widths: Vec<u32>) -> Self {
        Self {
            actor,
            widths,
            next: 0,
            admitted: false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PlanError {
    Wire(i32),
    Batch { id: u32, inconsistent_tx: bool },
}

impl From<i32> for PlanError {
    fn from(code: i32) -> Self {
        Self::Wire(code)
    }
}

// Zero denotes an effect. Positive widths describe contiguous store updates.
// A change of source list always ends a batch, even with the same batch ID.
fn replay_batches(bytes: &[u8], strict: bool) -> Result<Vec<u32>, PlanError> {
    use wodget_dom_vocab::host::MAX_REPLAY_STEPS;
    let mut d = RawDecoder::new(bytes);
    let mut widths = Vec::new();
    let mut remaining = MAX_REPLAY_STEPS;
    let mut seen = BTreeSet::new();
    for list in 0..2 {
        let count = d.read_count(remaining)?;
        remaining -= count;
        let mut last = 0;
        let mut transaction = 0;
        for _ in 0..count {
            match d.read_u8()? {
                0 if list == 1 => {
                    last = 0;
                    widths.push(0);
                }
                1 => {
                    let id = d.read_u32()?;
                    // A zero transaction means absent. Explicit IDs are
                    // positive, so presence must agree as well as value.
                    let tx = if strict { d.read_u32()? } else { 0 };
                    if id != 0 && last == id {
                        if tx != transaction {
                            return Err(PlanError::Batch {
                                id,
                                inconsistent_tx: true,
                            });
                        }
                        *widths.last_mut().ok_or(ERR_PROTOCOL)? += 1;
                    } else {
                        if strict && id != 0 && !seen.insert(id) {
                            return Err(PlanError::Batch {
                                id,
                                inconsistent_tx: false,
                            });
                        }
                        widths.push(1);
                    }
                    last = id;
                    transaction = tx;
                }
                _ => return Err(ERR_PROTOCOL.into()),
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
        assert_eq!(replay_batches(&wire, false).unwrap(), [2, 2, 1, 1, 0, 1]);
        wire.push(0);
        assert!(replay_batches(&wire, false).is_err());
        assert!(replay_batches(&1025u32.to_le_bytes(), false).is_err());
    }
    #[test]
    fn strict_batches_end_at_effects_and_list_boundaries_and_share_a_step_budget() {
        let row = [1, 5, 0, 0, 0, 2, 0, 0, 0];
        let split = PlanError::Batch {
            id: 5,
            inconsistent_tx: false,
        };
        let mut two_lists = 1u32.to_le_bytes().to_vec();
        two_lists.extend(row);
        two_lists.extend(1u32.to_le_bytes());
        two_lists.extend(row);
        assert_eq!(replay_batches(&two_lists, true), Err(split));
        let mut separated = vec![0; 4];
        separated.extend(3u32.to_le_bytes());
        separated.extend(row);
        separated.push(0);
        separated.extend(row);
        assert_eq!(
            replay_batches(&separated, true),
            Err(PlanError::Batch {
                id: 5,
                inconsistent_tx: false
            })
        );

        let mut limit = 1u32.to_le_bytes().to_vec();
        limit.extend(row);
        limit.extend(1023u32.to_le_bytes());
        limit.extend([0; 1023]);
        let widths = replay_batches(&limit, true).unwrap();
        assert_eq!(widths.len(), 1024);
        assert_eq!(widths[0], 1);
        assert!(widths[1..].iter().all(|&w| w == 0));
        limit[13..17].copy_from_slice(&1024u32.to_le_bytes());
        limit.push(0);
        assert_eq!(
            replay_batches(&limit, true),
            Err(PlanError::Wire(ERR_LIMIT_EXCEEDED))
        );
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
