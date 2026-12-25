//! Contract resolution and rule checking (IFC-FLOW2 and IFC-FLOW3, LAB-041
//! and LAB-042).
//!
//! Resolves each contract node against one checked program, lowers the
//! program to a flow graph, and decides each rule from the facts of its own
//! source at its own sink. A rule's outcome is a function of the program and
//! that rule's two endpoints, and no rule reads another rule's result.
//!
//! Work is shared where sharing cannot change a result. Rules whose sources
//! resolve to the same places share one propagation, with one budget. A
//! propagation is confined to the nodes that reach a sink of one of those
//! rules, or the place for writes the analysis does not follow; what the
//! kernel records for a fact at such a node does not depend on which other
//! nodes were included. The graph itself is still built for the whole
//! program, once, and each propagation's result is checked with one pass
//! over the graph's edges.
//!
//! A result is reported only when the kernel's checkers accept the slice and
//! the solution and, for a violation, when the witness replays edge by edge.
//! Anything else is `FLOW_CONTRACT_INCOMPLETE` with no partial result.
//!
//! `checked` states that every rule of the contract was checked against this
//! graph. It is not a statement that the program is safe, and nothing here is
//! a whole-program proof. The shared graph checker has separately recorded
//! verification evidence; lowering and this orchestration remain unproved.
//! Tests are test evidence.
use super::contract::{Contract, Endpoint, NodeKind, ResultPort, Segment};
use super::kernel::{self, Fact, NodeId, Seed, Seg, Solution};
use super::lower::{self, Lowered, Place, ReaderLinks};
use super::sites::Sites;
use super::verified_bridge::{Arrival, CheckedVerdict, RuleAsk};
use super::vocabulary::{
    Code, ContractStatus, DependencyKind, HostEffect, LifecyclePort, OperationKind, PortRole,
    RuleStatus, UnresolvedReason, operation_kind,
};
use crate::ast::{self, Span, Type};
use crate::check::Policy;
use crate::{Diagnostic, RelatedDiagnostic, ir};
use std::collections::{BTreeMap, BTreeSet};

/// Operational bounds. Exceeding one is exhaustion, never a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Edges the lowering may build.
    pub graph_edges: usize,
    /// Edges one propagation may examine.
    pub solve_steps: usize,
}

/// Counts of what one analysis did. They describe cost, not a result: two
/// contracts that give a rule the same outcome can differ in every one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Nodes and edges of the flow graph of the whole program.
    pub graph_nodes: usize,
    pub graph_edges: usize,
    /// Propagations run: one per distinct resolved source, and one for
    /// values the analysis cannot trace when the program has any.
    pub propagations: usize,
    /// The remaining counts are summed over the propagations.
    /// Nodes that reach a sink the propagation was run for.
    pub slice_nodes: usize,
    /// Nodes that came to hold a fact.
    pub visited_nodes: usize,
    pub facts: usize,
    /// Edges a fact was carried over.
    pub applications: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            graph_edges: crate::limits::flow_graph_edges(),
            solve_steps: crate::limits::flow_solve_steps(),
        }
    }
}

/// Witness steps shown from each end of a longer path.
const WITNESS_SHOWN: usize = 32;

/// Everything the analysis reads. All of it has already been admitted by the
/// checks that own it.
pub struct Inputs<'a> {
    pub contract: &'a Contract,
    /// The checked source, for capability declarations and their types.
    pub source: &'a ast::Program,
    pub ir: &'a ir::Program,
    pub policy: &'a Policy,
    /// The admitted binding of each operation.
    pub bindings: &'a BTreeMap<String, crate::providers::Binding>,
    /// Record schemas by name.
    pub schemas: &'a BTreeMap<String, BTreeMap<String, Type>>,
    pub sites: &'a Sites,
    pub reader: ReaderLinks<'a>,
    /// Whether bundled assets are requested as files.
    pub asset_files: bool,
    #[cfg(feature = "release-evidence")]
    pub capture: Option<&'a super::evidence::Capture>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeReport {
    pub id: String,
    pub kind: NodeKind,
    /// Why the endpoint does not resolve against this program, if it does not.
    pub unresolved: Option<UnresolvedReason>,
    /// False for a resolved endpoint with no occurrence in the program.
    pub used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleReport {
    pub id: String,
    pub from: String,
    pub to: String,
    pub status: RuleStatus,
    /// Present exactly for a violated rule.
    pub dependency: Option<DependencyKind>,
}

/// The outcome of checking one contract against one program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// `None` when a rule did not pass: a failed compilation has no contract
    /// status.
    pub status: Option<ContractStatus>,
    pub nodes: Vec<NodeReport>,
    pub rules: Vec<RuleReport>,
    /// Ordered by rule ID, then node ID, then code.
    pub diagnostics: Vec<Diagnostic>,
    /// What the analysis cost. Not part of the result.
    pub work: Work,
}

impl Report {
    /// No contract, or a contract without edges: nothing is resolved and no
    /// propagation is run.
    pub const fn not_requested() -> Self {
        Self {
            status: Some(ContractStatus::NotRequested),
            nodes: Vec::new(),
            rules: Vec::new(),
            diagnostics: Vec::new(),
            work: Work {
                graph_nodes: 0,
                graph_edges: 0,
                propagations: 0,
                slice_nodes: 0,
                visited_nodes: 0,
                facts: 0,
                applications: 0,
            },
        }
    }
}

fn incomplete(cause: &str) -> Diagnostic {
    Diagnostic::new(
        Code::Incomplete.name(),
        format!("flow contract analysis is incomplete: {cause}; no result is reported"),
        0,
        0,
    )
}

fn seg(segment: &Segment) -> Seg {
    match segment {
        Segment::Field(name) => Seg::Field(name.clone()),
        Segment::Each => Seg::Each,
        Segment::Variant(name) => Seg::Variant(name.clone()),
    }
}

fn path(segments: &[Segment]) -> Vec<Seg> {
    segments.iter().map(seg).collect()
}

/// The endpoint as the contract wrote it, for a diagnostic. Every name in it
/// has resolved against a source declaration.
fn describe(endpoint: &Endpoint) -> String {
    fn fields(segments: &[Segment]) -> String {
        let mut out = String::from("[");
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            match segment {
                Segment::Field(name) => out.push_str(name),
                Segment::Each => out.push_str("each"),
                Segment::Variant(name) => {
                    out.push_str("variant ");
                    out.push_str(name);
                }
            }
        }
        out.push(']');
        out
    }
    match endpoint {
        Endpoint::UserInput { input } => format!("user_input {input}"),
        Endpoint::CapabilityResult {
            capability,
            port,
            field_path,
        } => format!(
            "capability_result {capability} {} {}",
            port.map_or("result", ResultPort::name),
            fields(field_path)
        ),
        Endpoint::CapabilityArgument {
            capability,
            field_path,
        } => format!("capability_argument {capability} {}", fields(field_path)),
        Endpoint::HostEffect { effect } => format!("host_effect {}", effect.name()),
    }
}

enum Target {
    Source {
        seeds: Vec<Seed>,
        /// A declared site whose owner is in a view the lowering walked and
        /// whose element it did not find.
        unseen: Option<Span>,
    },
    Sink {
        probes: Vec<(NodeId, Vec<Seg>)>,
    },
}

