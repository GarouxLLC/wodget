//! Independent, auditable reference expansion of `allow_only` restrictions
//! for FG-05 evidence replay.
//!
//! Deliberately isolated from `crate::flow_contract::analysis` and
//! `flow_lower_checked`: computes `ExpectedForbidden = ProgramOutwardSinkUniverse
//! - EffectiveAllowedSelection` directly from validated [`ProgramMetadata`],
//! [`Contract`], and lowered graph [`Place`] records.
use super::schema::{
    AdapterBinding, CapabilityDecl, Location, Place, Probe, ProgramMetadata, RecordSchema,
    SchemaType, UnionSchema,
};
use crate::flow_contract::{
    contract::{Contract, Endpoint, ResultPort, Segment},
    kernel::Seg,
    vocabulary::{
        AdapterEffect, HostEffect, LifecyclePort, OperationKind, PortRole, UnresolvedReason,
        host_adapter_effect, port_role,
    },
};
use crate::providers::host::HostAdapter;
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, String>;

fn ensure(test: bool, why: &str) -> Result<()> {
    if test { Ok(()) } else { Err(why.into()) }
}

fn validate_schema_type_refs(
    ty: &SchemaType,
    records: &BTreeMap<&str, &RecordSchema>,
    unions: &BTreeMap<&str, &UnionSchema>,
) -> Result<()> {
    let mut stack = vec![ty];
    while let Some(cur) = stack.pop() {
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
    let mut record_map: BTreeMap<&str, &RecordSchema> = BTreeMap::new();
    let mut prev_record: Option<&str> = None;
    for rec in &meta.records {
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

    let mut union_map: BTreeMap<&str, &UnionSchema> = BTreeMap::new();
    let mut prev_union: Option<&str> = None;
    for uni in &meta.unions {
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
            validate_schema_type_refs(&field.ty, &record_map, &union_map)?;
        }
    }
    for uni in &meta.unions {
        for variant in &uni.variants {
            if let Some(payload) = &variant.payload {
                validate_schema_type_refs(payload, &record_map, &union_map)?;
            }
        }
    }

    let mut cap_names: BTreeSet<&str> = BTreeSet::new();
    let mut prev_cap: Option<&str> = None;
    for cap in &meta.capabilities {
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
        validate_schema_type_refs(&cap.input, &record_map, &union_map)?;
        validate_schema_type_refs(&cap.output, &record_map, &union_map)?;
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

    let mut prev_actor: Option<&str> = None;
    for grant in &meta.actors {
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
        }
    }
    Ok(())
}

/// Whether `ty` contains a [`SchemaType::List`] reachable within `max_depth`
/// steps (matching `lower::wire_list_structure_projections`).
pub(crate) fn schema_has_list_within_depth(
    meta: &ProgramMetadata,
    ty: &SchemaType,
    max_depth: usize,
) -> bool {
    let records: BTreeMap<&str, &RecordSchema> =
        meta.records.iter().map(|r| (r.name.as_str(), r)).collect();
    let unions: BTreeMap<&str, &UnionSchema> =
        meta.unions.iter().map(|u| (u.name.as_str(), u)).collect();
    fn rec<'a>(
        records: &BTreeMap<&'a str, &'a RecordSchema>,
        unions: &BTreeMap<&'a str, &'a UnionSchema>,
        ty: &'a SchemaType,
        depth: usize,
        max_depth: usize,
        visiting: &mut BTreeSet<&'a str>,
    ) -> bool {
        if depth > max_depth {
            return false;
        }
        match ty {
            SchemaType::List { .. } => true,
            SchemaType::Option { inner } => {
                depth < max_depth && rec(records, unions, inner, depth + 1, max_depth, visiting)
            }
            SchemaType::Record { name } => {
                if depth >= max_depth || !visiting.insert(name.as_str()) {
                    return false;
                }
                let found = records.get(name.as_str()).is_some_and(|schema| {
                    schema
                        .fields
                        .iter()
                        .any(|f| rec(records, unions, &f.ty, depth + 1, max_depth, visiting))
                });
                visiting.remove(name.as_str());
                found
            }
            SchemaType::Union { name } => {
                if depth >= max_depth || !visiting.insert(name.as_str()) {
                    return false;
                }
                let found = unions.get(name.as_str()).is_some_and(|schema| {
                    schema.variants.iter().any(|v| {
                        v.payload.as_ref().is_some_and(|p| {
                            rec(records, unions, p, depth + 1, max_depth, visiting)
                        })
                    })
                });
                visiting.remove(name.as_str());
                found
            }
            SchemaType::Primitive => false,
        }
    }
    let mut visiting = BTreeSet::new();
    rec(&records, &unions, ty, 0, max_depth, &mut visiting)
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

/// Independently checks endpoint resolution for capability and host-effect
/// endpoints against validated [`ProgramMetadata`]. Returns `None` for
/// `UserInput` (which depends on view input-site lowering).
pub(crate) fn resolve_endpoint_from_metadata(
    meta: &ProgramMetadata,
    endpoint: &Endpoint,
) -> Option<std::result::Result<(), UnresolvedReason>> {
    let caps: BTreeMap<&str, &CapabilityDecl> = meta
        .capabilities
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let records: BTreeMap<&str, &RecordSchema> =
        meta.records.iter().map(|r| (r.name.as_str(), r)).collect();
    let unions: BTreeMap<&str, &UnionSchema> =
        meta.unions.iter().map(|u| (u.name.as_str(), u)).collect();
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
            walk_schema_path(&records, &unions, &decl.input, field_path)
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
                    walk_schema_path(&records, &unions, &decl.output, field_path)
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
) -> Vec<(bool, Vec<Seg>)> {
    fn rec(
        records: &BTreeMap<&str, &RecordSchema>,
        unions: &BTreeMap<&str, &UnionSchema>,
        ty: &SchemaType,
        prefix: &mut Vec<Segment>,
        allowed_paths: &[&[Segment]],
        out: &mut Vec<(bool, Vec<Seg>)>,
    ) {
        if allowed_paths.iter().any(|p| prefix.starts_with(p)) {
            return;
        }
        let has_deeper = allowed_paths
            .iter()
            .any(|p| p.len() > prefix.len() && p.starts_with(prefix));
        if !has_deeper {
            out.push((false, to_kernel_segs(prefix)));
            return;
        }
        match ty {
            SchemaType::Record { name } => {
                let Some(schema) = records.get(name.as_str()) else {
                    out.push((false, to_kernel_segs(prefix)));
                    return;
                };
                if schema.fields.is_empty() {
                    out.push((false, to_kernel_segs(prefix)));
                    return;
                }
                for field in &schema.fields {
                    prefix.push(Segment::Field(field.name.clone()));
                    rec(records, unions, &field.ty, prefix, allowed_paths, out);
                    prefix.pop();
                }
            }
            SchemaType::Union { name } => {
                let Some(schema) = unions.get(name.as_str()) else {
                    out.push((false, to_kernel_segs(prefix)));
                    return;
                };
                if schema.variants.is_empty() {
                    out.push((false, to_kernel_segs(prefix)));
                    return;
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
                    );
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
                rec(records, unions, inner, prefix, allowed_paths, out);
                prefix.pop();
            }
            SchemaType::List { element } => {
                // Guard list cardinality / conditional filtering via
                // `RequestListStructure` (`Step::Whole` projection).
                out.push((true, to_kernel_segs(prefix)));
                prefix.push(Segment::Each);
                rec(records, unions, element, prefix, allowed_paths, out);
                prefix.pop();
            }
            SchemaType::Primitive => {
                out.push((false, to_kernel_segs(prefix)));
            }
        }
    }

    let mut out = Vec::new();
    let mut prefix = Vec::new();
    rec(records, unions, root, &mut prefix, allowed_paths, &mut out);
    out.sort();
    out.dedup();
    out
}

pub(crate) fn expand_allow_only_validated(
    contract: &Contract,
    meta: &ProgramMetadata,
    places: &[Place],
    allow: &[String],
) -> Result<Vec<Probe>> {
    #[derive(Default)]
    struct CapAllowance<'a> {
        whole: bool,
        occurrence: bool,
        field_paths: Vec<&'a [Segment]>,
    }

    let cap_map: BTreeMap<&str, &CapabilityDecl> = meta
        .capabilities
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    let record_map: BTreeMap<&str, &RecordSchema> =
        meta.records.iter().map(|r| (r.name.as_str(), r)).collect();
    let union_map: BTreeMap<&str, &UnionSchema> =
        meta.unions.iter().map(|u| (u.name.as_str(), u)).collect();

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
                let decl = cap_map
                    .get(capability.as_str())
                    .copied()
                    .ok_or("allow_only restriction names undeclared capability")?;
                walk_schema_path(&record_map, &union_map, &decl.input, field_path)
                    .map_err(|_| "allow_only restriction names invalid capability field path")?;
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
                let decl = cap_map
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

    // Step 2: Index actor-specific graph places in canonical actor order.
    let mut request_nodes: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut payload_nodes: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut occurrence_nodes: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut list_structure_nodes: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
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

    // Step 3: Compute ExpectedForbidden = ProgramOutwardSinkUniverse - EffectiveAllowedSelection
    // as a canonical, duplicate-free sorted set of probes.
    let mut forbidden: BTreeSet<Probe> = BTreeSet::new();
    let mut push_probe = |node: usize, path: Vec<Seg>| {
        forbidden.insert(Probe { node, path });
    };

    for decl in &meta.capabilities {
        if !is_outward_capability(decl) {
            continue;
        }
        if selectable_effect(decl).is_some_and(|eff| allowed_effects.contains(&eff)) {
            continue;
        }
        match allowed_caps.get(decl.name.as_str()) {
            None => {
                if let Some(actors) = request_nodes.get(decl.name.as_str()) {
                    for &node in actors.values() {
                        push_probe(node, Vec::new());
                    }
                }
            }
            Some(allowance) if allowance.whole => {}
            Some(allowance) => {
                if !allowance.occurrence
                    && let Some(actors) = occurrence_nodes.get(decl.name.as_str())
                {
                    for &node in actors.values() {
                        push_probe(node, Vec::new());
                    }
                }
                if allowance.field_paths.is_empty() {
                    if let Some(actors) = payload_nodes.get(decl.name.as_str()) {
                        for &node in actors.values() {
                            push_probe(node, Vec::new());
                        }
                    }
                } else {
                    let complement = reference_complement_paths(
                        &record_map,
                        &union_map,
                        &decl.input,
                        &allowance.field_paths,
                    );
                    for (is_list_structure, comp_path) in complement {
                        let actors = if is_list_structure {
                            list_structure_nodes.get(decl.name.as_str())
                        } else {
                            payload_nodes.get(decl.name.as_str())
                        };
                        if let Some(actors) = actors {
                            for &node in actors.values() {
                                push_probe(node, comp_path.clone());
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
                direct_effect_nodes.get(&effect).copied()
            } else {
                effect_nodes.get(&effect).copied()
            };
            if let Some(node) = node {
                push_probe(node, Vec::new());
            }
        }
    }

    Ok(forbidden.into_iter().collect())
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
    validate_program_metadata(meta)?;
    expand_allow_only_validated(contract, meta, places, allow)
}
