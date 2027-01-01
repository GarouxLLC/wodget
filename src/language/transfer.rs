//! Source-level transfer locality. The design pass discards all typed IR.
//! It has no path to Checked, provider admission, serialization or dispatch.
use super::{ast::*, authority::Authority};
use crate::Diagnostic;
use std::collections::BTreeMap;

mod admission;
mod flow;
mod ports;
mod selection;
mod transport;
pub use admission::{
    Requirements, ReviewedProgram, check, requirements, reviewed_binding, reviewed_program,
};
pub use transfer_core as model;
pub use transport::ReviewedRoute;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Locality(bool);

impl Locality {
    pub const FILE: Self = Self(true);

    pub fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }
    pub fn any(self) -> bool {
        self.0
    }
    pub fn reject(self, place: &str, span: Span) -> Result<(), Diagnostic> {
        if !self.any() {
            return Ok(());
        }
        Err(crate::check::err(
            "TRANSFER_LOCAL_ESCAPE",
            format!("{place} cannot contain local::file. Project portable metadata first"),
        )
        .at_span(span))
    }
}

fn locality(p: &Program, ty: &Type) -> Locality {
    summarize(ty, |name| {
        p.local_records.get(name).copied().unwrap_or_default()
    })
}

fn summarize(mut ty: &Type, named: impl Fn(&str) -> Locality) -> Locality {
    loop {
        match ty {
            Type::Local(LocalKind::File) => return Locality::FILE,
            Type::Record(n) => return named(n),
            Type::Option(t)
            | Type::List(t)
            | Type::Outcome(t)
            | Type::Patch(t)
            | Type::Form(t)
            | Type::Submission(t)
            | Type::Issue(t)
            | Type::Flags(t)
            | Type::Snapshot(t)
            | Type::QueryEntry(t) => ty = t,
            Type::Application(_)
            | Type::Abstract(..)
            | Type::Asset(_)
            | Type::ElementRef(_)
            | Type::Anchor
            | Type::Text
            | Type::Number
            | Type::Bool
            | Type::Null
            | Type::Never => return Locality::default(),
        }
    }
}

/// Follow one already-classified edge per level. Do this only on
/// failure so a shared record graph never expands into a tree of strings.
pub(super) fn reject_paths<'a>(
    local: Locality,
    ty: &'a Type,
    place: &str,
    span: Span,
    named: impl Fn(&str) -> Locality,
    record: impl Fn(&str) -> Option<&'a Record>,
) -> Result<(), Diagnostic> {
    if !local.any() {
        return Ok(());
    }
    let mut cursor = ty;
    let mut path = String::new();
    for _ in 0..=crate::limits::schema_depth() {
        match cursor {
            Type::List(inner) => {
                path.push_str("[]");
                cursor = inner;
            }
            Type::Option(inner) | Type::Outcome(inner) => cursor = inner,
            Type::Record(name) => {
                let Some(field) = record(name)
                    .and_then(|r| r.fields.iter().find(|f| summarize(&f.ty, &named).any()))
                else {
                    break;
                };
                if path.is_empty() {
                    path.push_str(name);
                }
                path.push('.');
                path.push_str(&field.name);
                cursor = &field.ty;
            }
            _ => break,
        }
        if path.len() > 160 {
            path = path.chars().take(160).collect();
            path.push('…');
            break;
        }
    }
    if path.is_empty() {
        return local.reject(place, span);
    }
    local.reject(&format!("{place} ({path})"), span)
}

pub(super) fn portable(p: &Program, ty: &Type, span: Span, place: &str) -> Result<(), Diagnostic> {
    if p.local_type_span.is_none() {
        return Ok(());
    }
    reject_paths(
        locality(p, ty),
        ty,
        place,
        span,
        |name| p.local_records.get(name).copied().unwrap_or_default(),
        |name| p.records.iter().find(|r| r.name == name),
    )
}

