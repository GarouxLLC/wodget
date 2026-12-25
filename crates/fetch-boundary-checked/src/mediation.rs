//! Executable finite-trace reference machine. Context is the physical caller
//! supplied by the host scheduler, not an actor-provided request member (F-A3).
//! `execute`, `execute_with_mode` and `Machine` are the public execution
//! entries; no caller supplies internal machine state.
use crate::authority::{self, Atom, Handle, Owner};
use crate::dispatch::{self, Invocation, Plan, Request};
use crate::effect_plan::{self, Grant, Policy};
use vstd::prelude::*;

verus! {

pub enum Command {
    Enter,
    Call { api: usize, grant: Grant, declared_slot: usize, approved_slot: usize, arguments: Vec<Atom> },
    Issue { handle: usize, invocation: usize, declared_slot: usize, approved_slot: usize, request: Request },
    Return { invocation: usize, value: Vec<Atom> },
    Deliver { invocation: usize, value: Vec<Atom> },
    /// One source is an alias/retained handle; several sources form a closure.
    Capture { sources: Vec<usize> },
    Cancel { invocation: usize },
    Dispose,
    ReplaceGeneration,
    /// Direct/aliased/global/evaluator fetch acquisition has no admitted path.
    Ambient,
}
pub struct Frame { pub caller: Owner, pub command: Command }

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Observation {
    Denied,
    Incomplete,
    Value { slot: usize },
    Opened { call: Invocation, slot: usize },
    Dispatch { call: Invocation, instance: usize, generation: usize, alive: bool },
    Returned { invocation: usize },
    Delivered { invocation: usize },
    Cancelled { invocation: usize },
    Disposed,
    Replaced,
}

pub struct Slot { pub owner: Owner, pub atoms: Vec<Atom> }
struct State {
    instance: usize,
    generation: usize,
    alive: bool,
    calls: Vec<Invocation>,
    slots: Vec<Slot>,
    step_count: usize,
    history: Ghost<Seq<Observation>>,
}

pub struct Report {
    pub observations: Vec<Observation>,
    /// All values created in this execution, including stale retained closures.
    pub values: Vec<Slot>,
    pub complete: bool,
}

pub open spec fn association(left: Invocation, right: Invocation) -> bool {
    left.grant == right.grant && left.instance == right.instance
    && left.generation == right.generation && left.invocation == right.invocation
    && left.created_step == right.created_step
}

pub open spec fn opened_at(history: Seq<Observation>, call: Invocation) -> bool {
    call.created_step < history.len()
    && match history[call.created_step as int] {
        Observation::Opened { call: earlier, .. } => association(call, earlier),
        _ => false,
    }
}

/// Lifecycle facts are defined over prior observable events, independently of
/// the live/issued/current flags used by executable admission.
pub open spec fn undisposed(history: Seq<Observation>) -> bool {
    forall|i: int| 0 <= i < history.len() ==> #[trigger] history[i] != Observation::Disposed
}

pub open spec fn unretired(history: Seq<Observation>, call: Invocation) -> bool {
    forall|i: int| call.created_step < i < history.len() ==>
        match #[trigger] history[i] {
            Observation::Cancelled { invocation } | Observation::Returned { invocation } =>
                invocation != call.invocation,
            _ => true,
        }
}

pub open spec fn unreplaced(history: Seq<Observation>, call: Invocation) -> bool {
    forall|i: int| call.created_step < i < history.len() ==>
        #[trigger] history[i] != Observation::Replaced
}

pub open spec fn unissued(history: Seq<Observation>, call: Invocation) -> bool {
    forall|i: int| call.created_step < i < history.len() ==>
        match #[trigger] history[i] {
            Observation::Dispatch { call: earlier, .. } => earlier.invocation != call.invocation,
            _ => true,
        }
}

pub open spec fn historically_live(history: Seq<Observation>, call: Invocation) -> bool {
    opened_at(history, call) && undisposed(history) && unretired(history, call)
        && unreplaced(history, call)
}

spec fn state_at(policy: &Policy, state: &State, history: Seq<Observation>) -> bool {
    (state.alive ==> undisposed(history))
    &&
    (forall|i: int| 0 <= i < state.calls@.len() ==> {
        let call = #[trigger] state.calls@[i];
        call.invocation == i && effect_plan::permitted(policy, call.grant)
            && opened_at(history, call)
            && call.instance == state.instance && call.generation <= state.generation
            && (call.live ==> unretired(history, call))
            && (!call.issued ==> unissued(history, call))
            && (call.generation == state.generation ==> unreplaced(history, call))
    })
    && (forall|i: int| #![trigger state.slots@[i]] 0 <= i < state.slots@.len() ==> {
        let slot = &state.slots@[i];
        authority::confined(policy, slot.owner, slot.atoms@)
    })
}

