//! FG-05 composed decision tests: positive, negative, malformed, incompatible
//! witness, slice-root locality, Lost/Unknown/Unseen gating and exhaustion.
mod common;
use common::*;
use flow_kernel_checked::{
    decide::{decide, decide_rules, Claim, Decision, Query, RuleQuery, Verdict},
    model::*,
};

const F1: Segment = Segment::Field(1);
const F7: Segment = Segment::Field(7);
const F8: Segment = Segment::Field(8);
const LIMIT: usize = 1_000_000;

/// 0 (source) -> 1 -> 2 (sink) selecting field 1 of the seed path [1, 7].
fn chain() -> Graph {
    Graph {
        nodes: 3,
        edges: vec![edge(0, 1, vec![]), edge(1, 2, vec![Step::Select(F1)])],
    }
}

fn source_seeds() -> Vec<Seed> {
    vec![seed(0, vec![F1, F7])]
}

fn arrival_claim(query: usize) -> Option<Claim> {
    Some(claim(query, 0, 2, fact(0, vec![F7], false), vec![0, 1]))
}

#[test]
fn passed_requires_exclusion_at_every_rooted_query() {
    let graph = chain();
    let run = run(&graph, &[2], source_seeds());
    assert_eq!(
        decide(&graph, &run, &vec![query(2, vec![F8])], &None, LIMIT),
        Decision::Passed
    );
    // An empty query set is vacuously excluded but still needs a checked run.
    assert_eq!(
        decide(&graph, &run, &vec![], &None, LIMIT),
        Decision::Passed
    );
    // A compatible reachable fact cannot be excluded.
    assert_eq!(
        decide(&graph, &run, &vec![query(2, vec![F7])], &None, LIMIT),
        Decision::Incomplete
    );
    assert_eq!(
        decide(&graph, &run, &vec![query(2, vec![])], &None, LIMIT),
        Decision::Incomplete
    );
    // Different structural kinds are conservatively compatible.
    assert_eq!(
        decide(
            &graph,
            &run,
            &vec![query(2, vec![Segment::Variant(8)])],
            &None,
            LIMIT
        ),
        Decision::Incomplete
    );
}

#[test]
fn queries_must_be_real_sink_roots_inside_the_slice() {
    let graph = chain();
    let run = run(&graph, &[2], source_seeds());
    // Node 1 is in the backward slice of 2 but is not a sink root.
    assert_eq!(
        decide(&graph, &run, &vec![query(1, vec![F8])], &None, LIMIT),
        Decision::Incomplete
    );
    assert_eq!(
        decide(&graph, &run, &vec![query(9, vec![])], &None, LIMIT),
        Decision::Incomplete
    );
    // A root outside its own slice fails FG-01 before any query.
    let mut shrunk = run;
    shrunk.slice[2] = false;
    shrunk.cert = solve(&graph, &shrunk.seeds, &shrunk.slice);
    assert_eq!(
        decide(&graph, &shrunk, &vec![query(2, vec![F8])], &None, LIMIT),
        Decision::Incomplete
    );
    let mut bogus = common::run(&graph, &[2], source_seeds());
    bogus.roots = vec![7];
    assert_eq!(
        decide(&graph, &bogus, &vec![], &None, LIMIT),
        Decision::Incomplete
    );
}

