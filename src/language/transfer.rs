//! Source-level transfer locality. The design pass discards all typed IR.
//! It has no path to Checked, provider admission, serialization or dispatch.
use super::{ast::*, authority::Authority};
use crate::Diagnostic;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Kinds(u8);

impl Kinds {
    pub fn of(kind: LocalKind) -> Self {
        Self(match kind {
            LocalKind::File => 1,
            LocalKind::UploadGrant => 2,
        })
    }
    pub fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }
    pub fn any(self) -> bool {
        self.0 != 0
    }
    pub fn reject(self, place: &str, span: Span) -> Result<(), Diagnostic> {
        let names = match self.0 {
            0 => return Ok(()),
            1 => "local::file",
            2 => "local::upload_grant",
            _ => "local::file and local::upload_grant",
        };
        Err(crate::check::err(
            "TRANSFER_LOCAL_ESCAPE",
            format!("{place} cannot contain {names}. Project portable metadata first"),
        )
        .at_span(span))
    }
}

fn kinds(p: &Program, ty: &Type) -> Kinds {
    summarize(ty, |name| {
        p.local_records.get(name).copied().unwrap_or_default()
    })
}

fn summarize(mut ty: &Type, named: impl Fn(&str) -> Kinds) -> Kinds {
    loop {
        match ty {
            Type::Local(k) => return Kinds::of(*k),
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
            | Type::Never => return Kinds::default(),
        }
    }
}

/// Follow one already-classified edge per level and kind. Do this only on
/// failure so a shared record graph never expands into a tree of strings.
pub(super) fn reject_paths<'a>(
    local: Kinds,
    ty: &'a Type,
    place: &str,
    span: Span,
    named: impl Fn(&str) -> Kinds,
    record: impl Fn(&str) -> Option<&'a Record>,
) -> Result<(), Diagnostic> {
    if !local.any() {
        return Ok(());
    }
    let mut paths = vec![];
    for bit in [1, 2] {
        if local.0 & bit == 0 {
            continue;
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
                    let Some(field) = record(name).and_then(|r| {
                        r.fields
                            .iter()
                            .find(|f| summarize(&f.ty, &named).0 & bit != 0)
                    }) else {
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
        if !path.is_empty() {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return local.reject(place, span);
    }
    local.reject(&format!("{place} ({})", paths.join(", ")), span)
}

pub(super) fn portable(p: &Program, ty: &Type, span: Span, place: &str) -> Result<(), Diagnostic> {
    if p.local_type_span.is_none() {
        return Ok(());
    }
    reject_paths(
        kinds(p, ty),
        ty,
        place,
        span,
        |name| p.local_records.get(name).copied().unwrap_or_default(),
        |name| p.records.iter().find(|r| r.name == name),
    )
}

pub(super) fn argument(p: &Program, name: &str, ty: &Type, span: Span) -> Result<(), Diagnostic> {
    if p.local_type_span.is_none()
        || !kinds(p, ty).any()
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

/// Exact signatures are supplied only by the non-emitting design fixture.
/// T1.2 must derive its own bindings from independently admitted ports.
#[derive(Default)]
pub(super) struct Design<'a> {
    pub records: BTreeMap<String, Kinds>,
    ports: Option<&'a Program>,
    picker: Option<(&'a str, &'a str, &'a Type)>,
}

impl Design<'_> {
    pub fn port(&self, p: &Program, op: &Operation) -> Result<(), Diagnostic> {
        let Some(ports) = self.ports else {
            return Err(profile().at_span(p.local_type_span.unwrap_or(op.span)));
        };
        if ports.operations.iter().any(|expected| {
            expected.name == op.name
                && expected.kind == op.kind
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
    if !kinds(p, ty).any() {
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
    for actor in &p.actors {
        let mut resolver = crate::ir::Resolver::new(p, actor, policy, target)?;
        resolver.definitions()?;
        crate::actions::resources(&mut resolver)?;
        for action in &actor.actions {
            crate::actions::compile(&mut resolver, action)?;
        }
        for view in actor.all_views() {
            super::views::nodes(&mut resolver, view, false)?;
        }
        work.retain(&resolver)?;
    }
    Ok(())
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
    const DRAFT: &str = include_str!("../../docs/t1-attachment.wodget.txt");

    fn check(source: &str) -> Result<(), Diagnostic> {
        let mut p = crate::parser::parse(source)?;
        p.native_profile = true;
        let fixture = crate::parser::parse(DRAFT)?;
        // Pin the entire record graph, not just the operation root names.
        for record in &fixture.records {
            let actual = p.records.iter().find(|r| r.name == record.name).unwrap();
            if !actual
                .fields
                .iter()
                .map(|f| (&f.name, &f.ty))
                .eq(record.fields.iter().map(|f| (&f.name, &f.ty)))
            {
                return Err(crate::check::err("TRANSFER_PORT", "fixture record differs")
                    .at_span(actual.span));
            }
        }
        let policy = crate::check::Policy::from_json(
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#
        ).unwrap();
        let mut authority = Authority::from(&policy);
        for op in &fixture.operations {
            authority.operations.insert(
                op.name.clone(),
                super::super::authority::Operation {
                    kind: op.kind,
                    input: op.input.clone(),
                    output: op.output.clone(),
                    invalidates: vec![],
                },
            );
        }
        let picker = &authority.operations["choose_files"].output;
        inspect(
            &mut p,
            &authority,
            Design {
                ports: Some(&fixture),
                picker: Some(("main", "picked", picker)),
                ..Default::default()
            },
        )
    }

    #[test]
    fn attachment_resolves_all_actions_and_views_without_emission() {
        check(DRAFT).unwrap();
        for (before, after, code) in [
            (
                "file:item.file,grant:ready.grant",
                "file:item.file,grant:item.file",
                "TYPE",
            ),
            (
                "release_file mutation(local::file)",
                "release_file mutation(local::upload_grant)",
                "TRANSFER_PORT",
            ),
            ("picked(event)", "picked(event,files)", "TYPE"),
            (
                "<p role=\"status\">{message}",
                "<p role=\"status\">{files}",
                "TRANSFER_LOCAL_ESCAPE",
            ),
        ] {
            let error = check(&DRAFT.replace(before, after)).unwrap_err();
            assert_eq!(error.code, code, "{after}: {error:?}");
        }
    }
}
