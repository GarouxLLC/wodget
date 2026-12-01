//! Flow-graph kernel (IFC-FLOW2 and IFC-FLOW3, LAB-041 and LAB-042).
//!
//! Everything here is a total function of its arguments: no I/O, no global
//! state, no label, no compiler IR. `lower.rs` turns a checked program into a
//! [`Graph`]; this module propagates facts over it and, separately, checks a
//! finished [`Solution`] against the graph.
//!
//! Propagation is restricted to a slice: the nodes from which a sink of
//! interest can be reached. [`backward`] computes one and [`solve_within`]
//! propagates inside it. Neither is trusted by the two checkers. [`closed`]
//! accepts a slice only if it holds every root and every node with an edge
//! into a node it holds, and [`certifies_within`] accepts a solution only if
//! it holds every seed in the slice and is closed under every edge into the
//! slice. A result is reported only when both accept and, for a violation,
//! when [`witness`] replays its path edge by edge. These production operations
//! now delegate through `verified_bridge` to `flow-kernel-checked`, the same
//! source checked by Verus and compiled by ordinary Cargo. The core target is:
//!
//! > if `closed(graph, roots, slice)` and
//! > `certifies_within(graph, seeds, slice, solution)` hold, then every fact
//! > obtained from a seed by applying the `transfer` of the edges of any path
//! > of `graph` that ends at a node of `slice` is in `solution` at that node.
//!
//! The extracted core has local verification evidence; full formal-gate
//! acceptance, integration evidence and independent reviews remain tracked in
//! `verification/README.md`. Conversion, endpoint resolution and the soundness
//! of graph lowering with respect to emitted programs remain unproved bridges.
//!
//! [`solve_within`] works level by level and records, for each new fact, the
//! least `(edge, earlier fact)` among the ways to obtain it at that level. A
//! fact at a slice node has the same level and the same candidates whichever
//! closed slice is used, so the path [`witness`] reports for it does not
//! depend on the slice, and so not on which other rules a contract holds.
//! Tests cover that; it is not proved either.
use std::collections::{BTreeMap, BTreeSet};

pub type NodeId = usize;
pub type SeedId = usize;

/// Longest path a `Wrap` step keeps. A longer path is cut to this prefix,
/// which only widens what the fact covers.
pub const MAX_PATH: usize = 12;

/// One step of a value path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(
    feature = "release-evidence",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum Seg {
    Field(String),
    Each,
    Variant(String),
}

/// What an edge does to the path of a fact it carries.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(
    feature = "release-evidence",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum Step {
    /// Read one component of the value.
    Select(Seg),
    /// Place the value under one component of a new value.
    Wrap(Seg),
    /// The result depends on the whole value and has no structure of its own.
    Flatten,
    /// The value decides whether or which effect happens.
    Control,
    /// Carries only a fact about the value as a whole: a fact about one
    /// component says nothing about which variant, or how many elements,
    /// the value has.
    Whole,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "release-evidence",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "release-evidence", serde(deny_unknown_fields))]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    pub steps: Vec<Step>,
    /// Index into the lowering's table of source spans and descriptions.
    pub site: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "release-evidence",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "release-evidence", serde(deny_unknown_fields))]
pub struct Graph {
    pub nodes: usize,
    pub edges: Vec<Edge>,
}

/// A fact: the value at `path` of a node, and everything below it, depends
/// on seed `seed`. `control` records that at least one step on the way was a
/// control dependency.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(
    feature = "release-evidence",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "release-evidence", serde(deny_unknown_fields))]
pub struct Fact {
    pub path: Vec<Seg>,
    pub seed: SeedId,
    pub control: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(
    feature = "release-evidence",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "release-evidence", serde(deny_unknown_fields))]
pub struct Seed {
    pub node: NodeId,
    pub path: Vec<Seg>,
}

