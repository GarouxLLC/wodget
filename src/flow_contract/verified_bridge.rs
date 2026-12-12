//! Production bridge to the same-source verified graph checker.
//!
//! String interning, graph/certificate conversion and this Rust call wiring
//! remain unproved. The entire graph and every fact are preserved; no endpoint
//! projection or fallback success path is permitted. Tests exercise the bridge.
use super::kernel::{Fact, Graph, Seed, Seg, Solution, Step};
use flow_kernel_checked::{
    certificate, model as checked, transfer as checked_transfer, witness as checked_witness,
};
use std::collections::HashMap;
use std::sync::Arc;

/// Deliberately generous aggregate checker allowance, separate from solver work.
/// Exhaustion is rejection/incomplete, never acceptance of a partial certificate.

#[derive(Clone, Default)]
struct Encoding {
    ids: HashMap<String, usize>,
    #[cfg(any(test, feature = "release-evidence"))]
    names: Vec<String>,
}

impl Encoding {
    fn name(&mut self, name: &str) -> usize {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let id = self.ids.len();
        #[cfg(any(test, feature = "release-evidence"))]
        self.names.push(name.to_owned());
        self.ids.insert(name.to_owned(), id);
        id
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
                    steps: self.steps(&edge.steps),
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

pub(super) struct PreparedGraph {
    base_encoding: Encoding,
    graph: Arc<checked::Graph>,
}

impl PreparedGraph {
    pub(super) fn new(graph: &Graph) -> Self {
        let mut base_encoding = Encoding::default();
        let encoded = Arc::new(base_encoding.graph(graph));
        Self {
            base_encoding,
            graph: encoded,
        }
    }

    pub(super) fn closed(&self, roots: &[usize], slice: &[bool]) -> bool {
        certificate::check_slice(&self.graph, &roots.to_vec(), &slice.to_vec())
    }

    pub(super) fn certify(
        &self,
        seeds: &[Seed],
        slice: &[bool],
        solution: &Solution,
    ) -> Option<VerifiedRun> {
        if solution.facts.len() != self.graph.nodes || slice.len() != self.graph.nodes {
            return None;
        }
        let mut encoding = self.base_encoding.clone();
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
        let roots = slice
            .iter()
            .enumerate()
            .filter_map(|(i, inside)| inside.then_some(i))
            .collect();
        let slice_vec = slice.to_vec();
        let accepted = certificate::check(
            &self.graph,
            &roots,
            &encoded_seeds,
            &slice_vec,
            &cert,
            crate::limits::flow_check_work(),
        ) == certificate::Check::Accepted;
        accepted.then_some(VerifiedRun {
            encoding,
            graph: Arc::clone(&self.graph),
            seeds: encoded_seeds,
            slice: slice_vec,
            certificate: cert,
        })
    }
}

pub(super) struct VerifiedRun {
    encoding: Encoding,
    graph: Arc<checked::Graph>,
    seeds: Vec<checked::Seed>,
    slice: Vec<bool>,
    certificate: certificate::Certificate,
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
        // Lookup tables scale with edges times predecessor facts, independently
        // of solver-row bytes. Reserve all metadata before cloning it.
        if !capture.reserve(
            &(
                &self.encoding.names,
                roots,
                seeds,
                &self.slice,
                &self.certificate.seed_slots,
                &self.certificate.edge_slots,
            ),
            1,
        ) {
            return None;
        }
        // Numeric DTOs use bounded punctuation and <=20 decimal digits/usize.
        let mut numeric = 0usize;
        for seed in &self.seeds {
            numeric =
                numeric.saturating_add(64usize.saturating_add(seed.path.len().saturating_mul(64)));
        }
        for row in &self.certificate.facts {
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
            names: self.encoding.names.clone(),
            roots: roots.to_vec(),
            seeds: seeds.to_vec(),
            slice: self.slice.clone(),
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
            numeric_seeds: self.seeds.iter().map(record::seed).collect(),
            facts: self
                .certificate
                .facts
                .iter()
                .map(|facts| facts.iter().map(record::fact).collect())
                .collect(),
            seed_slots: self.certificate.seed_slots.clone(),
            edge_slots: self.certificate.edge_slots.clone(),
            queries: vec![],
        })
    }

    pub(super) fn excludes(&mut self, node: usize, source: usize, probe: &[Seg]) -> bool {
        // FG-03 applies only inside the accepted backward-closed slice and
        // for a source in that certificate. Keep these premises with the
        // certificate, independent of the caller's candidate solution.
        if source >= self.seeds.len() || !self.slice.get(node).copied().unwrap_or(false) {
            return false;
        }
        let probe = self.encoding.path(probe);
        certificate::excludes(&self.certificate, node, source, &probe)
    }
    pub(super) fn witness(&mut self, node: usize, fact: &Fact, edges: &[usize]) -> bool {
        let witness = checked_witness::Witness {
            source: fact.seed,
            node,
            fact: self.encoding.fact(fact),
            edges: edges.to_vec(),
        };
        checked_witness::check_witness(
            &self.graph,
            &self.seeds,
            &witness,
            crate::limits::flow_check_work(),
        ) == certificate::Check::Accepted
    }
}

pub(super) fn certify(
    graph: &Graph,
    seeds: &[Seed],
    slice: &[bool],
    solution: &Solution,
) -> Option<VerifiedRun> {
    PreparedGraph::new(graph).certify(seeds, slice, solution)
}

pub(super) fn certifies(
    graph: &Graph,
    seeds: &[Seed],
    slice: &[bool],
    solution: &Solution,
) -> bool {
    certify(graph, seeds, slice, solution).is_some()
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
        let mut accepted = certify(&graph, &seeds, &slice, &solution).unwrap();
        assert!(!accepted.excludes(1, 0, &[]));
        assert!(!accepted.excludes(2, 0, &[]));
        assert!(!accepted.excludes(1, 1, &[]));
        assert!(!accepted.excludes(usize::MAX, 0, &[]));
        solution.facts[1].clear();
        assert!(certify(&graph, &seeds, &slice, &solution).is_none());
        // The retained certificate cannot be changed by modifying the solver result.
        assert!(!accepted.excludes(1, 0, &[]));
        assert!(certify(&graph, &seeds, &[false, true, false], &solution).is_none());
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
        let mut accepted = certify(&graph, &seeds, &[true, true], &solution).unwrap();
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
}
