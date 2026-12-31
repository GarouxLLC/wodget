//! Compile all three admission packets together. The existing independent
//! broker checks still run, including for an empty declaration.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn number(out: &mut Vec<u8>, v: &Json<'_>, k: &str) -> Result<(), ()> {
    out.extend(num(v, k).ok_or(())?.to_le_bytes());
    Ok(())
}
fn byte(out: &mut Vec<u8>, v: &Json<'_>, k: &str) -> Result<(), ()> {
    out.push(num(v, k).and_then(|n| u8::try_from(n).ok()).ok_or(())?);
    Ok(())
}
fn grant(g: &Json<'_>) -> Result<Vec<u8>, ()> {
    let mut row = Vec::with_capacity(21);
    for key in ["actor", "capability", "binding", "export", "plan"] {
        number(&mut row, g, key)?
    }
    byte(&mut row, g, "kind")?;
    Ok(row)
}
fn plan(p: &Json<'_>, out: &mut Vec<u8>) -> Result<(), ()> {
    number(out, p, "origin")?;
    byte(out, p, "method")?;
    byte(out, p, "credentials")?;
    number(out, p, "request_bytes")?;
    count(
        p.get("fields").ok_or(())?,
        crate::wire::MAX_VEC_LEN,
        out,
        |f, row| {
            number(row, &f, "name")?;
            byte(row, &f, "channel")?;
            number(row, &f, "max_bytes")?;
            match f.get("fixed") {
                None | Some(Json::Null) => row.push(0),
                Some(s) => {
                    row.push(1);
                    bytes(row, s.text().ok_or(())?.as_bytes())
                }
            }
            Ok(())
        },
    )?;
    Ok(())
}
fn compile(doc: &Json<'_>, out: &mut Vec<u8>) -> Result<(), ()> {
    let empty = Json::Array("[]");
    let routes = doc.get("routes").unwrap_or(&empty);
    let explicit = num(doc, "schema_version").unwrap_or_default() >= 2
        || ["broker_declared", "broker_approved", "actor_grants"]
            .iter()
            .any(|k| matches!(doc.get(k), Some(Json::Array(_))));
    let actors = doc.get("actor_grants").unwrap_or(&empty);
    let mut init = Vec::new();
    for n in [1u32, 0, 500_000] {
        init.extend(n.to_le_bytes())
    }
    let max = crate::wire::MAX_VEC_LEN;
    for k in ["broker_declared", "broker_approved"] {
        let rows = if explicit {
            doc.get(k).unwrap_or(&empty)
        } else {
            routes
        };
        count(rows, max, &mut init, |row, wire| {
            wire.extend(grant(if explicit {
                &row
            } else {
                row.get("grant").ok_or(())?
            })?);
            Ok(())
        })?;
    }
    let mut grants = Vec::new();
    let mut credentials = Vec::new();
    count(routes, max, &mut init, |row, wire| {
        plan(row.get("plan").ok_or(())?, wire)?;
        grants.push(grant(row.get("grant").ok_or(())?)?);
        let mut headers = Vec::new();
        let mut valid = true;
        if let Some(Json::Object(pairs, _)) = row.get("credential_headers") {
            for (name, n) in pairs {
                let Some(limit) = n.uint().filter(|n| *n > 0) else {
                    valid = false;
                    break;
                };
                bytes(&mut headers, name.as_bytes());
                headers.extend(limit.to_le_bytes());
            }
        }
        let mut fixed = Vec::new();
        let mut name = true;
        row.get("plan")
            .and_then(|p| p.get("fields"))
            .ok_or(())?
            .each(|field| {
                if num(&field, "channel") == Some(2) {
                    if name
                        && let Some(value) = field
                            .get("fixed")
                            .and_then(Json::text)
                            .filter(|x| !x.is_empty())
                    {
                        bytes(&mut fixed, value.to_ascii_lowercase().as_bytes())
                    }
                    name = !name;
                } else {
                    name = true
                }
                Ok::<_, ()>(())
            })?;
        credentials.push((valid, headers, fixed));
        Ok(())
    })?;
    let mut entries = BTreeMap::new();
    let mut replay = Vec::new();
    let mut seen = BTreeSet::new();
    let mut bind = |g: &[u8], op: &str| {
        if !op.is_empty() && seen.insert((g.to_owned(), op.to_owned())) {
            replay.extend(g);
            bytes(&mut replay, op.as_bytes());
        }
    };
    let mut check = vec![0u8; 4];
    let mut index = 0u32;
    let n = count(
        if explicit { actors } else { routes },
        max,
        &mut check,
        |row, wire| {
            let g = grant(row.get("grant").ok_or(())?)?;
            wire.push(1);
            wire.extend(&g);
            for k in ["declared_slot", "approved_slot"] {
                number(wire, &row, if explicit { k } else { "slot" })?
            }
            if explicit {
                let actor = num(&row, "actor").ok_or(())?;
                let op = text(&row, "operation")?;
                if op.is_empty() || Some(actor) != num(row.get("grant").ok_or(())?, "actor") {
                    return Err(());
                }
                let route = num(&row, "route_slot").ok_or(())?;
                if route as usize >= grants.len() {
                    return Err(());
                }
                let identity = (route, wire[wire.len() - 29..].to_owned());
                if let Some((_, prior)) =
                    entries.insert((actor, op.to_owned()), (index, identity.clone()))
                    && prior != identity
                {
                    return Err(());
                }
                bind(&g, op);
            }
            index += 1;
            Ok(())
        },
    )?;
    if !explicit && let Some(Json::Object(pairs, _)) = doc.get("op_to_slot") {
        for (name, slot) in pairs {
            if let Some(g) = slot.uint().and_then(|i| grants.get(i as usize)) {
                bind(g, name)
            }
        }
    }
    check[..4].copy_from_slice(&(n as u32 + 16).to_le_bytes());
    let mut ops = (seen.len() as u32).to_le_bytes().to_vec();
    ops.extend(replay);
    for packet in [init, check, ops] {
        bytes(out, &packet)
    }
    out.push(u8::from(explicit));
    out.extend((entries.len() as u32).to_le_bytes());
    for (_, (i, _)) in entries {
        out.extend(i.to_le_bytes())
    }
    for (valid, headers, fixed) in credentials {
        bytes(out, &fixed);
        out.push(u8::from(valid));
        bytes(out, &headers)
    }
    let mut origins = BTreeSet::new();
    if let Some(Json::Object(pairs, _)) = doc.get("origins") {
        for (origin, id) in pairs {
            let id = id.uint().filter(|id| *id >= 2).ok_or(())?;
            if !origins.insert(id) {
                return Err(());
            }
            bytes(out, origin.as_bytes());
            out.extend(id.to_le_bytes());
        }
    }
    Ok(())
}

