//! AI-04: Per-actor lifecycle, scope retirement, invocation cancellation, and
//! non-resurrection state machine with ghost event history.
use vstd::prelude::*;

verus! {

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum LifecycleEvent {
    Spawn { inv_id: usize, actor_idx: usize, scope_slot: usize, generation: usize },
    Deliver { inv_slot: usize, actor_idx: usize },
    Cancel { inv_slot: usize, actor_idx: usize },
    RetireScope { actor_idx: usize, scope_slot: usize },
    RetireActor { actor_idx: usize },
    AdvanceGeneration { actor_idx: usize, new_generation: usize },
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct ActorSlot {
    pub alive: bool,
    pub generation: usize,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct ScopeSlot {
    pub actor_idx: usize,
    pub scope_id: usize,
    pub alive: bool,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct InvocationSlot {
    pub id: usize,
    pub actor_idx: usize,
    pub scope_slot: usize,
    pub generation: usize,
    pub live: bool,
    pub cancelled: bool,
}

pub open spec fn actor_retired_in_history(history: Seq<LifecycleEvent>, actor_idx: usize) -> bool {
    exists|k: int|
        0 <= k < history.len() && (#[trigger] history[k]) == (LifecycleEvent::RetireActor { actor_idx })
}

pub open spec fn cancelled_count(invs: Seq<InvocationSlot>) -> nat
    decreases invs.len(),
{
    if invs.len() == 0 {
        0
    } else {
        cancelled_count(invs.drop_last()) + if invs.last().cancelled { 1nat } else { 0nat }
    }
}

proof fn lemma_cancelled_count_le_len(invs: Seq<InvocationSlot>)
    ensures
        cancelled_count(invs) <= invs.len(),
    decreases invs.len(),
{
    if invs.len() > 0 {
        lemma_cancelled_count_le_len(invs.drop_last());
    }
}

proof fn lemma_cancelled_count_push(invs: Seq<InvocationSlot>, inv: InvocationSlot)
    ensures
        cancelled_count(invs.push(inv)) == cancelled_count(invs) + if inv.cancelled { 1nat } else { 0nat },
{
    let pushed = invs.push(inv);
    assert(pushed.drop_last() =~= invs);
    assert(pushed.last() == inv);
}

proof fn lemma_cancelled_count_update_same(
    invs: Seq<InvocationSlot>,
    idx: int,
    new_inv: InvocationSlot,
)
    requires
        0 <= idx < invs.len(),
        invs[idx].cancelled == new_inv.cancelled,
    ensures
        cancelled_count(invs.update(idx, new_inv)) == cancelled_count(invs),
    decreases invs.len(),
{
    let updated = invs.update(idx, new_inv);
    if idx == invs.len() - 1 {
        assert(updated.drop_last() =~= invs.drop_last());
        assert(updated.last() == new_inv);
    } else {
        assert(updated.drop_last() =~= invs.drop_last().update(idx, new_inv));
        assert(updated.last() == invs.last());
        lemma_cancelled_count_update_same(invs.drop_last(), idx, new_inv);
    }
}

proof fn lemma_cancelled_count_set_cancelled(
    invs: Seq<InvocationSlot>,
    idx: int,
    new_inv: InvocationSlot,
)
    requires
        0 <= idx < invs.len(),
        !invs[idx].cancelled,
        new_inv.cancelled,
    ensures
        cancelled_count(invs.update(idx, new_inv)) == cancelled_count(invs) + 1,
        cancelled_count(invs) < invs.len(),
    decreases invs.len(),
{
    let updated = invs.update(idx, new_inv);
    if idx == invs.len() - 1 {
        lemma_cancelled_count_le_len(invs.drop_last());
        assert(updated.drop_last() =~= invs.drop_last());
        assert(updated.last() == new_inv);
    } else {
        assert(updated.drop_last() =~= invs.drop_last().update(idx, new_inv));
        assert(updated.last() == invs.last());
        lemma_cancelled_count_set_cancelled(invs.drop_last(), idx, new_inv);
    }
}

/// Verified per-actor lifecycle state machine. Private fields prevent callers
/// from forging liveness, resurrecting retired actors, or fabricating history.
pub struct LifecycleMachine {
    actors: Vec<ActorSlot>,
    scopes: Vec<ScopeSlot>,
    invocations: Vec<InvocationSlot>,
    next_id: usize,
    cancel_count: usize,
    history: Ghost<Seq<LifecycleEvent>>,
}

/// Frame condition stating that actor `b`'s actor slot, all of its scopes, and
/// all of its invocations are completely unchanged between two machine states.
pub open spec fn actor_state_unchanged(
    before: &LifecycleMachine,
    after: &LifecycleMachine,
    b: int,
) -> bool {
    0 <= b < before.actors_view().len()
        && before.actors_view().len() == after.actors_view().len()
        && before.actors_view()[b] == after.actors_view()[b]
        && before.scopes_view().len() == after.scopes_view().len()
        && (forall|s: int|
            0 <= s < before.scopes_view().len() && (#[trigger] before.scopes_view()[s]).actor_idx == b
                ==> after.scopes_view()[s] == before.scopes_view()[s])
        && (forall|s: int|
            0 <= s < after.scopes_view().len() && (#[trigger] after.scopes_view()[s]).actor_idx == b
                ==> s < before.scopes_view().len() && after.scopes_view()[s] == before.scopes_view()[s])
        && before.invocations_view().len() == after.invocations_view().len()
        && (forall|k: int|
            0 <= k < before.invocations_view().len()
                && (#[trigger] before.invocations_view()[k]).actor_idx == b
                ==> after.invocations_view()[k] == before.invocations_view()[k])
        && (forall|k: int|
            0 <= k < after.invocations_view().len()
                && (#[trigger] after.invocations_view()[k]).actor_idx == b
                ==> k < before.invocations_view().len()
                    && after.invocations_view()[k] == before.invocations_view()[k])
}

impl LifecycleMachine {
    pub closed spec fn actors_view(&self) -> Seq<ActorSlot> {
        self.actors@
    }

    pub closed spec fn scopes_view(&self) -> Seq<ScopeSlot> {
        self.scopes@
    }

    pub closed spec fn invocations_view(&self) -> Seq<InvocationSlot> {
        self.invocations@
    }

    pub closed spec fn next_id_view(&self) -> usize {
        self.next_id
    }

    pub closed spec fn cancel_count_view(&self) -> usize {
        self.cancel_count
    }

    pub closed spec fn history(&self) -> Seq<LifecycleEvent> {
        self.history@
    }

    pub open spec fn actor_alive(&self, actor_idx: int) -> bool {
        0 <= actor_idx < self.actors_view().len() && self.actors_view()[actor_idx].alive
    }

    pub open spec fn inv(&self) -> bool {
        self.next_id_view() as int == self.invocations_view().len()
            && self.cancel_count_view() as nat == cancelled_count(self.invocations_view())
            && (forall|a: int|
                0 <= a < self.actors_view().len()
                    ==> (#[trigger] self.actors_view()[a]).alive
                        == !actor_retired_in_history(self.history(), a as usize))
            && (forall|s: int|
                0 <= s < self.scopes_view().len() ==> {
                    let sc = #[trigger] self.scopes_view()[s];
                    sc.actor_idx < self.actors_view().len()
                        && (!self.actors_view()[sc.actor_idx as int].alive ==> !sc.alive)
                })
            && (forall|k: int|
                0 <= k < self.invocations_view().len() ==> {
                    let iv = #[trigger] self.invocations_view()[k];
                    iv.id == k
                        && iv.actor_idx < self.actors_view().len()
                        && iv.scope_slot < self.scopes_view().len()
                        && self.scopes_view()[iv.scope_slot as int].actor_idx == iv.actor_idx
                        && iv.generation <= self.actors_view()[iv.actor_idx as int].generation
                        && !(iv.live && iv.cancelled)
                        && (!self.actors_view()[iv.actor_idx as int].alive ==> !iv.live)
                        && (!self.scopes_view()[iv.scope_slot as int].alive ==> !iv.live)
                })
    }

    pub fn new(actor_count: usize) -> (machine: Self)
        ensures
            machine.inv(),
            machine.actors_view().len() == actor_count,
            machine.scopes_view().len() == 0,
            machine.invocations_view().len() == 0,
            machine.cancel_count_view() == 0,
            machine.history() == Seq::<LifecycleEvent>::empty(),
            forall|a: int|
                0 <= a < actor_count ==> (#[trigger] machine.actors_view()[a]) == (ActorSlot {
                    alive: true,
                    generation: 0,
                }),
    {
        let mut actors: Vec<ActorSlot> = Vec::new();
        let mut i: usize = 0;
        while i < actor_count
            invariant
                i <= actor_count,
                actors@.len() == i,
                forall|a: int|
                    0 <= a < i ==> (#[trigger] actors@[a]) == (ActorSlot {
                        alive: true,
                        generation: 0,
                    }),
            decreases actor_count - i,
        {
            actors.push(ActorSlot { alive: true, generation: 0 });
            i += 1;
        }
        LifecycleMachine {
            actors,
            scopes: Vec::new(),
            invocations: Vec::new(),
            next_id: 0,
            cancel_count: 0,
            history: Ghost(Seq::empty()),
        }
    }

    pub fn actor_len(&self) -> (len: usize)
        ensures
            len as int == self.actors_view().len(),
    {
        self.actors.len()
    }

    pub fn scope_len(&self) -> (len: usize)
        ensures
            len as int == self.scopes_view().len(),
    {
        self.scopes.len()
    }

    pub fn invocation_len(&self) -> (len: usize)
        ensures
            len as int == self.invocations_view().len(),
    {
        self.invocations.len()
    }

    pub fn cancel_count(&self) -> (count: usize)
        ensures
            count == self.cancel_count_view(),
    {
        self.cancel_count
    }

    pub fn is_actor_alive(&self, actor_idx: usize) -> (alive: bool)
        ensures
            alive == self.actor_alive(actor_idx as int),
    {
        actor_idx < self.actors.len() && self.actors[actor_idx].alive
    }

    pub fn actor_generation(&self, actor_idx: usize) -> (gen: Option<usize>)
        ensures
            match gen {
                Some(g) => actor_idx < self.actors_view().len()
                    && g == self.actors_view()[actor_idx as int].generation,
                None => actor_idx >= self.actors_view().len(),
            },
    {
        if actor_idx >= self.actors.len() {
            return None;
        }
        Some(self.actors[actor_idx].generation)
    }

    pub fn is_scope_alive(&self, scope_slot: usize) -> (alive: bool)
        ensures
            alive == (scope_slot < self.scopes_view().len()
                && self.scopes_view()[scope_slot as int].alive),
    {
        scope_slot < self.scopes.len() && self.scopes[scope_slot].alive
    }

    pub fn is_invocation_live(&self, inv_slot: usize) -> (live: bool)
        ensures
            live == (inv_slot < self.invocations_view().len()
                && self.invocations_view()[inv_slot as int].live),
    {
        inv_slot < self.invocations.len() && self.invocations[inv_slot].live
    }

    pub fn is_invocation_cancelled(&self, inv_slot: usize) -> (cancelled: bool)
        ensures
            cancelled == (inv_slot < self.invocations_view().len()
                && self.invocations_view()[inv_slot as int].cancelled),
    {
        inv_slot < self.invocations.len() && self.invocations[inv_slot].cancelled
    }

    pub fn register_scope(&mut self, actor_idx: usize, scope_id: usize) -> (out: Option<usize>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).actors_view() == old(self).actors_view(),
            final(self).invocations_view() == old(self).invocations_view(),
            final(self).history() == old(self).history(),
            final(self).cancel_count_view() == old(self).cancel_count_view(),
            match out {
                Some(slot) => actor_idx < old(self).actors_view().len()
                    && old(self).actors_view()[actor_idx as int].alive
                    && old(self).scopes_view().len() < usize::MAX
                    && slot as int == old(self).scopes_view().len()
                    && final(self).scopes_view() == old(self).scopes_view().push(ScopeSlot {
                        actor_idx,
                        scope_id,
                        alive: true,
                    }),
                None => !(actor_idx < old(self).actors_view().len()
                    && old(self).actors_view()[actor_idx as int].alive
                    && old(self).scopes_view().len() < usize::MAX)
                    && final(self).scopes_view() == old(self).scopes_view(),
            },
    {
        if actor_idx >= self.actors.len()
            || !self.actors[actor_idx].alive
            || self.scopes.len() == usize::MAX
        {
            return None;
        }
        let slot = self.scopes.len();
        self.scopes.push(ScopeSlot { actor_idx, scope_id, alive: true });
        Some(slot)
    }

    /// Spawns a new invocation bound to `(actor_idx, scope_slot, current_generation)`.
    /// Fails closed if the actor or scope is retired, mismatched, or `next_id == usize::MAX`.
    pub fn spawn_invocation(&mut self, actor_idx: usize, scope_slot: usize) -> (out: Option<usize>)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).actors_view() == old(self).actors_view(),
            final(self).scopes_view() == old(self).scopes_view(),
            final(self).cancel_count_view() == old(self).cancel_count_view(),
            match out {
                Some(id) => actor_idx < old(self).actors_view().len()
                    && old(self).actors_view()[actor_idx as int].alive
                    && scope_slot < old(self).scopes_view().len()
                    && old(self).scopes_view()[scope_slot as int].alive
                    && old(self).scopes_view()[scope_slot as int].actor_idx == actor_idx
                    && id == old(self).next_id_view()
                    && old(self).next_id_view() < usize::MAX
                    && final(self).next_id_view() == old(self).next_id_view() + 1
                    && final(self).invocations_view() == old(self).invocations_view().push(
                        InvocationSlot {
                            id,
                            actor_idx,
                            scope_slot,
                            generation: old(self).actors_view()[actor_idx as int].generation,
                            live: true,
                            cancelled: false,
                        },
                    )
                    && final(self).history() == old(self).history().push(LifecycleEvent::Spawn {
                        inv_id: id,
                        actor_idx,
                        scope_slot,
                        generation: old(self).actors_view()[actor_idx as int].generation,
                    }),
                None => !(actor_idx < old(self).actors_view().len()
                    && old(self).actors_view()[actor_idx as int].alive
                    && scope_slot < old(self).scopes_view().len()
                    && old(self).scopes_view()[scope_slot as int].alive
                    && old(self).scopes_view()[scope_slot as int].actor_idx == actor_idx
                    && old(self).next_id_view() < usize::MAX)
                    && final(self).invocations_view() == old(self).invocations_view()
                    && final(self).next_id_view() == old(self).next_id_view()
                    && final(self).history() == old(self).history(),
            },
    {
        if actor_idx >= self.actors.len()
            || !self.actors[actor_idx].alive
            || scope_slot >= self.scopes.len()
            || !self.scopes[scope_slot].alive
            || self.scopes[scope_slot].actor_idx != actor_idx
            || self.next_id == usize::MAX
        {
            return None;
        }
        let id = self.next_id;
        let gen = self.actors[actor_idx].generation;
        let slot = InvocationSlot {
            id,
            actor_idx,
            scope_slot,
            generation: gen,
            live: true,
            cancelled: false,
        };
        let ghost prev_invs = self.invocations@;
        let ghost prev_hist = self.history@;
        self.invocations.push(slot);
        self.next_id += 1;
        let ghost ev = LifecycleEvent::Spawn {
            inv_id: id,
            actor_idx,
            scope_slot,
            generation: gen,
        };
        self.history = Ghost(self.history@.push(ev));
        proof {
            lemma_cancelled_count_push(prev_invs, slot);
            assert forall|a: int|
                0 <= a < self.actors@.len() implies (#[trigger] self.actors@[a]).alive
                == !actor_retired_in_history(self.history@, a as usize) by {
                if actor_retired_in_history(prev_hist, a as usize) {
                    let k = choose|k: int|
                        0 <= k < prev_hist.len()
                            && prev_hist[k] == (LifecycleEvent::RetireActor { actor_idx: a as usize });
                    assert(self.history@[k] == prev_hist[k]);
                }
                if actor_retired_in_history(self.history@, a as usize) {
                    let k = choose|k: int|
                        0 <= k < self.history@.len()
                            && self.history@[k] == (LifecycleEvent::RetireActor {
                                actor_idx: a as usize,
                            });
                    assert(k < prev_hist.len());
                    assert(prev_hist[k] == self.history@[k]);
                }
            }
        }
        Some(id)
    }

    /// Admits delivery to `inv_slot` iff the invocation is live, uncancelled,
    /// its actor and scope are alive, and its generation matches the actor's
    /// current generation.
    pub fn deliver(&mut self, inv_slot: usize) -> (ok: bool)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).actors_view() == old(self).actors_view(),
            final(self).scopes_view() == old(self).scopes_view(),
            final(self).invocations_view() == old(self).invocations_view(),
            final(self).next_id_view() == old(self).next_id_view(),
            final(self).cancel_count_view() == old(self).cancel_count_view(),
            ok == (inv_slot < old(self).invocations_view().len()
                && old(self).invocations_view()[inv_slot as int].live
                && !old(self).invocations_view()[inv_slot as int].cancelled
                && old(self).actors_view()[old(self).invocations_view()[inv_slot as int].actor_idx as int].alive
                && old(self).scopes_view()[old(self).invocations_view()[inv_slot as int].scope_slot as int].alive
                && old(self).actors_view()[old(self).invocations_view()[inv_slot as int].actor_idx as int].generation
                    == old(self).invocations_view()[inv_slot as int].generation),
            ok ==> final(self).history() == old(self).history().push(LifecycleEvent::Deliver {
                inv_slot,
                actor_idx: old(self).invocations_view()[inv_slot as int].actor_idx,
            }),
            !ok ==> final(self).history() == old(self).history(),
    {
        if inv_slot >= self.invocations.len() {
            return false;
        }
        let iv = self.invocations[inv_slot];
        let actor = self.actors[iv.actor_idx];
        let scope = self.scopes[iv.scope_slot];
        if !iv.live || iv.cancelled || !actor.alive || !scope.alive || actor.generation != iv.generation {
            return false;
        }
        let ghost prev_hist = self.history@;
        let ghost ev = LifecycleEvent::Deliver { inv_slot, actor_idx: iv.actor_idx };
        self.history = Ghost(self.history@.push(ev));
        proof {
            assert forall|a: int|
                0 <= a < self.actors@.len() implies (#[trigger] self.actors@[a]).alive
                == !actor_retired_in_history(self.history@, a as usize) by {
                if actor_retired_in_history(prev_hist, a as usize) {
                    let k = choose|k: int|
                        0 <= k < prev_hist.len()
                            && prev_hist[k] == (LifecycleEvent::RetireActor { actor_idx: a as usize });
                    assert(self.history@[k] == prev_hist[k]);
                }
                if actor_retired_in_history(self.history@, a as usize) {
                    let k = choose|k: int|
                        0 <= k < self.history@.len()
                            && self.history@[k] == (LifecycleEvent::RetireActor {
                                actor_idx: a as usize,
                            });
                    assert(k < prev_hist.len());
                    assert(prev_hist[k] == self.history@[k]);
                }
            }
        }
        true
    }

    /// One-shot cancellation with exact 1:1 cancel accounting.
    pub fn cancel(&mut self, inv_slot: usize) -> (ok: bool)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).actors_view() == old(self).actors_view(),
            final(self).scopes_view() == old(self).scopes_view(),
            final(self).next_id_view() == old(self).next_id_view(),
            ok == (inv_slot < old(self).invocations_view().len()
                && old(self).invocations_view()[inv_slot as int].live
                && !old(self).invocations_view()[inv_slot as int].cancelled),
            ok ==> (final(self).cancel_count_view() == old(self).cancel_count_view() + 1
                && final(self).invocations_view()
                    == old(self).invocations_view().update(
                        inv_slot as int,
                        InvocationSlot {
                            live: false,
                            cancelled: true,
                            ..old(self).invocations_view()[inv_slot as int]
                        },
                    )
                && final(self).history() == old(self).history().push(LifecycleEvent::Cancel {
                    inv_slot,
                    actor_idx: old(self).invocations_view()[inv_slot as int].actor_idx,
                })),
            !ok ==> (final(self).cancel_count_view() == old(self).cancel_count_view()
                && final(self).invocations_view() == old(self).invocations_view()
                && final(self).history() == old(self).history()),
    {
        if inv_slot >= self.invocations.len() {
            return false;
        }
        let iv = self.invocations[inv_slot];
        if !iv.live || iv.cancelled {
            return false;
        }
        let updated = InvocationSlot { live: false, cancelled: true, ..iv };
        let ghost prev_invs = self.invocations@;
        let ghost prev_hist = self.history@;
        proof {
            lemma_cancelled_count_set_cancelled(prev_invs, inv_slot as int, updated);
        }
        self.invocations.set(inv_slot, updated);
        self.cancel_count += 1;
        let ghost ev = LifecycleEvent::Cancel { inv_slot, actor_idx: iv.actor_idx };
        self.history = Ghost(self.history@.push(ev));
        proof {
            assert forall|a: int|
                0 <= a < self.actors@.len() implies (#[trigger] self.actors@[a]).alive
                == !actor_retired_in_history(self.history@, a as usize) by {
                if actor_retired_in_history(prev_hist, a as usize) {
                    let k = choose|k: int|
                        0 <= k < prev_hist.len()
                            && prev_hist[k] == (LifecycleEvent::RetireActor { actor_idx: a as usize });
                    assert(self.history@[k] == prev_hist[k]);
                }
                if actor_retired_in_history(self.history@, a as usize) {
                    let k = choose|k: int|
                        0 <= k < self.history@.len()
                            && self.history@[k] == (LifecycleEvent::RetireActor {
                                actor_idx: a as usize,
                            });
                    assert(k < prev_hist.len());
                    assert(prev_hist[k] == self.history@[k]);
                }
            }
        }
        true
    }

    /// Retires a single scope and all its invocations while leaving every other
    /// scope and every other actor completely untouched.
    pub fn retire_scope(&mut self, actor_idx: usize, scope_slot: usize) -> (ok: bool)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).actors_view() == old(self).actors_view(),
            final(self).next_id_view() == old(self).next_id_view(),
            final(self).cancel_count_view() == old(self).cancel_count_view(),
            final(self).scopes_view().len() == old(self).scopes_view().len(),
            final(self).invocations_view().len() == old(self).invocations_view().len(),
            ok == (actor_idx < old(self).actors_view().len()
                && scope_slot < old(self).scopes_view().len()
                && old(self).scopes_view()[scope_slot as int].actor_idx == actor_idx
                && old(self).scopes_view()[scope_slot as int].alive),
            ok ==> (!final(self).scopes_view()[scope_slot as int].alive
                && (forall|s: int|
                    0 <= s < old(self).scopes_view().len() && s != scope_slot as int
                        ==> final(self).scopes_view()[s] == old(self).scopes_view()[s])
                && (forall|k: int|
                    0 <= k < old(self).invocations_view().len() ==> {
                        let old_iv = #[trigger] old(self).invocations_view()[k];
                        let new_iv = final(self).invocations_view()[k];
                        if old_iv.scope_slot == scope_slot {
                            !new_iv.live && new_iv.cancelled == old_iv.cancelled
                        } else {
                            new_iv == old_iv
                        }
                    })
                && (forall|b: int|
                    0 <= b < old(self).actors_view().len() && b != actor_idx as int
                        ==> actor_state_unchanged(old(self), final(self), b))
                && final(self).history()
                    == old(self).history().push(LifecycleEvent::RetireScope { actor_idx, scope_slot })),
            !ok ==> (final(self).scopes_view() == old(self).scopes_view()
                && final(self).invocations_view() == old(self).invocations_view()
                && final(self).history() == old(self).history()),
    {
        if actor_idx >= self.actors.len()
            || scope_slot >= self.scopes.len()
            || self.scopes[scope_slot].actor_idx != actor_idx
            || !self.scopes[scope_slot].alive
        {
            return false;
        }
        let sc = self.scopes[scope_slot];
        self.scopes.set(scope_slot, ScopeSlot { alive: false, ..sc });

        let ghost orig_invs = self.invocations@;
        let mut i: usize = 0;
        while i < self.invocations.len()
            invariant
                i <= self.invocations.len(),
                self.invocations@.len() == orig_invs.len(),
                self.cancel_count as nat == cancelled_count(self.invocations@),
                forall|k: int|
                    0 <= k < i ==> {
                        let old_iv = #[trigger] orig_invs[k];
                        let cur_iv = self.invocations@[k];
                        if old_iv.scope_slot == scope_slot {
                            cur_iv == (InvocationSlot { live: false, ..old_iv })
                        } else {
                            cur_iv == old_iv
                        }
                    },
                forall|k: int| i <= k < orig_invs.len() ==> self.invocations@[k] == #[trigger] orig_invs[k],
            decreases self.invocations.len() - i,
        {
            let iv = self.invocations[i];
            if iv.scope_slot == scope_slot && iv.live {
                let updated = InvocationSlot { live: false, ..iv };
                let ghost before = self.invocations@;
                proof {
                    lemma_cancelled_count_update_same(before, i as int, updated);
                }
                self.invocations.set(i, updated);
            }
            i += 1;
        }

        let ghost prev_hist = self.history@;
        let ghost ev = LifecycleEvent::RetireScope { actor_idx, scope_slot };
        self.history = Ghost(self.history@.push(ev));
        proof {
            assert forall|k: int| 0 <= k < self.invocations@.len() implies ({
                let iv = #[trigger] self.invocations@[k];
                iv.id == k
                    && iv.actor_idx < self.actors@.len()
                    && iv.scope_slot < self.scopes@.len()
                    && self.scopes@[iv.scope_slot as int].actor_idx == iv.actor_idx
                    && iv.generation <= self.actors@[iv.actor_idx as int].generation
                    && !(iv.live && iv.cancelled)
                    && (!self.actors@[iv.actor_idx as int].alive ==> !iv.live)
                    && (!self.scopes@[iv.scope_slot as int].alive ==> !iv.live)
            }) by {
                let old_iv = orig_invs[k];
                assert(old_iv == old(self).invocations_view()[k]);
                assert(self.scopes@[old_iv.scope_slot as int].actor_idx
                    == old(self).scopes_view()[old_iv.scope_slot as int].actor_idx);
            }
            assert forall|b: int|
                0 <= b < old(self).actors_view().len() && b != actor_idx as int implies
                actor_state_unchanged(old(self), self, b) by {
                assert forall|s: int|
                    0 <= s < self.scopes@.len()
                        && (#[trigger] self.scopes@[s]).actor_idx == b
                    implies s < old(self).scopes_view().len()
                        && self.scopes@[s] == old(self).scopes_view()[s] by {
                    if s == scope_slot as int {
                        assert(self.scopes@[s].actor_idx == actor_idx);
                    }
                }
                assert forall|k: int|
                    0 <= k < old(self).invocations_view().len()
                        && (#[trigger] old(self).invocations_view()[k]).actor_idx == b
                    implies self.invocations@[k] == old(self).invocations_view()[k] by {
                    let old_iv = orig_invs[k];
                    assert(old_iv == old(self).invocations_view()[k]);
                    assert(old(self).scopes_view()[old_iv.scope_slot as int].actor_idx == b);
                    assert(old_iv.scope_slot != scope_slot);
                }
                assert forall|k: int|
                    0 <= k < self.invocations@.len()
                        && (#[trigger] self.invocations@[k]).actor_idx == b
                    implies k < old(self).invocations_view().len()
                        && self.invocations@[k] == old(self).invocations_view()[k] by {
                    let old_iv = orig_invs[k];
                    assert(old_iv == old(self).invocations_view()[k]);
                    if old_iv.scope_slot == scope_slot {
                        assert(old_iv.actor_idx
                            == old(self).scopes_view()[scope_slot as int].actor_idx);
                        assert(self.invocations@[k].actor_idx == old_iv.actor_idx);
                    }
                }
            }
            assert forall|a: int|
                0 <= a < self.actors@.len() implies (#[trigger] self.actors@[a]).alive
                == !actor_retired_in_history(self.history@, a as usize) by {
                if actor_retired_in_history(prev_hist, a as usize) {
                    let k = choose|k: int|
                        0 <= k < prev_hist.len()
                            && prev_hist[k] == (LifecycleEvent::RetireActor { actor_idx: a as usize });
                    assert(self.history@[k] == prev_hist[k]);
                }
                if actor_retired_in_history(self.history@, a as usize) {
                    let k = choose|k: int|
                        0 <= k < self.history@.len()
                            && self.history@[k] == (LifecycleEvent::RetireActor {
                                actor_idx: a as usize,
                            });
                    assert(k < prev_hist.len());
                    assert(prev_hist[k] == self.history@[k]);
                }
            }
        }
        true
    }

    /// Permanently retires `actor_idx` and all of its scopes and invocations,
    /// proving that every other actor's state is completely preserved.
    pub fn retire_actor(&mut self, actor_idx: usize) -> (ok: bool)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).next_id_view() == old(self).next_id_view(),
            final(self).cancel_count_view() == old(self).cancel_count_view(),
            final(self).actors_view().len() == old(self).actors_view().len(),
            final(self).scopes_view().len() == old(self).scopes_view().len(),
            final(self).invocations_view().len() == old(self).invocations_view().len(),
            ok == (actor_idx < old(self).actors_view().len()
                && old(self).actors_view()[actor_idx as int].alive),
            ok ==> (!final(self).actor_alive(actor_idx as int)
                && final(self).actors_view()
                    == old(self).actors_view().update(
                        actor_idx as int,
                        ActorSlot {
                            alive: false,
                            ..old(self).actors_view()[actor_idx as int]
                        },
                    )
                && (forall|b: int|
                    0 <= b < old(self).actors_view().len() && b != actor_idx as int
                        ==> actor_state_unchanged(old(self), final(self), b))
                && (forall|s: int|
                    0 <= s < old(self).scopes_view().len() ==> {
                        let old_sc = #[trigger] old(self).scopes_view()[s];
                        let new_sc = final(self).scopes_view()[s];
                        if old_sc.actor_idx == actor_idx {
                            new_sc == (ScopeSlot { alive: false, ..old_sc })
                        } else {
                            new_sc == old_sc
                        }
                    })
                && (forall|k: int|
                    0 <= k < old(self).invocations_view().len() ==> {
                        let old_iv = #[trigger] old(self).invocations_view()[k];
                        let new_iv = final(self).invocations_view()[k];
                        if old_iv.actor_idx == actor_idx {
                            new_iv == (InvocationSlot { live: false, ..old_iv })
                        } else {
                            new_iv == old_iv
                        }
                    })
                && (forall|s: int|
                    0 <= s < final(self).scopes_view().len()
                        && (#[trigger] final(self).scopes_view()[s]).actor_idx == actor_idx
                        ==> !final(self).scopes_view()[s].alive)
                && (forall|k: int|
                    0 <= k < final(self).invocations_view().len()
                        && (#[trigger] final(self).invocations_view()[k]).actor_idx == actor_idx
                        ==> !final(self).invocations_view()[k].live)
                && final(self).history()
                    == old(self).history().push(LifecycleEvent::RetireActor { actor_idx })),
            !ok ==> (final(self).actors_view() == old(self).actors_view()
                && final(self).scopes_view() == old(self).scopes_view()
                && final(self).invocations_view() == old(self).invocations_view()
                && final(self).history() == old(self).history()),
    {
        if actor_idx >= self.actors.len() || !self.actors[actor_idx].alive {
            return false;
        }
        let act = self.actors[actor_idx];
        self.actors.set(actor_idx, ActorSlot { alive: false, ..act });

        let ghost orig_scopes = self.scopes@;
        let mut s: usize = 0;
        while s < self.scopes.len()
            invariant
                s <= self.scopes.len(),
                self.scopes@.len() == orig_scopes.len(),
                forall|j: int|
                    0 <= j < s ==> {
                        let old_sc = #[trigger] orig_scopes[j];
                        let cur_sc = self.scopes@[j];
                        if old_sc.actor_idx == actor_idx {
                            cur_sc == (ScopeSlot { alive: false, ..old_sc })
                        } else {
                            cur_sc == old_sc
                        }
                    },
                forall|j: int| s <= j < orig_scopes.len() ==> self.scopes@[j] == #[trigger] orig_scopes[j],
            decreases self.scopes.len() - s,
        {
            let sc = self.scopes[s];
            if sc.actor_idx == actor_idx && sc.alive {
                self.scopes.set(s, ScopeSlot { alive: false, ..sc });
            }
            s += 1;
        }

        let ghost orig_invs = self.invocations@;
        let mut i: usize = 0;
        while i < self.invocations.len()
            invariant
                i <= self.invocations.len(),
                self.invocations@.len() == orig_invs.len(),
                self.cancel_count as nat == cancelled_count(self.invocations@),
                forall|k: int|
                    0 <= k < i ==> {
                        let old_iv = #[trigger] orig_invs[k];
                        let cur_iv = self.invocations@[k];
                        if old_iv.actor_idx == actor_idx {
                            cur_iv == (InvocationSlot { live: false, ..old_iv })
                        } else {
                            cur_iv == old_iv
                        }
                    },
                forall|k: int| i <= k < orig_invs.len() ==> self.invocations@[k] == #[trigger] orig_invs[k],
            decreases self.invocations.len() - i,
        {
            let iv = self.invocations[i];
            if iv.actor_idx == actor_idx && iv.live {
                let updated = InvocationSlot { live: false, ..iv };
                let ghost before = self.invocations@;
                proof {
                    lemma_cancelled_count_update_same(before, i as int, updated);
                }
                self.invocations.set(i, updated);
            }
            i += 1;
        }

        let ghost prev_hist = self.history@;
        let ghost ev = LifecycleEvent::RetireActor { actor_idx };
        self.history = Ghost(self.history@.push(ev));
        proof {
            assert forall|j: int| 0 <= j < self.scopes@.len() implies ({
                let sc = #[trigger] self.scopes@[j];
                sc.actor_idx < self.actors@.len()
                    && (!self.actors@[sc.actor_idx as int].alive ==> !sc.alive)
            }) by {
                let old_sc = orig_scopes[j];
                assert(old_sc == old(self).scopes_view()[j]);
            }
            assert forall|k: int| 0 <= k < self.invocations@.len() implies ({
                let iv = #[trigger] self.invocations@[k];
                iv.id == k
                    && iv.actor_idx < self.actors@.len()
                    && iv.scope_slot < self.scopes@.len()
                    && self.scopes@[iv.scope_slot as int].actor_idx == iv.actor_idx
                    && iv.generation <= self.actors@[iv.actor_idx as int].generation
                    && !(iv.live && iv.cancelled)
                    && (!self.actors@[iv.actor_idx as int].alive ==> !iv.live)
                    && (!self.scopes@[iv.scope_slot as int].alive ==> !iv.live)
            }) by {
                let old_iv = orig_invs[k];
                assert(old_iv == old(self).invocations_view()[k]);
                let old_sc = orig_scopes[old_iv.scope_slot as int];
                assert(old_sc == old(self).scopes_view()[old_iv.scope_slot as int]);
                assert(self.scopes@[old_iv.scope_slot as int].actor_idx == old_sc.actor_idx);
            }
            assert forall|b: int|
                0 <= b < old(self).actors_view().len() && b != actor_idx as int implies
                actor_state_unchanged(old(self), self, b) by {
                assert forall|j: int|
                    0 <= j < old(self).scopes_view().len()
                        && (#[trigger] old(self).scopes_view()[j]).actor_idx == b
                    implies self.scopes@[j] == old(self).scopes_view()[j] by {
                    assert(orig_scopes[j] == old(self).scopes_view()[j]);
                }
                assert forall|j: int|
                    0 <= j < self.scopes@.len()
                        && (#[trigger] self.scopes@[j]).actor_idx == b
                    implies j < old(self).scopes_view().len()
                        && self.scopes@[j] == old(self).scopes_view()[j] by {
                    assert(orig_scopes[j] == old(self).scopes_view()[j]);
                }
                assert forall|k: int|
                    0 <= k < old(self).invocations_view().len()
                        && (#[trigger] old(self).invocations_view()[k]).actor_idx == b
                    implies self.invocations@[k] == old(self).invocations_view()[k] by {
                    assert(orig_invs[k] == old(self).invocations_view()[k]);
                }
                assert forall|k: int|
                    0 <= k < self.invocations@.len()
                        && (#[trigger] self.invocations@[k]).actor_idx == b
                    implies k < old(self).invocations_view().len()
                        && self.invocations@[k] == old(self).invocations_view()[k] by {
                    assert(orig_invs[k] == old(self).invocations_view()[k]);
                }
            }
            assert forall|j: int| 0 <= j < old(self).scopes_view().len() implies ({
                let old_sc = #[trigger] old(self).scopes_view()[j];
                let new_sc = self.scopes@[j];
                if old_sc.actor_idx == actor_idx {
                    new_sc == (ScopeSlot { alive: false, ..old_sc })
                } else {
                    new_sc == old_sc
                }
            }) by {
                assert(orig_scopes[j] == old(self).scopes_view()[j]);
            }
            assert forall|k: int| 0 <= k < old(self).invocations_view().len() implies ({
                let old_iv = #[trigger] old(self).invocations_view()[k];
                let new_iv = self.invocations@[k];
                if old_iv.actor_idx == actor_idx {
                    new_iv == (InvocationSlot { live: false, ..old_iv })
                } else {
                    new_iv == old_iv
                }
            }) by {
                assert(orig_invs[k] == old(self).invocations_view()[k]);
            }
            assert forall|j: int|
                0 <= j < self.scopes@.len() && (#[trigger] self.scopes@[j]).actor_idx == actor_idx
                implies !self.scopes@[j].alive by {
                assert(orig_scopes[j] == old(self).scopes_view()[j]);
            }
            assert forall|k: int|
                0 <= k < self.invocations@.len()
                    && (#[trigger] self.invocations@[k]).actor_idx == actor_idx
                implies !self.invocations@[k].live by {
                assert(orig_invs[k] == old(self).invocations_view()[k]);
            }
            assert forall|a: int|
                0 <= a < self.actors@.len() implies (#[trigger] self.actors@[a]).alive
                == !actor_retired_in_history(self.history@, a as usize) by {
                if a == actor_idx as int {
                    assert(self.history@[prev_hist.len() as int]
                        == (LifecycleEvent::RetireActor { actor_idx }));
                    assert(actor_retired_in_history(self.history@, actor_idx));
                } else {
                    if actor_retired_in_history(prev_hist, a as usize) {
                        let k = choose|k: int|
                            0 <= k < prev_hist.len()
                                && prev_hist[k] == (LifecycleEvent::RetireActor {
                                    actor_idx: a as usize,
                                });
                        assert(self.history@[k] == prev_hist[k]);
                    }
                    if actor_retired_in_history(self.history@, a as usize) {
                        let k = choose|k: int|
                            0 <= k < self.history@.len()
                                && self.history@[k] == (LifecycleEvent::RetireActor {
                                    actor_idx: a as usize,
                                });
                        assert(k < prev_hist.len());
                        assert(prev_hist[k] == self.history@[k]);
                    }
                }
            }
        }
        true
    }

    /// Advances `actor_idx`'s generation by 1, invalidating stale deliveries.
    /// Fails closed if the actor is retired or `generation == usize::MAX`.
    pub fn advance_generation(&mut self, actor_idx: usize) -> (ok: bool)
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).scopes_view() == old(self).scopes_view(),
            final(self).invocations_view() == old(self).invocations_view(),
            final(self).next_id_view() == old(self).next_id_view(),
            final(self).cancel_count_view() == old(self).cancel_count_view(),
            ok == (actor_idx < old(self).actors_view().len()
                && old(self).actors_view()[actor_idx as int].alive
                && old(self).actors_view()[actor_idx as int].generation < usize::MAX),
            ok ==> (final(self).actors_view()
                == old(self).actors_view().update(
                    actor_idx as int,
                    ActorSlot {
                        alive: true,
                        generation: (old(self).actors_view()[actor_idx as int].generation + 1) as usize,
                    },
                )
                && final(self).history()
                    == old(self).history().push(LifecycleEvent::AdvanceGeneration {
                        actor_idx,
                        new_generation: (old(self).actors_view()[actor_idx as int].generation + 1)
                            as usize,
                    })),
            !ok ==> (final(self).actors_view() == old(self).actors_view()
                && final(self).history() == old(self).history()),
    {
        if actor_idx >= self.actors.len()
            || !self.actors[actor_idx].alive
            || self.actors[actor_idx].generation == usize::MAX
        {
            return false;
        }
        let new_generation = self.actors[actor_idx].generation + 1;
        self.actors.set(actor_idx, ActorSlot { alive: true, generation: new_generation });
        let ghost prev_hist = self.history@;
        let ghost ev = LifecycleEvent::AdvanceGeneration { actor_idx, new_generation };
        self.history = Ghost(self.history@.push(ev));
        proof {
            assert forall|a: int|
                0 <= a < self.actors@.len() implies (#[trigger] self.actors@[a]).alive
                == !actor_retired_in_history(self.history@, a as usize) by {
                if actor_retired_in_history(prev_hist, a as usize) {
                    let k = choose|k: int|
                        0 <= k < prev_hist.len()
                            && prev_hist[k] == (LifecycleEvent::RetireActor { actor_idx: a as usize });
                    assert(self.history@[k] == prev_hist[k]);
                }
                if actor_retired_in_history(self.history@, a as usize) {
                    let k = choose|k: int|
                        0 <= k < self.history@.len()
                            && self.history@[k] == (LifecycleEvent::RetireActor {
                                actor_idx: a as usize,
                            });
                    assert(k < prev_hist.len());
                    assert(prev_hist[k] == self.history@[k]);
                }
            }
        }
        true
    }
}

/// Non-resurrection theorem: once `LifecycleEvent::RetireActor { actor_idx }`
/// appears anywhere in the machine's ghost history, `actor_idx` is permanently
/// retired (`!machine.actor_alive(actor_idx)`).
pub proof fn retired_actor_never_resurrects(machine: &LifecycleMachine, actor_idx: usize, step: int)
    requires
        machine.inv(),
        0 <= step < machine.history().len(),
        machine.history()[step] == (LifecycleEvent::RetireActor { actor_idx }),
    ensures
        !machine.actor_alive(actor_idx as int),
{
    assert(actor_retired_in_history(machine.history(), actor_idx));
    if (actor_idx as int) < machine.actors_view().len() {
        assert(!machine.actors_view()[actor_idx as int].alive);
    }
}

/// Isolation theorem: retiring actor `a` leaves every distinct actor `b != a`
/// with identical actor, scope, and invocation state.
pub proof fn retire_actor_preserves_other_actors(
    before: &LifecycleMachine,
    after: &LifecycleMachine,
    retired_actor: usize,
    other_actor: usize,
)
    requires
        before.inv(),
        after.inv(),
        retired_actor < before.actors_view().len(),
        other_actor < before.actors_view().len(),
        other_actor != retired_actor,
        forall|b: int|
            0 <= b < before.actors_view().len() && b != retired_actor as int
                ==> #[trigger] actor_state_unchanged(before, after, b),
    ensures
        actor_state_unchanged(before, after, other_actor as int),
        after.actors_view()[other_actor as int] == before.actors_view()[other_actor as int],
{
    assert(actor_state_unchanged(before, after, other_actor as int));
}

/// One-shot cancel theorem: any invocation that has been cancelled is never
/// live, can never be cancelled a second time, and can never be delivered.
pub proof fn cancel_is_one_shot_and_blocks_delivery(machine: &LifecycleMachine, inv_slot: usize)
    requires
        machine.inv(),
        inv_slot < machine.invocations_view().len(),
        machine.invocations_view()[inv_slot as int].cancelled,
    ensures
        !machine.invocations_view()[inv_slot as int].live,
        !(machine.invocations_view()[inv_slot as int].live
            && !machine.invocations_view()[inv_slot as int].cancelled),
{
}

} // verus!
