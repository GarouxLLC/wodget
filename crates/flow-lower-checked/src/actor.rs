//! `FL-02`: Actor state, derived value, action statement, and shared-store
//! lowering soundness.
//!
//! Defines `CoreStmt` / `StmtArena`, executable `lower_stmt` and `lower_derived`
//! with sticky overflow, fail-closed ungranted tracking, field-provenance wraps,
//! `Lost` routing, and two-pass awaiting `For` loop lowering (matching
//! `src/flow_contract/lower.rs:2082-2108`), plus all `FL-02` soundness proofs.
use crate::expr::*;
use crate::model::*;
use vstd::prelude::*;

verus! {

#[derive(Debug, PartialEq, Eq)]
pub enum CoreStmt {
    Seq(Vec<usize>),
    Set {
        state_node: usize,
        expr: usize,
        field_path: Vec<usize>,
    },
    Update {
        state_node: usize,
        expr: usize,
        field_path: Vec<usize>,
    },
    Derived {
        derived_node: usize,
        expr: usize,
    },
    If {
        cond: usize,
        yes: usize,
        no: usize,
    },
    Match {
        scrutinee: usize,
        variant_id: usize,
        payload_var: usize,
        body: usize,
        fallback: usize,
    },
    For {
        items_expr: usize,
        item_var: usize,
        awaiting: bool,
        body: usize,
    },
    Await {
        cap_id: usize,
        op_request_node: usize,
        op_port_node: usize,
        arg_expr: usize,
        granted: bool,
    },
    InvokeStoreWrite {
        cap_id: usize,
        req_node: usize,
        store_node: usize,
        arg_expr: usize,
        field_path: Vec<usize>,
        granted: bool,
    },
    InvokeStoreUpdate {
        cap_id: usize,
        req_node: usize,
        store_node: usize,
        cur_expr: usize,
        val_expr: usize,
        field_path: Vec<usize>,
        granted: bool,
    },
    Invalidate {
        cap_id: usize,
        op_port_node: usize,
        target_req_node: usize,
        granted: bool,
    },
    UnknownWrite {
        expr: usize,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct StmtArena {
    pub exprs: ExprArena,
    pub stmts: Vec<CoreStmt>,
}

// --- Field-wrap and PC helpers ---

pub open spec fn field_wraps_spec(field_path: Seq<usize>) -> Seq<Step>
    decreases field_path.len(),
{
    if field_path.len() == 0 {
        Seq::empty()
    } else {
        field_wraps_spec(field_path.drop_first()).push(Step::Wrap(Segment::Field(field_path[0])))
    }
}

pub open spec fn control_field_wraps_spec(field_path: Seq<usize>) -> Seq<Step> {
    seq![Step::Control] + field_wraps_spec(field_path)
}

pub open spec fn pc_set(pc: Seq<usize>) -> Set<int> {
    pc.map(|_i: int, n: usize| n as int).to_set()
}

pub proof fn pc_set_contains_index(pc: Seq<usize>, i: int)
    requires
        0 <= i < pc.len(),
    ensures
        pc_set(pc).contains(pc[i] as int),
{
    let mapped = pc.map(|_k: int, n: usize| n as int);
    assert(mapped[i] == pc[i] as int);
}

pub proof fn pc_set_member_has_index(pc: Seq<usize>, node: int)
    requires
        pc_set(pc).contains(node),
    ensures
        exists|i: int| 0 <= i < pc.len() && #[trigger] pc[i] as int == node,
{
    let mapped = pc.map(|_k: int, n: usize| n as int);
    let i = choose|i: int| 0 <= i < mapped.len() && mapped[i] == node;
    assert(pc[i] as int == node);
}

pub proof fn pc_set_push(pc: Seq<usize>, node: usize)
    ensures
        pc_set(pc.push(node)) =~= pc_set(pc).insert(node as int),
{
    assert forall|x: int| pc_set(pc.push(node)).contains(x) <==> pc_set(pc).insert(node as int).contains(x) by {
        if pc_set(pc.push(node)).contains(x) {
            pc_set_member_has_index(pc.push(node), x);
            let i = choose|i: int| 0 <= i < pc.push(node).len() && #[trigger] pc.push(node)[i] as int == x;
            if i < pc.len() {
                assert(pc[i] == pc.push(node)[i]);
                pc_set_contains_index(pc, i);
            }
        }
        if pc_set(pc).insert(node as int).contains(x) {
            if x == node as int {
                let last = pc.len() as int;
                assert(pc.push(node)[last] == node);
                pc_set_contains_index(pc.push(node), last);
            } else {
                pc_set_member_has_index(pc, x);
                let i = choose|i: int| 0 <= i < pc.len() && #[trigger] pc[i] as int == x;
                assert(pc.push(node)[i] == pc[i]);
                pc_set_contains_index(pc.push(node), i);
            }
        }
    }
}

pub fn copy_usize_vec(input: &Vec<usize>) -> (out: Vec<usize>)
    ensures
        out@ == input@,
{
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len()
        invariant
            i <= input.len(),
            out@ == input@.take(i as int),
        decreases input.len() - i,
    {
        out.push(input[i]);
        proof {
            assert(out@ =~= input@.take(i as int + 1));
        }
        i += 1;
    }
    proof {
        assert(input@.take(input.len() as int) =~= input@);
    }
    out
}

pub fn push_pc_unique(pc: &mut Vec<usize>, node: usize)
    ensures
        pc_set(final(pc)@) =~= pc_set(old(pc)@).insert(node as int),
{
    let mut i = 0;
    while i < pc.len()
        invariant
            i <= pc.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] pc@[j] != node,
        decreases pc.len() - i,
    {
        if pc[i] == node {
            proof {
                pc_set_contains_index(pc@, i as int);
                assert(pc_set(pc@).insert(node as int) =~= pc_set(pc@));
            }
            return;
        }
        i += 1;
    }
    let ghost prev = pc@;
    pc.push(node);
    proof {
        pc_set_push(prev, node);
    }
}

pub fn join_pc_unique(dst: &mut Vec<usize>, src: &Vec<usize>)
    ensures
        pc_set(final(dst)@) =~= pc_set(old(dst)@).union(pc_set(src@)),
{
    let mut i = 0;
    proof {
        assert(src@.take(0) =~= Seq::<usize>::empty());
        assert(pc_set(src@.take(0)) =~= Set::<int>::empty());
    }
    while i < src.len()
        invariant
            i <= src.len(),
            pc_set(dst@) =~= pc_set(old(dst)@).union(pc_set(src@.take(i as int))),
        decreases src.len() - i,
    {
        let ghost prev_prefix = src@.take(i as int);
        push_pc_unique(dst, src[i]);
        proof {
            assert(src@.take(i as int + 1) =~= prev_prefix.push(src@[i as int]));
            pc_set_push(prev_prefix, src@[i as int]);
            assert(pc_set(dst@) =~= pc_set(old(dst)@).union(pc_set(src@.take(i as int + 1))));
        }
        i += 1;
    }
    proof {
        assert(src@.take(src.len() as int) =~= src@);
    }
}

pub fn build_field_wraps(field_path: &Vec<usize>) -> (steps: Vec<Step>)
    ensures
        steps@ == field_wraps_spec(field_path@),
{
    let mut steps: Vec<Step> = Vec::new();
    let mut i = field_path.len();
    proof {
        assert(field_path@.skip(field_path.len() as int) =~= Seq::<usize>::empty());
    }
    while i > 0
        invariant
            i <= field_path.len(),
            steps@ == field_wraps_spec(field_path@.skip(i as int)),
        decreases i,
    {
        i -= 1;
        let fid = field_path[i];
        let ghost tail = field_path@.skip(i as int + 1);
        let ghost slice = field_path@.skip(i as int);
        steps.push(Step::Wrap(Segment::Field(fid)));
        proof {
            assert(slice.len() > 0);
            assert(slice[0] == fid);
            assert(slice.drop_first() =~= tail);
        }
    }
    proof {
        assert(field_path@.skip(0) =~= field_path@);
    }
    steps
}

pub fn build_control_field_wraps(field_path: &Vec<usize>) -> (steps: Vec<Step>)
    ensures
        steps@ == control_field_wraps_spec(field_path@),
{
    let mut steps: Vec<Step> = Vec::new();
    steps.push(Step::Control);
    let wraps = build_field_wraps(field_path);
    let mut i = 0;
    while i < wraps.len()
        invariant
            i <= wraps.len(),
            wraps@ == field_wraps_spec(field_path@),
            steps@ =~= seq![Step::Control] + wraps@.take(i as int),
        decreases wraps.len() - i,
    {
        steps.push(wraps[i]);
        proof {
            assert(wraps@.take(i as int + 1) =~= wraps@.take(i as int).push(wraps@[i as int]));
            assert(steps@ =~= seq![Step::Control] + wraps@.take(i as int + 1));
        }
        i += 1;
    }
    proof {
        assert(wraps@.take(wraps.len() as int) =~= wraps@);
    }
    steps
}

pub fn emit_pc_edges(
    builder: &mut LowerBuilder,
    pc: &Vec<usize>,
    target: usize,
    field_path: &Vec<usize>,
)
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        ungranted_extends(old(builder).ungranted@, final(builder).ungranted@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> forall|p: int|
            #[trigger] pc_set(pc@).contains(p) ==> edge_in_graph(
                final(builder)@,
                p,
                target as int,
                control_field_wraps_spec(field_path@),
            ),
{
    let mut i = 0;
    while i < pc.len()
        invariant
            i <= pc.len(),
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            builder.ungranted@ == old(builder).ungranted@,
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> edge_in_graph(
                    builder@,
                    (#[trigger] pc@[j]) as int,
                    target as int,
                    control_field_wraps_spec(field_path@),
                ),
        decreases pc.len() - i,
    {
        let ghost g_before = builder@;
        let steps = build_control_field_wraps(field_path);
        builder.emit_edge(pc[i], target, steps);
        proof {
            if !builder.overflow {
                assert forall|j: int| 0 <= j < i + 1 implies edge_in_graph(
                    builder@,
                    (#[trigger] pc@[j]) as int,
                    target as int,
                    control_field_wraps_spec(field_path@),
                ) by {
                    if j < i {
                        graph_extend_preserves_edge(
                            g_before,
                            builder@,
                            pc@[j] as int,
                            target as int,
                            control_field_wraps_spec(field_path@),
                        );
                    }
                }
            }
        }
        i += 1;
    }
    proof {
        if !builder.overflow {
            assert forall|p: int| #[trigger] pc_set(pc@).contains(p) implies edge_in_graph(
                builder@,
                p,
                target as int,
                control_field_wraps_spec(field_path@),
            ) by {
                pc_set_member_has_index(pc@, p);
                let j = choose|j: int| 0 <= j < pc@.len() && #[trigger] pc@[j] as int == p;
                assert(pc@[j] as int == p);
            }
        }
    }
}

// --- Static awaits, write targets, and declarative `stmt_lowered` ---

pub open spec fn ungranted_set(u: Seq<usize>) -> Set<usize> {
    u.to_set()
}

pub proof fn ungranted_extends_subset(u1: Seq<usize>, u2: Seq<usize>)
    requires
        ungranted_extends(u1, u2),
    ensures
        ungranted_set(u1).subset_of(ungranted_set(u2)),
{
    assert forall|x: usize| #[trigger] ungranted_set(u1).contains(x) implies ungranted_set(
        u2,
    ).contains(x) by {
        let i = choose|i: int| 0 <= i < u1.len() && u1[i] == x;
        assert(u2[i] == u1[i]);
    }
}

pub proof fn ungranted_set_contains_last(u: Seq<usize>)
    requires
        u.len() > 0,
    ensures
        ungranted_set(u).contains(u.last()),
{
    let last_idx = u.len() - 1;
    assert(u[last_idx] == u.last());
}

pub open spec fn stmt_ungranted_caps(arena: &StmtArena, stmt_id: int) -> Set<usize>
    decreases stmt_id,
{
    if stmt_id < 0 || stmt_id >= arena.stmts@.len() {
        Set::empty()
    } else {
        match arena.stmts@[stmt_id] {
            CoreStmt::Seq(stmts) => seq_ungranted_caps(arena, stmts@, stmt_id),
            CoreStmt::If { yes, no, .. } => {
                let sy = if (yes as int) < stmt_id {
                    stmt_ungranted_caps(arena, yes as int)
                } else {
                    Set::empty()
                };
                let sn = if (no as int) < stmt_id {
                    stmt_ungranted_caps(arena, no as int)
                } else {
                    Set::empty()
                };
                sy.union(sn)
            }
            CoreStmt::Match { body, fallback, .. } => {
                let sb = if (body as int) < stmt_id {
                    stmt_ungranted_caps(arena, body as int)
                } else {
                    Set::empty()
                };
                let sf = if (fallback as int) < stmt_id {
                    stmt_ungranted_caps(arena, fallback as int)
                } else {
                    Set::empty()
                };
                sb.union(sf)
            }
            CoreStmt::For { body, .. } => {
                if (body as int) < stmt_id {
                    stmt_ungranted_caps(arena, body as int)
                } else {
                    Set::empty()
                }
            }
            CoreStmt::Await { cap_id, granted, .. }
            | CoreStmt::InvokeStoreWrite { cap_id, granted, .. }
            | CoreStmt::InvokeStoreUpdate { cap_id, granted, .. }
            | CoreStmt::Invalidate { cap_id, granted, .. } => {
                if !granted {
                    Set::empty().insert(cap_id)
                } else {
                    Set::empty()
                }
            }
            CoreStmt::Set { .. }
            | CoreStmt::Update { .. }
            | CoreStmt::Derived { .. }
            | CoreStmt::UnknownWrite { .. } => Set::empty(),
        }
    }
}

pub open spec fn seq_ungranted_caps(
    arena: &StmtArena,
    stmts: Seq<usize>,
    parent_id: int,
) -> Set<usize>
    decreases parent_id, stmts.len(),
{
    if stmts.len() == 0 {
        Set::empty()
    } else {
        let prev = seq_ungranted_caps(arena, stmts.drop_last(), parent_id);
        let last = stmts.last();
        if (last as int) < parent_id {
            prev.union(stmt_ungranted_caps(arena, last as int))
        } else {
            prev
        }
    }
}

pub open spec fn stmt_static_awaits(arena: &StmtArena, stmt_id: int) -> Set<int>
    decreases stmt_id,
{
    if stmt_id < 0 || stmt_id >= arena.stmts@.len() {
        Set::empty()
    } else {
        match arena.stmts@[stmt_id] {
            CoreStmt::Seq(stmts) => seq_static_awaits(arena, stmts@, stmt_id),
            CoreStmt::If { yes, no, .. } => {
                let sy = if (yes as int) < stmt_id {
                    stmt_static_awaits(arena, yes as int)
                } else {
                    Set::empty()
                };
                let sn = if (no as int) < stmt_id {
                    stmt_static_awaits(arena, no as int)
                } else {
                    Set::empty()
                };
                sy.union(sn)
            }
            CoreStmt::Match { body, fallback, .. } => {
                let sb = if (body as int) < stmt_id {
                    stmt_static_awaits(arena, body as int)
                } else {
                    Set::empty()
                };
                let sf = if (fallback as int) < stmt_id {
                    stmt_static_awaits(arena, fallback as int)
                } else {
                    Set::empty()
                };
                sb.union(sf)
            }
            CoreStmt::For { body, .. } => {
                if (body as int) < stmt_id {
                    stmt_static_awaits(arena, body as int)
                } else {
                    Set::empty()
                }
            }
            CoreStmt::Await { op_port_node, .. } => Set::empty().insert(op_port_node as int),
            CoreStmt::Invalidate { op_port_node, .. } => Set::empty().insert(op_port_node as int),
            CoreStmt::Set { .. }
            | CoreStmt::Update { .. }
            | CoreStmt::Derived { .. }
            | CoreStmt::InvokeStoreWrite { .. }
            | CoreStmt::InvokeStoreUpdate { .. }
            | CoreStmt::UnknownWrite { .. } => Set::empty(),
        }
    }
}

pub open spec fn seq_static_awaits(arena: &StmtArena, stmts: Seq<usize>, parent_id: int) -> Set<int>
    decreases parent_id, stmts.len(),
{
    if stmts.len() == 0 {
        Set::empty()
    } else {
        let prev = seq_static_awaits(arena, stmts.drop_last(), parent_id);
        let last = stmts.last();
        if (last as int) < parent_id {
            prev.union(stmt_static_awaits(arena, last as int))
        } else {
            prev
        }
    }
}

pub open spec fn stmt_write_targets(
    arena: &StmtArena,
    lost_node: int,
    stmt_id: int,
) -> Set<(int, Seq<usize>)>
    decreases stmt_id,
{
    if stmt_id < 0 || stmt_id >= arena.stmts@.len() {
        Set::empty()
    } else {
        match arena.stmts@[stmt_id] {
            CoreStmt::Seq(stmts) => seq_write_targets(arena, lost_node, stmts@, stmt_id),
            CoreStmt::Set {
                state_node,
                field_path,
                ..
            } => Set::empty().insert((state_node as int, field_path@)),
            CoreStmt::Update {
                state_node,
                field_path,
                ..
            } => Set::empty().insert((state_node as int, field_path@)),
            CoreStmt::Derived { derived_node, .. } => {
                Set::empty().insert((derived_node as int, Seq::empty()))
            }
            CoreStmt::If { yes, no, .. } => {
                let sy = if (yes as int) < stmt_id {
                    stmt_write_targets(arena, lost_node, yes as int)
                } else {
                    Set::empty()
                };
                let sn = if (no as int) < stmt_id {
                    stmt_write_targets(arena, lost_node, no as int)
                } else {
                    Set::empty()
                };
                sy.union(sn)
            }
            CoreStmt::Match { body, fallback, .. } => {
                let sb = if (body as int) < stmt_id {
                    stmt_write_targets(arena, lost_node, body as int)
                } else {
                    Set::empty()
                };
                let sf = if (fallback as int) < stmt_id {
                    stmt_write_targets(arena, lost_node, fallback as int)
                } else {
                    Set::empty()
                };
                sb.union(sf)
            }
            CoreStmt::For { body, .. } => {
                if (body as int) < stmt_id {
                    stmt_write_targets(arena, lost_node, body as int)
                } else {
                    Set::empty()
                }
            }
            CoreStmt::Await { op_request_node, .. } => {
                Set::empty().insert((op_request_node as int, Seq::empty()))
            }
            CoreStmt::InvokeStoreWrite {
                req_node,
                store_node,
                field_path,
                ..
            } => Set::empty()
                .insert((req_node as int, Seq::empty()))
                .insert((store_node as int, field_path@)),
            CoreStmt::InvokeStoreUpdate {
                req_node,
                store_node,
                field_path,
                ..
            } => Set::empty()
                .insert((req_node as int, Seq::empty()))
                .insert((store_node as int, field_path@)),
            CoreStmt::Invalidate {
                target_req_node, ..
            } => Set::empty().insert((target_req_node as int, Seq::empty())),
            CoreStmt::UnknownWrite { .. } => Set::empty().insert((lost_node, Seq::empty())),
        }
    }
}

pub open spec fn seq_write_targets(
    arena: &StmtArena,
    lost_node: int,
    stmts: Seq<usize>,
    parent_id: int,
) -> Set<(int, Seq<usize>)>
    decreases parent_id, stmts.len(),
{
    if stmts.len() == 0 {
        Set::empty()
    } else {
        let prev = seq_write_targets(arena, lost_node, stmts.drop_last(), parent_id);
        let last = stmts.last();
        if (last as int) < parent_id {
            prev.union(stmt_write_targets(arena, lost_node, last as int))
        } else {
            prev
        }
    }
}

pub open spec fn pc_edges_present(
    g: GraphView,
    pc: Set<int>,
    target: int,
    field_path: Seq<usize>,
) -> bool {
    forall|p: int|
        #[trigger] pc.contains(p) ==> edge_in_graph(
            g,
            p,
            target,
            control_field_wraps_spec(field_path),
        )
}

pub open spec fn stmt_lowered(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
) -> bool
    decreases stmt_id,
{
    0 <= stmt_id < arena.stmts@.len() && 0 <= lost_node < g.0 && entry_pc.subset_of(exit_pc)
        && match arena.stmts@[stmt_id] {
        CoreStmt::Seq(stmts) => exists|pcs: Seq<Set<int>>|
            pcs.len() == stmts@.len() + 1
                && #[trigger] pcs[0] == entry_pc
                && pcs.last() == exit_pc
                && forall|i: int|
                    0 <= i < stmts@.len() ==> {
                        let sid = #[trigger] stmts@[i];
                        (sid as int) < stmt_id && stmt_lowered(
                            arena,
                            g,
                            env_nodes,
                            pcs[i],
                            pcs[i + 1],
                            lost_node,
                            sid as int,
                            call_fuel,
                        )
                    },
        CoreStmt::Set {
            state_node,
            expr,
            field_path,
        } => (state_node as int) < g.0 && exit_pc == entry_pc && pc_edges_present(
            g,
            entry_pc,
            state_node as int,
            field_path@,
        ) && exists|vn: int|
            expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                && #[trigger] edge_in_graph(
                    g,
                    vn,
                    state_node as int,
                    field_wraps_spec(field_path@),
                ),
        CoreStmt::Update {
            state_node,
            expr,
            field_path,
        } => (state_node as int) < g.0 && exit_pc == entry_pc && pc_edges_present(
            g,
            entry_pc,
            state_node as int,
            field_path@,
        ) && edge_in_graph(g, state_node as int, state_node as int, seq![Step::Flatten])
            && exists|vn: int|
                expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(
                        g,
                        vn,
                        state_node as int,
                        field_wraps_spec(field_path@),
                    ),
        CoreStmt::Derived { derived_node, expr } => (derived_node as int) < g.0
            && exit_pc == entry_pc && pc_edges_present(
            g,
            entry_pc,
            derived_node as int,
            Seq::empty(),
        ) && exists|vn: int|
            expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                && #[trigger] edge_in_graph(g, vn, derived_node as int, Seq::empty()),
        CoreStmt::If { cond, yes, no } => (yes as int) < stmt_id && (no as int) < stmt_id
            && exists|cn: int, y_exit: Set<int>, n_exit: Set<int>|
                expr_lowered(&arena.exprs, g, env_nodes, cond as int, call_fuel, cn)
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes,
                        #[trigger] entry_pc.insert(cn),
                        y_exit,
                        lost_node,
                        yes as int,
                        call_fuel,
                    )
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes,
                        entry_pc.insert(cn),
                        n_exit,
                        lost_node,
                        no as int,
                        call_fuel,
                    )
                    && #[trigger] y_exit.subset_of(exit_pc)
                    && #[trigger] n_exit.subset_of(exit_pc),
        CoreStmt::Match {
            scrutinee,
            variant_id,
            payload_var,
            body,
            fallback,
        } => (body as int) < stmt_id && (fallback as int) < stmt_id && exists|
            sn: int,
            pn: int,
            a_exit: Set<int>,
            f_exit: Set<int>,
        |
            0 <= pn < g.0
                && expr_lowered(&arena.exprs, g, env_nodes, scrutinee as int, call_fuel, sn)
                && #[trigger] edge_in_graph(
                    g,
                    sn,
                    pn,
                    seq![Step::Select(Segment::Variant(variant_id))],
                )
                && stmt_lowered(
                    arena,
                    g,
                    env_nodes.insert(payload_var, pn),
                    entry_pc.insert(sn),
                    a_exit,
                    lost_node,
                    body as int,
                    call_fuel,
                )
                && stmt_lowered(
                    arena,
                    g,
                    env_nodes,
                    entry_pc.insert(sn),
                    f_exit,
                    lost_node,
                    fallback as int,
                    call_fuel,
                )
                && #[trigger] a_exit.subset_of(exit_pc)
                && #[trigger] f_exit.subset_of(exit_pc),
        CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        } => (body as int) < stmt_id && exists|items_n: int, elem_n: int, pass1_pc: Set<int>|
            0 <= elem_n < g.0
                && expr_lowered(&arena.exprs, g, env_nodes, items_expr as int, call_fuel, items_n)
                && #[trigger] edge_in_graph(
                    g,
                    items_n,
                    elem_n,
                    seq![Step::Select(Segment::Each)],
                )
                && #[trigger] pass1_pc.subset_of(exit_pc)
                && stmt_lowered(
                    arena,
                    g,
                    env_nodes.insert(item_var, elem_n),
                    entry_pc.insert(items_n),
                    pass1_pc,
                    lost_node,
                    body as int,
                    call_fuel,
                )
                && (if awaiting || !stmt_static_awaits(arena, body as int).is_empty() {
                    stmt_lowered(
                        arena,
                        g,
                        env_nodes.insert(item_var, elem_n),
                        pass1_pc,
                        exit_pc,
                        lost_node,
                        body as int,
                        call_fuel,
                    )
                } else {
                    exit_pc == pass1_pc || stmt_lowered(
                        arena,
                        g,
                        env_nodes.insert(item_var, elem_n),
                        pass1_pc,
                        exit_pc,
                        lost_node,
                        body as int,
                        call_fuel,
                    )
                }),
        CoreStmt::Await {
            op_request_node,
            op_port_node,
            arg_expr,
            ..
        } => (op_request_node as int) < g.0 && (op_port_node as int) < g.0
            && exit_pc == entry_pc.insert(op_port_node as int) && pc_edges_present(
            g,
            entry_pc,
            op_request_node as int,
            Seq::empty(),
        ) && exists|an: int|
            expr_lowered(&arena.exprs, g, env_nodes, arg_expr as int, call_fuel, an)
                && #[trigger] edge_in_graph(g, an, op_request_node as int, Seq::empty()),
        CoreStmt::InvokeStoreWrite {
            req_node,
            store_node,
            arg_expr,
            field_path,
            ..
        } => (req_node as int) < g.0 && (store_node as int) < g.0 && exit_pc == entry_pc
            && pc_edges_present(g, entry_pc, req_node as int, Seq::empty())
            && pc_edges_present(g, entry_pc, store_node as int, field_path@)
            && edge_in_graph(g, req_node as int, store_node as int, field_wraps_spec(field_path@))
            && exists|an: int|
                expr_lowered(&arena.exprs, g, env_nodes, arg_expr as int, call_fuel, an)
                    && #[trigger] edge_in_graph(g, an, req_node as int, Seq::empty()),
        CoreStmt::InvokeStoreUpdate {
            req_node,
            store_node,
            cur_expr,
            val_expr,
            field_path,
            ..
        } => (req_node as int) < g.0 && (store_node as int) < g.0 && exit_pc == entry_pc
            && pc_edges_present(g, entry_pc, req_node as int, Seq::empty())
            && pc_edges_present(g, entry_pc, store_node as int, field_path@)
            && edge_in_graph(g, req_node as int, store_node as int, field_wraps_spec(field_path@))
            && exists|cn: int, vn: int|
                expr_lowered(&arena.exprs, g, env_nodes, cur_expr as int, call_fuel, cn)
                    && expr_lowered(&arena.exprs, g, env_nodes, val_expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g, cn, req_node as int, seq![Step::Flatten])
                    && #[trigger] edge_in_graph(g, vn, req_node as int, Seq::empty()),
        CoreStmt::Invalidate {
            op_port_node,
            target_req_node,
            ..
        } => (op_port_node as int) < g.0 && (target_req_node as int) < g.0
            && exit_pc == entry_pc.insert(op_port_node as int)
            && edge_in_graph(g, op_port_node as int, target_req_node as int, seq![Step::Control])
            && pc_edges_present(g, entry_pc, target_req_node as int, Seq::empty()),
        CoreStmt::UnknownWrite { expr } => exit_pc == entry_pc && pc_edges_present(
            g,
            entry_pc,
            lost_node,
            Seq::empty(),
        ) && exists|vn: int|
            expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                && #[trigger] edge_in_graph(g, vn, lost_node, Seq::empty()),
    }
}

