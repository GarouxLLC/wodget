//! Flow-graph model mirroring `flow-kernel-checked` 1:1, executable transfer
//! and compatibility checks, plus derivation-composition and graph-monotonicity
//! lemmas used by `FL-01..03` and `FS-01`.
use vstd::prelude::*;

verus! {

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

#[derive(Debug, PartialEq, Eq)]
pub struct Fact {
    pub seed: usize,
    pub path: Vec<Segment>,
    pub control: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub steps: Vec<Step>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Graph {
    pub nodes: usize,
    pub edges: Vec<Edge>,
}

#[derive(Debug, PartialEq, Eq)]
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

    open spec fn view(&self) -> EdgeView {
        (self.from as int, self.to as int, self.steps@)
    }
}

impl View for Graph {
    type V = GraphView;

    open spec fn view(&self) -> GraphView {
        (self.nodes as int, self.edges@.map(|i: int, edge: Edge| edge@))
    }
}

impl View for Seed {
    type V = SeedView;

    open spec fn view(&self) -> SeedView {
        (self.node as int, self.path@)
    }
}

pub open spec fn graph_well_formed(g: GraphView) -> bool {
    g.0 >= 0 && forall|i: int|
        0 <= i < g.1.len() ==> {
            let e = #[trigger] g.1[i];
            0 <= e.0 < g.0 && 0 <= e.1 < g.0
        }
}

pub open spec fn same_kind(a: Segment, b: Segment) -> bool {
    match (a, b) {
        (Segment::Field(_), Segment::Field(_)) => true,
        (Segment::Each, Segment::Each) => true,
        (Segment::Variant(_), Segment::Variant(_)) => true,
        _ => false,
    }
}

pub open spec fn step_spec(f: FactView, s: Step) -> Option<FactView> {
    match s {
        Step::Select(seg) => {
            if f.1.len() == 0 {
                Some(f)
            } else if f.1[0] == seg {
                Some((f.0, f.1.drop_first(), f.2))
            } else if same_kind(f.1[0], seg) {
                None
            } else {
                Some((f.0, Seq::empty(), f.2))
            }
        }
        Step::Wrap(seg) => {
            let path = seq![seg] + f.1;
            Some((f.0, path.take(if path.len() > 12 { 12 } else { path.len() } as int), f.2))
        }
        Step::Flatten => Some((f.0, Seq::empty(), f.2)),
        Step::Whole => if f.1.len() == 0 { Some(f) } else { None },
        Step::Control => Some((f.0, Seq::empty(), true)),
    }
}

pub open spec fn transfer_spec(f: FactView, steps: Seq<Step>) -> Option<FactView>
    decreases steps.len(),
{
    if steps.len() == 0 {
        Some(f)
    } else {
        match transfer_spec(f, steps.drop_last()) {
            None => None,
            Some(next) => step_spec(next, steps.last()),
        }
    }
}

pub open spec fn result_view(result: Option<Fact>) -> Option<FactView> {
    match result {
        None => None,
        Some(f) => Some(f@),
    }
}

pub open spec fn compatible_spec(a: Seq<Segment>, b: Seq<Segment>) -> bool
    decreases a.len() + b.len(),
{
    if a.len() == 0 || b.len() == 0 {
        true
    } else if a[0] == b[0] {
        compatible_spec(a.drop_first(), b.drop_first())
    } else {
        !same_kind(a[0], b[0])
    }
}

pub open spec fn derivation(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    nodes: Seq<int>,
    facts: Seq<FactView>,
    edges: Seq<int>,
) -> bool {
    0 <= source < seeds.len()
        && nodes.len() == edges.len() + 1
        && facts.len() == nodes.len()
        && nodes[0] == seeds[source].0
        && facts[0] == (source, seeds[source].1, false)
        && (forall|i: int| 0 <= i < nodes.len() ==> 0 <= #[trigger] nodes[i] < g.0)
        && (forall|i: int|
            0 <= i < edges.len() ==> {
                let at = #[trigger] edges[i];
                0 <= at < g.1.len()
                    && g.1[at].0 == nodes[i]
                    && g.1[at].1 == nodes[i + 1]
                    && transfer_spec(facts[i], g.1[at].2) == Some(facts[i + 1])
            })
}

pub open spec fn reachable(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    node: int,
    fact: FactView,
) -> bool {
    exists|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges)
            && nodes.last() == node
            && facts.last() == fact
}

pub open spec fn slice_closed(g: GraphView, roots: Seq<int>, slice: Seq<bool>) -> bool {
    slice.len() == g.0
        && (forall|i: int| 0 <= i < roots.len() ==> 0 <= #[trigger] roots[i] < g.0 && slice[roots[i]])
        && (forall|i: int|
            0 <= i < g.1.len() ==> {
                let e = #[trigger] g.1[i];
                0 <= e.0 < g.0 && 0 <= e.1 < g.0 && (slice[e.1] ==> slice[e.0])
            })
}

pub open spec fn solution_closed(
    g: GraphView,
    seeds: Seq<SeedView>,
    slice: Seq<bool>,
    held: Seq<Set<FactView>>,
) -> bool {
    slice.len() == g.0
        && held.len() == g.0
        && (forall|s: int|
            0 <= s < seeds.len() ==> {
                let seed = #[trigger] seeds[s];
                0 <= seed.0 < g.0 && (slice[seed.0] ==> held[seed.0].contains((s, seed.1, false)))
            })
        && (forall|e: int, f: FactView|
            0 <= e < g.1.len()
                && 0 <= g.1[e].0 < g.0
                && 0 <= g.1[e].1 < g.0
                && slice[g.1[e].1]
                && #[trigger] held[g.1[e].0].contains(f)
                && transfer_spec(f, g.1[e].2).is_some()
                ==> held[g.1[e].1].contains(transfer_spec(f, g.1[e].2).unwrap()))
}

pub open spec fn excluded_spec(
    held: Seq<Set<FactView>>,
    node: int,
    probe: Seq<Segment>,
) -> bool {
    0 <= node < held.len()
        && forall|f: FactView| #[trigger] held[node].contains(f) ==> !compatible_spec(f.1, probe)
}

pub open spec fn excluded_for_source_spec(
    held: Seq<Set<FactView>>,
    node: int,
    source: int,
    probe: Seq<Segment>,
) -> bool {
    0 <= node < held.len()
        && forall|f: FactView|
            #[trigger] held[node].contains(f) && f.0 == source ==> !compatible_spec(f.1, probe)
}

pub open spec fn graph_extends(g1: GraphView, g2: GraphView) -> bool {
    g1.0 <= g2.0
        && g1.1.len() <= g2.1.len()
        && forall|i: int| 0 <= i < g1.1.len() ==> #[trigger] g2.1[i] == g1.1[i]
}

pub open spec fn edge_in_graph(g: GraphView, from: int, to: int, steps: Seq<Step>) -> bool {
    exists|idx: int| 0 <= idx < g.1.len() && #[trigger] g.1[idx] == (from, to, steps)
}

pub open spec fn seeds_view(seeds: Vec<Seed>) -> Seq<SeedView> {
    seeds@.map(|i: int, seed: Seed| seed@)
}

pub open spec fn roots_view(roots: Vec<usize>) -> Seq<int> {
    roots@.map(|i: int, n: usize| n as int)
}

pub open spec fn fact_set(facts: Vec<Fact>) -> Set<FactView> {
    facts@.map(|i: int, f: Fact| f@).to_set()
}

pub open spec fn held_view(held: Vec<Vec<Fact>>) -> Seq<Set<FactView>> {
    held@.map(|i: int, fs: Vec<Fact>| fact_set(fs))
}

// --- Executable transfer, compatibility, and helper functions ---

pub fn segment_equal(a: Segment, b: Segment) -> (equal: bool)
    ensures
        equal == (a == b),
{
    match (a, b) {
        (Segment::Field(x), Segment::Field(y)) => x == y,
        (Segment::Each, Segment::Each) => true,
        (Segment::Variant(x), Segment::Variant(y)) => x == y,
        _ => false,
    }
}

pub fn segment_kind_equal(a: Segment, b: Segment) -> (equal: bool)
    ensures
        equal == same_kind(a, b),
{
    matches!(
        (a, b),
        (Segment::Field(_), Segment::Field(_))
            | (Segment::Each, Segment::Each)
            | (Segment::Variant(_), Segment::Variant(_))
    )
}

pub fn transfer_step(f: Fact, s: Step) -> (result: Option<Fact>)
    ensures
        result_view(result) == step_spec(f@, s),
{
    match s {
        Step::Select(segment) => {
            if f.path.is_empty() {
                Some(f)
            } else if segment_equal(f.path[0], segment) {
                let mut path = f.path;
                path.remove(0);
                Some(Fact {
                    seed: f.seed,
                    path,
                    control: f.control,
                })
            } else if segment_kind_equal(f.path[0], segment) {
                None
            } else {
                Some(Fact {
                    seed: f.seed,
                    path: Vec::new(),
                    control: f.control,
                })
            }
        }
        Step::Wrap(segment) => {
            let ghost original = f.path@;
            let mut path = f.path;
            path.truncate(11);
            path.insert(0, segment);
            proof {
                let joined = seq![segment] + original;
                assert(path@ =~= joined.take(
                    if joined.len() > 12 {
                        12
                    } else {
                        joined.len()
                    } as int,
                ));
            }
            Some(Fact {
                seed: f.seed,
                path,
                control: f.control,
            })
        }
        Step::Flatten => Some(Fact {
            seed: f.seed,
            path: Vec::new(),
            control: f.control,
        }),
        Step::Control => Some(Fact {
            seed: f.seed,
            path: Vec::new(),
            control: true,
        }),
        Step::Whole => {
            if f.path.is_empty() {
                Some(f)
            } else {
                None
            }
        }
    }
}

pub fn transfer(f: Fact, steps: &Vec<Step>) -> (result: Option<Fact>)
    ensures
        result_view(result) == transfer_spec(f@, steps@),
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
        current = match current {
            None => None,
            Some(value) => transfer_step(value, steps[i]),
        };
        i += 1;
    }
    proof {
        assert(steps@.take(steps.len() as int) =~= steps@);
    }
    current
}