pub(super) fn argument(p: &Program, name: &str, ty: &Type, span: Span) -> Result<(), Diagnostic> {
    if p.local_type_span.is_none()
        || !locality(p, ty).any()
        || matches!(
            name,
            "length" | "has_value" | "value_or" | "item_at" | "take" | "drop"
        )
        || p.functions.iter().any(|f| f.name == name)
    {
        return Ok(());
    }
    portable(p, ty, span, name)
}

pub(super) fn profile() -> Diagnostic {
    crate::check::err(
        "TRANSFER_PROFILE",
        "local types require web-uix-1 with transfer.local.v1, which is unavailable for emission",
    )
}

/// Only the non-emitting pass supplies independently matched signatures.
#[derive(Default)]
pub(super) struct Design<'a> {
    pub records: BTreeMap<String, Locality>,
    ports: Option<&'a BTreeMap<String, super::authority::Operation>>,
    picker: Option<(&'a str, &'a str, &'a Type)>,
}

impl Design<'_> {
    pub fn port(&self, p: &Program, op: &Operation) -> Result<(), Diagnostic> {
        let Some(ports) = self.ports else {
            return Err(profile().at_span(p.local_type_span.unwrap_or(op.span)));
        };
        if ports.get(&op.name).is_some_and(|expected| {
            expected.kind == op.kind
                && expected.input == op.input
                && expected.output == op.output
                && op.invalidates.is_empty()
        }) {
            return Ok(());
        }
        Err(crate::check::err(
            "TRANSFER_PORT",
            format!("{} has no matching local port", op.name),
        )
        .at_span(op.span))
    }
    pub fn picker_handler(&self, a: &Actor, action: &Action, param: &Parameter) -> bool {
        self.picker.is_some_and(|(owner, handler, result)| {
            a.name == owner
                && action.name == handler
                && action.parameters.len() == 1
                && matches!(&param.ty, Type::Outcome(inner) if inner.as_ref() == result)
        })
    }
}

fn empty(p: &Program, ty: &Type, value: &Value) -> bool {
    if !locality(p, ty).any() {
        return true;
    }
    match (ty, value) {
        (Type::Option(_), Value::Null) => true,
        (Type::List(_), Value::List(items)) => items.is_empty(),
        (Type::Record(name), Value::Object(values)) => {
            p.records.iter().find(|r| &r.name == name).is_some_and(|r| {
                r.fields
                    .iter()
                    .all(|f| values.get(&f.name).is_some_and(|v| empty(p, &f.ty, v)))
            })
        }
        _ => false,
    }
}

pub(super) fn classify(p: &mut Program, mut trial: Design<'_>) -> Result<(), Diagnostic> {
    super::schemas::validate_graph(
        p,
        &mut |_| Ok(crate::providers::InputPort::Portable),
        Some(&mut trial),
    )?;
    p.local_records = trial.records;
    Ok(())
}

fn inspect(p: &mut Program, policy: &Authority<'_>, trial: Design<'_>) -> Result<(), Diagnostic> {
    resolve(p, policy, trial).map(drop)
}

#[derive(Default)]
struct Resolved {
    derived: Vec<crate::ir::Derived>,
    actions: Vec<crate::ir::Action>,
    views: Vec<crate::ir::Node>,
}

fn resolve(
    p: &mut Program,
    policy: &Authority<'_>,
    trial: Design<'_>,
) -> Result<Resolved, Diagnostic> {
    classify(p, trial)?;
    super::outputs::validate_source(p)?;
    for actor in &p.actors {
        for state in &actor.state {
            let field = &state.field;
            if !empty(p, &field.ty, &field.initial) {
                return Err(crate::check::err(
                    "TRANSFER_INITIAL",
                    format!(
                        "{} must start with absent options or empty lists on every local path",
                        field.name
                    ),
                )
                .at_span(field.span));
            }
            super::check::field_valid(p, field)?;
        }
    }
    let target = &crate::backends::web::native::TARGET;
    super::generics::check_declarations(p, target)?;
    let mut work = super::resolver::WorkBudget::default();
    let mut resolved = Resolved::default();
    for actor in &p.actors {
        let mut resolver = crate::ir::Resolver::new(p, actor, policy, target)?;
        resolved.derived.extend(resolver.definitions()?);
        crate::actions::resources(&mut resolver)?;
        for action in &actor.actions {
            resolved
                .actions
                .push(crate::actions::compile(&mut resolver, action)?);
        }
        for view in actor.all_views() {
            resolved
                .views
                .extend(super::views::nodes(&mut resolver, view, false)?);
        }
        work.retain(&resolver)?;
    }
    Ok(resolved)
}

