//! `FS-01`: End-to-end flow-exclusion composition and single-actor `vm_core`
//! operational anchor.
//!
//! Combines `FL-01` (`expr`), `FL-02` (`actor`), `FL-03` (`resolve`), and
//! certificate-based graph exclusion (`certificate_excludes_reachable`) into
//! the executable exclusion checker `verify_lowered_exclusion` and the
//! end-to-end theorem `end_to_end_flow_exclusion_sound`.
#[cfg(verus_keep_ghost)]
use crate::actor::*;
use crate::expr::*;
use crate::model::*;
#[cfg(verus_keep_ghost)]
use crate::resolve::*;
use vstd::prelude::*;

verus! {

// --- Graph exclusion lemmas (`certificate_excludes_reachable`) ---

proof fn slice_preserves_derivation(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    nodes: Seq<int>,
    facts: Seq<FactView>,
    edges: Seq<int>,
    roots: Seq<int>,
    slice: Seq<bool>,
    at: int,
)
    requires
        derivation(g, seeds, source, nodes, facts, edges),
        slice_closed(g, roots, slice),
        slice[nodes.last()],
        0 <= at < nodes.len(),
    ensures
        slice[nodes[at]],
    decreases nodes.len() - at,
{
    if at < nodes.len() - 1 {
        slice_preserves_derivation(g, seeds, source, nodes, facts, edges, roots, slice, at + 1);
        assert(0 <= edges[at] < g.1.len());
        assert(g.1[edges[at]].0 == nodes[at]);
        assert(g.1[edges[at]].1 == nodes[at + 1]);
    }
}

proof fn certificate_covers_derivation(
    g: GraphView,
    seeds: Seq<SeedView>,
    source: int,
    nodes: Seq<int>,
    facts: Seq<FactView>,
    edges: Seq<int>,
    roots: Seq<int>,
    slice: Seq<bool>,
    held: Seq<Set<FactView>>,
    at: int,
)
    requires
        derivation(g, seeds, source, nodes, facts, edges),
        slice_closed(g, roots, slice),
        solution_closed(g, seeds, slice, held),
        slice[nodes.last()],
        0 <= at < nodes.len(),
    ensures
        held[nodes[at]].contains(facts[at]),
    decreases at,
{
    slice_preserves_derivation(g, seeds, source, nodes, facts, edges, roots, slice, at);
    if at == 0 {
        assert(seeds[source].0 == nodes[0]);
    } else {
        certificate_covers_derivation(
            g, seeds, source, nodes, facts, edges, roots, slice, held, at - 1,
        );
        let edge = edges[at - 1];
        assert(transfer_spec(facts[at - 1], g.1[edge].2) == Some(facts[at]));
        assert(held[g.1[edge].0].contains(facts[at - 1]));
    }
}

/// FS-01 graph exclusion theorem: a closed backward slice, a closed certificate
/// solution, and probe exclusion at `probe_node` rule out every reachable
/// derivation compatible with `probe_path`.
pub proof fn certificate_excludes_reachable(
    g: GraphView,
    seeds: Seq<SeedView>,
    roots: Seq<int>,
    slice: Seq<bool>,
    held: Seq<Set<FactView>>,
    probe_node: int,
    probe_path: Seq<Segment>,
)
    requires
        slice_closed(g, roots, slice),
        solution_closed(g, seeds, slice, held),
        0 <= probe_node < g.0,
        slice[probe_node],
        excluded_spec(held, probe_node, probe_path),
    ensures
        forall|source: int, f: FactView|
            #[trigger] reachable(g, seeds, source, probe_node, f) ==> !compatible_spec(
                f.1,
                probe_path,
            ),
{
    assert forall|source: int, f: FactView|
        #[trigger] reachable(g, seeds, source, probe_node, f) implies !compatible_spec(
        f.1,
        probe_path,
    ) by {
        let (nodes, facts, edges) = choose|nodes: Seq<int>, facts: Seq<FactView>, edges: Seq<int>|
            derivation(g, seeds, source, nodes, facts, edges)
                && nodes.last() == probe_node
                && facts.last() == f;
        certificate_covers_derivation(
            g,
            seeds,
            source,
            nodes,
            facts,
            edges,
            roots,
            slice,
            held,
            nodes.len() as int - 1,
        );
        assert(held[probe_node].contains(f));
    }
}

// --- Executable certificate & lowered-exclusion verifier ---

fn contains_fact(facts: &Vec<Fact>, target: &Fact) -> (found: bool)
    ensures
        found ==> fact_set(*facts).contains(target@),
{
    let mut i = 0;
    while i < facts.len()
        invariant
            i <= facts.len(),
        decreases facts.len() - i,
    {
        if fact_equal(&facts[i], target) {
            proof {
                indexed_fact_is_member(*facts, i as int);
            }
            return true;
        }
        i += 1;
    }
    false
}

fn check_seed_in_facts(facts: &Vec<Fact>, source: usize, seed: &Seed) -> (found: bool)
    ensures
        found ==> fact_set(*facts).contains((source as int, seed.path@, false)),
{
    let target = Fact {
        seed: source,
        path: copy_path(&seed.path),
        control: false,
    };
    contains_fact(facts, &target)
}

