//! Production bridge to the same-source verified graph checker.
//!
//! String interning, graph/certificate conversion and this Rust call wiring
//! remain unproved. The entire graph and every fact are preserved; no endpoint
//! projection or fallback success path is permitted. Tests exercise the bridge.
//! The interner table itself is admitted only through the verified FG-07
//! injectivity check, certificates are checked against the real sink roots
//! their slice was computed for, and every rule verdict must agree with the
//! verified FG-05 composed decision. Every encoded edge step list is rebuilt
//! by the verified FG-06 compactor before any checker sees it; the string-step
//! compaction done earlier during lowering remains C1.
use super::kernel::{Fact, Graph, Seed, Seg, Solution, Step};
use flow_kernel_checked::{
    certificate, decide as checked_decide, interning, model as checked,
    transfer as checked_transfer, witness as checked_witness,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Default)]
struct Encoding {
    ids: HashMap<String, usize>,
    names: Vec<String>,
}

impl Encoding {
    fn name(&mut self, name: &str) -> usize {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let id = self.ids.len();
        self.names.push(name.to_owned());
        self.ids.insert(name.to_owned(), id);
        id
    }
    /// The unverified map check below enforces that every name is assigned
    /// exactly one identifier and that the map and table agree. FG-07
    /// (`check_byte_table_injective`) then proves that no two distinct
    /// identifiers map to the same UTF-8 byte sequence, so one name is never
    /// split across two identifiers and falsely excluded as a distinct sibling.
    fn injective(&self) -> bool {
        if self.ids.len() != self.names.len()
            || self
                .ids
                .iter()
                .any(|(name, id)| self.names.get(*id) != Some(name))
        {
            return false;
        }
        let table: Vec<Vec<u8>> = self.names.iter().map(|n| n.as_bytes().to_vec()).collect();
        // The ordering is an untrusted certificate checked by FG-07.
        let mut order: Vec<usize> = (0..table.len()).collect();
        order.sort_by(|a, b| table[*a].cmp(&table[*b]));
        interning::check_byte_table_injective(&table, &order, crate::limits::flow_check_work())
            == certificate::Check::Accepted
    }
    fn segment(&mut self, segment: &Seg) -> checked::Segment {
        match segment {
            Seg::Field(name) => checked::Segment::Field(self.name(name)),
            Seg::Each => checked::Segment::Each,
            Seg::Variant(name) => checked::Segment::Variant(self.name(name)),
        }
    }
    fn path(&mut self, path: &[Seg]) -> Vec<checked::Segment> {
        path.iter().map(|s| self.segment(s)).collect()
    }
    fn steps(&mut self, steps: &[Step]) -> Vec<checked::Step> {
        steps
            .iter()
            .map(|s| match s {
                Step::Select(s) => checked::Step::Select(self.segment(s)),
                Step::Wrap(s) => checked::Step::Wrap(self.segment(s)),
                Step::Flatten => checked::Step::Flatten,
                Step::Whole => checked::Step::Whole,
                Step::Control => checked::Step::Control,
            })
            .collect()
    }
    fn fact(&mut self, fact: &Fact) -> checked::Fact {
        checked::Fact {
            seed: fact.seed,
            path: self.path(&fact.path),
            control: fact.control,
        }
    }
    #[cfg(test)]
    fn decoded(&self, fact: checked::Fact) -> Fact {
        Fact {
            seed: fact.seed,
            control: fact.control,
            path: fact
                .path
                .into_iter()
                .map(|s| match s {
                    checked::Segment::Field(id) => Seg::Field(self.names[id].clone()),
                    checked::Segment::Each => Seg::Each,
                    checked::Segment::Variant(id) => Seg::Variant(self.names[id].clone()),
                })
                .collect(),
        }
    }
    fn graph(&mut self, graph: &Graph) -> checked::Graph {
        checked::Graph {
            nodes: graph.nodes,
            edges: graph
                .edges
                .iter()
                .map(|edge| checked::Edge {
                    from: edge.from,
                    to: edge.to,
                    // FG-06: the verified compactor preserves `transfer` for
                    // every fact, so the solver's uncompacted edges and the
                    // checked graph agree on every propagated fact.
                    steps: checked_transfer::compact(&self.steps(&edge.steps)),
                })
                .collect(),
        }
    }
    fn seeds(&mut self, seeds: &[Seed]) -> Vec<checked::Seed> {
        seeds
            .iter()
            .map(|seed| checked::Seed {
                node: seed.node,
                path: self.path(&seed.path),
            })
            .collect()
    }
}

