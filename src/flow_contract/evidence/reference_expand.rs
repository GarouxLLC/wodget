//! Independent, auditable reference expansion of `allow_only` restrictions
//! for FG-05 evidence replay.
//!
//! Deliberately isolated from `crate::flow_contract::analysis` and
//! `flow_lower_checked`: computes `ExpectedForbidden = ProgramOutwardSinkUniverse
//! - EffectiveAllowedSelection` directly from validated [`ProgramMetadata`],
//! [`Contract`], and lowered graph [`Place`] records.
use super::Budget;
use super::schema::{
    AdapterBinding, CapabilityDecl, Location, Place, Probe, ProgramMetadata, RecordSchema,
    SchemaType, UnionSchema,
};
use crate::flow_contract::{
    contract::{Contract, Endpoint, RestrictionAllow, ResultPort, Segment},
    kernel::{Seg, Step},
    lower::{MAX_LIST_PROJECTION_PATHS, max_list_projection_depth},
    vocabulary::{
        AdapterEffect, HostEffect, LifecyclePort, OperationKind, PortRole, UnresolvedReason,
        host_adapter_effect, port_role,
    },
};
use crate::providers::host::HostAdapter;
use std::collections::{BTreeMap, BTreeSet, HashSet};

type Result<T> = std::result::Result<T, String>;

fn ensure(test: bool, why: &str) -> Result<()> {
    if test { Ok(()) } else { Err(why.into()) }
}

fn validate_schema_type_refs(
    ty: &SchemaType,
    records: &BTreeMap<&str, &RecordSchema>,
    unions: &BTreeMap<&str, &UnionSchema>,
    budget: &mut Budget,
) -> Result<()> {
    let mut stack = vec![ty];
    while let Some(cur) = stack.pop() {
        budget.charge(1, 1)?;
        match cur {
            SchemaType::Primitive => {}
            SchemaType::Record { name } => {
                ensure(
                    records.contains_key(name.as_str()),
                    "program metadata references undeclared record schema",
                )?;
            }
            SchemaType::Union { name } => {
                ensure(
                    unions.contains_key(name.as_str()),
                    "program metadata references undeclared union schema",
                )?;
            }
            SchemaType::Option { inner } => stack.push(inner),
            SchemaType::List { element } => stack.push(element),
        }
    }
    Ok(())
}

/// Validates every structural, ordering, uniqueness, adapter-classification,
/// and schema-reference invariant on [`ProgramMetadata`].
pub(crate) fn validate_program_metadata(meta: &ProgramMetadata) -> Result<()> {
    let mut budget = Budget(crate::limits::flow_replay_total_work());
    validate_program_metadata_budgeted(meta, &mut budget)
}

