use super::{Writer, expression};
use crate::Diagnostic;

#[derive(Clone, Copy)]
enum Kind {
    Open,
    Close,
    Else,
    Void,
    Text,
}
struct Part {
    text: String,
    kind: Kind,
}

// Called only after the language parser has validated balanced tags/expressions.
fn expression_end(source: &str) -> usize {
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in source.char_indices() {
        if quoted {
            if c == '"' && !escaped {
                quoted = false;
            }
            escaped = c == '\\' && !escaped;
        } else if c == '"' {
            quoted = true;
        } else if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
    }
    source.len()
}

fn binding(source: &str) -> Result<String, Diagnostic> {
    let body = &source[1..source.len() - 1];
    for prefix in ["#if ", "#each ", "#outlet "] {
        if let Some(body) = body.strip_prefix(prefix) {
            return Ok(format!("{{{prefix}{}}}", expression(body)?));
        }
    }
    if body.starts_with(['/', ':']) {
        return Ok(source.into());
    }
    Ok(format!("{{{}}}", expression(body)?))
}

fn tag(source: &str) -> Result<(String, usize), Diagnostic> {
    let mut text = String::new();
    let mut at = 0;
    let mut pending_space = false;
    while at < source.len() {
        let c = source[at..].chars().next().unwrap();
        if c.is_whitespace() {
            pending_space = true;
            at += c.len_utf8();
            continue;
        }
        if pending_space && !matches!(c, '=' | '>') && !text.ends_with('=') {
            text.push(' ');
        }
        pending_space = false;
        if c == '{' {
            let n = expression_end(&source[at..]);
            text.push_str(&binding(&source[at..at + n])?);
            at += n;
        } else if c == '"' {
            // Static HTML attributes use entities, not JSON backslash escapes.
            let n = source[at + 1..].find('"').unwrap() + 2;
            text.push_str(&source[at..at + n]);
            at += n;
        } else {
            text.push(c);
            at += c.len_utf8();
            if c == '>' {
                break;
            }
        }
    }
    Ok((text, at))
}

pub(super) fn format(source: &str, out: &mut Writer) -> Result<bool, Diagnostic> {
    let mut parts = Vec::new();
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        let (text, len, kind) = if rest.starts_with('<') {
            let (text, len) = tag(rest)?;
            let kind = if rest.starts_with("</") {
                Kind::Close
            } else if text.ends_with("/>")
                || ["input", "br", "hr", "img"].iter().any(|name| {
                    rest[1..].strip_prefix(name).is_some_and(|tail| {
                        tail.starts_with('>') || tail.starts_with(char::is_whitespace)
                    })
                })
            {
                Kind::Void
            } else {
                Kind::Open
            };
            (text, len, kind)
        } else if rest.starts_with('{') {
            let len = expression_end(rest);
            let kind = if rest.starts_with("{#") {
                Kind::Open
            } else if rest.starts_with("{/") {
                Kind::Close
            } else if rest.starts_with("{:") {
                Kind::Else
            } else {
                Kind::Text
            };
            (binding(&rest[..len])?, len, kind)
        } else {
            let len = rest.find(['<', '{']).unwrap_or(rest.len());
            let raw = &rest[..len];
            if raw.trim().is_empty() && raw.contains('\n') {
                at += len;
                continue;
            }
            (raw.into(), len, Kind::Text)
        };
        parts.push(Part { text, kind });
        at += len;
    }
    let mut previous_text = false;
    let mut previous_open = false;
    for part in &parts {
        let is_text = matches!(part.kind, Kind::Text);
        if matches!(part.kind, Kind::Close | Kind::Else) {
            out.depth -= 1;
        }
        let text = wrap_tag(&part.text, out.depth);
        if !previous_text && !is_text && !(previous_open && matches!(part.kind, Kind::Close)) {
            out.newline();
            out.write(&text);
        } else {
            // Never indent or trim a boundary next to a text/interpolation node.
            out.text.push_str(&text);
        }
        if matches!(part.kind, Kind::Open | Kind::Else) {
            out.depth += 1;
        }
        previous_text = is_text;
        previous_open = matches!(part.kind, Kind::Open);
    }
    if !previous_text {
        out.newline();
    }
    Ok(!previous_text)
}

fn wrap_tag(text: &str, depth: usize) -> String {
    if !text.starts_with('<') || text.starts_with("</") || text.chars().count() + depth * 2 <= 100 {
        return text.into();
    }
    let (body_end, close) = if let Some(stripped) = text.strip_suffix("/>") {
        (stripped.trim_end().len(), "/>")
    } else {
        (text.len() - 1, ">")
    };
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut at = 0;
    // Split only between attributes, never inside a value or expression.
    while at < body_end {
        let c = text[at..].chars().next().unwrap();
        match c {
            '"' => at += text[at + 1..].find('"').unwrap() + 2,
            '{' => at += expression_end(&text[at..]),
            ' ' => {
                chunks.push(&text[start..at]);
                at += 1;
                start = at;
            }
            _ => at += c.len_utf8(),
        }
    }
    chunks.push(&text[start..body_end]);
    let mut result = chunks[0].to_string();
    for attribute in &chunks[1..] {
        result.push('\n');
        result.push_str(&"  ".repeat(depth + 1));
        result.push_str(attribute);
    }
    result.push('\n');
    result.push_str(&"  ".repeat(depth));
    result.push_str(close);
    result
}
