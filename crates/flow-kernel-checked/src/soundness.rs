//! Graph-theoretic lemmas independent of the candidate-producing solver.
#[allow(unused_imports)] // All uses are proof-only and erased by ordinary Cargo.
use crate::model::*;
use vstd::prelude::*;

verus! {

/// FG-01 includes every graph path, even one whose transfers discard facts.
pub proof fn slice_preserves_graph_path(g: GraphView, nodes: Seq<int>, edges: Seq<int>,
    roots: Seq<int>, slice: Seq<bool>, at: int)
    requires graph_path(g, nodes, edges), slice_closed(g, roots, slice),
        roots.contains(nodes.last()), 0 <= at < nodes.len(),
    ensures slice[nodes[at]],
    decreases nodes.len() - at,
{
    if at < nodes.len() - 1 {
        slice_preserves_graph_path(g, nodes, edges, roots, slice, at + 1);
        assert(0 <= edges[at] < g.1.len());
        assert(g.1[edges[at]].0 == nodes[at]);
        assert(g.1[edges[at]].1 == nodes[at + 1]);
    } else {
        let r = choose|r: int| 0 <= r < roots.len() && roots[r] == nodes.last();
        assert(slice[roots[r]]);
    }
}

pub proof fn transfer_preserves_source(f: FactView, steps: Seq<Step>)
    requires transfer_spec(f, steps).is_some(),
    ensures transfer_spec(f, steps).unwrap().0 == f.0,
    decreases steps.len(),
{
    if steps.len() > 0 {
        let before = transfer_spec(f, steps.drop_last());
        assert(before.is_some());
        transfer_preserves_source(f, steps.drop_last());
        assert(step_spec(before.unwrap(), steps.last()).is_some());
    }
}

proof fn path_preserves_source(g: GraphView, seeds: Seq<SeedView>, source: int,
    nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>, at: int)
    requires derivation(g, seeds, source, nodes, facts, edges), 0 <= at < facts.len(),
    ensures facts[at].0 == source,
    decreases at,
{
    if at > 0 {
        path_preserves_source(g, seeds, source, nodes, facts, edges, at - 1);
        let edge = edges[at - 1];
        assert(transfer_spec(facts[at - 1], g.1[edge].2) == Some(facts[at]));
        transfer_preserves_source(facts[at - 1], g.1[edge].2);
    }
}

pub proof fn reachable_preserves_source(g: GraphView, seeds: Seq<SeedView>, source: int,
    node: int, fact: FactView)
    requires reachable(g, seeds, source, node, fact),
    ensures fact.0 == source,
{
    let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges) && nodes.last() == node && facts.last() == fact;
    path_preserves_source(g, seeds, source, nodes, facts, edges, facts.len() as int - 1);
}

/// FG-01 on a concrete arbitrary finite derivation. Backward closure alone
/// puts every predecessor in the slice; no graph-search result is trusted.
pub proof fn slice_preserves_path(g: GraphView, seeds: Seq<SeedView>, source: int,
    nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>,
    roots: Seq<int>, slice: Seq<bool>, at: int)
    requires
        derivation(g, seeds, source, nodes, facts, edges),
        slice_closed(g, roots, slice),
        slice[nodes.last()],
        0 <= at < nodes.len(),
    ensures slice[nodes[at]],
    decreases nodes.len() - at,
{
    if at < nodes.len() - 1 {
        slice_preserves_path(g, seeds, source, nodes, facts, edges, roots, slice, at + 1);
        assert(0 <= edges[at] < g.1.len());
        assert(g.1[edges[at]].0 == nodes[at]);
        assert(g.1[edges[at]].1 == nodes[at + 1]);
    }
}

