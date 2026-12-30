//! Compile untrusted route declarations once, before binding. No provider,
//! transport, credential material or response bytes are involved here.
use super::*;
use crate::transport::JsonVal as Json;
use std::collections::{BTreeMap, BTreeSet};
pub(super) mod registration;

fn bytes(out: &mut Vec<u8>, value: &[u8]) {
    out.extend((value.len() as u32).to_le_bytes());
    out.extend(value);
}
fn text<'a>(row: &'a Json<'_>, key: &str) -> Result<&'a str, ()> {
    row.get(key).and_then(Json::text).ok_or(())
}
fn optional<'a>(row: &'a Json<'_>, key: &str) -> Result<&'a str, ()> {
    match row.get(key) {
        None | Some(Json::Null) => Ok(""),
        Some(v) => v.text().ok_or(()),
    }
}
fn num(row: &Json<'_>, key: &str) -> Option<u32> {
    row.get(key).and_then(Json::uint)
}
fn tag(key: &str, choices: &[&str]) -> Result<u8, ()> {
    choices
        .iter()
        .position(|value| *value == key)
        .map(|i| i as u8)
        .ok_or(())
}
fn status(row: &Json<'_>, out: &mut Vec<u8>) -> Result<(), ()> {
    let n = num(row, "status").filter(|n| *n <= 65535).ok_or(())?;
    out.extend(n.to_le_bytes());
    Ok(())
}
fn count(
    rows: &Json<'_>,
    max: usize,
    out: &mut Vec<u8>,
    mut visit: impl FnMut(Json<'_>, &mut Vec<u8>) -> Result<(), ()>,
) -> Result<usize, ()> {
    let at = out.len();
    out.extend([0; 4]);
    let mut n = 0usize;
    rows.each(|row| {
        if n == max {
            return Err(());
        }
        n += 1;
        visit(row, out)
    })?;
    out[at..at + 4].copy_from_slice(&(n as u32).to_le_bytes());
    Ok(n)
}

fn wire(rows: &Json<'_>) -> Result<Vec<u8>, ()> {
    let mut table = vec![WIRE_TABLE];
    count(rows, MAX_WIRE_RESPONSES, &mut table, |rule, table| {
        status(&rule, table)?;
        table.push(tag(text(&rule, "effect")?, &["not_applied", "applied"])?);
        table.push(tag(text(&rule, "body")?, &["empty", "json"])?);
        Ok(())
    })?;
    Ok(table)
}

#[derive(Default)]
struct Observation {
    hash: bool,
    headers: BTreeMap<String, String>,
}
fn neutral(kind: u8, rows: &Json<'_>, meta: &mut Observation) -> Result<Option<Vec<u8>>, ()> {
    let mut table = vec![kind];
    let len = count(rows, MAX_EFFECT_ROWS, &mut table, |rule, table| {
        status(&rule, table)?;
        let hash = optional(&rule, "body_sha256")?.to_ascii_lowercase();
        let present = matches!(rule.get("body_sha256"), Some(Json::String(_)));
        meta.hash |= present;
        table.push(u8::from(present));
        bytes(table, hash.as_bytes());
        if let Some(Json::Object(headers, _)) = rule.get("headers") {
            table.extend((headers.len() as u32).to_le_bytes());
            for (key, value) in headers {
                let lower = key.to_ascii_lowercase();
                if lower == "set-cookie" {
                    return Err(());
                }
                bytes(table, lower.as_bytes());
                bytes(table, value.text().ok_or(())?.as_bytes());
                meta.headers.insert(lower, key.to_owned());
            }
        } else {
            table.extend([0; 4]);
        }
        let completion = rule.get("completion").ok_or(())?;
        let variant = optional(completion, "variant")?;
        table.push(tag(
            text(&rule, "verdict")?,
            &["applied", "not_applied", "indeterminate"],
        )?);
        table.push(tag(text(completion, "tag")?, &["ok", "failed", "end"])?);
        table.push(u8::from(!variant.is_empty()));
        bytes(table, variant.as_bytes());
        bytes(table, optional(completion, "code")?.as_bytes());
        Ok(())
    })?;
    Ok((len != 0).then_some(table))
}

fn limits(route: &Json<'_>) -> Result<(bool, Option<u32>, [u32; 5]), ()> {
    let stream = route
        .get("stream_limits")
        .filter(|v| !matches!(v, Json::Null));
    let max = num(route, "response_bytes");
    let complete = route.get("transport").and_then(Json::text) == Some("neutral")
        && !matches!(route.get("local_only"), Some(Json::Bool(true)))
        && stream.is_none()
        && max == Some(0);
    let wire = num(route, "wire_bytes");
    let route_limit = if complete {
        None
    } else {
        [max, wire]
            .into_iter()
            .flatten()
            .filter(|n| *n > 0)
            .min()
            .or(max)
            .or(wire)
    };
    let mut limits = [0; 5];
    if let Some(stream) = stream {
        for (slot, key) in limits.iter_mut().zip([
            "max_bytes",
            "staging_bytes",
            "max_chunk_bytes",
            "max_chunks",
            "max_items",
        ]) {
            if let Some(n) = stream.get(key).filter(|v| !matches!(v, Json::Null)) {
                *slot = n.uint().ok_or(())?;
            }
        }
    }
    let bound = if limits[0] == 0 {
        route_limit
    } else {
        Some(route_limit.unwrap_or(u32::MAX).min(limits[0]))
    };
    limits[0] = bound.unwrap_or(0);
    Ok((complete, bound, limits))
}

fn driver(trust: &str, cap: &str) -> u8 {
    match (trust, cap) {
        ("direct_broker", "") => 0,
        ("direct_broker", "wasm") | ("confined_wasm", _) => 1,
        ("direct_broker", "js") | ("trusted_host", _) => 2,
        _ => DRIVER_DENIED,
    }
}

struct Route {
    slot: u32,
    kind: u8,
    operations: BTreeSet<String>,
    limits: [u32; 5],
    wire: Option<Vec<u8>>,
    neutral: Option<Vec<u8>>,
    use_wire: bool,
}

fn compile(doc: &Json<'_>, out: &mut Vec<u8>) -> Result<(), ()> {
    let mut routes = Vec::new();
    let mut seen = BTreeSet::new();
    count(
        doc.get("routes").ok_or(())?,
        MAX_EFFECT_ROWS,
        out,
        |row, out| {
            let slot = num(&row, "slot").ok_or(())?;
            if !seen.insert(slot) {
                return Err(());
            }
            let kind = tag(text(&row, "kind")?, &["query", "mutation", "stream"])?;
            let mut operations = BTreeSet::new();
            row.get("operations").ok_or(())?.each(|v| {
                operations.insert(v.text().ok_or(())?.to_owned());
                Ok::<_, ()>(())
            })?;
            let (complete, bound, limits) = limits(&row)?;
            let mut meta = Observation::default();
            let neutral = if optional(&row, "transport")? == "neutral"
                && let Some(rows @ Json::Array(_)) = row.get("neutral_responses")
            {
                neutral(kind, rows, &mut meta)?
            } else {
                None
            };
            let wire = if num(&row, "wire_version") == Some(2) {
                Some(wire(row.get("responses").ok_or(())?)?)
            } else {
                None
            };
            out.extend(slot.to_le_bytes());
            out.extend([kind, u8::from(complete), u8::from(bound.is_some())]);
            out.extend(limits[0].to_le_bytes());
            out.extend(
                num(&row, "max_response_headers")
                    .unwrap_or(1024)
                    .to_le_bytes(),
            );
            out.push(u8::from(meta.hash));
            out.extend((meta.headers.len() as u32).to_le_bytes());
            for (k, v) in meta.headers {
                bytes(out, k.as_bytes());
                bytes(out, v.as_bytes());
            }
            routes.push(Route {
                slot,
                kind,
                limits,
                operations,
                wire,
                neutral,
                use_wire: false,
            });
            Ok(())
        },
    )?;
    let mut approvals = Vec::new();
    doc.get("approved").ok_or(())?.each(|row| {
        if approvals.len() >= MAX_EFFECT_ROWS {
            return Err(());
        }
        approvals.push(row);
        Ok::<_, ()>(())
    })?;
    let mut links = Vec::new();
    count(
        doc.get("links").ok_or(())?,
        MAX_EFFECT_ROWS,
        &mut links,
        |row, w| {
            let op = text(&row, "op")?;
            let binding = optional(&row, "binding")?;
            let slot = num(&row, "slot").ok_or(())?;
            let route = routes
                .get_mut(slot as usize)
                .filter(|route| route.slot == slot && route.operations.contains(op))
                .ok_or(())?;
            let mut trust = "direct_broker";
            for a in &approvals {
                let mut matches = !binding.is_empty() && optional(a, "binding")? == binding;
                if !matches && let Some(ops @ Json::Array(_)) = a.get("operations") {
                    ops.each(|s| {
                        matches |= s.text() == Some(op);
                        Ok::<_, ()>(())
                    })?;
                }
                if matches {
                    trust = a
                        .get("trust")
                        .and_then(Json::text)
                        .unwrap_or("direct_broker");
                    break;
                }
            }
            let d = driver(trust, optional(&row, "cap")?);
            route.use_wire |= d == 0;
            bytes(w, op.as_bytes());
            w.extend(slot.to_le_bytes());
            w.extend([route.kind, d]);
            for n in route.limits {
                w.extend(n.to_le_bytes());
            }
            Ok(())
        },
    )?;
    let mut tables = Vec::new();
    let mut n = 0u32;
    for route in routes {
        let selected = if route.use_wire && route.wire.is_some() {
            route.wire
        } else {
            route.neutral
        };
        if let Some(table) = selected {
            tables.extend(route.slot.to_le_bytes());
            bytes(&mut tables, &table);
            n += 1;
        }
    }
    out.extend(n.to_le_bytes());
    out.extend(tables);
    out.extend(links);
    Ok(())
}
pub(super) fn plan(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    let doc = Json::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    r.end()?;
    compile(&doc, out).map_err(|_| ERR_PROTOCOL)?;
    Ok(WORK)
}
// Only structural observations cross for data-only provider results.
// The JS object stays local and is returned unchanged or unwrapped.
fn completion(mut r: Reader<'_>) -> Result<u8, i32> {
    let variant = r.text()?;
    let tag = r.text()?;
    let code = r.text()?;
    let count = r.u32()?;
    let mut allowed = true;
    let mut value = false;
    for _ in 0..count {
        let key = r.text()?;
        allowed &= matches!(key, "tag" | "code" | "message");
        value |= key == "value";
    }
    r.end()?;
    Ok(match tag {
        "ok" if variant != "ok" && count == 2 && value => 1,
        "failed" if variant != "failed" && !code.is_empty() && allowed => 2,
        _ => 0,
    })
}

fn exception(trusted: bool, receipt: bool, code: &str, message: &str) -> &'static str {
    let budget = [
        "RESPONSE_BUDGET_EXCEEDED",
        "REQUEST_BUDGET_EXCEEDED",
        "STREAM_STAGING_EXCEEDED",
        "STREAM_CHUNKS_EXCEEDED",
    ]
    .iter()
    .any(|s| message.contains(s));
    if trusted && message.contains("WASM_BROKER_DENIED") {
        "denied"
    } else if budget
        || (!trusted && (code == "budget" || message.contains("CAP_INPUT_BUDGET_EXCEEDED")))
    {
        "budget"
    } else if receipt
        || (!trusted && (code == "protocol" || message.contains("INVALID_UTF8_RESPONSE")))
    {
        "protocol"
    } else {
        "unavailable"
    }
}

