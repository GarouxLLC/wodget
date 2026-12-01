//! Checked aggregate work admission; exhaustion is never partial success.
use crate::{certificate::Certificate, model::*};
use vstd::prelude::*;

verus! {

fn charge(left: &mut usize, amount: usize) -> (ok: bool)
    ensures *final(left) <= *old(left), ok ==> *final(left) == *old(left) - amount,
{
    if amount > *left { return false; }
    *left -= amount;
    true
}

fn product(left: &mut usize, count: usize, width: usize) -> (ok: bool)
    ensures *final(left) <= *old(left),
{
    if count == 0 { return true; }
    if width > *left / count { return false; }
    proof {
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod(*left as int, count as int);
        vstd::arithmetic::mul::lemma_mul_inequality(width as int, (*left / count) as int, count as int);
        vstd::arithmetic::mul::lemma_mul_is_commutative(width as int, count as int);
    }
    charge(left, count * width)
}

/// This is a conservative work allowance, not a time or allocation guarantee.
/// It charges supplied metadata and each fact/step application before checking.
pub fn admits(graph: &Graph, roots: &Vec<usize>, seeds: &Vec<Seed>, slice: &Vec<bool>,
    cert: &Certificate, limit: usize) -> bool
{
    let mut left = limit;
    if !charge(&mut left, graph.nodes) || !charge(&mut left, roots.len())
        || !charge(&mut left, seeds.len()) || !charge(&mut left, slice.len())
        || !charge(&mut left, cert.facts.len()) || !charge(&mut left, cert.seed_slots.len())
        || !charge(&mut left, cert.edge_slots.len()) || !charge(&mut left, graph.edges.len()) { return false; }
    let mut s = 0;
    while s < seeds.len()
        invariant s <= seeds.len(),
        decreases seeds.len() - s,
    {
        if !charge(&mut left, seeds[s].path.len()) { return false; }
        s += 1;
    }
    let mut n = 0;
    while n < cert.facts.len()
        invariant n <= cert.facts.len(),
        decreases cert.facts.len() - n,
    {
        if !charge(&mut left, cert.facts[n].len()) { return false; }
        let mut f = 0;
        while f < cert.facts[n].len()
            invariant n < cert.facts.len(), f <= cert.facts@[n as int].len(),
            decreases cert.facts@[n as int].len() - f,
        {
            if !charge(&mut left, cert.facts[n][f].path.len()) { return false; }
            f += 1;
        }
        n += 1;
    }
    let mut e = 0;
    while e < graph.edges.len()
        invariant e <= graph.edges.len(),
        decreases graph.edges.len() - e,
    {
        let edge = &graph.edges[e];
        if !charge(&mut left, edge.steps.len()) { return false; }
        if edge.to < slice.len() && slice[edge.to] && edge.from < cert.facts.len() {
            let mut f = 0;
            while f < cert.facts[edge.from].len()
                invariant edge.from < cert.facts.len(), f <= cert.facts@[edge.from as int].len(),
                decreases cert.facts@[edge.from as int].len() - f,
            {
                let length = cert.facts[edge.from][f].path.len();
                let width = if length < 12 { 12 } else { length };
                if !charge(&mut left, 1) || !product(&mut left, 2, width)
                    || !product(&mut left, edge.steps.len(), width)
                    || !charge(&mut left, edge.steps.len()) { return false; }
                f += 1;
            }
        }
        e += 1;
    }
    true
}

}
