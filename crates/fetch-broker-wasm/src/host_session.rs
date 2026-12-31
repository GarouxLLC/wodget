//! A synchronous DOM handoff. No callbacks or borrowed WASM input survive prepare.
//! The session exclusively owns its DOM namespace table, so immediate validation
//! cannot change the base of a pending delta.

mod hydration;
use crate::dom_broker::{
    DomBrokerState, InitDomSlotsInput, MAX_TRACKED_NODES, MAX_WFRM_BYTES, MAX_WFRM_PATCHES,
    OP_BIND_NODE, OP_REMOVE_NODE, PreparedFrame, SYNTH_ADOPT_NODE_ID_MIN,
};
use crate::host_effects::{Command, Delta, Effects, Intent, Target};
use crate::wire::ERR_LIMIT_EXCEEDED;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Binding {
    pub epoch: u64,
    pub actor: u32,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ticket {
    pub binding: Binding,
    pub turn: u64,
    pub serial: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    Stale,
    Busy,
    Exhausted,
    InvalidFrame { code: i32, index: u32 },
    ApplyFailed { index: u32, code: i32 },
    InvalidAck,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Batch {
    pub ticket: Ticket,
    pub count: u32,
    pub commands: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Publication {
    pub count: u32,
    pub telemetry: [u32; 7],
    pub metrics: FrameMetrics,
    pub effect_count: u32,
    // Only the broker's effect coordinator should consume these bytes.
    pub(crate) intents: Vec<u8>,
    pub(crate) commands: Vec<Command>,
    pub(crate) relays: Vec<crate::host_relay::Relay>,
}

/// Hook deltas belong to the current actor. Public totals combine the
/// latest published VDOM, action, render and state commit counters.
#[derive(Debug, PartialEq, Eq)]
pub struct FrameMetrics {
    pub render_delta: u32,
    pub commit_delta: u32,
    pub dom_commit: bool,
    pub reconcile: bool,
}

impl FrameMetrics {
    fn publish(previous: &mut [u32; 4], totals: &mut [u64; 4], frame: &PreparedFrame) -> Self {
        let [nodes, _, _, _, actions, renders, commits] = frame.telemetry;
        // A decreasing actor counter marks a reset. Count from zero again.
        let render_delta = renders.checked_sub(previous[2]).unwrap_or(renders);
        let commit_delta = commits.checked_sub(previous[3]).unwrap_or(commits);
        let dom_commit = frame.patch_count != 0;
        // Each actor contributes once. MAX_VEC_LEN * u32::MAX fits in
        // u64 and is exactly representable by a JavaScript Number.
        for ((total, old), next) in totals
            .iter_mut()
            .zip(previous)
            .zip([nodes, actions, renders, commits])
        {
            *total = *total - u64::from(*old) + u64::from(next);
            *old = next;
        }
        Self {
            render_delta,
            commit_delta,
            dom_commit,
            reconcile: dom_commit
                || frame.effect_count != 0
                || render_delta != 0
                || commit_delta != 0,
        }
    }
}

struct Pending {
    adoption: Option<Box<DomBrokerState>>,
    ticket: Ticket,
    frame: PreparedFrame,
    effects: Option<Delta>,
    relays: Vec<crate::host_relay::Relay>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ack {
    pub applied: u32,
    pub failure: Option<(u32, i32)>,
}

#[derive(Clone)]
struct Actor {
    generation: u64,
    next_turn: u64,
    published: [u32; 4],
}

pub struct HostSession {
    epoch: u64,
    serial: u64,
    actors: Vec<Actor>,
    totals: [u64; 4],
    dom: DomBrokerState,
    pending: Option<Pending>,
    pub(crate) effects: Effects,
    hydration: Option<hydration::Hydrating>,
    pub(crate) strict: bool,
    pub(crate) relay_enabled: bool,
    pub(crate) planned: bool,
    pub(crate) actor_names: Vec<String>,
    pub(crate) adapters: crate::host_wire::views::Adapters,
    #[cfg(any(not(feature = "candidate-core"), not(target_arch = "wasm32")))]
    pub(crate) editors: crate::host_wire::views::editor::Editors,
}

impl HostSession {
    pub fn bind(epoch: u64, slots: InitDomSlotsInput) -> Result<Self, i32> {
        let dom = DomBrokerState::new(slots)?;
        let actors = vec![
            Actor {
                generation: 1,
                next_turn: 1,
                published: [0; 4],
            };
            dom.actor_count()
        ];
        Ok(Self {
            epoch,
            serial: 0,
            actors,
            totals: [0; 4],
            dom,
            pending: None,
            effects: Effects::default(),
            hydration: None,
            strict: false,
            relay_enabled: false,
            planned: false,
            actor_names: Vec::new(),
            adapters: Default::default(),
            #[cfg(any(not(feature = "candidate-core"), not(target_arch = "wasm32")))]
            editors: Default::default(),
        })
    }

    pub fn dom(&self) -> &DomBrokerState {
        &self.dom
    }

    pub fn binding(&self, actor: u32) -> Option<Binding> {
        let slot = self.actors.get(actor as usize)?;
        self.dom.is_actor_live(actor as usize).then_some(Binding {
            epoch: self.epoch,
            actor,
            generation: slot.generation,
        })
    }

    // A failed ACK may have retired the logical row already. Only the
    // matching generation can still have its physical handles cleaned up.
    pub(crate) fn can_quarantine(&self, owner: Binding) -> bool {
        self.epoch == owner.epoch
            && !self.pending()
            && self
                .actors
                .get(owner.actor as usize)
                .is_some_and(|actor| actor.generation == owner.generation)
    }

    pub fn retire(&mut self, binding: Binding) -> bool {
        if self.binding(binding.actor) != Some(binding) {
            return false;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.ticket.binding == binding)
        {
            self.pending = None;
        }
        if let Some(h) = self.hydration.as_mut() {
            h.forget(binding.actor);
        }
        self.effects.retire(binding);
        self.dom.retire_actor(binding.actor as usize);
        self.dom.reset_actor_dom(binding.actor);
        true
    }

    pub fn prepare(&mut self, binding: Binding, turn: u64, bytes: &[u8]) -> Result<Batch, Fault> {
        self.prepare_with(binding, turn, bytes, Projection::default())
    }

    pub(crate) fn prepare_csr(
        &mut self,
        binding: Binding,
        turn: u64,
        bytes: &[u8],
        output: Vec<u8>,
    ) -> Result<Batch, Fault> {
        self.prepare_with(
            binding,
            turn,
            bytes,
            Projection {
                csr: true,
                relay_enabled: self.relay_enabled,
                prefix: output.len(),
                bytes: output,
                ..Projection::default()
            },
        )
    }

    fn prepare_with(
        &mut self,
        binding: Binding,
        turn: u64,
        bytes: &[u8],
        mut projection: Projection,
    ) -> Result<Batch, Fault> {
        projection.descriptors = self.planned;
        let idx = binding.actor as usize;
        if self.binding(binding.actor) != Some(binding) || self.actors[idx].next_turn != turn {
            return Err(Fault::Stale);
        }
        if self.pending()
            || (self.holding()
                && projection.adoption.is_none()
                && !self
                    .hydration
                    .as_ref()
                    .is_some_and(|h| !h.failed && h.replacing.contains(&binding.actor)))
        {
            return Err(Fault::Busy);
        }
        if self.serial == u64::MAX || turn == u64::MAX {
            self.retire(binding);
            return Err(Fault::Exhausted);
        }
        let adoption = projection.adoption.take();
        projection.binding = adoption.is_some();
        let base = adoption.as_deref().unwrap_or(&self.dom);
        let require_adopted = projection.binding || base.has_adopted_in_ns(binding.actor);
        let frame = match base.prepare_frame(
            binding.actor,
            bytes,
            require_adopted,
            Some(&mut projection),
        ) {
            Ok(f) => f,
            Err((code, index)) => {
                if !projection.binding || code != crate::dom_broker::ERR_DOM_HYDRATION_MISMATCH {
                    self.retire(binding);
                }
                return Err(Fault::InvalidFrame { code, index });
            }
        };
        let effects = if projection.intents.is_empty() {
            None
        } else {
            match self.effects.prepare(binding, &projection.intents) {
                Ok(delta) => Some(delta),
                Err((code, index)) => {
                    self.retire(binding);
                    return Err(Fault::InvalidFrame { code, index });
                }
            }
        };
        // Refuse over-budget held work before exposing any browser write.
        if let Some(effects) = &effects
            && let Some(h) = self.hydration.as_mut().filter(|h| !h.live)
            && let Err(code) = h.reserve(&effects.commands)
        {
            self.retire(binding);
            return Err(Fault::InvalidFrame { code, index: 0 });
        }
        self.serial += 1;
        let ticket = Ticket {
            binding,
            turn,
            serial: self.serial,
        };
        let count = frame.patch_count;
        self.pending = Some(Pending {
            adoption,
            ticket,
            frame,
            effects,
            relays: projection.relays,
        });
        Ok(Batch {
            ticket,
            count,
            commands: projection.bytes,
        })
    }

    pub(crate) fn register_routes(
        &mut self,
        bytes: &[u8],
        tables: crate::host_transport::response::Tables,
    ) -> Result<(), i32> {
        self.effects.routes(bytes, tables)
    }

    pub(crate) fn register_hosts(
        &mut self,
        ops: &std::collections::BTreeMap<usize, (u8, String)>,
    ) -> bool {
        self.effects.register(ops)
    }
    pub(crate) fn body(
        &mut self,
        id: u32,
        seq: u64,
        phase: u8,
        data: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<bool, i32> {
        if self.pending() {
            return Err(crate::host_wire::ERR_PROTOCOL);
        }
        if !self.effects.accepts(id, seq)? {
            return Ok(false);
        }
        if !self.effects.body(id, phase, data, out) {
            return Err(crate::host_wire::ERR_PROTOCOL);
        }
        self.effects.advance(id);
        Ok(true)
    }
    pub(crate) fn response(
        &mut self,
        id: u32,
        seq: u64,
        attempt: u32,
        observation: crate::host_transport::response::Observation<'_>,
        out: &mut Vec<u8>,
    ) -> Result<bool, i32> {
        if self.pending() {
            return Err(crate::host_wire::ERR_PROTOCOL);
        }
        if !self.effects.accepts(id, seq)? {
            return Ok(false);
        }
        self.effects.response(id, attempt, observation, out)?;
        self.effects.advance(id);
        Ok(true)
    }
    pub(crate) fn observe_effect(
        &mut self,
        handle: u32,
        seq: u64,
        event: u8,
        attempt: u32,
    ) -> Result<Option<Target>, i32> {
        if self.pending() {
            return Err(crate::host_wire::ERR_PROTOCOL);
        }
        if !self.effects.accepts(handle, seq)? {
            return Ok(None);
        }
        let target = self
            .effects
            .observe(handle, event, attempt)
            .ok_or(crate::host_wire::ERR_PROTOCOL)?;
        self.effects.advance(handle);
        Ok(Some(target))
    }
    pub(crate) fn effect_count(&self) -> usize {
        self.effects.len()
    }

    /// The last published counters, even during a pending write or
    /// after an individual actor retires. A read never advances a turn.
    pub fn published_totals(&self) -> [u64; 4] {
        self.totals
    }

    pub(crate) fn applying(&self, ticket: Ticket) -> bool {
        self.pending.as_ref().is_some_and(|p| p.ticket == ticket)
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
            || self
                .hydration
                .as_ref()
                .is_some_and(|h| h.inspection.is_some())
    }
    pub(crate) fn live_effect(&self, id: u32) -> bool {
        self.effects.contains(id)
    }

    pub(crate) fn next_turn(&self, actor: u32) -> u64 {
        self.actors[actor as usize].next_turn
    }

    pub fn finish(&mut self, ticket: Ticket, result: Ack) -> Result<Publication, Fault> {
        let current = self
            .pending
            .take_if(|p| p.ticket == ticket)
            .ok_or(Fault::Stale)?;
        let frame = current.frame;
        if result.failure.is_some() || result.applied != frame.patch_count {
            self.retire(ticket.binding);
            return match result.failure {
                Some((index, code)) if index == result.applied && index < frame.patch_count => {
                    Err(Fault::ApplyFailed { index, code })
                }
                _ => Err(Fault::InvalidAck),
            };
        }
        let actor = ticket.binding.actor;
        let metrics = FrameMetrics::publish(
            &mut self.actors[actor as usize].published,
            &mut self.totals,
            &frame,
        );
        if let Some(base) = current.adoption {
            self.dom.publish_adoption(actor, *base);
        }
        frame.delta.commit(&mut self.dom);
        let mut commands = current
            .effects
            .map(|delta| self.effects.commit(delta))
            .unwrap_or_default();
        let mut relays = current.relays;
        if let Some(h) = self.hydration.as_mut().filter(|h| !h.live) {
            h.held.or_default(actor).append(&mut commands);
            h.ready.insert(actor);
            relays.clear();
        }
        self.actors[actor as usize].next_turn += 1;
        Ok(Publication {
            count: frame.patch_count,
            telemetry: frame.telemetry,
            metrics,
            effect_count: frame.effect_count,
            intents: frame.intents,
            commands,
            relays,
        })
    }
}

// The envelope adds a u16 tag, a u32 length and source index, and at most one
// release count per patch. A node can be released only once unless recreated.
// At most MAX_TRACKED_NODES old and MAX_WFRM_PATCHES new nodes can be released.
pub const MAX_COMMAND_BYTES: usize =
    MAX_WFRM_BYTES + 14 * MAX_WFRM_PATCHES + 4 * (MAX_TRACKED_NODES + MAX_WFRM_PATCHES);

#[derive(Default)]
pub(crate) struct Projection {
    pub(crate) csr: bool,
    descriptors: bool,
    inspect: bool,
    binding: bool,
    adoption: Option<Box<DomBrokerState>>,
    binds: u32,
    roots: crate::host_table::Rows<u32, String>,
    pub(crate) intents: Vec<Intent>,
    pub(crate) relay_enabled: bool,
    pub(crate) relays: Vec<crate::host_relay::Relay>,
    // The wire layer may lend us its output with space for a ticket.
    // Native and inspection callers use an empty prefix.
    prefix: usize,
    bytes: Vec<u8>,
}

impl Projection {
    pub(crate) fn command(
        &mut self,
        index: u32,
        tag: u8,
        start: usize,
        operands: &[u8],
        tail_bytes: usize,
        releases: &[u32],
    ) -> Result<(), i32> {
        // Synthetic SSR nodes (e.g. separators between adjacent text nodes)
        // belong to the adoption tree but never have actor-visible handles.
        if matches!(tag, OP_BIND_NODE | OP_REMOVE_NODE)
            && crate::dom_broker::RawDecoder::new(operands).read_u32()? >= SYNTH_ADOPT_NODE_ID_MIN
        {
            return Err(crate::dom_broker::ERR_DOM_OWNERSHIP_VIOLATION);
        }
        let index = if self.inspect {
            if !matches!(tag, 14 | 15 | 17) {
                return Ok(());
            }
            if tag != 15 {
                use crate::dom_broker::{MAX_SLOT_NAME_BYTES, RawDecoder};
                let mut d = RawDecoder::new(operands);
                let id = d.read_u32()?;
                let actor = d.read_u32()?;
                let name = if tag == 14 {
                    format!("a{actor}")
                } else {
                    d.read_str(MAX_SLOT_NAME_BYTES)?.to_owned()
                };
                // One actor namespace cannot bind a root ID twice.
                if self.roots.contains_key(&id) {
                    return Err(crate::dom_broker::ERR_DOM_OWNERSHIP_VIOLATION);
                }
                self.roots.insert(id, name);
            }
            self.binds += 1;
            self.binds - 1
        } else {
            index
        };
        if self.csr && !self.binding && matches!(tag, 14 | 15 | 17) {
            return Err(crate::dom_broker::ERR_DOM_UNSUPPORTED_OP);
        }
        let attribute = if !self.descriptors {
            None
        } else if tag == 7 {
            let mut d = crate::dom_broker::RawDecoder::new(operands);
            d.read_u32()?;
            let event = d.read_str(crate::dom_broker::MAX_WFRM_STR_BYTES)?;
            d.read_u32()?;
            let flags = d.read_u8()?;
            Some(match event {
                _ if flags & 4 != 0 => 1,
                "input" | "change" => 1,
                "keydown" | "keyup" => 2,
                s if s.starts_with("pointer") || s == "click" => 3,
                "toggle" => 4,
                "cancel" => 5,
                _ => 0,
            })
        } else if matches!(tag, 4 | 5) {
            let mut d = crate::dom_broker::RawDecoder::new(operands);
            d.read_u32()?;
            let key = d.read_str(wodget_dom_vocab::MAX_ATTR_NAME_BYTES)?;
            let value = if tag == 4 {
                d.read_str(crate::dom_broker::MAX_WFRM_STR_BYTES)?
            } else {
                ""
            };
            Some(wodget_dom_vocab::host::attribute(key, value))
        } else {
            None
        };
        // The DOM delta removes the entire subtree. Only project handles the
        // shell actually owns, preserving the root-first traversal order.
        let handles = releases
            .iter()
            .copied()
            .filter(|id| *id < SYNTH_ADOPT_NODE_ID_MIN);
        let count = handles.clone().count();
        let extra = if tag == OP_REMOVE_NODE {
            4 + count * 4
        } else {
            usize::from(attribute.is_some())
        };
        use wodget_dom_vocab::host::{MIN_TEXT_REF_BYTES, RANGED_COMMANDS, TEXT_REF};
        let by_ref = tail_bytes >= MIN_TEXT_REF_BYTES;
        let wire_tag = u16::from(tag)
            | if by_ref { TEXT_REF } else { 0 }
            | if attribute.is_some() {
                wodget_dom_vocab::host::DESCRIPTOR
            } else {
                0
            };
        let prefix = if by_ref {
            // Replace the final counted string with a pair of u32 values.
            // Keep earlier operands (including the listener) verbatim.
            if !RANGED_COMMANDS.contains(&tag) {
                return Err(crate::dom_broker::ERR_DOM_UNSUPPORTED_OP);
            }
            operands
                .len()
                .checked_sub(4 + tail_bytes)
                .ok_or(ERR_LIMIT_EXCEEDED)?
        } else {
            operands.len()
        };
        let body = 4 + prefix + extra + if by_ref { 8 } else { 0 };
        let size = body + 6;
        if size > MAX_COMMAND_BYTES - (self.bytes.len() - self.prefix) {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        self.bytes
            .try_reserve(size)
            .map_err(|_| ERR_LIMIT_EXCEEDED)?;
        self.bytes.extend_from_slice(&wire_tag.to_le_bytes());
        self.bytes.extend_from_slice(&(body as u32).to_le_bytes());
        self.bytes.extend_from_slice(&index.to_le_bytes());
        self.bytes.extend_from_slice(&operands[..prefix]);
        if by_ref {
            // The frame length and all positions fit in MAX_WFRM_BYTES.
            self.bytes
                .extend_from_slice(&((start + prefix + 4) as u32).to_le_bytes());
            self.bytes
                .extend_from_slice(&(tail_bytes as u32).to_le_bytes());
        }
        if let Some(kind) = attribute {
            self.bytes.push(kind)
        }
        if tag == OP_REMOVE_NODE {
            self.bytes.extend_from_slice(&(count as u32).to_le_bytes());
            for id in handles {
                self.bytes.extend_from_slice(&id.to_le_bytes());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hydrated_removal_projects_only_bound_handles_in_order() {
        let mut projection = Projection::default();
        let ids = [17, SYNTH_ADOPT_NODE_ID_MIN, 20, u32::MAX, 19];
        projection
            .command(2, OP_REMOVE_NODE, 0, &17u32.to_le_bytes(), 0, &ids)
            .unwrap();
        let mut expected = u16::from(OP_REMOVE_NODE).to_le_bytes().to_vec();
        // Body length, command index, target, handle count, handles.
        for word in [24u32, 2, 17, 3, 17, 20, 19] {
            expected.extend_from_slice(&word.to_le_bytes());
        }
        assert_eq!(projection.bytes, expected);
    }

    #[test]
    fn synthetic_nodes_cannot_be_bound_or_removed_directly() {
        for tag in [OP_BIND_NODE, OP_REMOVE_NODE] {
            let mut projection = Projection::default();
            let id = SYNTH_ADOPT_NODE_ID_MIN;
            assert_eq!(
                projection.command(0, tag, 0, &id.to_le_bytes(), 0, &[id]),
                Err(crate::dom_broker::ERR_DOM_OWNERSHIP_VIOLATION)
            );
            assert!(projection.bytes.is_empty());
        }
    }
}