pub proof fn pc_edges_present_mono(
    g1: GraphView,
    g2: GraphView,
    pc: Set<int>,
    target: int,
    field_path: Seq<usize>,
)
    requires
        graph_extends(g1, g2),
        pc_edges_present(g1, pc, target, field_path),
    ensures
        pc_edges_present(g2, pc, target, field_path),
{
    assert forall|p: int| #[trigger] pc.contains(p) implies edge_in_graph(
        g2,
        p,
        target,
        control_field_wraps_spec(field_path),
    ) by {
        graph_extend_preserves_edge(
            g1,
            g2,
            p,
            target,
            control_field_wraps_spec(field_path),
        );
    }
}

pub proof fn stmt_lowered_mono(
    arena: &StmtArena,
    g1: GraphView,
    g2: GraphView,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
)
    requires
        graph_extends(g1, g2),
        stmt_lowered(arena, g1, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
    ensures
        stmt_lowered(arena, g2, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
    decreases stmt_id,
{
    match arena.stmts@[stmt_id] {
        CoreStmt::Seq(stmts) => {
            let pcs = choose|pcs: Seq<Set<int>>|
                pcs.len() == stmts@.len() + 1
                    && #[trigger] pcs[0] == entry_pc
                    && pcs.last() == exit_pc
                    && forall|i: int|
                        0 <= i < stmts@.len() ==> {
                            let sid = #[trigger] stmts@[i];
                            (sid as int) < stmt_id && stmt_lowered(
                                arena,
                                g1,
                                env_nodes,
                                pcs[i],
                                pcs[i + 1],
                                lost_node,
                                sid as int,
                                call_fuel,
                            )
                        };
            assert forall|i: int| 0 <= i < stmts@.len() implies {
                let sid = #[trigger] stmts@[i];
                (sid as int) < stmt_id && stmt_lowered(
                    arena,
                    g2,
                    env_nodes,
                    pcs[i],
                    pcs[i + 1],
                    lost_node,
                    sid as int,
                    call_fuel,
                )
            } by {
                let sid = stmts@[i];
                stmt_lowered_mono(
                    arena,
                    g1,
                    g2,
                    env_nodes,
                    pcs[i],
                    pcs[i + 1],
                    lost_node,
                    sid as int,
                    call_fuel,
                );
            }
            assert(pcs[0] == entry_pc);
        }
        CoreStmt::Set {
            state_node,
            expr,
            field_path,
        } => {
            pc_edges_present_mono(g1, g2, entry_pc, state_node as int, field_path@);
            let vn = choose|vn: int|
                expr_lowered(&arena.exprs, g1, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(
                        g1,
                        vn,
                        state_node as int,
                        field_wraps_spec(field_path@),
                    );
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, expr as int, call_fuel, vn);
            graph_extend_preserves_edge(
                g1,
                g2,
                vn,
                state_node as int,
                field_wraps_spec(field_path@),
            );
        }
        CoreStmt::Update {
            state_node,
            expr,
            field_path,
        } => {
            pc_edges_present_mono(g1, g2, entry_pc, state_node as int, field_path@);
            graph_extend_preserves_edge(
                g1,
                g2,
                state_node as int,
                state_node as int,
                seq![Step::Flatten],
            );
            let vn = choose|vn: int|
                expr_lowered(&arena.exprs, g1, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(
                        g1,
                        vn,
                        state_node as int,
                        field_wraps_spec(field_path@),
                    );
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, expr as int, call_fuel, vn);
            graph_extend_preserves_edge(
                g1,
                g2,
                vn,
                state_node as int,
                field_wraps_spec(field_path@),
            );
        }
        CoreStmt::Derived { derived_node, expr } => {
            pc_edges_present_mono(g1, g2, entry_pc, derived_node as int, Seq::empty());
            let vn = choose|vn: int|
                expr_lowered(&arena.exprs, g1, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g1, vn, derived_node as int, Seq::empty());
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, expr as int, call_fuel, vn);
            graph_extend_preserves_edge(g1, g2, vn, derived_node as int, Seq::empty());
        }
        CoreStmt::If { cond, yes, no } => {
            let (cn, y_exit, n_exit) = choose|cn: int, y_exit: Set<int>, n_exit: Set<int>|
                expr_lowered(&arena.exprs, g1, env_nodes, cond as int, call_fuel, cn)
                    && stmt_lowered(
                        arena,
                        g1,
                        env_nodes,
                        #[trigger] entry_pc.insert(cn),
                        y_exit,
                        lost_node,
                        yes as int,
                        call_fuel,
                    )
                    && stmt_lowered(
                        arena,
                        g1,
                        env_nodes,
                        entry_pc.insert(cn),
                        n_exit,
                        lost_node,
                        no as int,
                        call_fuel,
                    )
                    && #[trigger] y_exit.subset_of(exit_pc)
                    && #[trigger] n_exit.subset_of(exit_pc);
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, cond as int, call_fuel, cn);
            stmt_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes,
                entry_pc.insert(cn),
                y_exit,
                lost_node,
                yes as int,
                call_fuel,
            );
            stmt_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes,
                entry_pc.insert(cn),
                n_exit,
                lost_node,
                no as int,
                call_fuel,
            );
        }
        CoreStmt::Match {
            scrutinee,
            variant_id,
            payload_var,
            body,
            fallback,
        } => {
            let (sn, pn, a_exit, f_exit) =
                choose|sn: int, pn: int, a_exit: Set<int>, f_exit: Set<int>|
                    0 <= pn < g1.0
                        && expr_lowered(&arena.exprs, g1, env_nodes, scrutinee as int, call_fuel, sn)
                        && #[trigger] edge_in_graph(
                            g1,
                            sn,
                            pn,
                            seq![Step::Select(Segment::Variant(variant_id))],
                        )
                        && stmt_lowered(
                            arena,
                            g1,
                            env_nodes.insert(payload_var, pn),
                            entry_pc.insert(sn),
                            a_exit,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                        && stmt_lowered(
                            arena,
                            g1,
                            env_nodes,
                            entry_pc.insert(sn),
                            f_exit,
                            lost_node,
                            fallback as int,
                            call_fuel,
                        )
                        && #[trigger] a_exit.subset_of(exit_pc)
                        && #[trigger] f_exit.subset_of(exit_pc);
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, scrutinee as int, call_fuel, sn);
            graph_extend_preserves_edge(
                g1,
                g2,
                sn,
                pn,
                seq![Step::Select(Segment::Variant(variant_id))],
            );
            stmt_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes.insert(payload_var, pn),
                entry_pc.insert(sn),
                a_exit,
                lost_node,
                body as int,
                call_fuel,
            );
            stmt_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes,
                entry_pc.insert(sn),
                f_exit,
                lost_node,
                fallback as int,
                call_fuel,
            );
        }
        CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        } => {
            let (items_n, elem_n, pass1_pc) = choose|items_n: int, elem_n: int, pass1_pc: Set<int>|
                0 <= elem_n < g1.0
                    && expr_lowered(&arena.exprs, g1, env_nodes, items_expr as int, call_fuel, items_n)
                    && #[trigger] edge_in_graph(
                        g1,
                        items_n,
                        elem_n,
                        seq![Step::Select(Segment::Each)],
                    )
                    && #[trigger] pass1_pc.subset_of(exit_pc)
                    && stmt_lowered(
                        arena,
                        g1,
                        env_nodes.insert(item_var, elem_n),
                        entry_pc.insert(items_n),
                        pass1_pc,
                        lost_node,
                        body as int,
                        call_fuel,
                    )
                    && (if awaiting || !stmt_static_awaits(arena, body as int).is_empty() {
                        stmt_lowered(
                            arena,
                            g1,
                            env_nodes.insert(item_var, elem_n),
                            pass1_pc,
                            exit_pc,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                    } else {
                        exit_pc == pass1_pc || stmt_lowered(
                            arena,
                            g1,
                            env_nodes.insert(item_var, elem_n),
                            pass1_pc,
                            exit_pc,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                    });
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, items_expr as int, call_fuel, items_n);
            graph_extend_preserves_edge(
                g1,
                g2,
                items_n,
                elem_n,
                seq![Step::Select(Segment::Each)],
            );
            stmt_lowered_mono(
                arena,
                g1,
                g2,
                env_nodes.insert(item_var, elem_n),
                entry_pc.insert(items_n),
                pass1_pc,
                lost_node,
                body as int,
                call_fuel,
            );
            if awaiting || !stmt_static_awaits(arena, body as int).is_empty() || exit_pc != pass1_pc {
                stmt_lowered_mono(
                    arena,
                    g1,
                    g2,
                    env_nodes.insert(item_var, elem_n),
                    pass1_pc,
                    exit_pc,
                    lost_node,
                    body as int,
                    call_fuel,
                );
            }
        }
        CoreStmt::Await {
            op_request_node,
            arg_expr,
            ..
        } => {
            pc_edges_present_mono(g1, g2, entry_pc, op_request_node as int, Seq::empty());
            let an = choose|an: int|
                expr_lowered(&arena.exprs, g1, env_nodes, arg_expr as int, call_fuel, an)
                    && #[trigger] edge_in_graph(g1, an, op_request_node as int, Seq::empty());
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, arg_expr as int, call_fuel, an);
            graph_extend_preserves_edge(g1, g2, an, op_request_node as int, Seq::empty());
        }
        CoreStmt::InvokeStoreWrite {
            req_node,
            store_node,
            arg_expr,
            field_path,
            ..
        } => {
            pc_edges_present_mono(g1, g2, entry_pc, req_node as int, Seq::empty());
            pc_edges_present_mono(g1, g2, entry_pc, store_node as int, field_path@);
            graph_extend_preserves_edge(
                g1,
                g2,
                req_node as int,
                store_node as int,
                field_wraps_spec(field_path@),
            );
            let an = choose|an: int|
                expr_lowered(&arena.exprs, g1, env_nodes, arg_expr as int, call_fuel, an)
                    && #[trigger] edge_in_graph(g1, an, req_node as int, Seq::empty());
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, arg_expr as int, call_fuel, an);
            graph_extend_preserves_edge(g1, g2, an, req_node as int, Seq::empty());
        }
        CoreStmt::InvokeStoreUpdate {
            req_node,
            store_node,
            cur_expr,
            val_expr,
            field_path,
            ..
        } => {
            pc_edges_present_mono(g1, g2, entry_pc, req_node as int, Seq::empty());
            pc_edges_present_mono(g1, g2, entry_pc, store_node as int, field_path@);
            graph_extend_preserves_edge(
                g1,
                g2,
                req_node as int,
                store_node as int,
                field_wraps_spec(field_path@),
            );
            let (cn, vn) = choose|cn: int, vn: int|
                expr_lowered(&arena.exprs, g1, env_nodes, cur_expr as int, call_fuel, cn)
                    && expr_lowered(&arena.exprs, g1, env_nodes, val_expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g1, cn, req_node as int, seq![Step::Flatten])
                    && #[trigger] edge_in_graph(g1, vn, req_node as int, Seq::empty());
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, cur_expr as int, call_fuel, cn);
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, val_expr as int, call_fuel, vn);
            graph_extend_preserves_edge(g1, g2, cn, req_node as int, seq![Step::Flatten]);
            graph_extend_preserves_edge(g1, g2, vn, req_node as int, Seq::empty());
        }
        CoreStmt::Invalidate {
            op_port_node,
            target_req_node,
            ..
        } => {
            graph_extend_preserves_edge(
                g1,
                g2,
                op_port_node as int,
                target_req_node as int,
                seq![Step::Control],
            );
            pc_edges_present_mono(g1, g2, entry_pc, target_req_node as int, Seq::empty());
        }
        CoreStmt::UnknownWrite { expr } => {
            pc_edges_present_mono(g1, g2, entry_pc, lost_node, Seq::empty());
            let vn = choose|vn: int|
                expr_lowered(&arena.exprs, g1, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g1, vn, lost_node, Seq::empty());
            expr_lowered_mono(&arena.exprs, g1, g2, env_nodes, expr as int, call_fuel, vn);
            graph_extend_preserves_edge(g1, g2, vn, lost_node, Seq::empty());
        }
    }
}

