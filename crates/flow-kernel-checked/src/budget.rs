//! Checked aggregate work admission; exhaustion is never partial success.
use crate::{certificate::Certificate, model::*};
use vstd::prelude::*;

verus! {

/// FG-07 quantitative bound. Every charge made by `admits` is one term of
/// `work_spent`, so admission bounds the conservative work allowance of one
/// `check`/`admits` invocation. The bound is per invocation (matching the
/// per-certificate allowance in the compiler's `limits.rs`): callers that make
/// several checks, such as `decide_rules`, each pass the full limit, and their
/// aggregate work is not bounded by FG-07.
pub open spec fn width_spec(len: int) -> int {
    if len < 12 { 12 } else { len }
}

pub open spec fn seed_work(seeds: Seq<Seed>) -> int
    decreases seeds.len(),
{
    if seeds.len() == 0 { 0 } else { seed_work(seeds.drop_last()) + seeds.last().path@.len() }
}

pub open spec fn row_work(row: Seq<Fact>) -> int
    decreases row.len(),
{
    if row.len() == 0 { 0 } else { row_work(row.drop_last()) + row.last().path@.len() }
}

pub open spec fn facts_work(rows: Seq<Vec<Fact>>) -> int
    decreases rows.len(),
{
    if rows.len() == 0 { 0 } else {
        facts_work(rows.drop_last()) + rows.last()@.len() + row_work(rows.last()@)
    }
}

pub open spec fn application_work(len: int, steps: int) -> int {
    1 + 2 * width_spec(len) + steps * width_spec(len) + steps
}

pub open spec fn edge_row_work(row: Seq<Fact>, steps: int) -> int
    decreases row.len(),
{
    if row.len() == 0 { 0 } else {
        edge_row_work(row.drop_last(), steps) + application_work(row.last().path@.len() as int, steps)
    }
}

pub open spec fn edge_work(edge: Edge, slice: Seq<bool>, rows: Seq<Vec<Fact>>) -> int {
    edge.steps@.len() as int + if edge.to < slice.len() && slice[edge.to as int] && edge.from < rows.len() {
        edge_row_work(rows[edge.from as int]@, edge.steps@.len() as int)
    } else { 0 }
}

pub open spec fn edges_work(edges: Seq<Edge>, slice: Seq<bool>, rows: Seq<Vec<Fact>>) -> int
    decreases edges.len(),
{
    if edges.len() == 0 { 0 } else {
        edges_work(edges.drop_last(), slice, rows) + edge_work(edges.last(), slice, rows)
    }
}

/// Ghost total of every unit `admits` charges for one certificate check.
pub open spec fn work_spent(graph: Graph, roots: Seq<usize>, seeds: Seq<Seed>, slice: Seq<bool>,
    cert: Certificate) -> int
{
    graph.nodes as int + roots.len() as int + seeds.len() as int + slice.len() as int
        + cert.facts@.len() as int + cert.seed_slots@.len() as int + cert.edge_slots@.len() as int
        + graph.edges@.len() as int + seed_work(seeds) + facts_work(cert.facts@)
        + edges_work(graph.edges@, slice, cert.facts@)
}

fn charge(left: &mut usize, amount: usize) -> (ok: bool)
    ensures *final(left) <= *old(left), ok ==> *final(left) == *old(left) - amount,
{
    if amount > *left { return false; }
    *left -= amount;
    true
}

fn product(left: &mut usize, count: usize, width: usize) -> (ok: bool)
    ensures
        *final(left) <= *old(left),
        ok ==> *final(left) as int == *old(left) as int - count as int * width as int,
{
    if count == 0 {
        proof { assert(count as int * width as int == 0) by (nonlinear_arith) requires count == 0; }
        return true;
    }
    if width > *left / count { return false; }
    proof {
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod(*left as int, count as int);
        vstd::arithmetic::mul::lemma_mul_inequality(width as int, (*left / count) as int, count as int);
        vstd::arithmetic::mul::lemma_mul_is_commutative(width as int, count as int);
    }
    charge(left, count * width)
}

fn charge_seeds(left: &mut usize, seeds: &Vec<Seed>) -> (ok: bool)
    ensures *final(left) <= *old(left), ok ==> *old(left) - *final(left) == seed_work(seeds@),
{
    let ghost start = *left;
    proof { assert(seeds@.take(0) =~= Seq::<Seed>::empty()); }
    let mut s = 0;
    while s < seeds.len()
        invariant
            s <= seeds.len(), *left <= start, start == *old(left),
            start - *left == seed_work(seeds@.take(s as int)),
        decreases seeds.len() - s,
    {
        proof {
            assert(seeds@.take(s as int + 1).drop_last() =~= seeds@.take(s as int));
            assert(seeds@.take(s as int + 1).last() == seeds@[s as int]);
        }
        if !charge(left, seeds[s].path.len()) { return false; }
        s += 1;
    }
    proof { assert(seeds@.take(seeds.len() as int) =~= seeds@); }
    true
}

fn charge_row(left: &mut usize, row: &Vec<Fact>) -> (ok: bool)
    ensures *final(left) <= *old(left), ok ==> *old(left) - *final(left) == row_work(row@),
{
    let ghost start = *left;
    proof { assert(row@.take(0) =~= Seq::<Fact>::empty()); }
    let mut f = 0;
    while f < row.len()
        invariant
            f <= row.len(), *left <= start, start == *old(left),
            start - *left == row_work(row@.take(f as int)),
        decreases row.len() - f,
    {
        proof {
            assert(row@.take(f as int + 1).drop_last() =~= row@.take(f as int));
            assert(row@.take(f as int + 1).last() == row@[f as int]);
        }
        if !charge(left, row[f].path.len()) { return false; }
        f += 1;
    }
    proof { assert(row@.take(row.len() as int) =~= row@); }
    true
}

fn charge_rows(left: &mut usize, rows: &Vec<Vec<Fact>>) -> (ok: bool)
    ensures *final(left) <= *old(left), ok ==> *old(left) - *final(left) == facts_work(rows@),
{
    let ghost start = *left;
    proof { assert(rows@.take(0) =~= Seq::<Vec<Fact>>::empty()); }
    let mut n = 0;
    while n < rows.len()
        invariant
            n <= rows.len(), *left <= start, start == *old(left),
            start - *left == facts_work(rows@.take(n as int)),
        decreases rows.len() - n,
    {
        proof {
            assert(rows@.take(n as int + 1).drop_last() =~= rows@.take(n as int));
            assert(rows@.take(n as int + 1).last() == rows@[n as int]);
        }
        if !charge(left, rows[n].len()) || !charge_row(left, &rows[n]) { return false; }
        n += 1;
    }
    proof { assert(rows@.take(rows.len() as int) =~= rows@); }
    true
}

fn charge_edge_row(left: &mut usize, row: &Vec<Fact>, steps: usize) -> (ok: bool)
    ensures
        *final(left) <= *old(left),
        ok ==> *old(left) - *final(left) == edge_row_work(row@, steps as int),
{
    let ghost start = *left;
    proof { assert(row@.take(0) =~= Seq::<Fact>::empty()); }
    let mut f = 0;
    while f < row.len()
        invariant
            f <= row.len(), *left <= start, start == *old(left),
            start - *left == edge_row_work(row@.take(f as int), steps as int),
        decreases row.len() - f,
    {
        proof {
            assert(row@.take(f as int + 1).drop_last() =~= row@.take(f as int));
            assert(row@.take(f as int + 1).last() == row@[f as int]);
        }
        let length = row[f].path.len();
        let width = if length < 12 { 12 } else { length };
        if !charge(left, 1) || !product(left, 2, width) || !product(left, steps, width)
            || !charge(left, steps) { return false; }
        f += 1;
    }
    proof { assert(row@.take(row.len() as int) =~= row@); }
    true
}

fn charge_edges(left: &mut usize, edges: &Vec<Edge>, slice: &Vec<bool>, rows: &Vec<Vec<Fact>>) -> (ok: bool)
    ensures
        *final(left) <= *old(left),
        ok ==> *old(left) - *final(left) == edges_work(edges@, slice@, rows@),
{
    let ghost start = *left;
    proof { assert(edges@.take(0) =~= Seq::<Edge>::empty()); }
    let mut e = 0;
    while e < edges.len()
        invariant
            e <= edges.len(), *left <= start, start == *old(left),
            start - *left == edges_work(edges@.take(e as int), slice@, rows@),
        decreases edges.len() - e,
    {
        proof {
            assert(edges@.take(e as int + 1).drop_last() =~= edges@.take(e as int));
            assert(edges@.take(e as int + 1).last() == edges@[e as int]);
        }
        let edge = &edges[e];
        if !charge(left, edge.steps.len()) { return false; }
        if edge.to < slice.len() && slice[edge.to] && edge.from < rows.len()
            && !charge_edge_row(left, &rows[edge.from], edge.steps.len()) { return false; }
        e += 1;
    }
    proof { assert(edges@.take(edges.len() as int) =~= edges@); }
    true
}

/// This is a conservative work allowance, not a time or allocation guarantee.
/// It charges supplied metadata and each fact/step application before checking.
/// FG-07: admission implies the ghost total `work_spent` of this one
/// invocation is at most `limit`; no cross-invocation aggregate is claimed.
pub fn admits(graph: &Graph, roots: &Vec<usize>, seeds: &Vec<Seed>, slice: &Vec<bool>,
    cert: &Certificate, limit: usize) -> (ok: bool)
    ensures ok ==> work_spent(*graph, roots@, seeds@, slice@, *cert) <= limit,
{
    let mut left = limit;
    if !charge(&mut left, graph.nodes) || !charge(&mut left, roots.len())
        || !charge(&mut left, seeds.len()) || !charge(&mut left, slice.len())
        || !charge(&mut left, cert.facts.len()) || !charge(&mut left, cert.seed_slots.len())
        || !charge(&mut left, cert.edge_slots.len()) || !charge(&mut left, graph.edges.len()) { return false; }
    if !charge_seeds(&mut left, seeds) || !charge_rows(&mut left, &cert.facts)
        || !charge_edges(&mut left, &graph.edges, slice, &cert.facts) { return false; }
    true
}

}
