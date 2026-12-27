//! `FL-01`: Expression and control-flow lowering soundness.
//!
//! Defines the indexed `ExprArena` / `CoreExpr` IR, the executable
//! `LowerBuilder` and `lower_expr` pass with sticky overflow, the abstract
//! big-step semantics `eval_sem` over finite abstract values `CoreVal`, and
//! per-construct + combined `FL-01` soundness proofs.
use crate::model::*;
use vstd::prelude::*;

verus! {

// --- LowerBuilder: executable graph builder with sticky overflow & ungranted log ---

#[derive(Debug, PartialEq, Eq)]
pub struct LowerBuilder {
    pub nodes: usize,
    pub edges: Vec<Edge>,
    pub edge_limit: usize,
    pub overflow: bool,
    pub ungranted: Vec<usize>,
}

impl View for LowerBuilder {
    type V = GraphView;

    open spec fn view(&self) -> GraphView {
        (self.nodes as int, self.edges@.map(|i: int, e: Edge| e@))
    }
}

pub open spec fn builder_well_formed(b: LowerBuilder) -> bool {
    graph_well_formed(b@)
}

pub open spec fn ungranted_extends(u1: Seq<usize>, u2: Seq<usize>) -> bool {
    u1.len() <= u2.len() && forall|i: int| 0 <= i < u1.len() ==> #[trigger] u2[i] == u1[i]
}

pub proof fn ungranted_extends_refl(u: Seq<usize>)
    ensures
        ungranted_extends(u, u),
{
}

pub proof fn ungranted_extends_trans(u1: Seq<usize>, u2: Seq<usize>, u3: Seq<usize>)
    requires
        ungranted_extends(u1, u2),
        ungranted_extends(u2, u3),
    ensures
        ungranted_extends(u1, u3),
{
    assert forall|i: int| 0 <= i < u1.len() implies #[trigger] u3[i] == u1[i] by {
        assert(u2[i] == u1[i]);
    }
}

impl LowerBuilder {
    pub fn new(nodes: usize, edge_limit: usize) -> (b: LowerBuilder)
        ensures
            b.nodes == nodes,
            b.edges@.len() == 0,
            b.edge_limit == edge_limit,
            !b.overflow,
            b.ungranted@.len() == 0,
            builder_well_formed(b),
    {
        LowerBuilder {
            nodes,
            edges: Vec::new(),
            edge_limit,
            overflow: false,
            ungranted: Vec::new(),
        }
    }

    pub fn alloc_node(&mut self) -> (node: usize)
        ensures
            old(self).overflow ==> final(self).overflow,
            final(self).edge_limit == old(self).edge_limit,
            graph_extends(old(self)@, final(self)@),
            ungranted_extends(old(self).ungranted@, final(self).ungranted@),
            final(self).ungranted@ == old(self).ungranted@,
            builder_well_formed(*old(self)) ==> builder_well_formed(*final(self)),
            !final(self).overflow ==> node < final(self).nodes && node == old(self).nodes,
    {
        if self.overflow || self.nodes == usize::MAX {
            self.overflow = true;
            return 0;
        }
        let id = self.nodes;
        self.nodes = id + 1;
        proof {
            assert forall|i: int| 0 <= i < old(self)@.1.len() implies #[trigger] self@.1[i]
                == old(self)@.1[i] by {};
        }
        id
    }

    pub fn emit_edge(&mut self, from: usize, to: usize, steps: Vec<Step>)
        ensures
            old(self).overflow ==> final(self).overflow,
            final(self).edge_limit == old(self).edge_limit,
            graph_extends(old(self)@, final(self)@),
            ungranted_extends(old(self).ungranted@, final(self).ungranted@),
            final(self).ungranted@ == old(self).ungranted@,
            builder_well_formed(*old(self)) ==> builder_well_formed(*final(self)),
            !final(self).overflow ==> (from < final(self).nodes && to < final(self).nodes
                && edge_in_graph(final(self)@, from as int, to as int, steps@)),
            old(self).edges@.len() >= old(self).edge_limit ==> final(self).overflow,
    {
        if self.overflow || from >= self.nodes || to >= self.nodes
            || self.edges.len() >= self.edge_limit
        {
            self.overflow = true;
            return;
        }
        let ghost prev = self@;
        let ghost idx = self.edges@.len() as int;
        let ghost steps_v = steps@;
        self.edges.push(Edge { from, to, steps });
        proof {
            assert forall|i: int| 0 <= i < prev.1.len() implies #[trigger] self@.1[i] == prev.1[i] by {
                assert(self.edges@[i] == old(self).edges@[i]);
            }
            assert(self@.1[idx] == (from as int, to as int, steps_v));
            assert(edge_in_graph(self@, from as int, to as int, steps_v));
        }
    }

    pub fn record_ungranted(&mut self, cap_id: usize)
        ensures
            final(self).overflow == old(self).overflow,
            final(self).nodes == old(self).nodes,
            final(self).edges@ == old(self).edges@,
            final(self)@ == old(self)@,
            final(self).edge_limit == old(self).edge_limit,
            ungranted_extends(old(self).ungranted@, final(self).ungranted@),
            final(self).ungranted@.len() == old(self).ungranted@.len() + 1,
            final(self).ungranted@.last() == cap_id,
            builder_well_formed(*old(self)) ==> builder_well_formed(*final(self)),
    {
        self.ungranted.push(cap_id);
    }

    pub fn to_graph(&self) -> (g: Graph)
        ensures
            g@ == self@,
            g.nodes == self.nodes,
    {
        let mut edges: Vec<Edge> = Vec::new();
        let mut i = 0;
        while i < self.edges.len()
            invariant
                i <= self.edges.len(),
                edges@.len() == i,
                forall|j: int| 0 <= j < i ==> (#[trigger] edges@[j])@ == self.edges@[j]@,
            decreases self.edges.len() - i,
        {
            let e = &self.edges[i];
            let copied = Edge {
                from: e.from,
                to: e.to,
                steps: copy_steps(&e.steps),
            };
            edges.push(copied);
            i += 1;
        }
        let g = Graph {
            nodes: self.nodes,
            edges,
        };
        proof {
            assert(g@.1 =~= self@.1);
        }
        g
    }
}

// --- CoreExpr & ExprArena ---

#[derive(Debug, PartialEq, Eq)]
pub enum CoreExpr {
    Literal(u64),
    Source(usize),
    Local(usize),
    Binary {
        op: usize,
        left: usize,
        right: usize,
    },
    Unary {
        op: usize,
        operand: usize,
    },
    If(usize, usize, usize),
    Length(usize),
    Record(Vec<(usize, usize)>),
    List(Vec<usize>),
    Field(usize, usize),
    Match {
        scrutinee: usize,
        variant_id: usize,
        payload_var: usize,
        arm_body: usize,
        fallback_body: usize,
    },
    Let {
        bindings: Vec<(usize, usize)>,
        body: usize,
    },
    UserCall {
        fn_id: usize,
        args: Vec<usize>,
    },
    Fold {
        items: usize,
        init: usize,
        acc_var: usize,
        item_var: usize,
        body: usize,
    },
    Transform {
        items: usize,
        item_var: usize,
        body: usize,
    },
    PairTransform {
        items: usize,
        other: usize,
        a_var: usize,
        b_var: usize,
        body: usize,
    },
    Call {
        op: usize,
        args: Vec<usize>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct UserFn {
    pub params: Vec<usize>,
    pub body: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExprArena {
    pub exprs: Vec<CoreExpr>,
    pub fns: Vec<UserFn>,
}

// --- Environment representation & helpers ---

pub open spec fn env_map(entries: Seq<(usize, usize)>) -> Map<usize, int>
    decreases entries.len(),
{
    if entries.len() == 0 {
        Map::empty()
    } else {
        let last = entries.last();
        env_map(entries.drop_last()).insert(last.0, last.1 as int)
    }
}

pub open spec fn env_bind_seq(base: Map<usize, int>, bindings: Seq<(usize, usize)>) -> Map<usize, int>
    decreases bindings.len(),
{
    if bindings.len() == 0 {
        base
    } else {
        let last = bindings.last();
        env_bind_seq(base, bindings.drop_last()).insert(last.0, last.1 as int)
    }
}

pub proof fn env_map_push(entries: Seq<(usize, usize)>, var_id: usize, node_id: usize)
    ensures
        env_map(entries.push((var_id, node_id))) =~= env_map(entries).insert(var_id, node_id as int),
{
    assert(entries.push((var_id, node_id)).drop_last() =~= entries);
    assert(entries.push((var_id, node_id)).last() == (var_id, node_id));
}

pub proof fn env_map_concat(a: Seq<(usize, usize)>, b: Seq<(usize, usize)>)
    ensures
        env_map(a + b) =~= env_bind_seq(env_map(a), b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((a + b).last() == b.last());
        env_map_concat(a, b.drop_last());
    }
}

pub fn env_lookup(entries: &Vec<(usize, usize)>, var_id: usize) -> (found: Option<usize>)
    ensures
        match found {
            Some(n) => env_map(entries@).dom().contains(var_id)
                && env_map(entries@)[var_id] == n as int,
            None => !env_map(entries@).dom().contains(var_id),
        },
{
    let mut idx = entries.len();
    proof {
        assert(entries@.take(entries.len() as int) =~= entries@);
    }
    while idx > 0
        invariant
            idx <= entries.len(),
            env_map(entries@).dom().contains(var_id)
                == env_map(entries@.take(idx as int)).dom().contains(var_id),
            env_map(entries@).dom().contains(var_id) ==> env_map(entries@)[var_id]
                == env_map(entries@.take(idx as int))[var_id],
        decreases idx,
    {
        idx -= 1;
        let pair = entries[idx];
        proof {
            assert(entries@.take(idx as int + 1).drop_last() =~= entries@.take(idx as int));
            assert(entries@.take(idx as int + 1).last() == pair);
        }
        if pair.0 == var_id {
            return Some(pair.1);
        }
    }
    proof {
        assert(entries@.take(0) =~= Seq::<(usize, usize)>::empty());
    }
    None
}

pub fn copy_env(entries: &Vec<(usize, usize)>) -> (out: Vec<(usize, usize)>)
    ensures
        out@ == entries@,
{
    let mut out = Vec::new();
    let mut i = 0;
    while i < entries.len()
        invariant
            i <= entries.len(),
            out@ == entries@.take(i as int),
        decreases entries.len() - i,
    {
        out.push(entries[i]);
        proof {
            assert(out@ =~= entries@.take(i as int + 1));
        }
        i += 1;
    }
    proof {
        assert(entries@.take(entries.len() as int) =~= entries@);
    }
    out
}

pub fn single_step(s: Step) -> (out: Vec<Step>)
    ensures
        out@ == seq![s],
{
    let mut out = Vec::new();
    out.push(s);
    proof {
        assert(out@ =~= seq![s]);
    }
    out
}

// --- Declarative specification of lowered expression edges ---

pub open spec fn expr_lowered(
    arena: &ExprArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    expr_id: int,
    call_fuel: nat,
    out_node: int,
) -> bool
    decreases call_fuel, expr_id,
{
    0 <= expr_id < arena.exprs@.len() && 0 <= out_node < g.0 && match arena.exprs@[expr_id] {
        CoreExpr::Literal(_) => true,
        CoreExpr::Source(place_id) => out_node == place_id as int,
        CoreExpr::Local(var_id) => env_nodes.dom().contains(var_id)
            && out_node == env_nodes[var_id],
        CoreExpr::Binary {
            op: _,
            left: l,
            right: r,
        } => (l as int) < expr_id && (r as int) < expr_id && exists|
            ln: int,
            rn: int,
        |
            expr_lowered(arena, g, env_nodes, l as int, call_fuel, ln)
                && expr_lowered(arena, g, env_nodes, r as int, call_fuel, rn)
                && #[trigger] edge_in_graph(g, ln, out_node, seq![Step::Flatten])
                && #[trigger] edge_in_graph(g, rn, out_node, seq![Step::Flatten]),
        CoreExpr::Unary { op: _, operand: a } => (a as int) < expr_id && exists|an: int|
            expr_lowered(arena, g, env_nodes, a as int, call_fuel, an)
                && #[trigger] edge_in_graph(g, an, out_node, seq![Step::Flatten]),
        CoreExpr::Length(a) => (a as int) < expr_id && exists|an: int|
            expr_lowered(arena, g, env_nodes, a as int, call_fuel, an)
                && #[trigger] edge_in_graph(g, an, out_node, seq![Step::Flatten]),
        CoreExpr::If(cond, yes, no) => (cond as int) < expr_id && (yes as int) < expr_id
            && (no as int) < expr_id && exists|cn: int, yn: int, nn: int|
            expr_lowered(arena, g, env_nodes, cond as int, call_fuel, cn)
                && expr_lowered(arena, g, env_nodes, yes as int, call_fuel, yn)
                && expr_lowered(arena, g, env_nodes, no as int, call_fuel, nn)
                && #[trigger] edge_in_graph(g, cn, out_node, seq![Step::Control])
                && #[trigger] edge_in_graph(g, yn, out_node, Seq::empty())
                && #[trigger] edge_in_graph(g, nn, out_node, Seq::empty()),
        CoreExpr::Record(fields) => forall|i: int|
            0 <= i < fields@.len() ==> {
                let entry = #[trigger] fields@[i];
                (entry.1 as int) < expr_id && exists|fn_node: int|
                    expr_lowered(arena, g, env_nodes, entry.1 as int, call_fuel, fn_node)
                        && #[trigger] edge_in_graph(
                            g,
                            fn_node,
                            out_node,
                            seq![Step::Wrap(Segment::Field(entry.0))],
                        )
            },
        CoreExpr::List(items) => forall|i: int|
            0 <= i < items@.len() ==> {
                let item = #[trigger] items@[i];
                (item as int) < expr_id && exists|in_node: int|
                    expr_lowered(arena, g, env_nodes, item as int, call_fuel, in_node)
                        && #[trigger] edge_in_graph(
                            g,
                            in_node,
                            out_node,
                            seq![Step::Wrap(Segment::Each)],
                        )
            },
        CoreExpr::Field(base, field_id) => (base as int) < expr_id && exists|bn: int|
            expr_lowered(arena, g, env_nodes, base as int, call_fuel, bn)
                && #[trigger] edge_in_graph(
                    g,
                    bn,
                    out_node,
                    seq![Step::Select(Segment::Field(field_id))],
                ),
        CoreExpr::Match {
            scrutinee,
            variant_id,
            payload_var,
            arm_body,
            fallback_body,
        } => (scrutinee as int) < expr_id && (arm_body as int) < expr_id
            && (fallback_body as int) < expr_id && exists|
            sn: int,
            pn: int,
            an: int,
            fn_node: int,
        |
            0 <= pn < g.0
                && expr_lowered(arena, g, env_nodes, scrutinee as int, call_fuel, sn)
                && edge_in_graph(g, sn, pn, seq![Step::Select(Segment::Variant(variant_id))])
                && expr_lowered(
                    arena,
                    g,
                    env_nodes.insert(payload_var, pn),
                    arm_body as int,
                    call_fuel,
                    an,
                )
                && expr_lowered(arena, g, env_nodes, fallback_body as int, call_fuel, fn_node)
                && edge_in_graph(g, sn, out_node, seq![Step::Control])
                && edge_in_graph(g, an, out_node, Seq::empty())
                && edge_in_graph(g, fn_node, out_node, Seq::empty()),
        CoreExpr::Let { bindings, body } => (body as int) < expr_id && exists|
            rhs_nodes: Seq<(usize, usize)>,
        |
            rhs_nodes.len() == bindings@.len()
                && (forall|i: int|
                    0 <= i < bindings@.len() ==> {
                        let b = #[trigger] bindings@[i];
                        (b.1 as int) < expr_id
                            && rhs_nodes[i].0 == b.0
                            && expr_lowered(
                                arena,
                                g,
                                env_nodes,
                                b.1 as int,
                                call_fuel,
                                rhs_nodes[i].1 as int,
                            )
                    })
                && expr_lowered(
                    arena,
                    g,
                    env_bind_seq(env_nodes, rhs_nodes),
                    body as int,
                    call_fuel,
                    out_node,
                ),
        CoreExpr::UserCall { fn_id, args } => call_fuel > 0 && (fn_id as int) < arena.fns@.len()
            && args@.len() == arena.fns@[fn_id as int].params@.len() && exists|
            arg_pairs: Seq<(usize, usize)>,
        |
            arg_pairs.len() == args@.len()
                && (forall|i: int|
                    0 <= i < args@.len() ==> {
                        let arg_e = #[trigger] args@[i];
                        (arg_e as int) < expr_id
                            && arg_pairs[i].0 == arena.fns@[fn_id as int].params@[i]
                            && expr_lowered(
                                arena,
                                g,
                                env_nodes,
                                arg_e as int,
                                call_fuel,
                                arg_pairs[i].1 as int,
                            )
                    })
                && expr_lowered(
                    arena,
                    g,
                    env_bind_seq(Map::empty(), arg_pairs),
                    arena.fns@[fn_id as int].body as int,
                    (call_fuel - 1) as nat,
                    out_node,
                ),
        CoreExpr::Fold {
            items,
            init,
            acc_var,
            item_var,
            body,
        } => (items as int) < expr_id && (init as int) < expr_id && (body as int) < expr_id
            && exists|items_n: int, init_n: int, elem_n: int, body_n: int|
            0 <= elem_n < g.0
                && expr_lowered(arena, g, env_nodes, items as int, call_fuel, items_n)
                && expr_lowered(arena, g, env_nodes, init as int, call_fuel, init_n)
                && edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)])
                && edge_in_graph(g, init_n, out_node, Seq::empty())
                && edge_in_graph(g, items_n, out_node, seq![Step::Control])
                && expr_lowered(
                    arena,
                    g,
                    env_nodes.insert(acc_var, out_node).insert(item_var, elem_n),
                    body as int,
                    call_fuel,
                    body_n,
                )
                && edge_in_graph(g, body_n, out_node, Seq::empty()),
        CoreExpr::Transform {
            items,
            item_var,
            body,
        } => (items as int) < expr_id && (body as int) < expr_id && exists|
            items_n: int,
            elem_n: int,
            body_n: int,
        |
            0 <= elem_n < g.0
                && expr_lowered(arena, g, env_nodes, items as int, call_fuel, items_n)
                && edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)])
                && expr_lowered(
                    arena,
                    g,
                    env_nodes.insert(item_var, elem_n),
                    body as int,
                    call_fuel,
                    body_n,
                )
                && edge_in_graph(g, body_n, out_node, seq![Step::Wrap(Segment::Each)])
                && edge_in_graph(g, items_n, out_node, seq![Step::Control]),
        CoreExpr::PairTransform {
            items,
            other,
            a_var,
            b_var,
            body,
        } => (items as int) < expr_id && (other as int) < expr_id && (body as int) < expr_id
            && exists|items_n: int, other_n: int, a_n: int, b_n: int, body_n: int|
            0 <= a_n < g.0
                && 0 <= b_n < g.0
                && expr_lowered(arena, g, env_nodes, items as int, call_fuel, items_n)
                && expr_lowered(arena, g, env_nodes, other as int, call_fuel, other_n)
                && edge_in_graph(g, items_n, a_n, seq![Step::Select(Segment::Each)])
                && edge_in_graph(g, other_n, b_n, seq![Step::Select(Segment::Each)])
                && expr_lowered(
                    arena,
                    g,
                    env_nodes.insert(a_var, a_n).insert(b_var, b_n),
                    body as int,
                    call_fuel,
                    body_n,
                )
                && edge_in_graph(g, body_n, out_node, seq![Step::Wrap(Segment::Each)])
                && edge_in_graph(g, items_n, out_node, seq![Step::Control])
                && edge_in_graph(g, other_n, out_node, seq![Step::Control]),
        CoreExpr::Call { op: _, args } => forall|i: int|
            0 <= i < args@.len() ==> {
                let arg = #[trigger] args@[i];
                (arg as int) < expr_id && exists|an: int|
                    expr_lowered(arena, g, env_nodes, arg as int, call_fuel, an)
                        && #[trigger] edge_in_graph(g, an, out_node, seq![Step::Flatten])
            },
    }
}