// --- Executable `lower_derived` and `lower_stmt` ---

pub fn lower_derived(
    arena: &ExprArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    pc: &Vec<usize>,
    derived_node: usize,
    expr_id: usize,
    call_fuel: usize,
)
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        ungranted_extends(old(builder).ungranted@, final(builder).ungranted@),
        final(builder).ungranted@ == old(builder).ungranted@,
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        !final(builder).overflow ==> (derived_node < final(builder).nodes && pc_edges_present(
            final(builder)@,
            pc_set(pc@),
            derived_node as int,
            Seq::empty(),
        ) && exists|vn: int|
            expr_lowered(arena, final(builder)@, env_map(env@), expr_id as int, call_fuel as nat, vn)
                && #[trigger] edge_in_graph(final(builder)@, vn, derived_node as int, Seq::empty())),
{
    if builder.overflow || derived_node >= builder.nodes {
        builder.overflow = true;
        return;
    }
    let vn = lower_expr(arena, builder, env, expr_id, call_fuel);
    let ghost g_v = builder@;
    builder.emit_edge(vn, derived_node, Vec::new());
    let ghost g_e = builder@;
    let empty_path: Vec<usize> = Vec::new();
    emit_pc_edges(builder, pc, derived_node, &empty_path);
    proof {
        if !builder.overflow {
            graph_extends_trans(g_v, g_e, builder@);
            expr_lowered_mono(
                arena,
                g_v,
                builder@,
                env_map(env@),
                expr_id as int,
                call_fuel as nat,
                vn as int,
            );
            graph_extend_preserves_edge(g_e, builder@, vn as int, derived_node as int, Seq::empty());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_seq(
    arena: &StmtArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    pc: &mut Vec<usize>,
    lost_node: usize,
    stmt_id: usize,
    stmts: &Vec<usize>,
    call_fuel: usize,
) -> (awaited: bool)
    requires
        stmt_id < arena.stmts.len(),
        arena.stmts@[stmt_id as int] == CoreStmt::Seq(*stmts),
        lost_node < old(builder).nodes,
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        ungranted_extends(old(builder).ungranted@, final(builder).ungranted@),
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        pc_set(old(pc)@).subset_of(pc_set(final(pc)@)),
        !final(builder).overflow ==> stmt_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            pc_set(old(pc)@),
            pc_set(final(pc)@),
            lost_node as int,
            stmt_id as int,
            call_fuel as nat,
        ),
        !final(builder).overflow ==> stmt_ungranted_caps(arena, stmt_id as int).subset_of(
            ungranted_set(final(builder).ungranted@),
        ),
        !final(builder).overflow && !stmt_static_awaits(arena, stmt_id as int).is_empty()
            ==> awaited,
    decreases stmt_id, 0nat,
{
    let mut any_awaited = false;
    let ghost mut pcs: Seq<Set<int>> = seq![pc_set(pc@)];
    let mut i = 0;
    proof {
        assert(stmts@.take(0) =~= Seq::<usize>::empty());
    }
    while i < stmts.len()
        invariant
            i <= stmts.len(),
            stmt_id < arena.stmts.len(),
            arena.stmts@[stmt_id as int] == CoreStmt::Seq(*stmts),
            lost_node < builder.nodes,
            old(builder).overflow ==> builder.overflow,
            builder.edge_limit == old(builder).edge_limit,
            graph_extends(old(builder)@, builder@),
            ungranted_extends(old(builder).ungranted@, builder.ungranted@),
            builder_well_formed(*old(builder)) ==> builder_well_formed(*builder),
            pc_set(old(pc)@).subset_of(pc_set(pc@)),
            pcs.len() == i + 1,
            pcs[0] == pc_set(old(pc)@),
            pcs.last() == pc_set(pc@),
            !builder.overflow ==> seq_ungranted_caps(
                arena,
                stmts@.take(i as int),
                stmt_id as int,
            ).subset_of(ungranted_set(builder.ungranted@)),
            !builder.overflow && !seq_static_awaits(
                arena,
                stmts@.take(i as int),
                stmt_id as int,
            ).is_empty() ==> any_awaited,
            !builder.overflow ==> forall|j: int|
                0 <= j < i ==> {
                    let sid = #[trigger] stmts@[j];
                    (sid as int) < stmt_id && stmt_lowered(
                        arena,
                        builder@,
                        env_map(env@),
                        pcs[j],
                        pcs[j + 1],
                        lost_node as int,
                        sid as int,
                        call_fuel as nat,
                    )
                },
        decreases stmts.len() - i,
    {
        let sid = stmts[i];
        if sid >= stmt_id {
            builder.overflow = true;
            return any_awaited;
        }
        let ghost overflow_before = builder.overflow;
        let ghost g_before = builder@;
        let ghost u_before = builder.ungranted@;
        let ghost pc_before = pc_set(pc@);
        let child_awaited = lower_stmt(arena, builder, env, pc, lost_node, sid, call_fuel);
        if child_awaited {
            any_awaited = true;
        }
        proof {
            ungranted_extends_trans(old(builder).ungranted@, u_before, builder.ungranted@);
            let old_pcs = pcs;
            pcs = pcs.push(pc_set(pc@));
            assert(pcs[0] == old_pcs[0]);
            assert(pcs.last() == pc_set(pc@));
            if !builder.overflow {
                assert(!overflow_before);
                let prefix = stmts@.take(i as int);
                let next_prefix = stmts@.take(i as int + 1);
                assert(next_prefix.drop_last() =~= prefix);
                assert(next_prefix.last() == sid);
                ungranted_extends_subset(u_before, builder.ungranted@);
                if !seq_static_awaits(arena, next_prefix, stmt_id as int).is_empty() {
                    let x = seq_static_awaits(arena, next_prefix, stmt_id as int).choose();
                    if seq_static_awaits(arena, prefix, stmt_id as int).contains(x) {
                        assert(!seq_static_awaits(arena, prefix, stmt_id as int).is_empty());
                        assert(any_awaited);
                    } else {
                        assert(stmt_static_awaits(arena, sid as int).contains(x));
                        assert(!stmt_static_awaits(arena, sid as int).is_empty());
                        assert(child_awaited);
                        assert(any_awaited);
                    }
                }
                assert forall|j: int| 0 <= j < i + 1 implies {
                    let s = #[trigger] stmts@[j];
                    (s as int) < stmt_id && stmt_lowered(
                        arena,
                        builder@,
                        env_map(env@),
                        pcs[j],
                        pcs[j + 1],
                        lost_node as int,
                        s as int,
                        call_fuel as nat,
                    )
                } by {
                    if j < i {
                        let s = stmts@[j];
                        assert(pcs[j] == old_pcs[j] && pcs[j + 1] == old_pcs[j + 1]);
                        stmt_lowered_mono(
                            arena,
                            g_before,
                            builder@,
                            env_map(env@),
                            old_pcs[j],
                            old_pcs[j + 1],
                            lost_node as int,
                            s as int,
                            call_fuel as nat,
                        );
                    } else {
                        assert(pcs[j] == pc_before && pcs[j + 1] == pc_set(pc@));
                    }
                }
            }
        }
        i += 1;
    }
    proof {
        if !builder.overflow {
            assert(stmts@.take(stmts.len() as int) =~= stmts@);
            assert(pcs[0] == pc_set(old(pc)@));
            assert(pcs.last() == pc_set(pc@));
        }
    }
    any_awaited
}

#[allow(clippy::too_many_arguments)]
fn lower_for(
    arena: &StmtArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    pc: &mut Vec<usize>,
    lost_node: usize,
    stmt_id: usize,
    items_expr: usize,
    item_var: usize,
    awaiting: bool,
    body: usize,
    call_fuel: usize,
) -> (awaited: bool)
    requires
        stmt_id < arena.stmts.len(),
        arena.stmts@[stmt_id as int] == (CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        }),
        lost_node < old(builder).nodes,
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        ungranted_extends(old(builder).ungranted@, final(builder).ungranted@),
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        pc_set(old(pc)@).subset_of(pc_set(final(pc)@)),
        !final(builder).overflow ==> stmt_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            pc_set(old(pc)@),
            pc_set(final(pc)@),
            lost_node as int,
            stmt_id as int,
            call_fuel as nat,
        ),
        !final(builder).overflow ==> stmt_ungranted_caps(arena, stmt_id as int).subset_of(
            ungranted_set(final(builder).ungranted@),
        ),
        !final(builder).overflow && !stmt_static_awaits(arena, stmt_id as int).is_empty()
            ==> awaited,
    decreases stmt_id, 0nat,
{
    if body >= stmt_id {
        builder.overflow = true;
        return true;
    }
    let items_n = lower_expr(&arena.exprs, builder, env, items_expr, call_fuel);
    let ghost g_items = builder@;
    let elem_n = builder.alloc_node();
    builder.emit_edge(items_n, elem_n, single_step(Step::Select(Segment::Each)));
    let ghost g_e1 = builder@;
    let mut inner_env = copy_env(env);
    inner_env.push((item_var, elem_n));
    proof {
        env_map_push(env@, item_var, elem_n);
    }
    let mut inside = copy_usize_vec(pc);
    push_pc_unique(&mut inside, items_n);
    let ghost inside_entry = pc_set(inside@);
    let ghost u_before_p1 = builder.ungranted@;
    // Pass 1: lower `body` under `entry_pc ∪ {items_n}`, collecting post-iteration `pc`.
    let body_awaited = lower_stmt(arena, builder, &inner_env, &mut inside, lost_node, body, call_fuel);
    let ghost overflow_after_p1 = builder.overflow;
    let ghost g_p1 = builder@;
    let ghost pass1_pc = pc_set(inside@);
    let ghost u_after_p1 = builder.ungranted@;
    // Pass 2: if awaiting, re-lower `body` under `pass1_pc` to close cross-iteration `pc`.
    if awaiting || body_awaited {
        let _ = lower_stmt(arena, builder, &inner_env, &mut inside, lost_node, body, call_fuel);
    }
    *pc = inside;
    proof {
        ungranted_extends_trans(old(builder).ungranted@, u_before_p1, u_after_p1);
        ungranted_extends_trans(old(builder).ungranted@, u_after_p1, builder.ungranted@);
        if !builder.overflow {
            assert(!overflow_after_p1);
            ungranted_extends_subset(u_after_p1, builder.ungranted@);
            if !stmt_static_awaits(arena, body as int).is_empty() {
                assert(body_awaited);
            }
            graph_extends_trans(g_items, g_e1, g_p1);
            graph_extends_trans(g_items, g_p1, builder@);
            graph_extends_trans(g_e1, g_p1, builder@);
            expr_lowered_mono(
                &arena.exprs,
                g_items,
                builder@,
                env_map(env@),
                items_expr as int,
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
            stmt_lowered_mono(
                arena,
                g_p1,
                builder@,
                env_map(env@).insert(item_var, elem_n as int),
                inside_entry,
                pass1_pc,
                lost_node as int,
                body as int,
                call_fuel as nat,
            );
            assert(inside_entry =~= pc_set(old(pc)@).insert(items_n as int));
            assert(pass1_pc.subset_of(pc_set(pc@)));
            assert(edge_in_graph(
                builder@,
                items_n as int,
                elem_n as int,
                seq![Step::Select(Segment::Each)],
            ));
        }
    }
    true
}

pub fn lower_stmt(
    arena: &StmtArena,
    builder: &mut LowerBuilder,
    env: &Vec<(usize, usize)>,
    pc: &mut Vec<usize>,
    lost_node: usize,
    stmt_id: usize,
    call_fuel: usize,
) -> (awaited: bool)
    ensures
        old(builder).overflow ==> final(builder).overflow,
        final(builder).edge_limit == old(builder).edge_limit,
        graph_extends(old(builder)@, final(builder)@),
        ungranted_extends(old(builder).ungranted@, final(builder).ungranted@),
        builder_well_formed(*old(builder)) ==> builder_well_formed(*final(builder)),
        pc_set(old(pc)@).subset_of(pc_set(final(pc)@)),
        !final(builder).overflow ==> stmt_lowered(
            arena,
            final(builder)@,
            env_map(env@),
            pc_set(old(pc)@),
            pc_set(final(pc)@),
            lost_node as int,
            stmt_id as int,
            call_fuel as nat,
        ),
        !final(builder).overflow ==> stmt_ungranted_caps(arena, stmt_id as int).subset_of(
            ungranted_set(final(builder).ungranted@),
        ),
        !final(builder).overflow && !stmt_static_awaits(arena, stmt_id as int).is_empty()
            ==> awaited,
    decreases stmt_id, 1nat,
{
    if builder.overflow || stmt_id >= arena.stmts.len() || lost_node >= builder.nodes {
        builder.overflow = true;
        return false;
    }
    match &arena.stmts[stmt_id] {
        CoreStmt::Seq(stmts) => {
            lower_seq(arena, builder, env, pc, lost_node, stmt_id, stmts, call_fuel)
        }
        CoreStmt::Set {
            state_node,
            expr,
            field_path,
        } => {
            if *state_node >= builder.nodes {
                builder.overflow = true;
                return false;
            }
            let vn = lower_expr(&arena.exprs, builder, env, *expr, call_fuel);
            let ghost g_v = builder@;
            let wraps = build_field_wraps(field_path);
            builder.emit_edge(vn, *state_node, wraps);
            let ghost g_e = builder@;
            emit_pc_edges(builder, pc, *state_node, field_path);
            proof {
                if !builder.overflow {
                    graph_extends_trans(g_v, g_e, builder@);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_v,
                        builder@,
                        env_map(env@),
                        *expr as int,
                        call_fuel as nat,
                        vn as int,
                    );
                    graph_extend_preserves_edge(
                        g_e,
                        builder@,
                        vn as int,
                        *state_node as int,
                        field_wraps_spec(field_path@),
                    );
                }
            }
            false
        }
        CoreStmt::Update {
            state_node,
            expr,
            field_path,
        } => {
            if *state_node >= builder.nodes {
                builder.overflow = true;
                return false;
            }
            let vn = lower_expr(&arena.exprs, builder, env, *expr, call_fuel);
            let ghost g_v = builder@;
            let wraps = build_field_wraps(field_path);
            builder.emit_edge(vn, *state_node, wraps);
            let ghost g_e1 = builder@;
            builder.emit_edge(*state_node, *state_node, single_step(Step::Flatten));
            let ghost g_e2 = builder@;
            emit_pc_edges(builder, pc, *state_node, field_path);
            proof {
                if !builder.overflow {
                    graph_extends_trans(g_v, g_e1, g_e2);
                    graph_extends_trans(g_v, g_e2, builder@);
                    graph_extends_trans(g_e1, g_e2, builder@);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_v,
                        builder@,
                        env_map(env@),
                        *expr as int,
                        call_fuel as nat,
                        vn as int,
                    );
                    graph_extend_preserves_edge(
                        g_e1,
                        builder@,
                        vn as int,
                        *state_node as int,
                        field_wraps_spec(field_path@),
                    );
                    graph_extend_preserves_edge(
                        g_e2,
                        builder@,
                        *state_node as int,
                        *state_node as int,
                        seq![Step::Flatten],
                    );
                }
            }
            false
        }
        CoreStmt::Derived { derived_node, expr } => {
            lower_derived(&arena.exprs, builder, env, pc, *derived_node, *expr, call_fuel);
            false
        }
        CoreStmt::If { cond, yes, no } => {
            if *yes >= stmt_id || *no >= stmt_id {
                builder.overflow = true;
                return false;
            }
            let cn = lower_expr(&arena.exprs, builder, env, *cond, call_fuel);
            let ghost g_c = builder@;
            let mut yes_pc = copy_usize_vec(pc);
            push_pc_unique(&mut yes_pc, cn);
            let mut no_pc = copy_usize_vec(pc);
            push_pc_unique(&mut no_pc, cn);
            let ghost branch_entry = pc_set(yes_pc@);
            let ghost u_before_y = builder.ungranted@;
            let ay = lower_stmt(arena, builder, env, &mut yes_pc, lost_node, *yes, call_fuel);
            let ghost overflow_after_y = builder.overflow;
            let ghost g_y = builder@;
            let ghost y_exit = pc_set(yes_pc@);
            let ghost u_after_y = builder.ungranted@;
            let an = lower_stmt(arena, builder, env, &mut no_pc, lost_node, *no, call_fuel);
            let ghost g_n = builder@;
            let ghost n_exit = pc_set(no_pc@);
            join_pc_unique(pc, &yes_pc);
            join_pc_unique(pc, &no_pc);
            proof {
                ungranted_extends_trans(old(builder).ungranted@, u_before_y, u_after_y);
                ungranted_extends_trans(old(builder).ungranted@, u_after_y, builder.ungranted@);
                if !builder.overflow {
                    assert(!overflow_after_y);
                    ungranted_extends_subset(u_after_y, builder.ungranted@);
                    if !stmt_static_awaits(arena, stmt_id as int).is_empty() {
                        let x = stmt_static_awaits(arena, stmt_id as int).choose();
                        if stmt_static_awaits(arena, *yes as int).contains(x) {
                            assert(!stmt_static_awaits(arena, *yes as int).is_empty());
                            assert(ay);
                        } else {
                            assert(stmt_static_awaits(arena, *no as int).contains(x));
                            assert(!stmt_static_awaits(arena, *no as int).is_empty());
                            assert(an);
                        }
                    }
                    graph_extends_trans(g_c, g_y, g_n);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_c,
                        g_n,
                        env_map(env@),
                        *cond as int,
                        call_fuel as nat,
                        cn as int,
                    );
                    stmt_lowered_mono(
                        arena,
                        g_y,
                        g_n,
                        env_map(env@),
                        branch_entry,
                        y_exit,
                        lost_node as int,
                        *yes as int,
                        call_fuel as nat,
                    );
                    assert(branch_entry =~= pc_set(old(pc)@).insert(cn as int));
                    assert(y_exit.subset_of(pc_set(pc@)));
                    assert(n_exit.subset_of(pc_set(pc@)));
                }
            }
            ay || an
        }
        CoreStmt::Match {
            scrutinee,
            variant_id,
            payload_var,
            body,
            fallback,
        } => {
            if *body >= stmt_id || *fallback >= stmt_id {
                builder.overflow = true;
                return false;
            }
            let sn = lower_expr(&arena.exprs, builder, env, *scrutinee, call_fuel);
            let ghost g_s = builder@;
            let pn = builder.alloc_node();
            builder.emit_edge(sn, pn, single_step(Step::Select(Segment::Variant(*variant_id))));
            let ghost g_p = builder@;
            let mut arm_env = copy_env(env);
            arm_env.push((*payload_var, pn));
            proof {
                env_map_push(env@, *payload_var, pn);
            }
            let mut arm_pc = copy_usize_vec(pc);
            push_pc_unique(&mut arm_pc, sn);
            let mut fb_pc = copy_usize_vec(pc);
            push_pc_unique(&mut fb_pc, sn);
            let ghost branch_entry = pc_set(arm_pc@);
            let ghost u_before_a = builder.ungranted@;
            let aa = lower_stmt(arena, builder, &arm_env, &mut arm_pc, lost_node, *body, call_fuel);
            let ghost overflow_after_a = builder.overflow;
            let ghost g_a = builder@;
            let ghost a_exit = pc_set(arm_pc@);
            let ghost u_after_a = builder.ungranted@;
            let af = lower_stmt(arena, builder, env, &mut fb_pc, lost_node, *fallback, call_fuel);
            let ghost g_f = builder@;
            let ghost f_exit = pc_set(fb_pc@);
            join_pc_unique(pc, &arm_pc);
            join_pc_unique(pc, &fb_pc);
            proof {
                ungranted_extends_trans(old(builder).ungranted@, u_before_a, u_after_a);
                ungranted_extends_trans(old(builder).ungranted@, u_after_a, builder.ungranted@);
                if !builder.overflow {
                    assert(!overflow_after_a);
                    ungranted_extends_subset(u_after_a, builder.ungranted@);
                    if !stmt_static_awaits(arena, stmt_id as int).is_empty() {
                        let x = stmt_static_awaits(arena, stmt_id as int).choose();
                        if stmt_static_awaits(arena, *body as int).contains(x) {
                            assert(!stmt_static_awaits(arena, *body as int).is_empty());
                            assert(aa);
                        } else {
                            assert(stmt_static_awaits(arena, *fallback as int).contains(x));
                            assert(!stmt_static_awaits(arena, *fallback as int).is_empty());
                            assert(af);
                        }
                    }
                    graph_extends_trans(g_s, g_p, g_a);
                    graph_extends_trans(g_s, g_a, g_f);
                    graph_extends_trans(g_p, g_a, g_f);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_s,
                        g_f,
                        env_map(env@),
                        *scrutinee as int,
                        call_fuel as nat,
                        sn as int,
                    );
                    graph_extend_preserves_edge(
                        g_p,
                        g_f,
                        sn as int,
                        pn as int,
                        seq![Step::Select(Segment::Variant(*variant_id))],
                    );
                    stmt_lowered_mono(
                        arena,
                        g_a,
                        g_f,
                        env_map(env@).insert(*payload_var, pn as int),
                        branch_entry,
                        a_exit,
                        lost_node as int,
                        *body as int,
                        call_fuel as nat,
                    );
                    assert(branch_entry =~= pc_set(old(pc)@).insert(sn as int));
                    assert(a_exit.subset_of(pc_set(pc@)));
                    assert(f_exit.subset_of(pc_set(pc@)));
                }
            }
            aa || af
        }
        CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        } => lower_for(
            arena,
            builder,
            env,
            pc,
            lost_node,
            stmt_id,
            *items_expr,
            *item_var,
            *awaiting,
            *body,
            call_fuel,
        ),
        CoreStmt::Await {
            cap_id,
            op_request_node,
            op_port_node,
            arg_expr,
            granted,
        } => {
            if !*granted {
                builder.record_ungranted(*cap_id);
            }
            if *op_request_node >= builder.nodes || *op_port_node >= builder.nodes {
                builder.overflow = true;
                return true;
            }
            let ghost u_rec = builder.ungranted@;
            let an = lower_expr(&arena.exprs, builder, env, *arg_expr, call_fuel);
            let ghost g_a = builder@;
            builder.emit_edge(an, *op_request_node, Vec::new());
            let ghost g_e = builder@;
            let empty_path: Vec<usize> = Vec::new();
            emit_pc_edges(builder, pc, *op_request_node, &empty_path);
            push_pc_unique(pc, *op_port_node);
            proof {
                if !builder.overflow {
                    if !*granted {
                        ungranted_set_contains_last(u_rec);
                        assert(builder.ungranted@ == u_rec);
                        assert(ungranted_set(builder.ungranted@).contains(*cap_id));
                    }
                    graph_extends_trans(g_a, g_e, builder@);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_a,
                        builder@,
                        env_map(env@),
                        *arg_expr as int,
                        call_fuel as nat,
                        an as int,
                    );
                    graph_extend_preserves_edge(
                        g_e,
                        builder@,
                        an as int,
                        *op_request_node as int,
                        Seq::empty(),
                    );
                }
            }
            true
        }
        CoreStmt::InvokeStoreWrite {
            cap_id,
            req_node,
            store_node,
            arg_expr,
            field_path,
            granted,
        } => {
            if !*granted {
                builder.record_ungranted(*cap_id);
            }
            if *req_node >= builder.nodes || *store_node >= builder.nodes {
                builder.overflow = true;
                return false;
            }
            let ghost u_rec = builder.ungranted@;
            let an = lower_expr(&arena.exprs, builder, env, *arg_expr, call_fuel);
            let ghost g_a = builder@;
            builder.emit_edge(an, *req_node, Vec::new());
            let ghost g_e1 = builder@;
            let wraps = build_field_wraps(field_path);
            builder.emit_edge(*req_node, *store_node, wraps);
            let ghost g_e2 = builder@;
            let empty_path: Vec<usize> = Vec::new();
            emit_pc_edges(builder, pc, *req_node, &empty_path);
            let ghost g_p1 = builder@;
            emit_pc_edges(builder, pc, *store_node, field_path);
            proof {
                if !builder.overflow {
                    if !*granted {
                        ungranted_set_contains_last(u_rec);
                        assert(builder.ungranted@ == u_rec);
                        assert(ungranted_set(builder.ungranted@).contains(*cap_id));
                    }
                    graph_extends_trans(g_a, g_e1, g_e2);
                    graph_extends_trans(g_a, g_e2, g_p1);
                    graph_extends_trans(g_a, g_p1, builder@);
                    graph_extends_trans(g_e1, g_e2, g_p1);
                    graph_extends_trans(g_e1, g_p1, builder@);
                    graph_extends_trans(g_e2, g_p1, builder@);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_a,
                        builder@,
                        env_map(env@),
                        *arg_expr as int,
                        call_fuel as nat,
                        an as int,
                    );
                    graph_extend_preserves_edge(
                        g_e1,
                        builder@,
                        an as int,
                        *req_node as int,
                        Seq::empty(),
                    );
                    graph_extend_preserves_edge(
                        g_e2,
                        builder@,
                        *req_node as int,
                        *store_node as int,
                        field_wraps_spec(field_path@),
                    );
                    pc_edges_present_mono(g_p1, builder@, pc_set(pc@), *req_node as int, Seq::empty());
                }
            }
            false
        }
        CoreStmt::InvokeStoreUpdate {
            cap_id,
            req_node,
            store_node,
            cur_expr,
            val_expr,
            field_path,
            granted,
        } => {
            if !*granted {
                builder.record_ungranted(*cap_id);
            }
            if *req_node >= builder.nodes || *store_node >= builder.nodes {
                builder.overflow = true;
                return false;
            }
            let ghost u_rec = builder.ungranted@;
            let cn = lower_expr(&arena.exprs, builder, env, *cur_expr, call_fuel);
            let ghost g_c = builder@;
            let vn = lower_expr(&arena.exprs, builder, env, *val_expr, call_fuel);
            let ghost g_v = builder@;
            builder.emit_edge(cn, *req_node, single_step(Step::Flatten));
            let ghost g_e1 = builder@;
            builder.emit_edge(vn, *req_node, Vec::new());
            let ghost g_e2 = builder@;
            let wraps = build_field_wraps(field_path);
            builder.emit_edge(*req_node, *store_node, wraps);
            let ghost g_e3 = builder@;
            let empty_path: Vec<usize> = Vec::new();
            emit_pc_edges(builder, pc, *req_node, &empty_path);
            let ghost g_p1 = builder@;
            emit_pc_edges(builder, pc, *store_node, field_path);
            proof {
                if !builder.overflow {
                    if !*granted {
                        ungranted_set_contains_last(u_rec);
                        assert(builder.ungranted@ == u_rec);
                        assert(ungranted_set(builder.ungranted@).contains(*cap_id));
                    }
                    graph_extends_trans(g_c, g_v, g_e1);
                    graph_extends_trans(g_c, g_e1, g_e2);
                    graph_extends_trans(g_c, g_e2, g_e3);
                    graph_extends_trans(g_c, g_e3, g_p1);
                    graph_extends_trans(g_c, g_p1, builder@);
                    graph_extends_trans(g_v, g_e1, g_e2);
                    graph_extends_trans(g_v, g_e2, g_e3);
                    graph_extends_trans(g_v, g_e3, g_p1);
                    graph_extends_trans(g_v, g_p1, builder@);
                    graph_extends_trans(g_e1, g_e2, g_e3);
                    graph_extends_trans(g_e1, g_e3, g_p1);
                    graph_extends_trans(g_e1, g_p1, builder@);
                    graph_extends_trans(g_e2, g_e3, g_p1);
                    graph_extends_trans(g_e2, g_p1, builder@);
                    graph_extends_trans(g_e3, g_p1, builder@);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_c,
                        builder@,
                        env_map(env@),
                        *cur_expr as int,
                        call_fuel as nat,
                        cn as int,
                    );
                    expr_lowered_mono(
                        &arena.exprs,
                        g_v,
                        builder@,
                        env_map(env@),
                        *val_expr as int,
                        call_fuel as nat,
                        vn as int,
                    );
                    graph_extend_preserves_edge(
                        g_e1,
                        builder@,
                        cn as int,
                        *req_node as int,
                        seq![Step::Flatten],
                    );
                    graph_extend_preserves_edge(
                        g_e2,
                        builder@,
                        vn as int,
                        *req_node as int,
                        Seq::empty(),
                    );
                    graph_extend_preserves_edge(
                        g_e3,
                        builder@,
                        *req_node as int,
                        *store_node as int,
                        field_wraps_spec(field_path@),
                    );
                    pc_edges_present_mono(g_p1, builder@, pc_set(pc@), *req_node as int, Seq::empty());
                }
            }
            false
        }
        CoreStmt::Invalidate {
            cap_id,
            op_port_node,
            target_req_node,
            granted,
        } => {
            if !*granted {
                builder.record_ungranted(*cap_id);
            }
            if *op_port_node >= builder.nodes || *target_req_node >= builder.nodes {
                builder.overflow = true;
                return true;
            }
            let ghost u_rec = builder.ungranted@;
            builder.emit_edge(*op_port_node, *target_req_node, single_step(Step::Control));
            let ghost g_e = builder@;
            let empty_path: Vec<usize> = Vec::new();
            emit_pc_edges(builder, pc, *target_req_node, &empty_path);
            push_pc_unique(pc, *op_port_node);
            proof {
                if !builder.overflow {
                    if !*granted {
                        ungranted_set_contains_last(u_rec);
                        assert(builder.ungranted@ == u_rec);
                        assert(ungranted_set(builder.ungranted@).contains(*cap_id));
                    }
                    graph_extend_preserves_edge(
                        g_e,
                        builder@,
                        *op_port_node as int,
                        *target_req_node as int,
                        seq![Step::Control],
                    );
                }
            }
            true
        }
        CoreStmt::UnknownWrite { expr } => {
            let vn = lower_expr(&arena.exprs, builder, env, *expr, call_fuel);
            let ghost g_v = builder@;
            builder.emit_edge(vn, lost_node, Vec::new());
            let ghost g_e = builder@;
            let empty_path: Vec<usize> = Vec::new();
            emit_pc_edges(builder, pc, lost_node, &empty_path);
            proof {
                if !builder.overflow {
                    graph_extends_trans(g_v, g_e, builder@);
                    expr_lowered_mono(
                        &arena.exprs,
                        g_v,
                        builder@,
                        env_map(env@),
                        *expr as int,
                        call_fuel as nat,
                        vn as int,
                    );
                    graph_extend_preserves_edge(g_e, builder@, vn as int, lost_node as int, Seq::empty());
                }
            }
            false
        }
    }
}

