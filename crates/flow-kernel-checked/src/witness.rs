//! Positive claims require an actual seed-derived directed path.
use crate::{certificate::*, model::*, transfer::*};
use vstd::prelude::*;

verus! {

pub struct Witness {
    pub source: usize,
    pub node: usize,
    pub fact: Fact,
    pub edges: Vec<usize>,
}

/// FG-04 executable contract. No precondition on caller-supplied indices.
pub fn check_witness(graph: &Graph, seeds: &Vec<Seed>, witness: &Witness,
    work_limit: usize) -> (result: Check)
    ensures result == Check::Accepted ==> graph_well_formed(graph@) &&
        reachable(graph@, seeds_view(*seeds), witness.source as int, witness.node as int, witness.fact@),
{
    if witness.source >= seeds.len() || witness.node >= graph.nodes { return Check::Rejected; }
    let mut left = work_limit;
    if graph.edges.len() > left { return Check::Exhausted; }
    left -= graph.edges.len();
    if seeds.len() > left { return Check::Exhausted; }
    left -= seeds.len();
    let mut at = 0;
    while at < graph.edges.len()
        invariant at <= graph.edges.len(),
            forall|j: int| 0 <= j < at ==> {
                let edge = #[trigger] graph.edges@[j];
                edge.from < graph.nodes && edge.to < graph.nodes
            },
        decreases graph.edges.len() - at,
    {
        if graph.edges[at].from >= graph.nodes || graph.edges[at].to >= graph.nodes { return Check::Rejected; }
        at += 1;
    }
    proof {
        assert forall|j: int| 0 <= j < graph@.1.len() implies {
            let edge = #[trigger] graph@.1[j];
            0 <= edge.0 < graph@.0 && 0 <= edge.1 < graph@.0
        } by { assert(graph@.1[j] == graph.edges@[j]@); }
    }
    let mut s = 0;
    while s < seeds.len()
        invariant s <= seeds.len(),
        decreases seeds.len() - s,
    {
        if seeds[s].node >= graph.nodes { return Check::Rejected; }
        s += 1;
    }
    let seed = &seeds[witness.source];
    if seed.node >= graph.nodes { return Check::Rejected; }
    if seed.path.len() > left { return Check::Exhausted; }
    left -= seed.path.len();
    let mut current = Fact { seed: witness.source, path: copy_path(&seed.path), control: false };
    let mut node = seed.node;
    let ghost mut nodes = seq![node as int];
    let ghost mut facts = seq![current@];
    let ghost mut edges: Seq<int> = Seq::empty();
    let mut i = 0;
    while i < witness.edges.len()
        invariant
            graph_well_formed(graph@),
            i <= witness.edges.len(), node < graph.nodes,
            witness.source < seeds.len(),
            derivation(graph@, seeds_view(*seeds), witness.source as int, nodes, facts, edges),
            nodes.last() == node as int, facts.last() == current@,
        decreases witness.edges.len() - i,
    {
        if left == 0 { return Check::Exhausted; }
        left -= 1;
        let at = witness.edges[i];
        if at >= graph.edges.len() { return Check::Rejected; }
        let edge = &graph.edges[at];
        if edge.from != node || edge.to >= graph.nodes { return Check::Rejected; }
        // Each transfer step can copy/shift at most max(initial length, 12)
        // segments. Charging one step at a time avoids unchecked products.
        let width = if current.path.len() < 12 { 12 } else { current.path.len() };
        let mut step_budget = edge.steps.len();
        while step_budget > 0
            invariant step_budget <= edge.steps.len(),
            decreases step_budget,
        {
            if width > left || left - width == 0 { return Check::Exhausted; }
            left -= width;
            left -= 1;
            step_budget -= 1;
        }
        let ghost before = current@;
        current = match transfer(current, &edge.steps) { None => return Check::Rejected, Some(next) => next };
        proof {
            let old_nodes = nodes;
            let old_facts = facts;
            let old_edges = edges;
            nodes = nodes.push(edge.to as int);
            facts = facts.push(current@);
            edges = edges.push(at as int);
            assert forall|j: int| 0 <= j < edges.len() implies {
                let index = #[trigger] edges[j];
                0 <= index < graph@.1.len() && graph@.1[index].0 == nodes[j]
                && graph@.1[index].1 == nodes[j + 1]
                && transfer_spec(facts[j], graph@.1[index].2) == Some(facts[j + 1])
            } by {
                if j < old_edges.len() { assert(old_edges[j] == edges[j]); }
                else {
                    assert(graph@.1[at as int] == edge@);
                    assert(transfer_spec(before, edge.steps@) == Some(current@));
                }
            }
        }
        node = edge.to;
        i += 1;
    }
    if current.path.len() > left { return Check::Exhausted; }
    if node != witness.node || !fact_equal(&current, &witness.fact) { return Check::Rejected; }
    proof {
        assert(derivation(graph@, seeds_view(*seeds), witness.source as int, nodes, facts, edges));
        assert(nodes.last() == witness.node as int && facts.last() == witness.fact@);
    }
    Check::Accepted
}

}
