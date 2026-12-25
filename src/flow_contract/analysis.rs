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

struct SchemaInterner<'a> {
    inputs: &'a Inputs<'a>,
    union_index: &'a BTreeMap<&'a str, BTreeMap<&'a str, Option<&'a Type>>>,
    types: Vec<flow_lower_checked::resolve::CoreType>,
    seg_name_to_id: BTreeMap<String, usize>,
    id_to_seg_name: Vec<String>,
    named_ty_ids: BTreeMap<String, usize>,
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
                let id = self.types.len();
                self.types.push(CoreType::List(elem_id));
                id
            }
            Type::Option(inner) => {
                let inner_id = self.intern_type(inner);
                let id = self.types.len();
                self.types.push(CoreType::Option(inner_id));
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

struct Resolver<'a> {
    inputs: &'a Inputs<'a>,
    lowered: &'a Lowered,
    decl_index: BTreeMap<&'a str, (OperationKind, Type, Type)>,
    decl_root_tys: BTreeMap<&'a str, (usize, usize)>,
    type_table: flow_lower_checked::resolve::TypeTable,
    seg_name_to_id: BTreeMap<String, usize>,
    id_to_seg_name: Vec<String>,
    place_table: flow_lower_checked::resolve::PlaceTable,
    site_ids: BTreeMap<String, usize>,
    cap_ids: BTreeMap<String, usize>,
}

impl<'a> Resolver<'a> {
    const UNKNOWN_SEG_ID: usize = usize::MAX;

