use crate::{
    Diagnostic,
    ast::{Program, Type, Value},
    ir::{Expr, ExprKind},
};
use std::collections::BTreeMap;
pub const BUILTINS: &[&str] = &[
    "form_capture",
    "form_submit",
    "form_reset",
    "form_refresh",
    "form_touch",
    "form_accept",
    "form_errors",
    "form_issues",
    "field_issue",
    "form_issue",
    "server_issue",
];
pub fn contains_form(t: &Type) -> bool {
    match t {
        Type::Form(_) => true,
        Type::List(t)
        | Type::Option(t)
        | Type::Patch(t)
        | Type::Outcome(t)
        | Type::Snapshot(t)
        | Type::QueryEntry(t)
        | Type::Submission(t)
        | Type::Issue(t)
        | Type::Flags(t) => contains_form(t),
        _ => false,
    }
}
pub fn fields(p: &Program, t: &Type) -> Option<BTreeMap<String, Type>> {
    let (inner, kind) = match t {
        Type::Form(i) => (i, 0),
        Type::Submission(i) => (i, 1),
        Type::Issue(i) => (i, 2),
        Type::Flags(i) => (i, 3),
        _ => return None,
    };
    let mut fields = BTreeMap::new();
    if kind == 2 {
        fields.insert("field".into(), Type::Option(Box::new(Type::Text)));
        fields.insert("code".into(), Type::Text);
        fields.insert("message".into(), Type::Text);
        return Some(fields);
    }
    if kind == 3 {
        if let Type::Record(n) = inner.as_ref() {
            for f in &p.records.iter().find(|r| &r.name == n)?.fields {
                fields.insert(f.name.clone(), Type::Bool);
            }
        }
        return Some(fields);
    }
    fields.insert("draft".into(), *inner.clone());
    fields.insert("baseline".into(), *inner.clone());
    fields.insert("generation".into(), Type::Number);
    if kind == 0 {
        for n in ["dirty", "submitted"] {
            fields.insert(n.into(), Type::Bool);
        }
        for n in ["dirty_fields", "touched"] {
            fields.insert(n.into(), Type::Flags(inner.clone()));
        }
        fields.insert("baseline_generation".into(), Type::Number);
    }
    Some(fields)
}
pub fn infer(p: &Program, name: &str, args: &[Expr]) -> Result<Type, Diagnostic> {
    let fail = || crate::check::err("FORM_TYPE", format!("invalid typed form operation {name}"));
    let first = args.first().ok_or_else(fail)?;
    let inner = match &first.ty {
        Type::Form(t) => t.as_ref(),
        _ => &first.ty,
    };
    let same = |i: usize, t: &Type| {
        args.get(i)
            .is_some_and(|a| crate::types::assignable(&a.ty, t))
    };
    let issues = Type::List(Box::new(Type::Issue(Box::new(inner.clone()))));
    let ticket = Type::Submission(Box::new(inner.clone()));
    let form = matches!(first.ty, Type::Form(_));
    let field = |i: usize| -> Result<(), Diagnostic> {
        let Some(Expr {
            kind: ExprKind::Literal(Value::Text(n)),
            ..
        }) = args.get(i)
        else {
            return Err(fail());
        };
        crate::types::field(p, inner, n).map(|_| ())
    };
    let valid = match name {
        "form_capture" if form && args.len() == 1 => return Ok(ticket),
        "form_submit" if form => args.len() == 1,
        "form_reset" if form => args.len() == 2 && same(1, inner),
        "form_refresh" if form => {
            same(1, inner) && (args.len() == 2 || (args.len() == 3 && same(2, &Type::Bool)))
        }
        "form_touch" if form => {
            field(1)?;
            args.len() == 2
        }
        "form_accept" if form => args.len() == 3 && same(1, &ticket) && same(2, inner),
        "form_errors" if form => args.len() == 3 && same(1, &ticket) && same(2, &issues),
        "form_issues" if form && args.len() == 2 && same(1, &issues) => return Ok(issues),
        "field_issue" | "server_issue" | "form_issue" => {
            if !matches!(inner,Type::Record(n) if p.records.iter().any(|r|&r.name==n)) {
                return Err(fail());
            }
            let offset = if name == "form_issue" { 1 } else { 2 };
            if name == "field_issue" {
                field(1)?;
            }
            if name == "server_issue" && !same(1, &Type::Text) {
                return Err(fail());
            }
            if args.len() != offset + 2
                || !same(offset, &Type::Text)
                || !same(offset + 1, &Type::Text)
            {
                return Err(fail());
            }
            let ExprKind::Literal(Value::Text(code)) = &args[offset].kind else {
                return Err(fail());
            };
            if !["required", "invalid", "conflict", "server"].contains(&code.as_str()) {
                return Err(fail());
            }
            return Ok(Type::Issue(Box::new(inner.clone())));
        }
        _ => false,
    };
    if valid {
        Ok(first.ty.clone())
    } else {
        Err(fail())
    }
}
pub fn writable(t: &Type, path: &[String]) -> Result<(), Diagnostic> {
    if matches!(t, Type::Form(_))
        && path.len() > 1
        && (path.get(1).map(String::as_str) != Some("draft") || path.len() < 3)
    {
        return Err(crate::check::err(
            "FORM_STATE",
            "only form draft fields are directly writable",
        ));
    }
    Ok(())
}
