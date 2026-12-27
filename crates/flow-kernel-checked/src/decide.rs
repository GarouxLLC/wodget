//! FG-05 composed rule decision over the real sink roots of a slice.
//!
//! A positive answer carries a checked finite derivation to a queried sink, a
//! negative answer carries a checked certificate exclusion for every source at
//! every queried sink, and every other outcome (malformed input, rejected
//! claim, budget exhaustion) is `Incomplete`. Claims and certificates are
//! untrusted solver output; no semantic precondition is placed on callers.
#[allow(unused_imports)] // Lemmas are proof-only and erased by ordinary Cargo.
use crate::soundness::*;
use crate::{certificate::*, model::*, transfer::*, witness::*};
use vstd::prelude::*;

verus! {

/// One sink probe: a node and the value path read there.
pub struct Query {
    pub node: usize,
    pub probe: Vec<Segment>,
}

/// An untrusted positive claim: `witness` reaches `queries[query]`.
pub struct Claim {
    pub query: usize,
    pub witness: Witness,
}

/// One propagation: the sink roots its slice was computed for, its seeds,
/// the slice and the candidate certificate.
pub struct Run {
    pub roots: Vec<usize>,
    pub seeds: Vec<Seed>,
    pub slice: Vec<bool>,
    pub cert: Certificate,
}

/// One rule: its sink probes, whether its source element was unseen, and
/// untrusted claims for the sink, `Lost` and `Unknown` arrivals.
pub struct RuleQuery {
    pub sinks: Vec<Query>,
    pub unseen: bool,
    pub sink_claim: Option<Claim>,
    pub lost_claim: Option<Claim>,
    pub unknown_claim: Option<Claim>,
}

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum Decision { Passed, Violated, Incomplete }

#[derive(Structural, PartialEq, Eq, Copy, Clone, Debug)]
pub enum Verdict { Passed, Violated, Unseen, Lost, Untraced, Incomplete }

pub open spec fn query_reaches(g: GraphView, seeds: Seq<SeedView>, q: Query, source: int,
    f: FactView) -> bool
{
    reachable(g, seeds, source, q.node as int, f) && compatible_spec(f.1, q.probe@)
}

/// No compatible fact of any source is reachable at the queried node.
pub open spec fn query_excluded(g: GraphView, seeds: Seq<SeedView>, q: Query) -> bool {
    forall|source: int, f: FactView| !(#[trigger] query_reaches(g, seeds, q, source, f))
}

pub open spec fn all_excluded(g: GraphView, seeds: Seq<SeedView>, queries: Seq<Query>) -> bool {
    forall|i: int| 0 <= i < queries.len() ==> query_excluded(g, seeds, #[trigger] queries[i])
}

/// Some compatible source fact reaches some queried node.
pub open spec fn flows(g: GraphView, seeds: Seq<SeedView>, queries: Seq<Query>) -> bool {
    exists|i: int, source: int, f: FactView|
        0 <= i < queries.len() && #[trigger] query_reaches(g, seeds, queries[i], source, f)
}

/// Slice-union locality: a queried node is a root of the slice.
pub open spec fn query_rooted(roots: Seq<usize>, slice: Seq<bool>, q: Query) -> bool {
    roots.contains(q.node) && q.node < slice.len() && slice[q.node as int]
}

pub open spec fn all_rooted(run: Run, queries: Seq<Query>) -> bool {
    forall|i: int| 0 <= i < queries.len() ==> query_rooted(run.roots@, run.slice@, #[trigger] queries[i])
}

pub open spec fn run_checked(g: GraphView, run: Run) -> bool {
    slice_closed(g, roots_view(run.roots), run.slice@)
        && solution_closed(g, seeds_view(run.seeds), run.slice@, held_view(run.cert))
}

pub open spec fn unknown_checked(g: GraphView, unknown: Option<&Run>) -> bool {
    match unknown { Some(u) => run_checked(g, *u), None => true }
}

/// The checked run excludes every query, each at a root of its slice.
pub open spec fn clear(g: GraphView, run: Run, queries: Seq<Query>) -> bool {
    run_checked(g, run) && all_rooted(run, queries) && all_excluded(g, seeds_view(run.seeds), queries)
}

pub open spec fn decision_sound(g: GraphView, run: Run, queries: Seq<Query>, d: Decision) -> bool {
    match d {
        Decision::Passed => clear(g, run, queries),
        Decision::Violated => graph_well_formed(g) && flows(g, seeds_view(run.seeds), queries),
        Decision::Incomplete => true,
    }
}

/// The rule gating order: a found flow decides; then an unseen source; then
/// a source fact written to `Lost`; then `Unknown` reaching a sink; and a
/// rule passes only when every one of these is excluded.
pub open spec fn verdict_sound(g: GraphView, source: Run, lost: Seq<Query>, unknown: Option<&Run>,
    rule: RuleQuery, v: Verdict) -> bool
{
    let sinks = rule.sinks@;
    let seeds = seeds_view(source.seeds);
    match v {
        Verdict::Passed => !rule.unseen && clear(g, source, sinks) && clear(g, source, lost)
            && match unknown { Some(u) => clear(g, *u, sinks), None => true },
        Verdict::Violated => graph_well_formed(g) && flows(g, seeds, sinks),
        Verdict::Unseen => rule.unseen && clear(g, source, sinks),
        Verdict::Lost => !rule.unseen && clear(g, source, sinks)
            && graph_well_formed(g) && flows(g, seeds, lost),
        Verdict::Untraced => !rule.unseen && clear(g, source, sinks) && clear(g, source, lost)
            && match unknown {
                Some(u) => graph_well_formed(g) && flows(g, seeds_view(u.seeds), sinks),
                None => false,
            },
        Verdict::Incomplete => true,
    }
}

fn contains_node(roots: &Vec<usize>, node: usize) -> (found: bool)
    ensures found == roots@.contains(node),
{
    let mut i = 0;
    while i < roots.len()
        invariant i <= roots.len(), forall|j: int| 0 <= j < i ==> #[trigger] roots@[j] != node,
        decreases roots.len() - i,
    {
        if roots[i] == node {
            proof { assert(roots@[i as int] == node); }
            return true;
        }
        i += 1;
    }
    false
}

/// FG-03 for every source of the run at one rooted query.
fn query_excluded_exec(graph: &Graph, run: &Run, q: &Query) -> (excluded: bool)
    requires run_checked(graph@, *run),
    ensures
        excluded ==> query_rooted(run.roots@, run.slice@, *q)
            && query_excluded(graph@, seeds_view(run.seeds), *q),
{
    if q.node >= graph.nodes || q.node >= run.slice.len() || !run.slice[q.node]
        || !contains_node(&run.roots, q.node) {
        return false;
    }
    let mut s = 0;
    while s < run.seeds.len()
        invariant
            s <= run.seeds.len(), run_checked(graph@, *run),
            q.node < run.slice.len(), run.slice@[q.node as int],
            forall|source: int, f: FactView| 0 <= source < s
                ==> !(#[trigger] query_reaches(graph@, seeds_view(run.seeds), *q, source, f)),
        decreases run.seeds.len() - s,
    {
        if !excludes(&run.cert, q.node, s, &q.probe) { return false; }
        proof {
            graph_exclusion(graph@, seeds_view(run.seeds), s as int, q.node as int, q.probe@,
                roots_view(run.roots), run.slice@, held_view(run.cert));
        }
        s += 1;
    }
    proof {
        assert forall|source: int, f: FactView|
            !(#[trigger] query_reaches(graph@, seeds_view(run.seeds), *q, source, f)) by {
            if query_reaches(graph@, seeds_view(run.seeds), *q, source, f) {
                reachable_source_bound(graph@, seeds_view(run.seeds), source, q.node as int, f);
            }
        }
    }
    true
}

/// FG-04 plus probe compatibility: the claimed witness really reaches the
/// claimed query with a compatible fact.
fn claim_checks(graph: &Graph, seeds: &Vec<Seed>, queries: &Vec<Query>, claim: &Claim,
    work_limit: usize) -> (ok: bool)
    ensures ok ==> graph_well_formed(graph@) && flows(graph@, seeds_view(*seeds), queries@),
{
    if claim.query >= queries.len() { return false; }
    let q = &queries[claim.query];
    if claim.witness.node != q.node { return false; }
    match check_witness(graph, seeds, &claim.witness, work_limit) {
        Check::Accepted => {},
        _ => { return false; },
    }
    if !compatible(&claim.witness.fact.path, &q.probe) { return false; }
    proof {
        assert(query_reaches(graph@, seeds_view(*seeds), queries@[claim.query as int],
            claim.witness.source as int, claim.witness.fact@));
    }
    true
}

fn decide_checked(graph: &Graph, run: &Run, queries: &Vec<Query>, claim: &Option<Claim>,
    work_limit: usize) -> (d: Decision)
    requires run_checked(graph@, *run),
    ensures decision_sound(graph@, *run, queries@, d),
{
    match claim {
        Some(c) => {
            if claim_checks(graph, &run.seeds, queries, c, work_limit) { Decision::Violated }
            else { Decision::Incomplete }
        },
        None => {
            let mut i = 0;
            while i < queries.len()
                invariant
                    i <= queries.len(), run_checked(graph@, *run),
                    forall|j: int| 0 <= j < i ==> query_rooted(run.roots@, run.slice@, #[trigger] queries@[j])
                        && query_excluded(graph@, seeds_view(run.seeds), queries@[j]),
                decreases queries.len() - i,
            {
                if !query_excluded_exec(graph, run, &queries[i]) { return Decision::Incomplete; }
                i += 1;
            }
            Decision::Passed
        },
    }
}

/// FG-05 single-run decision. `Passed` excludes every compatible reachable
/// source fact at every queried root; `Violated` has a checked derivation.
/// An empty query list is vacuously `Passed` (`all_excluded` over no query);
/// this matches the existing C1 treatment of a `HostEffect` sink without place
/// semantics, which lowers to no probe. `work_limit` bounds each `check` and
/// `check_witness` invocation separately (FG-07 is per invocation).
pub fn decide(graph: &Graph, run: &Run, queries: &Vec<Query>, claim: &Option<Claim>,
    work_limit: usize) -> (d: Decision)
    ensures decision_sound(graph@, *run, queries@, d),
{
    match check(graph, &run.roots, &run.seeds, &run.slice, &run.cert, work_limit) {
        Check::Accepted => decide_checked(graph, run, queries, claim, work_limit),
        _ => Decision::Incomplete,
    }
}

fn decide_rule(graph: &Graph, source: &Run, lost: &Vec<Query>, unknown: Option<&Run>,
    rule: &RuleQuery, work_limit: usize) -> (v: Verdict)
    requires run_checked(graph@, *source), unknown_checked(graph@, unknown),
    ensures verdict_sound(graph@, *source, lost@, unknown, *rule, v),
{
    match decide_checked(graph, source, &rule.sinks, &rule.sink_claim, work_limit) {
        Decision::Violated => { return Verdict::Violated; },
        Decision::Incomplete => { return Verdict::Incomplete; },
        Decision::Passed => {},
    }
    if rule.unseen { return Verdict::Unseen; }
    match decide_checked(graph, source, lost, &rule.lost_claim, work_limit) {
        Decision::Violated => { return Verdict::Lost; },
        Decision::Incomplete => { return Verdict::Incomplete; },
        Decision::Passed => {},
    }
    match unknown {
        None => Verdict::Passed,
        Some(u) => match decide_checked(graph, u, &rule.sinks, &rule.unknown_claim, work_limit) {
            Decision::Violated => Verdict::Untraced,
            Decision::Incomplete => Verdict::Incomplete,
            Decision::Passed => Verdict::Passed,
        },
    }
}

/// FG-05 composed decision of every rule sharing one source. Both the source
/// run and the optional `Unknown` run are checked once, before any rule.
/// A rule with no sink probe is vacuously cleared at its sinks, as in `decide`.
/// `work_limit` is passed in full to every `check`/`check_witness` call made
/// here: FG-07 bounds each invocation, not their aggregate, and the exclusion
/// scans of accepted certificates are not charged against it.
pub fn decide_rules(graph: &Graph, source: &Run, lost: &Vec<Query>, unknown: Option<&Run>,
    rules: &Vec<RuleQuery>, work_limit: usize) -> (verdicts: Vec<Verdict>)
    ensures
        verdicts.len() == rules.len(),
        forall|i: int| 0 <= i < rules.len()
            ==> #[trigger] verdict_sound(graph@, *source, lost@, unknown, rules@[i], verdicts@[i]),
{
    let checked = match check(graph, &source.roots, &source.seeds, &source.slice, &source.cert, work_limit) {
        Check::Accepted => match unknown {
            None => true,
            Some(u) => matches!(check(graph, &u.roots, &u.seeds, &u.slice, &u.cert, work_limit), Check::Accepted),
        },
        _ => false,
    };
    let mut verdicts: Vec<Verdict> = Vec::new();
    let mut i = 0;
    while i < rules.len()
        invariant
            i <= rules.len(), verdicts.len() == i,
            checked ==> run_checked(graph@, *source) && unknown_checked(graph@, unknown),
            forall|j: int| 0 <= j < i
                ==> #[trigger] verdict_sound(graph@, *source, lost@, unknown, rules@[j], verdicts@[j]),
        decreases rules.len() - i,
    {
        let v = if checked { decide_rule(graph, source, lost, unknown, &rules[i], work_limit) }
            else { Verdict::Incomplete };
        let ghost prior = verdicts@;
        verdicts.push(v);
        proof {
            assert forall|j: int| 0 <= j < i + 1
                implies #[trigger] verdict_sound(graph@, *source, lost@, unknown, rules@[j], verdicts@[j]) by {
                if j < i { assert(verdicts@[j] == prior[j]); }
            }
        }
        i += 1;
    }
    verdicts
}

}