pub(crate) fn validate_program_metadata_budgeted(
    meta: &ProgramMetadata,
    budget: &mut Budget,
) -> Result<()> {
    budget.charge(meta.records.len().max(1), 1)?;
    let mut record_map: BTreeMap<&str, &RecordSchema> = BTreeMap::new();
    let mut prev_record: Option<&str> = None;
    for rec in &meta.records {
        budget.charge(rec.fields.len().max(1), 1)?;
        ensure(
            !rec.name.is_empty(),
            "empty record name in program metadata",
        )?;
        if let Some(prev) = prev_record {
            ensure(
                prev < rec.name.as_str(),
                "program metadata records not strictly sorted",
            )?;
        }
        prev_record = Some(rec.name.as_str());
        ensure(
            record_map.insert(rec.name.as_str(), rec).is_none(),
            "duplicate record in program metadata",
        )?;
        let mut prev_field: Option<&str> = None;
        for field in &rec.fields {
            ensure(
                !field.name.is_empty(),
                "empty field name in program metadata record",
            )?;
            if let Some(prev) = prev_field {
                ensure(
                    prev < field.name.as_str(),
                    "program metadata record fields not strictly sorted",
                )?;
            }
            prev_field = Some(field.name.as_str());
        }
    }

    budget.charge(meta.unions.len().max(1), 1)?;
    let mut union_map: BTreeMap<&str, &UnionSchema> = BTreeMap::new();
    let mut prev_union: Option<&str> = None;
    for uni in &meta.unions {
        budget.charge(uni.variants.len().max(1), 1)?;
        ensure(!uni.name.is_empty(), "empty union name in program metadata")?;
        if let Some(prev) = prev_union {
            ensure(
                prev < uni.name.as_str(),
                "program metadata unions not strictly sorted",
            )?;
        }
        prev_union = Some(uni.name.as_str());
        ensure(
            !record_map.contains_key(uni.name.as_str()),
            "program metadata type declared as both record and union",
        )?;
        ensure(
            union_map.insert(uni.name.as_str(), uni).is_none(),
            "duplicate union in program metadata",
        )?;
        let mut prev_variant: Option<&str> = None;
        for variant in &uni.variants {
            ensure(
                !variant.name.is_empty(),
                "empty variant name in program metadata union",
            )?;
            ensure(
                variant.name != "$union_tag",
                "reserved union discriminant tag in program metadata union",
            )?;
            if let Some(prev) = prev_variant {
                ensure(
                    prev < variant.name.as_str(),
                    "program metadata union variants not strictly sorted",
                )?;
            }
            prev_variant = Some(variant.name.as_str());
        }
    }

    for rec in &meta.records {
        for field in &rec.fields {
            validate_schema_type_refs(&field.ty, &record_map, &union_map, budget)?;
        }
    }
    for uni in &meta.unions {
        for variant in &uni.variants {
            if let Some(payload) = &variant.payload {
                validate_schema_type_refs(payload, &record_map, &union_map, budget)?;
            }
        }
    }

    budget.charge(meta.capabilities.len().max(1), 1)?;
    let mut cap_names: BTreeSet<&str> = BTreeSet::new();
    let mut prev_cap: Option<&str> = None;
    for cap in &meta.capabilities {
        budget.charge(1, 1)?;
        ensure(
            !cap.name.is_empty(),
            "empty capability name in program metadata",
        )?;
        if let Some(prev) = prev_cap {
            ensure(
                prev < cap.name.as_str(),
                "program metadata capabilities not strictly sorted",
            )?;
        }
        prev_cap = Some(cap.name.as_str());
        ensure(
            cap_names.insert(cap.name.as_str()),
            "duplicate capability in program metadata",
        )?;
        let kind =
            OperationKind::parse(&cap.kind).ok_or("unknown operation kind in program metadata")?;
        validate_schema_type_refs(&cap.input, &record_map, &union_map, budget)?;
        validate_schema_type_refs(&cap.output, &record_map, &union_map, budget)?;
        if kind == OperationKind::StoreWrite {
            ensure(
                cap.adapter == AdapterBinding::NonHost,
                "store_write capability cannot declare a host adapter",
            )?;
            ensure(
                cap.output == SchemaType::Primitive,
                "store_write capability must have primitive output schema",
            )?;
            let target = cap
                .store_target
                .as_deref()
                .ok_or("store_write capability missing store_target")?;
            let (store, field) = target
                .split_once('.')
                .ok_or("malformed store_target in program metadata")?;
            ensure(
                !store.is_empty() && !field.is_empty() && !field.contains('.'),
                "malformed store_target in program metadata",
            )?;
        } else {
            ensure(
                cap.store_target.is_none(),
                "non-store_write capability cannot declare store_target",
            )?;
        }
        match &cap.adapter {
            AdapterBinding::NonHost => {}
            AdapterBinding::NoOutwardEffect { adapter } => {
                let parsed = HostAdapter::parse(adapter)
                    .ok_or("unknown host adapter in program metadata")?;
                ensure(
                    host_adapter_effect(parsed) == AdapterEffect::NoOutwardEffect,
                    "program metadata no_outward_effect adapter mismatch",
                )?;
            }
            AdapterBinding::Selectable { adapter, effect } => {
                let parsed_adapter = HostAdapter::parse(adapter)
                    .ok_or("unknown host adapter in program metadata")?;
                let parsed_effect =
                    HostEffect::parse(effect).ok_or("unknown host effect in program metadata")?;
                ensure(
                    host_adapter_effect(parsed_adapter) == AdapterEffect::Selectable(parsed_effect),
                    "program metadata selectable adapter mismatch",
                )?;
            }
            AdapterBinding::OutsideContract { adapter } => {
                let parsed = HostAdapter::parse(adapter)
                    .ok_or("unknown host adapter in program metadata")?;
                ensure(
                    matches!(
                        host_adapter_effect(parsed),
                        AdapterEffect::OutsideContract(_)
                    ),
                    "program metadata outside_contract adapter mismatch",
                )?;
            }
        }
    }

    budget.charge(meta.actors.len().max(1), 1)?;
    let mut actor_grants: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut prev_actor: Option<&str> = None;
    for grant in &meta.actors {
        budget.charge(grant.uses.len().max(1), 1)?;
        ensure(
            !grant.actor.is_empty(),
            "empty actor name in program metadata",
        )?;
        if let Some(prev) = prev_actor {
            ensure(
                prev < grant.actor.as_str(),
                "program metadata actors not strictly sorted",
            )?;
        }
        prev_actor = Some(grant.actor.as_str());
        let mut prev_use: Option<&str> = None;
        let mut uses_set = BTreeSet::new();
        for cap in &grant.uses {
            if let Some(prev) = prev_use {
                ensure(
                    prev < cap.as_str(),
                    "program metadata actor uses not strictly sorted",
                )?;
            }
            prev_use = Some(cap.as_str());
            ensure(
                cap_names.contains(cap.as_str()),
                "program metadata actor grants undeclared capability",
            )?;
            uses_set.insert(cap.as_str());
        }
        actor_grants.insert(grant.actor.as_str(), uses_set);
    }

    budget.charge(meta.expected_requests.len().max(1), 1)?;
    let cap_by_name: BTreeMap<&str, &CapabilityDecl> = meta
        .capabilities
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let max_list_depth = max_list_projection_depth();
    let mut prev_req: Option<(&str, &str)> = None;
    let mut derived_store_targets: BTreeSet<&str> = BTreeSet::new();
    for req in &meta.expected_requests {
        budget.charge(
            req.inbound_ports
                .len()
                .saturating_add(req.required_list_paths.len())
                .max(1),
            1,
        )?;
        ensure(
            !req.actor.is_empty() && !req.capability.is_empty(),
            "empty actor or capability in expected_requests",
        )?;
        let key = (req.actor.as_str(), req.capability.as_str());
        if let Some(prev) = prev_req {
            ensure(
                prev < key,
                "program metadata expected_requests not strictly sorted",
            )?;
        }
        prev_req = Some(key);
        let decl = cap_by_name
            .get(req.capability.as_str())
            .copied()
            .ok_or("program metadata expected_requests names undeclared capability")?;
        ensure(
            actor_grants
                .get(req.actor.as_str())
                .is_some_and(|uses| uses.contains(req.capability.as_str())),
            "program metadata expected_requests actor lacks capability grant",
        )?;
        let kind =
            OperationKind::parse(&decl.kind).ok_or("unknown operation kind in program metadata")?;
        let mut expected_ports: Vec<&str> = LifecyclePort::ALL
            .iter()
            .filter(|port| matches!(port_role(kind, **port), PortRole::Source { .. }))
            .map(|port| port.name())
            .collect();
        expected_ports.sort_unstable();
        let mut prev_port: Option<&str> = None;
        for port in &req.inbound_ports {
            if let Some(prev) = prev_port {
                ensure(
                    prev < port.as_str(),
                    "expected_requests inbound_ports not strictly sorted",
                )?;
            }
            prev_port = Some(port.as_str());
        }
        ensure(
            req.inbound_ports.len() == expected_ports.len()
                && req
                    .inbound_ports
                    .iter()
                    .zip(&expected_ports)
                    .all(|(actual, expected)| actual.as_str() == *expected),
            "expected_requests inbound_ports contradicts capability operation kind",
        )?;
        if !req.required_list_paths.is_empty() {
            ensure(
                req.has_payload,
                "expected_requests declares required_list_paths without payload role",
            )?;
            ensure(
                req.required_list_paths.len() <= MAX_LIST_PROJECTION_PATHS,
                "expected_requests exceeds required_list_paths bound",
            )?;
            let mut prev_path: Option<&[Seg]> = None;
            for path in &req.required_list_paths {
                budget.charge(path.len().max(1), 1)?;
                ensure(
                    path.len() <= max_list_depth,
                    "expected_requests required_list_paths exceeds depth bound",
                )?;
                if let Some(prev) = prev_path {
                    ensure(
                        prev < path.as_slice(),
                        "expected_requests required_list_paths not strictly sorted",
                    )?;
                }
                prev_path = Some(path.as_slice());
                let resolved = walk_schema_to_type(&record_map, &union_map, &decl.input, path)
                    .ok_or("expected_requests required_list_paths does not walk schema")?;
                ensure(
                    matches!(resolved, SchemaType::List { .. }),
                    "expected_requests required_list_paths does not name a list",
                )?;
            }
        }
        if let Some(target) = decl.store_target.as_deref() {
            derived_store_targets.insert(target);
        }
    }

    budget.charge(
        meta.expected_effects
            .len()
            .saturating_add(meta.expected_direct_effects.len())
            .saturating_add(meta.expected_store_targets.len())
            .max(1),
        1,
    )?;

    let mut effect_set: BTreeSet<&str> = BTreeSet::new();
    let mut prev_eff: Option<&str> = None;
    for eff in &meta.expected_effects {
        ensure(
            HostEffect::parse(eff).is_some(),
            "unknown host effect in expected_effects",
        )?;
        if let Some(prev) = prev_eff {
            ensure(
                prev < eff.as_str(),
                "program metadata expected_effects not strictly sorted",
            )?;
        }
        prev_eff = Some(eff.as_str());
        effect_set.insert(eff.as_str());
    }

    let mut prev_direct: Option<&str> = None;
    for eff in &meta.expected_direct_effects {
        ensure(
            HostEffect::parse(eff).is_some(),
            "unknown host effect in expected_direct_effects",
        )?;
        if let Some(prev) = prev_direct {
            ensure(
                prev < eff.as_str(),
                "program metadata expected_direct_effects not strictly sorted",
            )?;
        }
        prev_direct = Some(eff.as_str());
        ensure(
            effect_set.contains(eff.as_str()),
            "expected_direct_effects must be a subset of expected_effects",
        )?;
    }

    let mut prev_store: Option<&str> = None;
    let mut meta_store_targets: BTreeSet<&str> = BTreeSet::new();
    for target in &meta.expected_store_targets {
        let (store, field) = target
            .split_once('.')
            .ok_or("malformed store target in expected_store_targets")?;
        ensure(
            !store.is_empty() && !field.is_empty() && !field.contains('.'),
            "malformed store target in expected_store_targets",
        )?;
        if let Some(prev) = prev_store {
            ensure(
                prev < target.as_str(),
                "program metadata expected_store_targets not strictly sorted",
            )?;
        }
        prev_store = Some(target.as_str());
        meta_store_targets.insert(target.as_str());
    }
    ensure(
        meta_store_targets == derived_store_targets,
        "expected_store_targets contradicts expected_requests store_write targets",
    )?;
    Ok(())
}