pub proof fn expr_lowered_mono(
    arena: &ExprArena,
    g1: GraphView,
    g2: GraphView,
    env_nodes: Map<usize, int>,
    expr_id: int,
    call_fuel: nat,
    out_node: int,
)
    requires
        graph_extends(g1, g2),
        expr_lowered(arena, g1, env_nodes, expr_id, call_fuel, out_node),
    ensures
        expr_lowered(arena, g2, env_nodes, expr_id, call_fuel, out_node),
    decreases call_fuel, expr_id,
{
    match arena.exprs@[expr_id] {
        CoreExpr::Literal(_) | CoreExpr::Source(_) | CoreExpr::Local(_) => {}
        CoreExpr::Binary {
            op: _,
            left: l,
            right: r,
        } => {
            let (ln, rn) = choose|ln: int, rn: int|
                expr_lowered(arena, g1, env_nodes, l as int, call_fuel, ln)
                    && expr_lowered(arena, g1, env_nodes, r as int, call_fuel, rn)
                    && edge_in_graph(g1, ln, out_node, seq![Step::Flatten])
                    && edge_in_graph(g1, rn, out_node, seq![Step::Flatten]);
            expr_lowered_mono(arena, g1, g2, env_nodes, l as int, call_fuel, ln);
            expr_lowered_mono(arena, g1, g2, env_nodes, r as int, call_fuel, rn);
            graph_extend_preserves_edge(g1, g2, ln, out_node, seq![Step::Flatten]);
            graph_extend_preserves_edge(g1, g2, rn, out_node, seq![Step::Flatten]);
        }
        CoreExpr::Unary { op: _, operand: a } => {
            let an = choose|an: int|
                expr_lowered(arena, g1, env_nodes, a as int, call_fuel, an)
                    && edge_in_graph(g1, an, out_node, seq![Step::Flatten]);
            expr_lowered_mono(arena, g1, g2, env_nodes, a as int, call_fuel, an);
            graph_extend_preserves_edge(g1, g2, an, out_node, seq![Step::Flatten]);
        }
        CoreExpr::Length(a) => {
            let an = choose|an: int|
                expr_lowered(arena, g1, env_nodes, a as int, call_fuel, an)
                    && edge_in_graph(g1, an, out_node, seq![Step::Flatten]);
            expr_lowered_mono(arena, g1, g2, env_nodes, a as int, call_fuel, an);
            graph_extend_preserves_edge(g1, g2, an, out_node, seq![Step::Flatten]);
        }
        CoreExpr::If(cond, yes, no) => {
            let (cn, yn, nn) = choose|cn: int, yn: int, nn: int|
                expr_lowered(arena, g1, env_nodes, cond as int, call_fuel, cn)
                    && expr_lowered(arena, g1, env_nodes, yes as int, call_fuel, yn)
                    && expr_lowered(arena, g1, env_nodes, no as int, call_fuel, nn)
                    && edge_in_graph(g1, cn, out_node, seq![Step::Control])
                    && edge_in_graph(g1, yn, out_node, Seq::empty())
                    && edge_in_graph(g1, nn, out_node, Seq::empty());
            expr_lowered_mono(arena, g1, g2, env_nodes, cond as int, call_fuel, cn);
            expr_lowered_mono(arena, g1, g2, env_nodes, yes as int, call_fuel, yn);
            expr_lowered_mono(arena, g1, g2, env_nodes, no as int, call_fuel, nn);
            graph_extend_preserves_edge(g1, g2, cn, out_node, seq![Step::Control]);
            graph_extend_preserves_edge(g1, g2, yn, out_node, Seq::empty());
            graph_extend_preserves_edge(g1, g2, nn, out_node, Seq::empty());
        }
        CoreExpr::Record(fields) => {
            assert forall|i: int| 0 <= i < fields@.len() implies {
                let entry = #[trigger] fields@[i];
                (entry.1 as int) < expr_id && exists|fn_node: int|
                    expr_lowered(arena, g2, env_nodes, entry.1 as int, call_fuel, fn_node)
                        && #[trigger] edge_in_graph(
                            g2,
                            fn_node,
                            out_node,
                            seq![Step::Wrap(Segment::Field(entry.0))],
                        )
            } by {
                assert(0 <= i < fields@.len());
                let entry = fields@[i];
                let fn_node = choose|fn_node: int|
                    expr_lowered(arena, g1, env_nodes, entry.1 as int, call_fuel, fn_node)
                        && #[trigger] edge_in_graph(
                            g1,
                            fn_node,
                            out_node,
                            seq![Step::Wrap(Segment::Field(entry.0))],
                        );
                expr_lowered_mono(arena, g1, g2, env_nodes, entry.1 as int, call_fuel, fn_node);
                graph_extend_preserves_edge(
                    g1,
                    g2,
                    fn_node,
                    out_node,
                    seq![Step::Wrap(Segment::Field(entry.0))],
                );
            }
        }
        CoreExpr::List(items) => {
            assert forall|i: int| 0 <= i < items@.len() implies {
                let item = #[trigger] items@[i];
                (item as int) < expr_id && exists|in_node: int|
                    expr_lowered(arena, g2, env_nodes, item as int, call_fuel, in_node)
                        && #[trigger] edge_in_graph(
                            g2,
                            in_node,
                            out_node,
                            seq![Step::Wrap(Segment::Each)],
                        )
            } by {
                assert(0 <= i < items@.len());
                let item = items@[i];
                let in_node = choose|in_node: int|
                    expr_lowered(arena, g1, env_nodes, item as int, call_fuel, in_node)
                        && #[trigger] edge_in_graph(
                            g1,
                            in_node,
                            out_node,
                            seq![Step::Wrap(Segment::Each)],
                        );
                expr_lowered_mono(arena, g1, g2, env_nodes, item as int, call_fuel, in_node);
                graph_extend_preserves_edge(
                    g1,
                    g2,
                    in_node,
                    out_node,
                    seq![Step::Wrap(Segment::Each)],
                );
            }
        }
        CoreExpr::Field(base, field_id) => {
            let bn = choose|bn: int|
                expr_lowered(arena, g1, env_nodes, base as int, call_fuel, bn)
                    && #[trigger] edge_in_graph(
                        g1,
                        bn,
                        out_node,
                        seq![Step::Select(Segment::Field(field_id))],
                    );
            expr_lowered_mono(arena, g1, g2, env_nodes, base as int, call_fuel, bn);
            graph_extend_preserves_edge(
                g1,
                g2,
                bn,
                out_node,
                seq![Step::Select(Segment::Field(field_id))],
            );
        }
        CoreExpr::Match {
            scrutinee,
            variant_id,
            payload_var,
            arm_body,
            fallback_body,
        } => {
            let (sn, pn, an, fn_node) = choose|sn: int, pn: int, an: int, fn_node: int|
                0 <= pn < g1.0
                    && expr_lowered(arena, g1, env_nodes, scrutinee as int, call_fuel, sn)
                    && edge_in_graph(g1, sn, pn, seq![Step::Select(Segment::Variant(variant_id))])
                    && expr_lowered(
                        arena,
                        g1,
                        env_nodes.insert(payload_var, pn),
                        arm_body as int,
                        call_fuel,
                        an,
                    )
                    && expr_lowered(arena, g1, env_nodes, fallback_body as int, call_fuel, fn_node)
                    && edge_in_graph(g1, sn, out_node, seq![Step::Control])
                    && edge_in_graph(g1, an, out_node, Seq::empty())
                    && edge_in_graph(g1, fn_node, out_node, Seq::empty());
            expr_lowered_mono(arena, g1, g2, env_nodes, scrutinee as int, call_fuel, sn);
            graph_extend_preserves_edge(
                g1,
                g2,
                sn,
                pn,
                seq![Step::Select(Segment::Variant(variant_id))],
            );
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes.insert(payload_var, pn),
                arm_body as int,
                call_fuel,
                an,
            );
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes,
                fallback_body as int,
                call_fuel,
                fn_node,
            );
            graph_extend_preserves_edge(g1, g2, sn, out_node, seq![Step::Control]);
            graph_extend_preserves_edge(g1, g2, an, out_node, Seq::empty());
            graph_extend_preserves_edge(g1, g2, fn_node, out_node, Seq::empty());
        }
        CoreExpr::Let { bindings, body } => {
            let rhs_nodes = choose|rhs_nodes: Seq<(usize, usize)>|
                rhs_nodes.len() == bindings@.len()
                    && (forall|i: int|
                        0 <= i < bindings@.len() ==> {
                            let b = #[trigger] bindings@[i];
                            (b.1 as int) < expr_id
                                && rhs_nodes[i].0 == b.0
                                && expr_lowered(
                                    arena,
                                    g1,
                                    env_nodes,
                                    b.1 as int,
                                    call_fuel,
                                    rhs_nodes[i].1 as int,
                                )
                        })
                    && expr_lowered(
                        arena,
                        g1,
                        env_bind_seq(env_nodes, rhs_nodes),
                        body as int,
                        call_fuel,
                        out_node,
                    );
            assert forall|i: int| 0 <= i < bindings@.len() implies {
                let b = #[trigger] bindings@[i];
                (b.1 as int) < expr_id
                    && rhs_nodes[i].0 == b.0
                    && expr_lowered(
                        arena,
                        g2,
                        env_nodes,
                        b.1 as int,
                        call_fuel,
                        rhs_nodes[i].1 as int,
                    )
            } by {
                let b = bindings@[i];
                expr_lowered_mono(
                    arena,
                    g1,
                    g2,
                    env_nodes,
                    b.1 as int,
                    call_fuel,
                    rhs_nodes[i].1 as int,
                );
            }
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_bind_seq(env_nodes, rhs_nodes),
                body as int,
                call_fuel,
                out_node,
            );
        }
        CoreExpr::UserCall { fn_id, args } => {
            let arg_pairs = choose|arg_pairs: Seq<(usize, usize)>|
                arg_pairs.len() == args@.len()
                    && (forall|i: int|
                        0 <= i < args@.len() ==> {
                            let arg_e = #[trigger] args@[i];
                            (arg_e as int) < expr_id
                                && arg_pairs[i].0 == arena.fns@[fn_id as int].params@[i]
                                && expr_lowered(
                                    arena,
                                    g1,
                                    env_nodes,
                                    arg_e as int,
                                    call_fuel,
                                    arg_pairs[i].1 as int,
                                )
                        })
                    && expr_lowered(
                        arena,
                        g1,
                        env_bind_seq(Map::empty(), arg_pairs),
                        arena.fns@[fn_id as int].body as int,
                        (call_fuel - 1) as nat,
                        out_node,
                    );
            assert forall|i: int| 0 <= i < args@.len() implies {
                let arg_e = #[trigger] args@[i];
                (arg_e as int) < expr_id
                    && arg_pairs[i].0 == arena.fns@[fn_id as int].params@[i]
                    && expr_lowered(
                        arena,
                        g2,
                        env_nodes,
                        arg_e as int,
                        call_fuel,
                        arg_pairs[i].1 as int,
                    )
            } by {
                let arg_e = args@[i];
                expr_lowered_mono(
                    arena,
                    g1,
                    g2,
                    env_nodes,
                    arg_e as int,
                    call_fuel,
                    arg_pairs[i].1 as int,
                );
            }
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_bind_seq(Map::empty(), arg_pairs),
                arena.fns@[fn_id as int].body as int,
                (call_fuel - 1) as nat,
                out_node,
            );
        }
        CoreExpr::Fold {
            items,
            init,
            acc_var,
            item_var,
            body,
        } => {
            let (items_n, init_n, elem_n, body_n) =
                choose|items_n: int, init_n: int, elem_n: int, body_n: int|
                    0 <= elem_n < g1.0
                        && expr_lowered(arena, g1, env_nodes, items as int, call_fuel, items_n)
                        && expr_lowered(arena, g1, env_nodes, init as int, call_fuel, init_n)
                        && edge_in_graph(g1, items_n, elem_n, seq![Step::Select(Segment::Each)])
                        && edge_in_graph(g1, init_n, out_node, Seq::empty())
                        && edge_in_graph(g1, items_n, out_node, seq![Step::Control])
                        && expr_lowered(
                            arena,
                            g1,
                            env_nodes.insert(acc_var, out_node).insert(item_var, elem_n),
                            body as int,
                            call_fuel,
                            body_n,
                        )
                        && edge_in_graph(g1, body_n, out_node, Seq::empty());
            expr_lowered_mono(arena, g1, g2, env_nodes, items as int, call_fuel, items_n);
            expr_lowered_mono(arena, g1, g2, env_nodes, init as int, call_fuel, init_n);
            graph_extend_preserves_edge(g1, g2, items_n, elem_n, seq![Step::Select(Segment::Each)]);
            graph_extend_preserves_edge(g1, g2, init_n, out_node, Seq::empty());
            graph_extend_preserves_edge(g1, g2, items_n, out_node, seq![Step::Control]);
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes.insert(acc_var, out_node).insert(item_var, elem_n),
                body as int,
                call_fuel,
                body_n,
            );
            graph_extend_preserves_edge(g1, g2, body_n, out_node, Seq::empty());
        }
        CoreExpr::Transform {
            items,
            item_var,
            body,
        } => {
            let (items_n, elem_n, body_n) = choose|items_n: int, elem_n: int, body_n: int|
                0 <= elem_n < g1.0
                    && expr_lowered(arena, g1, env_nodes, items as int, call_fuel, items_n)
                    && edge_in_graph(g1, items_n, elem_n, seq![Step::Select(Segment::Each)])
                    && expr_lowered(
                        arena,
                        g1,
                        env_nodes.insert(item_var, elem_n),
                        body as int,
                        call_fuel,
                        body_n,
                    )
                    && edge_in_graph(g1, body_n, out_node, seq![Step::Wrap(Segment::Each)])
                    && edge_in_graph(g1, items_n, out_node, seq![Step::Control]);
            expr_lowered_mono(arena, g1, g2, env_nodes, items as int, call_fuel, items_n);
            graph_extend_preserves_edge(g1, g2, items_n, elem_n, seq![Step::Select(Segment::Each)]);
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes.insert(item_var, elem_n),
                body as int,
                call_fuel,
                body_n,
            );
            graph_extend_preserves_edge(g1, g2, body_n, out_node, seq![Step::Wrap(Segment::Each)]);
            graph_extend_preserves_edge(g1, g2, items_n, out_node, seq![Step::Control]);
        }
        CoreExpr::PairTransform {
            items,
            other,
            a_var,
            b_var,
            body,
        } => {
            let (items_n, other_n, a_n, b_n, body_n) =
                choose|items_n: int, other_n: int, a_n: int, b_n: int, body_n: int|
                    0 <= a_n < g1.0
                        && 0 <= b_n < g1.0
                        && expr_lowered(arena, g1, env_nodes, items as int, call_fuel, items_n)
                        && expr_lowered(arena, g1, env_nodes, other as int, call_fuel, other_n)
                        && edge_in_graph(g1, items_n, a_n, seq![Step::Select(Segment::Each)])
                        && edge_in_graph(g1, other_n, b_n, seq![Step::Select(Segment::Each)])
                        && expr_lowered(
                            arena,
                            g1,
                            env_nodes.insert(a_var, a_n).insert(b_var, b_n),
                            body as int,
                            call_fuel,
                            body_n,
                        )
                        && edge_in_graph(g1, body_n, out_node, seq![Step::Wrap(Segment::Each)])
                        && edge_in_graph(g1, items_n, out_node, seq![Step::Control])
                        && edge_in_graph(g1, other_n, out_node, seq![Step::Control]);
            expr_lowered_mono(arena, g1, g2, env_nodes, items as int, call_fuel, items_n);
            expr_lowered_mono(arena, g1, g2, env_nodes, other as int, call_fuel, other_n);
            graph_extend_preserves_edge(g1, g2, items_n, a_n, seq![Step::Select(Segment::Each)]);
            graph_extend_preserves_edge(g1, g2, other_n, b_n, seq![Step::Select(Segment::Each)]);
            expr_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes.insert(a_var, a_n).insert(b_var, b_n),
                body as int,
                call_fuel,
                body_n,
            );
            graph_extend_preserves_edge(g1, g2, body_n, out_node, seq![Step::Wrap(Segment::Each)]);
            graph_extend_preserves_edge(g1, g2, items_n, out_node, seq![Step::Control]);
            graph_extend_preserves_edge(g1, g2, other_n, out_node, seq![Step::Control]);
        }
        CoreExpr::Call { op: _, args } => {
            assert forall|i: int| 0 <= i < args@.len() implies {
                let arg = #[trigger] args@[i];
                (arg as int) < expr_id && exists|an: int|
                    expr_lowered(arena, g2, env_nodes, arg as int, call_fuel, an)
                        && edge_in_graph(g2, an, out_node, seq![Step::Flatten])
            } by {
                assert(0 <= i < args@.len());
                let arg = args@[i];
                assert((args@[i] as int) < expr_id);
                assert(exists|an: int|
                    expr_lowered(arena, g1, env_nodes, args@[i] as int, call_fuel, an)
                        && edge_in_graph(g1, an, out_node, seq![Step::Flatten]));
                let an = choose|an: int|
                    expr_lowered(arena, g1, env_nodes, arg as int, call_fuel, an)
                        && edge_in_graph(g1, an, out_node, seq![Step::Flatten]);
                expr_lowered_mono(arena, g1, g2, env_nodes, arg as int, call_fuel, an);
                graph_extend_preserves_edge(g1, g2, an, out_node, seq![Step::Flatten]);
            }
        }
    }
}

// --- Modular executable expression lowering helpers ---