// --- Proved FL-02 Theorems ---

/// FL-02 sticky overflow and monotonic ungranted records.
pub proof fn lower_stmt_overflow_and_ungranted_sticky(
    before: LowerBuilder,
    mid: LowerBuilder,
    after: LowerBuilder,
)
    requires
        before.overflow ==> mid.overflow,
        mid.overflow ==> after.overflow,
        ungranted_extends(before.ungranted@, mid.ungranted@),
        ungranted_extends(mid.ungranted@, after.ungranted@),
    ensures
        before.overflow ==> after.overflow,
        ungranted_extends(before.ungranted@, after.ungranted@),
        before.ungranted@.len() > 0 ==> after.ungranted@.len() > 0,
{
    ungranted_extends_trans(before.ungranted@, mid.ungranted@, after.ungranted@);
}

/// Every write target inside a lowered statement receives `Control + field_wraps`
/// edges from every node in `entry_pc`.
pub proof fn stmt_lowered_covers_entry_pc_to_all_writes(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
)
    requires
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
    ensures
        forall|target: int, fp: Seq<usize>|
            #[trigger] stmt_write_targets(arena, lost_node, stmt_id).contains((target, fp))
                ==> pc_edges_present(g, entry_pc, target, fp),
    decreases stmt_id, 1nat,
{
    match arena.stmts@[stmt_id] {
        CoreStmt::Seq(stmts) => {
            let pcs = choose|pcs: Seq<Set<int>>|
                pcs.len() == stmts@.len() + 1
                    && #[trigger] pcs[0] == entry_pc
                    && pcs.last() == exit_pc
                    && forall|i: int|
                        0 <= i < stmts@.len() ==> {
                            let sid = #[trigger] stmts@[i];
                            (sid as int) < stmt_id && stmt_lowered(
                                arena,
                                g,
                                env_nodes,
                                pcs[i],
                                pcs[i + 1],
                                lost_node,
                                sid as int,
                                call_fuel,
                            )
                        };
            seq_lowered_covers_entry_pc(
                arena, g, env_nodes, stmts@, pcs, lost_node, stmt_id, call_fuel,
            );
            assert forall|target: int, fp: Seq<usize>|
                #[trigger] stmt_write_targets(arena, lost_node, stmt_id).contains((target, fp))
                implies pc_edges_present(g, entry_pc, target, fp) by {
                assert(seq_write_targets(arena, lost_node, stmts@, stmt_id).contains((target, fp)));
            }
        }
        CoreStmt::Set { .. }
        | CoreStmt::Update { .. }
        | CoreStmt::Derived { .. }
        | CoreStmt::Await { .. }
        | CoreStmt::InvokeStoreWrite { .. }
        | CoreStmt::InvokeStoreUpdate { .. }
        | CoreStmt::Invalidate { .. }
        | CoreStmt::UnknownWrite { .. } => {}
        CoreStmt::If { cond, yes, no } => {
            let (cn, y_exit, n_exit) = choose|cn: int, y_exit: Set<int>, n_exit: Set<int>|
                expr_lowered(&arena.exprs, g, env_nodes, cond as int, call_fuel, cn)
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes,
                        #[trigger] entry_pc.insert(cn),
                        y_exit,
                        lost_node,
                        yes as int,
                        call_fuel,
                    )
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes,
                        entry_pc.insert(cn),
                        n_exit,
                        lost_node,
                        no as int,
                        call_fuel,
                    )
                    && #[trigger] y_exit.subset_of(exit_pc)
                    && #[trigger] n_exit.subset_of(exit_pc);
            stmt_lowered_covers_entry_pc_to_all_writes(
                arena,
                g,
                env_nodes,
                entry_pc.insert(cn),
                y_exit,
                lost_node,
                yes as int,
                call_fuel,
            );
            stmt_lowered_covers_entry_pc_to_all_writes(
                arena,
                g,
                env_nodes,
                entry_pc.insert(cn),
                n_exit,
                lost_node,
                no as int,
                call_fuel,
            );
            assert forall|target: int, fp: Seq<usize>|
                #[trigger] stmt_write_targets(arena, lost_node, stmt_id).contains((target, fp))
                implies pc_edges_present(g, entry_pc, target, fp) by {
                if stmt_write_targets(arena, lost_node, yes as int).contains((target, fp)) {
                    assert(pc_edges_present(g, entry_pc.insert(cn), target, fp));
                } else {
                    assert(stmt_write_targets(arena, lost_node, no as int).contains((target, fp)));
                    assert(pc_edges_present(g, entry_pc.insert(cn), target, fp));
                }
                assert forall|p: int| #[trigger] entry_pc.contains(p) implies edge_in_graph(
                    g,
                    p,
                    target,
                    control_field_wraps_spec(fp),
                ) by {
                    assert(entry_pc.insert(cn).contains(p));
                }
            }
        }
        CoreStmt::Match {
            scrutinee,
            variant_id,
            payload_var,
            body,
            fallback,
        } => {
            let (sn, pn, a_exit, f_exit) =
                choose|sn: int, pn: int, a_exit: Set<int>, f_exit: Set<int>|
                    0 <= pn < g.0
                        && expr_lowered(&arena.exprs, g, env_nodes, scrutinee as int, call_fuel, sn)
                        && #[trigger] edge_in_graph(
                            g,
                            sn,
                            pn,
                            seq![Step::Select(Segment::Variant(variant_id))],
                        )
                        && stmt_lowered(
                            arena,
                            g,
                            env_nodes.insert(payload_var, pn),
                            entry_pc.insert(sn),
                            a_exit,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                        && stmt_lowered(
                            arena,
                            g,
                            env_nodes,
                            entry_pc.insert(sn),
                            f_exit,
                            lost_node,
                            fallback as int,
                            call_fuel,
                        )
                        && #[trigger] a_exit.subset_of(exit_pc)
                        && #[trigger] f_exit.subset_of(exit_pc);
            stmt_lowered_covers_entry_pc_to_all_writes(
                arena,
                g,
                env_nodes.insert(payload_var, pn),
                entry_pc.insert(sn),
                a_exit,
                lost_node,
                body as int,
                call_fuel,
            );
            stmt_lowered_covers_entry_pc_to_all_writes(
                arena,
                g,
                env_nodes,
                entry_pc.insert(sn),
                f_exit,
                lost_node,
                fallback as int,
                call_fuel,
            );
            assert forall|target: int, fp: Seq<usize>|
                #[trigger] stmt_write_targets(arena, lost_node, stmt_id).contains((target, fp))
                implies pc_edges_present(g, entry_pc, target, fp) by {
                if stmt_write_targets(arena, lost_node, body as int).contains((target, fp)) {
                    assert(pc_edges_present(g, entry_pc.insert(sn), target, fp));
                } else {
                    assert(stmt_write_targets(arena, lost_node, fallback as int)
                        .contains((target, fp)));
                    assert(pc_edges_present(g, entry_pc.insert(sn), target, fp));
                }
                assert forall|p: int| #[trigger] entry_pc.contains(p) implies edge_in_graph(
                    g,
                    p,
                    target,
                    control_field_wraps_spec(fp),
                ) by {
                    assert(entry_pc.insert(sn).contains(p));
                }
            }
        }
        CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        } => {
            let (items_n, elem_n, pass1_pc) = choose|items_n: int, elem_n: int, pass1_pc: Set<int>|
                0 <= elem_n < g.0
                    && expr_lowered(&arena.exprs, g, env_nodes, items_expr as int, call_fuel, items_n)
                    && #[trigger] edge_in_graph(
                        g,
                        items_n,
                        elem_n,
                        seq![Step::Select(Segment::Each)],
                    )
                    && #[trigger] pass1_pc.subset_of(exit_pc)
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes.insert(item_var, elem_n),
                        entry_pc.insert(items_n),
                        pass1_pc,
                        lost_node,
                        body as int,
                        call_fuel,
                    )
                    && (if awaiting || !stmt_static_awaits(arena, body as int).is_empty() {
                        stmt_lowered(
                            arena,
                            g,
                            env_nodes.insert(item_var, elem_n),
                            pass1_pc,
                            exit_pc,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                    } else {
                        exit_pc == pass1_pc || stmt_lowered(
                            arena,
                            g,
                            env_nodes.insert(item_var, elem_n),
                            pass1_pc,
                            exit_pc,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                    });
            stmt_lowered_covers_entry_pc_to_all_writes(
                arena,
                g,
                env_nodes.insert(item_var, elem_n),
                entry_pc.insert(items_n),
                pass1_pc,
                lost_node,
                body as int,
                call_fuel,
            );
            assert forall|target: int, fp: Seq<usize>|
                #[trigger] stmt_write_targets(arena, lost_node, stmt_id).contains((target, fp))
                implies pc_edges_present(g, entry_pc, target, fp) by {
                assert(stmt_write_targets(arena, lost_node, body as int).contains((target, fp)));
                assert(pc_edges_present(g, entry_pc.insert(items_n), target, fp));
                assert forall|p: int| #[trigger] entry_pc.contains(p) implies edge_in_graph(
                    g,
                    p,
                    target,
                    control_field_wraps_spec(fp),
                ) by {
                    assert(entry_pc.insert(items_n).contains(p));
                }
            }
        }
    }
}