fn walk_schema_to_type<'a>(
    records: &BTreeMap<&'a str, &'a RecordSchema>,
    unions: &BTreeMap<&'a str, &'a UnionSchema>,
    root: &'a SchemaType,
    path: &[Seg],
) -> Option<&'a SchemaType> {
    let mut cur = root;
    for seg in path {
        match (cur, seg) {
            (SchemaType::Record { name }, Seg::Field(fname)) => {
                let schema = records.get(name.as_str())?;
                cur = &schema.fields.iter().find(|f| f.name == *fname)?.ty;
            }
            (SchemaType::List { element }, Seg::Each) => {
                cur = element;
            }
            (SchemaType::Option { inner }, Seg::Variant(vname)) if vname == "some" => {
                cur = inner;
            }
            (SchemaType::Union { name }, Seg::Variant(vname)) => {
                let schema = unions.get(name.as_str())?;
                let variant = schema.variants.iter().find(|v| v.name == *vname)?;
                static PRIM: SchemaType = SchemaType::Primitive;
                cur = variant.payload.as_ref().unwrap_or(&PRIM);
            }
            _ => return None,
        }
    }
    Some(cur)
}

/// Exact `Select... + Step::Whole + Wrap...` edge step sequence for one
/// `RequestPayload -> RequestListStructure` list-cardinality projection path.
pub(crate) fn list_projection_steps(path: &[Seg]) -> Vec<Step> {
    let mut steps = Vec::with_capacity(path.len() * 2 + 1);
    for seg in path {
        steps.push(Step::Select(seg.clone()));
    }
    steps.push(Step::Whole);
    for seg in path.iter().rev() {
        steps.push(Step::Wrap(seg.clone()));
    }
    steps
}

