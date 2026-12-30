//! Route precedence, base handling and query conversion over observed URLs.
use super::*;
use crate::transport::{
    JsonVal as Json, decode_form_urlencoded_query, encode_form_urlencoded_component,
    encode_json_string, percent_encode_uri_component,
};
use std::collections::BTreeMap;

#[derive(Default)]
struct Route {
    tag: String,
    payload: Option<bool>,
    segments: Vec<String>,
    query: Vec<(String, String, String)>,
}
impl Route {
    fn new(spec: &Json<'_>, tag: Option<&str>) -> Result<Self, ()> {
        let mut route = Self::default();
        if let Some(tag) = tag {
            route.tag = tag.into();
            match spec.get("path").and_then(Json::text).unwrap_or("/") {
                "/" | "" => {}
                path => {
                    route.segments = path
                        .strip_prefix('/')
                        .ok_or(())?
                        .split('/')
                        .map(str::to_owned)
                        .collect()
                }
            }
        } else {
            route.tag = spec.get("tag").and_then(Json::text).ok_or(())?.into();
            route.payload = Some(matches!(spec.get("payload"), Some(Json::Bool(true))));
            if let Some(items @ Json::Array(_)) = spec.get("segments") {
                items.each(|item| {
                    route.segments.push(
                        if let Some(name) = item.get("field").and_then(Json::text) {
                            format!(":{name}")
                        } else {
                            item.get("literal")
                                .and_then(Json::text)
                                .unwrap_or("")
                                .into()
                        },
                    );
                    Ok::<_, ()>(())
                })?;
            }
        }
        if let Some(Json::Object(fields, _)) = spec.get("query") {
            for (key, val) in fields {
                let name = val
                    .text()
                    .or_else(|| val.get("field").and_then(Json::text))
                    .ok_or(())?;
                let kind = val.get("kind").and_then(Json::text).unwrap_or("text");
                route.query.push((key.clone(), name.into(), kind.into()));
            }
        }
        Ok(route)
    }
}

fn routes(config: &Json<'_>) -> Result<Vec<Route>, ()> {
    let mut result = Vec::new();
    match config.get("routes") {
        Some(items @ Json::Array(_)) => items.each(|spec| {
            result.push(Route::new(&spec, None)?);
            Ok::<_, ()>(())
        })?,
        Some(Json::Object(fields, _)) => {
            for (tag, spec) in fields {
                result.push(Route::new(spec, Some(tag))?);
            }
            result.sort_by_cached_key(|spec| {
                std::cmp::Reverse(spec.segments.iter().filter(|s| !s.starts_with(':')).count())
            });
        }
        _ => {}
    }
    Ok(result)
}