struct Resolver<'a> {
    inputs: &'a Inputs<'a>,
    lowered: &'a Lowered,
    place_table: flow_lower_checked::resolve::PlaceTable,
    site_ids: BTreeMap<String, usize>,
    cap_ids: BTreeMap<String, usize>,
}

impl<'a> Resolver<'a> {
    fn new(inputs: &'a Inputs<'a>, lowered: &'a Lowered) -> Self {
        use flow_lower_checked::resolve::{
            EffectEntry, PlaceTable, PortEntry, RequestEntry, SiteEntry,
        };
        let mut site_ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut cap_ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut actor_ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut sites = Vec::new();
        let mut ports = Vec::new();
        let mut requests = Vec::new();
        let mut effects = Vec::new();

        for (place, &node) in &lowered.places {
            match place {
                Place::Site(name) => {
                    let next = site_ids.len();
                    let site_id = *site_ids.entry(name.clone()).or_insert(next);
                    sites.push(SiteEntry { site_id, node });
                }
                Place::Port {
                    actor,
                    capability,
                    port,
                } => {
                    if let Some(kind) = Self::declaration_kind(inputs.source, capability) {
                        let next_actor = actor_ids.len();
                        let actor_id = *actor_ids.entry(actor.clone()).or_insert(next_actor);
                        let next_cap = cap_ids.len();
                        let cap_id = *cap_ids.entry(capability.clone()).or_insert(next_cap);
                        ports.push(PortEntry {
                            actor_id,
                            cap_id,
                            kind: Self::checked_kind(kind),
                            port: Self::checked_port(*port),
                            node,
                            root_ty: 0,
                        });
                    }
                }
                Place::Request { actor, capability } => {
                    if let Some(kind) = Self::declaration_kind(inputs.source, capability) {
                        let next_actor = actor_ids.len();
                        let actor_id = *actor_ids.entry(actor.clone()).or_insert(next_actor);
                        let next_cap = cap_ids.len();
                        let cap_id = *cap_ids.entry(capability.clone()).or_insert(next_cap);
                        requests.push(RequestEntry {
                            actor_id,
                            cap_id,
                            kind: Self::checked_kind(kind),
                            node,
                            root_ty: 0,
                        });
                    }
                }
                Place::Effect(effect) => {
                    effects.push(EffectEntry {
                        effect_id: Self::checked_effect_id(*effect),
                        node,
                    });
                }
                _ => {}
            }
        }

        Self {
            inputs,
            lowered,
            place_table: PlaceTable {
                sites,
                ports,
                requests,
                effects,
            },
            site_ids,
            cap_ids,
        }
    }

    fn declaration_kind(source: &ast::Program, capability: &str) -> Option<OperationKind> {
        if let Some(operation) = source.operations.iter().find(|op| op.name == capability) {
            return Some(operation_kind(operation.kind));
        }
        source
            .capabilities
            .iter()
            .any(|item| item.name == capability)
            .then_some(OperationKind::StoreWrite)
    }

    const fn checked_effect_id(effect: HostEffect) -> usize {
        match effect {
            HostEffect::ExternalOpen => 0,
            HostEffect::RoutePublish => 1,
            HostEffect::ClipboardWrite => 2,
            HostEffect::PreferenceStore => 3,
            HostEffect::AssetRequest => 4,
        }
    }
    /// The payload type of `variant` of union `name`: `None` when `name` is
    /// not a union, `Some(None)` when the union has no such variant.
    fn variant(&self, name: &str, variant: &str) -> Option<Option<&Type>> {
        const NULL: Type = Type::Null;
        if let Some(union) = self
            .inputs
            .source
            .unions
            .iter()
            .find(|union| union.name == name)
        {
            return Some(
                union
                    .variants
                    .iter()
                    .find(|(item, _)| item == variant)
                    .map(|(_, payload)| payload.as_ref().unwrap_or(&NULL)),
            );
        }
        self.inputs.policy.unions.get(name).map(|variants| {
            variants
                .get(variant)
                .map(|payload| payload.as_ref().unwrap_or(&NULL))
        })
    }

    fn record(&self, name: &str) -> Option<&BTreeMap<String, Type>> {
        self.inputs
            .schemas
            .get(name)
            .or_else(|| self.inputs.policy.records.get(name))
    }

    /// Whether `segments` is a path of `ty` (v1 section 1.2).
    /// Also validates the unrolled type-path steps through the same-source
    /// Verus-verified `flow_lower_checked::resolve::walk_type_path` (`FL-03`).
    fn walk(&self, ty: &Type, segments: &[Segment]) -> Result<(), UnresolvedReason> {
        use flow_lower_checked::{
            model::Segment as CheckedSegment,
            resolve::{CoreType, OPTION_SOME_VARIANT, TypeTable, WalkResult, walk_type_path},
        };
        let mut ty = ty;
        let mut checked_types: Vec<CoreType> = Vec::with_capacity(segments.len() + 1);
        let mut checked_path: Vec<CheckedSegment> = Vec::with_capacity(segments.len());
        let mut next_name_id: usize = OPTION_SOME_VARIANT + 1;
        let mut name_ids: BTreeMap<&str, usize> = BTreeMap::new();
        for segment in segments {
            let next_ty_idx = checked_types.len() + 1;
            let (node_ty, checked_seg, next_ty) = match (segment, ty) {
                (Segment::Each, Type::List(inner)) => (
                    CoreType::List(next_ty_idx),
                    CheckedSegment::Each,
                    inner.as_ref(),
                ),
                (Segment::Each, _) => return Err(UnresolvedReason::NotAList),
                (Segment::Variant(name), Type::Option(inner)) => {
                    if name != "some" {
                        return Err(UnresolvedReason::UnknownVariant);
                    }
                    (
                        CoreType::Option(next_ty_idx),
                        CheckedSegment::Variant(OPTION_SOME_VARIANT),
                        inner.as_ref(),
                    )
                }
                (Segment::Field(_), Type::List(_) | Type::Option(_)) => {
                    return Err(UnresolvedReason::UnknownField);
                }
                (Segment::Variant(_), Type::List(_)) => {
                    return Err(UnresolvedReason::UnknownVariant);
                }
                (_, Type::Record(record)) => {
                    let name = match segment {
                        Segment::Field(name) | Segment::Variant(name) => name.as_str(),
                        Segment::Each => "",
                    };
                    if let Some(payload) = self.variant(record, name) {
                        if !matches!(segment, Segment::Variant(_)) {
                            return Err(UnresolvedReason::UnknownField);
                        }
                        let payload_ty = payload.ok_or(UnresolvedReason::UnknownVariant)?;
                        let vid = *name_ids.entry(name).or_insert_with(|| {
                            let id = next_name_id;
                            next_name_id += 1;
                            id
                        });
                        (
                            CoreType::Union(vec![(vid, next_ty_idx)]),
                            CheckedSegment::Variant(vid),
                            payload_ty,
                        )
                    } else if let Some(fields) = self.record(record) {
                        let Segment::Field(name) = segment else {
                            return Err(UnresolvedReason::UnknownVariant);
                        };
                        let field_ty = fields.get(name).ok_or(UnresolvedReason::UnknownField)?;
                        let fid = *name_ids.entry(name.as_str()).or_insert_with(|| {
                            let id = next_name_id;
                            next_name_id += 1;
                            id
                        });
                        (
                            CoreType::Record(vec![(fid, next_ty_idx)]),
                            CheckedSegment::Field(fid),
                            field_ty,
                        )
                    } else {
                        // A scalar or another name without fields.
                        return Err(UnresolvedReason::PathNotTraversable);
                    }
                }
                _ => return Err(UnresolvedReason::PathNotTraversable),
            };
            checked_types.push(node_ty);
            checked_path.push(checked_seg);
            ty = next_ty;
        }
        checked_types.push(CoreType::Prim);
        let table = TypeTable {
            types: checked_types,
            max_depth: segments.len(),
        };
        match walk_type_path(&table, 0, &checked_path) {
            WalkResult::Ok(_) => Ok(()),
            WalkResult::Err(_) => Err(UnresolvedReason::PathNotTraversable),
        }
    }