/// Independently computes the exact sorted required `RequestListStructure`
/// projection paths for `capability` from `(contract, meta)` without invoking
/// `analysis.rs` or `lower.rs`.
pub(crate) fn required_list_paths_for_capability(
    contract: &Contract,
    capabilities: &[CapabilityDecl],
    records: &[RecordSchema],
    unions: &[UnionSchema],
    capability: &str,
) -> Result<Vec<Vec<Seg>>> {
    let mut budget = Budget(crate::limits::flow_replay_total_work());
    required_list_paths_for_capability_budgeted(
        contract,
        capabilities,
        records,
        unions,
        capability,
        &mut budget,
    )
}

pub(crate) fn required_list_paths_for_capability_budgeted(
    contract: &Contract,
    capabilities: &[CapabilityDecl],
    records: &[RecordSchema],
    unions: &[UnionSchema],
    capability: &str,
    budget: &mut Budget,
) -> Result<Vec<Vec<Seg>>> {
    if contract.restrictions().is_empty() {
        return Ok(Vec::new());
    }
    budget.charge(capabilities.len().max(1), 1)?;
    let Some(decl) = capabilities.iter().find(|c| c.name == capability) else {
        return Ok(Vec::new());
    };
    budget.charge(records.len().saturating_add(unions.len()).max(1), 1)?;
    let record_map: BTreeMap<&str, &RecordSchema> =
        records.iter().map(|r| (r.name.as_str(), r)).collect();
    let union_map: BTreeMap<&str, &UnionSchema> =
        unions.iter().map(|u| (u.name.as_str(), u)).collect();
    let cap_selectable = selectable_effect(decl);
    let max_depth = max_list_projection_depth();
    let mut required: BTreeSet<Vec<Seg>> = BTreeSet::new();

    let mut seen_refs: HashSet<&str> = HashSet::new();
    let mut seen_inline: HashSet<&[String]> = HashSet::new();
    budget.charge(contract.restrictions().len().max(1), 1)?;
    for restriction in contract.restrictions() {
        let allow = match &restriction.allow {
            RestrictionAllow::Ref(id) => {
                if !seen_refs.insert(id.as_str()) {
                    continue;
                }
                restriction.effective_allow(contract)
            }
            RestrictionAllow::Inline(allow) => {
                let slice = allow.as_slice();
                if !seen_inline.insert(slice) {
                    continue;
                }
                slice
            }
        };
        budget.charge(allow.len().max(1), 1)?;
        let mut subsumed = false;
        let mut whole = false;
        let mut paths: Vec<&[Segment]> = Vec::new();
        for sink_id in allow {
            let Some(node) = contract.node(sink_id) else {
                continue;
            };
            match &node.endpoint {
                Endpoint::HostEffect { effect } if cap_selectable == Some(*effect) => {
                    subsumed = true;
                    break;
                }
                Endpoint::CapabilityArgument {
                    capability: cap_name,
                    field_path,
                } if cap_name == capability => {
                    if field_path.is_empty() {
                        whole = true;
                        break;
                    }
                    paths.push(field_path.as_slice());
                }
                _ => {}
            }
        }
        if subsumed || whole || paths.is_empty() {
            continue;
        }
        let mut all_valid = true;
        for path in &paths {
            budget.charge(path.len().max(1), 1)?;
            if walk_schema_path(&record_map, &union_map, &decl.input, path).is_err() {
                all_valid = false;
                break;
            }
        }
        if !all_valid {
            continue;
        }
        for (is_list_structure, comp_path) in
            reference_complement_paths(&record_map, &union_map, &decl.input, &paths, budget)?
        {
            if is_list_structure {
                ensure(
                    comp_path.len() <= max_depth,
                    "required list-structure projection exceeds depth bound",
                )?;
                required.insert(comp_path);
                ensure(
                    required.len() <= MAX_LIST_PROJECTION_PATHS,
                    "required list-structure projections exceed path count bound",
                )?;
            }
        }
    }
    Ok(required.into_iter().collect())
}