spec fn state_safe(policy: &Policy, state: &State) -> bool {
    state.step_count as int == state.history@.len()
    && state_at(policy, state, state.history@)
}

pub open spec fn transfer_mediated(policy: &Policy, frame: &Frame, invocation: usize,
    before: Seq<Observation>) -> bool
{
    exists|call: Invocation| call.invocation == invocation
        && historically_live(before, call) && effect_plan::permitted(policy, call.grant)
        && frame.caller == adapter_spec(call)
}

/// This dispatch predicate is stated using the independent policy, the actual
/// input request and a prior opened invocation. It is not defined as whatever
/// the transition function happens to emit.
pub open spec fn mediated(policy: &Policy, plans: &Vec<Plan>, frame: &Frame,
    observation: Observation, before: Seq<Observation>) -> bool
{
    match observation {
        Observation::Dispatch { call, instance, generation, alive } => {
            historically_live(before, call) && unissued(before, call)
            && call.grant.plan < plans@.len()
            && frame.caller == Owner::Adapter { grant: call.grant, instance: call.instance,
                generation: call.generation, invocation: call.invocation }
            && match &frame.command {
                Command::Issue { invocation, request, .. } => *invocation == call.invocation
                    && dispatch::dispatch_allowed(policy, call, instance, generation, alive,
                        &plans@[call.grant.plan as int], request),
                _ => false,
            }
        },
        Observation::Opened { call, .. } => {
            undisposed(before) && effect_plan::permitted(policy, call.grant) && call.live && !call.issued
            && call.created_step == before.len()
            && frame.caller == Owner::Actor { actor: call.grant.actor,
                instance: call.instance, generation: call.generation }
            && match &frame.command {
                Command::Call { grant, arguments, .. } => *grant == call.grant && authority::data_only(arguments@),
                _ => false,
            }
        },
        Observation::Returned { invocation } => {
            transfer_mediated(policy, frame, invocation, before)
            && match &frame.command {
                Command::Return { invocation: input, value } => *input == invocation && authority::data_only(value@),
                _ => false,
            }
        },
        Observation::Delivered { invocation } => {
            transfer_mediated(policy, frame, invocation, before)
            && match &frame.command {
                Command::Deliver { invocation: input, value } => *input == invocation && authority::data_only(value@),
                _ => false,
            }
        },
        _ => true,
    }
}