pub fn compatible(a: &Vec<Segment>, b: &Vec<Segment>) -> (result: bool)
    ensures
        result == compatible_spec(a@, b@),
{
    proof {
        assert(a@.skip(0) =~= a@);
        assert(b@.skip(0) =~= b@);
    }
    let mut i = 0;
    while i < a.len() && i < b.len()
        invariant
            0 <= i <= a.len(),
            0 <= i <= b.len(),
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

pub fn copy_path(input: &Vec<Segment>) -> (path: Vec<Segment>)
    ensures
        path@ == input@,
{
    let mut path = Vec::new();
    let mut i = 0;
    while i < input.len()
        invariant
            i <= input.len(),
            path@ == input@.take(i as int),
        decreases input.len() - i,
    {
        path.push(input[i]);
        proof {
            assert(path@ =~= input@.take(i as int + 1));
        }
        i += 1;
    }
    proof {
        assert(input@.take(input.len() as int) =~= input@);
    }
    path
}

pub fn copy_steps(input: &Vec<Step>) -> (steps: Vec<Step>)
    ensures
        steps@ == input@,
{
    let mut steps = Vec::new();
    let mut i = 0;
    while i < input.len()
        invariant
            i <= input.len(),
            steps@ == input@.take(i as int),
        decreases input.len() - i,
    {
        steps.push(input[i]);
        proof {
            assert(steps@ =~= input@.take(i as int + 1));
        }
        i += 1;
    }
    proof {
        assert(input@.take(input.len() as int) =~= input@);
    }
    steps
}

pub fn copy_fact(f: &Fact) -> (result: Fact)
    ensures
        result@ == f@,
{
    Fact {
        seed: f.seed,
        path: copy_path(&f.path),
        control: f.control,
    }
}

pub fn fact_equal(a: &Fact, b: &Fact) -> (result: bool)
    ensures
        result == (a@ == b@),
{
    if a.seed != b.seed || a.control != b.control || a.path.len() != b.path.len() {
        return false;
    }
    let mut i = 0;
    while i < a.path.len()
        invariant
            i <= a.path.len(),
            a.path.len() == b.path.len(),
            a.seed == b.seed,
            a.control == b.control,
            forall|j: int| 0 <= j < i ==> #[trigger] a.path@[j] == b.path@[j],
        decreases a.path.len() - i,
    {
        if !segment_equal(a.path[i], b.path[i]) {
            return false;
        }
        i += 1;
    }
    proof {
        assert(a.path@ =~= b.path@);
    }
    true
}

// --- Proof lemmas for derivations, reachability, transfer, and monotonicity ---

pub proof fn graph_extends_refl(g: GraphView)
    ensures
        graph_extends(g, g),
{
}

pub proof fn graph_extends_trans(g1: GraphView, g2: GraphView, g3: GraphView)
    requires
        graph_extends(g1, g2),
        graph_extends(g2, g3),
    ensures
        graph_extends(g1, g3),
{
    assert forall|i: int| 0 <= i < g1.1.len() implies #[trigger] g3.1[i] == g1.1[i] by {
        assert(g2.1[i] == g1.1[i]);
    }
}