fn lower_record(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    fields: &Vec<(usize, usize)>,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == CoreExpr::Record(*fields),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let out = builder.alloc_node();
    let mut i = 0;
    while i < fields.len()
        invariant
            i <= fields.len(),
            expr_id < arena.exprs.len(),
            arena.exprs@[expr_id as int] == CoreExpr::Record(*fields),
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            builder.ungranted@ == old(builder).ungranted@,
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            !builder.overflow ==> out < builder.nodes,
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> {
                    let entry = #[trigger] fields@[j];
                    (entry.1 as int) < expr_id && exists|fn_node: int|
                        expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            entry.1 as int,
                            call_fuel as nat,
                            fn_node,
                        )
                            && #[trigger] edge_in_graph(
                                builder@,
                                fn_node,
                                out as int,
                                seq![Step::Wrap(Segment::Field(entry.0))],
                            )
                },
        decreases fields.len() - i,
    {
        let (fid, fe) = fields[i];
        if fe >= expr_id {
            builder.overflow = true;
            return 0;
        }
        let ghost g_before = builder@;
        let fn_node = lower_expr(arena, builder, env, fe, call_fuel);
        let ghost g_after_fn = builder@;
        builder.emit_edge(fn_node, out, single_step(Step::Wrap(Segment::Field(fid))));
        proof {
            if !builder.overflow {
                graph_extends_trans(g_before, g_after_fn, builder@);
                assert forall|j: int| 0 <= j < i + 1 implies {
                    let entry = #[trigger] fields@[j];
                    (entry.1 as int) < expr_id && exists|node: int|
                        expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            entry.1 as int,
                            call_fuel as nat,
                            node,
                        )
                            && #[trigger] edge_in_graph(
                                builder@,
                                node,
                                out as int,
                                seq![Step::Wrap(Segment::Field(entry.0))],
                            )
                } by {
                    if j < i {
                        let entry = fields@[j];
                        let node = choose|node: int|
                            expr_lowered(
                                arena,
                                g_before,
                                env_map(env@),
                                entry.1 as int,
                                call_fuel as nat,
                                node,
                            )
                                && edge_in_graph(
                                    g_before,
                                    node,
                                    out as int,
                                    seq![Step::Wrap(Segment::Field(entry.0))],
                                );
                        expr_lowered_mono(
                            arena,
                            g_before,
                            builder@,
                            env_map(env@),
                            entry.1 as int,
                            call_fuel as nat,
                            node,
                        );
                        graph_extend_preserves_edge(
                            g_before,
                            builder@,
                            node,
                            out as int,
                            seq![Step::Wrap(Segment::Field(entry.0))],
                        );
                    } else {
                        expr_lowered_mono(
                            arena,
                            g_after_fn,
                            builder@,
                            env_map(env@),
                            fe as int,
                            call_fuel as nat,
                            fn_node as int,
                        );
                        assert(edge_in_graph(
                            builder@,
                            fn_node as int,
                            out as int,
                            seq![Step::Wrap(Segment::Field(fid))],
                        ));
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn lower_list(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    items: &Vec<usize>,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == CoreExpr::List(*items),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let out = builder.alloc_node();
    let mut i = 0;
    while i < items.len()
        invariant
            i <= items.len(),
            expr_id < arena.exprs.len(),
            arena.exprs@[expr_id as int] == CoreExpr::List(*items),
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            builder.ungranted@ == old(builder).ungranted@,
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            !builder.overflow ==> out < builder.nodes,
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> {
                    let item = #[trigger] items@[j];
                    (item as int) < expr_id && exists|in_node: int|
                        expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            item as int,
                            call_fuel as nat,
                            in_node,
                        )
                            && #[trigger] edge_in_graph(
                                builder@,
                                in_node,
                                out as int,
                                seq![Step::Wrap(Segment::Each)],
                            )
                },
        decreases items.len() - i,
    {
        let ie = items[i];
        if ie >= expr_id {
            builder.overflow = true;
            return 0;
        }
        let ghost g_before = builder@;
        let in_node = lower_expr(arena, builder, env, ie, call_fuel);
        let ghost g_after_in = builder@;
        builder.emit_edge(in_node, out, single_step(Step::Wrap(Segment::Each)));
        proof {
            if !builder.overflow {
                graph_extends_trans(g_before, g_after_in, builder@);
                assert forall|j: int| 0 <= j < i + 1 implies {
                    let item = #[trigger] items@[j];
                    (item as int) < expr_id && exists|node: int|
                        expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            item as int,
                            call_fuel as nat,
                            node,
                        )
                            && #[trigger] edge_in_graph(
                                builder@,
                                node,
                                out as int,
                                seq![Step::Wrap(Segment::Each)],
                            )
                } by {
                    if j < i {
                        let item = items@[j];
                        let node = choose|node: int|
                            expr_lowered(
                                arena,
                                g_before,
                                env_map(env@),
                                item as int,
                                call_fuel as nat,
                                node,
                            )
                                && #[trigger] edge_in_graph(
                                    g_before,
                                    node,
                                    out as int,
                                    seq![Step::Wrap(Segment::Each)],
                                );
                        expr_lowered_mono(
                            arena,
                            g_before,
                            builder@,
                            env_map(env@),
                            item as int,
                            call_fuel as nat,
                            node,
                        );
                        graph_extend_preserves_edge(
                            g_before,
                            builder@,
                            node,
                            out as int,
                            seq![Step::Wrap(Segment::Each)],
                        );
                    } else {
                        expr_lowered_mono(
                            arena,
                            g_after_in,
                            builder@,
                            env_map(env@),
                            ie as int,
                            call_fuel as nat,
                            in_node as int,
                        );
                        assert(edge_in_graph(
                            builder@,
                            in_node as int,
                            out as int,
                            seq![Step::Wrap(Segment::Each)],
                        ));
                    }
                }
            }
        }
        i += 1;
    }
    proof {
        if !builder.overflow {
            assert forall|j: int| 0 <= j < items@.len() implies {
                let item = #[trigger] items@[j];
                (item as int) < expr_id && exists|in_node: int|
                    expr_lowered(
                        arena,
                        builder@,
                        env_map(env@),
                        item as int,
                        call_fuel as nat,
                        in_node,
                    )
                        && #[trigger] edge_in_graph(
                            builder@,
                            in_node,
                            out as int,
                            seq![Step::Wrap(Segment::Each)],
                        )
            } by {
                let item = items@[j];
                let node = choose|node: int|
                    expr_lowered(
                        arena,
                        builder@,
                        env_map(env@),
                        item as int,
                        call_fuel as nat,
                        node,
                    )
                        && #[trigger] edge_in_graph(
                            builder@,
                            node,
                            out as int,
                            seq![Step::Wrap(Segment::Each)],
                        );
                assert(edge_in_graph(
                    builder@,
                    node,
                    out as int,
                    seq![Step::Wrap(Segment::Each)],
                ));
            }
        }
    }
    out
}