fn walk_schema_path<'a>(
    records: &BTreeMap<&'a str, &'a RecordSchema>,
    unions: &BTreeMap<&'a str, &'a UnionSchema>,
    root: &'a SchemaType,
    path: &[Segment],
) -> std::result::Result<(), UnresolvedReason> {
    if path.len() > crate::limits::flow_contract_path() {
        return Err(UnresolvedReason::PathNotTraversable);
    }
    let mut cur = root;
    for seg in path {
        match (cur, seg) {
            (SchemaType::Record { name }, Segment::Field(fname)) => {
                let schema = records
                    .get(name.as_str())
                    .ok_or(UnresolvedReason::PathNotTraversable)?;
                let field = schema
                    .fields
                    .iter()
                    .find(|f| f.name == *fname)
                    .ok_or(UnresolvedReason::UnknownField)?;
                cur = &field.ty;
            }
            (SchemaType::List { element }, Segment::Each) => {
                cur = element;
            }
            (SchemaType::Option { inner }, Segment::Variant(vname)) => {
                if vname == "some" {
                    cur = inner;
                } else {
                    return Err(UnresolvedReason::UnknownVariant);
                }
            }
            (SchemaType::Union { name }, Segment::Variant(vname)) => {
                let schema = unions
                    .get(name.as_str())
                    .ok_or(UnresolvedReason::PathNotTraversable)?;
                let variant = schema
                    .variants
                    .iter()
                    .find(|v| v.name == *vname)
                    .ok_or(UnresolvedReason::UnknownVariant)?;
                static PRIM: SchemaType = SchemaType::Primitive;
                cur = variant.payload.as_ref().unwrap_or(&PRIM);
            }
            (_, Segment::Each) => return Err(UnresolvedReason::NotAList),
            (
                SchemaType::List { .. } | SchemaType::Option { .. } | SchemaType::Union { .. },
                Segment::Field(_),
            ) => return Err(UnresolvedReason::UnknownField),
            (SchemaType::List { .. } | SchemaType::Record { .. }, Segment::Variant(_)) => {
                return Err(UnresolvedReason::UnknownVariant);
            }
            (SchemaType::Primitive, Segment::Field(_) | Segment::Variant(_)) => {
                return Err(UnresolvedReason::PathNotTraversable);
            }
        }
    }
    Ok(())
}

fn resolve_endpoint_with_maps(
    caps: &BTreeMap<&str, &CapabilityDecl>,
    records: &BTreeMap<&str, &RecordSchema>,
    unions: &BTreeMap<&str, &UnionSchema>,
    endpoint: &Endpoint,
) -> Option<std::result::Result<(), UnresolvedReason>> {
    match endpoint {
        Endpoint::UserInput { .. } => None,
        Endpoint::HostEffect { .. } => Some(Ok(())),
        Endpoint::CapabilityOccurrence { capability } => Some((|| {
            let decl = caps
                .get(capability.as_str())
                .copied()
                .ok_or(UnresolvedReason::UnknownCapability)?;
            let kind =
                OperationKind::parse(&decl.kind).ok_or(UnresolvedReason::PortNotOnOperationKind)?;
            if port_role(kind, LifecyclePort::Request) != PortRole::Sink {
                return Err(UnresolvedReason::PortNotOnOperationKind);
            }
            Ok(())
        })()),
        Endpoint::CapabilityArgument {
            capability,
            field_path,
        } => Some((|| {
            let decl = caps
                .get(capability.as_str())
                .copied()
                .ok_or(UnresolvedReason::UnknownCapability)?;
            let kind =
                OperationKind::parse(&decl.kind).ok_or(UnresolvedReason::PortNotOnOperationKind)?;
            if port_role(kind, LifecyclePort::Request) != PortRole::Sink {
                return Err(UnresolvedReason::PortNotOnOperationKind);
            }
            walk_schema_path(records, unions, &decl.input, field_path)
        })()),
        Endpoint::CapabilityResult {
            capability,
            port,
            field_path,
        } => Some((|| {
            let decl = caps
                .get(capability.as_str())
                .copied()
                .ok_or(UnresolvedReason::UnknownCapability)?;
            let kind =
                OperationKind::parse(&decl.kind).ok_or(UnresolvedReason::PortNotOnOperationKind)?;
            let lifecycle = match port {
                None => LifecyclePort::Result,
                Some(ResultPort::Error) => LifecyclePort::Error,
                Some(ResultPort::Item) => LifecyclePort::Item,
                Some(ResultPort::Terminal) => LifecyclePort::Terminal,
            };
            match port_role(kind, lifecycle) {
                PortRole::Source { fields: true } => {
                    walk_schema_path(records, unions, &decl.output, field_path)
                }
                PortRole::Source { fields: false } => {
                    if field_path.is_empty() {
                        Ok(())
                    } else {
                        Err(UnresolvedReason::PathNotTraversable)
                    }
                }
                PortRole::Sink | PortRole::NotSelectable | PortRole::Absent => {
                    Err(UnresolvedReason::PortNotOnOperationKind)
                }
            }
        })()),
    }
}