proof fn seq_lowered_covers_entry_pc(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    stmts: Seq<usize>,
    pcs: Seq<Set<int>>,
    lost_node: int,
    parent_id: int,
    call_fuel: nat,
)
    requires
        pcs.len() == stmts.len() + 1,
        forall|i: int|
            0 <= i < stmts.len() ==> {
                let sid = #[trigger] stmts[i];
                (sid as int) < parent_id && stmt_lowered(
                    arena,
                    g,
                    env_nodes,
                    pcs[i],
                    pcs[i + 1],
                    lost_node,
                    sid as int,
                    call_fuel,
                )
            },
    ensures
        pcs[0].subset_of(pcs.last()),
        forall|target: int, fp: Seq<usize>|
            #[trigger] seq_write_targets(arena, lost_node, stmts, parent_id).contains((target, fp))
                ==> pc_edges_present(g, pcs[0], target, fp),
    decreases parent_id, 0nat, stmts.len(),
{
    if stmts.len() > 0 {
        let prefix = stmts.drop_last();
        let pcs_prefix = pcs.drop_last();
        assert forall|i: int| 0 <= i < prefix.len() implies {
            let sid = #[trigger] prefix[i];
            (sid as int) < parent_id && stmt_lowered(
                arena,
                g,
                env_nodes,
                pcs_prefix[i],
                pcs_prefix[i + 1],
                lost_node,
                sid as int,
                call_fuel,
            )
        } by {
            assert(prefix[i] == stmts[i]);
            assert(pcs_prefix[i] == pcs[i]);
            assert(pcs_prefix[i + 1] == pcs[i + 1]);
        }
        seq_lowered_covers_entry_pc(
            arena, g, env_nodes, prefix, pcs_prefix, lost_node, parent_id, call_fuel,
        );
        let last_idx = stmts.len() - 1;
        let last_sid = stmts[last_idx];
        assert(pcs_prefix.last() == pcs[last_idx]);
        stmt_lowered_covers_entry_pc_to_all_writes(
            arena,
            g,
            env_nodes,
            pcs[last_idx],
            pcs[last_idx + 1],
            lost_node,
            last_sid as int,
            call_fuel,
        );
        assert forall|target: int, fp: Seq<usize>|
            #[trigger] seq_write_targets(arena, lost_node, stmts, parent_id).contains((target, fp))
            implies pc_edges_present(g, pcs[0], target, fp) by {
            if seq_write_targets(arena, lost_node, prefix, parent_id).contains((target, fp)) {
                assert(pcs_prefix[0] == pcs[0]);
            } else {
                assert(stmt_write_targets(arena, lost_node, last_sid as int).contains((target, fp)));
                assert forall|p: int| #[trigger] pcs[0].contains(p) implies edge_in_graph(
                    g,
                    p,
                    target,
                    control_field_wraps_spec(fp),
                ) by {
                    assert(pcs_prefix[0] == pcs[0]);
                    assert(pcs[last_idx].contains(p));
                }
            }
        }
    }
}