fn check_edge_facts(steps: &Vec<Step>, from: &Vec<Fact>, to: &Vec<Fact>) -> (closed: bool)
    ensures
        closed ==> forall|f: FactView|
            #[trigger] fact_set(*from).contains(f) && transfer_spec(f, steps@).is_some()
                ==> fact_set(*to).contains(transfer_spec(f, steps@).unwrap()),
{
    let mut i = 0;
    while i < from.len()
        invariant
            i <= from.len(),
            forall|j: int|
                0 <= j < i && transfer_spec((#[trigger] from@[j])@, steps@).is_some() ==> fact_set(
                    *to,
                ).contains(transfer_spec(from@[j]@, steps@).unwrap()),
        decreases from.len() - i,
    {
        let next = transfer(copy_fact(&from[i]), steps);
        if let Some(value) = next {
            if !contains_fact(to, &value) {
                return false;
            }
        }
        i += 1;
    }
    proof {
        assert forall|f: FactView|
            #[trigger] fact_set(*from).contains(f) && transfer_spec(f, steps@).is_some() implies
            fact_set(*to).contains(transfer_spec(f, steps@).unwrap()) by {
            member_has_index(*from, f);
            let at = choose|at: int| 0 <= at < from.len() && (#[trigger] from@[at])@ == f;
            assert(from@[at]@ == f);
        }
    }
    true
}

pub fn check_builder_slice(
    builder: &LowerBuilder,
    roots: &Vec<usize>,
    slice: &Vec<bool>,
) -> (accepted: bool)
    ensures
        accepted ==> slice_closed(builder@, roots_view(*roots), slice@),
{
    if slice.len() != builder.nodes {
        return false;
    }
    let mut r = 0;
    while r < roots.len()
        invariant
            slice.len() == builder.nodes,
            r <= roots.len(),
            forall|i: int|
                0 <= i < r ==> 0 <= #[trigger] roots@[i] < builder.nodes
                    && slice@[roots@[i] as int],
        decreases roots.len() - r,
    {
        if roots[r] >= builder.nodes || !slice[roots[r]] {
            return false;
        }
        r += 1;
    }
    let mut e = 0;
    while e < builder.edges.len()
        invariant
            slice.len() == builder.nodes,
            forall|i: int|
                0 <= i < roots.len() ==> 0 <= #[trigger] roots@[i] < builder.nodes
                    && slice@[roots@[i] as int],
            e <= builder.edges.len(),
            forall|i: int|
                0 <= i < e ==> {
                    let edge = #[trigger] builder.edges@[i];
                    edge.from < builder.nodes && edge.to < builder.nodes
                        && (slice@[edge.to as int] ==> slice@[edge.from as int])
                },
        decreases builder.edges.len() - e,
    {
        let edge = &builder.edges[e];
        if edge.from >= builder.nodes || edge.to >= builder.nodes {
            return false;
        }
        if slice[edge.to] && !slice[edge.from] {
            return false;
        }
        e += 1;
    }
    proof {
        assert forall|i: int| 0 <= i < roots_view(*roots).len() implies 0
            <= #[trigger] roots_view(*roots)[i] < builder@.0 && slice@[roots_view(*roots)[i]] by {
            assert(roots_view(*roots)[i] == roots@[i] as int);
        }
        assert forall|i: int| 0 <= i < builder@.1.len() implies {
            let edge = #[trigger] builder@.1[i];
            0 <= edge.0 < builder@.0 && 0 <= edge.1 < builder@.0 && (slice@[edge.1] ==> slice@[edge.0])
        } by {
            assert(builder@.1[i] == builder.edges@[i]@);
        }
    }
    true
}

pub fn check_builder_solution(
    builder: &LowerBuilder,
    seeds: &Vec<Seed>,
    slice: &Vec<bool>,
    held: &Vec<Vec<Fact>>,
) -> (accepted: bool)
    ensures
        accepted ==> solution_closed(builder@, seeds_view(*seeds), slice@, held_view(*held)),
{
    if slice.len() != builder.nodes || held.len() != builder.nodes {
        return false;
    }
    let mut s = 0;
    while s < seeds.len()
        invariant
            slice.len() == builder.nodes,
            held.len() == builder.nodes,
            s <= seeds.len(),
            forall|i: int|
                0 <= i < s ==> {
                    let seed = #[trigger] seeds@[i];
                    seed.node < builder.nodes && (slice@[seed.node as int] ==> fact_set(
                        held@[seed.node as int],
                    ).contains((i, seed.path@, false)))
                },
        decreases seeds.len() - s,
    {
        let seed = &seeds[s];
        if seed.node >= builder.nodes {
            return false;
        }
        if slice[seed.node] && !check_seed_in_facts(&held[seed.node], s, seed) {
            return false;
        }
        s += 1;
    }
    let mut e = 0;
    while e < builder.edges.len()
        invariant
            slice.len() == builder.nodes,
            held.len() == builder.nodes,
            forall|i: int|
                0 <= i < seeds.len() ==> {
                    let seed = #[trigger] seeds@[i];
                    seed.node < builder.nodes && (slice@[seed.node as int] ==> fact_set(
                        held@[seed.node as int],
                    ).contains((i, seed.path@, false)))
                },
            e <= builder.edges.len(),
            forall|i: int|
                0 <= i < e ==> {
                    let edge = #[trigger] builder.edges@[i];
                    edge.from < builder.nodes && edge.to < builder.nodes
                        && (slice@[edge.to as int] ==> forall|f: FactView|
                            #[trigger] fact_set(held@[edge.from as int]).contains(f)
                                && transfer_spec(f, edge.steps@).is_some() ==> fact_set(
                                held@[edge.to as int],
                            ).contains(transfer_spec(f, edge.steps@).unwrap()))
                },
        decreases builder.edges.len() - e,
    {
        let edge = &builder.edges[e];
        if edge.from >= builder.nodes || edge.to >= builder.nodes {
            return false;
        }
        if slice[edge.to] && !check_edge_facts(&edge.steps, &held[edge.from], &held[edge.to]) {
            return false;
        }
        e += 1;
    }
    proof {
        assert forall|i: int| 0 <= i < seeds_view(*seeds).len() implies {
            let seed = #[trigger] seeds_view(*seeds)[i];
            0 <= seed.0 < builder@.0 && (slice@[seed.0] ==> held_view(*held)[seed.0].contains(
                (i, seed.1, false),
            ))
        } by {
            assert(seeds_view(*seeds)[i] == seeds@[i]@);
        }
        assert forall|i: int, f: FactView|
            0 <= i < builder@.1.len()
                && 0 <= builder@.1[i].0 < builder@.0
                && 0 <= builder@.1[i].1 < builder@.0
                && slice@[builder@.1[i].1]
                && #[trigger] held_view(*held)[builder@.1[i].0].contains(f)
                && transfer_spec(f, builder@.1[i].2).is_some() implies
            held_view(*held)[builder@.1[i].1].contains(
                transfer_spec(f, builder@.1[i].2).unwrap(),
            ) by {
            assert(builder@.1[i] == builder.edges@[i]@);
        }
    }
    true
}

pub fn check_probe_excluded(
    held: &Vec<Vec<Fact>>,
    probe_node: usize,
    probe_path: &Vec<Segment>,
) -> (excluded: bool)
    ensures
        excluded ==> excluded_spec(held_view(*held), probe_node as int, probe_path@),
{
    if probe_node >= held.len() {
        return false;
    }
    let facts = &held[probe_node];
    let mut i = 0;
    while i < facts.len()
        invariant
            probe_node < held.len(),
            *facts == held@[probe_node as int],
            i <= facts.len(),
            forall|j: int|
                0 <= j < i ==> !compatible_spec((#[trigger] facts@[j]).path@, probe_path@),
        decreases facts.len() - i,
    {
        if compatible(&facts[i].path, probe_path) {
            return false;
        }
        i += 1;
    }
    proof {
        assert forall|f: FactView|
            #[trigger] held_view(*held)[probe_node as int].contains(f) implies !compatible_spec(
            f.1,
            probe_path@,
        ) by {
            member_has_index(*facts, f);
            let at = choose|at: int| 0 <= at < facts.len() && (#[trigger] facts@[at])@ == f;
            assert(facts@[at].path@ == f.1);
        }
    }
    true
}

/// FS-01 executable lowered-exclusion checker.
pub fn verify_lowered_exclusion(
    builder: &LowerBuilder,
    seeds: &Vec<Seed>,
    roots: &Vec<usize>,
    slice: &Vec<bool>,
    held: &Vec<Vec<Fact>>,
    probe_node: usize,
    probe_path: &Vec<Segment>,
) -> (excluded: bool)
    ensures
        excluded ==> !builder.overflow
            && builder.ungranted@.len() == 0
            && slice_closed(builder@, roots_view(*roots), slice@)
            && solution_closed(builder@, seeds_view(*seeds), slice@, held_view(*held))
            && probe_node < builder.nodes
            && slice@[probe_node as int]
            && excluded_spec(held_view(*held), probe_node as int, probe_path@)
            && forall|source: int, f: FactView|
                #[trigger] reachable(builder@, seeds_view(*seeds), source, probe_node as int, f)
                    ==> !compatible_spec(f.1, probe_path@),
{
    if builder.overflow || !builder.ungranted.is_empty() {
        return false;
    }
    if probe_node >= builder.nodes || slice.len() != builder.nodes || !slice[probe_node] {
        return false;
    }
    if !check_builder_slice(builder, roots, slice) {
        return false;
    }
    if !check_builder_solution(builder, seeds, slice, held) {
        return false;
    }
    if !check_probe_excluded(held, probe_node, probe_path) {
        return false;
    }
    proof {
        certificate_excludes_reachable(
            builder@,
            seeds_view(*seeds),
            roots_view(*roots),
            slice@,
            held_view(*held),
            probe_node as int,
            probe_path@,
        );
    }
    true
}

// --- Pure single-actor `vm_core` step model ---

pub struct VmState {
    pub store: Map<int, CoreVal>,
    pub trapped: bool,
}

pub open spec fn eval_vm_expr(
    arena: &ExprArena,
    ops: VmOps,
    state: VmState,
    env: Map<usize, CoreVal>,
    expr_id: int,
    call_fuel: nat,
) -> CoreVal {
    eval_sem(arena, ops, state.store, env, expr_id, call_fuel)
}

pub open spec fn update_field_path(
    old_val: CoreVal,
    field_path: Seq<usize>,
    new_val: CoreVal,
) -> CoreVal
    decreases field_path.len(),
{
    if field_path.len() == 0 {
        new_val
    } else {
        let fid = field_path[0];
        let rest = field_path.drop_first();
        match old_val {
            CoreVal::Record(m) => {
                if rest.len() == 0 {
                    CoreVal::Record(m.insert(fid, new_val))
                } else if m.dom().contains(fid) {
                    CoreVal::Record(m.insert(fid, update_field_path(m[fid], rest, new_val)))
                } else {
                    old_val
                }
            }
            _ => old_val,
        }
    }
}

pub open spec fn exec_vm_seq(
    arena: &StmtArena,
    ops: VmOps,
    state: VmState,
    env: Map<usize, CoreVal>,
    lost_node: int,
    stmts: Seq<usize>,
    parent_id: int,
    call_fuel: nat,
) -> VmState
    decreases parent_id, 0nat, stmts.len(),
{
    if stmts.len() == 0 {
        state
    } else {
        let mid = exec_vm_seq(
            arena,
            ops,
            state,
            env,
            lost_node,
            stmts.drop_last(),
            parent_id,
            call_fuel,
        );
        let last = stmts.last();
        if (last as int) < parent_id {
            exec_vm_stmt(arena, ops, mid, env, lost_node, last as int, call_fuel)
        } else {
            mid
        }
    }
}

pub open spec fn exec_vm_for_items(
    arena: &StmtArena,
    ops: VmOps,
    state: VmState,
    env: Map<usize, CoreVal>,
    lost_node: int,
    items: Seq<CoreVal>,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
) -> VmState
    decreases parent_id, 0nat, items.len(),
{
    if items.len() == 0 {
        state
    } else {
        let mid = exec_vm_for_items(
            arena,
            ops,
            state,
            env,
            lost_node,
            items.drop_last(),
            item_var,
            body_id,
            parent_id,
            call_fuel,
        );
        if (body_id as int) < parent_id {
            exec_vm_stmt(
                arena,
                ops,
                mid,
                env.insert(item_var, items.last()),
                lost_node,
                body_id as int,
                call_fuel,
            )
        } else {
            mid
        }
    }
}

pub open spec fn exec_vm_stmt(
    arena: &StmtArena,
    ops: VmOps,
    state: VmState,
    env: Map<usize, CoreVal>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
) -> VmState
    decreases stmt_id, 1nat, 0nat,
{
    if state.trapped || stmt_id < 0 || stmt_id >= arena.stmts@.len() {
        state
    } else {
        match arena.stmts@[stmt_id] {
            CoreStmt::Seq(stmts) => {
                exec_vm_seq(arena, ops, state, env, lost_node, stmts@, stmt_id, call_fuel)
            }
            CoreStmt::Set {
                state_node,
                expr,
                field_path,
            } => {
                let v = eval_vm_expr(&arena.exprs, ops, state, env, expr as int, call_fuel);
                let old_v = store_get(state.store, state_node as int);
                let next_v = update_field_path(old_v, field_path@, v);
                VmState {
                    store: state.store.insert(state_node as int, next_v),
                    trapped: false,
                }
            }
            CoreStmt::Update {
                state_node,
                expr,
                field_path,
            } => {
                let v = eval_vm_expr(&arena.exprs, ops, state, env, expr as int, call_fuel);
                let old_v = store_get(state.store, state_node as int);
                let next_v = if field_path@.len() == 0 {
                    CoreVal::Atom((ops.binop)(old_v, v))
                } else {
                    update_field_path(old_v, field_path@, v)
                };
                VmState {
                    store: state.store.insert(state_node as int, next_v),
                    trapped: false,
                }
            }
            CoreStmt::Derived { derived_node, expr } => {
                let v = eval_vm_expr(&arena.exprs, ops, state, env, expr as int, call_fuel);
                VmState {
                    store: state.store.insert(derived_node as int, v),
                    trapped: false,
                }
            }
            CoreStmt::If { cond, yes, no } => {
                if (yes as int) < stmt_id && (no as int) < stmt_id {
                    let vc = eval_vm_expr(&arena.exprs, ops, state, env, cond as int, call_fuel);
                    if is_truthy(vc) {
                        exec_vm_stmt(arena, ops, state, env, lost_node, yes as int, call_fuel)
                    } else {
                        exec_vm_stmt(arena, ops, state, env, lost_node, no as int, call_fuel)
                    }
                } else {
                    VmState {
                        store: state.store,
                        trapped: true,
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
                if (body as int) < stmt_id && (fallback as int) < stmt_id {
                    let vs = eval_vm_expr(&arena.exprs, ops, state, env, scrutinee as int, call_fuel);
                    match vs {
                        CoreVal::Variant(tag, payload) => {
                            if tag == variant_id && payload.len() == 1 {
                                exec_vm_stmt(
                                    arena,
                                    ops,
                                    state,
                                    env.insert(payload_var, payload[0]),
                                    lost_node,
                                    body as int,
                                    call_fuel,
                                )
                            } else {
                                exec_vm_stmt(
                                    arena,
                                    ops,
                                    state,
                                    env,
                                    lost_node,
                                    fallback as int,
                                    call_fuel,
                                )
                            }
                        }
                        _ => exec_vm_stmt(
                            arena,
                            ops,
                            state,
                            env,
                            lost_node,
                            fallback as int,
                            call_fuel,
                        ),
                    }
                } else {
                    VmState {
                        store: state.store,
                        trapped: true,
                    }
                }
            }
            CoreStmt::For {
                items_expr,
                item_var,
                body,
                ..
            } => {
                if (body as int) < stmt_id {
                    let vi =
                        eval_vm_expr(&arena.exprs, ops, state, env, items_expr as int, call_fuel);
                    match vi {
                        CoreVal::List(items) => exec_vm_for_items(
                            arena, ops, state, env, lost_node, items, item_var, body, stmt_id,
                            call_fuel,
                        ),
                        _ => state,
                    }
                } else {
                    VmState {
                        store: state.store,
                        trapped: true,
                    }
                }
            }
            CoreStmt::Await {
                op_request_node,
                arg_expr,
                granted,
                ..
            } => {
                if !granted {
                    VmState {
                        store: state.store,
                        trapped: true,
                    }
                } else {
                    let v = eval_vm_expr(&arena.exprs, ops, state, env, arg_expr as int, call_fuel);
                    VmState {
                        store: state.store.insert(op_request_node as int, v),
                        trapped: false,
                    }
                }
            }
            CoreStmt::InvokeStoreWrite {
                req_node,
                store_node,
                arg_expr,
                field_path,
                granted,
                ..
            } => {
                if !granted {
                    VmState {
                        store: state.store,
                        trapped: true,
                    }
                } else {
                    let v = eval_vm_expr(&arena.exprs, ops, state, env, arg_expr as int, call_fuel);
                    let s1 = state.store.insert(req_node as int, v);
                    let old_store = store_get(s1, store_node as int);
                    let next_store = update_field_path(old_store, field_path@, v);
                    VmState {
                        store: s1.insert(store_node as int, next_store),
                        trapped: false,
                    }
                }
            }
            CoreStmt::InvokeStoreUpdate {
                req_node,
                store_node,
                cur_expr,
                val_expr,
                field_path,
                granted,
                ..
            } => {
                if !granted {
                    VmState {
                        store: state.store,
                        trapped: true,
                    }
                } else {
                    let vc = eval_vm_expr(&arena.exprs, ops, state, env, cur_expr as int, call_fuel);
                    let vv = eval_vm_expr(&arena.exprs, ops, state, env, val_expr as int, call_fuel);
                    let req_v = if is_truthy(vc) {
                        vv
                    } else {
                        CoreVal::Atom((ops.unop)(vc))
                    };
                    let s1 = state.store.insert(req_node as int, req_v);
                    let old_store = store_get(s1, store_node as int);
                    let next_store = update_field_path(old_store, field_path@, req_v);
                    VmState {
                        store: s1.insert(store_node as int, next_store),
                        trapped: false,
                    }
                }
            }
            CoreStmt::Invalidate {
                op_port_node,
                target_req_node,
                granted,
                ..
            } => {
                if !granted {
                    VmState {
                        store: state.store,
                        trapped: true,
                    }
                } else {
                    let pv = store_get(state.store, op_port_node as int);
                    VmState {
                        store: state.store.insert(
                            target_req_node as int,
                            CoreVal::Atom((ops.unop)(pv)),
                        ),
                        trapped: false,
                    }
                }
            }
            CoreStmt::UnknownWrite { expr } => {
                let v = eval_vm_expr(&arena.exprs, ops, state, env, expr as int, call_fuel);
                VmState {
                    store: state.store.insert(lost_node, v),
                    trapped: false,
                }
            }
        }
    }
}

// --- Soundness lemmas connecting `exec_vm_stmt` to `stmt_lowered` ---

proof fn diff_at_symmetric(v1: CoreVal, v2: CoreVal, path: Seq<Segment>)
    ensures
        diff_at(v1, v2, path) == diff_at(v2, v1, path),
    decreases path.len(),
{
    if path.len() > 0 {
        match path[0] {
            Segment::Field(fid) => match (v1, v2) {
                (CoreVal::Record(m1), CoreVal::Record(m2)) => {
                    if m1.dom().contains(fid) && m2.dom().contains(fid) {
                        diff_at_symmetric(m1[fid], m2[fid], path.drop_first());
                    }
                }
                _ => {}
            },
            Segment::Each => match (v1, v2) {
                (CoreVal::List(s1), CoreVal::List(s2)) => {
                    if s1.len() == s2.len() {
                        assert forall|i: int| 0 <= i < s1.len() implies diff_at(
                            s1[i],
                            s2[i],
                            path.drop_first(),
                        ) == diff_at(s2[i], s1[i], path.drop_first()) by {
                            diff_at_symmetric(s1[i], s2[i], path.drop_first());
                        }
                    }
                }
                _ => {}
            },
            Segment::Variant(vid) => match (v1, v2) {
                (CoreVal::Variant(t1, p1), CoreVal::Variant(t2, p2)) => {
                    if t1 == vid && t2 == vid && p1.len() == 1 && p2.len() == 1 {
                        diff_at_symmetric(p1[0], p2[0], path.drop_first());
                    }
                }
                _ => {}
            },
        }
    }
}

proof fn diff_at_triangle(a: CoreVal, b: CoreVal, c: CoreVal, path: Seq<Segment>)
    requires
        diff_at(a, c, path),
    ensures
        diff_at(a, b, path) || diff_at(b, c, path),
    decreases path.len(),
{
    if path.len() > 0 {
        diff_at_implies_neq(a, c, path);
        match path[0] {
            Segment::Field(fid) => match (a, b, c) {
                (CoreVal::Record(ma), CoreVal::Record(mb), CoreVal::Record(mc)) => {
                    if ma.dom().contains(fid) && mb.dom().contains(fid) && mc.dom().contains(fid) {
                        diff_at_triangle(ma[fid], mb[fid], mc[fid], path.drop_first());
                    }
                }
                _ => {}
            },
            Segment::Each => match (a, b, c) {
                (CoreVal::List(sa), CoreVal::List(sb), CoreVal::List(sc)) => {
                    if sa.len() == sb.len() && sb.len() == sc.len() {
                        let i = choose|i: int|
                            0 <= i < sa.len() && diff_at(sa[i], sc[i], path.drop_first());
                        diff_at_triangle(sa[i], sb[i], sc[i], path.drop_first());
                    }
                }
                _ => {}
            },
            Segment::Variant(vid) => match (a, b, c) {
                (
                    CoreVal::Variant(ta, pa),
                    CoreVal::Variant(tb, pb),
                    CoreVal::Variant(tc, pc),
                ) => {
                    if ta == vid && tb == vid && tc == vid && pa.len() == 1 && pb.len() == 1
                        && pc.len() == 1
                    {
                        diff_at_triangle(pa[0], pb[0], pc[0], path.drop_first());
                    }
                }
                _ => {}
            },
        }
    }
}

pub open spec fn field_segs_spec(field_path: Seq<usize>) -> Seq<Segment>
    decreases field_path.len(),
{
    if field_path.len() == 0 {
        Seq::empty()
    } else {
        seq![Segment::Field(field_path[0])] + field_segs_spec(field_path.drop_first())
    }
}

proof fn field_segs_len(field_path: Seq<usize>)
    ensures
        field_segs_spec(field_path).len() == field_path.len(),
    decreases field_path.len(),
{
    if field_path.len() > 0 {
        field_segs_len(field_path.drop_first());
    }
}

proof fn exec_vm_stmt_trapped_sticky(
    arena: &StmtArena,
    ops: VmOps,
    state: VmState,
    env: Map<usize, CoreVal>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
)
    requires
        state.trapped,
    ensures
        exec_vm_stmt(arena, ops, state, env, lost_node, stmt_id, call_fuel).trapped,
{
}

proof fn field_wraps_transfer_compatible(f: FactView, field_path: Seq<usize>, q: Seq<Segment>)
    requires
        compatible_spec(field_segs_spec(field_path) + f.1, q),
    ensures
        transfer_spec(f, field_wraps_spec(field_path)).is_some(),
        compatible_spec(transfer_spec(f, field_wraps_spec(field_path)).unwrap().1, q),
    decreases field_path.len(),
{
    if field_path.len() == 0 {
        assert(field_segs_spec(field_path) + f.1 =~= f.1);
    } else {
        let fid = field_path[0];
        let rest = field_path.drop_first();
        let seg = Segment::Field(fid);
        let full = field_segs_spec(field_path) + f.1;
        assert(full =~= seq![seg] + (field_segs_spec(rest) + f.1));
        assert(full[0] == seg);
        assert(full.drop_first() =~= field_segs_spec(rest) + f.1);
        let sub_q = if q.len() > 0 && q[0] == seg {
            q.drop_first()
        } else {
            Seq::<Segment>::empty()
        };
        assert(compatible_spec(field_segs_spec(rest) + f.1, sub_q));
        field_wraps_transfer_compatible(f, rest, sub_q);
        let mid = transfer_spec(f, field_wraps_spec(rest)).unwrap();
        assert(compatible_spec(mid.1, sub_q));
        let wrapped = seq![seg] + mid.1;
        assert(wrapped[0] == seg);
        assert(wrapped.drop_first() =~= mid.1);
        assert(compatible_spec(wrapped, q));
        wrap_widening_subsumes(mid, seg, q);
        transfer_push(f, field_wraps_spec(rest), Step::Wrap(seg));
    }
}

proof fn control_field_wraps_transfer_compatible(
    f: FactView,
    field_path: Seq<usize>,
    q: Seq<Segment>,
)
    requires
        compatible_spec(field_segs_spec(field_path), q),
    ensures
        transfer_spec(f, control_field_wraps_spec(field_path)).is_some(),
        compatible_spec(transfer_spec(f, control_field_wraps_spec(field_path)).unwrap().1, q),
{
    let ctrl_f = (f.0, Seq::<Segment>::empty(), true);
    transfer_single(f, Step::Control);
    transfer_compose(f, seq![Step::Control], field_wraps_spec(field_path));
    assert(field_segs_spec(field_path) + ctrl_f.1 =~= field_segs_spec(field_path));
    field_wraps_transfer_compatible(ctrl_f, field_path, q);
}

proof fn update_field_path_single_diff_compatible(
    old_val: CoreVal,
    field_path: Seq<usize>,
    new_val: CoreVal,
    p: Seq<Segment>,
)
    requires
        diff_at(update_field_path(old_val, field_path, new_val), old_val, p),
    ensures
        compatible_spec(field_segs_spec(field_path), p),
    decreases field_path.len(),
{
    if field_path.len() > 0 {
        let fid = field_path[0];
        let rest = field_path.drop_first();
        let seg = Segment::Field(fid);
        let segs = field_segs_spec(field_path);
        field_segs_len(field_path);
        field_segs_len(rest);
        assert(segs.len() == field_path.len());
        assert(segs[0] == seg);
        assert(segs.drop_first() =~= field_segs_spec(rest));
        let updated = update_field_path(old_val, field_path, new_val);
        diff_at_implies_neq(updated, old_val, p);
        match old_val {
            CoreVal::Record(m) => {
                if p.len() > 0 {
                    match p[0] {
                        Segment::Field(other) => {
                            if other == fid {
                                if rest.len() == 0 {
                                    assert(segs.len() == 1);
                                    assert(segs.drop_first().len() == 0);
                                    assert(compatible_spec(segs.drop_first(), p.drop_first()));
                                } else {
                                    if !m.dom().contains(fid) {
                                        assert(updated == old_val);
                                        assert(false);
                                    }
                                    assert(m.dom().contains(fid));
                                    update_field_path_single_diff_compatible(
                                        m[fid],
                                        rest,
                                        new_val,
                                        p.drop_first(),
                                    );
                                }
                            } else {
                                if m.dom().contains(other) {
                                    match updated {
                                        CoreVal::Record(m2) => {
                                            assert(m2.dom().contains(other));
                                            assert(m2[other] == m[other]);
                                            diff_at_implies_neq(
                                                m2[other],
                                                m[other],
                                                p.drop_first(),
                                            );
                                        }
                                        _ => {}
                                    }
                                }
                                assert(false);
                            }
                        }
                        _ => {
                            assert(!same_kind(segs[0], p[0]));
                        }
                    }
                }
            }
            _ => {
                assert(updated == old_val);
                assert(false);
            }
        }
    }
}

proof fn cover_field_path_write_exact(
    g: GraphView,
    seeds: Seq<SeedView>,
    val_node: int,
    target: int,
    field_path: Seq<usize>,
    old1: CoreVal,
    old2: CoreVal,
    v1: CoreVal,
    v2: CoreVal,
)
    requires
        0 <= target < g.0,
        edge_in_graph(g, val_node, target, field_wraps_spec(field_path)),
        node_covered(g, seeds, target, old1, old2),
        node_covered(g, seeds, val_node, v1, v2),
    ensures
        node_covered(
            g,
            seeds,
            target,
            update_field_path(old1, field_path, v1),
            update_field_path(old2, field_path, v2),
        ),
{
    let r1 = update_field_path(old1, field_path, v1);
    let r2 = update_field_path(old2, field_path, v2);
    assert forall|p: Seq<Segment>| #[trigger] diff_at(r1, r2, p) implies exists|
        source: int,
        rf: FactView,
    |
        0 <= source < seeds.len()
            && #[trigger] reachable(g, seeds, source, target, rf)
            && compatible_spec(rf.1, p) by {
        cover_field_path_write_at_path(g, seeds, val_node, target, field_path, old1, old2, v1, v2, p);
    }
}

proof fn cover_field_path_write_at_path(
    g: GraphView,
    seeds: Seq<SeedView>,
    val_node: int,
    target: int,
    field_path: Seq<usize>,
    old1: CoreVal,
    old2: CoreVal,
    v1: CoreVal,
    v2: CoreVal,
    p: Seq<Segment>,
)
    requires
        0 <= target < g.0,
        edge_in_graph(g, val_node, target, field_wraps_spec(field_path)),
        node_covered(g, seeds, target, old1, old2),
        node_covered(g, seeds, val_node, v1, v2),
        diff_at(
            update_field_path(old1, field_path, v1),
            update_field_path(old2, field_path, v2),
            p,
        ),
    ensures
        exists|source: int, rf: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, target, rf)
                && compatible_spec(rf.1, p),
{
    update_field_path_diff_witness(old1, old2, field_path, v1, v2, p);
    field_segs_len(field_path);
    if !diff_at(old1, old2, p) {
        let sub_p = if p.len() >= field_path.len() && field_segs_spec(field_path) =~= p.take(
            field_path.len() as int,
        ) {
            p.skip(field_path.len() as int)
        } else {
            Seq::<Segment>::empty()
        };
        assert(diff_at(v1, v2, sub_p));
        let (source, f) = choose|source: int, f: FactView|
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, val_node, f)
                && compatible_spec(f.1, sub_p);
        prefix_compat_helper(field_segs_spec(field_path), f.1, p);
        field_wraps_transfer_compatible(f, field_path, p);
        let next_f = transfer_spec(f, field_wraps_spec(field_path)).unwrap();
        reachable_step(
            g,
            seeds,
            source,
            val_node,
            target,
            f,
            field_wraps_spec(field_path),
            next_f,
        );
    }
}

proof fn prefix_compat_helper(prefix: Seq<Segment>, fpath: Seq<Segment>, p: Seq<Segment>)
    requires
        compatible_spec(prefix, p),
        (p.len() >= prefix.len() && prefix =~= p.take(prefix.len() as int)) ==> compatible_spec(
            fpath,
            p.skip(prefix.len() as int),
        ),
    ensures
        compatible_spec(prefix + fpath, p),
    decreases prefix.len(),
{
    if prefix.len() == 0 {
        assert(p.take(0) =~= Seq::<Segment>::empty());
        assert(p.skip(0) =~= p);
        assert(prefix + fpath =~= fpath);
    } else {
        let head = prefix[0];
        let tail = prefix.drop_first();
        assert((prefix + fpath)[0] == head);
        assert((prefix + fpath).drop_first() =~= tail + fpath);
        if p.len() > 0 && p[0] == head {
            if p.drop_first().len() >= tail.len() && tail =~= p.drop_first().take(tail.len() as int)
            {
                assert(p.len() >= prefix.len());
                let p_take = p.take(prefix.len() as int);
                assert forall|i: int| 0 <= i < prefix.len() implies prefix[i] == p_take[i] by {
                    if i == 0 {
                        assert(prefix[0] == head);
                        assert(p_take[0] == p[0]);
                    } else {
                        assert(prefix[i] == tail[i - 1]);
                        assert(tail[i - 1] == p.drop_first().take(tail.len() as int)[i - 1]);
                        assert(p.drop_first().take(tail.len() as int)[i - 1] == p[i]);
                        assert(p_take[i] == p[i]);
                    }
                }
                assert(prefix =~= p_take);
                assert(p.skip(prefix.len() as int) =~= p.drop_first().skip(tail.len() as int));
            }
            prefix_compat_helper(tail, fpath, p.drop_first());
        }
    }
}

proof fn update_field_path_diff_witness(
    old1: CoreVal,
    old2: CoreVal,
    field_path: Seq<usize>,
    v1: CoreVal,
    v2: CoreVal,
    p: Seq<Segment>,
)
    requires
        diff_at(
            update_field_path(old1, field_path, v1),
            update_field_path(old2, field_path, v2),
            p,
        ),
    ensures
        diff_at(old1, old2, p) || (compatible_spec(field_segs_spec(field_path), p) && diff_at(
            v1,
            v2,
            if p.len() >= field_path.len() && field_segs_spec(field_path) =~= p.take(
                field_path.len() as int,
            ) {
                p.skip(field_path.len() as int)
            } else {
                Seq::<Segment>::empty()
            },
        )),
    decreases field_path.len(),
{
    if field_path.len() == 0 {
        assert(p.take(0) =~= Seq::<Segment>::empty());
        assert(p.skip(0) =~= p);
    } else {
        let fid = field_path[0];
        let rest = field_path.drop_first();
        let seg = Segment::Field(fid);
        let segs = field_segs_spec(field_path);
        field_segs_len(field_path);
        field_segs_len(rest);
        assert(segs.len() == field_path.len());
        assert(segs[0] == seg);
        assert(segs.drop_first() =~= field_segs_spec(rest));
        let r1 = update_field_path(old1, field_path, v1);
        let r2 = update_field_path(old2, field_path, v2);
        diff_at_implies_neq(r1, r2, p);
        match (old1, old2) {
            (CoreVal::Record(m1), CoreVal::Record(m2)) => {
                if rest.len() == 0 {
                    if p.len() > 0 && p[0] == seg {
                        assert(segs.len() == 1);
                        assert(segs.drop_first().len() == 0);
                        assert(compatible_spec(segs.drop_first(), p.drop_first()));
                        assert(compatible_spec(segs, p));
                        assert(p.take(1)[0] == seg);
                        assert(segs =~= p.take(1));
                        assert(p.skip(1) =~= p.drop_first());
                    } else if p.len() > 0 && match p[0] {
                        Segment::Field(_) => true,
                        _ => false,
                    } {
                        let other = match p[0] {
                            Segment::Field(f) => f,
                            _ => 0,
                        };
                        assert(other != fid);
                        assert(m1.insert(fid, v1).dom().contains(other) == m1.dom().contains(other));
                        assert(m2.insert(fid, v2).dom().contains(other) == m2.dom().contains(other));
                        if m1.dom().contains(other) && m2.dom().contains(other) {
                            assert(m1.insert(fid, v1)[other] == m1[other]);
                            assert(m2.insert(fid, v2)[other] == m2[other]);
                        }
                        assert(diff_at(old1, old2, p));
                    } else {
                        if old1 != old2 {
                            assert(diff_at(old1, old2, p));
                        } else {
                            assert(v1 != v2);
                            assert(diff_at(v1, v2, Seq::empty()));
                            if p.len() > 0 {
                                assert(!same_kind(segs[0], p[0]));
                                assert(p[0] != seg);
                            }
                            assert(compatible_spec(segs, p));
                        }
                    }
                } else if m1.dom().contains(fid) && m2.dom().contains(fid) {
                    if p.len() > 0 && p[0] == seg {
                        update_field_path_diff_witness(
                            m1[fid],
                            m2[fid],
                            rest,
                            v1,
                            v2,
                            p.drop_first(),
                        );
                        if !diff_at(old1, old2, p) {
                            assert(compatible_spec(segs, p));
                            if p.len() >= field_path.len() && segs =~= p.take(
                                field_path.len() as int,
                            ) {
                                assert(p.take(field_path.len() as int).drop_first()
                                    =~= p.drop_first().take(rest.len() as int));
                                assert(field_segs_spec(rest) =~= p.drop_first().take(
                                    rest.len() as int,
                                ));
                                assert(p.skip(field_path.len() as int) =~= p.drop_first().skip(
                                    rest.len() as int,
                                ));
                            } else {
                                if p.drop_first().len() >= rest.len()
                                    && field_segs_spec(rest) =~= p.drop_first().take(
                                        rest.len() as int,
                                    )
                                {
                                    let p_take = p.take(field_path.len() as int);
                                    assert forall|i: int| 0 <= i < field_path.len() implies
                                        segs[i] == p_take[i] by {
                                        if i == 0 {
                                            assert(segs[0] == seg);
                                            assert(p_take[0] == p[0]);
                                        } else {
                                            assert(segs[i] == field_segs_spec(rest)[i - 1]);
                                            assert(field_segs_spec(rest)[i - 1]
                                                == p.drop_first().take(rest.len() as int)[i - 1]);
                                            assert(p.drop_first().take(rest.len() as int)[i - 1]
                                                == p[i]);
                                            assert(p_take[i] == p[i]);
                                        }
                                    }
                                    assert(segs =~= p_take);
                                }
                            }
                        }
                    } else if p.len() > 0 && match p[0] {
                        Segment::Field(_) => true,
                        _ => false,
                    } {
                        let other = match p[0] {
                            Segment::Field(f) => f,
                            _ => 0,
                        };
                        assert(other != fid);
                        let u1 = update_field_path(m1[fid], rest, v1);
                        let u2 = update_field_path(m2[fid], rest, v2);
                        assert(m1.insert(fid, u1).dom().contains(other) == m1.dom().contains(other));
                        assert(m2.insert(fid, u2).dom().contains(other) == m2.dom().contains(other));
                        if m1.dom().contains(other) && m2.dom().contains(other) {
                            assert(m1.insert(fid, u1)[other] == m1[other]);
                            assert(m2.insert(fid, u2)[other] == m2[other]);
                        }
                        assert(diff_at(old1, old2, p));
                    } else {
                        if old1 != old2 {
                            assert(diff_at(old1, old2, p));
                        } else {
                            assert(m1[fid] == m2[fid]);
                            assert(update_field_path(m1[fid], rest, v1) != update_field_path(
                                m2[fid],
                                rest,
                                v2,
                            ));
                            update_field_path_diff_witness(
                                m1[fid],
                                m2[fid],
                                rest,
                                v1,
                                v2,
                                Seq::empty(),
                            );
                            assert(!diff_at(m1[fid], m2[fid], Seq::empty()));
                            if p.len() > 0 {
                                assert(!same_kind(segs[0], p[0]));
                                assert(p[0] != seg);
                            }
                            assert(compatible_spec(segs, p));
                        }
                    }
                } else {
                    if m1.dom().contains(fid) != m2.dom().contains(fid) {
                        assert(old1 != old2);
                        if p.len() > 0 && match p[0] {
                            Segment::Field(_) => true,
                            _ => false,
                        } {
                            let other = match p[0] {
                                Segment::Field(f) => f,
                                _ => 0,
                            };
                            if other != fid {
                                if m1.dom().contains(fid) {
                                    let u1 = update_field_path(m1[fid], rest, v1);
                                    assert(m1.insert(fid, u1).dom().contains(other)
                                        == m1.dom().contains(other));
                                    if m1.dom().contains(other) && m2.dom().contains(other) {
                                        assert(m1.insert(fid, u1)[other] == m1[other]);
                                    }
                                } else {
                                    let u2 = update_field_path(m2[fid], rest, v2);
                                    assert(m2.insert(fid, u2).dom().contains(other)
                                        == m2.dom().contains(other));
                                    if m1.dom().contains(other) && m2.dom().contains(other) {
                                        assert(m2.insert(fid, u2)[other] == m2[other]);
                                    }
                                }
                            }
                        }
                        assert(diff_at(old1, old2, p));
                    } else {
                        assert(r1 == old1 && r2 == old2);
                    }
                }
            }
            (CoreVal::Record(_), _) | (_, CoreVal::Record(_)) => {
                assert(old1 != old2);
                assert(diff_at(old1, old2, p));
            }
            _ => {
                assert(r1 == old1 && r2 == old2);
            }
        }
    }
}

/// Every write made by `exec_vm_stmt` falls in `stmt_write_targets`, so if a
/// node in `entry_pc` already carries a reachable fact, every difference between
/// the pre-state and post-state of that execution is covered by `Control + wraps`.
proof fn exec_vm_stmt_writes_covered_by_tainted_pc(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    state: VmState,
    env_nodes: Map<usize, int>,
    env: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
    pc_node: int,
    source: int,
    f_pc: FactView,
)
    requires
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        entry_pc.contains(pc_node),
        0 <= source < seeds.len(),
        reachable(g, seeds, source, pc_node, f_pc),
    ensures
        ({
            let out = exec_vm_stmt(arena, ops, state, env, lost_node, stmt_id, call_fuel);
            !out.trapped ==> forall|node: int|
                0 <= node < g.0 ==> node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                )
        }),
    decreases stmt_id, 1nat, 0nat,
{
    let out = exec_vm_stmt(arena, ops, state, env, lost_node, stmt_id, call_fuel);
    if !out.trapped && !state.trapped {
        stmt_lowered_covers_entry_pc_to_all_writes(
            arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel,
        );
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
                exec_vm_seq_tainted_pc(
                    arena, g, seeds, ops, state, env_nodes, env, stmts@, pcs, lost_node, stmt_id,
                    call_fuel, pc_node, source, f_pc,
                );
            }
            CoreStmt::Set {
                state_node,
                field_path,
                ..
            } => {
                assert(pc_edges_present(g, entry_pc, state_node as int, field_path@));
                assert forall|node: int| 0 <= node < g.0 implies node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                ) by {
                    assert forall|p: Seq<Segment>|
                        #[trigger] diff_at(
                            store_get(out.store, node),
                            store_get(state.store, node),
                            p,
                        ) implies exists|s: int, rf: FactView|
                        0 <= s < seeds.len()
                            && #[trigger] reachable(g, seeds, s, node, rf)
                            && compatible_spec(rf.1, p) by {
                        diff_at_implies_neq(
                            store_get(out.store, node),
                            store_get(state.store, node),
                            p,
                        );
                        assert(node == state_node as int);
                        let v = eval_vm_expr(
                            &arena.exprs,
                            ops,
                            state,
                            env,
                            match arena.stmts@[stmt_id] {
                                CoreStmt::Set { expr, .. } => expr as int,
                                _ => 0,
                            },
                            call_fuel,
                        );
                        update_field_path_single_diff_compatible(
                            store_get(state.store, node),
                            field_path@,
                            v,
                            p,
                        );
                        control_field_wraps_transfer_compatible(f_pc, field_path@, p);
                        let next_f =
                            transfer_spec(f_pc, control_field_wraps_spec(field_path@)).unwrap();
                        reachable_step(
                            g,
                            seeds,
                            source,
                            pc_node,
                            node,
                            f_pc,
                            control_field_wraps_spec(field_path@),
                            next_f,
                        );
                    }
                }
            }
            CoreStmt::Update {
                state_node,
                field_path,
                ..
            } => {
                assert(pc_edges_present(g, entry_pc, state_node as int, field_path@));
                assert forall|node: int| 0 <= node < g.0 implies node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                ) by {
                    assert forall|p: Seq<Segment>|
                        #[trigger] diff_at(
                            store_get(out.store, node),
                            store_get(state.store, node),
                            p,
                        ) implies exists|s: int, rf: FactView|
                        0 <= s < seeds.len()
                            && #[trigger] reachable(g, seeds, s, node, rf)
                            && compatible_spec(rf.1, p) by {
                        diff_at_implies_neq(
                            store_get(out.store, node),
                            store_get(state.store, node),
                            p,
                        );
                        assert(node == state_node as int);
                        if field_path@.len() > 0 {
                            let v = eval_vm_expr(
                                &arena.exprs,
                                ops,
                                state,
                                env,
                                match arena.stmts@[stmt_id] {
                                    CoreStmt::Update { expr, .. } => expr as int,
                                    _ => 0,
                                },
                                call_fuel,
                            );
                            update_field_path_single_diff_compatible(
                                store_get(state.store, node),
                                field_path@,
                                v,
                                p,
                            );
                        }
                        control_field_wraps_transfer_compatible(f_pc, field_path@, p);
                        let next_f =
                            transfer_spec(f_pc, control_field_wraps_spec(field_path@)).unwrap();
                        reachable_step(
                            g,
                            seeds,
                            source,
                            pc_node,
                            node,
                            f_pc,
                            control_field_wraps_spec(field_path@),
                            next_f,
                        );
                    }
                }
            }
            CoreStmt::Derived { derived_node, .. } => {
                tainted_pc_single_target(
                    g,
                    seeds,
                    state.store,
                    out.store,
                    derived_node as int,
                    Seq::empty(),
                    pc_node,
                    source,
                    f_pc,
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
                assert(entry_pc.insert(cn).contains(pc_node));
                let vc = eval_vm_expr(&arena.exprs, ops, state, env, cond as int, call_fuel);
                if is_truthy(vc) {
                    exec_vm_stmt_writes_covered_by_tainted_pc(
                        arena,
                        g,
                        seeds,
                        ops,
                        state,
                        env_nodes,
                        env,
                        entry_pc.insert(cn),
                        y_exit,
                        lost_node,
                        yes as int,
                        call_fuel,
                        pc_node,
                        source,
                        f_pc,
                    );
                } else {
                    exec_vm_stmt_writes_covered_by_tainted_pc(
                        arena,
                        g,
                        seeds,
                        ops,
                        state,
                        env_nodes,
                        env,
                        entry_pc.insert(cn),
                        n_exit,
                        lost_node,
                        no as int,
                        call_fuel,
                        pc_node,
                        source,
                        f_pc,
                    );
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
                            && expr_lowered(
                                &arena.exprs,
                                g,
                                env_nodes,
                                scrutinee as int,
                                call_fuel,
                                sn,
                            )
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
                assert(entry_pc.insert(sn).contains(pc_node));
                let vs = eval_vm_expr(&arena.exprs, ops, state, env, scrutinee as int, call_fuel);
                match vs {
                    CoreVal::Variant(tag, payload) if tag == variant_id && payload.len() == 1 => {
                        exec_vm_stmt_writes_covered_by_tainted_pc(
                            arena,
                            g,
                            seeds,
                            ops,
                            state,
                            env_nodes.insert(payload_var, pn),
                            env.insert(payload_var, payload[0]),
                            entry_pc.insert(sn),
                            a_exit,
                            lost_node,
                            body as int,
                            call_fuel,
                            pc_node,
                            source,
                            f_pc,
                        );
                    }
                    _ => {
                        exec_vm_stmt_writes_covered_by_tainted_pc(
                            arena,
                            g,
                            seeds,
                            ops,
                            state,
                            env_nodes,
                            env,
                            entry_pc.insert(sn),
                            f_exit,
                            lost_node,
                            fallback as int,
                            call_fuel,
                            pc_node,
                            source,
                            f_pc,
                        );
                    }
                }
            }
            CoreStmt::For {
                items_expr,
                item_var,
                body,
                ..
            } => {
                let (items_n, elem_n, pass1_pc) =
                    choose|items_n: int, elem_n: int, pass1_pc: Set<int>|
                        0 <= elem_n < g.0
                            && expr_lowered(
                                &arena.exprs,
                                g,
                                env_nodes,
                                items_expr as int,
                                call_fuel,
                                items_n,
                            )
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
                            );
                let vi = eval_vm_expr(&arena.exprs, ops, state, env, items_expr as int, call_fuel);
                match vi {
                    CoreVal::List(items) => {
                        assert(entry_pc.insert(items_n).contains(pc_node));
                        exec_vm_for_tainted_pc(
                            arena,
                            g,
                            seeds,
                            ops,
                            state,
                            env_nodes.insert(item_var, elem_n),
                            env,
                            entry_pc.insert(items_n),
                            pass1_pc,
                            lost_node,
                            items,
                            item_var,
                            body,
                            stmt_id,
                            call_fuel,
                            pc_node,
                            source,
                            f_pc,
                        );
                    }
                    _ => {
                        assert forall|node: int| 0 <= node < g.0 implies node_covered(
                            g,
                            seeds,
                            node,
                            store_get(out.store, node),
                            store_get(state.store, node),
                        ) by {
                            assert forall|p: Seq<Segment>|
                                #[trigger] diff_at(
                                    store_get(out.store, node),
                                    store_get(state.store, node),
                                    p,
                                ) implies false by {
                                diff_at_implies_neq(
                                    store_get(out.store, node),
                                    store_get(state.store, node),
                                    p,
                                );
                            }
                        }
                    }
                }
            }
            CoreStmt::Await {
                op_request_node, ..
            } => {
                tainted_pc_single_target(
                    g,
                    seeds,
                    state.store,
                    out.store,
                    op_request_node as int,
                    Seq::empty(),
                    pc_node,
                    source,
                    f_pc,
                );
            }
            CoreStmt::InvokeStoreWrite {
                req_node,
                store_node,
                arg_expr,
                field_path,
                ..
            } => {
                let v = eval_vm_expr(&arena.exprs, ops, state, env, arg_expr as int, call_fuel);
                let mid = state.store.insert(req_node as int, v);
                tainted_pc_single_target(
                    g,
                    seeds,
                    state.store,
                    mid,
                    req_node as int,
                    Seq::empty(),
                    pc_node,
                    source,
                    f_pc,
                );
                assert forall|node: int| 0 <= node < g.0 implies node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                ) by {
                    assert forall|p: Seq<Segment>|
                        #[trigger] diff_at(
                            store_get(out.store, node),
                            store_get(state.store, node),
                            p,
                        ) implies exists|s: int, rf: FactView|
                        0 <= s < seeds.len()
                            && #[trigger] reachable(g, seeds, s, node, rf)
                            && compatible_spec(rf.1, p) by {
                        diff_at_triangle(
                            store_get(out.store, node),
                            store_get(mid, node),
                            store_get(state.store, node),
                            p,
                        );
                        if !diff_at(store_get(mid, node), store_get(state.store, node), p) {
                            diff_at_implies_neq(
                                store_get(out.store, node),
                                store_get(mid, node),
                                p,
                            );
                            assert(node == store_node as int);
                            update_field_path_single_diff_compatible(
                                store_get(mid, node),
                                field_path@,
                                v,
                                p,
                            );
                            control_field_wraps_transfer_compatible(f_pc, field_path@, p);
                            let next_f =
                                transfer_spec(f_pc, control_field_wraps_spec(field_path@)).unwrap();
                            reachable_step(
                                g,
                                seeds,
                                source,
                                pc_node,
                                node,
                                f_pc,
                                control_field_wraps_spec(field_path@),
                                next_f,
                            );
                        }
                    }
                }
            }
            CoreStmt::InvokeStoreUpdate {
                req_node,
                store_node,
                cur_expr,
                val_expr,
                field_path,
                ..
            } => {
                let vc = eval_vm_expr(&arena.exprs, ops, state, env, cur_expr as int, call_fuel);
                let vv = eval_vm_expr(&arena.exprs, ops, state, env, val_expr as int, call_fuel);
                let req_v = if is_truthy(vc) {
                    vv
                } else {
                    CoreVal::Atom((ops.unop)(vc))
                };
                let mid = state.store.insert(req_node as int, req_v);
                tainted_pc_single_target(
                    g,
                    seeds,
                    state.store,
                    mid,
                    req_node as int,
                    Seq::empty(),
                    pc_node,
                    source,
                    f_pc,
                );
                assert forall|node: int| 0 <= node < g.0 implies node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                ) by {
                    assert forall|p: Seq<Segment>|
                        #[trigger] diff_at(
                            store_get(out.store, node),
                            store_get(state.store, node),
                            p,
                        ) implies exists|s: int, rf: FactView|
                        0 <= s < seeds.len()
                            && #[trigger] reachable(g, seeds, s, node, rf)
                            && compatible_spec(rf.1, p) by {
                        diff_at_triangle(
                            store_get(out.store, node),
                            store_get(mid, node),
                            store_get(state.store, node),
                            p,
                        );
                        if !diff_at(store_get(mid, node), store_get(state.store, node), p) {
                            diff_at_implies_neq(
                                store_get(out.store, node),
                                store_get(mid, node),
                                p,
                            );
                            assert(node == store_node as int);
                            update_field_path_single_diff_compatible(
                                store_get(mid, node),
                                field_path@,
                                req_v,
                                p,
                            );
                            control_field_wraps_transfer_compatible(f_pc, field_path@, p);
                            let next_f =
                                transfer_spec(f_pc, control_field_wraps_spec(field_path@)).unwrap();
                            reachable_step(
                                g,
                                seeds,
                                source,
                                pc_node,
                                node,
                                f_pc,
                                control_field_wraps_spec(field_path@),
                                next_f,
                            );
                        }
                    }
                }
            }
            CoreStmt::Invalidate {
                target_req_node, ..
            } => {
                tainted_pc_single_target(
                    g,
                    seeds,
                    state.store,
                    out.store,
                    target_req_node as int,
                    Seq::empty(),
                    pc_node,
                    source,
                    f_pc,
                );
            }
            CoreStmt::UnknownWrite { .. } => {
                tainted_pc_single_target(
                    g,
                    seeds,
                    state.store,
                    out.store,
                    lost_node,
                    Seq::empty(),
                    pc_node,
                    source,
                    f_pc,
                );
            }
        }
    }
}

