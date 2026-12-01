use flow_kernel_checked::{
    certificate::{check, excludes, Certificate, Check},
    model::*,
    witness::{check_witness, Witness},
};

fn f(source: usize, control: bool) -> Fact {
    Fact {
        seed: source,
        path: vec![],
        control,
    }
}

/// Independent finite-state transitive-closure oracle. States are
/// (node, source, control-bit), edges are identity or Control. It never calls
/// checker transfer, membership, slice, solving or witness functions.
#[test]
fn all_512_three_vertex_graphs_with_identity_and_control_edges() {
    for mask in 0_u16..512 {
        for control_edges in [false, true] {
            let mut graph = Graph {
                nodes: 3,
                edges: vec![],
            };
            for from in 0..3 {
                for to in 0..3 {
                    let bit = from * 3 + to;
                    if mask & (1 << bit) != 0 {
                        graph.edges.push(Edge {
                            from,
                            to,
                            steps: if control_edges && bit % 2 == 0 {
                                vec![Step::Control]
                            } else {
                                vec![]
                            },
                        });
                    }
                }
            }
            let seeds = vec![
                Seed {
                    node: 0,
                    path: vec![],
                },
                Seed {
                    node: 1,
                    path: vec![],
                },
            ];
            let mut reachable = [[[false; 2]; 2]; 3];
            reachable[0][0][0] = true;
            reachable[1][1][0] = true;
            loop {
                let before = reachable;
                for edge in &graph.edges {
                    for source in 0..2 {
                        for control in 0..2 {
                            if before[edge.from][source][control] {
                                reachable[edge.to][source]
                                    [if edge.steps.is_empty() { control } else { 1 }] = true;
                            }
                        }
                    }
                }
                if before == reachable {
                    break;
                }
            }
            let mut facts: Vec<Vec<Fact>> = (0..3).map(|_| vec![]).collect();
            for (node, node_reach) in reachable.iter().enumerate() {
                for (source, source_reach) in node_reach.iter().enumerate() {
                    for (control, &present) in source_reach.iter().enumerate() {
                        if present {
                            facts[node].push(f(source, control == 1));
                        }
                    }
                }
            }
            let mut seed_slots = vec![];
            for (source, seed) in seeds.iter().enumerate() {
                seed_slots.push(
                    facts[seed.node]
                        .iter()
                        .position(|f| f.seed == source && !f.control)
                        .unwrap(),
                );
            }
            let edge_slots = graph
                .edges
                .iter()
                .map(|edge| {
                    facts[edge.from]
                        .iter()
                        .map(|fact| {
                            let control = fact.control || !edge.steps.is_empty();
                            Some(
                                facts[edge.to]
                                    .iter()
                                    .position(|f| f.seed == fact.seed && f.control == control)
                                    .unwrap(),
                            )
                        })
                        .collect()
                })
                .collect();
            let cert = Certificate {
                facts,
                seed_slots,
                edge_slots,
            };
            assert_eq!(
                check(
                    &graph,
                    &vec![0, 1, 2],
                    &seeds,
                    &vec![true; 3],
                    &cert,
                    1_000_000
                ),
                Check::Accepted
            );
            for (node, node_reach) in reachable.iter().enumerate() {
                for (source, source_reach) in node_reach.iter().enumerate() {
                    assert_eq!(
                        excludes(&cert, node, source, &vec![]),
                        !source_reach.iter().any(|v| *v)
                    );
                }
            }
        }
    }
}

fn chain() -> (Graph, Vec<Seed>, Certificate) {
    (
        Graph {
            nodes: 2,
            edges: vec![Edge {
                from: 0,
                to: 1,
                steps: vec![Step::Control],
            }],
        },
        vec![Seed {
            node: 0,
            path: vec![],
        }],
        Certificate {
            facts: vec![vec![f(0, false)], vec![f(0, true)]],
            seed_slots: vec![0],
            edge_slots: vec![vec![Some(0)]],
        },
    )
}

#[test]
fn missing_seeds_propagation_wrong_direction_and_exhaustion_never_pass() {
    let (mut graph, seeds, mut cert) = chain();
    let roots = vec![1];
    let slice = vec![true, true];
    assert_eq!(
        check(&graph, &roots, &seeds, &slice, &cert, 0),
        Check::Exhausted
    );
    cert.seed_slots[0] = 1;
    assert_eq!(
        check(&graph, &roots, &seeds, &slice, &cert, 1000),
        Check::Rejected
    );
    cert.seed_slots[0] = 0;
    cert.facts[1][0].control = false;
    assert_eq!(
        check(&graph, &roots, &seeds, &slice, &cert, 1000),
        Check::Rejected
    );
    cert.facts[1][0].control = true;
    cert.edge_slots[0][0] = Some(usize::MAX);
    assert_eq!(
        check(&graph, &roots, &seeds, &slice, &cert, 1000),
        Check::Rejected
    );
    cert.edge_slots[0][0] = Some(0);
    assert_eq!(
        check(&graph, &roots, &seeds, &vec![false, true], &cert, 1000),
        Check::Rejected
    );
    graph.edges[0].from = 1;
    graph.edges[0].to = 0;
    assert_eq!(
        check(&graph, &roots, &seeds, &slice, &cert, 1000),
        Check::Rejected
    );
}

#[test]
fn positive_witnesses_require_seed_identity_direction_order_and_endpoint() {
    let (graph, seeds, _) = chain();
    let mut witness = Witness {
        source: 0,
        node: 1,
        fact: f(0, true),
        edges: vec![0],
    };
    assert_eq!(
        check_witness(&graph, &seeds, &witness, 1000),
        Check::Accepted
    );
    assert_eq!(check_witness(&graph, &seeds, &witness, 0), Check::Exhausted);
    witness.source = 1;
    assert_eq!(
        check_witness(&graph, &seeds, &witness, 1000),
        Check::Rejected
    );
    witness.source = 0;
    witness.fact.seed = 1;
    assert_eq!(
        check_witness(&graph, &seeds, &witness, 1000),
        Check::Rejected
    );
    witness.fact.seed = 0;
    witness.edges.push(0);
    assert_eq!(
        check_witness(&graph, &seeds, &witness, 1000),
        Check::Rejected
    );
    witness.edges.clear();
    witness.node = 0;
    witness.fact = f(0, false);
    assert_eq!(
        check_witness(&graph, &seeds, &witness, 1000),
        Check::Accepted
    );
    witness.node = 1;
    assert_eq!(
        check_witness(&graph, &seeds, &witness, 1000),
        Check::Rejected
    );
}

#[test]
fn conservative_extra_facts_do_not_establish_a_positive_witness() {
    let graph = Graph {
        nodes: 2,
        edges: vec![],
    };
    let seeds = vec![Seed {
        node: 0,
        path: vec![],
    }];
    let cert = Certificate {
        facts: vec![vec![f(0, false)], vec![f(0, false)]],
        seed_slots: vec![0],
        edge_slots: vec![],
    };
    assert_eq!(
        check(&graph, &vec![1], &seeds, &vec![true, true], &cert, 1000),
        Check::Accepted
    );
    assert!(!excludes(&cert, 1, 0, &vec![]));
    assert_eq!(
        check_witness(
            &graph,
            &seeds,
            &Witness {
                source: 0,
                node: 1,
                fact: f(0, false),
                edges: vec![]
            },
            1000
        ),
        Check::Rejected
    );
    // Removing a real lowering edge can produce this valid disconnected graph.
    // The theorem applies to this supplied graph, not to missing browser paths.
}