/// Both strict and recovering checks use this gate. Even a successful
/// analysis cannot enable transfer support on an existing target.
pub(super) fn gate(p: &mut Program, policy: &crate::check::Policy) -> Result<(), Diagnostic> {
    let Some(span) = p.local_type_span else {
        return Ok(());
    };
    if p.native_profile {
        inspect(p, &Authority::from(policy), Design::default())?;
    }
    Err(profile().at_span(span))
}

#[cfg(test)]
mod tests {
    use super::*;
    const DRAFT: &str = include_str!("../../docs/t1-upload.wodget.txt");

    // An independent test contract. Never derive the allowed local paths
    // from the program under test or install this fixture in a target.
    fn check(source: &str) -> Result<(), Diagnostic> {
        let mut p = crate::parser::parse(source)?;
        p.native_profile = true;
        let expected = [
            ("PickOptions", vec![("multiple", Type::Bool)]),
            (
                "SelectedFile",
                vec![
                    ("file", Type::Local(LocalKind::File)),
                    ("name", Type::Text),
                    ("size", Type::Number),
                    ("media_type", Type::Text),
                ],
            ),
            (
                "UploadRequest",
                vec![
                    ("file", Type::Local(LocalKind::File)),
                    ("document_id", Type::Text),
                ],
            ),
            ("UploadResult", vec![("id", Type::Text)]),
        ];
        for (name, fields) in expected {
            let record = p
                .records
                .iter()
                .find(|r| r.name == name)
                .ok_or_else(|| crate::check::err("TRANSFER_PORT", "missing fixture type"))?;
            if !record
                .fields
                .iter()
                .map(|f| (f.name.as_str(), &f.ty))
                .eq(fields.iter().map(|(n, t)| (*n, t)))
            {
                return Err(
                    crate::check::err("TRANSFER_PORT", "unexpected local path or field")
                        .at_span(record.span),
                );
            }
        }
        let policy = crate::check::Policy::from_json(
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#
        ).unwrap();
        let mut authority = Authority::from(&policy);
        for (name, input, output) in [
            ("choose_file", "PickOptions", "SelectedFile"),
            ("upload_document", "UploadRequest", "UploadResult"),
        ] {
            authority.operations.insert(
                name.into(),
                super::super::authority::Operation {
                    kind: OperationKind::Mutation,
                    input: Type::Record(input.into()),
                    output: Type::Record(output.into()),
                    invalidates: vec![],
                },
            );
        }
        inspect(
            &mut p,
            &authority,
            Design {
                ports: Some(&authority.operations),
                picker: Some((
                    "main",
                    "picked",
                    &authority.operations["choose_file"].output,
                )),
                ..Default::default()
            },
        )
    }

    #[test]
    fn generic_upload_resolves_actions_and_views_without_emission() {
        check(DRAFT).unwrap();
        for (before, after, code) in [
            ("file:item.file", "file:item.name", "TYPE"),
            (
                "upload_document mutation(UploadRequest)",
                "upload_document mutation(SelectedFile)",
                "TRANSFER_PORT",
            ),
            (
                "record UploadResult { id:text;",
                "record UploadResult { id:text; copy:local::file;",
                "TRANSFER_PORT",
            ),
            ("picked(event)", "picked(event,selection)", "TYPE"),
            (
                r#"<p role="status">{message}"#,
                r#"<p role="status">{selection}"#,
                "TRANSFER_LOCAL_ESCAPE",
            ),
        ] {
            assert!(DRAFT.contains(before));
            let error = check(&DRAFT.replace(before, after)).unwrap_err();
            assert_eq!(error.code, code, "{after}: {error:?}");
        }
    }
}
