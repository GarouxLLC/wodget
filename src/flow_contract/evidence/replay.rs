//! Recheck serialized observations as untrusted data. This is application
//! evidence, not verification of the exporter, lowering, or emitted browser.
use super::*;
use crate::flow_contract::{
    contract::{Contract, Endpoint, Segment},
    kernel,
    vocabulary::*,
};
use crate::providers::host::HostAdapter;
use flow_kernel_checked::{certificate, decide, interning, model as m, transfer, witness};
use std::collections::{BTreeMap, BTreeSet};

// Aggregate replay accounting, independent of per-certificate admission. Large
// synthetic apps are allowed; hostile many-query artifacts cannot multiply an
// individual checker allowance without limit. This is not a wall-clock bound.
struct Budget(u64);
impl Budget {
    fn charge(&mut self, count: usize, width: usize) -> Result<()> {
        let cost = (count as u64)
            .checked_mul(width as u64)
            .ok_or("replay work overflow")?;
        self.0 = self
            .0
            .checked_sub(cost)
            .ok_or("aggregate replay work exhausted")?;
        Ok(())
    }
}
type Result<T> = std::result::Result<T, String>;
fn ensure(test: bool, why: &str) -> Result<()> {
    if test { Ok(()) } else { Err(why.into()) }
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Replay {
    pub status: Status,
    pub certificates: usize,
    pub negative_queries: usize,
    pub witnesses: usize,
    /// Rules with capability endpoints and a complete, consistent graph result.
    /// A passing rule excludes graph reachability, not concrete browser flow.
    pub capability_rules: Vec<String>,
    /// Number of resolved `allow_only` restriction expansions independently
    /// reconstructed and verified against FG-05 checked queries.
    pub restriction_expansions_verified: usize,
    /// Whether the artifact was verified against caller-supplied independent
    /// program/policy/contract/metadata identities.
    pub metadata_bound: bool,
}

/// Independently computed program, policy, contract, and metadata identities
/// supplied by a trusted caller or harness to bind submitted evidence to the
/// exact program under review. A digest contained solely inside a submitted
/// artifact does not prove that the artifact belongs to the target program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedProgramInputs {
    pub build_id: String,
    pub profile: crate::web::profile::Profile,
    pub asset_files: bool,
    pub sources: Vec<Source>,
    pub asset_sha256: Vec<Source>,
    pub source_ast_sha256: String,
    pub policy_sha256: String,
    pub contract_sha256: String,
    pub graph_edges_limit: usize,
    pub solve_steps_limit: usize,
    pub program_metadata: ProgramMetadata,
    pub program_metadata_sha256: String,
}

impl ExpectedProgramInputs {
    /// Computes expected identities and canonical [`ProgramMetadata`] directly
    /// from `(program, policy, profile, options)` without running the
    /// flow-contract analysis or trusting submitted evidence.
    pub fn from_program(
        build_id: String,
        program: &crate::ast::Program,
        policy: &crate::check::Policy,
        profile: crate::web::profile::Profile,
        options: crate::check::ContractOptions<'_>,
    ) -> Result<Self> {
        Self::from_program_with_delivery(build_id, program, policy, profile, true, options)
    }

    pub fn from_program_with_delivery(
        build_id: String,
        program: &crate::ast::Program,
        policy: &crate::check::Policy,
        profile: crate::web::profile::Profile,
        asset_files: bool,
        options: crate::check::ContractOptions<'_>,
    ) -> Result<Self> {
        ensure(digest(&build_id), "invalid expected build identity")?;
        let program_metadata = record::program_metadata_from_source(
            program,
            policy,
            profile,
            asset_files,
            options.contract,
        )?;
        reference_expand::validate_program_metadata(&program_metadata)?;
        let program_metadata_sha256 = hash(&program_metadata)?;
        Ok(Self {
            build_id,
            profile,
            asset_files,
            sources: program
                .sources
                .values()
                .map(|s| Source {
                    path: s.path().into(),
                    sha256: s.digest().into(),
                })
                .collect(),
            asset_sha256: program
                .asset_snapshots
                .iter()
                .map(|(name, bytes)| Source {
                    path: name.clone(),
                    sha256: crate::artifacts::digest(bytes),
                })
                .collect(),
            source_ast_sha256: hash(program)?,
            policy_sha256: hash(policy)?,
            contract_sha256: options.contract.identity(),
            graph_edges_limit: options.limits.graph_edges,
            solve_steps_limit: options.limits.solve_steps,
            program_metadata,
            program_metadata_sha256,
        })
    }
}

fn atom(s: &Atom) -> m::Segment {
    match s {
        Atom::Field(i) => m::Segment::Field(*i),
        Atom::Each => m::Segment::Each,
        Atom::Variant(i) => m::Segment::Variant(*i),
    }
}
fn step(s: &Transfer) -> m::Step {
    match s {
        Transfer::Select(s) => m::Step::Select(atom(s)),
        Transfer::Wrap(s) => m::Step::Wrap(atom(s)),
        Transfer::Flatten => m::Step::Flatten,
        Transfer::Whole => m::Step::Whole,
        Transfer::Control => m::Step::Control,
    }
}
fn fact(f: &NumericFact) -> m::Fact {
    m::Fact {
        seed: f.seed,
        path: f.path.iter().map(atom).collect(),
        control: f.control,
    }
}
fn decoded(path: &[Atom], names: &[String]) -> Result<Vec<kernel::Seg>> {
    path.iter()
        .map(|a| {
            Ok(match a {
                Atom::Each => kernel::Seg::Each,
                Atom::Field(i) => {
                    kernel::Seg::Field(names.get(*i).ok_or("unknown field symbol")?.clone())
                }
                Atom::Variant(i) => {
                    kernel::Seg::Variant(names.get(*i).ok_or("unknown variant symbol")?.clone())
                }
            })
        })
        .collect()
}
fn encoded(
    path: &[kernel::Seg],
    names: &mut BTreeMap<String, usize>,
    table: &mut Vec<String>,
) -> Vec<m::Segment> {
    path.iter()
        .map(|s| match s {
            kernel::Seg::Each => m::Segment::Each,
            kernel::Seg::Field(name) | kernel::Seg::Variant(name) => {
                let i = match names.get(name) {
                    Some(&i) => i,
                    None => {
                        let next = table.len();
                        table.push(name.clone());
                        names.insert(name.clone(), next);
                        next
                    }
                };
                match s {
                    kernel::Seg::Field(_) => m::Segment::Field(i),
                    _ => m::Segment::Variant(i),
                }
            }
        })
        .collect()
}
fn check_names_injective(names: &[String], budget: &mut Budget) -> Result<()> {
    budget.charge(names.len(), 1)?;
    let mut table = Vec::with_capacity(names.len());
    for name in names {
        budget.charge(name.len().saturating_add(1), 1)?;
        table.push(name.as_bytes().to_vec());
    }
    let mut order: Vec<usize> = (0..table.len()).collect();
    order.sort_by(|a, b| table[*a].cmp(&table[*b]));
    ensure(
        interning::check_byte_table_injective(&table, &order, crate::limits::flow_replay_work())
            == certificate::Check::Accepted,
        "symbol table not injective",
    )
}
fn interned(s: &kernel::Seg, symbols: &BTreeMap<&str, usize>) -> Result<m::Segment> {
    Ok(match s {
        kernel::Seg::Each => m::Segment::Each,
        kernel::Seg::Field(n) => {
            m::Segment::Field(*symbols.get(n.as_str()).ok_or("unknown field symbol")?)
        }
        kernel::Seg::Variant(n) => {
            m::Segment::Variant(*symbols.get(n.as_str()).ok_or("unknown variant symbol")?)
        }
    })
}
fn interned_steps(steps: &[kernel::Step], symbols: &BTreeMap<&str, usize>) -> Result<Vec<m::Step>> {
    steps
        .iter()
        .map(|s| {
            Ok(match s {
                kernel::Step::Select(a) => m::Step::Select(interned(a, symbols)?),
                kernel::Step::Wrap(a) => m::Step::Wrap(interned(a, symbols)?),
                kernel::Step::Flatten => m::Step::Flatten,
                kernel::Step::Whole => m::Step::Whole,
                kernel::Step::Control => m::Step::Control,
            })
        })
        .collect()
}