proof fn tainted_pc_single_target(
    g: GraphView,
    seeds: Seq<SeedView>,
    before: Map<int, CoreVal>,
    after: Map<int, CoreVal>,
    target: int,
    field_path: Seq<usize>,
    pc_node: int,
    source: int,
    f_pc: FactView,
)
    requires
        0 <= target < g.0,
        0 <= source < seeds.len(),
        reachable(g, seeds, source, pc_node, f_pc),
        edge_in_graph(g, pc_node, target, control_field_wraps_spec(field_path)),
        field_path.len() == 0,
        forall|n: int| n != target ==> store_get(after, n) == store_get(before, n),
    ensures
        forall|node: int|
            0 <= node < g.0 ==> node_covered(
                g,
                seeds,
                node,
                store_get(after, node),
                store_get(before, node),
            ),
{
    assert forall|node: int| 0 <= node < g.0 implies node_covered(
        g,
        seeds,
        node,
        store_get(after, node),
        store_get(before, node),
    ) by {
        assert forall|p: Seq<Segment>|
            #[trigger] diff_at(store_get(after, node), store_get(before, node), p) implies exists|
            s: int,
            rf: FactView,
        |
            0 <= s < seeds.len()
                && #[trigger] reachable(g, seeds, s, node, rf)
                && compatible_spec(rf.1, p) by {
            diff_at_implies_neq(store_get(after, node), store_get(before, node), p);
            assert(node == target);
            control_field_wraps_transfer_compatible(f_pc, field_path, p);
            let next_f = transfer_spec(f_pc, control_field_wraps_spec(field_path)).unwrap();
            reachable_step(
                g,
                seeds,
                source,
                pc_node,
                node,
                f_pc,
                control_field_wraps_spec(field_path),
                next_f,
            );
        }
    }
}