pub open spec fn trace_mediated_seq(policy: &Policy, plans: &Vec<Plan>, frames: Seq<Frame>,
    observations: Seq<Observation>) -> bool
{
    observations.len() <= frames.len()
    && forall|i: int| 0 <= i < observations.len() ==>
        mediated(policy, plans, &frames[i], #[trigger] observations[i], observations.take(i))
}

pub open spec fn trace_mediated(policy: &Policy, plans: &Vec<Plan>, frames: &Vec<Frame>,
    observations: Seq<Observation>) -> bool
{
    trace_mediated_seq(policy, plans, frames@, observations)
}

fn owner_equal(a: Owner, b: Owner) -> (equal: bool)
    ensures equal == (a == b),
{
    match (a,b) {
        (Owner::Host, Owner::Host) => true,
        (Owner::Actor { actor:a, instance:i, generation:g }, Owner::Actor { actor:b, instance:j, generation:h }) => a==b && i==j && g==h,
        (Owner::Adapter { grant:a, instance:i, generation:g, invocation:v }, Owner::Adapter { grant:b, instance:j, generation:h, invocation:w }) =>
            effect_plan::grant_equal(a,b) && i==j && g==h && v==w,
        _ => false,
    }
}

fn handle_equal(a: Handle, b: Handle) -> (equal: bool)
    ensures equal == (a == b),
{
    match (a,b) {
        (Handle::ActorApi { actor:a, instance:i, generation:g }, Handle::ActorApi { actor:b, instance:j, generation:h }) => a==b && i==j && g==h,
        (Handle::Transport { grant:a, instance:i, generation:g, invocation:v }, Handle::Transport { grant:b, instance:j, generation:h, invocation:w }) =>
            effect_plan::grant_equal(a,b) && i==j && g==h && v==w,
        (Handle::NativeFetch, Handle::NativeFetch) | (Handle::BrowserGlobal, Handle::BrowserGlobal)
            | (Handle::Evaluator, Handle::Evaluator) => true,
        _ => false,
    }
}

fn spend(left: &mut usize, amount: usize) -> (ok: bool)
    ensures *final(left) <= *old(left), ok ==> *final(left) == *old(left) - amount,
{
    if amount > *left { return false; }
    *left -= amount; true
}

fn holds(state: &State, caller: Owner, slot: usize, handle: Handle, work: &mut usize) -> (ok: bool)
    ensures ok ==> slot < state.slots@.len() && state.slots@[slot as int].owner == caller
        && state.slots@[slot as int].atoms@.contains(Atom::Callable(handle)),
        *final(work) <= *old(work),
{
    if slot >= state.slots.len() || !owner_equal(state.slots[slot].owner, caller) { return false; }
    let atoms = &state.slots[slot].atoms;
    if !spend(work, atoms.len()) { return false; }
    let mut i = 0;
    while i < atoms.len()
        invariant i <= atoms.len(), slot < state.slots.len(),
            state.slots@[slot as int].owner == caller,
            atoms@ == state.slots@[slot as int].atoms@, *work <= *old(work),
        decreases atoms.len() - i,
    {
        if let Atom::Callable(candidate) = atoms[i] {
            if handle_equal(candidate, handle) { return true; }
        }
        i += 1;
    }
    false
}

fn adapter(call: Invocation) -> (owner: Owner)
    ensures owner == (Owner::Adapter { grant:call.grant, instance:call.instance,
        generation:call.generation, invocation:call.invocation }),
{
    Owner::Adapter { grant:call.grant, instance:call.instance,
        generation:call.generation, invocation:call.invocation }
}

fn transport(call: Invocation) -> (handle: Handle)
    ensures handle == (Handle::Transport { grant:call.grant, instance:call.instance,
        generation:call.generation, invocation:call.invocation }),
{
    Handle::Transport { grant:call.grant, instance:call.instance,
        generation:call.generation, invocation:call.invocation }
}

/// Executable alias/closure construction copies only already held handles.
/// It never interprets data as an authority reference, including an integer
/// that happens to equal a slot or invocation identifier.
fn capture(policy: &Policy, state: &State, caller: Owner, sources: &Vec<usize>, work: &mut usize)
    -> (result: (Option<Vec<Atom>>, bool))
    requires state_safe(policy, state),
    ensures result.0.is_some() ==> authority::confined(policy, caller, result.0.unwrap()@),
        *final(work) <= *old(work),
{
    let _ = policy;
    if !spend(work, sources.len()) { return (None, true); }
    let mut atoms = Vec::new();
    let mut i = 0;
    while i < sources.len()
        invariant i <= sources.len(), state_safe(policy, state),
            authority::confined(policy, caller, atoms@), *work <= *old(work),
        decreases sources.len() - i,
    {
        let at = sources[i];
        if at >= state.slots.len() || !owner_equal(state.slots[at].owner, caller) { return (None, false); }
        let from = &state.slots[at].atoms;
        if !spend(work, from.len()) || from.len() > usize::MAX - atoms.len() { return (None, true); }
        let mut j = 0;
        while j < from.len()
            invariant j <= from.len(), authority::confined(policy, caller, atoms@),
                authority::confined(policy, caller, from@),
                atoms.len() <= usize::MAX - (from.len() - j),
            decreases from.len() - j,
        {
            atoms.push(from[j]);
            j += 1;
        }
        i += 1;
    }
    (Some(atoms), false)
}

fn append(policy: &Policy, state: &mut State, out: Observation) -> (result: Observation)
    requires old(state).step_count as int == old(state).history@.len(),
        state_at(policy, old(state), old(state).history@.push(out)),
        old(state).step_count < usize::MAX,
    ensures state_safe(policy, final(state)), result == out,
        final(state).history@ == old(state).history@.push(out),
        final(state).step_count == old(state).step_count + 1,
        final(state).calls@ == old(state).calls@, final(state).slots@ == old(state).slots@,
        final(state).instance == old(state).instance, final(state).generation == old(state).generation,
        final(state).alive == old(state).alive,
{
    let _ = policy;
    state.step_count += 1;
    state.history = Ghost(state.history@.push(out));
    out
}

// Keep the explicit Vec::new/push contracts in the audited executable path.
#[allow(clippy::vec_init_then_push)]
fn step(policy: &Policy, plans: &Vec<Plan>, state: &mut State, frame: &Frame, work: &mut usize,
    query_only: bool) -> (out: Observation)
    requires state_safe(policy, old(state)), old(state).step_count < usize::MAX,
    ensures state_safe(policy, final(state)),
        final(state).history@ == old(state).history@.push(out),
        final(state).step_count == old(state).step_count + 1,
        mediated(policy, plans, frame, out, old(state).history@),
        query_only ==> query_dispatch(out),
        *final(work) <= *old(work),
{
    if !spend(work, 1) { return append(policy, state, Observation::Incomplete); }
    let caller = frame.caller;
    let result = match &frame.command {
        Command::Enter => {
            match caller {
                Owner::Actor { actor, instance, generation } => {
                    if !state.alive || instance != state.instance || generation != state.generation {
                        return append(policy, state, Observation::Denied);
                    }
                    if state.slots.len() == usize::MAX || !spend(work, 1) {
                        return append(policy, state, Observation::Incomplete);
                    }
                    let at = state.slots.len();
                    let mut atoms = Vec::new();
                    atoms.push(Atom::Callable(Handle::ActorApi { actor, instance, generation }));
                    state.slots.push(Slot { owner:caller, atoms });
                    Observation::Value { slot:at }
                },
                _ => Observation::Denied,
            }
        },
        Command::Call { api, grant, declared_slot, approved_slot, arguments } => {
            let (actor, instance, generation) = match caller {
                Owner::Actor { actor, instance, generation } => (actor,instance,generation),
                _ => { return append(policy, state, Observation::Denied); },
            };
            if !state.alive || instance != state.instance || generation != state.generation
                || actor != grant.actor || grant.plan >= plans.len() {
                return append(policy, state, Observation::Denied);
            }
            if *api < state.slots.len() && state.slots[*api].atoms.len() > *work {
                return append(policy, state, Observation::Incomplete);
            }
            if !holds(state, caller, *api, Handle::ActorApi { actor, instance, generation }, work)
                || !effect_plan::check_grant(policy, *grant, *declared_slot, *approved_slot) {
                return append(policy, state, Observation::Denied);
            }
            if !spend(work, arguments.len()) || !spend(work, 2)
                || state.calls.len() == usize::MAX || state.slots.len() == usize::MAX {
                return append(policy, state, Observation::Incomplete);
            }
            if !authority::check_data(arguments, usize::MAX) {
                return append(policy, state, Observation::Denied);
            }
            let call = Invocation { grant:*grant, instance, generation,
                invocation:state.calls.len(), created_step:state.step_count, live:true, issued:false };
            let at = state.slots.len();
            let outcome = Observation::Opened { call, slot:at };
            append(policy, state, outcome);
            state.calls.push(call);
            let mut atoms = Vec::new(); atoms.push(Atom::Callable(transport(call)));
            state.slots.push(Slot { owner:adapter(call), atoms });
            return outcome;
        },
        Command::Issue { handle, invocation, declared_slot, approved_slot, request } => {
            if *invocation >= state.calls.len() { return append(policy, state, Observation::Denied); }
            let call = state.calls[*invocation];
            if !owner_equal(caller, adapter(call)) || call.grant.plan >= plans.len() {
                return append(policy, state, Observation::Denied);
            }
            if *handle < state.slots.len() && state.slots[*handle].atoms.len() > *work {
                return append(policy, state, Observation::Incomplete);
            }
            if !holds(state, caller, *handle, transport(call), work) {
                return append(policy, state, Observation::Denied);
            }
            let allowance = *work;
            if !spend(work, request.fields.len()) { return append(policy, state, Observation::Incomplete); }
            let mut field = 0;
            while field < request.fields.len()
                invariant field <= request.fields.len(), *work <= allowance, allowance <= *old(work),
                    state_safe(policy, state), state.history@ == old(state).history@,
                    state.step_count == old(state).step_count,
                    state.step_count < usize::MAX,
                    state.instance == old(state).instance, state.generation == old(state).generation,
                    state.alive == old(state).alive, state.calls@ == old(state).calls@,
                    *invocation < state.calls.len(), call == state.calls@[*invocation as int],
                    call.grant.plan < plans.len(), caller == adapter_spec(call),
                decreases request.fields.len() - field,
            {
                let bytes = request.fields[field].value.len();
                if !spend(work, bytes) || !spend(work, bytes) {
                    return append(policy, state, Observation::Incomplete);
                }
                field += 1;
            }
            if !dispatch::admit_dispatch_with_mode(policy, call,
                dispatch::Current { instance:state.instance, generation:state.generation, alive:state.alive },
                &plans[call.grant.plan], request,
                dispatch::Lookup { declared_slot:*declared_slot, approved_slot:*approved_slot }, allowance,
                query_only) {
                return append(policy, state, Observation::Denied);
            }
            state.calls.set(*invocation, Invocation { issued:true, ..call });
            Observation::Dispatch { call, instance:state.instance, generation:state.generation, alive:state.alive }
        },
        Command::Return { invocation, value } | Command::Deliver { invocation, value } => {
            if *invocation >= state.calls.len() { return append(policy, state, Observation::Denied); }
            let call = state.calls[*invocation];
            if !owner_equal(caller, adapter(call)) || !state.alive || !call.live
                || call.instance != state.instance || call.generation != state.generation {
                return append(policy, state, Observation::Denied);
            }
            if !spend(work, value.len()) { return append(policy, state, Observation::Incomplete); }
            if !authority::check_data(value, usize::MAX) {
                return append(policy, state, Observation::Denied);
            }
            proof {
                assert(historically_live(state.history@, call));
                assert(call.invocation == *invocation && effect_plan::permitted(policy, call.grant)
                    && frame.caller == adapter_spec(call));
                assert(transfer_mediated(policy, frame, *invocation, state.history@));
            }
            if matches!(frame.command, Command::Return { .. }) {
                state.calls.set(*invocation, Invocation { live:false, ..call });
                Observation::Returned { invocation:*invocation }
            } else { Observation::Delivered { invocation:*invocation } }
        },
        Command::Capture { sources } => {
            if state.slots.len() == usize::MAX { return append(policy, state, Observation::Incomplete); }
            let captured = capture(policy, state, caller, sources, work);
            match captured.0 {
                None => if captured.1 { Observation::Incomplete } else { Observation::Denied },
                Some(atoms) => {
                    let at = state.slots.len();
                    state.slots.push(Slot { owner:caller, atoms });
                    Observation::Value { slot:at }
                },
            }
        },
        Command::Cancel { invocation } => {
            if *invocation >= state.calls.len() { return append(policy, state, Observation::Denied); }
            let call = state.calls[*invocation];
            if !owner_equal(caller, Owner::Host) && !owner_equal(caller, adapter(call))
                && !owner_equal(caller, Owner::Actor { actor:call.grant.actor,
                    instance:call.instance, generation:call.generation }) {
                return append(policy, state, Observation::Denied);
            }
            state.calls.set(*invocation, Invocation { live:false, ..call });
            Observation::Cancelled { invocation:*invocation }
        },
        Command::Dispose => {
            if !owner_equal(caller, Owner::Host) { return append(policy, state, Observation::Denied); }
            state.alive = false; Observation::Disposed
        },
        Command::ReplaceGeneration => {
            if !owner_equal(caller, Owner::Host) || !state.alive {
                return append(policy, state, Observation::Denied);
            }
            if state.generation == usize::MAX { return append(policy, state, Observation::Incomplete); }
            state.generation += 1; Observation::Replaced
        },
        Command::Ambient => Observation::Denied,
    };
    append(policy, state, result)
}

pub open spec fn adapter_spec(call: Invocation) -> Owner {
    Owner::Adapter { grant:call.grant, instance:call.instance,
        generation:call.generation, invocation:call.invocation }
}

/// SSR `query_only` observation predicate: a dispatch carries a query grant.
pub open spec fn query_dispatch(observation: Observation) -> bool {
    match observation {
        Observation::Dispatch { call, .. } => call.grant.kind == 0,
        _ => true,
    }
}

/// Incremental `O(1)` verified mediation machine. Fields remain private so
/// callers cannot forge authority, bypass policy, or fabricate ghost history.
/// History and prior frames live strictly in `Ghost<Seq<...>>` with zero
/// runtime replay or history vector growth.
pub struct Machine {
    policy: Policy,
    plans: Vec<Plan>,
    state: State,
    halted: bool,
    query_only: bool,
    frames: Ghost<Seq<Frame>>,
}

impl Machine {
    pub closed spec fn policy(&self) -> Policy { self.policy }
    pub closed spec fn plans(&self) -> Vec<Plan> { self.plans }
    pub closed spec fn history(&self) -> Seq<Observation> { self.state.history@ }
    pub closed spec fn frames(&self) -> Seq<Frame> { self.frames@ }
    pub closed spec fn slots(&self) -> Seq<Slot> { self.state.slots@ }
    pub closed spec fn halted(&self) -> bool { self.halted }
    pub closed spec fn query_only(&self) -> bool { self.query_only }
    pub closed spec fn state_inv(&self) -> bool { state_safe(&self.policy, &self.state) }

    pub open spec fn safe(&self) -> bool {
        self.state_inv()
        && self.frames().len() == self.history().len()
        && trace_mediated_seq(&self.policy(), &self.plans(), self.frames(), self.history())
        && (!self.halted() ==> forall|i: int| 0 <= i < self.history().len() ==>
            #[trigger] self.history()[i] != Observation::Incomplete)
        && (forall|i: int, j: int| 0 <= i < j < self.history().len()
            && #[trigger] self.history()[i] == Observation::Incomplete ==>
            #[trigger] self.history()[j] == Observation::Incomplete)
        && (forall|i: int| #![trigger self.slots()[i]] 0 <= i < self.slots().len() ==>
            authority::confined(&self.policy(), self.slots()[i].owner, self.slots()[i].atoms@))
        && (self.query_only() ==> forall|i: int| 0 <= i < self.history().len() ==>
            query_dispatch(#[trigger] self.history()[i]))
    }

    pub fn new(policy: Policy, plans: Vec<Plan>, instance: usize, generation: usize) -> (machine: Self)
        ensures machine.safe(),
            machine.policy() == policy,
            machine.plans() == plans,
            machine.history() == Seq::<Observation>::empty(),
            machine.frames() == Seq::<Frame>::empty(),
            !machine.halted(),
            !machine.query_only(),
    {
        Self::new_with_mode(policy, plans, instance, generation, false)
    }

    /// SSR mode constructor: with `query_only`, every dispatch this machine
    /// ever emits carries a query (kind 0) grant.
    pub fn new_with_mode(policy: Policy, plans: Vec<Plan>, instance: usize, generation: usize,
        query_only: bool) -> (machine: Self)
        ensures machine.safe(),
            machine.policy() == policy,
            machine.plans() == plans,
            machine.history() == Seq::<Observation>::empty(),
            machine.frames() == Seq::<Frame>::empty(),
            !machine.halted(),
            machine.query_only() == query_only,
    {
        let state = State {
            instance,
            generation,
            alive: true,
            calls: Vec::new(),
            slots: Vec::new(),
            step_count: 0,
            history: Ghost(Seq::empty()),
        };
        Machine {
            policy,
            plans,
            state,
            halted: false,
            query_only,
            frames: Ghost(Seq::empty()),
        }
    }

    pub fn reset(&mut self, instance: usize, generation: usize)
        ensures final(self).safe(),
            final(self).policy() == old(self).policy(),
            final(self).plans() == old(self).plans(),
            final(self).history() == Seq::<Observation>::empty(),
            final(self).frames() == Seq::<Frame>::empty(),
            !final(self).halted(),
            final(self).query_only() == old(self).query_only(),
    {
        self.state = State {
            instance,
            generation,
            alive: true,
            calls: Vec::new(),
            slots: Vec::new(),
            step_count: 0,
            history: Ghost(Seq::empty()),
        };
        self.halted = false;
        self.frames = Ghost(Seq::empty());
    }

    pub fn step_count(&self) -> (count: usize)
        requires self.safe(),
        ensures count as int == self.history().len(),
    {
        self.state.step_count
    }

    pub fn is_halted(&self) -> (halted: bool)
        ensures halted == self.halted(),
    {
        self.halted
    }

    pub fn is_query_only(&self) -> (query_only: bool)
        ensures query_only == self.query_only(),
    {
        self.query_only
    }

    pub fn policy_ref(&self) -> (policy: &Policy)
        ensures *policy == self.policy(),
    {
        &self.policy
    }

    pub fn plans_ref(&self) -> (plans: &Vec<Plan>)
        ensures *plans == self.plans(),
    {
        &self.plans
    }

    /// Perform one `O(1)` incremental transition without replaying prior frames.
    /// Once budget exhaustion produces `Observation::Incomplete`, the machine
    /// latches `halted` so no subsequent step can silently execute a dispatch.
    pub fn step(&mut self, frame: &Frame, limit: usize) -> (out: Observation)
        requires old(self).safe(), old(self).history().len() < usize::MAX,
        ensures final(self).safe(),
            final(self).policy() == old(self).policy(),
            final(self).plans() == old(self).plans(),
            final(self).history() == old(self).history().push(out),
            final(self).frames() == old(self).frames().push(*frame),
            mediated(&final(self).policy(), &final(self).plans(), frame, out, old(self).history()),
            old(self).halted() ==> out == Observation::Incomplete && final(self).halted(),
            final(self).query_only() == old(self).query_only(),
            old(self).query_only() ==> query_dispatch(out),
    {
        let ghost before = self.state.history@;
        let ghost prev_frames = self.frames@;
        let out = if self.halted {
            append(&self.policy, &mut self.state, Observation::Incomplete)
        } else {
            let mut work = limit;
            let result = step(&self.policy, &self.plans, &mut self.state, frame, &mut work,
                self.query_only);
            if matches!(result, Observation::Incomplete) {
                self.halted = true;
            }
            result
        };
        self.frames = Ghost(self.frames@.push(*frame));
        proof {
            assert forall|i: int| 0 <= i < self.state.history@.len() implies
                mediated(&self.policy, &self.plans, &self.frames@[i],
                    #[trigger] self.state.history@[i], self.state.history@.take(i)) by {
                if i < before.len() {
                    assert(self.state.history@.take(i) =~= before.take(i));
                    assert(self.frames@[i] == prev_frames[i]);
                    assert(mediated(&self.policy, &self.plans, &prev_frames[i],
                        before[i], before.take(i)));
                } else {
                    assert(self.state.history@.take(i) =~= before);
                    assert(self.frames@[i] == *frame);
                }
            }
            if self.query_only {
                assert forall|i: int| 0 <= i < self.state.history@.len() implies
                    query_dispatch(#[trigger] self.state.history@[i]) by {
                    if i < before.len() { assert(self.state.history@[i] == before[i]); }
                }
            }
        }
        out
    }
}

/// Arbitrary finite input trace, no caller preconditions. Budget failure stops
/// with an explicit incomplete result; no later dispatch is silently executed.
/// Equivalent to `execute_with_mode(..., false)`.
pub fn execute(policy: &Policy, plans: &Vec<Plan>, instance: usize, generation: usize,
    frames: &Vec<Frame>, limit: usize) -> (report: Report)
    ensures trace_mediated(policy, plans, frames, report.observations@),
        report.complete ==> report.observations@.len() == frames@.len(),
        forall|i: int| #![trigger report.values@[i]] 0 <= i < report.values@.len() ==>
            authority::confined(policy, report.values@[i].owner, report.values@[i].atoms@),
{
    execute_with_mode(policy, plans, instance, generation, frames, limit, false)
}

/// `execute` plus the SSR `query_only` mode: with `query_only`, every
/// `Observation::Dispatch` in the report carries a query (kind 0) grant.
pub fn execute_with_mode(policy: &Policy, plans: &Vec<Plan>, instance: usize, generation: usize,
    frames: &Vec<Frame>, work_limit: usize, query_only: bool) -> (report: Report)
    ensures trace_mediated(policy, plans, frames, report.observations@),
        report.complete ==> report.observations@.len() == frames@.len(),
        forall|i: int| #![trigger report.values@[i]] 0 <= i < report.values@.len() ==>
            authority::confined(policy, report.values@[i].owner, report.values@[i].atoms@),
        query_only ==> forall|i: int| 0 <= i < report.observations@.len() ==>
            query_dispatch(#[trigger] report.observations@[i]),
{
    let mut state = State { instance, generation, alive:true, calls:Vec::new(),
        slots:Vec::new(), step_count:0, history:Ghost(Seq::empty()) };
    let mut observations: Vec<Observation> = Vec::new();
    let mut work = work_limit;
    while observations.len() < frames.len()
        invariant observations.len() <= frames.len(), state_safe(policy, &state),
            observations@ == state.history@,
            trace_mediated(policy, plans, frames, state.history@),
            query_only ==> forall|i: int| 0 <= i < state.history@.len() ==>
                query_dispatch(#[trigger] state.history@[i]),
        decreases frames.len() - observations.len(),
    {
        let index = observations.len();
        let ghost before = state.history@;
        let result = step(policy, plans, &mut state, &frames[index], &mut work, query_only);
        observations.push(result);
        proof {
            assert(observations@ =~= state.history@);
            assert forall|i: int| 0 <= i < state.history@.len() implies
                mediated(policy, plans, &frames@[i], #[trigger] state.history@[i], state.history@.take(i)) by {
                if i < before.len() {
                    assert(state.history@.take(i) =~= before.take(i));
                    assert(mediated(policy, plans, &frames@[i], before[i], before.take(i)));
                } else {
                    assert(state.history@.take(i) =~= before);
                }
            }
            if query_only {
                assert forall|i: int| 0 <= i < state.history@.len() implies
                    query_dispatch(#[trigger] state.history@[i]) by {
                    if i < before.len() { assert(state.history@[i] == before[i]); }
                }
            }
        }
        if matches!(result, Observation::Incomplete) {
            return Report { observations, values:state.slots, complete:false };
        }
    }
    Report { observations, values:state.slots, complete:true }
}

/// Connects an incremental `Machine`'s ghost history to `trace_mediated` so
/// `finite_trace_mediation` and `finite_trace_transfer` apply directly.
pub proof fn machine_matches_finite_trace(machine: &Machine, frames: &Vec<Frame>)
    requires machine.safe(), frames@ == machine.frames(),
    ensures trace_mediated(&machine.policy(), &machine.plans(), frames, machine.history()),
{
}

/// FM-03's invocation chain for any dispatch anywhere in an incremental
/// `Machine`'s ghost history, without materializing runtime frame/observation vectors.
pub proof fn machine_trace_mediation(machine: &Machine, at: int, call: Invocation,
    instance: usize, generation: usize, alive: bool)
    requires machine.safe(), 0 <= at < machine.history().len(),
        machine.history()[at] == (Observation::Dispatch { call, instance, generation, alive }),
    ensures call.created_step < at,
        historically_live(machine.history().take(at), call),
        unissued(machine.history().take(at), call),
        effect_plan::permitted(&machine.policy(), call.grant), call.live, !call.issued, alive,
        call.instance == instance, call.generation == generation,
        match machine.history()[call.created_step as int] {
            Observation::Opened { call: origin, .. } => association(origin, call)
                && effect_plan::permitted(&machine.policy(), origin.grant)
                && match &machine.frames()[call.created_step as int].command {
                    Command::Call { grant, arguments, .. } => *grant == origin.grant
                        && authority::data_only(arguments@),
                    _ => false,
                },
            _ => false,
        },
{
    let history = machine.history();
    let frames = machine.frames();
    let policy = machine.policy();
    let plans = machine.plans();
    assert(mediated(&policy, &plans, &frames[at], history[at], history.take(at)));
    assert(history.take(at)[call.created_step as int] == history[call.created_step as int]);
    assert(mediated(&policy, &plans, &frames[call.created_step as int],
        history[call.created_step as int], history.take(call.created_step as int)));
}

/// FM-01 return/delivery data-only confinement and live-invocation transfer
/// for any step in an incremental `Machine`'s ghost history.
pub proof fn machine_trace_transfer(machine: &Machine, at: int, invocation: usize)
    requires machine.safe(), 0 <= at < machine.history().len(),
        machine.history()[at] == (Observation::Returned { invocation })
            || machine.history()[at] == (Observation::Delivered { invocation }),
    ensures transfer_mediated(&machine.policy(), &machine.frames()[at], invocation,
            machine.history().take(at)),
        match &machine.frames()[at].command {
            Command::Return { invocation: input, value } => *input == invocation
                && machine.history()[at] == (Observation::Returned { invocation })
                && authority::data_only(value@),
            Command::Deliver { invocation: input, value } => *input == invocation
                && machine.history()[at] == (Observation::Delivered { invocation })
                && authority::data_only(value@),
            _ => false,
        },
{
    let history = machine.history();
    let frames = machine.frames();
    let policy = machine.policy();
    let plans = machine.plans();
    assert(mediated(&policy, &plans, &frames[at], history[at], history.take(at)));
}

/// FM-03's invocation chain for any dispatch anywhere in a finite trace.
/// `execute` establishes this premise for arbitrary input frames, without
/// requiring the untrusted caller to provide a safe state or authorized flag.
pub proof fn finite_trace_mediation(policy: &Policy, plans: &Vec<Plan>, frames: &Vec<Frame>,
    observations: Seq<Observation>, at: int, call: Invocation, instance: usize,
    generation: usize, alive: bool)
    requires trace_mediated(policy, plans, frames, observations), 0 <= at < observations.len(),
        observations[at] == (Observation::Dispatch { call, instance, generation, alive }),
    ensures call.created_step < at,
        historically_live(observations.take(at), call),
        unissued(observations.take(at), call),
        effect_plan::permitted(policy, call.grant), call.live, !call.issued, alive,
        call.instance == instance, call.generation == generation,
        match observations[call.created_step as int] {
            Observation::Opened { call: origin, .. } => association(origin, call)
                && effect_plan::permitted(policy, origin.grant)
                && match &frames@[call.created_step as int].command {
                    Command::Call { grant, arguments, .. } => *grant == origin.grant
                        && authority::data_only(arguments@),
                    _ => false,
                },
            _ => false,
        },
{
    assert(mediated(policy, plans, &frames@[at], observations[at], observations.take(at)));
    assert(observations.take(at)[call.created_step as int] == observations[call.created_step as int]);
    assert(mediated(policy, plans, &frames@[call.created_step as int],
        observations[call.created_step as int], observations.take(call.created_step as int)));
}

/// Every successful return or stream delivery carries data, never a callable,
/// from the matching authorized, historically live adapter invocation.
pub proof fn finite_trace_transfer(policy: &Policy, plans: &Vec<Plan>, frames: &Vec<Frame>,
    observations: Seq<Observation>, at: int, invocation: usize)
    requires trace_mediated(policy, plans, frames, observations), 0 <= at < observations.len(),
        observations[at] == (Observation::Returned { invocation })
            || observations[at] == (Observation::Delivered { invocation }),
    ensures transfer_mediated(policy, &frames@[at], invocation, observations.take(at)),
        match &frames@[at].command {
            Command::Return { invocation: input, value } => *input == invocation
                && observations[at] == (Observation::Returned { invocation })
                && authority::data_only(value@),
            Command::Deliver { invocation: input, value } => *input == invocation
                && observations[at] == (Observation::Delivered { invocation })
                && authority::data_only(value@),
            _ => false,
        },
{
    assert(mediated(policy, plans, &frames@[at], observations[at], observations.take(at)));
}

}
