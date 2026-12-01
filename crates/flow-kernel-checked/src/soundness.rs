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