proof fn exec_vm_seq_tainted_pc(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    state: VmState,
    env_nodes: Map<usize, int>,
    env: Map<usize, CoreVal>,
    stmts: Seq<usize>,
    pcs: Seq<Set<int>>,
    lost_node: int,
    parent_id: int,
    call_fuel: nat,
    pc_node: int,
    source: int,
    f_pc: FactView,
)
    requires
        pcs.len() == stmts.len() + 1,
        pcs[0].contains(pc_node),
        0 <= source < seeds.len(),
        reachable(g, seeds, source, pc_node, f_pc),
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
        pcs.last().contains(pc_node),
        ({
            let out = exec_vm_seq(arena, ops, state, env, lost_node, stmts, parent_id, call_fuel);
            !out.trapped ==> forall|node: int|
                0 <= node < g.0 ==> node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                )
        }),
    decreases parent_id, 0nat, stmts.len(),
{
    let out = exec_vm_seq(arena, ops, state, env, lost_node, stmts, parent_id, call_fuel);
    if stmts.len() == 0 {
        assert forall|node: int| 0 <= node < g.0 implies node_covered(
            g,
            seeds,
            node,
            store_get(out.store, node),
            store_get(state.store, node),
        ) by {
            assert forall|p: Seq<Segment>|
                #[trigger] diff_at(store_get(out.store, node), store_get(state.store, node), p)
                implies false by {
                diff_at_implies_neq(store_get(out.store, node), store_get(state.store, node), p);
            }
        }
    } else {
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
        exec_vm_seq_tainted_pc(
            arena, g, seeds, ops, state, env_nodes, env, prefix, pcs_prefix, lost_node, parent_id,
            call_fuel, pc_node, source, f_pc,
        );
        let mid = exec_vm_seq(arena, ops, state, env, lost_node, prefix, parent_id, call_fuel);
        let last_idx = stmts.len() - 1;
        let last_sid = stmts[last_idx];
        assert(pcs_prefix.last() == pcs[last_idx]);
        assert(pcs[last_idx].contains(pc_node));
        assert(pcs[last_idx].subset_of(pcs[last_idx + 1]));
        if !out.trapped {
            if mid.trapped {
                exec_vm_stmt_trapped_sticky(
                    arena,
                    ops,
                    mid,
                    env,
                    lost_node,
                    last_sid as int,
                    call_fuel,
                );
            }
            assert(!mid.trapped);
            exec_vm_stmt_writes_covered_by_tainted_pc(
                arena,
                g,
                seeds,
                ops,
                mid,
                env_nodes,
                env,
                pcs[last_idx],
                pcs[last_idx + 1],
                lost_node,
                last_sid as int,
                call_fuel,
                pc_node,
                source,
                f_pc,
            );
            assert forall|node: int| 0 <= node < g.0 implies node_covered(
                g,
                seeds,
                node,
                store_get(out.store, node),
                store_get(state.store, node),
            ) by {
                assert forall|p: Seq<Segment>|
                    #[trigger] diff_at(
                        store_get(out.store, node),
                        store_get(state.store, node),
                        p,
                    ) implies exists|s: int, rf: FactView|
                    0 <= s < seeds.len()
                        && #[trigger] reachable(g, seeds, s, node, rf)
                        && compatible_spec(rf.1, p) by {
                    diff_at_triangle(
                        store_get(out.store, node),
                        store_get(mid.store, node),
                        store_get(state.store, node),
                        p,
                    );
                }
            }
        }
    }
}