/// Every static awaited port inside a lowered statement is included in `exit_pc`.
pub proof fn stmt_lowered_collects_static_awaits(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
)
    requires
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
    ensures
        stmt_static_awaits(arena, stmt_id).subset_of(exit_pc),
    decreases stmt_id, 1nat,
{
    match arena.stmts@[stmt_id] {
        CoreStmt::Seq(stmts) => {
            let pcs = choose|pcs: Seq<Set<int>>|
                pcs.len() == stmts@.len() + 1
                    && #[trigger] pcs[0] == entry_pc
                    && pcs.last() == exit_pc
                    && forall|i: int|
                        0 <= i < stmts@.len() ==> {
                            let sid = #[trigger] stmts@[i];
                            (sid as int) < stmt_id && stmt_lowered(
                                arena,
                                g,
                                env_nodes,
                                pcs[i],
                                pcs[i + 1],
                                lost_node,
                                sid as int,
                                call_fuel,
                            )
                        };
            seq_lowered_collects_static_awaits(
                arena, g, env_nodes, stmts@, pcs, lost_node, stmt_id, call_fuel,
            );
        }
        CoreStmt::If { cond, yes, no } => {
            let (cn, y_exit, n_exit) = choose|cn: int, y_exit: Set<int>, n_exit: Set<int>|
                expr_lowered(&arena.exprs, g, env_nodes, cond as int, call_fuel, cn)
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes,
                        #[trigger] entry_pc.insert(cn),
                        y_exit,
                        lost_node,
                        yes as int,
                        call_fuel,
                    )
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes,
                        entry_pc.insert(cn),
                        n_exit,
                        lost_node,
                        no as int,
                        call_fuel,
                    )
                    && #[trigger] y_exit.subset_of(exit_pc)
                    && #[trigger] n_exit.subset_of(exit_pc);
            stmt_lowered_collects_static_awaits(
                arena,
                g,
                env_nodes,
                entry_pc.insert(cn),
                y_exit,
                lost_node,
                yes as int,
                call_fuel,
            );
            stmt_lowered_collects_static_awaits(
                arena,
                g,
                env_nodes,
                entry_pc.insert(cn),
                n_exit,
                lost_node,
                no as int,
                call_fuel,
            );
        }
        CoreStmt::Match {
            scrutinee,
            variant_id,
            payload_var,
            body,
            fallback,
        } => {
            let (sn, pn, a_exit, f_exit) =
                choose|sn: int, pn: int, a_exit: Set<int>, f_exit: Set<int>|
                    0 <= pn < g.0
                        && expr_lowered(&arena.exprs, g, env_nodes, scrutinee as int, call_fuel, sn)
                        && #[trigger] edge_in_graph(
                            g,
                            sn,
                            pn,
                            seq![Step::Select(Segment::Variant(variant_id))],
                        )
                        && stmt_lowered(
                            arena,
                            g,
                            env_nodes.insert(payload_var, pn),
                            entry_pc.insert(sn),
                            a_exit,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                        && stmt_lowered(
                            arena,
                            g,
                            env_nodes,
                            entry_pc.insert(sn),
                            f_exit,
                            lost_node,
                            fallback as int,
                            call_fuel,
                        )
                        && #[trigger] a_exit.subset_of(exit_pc)
                        && #[trigger] f_exit.subset_of(exit_pc);
            stmt_lowered_collects_static_awaits(
                arena,
                g,
                env_nodes.insert(payload_var, pn),
                entry_pc.insert(sn),
                a_exit,
                lost_node,
                body as int,
                call_fuel,
            );
            stmt_lowered_collects_static_awaits(
                arena,
                g,
                env_nodes,
                entry_pc.insert(sn),
                f_exit,
                lost_node,
                fallback as int,
                call_fuel,
            );
        }
        CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        } => {
            let (items_n, elem_n, pass1_pc) = choose|items_n: int, elem_n: int, pass1_pc: Set<int>|
                0 <= elem_n < g.0
                    && expr_lowered(&arena.exprs, g, env_nodes, items_expr as int, call_fuel, items_n)
                    && #[trigger] edge_in_graph(
                        g,
                        items_n,
                        elem_n,
                        seq![Step::Select(Segment::Each)],
                    )
                    && #[trigger] pass1_pc.subset_of(exit_pc)
                    && stmt_lowered(
                        arena,
                        g,
                        env_nodes.insert(item_var, elem_n),
                        entry_pc.insert(items_n),
                        pass1_pc,
                        lost_node,
                        body as int,
                        call_fuel,
                    )
                    && (if awaiting || !stmt_static_awaits(arena, body as int).is_empty() {
                        stmt_lowered(
                            arena,
                            g,
                            env_nodes.insert(item_var, elem_n),
                            pass1_pc,
                            exit_pc,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                    } else {
                        exit_pc == pass1_pc || stmt_lowered(
                            arena,
                            g,
                            env_nodes.insert(item_var, elem_n),
                            pass1_pc,
                            exit_pc,
                            lost_node,
                            body as int,
                            call_fuel,
                        )
                    });
            stmt_lowered_collects_static_awaits(
                arena,
                g,
                env_nodes.insert(item_var, elem_n),
                entry_pc.insert(items_n),
                pass1_pc,
                lost_node,
                body as int,
                call_fuel,
            );
            assert(pass1_pc.subset_of(exit_pc));
        }
        CoreStmt::Await { .. }
        | CoreStmt::Invalidate { .. }
        | CoreStmt::Set { .. }
        | CoreStmt::Update { .. }
        | CoreStmt::Derived { .. }
        | CoreStmt::InvokeStoreWrite { .. }
        | CoreStmt::InvokeStoreUpdate { .. }
        | CoreStmt::UnknownWrite { .. } => {}
    }
}

