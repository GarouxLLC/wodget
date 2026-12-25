use crate::model::*;
#[allow(unused_imports)] // Lemmas are proof-only and erased by ordinary Cargo.
use crate::soundness::*;
use vstd::prelude::*;

verus! {

pub fn segment_equal(a: Segment, b: Segment) -> (equal: bool)
    ensures equal == (a == b),
{
    match (a, b) {
        (Segment::Field(x), Segment::Field(y)) => x == y,
        (Segment::Each, Segment::Each) => true,
        (Segment::Variant(x), Segment::Variant(y)) => x == y,
        _ => false,
    }
}

pub fn segment_kind_equal(a: Segment, b: Segment) -> (equal: bool)
    ensures equal == same_kind(a, b),
{
    matches!((a, b), (Segment::Field(_), Segment::Field(_))
        | (Segment::Each, Segment::Each) | (Segment::Variant(_), Segment::Variant(_)))
}

pub fn step(f: Fact, s: Step) -> (result: Option<Fact>)
    ensures result_view(result) == step_spec(f@, s),
{
    match s {
        Step::Select(segment) => {
            if f.path.is_empty() { Some(f) }
            else if segment_equal(f.path[0], segment) {
                let mut path = f.path;
                path.remove(0);
                Some(Fact { seed: f.seed, path, control: f.control })
            } else if segment_kind_equal(f.path[0], segment) { None }
            else { Some(Fact { seed: f.seed, path: Vec::new(), control: f.control }) }
        },
        Step::Wrap(segment) => {
            let ghost original = f.path@;
            let mut path = f.path;
            path.truncate(11);
            path.insert(0, segment);
            proof {
                let joined = seq![segment] + original;
                assert(path@ =~= joined.take(if joined.len() > 12 { 12 } else { joined.len() } as int));
            }
            Some(Fact { seed: f.seed, path, control: f.control })
        },
        Step::Flatten => Some(Fact { seed: f.seed, path: Vec::new(), control: f.control }),
        Step::Control => Some(Fact { seed: f.seed, path: Vec::new(), control: true }),
        Step::Whole => if f.path.is_empty() { Some(f) } else { None },
    }
}

pub fn transfer(f: Fact, steps: &Vec<Step>) -> (result: Option<Fact>)
    ensures result_view(result) == transfer_spec(f@, steps@),
{
    let ghost initial = f@;
    let mut current = Some(f);
    let mut i = 0;
    while i < steps.len()
        invariant
            0 <= i <= steps.len(),
            result_view(current) == transfer_spec(initial, steps@.take(i as int)),
        decreases steps.len() - i,
    {
        let ghost prefix = steps@.take(i as int);
        proof {
            assert(steps@.take(i as int + 1).drop_last() =~= prefix);
            assert(steps@.take(i as int + 1).last() == steps@[i as int]);
        }
        current = match current { None => None, Some(value) => step(value, steps[i]) };
        i += 1;
    }
    proof { assert(steps@.take(steps.len() as int) =~= steps@); }
    current
}

pub fn compatible(a: &Vec<Segment>, b: &Vec<Segment>) -> (result: bool)
    ensures result == compatible_spec(a@, b@),
{
    proof {
        assert(a@.skip(0) =~= a@);
        assert(b@.skip(0) =~= b@);
    }
    let mut i = 0;
    while i < a.len() && i < b.len()
        invariant
            0 <= i <= a.len(), 0 <= i <= b.len(),
            compatible_spec(a@, b@) == compatible_spec(a@.skip(i as int), b@.skip(i as int)),
        decreases a.len() - i,
    {
        if !segment_equal(a[i], b[i]) {
            return !segment_kind_equal(a[i], b[i]);
        }
        proof {
            assert(a@.skip(i as int).drop_first() =~= a@.skip(i as int + 1));
            assert(b@.skip(i as int).drop_first() =~= b@.skip(i as int + 1));
        }
        i += 1;
    }
    true
}

fn step_overrides(last: Step, s: Step) -> (result: bool)
    ensures result == overrides(last, s),
{
    matches!(last, Step::Flatten | Step::Wrap(_)) && matches!(s, Step::Flatten | Step::Control)
}

fn step_absorbs(last: Step, s: Step) -> (result: bool)
    ensures result == absorbs(last, s),
{
    match last {
        Step::Flatten => matches!(s, Step::Select(_) | Step::Whole | Step::Flatten),
        Step::Control => !matches!(s, Step::Wrap(_)),
        _ => false,
    }
}

/// FG-06 executable step-list builder: exact algebraic simplification only.
pub fn push_step(out: &mut Vec<Step>, s: Step)
    ensures forall|f: FactView| #[trigger] transfer_spec(f, final(out)@) == transfer_spec(f, old(out)@.push(s)),
{
    let ghost before = out@;
    while !out.is_empty() && step_overrides(out[out.len() - 1], s)
        invariant forall|f: FactView| #[trigger] transfer_spec(f, out@.push(s)) == transfer_spec(f, before.push(s)),
        decreases out.len(),
    {
        let ghost prior = out@;
        let ghost last = out@.last();
        out.pop();
        proof {
            assert(prior =~= out@.push(last));
            assert forall|f: FactView| #[trigger] transfer_spec(f, out@.push(s)) == transfer_spec(f, before.push(s)) by {
                override_push(f, out@, last, s);
                assert(transfer_spec(f, prior.push(s)) == transfer_spec(f, before.push(s)));
            }
        }
    }
    if !out.is_empty() && step_absorbs(out[out.len() - 1], s) {
        proof {
            let last = out@.last();
            assert(out@ =~= out@.drop_last().push(last));
            assert forall|f: FactView| #[trigger] transfer_spec(f, out@) == transfer_spec(f, before.push(s)) by {
                absorb_push(f, out@.drop_last(), last, s);
                assert(transfer_spec(f, out@.push(s)) == transfer_spec(f, before.push(s)));
            }
        }
        return;
    }
    out.push(s);
}