fn witness_work(
    g: &kernel::Graph,
    seeds: &[kernel::Seed],
    w: &Witness,
    budget: &mut Budget,
) -> Result<()> {
    // The public verified witness validator rechecks the complete graph and
    // seed indices for *every* invocation, even for a zero/one-edge witness.
    budget.charge(g.edges.len(), 1)?;
    budget.charge(seeds.len(), 1)?;
    let seed = seeds.get(w.fact.seed).ok_or("invalid witness source")?;
    budget.charge(seed.path.len(), 1)?;
    budget.charge(w.fact.path.len(), 1)?;
    budget.charge(w.edges.len(), 1)?;
    // Transfer never grows beyond max(initial path length, 12). Starting from
    // the final path would undercount a long seed subsequently flattened.
    let width = seed.path.len().max(w.fact.path.len()).max(12);
    for edge in &w.edges {
        let edge = g.edges.get(*edge).ok_or("invalid witness edge")?;
        budget.charge(width.saturating_mul(2), edge.steps.len().saturating_add(1))?;
    }
    Ok(())
}

fn check_run(
    g: &kernel::Graph,
    numeric: &NumericGraph,
    run: &Run,
    out: &mut Replay,
    budget: &mut Budget,
) -> Result<()> {
    budget.charge(g.nodes, 1)?;
    budget.charge(g.edges.len(), 1)?;
    for edge in &numeric.edges {
        budget.charge(edge.steps.len(), 1)?;
        if run.slice.get(edge.to) == Some(&true) {
            let facts = run.facts.get(edge.from).ok_or("invalid edge node")?;
            for fact in facts {
                budget.charge(
                    edge.steps.len().saturating_add(3),
                    fact.path.len().max(12).saturating_mul(2),
                )?;
            }
        }
    }
    budget.charge(run.roots.len(), 1)?;
    check_names_injective(&run.names, budget)?;
    ensure(
        numeric.nodes == g.nodes && numeric.edges.len() == g.edges.len(),
        "graph conversion shape",
    )?;
    let symbols: BTreeMap<&str, usize> = run
        .names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    for (a, b) in numeric.edges.iter().zip(&g.edges) {
        ensure(
            a.from == b.from && a.to == b.to && a.steps.len() <= b.steps.len(),
            "graph conversion edge",
        )?;
        // The exporter interns each edge and rebuilds it with the verified
        // FG-06 compactor; recompute that conversion from the lowered graph.
        let expected = transfer::compact(&interned_steps(&b.steps, &symbols)?);
        ensure(
            a.steps.iter().map(step).eq(expected),
            "graph conversion transfer",
        )?;
    }
    ensure(
        run.numeric_seeds.len() == run.seeds.len(),
        "seed conversion shape",
    )?;
    for (a, b) in run.numeric_seeds.iter().zip(&run.seeds) {
        ensure(
            a.node == b.node && decoded(&a.path, &run.names)? == b.path,
            "seed conversion",
        )?;
    }
    ensure(
        run.facts.len() == g.nodes && run.solver.len() == g.nodes && run.slice.len() == g.nodes,
        "fact conversion shape",
    )?;
    for (a, b) in run.facts.iter().zip(&run.solver) {
        ensure(a.len() == b.len(), "fact conversion length")?;
        ensure(
            b.windows(2).all(|p| p[0].fact < p[1].fact),
            "unordered or duplicate candidate fact",
        )?;
        for (a, b) in a.iter().zip(b) {
            ensure(
                a.seed == b.fact.seed
                    && a.control == b.fact.control
                    && decoded(&a.path, &run.names)? == b.fact.path,
                "fact conversion",
            )?;
            if let Some((edge, earlier)) = &b.cause {
                ensure(
                    *edge < g.edges.len() && earlier.seed < run.seeds.len(),
                    "candidate cause index",
                )?;
            }
        }
    }
    let graph = m::Graph {
        nodes: numeric.nodes,
        edges: numeric
            .edges
            .iter()
            .map(|e| m::Edge {
                from: e.from,
                to: e.to,
                steps: e.steps.iter().map(step).collect(),
            })
            .collect(),
    };
    let seeds = run
        .numeric_seeds
        .iter()
        .map(|s| m::Seed {
            node: s.node,
            path: s.path.iter().map(atom).collect(),
        })
        .collect();
    let cert = certificate::Certificate {
        facts: run
            .facts
            .iter()
            .map(|fs| fs.iter().map(fact).collect())
            .collect(),
        seed_slots: run.seed_slots.clone(),
        edge_slots: run.edge_slots.clone(),
    };
    let checked_run = decide::Run {
        roots: run.roots.clone(),
        seeds,
        slice: run.slice.clone(),
        cert,
    };
    let roots: BTreeSet<usize> = run.roots.iter().copied().collect();
    let mut name_table = run.names.clone();
    let mut names: BTreeMap<_, _> = run
        .names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i))
        .collect();
    let mut rule_queries = Vec::with_capacity(run.queries.len());
    let mut witnesses_in_run = 0usize;
    let mut negative_in_run = 0usize;
    for query in &run.queries {
        ensure(!query.incomplete, "incomplete query")?;
        ensure(
            query
                .probes
                .iter()
                .all(|p| run.slice.get(p.node) == Some(&true)),
            "probe outside checked slice",
        )?;
        ensure(
            query.probes.iter().all(|p| roots.contains(&p.node)),
            "probe missing from run roots",
        )?;
        budget.charge(query.probes.len(), run.roots.len().saturating_add(1))?;
        let sinks: Vec<decide::Query> = query
            .probes
            .iter()
            .map(|p| decide::Query {
                node: p.node,
                probe: encoded(&p.path, &mut names, &mut name_table),
            })
            .collect();
        let sink_claim = if let Some(w) = &query.witness {
            witness_work(g, &run.seeds, w, budget)?;
            let value = m::Fact {
                seed: w.fact.seed,
                path: encoded(&w.fact.path, &mut names, &mut name_table),
                control: w.fact.control,
            };
            for q in &sinks {
                budget.charge(q.probe.len().max(value.path.len()).saturating_add(1), 1)?;
            }
            let probe_index = sinks
                .iter()
                .position(|q| q.node == w.node && transfer::compatible(&value.path, &q.probe))
                .ok_or("witness not at requested probe")?;
            witnesses_in_run += 1;
            Some(decide::Claim {
                query: probe_index,
                witness: witness::Witness {
                    source: w.fact.seed,
                    node: w.node,
                    fact: value,
                    edges: w.edges.clone(),
                },
            })
        } else {
            for p in &query.probes {
                let width = checked_run.cert.facts[p.node]
                    .iter()
                    .map(|f| f.path.len())
                    .max()
                    .unwrap_or(0)
                    .max(p.path.len())
                    .saturating_add(1);
                budget.charge(
                    run.seeds.len(),
                    checked_run.cert.facts[p.node]
                        .len()
                        .saturating_mul(width)
                        .saturating_add(1),
                )?;
            }
            negative_in_run += 1;
            None
        };
        rule_queries.push(decide::RuleQuery {
            sinks,
            unseen: false,
            sink_claim,
            lost_claim: None,
            unknown_claim: None,
        });
    }
    if name_table.len() > run.names.len() {
        ensure(
            names.len() == name_table.len()
                && names
                    .iter()
                    .all(|(name, id)| name_table.get(*id) == Some(name)),
            "symbol table mismatch",
        )?;
        check_names_injective(&name_table, budget)?;
    }
    let work_limit = crate::limits::flow_replay_work();
    match rule_queries.as_slice() {
        [] => {
            ensure(
                decide::decide(&graph, &checked_run, &Vec::new(), &None, work_limit)
                    == decide::Decision::Passed,
                "certificate rejected or exhausted",
            )?;
        }
        [single] => {
            let expected = if single.sink_claim.is_some() {
                decide::Decision::Violated
            } else {
                decide::Decision::Passed
            };
            let actual = decide::decide(
                &graph,
                &checked_run,
                &single.sinks,
                &single.sink_claim,
                work_limit,
            );
            ensure(
                actual == expected,
                if single.sink_claim.is_some() {
                    "witness or certificate rejected or exhausted"
                } else {
                    "negative query or certificate rejected or exhausted"
                },
            )?;
        }
        _ => {
            let verdicts = decide::decide_rules(
                &graph,
                &checked_run,
                &Vec::new(),
                None,
                &rule_queries,
                work_limit,
            );
            ensure(
                verdicts.len() == rule_queries.len(),
                "decision count mismatch",
            )?;
            for (rq, verdict) in rule_queries.iter().zip(verdicts) {
                let expected = if rq.sink_claim.is_some() {
                    decide::Verdict::Violated
                } else {
                    decide::Verdict::Passed
                };
                ensure(
                    verdict == expected,
                    if rq.sink_claim.is_some() {
                        "witness or certificate rejected or exhausted"
                    } else {
                        "negative query or certificate rejected or exhausted"
                    },
                )?;
            }
        }
    }
    out.certificates += 1;
    out.witnesses += witnesses_in_run;
    out.negative_queries += negative_in_run;
    Ok(())
}