/// Where a fact first came from: the edge it crossed and the fact it was
/// before crossing. `None` for a seed.
pub type Cause = Option<(usize, Fact)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Solution {
    pub facts: Vec<BTreeMap<Fact, Cause>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhausted;

/// The edges out of and into each node, built once for a graph and shared by
/// every slice and propagation over it.
#[derive(Clone, Debug)]
pub struct Index {
    outgoing: Vec<Vec<usize>>,
    incoming: Vec<Vec<usize>>,
}

impl Index {
    /// `None` when an edge names a node the graph does not have.
    pub fn new(graph: &Graph) -> Option<Self> {
        let mut outgoing = vec![Vec::new(); graph.nodes];
        let mut incoming = vec![Vec::new(); graph.nodes];
        for (index, edge) in graph.edges.iter().enumerate() {
            if edge.from >= graph.nodes || edge.to >= graph.nodes {
                return None;
            }
            outgoing[edge.from].push(index);
            incoming[edge.to].push(index);
        }
        Some(Self { outgoing, incoming })
    }
}

/// What one propagation did. Counts only; none of them is part of a result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Nodes of the slice.
    pub slice: usize,
    /// Nodes that hold at least one fact.
    pub visited: usize,
    /// Facts held.
    pub facts: usize,
    /// Edges a fact was carried over, whether or not a new fact resulted.
    pub applications: usize,
}

/// Executed by the ordinary solver and checker through the verified core.
pub fn transfer(fact: &Fact, steps: &[Step]) -> Option<Fact> {
    super::verified_bridge::transfer(fact, steps)
}

/// The verified probe-matching implementation, with an explicit interning bridge.
pub fn compatible(fact: &[Seg], probe: &[Seg]) -> bool {
    super::verified_bridge::compatible(fact, probe)
}
fn seed_fact(seed: SeedId, at: &Seed) -> Fact {
    Fact {
        path: at.path.clone(),
        seed,
        control: false,
    }
}

/// The nodes from which a node of `roots` can be reached along the edges of
/// `graph`, whatever those edges do to a fact, and the roots themselves. A
/// fact at any other node cannot reach a root. `None` when a root is not a
/// node of the graph or `index` was built for another graph.
pub fn backward(graph: &Graph, index: &Index, roots: &[NodeId]) -> Option<Vec<bool>> {
    if index.incoming.len() != graph.nodes {
        return None;
    }
    let mut slice = vec![false; graph.nodes];
    let mut work = Vec::new();
    for root in roots {
        let held = slice.get_mut(*root)?;
        if !*held {
            *held = true;
            work.push(*root);
        }
    }
    while let Some(node) = work.pop() {
        for &edge in &index.incoming[node] {
            let from = graph.edges.get(edge)?.from;
            let held = slice.get_mut(from)?;
            if !*held {
                *held = true;
                work.push(from);
            }
        }
    }
    Some(slice)
}

/// Whether `slice` holds every root and, with a node, every node that has an
/// edge into it. This does not depend on how the slice was produced.
pub fn closed(graph: &Graph, roots: &[NodeId], slice: &[bool]) -> bool {
    super::verified_bridge::closed(graph, roots, slice)
}
/// Least solution inside `slice`, level by level. A seed outside the slice
/// is left out and an edge into a node outside it is not followed. `budget`
/// bounds the number of edges examined; exceeding it is exhaustion, never a
/// partial answer.
///
/// The cause recorded for a fact is the least `(edge, earlier fact)` among
/// those that produce it at the level it first appears, so it depends on the
/// graph and the seeds and not on the order facts are visited in.
pub fn solve_within(
    graph: &Graph,
    index: &Index,
    seeds: &[Seed],
    slice: &[bool],
    budget: usize,
) -> Result<(Solution, Work), Exhausted> {
    if index.outgoing.len() != graph.nodes || slice.len() != graph.nodes {
        return Err(Exhausted);
    }
    let mut facts: Vec<BTreeMap<Fact, Cause>> = vec![BTreeMap::new(); graph.nodes];
    let mut level: BTreeMap<(NodeId, Fact), Cause> = BTreeMap::new();
    for (id, seed) in seeds.iter().enumerate() {
        match slice.get(seed.node) {
            None => return Err(Exhausted),
            Some(false) => (),
            Some(true) => {
                level.insert((seed.node, seed_fact(id, seed)), None);
            }
        }
    }
    let mut work = Work {
        slice: slice.iter().filter(|held| **held).count(),
        ..Work::default()
    };
    let mut spent = 0usize;
    while !level.is_empty() {
        for ((node, fact), cause) in &level {
            facts[*node].insert(fact.clone(), cause.clone());
        }
        let mut next: BTreeMap<(NodeId, Fact), Cause> = BTreeMap::new();
        for (node, fact) in level.keys() {
            for &at in &index.outgoing[*node] {
                spent += 1;
                if spent > budget {
                    return Err(Exhausted);
                }
                let edge = graph.edges.get(at).ok_or(Exhausted)?;
                if edge.from != *node || !slice.get(edge.to).copied().ok_or(Exhausted)? {
                    continue;
                }
                work.applications += 1;
                let Some(after) = transfer(fact, &edge.steps) else {
                    continue;
                };
                if facts[edge.to].contains_key(&after) {
                    continue;
                }
                let cause = (at, fact.clone());
                let slot = next.entry((edge.to, after)).or_insert(None);
                if slot.as_ref().is_none_or(|held| cause < *held) {
                    *slot = Some(cause);
                }
            }
        }
        level = next;
    }
    work.visited = facts.iter().filter(|held| !held.is_empty()).count();
    work.facts = facts.iter().map(BTreeMap::len).sum();
    Ok((Solution { facts }, work))
}

