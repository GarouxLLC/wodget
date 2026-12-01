//! Presence-preserving patches over closed application records. Inputs are
//! canonical typed values; nested values are replaced as a whole, never merged.
use crate::ast::{Program, Type, Value};
pub fn changes(p: &Program, t: &Type, before: &Value, edited: &Value) -> Result<Value, String> {
    let Type::Record(name) = t else {
        return Err("changes requires an application record".into());
    };
    if !p.records.iter().any(|r| &r.name == name) {
        return Err("changes requires an application record".into());
    }
    for value in [before, edited] {
        super::wire::preflight(value, 0, &mut 0, &mut 0)?;
        if !crate::types::value_matches(p, value, t, 0) {
            return Err("noncanonical typed value".into());
        }
    }
    fn equal(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Text(a), Value::Text(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Null, Value::Null) => true,
            (Value::List(a), Value::List(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
            }
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len() && a.iter().all(|(k, a)| b.get(k).is_some_and(|b| equal(a, b)))
            }
            _ => false,
        }
    }
    let (Value::Object(a), Value::Object(b)) = (before, edited) else {
        unreachable!("typed record");
    };
    Ok(Value::Object(
        b.iter()
            .filter(|(k, b)| !equal(&a[*k], b))
            .map(|(k, b)| (k.clone(), b.clone()))
            .collect(),
    ))
}