    /// The kind, input type and output type of the source declaration
    /// `capability` names. No alias and no nearest name is tried.
    fn declaration(&self, capability: &str) -> Option<(OperationKind, Type, Type)> {
        let source = self.inputs.source;
        if let Some(operation) = source.operations.iter().find(|op| op.name == capability) {
            return Some((
                operation_kind(operation.kind),
                operation.input.clone(),
                operation.output.clone(),
            ));
        }
        let write = source
            .capabilities
            .iter()
            .find(|item| item.name == capability)?;
        let ty = source
            .data
            .iter()
            .find(|store| store.name == write.store)
            .and_then(|store| store.fields.iter().find(|field| field.name == write.field))
            .map_or(Type::Never, |field| field.ty.clone());
        Some((OperationKind::StoreWrite, ty, Type::Never))
    }

    /// Whether the view that owns `input` was walked by the lowering.
    fn owner_walked(&self, input: &str) -> bool {
        let owner = input.split('/').next().unwrap_or(input);
        let Some(component) = owner.strip_prefix("component:") else {
            return true;
        };
        self.lowered.instantiated.contains(component)
            || (self.inputs.sites.generic(owner) && self.lowered.unplaced_generic)
    }

    fn checked_port_role(kind: OperationKind, port: LifecyclePort) -> PortRole {
        use flow_lower_checked::resolve::{
            LifecyclePort as CheckedPort, OperationKind as CheckedKind, PortRole as CheckedRole,
            port_role as verified_port_role,
        };
        let ck = match kind {
            OperationKind::Query => CheckedKind::Query,
            OperationKind::Mutation => CheckedKind::Mutation,
            OperationKind::Stream => CheckedKind::Stream,
            OperationKind::View => CheckedKind::View,
            OperationKind::StoreWrite => CheckedKind::StoreWrite,
        };
        let cp = match port {
            LifecyclePort::Request => CheckedPort::Request,
            LifecyclePort::Result => CheckedPort::Result,
            LifecyclePort::Item => CheckedPort::Item,
            LifecyclePort::Error => CheckedPort::Error,
            LifecyclePort::Terminal => CheckedPort::Terminal,
            LifecyclePort::Cleanup => CheckedPort::Cleanup,
        };
        match verified_port_role(ck, cp) {
            CheckedRole::Source { fields } => PortRole::Source { fields },
            CheckedRole::Sink => PortRole::Sink,
            CheckedRole::NotSelectable => PortRole::NotSelectable,
            CheckedRole::Absent => PortRole::Absent,
        }
    }

    fn checked_kind(kind: OperationKind) -> flow_lower_checked::resolve::OperationKind {
        use flow_lower_checked::resolve::OperationKind as CheckedKind;
        match kind {
            OperationKind::Query => CheckedKind::Query,
            OperationKind::Mutation => CheckedKind::Mutation,
            OperationKind::Stream => CheckedKind::Stream,
            OperationKind::View => CheckedKind::View,
            OperationKind::StoreWrite => CheckedKind::StoreWrite,
        }
    }

    fn checked_port(port: LifecyclePort) -> flow_lower_checked::resolve::LifecyclePort {
        use flow_lower_checked::resolve::LifecyclePort as CheckedPort;
        match port {
            LifecyclePort::Request => CheckedPort::Request,
            LifecyclePort::Result => CheckedPort::Result,
            LifecyclePort::Item => CheckedPort::Item,
            LifecyclePort::Error => CheckedPort::Error,
            LifecyclePort::Terminal => CheckedPort::Terminal,
            LifecyclePort::Cleanup => CheckedPort::Cleanup,
        }
    }

    fn resolve(&self, endpoint: &Endpoint) -> Result<Target, UnresolvedReason> {
        use flow_lower_checked::resolve::{
            CoreType, SinkEndpoint, SinkResolution, SourceEndpoint, SourceResolution, TypeTable,
            resolve_sink_endpoint, resolve_source_endpoint,
        };
        let trivial_types = TypeTable {
            types: vec![CoreType::Prim],
            max_depth: 0,
        };
        match endpoint {
            Endpoint::UserInput { input } => {
                let declared = self
                    .inputs
                    .sites
                    .declared()
                    .get(input)
                    .ok_or(UnresolvedReason::UnknownInput)?;
                let site_id = self.site_ids.get(input).copied().unwrap_or(usize::MAX);
                match resolve_source_endpoint(
                    &self.place_table,
                    &trivial_types,
                    &SourceEndpoint::UserInput { site_id },
                ) {
                    SourceResolution::Resolved(resolved) => Ok(Target::Source {
                        seeds: resolved
                            .into_iter()
                            .map(|s| Seed {
                                node: s.node,
                                path: Vec::new(),
                            })
                            .collect(),
                        unseen: None,
                    }),
                    SourceResolution::Unseen | SourceResolution::Rejected => Ok(Target::Source {
                        seeds: Vec::new(),
                        unseen: self.owner_walked(input).then_some(*declared),
                    }),
                }
            }
            Endpoint::CapabilityResult {
                capability,
                port,
                field_path,
            } => {
                let (kind, _, output) = self
                    .declaration(capability)
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                let port = match port {
                    None => LifecyclePort::Result,
                    Some(ResultPort::Error) => LifecyclePort::Error,
                    Some(ResultPort::Item) => LifecyclePort::Item,
                    Some(ResultPort::Terminal) => LifecyclePort::Terminal,
                };
                match Self::checked_port_role(kind, port) {
                    PortRole::Source { fields: true } => self.walk(&output, field_path)?,
                    PortRole::Source { fields: false } => {
                        if !field_path.is_empty() {
                            return Err(UnresolvedReason::PathNotTraversable);
                        }
                    }
                    PortRole::Sink | PortRole::NotSelectable | PortRole::Absent => {
                        return Err(UnresolvedReason::PortNotOnOperationKind);
                    }
                }
                let cap_id = self.cap_ids.get(capability).copied().unwrap_or(usize::MAX);
                let cport = Self::checked_port(port);
                let seed_path = path(field_path);
                let seeds = match resolve_source_endpoint(
                    &self.place_table,
                    &trivial_types,
                    &SourceEndpoint::CapabilityResult {
                        cap_id,
                        port: cport,
                        path: Vec::new(),
                    },
                ) {
                    SourceResolution::Resolved(resolved) => resolved
                        .into_iter()
                        .map(|s| Seed {
                            node: s.node,
                            path: seed_path.clone(),
                        })
                        .collect(),
                    SourceResolution::Unseen => Vec::new(),
                    SourceResolution::Rejected => {
                        return Err(UnresolvedReason::PortNotOnOperationKind);
                    }
                };
                Ok(Target::Source {
                    seeds,
                    unseen: None,
                })
            }
            Endpoint::CapabilityArgument {
                capability,
                field_path,
            } => {
                let (kind, input, _) = self
                    .declaration(capability)
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                if Self::checked_port_role(kind, LifecyclePort::Request) != PortRole::Sink {
                    return Err(UnresolvedReason::PortNotOnOperationKind);
                }
                self.walk(&input, field_path)?;
                let cap_id = self.cap_ids.get(capability).copied().unwrap_or(usize::MAX);
                let probe_path = path(field_path);
                let probes = match resolve_sink_endpoint(
                    &self.place_table,
                    &trivial_types,
                    &SinkEndpoint::CapabilityArgument {
                        cap_id,
                        path: Vec::new(),
                    },
                ) {
                    SinkResolution::Resolved(resolved) => resolved
                        .into_iter()
                        .map(|p| (p.node, probe_path.clone()))
                        .collect(),
                    SinkResolution::Unseen => Vec::new(),
                    SinkResolution::Rejected => {
                        return Err(UnresolvedReason::PortNotOnOperationKind);
                    }
                };
                Ok(Target::Sink { probes })
            }
            Endpoint::HostEffect { effect } => {
                let effect_id = Self::checked_effect_id(*effect);
                let probes = match resolve_sink_endpoint(
                    &self.place_table,
                    &trivial_types,
                    &SinkEndpoint::HostEffect { effect_id },
                ) {
                    SinkResolution::Resolved(resolved) => {
                        resolved.into_iter().map(|p| (p.node, Vec::new())).collect()
                    }
                    SinkResolution::Unseen | SinkResolution::Rejected => Vec::new(),
                };
                Ok(Target::Sink { probes })
            }
        }
    }
}