fn component(raw: &str) -> String {
    fn decode(raw: &str) -> Option<String> {
        let mut bytes = Vec::with_capacity(raw.len());
        let mut iter = raw.bytes();
        while let Some(b) = iter.next() {
            if b == b'%' {
                let a = char::from(iter.next()?).to_digit(16)?;
                let b = char::from(iter.next()?).to_digit(16)?;
                bytes.push((a * 16 + b) as u8);
            } else {
                bytes.push(b);
            }
        }
        String::from_utf8(bytes).ok()
    }
    decode(raw).unwrap_or_else(|| raw.to_owned())
}
fn path_parts(base: &str, path: &str) -> Vec<String> {
    let base = base.strip_suffix('/').unwrap_or(base);
    let rel = path
        .strip_prefix(base)
        .filter(|s| s.is_empty() || s.starts_with('/'))
        .unwrap_or(path);
    if matches!(rel, "" | "/" | "/index.html") {
        return Vec::new();
    }
    let rel = rel.strip_prefix('/').unwrap_or(rel);
    let rel = rel.strip_suffix('/').unwrap_or(rel);
    if rel.is_empty() {
        return Vec::new();
    }
    rel.split('/').map(component).collect()
}
fn payload(spec: &Route, parts: &[String], query: &BTreeMap<String, String>) -> Option<String> {
    if parts.len() != spec.segments.len() {
        return None;
    }
    let mut fields = Vec::new();
    for (segment, part) in spec.segments.iter().zip(parts) {
        if let Some(field) = segment.strip_prefix(':') {
            fields.push(format!(
                "{}:{}",
                encode_json_string(field),
                encode_json_string(part)
            ));
        } else if segment != part {
            return None;
        }
    }
    for (key, name, kind) in &spec.query {
        let value = match query.get(key) {
            None => "null".into(),
            Some(raw) if kind == "bool" => {
                if !matches!(raw.as_str(), "true" | "false") {
                    return None;
                }
                raw.clone()
            }
            Some(raw) if kind == "number" => {
                let Json::Number(s) = Json::parse(raw).ok()? else {
                    return None;
                };
                if !s.parse::<f64>().ok()?.is_finite() {
                    return None;
                }
                s.into()
            }
            Some(raw) => encode_json_string(raw),
        };
        fields.push(format!("{}:{}", encode_json_string(name), value));
    }
    Some(if spec.payload.unwrap_or(!fields.is_empty()) {
        format!("{{{}}}", fields.join(","))
    } else {
        "null".into()
    })
}
fn parse(config: &Json<'_>, specs: &[Route], base: &str, path: &str, search: &str) -> String {
    let parts = path_parts(base, path);
    let mut query = BTreeMap::new();
    for (k, v) in
        decode_form_urlencoded_query(search.strip_prefix('?').unwrap_or(search).as_bytes())
    {
        query
            .entry(String::from_utf8_lossy(&k).into_owned())
            .or_insert_with(|| String::from_utf8_lossy(&v).into_owned());
    }
    for spec in specs {
        if let Some(value) = payload(spec, &parts, &query) {
            return format!(
                r#"{{"tag":{},"value":{value}}}"#,
                encode_json_string(&spec.tag)
            );
        }
    }
    if let Some(tag) = config
        .get("fallback")
        .and_then(Json::text)
        .filter(|s| !s.is_empty())
    {
        return format!(r#"{{"tag":{},"value":null}}"#, encode_json_string(tag));
    }
    "null".into()
}

fn format_url(specs: &[Route], base: &str, route: &Json<'_>) -> String {
    let tag = route.get("tag").and_then(Json::text);
    let Some(spec) = specs.iter().find(|spec| Some(spec.tag.as_str()) == tag) else {
        return base.into();
    };
    let field = |key: &str| {
        route
            .get("value")
            .and_then(|v| v.get(key))
            .and_then(Json::as_scalar_string)
            .unwrap_or_default()
    };
    let mut result = base.strip_suffix('/').unwrap_or(base).to_owned();
    result.push('/');
    for (i, seg) in spec.segments.iter().enumerate() {
        if i != 0 {
            result.push('/');
        }
        if let Some(key) = seg.strip_prefix(':') {
            result.push_str(&percent_encode_uri_component(field(key).as_bytes()));
        } else {
            result.push_str(seg);
        }
    }
    let mut sep = '?';
    for (key, name, _) in &spec.query {
        let value = field(name);
        if value.is_empty() {
            continue;
        }
        result.push(sep);
        sep = '&';
        encode_form_urlencoded_component(&mut result, key.as_bytes());
        result.push('=');
        encode_form_urlencoded_component(&mut result, value.as_bytes());
    }
    result
}

pub(super) fn decide(kind: u8, mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    let config = Json::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
    let specs = routes(&config).map_err(|_| ERR_PROTOCOL)?;
    let base = r.text()?;
    let value = if kind == ROUTE_PARSE {
        parse(&config, &specs, base, r.text()?, r.text()?)
    } else {
        let route = Json::parse(r.text()?).map_err(|_| ERR_PROTOCOL)?;
        format_url(&specs, base, &route)
    };
    r.end()?;
    out.extend((value.len() as u32).to_le_bytes());
    out.extend(value.as_bytes());
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_precedence_and_typed_first_query_value() {
        let cfg=Json::parse(r#"{"routes":{"Item":{"path":"/:id","query":{"n":{"field":"num","kind":"number"},"b":{"field":"flag","kind":"bool"},"t":"text"}},"Fixed":{"path":"/fixed"}},"fallback":"Missing"}"#).unwrap();
        let specs = routes(&cfg).unwrap();
        let sample = |path, search| parse(&cfg, &specs, "/app/", path, search);
        assert_eq!(sample("/app/fixed/", ""), r#"{"tag":"Fixed","value":null}"#);
        for query in ["n=01", "n=1e999", "b=False", "b=1"] {
            assert_eq!(sample("/app/x", query), r#"{"tag":"Missing","value":null}"#);
        }
        let raw = sample("/app/a%2Fb", "?n=1&n=2&b=false&t=one+two");
        let route = Json::parse(&raw).unwrap();
        assert_eq!(
            format_url(&specs, "/app/", &route),
            "/app/a%2Fb?n=1&b=false&t=one+two"
        );
        assert_eq!(component("a%20%ff"), "a%20%ff");
        assert_eq!(component("a+b"), "a+b");
    }
    #[test]
    fn array_routes_preserve_compiled_order() {
        let cfg=Json::parse(r#"{"routes":[{"tag":"First","payload":true,"segments":[{"field":"id"}]},{"tag":"Other","segments":[{"literal":"x"}]}]}"#).unwrap();
        assert_eq!(
            parse(&cfg, &routes(&cfg).unwrap(), "/", "/x", ""),
            r#"{"tag":"First","value":{"id":"x"}}"#
        );
    }
}