/// Least solution over the whole graph.
pub fn solve(graph: &Graph, seeds: &[Seed], budget: usize) -> Result<Solution, Exhausted> {
    let index = Index::new(graph).ok_or(Exhausted)?;
    solve_within(graph, &index, seeds, &vec![true; graph.nodes], budget)
        .map(|(solution, _)| solution)
}

/// Whether `solution` holds every seed and is closed under every edge.
pub fn certifies(graph: &Graph, seeds: &[Seed], solution: &Solution) -> bool {
    certifies_within(graph, seeds, &vec![true; graph.nodes], solution)
}

/// Whether `solution` holds every seed that lies in `slice` and is closed
/// under every edge into a node of `slice`. This does not consult the causes
/// and does not depend on how the solution or the slice was produced; that
/// the slice is closed is checked by [`closed`], not here.
pub fn certifies_within(
    graph: &Graph,
    seeds: &[Seed],
    slice: &[bool],
    solution: &Solution,
) -> bool {
    super::verified_bridge::certifies(graph, seeds, slice, solution)
}
/// The facts of `seed` at `node` that concern `probe`, value facts first.
pub fn reaching<'a>(
    solution: &'a Solution,
    node: NodeId,
    probe: &[Seg],
    seed: SeedId,
) -> Vec<&'a Fact> {
    let mut found: Vec<&Fact> = solution
        .facts
        .get(node)
        .into_iter()
        .flat_map(BTreeMap::keys)
        .filter(|fact| fact.seed == seed && compatible(&fact.path, probe))
        .collect();
    found.sort_by_key(|fact| (fact.control, fact.path.len()));
    found
}

