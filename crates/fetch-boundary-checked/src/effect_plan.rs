//! Grant identities are supplied by an explicitly unproved, injective interner.
//! Hints select candidates; acceptance compares the full candidate identity.
use vstd::prelude::*;

verus! {

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub struct Grant {
    pub actor: usize,
    pub capability: usize,
    pub binding: usize,
    pub export: usize,
    pub plan: usize,
    /// Query=0, mutation=1, stream=2. No unknown operation kind is admitted.
    pub kind: u8,
}

pub struct Policy {
    pub declared: Vec<Grant>,
    pub approved: Vec<Grant>,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Effect {
    /// A compiler-classified operation with no Fetch API authority.
    /// Correct classification is the unproved conversion obligation F-A2.
    Pure,
    Invoke { grant: Grant, declared_slot: usize, approved_slot: usize },
    /// Unknown or ambient effects have a representable rejecting case.
    Ambient,
    Unknown,
}

#[derive(Structural, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Verdict { Accepted, Denied, Incomplete }

/// Independent authorization policy: membership in two separately supplied sets.
/// Candidate lookup slots do not occur in this definition.
pub open spec fn permitted(policy: &Policy, grant: Grant) -> bool {
    grant.kind <= 2
    && policy.declared@.contains(grant)
    && policy.approved@.contains(grant)
}

pub open spec fn effect_allowed(policy: &Policy, effect: Effect) -> bool {
    match effect {
        Effect::Pure => true,
        Effect::Invoke { grant, .. } => permitted(policy, grant),
        Effect::Ambient | Effect::Unknown => false,
    }
}

pub open spec fn plan_allowed(policy: &Policy, effects: Seq<Effect>) -> bool {
    forall|i: int| 0 <= i < effects.len() ==> effect_allowed(policy, #[trigger] effects[i])
}

pub fn grant_equal(a: Grant, b: Grant) -> (equal: bool)
    ensures equal == (a == b),
{
    a.actor == b.actor && a.capability == b.capability && a.binding == b.binding
        && a.export == b.export && a.plan == b.plan && a.kind == b.kind
}

/// Public entry point, with no caller preconditions and constant-time lookup.
pub fn check_grant(policy: &Policy, grant: Grant, declared_slot: usize,
    approved_slot: usize) -> (accepted: bool)
    ensures accepted ==> permitted(policy, grant),
{
    if grant.kind > 2 || declared_slot >= policy.declared.len()
        || approved_slot >= policy.approved.len() { return false; }
    grant_equal(policy.declared[declared_slot], grant)
        && grant_equal(policy.approved[approved_slot], grant)
}

/// Validate every supplied effect. Exhaustion never certifies a partial prefix.
/// Resource limits are caller selected; neither scanning the policy nor copying
/// effects is needed. O(number of effects) work, O(1) additional storage.
pub fn check_plan(policy: &Policy, effects: &Vec<Effect>, limit: usize) -> (result: Verdict)
    ensures result == Verdict::Accepted ==> plan_allowed(policy, effects@),
{
    if effects.len() > limit { return Verdict::Incomplete; }
    let mut i = 0;
    while i < effects.len()
        invariant i <= effects.len(),
            forall|j: int| 0 <= j < i ==> effect_allowed(policy, #[trigger] effects@[j]),
        decreases effects.len() - i,
    {
        match effects[i] {
            Effect::Pure => {},
            Effect::Invoke { grant, declared_slot, approved_slot } => {
                if !check_grant(policy, grant, declared_slot, approved_slot) {
                    return Verdict::Denied;
                }
            },
            Effect::Ambient | Effect::Unknown => { return Verdict::Denied; },
        }
        i += 1;
    }
    Verdict::Accepted
}

}