struct Solved {
    seeds: Vec<Seed>,
    /// The nodes the solution was computed for. It says nothing elsewhere.
    slice: Vec<bool>,
    solution: Solution,
    /// Retains the exact checked graph/certificate and symbol identities.
    verified: super::verified_bridge::VerifiedRun,
    #[cfg(feature = "release-evidence")]
    evidence_run: Option<usize>,
}

/// One lowered program, its adjacency, and what has been spent on it.
struct Engine<'a> {
    #[cfg(feature = "release-evidence")]
    capture: Option<&'a super::evidence::Capture>,
    lowered: &'a Lowered,
    index: kernel::Index,
    prepared: super::verified_bridge::PreparedGraph,
    limits: Limits,
    work: Work,
}

impl Engine<'_> {
    /// The facts of `seeds` at every node that reaches one of `roots`. Both
    /// the slice and the solution are checked before they are used.
    fn solved(&mut self, seeds: &[Seed], roots: &[NodeId]) -> Result<Solved, Diagnostic> {
        let graph = &self.lowered.graph;
        let slice = kernel::backward(graph, &self.index, roots)
            .ok_or_else(|| incomplete("a sink is not a node of the flow graph"))?;
        if !self.prepared.closed(roots, &slice) {
            return Err(incomplete("a sink slice did not check"));
        }
        let (solution, work) =
            kernel::solve_within(graph, &self.index, seeds, &slice, self.limits.solve_steps)
                .map_err(|_| incomplete("propagation exceeds its budget"))?;
        let verified = self
            .prepared
            .certify(roots, seeds, &slice, &solution)
            .ok_or_else(|| incomplete("the propagation result did not check"))?;
        self.work.propagations += 1;
        self.work.slice_nodes += work.slice;
        self.work.visited_nodes += work.visited;
        self.work.facts += work.facts;
        self.work.applications += work.applications;
        #[cfg(feature = "release-evidence")]
        let evidence_run = self
            .capture
            .and_then(|c| verified.capture(c, roots, seeds, &solution));
        Ok(Solved {
            #[cfg(feature = "release-evidence")]
            evidence_run,
            seeds: seeds.to_vec(),
            slice,
            solution,
            verified,
        })
    }
}

/// The first fact of `solved` at any of `probes`, value facts before control
/// facts, with the probe it answers and its replayed path.
fn arrival(
    lowered: &Lowered,
    solved: &mut Solved,
    probes: &[(NodeId, Vec<Seg>)],
    #[cfg(feature = "release-evidence")] capture: Option<&super::evidence::Capture>,
) -> Result<Option<Arrival>, Diagnostic> {
    let mut best: Option<(usize, NodeId, &Fact)> = None;
    for (at, (node, probe)) in probes.iter().enumerate() {
        if !solved.slice.get(*node).copied().unwrap_or(false) {
            // No fact is held outside the slice, so an empty answer there
            // would not mean that nothing arrives.
            return Err(incomplete(
                "a sink lies outside the nodes its source was followed in",
            ));
        }
        for seed in 0..solved.seeds.len() {
            match kernel::reaching(&solved.solution, *node, probe, seed)
                .into_iter()
                .next()
            {
                Some(fact) => {
                    if best.is_none_or(|(_, _, held)| held.control && !fact.control) {
                        best = Some((at, *node, fact));
                    }
                }
                None => {
                    if !solved.verified.excludes(*node, seed, probe) {
                        return Err(incomplete("the negative probe did not check"));
                    }
                }
            }
        }
    }
    let Some((probe, node, fact)) = best else {
        #[cfg(feature = "release-evidence")]
        if let (Some(capture), Some(run)) = (capture, solved.evidence_run) {
            capture.query(run, probes, None);
        }
        return Ok(None);
    };
    let steps = kernel::witness(&lowered.graph, &solved.seeds, &solved.solution, node, fact)
        .ok_or_else(|| incomplete("a witness path did not replay"))?;
    if !solved.verified.witness(node, fact, &steps) {
        return Err(incomplete("the witness did not match its checked graph"));
    }
    #[cfg(feature = "release-evidence")]
    if let (Some(capture), Some(run)) = (capture, solved.evidence_run) {
        capture.query(
            run,
            probes,
            Some(super::evidence::Witness {
                node,
                fact: fact.clone(),
                edges: steps.clone(),
            }),
        );
    }
    Ok(Some(Arrival {
        probe,
        node,
        fact: fact.clone(),
        edges: steps,
    }))
}

/// The source position of an edge; none for an edge the lowering generated.
fn span_of(lowered: &Lowered, edge: usize) -> Option<Span> {
    let site = lowered.graph.edges.get(edge)?.site;
    lowered
        .spans
        .get(site)
        .copied()
        .filter(|span| span.range.is_some())
}

/// One rule whose endpoints resolved: the places its source selects and the
/// places and paths its sink is read at.
struct Asked<'a> {
    seeds: &'a [Seed],
    /// A declared site whose element the lowering did not find.
    unseen: Option<Span>,
    probes: &'a [(NodeId, Vec<Seg>)],
}