/// Lightweight borrowed encoder for per-edge `transfer` and `compatible` calls.
/// Avoids `HashMap` and owned `String` clones on the hot solver path while
/// delegating every transfer/compatibility check to `flow_kernel_checked`.
#[derive(Default)]
struct BorrowedEncoding<'a> {
    names: Vec<&'a str>,
}

impl<'a> BorrowedEncoding<'a> {
    fn name(&mut self, name: &'a str) -> usize {
        if let Some(id) = self.names.iter().position(|&existing| existing == name) {
            return id;
        }
        let id = self.names.len();
        self.names.push(name);
        id
    }
    fn segment(&mut self, segment: &'a Seg) -> checked::Segment {
        match segment {
            Seg::Field(name) => checked::Segment::Field(self.name(name)),
            Seg::Each => checked::Segment::Each,
            Seg::Variant(name) => checked::Segment::Variant(self.name(name)),
        }
    }
    fn path(&mut self, path: &'a [Seg]) -> Vec<checked::Segment> {
        path.iter().map(|s| self.segment(s)).collect()
    }
    fn steps(&mut self, steps: &'a [Step]) -> Vec<checked::Step> {
        steps
            .iter()
            .map(|s| match s {
                Step::Select(s) => checked::Step::Select(self.segment(s)),
                Step::Wrap(s) => checked::Step::Wrap(self.segment(s)),
                Step::Flatten => checked::Step::Flatten,
                Step::Whole => checked::Step::Whole,
                Step::Control => checked::Step::Control,
            })
            .collect()
    }
    fn fact(&mut self, fact: &'a Fact) -> checked::Fact {
        checked::Fact {
            seed: fact.seed,
            path: self.path(&fact.path),
            control: fact.control,
        }
    }
    fn decoded(&self, fact: checked::Fact) -> Fact {
        Fact {
            seed: fact.seed,
            control: fact.control,
            path: fact
                .path
                .into_iter()
                .map(|s| match s {
                    checked::Segment::Field(id) => Seg::Field(self.names[id].to_owned()),
                    checked::Segment::Each => Seg::Each,
                    checked::Segment::Variant(id) => Seg::Variant(self.names[id].to_owned()),
                })
                .collect(),
        }
    }
}

pub(super) fn transfer(fact: &Fact, steps: &[Step]) -> Option<Fact> {
    let mut encoding = BorrowedEncoding::default();
    let fact = encoding.fact(fact);
    let steps = encoding.steps(steps);
    checked_transfer::transfer(fact, &steps).map(|f| encoding.decoded(f))
}

pub(super) fn compatible(fact: &[Seg], probe: &[Seg]) -> bool {
    let mut encoding = BorrowedEncoding::default();
    let fact = encoding.path(fact);
    let probe = encoding.path(probe);
    checked_transfer::compatible(&fact, &probe)
}

