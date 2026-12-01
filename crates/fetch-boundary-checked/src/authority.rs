//! Reachable callable authority is distinct from ordinary data. An alias keeps
//! its handle; a closure carries the union of handles reachable from captures.
//! This is an explicit abstract value semantics, not a theorem about JS heaps.
use crate::effect_plan::{grant_equal, Grant, Policy};
use vstd::prelude::*;

verus! {

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Owner {
    Host,
    Actor { actor: usize, instance: usize, generation: usize },
    Adapter { grant: Grant, instance: usize, generation: usize, invocation: usize },
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Handle {
    ActorApi { actor: usize, instance: usize, generation: usize },
    Transport { grant: Grant, instance: usize, generation: usize, invocation: usize },
    NativeFetch,
    BrowserGlobal,
    Evaluator,
}

/// Scalars and data-container structure carry no handles. Closures and objects
/// containing callables contribute their transitively reachable handles instead.
/// Flattening real values into this representation is part of F-A2/F-A3.
#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Atom { Data, Callable(Handle) }

pub open spec fn owned(policy: &Policy, owner: Owner, handle: Handle) -> bool {
    match (owner, handle) {
        (Owner::Actor { actor, instance, generation },
            Handle::ActorApi { actor: a, instance: i, generation: g }) =>
                actor == a && instance == i && generation == g,
        (Owner::Adapter { grant, instance, generation, invocation },
            Handle::Transport { grant: p, instance: i, generation: g, invocation: v }) =>
                grant == p && crate::effect_plan::permitted(policy, grant)
                    && instance == i && generation == g && invocation == v,
        _ => false,
    }
}

pub open spec fn confined(policy: &Policy, owner: Owner, atoms: Seq<Atom>) -> bool {
    forall|i: int| 0 <= i < atoms.len() ==> match #[trigger] atoms[i] {
        Atom::Data => true,
        Atom::Callable(handle) => owned(policy, owner, handle),
    }
}

pub open spec fn data_only(atoms: Seq<Atom>) -> bool {
    forall|i: int| 0 <= i < atoms.len() ==> #[trigger] atoms[i] == Atom::Data
}

/// Membership hints must still identify a real, independently approved grant.
pub fn check_owned(policy: &Policy, owner: Owner, handle: Handle,
    declared_slot: usize, approved_slot: usize) -> (ok: bool)
    ensures ok ==> owned(policy, owner, handle),
{
    match (owner, handle) {
        (Owner::Actor { actor, instance, generation },
            Handle::ActorApi { actor: a, instance: i, generation: g }) =>
                actor == a && instance == i && generation == g,
        (Owner::Adapter { grant, instance, generation, invocation },
            Handle::Transport { grant: p, instance: i, generation: g, invocation: v }) =>
                grant_equal(grant, p) && instance == i && generation == g && invocation == v
                    && crate::effect_plan::check_grant(policy, grant, declared_slot, approved_slot),
        _ => false,
    }
}

pub fn check_value(policy: &Policy, owner: Owner, atoms: &Vec<Atom>,
    declared_slot: usize, approved_slot: usize, limit: usize) -> (ok: bool)
    ensures ok ==> confined(policy, owner, atoms@),
{
    if atoms.len() > limit { return false; }
    let mut i = 0;
    while i < atoms.len()
        invariant i <= atoms.len(), confined(policy, owner, atoms@.take(i as int)),
        decreases atoms.len() - i,
    {
        match atoms[i] {
            Atom::Data => {},
            Atom::Callable(handle) => {
                if !check_owned(policy, owner, handle, declared_slot, approved_slot) { return false; }
            },
        }
        i += 1;
    }
    proof { assert(atoms@.take(atoms.len() as int) =~= atoms@); }
    true
}

/// Return-boundary admission rejects callable authority even when it would be
/// legitimate inside the sender's compartment. There is no callable result tag.
pub fn check_data(atoms: &Vec<Atom>, limit: usize) -> (ok: bool)
    ensures ok ==> data_only(atoms@),
{
    if atoms.len() > limit { return false; }
    let mut i = 0;
    while i < atoms.len()
        invariant i <= atoms.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] atoms@[j] == Atom::Data,
        decreases atoms.len() - i,
    {
        if !matches!(atoms[i], Atom::Data) { return false; }
        i += 1;
    }
    true
}

/// Aliasing, retaining, or packaging handles cannot make an ambient handle
/// admissible. Lifetime retirement is checked separately at dispatch: a stale
/// handle can remain reachable without retaining permission to issue a request.
pub proof fn confined_has_no_ambient(policy: &Policy, owner: Owner, atoms: Seq<Atom>, at: int)
    requires confined(policy, owner, atoms), 0 <= at < atoms.len(),
    ensures atoms[at] != Atom::Callable(Handle::NativeFetch),
        atoms[at] != Atom::Callable(Handle::BrowserGlobal),
        atoms[at] != Atom::Callable(Handle::Evaluator),
{
}

pub proof fn closure_preserves_authority(policy: &Policy, owner: Owner,
    left: Seq<Atom>, right: Seq<Atom>)
    requires confined(policy, owner, left), confined(policy, owner, right),
    ensures confined(policy, owner, left + right),
{
    assert forall|i: int| 0 <= i < (left + right).len() implies
        match #[trigger] (left + right)[i] {
            Atom::Data => true,
            Atom::Callable(handle) => owned(policy, owner, handle),
        } by {
        if i < left.len() { assert((left + right)[i] == left[i]); }
        else { assert((left + right)[i] == right[i - left.len()]); }
    }
}

}
