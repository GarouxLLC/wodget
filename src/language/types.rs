//! Closed record schemas and structural value admission shared by checker and fixture tests.
use crate::{Diagnostic, ast::*};

pub fn assignable(actual: &Type, expected: &Type) -> bool {
    if actual == expected {
        return true;
    }
    match (actual, expected) {
        (Type::ElementRef(actual), Type::ElementRef(expected)) => actual.admits(*expected),
        (Type::ElementRef(_), Type::Anchor) => true,
        (Type::Option(actual), Type::Option(expected)) => assignable(actual, expected),
        (Type::Null, Type::Option(_)) => true,
        (a, Type::Option(b)) => assignable(a, b),
        (Type::List(a), Type::List(b)) => **a == Type::Never || assignable(a, b),
        _ => false,
    }
}
pub fn field(program: &Program, ty: &Type, name: &str) -> Result<Type, Diagnostic> {
    if let Type::QueryEntry(t) = ty {
        return crate::resources::language::entry_fields(t)
            .remove(name)
            .ok_or_else(|| crate::check::err("UNKNOWN_FIELD", name));
    }
    if let Some(mut fields) = crate::forms::language::fields(program, ty) {
        return fields
            .remove(name)
            .ok_or_else(|| crate::check::err("UNKNOWN_FIELD", name));
    }
    let Type::Record(record) = ty else {
        return Err(Diagnostic::new(
            "TYPE",
            "field access requires a record; unwrap optional values explicitly",
            1,
            1,
        ));
    };
    program
        .records
        .iter()
        .find(|r| &r.name == record)
        .and_then(|r| r.fields.iter().find(|f| f.name == name))
        .map(|f| f.ty.clone())
        .or_else(|| {
            crate::language::builtins::records_for(program)
                .get(record)
                .and_then(|r| r.get(name))
                .cloned()
        })
        .or_else(|| {
            crate::language::builtins::fallback_record(program, record)
                .and_then(|r| r.get(name).cloned())
        })
        .ok_or_else(|| Diagnostic::new("UNKNOWN_FIELD", format!("{record}.{name}"), 1, 1))
}
pub use super::schemas::validate;
pub fn value_matches(p: &Program, v: &Value, t: &Type, depth: usize) -> bool {
    if depth > crate::limits::value_depth() {
        return false;
    }
    if crate::values::scalar(p, t).is_some() {
        return matches!(v,Value::Text(v) if crate::values::normalize(p,t,v).as_ref()==Some(v));
    }
    match (v, t) {
        (Value::Document(_), Type::Document)
        | (Value::DocumentValue(_), Type::DocumentValue)
        | (Value::DocText(_), Type::DocText) => true,
        (Value::Object(values), Type::Form(inner)) => {
            values
                .get("draft")
                .is_some_and(|v| value_matches(p, v, inner, depth + 1))
                && values
                    .get("baseline")
                    .is_some_and(|v| value_matches(p, v, inner, depth + 1))
                && values.len() == 13
        }
        (Value::Object(values), Type::Patch(inner)) => {
            let Type::Record(name) = inner.as_ref() else {
                return false;
            };
            p.records.iter().find(|r| &r.name == name).is_some_and(|r| {
                values.iter().all(|(key, v)| {
                    r.fields
                        .iter()
                        .find(|f| &f.name == key)
                        .is_some_and(|f| value_matches(p, v, &f.ty, depth + 1))
                })
            })
        }
        (Value::Object(values), Type::Outcome(_) | Type::Snapshot(_)) => {
            if values.len() != 2 {
                return false;
            }
            let (Some(Value::Text(tag)), Some(value)) = (values.get("tag"), values.get("value"))
            else {
                return false;
            };
            super::builtins::variants(p, t)
                .unwrap()
                .iter()
                .any(|(name, ty)| {
                    name == tag
                        && match ty {
                            Some(ty) => value_matches(p, value, ty, depth + 1),
                            None => matches!(value, Value::Null),
                        }
                })
        }
        (Value::Null, Type::Option(_)) => true,
        (v, Type::Option(t)) => value_matches(p, v, t, depth + 1),
        (Value::Text(s), Type::Text) => s.len() <= crate::limits::text_bytes(),
        (Value::Number(n), Type::Number) => n.is_finite(),
        (Value::Bool(_), Type::Bool) => true,
        (Value::List(values), Type::List(t)) => {
            values.len() <= crate::limits::list_items()
                && values.iter().all(|v| value_matches(p, v, t, depth + 1))
        }
        (Value::Object(values), Type::Record(name)) => {
            if let Some(variants) = super::builtins::variants(p, t) {
                if values.len() != 2 {
                    return false;
                }
                let Some(Value::Text(tag)) = values.get("tag") else {
                    return false;
                };
                let Some(value) = values.get("value") else {
                    return false;
                };
                return variants
                    .iter()
                    .find(|(n, _)| n == tag)
                    .is_some_and(|(_, t)| match t {
                        Some(t) => value_matches(p, value, t, depth + 1),
                        None => matches!(value, Value::Null),
                    });
            }
            let builtin = crate::language::builtins::record_for(p, name);
            p.records
                .iter()
                .find(|r| &r.name == name)
                .or(builtin.as_ref())
                .is_some_and(|r| {
                    r.fields.len() == values.len()
                        && r.fields.iter().all(|f| {
                            values
                                .get(&f.name)
                                .is_some_and(|v| value_matches(p, v, &f.ty, depth + 1))
                        })
                })
        }
        _ => false,
    }
}