proof fn exec_vm_for_tainted_pc(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    state: VmState,
    body_env_nodes: Map<usize, int>,
    env: Map<usize, CoreVal>,
    body_entry_pc: Set<int>,
    body_exit_pc: Set<int>,
    lost_node: int,
    items: Seq<CoreVal>,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
    pc_node: int,
    source: int,
    f_pc: FactView,
)
    requires
        (body_id as int) < parent_id,
        stmt_lowered(
            arena,
            g,
            body_env_nodes,
            body_entry_pc,
            body_exit_pc,
            lost_node,
            body_id as int,
            call_fuel,
        ),
        body_entry_pc.contains(pc_node),
        0 <= source < seeds.len(),
        reachable(g, seeds, source, pc_node, f_pc),
    ensures
        ({
            let out = exec_vm_for_items(
                arena, ops, state, env, lost_node, items, item_var, body_id, parent_id, call_fuel,
            );
            !out.trapped ==> forall|node: int|
                0 <= node < g.0 ==> node_covered(
                    g,
                    seeds,
                    node,
                    store_get(out.store, node),
                    store_get(state.store, node),
                )
        }),
    decreases parent_id, 0nat, items.len(),
{
    let out = exec_vm_for_items(
        arena, ops, state, env, lost_node, items, item_var, body_id, parent_id, call_fuel,
    );
    if items.len() == 0 {
        assert forall|node: int| 0 <= node < g.0 implies node_covered(
            g,
            seeds,
            node,
            store_get(out.store, node),
            store_get(state.store, node),
        ) by {
            assert forall|p: Seq<Segment>|
                #[trigger] diff_at(store_get(out.store, node), store_get(state.store, node), p)
                implies false by {
                diff_at_implies_neq(store_get(out.store, node), store_get(state.store, node), p);
            }
        }
    } else {
        let prefix = items.drop_last();
        exec_vm_for_tainted_pc(
            arena,
            g,
            seeds,
            ops,
            state,
            body_env_nodes,
            env,
            body_entry_pc,
            body_exit_pc,
            lost_node,
            prefix,
            item_var,
            body_id,
            parent_id,
            call_fuel,
            pc_node,
            source,
            f_pc,
        );
        let mid = exec_vm_for_items(
            arena, ops, state, env, lost_node, prefix, item_var, body_id, parent_id, call_fuel,
        );
        if !out.trapped {
            if mid.trapped {
                exec_vm_stmt_trapped_sticky(
                    arena,
                    ops,
                    mid,
                    env.insert(item_var, items.last()),
                    lost_node,
                    body_id as int,
                    call_fuel,
                );
            }
            assert(!mid.trapped);
            exec_vm_stmt_writes_covered_by_tainted_pc(
                arena,
                g,
                seeds,
                ops,
                mid,
                body_env_nodes,
                env.insert(item_var, items.last()),
                body_entry_pc,
                body_exit_pc,
                lost_node,
                body_id as int,
                call_fuel,
                pc_node,
                source,
                f_pc,
            );
            assert forall|node: int| 0 <= node < g.0 implies node_covered(
                g,
                seeds,
                node,
                store_get(out.store, node),
                store_get(state.store, node),
            ) by {
                assert forall|p: Seq<Segment>|
                    #[trigger] diff_at(
                        store_get(out.store, node),
                        store_get(state.store, node),
                        p,
                    ) implies exists|s: int, rf: FactView|
                    0 <= s < seeds.len()
                        && #[trigger] reachable(g, seeds, s, node, rf)
                        && compatible_spec(rf.1, p) by {
                    diff_at_triangle(
                        store_get(out.store, node),
                        store_get(mid.store, node),
                        store_get(state.store, node),
                        p,
                    );
                }
            }
        }
    }
}

/// Core `vm_core` relational soundness: executing a lowered statement on two
/// covered initial states preserves `stores_covered` on non-trapping runs.
pub proof fn exec_vm_stmt_preserves_coverage(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
    decreases stmt_id, 2nat, 0nat,
{
    let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
    let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
    if !out1.trapped && !out2.trapped {
        match arena.stmts@[stmt_id] {
            CoreStmt::Seq(stmts) => {
                preserves_seq(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, stmts@, call_fuel,
                );
            }
            CoreStmt::Set {
                state_node,
                expr,
                field_path,
            } => {
                preserves_set(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, state_node, expr, field_path@, call_fuel,
                );
            }
            CoreStmt::Update {
                state_node,
                expr,
                field_path,
            } => {
                preserves_update(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, state_node, expr, field_path@, call_fuel,
                );
            }
            CoreStmt::Derived { derived_node, expr } => {
                preserves_derived(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, derived_node, expr, call_fuel,
                );
            }
            CoreStmt::If { cond, yes, no } => {
                preserves_if(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, cond, yes, no, call_fuel,
                );
            }
            CoreStmt::Match {
                scrutinee,
                variant_id,
                payload_var,
                body,
                fallback,
            } => {
                preserves_match(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, scrutinee, variant_id, payload_var, body, fallback,
                    call_fuel,
                );
            }
            CoreStmt::For {
                items_expr,
                item_var,
                awaiting,
                body,
            } => {
                preserves_for(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, items_expr, item_var, awaiting, body, call_fuel,
                );
            }
            CoreStmt::Await {
                cap_id,
                op_request_node,
                op_port_node,
                arg_expr,
                granted,
            } => {
                preserves_await(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, cap_id, op_request_node, op_port_node, arg_expr, granted,
                    call_fuel,
                );
            }
            CoreStmt::InvokeStoreWrite {
                cap_id,
                req_node,
                store_node,
                arg_expr,
                field_path,
                granted,
            } => {
                preserves_store_write(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, cap_id, req_node, store_node, arg_expr, field_path@,
                    granted, call_fuel,
                );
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
                preserves_store_update(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, cap_id, req_node, store_node, cur_expr, val_expr,
                    field_path@, granted, call_fuel,
                );
            }
            CoreStmt::Invalidate {
                cap_id,
                op_port_node,
                target_req_node,
                granted,
            } => {
                preserves_invalidate(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, cap_id, op_port_node, target_req_node, granted, call_fuel,
                );
            }
            CoreStmt::UnknownWrite { expr } => {
                preserves_unknown_write(
                    arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, entry_pc, exit_pc,
                    lost_node, stmt_id, expr, call_fuel,
                );
            }
        }
    }
}

proof fn preserves_seq(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    stmts: Seq<usize>,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        match arena.stmts@[stmt_id] {
            CoreStmt::Seq(s) => s@ == stmts,
            _ => false,
        },
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
    decreases stmt_id, 1nat, 0nat,
{
    let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
    let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
    if !out1.trapped && !out2.trapped {
        let pcs = choose|pcs: Seq<Set<int>>|
            pcs.len() == stmts.len() + 1
                && #[trigger] pcs[0] == entry_pc
                && pcs.last() == exit_pc
                && forall|i: int|
                    0 <= i < stmts.len() ==> {
                        let sid = #[trigger] stmts[i];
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
        exec_vm_seq_preserves_coverage(
            arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, stmts, pcs, lost_node, stmt_id,
            call_fuel,
        );
    }
}

proof fn stores_covered_insert(
    g: GraphView,
    seeds: Seq<SeedView>,
    s1: Map<int, CoreVal>,
    s2: Map<int, CoreVal>,
    target: int,
    v1: CoreVal,
    v2: CoreVal,
)
    requires
        stores_covered(g, seeds, s1, s2),
        node_covered(g, seeds, target, v1, v2),
    ensures
        stores_covered(g, seeds, s1.insert(target, v1), s2.insert(target, v2)),
{
    assert forall|node: int| 0 <= node < g.0 implies node_covered(
        g,
        seeds,
        node,
        store_get(s1.insert(target, v1), node),
        store_get(s2.insert(target, v2), node),
    ) by {
        if node == target {
            assert(store_get(s1.insert(target, v1), node) == v1);
            assert(store_get(s2.insert(target, v2), node) == v2);
        } else {
            assert(store_get(s1.insert(target, v1), node) == store_get(s1, node));
            assert(store_get(s2.insert(target, v2), node) == store_get(s2, node));
        }
    }
}

proof fn preserves_set(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    state_node: usize,
    expr: usize,
    field_path: Seq<usize>,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        match arena.stmts@[stmt_id] {
            CoreStmt::Set {
                state_node: sn,
                expr: e,
                field_path: fp,
            } => sn == state_node && e == expr && fp@ == field_path,
            _ => false,
        },
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    let vn = choose|vn: int|
        expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
            && #[trigger] edge_in_graph(
                g,
                vn,
                state_node as int,
                field_wraps_spec(field_path),
            );
    lower_expr_sound(
        &arena.exprs,
        g,
        seeds,
        ops,
        s1.store,
        s2.store,
        env_nodes,
        env1,
        env2,
        expr as int,
        call_fuel,
        vn,
    );
    let v1 = eval_vm_expr(&arena.exprs, ops, s1, env1, expr as int, call_fuel);
    let v2 = eval_vm_expr(&arena.exprs, ops, s2, env2, expr as int, call_fuel);
    let o1 = store_get(s1.store, state_node as int);
    let o2 = store_get(s2.store, state_node as int);
    cover_field_path_write_exact(g, seeds, vn, state_node as int, field_path, o1, o2, v1, v2);
    stores_covered_insert(
        g,
        seeds,
        s1.store,
        s2.store,
        state_node as int,
        update_field_path(o1, field_path, v1),
        update_field_path(o2, field_path, v2),
    );
}

proof fn preserves_update(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    state_node: usize,
    expr: usize,
    field_path: Seq<usize>,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        match arena.stmts@[stmt_id] {
            CoreStmt::Update {
                state_node: sn,
                expr: e,
                field_path: fp,
            } => sn == state_node && e == expr && fp@ == field_path,
            _ => false,
        },
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    let vn = choose|vn: int|
        expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
            && #[trigger] edge_in_graph(
                g,
                vn,
                state_node as int,
                field_wraps_spec(field_path),
            );
    lower_expr_sound(
        &arena.exprs,
        g,
        seeds,
        ops,
        s1.store,
        s2.store,
        env_nodes,
        env1,
        env2,
        expr as int,
        call_fuel,
        vn,
    );
    let v1 = eval_vm_expr(&arena.exprs, ops, s1, env1, expr as int, call_fuel);
    let v2 = eval_vm_expr(&arena.exprs, ops, s2, env2, expr as int, call_fuel);
    let o1 = store_get(s1.store, state_node as int);
    let o2 = store_get(s2.store, state_node as int);
    if field_path.len() == 0 {
        let n1 = CoreVal::Atom((ops.binop)(o1, v1));
        let n2 = CoreVal::Atom((ops.binop)(o2, v2));
        if o1 != o2 {
            cover_via_flatten(g, seeds, state_node as int, state_node as int, o1, o2, n1, n2);
        } else if v1 != v2 {
            assert(diff_at(v1, v2, Seq::empty()));
            let (source, f) = choose|source: int, f: FactView|
                0 <= source < seeds.len()
                    && #[trigger] reachable(g, seeds, source, vn, f)
                    && compatible_spec(f.1, Seq::empty());
            transfer_empty(f);
            reachable_step(g, seeds, source, vn, state_node as int, f, Seq::empty(), f);
            transfer_single(f, Step::Flatten);
            let flat_f = (f.0, Seq::<Segment>::empty(), f.2);
            reachable_step(
                g,
                seeds,
                source,
                state_node as int,
                state_node as int,
                f,
                seq![Step::Flatten],
                flat_f,
            );
            assert forall|p: Seq<Segment>| #[trigger] diff_at(n1, n2, p) implies exists|
                s: int,
                rf: FactView,
            |
                0 <= s < seeds.len()
                    && #[trigger] reachable(g, seeds, s, state_node as int, rf)
                    && compatible_spec(rf.1, p) by {
                assert(compatible_spec(flat_f.1, p));
            }
        } else {
            assert forall|p: Seq<Segment>| #[trigger] diff_at(n1, n2, p) implies false by {
                diff_at_implies_neq(n1, n2, p);
            }
        }
        stores_covered_insert(g, seeds, s1.store, s2.store, state_node as int, n1, n2);
    } else {
        cover_field_path_write_exact(g, seeds, vn, state_node as int, field_path, o1, o2, v1, v2);
        stores_covered_insert(
            g,
            seeds,
            s1.store,
            s2.store,
            state_node as int,
            update_field_path(o1, field_path, v1),
            update_field_path(o2, field_path, v2),
        );
    }
}

proof fn preserves_derived(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    derived_node: usize,
    expr: usize,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::Derived { derived_node, expr }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    let vn = choose|vn: int|
        expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
            && #[trigger] edge_in_graph(g, vn, derived_node as int, Seq::empty());
    lower_expr_sound(
        &arena.exprs,
        g,
        seeds,
        ops,
        s1.store,
        s2.store,
        env_nodes,
        env1,
        env2,
        expr as int,
        call_fuel,
        vn,
    );
    let v1 = eval_vm_expr(&arena.exprs, ops, s1, env1, expr as int, call_fuel);
    let v2 = eval_vm_expr(&arena.exprs, ops, s2, env2, expr as int, call_fuel);
    cover_via_id(g, seeds, vn, derived_node as int, v1, v2);
    stores_covered_insert(g, seeds, s1.store, s2.store, derived_node as int, v1, v2);
}