pub(super) fn closed(graph: &Graph, roots: &[usize], slice: &[bool]) -> bool {
    let graph = Encoding::default().graph(graph);
    certificate::check_slice(&graph, &roots.to_vec(), &slice.to_vec())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum KeySeg {
    Field(usize),
    Each,
    Variant(usize),
}

#[derive(PartialEq, Eq, Hash)]
struct FactKey {
    seed: usize,
    control: bool,
    path: Vec<KeySeg>,
}

fn key_path(path: &[checked::Segment]) -> Vec<KeySeg> {
    path.iter()
        .map(|s| match *s {
            checked::Segment::Field(id) => KeySeg::Field(id),
            checked::Segment::Each => KeySeg::Each,
            checked::Segment::Variant(id) => KeySeg::Variant(id),
        })
        .collect()
}

fn fact_key(fact: &checked::Fact) -> FactKey {
    FactKey {
        seed: fact.seed,
        control: fact.control,
        path: key_path(&fact.path),
    }
}

/// The prepared graph and the one interner every run over it shares, so the
/// identifiers of a source run, the `Unknown` run and every probe agree.
pub(super) struct PreparedGraph {
    encoding: Rc<RefCell<Encoding>>,
    graph: Arc<checked::Graph>,
}

impl PreparedGraph {
    pub(super) fn new(graph: &Graph) -> Self {
        let mut encoding = Encoding::default();
        let encoded = Arc::new(encoding.graph(graph));
        Self {
            encoding: Rc::new(RefCell::new(encoding)),
            graph: encoded,
        }
    }

    pub(super) fn closed(&self, roots: &[usize], slice: &[bool]) -> bool {
        certificate::check_slice(&self.graph, &roots.to_vec(), &slice.to_vec())
    }

    /// `roots` are the real sink roots `slice` was computed for; the verified
    /// checker requires each of them inside the backward-closed slice.
    pub(super) fn certify(
        &self,
        roots: &[usize],
        seeds: &[Seed],
        slice: &[bool],
        solution: &Solution,
    ) -> Option<VerifiedRun> {
        if solution.facts.len() != self.graph.nodes || slice.len() != self.graph.nodes {
            return None;
        }
        let mut encoding = self.encoding.borrow_mut();
        let encoded_seeds = encoding.seeds(seeds);
        let facts: Vec<Vec<checked::Fact>> = solution
            .facts
            .iter()
            .map(|held| held.keys().map(|f| encoding.fact(f)).collect())
            .collect();
        let mut need_positions = slice.to_vec();
        for seed in seeds {
            if let Some(flag) = need_positions.get_mut(seed.node) {
                *flag = true;
            }
        }
        let positions: Vec<Option<HashMap<FactKey, usize>>> = facts
            .iter()
            .zip(&need_positions)
            .map(|(held, &needed)| {
                needed.then(|| {
                    let mut map = HashMap::with_capacity(held.len());
                    for (i, f) in held.iter().enumerate() {
                        map.insert(fact_key(f), i);
                    }
                    map
                })
            })
            .collect();
        let seed_slots = encoded_seeds
            .iter()
            .enumerate()
            .map(|(id, seed)| {
                positions
                    .get(seed.node)
                    .and_then(Option::as_ref)
                    .and_then(|held| {
                        held.get(&FactKey {
                            seed: id,
                            control: false,
                            path: key_path(&seed.path),
                        })
                    })
                    .copied()
                    .unwrap_or(usize::MAX)
            })
            .collect();
        let mut edge_slots = Vec::with_capacity(self.graph.edges.len());
        for edge in &self.graph.edges {
            let (Some(from), Some(to_opt), Some(&inside)) = (
                facts.get(edge.from),
                positions.get(edge.to),
                slice.get(edge.to),
            ) else {
                return None;
            };
            if !inside {
                edge_slots.push(Vec::new());
                continue;
            }
            let to = to_opt.as_ref()?;
            edge_slots.push(
                from.iter()
                    .map(|f| {
                        checked_transfer::transfer(
                            checked::Fact {
                                seed: f.seed,
                                path: f.path.clone(),
                                control: f.control,
                            },
                            &edge.steps,
                        )
                        .map(|next| to.get(&fact_key(&next)).copied().unwrap_or(usize::MAX))
                    })
                    .collect(),
            );
        }
        let cert = certificate::Certificate {
            facts,
            seed_slots,
            edge_slots,
        };
        // FG-07: an interning collision fails closed before any use.
        if !encoding.injective() {
            return None;
        }
        drop(encoding);
        let run = checked_decide::Run {
            roots: roots.to_vec(),
            seeds: encoded_seeds,
            slice: slice.to_vec(),
            cert,
        };
        let accepted = certificate::check(
            &self.graph,
            &run.roots,
            &run.seeds,
            &run.slice,
            &run.cert,
            crate::limits::flow_check_work(),
        ) == certificate::Check::Accepted;
        accepted.then(|| VerifiedRun {
            encoding: Rc::clone(&self.encoding),
            graph: Arc::clone(&self.graph),
            run,
        })
    }
}

pub(super) struct VerifiedRun {
    encoding: Rc<RefCell<Encoding>>,
    graph: Arc<checked::Graph>,
    run: checked_decide::Run,
}

impl VerifiedRun {
    #[cfg(feature = "release-evidence")]
    pub(super) fn capture(
        &self,
        capture: &super::evidence::Capture,
        roots: &[usize],
        seeds: &[Seed],
        solution: &Solution,
    ) -> Option<usize> {
        use super::evidence::{Held, Run, record};
        let encoding = self.encoding.borrow();
        // Lookup tables scale with edges times predecessor facts, independently
        // of solver-row bytes. Reserve all metadata before cloning it.
        if !capture.reserve(
            &(
                &encoding.names,
                roots,
                seeds,
                &self.run.slice,
                &self.run.cert.seed_slots,
                &self.run.cert.edge_slots,
            ),
            1,
        ) {
            return None;
        }
        // Numeric DTOs use bounded punctuation and <=20 decimal digits/usize.
        let mut numeric = 0usize;
        for seed in &self.run.seeds {
            numeric =
                numeric.saturating_add(64usize.saturating_add(seed.path.len().saturating_mul(64)));
        }
        for row in &self.run.cert.facts {
            numeric = numeric.saturating_add(2);
            for fact in row {
                numeric = numeric
                    .saturating_add(128usize.saturating_add(fact.path.len().saturating_mul(64)));
            }
        }
        if !capture.reserve_bytes(numeric) {
            return None;
        }
        // Map keys cannot be serialized as JSON object keys; count the ordered
        // rows as pairs without cloning facts before reserving export space.
        for held in &solution.facts {
            let row: Vec<_> = held.iter().collect();
            if !capture.reserve(&row, 2) {
                return None;
            }
        }
        if !capture.prepare_graph(&self.graph) {
            return None;
        }
        capture.run(Run {
            names: encoding.names.clone(),
            roots: roots.to_vec(),
            seeds: seeds.to_vec(),
            slice: self.run.slice.clone(),
            solver: solution
                .facts
                .iter()
                .map(|held| {
                    held.iter()
                        .map(|(fact, cause)| Held {
                            fact: fact.clone(),
                            cause: cause.clone(),
                        })
                        .collect()
                })
                .collect(),
            numeric_seeds: self.run.seeds.iter().map(record::seed).collect(),
            facts: self
                .run
                .cert
                .facts
                .iter()
                .map(|facts| facts.iter().map(record::fact).collect())
                .collect(),
            seed_slots: self.run.cert.seed_slots.clone(),
            edge_slots: self.run.cert.edge_slots.clone(),
            queries: vec![],
        })
    }

    pub(super) fn excludes(&mut self, node: usize, source: usize, probe: &[Seg]) -> bool {
        // FG-03 applies only inside the accepted backward-closed slice and
        // for a source in that certificate. Keep these premises with the
        // certificate, independent of the caller's candidate solution.
        if source >= self.run.seeds.len() || !self.run.slice.get(node).copied().unwrap_or(false) {
            return false;
        }
        let probe = self.encoding.borrow_mut().path(probe);
        certificate::excludes(&self.run.cert, node, source, &probe)
    }
    pub(super) fn witness(&mut self, node: usize, fact: &Fact, edges: &[usize]) -> bool {
        let witness = checked_witness::Witness {
            source: fact.seed,
            node,
            fact: self.encoding.borrow_mut().fact(fact),
            edges: edges.to_vec(),
        };
        checked_witness::check_witness(
            &self.graph,
            &self.run.seeds,
            &witness,
            crate::limits::flow_check_work(),
        ) == certificate::Check::Accepted
    }
}

/// An untrusted arrival found by the solver: the index of the probe it
/// answers, its node and fact, and the edges that carried it there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Arrival {
    pub(super) probe: usize,
    pub(super) node: usize,
    pub(super) fact: Fact,
    pub(super) edges: Vec<usize>,
}

