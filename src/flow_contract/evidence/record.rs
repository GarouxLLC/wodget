use super::*;
use crate::ast::{self, Type};
use crate::check;
use crate::flow_contract::{
    analysis::Inputs,
    contract::Contract,
    kernel, lower,
    vocabulary::{
        AdapterEffect, HostEffect, LifecyclePort, OperationKind, PortRole, host_adapter_effect,
        operation_kind, port_role,
    },
};
use crate::ir;
use crate::providers::host::HostAdapter;
use crate::web::profile::Profile;
use flow_kernel_checked::model as checked;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn atom(s: &checked::Segment) -> Atom {
    match s {
        checked::Segment::Field(i) => Atom::Field(*i),
        checked::Segment::Each => Atom::Each,
        checked::Segment::Variant(i) => Atom::Variant(*i),
    }
}
pub(crate) fn step(s: &checked::Step) -> Transfer {
    match s {
        checked::Step::Select(s) => Transfer::Select(atom(s)),
        checked::Step::Wrap(s) => Transfer::Wrap(atom(s)),
        checked::Step::Flatten => Transfer::Flatten,
        checked::Step::Whole => Transfer::Whole,
        checked::Step::Control => Transfer::Control,
    }
}
pub(crate) fn graph(g: &checked::Graph) -> NumericGraph {
    NumericGraph {
        nodes: g.nodes,
        edges: g
            .edges
            .iter()
            .map(|e| NumericEdge {
                from: e.from,
                to: e.to,
                steps: e.steps.iter().map(step).collect(),
            })
            .collect(),
    }
}
pub(crate) fn seed(s: &checked::Seed) -> NumericSeed {
    NumericSeed {
        node: s.node,
        path: s.path.iter().map(atom).collect(),
    }
}
pub(crate) fn fact(f: &checked::Fact) -> NumericFact {
    NumericFact {
        seed: f.seed,
        path: f.path.iter().map(atom).collect(),
        control: f.control,
    }
}
pub(super) fn location(p: &lower::Place) -> Location {
    use lower::Place as P;
    match p {
        P::State { actor, scope, name } => Location::State {
            actor: actor.clone(),
            scope: *scope,
            name: name.clone(),
        },
        P::Store(field) => Location::Store {
            field: field.clone(),
        },
        P::Member {
            actor,
            owner,
            member,
        } => Location::Member {
            actor: actor.clone(),
            owner: owner.clone(),
            member: (*member).into(),
        },
        P::Request { actor, capability } => Location::Request {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::RequestPayload { actor, capability } => Location::RequestPayload {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::RequestListStructure { actor, capability } => Location::RequestListStructure {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::RequestOccurrence { actor, capability } => Location::RequestOccurrence {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::Port {
            actor,
            capability,
            port,
        } => Location::Port {
            actor: actor.clone(),
            capability: capability.clone(),
            port: port.name().into(),
        },
        P::Called { actor, action } => Location::Called {
            actor: actor.clone(),
            action: action.clone(),
        },
        P::Parameter {
            actor,
            action,
            name,
        } => Location::Parameter {
            actor: actor.clone(),
            action: action.clone(),
            name: name.clone(),
        },
        P::Site(identity) => Location::Site {
            identity: identity.clone(),
        },
        P::Derived { actor, index } => Location::Derived {
            actor: actor.clone(),
            index: *index,
        },
        P::Effect(effect) => Location::Effect {
            effect: effect.name().into(),
        },
        P::DirectEffect(effect) => Location::DirectEffect {
            effect: effect.name().into(),
        },
        P::Preference(identity) => Location::Preference {
            identity: identity.clone(),
        },
        P::Navigation => Location::Navigation,
        P::Layers => Location::Layers,
        P::Keys => Location::Keys,
        P::Focus => Location::Focus,
        P::Pointer => Location::Pointer,
        P::Scroll => Location::Scroll,
        P::Selection => Location::Selection,
        P::Layout => Location::Layout,
        P::Attachments => Location::Attachments,
        P::Documents => Location::Documents,
        P::Lost => Location::Lost,
        P::Unknown => Location::Unknown,
        P::Temp(index) => Location::Temp { index: *index },
    }
}

pub(super) fn implementation() -> Vec<Source> {
    macro_rules! files { ($($path:literal),+ $(,)?) => { vec![$(Source {
        path:$path.into(),
        sha256:crate::artifacts::digest(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path))),
    }),+] }; }
    files!(
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "crates/flow-kernel-checked/Cargo.toml",
        "crates/flow-kernel-checked/src/lib.rs",
        "crates/flow-kernel-checked/src/model.rs",
        "crates/flow-kernel-checked/src/transfer.rs",
        "crates/flow-kernel-checked/src/soundness.rs",
        "crates/flow-kernel-checked/src/certificate.rs",
        "crates/flow-kernel-checked/src/decide.rs",
        "crates/flow-kernel-checked/src/interning.rs",
        "crates/flow-kernel-checked/src/budget.rs",
        "crates/flow-kernel-checked/src/witness.rs",
        "src/flow_contract/kernel.rs",
        "src/flow_contract/verified_bridge.rs",
        "src/flow_contract/lower.rs",
        "src/flow_contract/analysis.rs"
    )
}

fn adapter_binding_from_name(adapter: Option<&str>) -> AdapterBinding {
    let Some(parsed) = adapter.and_then(HostAdapter::parse) else {
        return AdapterBinding::NonHost;
    };
    match host_adapter_effect(parsed) {
        AdapterEffect::NoOutwardEffect => AdapterBinding::NoOutwardEffect {
            adapter: parsed.name().into(),
        },
        AdapterEffect::Selectable(eff) => AdapterBinding::Selectable {
            adapter: parsed.name().into(),
            effect: eff.name().into(),
        },
        AdapterEffect::OutsideContract(_) => AdapterBinding::OutsideContract {
            adapter: parsed.name().into(),
        },
    }
}

struct MetadataSchemaCollector<'a> {
    unions_lookup: &'a BTreeMap<String, BTreeMap<String, Option<Type>>>,
    records_lookup: &'a BTreeMap<String, BTreeMap<String, Type>>,
    visited_records: BTreeSet<String>,
    visited_unions: BTreeSet<String>,
    records: BTreeMap<String, RecordSchema>,
    unions: BTreeMap<String, UnionSchema>,
}

impl<'a> MetadataSchemaCollector<'a> {
    fn convert(&mut self, ty: &Type) -> SchemaType {
        match ty {
            Type::List(inner) => SchemaType::List {
                element: Box::new(self.convert(inner)),
            },
            Type::Option(inner) => SchemaType::Option {
                inner: Box::new(self.convert(inner)),
            },
            Type::Record(name) => {
                if let Some(variants) = self.unions_lookup.get(name) {
                    if self.visited_unions.insert(name.clone()) {
                        let converted = variants
                            .iter()
                            .map(|(vname, payload)| SchemaVariant {
                                name: vname.clone(),
                                payload: payload.as_ref().map(|p| self.convert(p)),
                            })
                            .collect();
                        self.unions.insert(
                            name.clone(),
                            UnionSchema {
                                name: name.clone(),
                                variants: converted,
                            },
                        );
                    }
                    return SchemaType::Union { name: name.clone() };
                }
                if let Some(fields) = self.records_lookup.get(name) {
                    if self.visited_records.insert(name.clone()) {
                        let converted = fields
                            .iter()
                            .map(|(fname, fty)| SchemaField {
                                name: fname.clone(),
                                ty: self.convert(fty),
                            })
                            .collect();
                        self.records.insert(
                            name.clone(),
                            RecordSchema {
                                name: name.clone(),
                                fields: converted,
                            },
                        );
                    }
                    return SchemaType::Record { name: name.clone() };
                }
                SchemaType::Primitive
            }
            _ => SchemaType::Primitive,
        }
    }
}

fn mark_request(requests: &mut BTreeMap<(String, String), (bool, bool)>, actor: &str, cap: &str) {
    let entry = requests
        .entry((actor.to_owned(), cap.to_owned()))
        .or_insert((false, false));
    entry.0 = true;
    entry.1 = true;
}

fn collect_stmt_requests(
    actor: &ir::Actor,
    stmts: &[ir::Statement],
    requests: &mut BTreeMap<(String, String), (bool, bool)>,
) {
    for stmt in stmts {
        match stmt {
            ir::Statement::Invoke { capability, .. }
            | ir::Statement::InvokeUpdate { capability, .. } => {
                mark_request(requests, &actor.name, &capability.name);
            }
            ir::Statement::Await { operation, .. } => {
                mark_request(requests, &actor.name, operation);
            }
            ir::Statement::Refresh(name, _)
            | ir::Statement::Cancel(name, _)
            | ir::Statement::ResourceCommand { name, .. } => {
                if let Some(res) = actor.resources.iter().find(|r| r.name == *name) {
                    mark_request(requests, &actor.name, &res.operation);
                }
            }
            ir::Statement::Invalidate { targets, .. } => {
                for target in targets {
                    if let Some(res) = actor.resources.iter().find(|r| r.name == *target) {
                        mark_request(requests, &actor.name, &res.operation);
                    }
                }
            }
            ir::Statement::For { body, .. } => {
                collect_stmt_requests(actor, body, requests);
            }
            ir::Statement::If { yes, no, .. } => {
                collect_stmt_requests(actor, yes, requests);
                collect_stmt_requests(actor, no, requests);
            }
            ir::Statement::Match { arms, .. } => {
                for arm in arms {
                    collect_stmt_requests(actor, &arm.body, requests);
                }
            }
            ir::Statement::Emit { .. }
            | ir::Statement::Update { .. }
            | ir::Statement::Set { .. }
            | ir::Statement::CancelAction(_, _) => {}
        }
    }
}

fn collect_view_requests_and_effects(
    actor: &ir::Actor,
    nodes: &[ir::Node],
    asset_files: bool,
    requests: &mut BTreeMap<(String, String), (bool, bool)>,
    direct_effects: &mut BTreeSet<HostEffect>,
    effects: &mut BTreeSet<HostEffect>,
) {
    for node in nodes {
        match node {
            ir::Node::Host {
                operation, event, ..
            } => {
                let entry = requests
                    .entry((actor.name.clone(), operation.clone()))
                    .or_insert((false, false));
                entry.0 = true;
                entry.1 = true;
                if let Some(act) = &event.activation {
                    let act_entry = requests
                        .entry((actor.name.clone(), act.operation.clone()))
                        .or_insert((false, false));
                    act_entry.0 = true;
                    act_entry.1 = true;
                }
            }
            ir::Node::Element {
                events,
                dynamic,
                children,
                ..
            } => {
                for event in events.values() {
                    if let Some(act) = &event.activation {
                        let act_entry = requests
                            .entry((actor.name.clone(), act.operation.clone()))
                            .or_insert((false, false));
                        act_entry.0 = true;
                        act_entry.1 = true;
                    }
                }
                for (key, value) in dynamic {
                    let eff = match key.split_once(':').map(|(kind, _)| kind) {
                        Some("route") => Some(HostEffect::RoutePublish),
                        Some("external") => Some(HostEffect::ExternalOpen),
                        _ => (asset_files && matches!(value.ty, Type::Asset(_)))
                            .then_some(HostEffect::AssetRequest),
                    };
                    if let Some(eff) = eff {
                        direct_effects.insert(eff);
                        effects.insert(eff);
                    }
                }
                collect_view_requests_and_effects(
                    actor,
                    children,
                    asset_files,
                    requests,
                    direct_effects,
                    effects,
                );
            }
            ir::Node::Fragment { children, .. }
            | ir::Node::Scope { children, .. }
            | ir::Node::Each { children, .. } => {
                collect_view_requests_and_effects(
                    actor,
                    children,
                    asset_files,
                    requests,
                    direct_effects,
                    effects,
                );
            }
            ir::Node::Slot { fallback, .. } => {
                collect_view_requests_and_effects(
                    actor,
                    fallback,
                    asset_files,
                    requests,
                    direct_effects,
                    effects,
                );
            }
            ir::Node::If { yes, no, .. } => {
                collect_view_requests_and_effects(
                    actor,
                    yes,
                    asset_files,
                    requests,
                    direct_effects,
                    effects,
                );
                collect_view_requests_and_effects(
                    actor,
                    no,
                    asset_files,
                    requests,
                    direct_effects,
                    effects,
                );
            }
            ir::Node::Text { .. } => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_program_metadata(
    source: &ast::Program,
    ir: &ir::Program,
    policy: &check::Policy,
    bindings: &BTreeMap<String, crate::providers::Binding>,
    records_lookup: &BTreeMap<String, BTreeMap<String, Type>>,
    reader_doc_use: impl Fn(&crate::providers::Binding, ast::OperationKind) -> lower::DocumentUse,
    asset_files: bool,
    contract: &Contract,
    adapter_for_operation: impl Fn(&ast::Operation) -> AdapterBinding,
) -> ProgramMetadata {
    let mut unions_lookup: BTreeMap<String, BTreeMap<String, Option<Type>>> = BTreeMap::new();
    for u in &source.unions {
        unions_lookup.entry(u.name.clone()).or_insert_with(|| {
            let mut map = BTreeMap::new();
            for (vname, payload) in &u.variants {
                map.entry(vname.clone()).or_insert_with(|| payload.clone());
            }
            map
        });
    }
    for (name, variants) in &policy.unions {
        unions_lookup
            .entry(name.clone())
            .or_insert_with(|| variants.clone());
    }

    let mut data_field_types: BTreeMap<(&str, &str), &Type> = BTreeMap::new();
    for store in &source.data {
        for field in &store.fields {
            data_field_types
                .entry((store.name.as_str(), field.name.as_str()))
                .or_insert(&field.ty);
        }
    }

    let mut collector = MetadataSchemaCollector {
        unions_lookup: &unions_lookup,
        records_lookup,
        visited_records: BTreeSet::new(),
        visited_unions: BTreeSet::new(),
        records: BTreeMap::new(),
        unions: BTreeMap::new(),
    };

    let mut cap_map: BTreeMap<String, CapabilityDecl> = BTreeMap::new();
    for op in &source.operations {
        let input = collector.convert(&op.input);
        let output = collector.convert(&op.output);
        let adapter = adapter_for_operation(op);
        cap_map.entry(op.name.clone()).or_insert(CapabilityDecl {
            name: op.name.clone(),
            kind: operation_kind(op.kind).name().into(),
            input,
            output,
            adapter,
            store_target: None,
        });
    }
    for write in &source.capabilities {
        let field_ty = data_field_types
            .get(&(write.store.as_str(), write.field.as_str()))
            .copied()
            .or_else(|| {
                policy
                    .data
                    .get(&write.store)
                    .and_then(|d| d.fields.get(&write.field))
            });
        let input = field_ty.map_or(SchemaType::Primitive, |ty| collector.convert(ty));
        cap_map.entry(write.name.clone()).or_insert(CapabilityDecl {
            name: write.name.clone(),
            kind: OperationKind::StoreWrite.name().into(),
            input,
            output: SchemaType::Primitive,
            adapter: AdapterBinding::NonHost,
            store_target: Some(format!("{}.{}", write.store, write.field)),
        });
    }

    let mut actor_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for actor in &source.actors {
        let entry = actor_map.entry(actor.name.clone()).or_default();
        for cap in &actor.uses {
            entry.insert(cap.clone());
        }
    }
    let actors = actor_map
        .into_iter()
        .map(|(actor, uses)| ActorGrant {
            actor,
            uses: uses.into_iter().collect(),
        })
        .collect();

    let capabilities: Vec<CapabilityDecl> = cap_map.into_values().collect();
    let records: Vec<RecordSchema> = collector.records.into_values().collect();
    let unions: Vec<UnionSchema> = collector.unions.into_values().collect();

    // Independently derive expected outward-sink universe directly from
    // `ir::Program`, `policy`, `bindings`, `asset_files`, and `contract`
    // without calling `analysis.rs` or `lower.rs`.
    let mut requests: BTreeMap<(String, String), (bool, bool)> = BTreeMap::new();
    let mut direct_effects: BTreeSet<HostEffect> = BTreeSet::new();
    let mut effects: BTreeSet<HostEffect> = BTreeSet::new();
    let mut store_targets: BTreeSet<String> = BTreeSet::new();

    for actor in &ir.actors {
        for resource in &actor.resources {
            let entry = requests
                .entry((actor.name.clone(), resource.operation.clone()))
                .or_insert((false, false));
            entry.0 = true;
            entry.1 = true;
        }
        for action in &actor.actions {
            collect_stmt_requests(actor, &action.body, &mut requests);
        }
        for view in actor.all_views() {
            collect_view_requests_and_effects(
                actor,
                view,
                asset_files,
                &mut requests,
                &mut direct_effects,
                &mut effects,
            );
        }
    }

    let host_adapter_of = |cap: &str| -> Option<HostAdapter> {
        let binding = bindings.get(cap)?;
        if binding.transport != crate::providers::Transport::Host {
            return None;
        }
        HostAdapter::parse(binding.adapter.as_deref()?)
    };

    // Pass 2a: document reader/editor images and link-navigation requests.
    let initial_requests: Vec<(String, String)> = requests.keys().cloned().collect();
    for (actor_name, cap_name) in initial_requests {
        let uses = match (policy.operations.get(&cap_name), bindings.get(&cap_name)) {
            (Some(op), Some(binding)) => reader_doc_use(binding, op.kind),
            _ => lower::DocumentUse::default(),
        };
        if uses.images && asset_files {
            direct_effects.insert(HostEffect::AssetRequest);
            effects.insert(HostEffect::AssetRequest);
        }
        if uses.links
            && let Some(actor) = ir.actors.iter().find(|a| a.name == actor_name)
        {
            for granted in &actor.uses {
                if let Some(adapter) = host_adapter_of(granted)
                    && matches!(
                        host_adapter_effect(adapter),
                        AdapterEffect::Selectable(
                            HostEffect::ExternalOpen | HostEffect::RoutePublish
                        )
                    )
                {
                    let entry = requests
                        .entry((actor_name.clone(), granted.clone()))
                        .or_insert((false, false));
                    entry.0 = true;
                    entry.1 = true;
                }
            }
        }
    }

    // Pass 2b: invalidations, store targets, selectable effects, fallback
    // history watch, preference/session direct effects, and navigation guards.
    let all_requests: Vec<(String, String)> = requests.keys().cloned().collect();
    let mut has_nav_guard = false;
    for (_, cap_name) in &all_requests {
        let invalidated: BTreeSet<&String> = policy
            .operations
            .get(cap_name)
            .into_iter()
            .flat_map(|op| &op.invalidates)
            .flat_map(|rule| &rule.queries)
            .collect();
        if !invalidated.is_empty() {
            for reader in &ir.actors {
                for resource in &reader.resources {
                    if invalidated.contains(&resource.operation) {
                        let entry = requests
                            .entry((reader.name.clone(), resource.operation.clone()))
                            .or_insert((false, false));
                        entry.1 = true;
                    }
                }
            }
        }
        if let Some(store) = policy.capabilities.get(cap_name) {
            store_targets.insert(format!("{}.{}", store.store, store.field));
        }
        if let Some(adapter) = host_adapter_of(cap_name) {
            if let AdapterEffect::Selectable(eff) = host_adapter_effect(adapter) {
                effects.insert(eff);
            }
            if adapter == HostAdapter::HistoryWatch
                && bindings
                    .get(cap_name)
                    .and_then(|b| b.configuration.as_ref())
                    .and_then(|c| c.get("fallback"))
                    .is_some_and(|v| !v.is_null())
            {
                direct_effects.insert(HostEffect::RoutePublish);
                effects.insert(HostEffect::RoutePublish);
            }
            if matches!(
                adapter,
                HostAdapter::SessionEnd | HostAdapter::PreferenceRead
            ) {
                direct_effects.insert(HostEffect::PreferenceStore);
                effects.insert(HostEffect::PreferenceStore);
            }
            if adapter == HostAdapter::NavigationGuard {
                has_nav_guard = true;
            }
        }
    }
    if has_nav_guard {
        effects.insert(HostEffect::RoutePublish);
    }

    // Compute expected inbound lifecycle ports and required list-structure
    // projection paths per used capability.
    let cap_by_name: BTreeMap<&str, &CapabilityDecl> = capabilities
        .iter()
        .map(|decl| (decl.name.as_str(), decl))
        .collect();
    let mut list_paths_cache: BTreeMap<&str, Vec<Vec<kernel::Seg>>> = BTreeMap::new();
    let expected_requests: Vec<ExpectedRequestUsage> = requests
        .into_iter()
        .map(|((actor, capability), (has_payload, has_occurrence))| {
            let inbound_ports = cap_by_name
                .get(capability.as_str())
                .and_then(|decl| OperationKind::parse(&decl.kind))
                .map(|kind| {
                    let mut ports: Vec<String> = LifecyclePort::ALL
                        .iter()
                        .filter(|port| matches!(port_role(kind, **port), PortRole::Source { .. }))
                        .map(|port| port.name().to_owned())
                        .collect();
                    ports.sort();
                    ports
                })
                .unwrap_or_default();
            let required_list_paths = if has_payload {
                if let Some(cached) = list_paths_cache.get(capability.as_str()) {
                    cached.clone()
                } else {
                    let computed = super::reference_expand::required_list_paths_for_capability(
                        contract,
                        &capabilities,
                        &records,
                        &unions,
                        &capability,
                    )
                    .unwrap_or_default();
                    if let Some(decl) = cap_by_name.get(capability.as_str()) {
                        list_paths_cache.insert(decl.name.as_str(), computed.clone());
                    }
                    computed
                }
            } else {
                Vec::new()
            };
            ExpectedRequestUsage {
                actor,
                capability,
                has_payload,
                has_occurrence,
                inbound_ports,
                required_list_paths,
            }
        })
        .collect();

    let mut expected_direct_effects: Vec<String> = direct_effects
        .into_iter()
        .map(|e| e.name().to_owned())
        .collect();
    expected_direct_effects.sort();
    let mut expected_effects: Vec<String> =
        effects.into_iter().map(|e| e.name().to_owned()).collect();
    expected_effects.sort();
    let expected_store_targets: Vec<String> = store_targets.into_iter().collect();

    ProgramMetadata {
        capabilities,
        records,
        unions,
        actors,
        expected_requests,
        expected_direct_effects,
        expected_effects,
        expected_store_targets,
    }
}

pub(crate) fn program_metadata_from_inputs(inputs: &Inputs<'_>) -> ProgramMetadata {
    let mut records_lookup = inputs.schemas.clone();
    for (name, fields) in &inputs.policy.records {
        records_lookup
            .entry(name.clone())
            .or_insert_with(|| fields.clone());
    }
    build_program_metadata(
        inputs.source,
        inputs.ir,
        inputs.policy,
        inputs.bindings,
        &records_lookup,
        |binding, kind| (inputs.reader)(binding, kind),
        inputs.asset_files,
        inputs.contract,
        |op| {
            let binding = inputs.bindings.get(&op.name);
            if binding.is_some_and(|b| b.transport == crate::providers::Transport::Host) {
                adapter_binding_from_name(binding.and_then(|b| b.adapter.as_deref()))
            } else {
                AdapterBinding::NonHost
            }
        },
    )
}

/// Independently extracts canonical [`ProgramMetadata`] directly from the
/// caller's source AST, checked IR (without running flow-contract analysis),
/// operator policy, target profile, asset delivery mode, and contract.
pub fn program_metadata_from_source(
    program: &ast::Program,
    policy: &check::Policy,
    profile: Profile,
    asset_files: bool,
    contract: &Contract,
) -> Result<ProgramMetadata, String> {
    let checked = check::check_profile(program, policy, profile).map_err(|d| d.to_string())?;
    let mut records_lookup = checked.schemas.clone();
    for (name, fields) in &policy.records {
        records_lookup
            .entry(name.clone())
            .or_insert_with(|| fields.clone());
    }
    let target = match profile {
        Profile::Legacy => &crate::backends::web::admission::TARGET,
        Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    let bindings = &checked.deployment.operations;
    Ok(build_program_metadata(
        &checked.program,
        &checked.ir,
        policy,
        bindings,
        &records_lookup,
        |binding, kind| {
            let effects = (target.document_effects)(binding, kind);
            lower::DocumentUse {
                links: effects.reader_links,
                images: effects.images,
            }
        },
        asset_files,
        contract,
        |op| {
            let binding = bindings.get(&op.name);
            if binding.is_some_and(|b| b.transport == crate::providers::Transport::Host) {
                adapter_binding_from_name(binding.and_then(|b| b.adapter.as_deref()))
            } else {
                AdapterBinding::NonHost
            }
        },
    ))
}

/// Independently extracts canonical [`ProgramMetadata`] and, when the contract
/// requests analysis, canonical outward sink/source place-to-node and transfer
/// edge bindings directly from the admitted program without invoking
/// `analysis.rs`.
pub(super) fn expected_metadata_and_graph_from_source(
    program: &ast::Program,
    policy: &check::Policy,
    profile: Profile,
    asset_files: bool,
    options: check::ContractOptions<'_>,
) -> Result<(ProgramMetadata, Option<ExpectedGraphBinding>), String> {
    let mut site_source = program.clone();
    let sites =
        crate::flow_contract::sites::collect(&mut site_source).map_err(|d| d.to_string())?;
    let checked = check::check_profile(program, policy, profile).map_err(|d| d.to_string())?;
    let mut records_lookup = checked.schemas.clone();
    for (name, fields) in &policy.records {
        records_lookup
            .entry(name.clone())
            .or_insert_with(|| fields.clone());
    }
    let target = match profile {
        Profile::Legacy => &crate::backends::web::admission::TARGET,
        Profile::Uix1 => &crate::backends::web::native::TARGET,
    };
    let bindings = &checked.deployment.operations;
    let reader = |binding: &crate::providers::Binding, kind: ast::OperationKind| {
        let effects = (target.document_effects)(binding, kind);
        lower::DocumentUse {
            links: effects.reader_links,
            images: effects.images,
        }
    };
    let metadata = build_program_metadata(
        &checked.program,
        &checked.ir,
        policy,
        bindings,
        &records_lookup,
        reader,
        asset_files,
        options.contract,
        |op| {
            let binding = bindings.get(&op.name);
            if binding.is_some_and(|b| b.transport == crate::providers::Transport::Host) {
                adapter_binding_from_name(binding.and_then(|b| b.adapter.as_deref()))
            } else {
                AdapterBinding::NonHost
            }
        },
    );
    let graph_binding = if options.contract.requests_analysis() {
        let inputs = Inputs {
            contract: options.contract,
            source: &checked.program,
            ir: &checked.ir,
            policy,
            bindings,
            schemas: &checked.schemas,
            sites: &sites,
            reader: &reader,
            asset_files,
            #[cfg(feature = "release-evidence")]
            capture: None,
        };
        let lowered = lower::lower(&inputs, options.limits.graph_edges);
        let overflow =
            lowered.overflow || lowered.list_projection_overflow || !lowered.ungranted.is_empty();
        let places: Vec<Place> = lowered
            .places
            .iter()
            .map(|(p, node)| Place {
                node: *node,
                location: location(p),
            })
            .collect();
        Some(super::replay::build_graph_binding(
            &places,
            &lowered.graph,
            overflow,
        )?)
    } else {
        None
    };
    Ok((metadata, graph_binding))
}

impl Capture {
    pub(crate) fn context(&self, inputs: &Inputs<'_>, lowered: &lower::Lowered) {
        if !self.reserve(&lowered.graph, 1) {
            return;
        }
        let mut place_bytes = 0usize;
        for place in lowered.places.keys() {
            use lower::Place as P;
            let bytes = match place {
                P::State { actor, name, .. } => actor.len().saturating_add(name.len()),
                P::Store(s) | P::Site(s) | P::Preference(s) => s.len(),
                P::Member {
                    actor,
                    owner,
                    member,
                } => actor
                    .len()
                    .saturating_add(owner.len())
                    .saturating_add(member.len()),
                P::Request { actor, capability }
                | P::RequestPayload { actor, capability }
                | P::RequestListStructure { actor, capability }
                | P::RequestOccurrence { actor, capability }
                | P::Port {
                    actor, capability, ..
                } => actor.len().saturating_add(capability.len()),
                P::Called { actor, action } => actor.len().saturating_add(action.len()),
                P::Parameter {
                    actor,
                    action,
                    name,
                } => actor
                    .len()
                    .saturating_add(action.len())
                    .saturating_add(name.len()),
                P::Derived { actor, .. } => actor.len(),
                _ => 0,
            };
            // Worst-case JSON escaping plus the closed tag/key/number overhead.
            place_bytes = place_bytes.saturating_add(bytes.saturating_mul(6).saturating_add(512));
        }
        let mut request_caps: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for place in lowered.places.keys() {
            if let lower::Place::Request { capability, .. } = place {
                request_caps.insert(capability.as_str());
            }
        }
        let capabilities: Vec<CapabilityClassification> = request_caps
            .into_iter()
            .map(|capability| {
                let effect = if inputs.policy.capabilities.contains_key(capability) {
                    CapabilityEffect::Outward
                } else {
                    match inputs
                        .bindings
                        .get(capability)
                        .and_then(|binding| binding.adapter.as_deref())
                        .and_then(crate::providers::host::HostAdapter::parse)
                    {
                        Some(adapter) => match crate::flow_contract::vocabulary::host_adapter_effect(
                            adapter,
                        ) {
                            crate::flow_contract::vocabulary::AdapterEffect::NoOutwardEffect => {
                                CapabilityEffect::NoOutwardEffect {
                                    adapter: adapter.name().into(),
                                }
                            }
                            crate::flow_contract::vocabulary::AdapterEffect::Selectable(eff) => {
                                CapabilityEffect::Selectable {
                                    adapter: adapter.name().into(),
                                    effect: eff.name().into(),
                                }
                            }
                            crate::flow_contract::vocabulary::AdapterEffect::OutsideContract(_) => {
                                CapabilityEffect::Outward
                            }
                        },
                        None => CapabilityEffect::Outward,
                    }
                };
                CapabilityClassification {
                    capability: capability.to_owned(),
                    effect,
                }
            })
            .collect();
        let program_metadata = program_metadata_from_inputs(inputs);
        let Ok(program_metadata_sha256) = hash(&program_metadata) else {
            self.failed.set(true);
            return;
        };
        if !self.reserve_bytes(place_bytes.saturating_add(1024))
            || !self.reserve(
                &(
                    &lowered.ungranted,
                    &lowered.instantiated,
                    &capabilities,
                    &program_metadata,
                    &program_metadata_sha256,
                ),
                1,
            )
        {
            return;
        }
        let context = (|| -> Result<Context, String> {
            Ok(Context {
                ir_sha256: hash(inputs.ir)?,
                checked_ast_sha256: hash(inputs.source)?,
                admitted_policy_sha256: hash(inputs.policy)?,
                bindings_sha256: hash(inputs.bindings)?,
                schemas_sha256: hash(inputs.schemas)?,
            })
        })();
        let Ok(context) = context else {
            self.failed.set(true);
            return;
        };
        self.update(|data| {
            data.context = Some(context);
            data.asset_files = inputs.asset_files;
            data.graph = Some(lowered.graph.clone());
            data.places = lowered
                .places
                .iter()
                .map(|(p, node)| Place {
                    node: *node,
                    location: location(p),
                })
                .collect();
            data.capabilities = capabilities;
            data.program_metadata = Some(program_metadata);
            data.program_metadata_sha256 = Some(program_metadata_sha256);
            data.lowering = Some(Lowering {
                overflow: lowered.overflow,
                list_projection_overflow: lowered.list_projection_overflow,
                ungranted: lowered.ungranted.iter().cloned().collect(),
                instantiated: lowered.instantiated.iter().cloned().collect(),
                unplaced_generic: lowered.unplaced_generic,
            });
        });
    }
    pub(crate) fn prepare_graph(&self, graph: &checked::Graph) -> bool {
        let mut ready = false;
        self.update(|data| {
            if let Some(old) = &data.numeric_graph {
                if old.nodes != graph.nodes
                    || old.edges.len() != graph.edges.len()
                    || old.edges.iter().zip(&graph.edges).any(|(a, b)| {
                        a.from != b.from
                            || a.to != b.to
                            || a.steps.len() != b.steps.len()
                            || a.steps.iter().zip(&b.steps).any(|(a, b)| *a != step(b))
                    })
                {
                    self.failed.set(true);
                    return;
                }
            } else {
                let mut size = 128usize;
                for edge in &graph.edges {
                    size = size.saturating_add(
                        200usize.saturating_add(edge.steps.len().saturating_mul(100)),
                    );
                }
                if !self.reserve_bytes(size) {
                    return;
                }
                data.numeric_graph = Some(self::graph(graph));
            }
            ready = true;
        });
        ready
    }
    pub(crate) fn run(&self, run: Run) -> Option<usize> {
        let mut id = None;
        self.update(|data| {
            id = Some(data.runs.len());
            data.runs.push(run);
        });
        id
    }
    pub(crate) fn query(
        &self,
        run: usize,
        probes: &[(usize, Vec<kernel::Seg>)],
        witness: Option<Witness>,
    ) {
        if !self.reserve(&(probes, &witness), 1) {
            return;
        }
        self.update(|data| {
            let Some(run) = data.runs.get_mut(run) else {
                self.failed.set(true);
                return;
            };
            run.queries.push(Query {
                probes: probes
                    .iter()
                    .map(|(node, path)| Probe {
                        node: *node,
                        path: path.clone(),
                    })
                    .collect(),
                witness,
                incomplete: false,
            });
        });
    }
}