proof fn preserves_await(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    cap_id: usize,
    op_request_node: usize,
    op_port_node: usize,
    arg_expr: usize,
    granted: bool,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::Await {
            cap_id,
            op_request_node,
            op_port_node,
            arg_expr,
            granted,
        }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    if granted {
        let an = choose|an: int|
            expr_lowered(&arena.exprs, g, env_nodes, arg_expr as int, call_fuel, an)
                && #[trigger] edge_in_graph(g, an, op_request_node as int, Seq::empty());
        lower_expr_sound(
            &arena.exprs,
            g,
            seeds,
            ops,
            s1.store,
            s2.store,
            env_nodes,
            env1,
            env2,
            arg_expr as int,
            call_fuel,
            an,
        );
        let v1 = eval_vm_expr(&arena.exprs, ops, s1, env1, arg_expr as int, call_fuel);
        let v2 = eval_vm_expr(&arena.exprs, ops, s2, env2, arg_expr as int, call_fuel);
        cover_via_id(g, seeds, an, op_request_node as int, v1, v2);
        stores_covered_insert(g, seeds, s1.store, s2.store, op_request_node as int, v1, v2);
    }
}

proof fn preserves_store_write(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    cap_id: usize,
    req_node: usize,
    store_node: usize,
    arg_expr: usize,
    field_path: Seq<usize>,
    granted: bool,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        match arena.stmts@[stmt_id] {
            CoreStmt::InvokeStoreWrite {
                cap_id: c,
                req_node: r,
                store_node: st,
                arg_expr: a,
                field_path: fp,
                granted: gr,
            } => c == cap_id && r == req_node && st == store_node && a == arg_expr
                && fp@ == field_path && gr == granted,
            _ => false,
        },
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    if granted {
        let an = choose|an: int|
            expr_lowered(&arena.exprs, g, env_nodes, arg_expr as int, call_fuel, an)
                && #[trigger] edge_in_graph(g, an, req_node as int, Seq::empty());
        lower_expr_sound(
            &arena.exprs,
            g,
            seeds,
            ops,
            s1.store,
            s2.store,
            env_nodes,
            env1,
            env2,
            arg_expr as int,
            call_fuel,
            an,
        );
        let v1 = eval_vm_expr(&arena.exprs, ops, s1, env1, arg_expr as int, call_fuel);
        let v2 = eval_vm_expr(&arena.exprs, ops, s2, env2, arg_expr as int, call_fuel);
        cover_via_id(g, seeds, an, req_node as int, v1, v2);
        let m1 = s1.store.insert(req_node as int, v1);
        let m2 = s2.store.insert(req_node as int, v2);
        stores_covered_insert(g, seeds, s1.store, s2.store, req_node as int, v1, v2);
        let o1 = store_get(m1, store_node as int);
        let o2 = store_get(m2, store_node as int);
        cover_field_path_write_exact(g, seeds, req_node as int, store_node as int, field_path, o1, o2, v1, v2);
        stores_covered_insert(
            g,
            seeds,
            m1,
            m2,
            store_node as int,
            update_field_path(o1, field_path, v1),
            update_field_path(o2, field_path, v2),
        );
    }
}

proof fn preserves_store_update(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    cap_id: usize,
    req_node: usize,
    store_node: usize,
    cur_expr: usize,
    val_expr: usize,
    field_path: Seq<usize>,
    granted: bool,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        match arena.stmts@[stmt_id] {
            CoreStmt::InvokeStoreUpdate {
                cap_id: c,
                req_node: r,
                store_node: st,
                cur_expr: ce,
                val_expr: ve,
                field_path: fp,
                granted: gr,
            } => c == cap_id && r == req_node && st == store_node && ce == cur_expr
                && ve == val_expr && fp@ == field_path && gr == granted,
            _ => false,
        },
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    if granted {
        let (cn, vn) = choose|cn: int, vn: int|
            expr_lowered(&arena.exprs, g, env_nodes, cur_expr as int, call_fuel, cn)
                && expr_lowered(&arena.exprs, g, env_nodes, val_expr as int, call_fuel, vn)
                && #[trigger] edge_in_graph(g, cn, req_node as int, seq![Step::Flatten])
                && #[trigger] edge_in_graph(g, vn, req_node as int, Seq::empty());
        lower_expr_sound(
            &arena.exprs,
            g,
            seeds,
            ops,
            s1.store,
            s2.store,
            env_nodes,
            env1,
            env2,
            cur_expr as int,
            call_fuel,
            cn,
        );
        lower_expr_sound(
            &arena.exprs,
            g,
            seeds,
            ops,
            s1.store,
            s2.store,
            env_nodes,
            env1,
            env2,
            val_expr as int,
            call_fuel,
            vn,
        );
        let vc1 = eval_vm_expr(&arena.exprs, ops, s1, env1, cur_expr as int, call_fuel);
        let vc2 = eval_vm_expr(&arena.exprs, ops, s2, env2, cur_expr as int, call_fuel);
        let vv1 = eval_vm_expr(&arena.exprs, ops, s1, env1, val_expr as int, call_fuel);
        let vv2 = eval_vm_expr(&arena.exprs, ops, s2, env2, val_expr as int, call_fuel);
        let rv1 = if is_truthy(vc1) {
            vv1
        } else {
            CoreVal::Atom((ops.unop)(vc1))
        };
        let rv2 = if is_truthy(vc2) {
            vv2
        } else {
            CoreVal::Atom((ops.unop)(vc2))
        };
        if vc1 != vc2 {
            cover_via_flatten(g, seeds, cn, req_node as int, vc1, vc2, rv1, rv2);
        } else if is_truthy(vc1) {
            cover_via_id(g, seeds, vn, req_node as int, vv1, vv2);
        } else {
            assert forall|p: Seq<Segment>| #[trigger] diff_at(rv1, rv2, p) implies false by {
                diff_at_implies_neq(rv1, rv2, p);
            }
        }
        let m1 = s1.store.insert(req_node as int, rv1);
        let m2 = s2.store.insert(req_node as int, rv2);
        stores_covered_insert(g, seeds, s1.store, s2.store, req_node as int, rv1, rv2);
        let o1 = store_get(m1, store_node as int);
        let o2 = store_get(m2, store_node as int);
        cover_field_path_write_exact(
            g,
            seeds,
            req_node as int,
            store_node as int,
            field_path,
            o1,
            o2,
            rv1,
            rv2,
        );
        stores_covered_insert(
            g,
            seeds,
            m1,
            m2,
            store_node as int,
            update_field_path(o1, field_path, rv1),
            update_field_path(o2, field_path, rv2),
        );
    }
}

proof fn preserves_invalidate(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    cap_id: usize,
    op_port_node: usize,
    target_req_node: usize,
    granted: bool,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::Invalidate {
            cap_id,
            op_port_node,
            target_req_node,
            granted,
        }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    if granted {
        let pv1 = store_get(s1.store, op_port_node as int);
        let pv2 = store_get(s2.store, op_port_node as int);
        let rv1 = CoreVal::Atom((ops.unop)(pv1));
        let rv2 = CoreVal::Atom((ops.unop)(pv2));
        if pv1 != pv2 {
            cover_via_control(
                g,
                seeds,
                op_port_node as int,
                target_req_node as int,
                pv1,
                pv2,
                rv1,
                rv2,
            );
        } else {
            assert forall|p: Seq<Segment>| #[trigger] diff_at(rv1, rv2, p) implies false by {
                diff_at_implies_neq(rv1, rv2, p);
            }
        }
        stores_covered_insert(g, seeds, s1.store, s2.store, target_req_node as int, rv1, rv2);
    }
}

proof fn preserves_unknown_write(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    expr: usize,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::UnknownWrite { expr }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
{
    let vn = choose|vn: int|
        expr_lowered(&arena.exprs, g, env_nodes, expr as int, call_fuel, vn)
            && #[trigger] edge_in_graph(g, vn, lost_node, Seq::empty());
    lower_expr_sound(
        &arena.exprs,
        g,
        seeds,
        ops,
        s1.store,
        s2.store,
        env_nodes,
        env1,
        env2,
        expr as int,
        call_fuel,
        vn,
    );
    let v1 = eval_vm_expr(&arena.exprs, ops, s1, env1, expr as int, call_fuel);
    let v2 = eval_vm_expr(&arena.exprs, ops, s2, env2, expr as int, call_fuel);
    cover_via_id(g, seeds, vn, lost_node, v1, v2);
    stores_covered_insert(g, seeds, s1.store, s2.store, lost_node, v1, v2);
}

proof fn preserves_if(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    cond: usize,
    yes: usize,
    no: usize,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::If { cond, yes, no }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
    decreases stmt_id, 1nat, 0nat,
{
    let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
    let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
    if !out1.trapped && !out2.trapped {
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
        lower_expr_sound(
            &arena.exprs, g, seeds, ops, s1.store, s2.store, env_nodes, env1, env2, cond as int,
            call_fuel, cn,
        );
        let vc1 = eval_vm_expr(&arena.exprs, ops, s1, env1, cond as int, call_fuel);
        let vc2 = eval_vm_expr(&arena.exprs, ops, s2, env2, cond as int, call_fuel);
        if is_truthy(vc1) == is_truthy(vc2) {
            if is_truthy(vc1) {
                exec_vm_stmt_preserves_coverage(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    s2,
                    env_nodes,
                    env1,
                    env2,
                    entry_pc.insert(cn),
                    y_exit,
                    lost_node,
                    yes as int,
                    call_fuel,
                );
            } else {
                exec_vm_stmt_preserves_coverage(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    s2,
                    env_nodes,
                    env1,
                    env2,
                    entry_pc.insert(cn),
                    n_exit,
                    lost_node,
                    no as int,
                    call_fuel,
                );
            }
        } else {
            assert(diff_at(vc1, vc2, Seq::empty()));
            let (source, f_c) = choose|source: int, f_c: FactView|
                0 <= source < seeds.len()
                    && #[trigger] reachable(g, seeds, source, cn, f_c)
                    && compatible_spec(f_c.1, Seq::empty());
            if is_truthy(vc1) {
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    env_nodes,
                    env1,
                    entry_pc.insert(cn),
                    y_exit,
                    lost_node,
                    yes as int,
                    call_fuel,
                    cn,
                    source,
                    f_c,
                );
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s2,
                    env_nodes,
                    env2,
                    entry_pc.insert(cn),
                    n_exit,
                    lost_node,
                    no as int,
                    call_fuel,
                    cn,
                    source,
                    f_c,
                );
            } else {
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    env_nodes,
                    env1,
                    entry_pc.insert(cn),
                    n_exit,
                    lost_node,
                    no as int,
                    call_fuel,
                    cn,
                    source,
                    f_c,
                );
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s2,
                    env_nodes,
                    env2,
                    entry_pc.insert(cn),
                    y_exit,
                    lost_node,
                    yes as int,
                    call_fuel,
                    cn,
                    source,
                    f_c,
                );
            }
            combine_divergent_branch_coverage(g, seeds, s1.store, s2.store, out1.store, out2.store);
        }
    }
}

proof fn preserves_match(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    scrutinee: usize,
    variant_id: usize,
    payload_var: usize,
    body: usize,
    fallback: usize,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::Match {
            scrutinee,
            variant_id,
            payload_var,
            body,
            fallback,
        }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
    decreases stmt_id, 1nat, 0nat,
{
    let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
    let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
    if !out1.trapped && !out2.trapped {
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
        lower_expr_sound(
            &arena.exprs, g, seeds, ops, s1.store, s2.store, env_nodes, env1, env2,
            scrutinee as int, call_fuel, sn,
        );
        let vs1 = eval_vm_expr(&arena.exprs, ops, s1, env1, scrutinee as int, call_fuel);
        let vs2 = eval_vm_expr(&arena.exprs, ops, s2, env2, scrutinee as int, call_fuel);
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
            exec_vm_stmt_preserves_coverage(
                arena,
                g,
                seeds,
                ops,
                s1,
                s2,
                env_nodes.insert(payload_var, pn),
                env1.insert(payload_var, p1),
                env2.insert(payload_var, p2),
                entry_pc.insert(sn),
                a_exit,
                lost_node,
                body as int,
                call_fuel,
            );
        } else if !m1 && !m2 {
            exec_vm_stmt_preserves_coverage(
                arena,
                g,
                seeds,
                ops,
                s1,
                s2,
                env_nodes,
                env1,
                env2,
                entry_pc.insert(sn),
                f_exit,
                lost_node,
                fallback as int,
                call_fuel,
            );
        } else {
            assert(vs1 != vs2);
            assert(diff_at(vs1, vs2, Seq::empty()));
            let (source, f_s) = choose|source: int, f_s: FactView|
                0 <= source < seeds.len()
                    && #[trigger] reachable(g, seeds, source, sn, f_s)
                    && compatible_spec(f_s.1, Seq::empty());
            if m1 {
                let p1 = match vs1 {
                    CoreVal::Variant(_, pl) => pl[0],
                    _ => CoreVal::Atom(0),
                };
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    env_nodes.insert(payload_var, pn),
                    env1.insert(payload_var, p1),
                    entry_pc.insert(sn),
                    a_exit,
                    lost_node,
                    body as int,
                    call_fuel,
                    sn,
                    source,
                    f_s,
                );
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s2,
                    env_nodes,
                    env2,
                    entry_pc.insert(sn),
                    f_exit,
                    lost_node,
                    fallback as int,
                    call_fuel,
                    sn,
                    source,
                    f_s,
                );
            } else {
                let p2 = match vs2 {
                    CoreVal::Variant(_, pl) => pl[0],
                    _ => CoreVal::Atom(0),
                };
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    env_nodes,
                    env1,
                    entry_pc.insert(sn),
                    f_exit,
                    lost_node,
                    fallback as int,
                    call_fuel,
                    sn,
                    source,
                    f_s,
                );
                exec_vm_stmt_writes_covered_by_tainted_pc(
                    arena,
                    g,
                    seeds,
                    ops,
                    s2,
                    env_nodes.insert(payload_var, pn),
                    env2.insert(payload_var, p2),
                    entry_pc.insert(sn),
                    a_exit,
                    lost_node,
                    body as int,
                    call_fuel,
                    sn,
                    source,
                    f_s,
                );
            }
            combine_divergent_branch_coverage(g, seeds, s1.store, s2.store, out1.store, out2.store);
        }
    }
}