pub proof fn graph_extend_preserves_edge(
    g1: GraphView,
    g2: GraphView,
    from: int,
    to: int,
    steps: Seq<Step>,
)
    requires
        graph_extends(g1, g2),
        edge_in_graph(g1, from, to, steps),
    ensures
        edge_in_graph(g2, from, to, steps),
{
    let idx = choose|idx: int| 0 <= idx < g1.1.len() && #[trigger] g1.1[idx] == (from, to, steps);
    assert(g2.1[idx] == (from, to, steps));
}

pub proof fn derivation_single_seed(g: GraphView, seeds: Seq<SeedView>, source: int)
    requires
        0 <= source < seeds.len(),
        0 <= seeds[source].0 < g.0,
    ensures
        derivation(
            g,
            seeds,
            source,
            seq![seeds[source].0],
            seq![(source, seeds[source].1, false)],
            Seq::empty(),
        ),
        reachable(g, seeds, source, seeds[source].0, (source, seeds[source].1, false)),
{
    let nodes = seq![seeds[source].0];
    let facts = seq![(source, seeds[source].1, false)];
    let edges: Seq<int> = Seq::empty();
    assert(derivation(g, seeds, source, nodes, facts, edges));
    assert(nodes.last() == seeds[source].0);
    assert(facts.last() == (source, seeds[source].1, false));
}

