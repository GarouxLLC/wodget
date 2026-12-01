//! Checked query extensions; source names never confer operation authority.
use crate::{Diagnostic, ast::*};
use std::collections::BTreeMap;
fn err(s: &str) -> Diagnostic {
    crate::check::err("QUERY", s)
}
pub fn entry_fields(t: &Type) -> BTreeMap<String, Type> {
    let mut f = BTreeMap::from([
        ("key".into(), Type::Text),
        ("data".into(), Type::Option(Box::new(t.clone()))),
        ("settled".into(), Type::Snapshot(Box::new(t.clone()))),
        ("status".into(), Type::Text),
        ("error".into(), Type::Option(Box::new(Type::Text))),
    ]);
    for name in [
        "pending",
        "initial_loading",
        "refreshing",
        "appending",
        "complete",
        "capped",
    ] {
        f.insert(name.into(), Type::Bool);
    }
    f
}
pub fn member(r: &Resource, name: &str) -> Result<Type, Diagnostic> {
    if name == "entries" && r.options.family.is_some() {
        return Ok(Type::List(Box::new(Type::QueryEntry(Box::new(
            r.ty.clone(),
        )))));
    }
    if r.options.family.is_some() && ["data", "settled"].contains(&name) {
        return Err(err("family data is accessed through its keyed entries"));
    }
    entry_fields(&r.ty)
        .remove(name)
        .filter(|_| name != "key")
        .ok_or_else(|| err("unknown resource member"))
}
pub fn validate(p: &Program, r: &Resource, op: &Operation) -> Result<(), Diagnostic> {
    let o = &r.options;
    if let Some(q) = &r.query {
        let d = p
            .queries
            .iter()
            .find(|d| &d.name == q)
            .ok_or_else(|| err("unknown query definition"))?;
        if d.input != op.input
            || d.output != op.output
            || o.binding.as_ref() != Some(&d.hole)
            || op.kind != OperationKind::Query
        {
            return Err(err(
                "query binding must match the exact input/result and query effect",
            ));
        }
    }
    if (o.cursor.is_some() || o.family.is_some() || o.cache.is_some())
        && op.kind != OperationKind::Query
    {
        return Err(err("query extensions do not apply to streams"));
    }
    if (o.cursor.is_some() || o.family.is_some()) && r.ready.is_some() {
        return Err(err(
            "cursor/family resources expose snapshots rather than ready initializers",
        ));
    }
    if let Some(c) = &o.cache
        && (c.entries == 0
            || c.entries > crate::limits::resource_cache_entries()
            || c.max_bytes == 0
            || c.max_bytes > crate::limits::resource_bytes()
            || c.stale_ms > crate::limits::resource_stale_ms())
    {
        return Err(err(
            "cache budget outside entries 1..64, bytes 1..2000000, freshness 0..3600000",
        ));
    }
    if let Some(f) = &o.family {
        if f.max_instances == 0 || f.max_instances > crate::limits::resource_instances() {
            return Err(err("family max_instances must be 1..64"));
        }
        let key = crate::types::field(p, &op.input, &f.key)?;
        if !text(p, &key) {
            return Err(err("family key must be text or a bounded text scalar"));
        }
        if matches!(crate::values::scalar(p,&key),Some(crate::values::Scalar::Text{max_utf8_bytes,..}) if *max_utf8_bytes>crate::limits::text_bytes())
        {
            return Err(err(
                "family key scalar must fit the 4096-byte query-entry text representation",
            ));
        }
        if o.cache
            .as_ref()
            .is_some_and(|c| c.entries < f.max_instances)
        {
            return Err(err("cache entries must admit every active family instance"));
        }
    }
    if let Some(c) = &o.cursor {
        if let Some(field) = &c.revision {
            let ty = crate::types::field(p, &op.output, field)?;
            if ty != Type::Text
                && !matches!(
                    crate::values::scalar(p, &ty),
                    Some(
                        crate::values::Scalar::Integer { .. }
                            | crate::values::Scalar::Text { .. }
                            | crate::values::Scalar::Uuid
                    )
                )
            {
                return Err(err(
                    "cursor revision must be text or an exact integer/text/uuid scalar",
                ));
            }
        }
        let input = crate::types::field(p, &op.input, &c.input)?;
        if !matches!(&input,Type::Option(t) if text(p,t)) {
            return Err(err("cursor input must be optional text/scalar"));
        }
        if crate::types::field(p, &op.output, &c.next)? != input
            || crate::types::field(p, &op.output, &c.more)? != Type::Bool
        {
            return Err(err("page next cursor and has-more types do not match"));
        }
        let Type::List(row) = crate::types::field(p, &op.output, &c.items)? else {
            return Err(err("page items must be a list"));
        };
        let key = crate::types::field(p, &row, &c.key)?;
        if key != Type::Number && !text(p, &key) {
            return Err(err("row key must be a scalar text/number"));
        }
        if c.max_pages == 0
            || c.max_pages > crate::limits::resource_pages()
            || c.max_items == 0
            || c.max_items > crate::limits::resource_items()
            || c.max_bytes == 0
            || c.max_bytes > crate::limits::resource_bytes()
        {
            return Err(err(
                "cursor budgets exceed pages 1..100, items 1..1000 or bytes 1..2000000",
            ));
        }
        if o.family.as_ref().is_some_and(|f| f.key == c.input) {
            return Err(err("cursor field cannot identify a family member"));
        }
    }
    Ok(())
}
fn text(p: &Program, t: &Type) -> bool {
    *t == Type::Text || crate::values::scalar(p, t).is_some()
}