proof fn preserves_for(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    items_expr: usize,
    item_var: usize,
    awaiting: bool,
    body: usize,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= stmt_id < arena.stmts@.len(),
        arena.stmts@[stmt_id] == (CoreStmt::For {
            items_expr,
            item_var,
            awaiting,
            body,
        }),
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
    ensures
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
    decreases stmt_id, 1nat, 0nat,
{
    let out1 = exec_vm_stmt(arena, ops, s1, env1, lost_node, stmt_id, call_fuel);
    let out2 = exec_vm_stmt(arena, ops, s2, env2, lost_node, stmt_id, call_fuel);
    if !out1.trapped && !out2.trapped {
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
                );
        lower_expr_sound(
            &arena.exprs, g, seeds, ops, s1.store, s2.store, env_nodes, env1, env2,
            items_expr as int, call_fuel, items_n,
        );
        let vi1 = eval_vm_expr(&arena.exprs, ops, s1, env1, items_expr as int, call_fuel);
        let vi2 = eval_vm_expr(&arena.exprs, ops, s2, env2, items_expr as int, call_fuel);
        match (vi1, vi2) {
            (CoreVal::List(l1), CoreVal::List(l2)) if l1.len() == l2.len() => {
                exec_vm_for_preserves_coverage(
                    arena,
                    g,
                    seeds,
                    ops,
                    s1,
                    s2,
                    env_nodes,
                    env1,
                    env2,
                    items_n,
                    elem_n,
                    entry_pc.insert(items_n),
                    pass1_pc,
                    lost_node,
                    l1,
                    l2,
                    item_var,
                    body,
                    stmt_id,
                    call_fuel,
                );
            }
            _ => {
                if vi1 != vi2 {
                    assert(diff_at(vi1, vi2, Seq::empty()));
                    let (source, f_i) = choose|source: int, f_i: FactView|
                        0 <= source < seeds.len()
                            && #[trigger] reachable(g, seeds, source, items_n, f_i)
                            && compatible_spec(f_i.1, Seq::empty());
                    match vi1 {
                        CoreVal::List(l1) => {
                            exec_vm_for_tainted_pc(
                                arena,
                                g,
                                seeds,
                                ops,
                                s1,
                                env_nodes.insert(item_var, elem_n),
                                env1,
                                entry_pc.insert(items_n),
                                pass1_pc,
                                lost_node,
                                l1,
                                item_var,
                                body,
                                stmt_id,
                                call_fuel,
                                items_n,
                                source,
                                f_i,
                            );
                        }
                        _ => {
                            assert(out1 == s1);
                            assert forall|node: int| 0 <= node < g.0 implies node_covered(
                                g,
                                seeds,
                                node,
                                store_get(out1.store, node),
                                store_get(s1.store, node),
                            ) by {
                                assert forall|p: Seq<Segment>|
                                    #[trigger] diff_at(
                                        store_get(out1.store, node),
                                        store_get(s1.store, node),
                                        p,
                                    ) implies false by {
                                    diff_at_implies_neq(
                                        store_get(out1.store, node),
                                        store_get(s1.store, node),
                                        p,
                                    );
                                }
                            }
                        }
                    }
                    match vi2 {
                        CoreVal::List(l2) => {
                            exec_vm_for_tainted_pc(
                                arena,
                                g,
                                seeds,
                                ops,
                                s2,
                                env_nodes.insert(item_var, elem_n),
                                env2,
                                entry_pc.insert(items_n),
                                pass1_pc,
                                lost_node,
                                l2,
                                item_var,
                                body,
                                stmt_id,
                                call_fuel,
                                items_n,
                                source,
                                f_i,
                            );
                        }
                        _ => {
                            assert(out2 == s2);
                            assert forall|node: int| 0 <= node < g.0 implies node_covered(
                                g,
                                seeds,
                                node,
                                store_get(out2.store, node),
                                store_get(s2.store, node),
                            ) by {
                                assert forall|p: Seq<Segment>|
                                    #[trigger] diff_at(
                                        store_get(out2.store, node),
                                        store_get(s2.store, node),
                                        p,
                                    ) implies false by {
                                    diff_at_implies_neq(
                                        store_get(out2.store, node),
                                        store_get(s2.store, node),
                                        p,
                                    );
                                }
                            }
                        }
                    }
                    combine_divergent_branch_coverage(
                        g, seeds, s1.store, s2.store, out1.store, out2.store,
                    );
                } else {
                    assert(out1 == s1 && out2 == s2);
                }
            }
        }
    }
}

proof fn combine_divergent_branch_coverage(
    g: GraphView,
    seeds: Seq<SeedView>,
    s1: Map<int, CoreVal>,
    s2: Map<int, CoreVal>,
    out1: Map<int, CoreVal>,
    out2: Map<int, CoreVal>,
)
    requires
        stores_covered(g, seeds, s1, s2),
        forall|node: int|
            0 <= node < g.0 ==> node_covered(
                g,
                seeds,
                node,
                store_get(out1, node),
                store_get(s1, node),
            ),
        forall|node: int|
            0 <= node < g.0 ==> node_covered(
                g,
                seeds,
                node,
                store_get(out2, node),
                store_get(s2, node),
            ),
    ensures
        stores_covered(g, seeds, out1, out2),
{
    assert forall|node: int| 0 <= node < g.0 implies node_covered(
        g,
        seeds,
        node,
        store_get(out1, node),
        store_get(out2, node),
    ) by {
        assert forall|p: Seq<Segment>|
            #[trigger] diff_at(store_get(out1, node), store_get(out2, node), p) implies exists|
            source: int,
            rf: FactView,
        |
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, node, rf)
                && compatible_spec(rf.1, p) by {
            diff_at_triangle(
                store_get(out1, node),
                store_get(s1, node),
                store_get(out2, node),
                p,
            );
            if !diff_at(store_get(out1, node), store_get(s1, node), p) {
                diff_at_triangle(
                    store_get(s1, node),
                    store_get(s2, node),
                    store_get(out2, node),
                    p,
                );
                if !diff_at(store_get(s1, node), store_get(s2, node), p) {
                    diff_at_symmetric(store_get(s2, node), store_get(out2, node), p);
                }
            }
        }
    }
}

proof fn exec_vm_seq_preserves_coverage(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    stmts: Seq<usize>,
    pcs: Seq<Set<int>>,
    lost_node: int,
    parent_id: int,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        pcs.len() == stmts.len() + 1,
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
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
        ({
            let out1 = exec_vm_seq(arena, ops, s1, env1, lost_node, stmts, parent_id, call_fuel);
            let out2 = exec_vm_seq(arena, ops, s2, env2, lost_node, stmts, parent_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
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
        exec_vm_seq_preserves_coverage(
            arena, g, seeds, ops, s1, s2, env_nodes, env1, env2, prefix, pcs_prefix, lost_node,
            parent_id, call_fuel,
        );
        let mid1 = exec_vm_seq(arena, ops, s1, env1, lost_node, prefix, parent_id, call_fuel);
        let mid2 = exec_vm_seq(arena, ops, s2, env2, lost_node, prefix, parent_id, call_fuel);
        let out1 = exec_vm_seq(arena, ops, s1, env1, lost_node, stmts, parent_id, call_fuel);
        let out2 = exec_vm_seq(arena, ops, s2, env2, lost_node, stmts, parent_id, call_fuel);
        if !out1.trapped && !out2.trapped {
            let last_idx = stmts.len() - 1;
            let last_sid = stmts[last_idx];
            if mid1.trapped {
                exec_vm_stmt_trapped_sticky(
                    arena,
                    ops,
                    mid1,
                    env1,
                    lost_node,
                    last_sid as int,
                    call_fuel,
                );
            }
            if mid2.trapped {
                exec_vm_stmt_trapped_sticky(
                    arena,
                    ops,
                    mid2,
                    env2,
                    lost_node,
                    last_sid as int,
                    call_fuel,
                );
            }
            assert(!mid1.trapped && !mid2.trapped);
            exec_vm_stmt_preserves_coverage(
                arena,
                g,
                seeds,
                ops,
                mid1,
                mid2,
                env_nodes,
                env1,
                env2,
                pcs[last_idx],
                pcs[last_idx + 1],
                lost_node,
                last_sid as int,
                call_fuel,
            );
        }
    }
}

proof fn exec_vm_for_preserves_coverage(
    arena: &StmtArena,
    g: GraphView,
    seeds: Seq<SeedView>,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env_nodes: Map<usize, int>,
    env1: Map<usize, CoreVal>,
    env2: Map<usize, CoreVal>,
    items_n: int,
    elem_n: int,
    body_entry_pc: Set<int>,
    body_exit_pc: Set<int>,
    lost_node: int,
    l1: Seq<CoreVal>,
    l2: Seq<CoreVal>,
    item_var: usize,
    body_id: usize,
    parent_id: int,
    call_fuel: nat,
)
    requires
        !s1.trapped && !s2.trapped,
        0 <= elem_n < g.0,
        (body_id as int) < parent_id,
        l1.len() == l2.len(),
        stores_covered(g, seeds, s1.store, s2.store),
        envs_covered(g, seeds, env_nodes, env1, env2),
        node_covered(g, seeds, items_n, CoreVal::List(l1), CoreVal::List(l2)),
        edge_in_graph(g, items_n, elem_n, seq![Step::Select(Segment::Each)]),
        stmt_lowered(
            arena,
            g,
            env_nodes.insert(item_var, elem_n),
            body_entry_pc,
            body_exit_pc,
            lost_node,
            body_id as int,
            call_fuel,
        ),
    ensures
        ({
            let out1 = exec_vm_for_items(
                arena, ops, s1, env1, lost_node, l1, item_var, body_id, parent_id, call_fuel,
            );
            let out2 = exec_vm_for_items(
                arena, ops, s2, env2, lost_node, l2, item_var, body_id, parent_id, call_fuel,
            );
            (!out1.trapped && !out2.trapped) ==> stores_covered(g, seeds, out1.store, out2.store)
        }),
    decreases parent_id, 0nat, l1.len(),
{
    if l1.len() > 0 {
        let p1 = l1.drop_last();
        let p2 = l2.drop_last();
        assert forall|q: Seq<Segment>|
            #[trigger] diff_at(CoreVal::List(p1), CoreVal::List(p2), q) implies diff_at(
            CoreVal::List(l1),
            CoreVal::List(l2),
            q,
        ) by {
            diff_at_implies_neq(CoreVal::List(p1), CoreVal::List(p2), q);
            if q.len() > 0 && q[0] == Segment::Each {
                let i = choose|i: int| 0 <= i < p1.len() && diff_at(p1[i], p2[i], q.drop_first());
                assert(l1[i] == p1[i] && l2[i] == p2[i]);
            } else {
                if p1 =~= p2 {
                    assert(false);
                }
                let i = choose|i: int| 0 <= i < p1.len() && p1[i] != p2[i];
                assert(l1[i] == p1[i] && l2[i] == p2[i]);
                assert(l1 != l2);
            }
        }
        exec_vm_for_preserves_coverage(
            arena,
            g,
            seeds,
            ops,
            s1,
            s2,
            env_nodes,
            env1,
            env2,
            items_n,
            elem_n,
            body_entry_pc,
            body_exit_pc,
            lost_node,
            p1,
            p2,
            item_var,
            body_id,
            parent_id,
            call_fuel,
        );
        let mid1 = exec_vm_for_items(
            arena, ops, s1, env1, lost_node, p1, item_var, body_id, parent_id, call_fuel,
        );
        let mid2 = exec_vm_for_items(
            arena, ops, s2, env2, lost_node, p2, item_var, body_id, parent_id, call_fuel,
        );
        let out1 = exec_vm_for_items(
            arena, ops, s1, env1, lost_node, l1, item_var, body_id, parent_id, call_fuel,
        );
        let out2 = exec_vm_for_items(
            arena, ops, s2, env2, lost_node, l2, item_var, body_id, parent_id, call_fuel,
        );
        if !out1.trapped && !out2.trapped {
            if mid1.trapped {
                exec_vm_stmt_trapped_sticky(
                    arena,
                    ops,
                    mid1,
                    env1.insert(item_var, l1.last()),
                    lost_node,
                    body_id as int,
                    call_fuel,
                );
            }
            if mid2.trapped {
                exec_vm_stmt_trapped_sticky(
                    arena,
                    ops,
                    mid2,
                    env2.insert(item_var, l2.last()),
                    lost_node,
                    body_id as int,
                    call_fuel,
                );
            }
            assert(!mid1.trapped && !mid2.trapped);
            let last1 = l1.last();
            let last2 = l2.last();
            assert forall|q: Seq<Segment>| #[trigger] diff_at(last1, last2, q) implies diff_at(
                CoreVal::List(l1),
                CoreVal::List(l2),
                seq![Segment::Each] + q,
            ) by {
                let full = seq![Segment::Each] + q;
                assert(full[0] == Segment::Each);
                assert(full.drop_first() =~= q);
                let idx = l1.len() - 1;
                assert(l1[idx] == last1 && l2[idx] == last2);
            }
            cover_via_select(
                g,
                seeds,
                items_n,
                elem_n,
                Segment::Each,
                CoreVal::List(l1),
                CoreVal::List(l2),
                last1,
                last2,
            );
            exec_vm_stmt_preserves_coverage(
                arena,
                g,
                seeds,
                ops,
                mid1,
                mid2,
                env_nodes.insert(item_var, elem_n),
                env1.insert(item_var, last1),
                env2.insert(item_var, last2),
                body_entry_pc,
                body_exit_pc,
                lost_node,
                body_id as int,
                call_fuel,
            );
        }
    }
}

// --- Initial state seeding & End-to-End `FS-01` Composition Theorem ---

/// Initial stores differ only at nodes and paths admitted by `seeds`.
pub open spec fn stores_differ_only_at_seeds(
    g: GraphView,
    seeds: Seq<SeedView>,
    s1: Map<int, CoreVal>,
    s2: Map<int, CoreVal>,
) -> bool {
    forall|node: int, p: Seq<Segment>|
        0 <= node < g.0 && #[trigger] diff_at(store_get(s1, node), store_get(s2, node), p)
            ==> exists|source: int|
                0 <= source < seeds.len()
                    && (#[trigger] seeds[source]).0 == node
                    && compatible_spec(seeds[source].1, p)
}

pub proof fn seeds_cover_initial_stores(
    g: GraphView,
    seeds: Seq<SeedView>,
    s1: Map<int, CoreVal>,
    s2: Map<int, CoreVal>,
)
    requires
        stores_differ_only_at_seeds(g, seeds, s1, s2),
    ensures
        stores_covered(g, seeds, s1, s2),
{
    assert forall|node: int| 0 <= node < g.0 implies node_covered(
        g,
        seeds,
        node,
        store_get(s1, node),
        store_get(s2, node),
    ) by {
        assert forall|p: Seq<Segment>|
            #[trigger] diff_at(store_get(s1, node), store_get(s2, node), p) implies exists|
            source: int,
            f: FactView,
        |
            0 <= source < seeds.len()
                && #[trigger] reachable(g, seeds, source, node, f)
                && compatible_spec(f.1, p) by {
            let source = choose|source: int|
                0 <= source < seeds.len()
                    && (#[trigger] seeds[source]).0 == node
                    && compatible_spec(seeds[source].1, p);
            derivation_single_seed(g, seeds, source);
            let f = (source, seeds[source].1, false);
            assert(reachable(g, seeds, source, node, f));
            assert(compatible_spec(f.1, p));
        }
    }
}

pub proof fn equal_envs_covered(
    g: GraphView,
    seeds: Seq<SeedView>,
    env_nodes: Map<usize, int>,
    env: Map<usize, CoreVal>,
)
    ensures
        envs_covered(g, seeds, env_nodes, env, env),
{
    assert forall|var_id: usize| #[trigger] env_nodes.dom().contains(var_id) implies node_covered(
        g,
        seeds,
        env_nodes[var_id],
        env_get(env, var_id),
        env_get(env, var_id),
    ) by {
        assert forall|p: Seq<Segment>|
            #[trigger] diff_at(env_get(env, var_id), env_get(env, var_id), p) implies false by {
            diff_at_implies_neq(env_get(env, var_id), env_get(env, var_id), p);
        }
    }
}