fn is_outward_capability(decl: &CapabilityDecl) -> bool {
    if decl.kind == OperationKind::StoreWrite.name() {
        return true;
    }
    !matches!(decl.adapter, AdapterBinding::NoOutwardEffect { .. })
}

fn selectable_effect(decl: &CapabilityDecl) -> Option<HostEffect> {
    match &decl.adapter {
        AdapterBinding::Selectable { effect, .. } => HostEffect::parse(effect),
        _ => None,
    }
}

fn to_kernel_segs(path: &[Segment]) -> Vec<Seg> {
    path.iter()
        .map(|seg| match seg {
            Segment::Field(name) => Seg::Field(name.clone()),
            Segment::Each => Seg::Each,
            Segment::Variant(name) => Seg::Variant(name.clone()),
        })
        .collect()
}

/// Computes the exact complement of `allowed_paths` over `root` schema,
/// returning sorted, deduplicated `(is_list_structure, path_segments)` pairs.
fn reference_complement_paths(
    records: &BTreeMap<&str, &RecordSchema>,
    unions: &BTreeMap<&str, &UnionSchema>,
    root: &SchemaType,
    allowed_paths: &[&[Segment]],
    budget: &mut Budget,
) -> Result<Vec<(bool, Vec<Seg>)>> {
    fn rec(
        records: &BTreeMap<&str, &RecordSchema>,
        unions: &BTreeMap<&str, &UnionSchema>,
        ty: &SchemaType,
        prefix: &mut Vec<Segment>,
        allowed_paths: &[&[Segment]],
        out: &mut Vec<(bool, Vec<Seg>)>,
        budget: &mut Budget,
    ) -> Result<()> {
        budget.charge(allowed_paths.len().max(1), 1)?;
        if allowed_paths.iter().any(|p| prefix.starts_with(p)) {
            return Ok(());
        }
        let has_deeper = allowed_paths
            .iter()
            .any(|p| p.len() > prefix.len() && p.starts_with(prefix));
        if !has_deeper {
            out.push((false, to_kernel_segs(prefix)));
            return Ok(());
        }
        match ty {
            SchemaType::Record { name } => {
                let Some(schema) = records.get(name.as_str()) else {
                    out.push((false, to_kernel_segs(prefix)));
                    return Ok(());
                };
                if schema.fields.is_empty() {
                    out.push((false, to_kernel_segs(prefix)));
                    return Ok(());
                }
                for field in &schema.fields {
                    prefix.push(Segment::Field(field.name.clone()));
                    rec(
                        records,
                        unions,
                        &field.ty,
                        prefix,
                        allowed_paths,
                        out,
                        budget,
                    )?;
                    prefix.pop();
                }
            }
            SchemaType::Union { name } => {
                let Some(schema) = unions.get(name.as_str()) else {
                    out.push((false, to_kernel_segs(prefix)));
                    return Ok(());
                };
                if schema.variants.is_empty() {
                    out.push((false, to_kernel_segs(prefix)));
                    return Ok(());
                }
                // Guard union discriminant choice whenever the union container
                // itself is not allowed, even if every variant payload is allowed.
                let mut tag_probe = to_kernel_segs(prefix);
                tag_probe.push(Seg::Variant("$union_tag".into()));
                out.push((false, tag_probe));
                static PRIM: SchemaType = SchemaType::Primitive;
                for variant in &schema.variants {
                    prefix.push(Segment::Variant(variant.name.clone()));
                    rec(
                        records,
                        unions,
                        variant.payload.as_ref().unwrap_or(&PRIM),
                        prefix,
                        allowed_paths,
                        out,
                        budget,
                    )?;
                    prefix.pop();
                }
            }
            SchemaType::Option { inner } => {
                // Guard option presence (`some` vs `null`) whenever the option
                // container itself is not allowed.
                let mut none_probe = to_kernel_segs(prefix);
                none_probe.push(Seg::Variant("none".into()));
                out.push((false, none_probe));
                prefix.push(Segment::Variant("some".into()));
                rec(records, unions, inner, prefix, allowed_paths, out, budget)?;
                prefix.pop();
            }
            SchemaType::List { element } => {
                // Guard list cardinality / conditional filtering via
                // `RequestListStructure` (`Step::Whole` projection).
                out.push((true, to_kernel_segs(prefix)));
                prefix.push(Segment::Each);
                rec(records, unions, element, prefix, allowed_paths, out, budget)?;
                prefix.pop();
            }
            SchemaType::Primitive => {
                out.push((false, to_kernel_segs(prefix)));
            }
        }
        Ok(())
    }

    let mut out = Vec::new();
    let mut prefix = Vec::new();
    rec(
        records,
        unions,
        root,
        &mut prefix,
        allowed_paths,
        &mut out,
        budget,
    )?;
    out.sort();
    out.dedup();
    Ok(out)
}