/// How one resolved rule is decided. The cases are tried in this order, so a
/// flow that is found decides a rule whatever else is unknown about it, and
/// a rule passes only when nothing is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    Passed,
    /// A fact of the source holds at the sink; the edges that carried it.
    Violated {
        control: bool,
        steps: Vec<usize>,
    },
    /// The source's element was not found where its owner is shown.
    Unseen(Span),
    /// The source is written to [`Place::Lost`].
    Lost(Vec<usize>),
    /// [`Place::Unknown`] reaches the sink.
    Untraced(Vec<usize>),
}

impl Verdict {
    /// Whether the verified composed decision reached this same verdict.
    fn agrees(&self, checked: CheckedVerdict) -> bool {
        matches!(
            (self, checked),
            (Verdict::Passed, CheckedVerdict::Passed)
                | (Verdict::Violated { .. }, CheckedVerdict::Violated)
                | (Verdict::Unseen(_), CheckedVerdict::Unseen)
                | (Verdict::Lost(_), CheckedVerdict::Lost)
                | (Verdict::Untraced(_), CheckedVerdict::Untraced)
        )
    }

    fn status(&self) -> RuleStatus {
        match self {
            Verdict::Passed => RuleStatus::Passed,
            Verdict::Violated { .. } => RuleStatus::Violated,
            Verdict::Unseen(_) | Verdict::Lost(_) | Verdict::Untraced(_) => RuleStatus::Unsupported,
        }
    }

    fn code(&self) -> Option<Code> {
        match self {
            Verdict::Passed => None,
            Verdict::Violated { .. } => Some(Code::Violation),
            Verdict::Unseen(_) | Verdict::Lost(_) | Verdict::Untraced(_) => Some(Code::Unsupported),
        }
    }
}