    fn new(inputs: &'a Inputs<'a>, lowered: &'a Lowered) -> Self {
        use flow_lower_checked::resolve::{
            EffectEntry, PlaceTable, PortEntry, RequestEntry, SiteEntry, TypeTable,
        };
        let source = inputs.source;

        // Pre-index store field types, capability/operation declarations, and unions once.
        let mut data_field_types: BTreeMap<(&'a str, &'a str), &'a Type> = BTreeMap::new();
        for store in &source.data {
            for field in &store.fields {
                data_field_types
                    .entry((store.name.as_str(), field.name.as_str()))
                    .or_insert(&field.ty);
            }
        }

        let mut decl_index: BTreeMap<&'a str, (OperationKind, Type, Type)> = BTreeMap::new();
        for operation in &source.operations {
            decl_index
                .entry(operation.name.as_str())
                .or_insert_with(|| {
                    (
                        operation_kind(operation.kind),
                        operation.input.clone(),
                        operation.output.clone(),
                    )
                });
        }
        for write in &source.capabilities {
            decl_index.entry(write.name.as_str()).or_insert_with(|| {
                let ty = data_field_types
                    .get(&(write.store.as_str(), write.field.as_str()))
                    .map_or(Type::Never, |field_ty| (*field_ty).clone());
                (OperationKind::StoreWrite, ty, Type::Never)
            });
        }

        let mut union_index: BTreeMap<&'a str, BTreeMap<&'a str, Option<&'a Type>>> =
            BTreeMap::new();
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

        // Intern the real admitted schema graph once into a shared TypeTable.
        let mut interner = SchemaInterner::new(inputs, &union_index);
        let mut decl_root_tys: BTreeMap<&'a str, (usize, usize)> = BTreeMap::new();
        for (&cap_name, (_, input_ty, output_ty)) in &decl_index {
            let input_id = interner.intern_type(input_ty);
            let output_id = interner.intern_type(output_ty);
            decl_root_tys.insert(cap_name, (input_id, output_id));
        }
        let max_depth = interner
            .types
            .len()
            .max(crate::limits::flow_contract_path());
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
                    if let (Some((kind, _, _)), Some(&(_, output_ty))) = (
                        decl_index.get(capability.as_str()),
                        decl_root_tys.get(capability.as_str()),
                    ) {
                        let next_actor = actor_ids.len();
                        let actor_id = *actor_ids.entry(actor.clone()).or_insert(next_actor);
                        let next_cap = cap_ids.len();
                        let cap_id = *cap_ids.entry(capability.clone()).or_insert(next_cap);
                        ports.push(PortEntry {
                            actor_id,
                            cap_id,
                            kind: Self::checked_kind(*kind),
                            port: Self::checked_port(*port),
                            node,
                            root_ty: output_ty,
                        });
                    }
                }
                Place::Request { actor, capability } => {
                    if let (Some((kind, _, _)), Some(&(input_ty, _))) = (
                        decl_index.get(capability.as_str()),
                        decl_root_tys.get(capability.as_str()),
                    ) {
                        let next_actor = actor_ids.len();
                        let actor_id = *actor_ids.entry(actor.clone()).or_insert(next_actor);
                        let next_cap = cap_ids.len();
                        let cap_id = *cap_ids.entry(capability.clone()).or_insert(next_cap);
                        requests.push(RequestEntry {
                            actor_id,
                            cap_id,
                            kind: Self::checked_kind(*kind),
                            node,
                            root_ty: input_ty,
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
            decl_index,
            decl_root_tys,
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
            WalkError::OutOfBoundsType | WalkError::DepthExceeded | WalkError::CycleDetected => {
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

    /// Unrolls strictly a single cyclic traversal on a genuinely recursive type
    /// declaration when `walk_type_path` reports `WalkError::CycleDetected`.
    fn unroll_cyclic_path(
        &self,
        root_ty: usize,
        encoded_path: &[flow_lower_checked::model::Segment],
    ) -> Result<flow_lower_checked::resolve::TypeTable, UnresolvedReason> {
        use flow_lower_checked::{
            model::Segment as CheckedSegment,
            resolve::{CoreType, OPTION_SOME_VARIANT, TypeTable, WalkError},
        };
        let mut types = Vec::with_capacity(encoded_path.len() + 1);
        let mut cur = root_ty;
        for (idx, &seg) in encoded_path.iter().enumerate() {
            let next_slot = idx + 1;
            let Some(cur_ty) = self.type_table.types.get(cur) else {
                return Err(UnresolvedReason::PathNotTraversable);
            };
            let (node, next_ty) = match (cur_ty, seg) {
                (CoreType::Record(fields), CheckedSegment::Field(fid)) => {
                    let Some(&(_, next)) = fields.iter().find(|(k, _)| *k == fid) else {
                        return Err(UnresolvedReason::UnknownField);
                    };
                    (CoreType::Record(vec![(fid, next_slot)]), next)
                }
                (CoreType::List(elem), CheckedSegment::Each) => (CoreType::List(next_slot), *elem),
                (CoreType::Option(inner), CheckedSegment::Variant(vid)) => {
                    if vid != OPTION_SOME_VARIANT {
                        return Err(UnresolvedReason::UnknownVariant);
                    }
                    (CoreType::Option(next_slot), *inner)
                }
                (CoreType::Union(variants), CheckedSegment::Variant(vid)) => {
                    let Some(&(_, next)) = variants.iter().find(|(k, _)| *k == vid) else {
                        return Err(UnresolvedReason::UnknownVariant);
                    };
                    (CoreType::Union(vec![(vid, next_slot)]), next)
                }
                (_, CheckedSegment::Each) => return Err(UnresolvedReason::NotAList),
                _ => {
                    return Err(Self::classify_step_error(
                        cur_ty,
                        seg,
                        WalkError::PathNotTraversable,
                    ));
                }
            };
            types.push(node);
            cur = next_ty;
        }
        types.push(CoreType::Prim);
        Ok(TypeTable {
            max_depth: encoded_path.len(),
            types,
        })
    }

    fn place_table_with_port_root(
        &self,
        cap_id: usize,
        port: flow_lower_checked::resolve::LifecyclePort,
        root_ty: usize,
    ) -> flow_lower_checked::resolve::PlaceTable {
        use flow_lower_checked::resolve::{PlaceTable, PortEntry};
        let ports = self
            .place_table
            .ports
            .iter()
            .map(|entry| PortEntry {
                root_ty: if entry.cap_id == cap_id && entry.port == port {
                    root_ty
                } else {
                    entry.root_ty
                },
                ..*entry
            })
            .collect();
        PlaceTable {
            sites: self.place_table.sites.clone(),
            ports,
            requests: self.place_table.requests.clone(),
            effects: self.place_table.effects.clone(),
        }
    }

    fn place_table_with_request_root(
        &self,
        cap_id: usize,
        root_ty: usize,
    ) -> flow_lower_checked::resolve::PlaceTable {
        use flow_lower_checked::resolve::{PlaceTable, RequestEntry};
        let requests = self
            .place_table
            .requests
            .iter()
            .map(|entry| RequestEntry {
                root_ty: if entry.cap_id == cap_id {
                    root_ty
                } else {
                    entry.root_ty
                },
                ..*entry
            })
            .collect();
        PlaceTable {
            sites: self.place_table.sites.clone(),
            ports: self.place_table.ports.clone(),
            requests,
            effects: self.place_table.effects.clone(),
        }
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
            SinkEndpoint, SinkResolution, SourceEndpoint, SourceResolution, WalkError, WalkResult,
            resolve_sink_endpoint, resolve_source_endpoint, walk_type_path,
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
                    &self.type_table,
                    &SourceEndpoint::UserInput { site_id },
                ) {
                    SourceResolution::Resolved(resolved) => Ok(Target::Source {
                        seeds: resolved
                            .into_iter()
                            .map(|s| Seed {
                                node: s.node,
                                path: self.decode_path(&s.path),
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
                let (kind, _, _) = self
                    .decl_index
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                let &(_, output_ty) = self
                    .decl_root_tys
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                let port = match port {
                    None => LifecyclePort::Result,
                    Some(ResultPort::Error) => LifecyclePort::Error,
                    Some(ResultPort::Item) => LifecyclePort::Item,
                    Some(ResultPort::Terminal) => LifecyclePort::Terminal,
                };
                match Self::checked_port_role(*kind, port) {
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
                let cap_id = self.cap_ids.get(capability).copied().unwrap_or(usize::MAX);
                let cport = Self::checked_port(port);
                let encoded_path = self.encode_path(field_path);
                let seeds = match resolve_source_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SourceEndpoint::CapabilityResult {
                        cap_id,
                        port: cport,
                        path: encoded_path.clone(),
                    },
                ) {
                    SourceResolution::Resolved(resolved) => resolved
                        .into_iter()
                        .map(|s| Seed {
                            node: s.node,
                            path: self.decode_path(&s.path),
                        })
                        .collect(),
                    SourceResolution::Unseen => {
                        if !encoded_path.is_empty() {
                            match walk_type_path(&self.type_table, output_ty, &encoded_path) {
                                WalkResult::Ok(_) => {}
                                WalkResult::Err(WalkError::CycleDetected) => {
                                    let unrolled =
                                        self.unroll_cyclic_path(output_ty, &encoded_path)?;
                                    if !matches!(
                                        walk_type_path(&unrolled, 0, &encoded_path),
                                        WalkResult::Ok(_)
                                    ) {
                                        return Err(UnresolvedReason::PathNotTraversable);
                                    }
                                }
                                WalkResult::Err(err) => {
                                    return Err(self.classify_walk_error(
                                        output_ty,
                                        &encoded_path,
                                        err,
                                    ));
                                }
                            }
                        }
                        Vec::new()
                    }
                    SourceResolution::Rejected => {
                        match walk_type_path(&self.type_table, output_ty, &encoded_path) {
                            WalkResult::Err(WalkError::CycleDetected) => {
                                let unrolled_types =
                                    self.unroll_cyclic_path(output_ty, &encoded_path)?;
                                let unrolled_places =
                                    self.place_table_with_port_root(cap_id, cport, 0);
                                match resolve_source_endpoint(
                                    &unrolled_places,
                                    &unrolled_types,
                                    &SourceEndpoint::CapabilityResult {
                                        cap_id,
                                        port: cport,
                                        path: encoded_path,
                                    },
                                ) {
                                    SourceResolution::Resolved(resolved) => resolved
                                        .into_iter()
                                        .map(|s| Seed {
                                            node: s.node,
                                            path: self.decode_path(&s.path),
                                        })
                                        .collect(),
                                    SourceResolution::Unseen => Vec::new(),
                                    SourceResolution::Rejected => {
                                        return Err(UnresolvedReason::PathNotTraversable);
                                    }
                                }
                            }
                            WalkResult::Err(err) => {
                                return Err(self.classify_walk_error(
                                    output_ty,
                                    &encoded_path,
                                    err,
                                ));
                            }
                            WalkResult::Ok(_) => {
                                return Err(UnresolvedReason::PortNotOnOperationKind);
                            }
                        }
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
                let (kind, _, _) = self
                    .decl_index
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                let &(input_ty, _) = self
                    .decl_root_tys
                    .get(capability.as_str())
                    .ok_or(UnresolvedReason::UnknownCapability)?;
                if Self::checked_port_role(*kind, LifecyclePort::Request) != PortRole::Sink {
                    return Err(UnresolvedReason::PortNotOnOperationKind);
                }
                let cap_id = self.cap_ids.get(capability).copied().unwrap_or(usize::MAX);
                let encoded_path = self.encode_path(field_path);
                let probes = match resolve_sink_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SinkEndpoint::CapabilityArgument {
                        cap_id,
                        path: encoded_path.clone(),
                    },
                ) {
                    SinkResolution::Resolved(resolved) => resolved
                        .into_iter()
                        .map(|p| (p.node, self.decode_path(&p.path)))
                        .collect(),
                    SinkResolution::Unseen => {
                        if !encoded_path.is_empty() {
                            match walk_type_path(&self.type_table, input_ty, &encoded_path) {
                                WalkResult::Ok(_) => {}
                                WalkResult::Err(WalkError::CycleDetected) => {
                                    let unrolled =
                                        self.unroll_cyclic_path(input_ty, &encoded_path)?;
                                    if !matches!(
                                        walk_type_path(&unrolled, 0, &encoded_path),
                                        WalkResult::Ok(_)
                                    ) {
                                        return Err(UnresolvedReason::PathNotTraversable);
                                    }
                                }
                                WalkResult::Err(err) => {
                                    return Err(self.classify_walk_error(
                                        input_ty,
                                        &encoded_path,
                                        err,
                                    ));
                                }
                            }
                        }
                        Vec::new()
                    }
                    SinkResolution::Rejected => {
                        match walk_type_path(&self.type_table, input_ty, &encoded_path) {
                            WalkResult::Err(WalkError::CycleDetected) => {
                                let unrolled_types =
                                    self.unroll_cyclic_path(input_ty, &encoded_path)?;
                                let unrolled_places = self.place_table_with_request_root(cap_id, 0);
                                match resolve_sink_endpoint(
                                    &unrolled_places,
                                    &unrolled_types,
                                    &SinkEndpoint::CapabilityArgument {
                                        cap_id,
                                        path: encoded_path,
                                    },
                                ) {
                                    SinkResolution::Resolved(resolved) => resolved
                                        .into_iter()
                                        .map(|p| (p.node, self.decode_path(&p.path)))
                                        .collect(),
                                    SinkResolution::Unseen => Vec::new(),
                                    SinkResolution::Rejected => {
                                        return Err(UnresolvedReason::PathNotTraversable);
                                    }
                                }
                            }
                            WalkResult::Err(err) => {
                                return Err(self.classify_walk_error(input_ty, &encoded_path, err));
                            }
                            WalkResult::Ok(_) => {
                                return Err(UnresolvedReason::PortNotOnOperationKind);
                            }
                        }
                    }
                };
                Ok(Target::Sink { probes })
            }
            Endpoint::HostEffect { effect } => {
                let effect_id = Self::checked_effect_id(*effect);
                let probes = match resolve_sink_endpoint(
                    &self.place_table,
                    &self.type_table,
                    &SinkEndpoint::HostEffect { effect_id },
                ) {
                    SinkResolution::Resolved(resolved) => resolved
                        .into_iter()
                        .map(|p| (p.node, self.decode_path(&p.path)))
                        .collect(),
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
        let resolver = Resolver::new(&inputs, &lowered);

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
        let load_result_entry = resolver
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
}