/// FG-02 for a path prefix. Facts come from seed/edge semantics, while the
/// certificate supplies only independently checked local closure.
pub proof fn certificate_covers_path(g: GraphView, seeds: Seq<SeedView>, source: int,
    nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>, roots: Seq<int>,
    slice: Seq<bool>, held: Seq<Set<FactView>>, at: int)
    requires
        derivation(g, seeds, source, nodes, facts, edges),
        slice_closed(g, roots, slice), solution_closed(g, seeds, slice, held),
        slice[nodes.last()], 0 <= at < nodes.len(),
    ensures held[nodes[at]].contains(facts[at]),
    decreases at,
{
    slice_preserves_path(g, seeds, source, nodes, facts, edges, roots, slice, at);
    if at == 0 {
        assert(seeds[source].0 == nodes[0]);
    } else {
        certificate_covers_path(g, seeds, source, nodes, facts, edges, roots, slice, held, at - 1);
        let edge = edges[at - 1];
        assert(transfer_spec(facts[at - 1], g.1[edge].2) == Some(facts[at]));
        assert(held[g.1[edge].0].contains(facts[at - 1]));
    }
}

pub proof fn certificate_coverage(g: GraphView, seeds: Seq<SeedView>, source: int,
    node: int, fact: FactView, roots: Seq<int>, slice: Seq<bool>, held: Seq<Set<FactView>>)
    requires
        slice_closed(g, roots, slice), solution_closed(g, seeds, slice, held),
        0 <= node < g.0, slice[node], reachable(g, seeds, source, node, fact),
    ensures held[node].contains(fact),
{
    let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges) && nodes.last() == node && facts.last() == fact;
    certificate_covers_path(g, seeds, source, nodes, facts, edges, roots, slice, held, nodes.len() as int - 1);
}

/// FG-05 helper: a derivation can only start at an actual seed.
pub proof fn reachable_source_bound(g: GraphView, seeds: Seq<SeedView>, source: int,
    node: int, fact: FactView)
    requires reachable(g, seeds, source, node, fact),
    ensures 0 <= source < seeds.len(),
{
    let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges) && nodes.last() == node && facts.last() == fact;
}

/// FG-06: optional composition with one further step.
pub open spec fn then_step(r: Option<FactView>, s: Step) -> Option<FactView> {
    match r { None => None, Some(g) => step_spec(g, s) }
}

pub open spec fn then_transfer(r: Option<FactView>, steps: Seq<Step>) -> Option<FactView> {
    match r { None => None, Some(g) => transfer_spec(g, steps) }
}

/// FG-06: appending one step applies it to the earlier result.
pub proof fn transfer_push(f: FactView, a: Seq<Step>, s: Step)
    ensures transfer_spec(f, a.push(s)) == then_step(transfer_spec(f, a), s),
{
    assert(a.push(s).drop_last() =~= a);
}

/// FG-06: step-list composition law.
pub proof fn transfer_compose(f: FactView, a: Seq<Step>, b: Seq<Step>)
    ensures transfer_spec(f, a + b) == then_transfer(transfer_spec(f, a), b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((a + b).last() == b.last());
        transfer_compose(f, a, b.drop_last());
    }
}

/// FG-06: no step clears an established control dependency.
pub proof fn step_keeps_control(f: FactView, s: Step)
    requires f.2, step_spec(f, s).is_some(),
    ensures step_spec(f, s).unwrap().2,
{
}

pub proof fn transfer_keeps_control(f: FactView, steps: Seq<Step>)
    requires f.2, transfer_spec(f, steps).is_some(),
    ensures transfer_spec(f, steps).unwrap().2,
    decreases steps.len(),
{
    if steps.len() > 0 {
        transfer_keeps_control(f, steps.drop_last());
        step_keeps_control(transfer_spec(f, steps.drop_last()).unwrap(), steps.last());
    }
}