pub proof fn derivation_extend(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    nodes: Seq<int>,
    facts: Seq<FactView>,
    edges: Seq<int>,
    edge_idx: int,
    next_node: int,
    next_fact: FactView,
)
    requires
        derivation(g, seeds, source, nodes, facts, edges),
        0 <= edge_idx < g.1.len(),
        0 <= next_node < g.0,
        g.1[edge_idx].0 == nodes.last(),
        g.1[edge_idx].1 == next_node,
        transfer_spec(facts.last(), g.1[edge_idx].2) == Some(next_fact),
    ensures
        derivation(
            g,
            seeds,
            source,
            nodes.push(next_node),
            facts.push(next_fact),
            edges.push(edge_idx),
        ),
{
    let n2 = nodes.push(next_node);
    let f2 = facts.push(next_fact);
    let e2 = edges.push(edge_idx);
    assert(n2[0] == nodes[0]);
    assert(f2[0] == facts[0]);
    assert forall|i: int| 0 <= i < n2.len() implies 0 <= #[trigger] n2[i] < g.0 by {
        if i < nodes.len() {
            assert(n2[i] == nodes[i]);
        } else {
            assert(n2[i] == next_node);
        }
    }
    assert forall|i: int| 0 <= i < e2.len() implies {
        let at = #[trigger] e2[i];
        0 <= at < g.1.len()
            && g.1[at].0 == n2[i]
            && g.1[at].1 == n2[i + 1]
            && transfer_spec(f2[i], g.1[at].2) == Some(f2[i + 1])
    } by {
        if i < edges.len() {
            assert(e2[i] == edges[i]);
            assert(n2[i] == nodes[i]);
            assert(n2[i + 1] == nodes[i + 1]);
            assert(f2[i] == facts[i]);
            assert(f2[i + 1] == facts[i + 1]);
        } else {
            assert(i == edges.len());
            assert(e2[i] == edge_idx);
            assert(n2[i] == nodes.last());
            assert(n2[i + 1] == next_node);
            assert(f2[i] == facts.last());
            assert(f2[i + 1] == next_fact);
        }
    }
}

