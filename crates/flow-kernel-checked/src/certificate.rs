//! Untrusted certificate admission. No solver correctness premise is required.
use crate::model::*;
use crate::transfer::*;
use vstd::prelude::*;

verus! {

/// Lookup hints are untrusted indices, checked against actual transfer results.
/// This avoids quadratic searches through fact sets. A row corresponds to an
/// edge and has one target-fact slot per fact at the source of that edge.
pub struct Certificate {
    pub facts: Vec<Vec<Fact>>,
    pub seed_slots: Vec<usize>,
    pub edge_slots: Vec<Vec<Option<usize>>>,
}

pub open spec fn fact_set(facts: Vec<Fact>) -> Set<FactView> {
    facts@.map(|i: int, f: Fact| f@).to_set()
}

pub open spec fn held_view(cert: Certificate) -> Seq<Set<FactView>> {
    cert.facts@.map(|i: int, fs: Vec<Fact>| fact_set(fs))
}

pub open spec fn seeds_view(seeds: Vec<Seed>) -> Seq<SeedView> {
    seeds@.map(|i: int, seed: Seed| seed@)
}

proof fn indexed_fact_is_member(facts: Vec<Fact>, at: int)
    requires 0 <= at < facts.len(),
    ensures fact_set(facts).contains(facts@[at]@),
{
    let views = facts@.map(|i: int, f: Fact| f@);
    assert(views[at] == facts@[at]@);
}

proof fn member_has_index(facts: Vec<Fact>, f: FactView)
    requires fact_set(facts).contains(f),
    ensures exists|i: int| 0 <= i < facts.len() && #[trigger] facts@[i]@ == f,
{
    let views = facts@.map(|i: int, value: Fact| value@);
    let i = choose|i: int| 0 <= i < views.len() && views[i] == f;
    assert(facts@[i]@ == f);
}

pub open spec fn edge_closed(steps: Seq<Step>, from: Vec<Fact>, to: Vec<Fact>) -> bool {
    forall|f: FactView| #[trigger] fact_set(from).contains(f) && transfer_spec(f, steps).is_some()
        ==> fact_set(to).contains(transfer_spec(f, steps).unwrap())
}

/// Each lookup hint is checked locally against independently computed transfer.
fn check_edge(steps: &Vec<Step>, from: &Vec<Fact>, to: &Vec<Fact>, slots: &Vec<Option<usize>>) -> (accepted: bool)
    ensures accepted ==> edge_closed(steps@, *from, *to),
{
    if slots.len() != from.len() { return false; }
    let mut i = 0;
    while i < from.len()
        invariant
            i <= from.len(), slots.len() == from.len(),
            forall|j: int| 0 <= j < i && transfer_spec(#[trigger] from@[j]@, steps@).is_some()
                ==> fact_set(*to).contains(transfer_spec(from@[j]@, steps@).unwrap()),
        decreases from.len() - i,
    {
        let next = transfer(copy_fact(&from[i]), steps);
        match next {
            None => { if slots[i].is_some() { return false; } },
            Some(value) => {
                let at = match slots[i] { None => return false, Some(at) => at };
                if at >= to.len() || !fact_equal(&value, &to[at]) { return false; }
                proof { indexed_fact_is_member(*to, at as int); }
            },
        }
        i += 1;
    }
    proof {
        assert forall|f: FactView| #[trigger] fact_set(*from).contains(f) && transfer_spec(f, steps@).is_some()
            implies fact_set(*to).contains(transfer_spec(f, steps@).unwrap()) by {
            member_has_index(*from, f);
            let at = choose|at: int| 0 <= at < from.len() && #[trigger] from@[at]@ == f;
        }
    }
    true
}

fn seed_equal(fact: &Fact, source: usize, seed: &Seed) -> (equal: bool)
    ensures equal == (fact@ == (source as int, seed.path@, false)),
{
    if fact.seed != source || fact.control || fact.path.len() != seed.path.len() { return false; }
    let mut i = 0;
    while i < seed.path.len()
        invariant
            i <= seed.path.len(), fact.path.len() == seed.path.len(),
            fact.seed == source, !fact.control,
            forall|j: int| 0 <= j < i ==> #[trigger] fact.path@[j] == seed.path@[j],
        decreases seed.path.len() - i,
    {
        if !segment_equal(fact.path[i], seed.path[i]) { return false; }
        i += 1;
    }
    proof { assert(fact.path@ =~= seed.path@); }
    true
}

pub fn check_solution(graph: &Graph, seeds: &Vec<Seed>, slice: &Vec<bool>, cert: &Certificate) -> (accepted: bool)
    ensures accepted ==> solution_closed(graph@, seeds_view(*seeds), slice@, held_view(*cert)),
{
    if cert.facts.len() != graph.nodes || slice.len() != graph.nodes
        || cert.seed_slots.len() != seeds.len() || cert.edge_slots.len() != graph.edges.len() { return false; }
    let mut n = 0;
    while n < cert.facts.len()
        invariant n <= cert.facts.len(),
        decreases cert.facts.len() - n,
    {
        let mut f = 0;
        while f < cert.facts[n].len()
            invariant n < cert.facts.len(), f <= cert.facts@[n as int].len(),
            decreases cert.facts@[n as int].len() - f,
        {
            if cert.facts[n][f].seed >= seeds.len() { return false; }
            f += 1;
        }
        n += 1;
    }
    let mut s = 0;
    while s < seeds.len()
        invariant
            cert.facts.len() == graph.nodes, slice.len() == graph.nodes,
            cert.seed_slots.len() == seeds.len(), cert.edge_slots.len() == graph.edges.len(),
            s <= seeds.len(),
            forall|i: int| 0 <= i < s ==> {
                let seed = #[trigger] seeds@[i];
                seed.node < graph.nodes && (slice@[seed.node as int] ==>
                    fact_set(cert.facts@[seed.node as int]).contains((i, seed.path@, false)))
            },
        decreases seeds.len() - s,
    {
        let seed = &seeds[s];
        if seed.node >= graph.nodes { return false; }
        if slice[seed.node] {
            let at = cert.seed_slots[s];
            if at >= cert.facts[seed.node].len() || !seed_equal(&cert.facts[seed.node][at], s, seed) { return false; }
            proof { indexed_fact_is_member(cert.facts@[seed.node as int], at as int); }
        }
        s += 1;
    }
    let mut e = 0;
    while e < graph.edges.len()
        invariant
            cert.facts.len() == graph.nodes, slice.len() == graph.nodes,
            cert.edge_slots.len() == graph.edges.len(), e <= graph.edges.len(),
            forall|i: int| 0 <= i < seeds.len() ==> {
                let seed = #[trigger] seeds@[i];
                seed.node < graph.nodes && (slice@[seed.node as int] ==>
                    fact_set(cert.facts@[seed.node as int]).contains((i, seed.path@, false)))
            },
            forall|i: int| 0 <= i < e ==> {
                let edge = #[trigger] graph.edges@[i];
                edge.from < graph.nodes && edge.to < graph.nodes
                && (slice@[edge.to as int] ==> edge_closed(edge.steps@,
                    cert.facts@[edge.from as int], cert.facts@[edge.to as int]))
            },
        decreases graph.edges.len() - e,
    {
        let edge = &graph.edges[e];
        if edge.from >= graph.nodes || edge.to >= graph.nodes { return false; }
        if slice[edge.to] && !check_edge(&edge.steps, &cert.facts[edge.from], &cert.facts[edge.to], &cert.edge_slots[e]) { return false; }
        e += 1;
    }
    proof {
        assert forall|s: int| 0 <= s < seeds_view(*seeds).len() implies {
            let seed = #[trigger] seeds_view(*seeds)[s];
            0 <= seed.0 < graph@.0 && (slice@[seed.0] ==> held_view(*cert)[seed.0].contains((s, seed.1, false)))
        } by { assert(seeds_view(*seeds)[s] == seeds@[s]@); }
        assert forall|e: int, f: FactView| 0 <= e < graph@.1.len()
            && 0 <= graph@.1[e].0 < graph@.0 && 0 <= graph@.1[e].1 < graph@.0
            && slice@[graph@.1[e].1] && #[trigger] held_view(*cert)[graph@.1[e].0].contains(f)
            && transfer_spec(f, graph@.1[e].2).is_some()
            implies held_view(*cert)[graph@.1[e].1].contains(transfer_spec(f, graph@.1[e].2).unwrap()) by {
            assert(graph@.1[e] == graph.edges@[e]@);
        }
    }
    true
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum Check { Accepted, Rejected, Exhausted }

/// The ordinary compiler's entry point: no unchecked semantic precondition.
pub fn check(graph: &Graph, roots: &Vec<usize>, seeds: &Vec<Seed>, slice: &Vec<bool>,
    cert: &Certificate, work_limit: usize) -> (result: Check)
    ensures result == Check::Accepted ==> {
        crate::budget::work_spent(*graph, roots@, seeds@, slice@, *cert) <= work_limit
        && slice_closed(graph@, roots_view(*roots), slice@)
        && solution_closed(graph@, seeds_view(*seeds), slice@, held_view(*cert))
        && forall|source: int, node: int, fact: FactView|
            0 <= node < graph.nodes && slice@[node]
            && #[trigger] reachable(graph@, seeds_view(*seeds), source, node, fact)
            ==> held_view(*cert)[node].contains(fact)
    },
{
    if !crate::budget::admits(graph, roots, seeds, slice, cert, work_limit) { return Check::Exhausted; }
    if !check_slice(graph, roots, slice) || !check_solution(graph, seeds, slice, cert) { return Check::Rejected; }
    proof {
        assert forall|source: int, node: int, fact: FactView|
            0 <= node < graph.nodes && slice@[node]
            && #[trigger] reachable(graph@, seeds_view(*seeds), source, node, fact)
            implies held_view(*cert)[node].contains(fact) by {
            crate::soundness::certificate_coverage(graph@, seeds_view(*seeds), source, node, fact,
                roots_view(*roots), slice@, held_view(*cert));
        }
    }
    Check::Accepted
}

/// A negative probe is useful only together with an accepted certificate.
/// Out-of-range nodes cannot establish exclusion.
pub fn excludes(cert: &Certificate, node: usize, source: usize, probe: &Vec<Segment>) -> (excluded: bool)
    ensures excluded ==> node < cert.facts.len() &&
        forall|f: FactView| #[trigger] held_view(*cert)[node as int].contains(f) && f.0 == source
            ==> !compatible_spec(f.1, probe@),
{
    if node >= cert.facts.len() { return false; }
    let facts = &cert.facts[node];
    let mut i = 0;
    while i < facts.len()
        invariant
            node < cert.facts.len(), *facts == cert.facts@[node as int],
            i <= facts.len(),
            forall|j: int| 0 <= j < i && #[trigger] facts@[j].seed == source
                ==> !compatible_spec(facts@[j].path@, probe@),
        decreases facts.len() - i,
    {
        if facts[i].seed == source && compatible(&facts[i].path, probe) { return false; }
        i += 1;
    }
    proof {
        assert forall|f: FactView| #[trigger] held_view(*cert)[node as int].contains(f) && f.0 == source
            implies !compatible_spec(f.1, probe@) by {
            member_has_index(*facts, f);
            let at = choose|at: int| 0 <= at < facts.len() && #[trigger] facts@[at]@ == f;
        }
    }
    true
}

pub open spec fn roots_view(roots: Vec<usize>) -> Seq<int> {
    roots@.map(|i: int, n: usize| n as int)
}

/// Public inputs are checked before every index. No semantic preconditions.
pub fn check_slice(graph: &Graph, roots: &Vec<usize>, slice: &Vec<bool>) -> (accepted: bool)
    ensures accepted ==> slice_closed(graph@, roots_view(*roots), slice@),
{
    if slice.len() != graph.nodes { return false; }
    let mut r = 0;
    while r < roots.len()
        invariant
            slice.len() == graph.nodes,
            r <= roots.len(),
            forall|i: int| 0 <= i < r ==> 0 <= #[trigger] roots@[i] < graph.nodes && slice@[roots@[i] as int],
        decreases roots.len() - r,
    {
        if roots[r] >= graph.nodes || !slice[roots[r]] { return false; }
        r += 1;
    }
    let mut e = 0;
    while e < graph.edges.len()
        invariant
            slice.len() == graph.nodes,
            forall|i: int| 0 <= i < roots.len() ==> 0 <= #[trigger] roots@[i] < graph.nodes && slice@[roots@[i] as int],
            e <= graph.edges.len(),
            forall|i: int| 0 <= i < e ==> {
                let edge = #[trigger] graph.edges@[i];
                edge.from < graph.nodes && edge.to < graph.nodes
                && (slice@[edge.to as int] ==> slice@[edge.from as int])
            },
        decreases graph.edges.len() - e,
    {
        let edge = &graph.edges[e];
        if edge.from >= graph.nodes || edge.to >= graph.nodes { return false; }
        if slice[edge.to] && !slice[edge.from] { return false; }
        e += 1;
    }
    proof {
        assert forall|i: int| 0 <= i < roots_view(*roots).len() implies
            0 <= #[trigger] roots_view(*roots)[i] < graph@.0 && slice@[roots_view(*roots)[i]] by {
            assert(roots_view(*roots)[i] == roots@[i] as int);
        }
        assert forall|i: int| 0 <= i < graph@.1.len() implies {
            let edge = #[trigger] graph@.1[i];
            0 <= edge.0 < graph@.0 && 0 <= edge.1 < graph@.0 && (slice@[edge.1] ==> slice@[edge.0])
        } by {
            assert(graph@.1[i] == graph.edges@[i]@);
        }
    }
    true
}

}