/// FG-06: rebuilds a step list through `push_step` with identical semantics.
pub fn compact(steps: &Vec<Step>) -> (out: Vec<Step>)
    ensures forall|f: FactView| #[trigger] transfer_spec(f, out@) == transfer_spec(f, steps@),
{
    let mut out: Vec<Step> = Vec::new();
    proof { assert(steps@.take(0) =~= out@); }
    let mut i = 0;
    while i < steps.len()
        invariant
            i <= steps.len(),
            forall|f: FactView| #[trigger] transfer_spec(f, out@) == transfer_spec(f, steps@.take(i as int)),
        decreases steps.len() - i,
    {
        let ghost prior = out@;
        push_step(&mut out, steps[i]);
        proof {
            assert(steps@.take(i as int + 1) =~= steps@.take(i as int).push(steps@[i as int]));
            assert forall|f: FactView| #[trigger] transfer_spec(f, out@) == transfer_spec(f, steps@.take(i as int + 1)) by {
                transfer_push(f, prior, steps@[i as int]);
                transfer_push(f, steps@.take(i as int), steps@[i as int]);
                assert(transfer_spec(f, prior) == transfer_spec(f, steps@.take(i as int)));
            }
        }
        i += 1;
    }
    proof { assert(steps@.take(steps.len() as int) =~= steps@); }
    out
}

pub fn copy_path(input: &Vec<Segment>) -> (path: Vec<Segment>)
    ensures path@ == input@,
{
    let mut path = Vec::new();
    let mut i = 0;
    while i < input.len()
        invariant i <= input.len(), path@ == input@.take(i as int),
        decreases input.len() - i,
    {
        path.push(input[i]);
        proof { assert(path@ =~= input@.take(i as int + 1)); }
        i += 1;
    }
    proof { assert(input@.take(input.len() as int) =~= input@); }
    path
}

pub fn copy_fact(f: &Fact) -> (result: Fact)
    ensures result@ == f@,
{
    Fact { seed: f.seed, path: copy_path(&f.path), control: f.control }
}

pub fn fact_equal(a: &Fact, b: &Fact) -> (result: bool)
    ensures result == (a@ == b@),
{
    if a.seed != b.seed || a.control != b.control || a.path.len() != b.path.len() { return false; }
    let mut i = 0;
    while i < a.path.len()
        invariant
            i <= a.path.len(), a.path.len() == b.path.len(),
            a.seed == b.seed, a.control == b.control,
            forall|j: int| 0 <= j < i ==> #[trigger] a.path@[j] == b.path@[j],
        decreases a.path.len() - i,
    {
        if !segment_equal(a.path[i], b.path[i]) { return false; }
        i += 1;
    }
    proof { assert(a.path@ =~= b.path@); }
    true
}

}
