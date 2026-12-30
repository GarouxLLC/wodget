//! Policy over observations. DOM handles, base URL parsing and CSSOM calls
//! remain with the browser. No DOM mutation precedes a complete layout plan.
use super::*;
use std::collections::BTreeSet;
use wodget_dom_vocab::layout::*;

fn put(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u32).to_le_bytes());
    out.extend(s.as_bytes());
}

fn layout(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<(), i32> {
    let mut slots = BTreeSet::new();
    let mut stack = vec![r.u32()?];
    let mut count = 0;
    while let Some(n) = stack.last_mut() {
        if *n == 0 {
            stack.pop();
            if !stack.is_empty() {
                out.push(4)
            }
            continue;
        }
        *n -= 1;
        count += 1;
        if count > MAX_LAYOUT_NODES {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        match r.text()? {
            "text" => {
                out.push(1);
                put(out, r.text()?)
            }
            "slot" => {
                let id = r.text()?;
                if !is_valid_layout_slot_id(id)
                    || !slots.insert(id)
                    || slots.len() > MAX_LAYOUT_SLOTS
                {
                    return Err(ERR_PROTOCOL);
                }
                out.push(2);
                put(out, id);
            }
            "element" => {
                let tag = r.text()?;
                if stack.len() > MAX_LAYOUT_DEPTH || !is_allowed_layout_tag(tag) {
                    return Err(ERR_PROTOCOL);
                }
                out.push(3);
                put(out, &tag.to_ascii_lowercase());
                let attrs = r.u32()?;
                out.extend(attrs.to_le_bytes());
                for _ in 0..attrs {
                    let name = r.text()?;
                    if !is_allowed_layout_attr(name) {
                        return Err(ERR_PROTOCOL);
                    }
                    put(out, name);
                    put(out, r.text()?);
                }
                stack.push(r.u32()?);
            }
            _ => return Err(ERR_INVALID_TAG),
        }
    }
    r.end()?;
    out.push(0);
    Ok(())
}

fn safe_path(raw: &str) -> bool {
    if raw.is_empty()
        || raw.starts_with("//")
        || raw
            .bytes()
            .any(|b| b <= 32 || matches!(b, 127 | b'\\' | b'?' | b'#'))
    {
        return false;
    }
    for (i, b) in raw.bytes().enumerate() {
        if b == b'%' {
            let Some(value) = raw
                .get(i + 1..i + 3)
                .filter(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
                .and_then(|s| u8::from_str_radix(s, 16).ok())
            else {
                return false;
            };
            if value <= 32 || matches!(value, 35 | 37 | 46 | 47 | 63 | 92 | 127) {
                return false;
            }
        }
    }
    let mut path = raw;
    if let Some((scheme, rest)) = raw.split_once(':')
        && scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    {
        if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
            return false;
        }
        let Some(rest) = rest.strip_prefix("//") else {
            return false;
        };
        let (host, tail) = rest.split_once('/').unwrap_or((rest, ""));
        if host.contains('@') {
            return false;
        }
        path = tail;
    }
    !path.split('/').any(|part| matches!(part, "." | ".."))
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
}

pub(super) fn plan(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    match r.byte()? {
        LAYOUT => {
            let start = out.len();
            if layout(r, out).is_err() {
                out.truncate(start);
                return Ok(REJECT);
            }
        }
        STYLE => {
            let css = r.text()?;
            r.end()?;
            let offset = out.len();
            out.extend(0u32.to_le_bytes());
            let mut count = 0u32;
            for decl in css.split(';') {
                if let Some((k, v)) = decl.split_once(':')
                    && !trim(k).is_empty()
                {
                    put(out, trim(k));
                    put(out, trim(v));
                    count += 1;
                }
            }
            out[offset..offset + 4].copy_from_slice(&count.to_le_bytes());
        }
        ASSET => {
            let raw = r.text()?;
            let scheme = r.text()?;
            let credentials = r.byte()?;
            let origin = r.text()?;
            let mut allowed = false;
            for _ in 0..r.u32()? {
                allowed |= r.text()? == origin
            }
            r.end()?;
            out.push(u8::from(
                allowed
                    && credentials == 0
                    && matches!(scheme, "http:" | "https:")
                    && safe_path(raw),
            ));
        }
        _ => return Err(ERR_INVALID_TAG),
    }
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_matches_loader() {
        for path in [
            "./a",
            "/../a",
            "/a?x",
            "//app",
            "data:image",
            "/a%2e",
            "/%2F",
            "/%",
            "https://u@a/img",
            "/%+f",
        ] {
            assert!(!safe_path(path), "{path}")
        }
        for path in ["/assets/p.png", "HTTPS://images.test/a", "icons/a%41"] {
            assert!(safe_path(path))
        }
    }
    #[test]
    fn validates_before_publication() {
        let mut rows = Vec::new();
        rows.push(LAYOUT);
        rows.extend(2u32.to_le_bytes());
        for _ in 0..2 {
            put(&mut rows, "slot");
            put(&mut rows, "a0")
        }
        let mut out = vec![7; 12];
        assert_eq!(plan(Reader(&rows), &mut out), Ok(REJECT));
        assert_eq!(out, [7; 12]);
    }
}
