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
//! a whole-program proof. The shared graph checker (`FG-01..07`) and endpoint
//! resolution core (`FL-03`) have separately recorded verification evidence;
//! lowering, this orchestration, and the bounded per-analysis resolution
//! caches, empty-path probes, path-conversion helpers, and seed/probe
//! reconstruction adapters remain unproved (`L-A2`). Tests are test evidence.
use super::contract::{Contract, Edge, Endpoint, NodeKind, ResultPort, Segment};
use super::kernel::{self, Fact, NodeId, Seed, Seg, Solution};
use super::lower::{self, Lowered, Place, ReaderLinks};
use super::sites::Sites;
use super::verified_bridge::{Arrival, CheckedVerdict, RuleAsk};
use super::vocabulary::{
    AdapterEffect, Code, ContractStatus, DependencyKind, HostEffect, LifecyclePort, OperationKind,
    PortRole, RuleStatus, UnresolvedReason, host_adapter_effect, operation_kind, port_role,
};
use crate::ast::{self, Span, Type};
use crate::check::Policy;
use crate::providers::host::HostAdapter;
use crate::{Diagnostic, RelatedDiagnostic, ir};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static FLOW_SITE_COLLECTIONS: AtomicU64 = const { AtomicU64::new(0) };
    static FLOW_GRAPH_LOWERINGS: AtomicU64 = const { AtomicU64::new(0) };
}

/// Deterministic test-scoped preparation counters for flow-contract analysis.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlowPrepCounts {
    pub site_collections: u64,
    pub graph_lowerings: u64,
}

/// Resets the current thread's flow-analysis preparation counters to zero.
#[doc(hidden)]
pub fn reset_flow_prep_counts() {
    FLOW_SITE_COLLECTIONS.with(|c| c.store(0, Ordering::SeqCst));
    FLOW_GRAPH_LOWERINGS.with(|c| c.store(0, Ordering::SeqCst));
}

/// Reads the current thread's flow-analysis preparation counters.
#[doc(hidden)]
pub fn flow_prep_counts() -> FlowPrepCounts {
    FlowPrepCounts {
        site_collections: FLOW_SITE_COLLECTIONS.with(|c| c.load(Ordering::SeqCst)),
        graph_lowerings: FLOW_GRAPH_LOWERINGS.with(|c| c.load(Ordering::SeqCst)),
    }
}

pub(crate) fn record_site_collection() {
    FLOW_SITE_COLLECTIONS.with(|c| c.fetch_add(1, Ordering::SeqCst));
}

pub(crate) fn record_graph_lowering() {
    FLOW_GRAPH_LOWERINGS.with(|c| c.fetch_add(1, Ordering::SeqCst));
}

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
    /// Target sink node ID for a `forbid` edge; empty string for an `allow_only` restriction.
    pub to: String,
    /// Declared allowed sink node IDs (sorted, shared immutably across grouped
    /// sources) for an `allow_only` restriction; `None` for a `forbid` edge.
    pub allow: Option<Arc<[String]>>,
    /// True when this report entry comes from a grouped `from: [...]` restriction.
    pub grouped: bool,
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
    /// No contract, or a contract with neither prohibition edges nor effective
    /// restrictions: nothing is resolved and no propagation is run.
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
        Endpoint::CapabilityOccurrence { capability } => {
            format!("capability_occurrence {capability}")
        }
        Endpoint::HostEffect { effect } => format!("host_effect {}", effect.name()),
    }
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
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

struct SchemaInterner<'a> {
    inputs: &'a Inputs<'a>,
    union_index: &'a BTreeMap<&'a str, BTreeMap<&'a str, Option<&'a Type>>>,
    types: Vec<flow_lower_checked::resolve::CoreType>,
    seg_name_to_id: BTreeMap<String, usize>,
    id_to_seg_name: Vec<String>,
    named_ty_ids: BTreeMap<String, usize>,
    list_ty_ids: BTreeMap<usize, usize>,
    option_ty_ids: BTreeMap<usize, usize>,
}

impl<'a> SchemaInterner<'a> {
    const PRIM_TY_ID: usize = 0;

    fn new(
        inputs: &'a Inputs<'a>,
        union_index: &'a BTreeMap<&'a str, BTreeMap<&'a str, Option<&'a Type>>>,
    ) -> Self {
        use flow_lower_checked::resolve::{CoreType, OPTION_SOME_VARIANT};
        let mut seg_name_to_id = BTreeMap::new();
        seg_name_to_id.insert("some".to_owned(), OPTION_SOME_VARIANT);
        let id_to_seg_name = vec![String::new(), "some".to_owned()];
        debug_assert_eq!(id_to_seg_name[OPTION_SOME_VARIANT], "some");
        Self {
            inputs,
            union_index,
            types: vec![CoreType::Prim],
            seg_name_to_id,
            id_to_seg_name,
            named_ty_ids: BTreeMap::new(),
            list_ty_ids: BTreeMap::new(),
            option_ty_ids: BTreeMap::new(),
        }
    }

    fn intern_seg(&mut self, name: &str) -> usize {
        if let Some(&id) = self.seg_name_to_id.get(name) {
            return id;
        }
        let id = self.id_to_seg_name.len();
        self.id_to_seg_name.push(name.to_owned());
        self.seg_name_to_id.insert(name.to_owned(), id);
        id
    }