/// Pre-indexed metadata and graph-place lookup tables built once per replay so
/// endpoint resolution and repeated `allow_only` expansions do not rescan
/// metadata or places per rule.
pub(crate) struct ReferenceExpandIndex<'a> {
    cap_map: BTreeMap<&'a str, &'a CapabilityDecl>,
    record_map: BTreeMap<&'a str, &'a RecordSchema>,
    union_map: BTreeMap<&'a str, &'a UnionSchema>,
    request_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>>,
    payload_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>>,
    occurrence_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>>,
    list_structure_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>>,
    effect_nodes: BTreeMap<HostEffect, usize>,
    direct_effect_nodes: BTreeMap<HostEffect, usize>,
}

impl<'a> ReferenceExpandIndex<'a> {
    pub(crate) fn new(
        meta: &'a ProgramMetadata,
        places: &'a [Place],
        budget: &mut Budget,
    ) -> Result<Self> {
        budget.charge(
            meta.capabilities
                .len()
                .saturating_add(meta.records.len())
                .saturating_add(meta.unions.len())
                .saturating_add(places.len())
                .max(1),
            1,
        )?;
        let cap_map: BTreeMap<&'a str, &'a CapabilityDecl> = meta
            .capabilities
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();
        let record_map: BTreeMap<&'a str, &'a RecordSchema> =
            meta.records.iter().map(|r| (r.name.as_str(), r)).collect();
        let union_map: BTreeMap<&'a str, &'a UnionSchema> =
            meta.unions.iter().map(|u| (u.name.as_str(), u)).collect();
        let mut request_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>> = BTreeMap::new();
        let mut payload_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>> = BTreeMap::new();
        let mut occurrence_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>> = BTreeMap::new();
        let mut list_structure_nodes: BTreeMap<&'a str, BTreeMap<&'a str, usize>> = BTreeMap::new();
        let mut effect_nodes: BTreeMap<HostEffect, usize> = BTreeMap::new();
        let mut direct_effect_nodes: BTreeMap<HostEffect, usize> = BTreeMap::new();

        for place in places {
            match &place.location {
                Location::Request { actor, capability } => {
                    request_nodes
                        .entry(capability.as_str())
                        .or_default()
                        .insert(actor.as_str(), place.node);
                }
                Location::RequestPayload { actor, capability } => {
                    payload_nodes
                        .entry(capability.as_str())
                        .or_default()
                        .insert(actor.as_str(), place.node);
                }
                Location::RequestOccurrence { actor, capability } => {
                    occurrence_nodes
                        .entry(capability.as_str())
                        .or_default()
                        .insert(actor.as_str(), place.node);
                }
                Location::RequestListStructure { actor, capability } => {
                    list_structure_nodes
                        .entry(capability.as_str())
                        .or_default()
                        .insert(actor.as_str(), place.node);
                }
                Location::Effect { effect } => {
                    if let Some(parsed) = HostEffect::parse(effect) {
                        effect_nodes.insert(parsed, place.node);
                    }
                }
                Location::DirectEffect { effect } => {
                    if let Some(parsed) = HostEffect::parse(effect) {
                        direct_effect_nodes.insert(parsed, place.node);
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            cap_map,
            record_map,
            union_map,
            request_nodes,
            payload_nodes,
            occurrence_nodes,
            list_structure_nodes,
            effect_nodes,
            direct_effect_nodes,
        })
    }

    pub(crate) fn resolve_endpoint(
        &self,
        endpoint: &Endpoint,
        budget: &mut Budget,
    ) -> Result<Option<std::result::Result<(), UnresolvedReason>>> {
        let path_len = match endpoint {
            Endpoint::CapabilityArgument { field_path, .. }
            | Endpoint::CapabilityResult { field_path, .. } => field_path.len().max(1),
            _ => 1,
        };
        budget.charge(path_len, 1)?;
        Ok(resolve_endpoint_with_maps(
            &self.cap_map,
            &self.record_map,
            &self.union_map,
            endpoint,
        ))
    }

    pub(crate) fn expand_allow_only(
        &self,
        contract: &Contract,
        meta: &ProgramMetadata,
        allow: &[String],
        budget: &mut Budget,
    ) -> Result<BTreeSet<Probe>> {
        #[derive(Default)]
        struct CapAllowance<'c> {
            whole: bool,
            occurrence: bool,
            field_paths: Vec<&'c [Segment]>,
        }

        budget.charge(allow.len().max(1), 1)?;

        // Step 1: Parse the effective allowed sink selection.
        let mut allowed_effects: BTreeSet<HostEffect> = BTreeSet::new();
        let mut allowed_caps: BTreeMap<&str, CapAllowance<'_>> = BTreeMap::new();
        let mut explicit_effect_caps: BTreeSet<HostEffect> = BTreeSet::new();

        for sink_id in allow {
            let node = contract
                .node(sink_id)
                .ok_or("allow_only restriction names unknown contract node")?;
            match &node.endpoint {
                Endpoint::HostEffect { effect } => {
                    allowed_effects.insert(*effect);
                }
                Endpoint::CapabilityArgument {
                    capability,
                    field_path,
                } => {
                    budget.charge(field_path.len().max(1), 1)?;
                    let decl = self
                        .cap_map
                        .get(capability.as_str())
                        .copied()
                        .ok_or("allow_only restriction names undeclared capability")?;
                    walk_schema_path(&self.record_map, &self.union_map, &decl.input, field_path)
                        .map_err(
                            |_| "allow_only restriction names invalid capability field path",
                        )?;
                    let entry = allowed_caps.entry(capability.as_str()).or_default();
                    if field_path.is_empty() {
                        entry.whole = true;
                        entry.occurrence = true;
                    } else {
                        entry.field_paths.push(field_path.as_slice());
                    }
                    if let Some(effect) = selectable_effect(decl) {
                        explicit_effect_caps.insert(effect);
                    }
                }
                Endpoint::CapabilityOccurrence { capability } => {
                    let decl = self
                        .cap_map
                        .get(capability.as_str())
                        .copied()
                        .ok_or("allow_only restriction names undeclared capability")?;
                    allowed_caps
                        .entry(capability.as_str())
                        .or_default()
                        .occurrence = true;
                    if let Some(effect) = selectable_effect(decl) {
                        explicit_effect_caps.insert(effect);
                    }
                }
                _ => return Err("allow_only restriction names non-sink endpoint".into()),
            }
        }

        // Step 2: Compute ExpectedForbidden = ProgramOutwardSinkUniverse - EffectiveAllowedSelection
        // as a canonical, duplicate-free sorted set of probes.
        budget.charge(meta.capabilities.len().max(1), 1)?;
        let mut forbidden: BTreeSet<Probe> = BTreeSet::new();

        for decl in &meta.capabilities {
            if !is_outward_capability(decl) {
                continue;
            }
            if selectable_effect(decl).is_some_and(|eff| allowed_effects.contains(&eff)) {
                continue;
            }
            match allowed_caps.get(decl.name.as_str()) {
                None => {
                    if let Some(actors) = self.request_nodes.get(decl.name.as_str()) {
                        budget.charge(actors.len().max(1), 1)?;
                        for &node in actors.values() {
                            forbidden.insert(Probe {
                                node,
                                path: Vec::new(),
                            });
                        }
                    }
                }
                Some(allowance) if allowance.whole => {}
                Some(allowance) => {
                    if !allowance.occurrence
                        && let Some(actors) = self.occurrence_nodes.get(decl.name.as_str())
                    {
                        budget.charge(actors.len().max(1), 1)?;
                        for &node in actors.values() {
                            forbidden.insert(Probe {
                                node,
                                path: Vec::new(),
                            });
                        }
                    }
                    if allowance.field_paths.is_empty() {
                        if let Some(actors) = self.payload_nodes.get(decl.name.as_str()) {
                            budget.charge(actors.len().max(1), 1)?;
                            for &node in actors.values() {
                                forbidden.insert(Probe {
                                    node,
                                    path: Vec::new(),
                                });
                            }
                        }
                    } else {
                        let complement = reference_complement_paths(
                            &self.record_map,
                            &self.union_map,
                            &decl.input,
                            &allowance.field_paths,
                            budget,
                        )?;
                        for (is_list_structure, comp_path) in complement {
                            let actors = if is_list_structure {
                                self.list_structure_nodes.get(decl.name.as_str())
                            } else {
                                self.payload_nodes.get(decl.name.as_str())
                            };
                            if let Some(actors) = actors {
                                budget.charge(actors.len().max(1), 1)?;
                                for &node in actors.values() {
                                    forbidden.insert(Probe {
                                        node,
                                        path: comp_path.clone(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // Disallowed host effects (`Effect` when no capability for that effect is
        // explicitly allowed; `DirectEffect` when a capability for that effect is
        // explicitly allowed so direct bypasses stay forbidden without falsely
        // flagging the allowed capability).
        for &effect in HostEffect::ALL {
            if !allowed_effects.contains(&effect) {
                let node = if explicit_effect_caps.contains(&effect) {
                    self.direct_effect_nodes.get(&effect).copied()
                } else {
                    self.effect_nodes.get(&effect).copied()
                };
                if let Some(node) = node {
                    forbidden.insert(Probe {
                        node,
                        path: Vec::new(),
                    });
                }
            }
        }

        Ok(forbidden)
    }
}

/// Independently reconstructs the exact forbidden probe set for one resolved
/// `allow_only` restriction from validated [`ProgramMetadata`], [`Contract`],
/// and graph [`Place`] records.
pub fn expand_allow_only_reference(
    contract: &Contract,
    meta: &ProgramMetadata,
    places: &[Place],
    allow: &[String],
) -> Result<Vec<Probe>> {
    let mut budget = Budget(crate::limits::flow_replay_total_work());
    validate_program_metadata_budgeted(meta, &mut budget)?;
    let index = ReferenceExpandIndex::new(meta, places, &mut budget)?;
    Ok(index
        .expand_allow_only(contract, meta, allow, &mut budget)?
        .into_iter()
        .collect())
}