type Queries<'a> = BTreeMap<&'a [kernel::Seed], BTreeMap<&'a [Probe], Option<bool>>>;
fn query(index: &Queries<'_>, seeds: &[kernel::Seed], probes: &[Probe]) -> Result<Option<bool>> {
    index
        .get(seeds)
        .and_then(|queries| queries.get(probes))
        .copied()
        .ok_or_else(|| "missing observed query".into())
}
fn location(e: &Evidence, kind: fn(&Location) -> bool) -> Option<usize> {
    e.places.iter().find(|p| kind(&p.location)).map(|p| p.node)
}

fn complete_observation(e: &Evidence, g: &kernel::Graph) -> Result<()> {
    let work = e.work.as_ref().ok_or("missing completed analysis work")?;
    let mut facts = 0u128;
    let mut visited = 0u128;
    let mut slice = 0u128;
    let mut applications = 0u128;
    for run in &e.runs {
        let mut spent = 0u128;
        for (i, row) in run.solver.iter().enumerate() {
            ensure(
                run.slice[i] || row.is_empty(),
                "solver held facts outside its slice",
            )?;
            facts += row.len() as u128;
            visited += u128::from(!row.is_empty());
            slice += u128::from(run.slice[i]);
        }
        for edge in &g.edges {
            let count = run.solver[edge.from].len() as u128;
            spent += count;
            if run.slice[edge.to] {
                applications += count;
            }
        }
        ensure(
            spent <= e.solve_steps_limit as u128,
            "recorded propagation exceeds solver work allowance",
        )?;
    }
    ensure(
        work.graph_nodes == g.nodes
            && work.graph_edges == g.edges.len()
            && work.propagations == e.runs.len()
            && work.facts as u128 == facts
            && work.visited_nodes as u128 == visited
            && work.slice_nodes as u128 == slice
            && work.applications as u128 == applications,
        "analysis work disagrees with retained solver data",
    )?;
    let expected = match e
        .rules
        .iter()
        .find(|r| r.status != "passed")
        .map(|r| r.status.as_str())
    {
        None => None,
        Some("violated") => Some("FLOW_CONTRACT_VIOLATION"),
        Some("unresolved") => Some("FLOW_CONTRACT_UNRESOLVED"),
        Some("unsupported") => Some("FLOW_CONTRACT_UNSUPPORTED"),
        _ => return Err("invalid rule status".into()),
    };
    ensure(
        e.diagnostic.as_deref() == expected,
        "diagnostic contradicts completed rule results",
    )?;
    Ok(())
}
fn rules(
    e: &Evidence,
    contract: &Contract,
    meta: &ProgramMetadata,
    out: &mut Replay,
) -> Result<()> {
    let mut queries: Queries<'_> = BTreeMap::new();
    for run in &e.runs {
        let held = queries.entry(&run.seeds).or_default();
        for q in &run.queries {
            let next = q.witness.as_ref().map(|w| w.fact.control);
            if let Some(previous) = held.insert(&q.probes, next) {
                ensure(previous == next, "contradictory query results")?;
            }
        }
    }
    let place_by_node: BTreeMap<usize, &Location> =
        e.places.iter().map(|p| (p.node, &p.location)).collect();
    let resolutions: BTreeMap<_, _> = e.resolutions.iter().map(|r| (r.id.as_str(), r)).collect();
    let selected = |id: &str| {
        resolutions
            .get(id)
            .copied()
            .ok_or_else(|| "missing endpoint resolution".to_owned())
    };
    let effective_restrictions = contract.effective_restrictions();
    ensure(
        e.rules.len() == contract.edges().len() + effective_restrictions.len()
            && e.resolutions.len() == contract.nodes().len()
            && e.nodes.len() == contract.nodes().len(),
        "contract result shape",
    )?;
    let unique = |ids: Vec<&str>| ids.iter().collect::<BTreeSet<_>>().len() == ids.len();
    ensure(
        unique(e.resolutions.iter().map(|r| r.id.as_str()).collect())
            && unique(e.nodes.iter().map(|r| r.id.as_str()).collect()),
        "duplicate endpoint ID",
    )?;
    for node in contract.nodes() {
        let r = selected(&node.id)?;
        let report = e
            .nodes
            .iter()
            .find(|n| n.id == node.id)
            .ok_or("missing node report")?;
        ensure(
            r.unresolved == report.unresolved
                && report.used == (!r.seeds.is_empty() || !r.probes.is_empty() || r.unseen),
            "node report mismatch",
        )?;
        if let Some(expected_res) =
            reference_expand::resolve_endpoint_from_metadata(meta, &node.endpoint)
        {
            match expected_res {
                Ok(()) => ensure(
                    r.unresolved.is_none(),
                    "resolved capability or host endpoint falsely marked unresolved",
                )?,
                Err(expected_reason) => ensure(
                    r.unresolved.as_deref() == Some(expected_reason.name()),
                    "unresolved capability endpoint contradicts program metadata",
                )?,
            }
        }
        if let Some(reason) = &r.unresolved {
            ensure(
                UnresolvedReason::parse(reason).is_some()
                    && r.seeds.is_empty()
                    && r.probes.is_empty()
                    && !r.unseen,
                "invalid unresolved endpoint",
            )?;
            continue;
        }
        let path = |p: &[Segment]| {
            p.iter()
                .map(|s| match s {
                    Segment::Field(s) => kernel::Seg::Field(s.clone()),
                    Segment::Each => kernel::Seg::Each,
                    Segment::Variant(s) => kernel::Seg::Variant(s.clone()),
                })
                .collect::<Vec<_>>()
        };
        match &node.endpoint {
            Endpoint::CapabilityResult {
                capability,
                port,
                field_path,
            } => {
                let port = port.map_or("result", |p| p.name());
                let expected: Vec<_> = e
                    .places
                    .iter()
                    .filter_map(|p| match &p.location {
                        Location::Port {
                            capability: c,
                            port: at,
                            ..
                        } if c == capability && at == port => Some(kernel::Seed {
                            node: p.node,
                            path: path(field_path),
                        }),
                        _ => None,
                    })
                    .collect();
                ensure(
                    r.seeds == expected && r.probes.is_empty() && !r.unseen,
                    "capability source mapping",
                )?;
            }
            Endpoint::CapabilityArgument {
                capability,
                field_path,
            } => {
                let expected: Vec<_> = e
                    .places
                    .iter()
                    .filter_map(|p| match &p.location {
                        Location::Request { capability: c, .. } if c == capability => Some(Probe {
                            node: p.node,
                            path: path(field_path),
                        }),
                        _ => None,
                    })
                    .collect();
                ensure(
                    r.probes == expected && r.seeds.is_empty() && !r.unseen,
                    "capability sink mapping",
                )?;
            }
            Endpoint::CapabilityOccurrence { capability } => {
                let expected: Vec<_> = e
                    .places
                    .iter()
                    .filter_map(|p| match &p.location {
                        Location::RequestOccurrence { capability: c, .. } if c == capability => {
                            Some(Probe {
                                node: p.node,
                                path: vec![],
                            })
                        }
                        _ => None,
                    })
                    .collect();
                ensure(
                    r.probes == expected && r.seeds.is_empty() && !r.unseen,
                    "capability occurrence sink mapping",
                )?;
            }
            Endpoint::HostEffect { effect } => {
                let expected: Vec<_> = e
                    .places
                    .iter()
                    .filter_map(|p| match &p.location {
                        Location::Effect { effect: name } if name == effect.name() => Some(Probe {
                            node: p.node,
                            path: vec![],
                        }),
                        _ => None,
                    })
                    .collect();
                ensure(
                    r.probes == expected && r.seeds.is_empty() && !r.unseen,
                    "host effect sink mapping",
                )?;
            }
            Endpoint::UserInput { .. } => {} // outside initial formal application scope, still replay queries
        }
    }
    let mut expansions: BTreeMap<(&str, &str), &RestrictionExpansion> = BTreeMap::new();
    let mut prev_exp: Option<(&str, &str)> = None;
    for exp in &e.restriction_expansions {
        let key = (exp.id.as_str(), exp.from.as_str());
        if let Some(prev) = prev_exp {
            ensure(
                prev < key,
                "restriction expansions not strictly sorted or duplicate",
            )?;
        }
        prev_exp = Some(key);
        ensure(
            expansions.insert(key, exp).is_none(),
            "duplicate restriction expansion ID",
        )?;
    }

    enum ExpectedRule<'a> {
        Forbid(&'a crate::flow_contract::Edge),
        AllowOnly(crate::flow_contract::EffectiveRestriction<'a>),
    }
    impl<'a> ExpectedRule<'a> {
        fn id(&self) -> &'a str {
            match self {
                Self::Forbid(edge) => &edge.id,
                Self::AllowOnly(restriction) => restriction.id,
            }
        }
        fn from(&self) -> &'a str {
            match self {
                Self::Forbid(edge) => &edge.from,
                Self::AllowOnly(restriction) => restriction.from,
            }
        }
    }
    let mut expected_rules: Vec<ExpectedRule<'_>> = contract
        .edges()
        .iter()
        .map(ExpectedRule::Forbid)
        .chain(
            effective_restrictions
                .iter()
                .copied()
                .map(ExpectedRule::AllowOnly),
        )
        .collect();
    expected_rules.sort_by(|left, right| {
        left.id()
            .cmp(right.id())
            .then(left.from().cmp(right.from()))
    });

    let mut checked_expansions = 0usize;
    for (rule, expected) in e.rules.iter().zip(&expected_rules) {
        match expected {
            ExpectedRule::Forbid(expected) => {
                ensure(
                    rule.id == expected.id
                        && rule.from == expected.from
                        && rule.to == expected.to
                        && rule.allow.is_none(),
                    "rule identity",
                )?;
                let from = selected(&rule.from)?;
                let to = selected(&rule.to)?;
                let (status, dependency) = if from.unresolved.is_some() || to.unresolved.is_some() {
                    ("unresolved", None)
                } else if let Some(control) = query(&queries, &from.seeds, &to.probes)? {
                    ("violated", Some(if control { "control" } else { "value" }))
                } else if from.unseen {
                    ("unsupported", None)
                } else if let Some(lost) = location(e, |p| matches!(p, Location::Lost))
                    && query(
                        &queries,
                        &from.seeds,
                        &[Probe {
                            node: lost,
                            path: vec![],
                        }],
                    )?
                    .is_some()
                {
                    ("unsupported", None)
                } else if let Some(unknown) = location(e, |p| matches!(p, Location::Unknown))
                    && !to.probes.is_empty()
                    && query(
                        &queries,
                        &[kernel::Seed {
                            node: unknown,
                            path: vec![],
                        }],
                        &to.probes,
                    )?
                    .is_some()
                {
                    ("unsupported", None)
                } else {
                    ("passed", None)
                };
                ensure(
                    rule.status == status && rule.dependency.as_deref() == dependency,
                    "rule result not supported by observed queries",
                )?;
                if matches!(status, "passed" | "violated")
                    && matches!(
                        contract.node(&rule.from).map(|n| &n.endpoint),
                        Some(Endpoint::CapabilityResult { .. })
                    )
                    && matches!(
                        contract.node(&rule.to).map(|n| &n.endpoint),
                        Some(Endpoint::CapabilityArgument { .. })
                    )
                {
                    out.capability_rules.push(rule.id.clone());
                }
            }
            ExpectedRule::AllowOnly(expected) => {
                ensure(
                    rule.id == expected.id
                        && rule.from == expected.from
                        && rule.to.is_empty()
                        && rule.allow.as_deref() == Some(expected.allow),
                    "restriction rule identity",
                )?;
                let from = selected(&rule.from)?;
                let mut sink_unresolved = false;
                for sink_id in expected.allow {
                    if selected(sink_id)?.unresolved.is_some() {
                        sink_unresolved = true;
                    }
                }
                let (status, dependency) = if from.unresolved.is_some() || sink_unresolved {
                    ensure(
                        !expansions.contains_key(&(expected.id, expected.from)),
                        "unexpected expansion for unresolved restriction",
                    )?;
                    ("unresolved", None)
                } else {
                    let exp = expansions
                        .get(&(expected.id, expected.from))
                        .copied()
                        .ok_or("missing allow_only restriction expansion")?;
                    ensure(
                        exp.from == expected.from && exp.allow.as_slice() == expected.allow,
                        "restriction expansion identity mismatch",
                    )?;
                    checked_expansions += 1;

                    let mut actual_set: BTreeSet<&Probe> = BTreeSet::new();
                    for probe in &exp.forbidden_probes {
                        ensure(
                            actual_set.insert(probe),
                            "duplicate probe in restriction expansion",
                        )?;
                    }

                    // Independently reconstruct ExpectedForbidden =
                    // ProgramOutwardSinkUniverse - EffectiveAllowedSelection
                    // without invoking production `analysis::Resolver`.
                    let expected_probes = reference_expand::expand_allow_only_validated(
                        contract,
                        meta,
                        &e.places,
                        expected.allow,
                    )?;
                    let expected_set: BTreeSet<&Probe> = expected_probes.iter().collect();
                    if actual_set != expected_set {
                        if let Some(missing) = expected_set.difference(&actual_set).next() {
                            let why = match place_by_node.get(&missing.node) {
                                Some(Location::Request { .. }) => {
                                    "restriction expansion omitted a disallowed outward capability"
                                }
                                Some(Location::RequestOccurrence { .. }) => {
                                    "restriction expansion omitted a disallowed capability occurrence"
                                }
                                Some(Location::RequestPayload { .. }) => {
                                    "restriction expansion omitted a disallowed capability payload or structural guard"
                                }
                                Some(Location::RequestListStructure { .. }) => {
                                    "restriction expansion omitted a disallowed list-structure guard"
                                }
                                Some(Location::Effect { .. }) => {
                                    "restriction expansion omitted a disallowed host effect"
                                }
                                Some(Location::DirectEffect { .. }) => {
                                    "restriction expansion omitted a disallowed direct host effect"
                                }
                                _ => "restriction expansion omitted a required forbidden probe",
                            };
                            return Err(why.into());
                        }
                        return Err("restriction expansion included an unexpected probe".into());
                    }
                    ensure(
                        exp.forbidden_probes.len() == expected_probes.len(),
                        "restriction expansion probe count mismatch",
                    )?;

                    // Require the FG-05 checked query to match the exact
                    // duplicate-free probe set that equals our independently
                    // reconstructed `expected_probes` canonical set.
                    let outcome = if let Some(control) =
                        query(&queries, &from.seeds, &exp.forbidden_probes)?
                    {
                        ("violated", Some(if control { "control" } else { "value" }))
                    } else if from.unseen {
                        ("unsupported", None)
                    } else if let Some(lost) = location(e, |p| matches!(p, Location::Lost))
                        && query(
                            &queries,
                            &from.seeds,
                            &[Probe {
                                node: lost,
                                path: vec![],
                            }],
                        )?
                        .is_some()
                    {
                        ("unsupported", None)
                    } else if let Some(unknown) = location(e, |p| matches!(p, Location::Unknown))
                        && !exp.forbidden_probes.is_empty()
                        && query(
                            &queries,
                            &[kernel::Seed {
                                node: unknown,
                                path: vec![],
                            }],
                            &exp.forbidden_probes,
                        )?
                        .is_some()
                    {
                        ("unsupported", None)
                    } else {
                        ("passed", None)
                    };
                    out.restriction_expansions_verified += 1;
                    outcome
                };
                ensure(
                    rule.status == status && rule.dependency.as_deref() == dependency,
                    "restriction rule result not supported by observed queries",
                )?;
                if matches!(status, "passed" | "violated")
                    && matches!(
                        contract.node(&rule.from).map(|n| &n.endpoint),
                        Some(Endpoint::CapabilityResult { .. })
                    )
                {
                    out.capability_rules.push(rule.id.clone());
                }
            }
        }
    }
    ensure(
        checked_expansions == e.restriction_expansions.len(),
        "extraneous restriction expansion",
    )?;
    ensure(
        (e.status == Status::Checked) == e.rules.iter().all(|r| r.status == "passed"),
        "overall status mismatch",
    )?;
    Ok(())
}

