use vstd::prelude::*;

verus! {

/// Names are interned by the compiler bridge without collapsing distinct names.
/// That conversion is an explicit unproved boundary, not an axiom of this model.
#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum Segment {
    Field(usize),
    Each,
    Variant(usize),
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum Step {
    Select(Segment),
    Wrap(Segment),
    Flatten,
    Whole,
    Control,
}

pub struct Fact {
    pub seed: usize,
    pub path: Vec<Segment>,
    pub control: bool,
}

pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub steps: Vec<Step>,
}

pub struct Graph {
    pub nodes: usize,
    pub edges: Vec<Edge>,
}

pub struct Seed {
    pub node: usize,
    pub path: Vec<Segment>,
}

pub type FactView = (int, Seq<Segment>, bool);
pub type EdgeView = (int, int, Seq<Step>);
pub type GraphView = (int, Seq<EdgeView>);
pub type SeedView = (int, Seq<Segment>);

impl View for Fact {
    type V = FactView;
    open spec fn view(&self) -> FactView {
        (self.seed as int, self.path@, self.control)
    }
}

impl View for Edge {
    type V = EdgeView;
    open spec fn view(&self) -> EdgeView { (self.from as int, self.to as int, self.steps@) }
}

impl View for Graph {
    type V = GraphView;
    open spec fn view(&self) -> GraphView {
        (self.nodes as int, self.edges@.map(|i: int, edge: Edge| edge@))
    }
}

impl View for Seed {
    type V = SeedView;
    open spec fn view(&self) -> SeedView { (self.node as int, self.path@) }
}

pub open spec fn graph_well_formed(g: GraphView) -> bool {
    g.0 >= 0 && forall|i: int| 0 <= i < g.1.len() ==> {
        let e = #[trigger] g.1[i];
        0 <= e.0 < g.0 && 0 <= e.1 < g.0
    }
}

/// A derivation is a finite sequence with an actual seed start and actual
/// directed edges, not an assertion supplied by the candidate solver.
pub open spec fn graph_path(g: GraphView, nodes: Seq<int>, edges: Seq<int>) -> bool {
    nodes.len() == edges.len() + 1
    && (forall|i: int| 0 <= i < nodes.len() ==> 0 <= #[trigger] nodes[i] < g.0)
    && (forall|i: int| 0 <= i < edges.len() ==> {
        let at = #[trigger] edges[i];
        0 <= at < g.1.len() && g.1[at].0 == nodes[i] && g.1[at].1 == nodes[i + 1]
    })
}

pub open spec fn derivation(g: GraphView, seeds: Seq<SeedView>, source: int,
    nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>) -> bool
{
    0 <= source < seeds.len()
    && nodes.len() == edges.len() + 1 && facts.len() == nodes.len()
    && nodes[0] == seeds[source].0
    && facts[0] == (source, seeds[source].1, false)
    && (forall|i: int| 0 <= i < nodes.len() ==> 0 <= #[trigger] nodes[i] < g.0)
    && (forall|i: int| 0 <= i < edges.len() ==> {
        let at = #[trigger] edges[i];
        0 <= at < g.1.len()
        && g.1[at].0 == nodes[i] && g.1[at].1 == nodes[i + 1]
        && transfer_spec(facts[i], g.1[at].2) == Some(facts[i + 1])
    })
}

pub open spec fn reachable(g: GraphView, seeds: Seq<SeedView>, source: int,
    node: int, fact: FactView) -> bool
{
    exists|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges)
        && nodes.last() == node && facts.last() == fact
}

pub open spec fn slice_closed(g: GraphView, roots: Seq<int>, slice: Seq<bool>) -> bool {
    slice.len() == g.0
    && (forall|i: int| 0 <= i < roots.len() ==>
        0 <= #[trigger] roots[i] < g.0 && slice[roots[i]])
    && (forall|i: int| 0 <= i < g.1.len() ==> {
        let e = #[trigger] g.1[i];
        0 <= e.0 < g.0 && 0 <= e.1 < g.0 && (slice[e.1] ==> slice[e.0])
    })
}

/// A certificate is an inductive over-approximation, not necessarily the least
/// solution. Its local closure predicates do not assert reachability coverage.
pub open spec fn solution_closed(g: GraphView, seeds: Seq<SeedView>, slice: Seq<bool>,
    held: Seq<Set<FactView>>) -> bool
{
    slice.len() == g.0 && held.len() == g.0
    && (forall|s: int| 0 <= s < seeds.len() ==> {
        let seed = #[trigger] seeds[s];
        0 <= seed.0 < g.0 && (slice[seed.0] ==> held[seed.0].contains((s, seed.1, false)))
    })
    && (forall|e: int, f: FactView| 0 <= e < g.1.len()
        && 0 <= g.1[e].0 < g.0 && 0 <= g.1[e].1 < g.0
        && slice[g.1[e].1] && #[trigger] held[g.1[e].0].contains(f)
        && transfer_spec(f, g.1[e].2).is_some()
        ==> held[g.1[e].1].contains(transfer_spec(f, g.1[e].2).unwrap()))
}

pub open spec fn same_kind(a: Segment, b: Segment) -> bool {
    match (a, b) {
        (Segment::Field(_), Segment::Field(_)) => true,
        (Segment::Each, Segment::Each) => true,
        (Segment::Variant(_), Segment::Variant(_)) => true,
        _ => false,
    }
}

/// Transfer is defined on mathematical values, independently of the loop used
/// by the executable implementation. Widening keeps the outermost 12 segments.
pub open spec fn step_spec(f: FactView, s: Step) -> Option<FactView> {
    match s {
        Step::Select(seg) => {
            if f.1.len() == 0 { Some(f) }
            else if f.1[0] == seg { Some((f.0, f.1.drop_first(), f.2)) }
            else if same_kind(f.1[0], seg) { None }
            else { Some((f.0, Seq::empty(), f.2)) }
        },
        Step::Wrap(seg) => {
            let path = seq![seg] + f.1;
            Some((f.0, path.take(if path.len() > 12 { 12 } else { path.len() } as int), f.2))
        },
        Step::Flatten => Some((f.0, Seq::empty(), f.2)),
        Step::Whole => if f.1.len() == 0 { Some(f) } else { None },
        Step::Control => Some((f.0, Seq::empty(), true)),
    }
}

pub open spec fn transfer_spec(f: FactView, steps: Seq<Step>) -> Option<FactView>
    decreases steps.len(),
{
    if steps.len() == 0 { Some(f) }
    else {
        match transfer_spec(f, steps.drop_last()) {
            None => None,
            Some(next) => step_spec(next, steps.last()),
        }
    }
}

pub open spec fn result_view(result: Option<Fact>) -> Option<FactView> {
    match result { None => None, Some(f) => Some(f@) }
}

/// Probe compatibility: equal common prefix, or a conservative shape mismatch.
pub open spec fn compatible_spec(a: Seq<Segment>, b: Seq<Segment>) -> bool
    decreases a.len() + b.len(),
{
    if a.len() == 0 || b.len() == 0 { true }
    else if a[0] == b[0] { compatible_spec(a.drop_first(), b.drop_first()) }
    else { !same_kind(a[0], b[0]) }
}

}
