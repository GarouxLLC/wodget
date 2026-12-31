//! Portable projection only. No local values in actor IR, WFRM or relay data.
use super::*;
use actor_wasm_runtime::{
    ir_bin::{self, TelemetryStats, encode::encode_response_frame},
    vdom::VdomEngine,
    vm::Vm,
};
use fetch_broker_wasm::{
    dom_broker::{DomBrokerState, DomSlotDecl, InitDomSlotsInput, SHARED_MULTI_ACTOR_SENTINEL},
    host_session::{Ack, HostSession, Ticket as HostTicket},
};

#[derive(Clone)]
struct View {
    vm: Vm,
    dom: VdomEngine,
    index: usize,
}
enum Gate {
    Immediate(DomBrokerState, u32),
    Staged(Box<HostSession>, u32, u64),
}
enum Candidate {
    Immediate(DomBrokerState),
    Staged(HostTicket),
}
pub(super) struct Renderer {
    view: View,
    gate: Gate,
    pending: Option<(View, Candidate)>,
}
impl Renderer {
    pub fn load(p: &package::Placement, wir: &[u8], epoch: u64) -> Result<Self> {
        let program = ir_bin::decode_program(wir).map_err(|_| Error::Pairing)?;
        let shared = p.path == Path::Shared;
        let index = if shared { p.actor as usize } else { 0 };
        if !program.operations.is_empty()
            || !program.data_stores.is_empty()
            || program.actors.iter().any(|a| !a.resources.is_empty())
            || (shared && !program.actors.iter().map(|a| &a.name).eq(&p.slots))
            || (!shared && program.actors.len() != 1)
        {
            return Err(Error::Pairing);
        }
        let mut vm = Vm::new(program);
        let mut dom = VdomEngine::new_for_program(&vm.program);
        if !shared {
            if vm.bind_isolated_actor(p.actor, &p.slots[p.actor as usize]) < 0 {
                return Err(Error::Pairing);
            }
            dom.set_isolated_actor(Some(p.actor));
        }
        if vm.take_last_error().is_some() {
            return Err(Error::Pairing);
        }
        let init = InitDomSlotsInput {
            actor_count: p.slots.len(),
            nested_pairs: vec![],
            slots: p
                .slots
                .iter()
                .enumerate()
                .map(|(i, name)| DomSlotDecl {
                    actor_idx: i,
                    slot_id: i,
                    parent_slot: None,
                    slot_name: name.clone(),
                })
                .collect(),
        };
        let gate = if p.path == Path::Staged {
            Gate::Staged(
                Box::new(HostSession::bind(epoch, init).map_err(|_| Error::Pairing)?),
                p.actor,
                1,
            )
        } else {
            Gate::Immediate(
                DomBrokerState::new(init).map_err(|_| Error::Pairing)?,
                if shared {
                    SHARED_MULTI_ACTOR_SENTINEL
                } else {
                    p.actor
                },
            )
        };
        Ok(Self {
            view: View { vm, dom, index },
            gate,
            pending: None,
        })
    }
    /// Apply a portable projection action to a speculative VM and DOM.
    /// Only the side channel holds its corresponding local roots.
    pub fn prepare(&mut self, action: Option<&str>) -> Result<(Vec<u8>, u32)> {
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        let mut candidate = self.view.clone();
        let View { vm, dom, index } = &mut candidate;
        let patches = if let Some(name) = action {
            if !vm.program.actors[*index]
                .actions
                .iter()
                .any(|a| a.name == name && a.params.is_empty())
            {
                return Err(Error::Render);
            }
            vm.dispatch_action(*index, name, vec![]);
            dom.try_render_dirty(vm)
        } else {
            dom.try_mount_all(vm)
        }
        .map_err(|_| Error::Render)?;
        if vm.take_last_error().is_some()
            || !vm.take_effects().is_empty()
            || !vm.pending_effects.is_empty()
        {
            return Err(Error::Render);
        }
        let stats = TelemetryStats {
            vdom_nodes_live: dom.live_node_count,
            patches_emitted: patches.len() as u32,
            actions_total: vm.actions_total,
            renders_total: dom.renders_total,
            state_commits_total: vm.state_commits_total,
            ..Default::default()
        };
        let bytes = encode_response_frame(&patches, &[], stats);
        let (delta, bytes, count) = match &mut self.gate {
            Gate::Immediate(base, actor) => {
                let mut next = base.clone();
                let count = next
                    .validate_frame(*actor, &bytes)
                    .map_err(|_| Error::Render)?;
                (Candidate::Immediate(next), bytes, count)
            }
            Gate::Staged(host, actor, turn) => {
                let binding = host.binding(*actor).ok_or(Error::Closed)?;
                let batch = host
                    .prepare(binding, *turn, &bytes)
                    .map_err(|_| Error::Closed)?;
                *turn = turn.checked_add(1).ok_or(Error::Closed)?;
                (Candidate::Staged(batch.ticket), batch.commands, batch.count)
            }
        };
        self.pending = Some((candidate, delta));
        Ok((bytes, count))
    }
    pub fn finish(&mut self, accepted: bool, applied: u32) -> bool {
        let Some((view, candidate)) = self.pending.take() else {
            return false;
        };
        let ok = match (&mut self.gate, candidate) {
            (Gate::Immediate(base, _), Candidate::Immediate(next)) => {
                if accepted {
                    *base = next;
                }
                true
            }
            (Gate::Staged(host, _, _), Candidate::Staged(t)) => host
                .finish(
                    t,
                    Ack {
                        applied,
                        failure: (!accepted).then_some((applied, -1)),
                    },
                )
                .is_ok(),
            _ => false,
        };
        if ok && accepted {
            self.view = view;
        }
        ok
    }
}
