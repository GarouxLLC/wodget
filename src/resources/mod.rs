//! Deterministic query contracts and cursor accumulation; IO lives in runtime.
pub(crate) mod javascript;
pub mod language;
use serde_json::Value;

/// Stable first position, latest accepted value. Reject duplicate page keys before
/// changing the accepted sequence. Limits admit an entire page atomically.
pub fn append_rows(
    old: &[Value],
    page: &[Value],
    key: &str,
    max_items: usize,
    max_bytes: usize,
) -> Result<Vec<Value>, &'static str> {
    let mut incoming = std::collections::BTreeSet::new();
    let mut out = old.to_vec();
    for row in page {
        let id = row
            .get(key)
            .filter(|v| v.is_string() || v.is_number())
            .ok_or("PROTOCOL_ERROR")?;
        if !incoming.insert(id.to_string()) {
            return Err("PROTOCOL_ERROR");
        }
        if let Some(at) = out.iter().position(|r| r.get(key) == Some(id)) {
            out[at] = row.clone();
        } else {
            out.push(row.clone());
        }
    }
    if out.len() > max_items
        || serde_json::to_vec(&out)
            .map_err(|_| "PROTOCOL_ERROR")?
            .len()
            > max_bytes
    {
        return Err("RESOURCE_BUDGET");
    }
    Ok(out)
}