/// Decide every resolved rule on the lowered graph. `Err` is
/// `FLOW_CONTRACT_INCOMPLETE`.
fn decide_recorded(
    lowered: &Lowered,
    limits: Limits,
    asked: &[Asked<'_>],
    #[cfg(feature = "release-evidence")] capture: Option<&super::evidence::Capture>,
) -> Result<(Vec<Verdict>, Work), Diagnostic> {
    let lost = lowered.places.get(&Place::Lost).copied();
    // The rules by what their source resolves to: two nodes that select the
    // same places are one source. With each source go the nodes its facts
    // are asked for.
    let mut sources: BTreeMap<&[Seed], (BTreeSet<NodeId>, Vec<usize>)> = BTreeMap::new();
    let mut sinks: BTreeSet<NodeId> = BTreeSet::new();
    for (index, rule) in asked.iter().enumerate() {
        let (roots, uses) = sources.entry(rule.seeds).or_default();
        roots.extend(rule.probes.iter().map(|(node, _)| *node));
        roots.extend(lost);
        uses.push(index);
        sinks.extend(rule.probes.iter().map(|(node, _)| *node));
    }

    let mut engine = Engine {
        #[cfg(feature = "release-evidence")]
        capture,
        index: kernel::Index::new(&lowered.graph)
            .ok_or_else(|| incomplete("the flow graph names a node it does not have"))?,
        prepared: super::verified_bridge::PreparedGraph::new(&lowered.graph),
        lowered,
        limits,
        work: Work {
            graph_nodes: lowered.graph.nodes,
            graph_edges: lowered.graph.edges.len(),
            ..Work::default()
        },
    };
    // What the analysis cannot trace is followed to every sink some rule
    // names, once.
    let mut unknown = match lowered.places.get(&Place::Unknown) {
        Some(node) if !sinks.is_empty() => Some(engine.solved(
            &[Seed {
                node: *node,
                path: Vec::new(),
            }],
            &sinks.iter().copied().collect::<Vec<_>>(),
        )?),
        _ => None,
    };
    let mut verdicts = vec![Verdict::Passed; asked.len()];
    // One source at a time: its solution is dropped before the next is
    // computed, so the facts held at once are those of one source and of
    // the untraced values.
    for (seeds, (roots, uses)) in &sources {
        let mut source = engine.solved(seeds, &roots.iter().copied().collect::<Vec<_>>())?;
        // The untrusted arrivals behind each verdict, rechecked below.
        let mut claims: Vec<[Option<Arrival>; 3]> = Vec::with_capacity(uses.len());
        for index in uses {
            let rule = &asked[*index];
            let sink = arrival(
                lowered,
                &mut source,
                rule.probes,
                #[cfg(feature = "release-evidence")]
                capture,
            )?;
            let (verdict, found) = if let Some(found) = sink {
                (
                    Verdict::Violated {
                        control: found.fact.control,
                        steps: found.edges.clone(),
                    },
                    [Some(found), None, None],
                )
            } else if let Some(span) = rule.unseen {
                (Verdict::Unseen(span), [None, None, None])
            } else if let Some(found) = match lost {
                Some(node) => arrival(
                    lowered,
                    &mut source,
                    &[(node, Vec::new())],
                    #[cfg(feature = "release-evidence")]
                    capture,
                )?,
                None => None,
            } {
                (
                    Verdict::Lost(found.edges.clone()),
                    [None, Some(found), None],
                )
            } else if let Some(found) = match &mut unknown {
                Some(unknown) => arrival(
                    lowered,
                    unknown,
                    rule.probes,
                    #[cfg(feature = "release-evidence")]
                    capture,
                )?,
                None => None,
            } {
                (
                    Verdict::Untraced(found.edges.clone()),
                    [None, None, Some(found)],
                )
            } else {
                (Verdict::Passed, [None, None, None])
            };
            verdicts[*index] = verdict;
            claims.push(found);
        }
        // FG-05: every verdict must be the verified composed decision over
        // the real sink roots, with each claimed arrival rechecked.
        let asks: Vec<RuleAsk<'_>> = uses
            .iter()
            .zip(&claims)
            .map(|(index, [sink, lost, unknown])| RuleAsk {
                probes: asked[*index].probes,
                unseen: asked[*index].unseen.is_some(),
                sink: sink.as_ref(),
                lost: lost.as_ref(),
                unknown: unknown.as_ref(),
            })
            .collect();
        let checked = super::verified_bridge::decide_rules(
            &source.verified,
            unknown.as_ref().map(|u| &u.verified),
            lost,
            &asks,
        )
        .ok_or_else(|| incomplete("the rule decision did not check"))?;
        if checked.len() != uses.len()
            || uses
                .iter()
                .zip(checked)
                .any(|(index, decided)| !verdicts[*index].agrees(decided))
        {
            return Err(incomplete("the rule decision did not check"));
        }
    }
    Ok((verdicts, engine.work))
}

#[cfg(test)]
fn decide(
    lowered: &Lowered,
    limits: Limits,
    asked: &[Asked<'_>],
) -> Result<(Vec<Verdict>, Work), Diagnostic> {
    decide_recorded(
        lowered,
        limits,
        asked,
        #[cfg(feature = "release-evidence")]
        None,
    )
}

/// The position of the positioned edge nearest the end of a witness.
fn last_span(lowered: &Lowered, steps: &[usize]) -> Option<Span> {
    steps.iter().rev().find_map(|step| span_of(lowered, *step))
}

/// The position of the positioned edge nearest the start of a witness.
fn first_span(lowered: &Lowered, steps: &[usize]) -> Option<Span> {
    steps.iter().find_map(|step| span_of(lowered, *step))
}

/// The source positions a witness passes, in order, as related entries.
fn related(lowered: &Lowered, steps: &[usize]) -> Vec<RelatedDiagnostic> {
    let mut spans: Vec<Span> = Vec::new();
    for step in steps {
        if let Some(span) = span_of(lowered, *step)
            && spans.last() != Some(&span)
        {
            spans.push(span);
        }
    }
    let total = spans.len();
    let omitted = total.saturating_sub(2 * WITNESS_SHOWN);
    spans
        .into_iter()
        .enumerate()
        .filter(|(index, _)| *index < WITNESS_SHOWN || *index >= WITNESS_SHOWN + omitted)
        .map(|(index, span)| {
            let mut message = format!("flow step {} of {total}", index + 1);
            if omitted > 0 && index == WITNESS_SHOWN + omitted {
                message = format!("{message}; the {omitted} steps before it are not listed");
            }
            RelatedDiagnostic {
                message,
                file: span.file,
                range: span.range,
                line: span.line,
                column: span.column,
                source: None,
            }
        })
        .collect()
}

fn at(mut diagnostic: Diagnostic, span: Option<Span>) -> Diagnostic {
    if let Some(span) = span {
        diagnostic = diagnostic.at_span(span);
    }
    diagnostic
}

fn unsupported(rule: &str, construct: &str, span: Option<Span>) -> Diagnostic {
    at(
        Diagnostic::new(
            Code::Unsupported.name(),
            format!("flow contract rule {rule} cannot be checked: {construct}"),
            0,
            0,
        ),
        span,
    )
}

/// Check `inputs.contract` against the program.
///
/// `Err` is `FLOW_CONTRACT_INCOMPLETE`: no rule result is reported. `Ok`
/// carries every rule's status; the compilation fails when the report has a
/// diagnostic.
pub fn analyse(inputs: &Inputs<'_>, limits: Limits) -> Result<Report, Diagnostic> {
    let contract = inputs.contract;
    if !contract.requests_analysis() {
        return Ok(Report::not_requested());
    }
    let lowered = lower::lower(inputs, limits.graph_edges);
    #[cfg(feature = "release-evidence")]
    if let Some(capture) = inputs.capture {
        capture.context(inputs, &lowered);
    }
    if lowered.overflow {
        return Err(incomplete("the flow graph exceeds its budget"));
    }
    if !lowered.ungranted.is_empty() {
        return Err(incomplete(
            "the flow graph delivers to a capability the actor is not granted",
        ));
    }
    let resolver = Resolver::new(inputs, &lowered);
    let targets: BTreeMap<&str, Result<Target, UnresolvedReason>> = contract
        .nodes()
        .iter()
        .map(|node| (node.id.as_str(), resolver.resolve(&node.endpoint)))
        .collect();

    #[cfg(feature = "release-evidence")]
    if let Some(capture) = inputs.capture {
        for (id, target) in &targets {
            if !capture.reserve_bytes(id.len().saturating_mul(6).saturating_add(512)) {
                break;
            }
            let ok = match target {
                Ok(Target::Source { seeds, .. }) => capture.reserve(seeds, 1),
                Ok(Target::Sink { probes }) => capture.reserve(probes, 2),
                Err(_) => true,
            };
            if !ok {
                break;
            }
        }
        capture.update(|data| {
            data.resolutions = targets
                .iter()
                .map(|(id, target)| {
                    let mut out = super::evidence::Resolution {
                        id: (*id).into(),
                        seeds: vec![],
                        probes: vec![],
                        unseen: false,
                        unresolved: None,
                    };
                    match target {
                        Ok(Target::Source { seeds, unseen }) => {
                            out.seeds = seeds.clone();
                            out.unseen = unseen.is_some();
                        }
                        Ok(Target::Sink { probes }) => {
                            out.probes = probes
                                .iter()
                                .map(|(node, path)| super::evidence::Probe {
                                    node: *node,
                                    path: path.clone(),
                                })
                                .collect()
                        }
                        Err(reason) => out.unresolved = Some(reason.name().into()),
                    }
                    out
                })
                .collect()
        });
    }

    // (rule ID, node ID, code) orders the diagnostics.
    let mut found: Vec<((String, String, &'static str), Diagnostic)> = Vec::new();
    for node in contract.nodes() {
        let Some(Err(reason)) = targets.get(node.id.as_str()) else {
            continue;
        };
        let rules: Vec<&str> = contract
            .edges()
            .iter()
            .filter(|edge| edge.from == node.id || edge.to == node.id)
            .map(|edge| edge.id.as_str())
            .collect();
        let Some(first) = rules.first() else {
            // A node no rule uses decides nothing.
            continue;
        };
        found.push((
            (
                (*first).to_owned(),
                node.id.clone(),
                Code::Unresolved.name(),
            ),
            Diagnostic::new(
                Code::Unresolved.name(),
                format!(
                    "flow contract node {} does not resolve against this program: {}; used by {}",
                    node.id,
                    reason.name(),
                    rules.join(", ")
                ),
                0,
                0,
            ),
        ));
    }

    // The rules that can be decided, each with its place in the contract.
    let mut asked: Vec<Asked<'_>> = Vec::new();
    let mut places: Vec<usize> = Vec::new();
    let mut rules = Vec::new();
    for (index, edge) in contract.edges().iter().enumerate() {
        rules.push(RuleReport {
            id: edge.id.clone(),
            from: edge.from.clone(),
            to: edge.to.clone(),
            status: RuleStatus::Passed,
            dependency: None,
        });
        let (Some(Ok(Target::Source { seeds, unseen })), Some(Ok(Target::Sink { probes }))) = (
            targets.get(edge.from.as_str()),
            targets.get(edge.to.as_str()),
        ) else {
            if let (Some(Ok(_)), Some(Ok(_))) = (
                targets.get(edge.from.as_str()),
                targets.get(edge.to.as_str()),
            ) {
                // The parser admits only source-to-sink edges.
                return Err(incomplete(
                    "a rule's endpoints resolved against its direction",
                ));
            }
            rules[index].status = RuleStatus::Unresolved;
            continue;
        };
        asked.push(Asked {
            seeds,
            unseen: *unseen,
            probes,
        });
        places.push(index);
    }

    let (verdicts, work) = decide_recorded(
        &lowered,
        limits,
        &asked,
        #[cfg(feature = "release-evidence")]
        inputs.capture,
    )?;
    for (verdict, index) in verdicts.iter().zip(&places) {
        let edge = &contract.edges()[*index];
        let report = &mut rules[*index];
        report.status = verdict.status();
        let Some(code) = verdict.code() else {
            continue;
        };
        let key = (edge.id.clone(), edge.from.clone(), code.name());
        let diagnostic = match verdict {
            Verdict::Passed => continue,
            Verdict::Violated { control, steps } => {
                let dependency = if *control {
                    DependencyKind::Control
                } else {
                    DependencyKind::Value
                };
                report.dependency = Some(dependency);
                let (Some(from), Some(to)) = (contract.node(&edge.from), contract.node(&edge.to))
                else {
                    return Err(incomplete("a rule names a node the contract does not hold"));
                };
                let mut diagnostic = at(
                    Diagnostic::new(
                        code.name(),
                        format!(
                            "flow contract rule {} is violated: {} ({}) reaches {} ({}) through a {} dependency",
                            edge.id,
                            edge.from,
                            describe(&from.endpoint),
                            edge.to,
                            describe(&to.endpoint),
                            dependency.name()
                        ),
                        0,
                        0,
                    ),
                    last_span(&lowered, steps),
                );
                diagnostic.related = related(&lowered, steps);
                diagnostic
            }
            Verdict::Unseen(span) => unsupported(
                &edge.id,
                "the input site is declared in a view the program shows and its element was not found there",
                Some(*span),
            ),
            Verdict::Lost(steps) => unsupported(
                &edge.id,
                "its source is written where the analysis does not follow it",
                last_span(&lowered, steps),
            ),
            Verdict::Untraced(steps) => unsupported(
                &edge.id,
                "its sink receives a value the analysis cannot trace to its origin",
                first_span(&lowered, steps),
            ),
        };
        found.push((key, diagnostic));
    }

    let nodes = contract
        .nodes()
        .iter()
        .map(|node| {
            let target = targets.get(node.id.as_str());
            NodeReport {
                id: node.id.clone(),
                kind: node.kind,
                unresolved: match target {
                    Some(Err(reason)) => Some(*reason),
                    _ => None,
                },
                used: match target {
                    Some(Ok(Target::Source { seeds, unseen })) => {
                        !seeds.is_empty() || unseen.is_some()
                    }
                    Some(Ok(Target::Sink { probes })) => !probes.is_empty(),
                    _ => false,
                },
            }
        })
        .collect();
    found.sort_by(|left, right| left.0.cmp(&right.0));
    let passed = rules
        .iter()
        .all(|rule: &RuleReport| rule.status == RuleStatus::Passed);
    Ok(Report {
        status: passed.then_some(ContractStatus::Checked),
        nodes,
        rules,
        diagnostics: found
            .into_iter()
            .map(|(_, diagnostic)| diagnostic)
            .collect(),
        work,
    })
}

#[cfg(test)]
mod tests {
    //! The decision of a resolved rule on hand-built graphs. No source
    //! program was found whose lowering writes [`Place::Lost`] or reads
    //! [`Place::Unknown`] (limit 7 of `docs/flow-contract-analysis.md`), so
    //! these cases are the test evidence for those two branches of `decide`.
    //! They say nothing about when the lowering creates either place.
    use super::*;
    use crate::flow_contract::kernel::{Edge, Graph, Step};

    const SOURCE: NodeId = 0;
    const OTHER: NodeId = 1;
    const SINK: NodeId = 2;
    const ELSEWHERE: NodeId = 3;
    const UNKNOWN: NodeId = 4;
    const LOST: NodeId = 5;

    fn lowered(edges: &[(NodeId, NodeId, &[Step])]) -> Lowered {
        Lowered {
            graph: Graph {
                nodes: 6,
                edges: edges
                    .iter()
                    .map(|(from, to, steps)| Edge {
                        from: *from,
                        to: *to,
                        steps: steps.to_vec(),
                        site: 0,
                    })
                    .collect(),
            },
            places: BTreeMap::from([(Place::Unknown, UNKNOWN), (Place::Lost, LOST)]),
            spans: vec![Span::default()],
            ungranted: BTreeSet::new(),
            instantiated: BTreeSet::new(),
            unplaced_generic: false,
            overflow: false,
        }
    }

    fn seed(node: NodeId) -> Vec<Seed> {
        vec![Seed {
            node,
            path: Vec::new(),
        }]
    }

    fn probe(node: NodeId) -> Vec<(NodeId, Vec<Seg>)> {
        vec![(node, Vec::new())]
    }

    /// The verdicts of rules `(source, sink)` in order, and the work done.
    fn decided(lowered: &Lowered, rules: &[(NodeId, NodeId)]) -> (Vec<Verdict>, Work) {
        type RuleInputs = (Vec<Seed>, Vec<(NodeId, Vec<Seg>)>);
        let held: Vec<RuleInputs> = rules
            .iter()
            .map(|(from, to)| (seed(*from), probe(*to)))
            .collect();
        let asked: Vec<Asked<'_>> = held
            .iter()
            .map(|(seeds, probes)| Asked {
                seeds,
                unseen: None,
                probes,
            })
            .collect();
        decide(lowered, Limits::default(), &asked).expect("the analysis completes")
    }

    #[test]
    fn a_sink_an_untraced_value_reaches_is_unsupported_and_another_sink_is_not() {
        for steps in [&[][..], &[Step::Control][..], &[Step::Flatten][..]] {
            let lowered = lowered(&[(UNKNOWN, SINK, steps)]);
            let (verdicts, work) = decided(&lowered, &[(SOURCE, SINK), (SOURCE, ELSEWHERE)]);
            assert_eq!(verdicts[0], Verdict::Untraced(vec![0]), "{steps:?}");
            assert_eq!(verdicts[0].status(), RuleStatus::Unsupported);
            assert_eq!(verdicts[1], Verdict::Passed, "{steps:?}");
            // One propagation for the source and one for the untraced values.
            assert_eq!(work.propagations, 2);
        }
    }

    #[test]
    fn a_source_written_where_it_is_not_followed_is_unsupported_at_every_sink() {
        let lowered = lowered(&[(SOURCE, LOST, &[Step::Flatten])]);
        let (verdicts, _) = decided(
            &lowered,
            &[(SOURCE, SINK), (SOURCE, ELSEWHERE), (OTHER, SINK)],
        );
        assert_eq!(verdicts[0], Verdict::Lost(vec![0]));
        assert_eq!(verdicts[1], Verdict::Lost(vec![0]));
        assert_eq!(verdicts[0].status(), RuleStatus::Unsupported);
        // Another source is not affected by what this one is written to.
        assert_eq!(verdicts[2], Verdict::Passed);
    }

    #[test]
    fn a_flow_that_is_found_decides_a_rule_whatever_else_is_unknown() {
        let lowered = lowered(&[
            (SOURCE, SINK, &[Step::Control]),
            (SOURCE, LOST, &[]),
            (UNKNOWN, SINK, &[]),
        ]);
        let (verdicts, _) = decided(&lowered, &[(SOURCE, SINK), (SOURCE, ELSEWHERE)]);
        assert_eq!(
            verdicts[0],
            Verdict::Violated {
                control: true,
                steps: vec![0]
            }
        );
        assert_eq!(verdicts[0].status(), RuleStatus::Violated);
        // The other rule of the same source has no flow, and is not passed.
        assert_eq!(verdicts[1], Verdict::Lost(vec![1]));
    }

    #[test]
    fn a_site_that_was_not_found_is_unsupported_unless_a_flow_is() {
        let span = Span::default();
        let run = |lowered: &Lowered| {
            let (seeds, probes) = (seed(SOURCE), probe(SINK));
            decide(
                lowered,
                Limits::default(),
                &[Asked {
                    seeds: &seeds,
                    unseen: Some(span),
                    probes: &probes,
                }],
            )
            .expect("the analysis completes")
            .0
        };
        assert_eq!(run(&lowered(&[])), [Verdict::Unseen(span)]);
        assert_eq!(
            run(&lowered(&[(SOURCE, SINK, &[])])),
            [Verdict::Violated {
                control: false,
                steps: vec![0]
            }]
        );
    }

    #[test]
    fn untraced_values_that_reach_no_named_sink_fail_no_rule() {
        let lowered = lowered(&[(UNKNOWN, ELSEWHERE, &[]), (OTHER, LOST, &[])]);
        let (verdicts, work) = decided(&lowered, &[(SOURCE, SINK)]);
        assert_eq!(verdicts, [Verdict::Passed]);
        assert_eq!(work.propagations, 2);
        // With no rule there is nothing to follow them to.
        let (verdicts, work) = decided(&lowered, &[]);
        assert!(verdicts.is_empty());
        assert_eq!(work.propagations, 0);
    }

    #[test]
    fn a_sink_that_is_not_a_node_of_the_graph_is_incomplete() {
        let lowered = lowered(&[]);
        let (seeds, probes) = (seed(SOURCE), probe(99));
        let error = decide(
            &lowered,
            Limits::default(),
            &[Asked {
                seeds: &seeds,
                unseen: None,
                probes: &probes,
            }],
        )
        .expect_err("the analysis does not complete");
        assert_eq!(error.code, "FLOW_CONTRACT_INCOMPLETE");
    }

    #[test]
    fn flow_lower_checked_port_role_matches_vocabulary_exhaustively() {
        for &kind in OperationKind::ALL {
            for &port in LifecyclePort::ALL {
                assert_eq!(
                    Resolver::checked_port_role(kind, port),
                    crate::flow_contract::vocabulary::port_role(kind, port),
                    "port_role mismatch for ({kind:?}, {port:?})"
                );
            }
        }
    }

    #[test]
    fn resolver_populates_full_unprefiltered_place_table_for_multi_actor_scan() {
        let source = r#"
app "MultiActorPlaceTable" {
  layout workspace;
  record Opened {}
  capability load_a query(text) -> text;
  capability load_b query(text) -> text;
  capability emit_out mutation(text) -> text;
  capability open_help mutation(text) -> Opened;
  actor alpha {
    uses load_a, emit_out, open_help;
    state input_a: text = "";
    resource res_a: text = load_a("a");
    action go_a() {
      let _x = await emit_out(input_a);
      let _o = await open_help(input_a);
    }
    view {
      <input input="alpha_in" bind:value={input_a}>
      <button on:click={go_a()}>Go A</button>
    }
  }
  actor beta {
    uses load_a, load_b, emit_out;
    state input_b: text = "";
    resource res_a2: text = load_a("a2");
    resource res_b: text = load_b("b");
    action go_b() {
      let _x = await emit_out(input_b);
    }
    view {
      <input input="beta_in" bind:value={input_b}>
      <button on:click={go_b()}>Go B</button>
    }
  }
}
"#;
        let policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "Opened": {}
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "load_a": { "kind": "query", "input": "text", "output": "text", "binding": "api_a" },
    "load_b": { "kind": "query", "input": "text", "output": "text", "binding": "api_b" },
    "emit_out": { "kind": "mutation", "input": "text", "output": "text", "binding": "api_out" },
    "open_help": { "kind": "mutation", "input": "text", "output": { "record": "Opened" }, "binding": "help" }
  },
  "providers": {
    "api_a": { "transport": "json", "path": "/api/a" },
    "api_b": { "transport": "json", "path": "/api/b" },
    "api_out": { "transport": "json", "path": "/api/out" },
    "help": { "transport": "host", "adapter": "external_open", "configuration": { "hosts": ["example.test"] } }
  },
  "actors": {
    "alpha": { "reads": [], "uses": ["load_a", "emit_out", "open_help"] },
    "beta": { "reads": [], "uses": ["load_a", "load_b", "emit_out"] }
  }
}"#,
        )
        .expect("parse policy");
        let mut program = crate::parser::parse(source).expect("parse program");
        let sites = crate::flow_contract::sites::collect(&mut program).expect("collect sites");
        let checked = crate::check::check_profile(
            &program,
            &policy,
            crate::backends::web::profile::Profile::Uix1,
        )
        .expect("check program");
        let reader = |_b: &crate::providers::Binding, _k: crate::ast::OperationKind| {
            super::lower::DocumentUse {
                links: false,
                images: false,
            }
        };
        let contract = Contract::empty();
        let inputs = Inputs {
            contract: &contract,
            source: &checked.program,
            ir: &checked.ir,
            policy: &policy,
            bindings: &checked.deployment.operations,
            schemas: &checked.schemas,
            sites: &sites,
            reader: &reader,
            asset_files: false,
            #[cfg(feature = "release-evidence")]
            capture: None,
        };
        let lowered = super::lower::lower(&inputs, Limits::default().graph_edges);
        let resolver = Resolver::new(&inputs, &lowered);

        // Full PlaceTable must contain ALL sites, ports, requests, and effects un-prefiltered.
        assert_eq!(resolver.place_table.sites.len(), 2);
        assert!(
            resolver.place_table.ports.len() >= 3,
            "expected multi-actor ports in full PlaceTable, got {}",
            resolver.place_table.ports.len()
        );
        assert!(
            resolver.place_table.requests.len() >= 5,
            "expected multi-actor requests in full PlaceTable, got {}",
            resolver.place_table.requests.len()
        );
        assert_eq!(resolver.place_table.effects.len(), 1);

        // FL-03 resolution over the shared full table returns BOTH actors for `load_a` and `emit_out`,
        // and only ONE actor for `load_b` and `actor:alpha/alpha_in`.
        let Ok(Target::Source {
            seeds: load_a_seeds,
            ..
        }) = resolver.resolve(&Endpoint::CapabilityResult {
            capability: "load_a".into(),
            port: None,
            field_path: Vec::new(),
        })
        else {
            panic!("load_a result must resolve");
        };
        assert_eq!(load_a_seeds.len(), 2);

        let Ok(Target::Source {
            seeds: load_b_seeds,
            ..
        }) = resolver.resolve(&Endpoint::CapabilityResult {
            capability: "load_b".into(),
            port: None,
            field_path: Vec::new(),
        })
        else {
            panic!("load_b result must resolve");
        };
        assert_eq!(load_b_seeds.len(), 1);

        let Ok(Target::Sink {
            probes: emit_probes,
        }) = resolver.resolve(&Endpoint::CapabilityArgument {
            capability: "emit_out".into(),
            field_path: Vec::new(),
        })
        else {
            panic!("emit_out arg must resolve");
        };
        assert_eq!(emit_probes.len(), 2);

        let Ok(Target::Sink {
            probes: open_probes,
        }) = resolver.resolve(&Endpoint::HostEffect {
            effect: HostEffect::ExternalOpen,
        })
        else {
            panic!("external_open effect must resolve");
        };
        assert_eq!(open_probes.len(), 1);
    }
}