pub(in crate::host_wire) fn tables(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    let doc = Json::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    r.end()?;
    compile(&doc, out).map_err(|_| ERR_PROTOCOL)?;
    Ok(WORK)
}

pub(in crate::host_wire) fn credential_error(
    mut r: Reader<'_>,
    out: &mut Vec<u8>,
) -> Result<u16, i32> {
    let reason = r.u32()?;
    r.end()?;
    let (code, msg) = match reason {
        0 => (
            "denied",
            "CREDENTIAL_ORIGIN_MISMATCH: resolved request origin does not match approved credential origin/destination",
        ),
        1 => (
            "denied",
            "CREDENTIAL_ORIGIN_MISMATCH: resolved request transport is not canonical HTTPS or loopback",
        ),
        2 => (
            "denied",
            "CREDENTIAL_ORIGIN_INVALID: route missing valid 64-hex plan_digest",
        ),
        3 => (
            "denied",
            "CREDENTIAL_HEADERS_INVALID: malformed credential header name",
        ),
        4 => (
            "denied",
            "CREDENTIAL_DUPLICATE_HEADER: duplicate or case-conflicting credential header",
        ),
        5 => (
            "denied",
            "CREDENTIAL_UNDECLARED_HEADER: undeclared host credential header rejected",
        ),
        6 => (
            "denied",
            "CREDENTIAL_HEADER_CONFLICT: credential header conflicts with fixed or provider header",
        ),
        7 => (
            "denied",
            "CREDENTIAL_INVALID_VALUE: malformed credential header value",
        ),
        8 => (
            "budget",
            "CREDENTIAL_HEADER_TOO_LARGE: credential header exceeds max_bytes",
        ),
        9 => (
            "auth_required",
            "CREDENTIAL_MISSING: missing required host credential header",
        ),
        10 => (
            "budget",
            "REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes",
        ),
        _ => (
            "denied",
            "CREDENTIAL_BROKER_REJECTED: broker_validate_credentials failed closed",
        ),
    };
    bytes(out, code.as_bytes());
    bytes(out, msg.as_bytes());
    Ok(WORK)
}