pub(super) fn classify(kind: u8, mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    match kind {
        PROVIDER_RESULT => out.push(completion(r)?),
        PROVIDER_FAILURE => {
            let mut mask = 0u8;
            while !r.0.is_empty() {
                let pos = match r.text()? {
                    "denied" => 0,
                    "request" => 1,
                    "credentials" => 2,
                    "response" => 3,
                    "protocol" => 4,
                    "evaluator" => 5,
                    _ => return Err(ERR_PROTOCOL),
                };
                mask |= 1 << pos;
            }
            let key = [
                "denied",
                "request",
                "credentials",
                "response",
                "protocol",
                "evaluator",
            ]
            .get(mask.trailing_zeros() as usize)
            .ok_or(ERR_PROTOCOL)?;
            bytes(out, key.as_bytes());
        }
        REQUEST_EXCEPTION => {
            let verdict = exception(r.byte()? != 0, r.byte()? != 0, r.text()?, r.text()?);
            r.end()?;
            bytes(out, verdict.as_bytes());
        }
        _ => return Err(ERR_INVALID_TAG),
    }
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_neutral_zero_and_stream_limit_precedence() {
        for (raw, complete, max) in [
            (
                r#"{"transport":"neutral","response_bytes":0,"wire_bytes":10}"#,
                true,
                None,
            ),
            (
                r#"{"transport":"wire","response_bytes":0,"wire_bytes":10}"#,
                false,
                Some(10),
            ),
            (r#"{"transport":"wire","response_bytes":0}"#, false, Some(0)),
            (
                r#"{"response_bytes":20,"wire_bytes":10,"stream_limits":{"max_bytes":6}}"#,
                false,
                Some(6),
            ),
            (r#"{"response_bytes":7,"wire_bytes":90}"#, false, Some(7)),
        ] {
            let (unbounded, limit, _) = limits(&Json::parse(raw).unwrap()).unwrap();
            assert_eq!((unbounded, limit), (complete, max));
        }
    }
    #[test]
    fn provider_variants_and_budget_precedence() {
        assert_eq!(
            exception(false, false, "protocol", "RESPONSE_BUDGET_EXCEEDED"),
            "budget"
        );
        assert_eq!(exception(true, true, "", "WASM_BROKER_DENIED"), "denied");
        assert_eq!(exception(true, true, "", "opaque"), "protocol");
        for (variant, expected) in [("ok", 0), ("", 1)] {
            let mut w = Vec::new();
            for s in [variant, "ok", ""] {
                bytes(&mut w, s.as_bytes());
            }
            w.extend(2u32.to_le_bytes());
            bytes(&mut w, b"tag");
            bytes(&mut w, b"value");
            assert_eq!(completion(Reader(&w)), Ok(expected));
        }
    }
}