#[test]
fn violated_requires_a_checked_compatible_witness() {
    let graph = chain();
    let run = run(&graph, &[2], source_seeds());
    let sinks = vec![query(2, vec![F7])];
    assert_eq!(
        decide(&graph, &run, &sinks, &arrival_claim(0), LIMIT),
        Decision::Violated
    );
    // Wrong edges, wrong query index, wrong node, wrong fact or wrong source.
    for bad in [
        claim(0, 0, 2, fact(0, vec![F7], false), vec![1]),
        claim(0, 0, 2, fact(0, vec![F7], false), vec![0]),
        claim(1, 0, 2, fact(0, vec![F7], false), vec![0, 1]),
        claim(0, 0, 1, fact(0, vec![F1, F7], false), vec![0]),
        claim(0, 0, 2, fact(0, vec![F8], false), vec![0, 1]),
        claim(0, 0, 2, fact(0, vec![F7], true), vec![0, 1]),
        claim(0, 1, 2, fact(1, vec![F7], false), vec![0, 1]),
        claim(0, 0, 2, fact(0, vec![F7], false), vec![0, 9]),
    ] {
        assert_eq!(
            decide(&graph, &run, &sinks, &Some(bad), LIMIT),
            Decision::Incomplete
        );
    }
    // A real derivation whose fact is incompatible with the probe.
    assert_eq!(
        decide(
            &graph,
            &run,
            &vec![query(2, vec![F8])],
            &arrival_claim(0),
            LIMIT
        ),
        Decision::Incomplete
    );
}

#[test]
fn malformed_certificates_and_exhaustion_are_incomplete() {
    let graph = chain();
    let sinks = vec![query(2, vec![F8])];
    let good = run(&graph, &[2], source_seeds());
    for limit in [0, 1, 5, 20] {
        assert_eq!(
            decide(&graph, &good, &sinks, &None, limit),
            Decision::Incomplete
        );
        assert_eq!(
            decide(
                &graph,
                &good,
                &vec![query(2, vec![F7])],
                &arrival_claim(0),
                limit
            ),
            Decision::Incomplete
        );
    }
    let mut missing = run(&graph, &[2], source_seeds());
    missing.cert.facts[2].clear();
    assert_eq!(
        decide(&graph, &missing, &sinks, &None, LIMIT),
        Decision::Incomplete
    );
    let mut short = run(&graph, &[2], source_seeds());
    short.cert.facts.pop();
    assert_eq!(
        decide(&graph, &short, &sinks, &None, LIMIT),
        Decision::Incomplete
    );
    let mut bad_seed = run(&graph, &[2], source_seeds());
    bad_seed.seeds[0].node = 3;
    assert_eq!(
        decide(&graph, &bad_seed, &sinks, &None, LIMIT),
        Decision::Incomplete
    );
}

/// 0 source, 1 mid, 2 sink, 3 Lost, 4 Unknown.
fn gated(lost_edge: bool) -> Graph {
    let mut edges = vec![
        edge(0, 1, vec![]),
        edge(1, 2, vec![Step::Select(F1)]),
        edge(4, 2, vec![]),
    ];
    if lost_edge {
        edges.push(edge(1, 3, vec![]));
    }
    Graph { nodes: 5, edges }
}

fn rule(sinks: Vec<Query>, unseen: bool, claims: [Option<Claim>; 3]) -> RuleQuery {
    let [sink_claim, lost_claim, unknown_claim] = claims;
    RuleQuery {
        sinks,
        unseen,
        sink_claim,
        lost_claim,
        unknown_claim,
    }
}

#[test]
fn rule_gating_follows_violation_unseen_lost_unknown_order() {
    let graph = gated(true);
    let source = run(&graph, &[2, 3], source_seeds());
    let unknown = run(&graph, &[2], vec![seed(4, vec![])]);
    let lost = vec![query(3, vec![])];
    let lost_claim = || Some(claim(0, 0, 3, fact(0, vec![F1, F7], false), vec![0, 3]));
    let rules = vec![
        // A checked flow decides whatever else is unknown.
        rule(
            vec![query(2, vec![F7])],
            true,
            [arrival_claim(0), None, None],
        ),
        // Unseen only after the sink is excluded.
        rule(vec![query(2, vec![F8])], true, [None, None, None]),
        // Lost only with a checked arrival at the Lost node.
        rule(vec![query(2, vec![F8])], false, [None, lost_claim(), None]),
        // Without that claim Lost cannot be excluded.
        rule(vec![query(2, vec![F8])], false, [None, None, None]),
        // Unseen cannot hide a sink that is not excluded.
        rule(vec![query(2, vec![F7])], true, [None, None, None]),
    ];
    let verdicts = decide_rules(&graph, &source, &lost, Some(&unknown), &rules, LIMIT);
    assert_eq!(
        verdicts,
        vec![
            Verdict::Violated,
            Verdict::Unseen,
            Verdict::Lost,
            Verdict::Incomplete,
            Verdict::Incomplete,
        ]
    );
}

