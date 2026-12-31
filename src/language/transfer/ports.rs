//! Intersect the post-specialization source, exact actor grant and supplier.
//! A compatible signature alone never determines an operation's role.
use super::{
    Design, Resolved,
    admission::{Plan, Profile},
    selection,
};
use crate::{
    Diagnostic,
    ast::*,
    check::{self, err},
    language::{self, authority, schema_policy},
    values::Scalar,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    schema_version: u32,
    pub actor: String,
    pub purpose: String,
    pub ports: BTreeMap<String, Port>,
    pub records: BTreeMap<String, BTreeMap<String, String>>,
    pub scalars: BTreeMap<String, Scalar>,
    unions: BTreeMap<String, BTreeMap<String, Option<String>>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Port {
    pub input: String,
    pub output: String,
    pub kind: Kind,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Kind {
    Select { file: String, multiple: bool },
    Upload { file: String, send_name: bool },
    Release,
    Read,
    Save,
    Control(OperationKind),
}

fn mismatch() -> Diagnostic {
    err(
        "TRANSFER_PORT",
        "expected exact operation, local path, portable fields and supplier binding",
    )
}

impl Policy {
    fn schemas(&self, p: &Program, names: &BTreeMap<String, String>) -> Result<(), Diagnostic> {
        let label = |ty: &Type| schema_policy::type_name(ty, names);
        let named = |n: &String| label(&Type::Record(n.clone()));
        let mut unique = BTreeSet::new();
        for r in &p.records {
            let key = named(&r.name);
            let fields: BTreeMap<_, _> = r
                .fields
                .iter()
                .map(|f| (f.name.clone(), label(&f.ty)))
                .collect();
            if !unique.insert(key.clone())
                || fields.len() != r.fields.len()
                || self.records.get(&key) != Some(&fields)
            {
                return Err(err(
                    "TRANSFER_PORT",
                    format!("record {key} differs from the approved field paths"),
                )
                .at_span(r.span));
            }
        }
        for u in &p.unions {
            let key = named(&u.name);
            let fields: BTreeMap<_, _> = u
                .variants
                .iter()
                .map(|(n, t)| (n.clone(), t.as_ref().map(label)))
                .collect();
            if !unique.insert(key.clone())
                || fields.len() != u.variants.len()
                || self.unions.get(&key) != Some(&fields)
            {
                return Err(mismatch().at_span(u.span));
            }
        }
        for (n, s) in &p.scalars {
            let key = named(n);
            if !unique.insert(key.clone()) || !s.valid() || self.scalars.get(&key) != Some(s) {
                return Err(mismatch());
            }
        }
        if self.records.len() != p.records.len()
            || self.scalars.len() != p.scalars.len()
            || self.unions.len() != p.unions.len()
        {
            return Err(mismatch());
        }
        Ok(())
    }

    fn bounded_text(&self, ty: &str, max: u32) -> bool {
        matches!(self.scalars.get(ty),Some(Scalar::Text{max_utf8_bytes,..}) if *max_utf8_bytes<=max as usize)
    }

    fn bind(&self, plan: &Plan) -> Result<Option<String>, Diagnostic> {
        let mut seen = BTreeSet::new();
        let mut bind = |actor: &str, purpose: &str, op: &str| {
            if actor != self.actor || purpose != self.purpose || !seen.insert(op.to_owned()) {
                return Err(mismatch());
            }
            self.ports.get(op).ok_or_else(mismatch)
        };
        let mut selection = None;
        let mut read = false;
        let mut save = false;
        for profile in &plan.local.profiles {
            if let Profile::Selection {
                actor,
                purpose,
                picker,
                release,
                multiple,
                limits,
                ..
            } = profile
            {
                if selection.is_some() {
                    return Err(mismatch());
                }
                selection = Some((picker, limits.max_file_bytes));
                let port = bind(actor, purpose, picker)?;
                let Kind::Select {
                    file,
                    multiple: approved,
                } = &port.kind
                else {
                    return Err(mismatch());
                };
                let row = if *multiple {
                    port.output
                        .strip_prefix("list<")
                        .and_then(|s| s.strip_suffix('>'))
                        .ok_or_else(mismatch)?
                } else {
                    &port.output
                };
                let fields = self.records.get(row).ok_or_else(mismatch)?;
                if approved != multiple
                    || self.records.get(&port.input)
                        != Some(&BTreeMap::from([("multiple".into(), "bool".into())]))
                    || fields.get(file).is_none_or(|s| s != "local::file")
                    || fields.iter().any(|(k, v)| {
                        k != file
                            && !matches!(
                                (k.as_str(), v.as_str()),
                                ("size", "number")
                                    | ("selection_id" | "name" | "media_type", "text")
                            )
                    })
                {
                    return Err(mismatch());
                }
                if let Some(name) = release {
                    let port = bind(actor, purpose, name)?;
                    if !matches!(port.kind, Kind::Release)
                        || port.input != "local::file"
                        || !self
                            .records
                            .get(&port.output)
                            .is_some_and(BTreeMap::is_empty)
                    {
                        return Err(mismatch());
                    }
                }
            }
        }
        for profile in &plan.local.profiles {
            match profile {
                Profile::Selection { .. } => (),
                Profile::Read {
                    actor,
                    purpose,
                    picker,
                    read: name,
                    text_type,
                    limits,
                } => {
                    let port = bind(actor, purpose, name)?;
                    if read
                        || !matches!(port.kind, Kind::Read)
                        || port.input != "local::file"
                        || &port.output != text_type
                        || !self.bounded_text(text_type, limits.max_file_bytes)
                        || !selection
                            .is_some_and(|(n, max)| n == picker && limits.max_file_bytes <= max)
                    {
                        return Err(mismatch());
                    }
                    read = true;
                }
                Profile::Save {
                    actor,
                    purpose,
                    save: name,
                    text_type,
                    limits,
                } => {
                    let port = bind(actor, purpose, name)?;
                    if save
                        || !matches!(port.kind, Kind::Save)
                        || !self.bounded_text(text_type, limits.max_save_bytes)
                        || self.records.get(&port.input)
                            != Some(&BTreeMap::from([
                                ("name".into(), "text".into()),
                                ("content".into(), text_type.clone()),
                            ]))
                        || self.records.get(&port.output)
                            != Some(&BTreeMap::from([("requested".into(), "bool".into())]))
                    {
                        return Err(mismatch());
                    }
                    save = true;
                }
            }
        }
        for (name, remote) in &plan.network {
            let port = bind(&remote.actor, &remote.purpose, name)?;
            let input = self.records.get(&port.input).ok_or_else(mismatch)?;
            let mut fields = input.keys().cloned().collect::<BTreeSet<_>>();
            match &port.kind {
                Kind::Upload { file, send_name } => {
                    let (picker, max) = selection.ok_or_else(mismatch)?;
                    if remote.picker.as_ref() != Some(picker)
                        || remote.protocol.is_control()
                        || input.get(file).is_none_or(|s| s != "local::file")
                        || !fields.remove(file)
                    {
                        return Err(mismatch());
                    }
                    remote.protocol.validate(&fields, *send_name)?;
                    if remote
                        .protocol
                        .max_upload_bytes()
                        .is_none_or(|n| n < u64::from(max))
                    {
                        return Err(mismatch());
                    }
                }
                Kind::Control(OperationKind::Mutation | OperationKind::Query)
                    if remote.picker.is_none() && remote.protocol.is_control() =>
                {
                    remote.protocol.validate(&fields, false)?;
                }
                _ => return Err(mismatch()),
            }
        }
        if seen.len() != self.ports.len() {
            return Err(mismatch());
        }
        Ok(selection.map(|(n, _)| n.clone()))
    }
}

pub(super) fn resolve(
    program: &Program,
    policy: &Policy,
    plan: &Plan,
) -> Result<Resolved, Diagnostic> {
    let mut p = program.clone();
    p.native_profile = true;
    if language::generics::present(&p) {
        let (concrete, mut bodies) = language::generics::expand(&p)?;
        language::formatting::prepare(&mut bodies, None)?;
        language::generics::check_bodies(&bodies, &crate::backends::web::native::TARGET)?;
        p = language::behaviors::lower(concrete)?;
    }
    language::formatting::prepare(&mut p, None)?;
    let [actor] = p.actors.as_slice() else {
        return Err(err(
            "TRANSFER_POLICY",
            "one actor per transfer review is supported",
        ));
    };
    if policy.schema_version != 4
        || policy.purpose.is_empty()
        || policy.purpose.len() > 64
        || !policy
            .purpose
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || actor.name != policy.actor
        || !actor.reads.is_empty()
        || actor.uses.len() != policy.ports.len()
        || !actor
            .uses
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .eq(policy.ports.keys())
        || p.operations.len() != policy.ports.len()
        || policy.ports.len() > 32
    {
        return Err(err(
            "TRANSFER_POLICY",
            "expected policy 4 with an exact owner, purpose and operation grants",
        )
        .at_span(actor.span));
    }
    let names = schema_policy::names(&p);
    policy.schemas(&p, &names)?;
    let picker = policy.bind(plan)?;
    let handler = picker
        .as_ref()
        .map(|n| selection::validate(&p, actor, n))
        .transpose()?;
    if !actor.resources.is_empty()
        || !actor.interactions.is_empty()
        || !actor.references.is_empty()
        || !actor.behavior_scopes.is_empty()
        || !p.behaviors.is_empty()
        || !p.components.is_empty()
        || !p.data.is_empty()
        || !p.capabilities.is_empty()
        || !p.queries.is_empty()
        || p.host_contract.is_some()
    {
        return Err(err(
            "TRANSFER_FLOW",
            "unmodeled automatic, shared or host effect in transfer review",
        )
        .at_span(actor.span));
    }
    check::unique(
        actor
            .state
            .iter()
            .map(|s| s.field.name.as_str())
            .chain(actor.derived.iter().map(|d| d.name.as_str()))
            .chain(actor.actions.iter().map(|a| a.name.as_str())),
        "actor member",
    )?;
    let base = check::Policy {
        schema_version: 3,
        document: None,
        formatting: None,
        scalars: p.scalars.clone(),
        unions: BTreeMap::new(),
        data: BTreeMap::new(),
        capabilities: BTreeMap::new(),
        records: BTreeMap::new(),
        operations: BTreeMap::new(),
        actors: BTreeMap::from([(
            policy.actor.clone(),
            check::ActorPolicy {
                reads: vec![],
                uses: actor.uses.clone(),
            },
        )]),
        providers: BTreeMap::new(),
    };
    let mut authority = authority::Authority::from(&base);
    for op in &p.operations {
        let grant = policy.ports.get(&op.name).ok_or_else(mismatch)?;
        let kind = match grant.kind {
            Kind::Control(k) => k,
            _ => OperationKind::Mutation,
        };
        if kind != op.kind
            || op.host.is_some()
            || !op.invalidates.is_empty()
            || grant.input != schema_policy::type_name(&op.input, &names)
            || grant.output != schema_policy::type_name(&op.output, &names)
            || authority
                .operations
                .insert(
                    op.name.clone(),
                    authority::Operation {
                        kind,
                        input: op.input.clone(),
                        output: op.output.clone(),
                        invalidates: vec![],
                    },
                )
                .is_some()
        {
            return Err(mismatch().at_span(op.span));
        }
    }
    let trial = Design {
        ports: Some(&authority.operations),
        picker: picker
            .as_ref()
            .zip(handler.as_deref())
            .map(|(n, h)| (policy.actor.as_str(), h, &authority.operations[n].output)),
        ..Default::default()
    };
    let resolved = super::resolve(&mut p, &authority, trial)?;
    for op in &p.operations {
        // Even an exact source/policy match cannot let a provider mint a handle.
        if !matches!(policy.ports[&op.name].kind, Kind::Select { .. }) {
            super::portable(&p, &op.output, op.span, "non-picker result")?;
        }
        match &policy.ports[&op.name].kind {
            Kind::Upload { file, .. } => {
                let Type::Record(name) = &op.input else {
                    return Err(mismatch());
                };
                let r = p
                    .records
                    .iter()
                    .find(|r| &r.name == name)
                    .ok_or_else(mismatch)?;
                for f in &r.fields {
                    if f.name != *file {
                        language::schemas::transfer_wire(&p, &f.ty)
                            .map_err(|e| e.with_fallback_span(f.span))?;
                    }
                }
            }
            Kind::Control(_) | Kind::Save => {
                language::schemas::transfer_wire(&p, &op.input)
                    .map_err(|e| e.with_fallback_span(op.span))?;
            }
            _ => (),
        }
    }
    Ok(resolved)
}