/// One rule as the ordinary analysis decided it, with the untrusted claims
/// that the verified composed decision rechecks.
pub(super) struct RuleAsk<'a> {
    pub(super) probes: &'a [(usize, Vec<Seg>)],
    pub(super) unseen: bool,
    pub(super) sink: Option<&'a Arrival>,
    pub(super) lost: Option<&'a Arrival>,
    pub(super) unknown: Option<&'a Arrival>,
}

pub(super) use checked_decide::Verdict as CheckedVerdict;

fn claim(encoding: &mut Encoding, arrival: Option<&Arrival>) -> Option<checked_decide::Claim> {
    arrival.map(|a| checked_decide::Claim {
        query: a.probe,
        witness: checked_witness::Witness {
            source: a.fact.seed,
            node: a.node,
            fact: encoding.fact(&a.fact),
            edges: a.edges.clone(),
        },
    })
}

/// FG-05: the verified composed decision for every rule of one source, over
/// the real sink roots of its run and of the optional `Unknown` run. `None`
/// when the runs do not share one graph and interner or FG-07 rejects it.
pub(super) fn decide_rules(
    source: &VerifiedRun,
    unknown: Option<&VerifiedRun>,
    lost: Option<usize>,
    rules: &[RuleAsk<'_>],
) -> Option<Vec<CheckedVerdict>> {
    if unknown.is_some_and(|u| {
        !Rc::ptr_eq(&u.encoding, &source.encoding) || !Arc::ptr_eq(&u.graph, &source.graph)
    }) {
        return None;
    }
    let mut encoding = source.encoding.borrow_mut();
    let lost: Vec<checked_decide::Query> = lost
        .map(|node| checked_decide::Query {
            node,
            probe: Vec::new(),
        })
        .into_iter()
        .collect();
    let mut queries = Vec::with_capacity(rules.len());
    for rule in rules {
        let sinks = rule
            .probes
            .iter()
            .map(|(node, probe)| checked_decide::Query {
                node: *node,
                probe: encoding.path(probe),
            })
            .collect();
        queries.push(checked_decide::RuleQuery {
            sinks,
            unseen: rule.unseen,
            sink_claim: claim(&mut encoding, rule.sink),
            lost_claim: claim(&mut encoding, rule.lost),
            unknown_claim: claim(&mut encoding, rule.unknown),
        });
    }
    if !encoding.injective() {
        return None;
    }
    drop(encoding);
    Some(checked_decide::decide_rules(
        &source.graph,
        &source.run,
        &lost,
        unknown.map(|u| &u.run),
        &queries,
        crate::limits::flow_check_work(),
    ))
}

pub(super) fn certify(
    graph: &Graph,
    roots: &[usize],
    seeds: &[Seed],
    slice: &[bool],
    solution: &Solution,
) -> Option<VerifiedRun> {
    PreparedGraph::new(graph).certify(roots, seeds, slice, solution)
}

/// Certificate closure only: no sink root is claimed, so the slice's own
/// backward closure is checked but no root membership is asserted.
pub(super) fn certifies(
    graph: &Graph,
    seeds: &[Seed],
    slice: &[bool],
    solution: &Solution,
) -> bool {
    certify(graph, &[], seeds, slice, solution).is_some()
}

pub(super) fn witness(
    graph: &Graph,
    seeds: &[Seed],
    node: usize,
    fact: &Fact,
    edges: &[usize],
) -> bool {
    let mut encoding = Encoding::default();
    let graph = encoding.graph(graph);
    let seeds = encoding.seeds(seeds);
    let witness = checked_witness::Witness {
        source: fact.seed,
        node,
        fact: encoding.fact(fact),
        edges: edges.to_vec(),
    };
    if !encoding.injective() {
        return false;
    }
    checked_witness::check_witness(&graph, &seeds, &witness, crate::limits::flow_check_work())
        == certificate::Check::Accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow_contract::kernel::{Edge, Index, solve_within};

    #[test]
    fn production_certificate_rejects_missing_flow_and_outside_slice_exclusion() {
        let graph = Graph {
            nodes: 3,
            edges: vec![Edge {
                from: 0,
                to: 1,
                steps: vec![],
                site: 0,
            }],
        };
        let seeds = vec![Seed {
            node: 0,
            path: vec![],
        }];
        let slice = vec![true, true, false];
        let (mut solution, _) =
            solve_within(&graph, &Index::new(&graph).unwrap(), &seeds, &slice, 100).unwrap();
        let mut accepted = certify(&graph, &[1], &seeds, &slice, &solution).unwrap();
        assert!(!accepted.excludes(1, 0, &[]));
        assert!(!accepted.excludes(2, 0, &[]));
        assert!(!accepted.excludes(1, 1, &[]));
        assert!(!accepted.excludes(usize::MAX, 0, &[]));
        solution.facts[1].clear();
        assert!(certify(&graph, &[1], &seeds, &slice, &solution).is_none());
        // The retained certificate cannot be changed by modifying the solver result.
        assert!(!accepted.excludes(1, 0, &[]));
        assert!(certify(&graph, &[1], &seeds, &[false, true, false], &solution).is_none());
    }

    #[test]
    fn production_bridge_preserves_names_segment_kinds_and_checked_witness() {
        let names = [
            "",
            "same",
            "😀",
            "x\u{301}",
            "x",
            "a.b",
            "\"} unsafe {",
            "some",
        ];
        let mut encoding = Encoding::default();
        for name in names {
            for segment in [
                Seg::Field(name.to_owned()),
                Seg::Variant(name.to_owned()),
                Seg::Each,
            ] {
                let fact = Fact {
                    seed: 7,
                    path: vec![segment],
                    control: true,
                };
                let encoded = encoding.fact(&fact);
                assert_eq!(encoding.decoded(encoded), fact);
            }
        }
        assert_eq!(encoding.names.len(), names.len());
        let graph = Graph {
            nodes: 2,
            edges: vec![Edge {
                from: 0,
                to: 1,
                steps: vec![
                    Step::Select(Seg::Field("same".into())),
                    Step::Wrap(Seg::Variant("same".into())),
                ],
                site: 17,
            }],
        };
        let seeds = vec![Seed {
            node: 0,
            path: vec![Seg::Field("same".into())],
        }];
        let (solution, _) = solve_within(
            &graph,
            &Index::new(&graph).unwrap(),
            &seeds,
            &[true, true],
            100,
        )
        .unwrap();
        let mut accepted = certify(&graph, &[1], &seeds, &[true, true], &solution).unwrap();
        // Different structural kinds are conservatively compatible. Only
        // distinct names of the same kind establish disjoint siblings.
        assert!(!accepted.excludes(1, 0, &[Seg::Field("same".into())]));
        assert!(accepted.excludes(1, 0, &[Seg::Variant("different".into())]));
        assert!(!accepted.excludes(1, 0, &[Seg::Variant("same".into())]));
        let fact = solution.facts[1].keys().next().unwrap();
        assert!(accepted.witness(1, fact, &[0]));
        assert!(!accepted.witness(1, fact, &[]));
        assert!(!accepted.witness(0, fact, &[0]));
        assert!(!accepted.witness(1, fact, &[1]));
    }

    #[test]
    fn production_bridge_enforces_real_roots_composed_decision_and_injective_interning() {
        // 0 source -> 1 mid -> 2 sink (Select Field("a")); 1 -> 3 Lost; 4 Unknown -> 2.
        let graph = Graph {
            nodes: 5,
            edges: vec![
                Edge {
                    from: 0,
                    to: 1,
                    steps: vec![],
                    site: 0,
                },
                Edge {
                    from: 1,
                    to: 2,
                    steps: vec![Step::Select(Seg::Field("a".into()))],
                    site: 1,
                },
                Edge {
                    from: 1,
                    to: 3,
                    steps: vec![],
                    site: 2,
                },
                Edge {
                    from: 4,
                    to: 2,
                    steps: vec![],
                    site: 3,
                },
            ],
        };
        let index = Index::new(&graph).unwrap();
        let seeds = vec![Seed {
            node: 0,
            path: vec![Seg::Field("a".into()), Seg::Field("secret".into())],
        }];
        let slice = crate::flow_contract::kernel::backward(&graph, &index, &[2]).unwrap();
        let (solution, _) = solve_within(&graph, &index, &seeds, &slice, 100).unwrap();
        let prepared = PreparedGraph::new(&graph);
        // Real sink root outside the slice must be rejected even though the slice
        // is backward-closed for node 2.
        assert!(
            prepared
                .certify(&[2, 3], &seeds, &slice, &solution)
                .is_none()
        );
        let source = prepared.certify(&[2], &seeds, &slice, &solution).unwrap();

        let unknown_seeds = vec![Seed {
            node: 4,
            path: vec![],
        }];
        let unknown_slice = slice.clone();
        let (unknown_sol, _) =
            solve_within(&graph, &index, &unknown_seeds, &unknown_slice, 100).unwrap();
        let unknown = prepared
            .certify(&[2], &unknown_seeds, &unknown_slice, &unknown_sol)
            .unwrap();

        let arrived = Arrival {
            probe: 0,
            node: 2,
            fact: Fact {
                seed: 0,
                path: vec![Seg::Field("secret".into())],
                control: false,
            },
            edges: vec![0, 1],
        };
        let untraced = Arrival {
            probe: 0,
            node: 2,
            fact: Fact {
                seed: 0,
                path: vec![],
                control: false,
            },
            edges: vec![3],
        };
        let matching_probe = [(2, vec![Seg::Field("secret".into())])];
        let disjoint_probe = [(2, vec![Seg::Field("public".into())])];
        let verdicts = decide_rules(
            &source,
            Some(&unknown),
            None,
            &[
                RuleAsk {
                    probes: &matching_probe,
                    unseen: false,
                    sink: Some(&arrived),
                    lost: None,
                    unknown: None,
                },
                RuleAsk {
                    probes: &disjoint_probe,
                    unseen: true,
                    sink: None,
                    lost: None,
                    unknown: None,
                },
                RuleAsk {
                    probes: &disjoint_probe,
                    unseen: false,
                    sink: None,
                    lost: None,
                    unknown: Some(&untraced),
                },
                // Incompatible witness for disjoint probe fails closed.
                RuleAsk {
                    probes: &disjoint_probe,
                    unseen: false,
                    sink: Some(&arrived),
                    lost: None,
                    unknown: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(
            verdicts,
            vec![
                CheckedVerdict::Violated,
                CheckedVerdict::Unseen,
                CheckedVerdict::Untraced,
                CheckedVerdict::Incomplete,
            ]
        );
        // Without Unknown run, disjoint probe passes.
        assert_eq!(
            decide_rules(
                &source,
                None,
                None,
                &[RuleAsk {
                    probes: &disjoint_probe,
                    unseen: false,
                    sink: None,
                    lost: None,
                    unknown: None,
                }],
            )
            .unwrap(),
            vec![CheckedVerdict::Passed]
        );
        // Interner injectivity fails closed if two IDs ever alias one name.
        let mut bad = Encoding::default();
        bad.name("a");
        bad.name("b");
        assert!(bad.injective());
        bad.names[1] = "a".to_owned();
        assert!(!bad.injective());
        // Corrupting the shared interner causes both certify and decide_rules to fail closed.
        prepared.encoding.borrow_mut().names.push("a".to_owned());
        assert!(prepared.certify(&[2], &seeds, &slice, &solution).is_none());
        assert!(decide_rules(&source, None, None, &[]).is_none());
    }

    #[test]
    fn production_bridge_compacts_encoded_edges_with_verified_fg06_builder() {
        // [Wrap a, Flatten, Select b, Control, Flatten] compacts to [Control]:
        // Flatten overrides Wrap, Flatten absorbs Select, Control overrides
        // Flatten and absorbs the final Flatten.
        let graph = Graph {
            nodes: 2,
            edges: vec![Edge {
                from: 0,
                to: 1,
                steps: vec![
                    Step::Wrap(Seg::Field("a".into())),
                    Step::Flatten,
                    Step::Select(Seg::Field("b".into())),
                    Step::Control,
                    Step::Flatten,
                ],
                site: 0,
            }],
        };
        let prepared = PreparedGraph::new(&graph);
        assert_eq!(prepared.graph.edges[0].steps, vec![checked::Step::Control]);
        let seeds = vec![Seed {
            node: 0,
            path: vec![Seg::Field("x".into())],
        }];
        let slice = vec![true, true];
        // The solver propagates over the uncompacted lowered steps; the
        // certificate over the compacted graph must still accept it.
        let (solution, _) =
            solve_within(&graph, &Index::new(&graph).unwrap(), &seeds, &slice, 100).unwrap();
        let fact = solution.facts[1].keys().next().unwrap().clone();
        assert!(fact.control && fact.path.is_empty());
        let mut accepted = prepared.certify(&[1], &seeds, &slice, &solution).unwrap();
        assert!(accepted.witness(1, &fact, &[0]));
        assert!(witness(&graph, &seeds, 1, &fact, &[0]));
    }
}