#[test]
fn unknown_gating_and_passed() {
    let graph = gated(false);
    let source = run(&graph, &[2, 3], source_seeds());
    let unknown = run(&graph, &[2], vec![seed(4, vec![])]);
    let lost = vec![query(3, vec![])];
    let untraced = || Some(claim(0, 0, 2, fact(0, vec![], false), vec![2]));
    let rules = vec![
        rule(vec![query(2, vec![F8])], false, [None, None, untraced()]),
        rule(vec![query(2, vec![F8])], false, [None, None, None]),
        // An unknown claim cannot be satisfied by a source-run witness.
        rule(
            vec![query(2, vec![F8])],
            false,
            [
                None,
                None,
                Some(claim(0, 0, 2, fact(0, vec![F7], false), vec![0, 1])),
            ],
        ),
    ];
    assert_eq!(
        decide_rules(&graph, &source, &lost, Some(&unknown), &rules, LIMIT),
        vec![Verdict::Untraced, Verdict::Incomplete, Verdict::Incomplete]
    );
    // Without an Unknown run, the same rule passes; the Lost node is clear.
    assert_eq!(
        decide_rules(
            &graph,
            &source,
            &lost,
            None,
            &vec![rule(vec![query(2, vec![F8])], false, [None, None, None])],
            LIMIT
        ),
        vec![Verdict::Passed]
    );
    // The Unknown run must hold every rule sink as a root.
    let unrooted = run(&graph, &[], vec![seed(4, vec![])]);
    assert_eq!(
        decide_rules(
            &graph,
            &source,
            &lost,
            Some(&unrooted),
            &vec![rule(vec![query(2, vec![F8])], false, [None, None, None])],
            LIMIT
        ),
        vec![Verdict::Incomplete]
    );
    // The Lost node must be a root of the source run.
    let lost_unrooted = run(&graph, &[2], source_seeds());
    assert_eq!(
        decide_rules(
            &graph,
            &lost_unrooted,
            &lost,
            None,
            &vec![rule(vec![query(2, vec![F8])], false, [None, None, None])],
            LIMIT
        ),
        vec![Verdict::Incomplete]
    );
}

#[test]
fn unchecked_runs_and_exhaustion_make_every_rule_incomplete() {
    let graph = gated(false);
    let mut source = run(&graph, &[2, 3], source_seeds());
    let unknown = run(&graph, &[2], vec![seed(4, vec![])]);
    let lost = vec![query(3, vec![])];
    let rules = vec![
        rule(vec![query(2, vec![F8])], false, [None, None, None]),
        rule(
            vec![query(2, vec![F7])],
            false,
            [arrival_claim(0), None, None],
        ),
    ];
    for limit in [0, 3, 30] {
        assert_eq!(
            decide_rules(&graph, &source, &lost, None, &rules, limit),
            vec![Verdict::Incomplete, Verdict::Incomplete]
        );
    }
    let mut broken_unknown = run(&graph, &[2], vec![seed(4, vec![])]);
    broken_unknown.cert.facts[2].clear();
    assert_eq!(
        decide_rules(&graph, &source, &lost, Some(&broken_unknown), &rules, LIMIT),
        vec![Verdict::Incomplete, Verdict::Incomplete]
    );
    assert_eq!(
        decide_rules(&graph, &source, &lost, Some(&unknown), &rules, LIMIT)[1],
        Verdict::Violated
    );
    source.cert.edge_slots.pop();
    assert_eq!(
        decide_rules(&graph, &source, &lost, Some(&unknown), &rules, LIMIT),
        vec![Verdict::Incomplete, Verdict::Incomplete]
    );
    assert!(decide_rules(&graph, &source, &lost, None, &vec![], LIMIT).is_empty());
}
