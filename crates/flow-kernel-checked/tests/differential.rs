//! Independent bounded oracle: tuples and immutable path construction, no
//! checker helper or production solver is used to compute expected results.
use flow_kernel_checked::{
    certificate::{check, Certificate, Check},
    model::*,
    transfer,
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Value {
    source: usize,
    path: Vec<(u8, usize)>,
    control: bool,
}
fn atom(segment: Segment) -> (u8, usize) {
    match segment {
        Segment::Field(n) => (0, n),
        Segment::Each => (1, 0),
        Segment::Variant(n) => (2, n),
    }
}
fn segment(atom: (u8, usize)) -> Segment {
    match atom.0 {
        0 => Segment::Field(atom.1),
        1 => Segment::Each,
        _ => Segment::Variant(atom.1),
    }
}
fn ordinary(value: &Value) -> Fact {
    Fact {
        seed: value.source,
        path: value.path.iter().copied().map(segment).collect(),
        control: value.control,
    }
}
fn observed(value: Fact) -> Value {
    Value {
        source: value.seed,
        path: value.path.into_iter().map(atom).collect(),
        control: value.control,
    }
}
fn oracle(value: &Value, steps: &[Step]) -> Option<Value> {
    steps.iter().try_fold(value.clone(), |value, step| {
        let path = match step {
            Step::Select(selected) => match value.path.first() {
                None => vec![],
                Some(first) if *first == atom(*selected) => {
                    value.path.iter().skip(1).copied().collect()
                }
                Some(first) if first.0 == atom(*selected).0 => return None,
                Some(_) => vec![],
            },
            Step::Wrap(parent) => std::iter::once(atom(*parent))
                .chain(value.path.iter().copied())
                .take(12)
                .collect(),
            Step::Flatten | Step::Control => vec![],
            Step::Whole if value.path.is_empty() => vec![],
            Step::Whole => return None,
        };
        Some(Value {
            source: value.source,
            path,
            control: value.control || matches!(step, Step::Control),
        })
    })
}
fn alphabet() -> Vec<Step> {
    let mut steps = vec![Step::Flatten, Step::Whole, Step::Control];
    for s in [
        Segment::Field(0),
        Segment::Field(1),
        Segment::Each,
        Segment::Variant(0),
        Segment::Variant(1),
    ] {
        steps.extend([Step::Select(s), Step::Wrap(s)]);
    }
    steps
}

#[test]
fn all_transfers_order_shapes_control_and_widening_match_independent_oracle() {
    let symbols = [(0, 0), (0, 1), (1, 0), (2, 0), (2, 1)];
    let mut paths = vec![vec![]];
    for a in symbols {
        paths.push(vec![a]);
        for b in symbols {
            paths.push(vec![a, b]);
        }
    }
    for length in [11, 12, 13, 32] {
        for offset in 0..symbols.len() {
            paths.push(
                (0..length)
                    .map(|i| symbols[(i + offset) % symbols.len()])
                    .collect(),
            );
        }
    }
    let steps = alphabet();
    let mut cases = 0;
    for path in &paths {
        for source in [0, 2] {
            for control in [false, true] {
                let value = Value {
                    source,
                    path: path.clone(),
                    control,
                };
                for first in &steps {
                    for second in &steps {
                        let operations = vec![*first, *second];
                        assert_eq!(
                            transfer::transfer(ordinary(&value), &operations).map(observed),
                            oracle(&value, &operations),
                            "{value:?} {operations:?}"
                        );
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 34_476);
    for a in &paths {
        for b in &paths {
            let expected = a
                .iter()
                .zip(b)
                .find(|(x, y)| x != y)
                .is_none_or(|(x, y)| x.0 != y.0);
            assert_eq!(
                transfer::compatible(
                    &a.iter().copied().map(segment).collect(),
                    &b.iter().copied().map(segment).collect()
                ),
                expected
            );
        }
    }
}

#[test]
fn larger_generated_graphs_accept_independent_closure_and_reject_lost_seeds() {
    let alphabet = alphabet();
    for phase in 0..13 {
        let mut graph = Graph {
            nodes: 128,
            edges: vec![Edge {
                from: 0,
                to: 0,
                steps: vec![Step::Control],
            }],
        };
        for from in 0..128 {
            for stride in [1, 7] {
                if from + stride < 128 {
                    graph.edges.push(Edge {
                        from,
                        to: from + stride,
                        steps: vec![alphabet[(from + phase + stride) % alphabet.len()]],
                    });
                }
            }
        }
        let seeds = vec![
            Seed {
                node: 0,
                path: vec![Segment::Field(0)],
            },
            Seed {
                node: 31,
                path: vec![Segment::Variant(1)],
            },
        ];
        let mut held = vec![BTreeSet::new(); graph.nodes];
        for (source, seed) in seeds.iter().enumerate() {
            held[seed.node].insert(Value {
                source,
                path: seed.path.iter().copied().map(atom).collect(),
                control: false,
            });
        }
        loop {
            let mut additions = Vec::new();
            for edge in &graph.edges {
                for value in &held[edge.from] {
                    if let Some(next) = oracle(value, &edge.steps) {
                        if !held[edge.to].contains(&next) {
                            additions.push((edge.to, next));
                        }
                    }
                }
            }
            if additions.is_empty() {
                break;
            }
            for (node, value) in additions {
                held[node].insert(value);
            }
        }
        let rows: Vec<Vec<Value>> = held.into_iter().map(|s| s.into_iter().collect()).collect();
        let mut cert = Certificate {
            facts: rows
                .iter()
                .map(|row| row.iter().map(ordinary).collect())
                .collect(),
            seed_slots: seeds
                .iter()
                .enumerate()
                .map(|(source, seed)| {
                    rows[seed.node]
                        .iter()
                        .position(|v| {
                            v.source == source
                                && !v.control
                                && v.path == seed.path.iter().copied().map(atom).collect::<Vec<_>>()
                        })
                        .unwrap()
                })
                .collect(),
            edge_slots: graph
                .edges
                .iter()
                .map(|edge| {
                    rows[edge.from]
                        .iter()
                        .map(|v| {
                            oracle(v, &edge.steps)
                                .map(|next| rows[edge.to].binary_search(&next).unwrap())
                        })
                        .collect()
                })
                .collect(),
        };
        assert_eq!(
            check(
                &graph,
                &vec![127],
                &seeds,
                &vec![true; 128],
                &cert,
                100_000_000
            ),
            Check::Accepted
        );
        cert.seed_slots[0] = usize::MAX;
        assert_eq!(
            check(
                &graph,
                &vec![127],
                &seeds,
                &vec![true; 128],
                &cert,
                100_000_000
            ),
            Check::Rejected
        );
    }
}
