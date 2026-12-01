//! Deterministic counterpart of the emitted bounded key operators.
use crate::ast::{Program, Type, Value};
use std::cmp::Ordering;
fn compare(
    p: &Program,
    t: &Type,
    a: &Value,
    b: &Value,
    work: &mut usize,
) -> Result<Ordering, String> {
    *work += 1;
    if *work > crate::limits::value_nodes() {
        return Err("collection work budget".into());
    }
    if let Some(s) = super::scalar(p, t) {
        let (Value::Text(a), Value::Text(b)) = (a, b) else {
            return Err("key type".into());
        };
        if matches!(
            s,
            super::Scalar::Integer { .. } | super::Scalar::Decimal { .. } | super::Scalar::Instant
        ) {
            return s.compare(a, b).ok_or("key type".into());
        }
    }
    match (t, a, b) {
        (Type::List(t), Value::List(a), Value::List(b)) => {
            for (a, b) in a.iter().zip(b) {
                let c = compare(p, t, a, b, work)?;
                if c != Ordering::Equal {
                    return Ok(c);
                }
            }
            Ok(a.len().cmp(&b.len()))
        }
        (_, Value::Text(a), Value::Text(b)) => {
            for (a, b) in a.chars().zip(b.chars()) {
                *work += 1;
                if *work > crate::limits::value_nodes() {
                    return Err("collection work budget".into());
                }
                if a != b {
                    return Ok(a.cmp(&b));
                }
            }
            Ok(a.chars().count().cmp(&b.chars().count()))
        }
        (Type::Number, Value::Number(a), Value::Number(b)) => {
            a.partial_cmp(b).ok_or("finite key required".into())
        }
        (Type::Bool, Value::Bool(a), Value::Bool(b)) => Ok(a.cmp(b)),
        _ => Err("key type".into()),
    }
}
pub fn project(
    p: &Program,
    mode: &str,
    items: &[Value],
    keys: &[Value],
    key_type: &Type,
) -> Result<Vec<Value>, String> {
    if items.len() != keys.len()
        || items.len() > crate::limits::list_items()
        || !["sort_by", "sort_desc_by", "distinct_by"].contains(&mode)
        || !super::ordered(p, key_type)
    {
        return Err("collection shape".into());
    }
    let (mut nodes, mut bytes) = (1, 0);
    for key in keys {
        super::wire::preflight(key, 1, &mut nodes, &mut bytes)?;
    }
    let key_list = Type::List(Box::new(key_type.clone()));
    let raw = super::wire::encode(p, &key_list, &Value::List(keys.to_vec()))?;
    let Value::List(keys) = super::wire::decode(p, &key_list, &raw)? else {
        return Err("key list".into());
    };
    let mut work = 0;
    let mut order: Vec<_> = (0..items.len()).collect();
    let mut width = 1;
    while width < order.len() {
        let mut next = vec![];
        for start in (0..order.len()).step_by(2 * width) {
            let mut a = start;
            let mut b = (start + width).min(order.len());
            let middle = b;
            let end = (start + 2 * width).min(order.len());
            while a < middle && b < end {
                let mut c = compare(p, key_type, &keys[order[a]], &keys[order[b]], &mut work)?;
                if mode == "sort_desc_by" {
                    c = c.reverse();
                }
                if c != Ordering::Greater {
                    next.push(order[a]);
                    a += 1;
                } else {
                    next.push(order[b]);
                    b += 1;
                }
            }
            next.extend_from_slice(&order[a..middle]);
            next.extend_from_slice(&order[b..end]);
        }
        order = next;
        width *= 2;
    }
    if mode == "distinct_by" {
        let mut keep = std::collections::BTreeSet::new();
        for (j, i) in order.iter().enumerate() {
            if j == 0
                || compare(p, key_type, &keys[order[j - 1]], &keys[*i], &mut work)?
                    != Ordering::Equal
            {
                keep.insert(*i);
            }
        }
        return Ok(keep.into_iter().map(|i| items[i].clone()).collect());
    }
    Ok(order.into_iter().map(|i| items[i].clone()).collect())
}
