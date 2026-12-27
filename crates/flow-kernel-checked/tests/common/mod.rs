//! Shared synthetic fixtures: a least-solution oracle independent of the
//! checker's certificate and decision code (it uses only `transfer`).
#![allow(dead_code)]
use flow_kernel_checked::{
    certificate::Certificate,
    decide::{Claim, Query, Run},
    model::*,
    transfer::transfer,
    witness::Witness,
};

pub fn copy(f: &Fact) -> Fact {
    Fact {
        seed: f.seed,
        path: f.path.clone(),
        control: f.control,
    }
}

pub fn same(a: &Fact, b: &Fact) -> bool {
    a.seed == b.seed && a.control == b.control && a.path == b.path
}

/// Least solution inside `slice` plus exact lookup slots.
pub fn solve(graph: &Graph, seeds: &[Seed], slice: &[bool]) -> Certificate {
    let mut facts: Vec<Vec<Fact>> = (0..graph.nodes).map(|_| vec![]).collect();
    for (id, seed) in seeds.iter().enumerate() {
        if slice[seed.node] {
            facts[seed.node].push(Fact {
                seed: id,
                path: seed.path.clone(),
                control: false,
            });
        }
    }
    loop {
        let mut changed = false;
        for edge in &graph.edges {
            if !slice[edge.to] {
                continue;
            }
            let from: Vec<Fact> = facts[edge.from].iter().map(copy).collect();
            for f in from {
                if let Some(next) = transfer(f, &edge.steps) {
                    if !facts[edge.to].iter().any(|held| same(held, &next)) {
                        facts[edge.to].push(next);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    let seed_slots = seeds
        .iter()
        .enumerate()
        .map(|(id, seed)| {
            let want = Fact {
                seed: id,
                path: seed.path.clone(),
                control: false,
            };
            facts[seed.node]
                .iter()
                .position(|f| same(f, &want))
                .unwrap_or(usize::MAX)
        })
        .collect();
    let edge_slots = graph
        .edges
        .iter()
        .map(|edge| {
            if !slice[edge.to] {
                return vec![];
            }
            facts[edge.from]
                .iter()
                .map(|f| {
                    transfer(copy(f), &edge.steps)
                        .map(|next| facts[edge.to].iter().position(|h| same(h, &next)).unwrap())
                })
                .collect()
        })
        .collect();
    Certificate {
        facts,
        seed_slots,
        edge_slots,
    }
}

/// Backward slice of `roots`.
pub fn backward(graph: &Graph, roots: &[usize]) -> Vec<bool> {
    let mut slice = vec![false; graph.nodes];
    for root in roots {
        slice[*root] = true;
    }
    loop {
        let mut changed = false;
        for edge in &graph.edges {
            if slice[edge.to] && !slice[edge.from] {
                slice[edge.from] = true;
                changed = true;
            }
        }
        if !changed {
            return slice;
        }
    }
}

pub fn run(graph: &Graph, roots: &[usize], seeds: Vec<Seed>) -> Run {
    let slice = backward(graph, roots);
    let cert = solve(graph, &seeds, &slice);
    Run {
        roots: roots.to_vec(),
        seeds,
        slice,
        cert,
    }
}

pub fn query(node: usize, probe: Vec<Segment>) -> Query {
    Query { node, probe }
}

pub fn claim(query: usize, source: usize, node: usize, fact: Fact, edges: Vec<usize>) -> Claim {
    Claim {
        query,
        witness: Witness {
            source,
            node,
            fact,
            edges,
        },
    }
}

pub fn fact(seed: usize, path: Vec<Segment>, control: bool) -> Fact {
    Fact {
        seed,
        path,
        control,
    }
}

pub fn edge(from: usize, to: usize, steps: Vec<Step>) -> Edge {
    Edge { from, to, steps }
}

pub fn seed(node: usize, path: Vec<Segment>) -> Seed {
    Seed { node, path }
}