    fn intern_type(&mut self, ty: &Type) -> usize {
        use flow_lower_checked::resolve::CoreType;
        match ty {
            Type::List(inner) => {
                let elem_id = self.intern_type(inner);
                if let Some(&id) = self.list_ty_ids.get(&elem_id) {
                    return id;
                }
                let id = self.types.len();
                self.types.push(CoreType::List(elem_id));
                self.list_ty_ids.insert(elem_id, id);
                id
            }
            Type::Option(inner) => {
                let inner_id = self.intern_type(inner);
                if let Some(&id) = self.option_ty_ids.get(&inner_id) {
                    return id;
                }
                let id = self.types.len();
                self.types.push(CoreType::Option(inner_id));
                self.option_ty_ids.insert(inner_id, id);
                id
            }
            Type::Record(name) => {
                if let Some(&id) = self.named_ty_ids.get(name) {
                    return id;
                }
                if let Some(variants) = self.union_index.get(name.as_str()) {
                    let id = self.types.len();
                    self.types.push(CoreType::Prim);
                    self.named_ty_ids.insert(name.clone(), id);
                    let mut encoded_variants = Vec::with_capacity(variants.len());
                    for (&vname, payload) in variants {
                        let vid = self.intern_seg(vname);
                        let payload_id = match payload {
                            Some(pty) => self.intern_type(pty),
                            None => Self::PRIM_TY_ID,
                        };
                        encoded_variants.push((vid, payload_id));
                    }
                    self.types[id] = CoreType::Union(encoded_variants);
                    return id;
                }
                if let Some(fields) = self
                    .inputs
                    .schemas
                    .get(name)
                    .or_else(|| self.inputs.policy.records.get(name))
                {
                    let id = self.types.len();
                    self.types.push(CoreType::Prim);
                    self.named_ty_ids.insert(name.clone(), id);
                    let mut encoded_fields = Vec::with_capacity(fields.len());
                    for (fname, fty) in fields {
                        let fid = self.intern_seg(fname);
                        let field_ty_id = self.intern_type(fty);
                        encoded_fields.push((fid, field_ty_id));
                    }
                    self.types[id] = CoreType::Record(encoded_fields);
                    return id;
                }
                // A scalar or another name without fields.
                self.named_ty_ids.insert(name.clone(), Self::PRIM_TY_ID);
                Self::PRIM_TY_ID
            }
            _ => Self::PRIM_TY_ID,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeclInfo {
    kind: OperationKind,
    input_ty: usize,
    output_ty: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ResolutionWork {
    /// Direct `walk_type_path` calls issued by `Resolver` (outside `resolve_*_endpoint`).
    direct_type_walks: usize,
    /// Reuses of a cached `(root_ty, encoded_path)` validation result.
    path_cache_hits: usize,
    /// Calls to `resolve_source_endpoint` / `resolve_sink_endpoint` over `PlaceTable`.
    place_scans: usize,
    /// Reuses of cached resolved actor/site/effect nodes across repeated endpoints.
    place_cache_hits: usize,
}

type PathValidationKey = (usize, Vec<(u8, usize)>);

/// Per-analysis endpoint resolver adapting contract endpoints to the verified
/// `FL-03` shared core (`flow_lower_checked::resolve`).
///
/// Builds one immutable `TypeTable` and one immutable un-prefiltered
/// `PlaceTable` in `Resolver::new`, calls `port_role` directly on every
/// capability endpoint, and calls `resolve_source_endpoint`,
/// `resolve_sink_endpoint`, and `walk_type_path` directly on cache misses.
/// Per-analysis `BTreeMap` memo maps (`validated_paths` and
/// `resolved_{source,sink,site,effect}_nodes`, each capped at
/// `crate::limits::flow_contract_nodes().max(1)` with cache-bypass fallback
/// once full), empty-path `PlaceTable` probes when a path is already
/// validated, unseen-endpoint `walk_type_path` checks, `encode_path` /
/// `decode_path` conversion, and `Seed` / `(NodeId, Vec<Seg>)` reconstruction
/// are unproved C1 adapter logic tracked under `L-A2`.
#[derive(Clone, Copy, Debug)]
struct ExpansionBudget {
    work_remaining: usize,
    retained_probes_remaining: usize,
}

impl ExpansionBudget {
    fn from_limits(limits: Limits) -> Self {
        let work_cap = limits.solve_steps.min(crate::limits::flow_check_work());
        let probe_cap = if limits.solve_steps == 0 {
            0
        } else {
            (limits.solve_steps / 4).clamp(1, 262_144)
        };
        Self {
            work_remaining: work_cap,
            retained_probes_remaining: probe_cap,
        }
    }

    fn charge_work(&mut self, units: usize) -> Result<(), Diagnostic> {
        if units > self.work_remaining {
            return Err(incomplete(
                "allow_only restriction expansion exceeds its work budget",
            ));
        }
        self.work_remaining -= units;
        Ok(())
    }

    fn charge_probes(&mut self, count: usize) -> Result<(), Diagnostic> {
        if count > self.retained_probes_remaining {
            return Err(incomplete(
                "allow_only restriction expansion exceeds its probe budget",
            ));
        }
        self.retained_probes_remaining -= count;
        Ok(())
    }
}

/// Canonical hierarchical prefix trie over permitted capability field paths.
/// A node with `allowed == true` subsumes all descendants (`children` is empty).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct FieldTrie {
    allowed: bool,
    children: BTreeMap<Segment, FieldTrie>,
}

impl FieldTrie {
    fn insert(&mut self, path: &[Segment]) {
        if self.allowed {
            return;
        }
        let Some((head, tail)) = path.split_first() else {
            self.allowed = true;
            self.children.clear();
            return;
        };
        self.children.entry(head.clone()).or_default().insert(tail);
    }

    fn is_empty(&self) -> bool {
        !self.allowed && self.children.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct CanonicalCapSelection {
    whole: bool,
    occurrence: bool,
    fields: FieldTrie,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct CanonicalSelection {
    allowed_effects: BTreeSet<HostEffect>,
    allowed_caps: BTreeMap<usize, CanonicalCapSelection>,
    explicit_effect_caps: BTreeSet<HostEffect>,
}

struct OutwardCapEntry {
    name: String,
    input_ty: usize,
    selectable_effect: Option<HostEffect>,
    request_nodes: Vec<NodeId>,
    payload_nodes: Vec<NodeId>,
    payload_actors: Vec<String>,
    list_structure_nodes: Vec<NodeId>,
    occurrence_nodes: Vec<NodeId>,
}

/// Immutable per-analysis outward-sink inventory, constructed lazily only when
/// at least one `allow_only` restriction is present.
struct OutwardSinkInventory {
    caps: Vec<OutwardCapEntry>,
    cap_index: BTreeMap<String, usize>,
    effect_nodes: [Option<NodeId>; 5],
    direct_effect_nodes: [Option<NodeId>; 5],
}

impl OutwardSinkInventory {
    fn build(
        resolver: &Resolver,
        lowered: &Lowered,
        budget: &mut ExpansionBudget,
    ) -> Result<Self, Diagnostic> {
        budget.charge_work(
            resolver
                .decl_index
                .len()
                .saturating_add(lowered.places.len())
                .saturating_add(1),
        )?;
        let mut caps = Vec::new();
        let mut cap_index = BTreeMap::new();
        for (name, &decl) in &resolver.decl_index {
            if !resolver.is_outward_capability(name.as_str(), decl) {
                continue;
            }
            let selectable_effect =
                resolver
                    .host_adapter(name.as_str())
                    .and_then(|adapter| match host_adapter_effect(adapter) {
                        AdapterEffect::Selectable(effect) => Some(effect),
                        _ => None,
                    });
            let idx = caps.len();
            cap_index.insert(name.clone(), idx);
            caps.push(OutwardCapEntry {
                name: name.clone(),
                input_ty: decl.input_ty,
                selectable_effect,
                request_nodes: Vec::new(),
                payload_nodes: Vec::new(),
                payload_actors: Vec::new(),
                list_structure_nodes: Vec::new(),
                occurrence_nodes: Vec::new(),
            });
        }
        let mut effect_nodes = [None; 5];
        let mut direct_effect_nodes = [None; 5];
        for (place, &node) in &lowered.places {
            match place {
                Place::Request { capability, .. } => {
                    if let Some(&idx) = cap_index.get(capability.as_str()) {
                        caps[idx].request_nodes.push(node);
                    }
                }
                Place::RequestPayload { actor, capability } => {
                    if let Some(&idx) = cap_index.get(capability.as_str()) {
                        caps[idx].payload_nodes.push(node);
                        caps[idx].payload_actors.push(actor.clone());
                    }
                }
                Place::RequestListStructure { capability, .. } => {
                    if let Some(&idx) = cap_index.get(capability.as_str()) {
                        caps[idx].list_structure_nodes.push(node);
                    }
                }
                Place::RequestOccurrence { capability, .. } => {
                    if let Some(&idx) = cap_index.get(capability.as_str()) {
                        caps[idx].occurrence_nodes.push(node);
                    }
                }
                Place::Effect(effect) => {
                    effect_nodes[Resolver::checked_effect_id(*effect)] = Some(node);
                }
                Place::DirectEffect(effect) => {
                    direct_effect_nodes[Resolver::checked_effect_id(*effect)] = Some(node);
                }
                _ => {}
            }
        }
        Ok(Self {
            caps,
            cap_index,
            effect_nodes,
            direct_effect_nodes,
        })
    }

    fn describe_origin(&self, origin: &ProbeOrigin) -> String {
        match origin {
            ProbeOrigin::WholeCap(idx) => describe(&Endpoint::CapabilityArgument {
                capability: self.caps[*idx].name.clone(),
                field_path: Vec::new(),
            }),
            ProbeOrigin::CapOccurrence(idx) => describe(&Endpoint::CapabilityOccurrence {
                capability: self.caps[*idx].name.clone(),
            }),
            ProbeOrigin::CapField(idx, field_path) => describe(&Endpoint::CapabilityArgument {
                capability: self.caps[*idx].name.clone(),
                field_path: field_path.clone(),
            }),
            ProbeOrigin::HostEffect(effect) => describe(&Endpoint::HostEffect { effect: *effect }),
        }
    }
}

#[derive(Clone, Debug)]
enum ProbeOrigin {
    WholeCap(usize),
    CapOccurrence(usize),
    CapField(usize, Vec<Segment>),
    HostEffect(HostEffect),
}

struct ExpansionPlan {
    probes: Vec<(NodeId, Vec<Seg>)>,
    origins: Vec<ProbeOrigin>,
    /// Sorted, deduplicated graph node roots of `probes`, built once per plan
    /// and reused across all sources sharing this plan.
    probe_roots: Vec<NodeId>,
}

struct Resolver {
    sites: Sites,
    instantiated: BTreeSet<String>,
    unplaced_generic: bool,
    host_adapters: BTreeMap<String, HostAdapter>,
    decl_index: BTreeMap<String, DeclInfo>,
    type_table: flow_lower_checked::resolve::TypeTable,
    seg_name_to_id: BTreeMap<String, usize>,
    id_to_seg_name: Vec<String>,
    place_table: flow_lower_checked::resolve::PlaceTable,
    site_ids: BTreeMap<String, usize>,
    cap_ids: BTreeMap<String, usize>,
    occurrence_nodes_by_cap: BTreeMap<String, Vec<NodeId>>,
    /// Bounded deterministic per-analysis validation cache keyed by `(root_ty, encoded_path)`.
    validated_paths: BTreeMap<PathValidationKey, Result<(), UnresolvedReason>>,
    /// Bounded deterministic per-analysis cache of resolved actor nodes per `(cap_id, port)`.
    resolved_source_nodes: BTreeMap<(usize, u8), Vec<NodeId>>,
    /// Bounded deterministic per-analysis cache of resolved actor nodes per request `cap_id`.
    resolved_sink_nodes: BTreeMap<usize, Vec<NodeId>>,
    /// Bounded deterministic per-analysis cache of resolved site nodes per `site_id`.
    resolved_site_nodes: BTreeMap<usize, Vec<NodeId>>,
    /// Bounded deterministic per-analysis cache of resolved effect nodes per `effect_id`.
    resolved_effect_nodes: BTreeMap<usize, Vec<NodeId>>,
    /// Hard entry cap for each per-analysis memo map (never unbounded).
    cache_entry_limit: usize,
    work: ResolutionWork,
}

impl Resolver {
    const UNKNOWN_SEG_ID: usize = usize::MAX;

    fn new(inputs: &Inputs<'_>, lowered: &Lowered) -> Self {
        Self::new_with_owned_sites(inputs, lowered, inputs.sites.clone())
    }

    fn new_with_owned_sites(inputs: &Inputs<'_>, lowered: &Lowered, owned_sites: Sites) -> Self {
        use flow_lower_checked::resolve::{
            EffectEntry, PlaceTable, PortEntry, RequestEntry, SiteEntry, TypeTable,
        };
        let source = inputs.source;

        // Pre-index store field types, unions, and capability/operation declarations once.
        let mut data_field_types: BTreeMap<(&str, &str), &Type> = BTreeMap::new();
        for store in &source.data {
            for field in &store.fields {
                data_field_types
                    .entry((store.name.as_str(), field.name.as_str()))
                    .or_insert(&field.ty);
            }
        }

        let mut union_index: BTreeMap<&str, BTreeMap<&str, Option<&Type>>> = BTreeMap::new();
        for union in &source.unions {
            union_index.entry(union.name.as_str()).or_insert_with(|| {
                let mut variants = BTreeMap::new();
                for (vname, payload) in &union.variants {
                    variants.entry(vname.as_str()).or_insert(payload.as_ref());
                }
                variants
            });
        }
        for (name, variants) in &inputs.policy.unions {
            union_index.entry(name.as_str()).or_insert_with(|| {
                variants
                    .iter()
                    .map(|(vname, payload)| (vname.as_str(), payload.as_ref()))
                    .collect()
            });
        }

        // Intern the real admitted schema graph once into a single shared immutable TypeTable.
        let mut interner = SchemaInterner::new(inputs, &union_index);
        let mut decl_index: BTreeMap<String, DeclInfo> = BTreeMap::new();
        for operation in &source.operations {
            decl_index
                .entry(operation.name.clone())
                .or_insert_with(|| DeclInfo {
                    kind: operation_kind(operation.kind),
                    input_ty: interner.intern_type(&operation.input),
                    output_ty: interner.intern_type(&operation.output),
                });
        }
        for write in &source.capabilities {
            decl_index.entry(write.name.clone()).or_insert_with(|| {
                let input_ty = data_field_types
                    .get(&(write.store.as_str(), write.field.as_str()))
                    .map_or(SchemaInterner::PRIM_TY_ID, |field_ty| {
                        interner.intern_type(field_ty)
                    });
                DeclInfo {
                    kind: OperationKind::StoreWrite,
                    input_ty,
                    output_ty: SchemaInterner::PRIM_TY_ID,
                }
            });
        }
        let host_adapters: BTreeMap<String, HostAdapter> = inputs
            .bindings
            .iter()
            .filter_map(|(cap, binding)| {
                let adapter = HostAdapter::parse(binding.adapter.as_deref()?)?;
                Some((cap.clone(), adapter))
            })
            .collect();
        let max_depth = crate::limits::flow_contract_path();
        let type_table = TypeTable {
            types: interner.types,
            max_depth,
        };
        let seg_name_to_id = interner.seg_name_to_id;
        let id_to_seg_name = interner.id_to_seg_name;

        let mut site_ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut cap_ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut actor_ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut sites = Vec::new();
        let mut ports = Vec::new();
        let mut requests = Vec::new();
        let mut effects = Vec::new();
        let mut occurrence_nodes_by_cap: BTreeMap<String, Vec<NodeId>> = BTreeMap::new();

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
                    if let Some(&decl) = decl_index.get(capability.as_str()) {
                        let next_actor = actor_ids.len();
                        let actor_id = *actor_ids.entry(actor.clone()).or_insert(next_actor);
                        let next_cap = cap_ids.len();
                        let cap_id = *cap_ids.entry(capability.clone()).or_insert(next_cap);
                        ports.push(PortEntry {
                            actor_id,
                            cap_id,
                            kind: Self::checked_kind(decl.kind),
                            port: Self::checked_port(*port),
                            node,
                            root_ty: decl.output_ty,
                        });
                    }
                }
                Place::Request { actor, capability } => {
                    if let Some(&decl) = decl_index.get(capability.as_str()) {
                        let next_actor = actor_ids.len();
                        let actor_id = *actor_ids.entry(actor.clone()).or_insert(next_actor);
                        let next_cap = cap_ids.len();
                        let cap_id = *cap_ids.entry(capability.clone()).or_insert(next_cap);
                        requests.push(RequestEntry {
                            actor_id,
                            cap_id,
                            kind: Self::checked_kind(decl.kind),
                            node,
                            root_ty: decl.input_ty,
                        });
                    }
                }
                Place::RequestOccurrence { capability, .. } => {
                    occurrence_nodes_by_cap
                        .entry(capability.clone())
                        .or_default()
                        .push(node);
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
            sites: owned_sites,
            instantiated: lowered.instantiated.clone(),
            unplaced_generic: lowered.unplaced_generic,
            host_adapters,
            decl_index,
            type_table,
            seg_name_to_id,
            id_to_seg_name,
            place_table: PlaceTable {
                sites,
                ports,
                requests,
                effects,
            },
            site_ids,
            cap_ids,
            occurrence_nodes_by_cap,
            validated_paths: BTreeMap::new(),
            resolved_source_nodes: BTreeMap::new(),
            resolved_sink_nodes: BTreeMap::new(),
            resolved_site_nodes: BTreeMap::new(),
            resolved_effect_nodes: BTreeMap::new(),
            cache_entry_limit: crate::limits::flow_contract_nodes().max(1),
            work: ResolutionWork::default(),
        }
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

    const fn port_key(port: flow_lower_checked::resolve::LifecyclePort) -> u8 {
        use flow_lower_checked::resolve::LifecyclePort as CheckedPort;
        match port {
            CheckedPort::Request => 0,
            CheckedPort::Result => 1,
            CheckedPort::Item => 2,
            CheckedPort::Error => 3,
            CheckedPort::Terminal => 4,
            CheckedPort::Cleanup => 5,
        }
    }

    fn path_validation_key(
        root_ty: usize,
        encoded_path: &[flow_lower_checked::model::Segment],
    ) -> PathValidationKey {
        use flow_lower_checked::model::Segment as CheckedSegment;
        let segs = encoded_path
            .iter()
            .map(|seg| match *seg {
                CheckedSegment::Field(id) => (0u8, id),
                CheckedSegment::Each => (1u8, 0usize),
                CheckedSegment::Variant(id) => (2u8, id),
            })
            .collect();
        (root_ty, segs)
    }

    fn record_validated_path(
        &mut self,
        key: PathValidationKey,
        outcome: Result<(), UnresolvedReason>,
    ) {
        if self.validated_paths.len() < self.cache_entry_limit {
            self.validated_paths.insert(key, outcome);
        }
    }

    fn validate_type_path(
        &mut self,
        root_ty: usize,
        encoded_path: &Vec<flow_lower_checked::model::Segment>,
    ) -> Result<(), UnresolvedReason> {
        use flow_lower_checked::resolve::{WalkResult, walk_type_path};
        let key = Self::path_validation_key(root_ty, encoded_path);
        if let Some(&cached) = self.validated_paths.get(&key) {
            self.work.path_cache_hits += 1;
            return cached;
        }
        self.work.direct_type_walks += 1;
        let outcome = match walk_type_path(&self.type_table, root_ty, encoded_path) {
            WalkResult::Ok(_) => Ok(()),
            WalkResult::Err(err) => Err(self.classify_walk_error(root_ty, encoded_path, err)),
        };
        self.record_validated_path(key, outcome);
        outcome
    }

    fn encode_path(&self, segments: &[Segment]) -> Vec<flow_lower_checked::model::Segment> {
        use flow_lower_checked::{model::Segment as CheckedSegment, resolve::OPTION_SOME_VARIANT};
        segments
            .iter()
            .map(|segment| match segment {
                Segment::Each => CheckedSegment::Each,
                Segment::Field(name) => CheckedSegment::Field(
                    self.seg_name_to_id
                        .get(name)
                        .copied()
                        .unwrap_or(Self::UNKNOWN_SEG_ID),
                ),
                Segment::Variant(name) => {
                    if name == "some" {
                        CheckedSegment::Variant(OPTION_SOME_VARIANT)
                    } else {
                        CheckedSegment::Variant(
                            self.seg_name_to_id
                                .get(name)
                                .copied()
                                .unwrap_or(Self::UNKNOWN_SEG_ID),
                        )
                    }
                }
            })
            .collect()
    }

    fn decode_path(&self, segments: &[flow_lower_checked::model::Segment]) -> Vec<Seg> {
        use flow_lower_checked::model::Segment as CheckedSegment;
        segments
            .iter()
            .map(|segment| match segment {
                CheckedSegment::Each => Seg::Each,
                CheckedSegment::Field(id) => Seg::Field(self.id_to_seg_name[*id].clone()),
                CheckedSegment::Variant(id) => Seg::Variant(self.id_to_seg_name[*id].clone()),
            })
            .collect()
    }

    fn classify_step_error(
        cur_ty: &flow_lower_checked::resolve::CoreType,
        seg: flow_lower_checked::model::Segment,
        err: flow_lower_checked::resolve::WalkError,
    ) -> UnresolvedReason {
        use flow_lower_checked::{
            model::Segment as CheckedSegment,
            resolve::{CoreType, WalkError},
        };
        match err {
            WalkError::UnknownField => UnresolvedReason::UnknownField,
            WalkError::UnknownVariant => UnresolvedReason::UnknownVariant,
            WalkError::NotAList => UnresolvedReason::NotAList,
            WalkError::PathNotTraversable => match (cur_ty, seg) {
                (
                    CoreType::List(_) | CoreType::Option(_) | CoreType::Union(_),
                    CheckedSegment::Field(_),
                ) => UnresolvedReason::UnknownField,
                (CoreType::List(_) | CoreType::Record(_), CheckedSegment::Variant(_)) => {
                    UnresolvedReason::UnknownVariant
                }
                _ => UnresolvedReason::PathNotTraversable,
            },
            WalkError::OutOfBoundsType | WalkError::DepthExceeded => {
                UnresolvedReason::PathNotTraversable
            }
        }
    }

    fn classify_walk_error(
        &self,
        root_ty: usize,
        encoded_path: &[flow_lower_checked::model::Segment],
        err: flow_lower_checked::resolve::WalkError,
    ) -> UnresolvedReason {
        use flow_lower_checked::{
            model::Segment as CheckedSegment,
            resolve::{CoreType, OPTION_SOME_VARIANT, WalkError},
        };
        if err != WalkError::PathNotTraversable {
            return Self::classify_step_error(&CoreType::Prim, CheckedSegment::Each, err);
        }
        let mut cur = root_ty;
        for &seg in encoded_path {
            let Some(cur_ty) = self.type_table.types.get(cur) else {
                return UnresolvedReason::PathNotTraversable;
            };
            match (cur_ty, seg) {
                (CoreType::Record(fields), CheckedSegment::Field(fid)) => {
                    if let Some(&(_, next)) = fields.iter().find(|(k, _)| *k == fid) {
                        cur = next;
                    } else {
                        return UnresolvedReason::UnknownField;
                    }
                }
                (CoreType::List(elem), CheckedSegment::Each) => cur = *elem,
                (CoreType::Option(inner), CheckedSegment::Variant(vid))
                    if vid == OPTION_SOME_VARIANT =>
                {
                    cur = *inner;
                }
                (CoreType::Union(variants), CheckedSegment::Variant(vid)) => {
                    if let Some(&(_, next)) = variants.iter().find(|(k, _)| *k == vid) {
                        cur = next;
                    } else {
                        return UnresolvedReason::UnknownVariant;
                    }
                }
                _ => return Self::classify_step_error(cur_ty, seg, err),
            }
        }
        UnresolvedReason::PathNotTraversable
    }

    /// Whether the view that owns `input` was walked by the lowering.
    fn owner_walked(&self, input: &str) -> bool {
        let owner = input.split('/').next().unwrap_or(input);
        let Some(component) = owner.strip_prefix("component:") else {
            return true;
        };
        self.instantiated.contains(component)
            || (self.sites.generic(owner) && self.unplaced_generic)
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

    fn host_adapter(&self, capability: &str) -> Option<HostAdapter> {
        self.host_adapters.get(capability).copied()
    }

    /// Whether `capability` is an outward sink in the program's closed
    /// outward-sink universe. Every `store_write` capability, every non-host
    /// operation (neutral/wire/json/ndjson), and every host adapter whose
    /// `vocabulary::host_adapter_effect` is `Selectable(_)` or
    /// `OutsideContract(_)` is outward. `NoOutwardEffect` host adapters are
    /// excluded so local UI presentation/focus/canvas/reader operations remain
    /// permitted under `allow_only`.
    fn is_outward_capability(&self, capability: &str, decl: DeclInfo) -> bool {
        if decl.kind == OperationKind::StoreWrite {
            return true;
        }
        match self.host_adapter(capability) {
            Some(adapter) => {
                !matches!(host_adapter_effect(adapter), AdapterEffect::NoOutwardEffect)
            }
            None => true,
        }
    }

    /// Trie-guided deterministic complement traversal within `root_ty`.
    /// Stops immediately when a subtree is permitted (`trie.allowed`), and
    /// emits the broadest probe when an entire subtree is forbidden
    /// (`trie.children.is_empty()`) without enumerating forbidden leaves.
    ///
    /// At `Option`, `Union`, and `List` containers whose container path is not
    /// itself allowed, emits disjoint structural guards (`Variant("none")`,
    /// `Variant("$union_tag")`, `RequestListStructure`) so option presence,
    /// union discriminant choice, and list cardinality/filtering remain
    /// forbidden even when every inner payload/variant is allowed.
    fn complement_trie(
        &self,
        cap_idx: usize,
        root_ty: usize,
        trie: &FieldTrie,
        budget: &mut ExpansionBudget,
    ) -> Result<Vec<(bool, Vec<Seg>, ProbeOrigin)>, Diagnostic> {
        fn to_segs(path: &[Segment]) -> Vec<Seg> {
            path.iter()
                .map(|seg| match seg {
                    Segment::Field(name) => Seg::Field(name.clone()),
                    Segment::Each => Seg::Each,
                    Segment::Variant(name) => Seg::Variant(name.clone()),
                })
                .collect()
        }
        fn rec(
            resolver: &Resolver,
            cap_idx: usize,
            ty_id: usize,
            trie: &FieldTrie,
            prefix: &mut Vec<Segment>,
            budget: &mut ExpansionBudget,
            out: &mut Vec<(bool, Vec<Seg>, ProbeOrigin)>,
        ) -> Result<(), Diagnostic> {
            use flow_lower_checked::resolve::CoreType;
            budget.charge_work(1)?;
            if trie.allowed {
                return Ok(());
            }
            if trie.children.is_empty() {
                out.push((
                    false,
                    to_segs(prefix),
                    ProbeOrigin::CapField(cap_idx, prefix.clone()),
                ));
                return Ok(());
            }
            let Some(ty) = resolver.type_table.types.get(ty_id) else {
                out.push((
                    false,
                    to_segs(prefix),
                    ProbeOrigin::CapField(cap_idx, prefix.clone()),
                ));
                return Ok(());
            };
            let empty_trie = FieldTrie::default();
            match ty {
                CoreType::Record(fields) => {
                    if fields.is_empty() {
                        out.push((
                            false,
                            to_segs(prefix),
                            ProbeOrigin::CapField(cap_idx, prefix.clone()),
                        ));
                        return Ok(());
                    }
                    for &(fid, field_ty) in fields {
                        let Some(name) = resolver.id_to_seg_name.get(fid) else {
                            out.push((
                                false,
                                to_segs(prefix),
                                ProbeOrigin::CapField(cap_idx, prefix.clone()),
                            ));
                            return Ok(());
                        };
                        let seg = Segment::Field(name.clone());
                        let child_trie = trie.children.get(&seg).unwrap_or(&empty_trie);
                        prefix.push(seg);
                        rec(resolver, cap_idx, field_ty, child_trie, prefix, budget, out)?;
                        prefix.pop();
                    }
                }
                CoreType::Union(variants) => {
                    if variants.is_empty() {
                        out.push((
                            false,
                            to_segs(prefix),
                            ProbeOrigin::CapField(cap_idx, prefix.clone()),
                        ));
                        return Ok(());
                    }
                    let mut tag_probe = to_segs(prefix);
                    tag_probe.push(Seg::Variant("$union_tag".to_owned()));
                    out.push((
                        false,
                        tag_probe,
                        ProbeOrigin::CapField(cap_idx, prefix.clone()),
                    ));
                    for &(vid, payload_ty) in variants {
                        let Some(name) = resolver.id_to_seg_name.get(vid) else {
                            out.push((
                                false,
                                to_segs(prefix),
                                ProbeOrigin::CapField(cap_idx, prefix.clone()),
                            ));
                            return Ok(());
                        };
                        let seg = Segment::Variant(name.clone());
                        let child_trie = trie.children.get(&seg).unwrap_or(&empty_trie);
                        prefix.push(seg);
                        rec(
                            resolver, cap_idx, payload_ty, child_trie, prefix, budget, out,
                        )?;
                        prefix.pop();
                    }
                }
                CoreType::Option(inner_ty) => {
                    let mut none_probe = to_segs(prefix);
                    none_probe.push(Seg::Variant("none".to_owned()));
                    out.push((
                        false,
                        none_probe,
                        ProbeOrigin::CapField(cap_idx, prefix.clone()),
                    ));
                    let seg = Segment::Variant("some".to_owned());
                    let child_trie = trie.children.get(&seg).unwrap_or(&empty_trie);
                    prefix.push(seg);
                    rec(
                        resolver, cap_idx, *inner_ty, child_trie, prefix, budget, out,
                    )?;
                    prefix.pop();
                }
                CoreType::List(elem_ty) => {
                    out.push((
                        true,
                        to_segs(prefix),
                        ProbeOrigin::CapField(cap_idx, prefix.clone()),
                    ));
                    let seg = Segment::Each;
                    let child_trie = trie.children.get(&seg).unwrap_or(&empty_trie);
                    prefix.push(seg);
                    rec(resolver, cap_idx, *elem_ty, child_trie, prefix, budget, out)?;
                    prefix.pop();
                }
                CoreType::Prim => {
                    out.push((
                        false,
                        to_segs(prefix),
                        ProbeOrigin::CapField(cap_idx, prefix.clone()),
                    ));
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        let mut prefix = Vec::new();
        rec(self, cap_idx, root_ty, trie, &mut prefix, budget, &mut out)?;
        out.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
        out.dedup_by(|left, right| left.0 == right.0 && left.1 == right.1);
        Ok(out)
    }

    fn occurrence_nodes(&self, capability: &str) -> Vec<NodeId> {
        self.occurrence_nodes_by_cap
            .get(capability)
            .cloned()
            .unwrap_or_default()
    }

    /// Normalizes a resolved allow list into a canonical semantic selection
    /// independent of ordering, node aliases, repeated refs, covered descendant
    /// fields, and `Selectable(E)` capabilities already covered by `HostEffect(E)`.
    fn canonicalize_allow_selection(
        &self,
        contract: &Contract,
        inventory: &OutwardSinkInventory,
        allow: &[String],
        budget: &mut ExpansionBudget,
    ) -> Result<CanonicalSelection, Diagnostic> {
        budget.charge_work(allow.len().saturating_add(1))?;
        let mut selection = CanonicalSelection::default();
        for sink_id in allow {
            let Some(node) = contract.node(sink_id) else {
                return Err(incomplete(
                    "an allow_only restriction names a node the contract does not hold",
                ));
            };
            match &node.endpoint {
                Endpoint::HostEffect { effect } => {
                    selection.allowed_effects.insert(*effect);
                }
                Endpoint::CapabilityArgument {
                    capability,
                    field_path,
                } => {
                    budget.charge_work(field_path.len())?;
                    if let Some(&idx) = inventory.cap_index.get(capability.as_str()) {
                        let entry = selection.allowed_caps.entry(idx).or_default();
                        if field_path.is_empty() {
                            entry.whole = true;
                            entry.occurrence = true;
                            entry.fields = FieldTrie::default();
                        } else if !entry.whole {
                            entry.fields.insert(field_path);
                        }
                        if let Some(effect) = inventory.caps[idx].selectable_effect {
                            selection.explicit_effect_caps.insert(effect);
                        }
                    }
                }
                Endpoint::CapabilityOccurrence { capability } => {
                    if let Some(&idx) = inventory.cap_index.get(capability.as_str()) {
                        let entry = selection.allowed_caps.entry(idx).or_default();
                        entry.occurrence = true;
                        if let Some(effect) = inventory.caps[idx].selectable_effect {
                            selection.explicit_effect_caps.insert(effect);
                        }
                    }
                }
                _ => {
                    return Err(incomplete(
                        "an allow_only restriction names a non-sink endpoint",
                    ));
                }
            }
        }
        // Canonical pruning: drop capabilities and explicit-effect markers
        // already subsumed by an allowed whole HostEffect so `[HostEffect(E)]`
        // and `[HostEffect(E), cap_of_E]` share the exact same canonical plan.
        selection
            .explicit_effect_caps
            .retain(|effect| !selection.allowed_effects.contains(effect));
        selection.allowed_caps.retain(|&idx, _| {
            inventory.caps[idx]
                .selectable_effect
                .is_none_or(|effect| !selection.allowed_effects.contains(&effect))
        });
        Ok(selection)
    }

    /// Lowers one canonical `allow_only` selection into an immutable shared
    /// [`ExpansionPlan`] over `inventory`, enforcing checked work and probe
    /// budgets before allocations.
    fn build_expansion_plan(
        &self,
        lowered: &Lowered,
        inventory: &OutwardSinkInventory,
        selection: &CanonicalSelection,
        budget: &mut ExpansionBudget,
    ) -> Result<ExpansionPlan, Diagnostic> {
        budget.charge_work(inventory.caps.len().saturating_add(HostEffect::ALL.len()))?;
        let mut seen: BTreeSet<(NodeId, Vec<Seg>)> = BTreeSet::new();
        let mut probes: Vec<(NodeId, Vec<Seg>)> = Vec::new();
        let mut origins: Vec<ProbeOrigin> = Vec::new();
        let mut push_probe = |probe: (NodeId, Vec<Seg>),
                              origin: ProbeOrigin,
                              budget: &mut ExpansionBudget|
         -> Result<(), Diagnostic> {
            if seen.insert(probe.clone()) {
                budget.charge_probes(1)?;
                probes.push(probe);
                origins.push(origin);
            }
            Ok(())
        };

        for (cap_idx, cap) in inventory.caps.iter().enumerate() {
            if cap
                .selectable_effect
                .is_some_and(|effect| selection.allowed_effects.contains(&effect))
            {
                continue;
            }
            match selection.allowed_caps.get(&cap_idx) {
                None => {
                    for &node in &cap.request_nodes {
                        push_probe((node, Vec::new()), ProbeOrigin::WholeCap(cap_idx), budget)?;
                    }
                }
                Some(allowance) if allowance.whole => {}
                Some(allowance) => {
                    if !allowance.occurrence {
                        for &node in &cap.occurrence_nodes {
                            push_probe(
                                (node, Vec::new()),
                                ProbeOrigin::CapOccurrence(cap_idx),
                                budget,
                            )?;
                        }
                    }
                    if allowance.fields.is_empty() {
                        for &node in &cap.payload_nodes {
                            push_probe((node, Vec::new()), ProbeOrigin::WholeCap(cap_idx), budget)?;
                        }
                    } else {
                        for (is_list_structure, comp_segs, origin) in
                            self.complement_trie(cap_idx, cap.input_ty, &allowance.fields, budget)?
                        {
                            if is_list_structure {
                                if comp_segs.len() > lower::max_list_projection_depth() {
                                    return Err(incomplete(
                                        "required list-structure projection exceeds depth bound",
                                    ));
                                }
                                if !cap.payload_nodes.is_empty() {
                                    if cap.list_structure_nodes.len() != cap.payload_nodes.len() {
                                        return Err(incomplete(
                                            "missing request_list_structure place for required list projection",
                                        ));
                                    }
                                    for actor in &cap.payload_actors {
                                        let covered = lowered
                                            .list_projections
                                            .get(&(actor.clone(), cap.name.clone()))
                                            .is_some_and(|paths| {
                                                paths.binary_search(&comp_segs).is_ok()
                                            });
                                        if !covered {
                                            return Err(incomplete(
                                                "missing list-structure projection edge for required list path",
                                            ));
                                        }
                                    }
                                }
                            }
                            let target_nodes = if is_list_structure {
                                &cap.list_structure_nodes
                            } else {
                                &cap.payload_nodes
                            };
                            for &node in target_nodes {
                                push_probe((node, comp_segs.clone()), origin.clone(), budget)?;
                            }
                        }
                    }
                }
            }
        }

        for &effect in HostEffect::ALL {
            if selection.allowed_effects.contains(&effect) {
                continue;
            }
            let effect_id = Self::checked_effect_id(effect);
            let node = if selection.explicit_effect_caps.contains(&effect) {
                inventory.direct_effect_nodes[effect_id]
            } else {
                inventory.effect_nodes[effect_id]
            };
            if let Some(node) = node {
                push_probe((node, Vec::new()), ProbeOrigin::HostEffect(effect), budget)?;
            }
        }

        let mut probe_roots: Vec<NodeId> = probes.iter().map(|(node, _)| *node).collect();
        probe_roots.sort_unstable();
        probe_roots.dedup();
        Ok(ExpansionPlan {
            probes,
            origins,
            probe_roots,
        })
    }

    fn resolve(&mut self, endpoint: &Endpoint) -> Result<Target, UnresolvedReason> {
        use flow_lower_checked::resolve::{
            SinkEndpoint, SinkResolution, SourceEndpoint, SourceResolution, resolve_sink_endpoint,
            resolve_source_endpoint,
        };
        match endpoint {
            Endpoint::UserInput { input } => {
                let declared = self
                    .sites
                    .declared()
                    .get(input)
                    .ok_or(UnresolvedReason::UnknownInput)?;
                let Some(&site_id) = self.site_ids.get(input) else {
                    return Ok(Target::Source {
                        seeds: Vec::new(),
                        unseen: self.owner_walked(input).then_some(*declared),
                    });
                };
                if let Some(nodes) = self.resolved_site_nodes.get(&site_id) {
                    self.work.place_cache_hits += 1;
                    if nodes.is_empty() {
                        return Ok(Target::Source {
                            seeds: Vec::new(),
                            unseen: self.owner_walked(input).then_some(*declared),
                        });
                    }
                    let seeds = nodes
                        .iter()
                        .map(|&node| Seed {
                            node,
                            path: Vec::new(),
                        })
                        .collect();
                    return Ok(Target::Source {
                        seeds,
                        unseen: None,
                    });
                }
                // Cache miss for `site_id`: call verified FL-03
                // `resolve_source_endpoint` directly over the per-analysis
                // immutable `PlaceTable` and `TypeTable`.
                self.work.place_scans += 1;
                match resolve_source_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SourceEndpoint::UserInput { site_id },
                ) {
                    SourceResolution::Resolved(resolved) => {
                        let nodes: Vec<NodeId> = resolved.iter().map(|s| s.node).collect();
                        if self.resolved_site_nodes.len() < self.cache_entry_limit {
                            self.resolved_site_nodes.insert(site_id, nodes);
                        }
                        Ok(Target::Source {
                            seeds: resolved
                                .into_iter()
                                .map(|s| Seed {
                                    node: s.node,
                                    path: self.decode_path(&s.path),
                                })
                                .collect(),
                            unseen: None,
                        })
                    }
                    SourceResolution::Unseen => {
                        if self.resolved_site_nodes.len() < self.cache_entry_limit {
                            self.resolved_site_nodes.insert(site_id, Vec::new());
                        }
                        Ok(Target::Source {
                            seeds: Vec::new(),
                            unseen: self.owner_walked(input).then_some(*declared),
                        })
                    }
                    SourceResolution::Rejected => Err(UnresolvedReason::UnknownInput),
                }
            }
            Endpoint::CapabilityResult {
                capability,
                port,
                field_path,
            } => {
                let &decl = self
                    .decl_index
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                let port = match port {
                    None => LifecyclePort::Result,
                    Some(ResultPort::Error) => LifecyclePort::Error,
                    Some(ResultPort::Item) => LifecyclePort::Item,
                    Some(ResultPort::Terminal) => LifecyclePort::Terminal,
                };
                match Self::checked_port_role(decl.kind, port) {
                    PortRole::Source { fields: true } => {}
                    PortRole::Source { fields: false } => {
                        if !field_path.is_empty() {
                            return Err(UnresolvedReason::PathNotTraversable);
                        }
                    }
                    PortRole::Sink | PortRole::NotSelectable | PortRole::Absent => {
                        return Err(UnresolvedReason::PortNotOnOperationKind);
                    }
                }
                let encoded_path = self.encode_path(field_path);
                let path_key = (!encoded_path.is_empty())
                    .then(|| Self::path_validation_key(decl.output_ty, &encoded_path));
                let cached_path = path_key
                    .as_ref()
                    .and_then(|key| self.validated_paths.get(key).copied());
                if let Some(outcome) = cached_path {
                    self.work.path_cache_hits += 1;
                    outcome?;
                }
                let Some(&cap_id) = self.cap_ids.get(capability) else {
                    if !encoded_path.is_empty() && cached_path.is_none() {
                        self.validate_type_path(decl.output_ty, &encoded_path)?;
                    }
                    return Ok(Target::Source {
                        seeds: Vec::new(),
                        unseen: None,
                    });
                };
                let cport = Self::checked_port(port);
                let port_key = (cap_id, Self::port_key(cport));
                if let Some(nodes) = self.resolved_source_nodes.get(&port_key) {
                    let nodes_len = nodes.len();
                    self.work.place_cache_hits += 1;
                    if !encoded_path.is_empty() && cached_path.is_none() {
                        self.validate_type_path(decl.output_ty, &encoded_path)?;
                    }
                    if nodes_len == 0 {
                        return Ok(Target::Source {
                            seeds: Vec::new(),
                            unseen: None,
                        });
                    }
                    let decoded = self.decode_path(&encoded_path);
                    let seeds = self.resolved_source_nodes[&port_key]
                        .iter()
                        .map(|&node| Seed {
                            node,
                            path: decoded.clone(),
                        })
                        .collect();
                    return Ok(Target::Source {
                        seeds,
                        unseen: None,
                    });
                }
                // Cache miss for `(cap_id, port)`: call verified FL-03
                // `resolve_source_endpoint` directly over the per-analysis
                // immutable `PlaceTable` and `TypeTable`. When a non-empty
                // path is already cached as valid for `decl.output_ty`, issue
                // an empty-path probe (`Vec::new()`) and reconstruct `Seed`
                // paths via `decode_path(&encoded_path)` (tracked under L-A2).
                self.work.place_scans += 1;
                let probe_path = if cached_path.is_some() {
                    Vec::new()
                } else {
                    encoded_path.clone()
                };
                let seeds = match resolve_source_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SourceEndpoint::CapabilityResult {
                        cap_id,
                        port: cport,
                        path: probe_path,
                    },
                ) {
                    SourceResolution::Resolved(resolved) => {
                        if let Some(key) = path_key
                            && cached_path.is_none()
                        {
                            self.record_validated_path(key, Ok(()));
                        }
                        let nodes: Vec<NodeId> = resolved.iter().map(|s| s.node).collect();
                        if self.resolved_source_nodes.len() < self.cache_entry_limit {
                            self.resolved_source_nodes.insert(port_key, nodes);
                        }
                        if cached_path.is_some() {
                            let decoded = self.decode_path(&encoded_path);
                            resolved
                                .into_iter()
                                .map(|s| Seed {
                                    node: s.node,
                                    path: decoded.clone(),
                                })
                                .collect()
                        } else {
                            resolved
                                .into_iter()
                                .map(|s| Seed {
                                    node: s.node,
                                    path: self.decode_path(&s.path),
                                })
                                .collect()
                        }
                    }
                    SourceResolution::Unseen => {
                        if self.resolved_source_nodes.len() < self.cache_entry_limit {
                            self.resolved_source_nodes.insert(port_key, Vec::new());
                        }
                        if !encoded_path.is_empty() && cached_path.is_none() {
                            self.validate_type_path(decl.output_ty, &encoded_path)?;
                        }
                        Vec::new()
                    }
                    SourceResolution::Rejected => {
                        if !encoded_path.is_empty() {
                            self.validate_type_path(decl.output_ty, &encoded_path)?;
                        }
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
                let &decl = self
                    .decl_index
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                if Self::checked_port_role(decl.kind, LifecyclePort::Request) != PortRole::Sink {
                    return Err(UnresolvedReason::PortNotOnOperationKind);
                }
                let encoded_path = self.encode_path(field_path);
                let path_key = (!encoded_path.is_empty())
                    .then(|| Self::path_validation_key(decl.input_ty, &encoded_path));
                let cached_path = path_key
                    .as_ref()
                    .and_then(|key| self.validated_paths.get(key).copied());
                if let Some(outcome) = cached_path {
                    self.work.path_cache_hits += 1;
                    outcome?;
                }
                let Some(&cap_id) = self.cap_ids.get(capability) else {
                    if !encoded_path.is_empty() && cached_path.is_none() {
                        self.validate_type_path(decl.input_ty, &encoded_path)?;
                    }
                    return Ok(Target::Sink { probes: Vec::new() });
                };
                if let Some(nodes) = self.resolved_sink_nodes.get(&cap_id) {
                    let nodes_len = nodes.len();
                    self.work.place_cache_hits += 1;
                    if !encoded_path.is_empty() && cached_path.is_none() {
                        self.validate_type_path(decl.input_ty, &encoded_path)?;
                    }
                    if nodes_len == 0 {
                        return Ok(Target::Sink { probes: Vec::new() });
                    }
                    let decoded = self.decode_path(&encoded_path);
                    let probes = self.resolved_sink_nodes[&cap_id]
                        .iter()
                        .map(|&node| (node, decoded.clone()))
                        .collect();
                    return Ok(Target::Sink { probes });
                }
                // Cache miss for request `cap_id`: call verified FL-03
                // `resolve_sink_endpoint` directly over the per-analysis
                // immutable `PlaceTable` and `TypeTable`. When a non-empty
                // path is already cached as valid for `decl.input_ty`, issue
                // an empty-path probe (`Vec::new()`) and reconstruct probe
                // paths via `decode_path(&encoded_path)` (tracked under L-A2).
                self.work.place_scans += 1;
                let probe_path = if cached_path.is_some() {
                    Vec::new()
                } else {
                    encoded_path.clone()
                };
                let probes = match resolve_sink_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SinkEndpoint::CapabilityArgument {
                        cap_id,
                        path: probe_path,
                    },
                ) {
                    SinkResolution::Resolved(resolved) => {
                        if let Some(key) = path_key
                            && cached_path.is_none()
                        {
                            self.record_validated_path(key, Ok(()));
                        }
                        let nodes: Vec<NodeId> = resolved.iter().map(|p| p.node).collect();
                        if self.resolved_sink_nodes.len() < self.cache_entry_limit {
                            self.resolved_sink_nodes.insert(cap_id, nodes);
                        }
                        if cached_path.is_some() {
                            let decoded = self.decode_path(&encoded_path);
                            resolved
                                .into_iter()
                                .map(|p| (p.node, decoded.clone()))
                                .collect()
                        } else {
                            resolved
                                .into_iter()
                                .map(|p| (p.node, self.decode_path(&p.path)))
                                .collect()
                        }
                    }
                    SinkResolution::Unseen => {
                        if self.resolved_sink_nodes.len() < self.cache_entry_limit {
                            self.resolved_sink_nodes.insert(cap_id, Vec::new());
                        }
                        if !encoded_path.is_empty() && cached_path.is_none() {
                            self.validate_type_path(decl.input_ty, &encoded_path)?;
                        }
                        Vec::new()
                    }
                    SinkResolution::Rejected => {
                        if !encoded_path.is_empty() {
                            self.validate_type_path(decl.input_ty, &encoded_path)?;
                        }
                        return Err(UnresolvedReason::PortNotOnOperationKind);
                    }
                };
                Ok(Target::Sink { probes })
            }
            Endpoint::CapabilityOccurrence { capability } => {
                let decl = self
                    .decl_index
                    .get(capability.as_str())
                    .copied()
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                if port_role(decl.kind, LifecyclePort::Request) != PortRole::Sink {
                    return Err(UnresolvedReason::PortNotOnOperationKind);
                }
                let probes = self
                    .occurrence_nodes(capability)
                    .into_iter()
                    .map(|node| (node, Vec::new()))
                    .collect();
                Ok(Target::Sink { probes })
            }
            Endpoint::HostEffect { effect } => {
                let effect_id = Self::checked_effect_id(*effect);
                if let Some(nodes) = self.resolved_effect_nodes.get(&effect_id) {
                    self.work.place_cache_hits += 1;
                    let probes = nodes.iter().map(|&node| (node, Vec::new())).collect();
                    return Ok(Target::Sink { probes });
                }
                // Cache miss for `effect_id`: call verified FL-03
                // `resolve_sink_endpoint` directly over the per-analysis
                // immutable `PlaceTable` and `TypeTable`.
                self.work.place_scans += 1;
                let probes = match resolve_sink_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SinkEndpoint::HostEffect { effect_id },
                ) {
                    SinkResolution::Resolved(resolved) => {
                        let nodes: Vec<NodeId> = resolved.iter().map(|p| p.node).collect();
                        if self.resolved_effect_nodes.len() < self.cache_entry_limit {
                            self.resolved_effect_nodes.insert(effect_id, nodes);
                        }
                        resolved
                            .into_iter()
                            .map(|p| (p.node, self.decode_path(&p.path)))
                            .collect()
                    }
                    SinkResolution::Unseen => {
                        if self.resolved_effect_nodes.len() < self.cache_entry_limit {
                            self.resolved_effect_nodes.insert(effect_id, Vec::new());
                        }
                        Vec::new()
                    }
                    SinkResolution::Rejected => {
                        return Err(UnresolvedReason::PathNotTraversable);
                    }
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
    /// Optional precomputed sorted deduplicated root node IDs for `probes`
    /// (shared across all sources using the same `ExpansionPlan`).
    probe_roots: Option<&'a [NodeId]>,
}

/// How one resolved rule is decided. The cases are tried in this order, so a
/// flow that is found decides a rule whatever else is unknown about it, and
/// a rule passes only when nothing is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    Passed,
    /// A fact of the source holds at the sink; the edges that carried it and
    /// the index of the sink probe that was reached.
    Violated {
        control: bool,
        steps: Vec<usize>,
        probe: usize,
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
    enum SourceRoots<'a> {
        Empty,
        Shared(&'a [NodeId]),
        Owned(BTreeSet<NodeId>),
    }
    impl<'a> SourceRoots<'a> {
        fn add_shared(&mut self, slice: &'a [NodeId]) {
            match self {
                Self::Empty => *self = Self::Shared(slice),
                Self::Shared(existing) if std::ptr::eq(*existing, slice) => {}
                Self::Shared(existing) => {
                    let mut set: BTreeSet<NodeId> = existing.iter().copied().collect();
                    set.extend(slice.iter().copied());
                    *self = Self::Owned(set);
                }
                Self::Owned(set) => set.extend(slice.iter().copied()),
            }
        }
        fn add_probes(&mut self, probes: &[(NodeId, Vec<Seg>)]) {
            match self {
                Self::Empty => {
                    *self = Self::Owned(probes.iter().map(|(n, _)| *n).collect());
                }
                Self::Shared(existing) => {
                    let mut set: BTreeSet<NodeId> = existing.iter().copied().collect();
                    set.extend(probes.iter().map(|(n, _)| *n));
                    *self = Self::Owned(set);
                }
                Self::Owned(set) => set.extend(probes.iter().map(|(n, _)| *n)),
            }
        }
    }
    // The rules by what their source resolves to: two nodes that select the
    // same places are one source. With each source go the nodes its facts
    // are asked for. When a source uses a single shared `ExpansionPlan`, we
    // reuse that plan's precomputed root slice without per-source BTreeSet
    // reconstruction.
    let mut sources: BTreeMap<&[Seed], (SourceRoots<'_>, Vec<usize>)> = BTreeMap::new();
    let mut sinks: BTreeSet<NodeId> = BTreeSet::new();
    let mut seen_sink_slices: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (index, rule) in asked.iter().enumerate() {
        let (roots, uses) = sources
            .entry(rule.seeds)
            .or_insert_with(|| (SourceRoots::Empty, Vec::new()));
        if let Some(shared) = rule.probe_roots {
            roots.add_shared(shared);
            let slice_key = (shared.as_ptr() as usize, shared.len());
            if seen_sink_slices.insert(slice_key) {
                sinks.extend(shared.iter().copied());
            }
        } else {
            roots.add_probes(rule.probes);
            let slice_key = (rule.probes.as_ptr() as usize, rule.probes.len());
            if seen_sink_slices.insert(slice_key) {
                sinks.extend(rule.probes.iter().map(|(node, _)| *node));
            }
        }
        uses.push(index);
    }
    // Cache `shared_roots ∪ {lost}` once per distinct shared root slice when
    // `Place::Lost` exists, avoiding per-source root reconstruction.
    let mut shared_with_lost: BTreeMap<(usize, usize), Vec<NodeId>> = BTreeMap::new();
    if let Some(lost_node) = lost {
        for (roots, _) in sources.values() {
            if let SourceRoots::Shared(shared) = roots {
                let key = (shared.as_ptr() as usize, shared.len());
                shared_with_lost.entry(key).or_insert_with(|| {
                    let mut v = Vec::with_capacity(shared.len() + 1);
                    match shared.binary_search(&lost_node) {
                        Ok(_) => v.extend_from_slice(shared),
                        Err(pos) => {
                            v.extend_from_slice(&shared[..pos]);
                            v.push(lost_node);
                            v.extend_from_slice(&shared[pos..]);
                        }
                    }
                    v
                });
            }
        }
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
    // the untraced values. Within one source, rules that share an identical
    // probe slice and unseen state share one verified query batch.
    for (seeds, (roots, uses)) in &sources {
        let owned_roots: Vec<NodeId>;
        let root_slice: &[NodeId] = match roots {
            SourceRoots::Empty => match lost {
                Some(lost_node) => {
                    owned_roots = vec![lost_node];
                    &owned_roots
                }
                None => &[],
            },
            SourceRoots::Shared(shared) => {
                if lost.is_some() {
                    let key = (shared.as_ptr() as usize, shared.len());
                    shared_with_lost[&key].as_slice()
                } else {
                    shared
                }
            }
            SourceRoots::Owned(set) => {
                let mut v: Vec<NodeId> = set.iter().copied().collect();
                if let Some(lost_node) = lost
                    && let Err(pos) = v.binary_search(&lost_node)
                {
                    v.insert(pos, lost_node);
                }
                owned_roots = v;
                &owned_roots
            }
        };
        let mut source = engine.solved(seeds, root_slice)?;
        let mut unique_groups: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut group_by_key: BTreeMap<(usize, usize, bool), usize> = BTreeMap::new();
        for &index in uses {
            let rule = &asked[index];
            let key = (
                rule.probes.as_ptr() as usize,
                rule.probes.len(),
                rule.unseen.is_some(),
            );
            if let Some(&slot) = group_by_key.get(&key) {
                unique_groups[slot].1.push(index);
            } else {
                let slot = unique_groups.len();
                group_by_key.insert(key, slot);
                unique_groups.push((index, vec![index]));
            }
        }
        // The untrusted arrivals behind each unique query group, rechecked below.
        let mut claims: Vec<[Option<Arrival>; 3]> = Vec::with_capacity(unique_groups.len());
        let mut group_verdicts: Vec<Verdict> = Vec::with_capacity(unique_groups.len());
        for (rep, members) in &unique_groups {
            let rule = &asked[*rep];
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
                        probe: found.probe,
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
            for &member in members {
                verdicts[member] = match &verdict {
                    Verdict::Unseen(fallback) => {
                        Verdict::Unseen(asked[member].unseen.unwrap_or(*fallback))
                    }
                    other => other.clone(),
                };
            }
            group_verdicts.push(verdict);
            claims.push(found);
        }
        // FG-05: every verdict must be the verified composed decision over
        // the real sink roots, with each claimed arrival rechecked.
        let asks: Vec<RuleAsk<'_>> = unique_groups
            .iter()
            .zip(&claims)
            .map(|((rep, _), [sink, lost, unknown])| RuleAsk {
                probes: asked[*rep].probes,
                unseen: asked[*rep].unseen.is_some(),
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
        if checked.len() != unique_groups.len()
            || group_verdicts
                .iter()
                .zip(checked)
                .any(|(verdict, decided)| !verdict.agrees(decided))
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
    record_graph_lowering();
    let lowered = lower::lower(inputs, limits.graph_edges);
    #[cfg(feature = "release-evidence")]
    if let Some(capture) = inputs.capture {
        capture.context(inputs, &lowered);
    }
    if lowered.overflow {
        return Err(incomplete("the flow graph exceeds its budget"));
    }
    if lowered.list_projection_overflow {
        return Err(incomplete(
            "required list-structure projections exceed analysis bounds",
        ));
    }
    if !lowered.ungranted.is_empty() {
        return Err(incomplete(
            "the flow graph delivers to a capability the actor is not granted",
        ));
    }
    let mut resolver = Resolver::new(inputs, &lowered);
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

    let effective_restrictions = contract.effective_restrictions();
    // (rule ID, node ID, code) orders the diagnostics.
    let mut found: Vec<((String, String, &'static str), Diagnostic)> = Vec::new();
    for node in contract.nodes() {
        let Some(Err(reason)) = targets.get(node.id.as_str()) else {
            continue;
        };
        let mut rules: Vec<&str> = contract
            .edges()
            .iter()
            .filter(|edge| edge.from == node.id || edge.to == node.id)
            .map(|edge| edge.id.as_str())
            .chain(
                effective_restrictions
                    .iter()
                    .filter(|restriction| {
                        restriction.from == node.id
                            || restriction.allow.iter().any(|sink| sink == &node.id)
                    })
                    .map(|restriction| restriction.id),
            )
            .collect();
        rules.sort();
        rules.dedup();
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

    enum RuleRef<'a> {
        Forbid(&'a Edge),
        AllowOnly(super::contract::EffectiveRestriction<'a>),
    }
    impl<'a> RuleRef<'a> {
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

    let mut all_rules: Vec<RuleRef<'_>> = contract
        .edges()
        .iter()
        .map(RuleRef::Forbid)
        .chain(
            effective_restrictions
                .iter()
                .copied()
                .map(RuleRef::AllowOnly),
        )
        .collect();
    all_rules.sort_by(|left, right| {
        left.id()
            .cmp(right.id())
            .then(left.from().cmp(right.from()))
    });

    enum PreparedProbes<'a> {
        Borrowed(&'a [(NodeId, Vec<Seg>)]),
        Plan(usize),
    }

    struct PreparedRule<'a> {
        index: usize,
        seeds: &'a [Seed],
        unseen: Option<Span>,
        probes: PreparedProbes<'a>,
    }

    // Lazily build the immutable outward-sink inventory and canonical plan
    // cache ONLY when at least one `allow_only` restriction is present.
    let mut expansion_budget = ExpansionBudget::from_limits(limits);
    let mut outward_inventory: Option<OutwardSinkInventory> = None;
    let mut plan_cache: BTreeMap<CanonicalSelection, usize> = BTreeMap::new();
    let mut plans: Vec<ExpansionPlan> = Vec::new();

    // Cache shared immutable allow lists and per-slice resolution/plan lookup
    // keyed by `(allow.as_ptr(), allow.len())` so grouped sources sharing an
    // `allow_ref` or inline allow list avoid O(sources * allow_len) cloning
    // and redundant validation/canonicalization.
    let mut shared_allows: BTreeMap<(usize, usize), Arc<[String]>> = BTreeMap::new();
    enum CachedAllowOutcome {
        Unresolved,
        Plan(usize),
    }
    let mut allow_plan_cache: BTreeMap<(usize, usize), CachedAllowOutcome> = BTreeMap::new();

    // The rules that can be decided, each with its place in the sorted rule list.
    let mut prepared: Vec<PreparedRule<'_>> = Vec::new();
    let mut rules = Vec::with_capacity(all_rules.len());
    #[cfg(feature = "release-evidence")]
    let mut restriction_expansions: Vec<super::evidence::RestrictionExpansion> = Vec::new();
    #[cfg(feature = "release-evidence")]
    let mut evidence_allow_bytes: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    #[cfg(feature = "release-evidence")]
    let mut evidence_plan_probes: Vec<Option<(Vec<super::evidence::Probe>, usize)>> = Vec::new();
    #[cfg(feature = "release-evidence")]
    let mut evidence_expansion_ok = inputs.capture.is_some();
    for (index, rule) in all_rules.iter().enumerate() {
        match rule {
            RuleRef::Forbid(edge) => {
                rules.push(RuleReport {
                    id: edge.id.clone(),
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                    allow: None,
                    grouped: false,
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
                prepared.push(PreparedRule {
                    index,
                    seeds,
                    unseen: *unseen,
                    probes: PreparedProbes::Borrowed(probes),
                });
            }
            RuleRef::AllowOnly(restriction) => {
                let allow_key = (restriction.allow.as_ptr() as usize, restriction.allow.len());
                let shared_allow = Arc::clone(
                    shared_allows
                        .entry(allow_key)
                        .or_insert_with(|| Arc::from(restriction.allow)),
                );
                rules.push(RuleReport {
                    id: restriction.id.to_owned(),
                    from: restriction.from.to_owned(),
                    to: String::new(),
                    allow: Some(shared_allow),
                    grouped: restriction.grouped,
                    status: RuleStatus::Passed,
                    dependency: None,
                });
                let Some(Ok(Target::Source { seeds, unseen })) = targets.get(restriction.from)
                else {
                    if matches!(targets.get(restriction.from), Some(Ok(_))) {
                        return Err(incomplete(
                            "a rule's endpoints resolved against its direction",
                        ));
                    }
                    rules[index].status = RuleStatus::Unresolved;
                    continue;
                };
                expansion_budget.charge_work(1)?;
                let plan_id = if let Some(cached) = allow_plan_cache.get(&allow_key) {
                    match cached {
                        CachedAllowOutcome::Unresolved => {
                            rules[index].status = RuleStatus::Unresolved;
                            continue;
                        }
                        CachedAllowOutcome::Plan(id) => *id,
                    }
                } else {
                    let mut unresolved_sink = false;
                    for sink_id in restriction.allow {
                        match targets.get(sink_id.as_str()) {
                            Some(Ok(Target::Sink { .. })) => {}
                            Some(Ok(_)) => {
                                return Err(incomplete(
                                    "a rule's endpoints resolved against its direction",
                                ));
                            }
                            _ => {
                                unresolved_sink = true;
                            }
                        }
                    }
                    if unresolved_sink {
                        allow_plan_cache.insert(allow_key, CachedAllowOutcome::Unresolved);
                        rules[index].status = RuleStatus::Unresolved;
                        continue;
                    }
                    let inventory = match outward_inventory.as_ref() {
                        Some(inv) => inv,
                        None => {
                            let inv = OutwardSinkInventory::build(
                                &resolver,
                                &lowered,
                                &mut expansion_budget,
                            )?;
                            outward_inventory.insert(inv)
                        }
                    };
                    let selection = resolver.canonicalize_allow_selection(
                        contract,
                        inventory,
                        restriction.allow,
                        &mut expansion_budget,
                    )?;
                    let id = if let Some(&existing) = plan_cache.get(&selection) {
                        existing
                    } else {
                        let plan = resolver.build_expansion_plan(
                            &lowered,
                            inventory,
                            &selection,
                            &mut expansion_budget,
                        )?;
                        let id = plans.len();
                        plans.push(plan);
                        plan_cache.insert(selection, id);
                        id
                    };
                    allow_plan_cache.insert(allow_key, CachedAllowOutcome::Plan(id));
                    id
                };
                #[cfg(feature = "release-evidence")]
                if evidence_expansion_ok && let Some(capture) = inputs.capture {
                    let allow_bytes = *evidence_allow_bytes.entry(allow_key).or_insert_with(|| {
                        restriction
                            .allow
                            .iter()
                            .map(|s| s.len().saturating_mul(6).saturating_add(16))
                            .sum::<usize>()
                            .saturating_add(32)
                    });
                    if evidence_plan_probes.len() <= plan_id {
                        evidence_plan_probes.resize(plan_id + 1, None);
                    }
                    let plan_bytes = if let Some((_, bytes)) = &evidence_plan_probes[plan_id] {
                        *bytes
                    } else {
                        let plan = &plans[plan_id];
                        let bytes: usize = plan
                            .probes
                            .iter()
                            .map(|(_, path)| {
                                path.iter()
                                    .map(|seg| match seg {
                                        Seg::Field(n) | Seg::Variant(n) => {
                                            n.len().saturating_mul(6).saturating_add(32)
                                        }
                                        Seg::Each => 16,
                                    })
                                    .sum::<usize>()
                                    .saturating_add(48)
                            })
                            .sum::<usize>()
                            .saturating_add(32);
                        bytes
                    };
                    let entry_bytes = restriction
                        .id
                        .len()
                        .saturating_mul(6)
                        .saturating_add(restriction.from.len().saturating_mul(6))
                        .saturating_add(allow_bytes)
                        .saturating_add(plan_bytes)
                        .saturating_add(128);
                    // Charge the evidence budget BEFORE materializing the
                    // `RestrictionExpansion` entry so over-budget captures
                    // never amplify heap memory.
                    if !capture.reserve_bytes(entry_bytes) {
                        evidence_expansion_ok = false;
                        restriction_expansions.clear();
                    } else {
                        let probes_template =
                            evidence_plan_probes[plan_id].get_or_insert_with(|| {
                                let built: Vec<super::evidence::Probe> = plans[plan_id]
                                    .probes
                                    .iter()
                                    .map(|(node, path)| super::evidence::Probe {
                                        node: *node,
                                        path: path.clone(),
                                    })
                                    .collect();
                                (built, plan_bytes)
                            });
                        restriction_expansions.push(super::evidence::RestrictionExpansion {
                            id: restriction.id.to_owned(),
                            from: restriction.from.to_owned(),
                            allow: restriction.allow.to_vec(),
                            forbidden_probes: probes_template.0.clone(),
                        });
                    }
                }
                prepared.push(PreparedRule {
                    index,
                    seeds,
                    unseen: *unseen,
                    probes: PreparedProbes::Plan(plan_id),
                });
            }
        }
    }

    #[cfg(feature = "release-evidence")]
    if evidence_expansion_ok
        && let Some(capture) = inputs.capture
        && !restriction_expansions.is_empty()
    {
        capture.update(|data| {
            data.restriction_expansions = restriction_expansions;
        });
    }

    let asked: Vec<Asked<'_>> = prepared
        .iter()
        .map(|item| Asked {
            seeds: item.seeds,
            unseen: item.unseen,
            probes: match item.probes {
                PreparedProbes::Borrowed(probes) => probes,
                PreparedProbes::Plan(plan_id) => plans[plan_id].probes.as_slice(),
            },
            probe_roots: match item.probes {
                PreparedProbes::Borrowed(_) => None,
                PreparedProbes::Plan(plan_id) => Some(plans[plan_id].probe_roots.as_slice()),
            },
        })
        .collect();

    let (verdicts, work) = decide_recorded(
        &lowered,
        limits,
        &asked,
        #[cfg(feature = "release-evidence")]
        inputs.capture,
    )?;
    for (verdict, item) in verdicts.iter().zip(&prepared) {
        let rule = &all_rules[item.index];
        let report = &mut rules[item.index];
        report.status = verdict.status();
        let Some(code) = verdict.code() else {
            continue;
        };
        let key = (rule.id().to_owned(), rule.from().to_owned(), code.name());
        let diagnostic = match verdict {
            Verdict::Passed => continue,
            Verdict::Violated {
                control,
                steps,
                probe,
            } => {
                let dependency = if *control {
                    DependencyKind::Control
                } else {
                    DependencyKind::Value
                };
                report.dependency = Some(dependency);
                let Some(from) = contract.node(rule.from()) else {
                    return Err(incomplete("a rule names a node the contract does not hold"));
                };
                let message = match rule {
                    RuleRef::Forbid(edge) => {
                        let Some(to) = contract.node(&edge.to) else {
                            return Err(incomplete(
                                "a rule names a node the contract does not hold",
                            ));
                        };
                        format!(
                            "flow contract rule {} is violated: {} ({}) reaches {} ({}) through a {} dependency",
                            edge.id,
                            edge.from,
                            describe(&from.endpoint),
                            edge.to,
                            describe(&to.endpoint),
                            dependency.name()
                        )
                    }
                    RuleRef::AllowOnly(restriction) => {
                        let sink_desc = match (&item.probes, outward_inventory.as_ref()) {
                            (PreparedProbes::Plan(plan_id), Some(inv)) => plans[*plan_id]
                                .origins
                                .get(*probe)
                                .map(|origin| inv.describe_origin(origin))
                                .unwrap_or_else(|| "outward sink".to_owned()),
                            _ => "outward sink".to_owned(),
                        };
                        format!(
                            "flow contract rule {} is violated: {} ({}) reaches disallowed sink {} through a {} dependency",
                            restriction.id,
                            restriction.from,
                            describe(&from.endpoint),
                            sink_desc,
                            dependency.name()
                        )
                    }
                };
                let mut diagnostic = at(
                    Diagnostic::new(code.name(), message, 0, 0),
                    last_span(&lowered, steps),
                );
                diagnostic.related = related(&lowered, steps);
                diagnostic
            }
            Verdict::Unseen(span) => unsupported(
                rule.id(),
                "the input site is declared in a view the program shows and its element was not found there",
                Some(*span),
            ),
            Verdict::Lost(steps) => unsupported(
                rule.id(),
                "its source is written where the analysis does not follow it",
                last_span(&lowered, steps),
            ),
            Verdict::Untraced(steps) => unsupported(
                rule.id(),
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

/// One replayed flow-graph edge in a witness chain, exposed for IDE/MCP
/// violation explanation without changing flow-contract verdicts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitnessHop {
    pub edge_index: usize,
    pub from_place: Place,
    pub to_place: Place,
    pub steps: Vec<kernel::Step>,
    pub span: Option<Span>,
}

/// Classification of the reached sink in a flow-contract violation witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WitnessSinkClass {
    Payload,
    CapabilityOccurrence,
    ListStructure,
    DirectEffect,
}

/// Exact structured witness explanation for a single flow-contract rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitnessExplanation {
    pub rule_id: String,
    pub from: String,
    pub to: Option<String>,
    pub rule_kind: &'static str,
    pub status: RuleStatus,
    pub dependency: Option<DependencyKind>,
    pub sink_class: Option<WitnessSinkClass>,
    pub sink_description: Option<String>,
    pub sink_capability: Option<String>,
    pub sink_field_path: Vec<Segment>,
    pub sink_host_effect: Option<HostEffect>,
    /// True iff the witness identifies one exact narrow endpoint that can be
    /// permitted in `allow_only` without over-broadening (never true for
    /// list-structure leaks, direct-effect shadowing, or ambiguous/opaque
    /// multi-field structured payloads).
    pub sink_exact_narrow: bool,
    pub hops: Vec<WitnessHop>,
    pub message: String,
}

const PREPARED_SOLVED_CACHE_LIMIT: usize = 64;

enum NarrowPayload {
    Exact(Vec<Segment>, Arrival),
    ListStructure(Vec<Segment>, Arrival),
    Ambiguous,
}

fn segments_to_segs(path: &[Segment]) -> Vec<Seg> {
    path.iter()
        .map(|seg| match seg {
            Segment::Field(name) => Seg::Field(name.clone()),
            Segment::Each => Seg::Each,
            Segment::Variant(name) => Seg::Variant(name.clone()),
        })
        .collect()
}

fn has_whole_fact_at_prefix(solved: &Solved, nodes: &[NodeId], prefix: &[Seg]) -> bool {
    for &node in nodes {
        let Some(facts) = solved.solution.facts.get(node) else {
            continue;
        };
        for fact in facts.keys() {
            if fact.seed < solved.seeds.len()
                && fact.path.len() <= prefix.len()
                && prefix.starts_with(&fact.path)
            {
                return true;
            }
        }
    }
    false
}

fn solve_with_prepared_graph(
    lowered: &Lowered,
    index: &kernel::Index,
    prepared: &super::verified_bridge::PreparedGraph,
    limits: Limits,
    seeds: &[Seed],
    roots: &[NodeId],
) -> Result<Solved, Diagnostic> {
    let graph = &lowered.graph;
    let slice = kernel::backward(graph, index, roots)
        .ok_or_else(|| incomplete("a sink is not a node of the flow graph"))?;
    if !prepared.closed(roots, &slice) {
        return Err(incomplete("a sink slice did not check"));
    }
    let (solution, _) = kernel::solve_within(graph, index, seeds, &slice, limits.solve_steps)
        .map_err(|_| incomplete("propagation exceeds its budget"))?;
    let verified = prepared
        .certify(roots, seeds, &slice, &solution)
        .ok_or_else(|| incomplete("the propagation result did not check"))?;
    Ok(Solved {
        #[cfg(feature = "release-evidence")]
        evidence_run: None,
        seeds: seeds.to_vec(),
        slice,
        solution,
        verified,
    })
}

pub(crate) fn has_matching_rule(
    contract: &Contract,
    rule_id: &str,
    from_filter: Option<&str>,
) -> bool {
    contract
        .edges()
        .iter()
        .any(|edge| edge.id == rule_id && from_filter.is_none_or(|from| edge.from == from))
        || contract.effective_restrictions().iter().any(|restriction| {
            restriction.id == rule_id && from_filter.is_none_or(|from| restriction.from == from)
        })
}

/// Reusable per-snapshot flow-contract witness preparation holding one lowered
/// flow graph, one `Resolver`, one lazily built `OutwardSinkInventory`, shared
/// canonical `ExpansionPlan`s, and bounded per-source propagation reuse.
///
/// Strictly scoped to a single `(source, policy, contract, profile, limits)`
/// pass and never cached across edits or transient overlays.
pub(crate) struct PreparedFlowAnalysis<'a> {
    contract: &'a Contract,
    limits: Limits,
    lowered: Lowered,
    place_by_node: Vec<Option<Place>>,
    index: kernel::Index,
    prepared_graph: super::verified_bridge::PreparedGraph,
    resolver: Resolver,
    outward_inventory: Option<OutwardSinkInventory>,
    plan_cache: BTreeMap<CanonicalSelection, usize>,
    plans: Vec<ExpansionPlan>,
    solved_cache: BTreeMap<(Vec<Seed>, Vec<NodeId>), Solved>,
    unknown_cache: BTreeMap<Vec<NodeId>, Solved>,
}

impl<'a> PreparedFlowAnalysis<'a> {
    /// Prepares one reusable flow analysis scoped to `contract`.
    ///
    /// `inputs` (including its local `sites` and `reader` borrows) is read only
    /// during preparation; the returned [`PreparedFlowAnalysis`] retains only
    /// `contract` and its own lowered graph, resolver, and bounded caches.
    pub(crate) fn prepare(
        contract: &'a Contract,
        inputs: &Inputs<'_>,
        limits: Limits,
    ) -> Result<Self, Diagnostic> {
        Self::prepare_with_owned_sites(contract, inputs, inputs.sites.clone(), limits)
    }

    /// Prepares one reusable flow analysis moving an already-collected [`Sites`]
    /// value without cloning it.
    fn prepare_with_owned_sites(
        contract: &'a Contract,
        inputs: &Inputs<'_>,
        owned_sites: Sites,
        limits: Limits,
    ) -> Result<Self, Diagnostic> {
        record_graph_lowering();
        let lowered = lower::lower(inputs, limits.graph_edges);
        if lowered.overflow {
            return Err(incomplete("the flow graph exceeds its budget"));
        }
        if lowered.list_projection_overflow {
            return Err(incomplete(
                "required list-structure projections exceed analysis bounds",
            ));
        }
        if !lowered.ungranted.is_empty() {
            return Err(incomplete(
                "the flow graph delivers to a capability the actor is not granted",
            ));
        }
        let mut place_by_node: Vec<Option<Place>> = vec![None; lowered.graph.nodes];
        for (place, &node) in &lowered.places {
            if let Some(slot) = place_by_node.get_mut(node) {
                *slot = Some(place.clone());
            }
        }
        let index = kernel::Index::new(&lowered.graph)
            .ok_or_else(|| incomplete("the flow graph names a node it does not have"))?;
        let prepared_graph = super::verified_bridge::PreparedGraph::new(&lowered.graph);
        let resolver = Resolver::new_with_owned_sites(inputs, &lowered, owned_sites);
        Ok(Self {
            contract,
            limits,
            lowered,
            place_by_node,
            index,
            prepared_graph,
            resolver,
            outward_inventory: None,
            plan_cache: BTreeMap::new(),
            plans: Vec::new(),
            solved_cache: BTreeMap::new(),
            unknown_cache: BTreeMap::new(),
        })
    }

    fn build_hops(&self, step_indices: &[usize]) -> Vec<WitnessHop> {
        step_indices
            .iter()
            .filter_map(|&edge_index| {
                let edge = self.lowered.graph.edges.get(edge_index)?;
                let from_place = self
                    .place_by_node
                    .get(edge.from)
                    .and_then(|p| p.clone())
                    .unwrap_or(Place::Temp(edge.from));
                let to_place = self
                    .place_by_node
                    .get(edge.to)
                    .and_then(|p| p.clone())
                    .unwrap_or(Place::Temp(edge.to));
                Some(WitnessHop {
                    edge_index,
                    from_place,
                    to_place,
                    steps: edge.steps.clone(),
                    span: span_of(&self.lowered, edge_index),
                })
            })
            .collect()
    }

    fn ensure_outward_inventory(&mut self) -> Result<(), Diagnostic> {
        if self.outward_inventory.is_none() {
            let mut inv_budget = ExpansionBudget::from_limits(self.limits);
            let inv = OutwardSinkInventory::build(&self.resolver, &self.lowered, &mut inv_budget)?;
            self.outward_inventory = Some(inv);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn narrow_payload_path(
        lowered: &Lowered,
        resolver: &Resolver,
        solved: &mut Solved,
        payload_nodes: &[NodeId],
        ty_id: usize,
        segs_prefix: &[Seg],
        segments_prefix: &mut Vec<Segment>,
        current_arrival: Arrival,
        depth: usize,
        steps_left: &mut usize,
    ) -> Result<NarrowPayload, Diagnostic> {
        use flow_lower_checked::resolve::CoreType;
        if depth > resolver.type_table.max_depth || *steps_left == 0 {
            return Ok(NarrowPayload::Ambiguous);
        }
        *steps_left -= 1;
        let Some(ty) = resolver.type_table.types.get(ty_id) else {
            return Ok(NarrowPayload::Ambiguous);
        };
        match ty {
            CoreType::Prim => Ok(NarrowPayload::Exact(
                segments_prefix.clone(),
                current_arrival,
            )),
            CoreType::Record(fields) => {
                if fields.is_empty() {
                    return Ok(NarrowPayload::Exact(
                        segments_prefix.clone(),
                        current_arrival,
                    ));
                }
                if has_whole_fact_at_prefix(solved, payload_nodes, segs_prefix) {
                    return Ok(NarrowPayload::Ambiguous);
                }
                let mut matched: Option<(String, usize, Vec<Seg>, Arrival)> = None;
                for &(fid, field_ty) in fields {
                    let Some(name) = resolver.id_to_seg_name.get(fid) else {
                        return Ok(NarrowPayload::Ambiguous);
                    };
                    let mut child_segs = Vec::with_capacity(segs_prefix.len() + 1);
                    child_segs.extend_from_slice(segs_prefix);
                    child_segs.push(Seg::Field(name.clone()));
                    let child_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                        .iter()
                        .map(|&n| (n, child_segs.clone()))
                        .collect();
                    let found = arrival(
                        lowered,
                        solved,
                        &child_probes,
                        #[cfg(feature = "release-evidence")]
                        None,
                    )?;
                    if let Some(arr) = found {
                        if matched.is_some() {
                            return Ok(NarrowPayload::Ambiguous);
                        }
                        matched = Some((name.clone(), field_ty, child_segs, arr));
                    }
                }
                let Some((name, field_ty, child_segs, arr)) = matched else {
                    return Ok(NarrowPayload::Ambiguous);
                };
                segments_prefix.push(Segment::Field(name));
                let res = Self::narrow_payload_path(
                    lowered,
                    resolver,
                    solved,
                    payload_nodes,
                    field_ty,
                    &child_segs,
                    segments_prefix,
                    arr,
                    depth + 1,
                    steps_left,
                );
                segments_prefix.pop();
                res
            }
            CoreType::Option(inner_ty) => {
                if has_whole_fact_at_prefix(solved, payload_nodes, segs_prefix) {
                    return Ok(NarrowPayload::Ambiguous);
                }
                let mut none_segs = Vec::with_capacity(segs_prefix.len() + 1);
                none_segs.extend_from_slice(segs_prefix);
                none_segs.push(Seg::Variant("none".to_owned()));
                let none_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                    .iter()
                    .map(|&n| (n, none_segs.clone()))
                    .collect();
                if arrival(
                    lowered,
                    solved,
                    &none_probes,
                    #[cfg(feature = "release-evidence")]
                    None,
                )?
                .is_some()
                {
                    return Ok(NarrowPayload::Ambiguous);
                }
                let mut some_segs = Vec::with_capacity(segs_prefix.len() + 1);
                some_segs.extend_from_slice(segs_prefix);
                some_segs.push(Seg::Variant("some".to_owned()));
                let some_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                    .iter()
                    .map(|&n| (n, some_segs.clone()))
                    .collect();
                let Some(arr) = arrival(
                    lowered,
                    solved,
                    &some_probes,
                    #[cfg(feature = "release-evidence")]
                    None,
                )?
                else {
                    return Ok(NarrowPayload::Ambiguous);
                };
                segments_prefix.push(Segment::Variant("some".to_owned()));
                let res = Self::narrow_payload_path(
                    lowered,
                    resolver,
                    solved,
                    payload_nodes,
                    *inner_ty,
                    &some_segs,
                    segments_prefix,
                    arr,
                    depth + 1,
                    steps_left,
                );
                segments_prefix.pop();
                res
            }
            CoreType::Union(variants) => {
                if variants.is_empty()
                    || has_whole_fact_at_prefix(solved, payload_nodes, segs_prefix)
                {
                    return Ok(NarrowPayload::Ambiguous);
                }
                let mut tag_segs = Vec::with_capacity(segs_prefix.len() + 1);
                tag_segs.extend_from_slice(segs_prefix);
                tag_segs.push(Seg::Variant("$union_tag".to_owned()));
                let tag_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                    .iter()
                    .map(|&n| (n, tag_segs.clone()))
                    .collect();
                if arrival(
                    lowered,
                    solved,
                    &tag_probes,
                    #[cfg(feature = "release-evidence")]
                    None,
                )?
                .is_some()
                {
                    return Ok(NarrowPayload::Ambiguous);
                }
                let mut matched: Option<(String, usize, Vec<Seg>, Arrival)> = None;
                for &(vid, payload_ty) in variants {
                    let Some(name) = resolver.id_to_seg_name.get(vid) else {
                        return Ok(NarrowPayload::Ambiguous);
                    };
                    let mut child_segs = Vec::with_capacity(segs_prefix.len() + 1);
                    child_segs.extend_from_slice(segs_prefix);
                    child_segs.push(Seg::Variant(name.clone()));
                    let child_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                        .iter()
                        .map(|&n| (n, child_segs.clone()))
                        .collect();
                    let found = arrival(
                        lowered,
                        solved,
                        &child_probes,
                        #[cfg(feature = "release-evidence")]
                        None,
                    )?;
                    if let Some(arr) = found {
                        if matched.is_some() {
                            return Ok(NarrowPayload::Ambiguous);
                        }
                        matched = Some((name.clone(), payload_ty, child_segs, arr));
                    }
                }
                let Some((name, payload_ty, child_segs, arr)) = matched else {
                    return Ok(NarrowPayload::Ambiguous);
                };
                segments_prefix.push(Segment::Variant(name));
                let res = Self::narrow_payload_path(
                    lowered,
                    resolver,
                    solved,
                    payload_nodes,
                    payload_ty,
                    &child_segs,
                    segments_prefix,
                    arr,
                    depth + 1,
                    steps_left,
                );
                segments_prefix.pop();
                res
            }
            CoreType::List(elem_ty) => {
                if has_whole_fact_at_prefix(solved, payload_nodes, segs_prefix) {
                    return Ok(NarrowPayload::ListStructure(
                        segments_prefix.clone(),
                        current_arrival,
                    ));
                }
                let mut each_segs = Vec::with_capacity(segs_prefix.len() + 1);
                each_segs.extend_from_slice(segs_prefix);
                each_segs.push(Seg::Each);
                let each_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                    .iter()
                    .map(|&n| (n, each_segs.clone()))
                    .collect();
                let Some(arr) = arrival(
                    lowered,
                    solved,
                    &each_probes,
                    #[cfg(feature = "release-evidence")]
                    None,
                )?
                else {
                    return Ok(NarrowPayload::Ambiguous);
                };
                segments_prefix.push(Segment::Each);
                let res = Self::narrow_payload_path(
                    lowered,
                    resolver,
                    solved,
                    payload_nodes,
                    *elem_ty,
                    &each_segs,
                    segments_prefix,
                    arr,
                    depth + 1,
                    steps_left,
                );
                segments_prefix.pop();
                res
            }
        }
    }

    /// Extracts the exact dependency witness chain for a specific rule (and
    /// optional `from` source node ID for grouped `allow_only` restrictions),
    /// reusing this prepared graph, resolver, outward-sink inventory, and
    /// bounded per-source propagation cache.
    pub(crate) fn explain_rule(
        &mut self,
        rule_id: &str,
        from_filter: Option<&str>,
    ) -> Result<Option<WitnessExplanation>, Diagnostic> {
        let contract = self.contract;
        if !contract.requests_analysis() {
            return Ok(None);
        }
        let effective_restrictions = contract.effective_restrictions();
        enum SelectedRule<'c> {
            Forbid(&'c Edge),
            AllowOnly(super::contract::EffectiveRestriction<'c>),
        }
        let selected = contract
            .edges()
            .iter()
            .find(|edge| edge.id == rule_id && from_filter.is_none_or(|from| edge.from == from))
            .map(SelectedRule::Forbid)
            .or_else(|| {
                effective_restrictions
                    .iter()
                    .copied()
                    .find(|restriction| {
                        restriction.id == rule_id
                            && from_filter.is_none_or(|from| restriction.from == from)
                    })
                    .map(SelectedRule::AllowOnly)
            });
        let Some(selected) = selected else {
            return Ok(None);
        };

        enum RuleProbes {
            Forbid(Vec<(NodeId, Vec<Seg>)>),
            AllowPlan(usize),
        }

        let (from_id, to_id, rule_kind, seeds, unseen, rule_probes) = match selected {
            SelectedRule::Forbid(edge) => {
                let Some(from_node) = contract.node(&edge.from) else {
                    return Err(incomplete("a rule names a node the contract does not hold"));
                };
                let Some(to_node) = contract.node(&edge.to) else {
                    return Err(incomplete("a rule names a node the contract does not hold"));
                };
                let from_target = self.resolver.resolve(&from_node.endpoint);
                let to_target = self.resolver.resolve(&to_node.endpoint);
                match (from_target, to_target) {
                    (Ok(Target::Source { seeds, unseen }), Ok(Target::Sink { probes })) => (
                        edge.from.clone(),
                        Some(edge.to.clone()),
                        "forbid",
                        seeds,
                        unseen,
                        RuleProbes::Forbid(probes),
                    ),
                    (Err(reason), _) => {
                        return Ok(Some(WitnessExplanation {
                            rule_id: edge.id.clone(),
                            from: edge.from.clone(),
                            to: Some(edge.to.clone()),
                            rule_kind: "forbid",
                            status: RuleStatus::Unresolved,
                            dependency: None,
                            sink_class: None,
                            sink_description: None,
                            sink_capability: None,
                            sink_field_path: Vec::new(),
                            sink_host_effect: None,
                            sink_exact_narrow: false,
                            hops: Vec::new(),
                            message: format!(
                                "source node {} is unresolved: {}",
                                edge.from,
                                reason.name()
                            ),
                        }));
                    }
                    (_, Err(reason)) => {
                        return Ok(Some(WitnessExplanation {
                            rule_id: edge.id.clone(),
                            from: edge.from.clone(),
                            to: Some(edge.to.clone()),
                            rule_kind: "forbid",
                            status: RuleStatus::Unresolved,
                            dependency: None,
                            sink_class: None,
                            sink_description: None,
                            sink_capability: None,
                            sink_field_path: Vec::new(),
                            sink_host_effect: None,
                            sink_exact_narrow: false,
                            hops: Vec::new(),
                            message: format!(
                                "sink node {} is unresolved: {}",
                                edge.to,
                                reason.name()
                            ),
                        }));
                    }
                    _ => {
                        return Err(incomplete(
                            "a rule's endpoints resolved against its direction",
                        ));
                    }
                }
            }
            SelectedRule::AllowOnly(restriction) => {
                let Some(from_node) = contract.node(restriction.from) else {
                    return Err(incomplete("a rule names a node the contract does not hold"));
                };
                let (seeds, unseen) = match self.resolver.resolve(&from_node.endpoint) {
                    Ok(Target::Source { seeds, unseen }) => (seeds, unseen),
                    Err(reason) => {
                        return Ok(Some(WitnessExplanation {
                            rule_id: restriction.id.to_owned(),
                            from: restriction.from.to_owned(),
                            to: None,
                            rule_kind: "allow_only",
                            status: RuleStatus::Unresolved,
                            dependency: None,
                            sink_class: None,
                            sink_description: None,
                            sink_capability: None,
                            sink_field_path: Vec::new(),
                            sink_host_effect: None,
                            sink_exact_narrow: false,
                            hops: Vec::new(),
                            message: format!(
                                "source node {} is unresolved: {}",
                                restriction.from,
                                reason.name()
                            ),
                        }));
                    }
                    Ok(Target::Sink { .. }) => {
                        return Err(incomplete(
                            "a rule's endpoints resolved against its direction",
                        ));
                    }
                };
                for sink_id in restriction.allow {
                    let Some(sink_node) = contract.node(sink_id) else {
                        return Err(incomplete(
                            "an allow_only restriction names an unknown node",
                        ));
                    };
                    match self.resolver.resolve(&sink_node.endpoint) {
                        Ok(Target::Sink { .. }) => {}
                        Err(reason) => {
                            return Ok(Some(WitnessExplanation {
                                rule_id: restriction.id.to_owned(),
                                from: restriction.from.to_owned(),
                                to: None,
                                rule_kind: "allow_only",
                                status: RuleStatus::Unresolved,
                                dependency: None,
                                sink_class: None,
                                sink_description: None,
                                sink_capability: None,
                                sink_field_path: Vec::new(),
                                sink_host_effect: None,
                                sink_exact_narrow: false,
                                hops: Vec::new(),
                                message: format!(
                                    "allowed sink node {} is unresolved: {}",
                                    sink_id,
                                    reason.name()
                                ),
                            }));
                        }
                        Ok(Target::Source { .. }) => {
                            return Err(incomplete(
                                "a rule's endpoints resolved against its direction",
                            ));
                        }
                    }
                }
                self.ensure_outward_inventory()?;
                // Fresh per-rule expansion budget (charging the exact inventory cost
                // up front) preserves strict per-rule independence and parity with
                // standalone `explain_rule`.
                let mut rule_budget = ExpansionBudget::from_limits(self.limits);
                rule_budget.charge_work(
                    self.resolver
                        .decl_index
                        .len()
                        .saturating_add(self.lowered.places.len())
                        .saturating_add(1),
                )?;
                let inv = self
                    .outward_inventory
                    .as_ref()
                    .ok_or_else(|| incomplete("missing outward sink inventory"))?;
                let selection = self.resolver.canonicalize_allow_selection(
                    contract,
                    inv,
                    restriction.allow,
                    &mut rule_budget,
                )?;
                let plan_id = if let Some(&existing) = self.plan_cache.get(&selection) {
                    existing
                } else {
                    let plan = self.resolver.build_expansion_plan(
                        &self.lowered,
                        inv,
                        &selection,
                        &mut rule_budget,
                    )?;
                    let id = self.plans.len();
                    self.plans.push(plan);
                    self.plan_cache.insert(selection, id);
                    id
                };
                (
                    restriction.from.to_owned(),
                    None,
                    "allow_only",
                    seeds,
                    unseen,
                    RuleProbes::AllowPlan(plan_id),
                )
            }
        };

        let sink_roots: Vec<NodeId> = match &rule_probes {
            RuleProbes::Forbid(probes) => {
                let mut v: Vec<NodeId> = probes.iter().map(|(n, _)| *n).collect();
                v.sort_unstable();
                v.dedup();
                v
            }
            RuleProbes::AllowPlan(plan_id) => self.plans[*plan_id].probe_roots.clone(),
        };
        let lost = self.lowered.places.get(&Place::Lost).copied();
        let mut source_roots = sink_roots.clone();
        if let Some(lost_node) = lost
            && let Err(pos) = source_roots.binary_search(&lost_node)
        {
            source_roots.insert(pos, lost_node);
        }

        // Reuse cached `(seeds, source_roots)` propagation when exact key matches.
        let source_key = (seeds.clone(), source_roots.clone());
        let mut local_source: Option<Solved> = None;
        if !self.solved_cache.contains_key(&source_key) {
            let solved = solve_with_prepared_graph(
                &self.lowered,
                &self.index,
                &self.prepared_graph,
                self.limits,
                &seeds,
                &source_roots,
            )?;
            if self.solved_cache.len() < PREPARED_SOLVED_CACHE_LIMIT {
                self.solved_cache.insert(source_key.clone(), solved);
            } else {
                local_source = Some(solved);
            }
        }

        // Reuse cached `Place::Unknown` propagation when exact `sink_roots` matches.
        let unknown_node = self
            .lowered
            .places
            .get(&Place::Unknown)
            .copied()
            .filter(|_| !sink_roots.is_empty());
        let mut local_unknown: Option<Solved> = None;
        if let Some(u_node) = unknown_node
            && !self.unknown_cache.contains_key(&sink_roots)
        {
            let solved = solve_with_prepared_graph(
                &self.lowered,
                &self.index,
                &self.prepared_graph,
                self.limits,
                &[Seed {
                    node: u_node,
                    path: Vec::new(),
                }],
                &sink_roots,
            )?;
            if self.unknown_cache.len() < PREPARED_SOLVED_CACHE_LIMIT {
                self.unknown_cache.insert(sink_roots.clone(), solved);
            } else {
                local_unknown = Some(solved);
            }
        }

        let probes_slice: &[(NodeId, Vec<Seg>)] = match &rule_probes {
            RuleProbes::Forbid(probes) => probes.as_slice(),
            RuleProbes::AllowPlan(plan_id) => self.plans[*plan_id].probes.as_slice(),
        };

        let source_solved: &mut Solved = if let Some(s) = local_source.as_mut() {
            s
        } else {
            self.solved_cache
                .get_mut(&source_key)
                .ok_or_else(|| incomplete("missing cached source propagation"))?
        };
        let mut unknown_solved: Option<&mut Solved> = if unknown_node.is_some() {
            if let Some(u) = local_unknown.as_mut() {
                Some(u)
            } else {
                self.unknown_cache.get_mut(&sink_roots)
            }
        } else {
            None
        };

        let sink_arr = arrival(
            &self.lowered,
            source_solved,
            probes_slice,
            #[cfg(feature = "release-evidence")]
            None,
        )?;
        let (verdict, claims) = if let Some(found) = sink_arr {
            (
                Verdict::Violated {
                    control: found.fact.control,
                    steps: found.edges.clone(),
                    probe: found.probe,
                },
                [Some(found), None, None],
            )
        } else if let Some(span) = unseen {
            (Verdict::Unseen(span), [None, None, None])
        } else if let Some(found) = match lost {
            Some(node) => arrival(
                &self.lowered,
                source_solved,
                &[(node, Vec::new())],
                #[cfg(feature = "release-evidence")]
                None,
            )?,
            None => None,
        } {
            (
                Verdict::Lost(found.edges.clone()),
                [None, Some(found), None],
            )
        } else if let Some(found) = match unknown_solved.as_deref_mut() {
            Some(u) => arrival(
                &self.lowered,
                u,
                probes_slice,
                #[cfg(feature = "release-evidence")]
                None,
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

        // FG-05: recheck the rule decision through the verified bridge.
        let ask = RuleAsk {
            probes: probes_slice,
            unseen: unseen.is_some(),
            sink: claims[0].as_ref(),
            lost: claims[1].as_ref(),
            unknown: claims[2].as_ref(),
        };
        let checked = super::verified_bridge::decide_rules(
            &source_solved.verified,
            unknown_solved.as_deref().map(|u| &u.verified),
            lost,
            &[ask],
        )
        .ok_or_else(|| incomplete("the rule decision did not check"))?;
        if checked.len() != 1 || !verdict.agrees(checked[0]) {
            return Err(incomplete("the rule decision did not check"));
        }

        match verdict {
            Verdict::Passed => Ok(Some(WitnessExplanation {
                rule_id: rule_id.to_owned(),
                from: from_id,
                to: to_id,
                rule_kind,
                status: RuleStatus::Passed,
                dependency: None,
                sink_class: None,
                sink_description: None,
                sink_capability: None,
                sink_field_path: Vec::new(),
                sink_host_effect: None,
                sink_exact_narrow: false,
                hops: Vec::new(),
                message: format!("flow contract rule {rule_id} passed"),
            })),
            Verdict::Violated {
                control,
                steps,
                probe,
            } => {
                let mut dependency = if control {
                    DependencyKind::Control
                } else {
                    DependencyKind::Value
                };
                let mut final_steps = steps;
                let target_node = probes_slice.get(probe).map(|(node, _)| *node);
                let target_place = target_node
                    .and_then(|n| self.place_by_node.get(n).and_then(|p| p.as_ref()))
                    .cloned();

                let mut sink_capability = None;
                let mut sink_field_path = Vec::new();
                let mut sink_host_effect = None;
                let mut sink_description = None;
                let mut sink_class = WitnessSinkClass::Payload;
                let mut sink_exact_narrow = false;

                if let (RuleProbes::AllowPlan(plan_id), Some(inv)) =
                    (&rule_probes, self.outward_inventory.as_ref())
                {
                    if let Some(origin) = self.plans[*plan_id].origins.get(probe).cloned() {
                        match &origin {
                            ProbeOrigin::HostEffect(effect) => {
                                sink_class = WitnessSinkClass::DirectEffect;
                                sink_host_effect = Some(*effect);
                                sink_description = Some(inv.describe_origin(&origin));
                                sink_exact_narrow =
                                    !matches!(target_place, Some(Place::DirectEffect(_)));
                            }
                            ProbeOrigin::CapOccurrence(cap_idx) => {
                                sink_class = WitnessSinkClass::CapabilityOccurrence;
                                sink_capability = Some(inv.caps[*cap_idx].name.clone());
                                sink_description = Some(inv.describe_origin(&origin));
                                sink_exact_narrow = true;
                            }
                            ProbeOrigin::CapField(cap_idx, path) => {
                                let cap = &inv.caps[*cap_idx];
                                sink_capability = Some(cap.name.clone());
                                if matches!(target_place, Some(Place::RequestListStructure { .. }))
                                {
                                    sink_class = WitnessSinkClass::ListStructure;
                                    sink_field_path = path.clone();
                                    sink_description = Some(inv.describe_origin(&origin));
                                    sink_exact_narrow = false;
                                } else {
                                    let encoded = self.resolver.encode_path(path);
                                    let sub_ty = match flow_lower_checked::resolve::walk_type_path(
                                        &self.resolver.type_table,
                                        cap.input_ty,
                                        &encoded,
                                    ) {
                                        flow_lower_checked::resolve::WalkResult::Ok(ty_id) => {
                                            Some(ty_id)
                                        }
                                        flow_lower_checked::resolve::WalkResult::Err(_) => None,
                                    };
                                    let payload_nodes: Vec<NodeId> = cap
                                        .payload_nodes
                                        .iter()
                                        .copied()
                                        .filter(|&n| {
                                            source_solved.slice.get(n).copied().unwrap_or(false)
                                        })
                                        .collect();
                                    let initial_arr = claims[0].clone();
                                    if let (Some(ty_id), Some(arr)) = (sub_ty, initial_arr)
                                        && !payload_nodes.is_empty()
                                    {
                                        let segs_prefix = segments_to_segs(path);
                                        let mut prefix_buf = path.clone();
                                        let mut steps_left = self.limits.solve_steps.min(1024);
                                        match Self::narrow_payload_path(
                                            &self.lowered,
                                            &self.resolver,
                                            source_solved,
                                            &payload_nodes,
                                            ty_id,
                                            &segs_prefix,
                                            &mut prefix_buf,
                                            arr,
                                            0,
                                            &mut steps_left,
                                        )? {
                                            NarrowPayload::Exact(narrow_path, narrow_arr) => {
                                                dependency = if narrow_arr.fact.control {
                                                    DependencyKind::Control
                                                } else {
                                                    DependencyKind::Value
                                                };
                                                final_steps = narrow_arr.edges;
                                                sink_class = WitnessSinkClass::Payload;
                                                sink_field_path = narrow_path.clone();
                                                sink_description =
                                                    Some(describe(&Endpoint::CapabilityArgument {
                                                        capability: cap.name.clone(),
                                                        field_path: narrow_path,
                                                    }));
                                                sink_exact_narrow = true;
                                            }
                                            NarrowPayload::ListStructure(list_path, list_arr) => {
                                                dependency = if list_arr.fact.control {
                                                    DependencyKind::Control
                                                } else {
                                                    DependencyKind::Value
                                                };
                                                final_steps = list_arr.edges;
                                                sink_class = WitnessSinkClass::ListStructure;
                                                sink_field_path = list_path.clone();
                                                sink_description =
                                                    Some(describe(&Endpoint::CapabilityArgument {
                                                        capability: cap.name.clone(),
                                                        field_path: list_path,
                                                    }));
                                                sink_exact_narrow = false;
                                            }
                                            NarrowPayload::Ambiguous => {
                                                sink_class = WitnessSinkClass::Payload;
                                                sink_field_path = path.clone();
                                                sink_description =
                                                    Some(inv.describe_origin(&origin));
                                                sink_exact_narrow = false;
                                            }
                                        }
                                    } else {
                                        sink_class = WitnessSinkClass::Payload;
                                        sink_field_path = path.clone();
                                        sink_description = Some(inv.describe_origin(&origin));
                                        sink_exact_narrow = true;
                                    }
                                }
                            }
                            ProbeOrigin::WholeCap(cap_idx) => {
                                let cap = &inv.caps[*cap_idx];
                                sink_capability = Some(cap.name.clone());
                                let payload_nodes: Vec<NodeId> = cap
                                    .payload_nodes
                                    .iter()
                                    .copied()
                                    .filter(|&n| {
                                        source_solved.slice.get(n).copied().unwrap_or(false)
                                    })
                                    .collect();
                                let occ_nodes: Vec<NodeId> = cap
                                    .occurrence_nodes
                                    .iter()
                                    .copied()
                                    .filter(|&n| {
                                        source_solved.slice.get(n).copied().unwrap_or(false)
                                    })
                                    .collect();

                                let (selected_payload, selected_occ) =
                                    if matches!(target_place, Some(Place::Request { .. })) {
                                        // Capability had NO existing allowance in `allow_only`:
                                        // separate `RequestPayload` from `RequestOccurrence`
                                        // so occurrence-only violations NEVER collapse into
                                        // whole-argument `field_path: []`.
                                        let payload_probes: Vec<(NodeId, Vec<Seg>)> = payload_nodes
                                            .iter()
                                            .map(|&n| (n, Vec::new()))
                                            .collect();
                                        let occ_probes: Vec<(NodeId, Vec<Seg>)> =
                                            occ_nodes.iter().map(|&n| (n, Vec::new())).collect();
                                        let pay_arr = if payload_probes.is_empty() {
                                            None
                                        } else {
                                            arrival(
                                                &self.lowered,
                                                source_solved,
                                                &payload_probes,
                                                #[cfg(feature = "release-evidence")]
                                                None,
                                            )?
                                        };
                                        let occ_arr = if occ_probes.is_empty() {
                                            None
                                        } else {
                                            arrival(
                                                &self.lowered,
                                                source_solved,
                                                &occ_probes,
                                                #[cfg(feature = "release-evidence")]
                                                None,
                                            )?
                                        };
                                        (pay_arr, occ_arr)
                                    } else {
                                        // `Place::RequestPayload` already targeted directly
                                        // (e.g. occurrence was already allowed, fields empty).
                                        (claims[0].clone(), None)
                                    };

                                match (selected_payload, selected_occ) {
                                    (None, Some(occ)) => {
                                        dependency = if occ.fact.control {
                                            DependencyKind::Control
                                        } else {
                                            DependencyKind::Value
                                        };
                                        final_steps = occ.edges;
                                        sink_class = WitnessSinkClass::CapabilityOccurrence;
                                        sink_field_path = Vec::new();
                                        sink_description =
                                            Some(describe(&Endpoint::CapabilityOccurrence {
                                                capability: cap.name.clone(),
                                            }));
                                        sink_exact_narrow = true;
                                    }
                                    (Some(pay), Some(occ))
                                        if pay.fact.control || !occ.fact.control =>
                                    {
                                        // Occurrence has equal or higher priority than payload:
                                        // report exact `capability_occurrence` first without
                                        // over-broadening payload fields.
                                        dependency = if occ.fact.control {
                                            DependencyKind::Control
                                        } else {
                                            DependencyKind::Value
                                        };
                                        final_steps = occ.edges;
                                        sink_class = WitnessSinkClass::CapabilityOccurrence;
                                        sink_field_path = Vec::new();
                                        sink_description =
                                            Some(describe(&Endpoint::CapabilityOccurrence {
                                                capability: cap.name.clone(),
                                            }));
                                        sink_exact_narrow = true;
                                    }
                                    (Some(pay), _) => {
                                        let mut prefix_buf = Vec::new();
                                        let mut steps_left = self.limits.solve_steps.min(1024);
                                        match Self::narrow_payload_path(
                                            &self.lowered,
                                            &self.resolver,
                                            source_solved,
                                            &payload_nodes,
                                            cap.input_ty,
                                            &[],
                                            &mut prefix_buf,
                                            pay.clone(),
                                            0,
                                            &mut steps_left,
                                        )? {
                                            NarrowPayload::Exact(narrow_path, narrow_arr) => {
                                                dependency = if narrow_arr.fact.control {
                                                    DependencyKind::Control
                                                } else {
                                                    DependencyKind::Value
                                                };
                                                final_steps = narrow_arr.edges;
                                                sink_class = WitnessSinkClass::Payload;
                                                sink_field_path = narrow_path.clone();
                                                sink_description =
                                                    Some(describe(&Endpoint::CapabilityArgument {
                                                        capability: cap.name.clone(),
                                                        field_path: narrow_path,
                                                    }));
                                                sink_exact_narrow = true;
                                            }
                                            NarrowPayload::ListStructure(list_path, list_arr) => {
                                                dependency = if list_arr.fact.control {
                                                    DependencyKind::Control
                                                } else {
                                                    DependencyKind::Value
                                                };
                                                final_steps = list_arr.edges;
                                                sink_class = WitnessSinkClass::ListStructure;
                                                sink_field_path = list_path.clone();
                                                sink_description =
                                                    Some(describe(&Endpoint::CapabilityArgument {
                                                        capability: cap.name.clone(),
                                                        field_path: list_path,
                                                    }));
                                                sink_exact_narrow = false;
                                            }
                                            NarrowPayload::Ambiguous => {
                                                dependency = if pay.fact.control {
                                                    DependencyKind::Control
                                                } else {
                                                    DependencyKind::Value
                                                };
                                                final_steps = pay.edges;
                                                sink_class = WitnessSinkClass::Payload;
                                                sink_field_path = Vec::new();
                                                sink_description =
                                                    Some(describe(&Endpoint::CapabilityArgument {
                                                        capability: cap.name.clone(),
                                                        field_path: Vec::new(),
                                                    }));
                                                sink_exact_narrow = false;
                                            }
                                        }
                                    }
                                    (None, None) => {
                                        sink_class = WitnessSinkClass::Payload;
                                        sink_field_path = Vec::new();
                                        sink_description = Some(inv.describe_origin(&origin));
                                        sink_exact_narrow = false;
                                    }
                                }
                            }
                        }
                    }
                } else if let Some(to_node) = to_id.as_deref().and_then(|id| contract.node(id)) {
                    sink_description = Some(describe(&to_node.endpoint));
                    match &to_node.endpoint {
                        Endpoint::CapabilityArgument {
                            capability,
                            field_path,
                        } => {
                            sink_capability = Some(capability.clone());
                            sink_field_path = field_path.clone();
                            sink_class = match target_place {
                                Some(Place::RequestOccurrence { .. }) => {
                                    WitnessSinkClass::CapabilityOccurrence
                                }
                                Some(Place::RequestListStructure { .. }) => {
                                    WitnessSinkClass::ListStructure
                                }
                                _ => WitnessSinkClass::Payload,
                            };
                            sink_exact_narrow = sink_class != WitnessSinkClass::ListStructure;
                        }
                        Endpoint::CapabilityOccurrence { capability } => {
                            sink_capability = Some(capability.clone());
                            sink_class = WitnessSinkClass::CapabilityOccurrence;
                            sink_exact_narrow = true;
                        }
                        Endpoint::HostEffect { effect } => {
                            sink_host_effect = Some(*effect);
                            sink_class = WitnessSinkClass::DirectEffect;
                            sink_exact_narrow =
                                !matches!(target_place, Some(Place::DirectEffect(_)));
                        }
                        _ => {}
                    }
                }

                let hops = self.build_hops(&final_steps);
                let from_desc = contract
                    .node(&from_id)
                    .map(|n| describe(&n.endpoint))
                    .unwrap_or_else(|| from_id.clone());
                let sink_label = sink_description
                    .clone()
                    .unwrap_or_else(|| to_id.clone().unwrap_or_else(|| "outward sink".to_owned()));
                let message = format!(
                    "flow contract rule {rule_id} is violated: {from_id} ({from_desc}) reaches {sink_label} through a {} dependency",
                    dependency.name()
                );

                Ok(Some(WitnessExplanation {
                    rule_id: rule_id.to_owned(),
                    from: from_id,
                    to: to_id,
                    rule_kind,
                    status: RuleStatus::Violated,
                    dependency: Some(dependency),
                    sink_class: Some(sink_class),
                    sink_description,
                    sink_capability,
                    sink_field_path,
                    sink_host_effect,
                    sink_exact_narrow,
                    hops,
                    message,
                }))
            }
            Verdict::Unseen(_) => Ok(Some(WitnessExplanation {
                rule_id: rule_id.to_owned(),
                from: from_id,
                to: to_id,
                rule_kind,
                status: RuleStatus::Unsupported,
                dependency: None,
                sink_class: None,
                sink_description: None,
                sink_capability: None,
                sink_field_path: Vec::new(),
                sink_host_effect: None,
                sink_exact_narrow: false,
                hops: Vec::new(),
                message: format!(
                    "flow contract rule {rule_id} cannot be checked: input site element was not found in rendered views"
                ),
            })),
            Verdict::Lost(steps) => Ok(Some(WitnessExplanation {
                rule_id: rule_id.to_owned(),
                from: from_id,
                to: to_id,
                rule_kind,
                status: RuleStatus::Unsupported,
                dependency: None,
                sink_class: None,
                sink_description: None,
                sink_capability: None,
                sink_field_path: Vec::new(),
                sink_host_effect: None,
                sink_exact_narrow: false,
                hops: self.build_hops(&steps),
                message: format!(
                    "flow contract rule {rule_id} cannot be checked: source is written where the analysis does not follow it"
                ),
            })),
            Verdict::Untraced(steps) => Ok(Some(WitnessExplanation {
                rule_id: rule_id.to_owned(),
                from: from_id,
                to: to_id,
                rule_kind,
                status: RuleStatus::Unsupported,
                dependency: None,
                sink_class: None,
                sink_description: None,
                sink_capability: None,
                sink_field_path: Vec::new(),
                sink_host_effect: None,
                sink_exact_narrow: false,
                hops: self.build_hops(&steps),
                message: format!(
                    "flow contract rule {rule_id} cannot be checked: sink receives a value the analysis cannot trace to its origin"
                ),
            })),
        }
    }
}

/// Extracts the exact dependency witness chain for a specific rule (and optional
/// `from` source node ID for grouped `allow_only` restrictions) using the exact
/// same [`PreparedFlowAnalysis`] lowering, resolution, expansion, refinement,
/// and verified decision kernel as batch IDE witness generation.
pub(crate) fn explain_rule(
    inputs: &Inputs<'_>,
    limits: Limits,
    rule_id: &str,
    from_filter: Option<&str>,
) -> Result<Option<WitnessExplanation>, Diagnostic> {
    if !inputs.contract.requests_analysis() {
        return Ok(None);
    }
    if !has_matching_rule(inputs.contract, rule_id, from_filter) {
        return Ok(None);
    }
    let mut prepared = PreparedFlowAnalysis::prepare(inputs.contract, inputs, limits)?;
    prepared.explain_rule(rule_id, from_filter)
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
            list_projection_overflow: false,
            list_projections: BTreeMap::new(),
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
                probe_roots: None,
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
                steps: vec![0],
                probe: 0,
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
                    probe_roots: None,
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
                steps: vec![0],
                probe: 0,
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
                probe_roots: None,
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
        let mut resolver = Resolver::new(&inputs, &lowered);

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

    #[test]
    fn resolver_interns_real_schema_graph_and_delegates_encoded_paths_to_fl03() {
        use flow_lower_checked::{
            model::Segment as CheckedSegment,
            resolve::{
                CoreType, LifecyclePort as CheckedPort, OPTION_SOME_VARIANT, SinkEndpoint,
                SinkResolution, SourceEndpoint, SourceResolution, WalkError, WalkResult,
                resolve_sink_endpoint, resolve_source_endpoint, walk_type_path,
            },
        };

        let source = r#"
app "RealSchemaFL03" {
  layout workspace;
  record Contact { email: text; }
  union Status { Active(text); Idle; }
  record Customer {
    name: text;
    contact: option<Contact>;
    tags: list<text>;
    status: Status;
  }
  record QueryReq {
    filter: option<text>;
    ids: list<text>;
  }
  capability load_customer query(QueryReq) -> Customer;
  capability save_customer mutation(Customer) -> Status;
  actor editor {
    uses load_customer, save_customer;
    state saved: text = "";
    resource cust: Customer = load_customer(QueryReq { filter: null, ids: [] });
    derive blank: Customer = Customer {
      name: "",
      contact: null,
      tags: [],
      status: Status::Idle()
    };
    action persist() {
      let _s = await save_customer(value_or(cust.data, blank));
      set saved = "ok";
    }
    view {
      <button on:click={persist()}>Save</button>
      <span>{saved}</span>
    }
  }
}
"#;
        let policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "Contact": { "email": "text" },
    "Customer": {
      "name": "text",
      "contact": { "option": { "record": "Contact" } },
      "tags": { "list": "text" },
      "status": { "record": "Status" }
    },
    "QueryReq": {
      "filter": { "option": "text" },
      "ids": { "list": "text" }
    }
  },
  "unions": {
    "Status": { "Active": "text", "Idle": null }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "load_customer": {
      "kind": "query",
      "input": { "record": "QueryReq" },
      "output": { "record": "Customer" },
      "binding": "api_load"
    },
    "save_customer": {
      "kind": "mutation",
      "input": { "record": "Customer" },
      "output": { "record": "Status" },
      "binding": "api_save"
    }
  },
  "providers": {
    "api_load": { "transport": "json", "path": "/api/load" },
    "api_save": { "transport": "json", "path": "/api/save" }
  },
  "actors": {
    "editor": { "reads": [], "uses": ["load_customer", "save_customer"] }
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
        let mut resolver = Resolver::new(&inputs, &lowered);

        // 1. Real TypeTable contains non-zero Record, List, Option, and Union nodes.
        assert!(resolver.type_table.types.len() > 1);
        assert!(
            resolver
                .type_table
                .types
                .iter()
                .any(|t| matches!(t, CoreType::Record(_)))
        );
        assert!(
            resolver
                .type_table
                .types
                .iter()
                .any(|t| matches!(t, CoreType::List(_)))
        );
        assert!(
            resolver
                .type_table
                .types
                .iter()
                .any(|t| matches!(t, CoreType::Option(_)))
        );
        assert!(
            resolver
                .type_table
                .types
                .iter()
                .any(|t| matches!(t, CoreType::Union(_)))
        );

        // Bijective segment name interner with OPTION_SOME_VARIANT == 1 reserved for "some".
        assert_eq!(
            resolver.seg_name_to_id.get("some"),
            Some(&OPTION_SOME_VARIANT)
        );
        assert_eq!(resolver.id_to_seg_name[OPTION_SOME_VARIANT], "some");
        for (name, &id) in &resolver.seg_name_to_id {
            assert_eq!(&resolver.id_to_seg_name[id], name);
        }

        // Every PortEntry and RequestEntry for structured operations carries a real non-zero root_ty.
        let load_cap_id = resolver.cap_ids["load_customer"];
        let save_cap_id = resolver.cap_ids["save_customer"];
        let load_result_entry = *resolver
            .place_table
            .ports
            .iter()
            .find(|p| p.cap_id == load_cap_id && p.port == CheckedPort::Result)
            .expect("load_customer result port");
        assert_ne!(load_result_entry.root_ty, 0);
        assert!(matches!(
            resolver.type_table.types[load_result_entry.root_ty],
            CoreType::Record(_)
        ));
        let save_result_entry = resolver
            .place_table
            .ports
            .iter()
            .find(|p| p.cap_id == save_cap_id && p.port == CheckedPort::Result)
            .expect("save_customer result port");
        assert_ne!(save_result_entry.root_ty, 0);
        assert!(matches!(
            resolver.type_table.types[save_result_entry.root_ty],
            CoreType::Union(_)
        ));
        let load_req_entry = resolver
            .place_table
            .requests
            .iter()
            .find(|r| r.cap_id == load_cap_id)
            .expect("load_customer request");
        assert_ne!(load_req_entry.root_ty, 0);
        assert!(matches!(
            resolver.type_table.types[load_req_entry.root_ty],
            CoreType::Record(_)
        ));
        let save_req_entry = resolver
            .place_table
            .requests
            .iter()
            .find(|r| r.cap_id == save_cap_id)
            .expect("save_customer request");
        assert_ne!(save_req_entry.root_ty, 0);
        assert!(matches!(
            resolver.type_table.types[save_req_entry.root_ty],
            CoreType::Record(_)
        ));

        // 2. Direct FL-03 resolution receives real encoded non-empty paths and decodes them directly.
        let email_segments = vec![
            Segment::Field("contact".into()),
            Segment::Variant("some".into()),
            Segment::Field("email".into()),
        ];
        let encoded_email = resolver.encode_path(&email_segments);
        assert_eq!(encoded_email.len(), 3);
        assert_eq!(
            encoded_email[1],
            CheckedSegment::Variant(OPTION_SOME_VARIANT)
        );
        let SourceResolution::Resolved(checked_seeds) = resolve_source_endpoint(
            &resolver.place_table,
            &resolver.type_table,
            &SourceEndpoint::CapabilityResult {
                cap_id: load_cap_id,
                port: CheckedPort::Result,
                path: encoded_email.clone(),
            },
        ) else {
            panic!("FL-03 resolve_source_endpoint must resolve real encoded email path");
        };
        assert_eq!(checked_seeds.len(), 1);
        assert_eq!(checked_seeds[0].path, encoded_email);
        assert_eq!(
            resolver.decode_path(&checked_seeds[0].path),
            vec![
                Seg::Field("contact".into()),
                Seg::Variant("some".into()),
                Seg::Field("email".into()),
            ]
        );

        let Ok(Target::Source {
            seeds: resolved_email,
            unseen: None,
        }) = resolver.resolve(&Endpoint::CapabilityResult {
            capability: "load_customer".into(),
            port: None,
            field_path: email_segments,
        })
        else {
            panic!("Resolver::resolve must resolve Customer.contact.some.email");
        };
        assert_eq!(resolved_email.len(), 1);
        assert_eq!(
            resolved_email[0].path,
            vec![
                Seg::Field("contact".into()),
                Seg::Variant("some".into()),
                Seg::Field("email".into()),
            ]
        );

        let sink_segments = vec![
            Segment::Field("status".into()),
            Segment::Variant("Active".into()),
        ];
        let encoded_sink = resolver.encode_path(&sink_segments);
        let SinkResolution::Resolved(checked_probes) = resolve_sink_endpoint(
            &resolver.place_table,
            &resolver.type_table,
            &SinkEndpoint::CapabilityArgument {
                cap_id: save_cap_id,
                path: encoded_sink.clone(),
            },
        ) else {
            panic!("FL-03 resolve_sink_endpoint must resolve real encoded union path");
        };
        assert_eq!(checked_probes.len(), 1);
        assert_eq!(checked_probes[0].path, encoded_sink);
        assert_eq!(
            resolver.decode_path(&checked_probes[0].path),
            vec![Seg::Field("status".into()), Seg::Variant("Active".into())]
        );

        let Ok(Target::Sink {
            probes: resolved_sink,
        }) = resolver.resolve(&Endpoint::CapabilityArgument {
            capability: "save_customer".into(),
            field_path: sink_segments,
        })
        else {
            panic!("Resolver::resolve must resolve save_customer status.Active");
        };
        assert_eq!(resolved_sink.len(), 1);
        assert_eq!(
            resolved_sink[0].1,
            vec![Seg::Field("status".into()), Seg::Variant("Active".into())]
        );

        // Unit union variant (`Idle`) resolves to the Prim null node.
        let Ok(Target::Source {
            seeds: idle_seeds, ..
        }) = resolver.resolve(&Endpoint::CapabilityResult {
            capability: "save_customer".into(),
            port: None,
            field_path: vec![Segment::Variant("Idle".into())],
        })
        else {
            panic!("unit union variant Idle must resolve");
        };
        assert_eq!(idle_seeds[0].path, vec![Seg::Variant("Idle".into())]);

        // List `Each` traversal on sink argument resolves via real TypeTable.
        let Ok(Target::Sink {
            probes: list_probes,
        }) = resolver.resolve(&Endpoint::CapabilityArgument {
            capability: "load_customer".into(),
            field_path: vec![Segment::Field("ids".into()), Segment::Each],
        })
        else {
            panic!("QueryReq.ids.each must resolve");
        };
        assert_eq!(list_probes[0].1, vec![Seg::Field("ids".into()), Seg::Each]);

        // 3. Invalid paths are rejected by the real TypeTable walk_type_path with exact UnresolvedReason codes.
        let bad_field = resolver.encode_path(&[Segment::Field("missing".into())]);
        assert_eq!(
            walk_type_path(&resolver.type_table, load_result_entry.root_ty, &bad_field),
            WalkResult::Err(WalkError::UnknownField)
        );
        let bad_variant = resolver.encode_path(&[
            Segment::Field("contact".into()),
            Segment::Variant("none".into()),
        ]);
        assert_eq!(
            walk_type_path(
                &resolver.type_table,
                load_result_entry.root_ty,
                &bad_variant
            ),
            WalkResult::Err(WalkError::UnknownVariant)
        );
        let not_a_list = resolver.encode_path(&[Segment::Field("name".into()), Segment::Each]);
        assert_eq!(
            walk_type_path(&resolver.type_table, load_result_entry.root_ty, &not_a_list),
            WalkResult::Err(WalkError::NotAList)
        );

        let invalid_cases = [
            (
                vec![Segment::Field("missing".into())],
                UnresolvedReason::UnknownField,
            ),
            (
                vec![
                    Segment::Field("contact".into()),
                    Segment::Variant("none".into()),
                ],
                UnresolvedReason::UnknownVariant,
            ),
            (
                vec![Segment::Field("name".into()), Segment::Each],
                UnresolvedReason::NotAList,
            ),
            (
                vec![
                    Segment::Field("name".into()),
                    Segment::Field("first".into()),
                ],
                UnresolvedReason::PathNotTraversable,
            ),
            (
                vec![
                    Segment::Field("status".into()),
                    Segment::Variant("Missing".into()),
                ],
                UnresolvedReason::UnknownVariant,
            ),
            (
                vec![Segment::Field("tags".into()), Segment::Field("item".into())],
                UnresolvedReason::UnknownField,
            ),
            (
                vec![
                    Segment::Field("contact".into()),
                    Segment::Field("email".into()),
                ],
                UnresolvedReason::UnknownField,
            ),
            (
                vec![
                    Segment::Field("status".into()),
                    Segment::Field("Active".into()),
                ],
                UnresolvedReason::UnknownField,
            ),
            (
                vec![Segment::Variant("Active".into())],
                UnresolvedReason::UnknownVariant,
            ),
        ];
        for (bad_path, expected) in invalid_cases {
            let err = resolver
                .resolve(&Endpoint::CapabilityResult {
                    capability: "load_customer".into(),
                    port: None,
                    field_path: bad_path.clone(),
                })
                .err()
                .unwrap_or_else(|| panic!("expected {expected:?} for {bad_path:?}"));
            assert_eq!(err, expected, "wrong UnresolvedReason for {bad_path:?}");
        }
    }

    fn with_resolver<R>(
        source: &str,
        policy: &crate::check::Policy,
        f: impl FnOnce(&mut Resolver) -> R,
    ) -> R {
        let mut program = crate::parser::parse(source).expect("parse program");
        let sites = crate::flow_contract::sites::collect(&mut program).expect("collect sites");
        let checked = crate::check::check_profile(
            &program,
            policy,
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
            policy,
            bindings: &checked.deployment.operations,
            schemas: &checked.schemas,
            sites: &sites,
            reader: &reader,
            asset_files: false,
            #[cfg(feature = "release-evidence")]
            capture: None,
        };
        let lowered = super::lower::lower(&inputs, Limits::default().graph_edges);
        let mut resolver = Resolver::new(&inputs, &lowered);
        f(&mut resolver)
    }

    #[test]
    fn resolver_walks_recursive_and_mutually_recursive_schemas_directly() {
        use flow_lower_checked::resolve::{CoreType, WalkError, WalkResult, walk_type_path};

        // Construct admitted recursive schemas directly (direct recursion, mutual recursion,
        // recursive union) to exercise `SchemaInterner`, `Resolver::new`, `walk_type_path`,
        // `resolve_source_endpoint`, and `resolve_sink_endpoint` over a cyclic `TypeTable`.
        let source = r#"
app "RecursiveSchemaFL03" {
  layout workspace;
  record TreeNode { label: text; }
  record Alpha { tag: text; }
  union Expr { Leaf(text); }
  capability load_tree query(TreeNode) -> TreeNode;
  capability load_alpha query(Alpha) -> Alpha;
  capability eval_expr mutation(Expr) -> Expr;
  actor worker {
    uses load_tree, load_alpha, eval_expr;
    state out: text = "";
    view { <span>{out}</span> }
  }
}
"#;
        let mut program = crate::parser::parse(source).expect("parse program");
        let sites = crate::flow_contract::sites::collect(&mut program).expect("collect sites");
        let base_policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": { "TreeNode": { "label": "text" }, "Alpha": { "tag": "text" } },
  "unions": { "Expr": { "Leaf": "text" } },
  "data": {},
  "capabilities": {},
  "operations": {
    "load_tree": {
      "kind": "query",
      "input": { "record": "TreeNode" },
      "output": { "record": "TreeNode" },
      "binding": "api_tree"
    },
    "load_alpha": {
      "kind": "query",
      "input": { "record": "Alpha" },
      "output": { "record": "Alpha" },
      "binding": "api_alpha"
    },
    "eval_expr": {
      "kind": "mutation",
      "input": { "record": "Expr" },
      "output": { "record": "Expr" },
      "binding": "api_expr"
    }
  },
  "providers": {
    "api_tree": { "transport": "json", "path": "/api/tree" },
    "api_alpha": { "transport": "json", "path": "/api/alpha" },
    "api_expr": { "transport": "json", "path": "/api/expr" }
  },
  "actors": {
    "worker": { "reads": [], "uses": ["load_tree", "load_alpha", "eval_expr"] }
  }
}"#,
        )
        .expect("parse base policy");
        let checked = crate::check::check_profile(
            &program,
            &base_policy,
            crate::backends::web::profile::Profile::Uix1,
        )
        .expect("check base program");
        let recursive_policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "TreeNode": {
      "label": "text",
      "next": { "option": { "record": "TreeNode" } },
      "children": { "list": { "record": "TreeNode" } }
    },
    "Alpha": {
      "tag": "text",
      "beta": { "option": { "record": "Beta" } }
    },
    "Beta": {
      "alphas": { "list": { "record": "Alpha" } }
    },
    "PairNode": {
      "left": { "record": "Expr" },
      "right": { "record": "Expr" }
    }
  },
  "unions": {
    "Expr": { "Leaf": "text", "Pair": { "record": "PairNode" } }
  },
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {}
}"#,
        )
        .expect("parse recursive policy");
        let schemas = recursive_policy.records.clone();
        let mut rec_program = checked.program.clone();
        rec_program.unions.clear();
        let reader = |_b: &crate::providers::Binding, _k: crate::ast::OperationKind| {
            super::lower::DocumentUse {
                links: false,
                images: false,
            }
        };
        let contract = Contract::empty();
        let inputs = Inputs {
            contract: &contract,
            source: &rec_program,
            ir: &checked.ir,
            policy: &recursive_policy,
            bindings: &checked.deployment.operations,
            schemas: &schemas,
            sites: &sites,
            reader: &reader,
            asset_files: false,
            #[cfg(feature = "release-evidence")]
            capture: None,
        };
        let lowered = Lowered {
            graph: Graph {
                nodes: 12,
                edges: Vec::new(),
            },
            places: BTreeMap::from([
                (
                    Place::Port {
                        actor: "worker_a".into(),
                        capability: "load_tree".into(),
                        port: LifecyclePort::Result,
                    },
                    1,
                ),
                (
                    Place::Port {
                        actor: "worker_b".into(),
                        capability: "load_tree".into(),
                        port: LifecyclePort::Result,
                    },
                    2,
                ),
                (
                    Place::Request {
                        actor: "worker_a".into(),
                        capability: "load_tree".into(),
                    },
                    3,
                ),
                (
                    Place::Port {
                        actor: "worker_a".into(),
                        capability: "load_alpha".into(),
                        port: LifecyclePort::Result,
                    },
                    4,
                ),
                (
                    Place::Request {
                        actor: "worker_a".into(),
                        capability: "eval_expr".into(),
                    },
                    5,
                ),
            ]),
            spans: vec![Span::default()],
            ungranted: BTreeSet::new(),
            instantiated: BTreeSet::new(),
            unplaced_generic: false,
            overflow: false,
            list_projection_overflow: false,
            list_projections: BTreeMap::new(),
        };
        let mut resolver = Resolver::new(&inputs, &lowered);

        // TypeTable enforces the declared path depth limit and well-formedness.
        assert_eq!(
            resolver.type_table.max_depth,
            crate::limits::flow_contract_path()
        );
        let ty_len = resolver.type_table.types.len();
        for ty in &resolver.type_table.types {
            match ty {
                CoreType::Prim => {}
                CoreType::Record(fields) => {
                    let mut seen = BTreeSet::new();
                    for &(fid, target) in fields {
                        assert!(seen.insert(fid), "duplicate field key {fid}");
                        assert!(target < ty_len, "out-of-bounds field target {target}");
                    }
                }
                CoreType::List(elem) => assert!(*elem < ty_len),
                CoreType::Option(inner) => assert!(*inner < ty_len),
                CoreType::Union(variants) => {
                    let mut seen = BTreeSet::new();
                    for &(vid, target) in variants {
                        assert!(seen.insert(vid), "duplicate variant key {vid}");
                        assert!(target < ty_len, "out-of-bounds variant target {target}");
                    }
                }
            }
        }

        // Direct self-recursion via Option and List traverses directly over the single shared TypeTable
        // across BOTH actors (`worker_a` and `worker_b`) without synthetic unrolling or PlaceTable cloning.
        let deep_tree_path = vec![
            Segment::Field("next".into()),
            Segment::Variant("some".into()),
            Segment::Field("children".into()),
            Segment::Each,
            Segment::Field("next".into()),
            Segment::Variant("some".into()),
            Segment::Field("label".into()),
        ];
        let Ok(Target::Source {
            seeds,
            unseen: None,
        }) = resolver.resolve(&Endpoint::CapabilityResult {
            capability: "load_tree".into(),
            port: None,
            field_path: deep_tree_path.clone(),
        })
        else {
            panic!("direct recursive source path must resolve");
        };
        assert_eq!(seeds.len(), 2);
        assert_eq!(seeds[0].node, 1);
        assert_eq!(seeds[1].node, 2);
        assert_eq!(seeds[0].path.len(), deep_tree_path.len());

        let Ok(Target::Sink { probes }) = resolver.resolve(&Endpoint::CapabilityArgument {
            capability: "load_tree".into(),
            field_path: deep_tree_path,
        }) else {
            panic!("direct recursive sink path must resolve");
        };
        assert_eq!(probes.len(), 1);
        assert_eq!(probes[0].0, 3);

        // Mutual recursion (Alpha -> Option<Beta> -> List<Alpha> -> Option<Beta> -> List<Alpha> -> text).
        let mutual_path = vec![
            Segment::Field("beta".into()),
            Segment::Variant("some".into()),
            Segment::Field("alphas".into()),
            Segment::Each,
            Segment::Field("beta".into()),
            Segment::Variant("some".into()),
            Segment::Field("alphas".into()),
            Segment::Each,
            Segment::Field("tag".into()),
        ];
        let Ok(Target::Source {
            seeds,
            unseen: None,
        }) = resolver.resolve(&Endpoint::CapabilityResult {
            capability: "load_alpha".into(),
            port: None,
            field_path: mutual_path,
        })
        else {
            panic!("mutually recursive source path must resolve");
        };
        assert_eq!(seeds.len(), 1);
        assert_eq!(seeds[0].node, 4);

        // Recursive union (Expr::Pair -> left -> Expr::Pair -> right -> Expr::Leaf).
        let union_rec_path = vec![
            Segment::Variant("Pair".into()),
            Segment::Field("left".into()),
            Segment::Variant("Pair".into()),
            Segment::Field("right".into()),
            Segment::Variant("Leaf".into()),
        ];
        let Ok(Target::Sink { probes }) = resolver.resolve(&Endpoint::CapabilityArgument {
            capability: "eval_expr".into(),
            field_path: union_rec_path,
        }) else {
            panic!("recursive union sink path must resolve");
        };
        assert_eq!(probes.len(), 1);
        assert_eq!(probes[0].0, 5);

        // Invalid field inside recursive cycle returns exact UnresolvedReason.
        assert_eq!(
            resolver
                .resolve(&Endpoint::CapabilityResult {
                    capability: "load_tree".into(),
                    port: None,
                    field_path: vec![
                        Segment::Field("next".into()),
                        Segment::Variant("some".into()),
                        Segment::Field("nonexistent".into()),
                    ],
                })
                .err(),
            Some(UnresolvedReason::UnknownField)
        );

        // Exceeding declared flow_contract_path depth limit fails cleanly with DepthExceeded.
        let mut too_deep = Vec::new();
        for _ in 0..=crate::limits::flow_contract_path() {
            too_deep.push(Segment::Field("children".into()));
            too_deep.push(Segment::Each);
        }
        let encoded_too_deep = resolver.encode_path(&too_deep);
        let tree_root = resolver.decl_index["load_tree"].output_ty;
        assert_eq!(
            walk_type_path(&resolver.type_table, tree_root, &encoded_too_deep),
            WalkResult::Err(WalkError::DepthExceeded)
        );
        assert_eq!(
            resolver
                .resolve(&Endpoint::CapabilityResult {
                    capability: "load_tree".into(),
                    port: None,
                    field_path: too_deep,
                })
                .err(),
            Some(UnresolvedReason::PathNotTraversable)
        );
    }

    #[test]
    fn resolver_bounded_cache_scales_across_schema_endpoints_capabilities_and_actors() {
        let build_program = |extra_records: usize, shared_caps: usize, actor_count: usize| {
            let mut src = String::from("app \"ScaleTest\" {\n  layout workspace;\n");
            let mut rec_json = serde_json::Map::new();
            src.push_str("  record Leaf { email: text; }\n");
            rec_json.insert("Leaf".into(), serde_json::json!({ "email": "text" }));
            src.push_str(
                "  record Payload { name: text; leaf: option<Leaf>; tags: list<text>; }\n",
            );
            rec_json.insert(
                "Payload".into(),
                serde_json::json!({
                    "name": "text",
                    "leaf": { "option": { "record": "Leaf" } },
                    "tags": { "list": "text" }
                }),
            );
            for i in 0..extra_records {
                let rname = format!("ExtraRec{i}");
                src.push_str(&format!("  record {rname} {{ a: text; b: text; }}\n"));
                rec_json.insert(rname, serde_json::json!({ "a": "text", "b": "text" }));
            }
            let mut ops_json = serde_json::Map::new();
            let mut prov_json = serde_json::Map::new();
            for c in 0..shared_caps {
                let cname = format!("cap_{c}");
                src.push_str(&format!(
                    "  capability {cname} query(Payload) -> Payload;\n"
                ));
                ops_json.insert(
                    cname.clone(),
                    serde_json::json!({
                        "kind": "query",
                        "input": { "record": "Payload" },
                        "output": { "record": "Payload" },
                        "binding": format!("b_{c}")
                    }),
                );
                prov_json.insert(
                    format!("b_{c}"),
                    serde_json::json!({ "transport": "json", "path": format!("/api/{c}") }),
                );
            }
            // Add one unused extra capability referencing the last extra record so all records intern.
            if extra_records > 0 {
                let last = format!("ExtraRec{}", extra_records - 1);
                src.push_str(&format!(
                    "  capability extra_cap query({last}) -> {last};\n"
                ));
                ops_json.insert(
                    "extra_cap".into(),
                    serde_json::json!({
                        "kind": "query",
                        "input": { "record": last },
                        "output": { "record": last },
                        "binding": "b_extra"
                    }),
                );
                prov_json.insert(
                    "b_extra".into(),
                    serde_json::json!({ "transport": "json", "path": "/api/extra" }),
                );
            }
            let mut actors_json = serde_json::Map::new();
            let all_caps: Vec<String> = (0..shared_caps).map(|c| format!("cap_{c}")).collect();
            let uses_list = all_caps.join(", ");
            for a in 0..actor_count {
                let aname = format!("Actor{a}");
                src.push_str(&format!(
                    "  actor {aname} {{\n    uses {uses_list};\n    derive blank: Payload = Payload {{ name: \"\", leaf: null, tags: [] }};\n"
                ));
                for c in 0..shared_caps {
                    src.push_str(&format!("    resource r_{c}: Payload = cap_{c}(blank);\n"));
                }
                src.push_str("    view { <span>ok</span> }\n  }\n");
                actors_json.insert(aname, serde_json::json!({ "reads": [], "uses": all_caps }));
            }
            src.push_str("}\n");
            let policy_val = serde_json::json!({
                "schema_version": 3,
                "records": rec_json,
                "data": {},
                "capabilities": {},
                "operations": ops_json,
                "providers": prov_json,
                "actors": actors_json,
            });
            let policy = crate::check::Policy::from_json(&policy_val.to_string()).unwrap();
            (src, policy)
        };

        let email_path = vec![
            Segment::Field("leaf".into()),
            Segment::Variant("some".into()),
            Segment::Field("email".into()),
        ];

        // 1. Scaling across schema size (small vs large schema) keeps resolver work identical.
        let run_case =
            |extra_records: usize, shared_caps: usize, actor_count: usize, repeats: usize| {
                let (src, policy) = build_program(extra_records, shared_caps, actor_count);
                with_resolver(&src, &policy, |resolver| {
                    for _ in 0..repeats {
                        for c in 0..shared_caps {
                            let Ok(Target::Source {
                                seeds,
                                unseen: None,
                            }) = resolver.resolve(&Endpoint::CapabilityResult {
                                capability: format!("cap_{c}"),
                                port: None,
                                field_path: email_path.clone(),
                            })
                            else {
                                panic!("expected cap_{c} source to resolve");
                            };
                            assert_eq!(seeds.len(), actor_count);
                            let Ok(Target::Sink { probes }) =
                                resolver.resolve(&Endpoint::CapabilityArgument {
                                    capability: format!("cap_{c}"),
                                    field_path: email_path.clone(),
                                })
                            else {
                                panic!("expected cap_{c} sink to resolve");
                            };
                            assert_eq!(probes.len(), actor_count);
                        }
                    }
                    (
                        resolver.type_table.types.len(),
                        resolver.validated_paths.len(),
                        resolver.work,
                    )
                })
            };

        // Schema size scaling: 4 records vs 80 records -> exact same work counts!
        let (small_tys, small_cache, small_work) = run_case(4, 1, 2, 10);
        let (large_tys, large_cache, large_work) = run_case(80, 1, 2, 10);
        assert!(large_tys >= small_tys);
        assert_eq!(small_cache, 1, "one distinct (Payload, email_path) cached");
        assert_eq!(large_cache, 1);
        assert_eq!(small_work, large_work);
        assert_eq!(small_work.direct_type_walks, 0);
        assert_eq!(small_work.place_scans, 2, "one source scan + one sink scan");
        assert_eq!(small_work.path_cache_hits, 19);
        assert_eq!(small_work.place_cache_hits, 18);

        // Repeated capabilities + actor scaling: 10 capabilities sharing Payload across 12 actors,
        // queried 5 times each (100 endpoints total): ONLY 1 distinct validated path entry!
        let (_, shared_cache, shared_work) = run_case(0, 10, 12, 5);
        assert_eq!(shared_cache, 1);
        assert_eq!(shared_work.direct_type_walks, 0);
        assert_eq!(
            shared_work.place_scans, 20,
            "at most 1 source + 1 sink scan per capability"
        );
        assert_eq!(shared_work.path_cache_hits, 99);
        assert_eq!(shared_work.place_cache_hits, 80);

        // Bounded cache cap: cache never exceeds cache_entry_limit and remains exact.
        let (src, policy) = build_program(0, 2, 2);
        with_resolver(&src, &policy, |resolver| {
            resolver.cache_entry_limit = 2;
            for path in [
                vec![Segment::Field("name".into())],
                vec![Segment::Field("tags".into()), Segment::Each],
                vec![
                    Segment::Field("leaf".into()),
                    Segment::Variant("some".into()),
                    Segment::Field("email".into()),
                ],
                vec![Segment::Field("missing".into())],
            ] {
                let res = resolver.resolve(&Endpoint::CapabilityResult {
                    capability: "cap_0".into(),
                    port: None,
                    field_path: path.clone(),
                });
                if path == vec![Segment::Field("missing".into())] {
                    assert_eq!(res.err(), Some(UnresolvedReason::UnknownField));
                } else {
                    assert!(
                        matches!(res, Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 2)
                    );
                }
            }
            assert!(
                resolver.validated_paths.len() <= 2,
                "validated_paths exceeded bound: {}",
                resolver.validated_paths.len()
            );
        });
    }

    /// Test-only uncached reference oracle calling `flow_lower_checked::resolve`
    /// directly with the full encoded path on the exact same admitted immutable
    /// `TypeTable` and `PlaceTable`, bypassing all per-analysis `Resolver` caches
    /// and empty-path probes. Never compiled into production builds.
    fn resolve_uncached_direct(
        resolver: &Resolver,
        endpoint: &Endpoint,
    ) -> Result<Target, UnresolvedReason> {
        use flow_lower_checked::resolve::{
            SinkEndpoint, SinkResolution, SourceEndpoint, SourceResolution, WalkResult,
            resolve_sink_endpoint, resolve_source_endpoint, walk_type_path,
        };
        let walk_direct =
            |root_ty: usize, encoded_path: &Vec<flow_lower_checked::model::Segment>| {
                if encoded_path.is_empty() {
                    return Ok(());
                }
                match walk_type_path(&resolver.type_table, root_ty, encoded_path) {
                    WalkResult::Ok(_) => Ok(()),
                    WalkResult::Err(err) => {
                        Err(resolver.classify_walk_error(root_ty, encoded_path, err))
                    }
                }
            };
        match endpoint {
            Endpoint::UserInput { input } => {
                let declared = resolver
                    .sites
                    .declared()
                    .get(input)
                    .ok_or(UnresolvedReason::UnknownInput)?;
                let Some(&site_id) = resolver.site_ids.get(input) else {
                    return Ok(Target::Source {
                        seeds: Vec::new(),
                        unseen: resolver.owner_walked(input).then_some(*declared),
                    });
                };
                match resolve_source_endpoint(
                    &resolver.place_table,
                    &resolver.type_table,
                    &SourceEndpoint::UserInput { site_id },
                ) {
                    SourceResolution::Resolved(resolved) => Ok(Target::Source {
                        seeds: resolved
                            .into_iter()
                            .map(|s| Seed {
                                node: s.node,
                                path: resolver.decode_path(&s.path),
                            })
                            .collect(),
                        unseen: None,
                    }),
                    SourceResolution::Unseen => Ok(Target::Source {
                        seeds: Vec::new(),
                        unseen: resolver.owner_walked(input).then_some(*declared),
                    }),
                    SourceResolution::Rejected => Err(UnresolvedReason::UnknownInput),
                }
            }
            Endpoint::CapabilityResult {
                capability,
                port,
                field_path,
            } => {
                let &decl = resolver
                    .decl_index
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                let port = match port {
                    None => LifecyclePort::Result,
                    Some(ResultPort::Error) => LifecyclePort::Error,
                    Some(ResultPort::Item) => LifecyclePort::Item,
                    Some(ResultPort::Terminal) => LifecyclePort::Terminal,
                };
                match Resolver::checked_port_role(decl.kind, port) {
                    PortRole::Source { fields: true } => {}
                    PortRole::Source { fields: false } => {
                        if !field_path.is_empty() {
                            return Err(UnresolvedReason::PathNotTraversable);
                        }
                    }
                    PortRole::Sink | PortRole::NotSelectable | PortRole::Absent => {
                        return Err(UnresolvedReason::PortNotOnOperationKind);
                    }
                }
                let encoded_path = resolver.encode_path(field_path);
                let Some(&cap_id) = resolver.cap_ids.get(capability) else {
                    walk_direct(decl.output_ty, &encoded_path)?;
                    return Ok(Target::Source {
                        seeds: Vec::new(),
                        unseen: None,
                    });
                };
                let cport = Resolver::checked_port(port);
                match resolve_source_endpoint(
                    &resolver.place_table,
                    &resolver.type_table,
                    &SourceEndpoint::CapabilityResult {
                        cap_id,
                        port: cport,
                        path: encoded_path.clone(),
                    },
                ) {
                    SourceResolution::Resolved(resolved) => Ok(Target::Source {
                        seeds: resolved
                            .into_iter()
                            .map(|s| Seed {
                                node: s.node,
                                path: resolver.decode_path(&s.path),
                            })
                            .collect(),
                        unseen: None,
                    }),
                    SourceResolution::Unseen => {
                        walk_direct(decl.output_ty, &encoded_path)?;
                        Ok(Target::Source {
                            seeds: Vec::new(),
                            unseen: None,
                        })
                    }
                    SourceResolution::Rejected => {
                        walk_direct(decl.output_ty, &encoded_path)?;
                        Err(UnresolvedReason::PortNotOnOperationKind)
                    }
                }
            }
            Endpoint::CapabilityArgument {
                capability,
                field_path,
            } => {
                let &decl = resolver
                    .decl_index
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                if Resolver::checked_port_role(decl.kind, LifecyclePort::Request) != PortRole::Sink
                {
                    return Err(UnresolvedReason::PortNotOnOperationKind);
                }
                let encoded_path = resolver.encode_path(field_path);
                let Some(&cap_id) = resolver.cap_ids.get(capability) else {
                    walk_direct(decl.input_ty, &encoded_path)?;
                    return Ok(Target::Sink { probes: Vec::new() });
                };
                match resolve_sink_endpoint(
                    &resolver.place_table,
                    &resolver.type_table,
                    &SinkEndpoint::CapabilityArgument {
                        cap_id,
                        path: encoded_path.clone(),
                    },
                ) {
                    SinkResolution::Resolved(resolved) => Ok(Target::Sink {
                        probes: resolved
                            .into_iter()
                            .map(|p| (p.node, resolver.decode_path(&p.path)))
                            .collect(),
                    }),
                    SinkResolution::Unseen => {
                        walk_direct(decl.input_ty, &encoded_path)?;
                        Ok(Target::Sink { probes: Vec::new() })
                    }
                    SinkResolution::Rejected => {
                        walk_direct(decl.input_ty, &encoded_path)?;
                        Err(UnresolvedReason::PortNotOnOperationKind)
                    }
                }
            }
            Endpoint::CapabilityOccurrence { capability } => {
                let decl = resolver
                    .decl_index
                    .get(capability.as_str())
                    .copied()
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                if port_role(decl.kind, LifecyclePort::Request) != PortRole::Sink {
                    return Err(UnresolvedReason::PortNotOnOperationKind);
                }
                Ok(Target::Sink {
                    probes: resolver
                        .occurrence_nodes(capability)
                        .into_iter()
                        .map(|node| (node, Vec::new()))
                        .collect(),
                })
            }
            Endpoint::HostEffect { effect } => {
                let effect_id = Resolver::checked_effect_id(*effect);
                match resolve_sink_endpoint(
                    &resolver.place_table,
                    &resolver.type_table,
                    &SinkEndpoint::HostEffect { effect_id },
                ) {
                    SinkResolution::Resolved(resolved) => Ok(Target::Sink {
                        probes: resolved
                            .into_iter()
                            .map(|p| (p.node, resolver.decode_path(&p.path)))
                            .collect(),
                    }),
                    SinkResolution::Unseen => Ok(Target::Sink { probes: Vec::new() }),
                    SinkResolution::Rejected => Err(UnresolvedReason::PathNotTraversable),
                }
            }
        }
    }

    fn expected_segs(segments: &[Segment]) -> Vec<Seg> {
        segments
            .iter()
            .map(|seg| match seg {
                Segment::Field(name) => Seg::Field(name.clone()),
                Segment::Each => Seg::Each,
                Segment::Variant(name) => Seg::Variant(name.clone()),
            })
            .collect()
    }

    /// Differentially compares cached production `Resolver::resolve` against
    /// fresh uncached direct FL-03 resolution on the same `TypeTable` and
    /// `PlaceTable`, verifying exact node identities, order, decoded paths,
    /// actor completeness, diagnostics, and cache capacity bounds.
    fn assert_differential_resolve_eq(
        resolver: &mut Resolver,
        endpoint: &Endpoint,
    ) -> Result<Target, UnresolvedReason> {
        use flow_lower_checked::resolve::{WalkResult, walk_type_path};

        let cached = resolver.resolve(endpoint);
        let direct = resolve_uncached_direct(resolver, endpoint);
        assert_eq!(
            cached, direct,
            "cached production resolution diverged from fresh uncached direct FL-03 resolution for {endpoint:?}"
        );

        // Every per-analysis memo map must respect `cache_entry_limit`.
        let cap = resolver.cache_entry_limit;
        assert!(resolver.validated_paths.len() <= cap);
        assert!(resolver.resolved_source_nodes.len() <= cap);
        assert!(resolver.resolved_sink_nodes.len() <= cap);
        assert!(resolver.resolved_site_nodes.len() <= cap);
        assert!(resolver.resolved_effect_nodes.len() <= cap);

        // Independently verify actor/place completeness, exact order, and decoded paths
        // directly against `PlaceTable` and `TypeTable`.
        match (endpoint, &cached) {
            (Endpoint::UserInput { input }, Ok(Target::Source { seeds, .. })) => {
                let expected_nodes: Vec<NodeId> = resolver
                    .site_ids
                    .get(input)
                    .map(|&site_id| {
                        resolver
                            .place_table
                            .sites
                            .iter()
                            .filter(|e| e.site_id == site_id)
                            .map(|e| e.node)
                            .collect()
                    })
                    .unwrap_or_default();
                let actual_nodes: Vec<NodeId> = seeds.iter().map(|s| s.node).collect();
                assert_eq!(actual_nodes, expected_nodes, "site node completeness/order");
                assert!(seeds.iter().all(|s| s.path.is_empty()));
            }
            (
                Endpoint::CapabilityResult {
                    capability,
                    port,
                    field_path,
                },
                Ok(Target::Source { seeds, unseen }),
            ) => {
                assert_eq!(*unseen, None);
                let lport = match port {
                    None => LifecyclePort::Result,
                    Some(ResultPort::Error) => LifecyclePort::Error,
                    Some(ResultPort::Item) => LifecyclePort::Item,
                    Some(ResultPort::Terminal) => LifecyclePort::Terminal,
                };
                let cport = Resolver::checked_port(lport);
                let expected_nodes: Vec<NodeId> = resolver
                    .cap_ids
                    .get(capability)
                    .map(|&cap_id| {
                        resolver
                            .place_table
                            .ports
                            .iter()
                            .filter(|e| e.cap_id == cap_id && e.port == cport)
                            .map(|e| e.node)
                            .collect()
                    })
                    .unwrap_or_default();
                let actual_nodes: Vec<NodeId> = seeds.iter().map(|s| s.node).collect();
                assert_eq!(
                    actual_nodes, expected_nodes,
                    "source actor completeness/order for {capability}"
                );
                let expected_path = expected_segs(field_path);
                for seed in seeds {
                    assert_eq!(seed.path, expected_path, "decoded seed path mismatch");
                }
                if !field_path.is_empty() {
                    let decl = resolver.decl_index[capability.as_str()];
                    let encoded = resolver.encode_path(field_path);
                    assert!(matches!(
                        walk_type_path(&resolver.type_table, decl.output_ty, &encoded),
                        WalkResult::Ok(_)
                    ));
                }
            }
            (
                Endpoint::CapabilityArgument {
                    capability,
                    field_path,
                },
                Ok(Target::Sink { probes }),
            ) => {
                let expected_nodes: Vec<NodeId> = resolver
                    .cap_ids
                    .get(capability)
                    .map(|&cap_id| {
                        resolver
                            .place_table
                            .requests
                            .iter()
                            .filter(|e| e.cap_id == cap_id)
                            .map(|e| e.node)
                            .collect()
                    })
                    .unwrap_or_default();
                let actual_nodes: Vec<NodeId> = probes.iter().map(|(n, _)| *n).collect();
                assert_eq!(
                    actual_nodes, expected_nodes,
                    "sink actor completeness/order for {capability}"
                );
                let expected_path = expected_segs(field_path);
                for (_, path) in probes {
                    assert_eq!(path, &expected_path, "decoded probe path mismatch");
                }
                if !field_path.is_empty() {
                    let decl = resolver.decl_index[capability.as_str()];
                    let encoded = resolver.encode_path(field_path);
                    assert!(matches!(
                        walk_type_path(&resolver.type_table, decl.input_ty, &encoded),
                        WalkResult::Ok(_)
                    ));
                }
            }
            (Endpoint::HostEffect { effect }, Ok(Target::Sink { probes })) => {
                let effect_id = Resolver::checked_effect_id(*effect);
                let expected_nodes: Vec<NodeId> = resolver
                    .place_table
                    .effects
                    .iter()
                    .filter(|e| e.effect_id == effect_id)
                    .map(|e| e.node)
                    .collect();
                let actual_nodes: Vec<NodeId> = probes.iter().map(|(n, _)| *n).collect();
                assert_eq!(
                    actual_nodes, expected_nodes,
                    "host effect completeness/order for {effect:?}"
                );
                assert!(probes.iter().all(|(_, p)| p.is_empty()));
            }
            (_, Err(_)) => {}
            other => panic!("unexpected endpoint/target pairing: {other:?}"),
        }

        cached
    }

    #[test]
    fn differential_cached_vs_uncached_source_sink_multi_actor_invalid_and_unseen() {
        let source = r#"
app "DiffMultiActorFL03" {
  layout workspace;
  record Contact { email: text; }
  union Status { Active(text); Idle; }
  record Customer {
    name: text;
    contact: option<Contact>;
    tags: list<text>;
    status: Status;
  }
  record Ticket { body: text; }
  record Opened {}
  record Watch { enabled: bool; threshold: number; }
  record Visible { visible: bool; }
  data drafts { body: text = ""; }
  component UnshownField {
    prop value: text;
    event typed: text;
    view { <input type="text" input="hidden_in" value={value} on:input={typed(event.value)}> }
  }
  capability load_shared query(Customer) -> Customer;
  capability load_same_schema query(Customer) -> Customer;
  capability save_shared mutation(Customer) -> Status;
  capability unused_cap mutation(Customer) -> Customer;
  capability ticket_feed stream(text) -> Ticket;
  capability panel_view view(Watch) -> Visible;
  capability open_help mutation(text) -> Opened;
  capability save_draft writes drafts.body;

  actor alpha {
    reads drafts;
    uses load_shared, load_same_schema, save_shared, ticket_feed, panel_view, open_help, save_draft;
    state inp: text = "";
    state ticks: number = 0;
    derive blank: Customer = Customer { name: "", contact: null, tags: [], status: Status::Idle() };
    resource c1: Customer = load_shared(blank);
    resource c2: Customer = load_same_schema(blank);
    resource feed: Ticket = ticket_feed("a");
    action go() {
      let _s = await save_shared(value_or(c1.data, blank));
      let _o = await open_help(inp);
      invoke save_draft(inp);
    }
    action tick(e: Visible) { set ticks = ticks + 1; }
    view {
      <input input="alpha_in" bind:value={inp}>
      <button on:click={go()}>Go</button>
      <host capability="panel_view" input="panel_site" value={Watch { enabled: true, threshold: 0 }} on:event={tick(event)}></host>
    }
  }
  actor beta {
    uses load_shared, load_same_schema, save_shared;
    state inp: text = "";
    derive blank: Customer = Customer { name: "", contact: null, tags: [], status: Status::Idle() };
    resource c1: Customer = load_shared(blank);
    resource c2: Customer = load_same_schema(blank);
    action go() {
      let _s = await save_shared(value_or(c1.data, blank));
    }
    view {
      <input input="beta_in" bind:value={inp}>
      <button on:click={go()}>Go</button>
    }
  }
  actor gamma {
    uses load_shared, save_shared, open_help;
    state inp: text = "";
    derive blank: Customer = Customer { name: "", contact: null, tags: [], status: Status::Idle() };
    resource c1: Customer = load_shared(blank);
    action go() {
      let _s = await save_shared(value_or(c1.data, blank));
      let _o = await open_help(inp);
    }
    view {
      <input input="gamma_in" bind:value={inp}>
      <button on:click={go()}>Go</button>
    }
  }
}
"#;
        let policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "Contact": { "email": "text" },
    "Customer": {
      "name": "text",
      "contact": { "option": { "record": "Contact" } },
      "tags": { "list": "text" },
      "status": { "record": "Status" }
    },
    "Ticket": { "body": "text" },
    "Opened": {},
    "Watch": { "enabled": "bool", "threshold": "number" },
    "Visible": { "visible": "bool" }
  },
  "unions": {
    "Status": { "Active": "text", "Idle": null }
  },
  "data": { "drafts": { "fields": { "body": "text" } } },
  "capabilities": { "save_draft": { "store": "drafts", "field": "body" } },
  "operations": {
    "load_shared": { "kind": "query", "input": { "record": "Customer" }, "output": { "record": "Customer" }, "binding": "b_load_shared" },
    "load_same_schema": { "kind": "query", "input": { "record": "Customer" }, "output": { "record": "Customer" }, "binding": "b_load_same" },
    "save_shared": { "kind": "mutation", "input": { "record": "Customer" }, "output": { "record": "Status" }, "binding": "b_save_shared" },
    "unused_cap": { "kind": "mutation", "input": { "record": "Customer" }, "output": { "record": "Customer" }, "binding": "b_unused" },
    "ticket_feed": { "kind": "stream", "input": "text", "output": { "record": "Ticket" }, "binding": "b_feed" },
    "panel_view": { "kind": "view", "input": { "record": "Watch" }, "output": { "record": "Visible" }, "binding": "b_panel" },
    "open_help": { "kind": "mutation", "input": "text", "output": { "record": "Opened" }, "binding": "b_help" }
  },
  "providers": {
    "b_load_shared": { "transport": "json", "path": "/api/load_shared" },
    "b_load_same": { "transport": "json", "path": "/api/load_same" },
    "b_save_shared": { "transport": "json", "path": "/api/save_shared" },
    "b_unused": { "transport": "json", "path": "/api/unused" },
    "b_feed": { "transport": "ndjson", "path": "/api/feed" },
    "b_panel": { "transport": "host", "adapter": "visibility" },
    "b_help": { "transport": "host", "adapter": "external_open", "configuration": { "hosts": ["example.test"] } }
  },
  "actors": {
    "alpha": { "reads": ["drafts"], "uses": ["load_shared", "load_same_schema", "save_shared", "ticket_feed", "panel_view", "open_help", "save_draft"] },
    "beta": { "reads": [], "uses": ["load_shared", "load_same_schema", "save_shared"] },
    "gamma": { "reads": [], "uses": ["load_shared", "save_shared", "open_help"] }
  }
}"#,
        )
        .expect("parse policy");

        with_resolver(source, &policy, |resolver| {
            let email_path = vec![
                Segment::Field("contact".into()),
                Segment::Variant("some".into()),
                Segment::Field("email".into()),
            ];
            let tags_path = vec![Segment::Field("tags".into()), Segment::Each];
            let active_path = vec![
                Segment::Field("status".into()),
                Segment::Variant("Active".into()),
            ];
            let idle_path = vec![
                Segment::Field("status".into()),
                Segment::Variant("Idle".into()),
            ];

            // 1. Multi-actor sources & sinks: cache miss -> cache hit -> distinct path on cached nodes
            // -> different capability sharing root_ty (empty-path PlaceTable probe!).
            for _ in 0..2 {
                let res = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityResult {
                        capability: "load_shared".into(),
                        port: None,
                        field_path: email_path.clone(),
                    },
                );
                assert!(
                    matches!(res, Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 3)
                );
            }
            // Different path on same capability (hits resolved_source_nodes, misses validated_paths).
            let res = assert_differential_resolve_eq(
                resolver,
                &Endpoint::CapabilityResult {
                    capability: "load_shared".into(),
                    port: None,
                    field_path: tags_path.clone(),
                },
            );
            assert!(matches!(res, Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 3));

            // Different capability sharing Customer root_ty + already-cached email_path:
            // hits validated_paths and issues empty-path probe on PlaceTable!
            for _ in 0..2 {
                let res = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityResult {
                        capability: "load_same_schema".into(),
                        port: None,
                        field_path: email_path.clone(),
                    },
                );
                assert!(
                    matches!(res, Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 2)
                );
            }

            // Sink sharing the exact same Customer root_ty (empty-path sink probe -> cache hit -> distinct path).
            for _ in 0..2 {
                let res = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityArgument {
                        capability: "save_shared".into(),
                        field_path: email_path.clone(),
                    },
                );
                assert!(matches!(res, Ok(Target::Sink { probes }) if probes.len() == 3));
            }
            for path in [&tags_path, &active_path, &idle_path] {
                let res = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityArgument {
                        capability: "save_shared".into(),
                        field_path: path.clone(),
                    },
                );
                assert!(matches!(res, Ok(Target::Sink { probes }) if probes.len() == 3));
            }

            // Stream item, error, terminal ports; store_write sink; UserInput; HostEffect (repeated).
            for _ in 0..2 {
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "ticket_feed".into(),
                            port: Some(ResultPort::Item),
                            field_path: vec![Segment::Field("body".into())],
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 1
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "ticket_feed".into(),
                            port: Some(ResultPort::Error),
                            field_path: Vec::new(),
                        },
                    ),
                    Ok(Target::Source { unseen: None, .. })
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "ticket_feed".into(),
                            port: Some(ResultPort::Terminal),
                            field_path: Vec::new(),
                        },
                    ),
                    Ok(Target::Source { unseen: None, .. })
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "save_draft".into(),
                            field_path: Vec::new(),
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.len() == 1
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::UserInput {
                            input: "actor:alpha/alpha_in".into(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 1
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::HostEffect {
                            effect: HostEffect::ExternalOpen,
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.len() == 1
                ));
            }

            // 2. Unseen endpoints: valid vs invalid paths (both absent from cap_ids and unseen port).
            for _ in 0..2 {
                // Uninstantiated component site -> unseen (empty seeds, unseen: None).
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::UserInput {
                            input: "component:UnshownField/hidden_in".into(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.is_empty()
                ));
                // Unused HostEffect -> unseen.
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::HostEffect {
                            effect: HostEffect::RoutePublish,
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.is_empty()
                ));
                // Unused capability (absent from cap_ids) with valid empty & non-empty paths -> unseen.
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "unused_cap".into(),
                            port: None,
                            field_path: Vec::new(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.is_empty()
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "unused_cap".into(),
                            port: None,
                            field_path: email_path.clone(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.is_empty()
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "unused_cap".into(),
                            field_path: tags_path.clone(),
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.is_empty()
                ));
                // Unused capability with invalid paths -> exact UnresolvedReason.
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "unused_cap".into(),
                            port: None,
                            field_path: vec![Segment::Field("missing".into())],
                        },
                    ),
                    Err(UnresolvedReason::UnknownField)
                );
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "unused_cap".into(),
                            field_path: vec![Segment::Field("name".into()), Segment::Each],
                        },
                    ),
                    Err(UnresolvedReason::NotAList)
                );
                // Present in cap_ids (in requests/ports) but unseen on Error port (tests PlaceTable Unseen).
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_shared".into(),
                            port: Some(ResultPort::Error),
                            field_path: Vec::new(),
                        },
                    ),
                    Ok(Target::Source { unseen: None, .. })
                ));
            }

            // 3. Exhaustive invalid endpoints & paths (repeated to verify cached rejection parity).
            let invalid_endpoints = [
                (
                    Endpoint::UserInput {
                        input: "actor:alpha/nonexistent".into(),
                    },
                    UnresolvedReason::UnknownInput,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "missing_cap".into(),
                        port: None,
                        field_path: Vec::new(),
                    },
                    UnresolvedReason::UnknownCapability,
                ),
                (
                    Endpoint::CapabilityArgument {
                        capability: "missing_cap".into(),
                        field_path: Vec::new(),
                    },
                    UnresolvedReason::UnknownCapability,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "load_shared".into(),
                        port: Some(ResultPort::Item),
                        field_path: Vec::new(),
                    },
                    UnresolvedReason::PortNotOnOperationKind,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "ticket_feed".into(),
                        port: None,
                        field_path: Vec::new(),
                    },
                    UnresolvedReason::PortNotOnOperationKind,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "save_draft".into(),
                        port: None,
                        field_path: Vec::new(),
                    },
                    UnresolvedReason::PortNotOnOperationKind,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "panel_view".into(),
                        port: Some(ResultPort::Error),
                        field_path: Vec::new(),
                    },
                    UnresolvedReason::PortNotOnOperationKind,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "load_shared".into(),
                        port: Some(ResultPort::Error),
                        field_path: vec![Segment::Field("name".into())],
                    },
                    UnresolvedReason::PathNotTraversable,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "ticket_feed".into(),
                        port: Some(ResultPort::Terminal),
                        field_path: vec![Segment::Field("body".into())],
                    },
                    UnresolvedReason::PathNotTraversable,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "load_shared".into(),
                        port: None,
                        field_path: vec![Segment::Field("no_such_field".into())],
                    },
                    UnresolvedReason::UnknownField,
                ),
                (
                    Endpoint::CapabilityArgument {
                        capability: "save_shared".into(),
                        field_path: vec![
                            Segment::Field("contact".into()),
                            Segment::Variant("none".into()),
                        ],
                    },
                    UnresolvedReason::UnknownVariant,
                ),
                (
                    Endpoint::CapabilityArgument {
                        capability: "save_shared".into(),
                        field_path: vec![
                            Segment::Field("status".into()),
                            Segment::Variant("Missing".into()),
                        ],
                    },
                    UnresolvedReason::UnknownVariant,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "load_shared".into(),
                        port: None,
                        field_path: vec![Segment::Field("name".into()), Segment::Each],
                    },
                    UnresolvedReason::NotAList,
                ),
                (
                    Endpoint::CapabilityResult {
                        capability: "load_shared".into(),
                        port: None,
                        field_path: vec![
                            Segment::Field("name".into()),
                            Segment::Field("sub".into()),
                        ],
                    },
                    UnresolvedReason::PathNotTraversable,
                ),
                (
                    Endpoint::CapabilityArgument {
                        capability: "save_shared".into(),
                        field_path: vec![
                            Segment::Field("tags".into()),
                            Segment::Field("item".into()),
                        ],
                    },
                    UnresolvedReason::UnknownField,
                ),
                (
                    Endpoint::CapabilityArgument {
                        capability: "save_shared".into(),
                        field_path: vec![Segment::Variant("Active".into())],
                    },
                    UnresolvedReason::UnknownVariant,
                ),
            ];
            for _ in 0..2 {
                for (ep, expected) in &invalid_endpoints {
                    assert_eq!(
                        assert_differential_resolve_eq(resolver, ep),
                        Err(*expected),
                        "expected {expected:?} for {ep:?}"
                    );
                }
            }

            // Confirm all cache and direct-call pathways were actually exercised.
            assert!(resolver.work.path_cache_hits > 0);
            assert!(resolver.work.place_cache_hits > 0);
            assert!(resolver.work.place_scans > 0);
            assert!(resolver.work.direct_type_walks > 0);
        });
    }

    fn with_recursive_resolver<R>(
        limits: Option<crate::limits::CompilerLimits>,
        f: impl FnOnce(&mut Resolver) -> R,
    ) -> R {
        let source = r#"
app "DiffRecursiveFL03" {
  layout workspace;
  record TreeNode { label: text; }
  record Alpha { tag: text; }
  union Expr { Leaf(text); }
  capability load_tree query(TreeNode) -> TreeNode;
  capability load_tree_dup query(TreeNode) -> TreeNode;
  capability load_alpha query(Alpha) -> Alpha;
  capability eval_expr mutation(Expr) -> Expr;
  capability unused_tree query(TreeNode) -> TreeNode;
  actor worker {
    uses load_tree, load_tree_dup, load_alpha, eval_expr;
    state out: text = "";
    view {
      <input input="site_a" bind:value={out}>
      <span>{out}</span>
    }
  }
}
"#;
        let mut program = crate::parser::parse(source).expect("parse program");
        let sites = crate::flow_contract::sites::collect(&mut program).expect("collect sites");
        let base_policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": { "TreeNode": { "label": "text" }, "Alpha": { "tag": "text" } },
  "unions": { "Expr": { "Leaf": "text" } },
  "data": {},
  "capabilities": {},
  "operations": {
    "load_tree": { "kind": "query", "input": { "record": "TreeNode" }, "output": { "record": "TreeNode" }, "binding": "b_tree" },
    "load_tree_dup": { "kind": "query", "input": { "record": "TreeNode" }, "output": { "record": "TreeNode" }, "binding": "b_tree_dup" },
    "load_alpha": { "kind": "query", "input": { "record": "Alpha" }, "output": { "record": "Alpha" }, "binding": "b_alpha" },
    "eval_expr": { "kind": "mutation", "input": { "record": "Expr" }, "output": { "record": "Expr" }, "binding": "b_expr" },
    "unused_tree": { "kind": "query", "input": { "record": "TreeNode" }, "output": { "record": "TreeNode" }, "binding": "b_unused_tree" }
  },
  "providers": {
    "b_tree": { "transport": "json", "path": "/api/tree" },
    "b_tree_dup": { "transport": "json", "path": "/api/tree_dup" },
    "b_alpha": { "transport": "json", "path": "/api/alpha" },
    "b_expr": { "transport": "json", "path": "/api/expr" },
    "b_unused_tree": { "transport": "json", "path": "/api/unused_tree" }
  },
  "actors": {
    "worker": { "reads": [], "uses": ["load_tree", "load_tree_dup", "load_alpha", "eval_expr"] }
  }
}"#,
        )
        .expect("parse base policy");
        let checked = crate::check::check_profile(
            &program,
            &base_policy,
            crate::backends::web::profile::Profile::Uix1,
        )
        .expect("check base program");
        let recursive_policy = crate::check::Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "TreeNode": {
      "label": "text",
      "next": { "option": { "record": "TreeNode" } },
      "children": { "list": { "record": "TreeNode" } },
      "matrix": { "list": { "option": { "list": { "record": "TreeNode" } } } }
    },
    "Alpha": {
      "tag": "text",
      "beta": { "option": { "record": "Beta" } }
    },
    "Beta": {
      "alphas": { "list": { "record": "Alpha" } }
    },
    "PairNode": {
      "left": { "record": "Expr" },
      "right": { "record": "Expr" }
    }
  },
  "unions": {
    "Expr": { "Leaf": "text", "Pair": { "record": "PairNode" } }
  },
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {}
}"#,
        )
        .expect("parse recursive policy");
        let schemas = recursive_policy.records.clone();
        let mut rec_program = checked.program.clone();
        rec_program.unions.clear();
        let reader = |_b: &crate::providers::Binding, _k: crate::ast::OperationKind| {
            super::lower::DocumentUse {
                links: false,
                images: false,
            }
        };
        let contract = Contract::empty();
        let inputs = Inputs {
            contract: &contract,
            source: &rec_program,
            ir: &checked.ir,
            policy: &recursive_policy,
            bindings: &checked.deployment.operations,
            schemas: &schemas,
            sites: &sites,
            reader: &reader,
            asset_files: false,
            #[cfg(feature = "release-evidence")]
            capture: None,
        };
        let lowered = Lowered {
            graph: Graph {
                nodes: 20,
                edges: Vec::new(),
            },
            places: BTreeMap::from([
                (
                    Place::Port {
                        actor: "worker_a".into(),
                        capability: "load_tree".into(),
                        port: LifecyclePort::Result,
                    },
                    1,
                ),
                (
                    Place::Port {
                        actor: "worker_b".into(),
                        capability: "load_tree".into(),
                        port: LifecyclePort::Result,
                    },
                    2,
                ),
                (
                    Place::Port {
                        actor: "worker_c".into(),
                        capability: "load_tree".into(),
                        port: LifecyclePort::Result,
                    },
                    3,
                ),
                (
                    Place::Port {
                        actor: "worker_a".into(),
                        capability: "load_tree_dup".into(),
                        port: LifecyclePort::Result,
                    },
                    4,
                ),
                (
                    Place::Port {
                        actor: "worker_b".into(),
                        capability: "load_tree_dup".into(),
                        port: LifecyclePort::Result,
                    },
                    5,
                ),
                (
                    Place::Request {
                        actor: "worker_a".into(),
                        capability: "load_tree".into(),
                    },
                    6,
                ),
                (
                    Place::Request {
                        actor: "worker_b".into(),
                        capability: "load_tree".into(),
                    },
                    7,
                ),
                (
                    Place::Port {
                        actor: "worker_a".into(),
                        capability: "load_alpha".into(),
                        port: LifecyclePort::Result,
                    },
                    8,
                ),
                (
                    Place::Request {
                        actor: "worker_a".into(),
                        capability: "eval_expr".into(),
                    },
                    9,
                ),
                (
                    Place::Request {
                        actor: "worker_b".into(),
                        capability: "eval_expr".into(),
                    },
                    10,
                ),
                // `load_alpha` exists in ports (cap_id present) but has no Request entry (unseen sink).
                // `actor:worker/site_a` is declared in `sites` but absent from `places` (walked-unseen site).
                (Place::Effect(HostEffect::ExternalOpen), 11),
                (Place::Effect(HostEffect::RoutePublish), 12),
                (Place::Effect(HostEffect::ClipboardWrite), 13),
            ]),
            spans: vec![Span::default()],
            ungranted: BTreeSet::new(),
            instantiated: BTreeSet::new(),
            unplaced_generic: false,
            overflow: false,
            list_projection_overflow: false,
            list_projections: BTreeMap::new(),
        };
        let run = || {
            let mut resolver = Resolver::new(&inputs, &lowered);
            f(&mut resolver)
        };
        match limits {
            Some(lim) => lim.run(run),
            None => run(),
        }
    }

    #[test]
    fn differential_cached_vs_uncached_recursive_schemas_and_depth_bounds() {
        use flow_lower_checked::resolve::{WalkError, WalkResult, walk_type_path};

        with_recursive_resolver(None, |resolver| {
            // Walked-but-missing declared UserInput site produces unseen: Some(span).
            for _ in 0..2 {
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::UserInput {
                            input: "actor:worker/site_a".into(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: Some(_) }) if seeds.is_empty()
                ));
            }

            // Direct recursion, nested List<Option<List<TreeNode>>>, mutual recursion, recursive Union.
            let direct_rec = vec![
                Segment::Field("next".into()),
                Segment::Variant("some".into()),
                Segment::Field("children".into()),
                Segment::Each,
                Segment::Field("label".into()),
            ];
            let nested_list_opt_rec = vec![
                Segment::Field("matrix".into()),
                Segment::Each,
                Segment::Variant("some".into()),
                Segment::Each,
                Segment::Field("matrix".into()),
                Segment::Each,
                Segment::Variant("some".into()),
                Segment::Each,
                Segment::Field("label".into()),
            ];
            let mutual_rec = vec![
                Segment::Field("beta".into()),
                Segment::Variant("some".into()),
                Segment::Field("alphas".into()),
                Segment::Each,
                Segment::Field("beta".into()),
                Segment::Variant("some".into()),
                Segment::Field("alphas".into()),
                Segment::Each,
                Segment::Field("tag".into()),
            ];
            let union_rec = vec![
                Segment::Variant("Pair".into()),
                Segment::Field("left".into()),
                Segment::Variant("Pair".into()),
                Segment::Field("right".into()),
                Segment::Variant("Leaf".into()),
            ];

            // Exact max_depth valid recursive path (`max_depth` segments).
            let max_depth = crate::limits::flow_contract_path();
            assert!(max_depth >= 4 && max_depth.is_multiple_of(2));
            let mut exact_max_path = Vec::with_capacity(max_depth);
            for _ in 0..(max_depth / 2) {
                exact_max_path.push(Segment::Field("next".into()));
                exact_max_path.push(Segment::Variant("some".into()));
            }
            assert_eq!(exact_max_path.len(), max_depth);

            // DepthExceeded path (`max_depth + 1` segments).
            let mut over_max_path = exact_max_path.clone();
            over_max_path.push(Segment::Field("label".into()));
            assert_eq!(over_max_path.len(), max_depth + 1);
            let tree_root = resolver.decl_index["load_tree"].output_ty;
            let encoded_over = resolver.encode_path(&over_max_path);
            assert_eq!(
                walk_type_path(&resolver.type_table, tree_root, &encoded_over),
                WalkResult::Err(WalkError::DepthExceeded)
            );

            // Repeated + cross-capability (empty-path probe) + unseen recursive endpoints.
            for _ in 0..2 {
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_tree".into(),
                            port: None,
                            field_path: direct_rec.clone(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 3
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_tree_dup".into(),
                            port: None,
                            field_path: direct_rec.clone(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 2
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "load_tree".into(),
                            field_path: nested_list_opt_rec.clone(),
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.len() == 2
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_tree".into(),
                            port: None,
                            field_path: exact_max_path.clone(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 3
                ));
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_alpha".into(),
                            port: None,
                            field_path: mutual_rec.clone(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.len() == 1
                ));
                // `load_alpha` has cap_id in ports but NO request entry -> SinkResolution::Unseen!
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "load_alpha".into(),
                            field_path: mutual_rec.clone(),
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.is_empty()
                ));
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "load_alpha".into(),
                            field_path: vec![
                                Segment::Field("beta".into()),
                                Segment::Variant("some".into()),
                                Segment::Field("missing".into()),
                            ],
                        },
                    ),
                    Err(UnresolvedReason::UnknownField)
                );
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "eval_expr".into(),
                            field_path: union_rec.clone(),
                        },
                    ),
                    Ok(Target::Sink { probes }) if probes.len() == 2
                ));
                // Unseen recursive capability (absent from cap_ids): valid vs invalid paths.
                assert!(matches!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "unused_tree".into(),
                            port: None,
                            field_path: nested_list_opt_rec.clone(),
                        },
                    ),
                    Ok(Target::Source { seeds, unseen: None }) if seeds.is_empty()
                ));
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "unused_tree".into(),
                            port: None,
                            field_path: over_max_path.clone(),
                        },
                    ),
                    Err(UnresolvedReason::PathNotTraversable)
                );
                // Invalid paths inside cycles.
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_tree".into(),
                            port: None,
                            field_path: over_max_path.clone(),
                        },
                    ),
                    Err(UnresolvedReason::PathNotTraversable)
                );
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: "load_tree".into(),
                            port: None,
                            field_path: vec![
                                Segment::Field("matrix".into()),
                                Segment::Each,
                                Segment::Variant("none".into()),
                            ],
                        },
                    ),
                    Err(UnresolvedReason::UnknownVariant)
                );
                assert_eq!(
                    assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: "eval_expr".into(),
                            field_path: vec![
                                Segment::Variant("Pair".into()),
                                Segment::Field("left".into()),
                                Segment::Each,
                            ],
                        },
                    ),
                    Err(UnresolvedReason::NotAList)
                );
            }
        });
    }

    #[test]
    fn differential_cached_vs_uncached_cache_capacity_boundaries() {
        // Helper producing distinct valid recursive TreeNode paths of length 2*depth + 1
        // from bit patterns (`0` => next.some, `1` => children.each), staying within max_depth.
        let tree_path_for_bits = |bits: usize, steps: usize, valid: bool| {
            let mut path = Vec::with_capacity(steps * 2 + 1);
            for bit in 0..steps {
                if (bits >> bit) & 1 == 0 {
                    path.push(Segment::Field("next".into()));
                    path.push(Segment::Variant("some".into()));
                } else {
                    path.push(Segment::Field("children".into()));
                    path.push(Segment::Each);
                }
            }
            path.push(Segment::Field(
                if valid { "label" } else { "missing" }.into(),
            ));
            path
        };

        // 1. Small CompilerLimits overrides (`flow_contract_nodes = 1` and `2`) exercising
        // bypass at the exact cap across validated_paths, source/sink nodes, and effect nodes.
        for cap_limit in [1usize, 2usize] {
            let mut lim = crate::limits::CompilerLimits::default();
            lim.set("flow_contract_nodes", cap_limit as u64)
                .expect("set flow_contract_nodes");
            with_recursive_resolver(Some(lim), |resolver| {
                assert_eq!(resolver.cache_entry_limit, cap_limit);

                // Fill and overflow `resolved_source_nodes` across 3 distinct capabilities.
                for cap_name in ["load_tree", "load_tree_dup", "load_alpha"] {
                    let res = assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityResult {
                            capability: cap_name.into(),
                            port: None,
                            field_path: Vec::new(),
                        },
                    );
                    assert!(matches!(res, Ok(Target::Source { seeds, .. }) if !seeds.is_empty()));
                }
                assert_eq!(resolver.resolved_source_nodes.len(), cap_limit);
                // Re-querying the overflow capability (`load_alpha`) must bypass the full cache
                // via a fresh PlaceTable scan and still match uncached direct FL-03 resolution.
                let scans_before = resolver.work.place_scans;
                let _ = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityResult {
                        capability: "load_alpha".into(),
                        port: None,
                        field_path: Vec::new(),
                    },
                );
                assert_eq!(resolver.work.place_scans, scans_before + 1);

                // Fill and overflow `resolved_sink_nodes` across 3 distinct capabilities
                // (`load_tree`, `eval_expr`, and unseen `load_alpha`).
                for cap_name in ["load_tree", "eval_expr", "load_alpha"] {
                    let _ = assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::CapabilityArgument {
                            capability: cap_name.into(),
                            field_path: Vec::new(),
                        },
                    );
                }
                assert_eq!(resolver.resolved_sink_nodes.len(), cap_limit);
                let scans_before = resolver.work.place_scans;
                let _ = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityArgument {
                        capability: "load_alpha".into(),
                        field_path: Vec::new(),
                    },
                );
                assert_eq!(resolver.work.place_scans, scans_before + 1);

                // Fill and overflow `resolved_effect_nodes` across 4 distinct effects.
                for eff in [
                    HostEffect::ExternalOpen,
                    HostEffect::RoutePublish,
                    HostEffect::ClipboardWrite,
                    HostEffect::PreferenceStore,
                ] {
                    let _ = assert_differential_resolve_eq(
                        resolver,
                        &Endpoint::HostEffect { effect: eff },
                    );
                }
                assert_eq!(resolver.resolved_effect_nodes.len(), cap_limit);
                let scans_before = resolver.work.place_scans;
                let _ = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::HostEffect {
                        effect: HostEffect::PreferenceStore,
                    },
                );
                assert_eq!(resolver.work.place_scans, scans_before + 1);

                // Fill and overflow `validated_paths` with valid and invalid distinct paths.
                for bits in 0..(cap_limit + 4) {
                    let valid = bits.is_multiple_of(2);
                    let ep = Endpoint::CapabilityResult {
                        capability: "load_tree".into(),
                        port: None,
                        field_path: tree_path_for_bits(bits, 3, valid),
                    };
                    let res = assert_differential_resolve_eq(resolver, &ep);
                    if valid {
                        assert!(
                            matches!(res, Ok(Target::Source { seeds, .. }) if seeds.len() == 3)
                        );
                    } else {
                        assert_eq!(res, Err(UnresolvedReason::UnknownField));
                    }
                }
                assert_eq!(resolver.validated_paths.len(), cap_limit);
                // Re-querying an overflow path bypasses `validated_paths` and runs `walk_type_path`.
                let walks_before = resolver.work.direct_type_walks;
                let overflow_ep = Endpoint::CapabilityResult {
                    capability: "load_tree".into(),
                    port: None,
                    field_path: tree_path_for_bits(
                        cap_limit + 3,
                        3,
                        (cap_limit + 3).is_multiple_of(2),
                    ),
                };
                let _ = assert_differential_resolve_eq(resolver, &overflow_ep);
                assert_eq!(resolver.work.direct_type_walks, walks_before + 1);
            });
        }

        // 2. Real default `crate::limits::flow_contract_nodes()` cap boundary (4096):
        // resolve `cap + 32` distinct valid and invalid paths (length 27 <= max_depth 32),
        // then re-resolve both cached entries and overflow-bypassed entries differentially.
        with_recursive_resolver(None, |resolver| {
            let default_cap = crate::limits::flow_contract_nodes();
            assert_eq!(resolver.cache_entry_limit, default_cap);

            // Seed `resolved_source_nodes` for `load_tree` once.
            let _ = assert_differential_resolve_eq(
                resolver,
                &Endpoint::CapabilityResult {
                    capability: "load_tree".into(),
                    port: None,
                    field_path: Vec::new(),
                },
            );

            // 13 bits -> up to 8192 distinct paths of length 27 (<= 32).
            let total = default_cap + 32;
            for bits in 0..total {
                let valid = !bits.is_multiple_of(17);
                let ep = Endpoint::CapabilityResult {
                    capability: "load_tree".into(),
                    port: None,
                    field_path: tree_path_for_bits(bits, 13, valid),
                };
                let res = assert_differential_resolve_eq(resolver, &ep);
                if valid {
                    assert!(matches!(res, Ok(Target::Source { seeds, .. }) if seeds.len() == 3));
                } else {
                    assert_eq!(res, Err(UnresolvedReason::UnknownField));
                }
            }
            assert_eq!(resolver.validated_paths.len(), default_cap);

            // Cached entries (0..8) hit `validated_paths` with zero new direct walks.
            let walks_before_cached = resolver.work.direct_type_walks;
            let hits_before_cached = resolver.work.path_cache_hits;
            for bits in 0..8usize {
                let valid = !bits.is_multiple_of(17);
                let _ = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityResult {
                        capability: "load_tree".into(),
                        port: None,
                        field_path: tree_path_for_bits(bits, 13, valid),
                    },
                );
            }
            assert_eq!(resolver.work.direct_type_walks, walks_before_cached);
            assert_eq!(resolver.work.path_cache_hits, hits_before_cached + 8);

            // Overflow entries (default_cap..total) bypass `validated_paths` via direct walks
            // and match fresh uncached direct FL-03 resolution identically on both source & sink.
            let walks_before_overflow = resolver.work.direct_type_walks;
            for bits in default_cap..total {
                let valid = !bits.is_multiple_of(17);
                let path = tree_path_for_bits(bits, 13, valid);
                let _ = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityResult {
                        capability: "load_tree".into(),
                        port: None,
                        field_path: path.clone(),
                    },
                );
                let _ = assert_differential_resolve_eq(
                    resolver,
                    &Endpoint::CapabilityArgument {
                        capability: "load_tree".into(),
                        field_path: path,
                    },
                );
            }
            assert!(
                resolver.work.direct_type_walks > walks_before_overflow,
                "overflow entries must bypass full validated_paths cache via direct walk_type_path"
            );
            assert_eq!(resolver.validated_paths.len(), default_cap);
        });
    }
}