pub proof fn reachable_step(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    from: int,
    to: int,
    fact: FactView,
    steps: Seq<Step>,
    next_fact: FactView,
)
    requires
        reachable(g, seeds, source, from, fact),
        edge_in_graph(g, from, to, steps),
        0 <= to < g.0,
        transfer_spec(fact, steps) == Some(next_fact),
    ensures
        reachable(g, seeds, source, to, next_fact),
{
    let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges)
            && nodes.last() == from
            && facts.last() == fact;
    let edge_idx = choose|idx: int|
        0 <= idx < g.1.len() && #[trigger] g.1[idx] == (from, to, steps);
    derivation_extend(g, seeds, source, nodes, facts, edges, edge_idx, to, next_fact);
    let n2 = nodes.push(to);
    let f2 = facts.push(next_fact);
    let e2 = edges.push(edge_idx);
    assert(n2.last() == to);
    assert(f2.last() == next_fact);
    assert(derivation(g, seeds, source, n2, f2, e2));
}

pub proof fn graph_extend_preserves_derivation(
    g1: GraphView,
    g2: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    nodes: Seq<int>,
    facts: Seq<FactView>,
    edges: Seq<int>,
)
    requires
        graph_extends(g1, g2),
        derivation(g1, seeds, source, nodes, facts, edges),
    ensures
        derivation(g2, seeds, source, nodes, facts, edges),
{
    assert forall|i: int| 0 <= i < edges.len() implies {
        let at = #[trigger] edges[i];
        0 <= at < g2.1.len()
            && g2.1[at].0 == nodes[i]
            && g2.1[at].1 == nodes[i + 1]
            && transfer_spec(facts[i], g2.1[at].2) == Some(facts[i + 1])
    } by {
        let at = edges[i];
        assert(0 <= at < g1.1.len());
        assert(g2.1[at] == g1.1[at]);
    }
}

pub proof fn graph_extend_preserves_reachable(
    g1: GraphView,
    g2: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    node: int,
    fact: FactView,
)
    requires
        graph_extends(g1, g2),
        reachable(g1, seeds, source, node, fact),
    ensures
        reachable(g2, seeds, source, node, fact),
{
    let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g1, seeds, source, nodes, facts, edges)
            && nodes.last() == node
            && facts.last() == fact;
    graph_extend_preserves_derivation(g1, g2, seeds, source, nodes, facts, edges);
}

pub proof fn transfer_push(f: FactView, a: Seq<Step>, s: Step)
    ensures
        transfer_spec(f, a.push(s)) == match transfer_spec(f, a) {
            None => None,
            Some(next) => step_spec(next, s),
        },
{
    assert(a.push(s).drop_last() =~= a);
    assert(a.push(s).last() == s);
}

pub proof fn transfer_single(f: FactView, s: Step)
    ensures
        transfer_spec(f, seq![s]) == step_spec(f, s),
{
    let empty: Seq<Step> = Seq::empty();
    assert(empty.push(s) =~= seq![s]);
    transfer_push(f, empty, s);
}

pub proof fn transfer_empty(f: FactView)
    ensures
        transfer_spec(f, Seq::empty()) == Some(f),
{
}

pub proof fn transfer_compose(f: FactView, a: Seq<Step>, b: Seq<Step>)
    ensures
        transfer_spec(f, a + b) == match transfer_spec(f, a) {
            None => None,
            Some(mid) => transfer_spec(mid, b),
        },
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

pub proof fn compatible_reflexive(a: Seq<Segment>)
    ensures
        compatible_spec(a, a),
    decreases a.len(),
{
    if a.len() > 0 {
        compatible_reflexive(a.drop_first());
    }
}