/// The edges from the seed to `fact` at `node`, in order, replayed against
/// the graph: each recorded cause must be an edge into the node that turns
/// the earlier fact into the later one, and the chain must end at the seed.
/// `None` means the recorded causes do not form such a path.
pub fn witness(
    graph: &Graph,
    seeds: &[Seed],
    solution: &Solution,
    node: NodeId,
    fact: &Fact,
) -> Option<Vec<usize>> {
    let target = (node, fact.clone());
    let mut path = Vec::new();
    let mut seen = BTreeSet::new();
    let (mut node, mut fact) = (node, fact.clone());
    loop {
        if !seen.insert((node, fact.clone())) {
            return None;
        }
        match solution.facts.get(node)?.get(&fact)? {
            None => {
                let seed = seeds.get(fact.seed)?;
                if seed.node != node || seed_fact(fact.seed, seed) != fact {
                    return None;
                }
                path.reverse();
                return super::verified_bridge::witness(graph, seeds, target.0, &target.1, &path)
                    .then_some(path);
            }
            Some((index, before)) => {
                let edge = graph.edges.get(*index)?;
                if edge.to != node || transfer(before, &edge.steps).as_ref() != Some(&fact) {
                    return None;
                }
                path.push(*index);
                node = edge.from;
                fact = before.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str) -> Seg {
        Seg::Field(name.into())
    }
    fn edge(from: NodeId, to: NodeId, steps: Vec<Step>) -> Edge {
        Edge {
            from,
            to,
            steps,
            site: 0,
        }
    }
    fn fact(path: Vec<Seg>, control: bool) -> Fact {
        Fact {
            path,
            seed: 0,
            control,
        }
    }

    #[test]
    fn whole_carries_only_a_fact_about_the_whole_value() {
        assert_eq!(
            transfer(&fact(vec![], false), &[Step::Whole, Step::Control]),
            Some(fact(vec![], true))
        );
        assert_eq!(
            transfer(&fact(vec![field("notes")], false), &[Step::Whole]),
            None
        );
    }

    #[test]
    fn select_keeps_the_named_component_and_drops_its_siblings() {
        let notes = fact(vec![field("notes")], false);
        assert_eq!(
            transfer(&notes, &[Step::Select(field("notes"))]),
            Some(fact(vec![], false))
        );
        assert_eq!(transfer(&notes, &[Step::Select(field("name"))]), None);
        // A whole-value fact covers every component.
        assert_eq!(
            transfer(&fact(vec![], false), &[Step::Select(field("name"))]),
            Some(fact(vec![], false))
        );
        // A shape disagreement keeps the fact.
        assert_eq!(
            transfer(&notes, &[Step::Select(Seg::Each)]),
            Some(fact(vec![], false))
        );
    }

    #[test]
    fn wrap_is_cut_to_a_prefix_and_control_is_sticky() {
        let mut current = fact(vec![], false);
        for _ in 0..MAX_PATH + 4 {
            current = transfer(&current, &[Step::Wrap(field("a"))]).unwrap();
        }
        assert_eq!(current.path.len(), MAX_PATH);
        let control = transfer(&current, &[Step::Control]).unwrap();
        assert!(control.control && control.path.is_empty());
        assert!(
            transfer(&control, &[Step::Wrap(field("b")), Step::Flatten])
                .unwrap()
                .control
        );
    }

    #[test]
    fn compatible_is_prefix_either_way() {
        assert!(compatible(&[], &[field("text")]));
        assert!(compatible(&[field("text"), field("x")], &[field("text")]));
        assert!(!compatible(&[field("style")], &[field("text")]));
        assert!(compatible(&[Seg::Each], &[field("text")]));
    }

    #[test]
    fn solution_is_certified_and_a_tampered_one_is_not() {
        // 0 --select notes--> 1 --wrap text--> 2, and a cycle 2 -> 1.
        let graph = Graph {
            nodes: 3,
            edges: vec![
                edge(0, 1, vec![Step::Select(field("notes"))]),
                edge(1, 2, vec![Step::Wrap(field("text"))]),
                edge(2, 1, vec![Step::Flatten]),
            ],
        };
        let seeds = [Seed {
            node: 0,
            path: vec![field("notes")],
        }];
        let solution = solve(&graph, &seeds, 1_000).unwrap();
        assert!(certifies(&graph, &seeds, &solution));
        let at_sink = reaching(&solution, 2, &[field("text")], 0);
        assert_eq!(at_sink.len(), 1);
        assert_eq!(
            witness(&graph, &seeds, &solution, 2, at_sink[0]),
            Some(vec![0, 1])
        );
        assert!(reaching(&solution, 2, &[field("style")], 0).is_empty());

        let mut missing = solution.clone();
        missing.facts[2].clear();
        assert!(!certifies(&graph, &seeds, &missing));
        let mut forged = solution.clone();
        let key = at_sink[0].clone();
        forged.facts[2].insert(key.clone(), Some((0, fact(vec![field("notes")], false))));
        assert_eq!(witness(&graph, &seeds, &forged, 2, &key), None);
        assert_eq!(solve(&graph, &seeds, 1), Err(Exhausted));
    }

    /// 0 -> 1 -> 3 and 0 -> 2 -> 3 reach the root 3; 0 -> 4 -> 5 does not;
    /// 6 -> 3 enters the slice from a node no seed reaches.
    fn diamond() -> Graph {
        Graph {
            nodes: 7,
            edges: vec![
                edge(0, 4, vec![]),
                edge(4, 5, vec![Step::Flatten]),
                edge(0, 2, vec![]),
                edge(0, 1, vec![]),
                edge(2, 3, vec![Step::Flatten]),
                edge(1, 3, vec![Step::Flatten]),
                edge(6, 3, vec![]),
                edge(3, 1, vec![Step::Control]),
            ],
        }
    }

    #[test]
    fn a_slice_is_what_reaches_its_roots_and_is_checked_on_its_own() {
        let graph = diamond();
        let index = Index::new(&graph).unwrap();
        let slice = backward(&graph, &index, &[3]).unwrap();
        assert_eq!(slice, [true, true, true, true, false, false, true]);
        assert!(closed(&graph, &[3], &slice));
        // The whole graph is closed too; a slice need not be the least one.
        assert!(closed(&graph, &[3], &[true; 7]));
        let mut open = slice.clone();
        open[2] = false;
        assert!(!closed(&graph, &[3], &open), "2 has an edge into 3");
        assert!(!closed(&graph, &[5], &slice), "the root is not held");
        assert!(!closed(&graph, &[3], &slice[..6]));
        assert_eq!(backward(&graph, &index, &[7]), None);
        assert_eq!(
            backward(&graph, &index, &[]).unwrap(),
            [false; 7],
            "no root, no slice"
        );
        let other = Graph {
            nodes: 2,
            edges: vec![edge(0, 1, vec![])],
        };
        assert_eq!(backward(&other, &index, &[1]), None);
        assert!(
            Index::new(&Graph {
                nodes: 1,
                edges: vec![edge(0, 1, vec![])],
            })
            .is_none()
        );
    }

    #[test]
    fn a_sliced_solution_agrees_with_the_whole_one_inside_the_slice() {
        let graph = diamond();
        let index = Index::new(&graph).unwrap();
        let seeds = [Seed {
            node: 0,
            path: vec![],
        }];
        let whole = solve(&graph, &seeds, 1_000).unwrap();
        let slice = backward(&graph, &index, &[3]).unwrap();
        let (sliced, work) = solve_within(&graph, &index, &seeds, &slice, 1_000).unwrap();
        assert!(certifies_within(&graph, &seeds, &slice, &sliced));
        assert!(!certifies(&graph, &seeds, &sliced), "4 and 5 are left out");
        for (node, &in_slice) in slice.iter().enumerate().take(graph.nodes) {
            if in_slice {
                assert_eq!(sliced.facts[node], whole.facts[node], "node {node}");
            } else {
                assert!(sliced.facts[node].is_empty(), "node {node}");
            }
        }
        assert_eq!(work.slice, 5);
        assert_eq!(work.visited, 4, "6 is in the slice and holds nothing");
        // Two paths of the same length reach 3. The one recorded is the one
        // over the lower edge, with or without the slice.
        let at_root = reaching(&sliced, 3, &[], 0);
        assert_eq!(at_root.len(), 2, "a value fact and a control fact");
        assert_eq!(
            witness(&graph, &seeds, &sliced, 3, at_root[0]),
            Some(vec![2, 4])
        );
        assert_eq!(
            witness(&graph, &seeds, &whole, 3, at_root[0]),
            Some(vec![2, 4])
        );
        // A fact missing inside the slice is refused; one missing outside it
        // is not this checker's concern.
        let mut missing = sliced.clone();
        missing.facts[3].clear();
        assert!(!certifies_within(&graph, &seeds, &slice, &missing));
        // A seed outside the slice is left out, and the checker allows that.
        let outside = [Seed {
            node: 4,
            path: vec![],
        }];
        let (none, _) = solve_within(&graph, &index, &outside, &slice, 1_000).unwrap();
        assert!(none.facts.iter().all(BTreeMap::is_empty));
        assert!(certifies_within(&graph, &outside, &slice, &none));
        assert_eq!(
            solve_within(&graph, &index, &seeds, &slice, 2).err(),
            Some(Exhausted)
        );
    }

    #[test]
    fn the_recorded_path_is_a_shortest_one_whatever_the_edge_order() {
        // 0 -> 1 -> 2 -> 3 is listed before the direct edge 0 -> 3.
        let graph = Graph {
            nodes: 4,
            edges: vec![
                edge(0, 1, vec![]),
                edge(1, 2, vec![]),
                edge(2, 3, vec![]),
                edge(0, 3, vec![]),
            ],
        };
        let seeds = [Seed {
            node: 0,
            path: vec![],
        }];
        let solution = solve(&graph, &seeds, 100).unwrap();
        let at = reaching(&solution, 3, &[], 0);
        assert_eq!(witness(&graph, &seeds, &solution, 3, at[0]), Some(vec![3]));
    }

    #[test]
    fn a_sibling_seed_does_not_reach_through_a_field_read() {
        let graph = Graph {
            nodes: 2,
            edges: vec![edge(
                0,
                1,
                vec![Step::Select(field("name")), Step::Wrap(field("text"))],
            )],
        };
        let seeds = [Seed {
            node: 0,
            path: vec![field("notes")],
        }];
        let solution = solve(&graph, &seeds, 100).unwrap();
        assert!(certifies(&graph, &seeds, &solution));
        assert!(reaching(&solution, 1, &[], 0).is_empty());
    }
}