fn lower_call(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    _op: usize,
    args: &Vec<usize>,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::Call { op: _op, args: *args }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let out = builder.alloc_node();
    let mut i = 0;
    while i < args.len()
        invariant
            i <= args.len(),
            expr_id < arena.exprs.len(),
            arena.exprs@[expr_id as int] == (CoreExpr::Call { op: _op, args: *args }),
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            builder.ungranted@ == old(builder).ungranted@,
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            !builder.overflow ==> out < builder.nodes,
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> {
                    let arg = #[trigger] args@[j];
                    (arg as int) < expr_id && exists|an: int|
                        expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            arg as int,
                            call_fuel as nat,
                            an,
                        )
                            && edge_in_graph(builder@, an, out as int, seq![Step::Flatten])
                },
        decreases args.len() - i,
    {
        let arg = args[i];
        if arg >= expr_id {
            builder.overflow = true;
            return 0;
        }
        let ghost g_before = builder@;
        let an = lower_expr(arena, builder, env, arg, call_fuel);
        let ghost g_after_a = builder@;
        builder.emit_edge(an, out, single_step(Step::Flatten));
        proof {
            if !builder.overflow {
                graph_extends_trans(g_before, g_after_a, builder@);
                assert forall|j: int| 0 <= j < i + 1 implies {
                    let a_e = #[trigger] args@[j];
                    (a_e as int) < expr_id && exists|node: int|
                        expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            a_e as int,
                            call_fuel as nat,
                            node,
                        )
                            && edge_in_graph(builder@, node, out as int, seq![Step::Flatten])
                } by {
                    if j < i {
                        let a_e = args@[j];
                        let node = choose|node: int|
                            expr_lowered(
                                arena,
                                g_before,
                                env_map(env@),
                                a_e as int,
                                call_fuel as nat,
                                node,
                            )
                                && edge_in_graph(
                                    g_before,
                                    node,
                                    out as int,
                                    seq![Step::Flatten],
                                );
                        expr_lowered_mono(
                            arena,
                            g_before,
                            builder@,
                            env_map(env@),
                            a_e as int,
                            call_fuel as nat,
                            node,
                        );
                        graph_extend_preserves_edge(
                            g_before,
                            builder@,
                            node,
                            out as int,
                            seq![Step::Flatten],
                        );
                    } else {
                        expr_lowered_mono(
                            arena,
                            g_after_a,
                            builder@,
                            env_map(env@),
                            arg as int,
                            call_fuel as nat,
                            an as int,
                        );
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn lower_let(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    bindings: &Vec<(usize, usize)>,
    body: usize,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::Let {
            bindings: *bindings,
            body,
        }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    if body >= expr_id {
        builder.overflow = true;
        return 0;
    }
    let mut rhs_nodes: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < bindings.len()
        invariant
            i <= bindings.len(),
            expr_id < arena.exprs.len(),
            rhs_nodes.len() == i,
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            builder.ungranted@ == old(builder).ungranted@,
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> {
                    let b = #[trigger] bindings@[j];
                    (b.1 as int) < expr_id
                        && rhs_nodes@[j].0 == b.0
                        && expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            b.1 as int,
                            call_fuel as nat,
                            rhs_nodes@[j].1 as int,
                        )
                },
        decreases bindings.len() - i,
    {
        let (var_id, rhs_e) = bindings[i];
        if rhs_e >= expr_id {
            builder.overflow = true;
            return 0;
        }
        let ghost g_before = builder@;
        let rn = lower_expr(arena, builder, env, rhs_e, call_fuel);
        rhs_nodes.push((var_id, rn));
        proof {
            if !builder.overflow {
                assert forall|j: int| 0 <= j < i + 1 implies {
                    let b = #[trigger] bindings@[j];
                    (b.1 as int) < expr_id
                        && rhs_nodes@[j].0 == b.0
                        && expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            b.1 as int,
                            call_fuel as nat,
                            rhs_nodes@[j].1 as int,
                        )
                } by {
                    if j < i {
                        let b = bindings@[j];
                        expr_lowered_mono(
                            arena,
                            g_before,
                            builder@,
                            env_map(env@),
                            b.1 as int,
                            call_fuel as nat,
                            rhs_nodes@[j].1 as int,
                        );
                    }
                }
            }
        }
        i += 1;
    }
    let ghost g_after_rhs = builder@;
    let mut inner_env = copy_env(env);
    let mut k = 0;
    while k < rhs_nodes.len()
        invariant
            k <= rhs_nodes.len(),
            inner_env@ =~= env@ + rhs_nodes@.take(k as int),
        decreases rhs_nodes.len() - k,
    {
        inner_env.push(rhs_nodes[k]);
        proof {
            assert(rhs_nodes@.take(k as int + 1) =~= rhs_nodes@.take(k as int).push(
                rhs_nodes@[k as int],
            ));
            assert(inner_env@ =~= env@ + rhs_nodes@.take(k as int + 1));
        }
        k += 1;
    }
    proof {
        assert(rhs_nodes@.take(rhs_nodes.len() as int) =~= rhs_nodes@);
        env_map_concat(env@, rhs_nodes@);
    }
    let out = lower_expr(arena, builder, &inner_env, body, call_fuel);
    proof {
        if !builder.overflow {
            assert forall|j: int| 0 <= j < bindings@.len() implies {
                let b = #[trigger] bindings@[j];
                (b.1 as int) < expr_id
                    && rhs_nodes@[j].0 == b.0
                    && expr_lowered(
                        arena,
                        builder@,
                        env_map(env@),
                        b.1 as int,
                        call_fuel as nat,
                        rhs_nodes@[j].1 as int,
                    )
            } by {
                let b = bindings@[j];
                expr_lowered_mono(
                    arena,
                    g_after_rhs,
                    builder@,
                    env_map(env@),
                    b.1 as int,
                    call_fuel as nat,
                    rhs_nodes@[j].1 as int,
                );
            }
            assert(env_map(inner_env@) =~= env_bind_seq(env_map(env@), rhs_nodes@));
        }
    }
    out
}

fn lower_user_call(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    fn_id: usize,
    args: &Vec<usize>,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::UserCall {
            fn_id,
            args: *args,
        }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    if call_fuel == 0 || fn_id >= arena.fns.len() {
        builder.overflow = true;
        return 0;
    }
    let user_fn = &arena.fns[fn_id];
    if args.len() != user_fn.params.len() {
        builder.overflow = true;
        return 0;
    }
    let mut arg_pairs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < args.len()
        invariant
            i <= args.len(),
            expr_id < arena.exprs.len(),
            fn_id < arena.fns.len(),
            *user_fn == arena.fns@[fn_id as int],
            args.len() == user_fn.params.len(),
            arg_pairs.len() == i,
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            builder.ungranted@ == old(builder).ungranted@,
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> {
                    let arg_e = #[trigger] args@[j];
                    (arg_e as int) < expr_id
                        && arg_pairs@[j].0 == user_fn.params@[j]
                        && expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            arg_e as int,
                            call_fuel as nat,
                            arg_pairs@[j].1 as int,
                        )
                },
        decreases args.len() - i,
    {
        let arg_e = args[i];
        if arg_e >= expr_id {
            builder.overflow = true;
            return 0;
        }
        let ghost g_before = builder@;
        let an = lower_expr(arena, builder, env, arg_e, call_fuel);
        arg_pairs.push((user_fn.params[i], an));
        proof {
            if !builder.overflow {
                assert forall|j: int| 0 <= j < i + 1 implies {
                    let arg_ex = #[trigger] args@[j];
                    (arg_ex as int) < expr_id
                        && arg_pairs@[j].0 == user_fn.params@[j]
                        && expr_lowered(
                            arena,
                            builder@,
                            env_map(env@),
                            arg_ex as int,
                            call_fuel as nat,
                            arg_pairs@[j].1 as int,
                        )
                } by {
                    if j < i {
                        let arg_ex = args@[j];
                        expr_lowered_mono(
                            arena,
                            g_before,
                            builder@,
                            env_map(env@),
                            arg_ex as int,
                            call_fuel as nat,
                            arg_pairs@[j].1 as int,
                        );
                    }
                }
            }
        }
        i += 1;
    }
    let ghost g_after_args = builder@;
    proof {
        let empty: Seq<(usize, usize)> = Seq::empty();
        assert(empty + arg_pairs@ =~= arg_pairs@);
        env_map_concat(empty, arg_pairs@);
    }
    let out = lower_expr(arena, builder, &arg_pairs, user_fn.body, call_fuel - 1);
    proof {
        if !builder.overflow {
            assert forall|j: int| 0 <= j < args@.len() implies {
                let arg_e = #[trigger] args@[j];
                (arg_e as int) < expr_id
                    && arg_pairs@[j].0 == arena.fns@[fn_id as int].params@[j]
                    && expr_lowered(
                        arena,
                        builder@,
                        env_map(env@),
                        arg_e as int,
                        call_fuel as nat,
                        arg_pairs@[j].1 as int,
                    )
            } by {
                let arg_e = args@[j];
                expr_lowered_mono(
                    arena,
                    g_after_args,
                    builder@,
                    env_map(env@),
                    arg_e as int,
                    call_fuel as nat,
                    arg_pairs@[j].1 as int,
                );
            }
            assert(env_map(arg_pairs@) =~= env_bind_seq(Map::empty(), arg_pairs@));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn lower_match(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    scrutinee: usize,
    variant_id: usize,
    payload_var: usize,
    arm_body: usize,
    fallback_body: usize,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::Match {
            scrutinee,
            variant_id,
            payload_var,
            arm_body,
            fallback_body,
        }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    if scrutinee >= expr_id || arm_body >= expr_id || fallback_body >= expr_id {
        builder.overflow = true;
        return 0;
    }
    let sn = lower_expr(arena, builder, env, scrutinee, call_fuel);
    let ghost g_s = builder@;
    let pn = builder.alloc_node();
    builder.emit_edge(sn, pn, single_step(Step::Select(Segment::Variant(variant_id))));
    let ghost g_p = builder@;
    let mut arm_env = copy_env(env);
    arm_env.push((payload_var, pn));
    proof {
        env_map_push(env@, payload_var, pn);
    }
    let an = lower_expr(arena, builder, &arm_env, arm_body, call_fuel);
    let ghost g_a = builder@;
    let fn_node = lower_expr(arena, builder, env, fallback_body, call_fuel);
    let ghost g_f = builder@;
    let out = builder.alloc_node();
    builder.emit_edge(sn, out, single_step(Step::Control));
    let ghost g_e1 = builder@;
    builder.emit_edge(an, out, Vec::new());
    let ghost g_e2 = builder@;
    builder.emit_edge(fn_node, out, Vec::new());
    proof {
        if !builder.overflow {
            graph_extends_trans(g_s, g_p, g_a);
            graph_extends_trans(g_s, g_a, g_f);
            graph_extends_trans(g_s, g_f, builder@);
            graph_extends_trans(g_p, g_a, g_f);
            graph_extends_trans(g_p, g_f, builder@);
            graph_extends_trans(g_a, g_f, builder@);
            expr_lowered_mono(
                arena,
                g_s,
                builder@,
                env_map(env@),
                scrutinee as int,
                call_fuel as nat,
                sn as int,
            );
            graph_extend_preserves_edge(
                g_p,
                builder@,
                sn as int,
                pn as int,
                seq![Step::Select(Segment::Variant(variant_id))],
            );
            expr_lowered_mono(
                arena,
                g_a,
                builder@,
                env_map(env@).insert(payload_var, pn as int),
                arm_body as int,
                call_fuel as nat,
                an as int,
            );
            expr_lowered_mono(
                arena,
                g_f,
                builder@,
                env_map(env@),
                fallback_body as int,
                call_fuel as nat,
                fn_node as int,
            );
            graph_extends_trans(g_e1, g_e2, builder@);
            graph_extend_preserves_edge(
                g_e1,
                builder@,
                sn as int,
                out as int,
                seq![Step::Control],
            );
            graph_extend_preserves_edge(g_e2, builder@, an as int, out as int, Seq::empty());
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn lower_fold(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    items: usize,
    init: usize,
    acc_var: usize,
    item_var: usize,
    body: usize,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::Fold {
            items,
            init,
            acc_var,
            item_var,
            body,
        }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    if items >= expr_id || init >= expr_id || body >= expr_id {
        builder.overflow = true;
        return 0;
    }
    let items_n = lower_expr(arena, builder, env, items, call_fuel);
    let ghost g_items = builder@;
    let init_n = lower_expr(arena, builder, env, init, call_fuel);
    let ghost g_init = builder@;
    let elem_n = builder.alloc_node();
    let acc_n = builder.alloc_node();
    builder.emit_edge(items_n, elem_n, single_step(Step::Select(Segment::Each)));
    let ghost g_e1 = builder@;
    builder.emit_edge(init_n, acc_n, Vec::new());
    let ghost g_e2 = builder@;
    builder.emit_edge(items_n, acc_n, single_step(Step::Control));
    let ghost g_e3 = builder@;
    let mut inner_env = copy_env(env);
    inner_env.push((acc_var, acc_n));
    let ghost env_mid = inner_env@;
    inner_env.push((item_var, elem_n));
    proof {
        env_map_push(env@, acc_var, acc_n);
        env_map_push(env_mid, item_var, elem_n);
    }
    let body_n = lower_expr(arena, builder, &inner_env, body, call_fuel);
    let ghost g_body = builder@;
    builder.emit_edge(body_n, acc_n, Vec::new());
    proof {
        if !builder.overflow {
            graph_extends_trans(g_items, g_init, g_e1);
            graph_extends_trans(g_items, g_e1, g_e2);
            graph_extends_trans(g_items, g_e2, g_e3);
            graph_extends_trans(g_items, g_e3, g_body);
            graph_extends_trans(g_items, g_body, builder@);
            graph_extends_trans(g_init, g_e1, g_e2);
            graph_extends_trans(g_init, g_e2, g_e3);
            graph_extends_trans(g_init, g_e3, g_body);
            graph_extends_trans(g_init, g_body, builder@);
            graph_extends_trans(g_e1, g_e2, g_e3);
            graph_extends_trans(g_e1, g_e3, g_body);
            graph_extends_trans(g_e1, g_body, builder@);
            graph_extends_trans(g_e2, g_e3, g_body);
            graph_extends_trans(g_e2, g_body, builder@);
            graph_extends_trans(g_e3, g_body, builder@);
            expr_lowered_mono(
                arena,
                g_items,
                builder@,
                env_map(env@),
                items as int,
                call_fuel as nat,
                items_n as int,
            );
            expr_lowered_mono(
                arena,
                g_init,
                builder@,
                env_map(env@),
                init as int,
                call_fuel as nat,
                init_n as int,
            );
            graph_extend_preserves_edge(
                g_e1,
                builder@,
                items_n as int,
                elem_n as int,
                seq![Step::Select(Segment::Each)],
            );
            graph_extend_preserves_edge(g_e2, builder@, init_n as int, acc_n as int, Seq::empty());
            graph_extend_preserves_edge(
                g_e3,
                builder@,
                items_n as int,
                acc_n as int,
                seq![Step::Control],
            );
            expr_lowered_mono(
                arena,
                g_body,
                builder@,
                env_map(env@).insert(acc_var, acc_n as int).insert(item_var, elem_n as int),
                body as int,
                call_fuel as nat,
                body_n as int,
            );
        }
    }
    acc_n
}

#[allow(clippy::too_many_arguments)]
fn lower_transform(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    items: usize,
    item_var: usize,
    body: usize,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::Transform {
            items,
            item_var,
            body,
        }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    if items >= expr_id || body >= expr_id {
        builder.overflow = true;
        return 0;
    }
    let items_n = lower_expr(arena, builder, env, items, call_fuel);
    let ghost g_items = builder@;
    let elem_n = builder.alloc_node();
    builder.emit_edge(items_n, elem_n, single_step(Step::Select(Segment::Each)));
    let ghost g_e1 = builder@;
    let mut inner_env = copy_env(env);
    inner_env.push((item_var, elem_n));
    proof {
        env_map_push(env@, item_var, elem_n);
    }
    let body_n = lower_expr(arena, builder, &inner_env, body, call_fuel);
    let ghost g_body = builder@;
    let out = builder.alloc_node();
    builder.emit_edge(body_n, out, single_step(Step::Wrap(Segment::Each)));
    let ghost g_e2 = builder@;
    builder.emit_edge(items_n, out, single_step(Step::Control));
    proof {
        if !builder.overflow {
            graph_extends_trans(g_items, g_e1, g_body);
            graph_extends_trans(g_items, g_body, g_e2);
            graph_extends_trans(g_items, g_e2, builder@);
            graph_extends_trans(g_e1, g_body, g_e2);
            graph_extends_trans(g_e1, g_e2, builder@);
            graph_extends_trans(g_body, g_e2, builder@);
            expr_lowered_mono(
                arena,
                g_items,
                builder@,
                env_map(env@),
                items as int,
                call_fuel as nat,
                items_n as int,
            );
            graph_extend_preserves_edge(
                g_e1,
                builder@,
                items_n as int,
                elem_n as int,
                seq![Step::Select(Segment::Each)],
            );
            expr_lowered_mono(
                arena,
                g_body,
                builder@,
                env_map(env@).insert(item_var, elem_n as int),
                body as int,
                call_fuel as nat,
                body_n as int,
            );
            graph_extend_preserves_edge(
                g_e2,
                builder@,
                body_n as int,
                out as int,
                seq![Step::Wrap(Segment::Each)],
            );
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn lower_pair_transform(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    items: usize,
    other: usize,
    a_var: usize,
    b_var: usize,
    body: usize,
    call_fuel: usize,
) -> (out_node: usize)
    requires
        expr_id < arena.exprs.len(),
        arena.exprs@[expr_id as int] == (CoreExpr::PairTransform {
            items,
            other,
            a_var,
            b_var,
            body,
        }),
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    if items >= expr_id || other >= expr_id || body >= expr_id {
        builder.overflow = true;
        return 0;
    }
    let items_n = lower_expr(arena, builder, env, items, call_fuel);
    let ghost g_items = builder@;
    let other_n = lower_expr(arena, builder, env, other, call_fuel);
    let ghost g_other = builder@;
    let a_n = builder.alloc_node();
    let b_n = builder.alloc_node();
    builder.emit_edge(items_n, a_n, single_step(Step::Select(Segment::Each)));
    let ghost g_ea = builder@;
    builder.emit_edge(other_n, b_n, single_step(Step::Select(Segment::Each)));
    let ghost g_eb = builder@;
    let mut inner_env = copy_env(env);
    inner_env.push((a_var, a_n));
    let ghost env_mid = inner_env@;
    inner_env.push((b_var, b_n));
    proof {
        env_map_push(env@, a_var, a_n);
        env_map_push(env_mid, b_var, b_n);
    }
    let body_n = lower_expr(arena, builder, &inner_env, body, call_fuel);
    let ghost g_body = builder@;
    let out = builder.alloc_node();
    builder.emit_edge(body_n, out, single_step(Step::Wrap(Segment::Each)));
    let ghost g_ew = builder@;
    builder.emit_edge(items_n, out, single_step(Step::Control));
    let ghost g_ec1 = builder@;
    builder.emit_edge(other_n, out, single_step(Step::Control));
    proof {
        if !builder.overflow {
            graph_extends_trans(g_items, g_other, g_ea);
            graph_extends_trans(g_items, g_ea, g_eb);
            graph_extends_trans(g_items, g_eb, g_body);
            graph_extends_trans(g_items, g_body, g_ew);
            graph_extends_trans(g_items, g_ew, g_ec1);
            graph_extends_trans(g_items, g_ec1, builder@);
            graph_extends_trans(g_other, g_ea, g_eb);
            graph_extends_trans(g_other, g_eb, g_body);
            graph_extends_trans(g_other, g_body, g_ew);
            graph_extends_trans(g_other, g_ew, g_ec1);
            graph_extends_trans(g_other, g_ec1, builder@);
            graph_extends_trans(g_ea, g_eb, g_body);
            graph_extends_trans(g_ea, g_body, g_ew);
            graph_extends_trans(g_ea, g_ew, g_ec1);
            graph_extends_trans(g_ea, g_ec1, builder@);
            graph_extends_trans(g_eb, g_body, g_ew);
            graph_extends_trans(g_eb, g_ew, g_ec1);
            graph_extends_trans(g_eb, g_ec1, builder@);
            graph_extends_trans(g_body, g_ew, g_ec1);
            graph_extends_trans(g_body, g_ec1, builder@);
            graph_extends_trans(g_ew, g_ec1, builder@);
            expr_lowered_mono(
                arena,
                g_items,
                builder@,
                env_map(env@),
                items as int,
                call_fuel as nat,
                items_n as int,
            );
            expr_lowered_mono(
                arena,
                g_other,
                builder@,
                env_map(env@),
                other as int,
                call_fuel as nat,
                other_n as int,
            );
            graph_extend_preserves_edge(
                g_ea,
                builder@,
                items_n as int,
                a_n as int,
                seq![Step::Select(Segment::Each)],
            );
            graph_extend_preserves_edge(
                g_eb,
                builder@,
                other_n as int,
                b_n as int,
                seq![Step::Select(Segment::Each)],
            );
            expr_lowered_mono(
                arena,
                g_body,
                builder@,
                env_map(env@).insert(a_var, a_n as int).insert(b_var, b_n as int),
                body as int,
                call_fuel as nat,
                body_n as int,
            );
            graph_extend_preserves_edge(
                g_ew,
                builder@,
                body_n as int,
                out as int,
                seq![Step::Wrap(Segment::Each)],
            );
            graph_extend_preserves_edge(
                g_ec1,
                builder@,
                items_n as int,
                out as int,
                seq![Step::Control],
            );
        }
    }
    out
}

// --- Executable expression lowering entry point ---

pub fn lower_expr(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    expr_id: usize,
    call_fuel: usize,
) -> (out_node: usize)
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        ungranted_extends(old(builder).ungranted@, final(builder).ungranted@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (out_node < final(builder).nodes && expr_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            expr_id as int,
            call_fuel as nat,
            out_node as int,
        )),
    decreases call_fuel, expr_id, 2nat, 0nat,
{
    if builder.overflow || expr_id >= arena.exprs.len() {
        builder.overflow = true;
        return 0;
    }
    match &arena.exprs[expr_id] {
        CoreExpr::Literal(_) => builder.alloc_node(),
        CoreExpr::Source(place_id) => {
            if *place_id >= builder.nodes {
                builder.overflow = true;
                0
            } else {
                *place_id
            }
        }
        CoreExpr::Local(var_id) => match env_lookup(env, *var_id) {
            Some(node) => {
                if node >= builder.nodes {
                    builder.overflow = true;
                    0
                } else {
                    node
                }
            }
            None => {
                builder.overflow = true;
                0
            }
        },
        CoreExpr::Binary {
            op: _,
            left: l,
            right: r,
        } => {
            if *l >= expr_id || *r >= expr_id {
                builder.overflow = true;
                return 0;
            }
            let ln = lower_expr(arena, builder, env, *l, call_fuel);
            let ghost g_after_l = builder@;
            let rn = lower_expr(arena, builder, env, *r, call_fuel);
            let ghost g_after_r = builder@;
            let out = builder.alloc_node();
            builder.emit_edge(ln, out, single_step(Step::Flatten));
            let ghost g_after_e1 = builder@;
            builder.emit_edge(rn, out, single_step(Step::Flatten));
            proof {
                if !builder.overflow {
                    graph_extends_trans(g_after_l, g_after_r, builder@);
                    expr_lowered_mono(
                        arena,
                        g_after_l,
                        builder@,
                        env_map(env@),
                        *l as int,
                        call_fuel as nat,
                        ln as int,
                    );
                    expr_lowered_mono(
                        arena,
                        g_after_r,
                        builder@,
                        env_map(env@),
                        *r as int,
                        call_fuel as nat,
                        rn as int,
                    );
                    graph_extend_preserves_edge(
                        g_after_e1,
                        builder@,
                        ln as int,
                        out as int,
                        seq![Step::Flatten],
                    );
                }
            }
            out
        }
        CoreExpr::Unary { op: _, operand: a } => {
            if *a >= expr_id {
                builder.overflow = true;
                return 0;
            }
            let an = lower_expr(arena, builder, env, *a, call_fuel);
            let ghost g_after_a = builder@;
            let out = builder.alloc_node();
            builder.emit_edge(an, out, single_step(Step::Flatten));
            proof {
                if !builder.overflow {
                    expr_lowered_mono(
                        arena,
                        g_after_a,
                        builder@,
                        env_map(env@),
                        *a as int,
                        call_fuel as nat,
                        an as int,
                    );
                }
            }
            out
        }
        CoreExpr::Length(a) => {
            if *a >= expr_id {
                builder.overflow = true;
                return 0;
            }
            let an = lower_expr(arena, builder, env, *a, call_fuel);
            let ghost g_after_a = builder@;
            let out = builder.alloc_node();
            builder.emit_edge(an, out, single_step(Step::Flatten));
            proof {
                if !builder.overflow {
                    expr_lowered_mono(
                        arena,
                        g_after_a,
                        builder@,
                        env_map(env@),
                        *a as int,
                        call_fuel as nat,
                        an as int,
                    );
                }
            }
            out
        }
        CoreExpr::If(cond, yes, no) => {
            if *cond >= expr_id || *yes >= expr_id || *no >= expr_id {
                builder.overflow = true;
                return 0;
            }
            let cn = lower_expr(arena, builder, env, *cond, call_fuel);
            let ghost g_c = builder@;
            let yn = lower_expr(arena, builder, env, *yes, call_fuel);
            let ghost g_y = builder@;
            let nn = lower_expr(arena, builder, env, *no, call_fuel);
            let ghost g_n = builder@;
            let out = builder.alloc_node();
            builder.emit_edge(cn, out, single_step(Step::Control));
            let ghost g_e1 = builder@;
            builder.emit_edge(yn, out, Vec::new());
            let ghost g_e2 = builder@;
            builder.emit_edge(nn, out, Vec::new());
            proof {
                if !builder.overflow {
                    graph_extends_trans(g_c, g_y, g_n);
                    graph_extends_trans(g_c, g_n, builder@);
                    graph_extends_trans(g_y, g_n, builder@);
                    expr_lowered_mono(
                        arena,
                        g_c,
                        builder@,
                        env_map(env@),
                        *cond as int,
                        call_fuel as nat,
                        cn as int,
                    );
                    expr_lowered_mono(
                        arena,
                        g_y,
                        builder@,
                        env_map(env@),
                        *yes as int,
                        call_fuel as nat,
                        yn as int,
                    );
                    expr_lowered_mono(
                        arena,
                        g_n,
                        builder@,
                        env_map(env@),
                        *no as int,
                        call_fuel as nat,
                        nn as int,
                    );
                    graph_extends_trans(g_e1, g_e2, builder@);
                    graph_extend_preserves_edge(
                        g_e1,
                        builder@,
                        cn as int,
                        out as int,
                        seq![Step::Control],
                    );
                    graph_extend_preserves_edge(
                        g_e2,
                        builder@,
                        yn as int,
                        out as int,
                        Seq::empty(),
                    );
                }
            }
            out
        }
        CoreExpr::Field(base, field_id) => {
            if *base >= expr_id {
                builder.overflow = true;
                return 0;
            }
            let bn = lower_expr(arena, builder, env, *base, call_fuel);
            let ghost g_b = builder@;
            let out = builder.alloc_node();
            builder.emit_edge(bn, out, single_step(Step::Select(Segment::Field(*field_id))));
            proof {
                if !builder.overflow {
                    expr_lowered_mono(
                        arena,
                        g_b,
                        builder@,
                        env_map(env@),
                        *base as int,
                        call_fuel as nat,
                        bn as int,
                    );
                }
            }
            out
        }
        CoreExpr::Record(fields) => lower_record(arena, builder, env, expr_id, fields, call_fuel),
        CoreExpr::List(items) => lower_list(arena, builder, env, expr_id, items, call_fuel),
        CoreExpr::Call { op, args } => lower_call(arena, builder, env, expr_id, *op, args, call_fuel),
        CoreExpr::Let { bindings, body } => {
            lower_let(arena, builder, env, expr_id, bindings, *body, call_fuel)
        }
        CoreExpr::UserCall { fn_id, args } => {
            lower_user_call(arena, builder, env, expr_id, *fn_id, args, call_fuel)
        }
        CoreExpr::Match {
            scrutinee,
            variant_id,
            payload_var,
            arm_body,
            fallback_body,
        } => lower_match(
            arena,
            builder,
            env,
            expr_id,
            *scrutinee,
            *variant_id,
            *payload_var,
            *arm_body,
            *fallback_body,
            call_fuel,
        ),
        CoreExpr::Fold {
            items,
            init,
            acc_var,
            item_var,
            body,
        } => lower_fold(
            arena,
            builder,
            env,
            expr_id,
            *items,
            *init,
            *acc_var,
            *item_var,
            *body,
            call_fuel,
        ),
        CoreExpr::Transform {
            items,
            item_var,
            body,
        } => lower_transform(arena, builder, env, expr_id, *items, *item_var, *body, call_fuel),
        CoreExpr::PairTransform {
            items,
            other,
            a_var,
            b_var,
            body,
        } => lower_pair_transform(
            arena,
            builder,
            env,
            expr_id,
            *items,
            *other,
            *a_var,
            *b_var,
            *body,
            call_fuel,
        ),
    }
}

// --- Abstract big-step semantics `eval_sem` & value-path difference `diff_at` ---

pub enum CoreVal {
    Atom(int),
    Record(Map<usize, CoreVal>),
    List(Seq<CoreVal>),
    Variant(usize, Seq<CoreVal>),
}

pub struct VmOps {
    pub binop: spec_fn(usize, CoreVal, CoreVal) -> CoreVal,
    pub unop: spec_fn(usize, CoreVal) -> CoreVal,
    pub call_op: spec_fn(usize, Seq<CoreVal>) -> CoreVal,
}

pub open spec fn is_truthy(v: CoreVal) -> bool {
    match v {
        CoreVal::Atom(n) => n != 0,
        _ => true,
    }
}

pub open spec fn diff_at(v1: CoreVal, v2: CoreVal, path: Seq<Segment>) -> bool
    decreases path.len(),
{
    if path.len() == 0 {
        v1 != v2
    } else {
        match path[0] {
            Segment::Field(fid) => match (v1, v2) {
                (CoreVal::Record(m1), CoreVal::Record(m2)) => {
                    if m1.dom().contains(fid) && m2.dom().contains(fid) {
                        diff_at(m1[fid], m2[fid], path.drop_first())
                    } else if !m1.dom().contains(fid) && !m2.dom().contains(fid) {
                        false
                    } else {
                        v1 != v2
                    }
                }
                _ => v1 != v2,
            },
            Segment::Each => match (v1, v2) {
                (CoreVal::List(s1), CoreVal::List(s2)) => {
                    if s1.len() != s2.len() {
                        true
                    } else {
                        exists|i: int|
                            0 <= i < s1.len() && diff_at(s1[i], s2[i], path.drop_first())
                    }
                }
                _ => v1 != v2,
            },
            Segment::Variant(vid) => match (v1, v2) {
                (CoreVal::Variant(t1, p1), CoreVal::Variant(t2, p2)) => {
                    if t1 == vid && t2 == vid && p1.len() == 1 && p2.len() == 1 {
                        diff_at(p1[0], p2[0], path.drop_first())
                    } else if t1 != vid && t2 != vid {
                        false
                    } else {
                        v1 != v2
                    }
                }
                _ => v1 != v2,
            },
        }
    }
}

pub proof fn diff_at_implies_neq(v1: CoreVal, v2: CoreVal, path: Seq<Segment>)
    requires
        diff_at(v1, v2, path),
    ensures
        v1 != v2,
    decreases path.len(),
{
    if path.len() > 0 {
        match path[0] {
            Segment::Field(fid) => match (v1, v2) {
                (CoreVal::Record(m1), CoreVal::Record(m2)) => {
                    if m1.dom().contains(fid) && m2.dom().contains(fid) {
                        diff_at_implies_neq(m1[fid], m2[fid], path.drop_first());
                        assert(m1 != m2);
                    } else {
                        assert(m1.dom().contains(fid) != m2.dom().contains(fid));
                        assert(m1 != m2);
                    }
                }
                _ => {}
            },
            Segment::Each => match (v1, v2) {
                (CoreVal::List(s1), CoreVal::List(s2)) => {
                    if s1.len() == s2.len() {
                        let i = choose|i: int|
                            0 <= i < s1.len() && diff_at(s1[i], s2[i], path.drop_first());
                        diff_at_implies_neq(s1[i], s2[i], path.drop_first());
                        assert(s1 != s2);
                    } else {
                        assert(s1 != s2);
                    }
                }
                _ => {}
            },
            Segment::Variant(vid) => match (v1, v2) {
                (CoreVal::Variant(t1, p1), CoreVal::Variant(t2, p2)) => {
                    if t1 == vid && t2 == vid && p1.len() == 1 && p2.len() == 1 {
                        diff_at_implies_neq(p1[0], p2[0], path.drop_first());
                        assert(p1 != p2);
                    }
                }
                _ => {}
            },
        }
    }
}

pub open spec fn eval_record_fields(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    fields: Seq<(usize, usize)>,
    parent_id: int,
    call_fuel: nat,
) -> Map<usize, CoreVal>
    decreases call_fuel, parent_id, fields.len(),
{
    if fields.len() == 0 {
        Map::empty()
    } else {
        let last = fields.last();
        let prev = eval_record_fields(
            arena,
            ops,
            store,
            env,
            fields.drop_last(),
            parent_id,
            call_fuel,
        );
        let val = if (last.1 as int) < parent_id {
            eval_sem(arena, ops, store, env, last.1 as int, call_fuel)
        } else {
            CoreVal::Atom(0)
        };
        prev.insert(last.0, val)
    }
}

pub open spec fn eval_list_items(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items: Seq<usize>,
    parent_id: int,
    call_fuel: nat,
) -> Seq<CoreVal>
    decreases call_fuel, parent_id, items.len(),
{
    if items.len() == 0 {
        Seq::empty()
    } else {
        let prev = eval_list_items(
            arena,
            ops,
            store,
            env,
            items.drop_last(),
            parent_id,
            call_fuel,
        );
        let last = items.last();
        let val = if (last as int) < parent_id {
            eval_sem(arena, ops, store, env, last as int, call_fuel)
        } else {
            CoreVal::Atom(0)
        };
        prev.push(val)
    }
}

pub open spec fn eval_let_bindings(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    outer_env: Map<usize, CoreVal>,
    bindings: Seq<(usize, usize)>,
    parent_id: int,
    call_fuel: nat,
) -> Map<usize, CoreVal>
    decreases call_fuel, parent_id, bindings.len(),
{
    if bindings.len() == 0 {
        outer_env
    } else {
        let prev = eval_let_bindings(
            arena,
            ops,
            store,
            outer_env,
            bindings.drop_last(),
            parent_id,
            call_fuel,
        );
        let last = bindings.last();
        let val = if (last.1 as int) < parent_id {
            eval_sem(arena, ops, store, outer_env, last.1 as int, call_fuel)
        } else {
            CoreVal::Atom(0)
        };
        prev.insert(last.0, val)
    }
}

pub open spec fn eval_call_env(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    caller_env: Map<usize, CoreVal>,
    params: Seq<usize>,
    args: Seq<usize>,
    parent_id: int,
    call_fuel: nat,
) -> Map<usize, CoreVal>
    decreases call_fuel, parent_id, args.len(),
{
    if args.len() == 0 || params.len() != args.len() {
        Map::empty()
    } else {
        let prev = eval_call_env(
            arena,
            ops,
            store,
            caller_env,
            params.drop_last(),
            args.drop_last(),
            parent_id,
            call_fuel,
        );
        let last_arg = args.last();
        let val = if (last_arg as int) < parent_id {
            eval_sem(arena, ops, store, caller_env, last_arg as int, call_fuel)
        } else {
            CoreVal::Atom(0)
        };
        prev.insert(params.last(), val)
    }
}

pub open spec fn eval_fold_items(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items: Seq<CoreVal>,
    init: CoreVal,
    acc_var: usize,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
) -> CoreVal
    decreases call_fuel, parent_id, items.len(),
{
    if items.len() == 0 {
        init
    } else {
        let prev = eval_fold_items(
            arena,
            ops,
            store,
            env,
            items.drop_last(),
            init,
            acc_var,
            item_var,
            body_id,
            parent_id,
            call_fuel,
        );
        if (body_id as int) < parent_id {
            eval_sem(
                arena,
                ops,
                store,
                env.insert(acc_var, prev).insert(item_var, items.last()),
                body_id as int,
                call_fuel,
            )
        } else {
            prev
        }
    }
}

pub open spec fn eval_transform_items(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items: Seq<CoreVal>,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
) -> Seq<CoreVal>
    decreases call_fuel, parent_id, items.len(),
{
    if items.len() == 0 {
        Seq::empty()
    } else {
        let prev = eval_transform_items(
            arena,
            ops,
            store,
            env,
            items.drop_last(),
            item_var,
            body_id,
            parent_id,
            call_fuel,
        );
        let val = if (body_id as int) < parent_id {
            eval_sem(
                arena,
                ops,
                store,
                env.insert(item_var, items.last()),
                body_id as int,
                call_fuel,
            )
        } else {
            CoreVal::Atom(0)
        };
        prev.push(val)
    }
}

pub open spec fn eval_pair_transform_items(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items_a: Seq<CoreVal>,
    items_b: Seq<CoreVal>,
    a_var: usize,
    b_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
) -> Seq<CoreVal>
    decreases call_fuel, parent_id, items_a.len(),
{
    if items_a.len() == 0 || items_a.len() != items_b.len() {
        Seq::empty()
    } else {
        let prev = eval_pair_transform_items(
            arena,
            ops,
            store,
            env,
            items_a.drop_last(),
            items_b.drop_last(),
            a_var,
            b_var,
            body_id,
            parent_id,
            call_fuel,
        );
        let val = if (body_id as int) < parent_id {
            eval_sem(
                arena,
                ops,
                store,
                env.insert(a_var, items_a.last()).insert(b_var, items_b.last()),
                body_id as int,
                call_fuel,
            )
        } else {
            CoreVal::Atom(0)
        };
        prev.push(val)
    }
}

pub open spec fn eval_sem(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    expr_id: int,
    call_fuel: nat,
) -> CoreVal
    decreases call_fuel, expr_id,
{
    if expr_id < 0 || expr_id >= arena.exprs@.len() {
        CoreVal::Atom(0)
    } else {
        match arena.exprs@[expr_id] {
            CoreExpr::Literal(c) => CoreVal::Atom(c as int),
            CoreExpr::Source(place_id) => {
                if store.dom().contains(place_id as int) {
                    store[place_id as int]
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Local(var_id) => {
                if env.dom().contains(var_id) {
                    env[var_id]
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Binary {
                op,
                left: l,
                right: r,
            } => {
                if (l as int) < expr_id && (r as int) < expr_id {
                    let vl = eval_sem(arena, ops, store, env, l as int, call_fuel);
                    let vr = eval_sem(arena, ops, store, env, r as int, call_fuel);
                    (ops.binop)(op, vl, vr)
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Unary { op, operand: a } => {
                if (a as int) < expr_id {
                    let va = eval_sem(arena, ops, store, env, a as int, call_fuel);
                    (ops.unop)(op, va)
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Length(a) => {
                if (a as int) < expr_id {
                    let va = eval_sem(arena, ops, store, env, a as int, call_fuel);
                    match va {
                        CoreVal::List(s) => CoreVal::Atom(s.len() as int),
                        _ => CoreVal::Atom(0),
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::If(cond, yes, no) => {
                if (cond as int) < expr_id && (yes as int) < expr_id && (no as int) < expr_id {
                    let vc = eval_sem(arena, ops, store, env, cond as int, call_fuel);
                    if is_truthy(vc) {
                        eval_sem(arena, ops, store, env, yes as int, call_fuel)
                    } else {
                        eval_sem(arena, ops, store, env, no as int, call_fuel)
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Record(fields) => CoreVal::Record(eval_record_fields(
                arena,
                ops,
                store,
                env,
                fields@,
                expr_id,
                call_fuel,
            )),
            CoreExpr::List(items) => CoreVal::List(eval_list_items(
                arena,
                ops,
                store,
                env,
                items@,
                expr_id,
                call_fuel,
            )),
            CoreExpr::Field(base, field_id) => {
                if (base as int) < expr_id {
                    let vb = eval_sem(arena, ops, store, env, base as int, call_fuel);
                    match vb {
                        CoreVal::Record(m) => {
                            if m.dom().contains(field_id) {
                                m[field_id]
                            } else {
                                CoreVal::Atom(0)
                            }
                        }
                        _ => CoreVal::Atom(0),
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Match {
                scrutinee,
                variant_id,
                payload_var,
                arm_body,
                fallback_body,
            } => {
                if (scrutinee as int) < expr_id && (arm_body as int) < expr_id
                    && (fallback_body as int) < expr_id
                {
                    let vs = eval_sem(arena, ops, store, env, scrutinee as int, call_fuel);
                    match vs {
                        CoreVal::Variant(tag, payload) => {
                            if tag == variant_id && payload.len() == 1 {
                                eval_sem(
                                    arena,
                                    ops,
                                    store,
                                    env.insert(payload_var, payload[0]),
                                    arm_body as int,
                                    call_fuel,
                                )
                            } else {
                                eval_sem(arena, ops, store, env, fallback_body as int, call_fuel)
                            }
                        }
                        _ => eval_sem(arena, ops, store, env, fallback_body as int, call_fuel),
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Let { bindings, body } => {
                if (body as int) < expr_id {
                    let inner_env = eval_let_bindings(
                        arena,
                        ops,
                        store,
                        env,
                        bindings@,
                        expr_id,
                        call_fuel,
                    );
                    eval_sem(arena, ops, store, inner_env, body as int, call_fuel)
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::UserCall { fn_id, args } => {
                if call_fuel > 0 && (fn_id as int) < arena.fns@.len()
                    && args@.len() == arena.fns@[fn_id as int].params@.len()
                {
                    let fn_env = eval_call_env(
                        arena,
                        ops,
                        store,
                        env,
                        arena.fns@[fn_id as int].params@,
                        args@,
                        expr_id,
                        call_fuel,
                    );
                    eval_sem(
                        arena,
                        ops,
                        store,
                        fn_env,
                        arena.fns@[fn_id as int].body as int,
                        (call_fuel - 1) as nat,
                    )
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Fold {
                items,
                init,
                acc_var,
                item_var,
                body,
            } => {
                if (items as int) < expr_id && (init as int) < expr_id && (body as int) < expr_id {
                    let vi = eval_sem(arena, ops, store, env, items as int, call_fuel);
                    let v0 = eval_sem(arena, ops, store, env, init as int, call_fuel);
                    match vi {
                        CoreVal::List(s) => eval_fold_items(
                            arena,
                            ops,
                            store,
                            env,
                            s,
                            v0,
                            acc_var,
                            item_var,
                            body,
                            expr_id,
                            call_fuel,
                        ),
                        _ => v0,
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Transform {
                items,
                item_var,
                body,
            } => {
                if (items as int) < expr_id && (body as int) < expr_id {
                    let vi = eval_sem(arena, ops, store, env, items as int, call_fuel);
                    match vi {
                        CoreVal::List(s) => CoreVal::List(eval_transform_items(
                            arena,
                            ops,
                            store,
                            env,
                            s,
                            item_var,
                            body,
                            expr_id,
                            call_fuel,
                        )),
                        _ => CoreVal::Atom(0),
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::PairTransform {
                items,
                other,
                a_var,
                b_var,
                body,
            } => {
                if (items as int) < expr_id && (other as int) < expr_id && (body as int) < expr_id {
                    let va = eval_sem(arena, ops, store, env, items as int, call_fuel);
                    let vb = eval_sem(arena, ops, store, env, other as int, call_fuel);
                    match (va, vb) {
                        (CoreVal::List(sa), CoreVal::List(sb)) => {
                            if sa.len() == sb.len() {
                                CoreVal::List(eval_pair_transform_items(
                                    arena,
                                    ops,
                                    store,
                                    env,
                                    sa,
                                    sb,
                                    a_var,
                                    b_var,
                                    body,
                                    expr_id,
                                    call_fuel,
                                ))
                            } else {
                                CoreVal::Atom(0)
                            }
                        }
                        _ => CoreVal::Atom(0),
                    }
                } else {
                    CoreVal::Atom(0)
                }
            }
            CoreExpr::Call { op, args } => {
                let vals = eval_list_items(arena, ops, store, env, args@, expr_id, call_fuel);
                (ops.call_op)(op, vals)
            }
        }
    }
}

// --- Coverage predicates & helper lemmas ---

pub open spec fn store_get(store: Map<int, CoreVal>, node: int) -> CoreVal {
    if store.dom().contains(node) {
        store[node]
    } else {
        CoreVal::Atom(0)
    }
}

pub open spec fn env_get(env: Map<usize, CoreVal>, var_id: usize) -> CoreVal {
    if env.dom().contains(var_id) {
        env[var_id]
    } else {
        CoreVal::Atom(0)
    }
}

pub open spec fn node_covered(
    g: GraphView,
    seeds: Seq<SeedView>,
    node: int,
    v1: CoreVal,
    v2: CoreVal,
) -> bool {
    forall|p: Seq<Segment>|
        #[trigger] diff_at(v1, v2, p) ==> exists|source: int, f: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, node, f)
                && compatible_spec(f.1, p)
}

pub open spec fn stores_covered(
    g: GraphView,
    seeds: Seq<SeedView>,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
) -> bool {
    forall|node: int|
        0 <= node < g.0 ==> node_covered(
            g,
            seeds,
            node,
            store_get(store1, node),
            store_get(store2, node),
        )
}

pub open spec fn envs_covered(
    g: GraphView,
    seeds: Seq<SeedView>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
) -> bool {
    forall|var_id: usize|
        #[trigger] env_nodes.dom().contains(var_id) ==> node_covered(
            g,
            seeds,
            env_nodes[var_id],
            env_get(env1, var_id),
            env_get(env2, var_id),
        )
}

pub proof fn node_covered_mono(
    g1: GraphView,
    g2: GraphView,
    seeds: Seq<SeedView>,
    node: int,
    v1: CoreVal,
    v2: CoreVal,
)
    requires
        graph_extends(g1, g2),
        node_covered(g1, seeds, node, v1, v2),
    ensures
        node_covered(g2, seeds, node, v1, v2),
{
    assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies exists|
        source: int,
        f: FactView,
    |
        0 <= source < seeds.len()
            && #[trigger] reachable(g2, seeds, source, node, f)
            && compatible_spec(f.1, p) by {
        let (source, f) = choose|source: int, f: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g1, seeds, source, node, f)
                && compatible_spec(f.1, p);
        graph_extend_preserves_reachable(g1, g2, seeds, source, node, f);
    }
}

pub proof fn cover_via_flatten(
    g: GraphView,
    seeds: Seq<SeedView>,
    src_node: int,
    dst_node: int,
    sv1: CoreVal,
    sv2: CoreVal,
    dv1: CoreVal,
    dv2: CoreVal,
)
    requires
        0 <= dst_node < g.0,
        edge_in_graph(g, src_node, dst_node, seq![Step::Flatten]),
        node_covered(g, seeds, src_node, sv1, sv2),
        sv1 != sv2,
    ensures
        node_covered(g, seeds, dst_node, dv1, dv2),
{
    assert(diff_at(sv1, sv2, Seq::empty()));
    let (source, f) = choose|source: int, f: FactView|
        0 <= source < seeds.len()
            && #[trigger] reachable(g, seeds, source, src_node, f)
            && compatible_spec(f.1, Seq::empty());
    transfer_single(f, Step::Flatten);
    let next_f = (f.0, Seq::<Segment>::empty(), f.2);
    reachable_step(g, seeds, source, src_node, dst_node, f, seq![Step::Flatten], next_f);
    assert forall|p: Seq<Segment>| #[trigger] diff_at(dv1, dv2, p) implies exists|
        s: int,
        rf: FactView,
    |
        0 <= s < seeds.len()
            && #[trigger] reachable(g, seeds, s, dst_node, rf)
            && compatible_spec(rf.1, p) by {
        assert(compatible_spec(next_f.1, p));
    }
}

pub proof fn cover_via_control(
    g: GraphView,
    seeds: Seq<SeedView>,
    src_node: int,
    dst_node: int,
    sv1: CoreVal,
    sv2: CoreVal,
    dv1: CoreVal,
    dv2: CoreVal,
)
    requires
        0 <= dst_node < g.0,
        edge_in_graph(g, src_node, dst_node, seq![Step::Control]),
        node_covered(g, seeds, src_node, sv1, sv2),
        sv1 != sv2,
    ensures
        node_covered(g, seeds, dst_node, dv1, dv2),
{
    assert(diff_at(sv1, sv2, Seq::empty()));
    let (source, f) = choose|source: int, f: FactView|
        0 <= source < seeds.len()
            && #[trigger] reachable(g, seeds, source, src_node, f)
            && compatible_spec(f.1, Seq::empty());
    transfer_single(f, Step::Control);
    let next_f = (f.0, Seq::<Segment>::empty(), true);
    reachable_step(g, seeds, source, src_node, dst_node, f, seq![Step::Control], next_f);
    assert forall|p: Seq<Segment>| #[trigger] diff_at(dv1, dv2, p) implies exists|
        s: int,
        rf: FactView,
    |
        0 <= s < seeds.len()
            && #[trigger] reachable(g, seeds, s, dst_node, rf)
            && compatible_spec(rf.1, p) by {
        assert(compatible_spec(next_f.1, p));
    }
}

pub proof fn cover_via_id(
    g: GraphView,
    seeds: Seq<SeedView>,
    src_node: int,
    dst_node: int,
    v1: CoreVal,
    v2: CoreVal,
)
    requires
        0 <= dst_node < g.0,
        edge_in_graph(g, src_node, dst_node, Seq::empty()),
        node_covered(g, seeds, src_node, v1, v2),
    ensures
        node_covered(g, seeds, dst_node, v1, v2),
{
    assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies exists|
        s: int,
        rf: FactView,
    |
        0 <= s < seeds.len()
            && #[trigger] reachable(g, seeds, s, dst_node, rf)
            && compatible_spec(rf.1, p) by {
        let (source, f) = choose|source: int, f: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, src_node, f)
                && compatible_spec(f.1, p);
        transfer_empty(f);
        reachable_step(g, seeds, source, src_node, dst_node, f, Seq::empty(), f);
    }
}

pub proof fn cover_via_select(
    g: GraphView,
    seeds: Seq<SeedView>,
    src_node: int,
    dst_node: int,
    seg: Segment,
    sv1: CoreVal,
    sv2: CoreVal,
    dv1: CoreVal,
    dv2: CoreVal,
)
    requires
        0 <= dst_node < g.0,
        edge_in_graph(g, src_node, dst_node, seq![Step::Select(seg)]),
        node_covered(g, seeds, src_node, sv1, sv2),
        forall|p: Seq<Segment>| #[trigger] diff_at(dv1, dv2, p) ==> diff_at(sv1, sv2, seq![seg] + p),
    ensures
        node_covered(g, seeds, dst_node, dv1, dv2),
{
    assert forall|p: Seq<Segment>| #[trigger] diff_at(dv1, dv2, p) implies exists|
        s: int,
        rf: FactView,
    |
        0 <= s < seeds.len()
            && #[trigger] reachable(g, seeds, s, dst_node, rf)
            && compatible_spec(rf.1, p) by {
        assert(diff_at(sv1, sv2, seq![seg] + p));
        let (source, f) = choose|source: int, f: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, src_node, f)
                && compatible_spec(f.1, seq![seg] + p);
        select_preserves_compatibility(f, seg, p);
        transfer_single(f, Step::Select(seg));
        let next_f = step_spec(f, Step::Select(seg)).unwrap();
        reachable_step(g, seeds, source, src_node, dst_node, f, seq![Step::Select(seg)], next_f);
    }
}

pub proof fn cover_wrap_step(
    g: GraphView,
    seeds: Seq<SeedView>,
    src_node: int,
    dst_node: int,
    seg: Segment,
    sv1: CoreVal,
    sv2: CoreVal,
    p: Seq<Segment>,
    sub_p: Seq<Segment>,
)
    requires
        0 <= dst_node < g.0,
        edge_in_graph(g, src_node, dst_node, seq![Step::Wrap(seg)]),
        node_covered(g, seeds, src_node, sv1, sv2),
        diff_at(sv1, sv2, sub_p),
        (p.len() == 0) || (p[0] == seg && sub_p == p.drop_first()) || (!same_kind(seg, p[0])
            && sub_p == Seq::<Segment>::empty()),
    ensures
        exists|source: int, rf: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, dst_node, rf)
                && compatible_spec(rf.1, p),
{
    let (source, f) = choose|source: int, f: FactView|
        0 <= source < seeds.len()
            && #[trigger] reachable(g, seeds, source, src_node, f)
            && compatible_spec(f.1, sub_p);
    let wrapped_path = seq![seg] + f.1;
    assert(wrapped_path[0] == seg);
    assert(wrapped_path.drop_first() =~= f.1);
    assert(compatible_spec(wrapped_path, p));
    wrap_widening_subsumes(f, seg, p);
    transfer_single(f, Step::Wrap(seg));
    let next_f = step_spec(f, Step::Wrap(seg)).unwrap();
    reachable_step(g, seeds, source, src_node, dst_node, f, seq![Step::Wrap(seg)], next_f);
}

// --- Sequence/Map helper lemmas ---

proof fn record_fields_dom_and_lookup(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    fields: Seq<(usize, usize)>,
    parent_id: int,
    call_fuel: nat,
)
    requires
        forall|i: int| 0 <= i < fields.len() ==> ((#[trigger] fields[i]).1 as int) < parent_id,
    ensures
        ({
            let m = eval_record_fields(arena, ops, store, env, fields, parent_id, call_fuel);
            (forall|fid: usize|
                m.dom().contains(fid) <==> exists|i: int|
                    0 <= i < fields.len() && (#[trigger] fields[i]).0 == fid)
                && (forall|fid: usize|
                    m.dom().contains(fid) ==> exists|i: int|
                        0 <= i < fields.len()
                            && (#[trigger] fields[i]).0 == fid
                            && m[fid] == eval_sem(
                                arena,
                                ops,
                                store,
                                env,
                                fields[i].1 as int,
                                call_fuel,
                            )
                            && (forall|j: int| i < j < fields.len() ==> (#[trigger] fields[j]).0 != fid))
        }),
    decreases fields.len(),
{
    if fields.len() > 0 {
        let last = fields.last();
        let prefix = fields.drop_last();
        record_fields_dom_and_lookup(arena, ops, store, env, prefix, parent_id, call_fuel);
        let m_prev = eval_record_fields(arena, ops, store, env, prefix, parent_id, call_fuel);
        let m = eval_record_fields(arena, ops, store, env, fields, parent_id, call_fuel);
        assert forall|fid: usize|
            m.dom().contains(fid) <==> exists|i: int|
                0 <= i < fields.len() && (#[trigger] fields[i]).0 == fid by {
            if fid == last.0 {
                let idx = fields.len() - 1;
                assert(fields[idx].0 == fid);
            } else {
                if m.dom().contains(fid) {
                    assert(m_prev.dom().contains(fid));
                    let i = choose|i: int| 0 <= i < prefix.len() && (#[trigger] prefix[i]).0 == fid;
                    assert(fields[i].0 == fid);
                }
                if exists|i: int| 0 <= i < fields.len() && (#[trigger] fields[i]).0 == fid {
                    let i = choose|i: int| 0 <= i < fields.len() && (#[trigger] fields[i]).0 == fid;
                    assert(i < prefix.len());
                    assert(prefix[i].0 == fid);
                }
            }
        }
        assert forall|fid: usize| m.dom().contains(fid) implies exists|i: int|
            0 <= i < fields.len()
                && (#[trigger] fields[i]).0 == fid
                && m[fid] == eval_sem(arena, ops, store, env, fields[i].1 as int, call_fuel)
                && (forall|j: int| i < j < fields.len() ==> (#[trigger] fields[j]).0 != fid) by {
            if fid == last.0 {
                let idx = fields.len() - 1;
                assert(fields[idx] == last);
            } else {
                let i = choose|i: int|
                    0 <= i < prefix.len()
                        && (#[trigger] prefix[i]).0 == fid
                        && m_prev[fid] == eval_sem(
                            arena,
                            ops,
                            store,
                            env,
                            prefix[i].1 as int,
                            call_fuel,
                        )
                        && (forall|j: int| i < j < prefix.len() ==> (#[trigger] prefix[j]).0 != fid);
                assert(fields[i] == prefix[i]);
                assert forall|j: int| i < j < fields.len() implies (#[trigger] fields[j]).0 != fid by {
                    if j < prefix.len() {
                        assert(prefix[j] == fields[j]);
                    }
                }
            }
        }
    }
}

proof fn list_items_len_and_index(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items: Seq<usize>,
    parent_id: int,
    call_fuel: nat,
)
    requires
        forall|i: int| 0 <= i < items.len() ==> ((#[trigger] items[i]) as int) < parent_id,
    ensures
        eval_list_items(arena, ops, store, env, items, parent_id, call_fuel).len() == items.len(),
        forall|i: int|
            0 <= i < items.len() ==> eval_list_items(
                arena,
                ops,
                store,
                env,
                items,
                parent_id,
                call_fuel,
            )[i] == eval_sem(arena, ops, store, env, (#[trigger] items[i]) as int, call_fuel),
    decreases items.len(),
{
    if items.len() > 0 {
        let prefix = items.drop_last();
        list_items_len_and_index(arena, ops, store, env, prefix, parent_id, call_fuel);
        let res = eval_list_items(arena, ops, store, env, items, parent_id, call_fuel);
        let prev = eval_list_items(arena, ops, store, env, prefix, parent_id, call_fuel);
        assert forall|i: int| 0 <= i < items.len() implies res[i] == eval_sem(
            arena,
            ops,
            store,
            env,
            (#[trigger] items[i]) as int,
            call_fuel,
        ) by {
            if i < prefix.len() {
                assert(prefix[i] == items[i]);
                assert(res[i] == prev[i]);
            } else {
                assert(items[i] == items.last());
                assert((items.last() as int) < parent_id);
            }
        }
    }
}

proof fn transform_items_len_and_index(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items: Seq<CoreVal>,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
)
    requires
        (body_id as int) < parent_id,
    ensures
        eval_transform_items(
            arena,
            ops,
            store,
            env,
            items,
            item_var,
            body_id,
            parent_id,
            call_fuel,
        ).len() == items.len(),
        forall|i: int|
            0 <= i < items.len() ==> eval_transform_items(
                arena,
                ops,
                store,
                env,
                items,
                item_var,
                body_id,
                parent_id,
                call_fuel,
            )[i] == eval_sem(
                arena,
                ops,
                store,
                env.insert(item_var, #[trigger] items[i]),
                body_id as int,
                call_fuel,
            ),
    decreases items.len(),
{
    if items.len() > 0 {
        let prefix = items.drop_last();
        transform_items_len_and_index(
            arena,
            ops,
            store,
            env,
            prefix,
            item_var,
            body_id,
            parent_id,
            call_fuel,
        );
        let res = eval_transform_items(
            arena, ops, store, env, items, item_var, body_id, parent_id, call_fuel,
        );
        let prev = eval_transform_items(
            arena, ops, store, env, prefix, item_var, body_id, parent_id, call_fuel,
        );
        assert forall|i: int| 0 <= i < items.len() implies res[i] == eval_sem(
            arena,
            ops,
            store,
            env.insert(item_var, #[trigger] items[i]),
            body_id as int,
            call_fuel,
        ) by {
            if i < prefix.len() {
                assert(prefix[i] == items[i]);
                assert(res[i] == prev[i]);
            } else {
                assert(items[i] == items.last());
            }
        }
    }
}

proof fn pair_transform_items_len_and_index(
    arena: &ExprArena,
    ops: VmOps,
    store: Map<int, CoreVal>,
    env: Map<usize, CoreVal>,
    items_a: Seq<CoreVal>,
    items_b: Seq<CoreVal>,
    a_var: usize,
    b_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
)
    requires
        (body_id as int) < parent_id,
        items_a.len() == items_b.len(),
    ensures
        eval_pair_transform_items(
            arena,
            ops,
            store,
            env,
            items_a,
            items_b,
            a_var,
            b_var,
            body_id,
            parent_id,
            call_fuel,
        ).len() == items_a.len(),
        forall|i: int|
            0 <= i < items_a.len() ==> eval_pair_transform_items(
                arena,
                ops,
                store,
                env,
                items_a,
                items_b,
                a_var,
                b_var,
                body_id,
                parent_id,
                call_fuel,
            )[i] == eval_sem(
                arena,
                ops,
                store,
                env.insert(a_var, #[trigger] items_a[i]).insert(b_var, items_b[i]),
                body_id as int,
                call_fuel,
            ),
    decreases items_a.len(),
{
    if items_a.len() > 0 {
        let pa = items_a.drop_last();
        let pb = items_b.drop_last();
        pair_transform_items_len_and_index(
            arena,
            ops,
            store,
            env,
            pa,
            pb,
            a_var,
            b_var,
            body_id,
            parent_id,
            call_fuel,
        );
        let res = eval_pair_transform_items(
            arena, ops, store, env, items_a, items_b, a_var, b_var, body_id, parent_id, call_fuel,
        );
        let prev = eval_pair_transform_items(
            arena, ops, store, env, pa, pb, a_var, b_var, body_id, parent_id, call_fuel,
        );
        assert forall|i: int| 0 <= i < items_a.len() implies res[i] == eval_sem(
            arena,
            ops,
            store,
            env.insert(a_var, #[trigger] items_a[i]).insert(b_var, items_b[i]),
            body_id as int,
            call_fuel,
        ) by {
            if i < pa.len() {
                assert(pa[i] == items_a[i] && pb[i] == items_b[i]);
                assert(res[i] == prev[i]);
            } else {
                assert(items_a[i] == items_a.last() && items_b[i] == items_b.last());
            }
        }
    }
}

proof fn let_bindings_preserve_coverage(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    bindings: Seq<(usize, usize)>,
    rhs_nodes: Seq<(usize, usize)>,
    parent_id: int,
    call_fuel: nat,
)
    requires
        rhs_nodes.len() == bindings.len(),
        envs_covered(g, seeds, env_nodes, env1, env2),
        forall|i: int|
            0 <= i < bindings.len() ==> {
                let b = #[trigger] bindings[i];
                (b.1 as int) < parent_id
                    && rhs_nodes[i].0 == b.0
                    && node_covered(
                        g,
                        seeds,
                        rhs_nodes[i].1 as int,
                        eval_sem(arena, ops, store1, env1, b.1 as int, call_fuel),
                        eval_sem(arena, ops, store2, env2, b.1 as int, call_fuel),
                    )
            },
    ensures
        envs_covered(
            g,
            seeds,
            env_bind_seq(env_nodes, rhs_nodes),
            eval_let_bindings(arena, ops, store1, env1, bindings, parent_id, call_fuel),
            eval_let_bindings(arena, ops, store2, env2, bindings, parent_id, call_fuel),
        ),
    decreases bindings.len(),
{
    if bindings.len() > 0 {
        let b_prev = bindings.drop_last();
        let r_prev = rhs_nodes.drop_last();
        let_bindings_preserve_coverage(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes,
            env1,
            env2,
            b_prev,
            r_prev,
            parent_id,
            call_fuel,
        );
        let idx = bindings.len() - 1;
        assert(bindings[idx] == bindings.last());
        assert(rhs_nodes[idx] == rhs_nodes.last());
    }
}

proof fn call_args_preserve_coverage(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    caller_env1: Map<usize, CoreVal>,
    caller_env2: Map<usize, CoreVal>,
    params: Seq<usize>,
    args: Seq<usize>,
    arg_pairs: Seq<(usize, usize)>,
    parent_id: int,
    call_fuel: nat,
)
    requires
        params.len() == args.len(),
        arg_pairs.len() == args.len(),
        forall|i: int|
            0 <= i < args.len() ==> {
                let a = #[trigger] args[i];
                (a as int) < parent_id
                    && arg_pairs[i].0 == params[i]
                    && node_covered(
                        g,
                        seeds,
                        arg_pairs[i].1 as int,
                        eval_sem(arena, ops, store1, caller_env1, a as int, call_fuel),
                        eval_sem(arena, ops, store2, caller_env2, a as int, call_fuel),
                    )
            },
    ensures
        envs_covered(
            g,
            seeds,
            env_bind_seq(Map::empty(), arg_pairs),
            eval_call_env(arena, ops, store1, caller_env1, params, args, parent_id, call_fuel),
            eval_call_env(arena, ops, store2, caller_env2, params, args, parent_id, call_fuel),
        ),
    decreases args.len(),
{
    if args.len() > 0 {
        call_args_preserve_coverage(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            caller_env1,
            caller_env2,
            params.drop_last(),
            args.drop_last(),
            arg_pairs.drop_last(),
            parent_id,
            call_fuel,
        );
        let idx = args.len() - 1;
        assert(args[idx] == args.last());
        assert(params[idx] == params.last());
        assert(arg_pairs[idx] == arg_pairs.last());
    }
}

// --- Per-construct FL-01 Soundness Lemmas ---

pub proof fn sound_binary(
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    op: usize,
    ln: int,
    rn: int,
    out_node: int,
    vl1: CoreVal,
    vl2: CoreVal,
    vr1: CoreVal,
    vr2: CoreVal,
)
    requires
        0 <= out_node < g.0,
        edge_in_graph(g, ln, out_node, seq![Step::Flatten]),
        edge_in_graph(g, rn, out_node, seq![Step::Flatten]),
        node_covered(g, seeds, ln, vl1, vl2),
        node_covered(g, seeds, rn, vr1, vr2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            (ops.binop)(op, vl1, vr1),
            (ops.binop)(op, vl2, vr2),
        ),
{
    let out1 = (ops.binop)(op, vl1, vr1);
    let out2 = (ops.binop)(op, vl2, vr2);
    if vl1 != vl2 {
        cover_via_flatten(g, seeds, ln, out_node, vl1, vl2, out1, out2);
    } else if vr1 != vr2 {
        cover_via_flatten(g, seeds, rn, out_node, vr1, vr2, out1, out2);
    } else {
        assert forall|p: Seq<Segment>| #[trigger] diff_at(out1, out2, p) implies false by {
            diff_at_implies_neq(out1, out2, p);
        }
    }
}

pub proof fn sound_unary(
    g: GraphView,
    seeds: Seq<SeedView>,
    an: int,
    out_node: int,
    va1: CoreVal,
    va2: CoreVal,
    out1: CoreVal,
    out2: CoreVal,
)
    requires
        0 <= out_node < g.0,
        edge_in_graph(g, an, out_node, seq![Step::Flatten]),
        node_covered(g, seeds, an, va1, va2),
        va1 == va2 ==> out1 == out2,
    ensures
        node_covered(g, seeds, out_node, out1, out2),
{
    if va1 != va2 {
        cover_via_flatten(g, seeds, an, out_node, va1, va2, out1, out2);
    } else {
        assert forall|p: Seq<Segment>| #[trigger] diff_at(out1, out2, p) implies false by {
            diff_at_implies_neq(out1, out2, p);
        }
    }
}

pub proof fn sound_if(
    g: GraphView,
    seeds: Seq<SeedView>,
    cn: int,
    yn: int,
    nn: int,
    out_node: int,
    vc1: CoreVal,
    vc2: CoreVal,
    vy1: CoreVal,
    vy2: CoreVal,
    vn1: CoreVal,
    vn2: CoreVal,
)
    requires
        0 <= out_node < g.0,
        edge_in_graph(g, cn, out_node, seq![Step::Control]),
        edge_in_graph(g, yn, out_node, Seq::empty()),
        edge_in_graph(g, nn, out_node, Seq::empty()),
        node_covered(g, seeds, cn, vc1, vc2),
        node_covered(g, seeds, yn, vy1, vy2),
        node_covered(g, seeds, nn, vn1, vn2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            if is_truthy(vc1) { vy1 } else { vn1 },
            if is_truthy(vc2) { vy2 } else { vn2 },
        ),
{
    let out1 = if is_truthy(vc1) { vy1 } else { vn1 };
    let out2 = if is_truthy(vc2) { vy2 } else { vn2 };
    if vc1 != vc2 {
        cover_via_control(g, seeds, cn, out_node, vc1, vc2, out1, out2);
    } else if is_truthy(vc1) {
        cover_via_id(g, seeds, yn, out_node, vy1, vy2);
    } else {
        cover_via_id(g, seeds, nn, out_node, vn1, vn2);
    }
}

pub proof fn sound_field(
    g: GraphView,
    seeds: Seq<SeedView>,
    bn: int,
    out_node: int,
    field_id: usize,
    vb1: CoreVal,
    vb2: CoreVal,
)
    requires
        0 <= out_node < g.0,
        edge_in_graph(g, bn, out_node, seq![Step::Select(Segment::Field(field_id))]),
        node_covered(g, seeds, bn, vb1, vb2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            match vb1 {
                CoreVal::Record(m) => if m.dom().contains(field_id) { m[field_id] } else { CoreVal::Atom(0) },
                _ => CoreVal::Atom(0),
            },
            match vb2 {
                CoreVal::Record(m) => if m.dom().contains(field_id) { m[field_id] } else { CoreVal::Atom(0) },
                _ => CoreVal::Atom(0),
            },
        ),
{
    let out1 = match vb1 {
        CoreVal::Record(m) => if m.dom().contains(field_id) { m[field_id] } else { CoreVal::Atom(0) },
        _ => CoreVal::Atom(0),
    };
    let out2 = match vb2 {
        CoreVal::Record(m) => if m.dom().contains(field_id) { m[field_id] } else { CoreVal::Atom(0) },
        _ => CoreVal::Atom(0),
    };
    let seg = Segment::Field(field_id);
    assert forall|p: Seq<Segment>| #[trigger] diff_at(out1, out2, p) implies diff_at(
        vb1,
        vb2,
        seq![seg] + p,
    ) by {
        diff_at_implies_neq(out1, out2, p);
        let full = seq![seg] + p;
        assert(full[0] == seg);
        assert(full.drop_first() =~= p);
        match (vb1, vb2) {
            (CoreVal::Record(m1), CoreVal::Record(m2)) => {
                if m1.dom().contains(field_id) && m2.dom().contains(field_id) {
                    assert(diff_at(m1[field_id], m2[field_id], p));
                } else {
                    assert(m1.dom().contains(field_id) || m2.dom().contains(field_id));
                }
            }
            _ => {
                assert(vb1 != vb2);
            }
        }
    }
    cover_via_select(g, seeds, bn, out_node, seg, vb1, vb2, out1, out2);
}

pub proof fn sound_record(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    fields: Seq<(usize, usize)>,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        0 <= out_node < g.0,
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
        forall|i: int|
            0 <= i < fields.len() ==> {
                let entry = #[trigger] fields[i];
                (entry.1 as int) < expr_id && exists|fn_node: int|
                    expr_lowered(arena, g, env_nodes, entry.1 as int, call_fuel, fn_node)
                        && #[trigger] edge_in_graph(
                            g,
                            fn_node,
                            out_node,
                            seq![Step::Wrap(Segment::Field(entry.0))],
                        )
            },
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            CoreVal::Record(eval_record_fields(arena, ops, store1, env1, fields, expr_id, call_fuel)),
            CoreVal::Record(eval_record_fields(arena, ops, store2, env2, fields, expr_id, call_fuel)),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    record_fields_dom_and_lookup(arena, ops, store1, env1, fields, expr_id, call_fuel);
    record_fields_dom_and_lookup(arena, ops, store2, env2, fields, expr_id, call_fuel);
    let m1 = eval_record_fields(arena, ops, store1, env1, fields, expr_id, call_fuel);
    let m2 = eval_record_fields(arena, ops, store2, env2, fields, expr_id, call_fuel);
    let v1 = CoreVal::Record(m1);
    let v2 = CoreVal::Record(m2);
    assert(m1.dom() =~= m2.dom());
    assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies exists|
        source: int,
        rf: FactView,
    |
        0 <= source < seeds.len()
            && #[trigger] reachable(g, seeds, source, out_node, rf)
            && compatible_spec(rf.1, p) by {
        diff_at_implies_neq(v1, v2, p);
        let is_field = p.len() > 0 && match p[0] {
            Segment::Field(_) => true,
            _ => false,
        };
        let fid = if is_field {
            match p[0] {
                Segment::Field(f) => f,
                _ => 0,
            }
        } else {
            if m1 =~= m2 {
                assert(false);
            }
            choose|f: usize| m1.dom().contains(f) && m1[f] != m2[f]
        };
        assert(m1.dom().contains(fid));
        let i = choose|i: int|
            0 <= i < fields.len()
                && (#[trigger] fields[i]).0 == fid
                && m1[fid] == eval_sem(arena, ops, store1, env1, fields[i].1 as int, call_fuel)
                && (forall|j: int| i < j < fields.len() ==> (#[trigger] fields[j]).0 != fid);
        let i2 = choose|i2: int|
            0 <= i2 < fields.len()
                && (#[trigger] fields[i2]).0 == fid
                && m2[fid] == eval_sem(arena, ops, store2, env2, fields[i2].1 as int, call_fuel)
                && (forall|j: int| i2 < j < fields.len() ==> (#[trigger] fields[j]).0 != fid);
        assert(i == i2);
        let entry = fields[i];
        assert((fields[i].1 as int) < expr_id);
        let fn_node = choose|fn_node: int|
            expr_lowered(arena, g, env_nodes, entry.1 as int, call_fuel, fn_node)
                && #[trigger] edge_in_graph(
                    g,
                    fn_node,
                    out_node,
                    seq![Step::Wrap(Segment::Field(entry.0))],
                );
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes,
            env1,
            env2,
            entry.1 as int,
            call_fuel,
            fn_node,
        );
        if is_field {
            cover_wrap_step(
                g,
                seeds,
                fn_node,
                out_node,
                Segment::Field(fid),
                m1[fid],
                m2[fid],
                p,
                p.drop_first(),
            );
        } else {
            assert(diff_at(m1[fid], m2[fid], Seq::empty()));
            cover_wrap_step(
                g,
                seeds,
                fn_node,
                out_node,
                Segment::Field(fid),
                m1[fid],
                m2[fid],
                p,
                Seq::empty(),
            );
        }
    }
}

pub proof fn sound_list(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    items: Seq<usize>,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        0 <= out_node < g.0,
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
        forall|i: int|
            0 <= i < items.len() ==> {
                let item = #[trigger] items[i];
                (item as int) < expr_id && exists|in_node: int|
                    expr_lowered(arena, g, env_nodes, item as int, call_fuel, in_node)
                        && #[trigger] edge_in_graph(
                            g,
                            in_node,
                            out_node,
                            seq![Step::Wrap(Segment::Each)],
                        )
            },
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            CoreVal::List(eval_list_items(arena, ops, store1, env1, items, expr_id, call_fuel)),
            CoreVal::List(eval_list_items(arena, ops, store2, env2, items, expr_id, call_fuel)),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    list_items_len_and_index(arena, ops, store1, env1, items, expr_id, call_fuel);
    list_items_len_and_index(arena, ops, store2, env2, items, expr_id, call_fuel);
    let s1 = eval_list_items(arena, ops, store1, env1, items, expr_id, call_fuel);
    let s2 = eval_list_items(arena, ops, store2, env2, items, expr_id, call_fuel);
    let v1 = CoreVal::List(s1);
    let v2 = CoreVal::List(s2);
    assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies exists|
        source: int,
        rf: FactView,
    |
        0 <= source < seeds.len()
            && #[trigger] reachable(g, seeds, source, out_node, rf)
            && compatible_spec(rf.1, p) by {
        diff_at_implies_neq(v1, v2, p);
        let is_each = p.len() > 0 && p[0] == Segment::Each;
        let i = if is_each {
            choose|i: int| 0 <= i < s1.len() && diff_at(s1[i], s2[i], p.drop_first())
        } else {
            if s1 =~= s2 {
                assert(false);
            }
            choose|i: int| 0 <= i < s1.len() && s1[i] != s2[i]
        };
        let item = items[i];
        assert((items[i] as int) < expr_id);
        let in_node = choose|in_node: int|
            expr_lowered(arena, g, env_nodes, item as int, call_fuel, in_node)
                && #[trigger] edge_in_graph(
                    g,
                    in_node,
                    out_node,
                    seq![Step::Wrap(Segment::Each)],
                );
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes,
            env1,
            env2,
            item as int,
            call_fuel,
            in_node,
        );
        if is_each {
            cover_wrap_step(
                g,
                seeds,
                in_node,
                out_node,
                Segment::Each,
                s1[i],
                s2[i],
                p,
                p.drop_first(),
            );
        } else {
            assert(diff_at(s1[i], s2[i], Seq::empty()));
            cover_wrap_step(
                g,
                seeds,
                in_node,
                out_node,
                Segment::Each,
                s1[i],
                s2[i],
                p,
                Seq::empty(),
            );
        }
    }
}

pub proof fn sound_call(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    op: usize,
    args: Seq<usize>,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        0 <= out_node < g.0,
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
        forall|i: int|
            0 <= i < args.len() ==> {
                let arg = #[trigger] args[i];
                (arg as int) < expr_id && exists|an: int|
                    expr_lowered(arena, g, env_nodes, arg as int, call_fuel, an)
                        && #[trigger] edge_in_graph(g, an, out_node, seq![Step::Flatten])
            },
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            (ops.call_op)(op, eval_list_items(arena, ops, store1, env1, args, expr_id, call_fuel)),
            (ops.call_op)(op, eval_list_items(arena, ops, store2, env2, args, expr_id, call_fuel)),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    list_items_len_and_index(arena, ops, store1, env1, args, expr_id, call_fuel);
    list_items_len_and_index(arena, ops, store2, env2, args, expr_id, call_fuel);
    let s1 = eval_list_items(arena, ops, store1, env1, args, expr_id, call_fuel);
    let s2 = eval_list_items(arena, ops, store2, env2, args, expr_id, call_fuel);
    let v1 = (ops.call_op)(op, s1);
    let v2 = (ops.call_op)(op, s2);
    if s1 != s2 {
        if s1 =~= s2 {
            assert(false);
        }
        let i = choose|i: int| 0 <= i < s1.len() && s1[i] != s2[i];
        let arg = args[i];
        assert((args[i] as int) < expr_id);
        let an = choose|an: int|
            expr_lowered(arena, g, env_nodes, arg as int, call_fuel, an)
                && edge_in_graph(g, an, out_node, seq![Step::Flatten]);
        lower_expr_sound(
            arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, arg as int, call_fuel, an,
        );
        cover_via_flatten(g, seeds, an, out_node, s1[i], s2[i], v1, v2);
    } else {
        assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies false by {
            diff_at_implies_neq(v1, v2, p);
        }
    }
}

pub proof fn sound_match(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    scrutinee: usize,
    variant_id: usize,
    payload_var: usize,
    arm_body: usize,
    fallback_body: usize,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        arena.exprs@[expr_id] == (CoreExpr::Match {
            scrutinee,
            variant_id,
            payload_var,
            arm_body,
            fallback_body,
        }),
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let v1 = eval_sem(arena, ops, store1, env1, expr_id, call_fuel);
    let v2 = eval_sem(arena, ops, store2, env2, expr_id, call_fuel);
    let (sn, pn, an, fn_node) = choose|sn: int, pn: int, an: int, fn_node: int|
        0 <= pn < g.0
            && expr_lowered(arena, g, env_nodes, scrutinee as int, call_fuel, sn)
            && edge_in_graph(g, sn, pn, seq![Step::Select(Segment::Variant(variant_id))])
            && expr_lowered(
                arena,
                g,
                env_nodes.insert(payload_var, pn),
                arm_body as int,
                call_fuel,
                an,
            )
            && expr_lowered(arena, g, env_nodes, fallback_body as int, call_fuel, fn_node)
            && edge_in_graph(g, sn, out_node, seq![Step::Control])
            && edge_in_graph(g, an, out_node, Seq::empty())
            && edge_in_graph(g, fn_node, out_node, Seq::empty());
    lower_expr_sound(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, scrutinee as int, call_fuel,
        sn,
    );
    let vs1 = eval_sem(arena, ops, store1, env1, scrutinee as int, call_fuel);
    let vs2 = eval_sem(arena, ops, store2, env2, scrutinee as int, call_fuel);
    let m1 = match vs1 {
        CoreVal::Variant(t, pl) => t == variant_id && pl.len() == 1,
        _ => false,
    };
    let m2 = match vs2 {
        CoreVal::Variant(t, pl) => t == variant_id && pl.len() == 1,
        _ => false,
    };
    if m1 && m2 {
        let p1 = match vs1 {
            CoreVal::Variant(_, pl) => pl[0],
            _ => CoreVal::Atom(0),
        };
        let p2 = match vs2 {
            CoreVal::Variant(_, pl) => pl[0],
            _ => CoreVal::Atom(0),
        };
        let seg = Segment::Variant(variant_id);
        assert forall|p: Seq<Segment>| #[trigger] diff_at(p1, p2, p) implies diff_at(
            vs1,
            vs2,
            seq![seg] + p,
        ) by {
            let full = seq![seg] + p;
            assert(full[0] == seg);
            assert(full.drop_first() =~= p);
        }
        cover_via_select(g, seeds, sn, pn, seg, vs1, vs2, p1, p2);
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes.insert(payload_var, pn),
            env1.insert(payload_var, p1),
            env2.insert(payload_var, p2),
            arm_body as int,
            call_fuel,
            an,
        );
        cover_via_id(g, seeds, an, out_node, v1, v2);
    } else if !m1 && !m2 {
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes,
            env1,
            env2,
            fallback_body as int,
            call_fuel,
            fn_node,
        );
        cover_via_id(g, seeds, fn_node, out_node, v1, v2);
    } else {
        assert(vs1 != vs2);
        cover_via_control(g, seeds, sn, out_node, vs1, vs2, v1, v2);
    }
}

pub proof fn sound_let(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    bindings: Vec<(usize, usize)>,
    body: usize,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        arena.exprs@[expr_id] == (CoreExpr::Let { bindings, body }),
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let rhs_nodes = choose|rhs_nodes: Seq<(usize, usize)>|
        rhs_nodes.len() == bindings@.len()
            && (forall|i: int|
                0 <= i < bindings@.len() ==> {
                    let b = #[trigger] bindings@[i];
                    (b.1 as int) < expr_id
                        && rhs_nodes[i].0 == b.0
                        && expr_lowered(
                            arena,
                            g,
                            env_nodes,
                            b.1 as int,
                            call_fuel,
                            rhs_nodes[i].1 as int,
                        )
                })
            && expr_lowered(
                arena,
                g,
                env_bind_seq(env_nodes, rhs_nodes),
                body as int,
                call_fuel,
                out_node,
            );
    assert forall|i: int| 0 <= i < bindings@.len() implies {
        let b = #[trigger] bindings@[i];
        (b.1 as int) < expr_id
            && rhs_nodes[i].0 == b.0
            && node_covered(
                g,
                seeds,
                rhs_nodes[i].1 as int,
                eval_sem(arena, ops, store1, env1, b.1 as int, call_fuel),
                eval_sem(arena, ops, store2, env2, b.1 as int, call_fuel),
            )
    } by {
        let b = bindings@[i];
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes,
            env1,
            env2,
            b.1 as int,
            call_fuel,
            rhs_nodes[i].1 as int,
        );
    }
    let_bindings_preserve_coverage(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, bindings@, rhs_nodes, expr_id,
        call_fuel,
    );
    lower_expr_sound(
        arena,
        g,
        seeds,
        ops,
        store1,
        store2,
        env_bind_seq(env_nodes, rhs_nodes),
        eval_let_bindings(arena, ops, store1, env1, bindings@, expr_id, call_fuel),
        eval_let_bindings(arena, ops, store2, env2, bindings@, expr_id, call_fuel),
        body as int,
        call_fuel,
        out_node,
    );
}

pub proof fn sound_user_call(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    fn_id: usize,
    args: Vec<usize>,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        arena.exprs@[expr_id] == (CoreExpr::UserCall { fn_id, args }),
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let arg_pairs = choose|arg_pairs: Seq<(usize, usize)>|
        arg_pairs.len() == args@.len()
            && (forall|i: int|
                0 <= i < args@.len() ==> {
                    let arg_e = #[trigger] args@[i];
                    (arg_e as int) < expr_id
                        && arg_pairs[i].0 == arena.fns@[fn_id as int].params@[i]
                        && expr_lowered(
                            arena,
                            g,
                            env_nodes,
                            arg_e as int,
                            call_fuel,
                            arg_pairs[i].1 as int,
                        )
                })
            && expr_lowered(
                arena,
                g,
                env_bind_seq(Map::empty(), arg_pairs),
                arena.fns@[fn_id as int].body as int,
                (call_fuel - 1) as nat,
                out_node,
            );
    assert forall|i: int| 0 <= i < args@.len() implies {
        let arg_e = #[trigger] args@[i];
        (arg_e as int) < expr_id
            && arg_pairs[i].0 == arena.fns@[fn_id as int].params@[i]
            && node_covered(
                g,
                seeds,
                arg_pairs[i].1 as int,
                eval_sem(arena, ops, store1, env1, arg_e as int, call_fuel),
                eval_sem(arena, ops, store2, env2, arg_e as int, call_fuel),
            )
    } by {
        let arg_e = args@[i];
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes,
            env1,
            env2,
            arg_e as int,
            call_fuel,
            arg_pairs[i].1 as int,
        );
    }
    call_args_preserve_coverage(
        arena,
        g,
        seeds,
        ops,
        store1,
        store2,
        env1,
        env2,
        arena.fns@[fn_id as int].params@,
        args@,
        arg_pairs,
        expr_id,
        call_fuel,
    );
    lower_expr_sound(
        arena,
        g,
        seeds,
        ops,
        store1,
        store2,
        env_bind_seq(Map::empty(), arg_pairs),
        eval_call_env(
            arena,
            ops,
            store1,
            env1,
            arena.fns@[fn_id as int].params@,
            args@,
            expr_id,
            call_fuel,
        ),
        eval_call_env(
            arena,
            ops,
            store2,
            env2,
            arena.fns@[fn_id as int].params@,
            args@,
            expr_id,
            call_fuel,
        ),
        arena.fns@[fn_id as int].body as int,
        (call_fuel - 1) as nat,
        out_node,
    );
}

pub proof fn sound_transform(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    items: usize,
    item_var: usize,
    body: usize,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        arena.exprs@[expr_id] == (CoreExpr::Transform {
            items,
            item_var,
            body,
        }),
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let v1 = eval_sem(arena, ops, store1, env1, expr_id, call_fuel);
    let v2 = eval_sem(arena, ops, store2, env2, expr_id, call_fuel);
    let (items_n, elem_n, body_n) = choose|items_n: int, elem_n: int, body_n: int|
        0 <= elem_n < g.0
            && expr_lowered(arena, g, env_nodes, items as int, call_fuel, items_n)
            && edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)])
            && expr_lowered(
                arena,
                g,
                env_nodes.insert(item_var, elem_n),
                body as int,
                call_fuel,
                body_n,
            )
            && edge_in_graph(g, body_n, out_node, seq![Step::Wrap(Segment::Each)])
            && edge_in_graph(g, items_n, out_node, seq![Step::Control]);
    lower_expr_sound(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, items as int, call_fuel,
        items_n,
    );
    let vi1 = eval_sem(arena, ops, store1, env1, items as int, call_fuel);
    let vi2 = eval_sem(arena, ops, store2, env2, items as int, call_fuel);
    match (vi1, vi2) {
        (CoreVal::List(s1), CoreVal::List(s2)) => {
            if s1.len() != s2.len() {
                assert(vi1 != vi2);
                cover_via_control(g, seeds, items_n, out_node, vi1, vi2, v1, v2);
            } else {
                transform_items_len_and_index(
                    arena, ops, store1, env1, s1, item_var, body, expr_id, call_fuel,
                );
                transform_items_len_and_index(
                    arena, ops, store2, env2, s2, item_var, body, expr_id, call_fuel,
                );
                let r1 = eval_transform_items(
                    arena, ops, store1, env1, s1, item_var, body, expr_id, call_fuel,
                );
                let r2 = eval_transform_items(
                    arena, ops, store2, env2, s2, item_var, body, expr_id, call_fuel,
                );
                assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies exists|
                    source: int,
                    rf: FactView,
                |
                    0 <= source < seeds.len()
                        && #[trigger] reachable(g, seeds, source, out_node, rf)
                        && compatible_spec(rf.1, p) by {
                    diff_at_implies_neq(v1, v2, p);
                    let is_each = p.len() > 0 && p[0] == Segment::Each;
                    let i = if is_each {
                        choose|i: int| 0 <= i < r1.len() && diff_at(r1[i], r2[i], p.drop_first())
                    } else {
                        if r1 =~= r2 {
                            assert(false);
                        }
                        choose|i: int| 0 <= i < r1.len() && r1[i] != r2[i]
                    };
                    assert forall|q: Seq<Segment>|
                        #[trigger] diff_at(s1[i], s2[i], q) implies diff_at(
                        vi1,
                        vi2,
                        seq![Segment::Each] + q,
                    ) by {
                        let full = seq![Segment::Each] + q;
                        assert(full[0] == Segment::Each);
                        assert(full.drop_first() =~= q);
                    }
                    cover_via_select(
                        g,
                        seeds,
                        items_n,
                        elem_n,
                        Segment::Each,
                        vi1,
                        vi2,
                        s1[i],
                        s2[i],
                    );
                    lower_expr_sound(
                        arena,
                        g,
                        seeds,
                        ops,
                        store1,
                        store2,
                        env_nodes.insert(item_var, elem_n),
                        env1.insert(item_var, s1[i]),
                        env2.insert(item_var, s2[i]),
                        body as int,
                        call_fuel,
                        body_n,
                    );
                    if is_each {
                        cover_wrap_step(
                            g,
                            seeds,
                            body_n,
                            out_node,
                            Segment::Each,
                            r1[i],
                            r2[i],
                            p,
                            p.drop_first(),
                        );
                    } else {
                        assert(diff_at(r1[i], r2[i], Seq::empty()));
                        cover_wrap_step(
                            g,
                            seeds,
                            body_n,
                            out_node,
                            Segment::Each,
                            r1[i],
                            r2[i],
                            p,
                            Seq::empty(),
                        );
                    }
                }
            }
        }
        _ => {
            if vi1 != vi2 {
                cover_via_control(g, seeds, items_n, out_node, vi1, vi2, v1, v2);
            } else {
                assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies false by {
                    diff_at_implies_neq(v1, v2, p);
                }
            }
        }
    }
}

pub proof fn sound_pair_transform(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    items: usize,
    other: usize,
    a_var: usize,
    b_var: usize,
    body: usize,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        arena.exprs@[expr_id] == (CoreExpr::PairTransform {
            items,
            other,
            a_var,
            b_var,
            body,
        }),
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let v1 = eval_sem(arena, ops, store1, env1, expr_id, call_fuel);
    let v2 = eval_sem(arena, ops, store2, env2, expr_id, call_fuel);
    let (items_n, other_n, a_n, b_n, body_n) =
        choose|items_n: int, other_n: int, a_n: int, b_n: int, body_n: int|
            0 <= a_n < g.0
                && 0 <= b_n < g.0
                && expr_lowered(arena, g, env_nodes, items as int, call_fuel, items_n)
                && expr_lowered(arena, g, env_nodes, other as int, call_fuel, other_n)
                && edge_in_graph(g, items_n, a_n, seq![Step::Select(Segment::Each)])
                && edge_in_graph(g, other_n, b_n, seq![Step::Select(Segment::Each)])
                && expr_lowered(
                    arena,
                    g,
                    env_nodes.insert(a_var, a_n).insert(b_var, b_n),
                    body as int,
                    call_fuel,
                    body_n,
                )
                && edge_in_graph(g, body_n, out_node, seq![Step::Wrap(Segment::Each)])
                && edge_in_graph(g, items_n, out_node, seq![Step::Control])
                && edge_in_graph(g, other_n, out_node, seq![Step::Control]);
    lower_expr_sound(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, items as int, call_fuel,
        items_n,
    );
    lower_expr_sound(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, other as int, call_fuel,
        other_n,
    );
    let va1 = eval_sem(arena, ops, store1, env1, items as int, call_fuel);
    let va2 = eval_sem(arena, ops, store2, env2, items as int, call_fuel);
    let vb1 = eval_sem(arena, ops, store1, env1, other as int, call_fuel);
    let vb2 = eval_sem(arena, ops, store2, env2, other as int, call_fuel);
    match (va1, va2, vb1, vb2) {
        (CoreVal::List(sa1), CoreVal::List(sa2), CoreVal::List(sb1), CoreVal::List(sb2))
            if sa1.len() == sb1.len() && sa2.len() == sb2.len() && sa1.len() == sa2.len() =>
        {
            pair_transform_items_len_and_index(
                arena, ops, store1, env1, sa1, sb1, a_var, b_var, body, expr_id, call_fuel,
            );
            pair_transform_items_len_and_index(
                arena, ops, store2, env2, sa2, sb2, a_var, b_var, body, expr_id, call_fuel,
            );
            let r1 = eval_pair_transform_items(
                arena, ops, store1, env1, sa1, sb1, a_var, b_var, body, expr_id, call_fuel,
            );
            let r2 = eval_pair_transform_items(
                arena, ops, store2, env2, sa2, sb2, a_var, b_var, body, expr_id, call_fuel,
            );
            assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies exists|
                source: int,
                rf: FactView,
            |
                0 <= source < seeds.len()
                    && #[trigger] reachable(g, seeds, source, out_node, rf)
                    && compatible_spec(rf.1, p) by {
                diff_at_implies_neq(v1, v2, p);
                let is_each = p.len() > 0 && p[0] == Segment::Each;
                let i = if is_each {
                    choose|i: int| 0 <= i < r1.len() && diff_at(r1[i], r2[i], p.drop_first())
                } else {
                    if r1 =~= r2 {
                        assert(false);
                    }
                    choose|i: int| 0 <= i < r1.len() && r1[i] != r2[i]
                };
                assert forall|q: Seq<Segment>| #[trigger] diff_at(sa1[i], sa2[i], q) implies diff_at(
                    va1,
                    va2,
                    seq![Segment::Each] + q,
                ) by {
                    let full = seq![Segment::Each] + q;
                    assert(full[0] == Segment::Each);
                    assert(full.drop_first() =~= q);
                }
                assert forall|q: Seq<Segment>| #[trigger] diff_at(sb1[i], sb2[i], q) implies diff_at(
                    vb1,
                    vb2,
                    seq![Segment::Each] + q,
                ) by {
                    let full = seq![Segment::Each] + q;
                    assert(full[0] == Segment::Each);
                    assert(full.drop_first() =~= q);
                }
                cover_via_select(g, seeds, items_n, a_n, Segment::Each, va1, va2, sa1[i], sa2[i]);
                cover_via_select(g, seeds, other_n, b_n, Segment::Each, vb1, vb2, sb1[i], sb2[i]);
                lower_expr_sound(
                    arena,
                    g,
                    seeds,
                    ops,
                    store1,
                    store2,
                    env_nodes.insert(a_var, a_n).insert(b_var, b_n),
                    env1.insert(a_var, sa1[i]).insert(b_var, sb1[i]),
                    env2.insert(a_var, sa2[i]).insert(b_var, sb2[i]),
                    body as int,
                    call_fuel,
                    body_n,
                );
                if is_each {
                    cover_wrap_step(
                        g,
                        seeds,
                        body_n,
                        out_node,
                        Segment::Each,
                        r1[i],
                        r2[i],
                        p,
                        p.drop_first(),
                    );
                } else {
                    assert(diff_at(r1[i], r2[i], Seq::empty()));
                    cover_wrap_step(
                        g,
                        seeds,
                        body_n,
                        out_node,
                        Segment::Each,
                        r1[i],
                        r2[i],
                        p,
                        Seq::empty(),
                    );
                }
            }
        }
        _ => {
            if va1 != va2 {
                cover_via_control(g, seeds, items_n, out_node, va1, va2, v1, v2);
            } else if vb1 != vb2 {
                cover_via_control(g, seeds, other_n, out_node, vb1, vb2, v1, v2);
            } else {
                assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies false by {
                    diff_at_implies_neq(v1, v2, p);
                }
            }
        }
    }
}

pub proof fn sound_fold(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    items: usize,
    init: usize,
    acc_var: usize,
    item_var: usize,
    body: usize,
    call_fuel: nat,
    out_node: int,
)
    requires
        0 <= expr_id < arena.exprs@.len(),
        arena.exprs@[expr_id] == (CoreExpr::Fold {
            items,
            init,
            acc_var,
            item_var,
            body,
        }),
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 1nat, 0nat,
{
    let v1 = eval_sem(arena, ops, store1, env1, expr_id, call_fuel);
    let v2 = eval_sem(arena, ops, store2, env2, expr_id, call_fuel);
    let (items_n, init_n, elem_n, body_n) =
        choose|items_n: int, init_n: int, elem_n: int, body_n: int|
            0 <= elem_n < g.0
                && expr_lowered(arena, g, env_nodes, items as int, call_fuel, items_n)
                && expr_lowered(arena, g, env_nodes, init as int, call_fuel, init_n)
                && edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)])
                && edge_in_graph(g, init_n, out_node, Seq::empty())
                && edge_in_graph(g, items_n, out_node, seq![Step::Control])
                && expr_lowered(
                    arena,
                    g,
                    env_nodes.insert(acc_var, out_node).insert(item_var, elem_n),
                    body as int,
                    call_fuel,
                    body_n,
                )
                && edge_in_graph(g, body_n, out_node, Seq::empty());
    lower_expr_sound(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, items as int, call_fuel,
        items_n,
    );
    lower_expr_sound(
        arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, init as int, call_fuel, init_n,
    );
    let vi1 = eval_sem(arena, ops, store1, env1, items as int, call_fuel);
    let vi2 = eval_sem(arena, ops, store2, env2, items as int, call_fuel);
    let v01 = eval_sem(arena, ops, store1, env1, init as int, call_fuel);
    let v02 = eval_sem(arena, ops, store2, env2, init as int, call_fuel);
    match (vi1, vi2) {
        (CoreVal::List(s1), CoreVal::List(s2)) => {
            if s1.len() != s2.len() {
                assert(vi1 != vi2);
                cover_via_control(g, seeds, items_n, out_node, vi1, vi2, v1, v2);
            } else {
                sound_fold_loop(
                    arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, items_n, init_n,
                    elem_n, body_n, out_node, s1, s2, v01, v02, acc_var, item_var, body, expr_id,
                    call_fuel,
                );
            }
        }
        _ => {
            if vi1 != vi2 {
                cover_via_control(g, seeds, items_n, out_node, vi1, vi2, v1, v2);
            } else {
                cover_via_id(g, seeds, init_n, out_node, v01, v02);
            }
        }
    }
}

proof fn sound_fold_loop(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    items_n: int,
    init_n: int,
    elem_n: int,
    body_n: int,
    out_node: int,
    s1: Seq<CoreVal>,
    s2: Seq<CoreVal>,
    v01: CoreVal,
    v02: CoreVal,
    acc_var: usize,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
)
    requires
        0 <= elem_n < g.0,
        0 <= out_node < g.0,
        (body_id as int) < parent_id,
        s1.len() == s2.len(),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
        node_covered(g, seeds, items_n, CoreVal::List(s1), CoreVal::List(s2)),
        node_covered(g, seeds, init_n, v01, v02),
        edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)]),
        edge_in_graph(g, init_n, out_node, Seq::empty()),
        edge_in_graph(g, body_n, out_node, Seq::empty()),
        expr_lowered(
            arena,
            g,
            env_nodes.insert(acc_var, out_node).insert(item_var, elem_n),
            body_id as int,
            call_fuel,
            body_n,
        ),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_fold_items(
                arena, ops, store1, env1, s1, v01, acc_var, item_var, body_id, parent_id, call_fuel,
            ),
            eval_fold_items(
                arena, ops, store2, env2, s2, v02, acc_var, item_var, body_id, parent_id, call_fuel,
            ),
        ),
    decreases call_fuel, parent_id, 0nat, s1.len(),
{
    if s1.len() == 0 {
        cover_via_id(g, seeds, init_n, out_node, v01, v02);
    } else {
        let p1 = s1.drop_last();
        let p2 = s2.drop_last();
        assert forall|q: Seq<Segment>| #[trigger] diff_at(CoreVal::List(p1), CoreVal::List(p2), q)
            implies diff_at(CoreVal::List(s1), CoreVal::List(s2), q) by {
            diff_at_implies_neq(CoreVal::List(p1), CoreVal::List(p2), q);
            if q.len() > 0 && q[0] == Segment::Each {
                let i = choose|i: int| 0 <= i < p1.len() && diff_at(p1[i], p2[i], q.drop_first());
                assert(s1[i] == p1[i] && s2[i] == p2[i]);
            } else {
                if p1 =~= p2 {
                    assert(false);
                }
                let i = choose|i: int| 0 <= i < p1.len() && p1[i] != p2[i];
                assert(s1[i] == p1[i] && s2[i] == p2[i]);
                assert(s1 != s2);
            }
        }
        assert(node_covered(g, seeds, items_n, CoreVal::List(p1), CoreVal::List(p2)));
        sound_fold_loop(
            arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, items_n, init_n, elem_n,
            body_n, out_node, p1, p2, v01, v02, acc_var, item_var, body_id, parent_id, call_fuel,
        );
        let prev1 = eval_fold_items(
            arena, ops, store1, env1, p1, v01, acc_var, item_var, body_id, parent_id, call_fuel,
        );
        let prev2 = eval_fold_items(
            arena, ops, store2, env2, p2, v02, acc_var, item_var, body_id, parent_id, call_fuel,
        );
        let last1 = s1.last();
        let last2 = s2.last();
        assert forall|q: Seq<Segment>| #[trigger] diff_at(last1, last2, q) implies diff_at(
            CoreVal::List(s1),
            CoreVal::List(s2),
            seq![Segment::Each] + q,
        ) by {
            let full = seq![Segment::Each] + q;
            assert(full[0] == Segment::Each);
            assert(full.drop_first() =~= q);
            let idx = s1.len() - 1;
            assert(s1[idx] == last1 && s2[idx] == last2);
        }
        cover_via_select(
            g,
            seeds,
            items_n,
            elem_n,
            Segment::Each,
            CoreVal::List(s1),
            CoreVal::List(s2),
            last1,
            last2,
        );
        lower_expr_sound(
            arena,
            g,
            seeds,
            ops,
            store1,
            store2,
            env_nodes.insert(acc_var, out_node).insert(item_var, elem_n),
            env1.insert(acc_var, prev1).insert(item_var, last1),
            env2.insert(acc_var, prev2).insert(item_var, last2),
            body_id as int,
            call_fuel,
            body_n,
        );
        let next1 = eval_sem(
            arena,
            ops,
            store1,
            env1.insert(acc_var, prev1).insert(item_var, last1),
            body_id as int,
            call_fuel,
        );
        let next2 = eval_sem(
            arena,
            ops,
            store2,
            env2.insert(acc_var, prev2).insert(item_var, last2),
            body_id as int,
            call_fuel,
        );
        cover_via_id(g, seeds, body_n, out_node, next1, next2);
    }
}

// --- Combined FL-01 Soundness Theorem ---

pub proof fn lower_expr_sound(
    arena: &ExprArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    store1: Map<int, CoreVal>,
    store2: Map<int, CoreVal>,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    expr_id: int,
    call_fuel: nat,
    out_node: int,
)
    requires
        expr_lowered(arena, g, env_nodes, expr_id, call_fuel, out_node),
        stores_covered(g, seeds, store1, store2),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        node_covered(
            g,
            seeds,
            out_node,
            eval_sem(arena, ops, store1, env1, expr_id, call_fuel),
            eval_sem(arena, ops, store2, env2, expr_id, call_fuel),
        ),
    decreases call_fuel, expr_id, 2nat, 0nat,
{
    let v1 = eval_sem(arena, ops, store1, env1, expr_id, call_fuel);
    let v2 = eval_sem(arena, ops, store2, env2, expr_id, call_fuel);
    match arena.exprs@[expr_id] {
        CoreExpr::Literal(_) => {
            assert forall|p: Seq<Segment>| #[trigger] diff_at(v1, v2, p) implies false by {
                diff_at_implies_neq(v1, v2, p);
            }
        }
        CoreExpr::Source(place_id) => {
            assert(node_covered(
                g,
                seeds,
                place_id as int,
                store_get(store1, place_id as int),
                store_get(store2, place_id as int),
            ));
        }
        CoreExpr::Local(var_id) => {
            assert(env_nodes.dom().contains(var_id));
            assert(node_covered(
                g,
                seeds,
                env_nodes[var_id],
                env_get(env1, var_id),
                env_get(env2, var_id),
            ));
        }
        CoreExpr::Binary {
            op,
            left: l,
            right: r,
        } => {
            let (ln, rn) = choose|ln: int, rn: int|
                expr_lowered(arena, g, env_nodes, l as int, call_fuel, ln)
                    && expr_lowered(arena, g, env_nodes, r as int, call_fuel, rn)
                    && edge_in_graph(g, ln, out_node, seq![Step::Flatten])
                    && edge_in_graph(g, rn, out_node, seq![Step::Flatten]);
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, l as int, call_fuel, ln,
            );
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, r as int, call_fuel, rn,
            );
            sound_binary(
                g,
                seeds,
                ops,
                op,
                ln,
                rn,
                out_node,
                eval_sem(arena, ops, store1, env1, l as int, call_fuel),
                eval_sem(arena, ops, store2, env2, l as int, call_fuel),
                eval_sem(arena, ops, store1, env1, r as int, call_fuel),
                eval_sem(arena, ops, store2, env2, r as int, call_fuel),
            );
        }
        CoreExpr::Unary { op: _, operand: a } => {
            let an = choose|an: int|
                expr_lowered(arena, g, env_nodes, a as int, call_fuel, an)
                    && edge_in_graph(g, an, out_node, seq![Step::Flatten]);
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, a as int, call_fuel, an,
            );
            sound_unary(
                g,
                seeds,
                an,
                out_node,
                eval_sem(arena, ops, store1, env1, a as int, call_fuel),
                eval_sem(arena, ops, store2, env2, a as int, call_fuel),
                v1,
                v2,
            );
        }
        CoreExpr::Length(a) => {
            let an = choose|an: int|
                expr_lowered(arena, g, env_nodes, a as int, call_fuel, an)
                    && edge_in_graph(g, an, out_node, seq![Step::Flatten]);
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, a as int, call_fuel, an,
            );
            sound_unary(
                g,
                seeds,
                an,
                out_node,
                eval_sem(arena, ops, store1, env1, a as int, call_fuel),
                eval_sem(arena, ops, store2, env2, a as int, call_fuel),
                v1,
                v2,
            );
        }
        CoreExpr::If(cond, yes, no) => {
            let (cn, yn, nn) = choose|cn: int, yn: int, nn: int|
                expr_lowered(arena, g, env_nodes, cond as int, call_fuel, cn)
                    && expr_lowered(arena, g, env_nodes, yes as int, call_fuel, yn)
                    && expr_lowered(arena, g, env_nodes, no as int, call_fuel, nn)
                    && edge_in_graph(g, cn, out_node, seq![Step::Control])
                    && edge_in_graph(g, yn, out_node, Seq::empty())
                    && edge_in_graph(g, nn, out_node, Seq::empty());
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, cond as int,
                call_fuel, cn,
            );
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, yes as int, call_fuel,
                yn,
            );
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, no as int, call_fuel,
                nn,
            );
            sound_if(
                g,
                seeds,
                cn,
                yn,
                nn,
                out_node,
                eval_sem(arena, ops, store1, env1, cond as int, call_fuel),
                eval_sem(arena, ops, store2, env2, cond as int, call_fuel),
                eval_sem(arena, ops, store1, env1, yes as int, call_fuel),
                eval_sem(arena, ops, store2, env2, yes as int, call_fuel),
                eval_sem(arena, ops, store1, env1, no as int, call_fuel),
                eval_sem(arena, ops, store2, env2, no as int, call_fuel),
            );
        }
        CoreExpr::Field(base, field_id) => {
            let bn = choose|bn: int|
                expr_lowered(arena, g, env_nodes, base as int, call_fuel, bn)
                    && #[trigger] edge_in_graph(
                        g,
                        bn,
                        out_node,
                        seq![Step::Select(Segment::Field(field_id))],
                    );
            lower_expr_sound(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, base as int,
                call_fuel, bn,
            );
            sound_field(
                g,
                seeds,
                bn,
                out_node,
                field_id,
                eval_sem(arena, ops, store1, env1, base as int, call_fuel),
                eval_sem(arena, ops, store2, env2, base as int, call_fuel),
            );
        }
        CoreExpr::Record(fields) => {
            sound_record(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, fields@,
                call_fuel, out_node,
            );
        }
        CoreExpr::List(items) => {
            sound_list(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, items@,
                call_fuel, out_node,
            );
        }
        CoreExpr::Call { op, args } => {
            sound_call(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, op, args@,
                call_fuel, out_node,
            );
        }
        CoreExpr::Match {
            scrutinee,
            variant_id,
            payload_var,
            arm_body,
            fallback_body,
        } => {
            sound_match(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, scrutinee,
                variant_id, payload_var, arm_body, fallback_body, call_fuel, out_node,
            );
        }
        CoreExpr::Let { bindings, body } => {
            sound_let(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, bindings,
                body, call_fuel, out_node,
            );
        }
        CoreExpr::UserCall { fn_id, args } => {
            sound_user_call(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, fn_id, args,
                call_fuel, out_node,
            );
        }
        CoreExpr::Fold {
            items,
            init,
            acc_var,
            item_var,
            body,
        } => {
            sound_fold(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, items, init,
                acc_var, item_var, body, call_fuel, out_node,
            );
        }
        CoreExpr::Transform {
            items,
            item_var,
            body,
        } => {
            sound_transform(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, items,
                item_var, body, call_fuel, out_node,
            );
        }
        CoreExpr::PairTransform {
            items,
            other,
            a_var,
            b_var,
            body,
        } => {
            sound_pair_transform(
                arena, g, seeds, ops, store1, store2, env_nodes, env1, env2, expr_id, items, other,
                a_var, b_var, body, call_fuel, out_node,
            );
        }
    }
}

} // verus!