pub proof fn compatible_symmetric(a: Seq<Segment>, b: Seq<Segment>)
    ensures
        compatible_spec(a, b) == compatible_spec(b, a),
    decreases a.len() + b.len(),
{
    if a.len() > 0 && b.len() > 0 {
        if a[0] == b[0] {
            compatible_symmetric(a.drop_first(), b.drop_first());
        }
    }
}

pub proof fn take_preserves_compatibility(a: Seq<Segment>, q: Seq<Segment>, n: int)
    requires
        0 <= n <= a.len(),
        compatible_spec(a, q),
    ensures
        compatible_spec(a.take(n), q),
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

pub proof fn wrap_widening_subsumes(f: FactView, seg: Segment, q: Seq<Segment>)
    requires
        compatible_spec(seq![seg] + f.1, q),
    ensures
        step_spec(f, Step::Wrap(seg)).is_some(),
        compatible_spec(step_spec(f, Step::Wrap(seg)).unwrap().1, q),
{
    let path = seq![seg] + f.1;
    take_preserves_compatibility(
        path,
        q,
        if path.len() > 12 {
            12
        } else {
            path.len()
        } as int,
    );
}

pub proof fn select_preserves_compatibility(f: FactView, seg: Segment, q: Seq<Segment>)
    requires
        compatible_spec(f.1, seq![seg] + q),
    ensures
        step_spec(f, Step::Select(seg)).is_some(),
        compatible_spec(step_spec(f, Step::Select(seg)).unwrap().1, q),
{
    let target = seq![seg] + q;
    assert(target[0] == seg);
    assert(target.drop_first() =~= q);
    if f.1.len() == 0 {
    } else if f.1[0] == seg {
        assert(compatible_spec(f.1.drop_first(), q));
    } else {
        assert(!same_kind(f.1[0], seg));
    }
}

pub proof fn transfer_preserves_source(f: FactView, steps: Seq<Step>)
    requires
        transfer_spec(f, steps).is_some(),
    ensures
        transfer_spec(f, steps).unwrap().0 == f.0,
    decreases steps.len(),
{
    if steps.len() > 0 {
        let before = transfer_spec(f, steps.drop_last());
        assert(before.is_some());
        transfer_preserves_source(f, steps.drop_last());
    }
}

pub proof fn path_preserves_source(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    nodes: Seq<int>,
    facts: Seq<FactView>,
    edges: Seq<int>,
    at: int,
)
    requires
        derivation(g, seeds, source, nodes, facts, edges),
        0 <= at < facts.len(),
    ensures
        facts[at].0 == source,
    decreases at,
{
    if at > 0 {
        path_preserves_source(g, seeds, source, nodes, facts, edges, at - 1);
        let edge = edges[at - 1];
        assert(transfer_spec(facts[at - 1], g.1[edge].2) == Some(facts[at]));
        transfer_preserves_source(facts[at - 1], g.1[edge].2);
    }
}

pub proof fn reachable_preserves_source(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    node: int,
    fact: FactView,
)
    requires
        reachable(g, seeds, source, node, fact),
    ensures
        fact.0 == source,
{
    let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
        derivation(g, seeds, source, nodes, facts, edges)
            && nodes.last() == node
            && facts.last() == fact;
    path_preserves_source(g, seeds, source, nodes, facts, edges, facts.len() as int - 1);
}

pub proof fn indexed_fact_is_member(facts: Vec<Fact>, at: int)
    requires
        0 <= at < facts.len(),
    ensures
        fact_set(facts).contains(facts@[at]@),
{
    let views = facts@.map(|i: int, f: Fact| f@);
    assert(views[at] == facts@[at]@);
}

pub proof fn member_has_index(facts: Vec<Fact>, f: FactView)
    requires
        fact_set(facts).contains(f),
    ensures
        exists|i: int| 0 <= i < facts.len() && #[trigger] facts@[i]@ == f,
{
    let views = facts@.map(|i: int, value: Fact| value@);
    let i = choose|i: int| 0 <= i < views.len() && views[i] == f;
    assert(facts@[i]@ == f);
}

} // verus!