/// `expected_build` must come from the caller's independently hashed executable,
/// never from the submitted artifact itself. Source hashes are checked against
/// this compiled replayer as well. Reproducibility binding is not authentication.
pub fn replay(bytes: &[u8], expected_build: &str) -> Result<Replay> {
    replay_inner(bytes, expected_build, None)
}

/// Replays submitted evidence while independently binding its program, policy,
/// contract, profile, limits, and canonical [`ProgramMetadata`] against
/// caller-supplied [`ExpectedProgramInputs`] computed outside the evidence
/// artifact.
pub fn replay_with_expected_inputs(
    bytes: &[u8],
    expected: &ExpectedProgramInputs,
) -> Result<Replay> {
    replay_inner(bytes, &expected.build_id, Some(expected))
}

fn replay_inner(
    bytes: &[u8],
    expected_build: &str,
    expected_inputs: Option<&ExpectedProgramInputs>,
) -> Result<Replay> {
    let e = decode(bytes)?;
    ensure(
        digest(expected_build) && e.build_id == expected_build,
        "compiler executable identity",
    )?;
    ensure(
        e.implementation == record::implementation(),
        "compiler source identity",
    )?;
    for s in [&e.sources, &e.asset_sha256] {
        ensure(
            s.iter().all(|s| digest(&s.sha256))
                && s.iter().map(|s| &s.path).collect::<BTreeSet<_>>().len() == s.len(),
            "snapshot identities",
        )?;
    }
    ensure(
        digest(&e.source_ast_sha256) && digest(&e.policy_sha256),
        "source/policy identity",
    )?;
    let contract = Contract::from_boundary(Some(&e.contract)).map_err(|err| err.to_string())?;
    ensure(
        contract.identity() == e.contract_sha256
            && contract.canonical_bytes() == e.contract.as_bytes(),
        "contract identity",
    )?;
    if let Some(expected) = expected_inputs {
        reference_expand::validate_program_metadata(&expected.program_metadata)?;
        ensure(
            digest(&expected.program_metadata_sha256)
                && hash(&expected.program_metadata)? == expected.program_metadata_sha256,
            "expected program metadata digest mismatch",
        )?;
        ensure(
            e.profile == expected.profile,
            "profile mismatch against expected inputs",
        )?;
        ensure(
            e.asset_files == expected.asset_files,
            "asset delivery mode mismatch against expected inputs",
        )?;
        ensure(
            e.sources == expected.sources,
            "source file inventory mismatch against expected inputs",
        )?;
        ensure(
            e.asset_sha256 == expected.asset_sha256,
            "asset snapshot mismatch against expected inputs",
        )?;
        ensure(
            e.source_ast_sha256 == expected.source_ast_sha256,
            "source AST digest mismatch against expected inputs",
        )?;
        ensure(
            e.policy_sha256 == expected.policy_sha256,
            "policy digest mismatch against expected inputs",
        )?;
        ensure(
            e.contract_sha256 == expected.contract_sha256,
            "contract digest mismatch against expected inputs",
        )?;
        ensure(
            e.graph_edges_limit == expected.graph_edges_limit,
            "graph edge limit mismatch against expected inputs",
        )?;
        ensure(
            e.solve_steps_limit == expected.solve_steps_limit,
            "solve step limit mismatch against expected inputs",
        )?;
    }
    ensure(
        e.program_metadata.is_some() == e.program_metadata_sha256.is_some(),
        "program metadata and digest must appear together",
    )?;
    if let (Some(meta), Some(meta_sha)) = (&e.program_metadata, &e.program_metadata_sha256) {
        ensure(digest(meta_sha), "invalid program metadata digest")?;
        ensure(hash(meta)? == *meta_sha, "program metadata digest mismatch")?;
        reference_expand::validate_program_metadata(meta)?;
        if let Some(expected) = expected_inputs {
            ensure(
                meta == &expected.program_metadata && *meta_sha == expected.program_metadata_sha256,
                "program metadata mismatch against expected inputs",
            )?;
        }
    }
    let mut out = Replay {
        status: e.status.clone(),
        certificates: 0,
        negative_queries: 0,
        witnesses: 0,
        capability_rules: vec![],
        restriction_expansions_verified: 0,
        metadata_bound: expected_inputs.is_some(),
    };
    if e.status == Status::Incomplete {
        ensure(
            e.work.is_none()
                && e.rules.is_empty()
                && e.nodes.is_empty()
                && e.restriction_expansions.is_empty()
                && e.diagnostic.as_ref().is_some_and(|s| !s.is_empty()),
            "incomplete analysis claims completed results",
        )?;
        return Ok(out);
    }
    if e.status == Status::NotRequested {
        ensure(
            !contract.requests_analysis()
                && e.graph.is_none()
                && e.program_metadata.is_none()
                && e.program_metadata_sha256.is_none()
                && e.runs.is_empty()
                && e.rules.is_empty()
                && e.resolutions.is_empty()
                && e.restriction_expansions.is_empty()
                && e.nodes.is_empty()
                && e.diagnostic.is_none()
                && e.work.as_ref().is_some_and(|w| {
                    w.graph_nodes == 0
                        && w.graph_edges == 0
                        && w.propagations == 0
                        && w.slice_nodes == 0
                        && w.visited_nodes == 0
                        && w.facts == 0
                        && w.applications == 0
                }),
            "false not-requested status",
        )?;
        return Ok(out);
    }
    let meta = e
        .program_metadata
        .as_ref()
        .ok_or("missing program metadata")?;
    let context = e.context.as_ref().ok_or("missing checked inputs")?;
    ensure(
        [
            &context.ir_sha256,
            &context.checked_ast_sha256,
            &context.admitted_policy_sha256,
            &context.bindings_sha256,
            &context.schemas_sha256,
        ]
        .iter()
        .all(|s| digest(s)),
        "checked input identity",
    )?;
    let lowering = e.lowering.as_ref().ok_or("missing lowering state")?;
    ensure(
        !lowering.overflow && !lowering.list_projection_overflow && lowering.ungranted.is_empty(),
        "lowering is incomplete",
    )?;
    let graph = e.graph.as_ref().ok_or("missing graph")?;
    ensure(
        graph.edges.len() <= e.graph_edges_limit
            && graph
                .edges
                .iter()
                .all(|edge| edge.from < graph.nodes && edge.to < graph.nodes),
        "graph shape or budget",
    )?;
    ensure(
        e.places.len() == graph.nodes
            && e.places.iter().all(|p| p.node < graph.nodes)
            && e.places
                .iter()
                .map(|p| p.node)
                .collect::<BTreeSet<_>>()
                .len()
                == graph.nodes,
        "place correspondence",
    )?;
    let mut places = BTreeSet::new();
    for p in &e.places {
        ensure(
            places.insert(canonical(&p.location)?),
            "duplicate place identity",
        )?;
        match &p.location {
            Location::Port { port, .. } => ensure(
                LifecyclePort::parse(port).is_some(),
                "unknown lifecycle port",
            )?,
            Location::Effect { effect } | Location::DirectEffect { effect } => {
                ensure(HostEffect::parse(effect).is_some(), "unknown host effect")?
            }
            _ => {}
        }
    }
    let meta_caps: BTreeMap<&str, &CapabilityDecl> = meta
        .capabilities
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let meta_actors: BTreeMap<&str, BTreeSet<&str>> = meta
        .actors
        .iter()
        .map(|a| {
            (
                a.actor.as_str(),
                a.uses.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    let store_nodes: BTreeMap<&str, usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::Store { field } => Some((field.as_str(), p.node)),
            _ => None,
        })
        .collect();
    let store_node_set: BTreeSet<usize> = store_nodes.values().copied().collect();
    let effect_nodes: BTreeMap<&str, usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::Effect { effect } => Some((effect.as_str(), p.node)),
            _ => None,
        })
        .collect();
    let direct_effect_nodes: BTreeMap<&str, usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::DirectEffect { effect } => Some((effect.as_str(), p.node)),
            _ => None,
        })
        .collect();
    let request_nodes: BTreeMap<(&str, &str), usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::Request { actor, capability } => {
                Some(((actor.as_str(), capability.as_str()), p.node))
            }
            _ => None,
        })
        .collect();
    let payload_nodes: BTreeMap<(&str, &str), usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::RequestPayload { actor, capability } => {
                Some(((actor.as_str(), capability.as_str()), p.node))
            }
            _ => None,
        })
        .collect();
    let occurrence_nodes: BTreeMap<(&str, &str), usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::RequestOccurrence { actor, capability } => {
                Some(((actor.as_str(), capability.as_str()), p.node))
            }
            _ => None,
        })
        .collect();
    let list_structure_nodes: BTreeMap<(&str, &str), usize> = e
        .places
        .iter()
        .filter_map(|p| match &p.location {
            Location::RequestListStructure { actor, capability } => {
                Some(((actor.as_str(), capability.as_str()), p.node))
            }
            _ => None,
        })
        .collect();

    // Exact bidirectional outward-sink universe correspondence against bound
    // `ProgramMetadata`: every required place must exist, no unexpected or
    // misclassified outward place may exist, and every required list-structure
    // path must have its exact `Select... + Step::Whole + Wrap...` edge.
    let expected_request_keys: BTreeSet<(&str, &str)> = meta
        .expected_requests
        .iter()
        .map(|r| (r.actor.as_str(), r.capability.as_str()))
        .collect();
    let actual_request_keys: BTreeSet<(&str, &str)> = request_nodes.keys().copied().collect();
    ensure(
        actual_request_keys == expected_request_keys,
        "request places do not match expected outward-sink universe",
    )?;

    let expected_payload_keys: BTreeSet<(&str, &str)> = meta
        .expected_requests
        .iter()
        .filter(|r| r.has_payload)
        .map(|r| (r.actor.as_str(), r.capability.as_str()))
        .collect();
    let actual_payload_keys: BTreeSet<(&str, &str)> = payload_nodes.keys().copied().collect();
    ensure(
        actual_payload_keys == expected_payload_keys,
        "request_payload places do not match expected outward-sink universe",
    )?;

    let expected_occurrence_keys: BTreeSet<(&str, &str)> = meta
        .expected_requests
        .iter()
        .filter(|r| r.has_occurrence)
        .map(|r| (r.actor.as_str(), r.capability.as_str()))
        .collect();
    let actual_occurrence_keys: BTreeSet<(&str, &str)> = occurrence_nodes.keys().copied().collect();
    ensure(
        actual_occurrence_keys == expected_occurrence_keys,
        "request_occurrence places do not match expected outward-sink universe",
    )?;

    let mut expected_list_paths: BTreeMap<(&str, &str), &[Vec<kernel::Seg>]> = BTreeMap::new();
    for req in &meta.expected_requests {
        if req.has_payload {
            let ref_paths = reference_expand::required_list_paths_for_capability(
                &contract,
                &meta.capabilities,
                &meta.records,
                &meta.unions,
                &req.capability,
            )?;
            ensure(
                req.required_list_paths == ref_paths,
                "program metadata required_list_paths contradicts contract schema",
            )?;
            if !req.required_list_paths.is_empty() {
                expected_list_paths.insert(
                    (req.actor.as_str(), req.capability.as_str()),
                    req.required_list_paths.as_slice(),
                );
            }
        }
    }
    let expected_list_keys: BTreeSet<(&str, &str)> = expected_list_paths.keys().copied().collect();
    let actual_list_keys: BTreeSet<(&str, &str)> = list_structure_nodes.keys().copied().collect();
    ensure(
        actual_list_keys == expected_list_keys,
        "request_list_structure places do not match expected outward-sink universe",
    )?;

    let expected_direct_effect_keys: BTreeSet<&str> = meta
        .expected_direct_effects
        .iter()
        .map(String::as_str)
        .collect();
    let actual_direct_effect_keys: BTreeSet<&str> = direct_effect_nodes.keys().copied().collect();
    ensure(
        actual_direct_effect_keys == expected_direct_effect_keys,
        "direct_effect places do not match expected outward-sink universe",
    )?;

    let expected_effect_keys: BTreeSet<&str> =
        meta.expected_effects.iter().map(String::as_str).collect();
    let actual_effect_keys: BTreeSet<&str> = effect_nodes.keys().copied().collect();
    ensure(
        actual_effect_keys == expected_effect_keys,
        "effect places do not match expected outward-sink universe",
    )?;

    for target in &meta.expected_store_targets {
        ensure(
            store_nodes.contains_key(target.as_str()),
            "missing expected store write target place",
        )?;
    }

    for p in &e.places {
        match &p.location {
            Location::DirectEffect { effect } => {
                let total = effect_nodes
                    .get(effect.as_str())
                    .copied()
                    .ok_or("direct effect place missing matching host effect place")?;
                ensure(
                    graph
                        .edges
                        .iter()
                        .any(|edge| edge.from == p.node && edge.to == total),
                    "direct effect place missing edge to host effect",
                )?;
            }
            Location::Request { actor, capability } => {
                let decl = meta_caps
                    .get(capability.as_str())
                    .copied()
                    .ok_or("request place names undeclared capability")?;
                ensure(
                    meta_actors
                        .get(actor.as_str())
                        .is_some_and(|uses| uses.contains(capability.as_str())),
                    "request place actor lacks capability grant",
                )?;
                if decl.kind == OperationKind::StoreWrite.name() {
                    let target = decl
                        .store_target
                        .as_deref()
                        .ok_or("store_write capability missing store_target")?;
                    let store_node = store_nodes
                        .get(target)
                        .copied()
                        .ok_or("store_write request place missing destination store place")?;
                    ensure(
                        graph
                            .edges
                            .iter()
                            .any(|edge| edge.from == p.node && edge.to == store_node),
                        "store_write request place missing edge to destination store",
                    )?;
                }
                match &decl.adapter {
                    AdapterBinding::Selectable { effect, .. } => {
                        let eff_node = effect_nodes
                            .get(effect.as_str())
                            .copied()
                            .ok_or("selectable capability request missing host effect place")?;
                        ensure(
                            graph
                                .edges
                                .iter()
                                .any(|edge| edge.from == p.node && edge.to == eff_node),
                            "selectable capability request missing edge to host effect",
                        )?;
                    }
                    AdapterBinding::NoOutwardEffect { .. } => {
                        ensure(
                            !graph.edges.iter().any(|edge| {
                                edge.from == p.node && store_node_set.contains(&edge.to)
                            }),
                            "no_outward_effect capability writes directly to store",
                        )?;
                    }
                    AdapterBinding::NonHost | AdapterBinding::OutsideContract { .. } => {}
                }
            }
            Location::RequestPayload { actor, capability } => {
                ensure(
                    meta_caps.contains_key(capability.as_str()),
                    "request payload place names undeclared capability",
                )?;
                ensure(
                    meta_actors
                        .get(actor.as_str())
                        .is_some_and(|uses| uses.contains(capability.as_str())),
                    "request payload place actor lacks capability grant",
                )?;
                let total = request_nodes
                    .get(&(actor.as_str(), capability.as_str()))
                    .copied()
                    .ok_or("request sub-place missing matching request place")?;
                ensure(
                    graph
                        .edges
                        .iter()
                        .any(|edge| edge.from == p.node && edge.to == total),
                    "request sub-place missing edge to request place",
                )?;
                if let Some(req_paths) =
                    expected_list_paths.get(&(actor.as_str(), capability.as_str()))
                {
                    let list_node = list_structure_nodes
                        .get(&(actor.as_str(), capability.as_str()))
                        .copied()
                        .ok_or(
                            "list-bearing request payload missing request_list_structure place",
                        )?;
                    let expected_step_seqs: BTreeSet<Vec<kernel::Step>> = req_paths
                        .iter()
                        .map(|path| reference_expand::list_projection_steps(path))
                        .collect();
                    for expected_steps in &expected_step_seqs {
                        ensure(
                            graph.edges.iter().any(|edge| {
                                edge.from == p.node
                                    && edge.to == list_node
                                    && edge.steps == *expected_steps
                            }),
                            "request payload missing exact list-structure projection edge",
                        )?;
                    }
                    ensure(
                        graph.edges.iter().all(|edge| {
                            edge.from != p.node
                                || edge.to != list_node
                                || expected_step_seqs.contains(&edge.steps)
                        }),
                        "request payload has unexpected edge to request_list_structure",
                    )?;
                }
            }
            Location::RequestListStructure { actor, capability } => {
                ensure(
                    meta_caps.contains_key(capability.as_str()),
                    "request_list_structure place names undeclared capability",
                )?;
                ensure(
                    meta_actors
                        .get(actor.as_str())
                        .is_some_and(|uses| uses.contains(capability.as_str())),
                    "request_list_structure place actor lacks capability grant",
                )?;
                let req_paths = expected_list_paths
                    .get(&(actor.as_str(), capability.as_str()))
                    .copied()
                    .ok_or(
                        "request_list_structure place declared without required list projections",
                    )?;
                ensure(
                    request_nodes.contains_key(&(actor.as_str(), capability.as_str())),
                    "request_list_structure place missing matching request place",
                )?;
                let payload = payload_nodes
                    .get(&(actor.as_str(), capability.as_str()))
                    .copied()
                    .ok_or("request_list_structure place missing matching request_payload place")?;
                for path in req_paths {
                    let expected_steps = reference_expand::list_projection_steps(path);
                    ensure(
                        graph.edges.iter().any(|edge| {
                            edge.from == payload
                                && edge.to == p.node
                                && edge.steps == expected_steps
                        }),
                        "request_list_structure place missing exact projection edge from request_payload",
                    )?;
                }
            }
            Location::RequestOccurrence { actor, capability } => {
                ensure(
                    meta_caps.contains_key(capability.as_str()),
                    "request occurrence place names undeclared capability",
                )?;
                ensure(
                    meta_actors
                        .get(actor.as_str())
                        .is_some_and(|uses| uses.contains(capability.as_str())),
                    "request occurrence place actor lacks capability grant",
                )?;
                let total = request_nodes
                    .get(&(actor.as_str(), capability.as_str()))
                    .copied()
                    .ok_or("request sub-place missing matching request place")?;
                ensure(
                    graph
                        .edges
                        .iter()
                        .any(|edge| edge.from == p.node && edge.to == total),
                    "request sub-place missing edge to request place",
                )?;
            }
            Location::Port {
                actor,
                capability,
                port,
            } => {
                let decl = meta_caps
                    .get(capability.as_str())
                    .copied()
                    .ok_or("port place names undeclared capability")?;
                ensure(
                    meta_actors
                        .get(actor.as_str())
                        .is_some_and(|uses| uses.contains(capability.as_str())),
                    "port place actor lacks capability grant",
                )?;
                let kind = OperationKind::parse(&decl.kind)
                    .ok_or("unknown operation kind in program metadata")?;
                let parsed_port = LifecyclePort::parse(port).ok_or("unknown lifecycle port")?;
                ensure(
                    port_role(kind, parsed_port) != PortRole::Absent,
                    "port place not valid for capability operation kind",
                )?;
            }
            _ => {}
        }
    }
    let mut cap_names = BTreeSet::new();
    let mut prev_cap: Option<&str> = None;
    let mut no_outward_caps = BTreeSet::new();
    for entry in &e.capabilities {
        ensure(
            cap_names.insert(entry.capability.as_str()),
            "duplicate capability classification",
        )?;
        if let Some(prev) = prev_cap {
            ensure(
                prev < entry.capability.as_str(),
                "capability classifications not sorted",
            )?;
        }
        prev_cap = Some(entry.capability.as_str());
        match &entry.effect {
            CapabilityEffect::Outward => {}
            CapabilityEffect::Selectable { adapter, effect } => {
                let parsed_adapter = HostAdapter::parse(adapter)
                    .ok_or("unknown host adapter in capability classification")?;
                let parsed_effect = HostEffect::parse(effect)
                    .ok_or("unknown host effect in capability classification")?;
                ensure(
                    host_adapter_effect(parsed_adapter) == AdapterEffect::Selectable(parsed_effect),
                    "selectable capability classification mismatch",
                )?;
            }
            CapabilityEffect::NoOutwardEffect { adapter } => {
                let parsed_adapter = HostAdapter::parse(adapter)
                    .ok_or("unknown host adapter in capability classification")?;
                ensure(
                    host_adapter_effect(parsed_adapter) == AdapterEffect::NoOutwardEffect,
                    "no_outward_effect capability classification mismatch",
                )?;
                no_outward_caps.insert(entry.capability.as_str());
            }
        }
    }
    if !no_outward_caps.is_empty() {
        for p in &e.places {
            if let Location::Request { capability, .. } = &p.location
                && no_outward_caps.contains(capability.as_str())
            {
                ensure(
                    !graph
                        .edges
                        .iter()
                        .any(|edge| edge.from == p.node && store_node_set.contains(&edge.to)),
                    "no_outward_effect capability writes directly to store",
                )?;
            }
        }
    }
    let request_cap_names: BTreeSet<&str> = request_nodes.keys().map(|(_, cap)| *cap).collect();
    for cap in &request_cap_names {
        ensure(
            cap_names.contains(cap),
            "missing capability classification for request place",
        )?;
    }
    ensure(
        cap_names == request_cap_names,
        "extraneous capability classification without request place",
    )?;
    for entry in &e.capabilities {
        let decl = meta_caps
            .get(entry.capability.as_str())
            .copied()
            .ok_or("capability classification names undeclared capability")?;
        let expected_effect = match &decl.adapter {
            AdapterBinding::NonHost | AdapterBinding::OutsideContract { .. } => {
                CapabilityEffect::Outward
            }
            AdapterBinding::Selectable { adapter, effect } => CapabilityEffect::Selectable {
                adapter: adapter.clone(),
                effect: effect.clone(),
            },
            AdapterBinding::NoOutwardEffect { adapter } => CapabilityEffect::NoOutwardEffect {
                adapter: adapter.clone(),
            },
        };
        ensure(
            entry.effect == expected_effect,
            "capability classification contradicts program metadata",
        )?;
    }
    for r in &e.resolutions {
        ensure(
            r.seeds.iter().all(|s| s.node < graph.nodes)
                && r.probes.iter().all(|p| p.node < graph.nodes),
            "endpoint node outside graph",
        )?;
    }
    for exp in &e.restriction_expansions {
        ensure(
            exp.forbidden_probes.iter().all(|p| p.node < graph.nodes),
            "restriction probe node outside graph",
        )?;
    }
    if !e.runs.is_empty() {
        let numeric = e.numeric_graph.as_ref().ok_or("missing checker graph")?;
        let mut budget = Budget(crate::limits::flow_replay_total_work());
        for run in &e.runs {
            check_run(graph, numeric, run, &mut out, &mut budget)?;
        }
    }
    complete_observation(&e, graph)?;
    rules(&e, &contract, meta, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_short_witnesses_pay_for_the_complete_graph_and_seed_scan() {
        let graph = kernel::Graph {
            nodes: 3,
            edges: std::iter::once(kernel::Edge {
                from: 0,
                to: 1,
                steps: vec![],
                site: 0,
            })
            .chain((0..2047).map(|_| kernel::Edge {
                from: 2,
                to: 2,
                steps: vec![],
                site: 0,
            }))
            .collect(),
        };
        let seeds = vec![kernel::Seed {
            node: 0,
            path: vec![],
        }];
        let w = Witness {
            node: 1,
            fact: kernel::Fact {
                seed: 0,
                path: vec![],
                control: false,
            },
            edges: vec![0],
        };
        let mut budget = Budget(4096);
        witness_work(&graph, &seeds, &w, &mut budget).unwrap();
        assert!(witness_work(&graph, &seeds, &w, &mut budget).is_err());
        let mut zero = w;
        zero.node = 0;
        zero.edges.clear();
        assert!(
            witness_work(&graph, &seeds, &zero, &mut Budget(2048)).is_err(),
            "zero-edge replay still validates every seed"
        );
    }
}