/// Matches a `(node, path)` pair against a `PlaceTable` source entry for `source_ep`.
pub open spec fn source_endpoint_place_matches(
    places: &PlaceTable,
    source_ep: &SourceEndpoint,
    node: int,
    path: Seq<Segment>,
) -> bool {
    match source_ep {
        SourceEndpoint::UserInput { site_id } => seed_matches_site(places, *site_id, (node, path)),
        SourceEndpoint::CapabilityResult {
            cap_id,
            port,
            path: ep_path,
        } => seed_matches_port(places, *cap_id, *port, ep_path@, (node, path)),
    }
}

/// Matches a `(node, path)` pair against a `PlaceTable` sink entry for `sink_ep`
/// (`CapabilityArgument` across all actors or `HostEffect`).
pub open spec fn sink_endpoint_place_matches(
    places: &PlaceTable,
    sink_ep: &SinkEndpoint,
    node: int,
    path: Seq<Segment>,
) -> bool {
    match sink_ep {
        SinkEndpoint::CapabilityArgument {
            cap_id,
            path: ep_path,
        } => probe_matches_request(places, *cap_id, ep_path@, (node, path)),
        SinkEndpoint::HostEffect { effect_id } => {
            probe_matches_effect(places, *effect_id, (node, path))
        }
    }
}

/// Initial stores differ only at `PlaceTable` source nodes and paths matching `source_ep`.
pub open spec fn stores_differ_only_at_source_endpoint(
    places: &PlaceTable,
    source_ep: &SourceEndpoint,
    g: GraphView,
    s1: Map<int, CoreVal>,
    s2: Map<int, CoreVal>,
) -> bool {
    forall|node: int, p: Seq<Segment>|
        0 <= node < g.0 && #[trigger] diff_at(store_get(s1, node), store_get(s2, node), p)
            ==> exists|sp: Seq<Segment>|
                #[trigger] source_endpoint_place_matches(places, source_ep, node, sp)
                    && compatible_spec(sp, p)
}

/// FL-03 bridge: `source_seeds_complete` guarantees every matching `PlaceTable`
/// source node of `source_ep` appears in `seeds`.
pub proof fn source_endpoint_place_in_seeds(
    places: &PlaceTable,
    types: &TypeTable,
    source_ep: &SourceEndpoint,
    seeds: Seq<SeedView>,
    src_node: int,
    src_path: Seq<Segment>,
) -> (seed_idx: int)
    requires
        source_seeds_complete(places, types, source_ep, seeds),
        source_endpoint_place_matches(places, source_ep, src_node, src_path),
    ensures
        0 <= seed_idx < seeds.len(),
        seeds[seed_idx] == (src_node, src_path),
{
    match source_ep {
        SourceEndpoint::UserInput { site_id } => {
            let i = choose|i: int|
                0 <= i < places.sites@.len()
                    && (#[trigger] places.sites@[i]).site_id == *site_id
                    && (src_node, src_path) == (
                        places.sites@[i].node as int,
                        Seq::<Segment>::empty(),
                    );
            assert(places.sites@[i].site_id == *site_id);
            let j = choose|j: int|
                0 <= j < seeds.len()
                    && #[trigger] seeds[j] == (
                        places.sites@[i].node as int,
                        Seq::<Segment>::empty(),
                    );
            j
        }
        SourceEndpoint::CapabilityResult {
            cap_id,
            port,
            path: ep_path,
        } => {
            let i = choose|i: int|
                0 <= i < places.ports@.len()
                    && (#[trigger] places.ports@[i]).cap_id == *cap_id
                    && places.ports@[i].port == *port
                    && (src_node, src_path) == (places.ports@[i].node as int, ep_path@);
            assert(places.ports@[i].cap_id == *cap_id && places.ports@[i].port == *port);
            let j = choose|j: int|
                0 <= j < seeds.len()
                    && #[trigger] seeds[j] == (places.ports@[i].node as int, ep_path@);
            j
        }
    }
}

/// FL-03 bridge: `sink_probes_complete` guarantees every matching `PlaceTable`
/// sink node of `sink_ep` appears in `probes`.
pub proof fn sink_endpoint_place_in_probes(
    places: &PlaceTable,
    types: &TypeTable,
    sink_ep: &SinkEndpoint,
    probes: Seq<SinkProbeView>,
    sink_node: int,
    sink_path: Seq<Segment>,
) -> (probe_idx: int)
    requires
        sink_probes_complete(places, types, sink_ep, probes),
        sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path),
    ensures
        0 <= probe_idx < probes.len(),
        probes[probe_idx] == (sink_node, sink_path),
{
    match sink_ep {
        SinkEndpoint::CapabilityArgument {
            cap_id,
            path: ep_path,
        } => {
            let i = choose|i: int|
                0 <= i < places.requests@.len()
                    && (#[trigger] places.requests@[i]).cap_id == *cap_id
                    && (sink_node, sink_path) == (places.requests@[i].node as int, ep_path@);
            assert(places.requests@[i].cap_id == *cap_id);
            let j = choose|j: int|
                0 <= j < probes.len()
                    && #[trigger] probes[j] == (places.requests@[i].node as int, ep_path@);
            j
        }
        SinkEndpoint::HostEffect { effect_id } => {
            let i = choose|i: int|
                0 <= i < places.effects@.len()
                    && (#[trigger] places.effects@[i]).effect_id == *effect_id
                    && (sink_node, sink_path) == (
                        places.effects@[i].node as int,
                        Seq::<Segment>::empty(),
                    );
            assert(places.effects@[i].effect_id == *effect_id);
            let j = choose|j: int|
                0 <= j < probes.len()
                    && #[trigger] probes[j] == (
                        places.effects@[i].node as int,
                        Seq::<Segment>::empty(),
                    );
            j
        }
    }
}

/// FL-03 bridge: under `source_seeds_complete`, stores differing only at
/// matching `PlaceTable` source nodes of `source_ep` differ only at `seeds`.
pub proof fn source_endpoint_diff_implies_seeds_diff(
    places: &PlaceTable,
    types: &TypeTable,
    source_ep: &SourceEndpoint,
    g: GraphView,
    seeds: Seq<SeedView>,
    s1: Map<int, CoreVal>,
    s2: Map<int, CoreVal>,
)
    requires
        source_seeds_complete(places, types, source_ep, seeds),
        stores_differ_only_at_source_endpoint(places, source_ep, g, s1, s2),
    ensures
        stores_differ_only_at_seeds(g, seeds, s1, s2),
{
    assert forall|node: int, p: Seq<Segment>|
        0 <= node < g.0 && #[trigger] diff_at(store_get(s1, node), store_get(s2, node), p)
        implies exists|source: int|
            0 <= source < seeds.len()
                && (#[trigger] seeds[source]).0 == node
                && compatible_spec(seeds[source].1, p) by {
        let sp = choose|sp: Seq<Segment>|
            #[trigger] source_endpoint_place_matches(places, source_ep, node, sp)
                && compatible_spec(sp, p);
        let source = source_endpoint_place_in_seeds(places, types, source_ep, seeds, node, sp);
        assert(seeds[source] == (node, sp));
    }
}

/// `FS-01` End-to-End Flow-Exclusion Composition Theorem:
///
/// Combining sound expression lowering (`FL-01`), sound statement lowering
/// (`FL-02`), complete source/sink endpoint resolution (`FL-03`), and verified
/// graph-certificate exclusion (`certificate_excludes_reachable`) across ALL
/// resolved sink probes:
/// 1. For EVERY matching `PlaceTable` sink node of `sink_ep` (`CapabilityArgument`
///    across all actors or `HostEffect`), NO lowered derivation reaches it from
///    ANY matching `PlaceTable` source node of `source_ep`; AND
/// 2. NO modeled single-actor `vm_core` output difference occurs at ANY matching
///    sink node of `sink_ep` under initial stores differing only at matching
///    `PlaceTable` source nodes of `source_ep` (modulo runtime traps).
#[allow(clippy::too_many_arguments)]
pub proof fn end_to_end_flow_exclusion_sound(
    arena: &StmtArena,
    places: &PlaceTable,
    types: &TypeTable,
    source_ep: &SourceEndpoint,
    sink_ep: &SinkEndpoint,
    g: GraphView,
    seeds: Seq<SeedView>,
    probes: Seq<SinkProbeView>,
    roots: Seq<int>,
    slice: Seq<bool>,
    held: Seq<Set<FactView>>,
    env_nodes: Map<usize, int>,
    entry_pc: Set<int>,
    exit_pc: Set<int>,
    lost_node: int,
    stmt_id: int,
    call_fuel: nat,
    ops: VmOps,
    s1: VmState,
    s2: VmState,
    env: Map<usize, CoreVal>,
)
    requires
        // FL-03: complete source & sink resolution against `PlaceTable` and `TypeTable`
        source_seeds_complete(places, types, source_ep, seeds),
        sink_probes_complete(places, types, sink_ep, probes),
        // FL-01 + FL-02: sound lowering without overflow/ungranted
        stmt_lowered(arena, g, env_nodes, entry_pc, exit_pc, lost_node, stmt_id, call_fuel),
        // Verified certificate exclusion at EVERY resolved sink probe
        slice_closed(g, roots, slice),
        solution_closed(g, seeds, slice, held),
        forall|pi: int|
            0 <= pi < probes.len() ==> {
                let p = #[trigger] probes[pi];
                0 <= p.0 < g.0 && slice[p.0] && excluded_spec(held, p.0, p.1)
            },
        // Two initial vm_core states differing only at matching PlaceTable source nodes of `source_ep`
        !s1.trapped && !s2.trapped,
        stores_differ_only_at_source_endpoint(places, source_ep, g, s1.store, s2.store),
    ensures
        // (1) For every matching PlaceTable sink node of `sink_ep`, zero lowered graph
        //     derivation from any resolved source seed reaches it compatibly.
        forall|sink_node: int, sink_path: Seq<Segment>, source: int, f: FactView|
            #[trigger] sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path)
                && #[trigger] reachable(g, seeds, source, sink_node, f) ==> !compatible_spec(
                f.1,
                sink_path,
            ),
        // (2) For every matching PlaceTable source node of `source_ep` and every
        //     matching PlaceTable sink node of `sink_ep`, a resolved seed covers that
        //     source node and zero lowered derivation from it reaches that sink compatibly.
        forall|src_node: int, src_path: Seq<Segment>, sink_node: int, sink_path: Seq<Segment>|
            #[trigger] source_endpoint_place_matches(places, source_ep, src_node, src_path)
                && #[trigger] sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path)
                ==> exists|source: int|
                    0 <= source < seeds.len()
                        && seeds[source] == (src_node, src_path)
                        && forall|f: FactView|
                            #[trigger] reachable(g, seeds, source, sink_node, f)
                                ==> !compatible_spec(f.1, sink_path),
        // (3) For every matching PlaceTable sink node of `sink_ep` (`CapabilityArgument`
        //     across all actors or `HostEffect`), zero observable vm_core output
        //     difference occurs under initial stores differing only at matching
        //     PlaceTable source nodes of `source_ep` (modulo traps).
        ({
            let out1 = exec_vm_stmt(arena, ops, s1, env, lost_node, stmt_id, call_fuel);
            let out2 = exec_vm_stmt(arena, ops, s2, env, lost_node, stmt_id, call_fuel);
            (!out1.trapped && !out2.trapped) ==> forall|sink_node: int, sink_path: Seq<Segment>|
                #[trigger] sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path)
                    ==> !diff_at(
                        store_get(out1.store, sink_node),
                        store_get(out2.store, sink_node),
                        sink_path,
                    )
        }),
{
    // Step 1: Certificate exclusion + FL-03 `sink_probes_complete` rules out all
    // reachable derivations to EVERY matching PlaceTable sink node of `sink_ep`.
    assert forall|sink_node: int, sink_path: Seq<Segment>, source: int, f: FactView|
        #[trigger] sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path)
            && #[trigger] reachable(g, seeds, source, sink_node, f) implies !compatible_spec(
        f.1,
        sink_path,
    ) by {
        let pi = sink_endpoint_place_in_probes(places, types, sink_ep, probes, sink_node, sink_path);
        assert(probes[pi] == (sink_node, sink_path));
        certificate_excludes_reachable(g, seeds, roots, slice, held, sink_node, sink_path);
    }

    // Step 2: FL-03 `source_seeds_complete` + Step 1 connect EVERY matching
    // PlaceTable source node of `source_ep` to EVERY matching sink node of `sink_ep`.
    assert forall|src_node: int, src_path: Seq<Segment>, sink_node: int, sink_path: Seq<Segment>|
        #[trigger] source_endpoint_place_matches(places, source_ep, src_node, src_path)
            && #[trigger] sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path) implies
        exists|source: int|
            0 <= source < seeds.len()
                && seeds[source] == (src_node, src_path)
                && forall|f: FactView|
                    #[trigger] reachable(g, seeds, source, sink_node, f) ==> !compatible_spec(
                        f.1,
                        sink_path,
                    ) by {
        let source = source_endpoint_place_in_seeds(
            places, types, source_ep, seeds, src_node, src_path,
        );
        assert(seeds[source] == (src_node, src_path));
        let pi = sink_endpoint_place_in_probes(places, types, sink_ep, probes, sink_node, sink_path);
        assert(probes[pi] == (sink_node, sink_path));
        certificate_excludes_reachable(g, seeds, roots, slice, held, sink_node, sink_path);
    }

    // Step 3: FL-03 `source_seeds_complete` lifts endpoint-level initial store
    // differences to seed-level initial graph coverage.
    source_endpoint_diff_implies_seeds_diff(
        places, types, source_ep, g, seeds, s1.store, s2.store,
    );
    seeds_cover_initial_stores(g, seeds, s1.store, s2.store);
    equal_envs_covered(g, seeds, env_nodes, env);

    // Step 4: FL-01 + FL-02 relational vm_core execution preserves graph coverage.
    exec_vm_stmt_preserves_coverage(
        arena, g, seeds, ops, s1, s2, env_nodes, env, env, entry_pc, exit_pc, lost_node, stmt_id,
        call_fuel,
    );
    let out1 = exec_vm_stmt(arena, ops, s1, env, lost_node, stmt_id, call_fuel);
    let out2 = exec_vm_stmt(arena, ops, s2, env, lost_node, stmt_id, call_fuel);

    // Step 5: Contrapositive across ALL matching PlaceTable sink nodes of `sink_ep`.
    if !out1.trapped && !out2.trapped {
        assert forall|sink_node: int, sink_path: Seq<Segment>|
            #[trigger] sink_endpoint_place_matches(places, sink_ep, sink_node, sink_path) implies
            !diff_at(
                store_get(out1.store, sink_node),
                store_get(out2.store, sink_node),
                sink_path,
            ) by {
            let pi = sink_endpoint_place_in_probes(
                places, types, sink_ep, probes, sink_node, sink_path,
            );
            assert(probes[pi] == (sink_node, sink_path));
            assert(0 <= sink_node < g.0);
            if diff_at(store_get(out1.store, sink_node), store_get(out2.store, sink_node), sink_path)
            {
                assert(node_covered(
                    g,
                    seeds,
                    sink_node,
                    store_get(out1.store, sink_node),
                    store_get(out2.store, sink_node),
                ));
                let (source, f) = choose|source: int, f: FactView|
                    0 <= source < seeds.len()
                        && #[trigger] reachable(g, seeds, source, sink_node, f)
                        && compatible_spec(f.1, sink_path);
                certificate_excludes_reachable(g, seeds, roots, slice, held, sink_node, sink_path);
                assert(!compatible_spec(f.1, sink_path));
            }
        }
    }
}

} // verus!