/// FG-06: once a `Control` step is crossed, every later fact is a control fact.
pub proof fn control_is_sticky(f: FactView, a: Seq<Step>, b: Seq<Step>)
    requires transfer_spec(f, a.push(Step::Control) + b).is_some(),
    ensures transfer_spec(f, a.push(Step::Control) + b).unwrap().2,
{
    transfer_compose(f, a.push(Step::Control), b);
    transfer_push(f, a, Step::Control);
    transfer_keeps_control(transfer_spec(f, a.push(Step::Control)).unwrap(), b);
}

/// FG-06: `s` overwrites everything the never-failing step `last` changed.
pub open spec fn overrides(last: Step, s: Step) -> bool {
    let total = match last { Step::Flatten => true, Step::Wrap(_) => true, _ => false };
    let rewrites = match s { Step::Flatten => true, Step::Control => true, _ => false };
    total && rewrites
}

/// FG-06: `s` is the identity on every result of `last`.
pub open spec fn absorbs(last: Step, s: Step) -> bool {
    match last {
        Step::Flatten => match s { Step::Select(_) => true, Step::Whole => true, Step::Flatten => true, _ => false },
        Step::Control => match s { Step::Wrap(_) => false, _ => true },
        _ => false,
    }
}

pub proof fn override_push(f: FactView, prefix: Seq<Step>, last: Step, s: Step)
    requires overrides(last, s),
    ensures transfer_spec(f, prefix.push(last).push(s)) == transfer_spec(f, prefix.push(s)),
{
    transfer_push(f, prefix.push(last), s);
    transfer_push(f, prefix, last);
    transfer_push(f, prefix, s);
}

pub proof fn absorb_push(f: FactView, prefix: Seq<Step>, last: Step, s: Step)
    requires absorbs(last, s),
    ensures transfer_spec(f, prefix.push(last).push(s)) == transfer_spec(f, prefix.push(last)),
{
    transfer_push(f, prefix.push(last), s);
    transfer_push(f, prefix, last);
}

/// FG-06: truncating a path only widens what it is compatible with.
pub proof fn take_preserves_compatibility(a: Seq<Segment>, q: Seq<Segment>, n: int)
    requires 0 <= n <= a.len(), compatible_spec(a, q),
    ensures compatible_spec(a.take(n), q),
    decreases n,
{
    if n > 0 && q.len() > 0 {
        assert(a.take(n)[0] == a[0]);
        if a[0] == q[0] {
            assert(a.take(n).drop_first() =~= a.drop_first().take(n - 1));
            take_preserves_compatibility(a.drop_first(), q.drop_first(), n - 1);
        }
    }
}

/// FG-06: 12-segment `Wrap` widening subsumes the unwidened path.
pub proof fn wrap_widening_subsumes(f: FactView, seg: Segment, q: Seq<Segment>)
    requires compatible_spec(seq![seg] + f.1, q),
    ensures compatible_spec(step_spec(f, Step::Wrap(seg)).unwrap().1, q),
{
    let path = seq![seg] + f.1;
    take_preserves_compatibility(path, q, if path.len() > 12 { 12 } else { path.len() } as int);
}

/// FG-03. Exclusion uses the proved coverage lemma, not candidate minimality.
pub proof fn graph_exclusion(g: GraphView, seeds: Seq<SeedView>, source: int,
    node: int, probe: Seq<Segment>, roots: Seq<int>, slice: Seq<bool>, held: Seq<Set<FactView>>)
    requires
        slice_closed(g, roots, slice), solution_closed(g, seeds, slice, held),
        0 <= node < g.0, slice[node],
        forall|f: FactView| #[trigger] held[node].contains(f) && f.0 == source
            ==> !compatible_spec(f.1, probe),
    ensures forall|f: FactView| #[trigger] reachable(g, seeds, source, node, f)
        ==> !compatible_spec(f.1, probe),
{
    assert forall|f: FactView| #[trigger] reachable(g, seeds, source, node, f)
        implies !compatible_spec(f.1, probe) by {
        certificate_coverage(g, seeds, source, node, f, roots, slice, held);
        reachable_preserves_source(g, seeds, source, node, f);
    }
}

}