proof fn seq_lowered_collects_static_awaits(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    stmts: Seq<usize>,
    pcs: Seq<Set<int>>,
    lost_node: int,
    parent_id: int,
    call_fuel: nat,
)
    requires
        pcs.len() == stmts.len() + 1,
        forall|i: int|
            0 <= i < stmts.len() ==> {
                let sid = #[trigger] stmts[i];
                (sid as int) < parent_id && stmt_lowered(
                    arena,
                    g,
                    env_nodes,
                    pcs[i],
                    pcs[i + 1],
                    lost_node,
                    sid as int,
                    call_fuel,
                )
            },
    ensures
        seq_static_awaits(arena, stmts, parent_id).subset_of(pcs.last()),
    decreases parent_id, 0nat, stmts.len(),
{
    if stmts.len() > 0 {
        let prefix = stmts.drop_last();
        let pcs_prefix = pcs.drop_last();
        assert forall|i: int| 0 <= i < prefix.len() implies {
            let sid = #[trigger] prefix[i];
            (sid as int) < parent_id && stmt_lowered(
                arena,
                g,
                env_nodes,
                pcs_prefix[i],
                pcs_prefix[i + 1],
                lost_node,
                sid as int,
                call_fuel,
            )
        } by {
            assert(prefix[i] == stmts[i]);
            assert(pcs_prefix[i] == pcs[i]);
            assert(pcs_prefix[i + 1] == pcs[i + 1]);
        }
        seq_lowered_collects_static_awaits(
            arena, g, env_nodes, prefix, pcs_prefix, lost_node, parent_id, call_fuel,
        );
        let last_idx = stmts.len() - 1;
        let last_sid = stmts[last_idx];
        assert(pcs_prefix.last() == pcs[last_idx]);
        stmt_lowered_collects_static_awaits(
            arena,
            g,
            env_nodes,
            pcs[last_idx],
            pcs[last_idx + 1],
            lost_node,
            last_sid as int,
            call_fuel,
        );
        assert(pcs[last_idx].subset_of(pcs[last_idx + 1]));
    }
}

