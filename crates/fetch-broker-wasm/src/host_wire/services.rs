//! Browser services report observations synchronously. These functions never
//! invoke a browser API or retain a capability.
use super::*;
use crate::transport::{JsonVal as Json, encode_json_string};

fn string(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u32).to_le_bytes());
    out.extend(s.as_bytes());
}

fn external(mut r: Reader<'_>) -> Result<bool, i32> {
    let raw = r.text()?;
    let scheme = r.text()?;
    let host = r.text()?;
    let restricted = r.byte()? != 0;
    let hosts = Json::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    r.end()?;
    let mut allowed = false;
    if let Json::Array(_) = hosts {
        hosts
            .each(|v| {
                allowed |= v.text() == Some(host);
                Ok::<_, ()>(())
            })
            .map_err(|_| ERR_PROTOCOL)?;
    }
    // Check the original authority as well. URL normalizes explicit :443
    // and other spellings before exposing port and hostname.
    let Some((authority, _)) = wodget_dom_vocab::external::split(raw) else {
        return Ok(false);
    };
    Ok(!restricted && scheme == "https:" && allowed && authority.eq_ignore_ascii_case(host))
}

fn preference(mut r: Reader<'_>, out: &mut Vec<u8>, names: &[String]) -> Result<(), i32> {
    let actor = r.u32()? as usize;
    let target = r.text()?;
    let digest = r.text()?;
    let config = Json::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    let write = r.byte()? != 0;
    let present = r.byte()? != 0;
    let raw = r.text()?;
    r.end()?;
    let name = names.get(actor).ok_or(ERR_PROTOCOL)?;
    let scope = if config.get("scope").and_then(Json::text) == Some("application") {
        r#"["application"]"#.into()
    } else {
        format!(r#"["actor",{}]"#, encode_json_string(name))
    };
    let mut key = if target == "wasm-embed" {
        let digest = Json::parse(digest).map_err(|_| ERR_PROTOCOL)?;
        format!(r#"["interface-pn-preference",{}"#, json(Some(&digest))?)
    } else {
        r#"["interface-preference""#.into()
    };
    for field in ["namespace", "session", "version"] {
        key.push(',');
        key.push_str(&json(config.get(field))?);
    }
    key.push(',');
    key.push_str(&scope);
    key.push(',');
    key.push_str(&json(config.get("key"))?);
    key.push(']');
    let raw = if write {
        format!(r#"{{"value":{raw}}}"#)
    } else if present {
        raw.to_owned()
    } else {
        r#"{"value":null}"#.to_owned()
    };
    let limit = match config.get("max_bytes") {
        Some(Json::Number(n)) => n.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0),
        _ => None,
    };
    if (write || present) && limit.is_some_and(|max| raw.len() as f64 > max) {
        out.push(1);
    } else if !matches!(Json::parse(&raw), Ok(Json::Object(..))) {
        out.push(2);
    } else {
        out.push(0);
        string(out, &key);
        string(out, &raw);
    }
    Ok(())
}

fn json(value: Option<&Json<'_>>) -> Result<String, i32> {
    match value {
        None => Ok("null".into()),
        Some(v) => String::from_utf8(v.to_json_bytes()).map_err(|_| ERR_PROTOCOL),
    }
}

fn activation(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<(), i32> {
    let adapter = r.text()?;
    let embedded = r.byte()? != 0;
    let trusted = r.byte()? != 0;
    let active = r.byte()? != 0;
    let hook = r.byte()? != 0;
    let native = r.byte()? != 0;
    r.end()?;
    let error = if adapter == "print_page" && embedded {
        Some((
            "denied",
            "print_page is not allowed in embedded shared-document mode.",
        ))
    } else if !trusted || !active {
        Some((
            "activation_required",
            "A new native user activation is required.",
        ))
    } else if !hook && !native {
        Some(("unsupported", "This browser service is unavailable."))
    } else {
        None
    };
    if let Some((code, detail)) = error {
        out.push(0);
        string(out, code);
        string(out, detail);
    } else {
        out.push(if hook { 1 } else { 2 });
        string(
            out,
            match adapter {
                "clipboard_write" => "copied",
                "print_page" => "requested",
                _ => return Err(ERR_PROTOCOL),
            },
        );
    }
    Ok(())
}
pub(super) fn decide(
    mut r: Reader<'_>,
    out: &mut Vec<u8>,
    session: &HostSession,
) -> Result<u16, i32> {
    match r.byte()? {
        kind @ (ROUTE_PARSE | ROUTE_FORMAT) => return super::routes::decide(kind, r, out),
        kind @ (COUNTDOWN | ONCE_DELAY | CLOCK_INTERVAL | SHORTCUT | VISIBILITY | INTERSECTION) => {
            return super::timed::timed(kind, r, out);
        }
        EXTERNAL_URL => out.push(u8::from(external(r)?)),
        PREFERENCE => preference(r, out, &session.actor_names)?,
        ACTIVATION => activation(r, out)?,
        ACTIVATION_FAILURE => {
            let err = r.text()?;
            let msg = r.text()?;
            r.end()?;
            if matches!(err, "NotAllowedError" | "SecurityError") {
                string(out, "denied");
                string(out, "The browser refused this operation.");
            } else {
                string(out, "io_failure");
                string(out, msg);
            }
        }
        _ => return Err(ERR_INVALID_TAG),
    }
    Ok(WORK)
}