/// FL-02 theorem: every state `Set`/`Update`, `Derived` recomputation,
/// `InvokeStoreWrite`/`InvokeStoreUpdate`, and `UnknownWrite` (`Lost`) emits
/// covering value, control (`pc`), and field-provenance edges.
pub proof fn lower_stmt_preserves_state_store_and_derived_edges(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
)
    requires
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
    ensures
        forall|target: int, fp: Seq<usize>|
            #[trigger] stmt_write_targets(arena, lost_node, stmt_id).contains((target, fp))
                ==> pc_edges_present(g, entry_pc, target, fp),
        match arena.stmts@[stmt_id] {
            CoreStmt::Set {
                state_node,
                expr,
                field_path,
            } => exists|vn: int|
                expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(
                        g,
                        vn,
                        state_node as int,
                        field_wraps_spec(field_path@),
                    ),
            CoreStmt::Update {
                state_node,
                expr,
                field_path,
            } => edge_in_graph(g, state_node as int, state_node as int, seq![Step::Flatten])
                && exists|vn: int|
                    expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                        && #[trigger] edge_in_graph(
                            g,
                            vn,
                            state_node as int,
                            field_wraps_spec(field_path@),
                        ),
            CoreStmt::Derived { derived_node, expr } => exists|vn: int|
                expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g, vn, derived_node as int, Seq::empty()),
            CoreStmt::InvokeStoreWrite {
                req_node,
                store_node,
                arg_expr,
                field_path,
                ..
            } => edge_in_graph(
                g,
                req_node as int,
                store_node as int,
                field_wraps_spec(field_path@),
            ) && exists|an: int|
                expr_lowered(&arena.exprs, g, env_nodes, arg_expr as int, call_fuel, an)
                    && #[trigger] edge_in_graph(g, an, req_node as int, Seq::empty()),
            CoreStmt::InvokeStoreUpdate {
                req_node,
                store_node,
                cur_expr,
                val_expr,
                field_path,
                ..
            } => edge_in_graph(
                g,
                req_node as int,
                store_node as int,
                field_wraps_spec(field_path@),
            ) && exists|cn: int, vn: int|
                expr_lowered(&arena.exprs, g, env_nodes, cur_expr as int, call_fuel, cn)
                    && expr_lowered(&arena.exprs, g, env_nodes, val_expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g, cn, req_node as int, seq![Step::Flatten])
                    && #[trigger] edge_in_graph(g, vn, req_node as int, Seq::empty()),
            CoreStmt::UnknownWrite { expr } => exists|vn: int|
                expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
                    && #[trigger] edge_in_graph(g, vn, lost_node, Seq::empty()),
            _ => true,
        },
{
    stmt_lowered_covers_entry_pc_to_all_writes(
        arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel,
    );
}

/// FL-02 theorem: two-pass lowering of an awaiting `For` loop closes all
/// cross-iteration `pc` dependencies: every `pc` node from `entry_pc`, the loop
/// `items` node, and every awaited port produced in iteration `k` reaches every
/// write target of iteration `k + 1` via a `Step::Control + field_wraps` edge,
/// and any further iteration `k + m` adds no new cross-iteration static `pc`
/// dependency beyond pass 2.
pub proof fn awaiting_for_two_pass_closes_cross_iteration_pc(
    arena: &StmtArena,
    g: GraphView,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    items_expr: usize,
    item_var: usize,
    body: usize,
    call_fuel: nat,
)
    requires
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::For {
            items_expr,
            item_var,
            awaiting: true,
            body,
        }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
    ensures
        exists|items_n: int, pass1_pc: Set<int>|
            expr_lowered(&arena.exprs, g, env_nodes, items_expr as int, call_fuel, items_n)
                && entry_pc.insert(items_n).subset_of(pass1_pc)
                && stmt_static_awaits(arena, body as int).subset_of(pass1_pc)
                && pass1_pc.subset_of(exit_pc)
                && (forall|target: int, fp: Seq<usize>|
                    #[trigger] stmt_write_targets(arena, lost_node, body as int).contains(
                        (target, fp),
                    ) ==> pc_edges_present(
                        g,
                        entry_pc.insert(items_n).union(stmt_static_awaits(arena, body as int)),
                        target,
                        fp,
                    ))
                && (forall|target: int, fp: Seq<usize>|
                    #[trigger] stmt_write_targets(arena, lost_node, body as int).contains(
                        (target, fp),
                    ) ==> pc_edges_present(g, pass1_pc, target, fp)),
{
    let (items_n, elem_n, pass1_pc) = choose|items_n: int, elem_n: int, pass1_pc: Set<int>|
        0 <= elem_n < g.0
            && expr_lowered(&arena.exprs, g, env_nodes, items_expr as int, call_fuel, items_n)
            && #[trigger] edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)])
            && #[trigger] pass1_pc.subset_of(exit_pc)
            && stmt_lowered(
                arena,
                g,
                env_nodes.insert(item_var, elem_n),
                entry_pc.insert(items_n),
                pass1_pc,
                lost_node,
                body as int,
                call_fuel,
            )
            && stmt_lowered(
                arena,
                g,
                env_nodes.insert(item_var, elem_n),
                pass1_pc,
                exit_pc,
                lost_node,
                body as int,
                call_fuel,
            );
    stmt_lowered_collects_static_awaits(
        arena,
        g,
        env_nodes.insert(item_var, elem_n),
        entry_pc.insert(items_n),
        pass1_pc,
        lost_node,
        body as int,
        call_fuel,
    );
    stmt_lowered_covers_entry_pc_to_all_writes(
        arena,
        g,
        env_nodes.insert(item_var, elem_n),
        pass1_pc,
        exit_pc,
        lost_node,
        body as int,
        call_fuel,
    );
    let closed_pc = entry_pc.insert(items_n).union(stmt_static_awaits(arena, body as int));
    assert(closed_pc.subset_of(pass1_pc));
    assert forall|target: int, fp: Seq<usize>|
        #[trigger] stmt_write_targets(arena, lost_node, body as int).contains((target, fp))
        implies pc_edges_present(g, closed_pc, target, fp) by {
        assert forall|p: int| #[trigger] closed_pc.contains(p) implies edge_in_graph(
            g,
            p,
            target,
            control_field_wraps_spec(fp),
        ) by {
            assert(pass1_pc.contains(p));
        }
    }
    assert(expr_lowered(&arena.exprs, g, env_nodes, items_expr as int, call_fuel, items_n));
}

} // verus!
