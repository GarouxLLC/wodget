//! Deterministic, zero-dependency `SSR-HTML-v1` HTML/SVG serializer.
//!
//! Decoupled from `VdomEngine` internals (Option B Precaution P2) via a pure
//! `HtmlWriter` and explicit hydration cursor markers (`<!--wt-->` between
//! adjacent non-empty text siblings and `<!--wte-->` for empty text nodes) so
//! `try_hydrate_all` binds existing DOM nodes by exact `childNodes[index]`.
//!
//! Enforces strict `style-src 'self'` CSP compliance (never emits inline
//! `style="..."` attributes) and fail-closed `external:*` URL validation.

use crate::{
    ir_bin::{PropValue, SsrContext},
    value::{Value, parse_json},
    vdom::{LiveNode, PropKey},
};

const MAX_EXTERNAL_URL_BYTES: usize = 65_536;

/// Pure deterministic HTML5/SVG writer decoupled from `VdomEngine` internals.
#[derive(Clone, Debug, Default)]
pub struct HtmlWriter {
    buf: String,
}

impl HtmlWriter {
    pub const fn new() -> Self {
        Self { buf: String::new() }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: String::with_capacity(cap),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.buf
    }

    pub fn into_string(self) -> String {
        self.buf
    }

    pub fn push_raw(&mut self, s: &str) {
        self.buf.push_str(s);
    }

    pub fn write_comment(&mut self, body: &str) {
        self.buf.push_str("<!--");
        self.buf.push_str(body);
        self.buf.push_str("-->");
    }

    pub fn write_escaped_text(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\0' => self.buf.push('\u{FFFD}'),
                '&' => self.buf.push_str("&amp;"),
                '<' => self.buf.push_str("&lt;"),
                '>' => self.buf.push_str("&gt;"),
                '\r' => self.buf.push_str("&#13;"),
                _ => self.buf.push(ch),
            }
        }
    }

    pub fn write_escaped_attr_value(&mut self, val: &str) {
        for ch in val.chars() {
            match ch {
                '\0' => self.buf.push('\u{FFFD}'),
                '&' => self.buf.push_str("&amp;"),
                '<' => self.buf.push_str("&lt;"),
                '>' => self.buf.push_str("&gt;"),
                '"' => self.buf.push_str("&quot;"),
                '\'' => self.buf.push_str("&#39;"),
                _ => self.buf.push(ch),
            }
        }
    }

    pub fn write_attr(&mut self, name: &str, value: &str) {
        self.buf.push(' ');
        self.buf.push_str(name);
        self.buf.push_str("=\"");
        self.write_escaped_attr_value(value);
        self.buf.push('"');
    }

    pub fn write_bool_attr(&mut self, name: &str) {
        self.buf.push(' ');
        self.buf.push_str(name);
    }

    pub fn open_tag_start(&mut self, tag: &str) {
        self.buf.push('<');
        self.buf.push_str(tag);
    }

    pub fn open_tag_end(&mut self) {
        self.buf.push('>');
    }

    pub fn close_tag(&mut self, tag: &str) {
        self.buf.push_str("</");
        self.buf.push_str(tag);
        self.buf.push('>');
    }
}

/// Closed HTML5 void element table (no closing tag, no children).
pub fn is_void_element(tag: &str) -> bool {
    const VOID_TAGS: [&str; 13] = [
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source",
        "track", "wbr",
    ];
    VOID_TAGS.iter().any(|t| tag.eq_ignore_ascii_case(t))
}

const MAX_SSR_TAG_LEN: usize = 64;
const MAX_SSR_ATTR_LEN: usize = 128;

/// Validates an HTML/SVG element tag name against strict ASCII grammar and
/// rejects dangerous/raw-text HTML tags fail-closed.
pub fn is_valid_ssr_tag(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SSR_TAG_LEN {
        return false;
    }
    if !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b':' || *b == b'-')
    {
        return false;
    }
    const FORBIDDEN_TAGS: [&str; 15] = [
        "script",
        "style",
        "iframe",
        "xmp",
        "noembed",
        "noframes",
        "noscript",
        "title",
        "object",
        "embed",
        "base",
        "meta",
        "link",
        "plaintext",
        "template",
    ];
    !FORBIDDEN_TAGS.iter().any(|t| tag.eq_ignore_ascii_case(t))
}

/// Returns true for reserved host/framework `data-*` attributes that actor
/// templates must not inject into SSR HTML. The controlled `data-wodget-cid`
/// attribute is emitted separately from `control_id`.
fn is_reserved_ssr_attr(name: &str) -> bool {
    name.eq_ignore_ascii_case("data-wodget")
        || (name.len() >= 12 && name.as_bytes()[..12].eq_ignore_ascii_case(b"data-wodget-"))
        || name.eq_ignore_ascii_case("data-actor-root")
        || name.eq_ignore_ascii_case("data-compartment")
        || name.eq_ignore_ascii_case("data-ifc-actor")
}

/// Validates an HTML/SVG attribute name against strict ASCII grammar and
/// rejects inline `on*` event handler attributes fail-closed.
pub fn is_valid_ssr_attr_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SSR_ATTR_LEN {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_' || bytes[0] == b':') {
        return false;
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'.' | b':' | b'-'))
    {
        return false;
    }
    if bytes.len() >= 2 && bytes[..2].eq_ignore_ascii_case(b"on") {
        return false;
    }
    true
}

/// Escapes text for HTML5 text nodes (`&`, `<`, `>`).
pub fn escape_text(text: &str) -> String {
    let mut w = HtmlWriter::with_capacity(text.len());
    w.write_escaped_text(text);
    w.into_string()
}

/// Escapes an attribute value for double-quoted HTML5 attributes (`&`, `<`, `>`, `"`, `'`).
pub fn escape_attr(val: &str) -> String {
    let mut w = HtmlWriter::with_capacity(val.len());
    w.write_escaped_attr_value(val);
    w.into_string()
}

/// Joins `base_path` and a relative asset path into a canonical URL path.
pub fn join_base_path(base_path: &str, rel_path: &str) -> String {
    if rel_path.starts_with("http://") || rel_path.starts_with("https://") {
        return rel_path.to_owned();
    }
    let trim_base = base_path.trim_end_matches('/');
    let mut rel = rel_path;
    while let Some(stripped) = rel.strip_prefix("./") {
        rel = stripped;
    }
    let rel = rel.trim_start_matches(['/', '\\']);
    if rel.is_empty() {
        if trim_base.is_empty() {
            "/".to_owned()
        } else {
            format!("{trim_base}/")
        }
    } else if trim_base.is_empty() {
        format!("/{rel}")
    } else {
        format!("{trim_base}/{rel}")
    }
}

fn is_valid_external_hostname(host: &str) -> bool {
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    for label in host.split('.') {
        if label.is_empty() || label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    true
}

/// Strict fail-closed validation of an `external:*` URL against an actor's
/// `allowed_hosts` allowlist, matching `dom_shell/services.rs::validateExternalUrl`.
pub fn validate_external_url(raw: &str, allowed_hosts: &[String]) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_EXTERNAL_URL_BYTES {
        return None;
    }
    if raw.bytes().any(|b| b <= 0x20 || b == 0x7F || b == b'\\') {
        return None;
    }
    if raw.len() < 8 || !raw.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
        return None;
    }
    let after_scheme = &raw[8..];
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let rest = &after_scheme[authority_end..];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.contains('[')
        || authority.contains(']')
    {
        return None;
    }
    if !is_valid_external_hostname(authority) {
        return None;
    }
    if rest.bytes().any(|b| {
        !b.is_ascii_graphic()
            || matches!(
                b,
                b'\\' | b'"' | b'<' | b'>' | b'`' | b'{' | b'}' | b'|' | b'^'
            )
    }) {
        return None;
    }
    let host_lower = authority.to_ascii_lowercase();
    if !allowed_hosts
        .iter()
        .any(|allowed| allowed.as_str() == host_lower)
    {
        return None;
    }
    let mut out = String::with_capacity(8 + host_lower.len() + rest.len() + 1);
    out.push_str("https://");
    out.push_str(&host_lower);
    if rest.is_empty() || rest.starts_with('?') || rest.starts_with('#') {
        out.push('/');
    }
    out.push_str(rest);
    Some(out)
}

fn push_percent_encoded(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0x0F) as usize] as char);
}

/// Matches JS `encodeURIComponent`.
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(b as char);
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

/// Matches JS `URLSearchParams.toString()` (`application/x-www-form-urlencoded`).
fn encode_form_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b == b' ' {
            out.push('+');
        } else if b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_') {
            out.push(b as char);
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

/// Formats a canonical route URL matching `dom_shell/history.rs::formatRouteUrl`.
pub fn format_route_url(base_path: &str, cfg_json: &str, route_arg_json: &str) -> Option<String> {
    let base = if base_path.is_empty() { "/" } else { base_path };
    let trim_base = base.strip_suffix('/').unwrap_or(base);
    let cfg = parse_json(cfg_json).ok()?;
    let route = parse_json(route_arg_json).ok()?;
    let Some(routes) = cfg.get_field("routes").filter(|v| !v.is_null()) else {
        return Some(base.to_owned());
    };
    let Some(route_tag) = route.get_field("tag").and_then(Value::as_str) else {
        return Some(base.to_owned());
    };

    let (segs, query_spec): (Vec<String>, Option<&Value>) = match routes {
        Value::List(specs) => {
            let mut found = None;
            for spec in specs.iter() {
                if spec.get_field("tag").and_then(Value::as_str) == Some(route_tag) {
                    let segs = spec
                        .get_field("segments")
                        .and_then(Value::as_list)
                        .map(|list| {
                            list.iter()
                                .map(|seg| {
                                    if let Some(field) = seg.get_field("field")
                                        && !field.is_null()
                                    {
                                        format!(":{}", field.to_display_string())
                                    } else {
                                        seg.get_field("literal")
                                            .filter(|v| !v.is_null())
                                            .map(Value::to_display_string)
                                            .unwrap_or_default()
                                    }
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    found = Some((segs, spec.get_field("query")));
                    break;
                }
            }
            match found {
                Some(pair) => pair,
                None => return Some(base.to_owned()),
            }
        }
        Value::Record(entries) => {
            let mut found = None;
            for (tag, spec) in entries.iter() {
                if tag == route_tag {
                    let path_str = spec.get_field("path").and_then(Value::as_str).unwrap_or("");
                    let segs = if path_str.is_empty() || path_str == "/" {
                        Vec::new()
                    } else {
                        path_str
                            .strip_prefix('/')
                            .unwrap_or(path_str)
                            .split('/')
                            .map(str::to_owned)
                            .collect()
                    };
                    found = Some((segs, spec.get_field("query")));
                    break;
                }
            }
            match found {
                Some(pair) => pair,
                None => return Some(base.to_owned()),
            }
        }
        _ => return Some(base.to_owned()),
    };

    let route_val = route.get_field("value");
    let path = if segs.is_empty() {
        "/".to_owned()
    } else {
        let mut p = String::new();
        for seg in &segs {
            p.push('/');
            if let Some(field) = seg.strip_prefix(':') {
                let raw = route_val
                    .and_then(|v| v.get_field(field))
                    .filter(|v| !v.is_null())
                    .map(Value::to_display_string)
                    .unwrap_or_default();
                p.push_str(&encode_uri_component(&raw));
            } else {
                p.push_str(seg);
            }
        }
        p
    };

    let mut q_params: Vec<(&str, String)> = Vec::new();
    if let Some(Value::Record(q_entries)) = query_spec {
        for (qk, q_def) in q_entries.iter() {
            let field_name = match q_def {
                Value::Record(_) => q_def.get_field("field").and_then(Value::as_str),
                Value::Text(s) => Some(s.as_str()),
                _ => None,
            };
            let Some(field) = field_name else {
                continue;
            };
            let Some(val) = route_val
                .and_then(|v| v.get_field(field))
                .filter(|v| !v.is_null())
            else {
                continue;
            };
            let val_str = val.to_display_string();
            if val_str.is_empty() {
                continue;
            }
            if let Some((_, existing)) = q_params.iter_mut().find(|(k, _)| *k == qk.as_str()) {
                *existing = val_str;
            } else {
                q_params.push((qk.as_str(), val_str));
            }
        }
    }
    let mut qs = String::new();
    for (qk, val_str) in q_params {
        if !qs.is_empty() {
            qs.push('&');
        }
        qs.push_str(&encode_form_component(qk));
        qs.push('=');
        qs.push_str(&encode_form_component(&val_str));
    }

    let mut out = String::with_capacity(trim_base.len() + path.len() + qs.len() + 1);
    out.push_str(trim_base);
    out.push_str(&path);
    if !qs.is_empty() {
        out.push('?');
        out.push_str(&qs);
    }
    Some(out)
}

enum SelectState<'a> {
    Single { target: &'a str, matched: bool },
    Multiple(Vec<String>),
}

fn parse_multi_select_keys(raw_val: &str) -> Vec<String> {
    if raw_val.is_empty() {
        return Vec::new();
    }
    if raw_val.starts_with('[')
        && let Ok(Value::List(items)) = parse_json(raw_val)
    {
        return items.iter().map(Value::to_display_string).collect();
    }
    raw_val.split(',').map(str::to_owned).collect()
}

fn collect_text_content(nodes: &[LiveNode], out: &mut String) {
    for node in nodes {
        match node {
            LiveNode::Text { text, .. } => out.push_str(text),
            LiveNode::Element { children, .. }
            | LiveNode::If { children, .. }
            | LiveNode::Group { children } => collect_text_content(children, out),
            LiveNode::Each { rows } => {
                for (_, row_nodes) in rows {
                    collect_text_content(row_nodes, out);
                }
            }
        }
    }
}

fn strip_and_collapse_ascii_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for ch in s.chars() {
        if matches!(ch, '\t' | '\n' | '\x0C' | '\r' | ' ') {
            if !out.is_empty() {
                in_ws = true;
            }
        } else {
            if in_ws {
                out.push(' ');
                in_ws = false;
            }
            out.push(ch);
        }
    }
    out
}

fn get_attr_ci<'a>(attrs: &'a crate::value::FlatMap<String, String>, key: &str) -> Option<&'a str> {
    if let Some(v) = attrs.get(key) {
        return Some(v.as_str());
    }
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn has_attr_ci(attrs: &crate::value::FlatMap<String, String>, key: &str) -> bool {
    get_attr_ci(attrs, key).is_some()
}

fn is_prop_controlled_attr(
    name: &str,
    tag: &str,
    is_svg: bool,
    props_keys: impl Fn(PropKey) -> bool,
) -> bool {
    if name.eq_ignore_ascii_case("disabled") {
        props_keys(PropKey::Disabled)
    } else if name.eq_ignore_ascii_case("checked") {
        props_keys(PropKey::Checked)
    } else if name.eq_ignore_ascii_case("hidden") {
        props_keys(PropKey::Hidden)
    } else if name.eq_ignore_ascii_case("inert") {
        props_keys(PropKey::Inert)
    } else if name.eq_ignore_ascii_case("readonly") {
        props_keys(PropKey::ReadOnly)
    } else if name.eq_ignore_ascii_case("required") {
        props_keys(PropKey::Required)
    } else if name.eq_ignore_ascii_case("open") {
        props_keys(PropKey::Open)
    } else if name.eq_ignore_ascii_case("value")
        && !is_svg
        && (tag.eq_ignore_ascii_case("input")
            || tag.eq_ignore_ascii_case("textarea")
            || tag.eq_ignore_ascii_case("select"))
    {
        props_keys(PropKey::Value)
    } else {
        false
    }
}

/// Serializes an actor's live node slice into deterministic `SSR-HTML-v1` inner HTML.
pub(crate) fn render_live_nodes(
    nodes: &[LiveNode],
    actor_idx: usize,
    ctx: &SsrContext,
) -> Result<String, String> {
    let mut writer = HtmlWriter::new();
    let mut prev_was_nonempty_text = false;
    let mut leading_pre_newline = false;
    write_nodes(
        &mut writer,
        nodes,
        actor_idx,
        ctx,
        &mut prev_was_nonempty_text,
        &mut leading_pre_newline,
        None,
    )?;
    Ok(writer.into_string())
}

fn write_nodes(
    w: &mut HtmlWriter,
    nodes: &[LiveNode],
    actor_idx: usize,
    ctx: &SsrContext,
    prev_was_nonempty_text: &mut bool,
    leading_pre_newline: &mut bool,
    mut select_state: Option<&mut SelectState<'_>>,
) -> Result<(), String> {
    for node in nodes {
        write_node(
            w,
            node,
            actor_idx,
            ctx,
            prev_was_nonempty_text,
            leading_pre_newline,
            select_state.as_deref_mut(),
        )?;
    }
    Ok(())
}

fn write_node(
    w: &mut HtmlWriter,
    node: &LiveNode,
    actor_idx: usize,
    ctx: &SsrContext,
    prev_was_nonempty_text: &mut bool,
    leading_pre_newline: &mut bool,
    mut select_state: Option<&mut SelectState<'_>>,
) -> Result<(), String> {
    match node {
        LiveNode::Text { text, .. } => {
            if text.is_empty() {
                *leading_pre_newline = false;
                w.write_comment("wte");
                *prev_was_nonempty_text = false;
            } else {
                if *leading_pre_newline {
                    *leading_pre_newline = false;
                    if text.starts_with('\n') || text.starts_with('\r') {
                        w.push_raw("\n");
                    }
                }
                if *prev_was_nonempty_text {
                    w.write_comment("wt");
                }
                w.write_escaped_text(text);
                *prev_was_nonempty_text = true;
            }
            Ok(())
        }
        LiveNode::Element {
            tag,
            is_svg,
            control_id,
            attrs,
            props,
            popover_open,
            children,
            ..
        } => {
            if !is_valid_ssr_tag(tag) {
                return Err("SSR_INVALID_TAG".to_owned());
            }
            *leading_pre_newline = false;
            *prev_was_nonempty_text = false;
            w.open_tag_start(tag);

            let external_op = get_attr_ci(attrs, "data-external-op");
            let route_href = if external_op.is_none() {
                if let (Some(route_op_name), Some(route_arg)) = (
                    get_attr_ci(attrs, "data-route-op"),
                    get_attr_ci(attrs, "data-route-arg"),
                ) {
                    let route_ops = if !ctx.actor_route_ops.is_empty() {
                        ctx.actor_route_ops
                            .get(actor_idx)
                            .map(Vec::as_slice)
                            .unwrap_or(&[])
                    } else {
                        ctx.route_ops.as_slice()
                    };
                    route_ops
                        .iter()
                        .find(|op| op.op_name == route_op_name)
                        .and_then(|op| format_route_url(&ctx.base_path, &op.cfg_json, route_arg))
                } else {
                    None
                }
            } else {
                None
            };
            let mut emitted_href = false;

            for (name, value) in attrs {
                // Strict CSP: never emit inline `style="..."` HTML attributes.
                if name.eq_ignore_ascii_case("style") {
                    continue;
                }
                if !is_valid_ssr_attr_name(name) {
                    return Err("SSR_INVALID_ATTR".to_owned());
                }
                // Omit reserved host/framework attributes (`data-wodget`, `data-wodget-*`,
                // `data-actor-root`, `data-compartment`, `data-ifc-actor`). The controlled
                // `data-wodget-cid` attribute is emitted separately from `control_id`.
                if is_reserved_ssr_attr(name) {
                    continue;
                }
                // Omit compiler-only `native:*` attributes and JS-only `indeterminate`.
                if (name.len() >= 7 && name.as_bytes()[..7].eq_ignore_ascii_case(b"native:"))
                    || name.eq_ignore_ascii_case("indeterminate")
                {
                    continue;
                }
                if !*is_svg && popover_open.is_some() && name.eq_ignore_ascii_case("popover") {
                    continue;
                }
                if is_prop_controlled_attr(name, tag, *is_svg, |k| props.contains_key(&k)) {
                    continue;
                }
                if !*is_svg
                    && tag.eq_ignore_ascii_case("option")
                    && select_state.is_some()
                    && name.eq_ignore_ascii_case("selected")
                {
                    continue;
                }
                if !*is_svg && name.eq_ignore_ascii_case("multiple") {
                    if value.is_empty()
                        || value.eq_ignore_ascii_case("true")
                        || value.eq_ignore_ascii_case("multiple")
                    {
                        w.write_bool_attr("multiple");
                    }
                    continue;
                }
                if !*is_svg && tag.eq_ignore_ascii_case("img") && name.eq_ignore_ascii_case("src") {
                    if let Some((_, asset_path)) = ctx.assets.iter().find(|(sym, _)| sym == value) {
                        if asset_path.starts_with('/')
                            && !asset_path.starts_with("//")
                            && !asset_path.starts_with("/\\")
                        {
                            w.write_attr("src", asset_path);
                        } else {
                            let resolved = join_base_path(&ctx.base_path, asset_path);
                            w.write_attr("src", &resolved);
                        }
                    } else {
                        w.write_attr("src", value);
                    }
                    continue;
                }
                if name.eq_ignore_ascii_case("href") {
                    emitted_href = true;
                    if let Some(ext_op) = external_op {
                        let valid_href = ctx
                            .actor_external_ops
                            .get(actor_idx)
                            .and_then(|ops| ops.iter().find(|op| op.op_name == ext_op))
                            .and_then(|op| validate_external_url(value, &op.allowed_hosts));
                        if let Some(valid) = valid_href {
                            w.write_attr("href", &valid);
                        }
                        continue;
                    }
                    if let Some(formatted) = &route_href {
                        w.write_attr("href", formatted);
                        continue;
                    }
                }
                w.write_attr(name, value);
            }

            if !emitted_href && let Some(formatted) = &route_href {
                w.write_attr("href", formatted);
            }

            if let Some(cid) = control_id.as_deref() {
                w.write_attr("data-wodget-cid", cid);
            }

            // Emit `popover="manual"` so closed popovers stay hidden under strict CSP.
            if !*is_svg && popover_open.is_some() {
                w.write_attr("popover", "manual");
            }

            // Default `<button type="button">` matching `dom-shell.mjs`.
            if !*is_svg && tag.eq_ignore_ascii_case("button") && !has_attr_ci(attrs, "type") {
                w.write_attr("type", "button");
            }
            // Default `<form novalidate>` under `web-uix-1` matching `dom-shell.mjs`.
            if !*is_svg
                && tag.eq_ignore_ascii_case("form")
                && ctx.profile == "web-uix-1"
                && !has_attr_ci(attrs, "novalidate")
            {
                w.write_bool_attr("novalidate");
            }

            // Serialize `PropKey` values into initial HTML attributes.
            let mut textarea_value: Option<&str> = None;
            let mut select_value: Option<&str> = None;
            for (prop_key, prop_val) in props {
                match (prop_key, prop_val) {
                    (PropKey::Disabled, PropValue::Disabled(true)) => w.write_bool_attr("disabled"),
                    (PropKey::Checked, PropValue::Checked(true)) => w.write_bool_attr("checked"),
                    (PropKey::Hidden, PropValue::Hidden(true)) => w.write_bool_attr("hidden"),
                    (PropKey::Inert, PropValue::Inert(true)) => w.write_bool_attr("inert"),
                    (PropKey::ReadOnly, PropValue::ReadOnly(true)) => w.write_bool_attr("readonly"),
                    (PropKey::Required, PropValue::Required(true)) => w.write_bool_attr("required"),
                    (PropKey::Open, PropValue::Open(true)) => w.write_bool_attr("open"),
                    (PropKey::Value, PropValue::Value(v)) if !*is_svg => {
                        if tag.eq_ignore_ascii_case("input") {
                            w.write_attr("value", v);
                        } else if tag.eq_ignore_ascii_case("textarea") {
                            textarea_value = Some(v.as_str());
                        } else if tag.eq_ignore_ascii_case("select") {
                            select_value = Some(v.as_str());
                        }
                    }
                    _ => {}
                }
            }

            // Mark matching `<option>` inside controlled `<select>`.
            if !*is_svg
                && tag.eq_ignore_ascii_case("option")
                && let Some(state) = select_state.as_deref_mut()
            {
                let opt_key = if let Some(v) = get_attr_ci(attrs, "value") {
                    v.to_owned()
                } else {
                    let mut text = String::new();
                    collect_text_content(children, &mut text);
                    strip_and_collapse_ascii_whitespace(&text)
                };
                let is_selected = match state {
                    SelectState::Single { target, matched } => {
                        if !*matched && opt_key == *target {
                            *matched = true;
                            true
                        } else {
                            false
                        }
                    }
                    SelectState::Multiple(keys) => keys.iter().any(|k| k == &opt_key),
                };
                if is_selected {
                    w.write_bool_attr("selected");
                }
            }

            w.open_tag_end();

            if !*is_svg && is_void_element(tag) {
                return Ok(());
            }

            if !*is_svg && tag.eq_ignore_ascii_case("textarea") {
                let collected;
                let content = if let Some(val) = textarea_value {
                    val
                } else {
                    let mut text = String::new();
                    collect_text_content(children, &mut text);
                    collected = text;
                    collected.as_str()
                };
                if content.starts_with('\n') || content.starts_with('\r') {
                    w.push_raw("\n");
                }
                w.write_escaped_text(content);
            } else if !*is_svg
                && tag.eq_ignore_ascii_case("select")
                && let Some(raw_val) = select_value
            {
                let is_multiple = get_attr_ci(attrs, "multiple").is_some_and(|v| {
                    v.is_empty()
                        || v.eq_ignore_ascii_case("true")
                        || v.eq_ignore_ascii_case("multiple")
                });
                let mut child_select_state = if is_multiple {
                    SelectState::Multiple(parse_multi_select_keys(raw_val))
                } else {
                    SelectState::Single {
                        target: raw_val,
                        matched: false,
                    }
                };
                let mut child_prev_text = false;
                let mut child_leading_pre = false;
                write_nodes(
                    w,
                    children,
                    actor_idx,
                    ctx,
                    &mut child_prev_text,
                    &mut child_leading_pre,
                    Some(&mut child_select_state),
                )?;
            } else {
                let mut child_prev_text = false;
                let mut child_leading_pre = !*is_svg && tag.eq_ignore_ascii_case("pre");
                let forwarded_select = if !*is_svg && tag.eq_ignore_ascii_case("optgroup") {
                    select_state
                } else {
                    None
                };
                write_nodes(
                    w,
                    children,
                    actor_idx,
                    ctx,
                    &mut child_prev_text,
                    &mut child_leading_pre,
                    forwarded_select,
                )?;
            }

            w.close_tag(tag);
            Ok(())
        }
        LiveNode::If { children, .. } | LiveNode::Group { children } => write_nodes(
            w,
            children,
            actor_idx,
            ctx,
            prev_was_nonempty_text,
            leading_pre_newline,
            select_state,
        ),
        LiveNode::Each { rows } => {
            for (_, row_nodes) in rows {
                write_nodes(
                    w,
                    row_nodes,
                    actor_idx,
                    ctx,
                    prev_was_nonempty_text,
                    leading_pre_newline,
                    select_state.as_deref_mut(),
                )?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::FlatMap;

    fn img_node(node_id: u32, src: &str, alt: &str) -> LiveNode {
        LiveNode::Element {
            node_id,
            tag: "img".to_owned(),
            is_svg: false,
            control_id: None,
            attrs: FlatMap::from_unsorted(vec![
                ("src".to_owned(), src.to_owned()),
                ("alt".to_owned(), alt.to_owned()),
            ]),
            props: FlatMap::new(),
            listeners: FlatMap::new(),
            dialog_open: None,
            popover_open: None,
            observe_snapshot: None,
            host: None,
            children: Vec::new(),
        }
    }

    #[test]
    fn img_src_resolves_relative_and_preserves_explicit_root_relative_asset_urls() {
        let ctx = SsrContext {
            base_path: "/app".to_owned(),
            profile: "web-uix-1".to_owned(),
            assets: vec![
                ("rel_logo".to_owned(), "assets/logo.png".to_owned()),
                (
                    "root_rel_logo".to_owned(),
                    "/static/v1/assets/logo.png".to_owned(),
                ),
                (
                    "proto_rel_logo".to_owned(),
                    "//cdn.example.invalid/logo.png".to_owned(),
                ),
                (
                    "backslash_proto_rel_logo".to_owned(),
                    r"/\evil.test/x.png".to_owned(),
                ),
            ],
            ..SsrContext::default()
        };

        let nodes = vec![
            img_node(1, "rel_logo", "Relative"),
            img_node(2, "root_rel_logo", "RootRelative"),
            img_node(3, "proto_rel_logo", "ProtoRelative"),
            img_node(4, "backslash_proto_rel_logo", "BackslashProtoRelative"),
        ];

        let html = render_live_nodes(&nodes, 0, &ctx).expect("render img nodes");
        assert_eq!(
            html,
            concat!(
                r#"<img alt="Relative" src="/app/assets/logo.png">"#,
                r#"<img alt="RootRelative" src="/static/v1/assets/logo.png">"#,
                r#"<img alt="ProtoRelative" src="/app/cdn.example.invalid/logo.png">"#,
                r#"<img alt="BackslashProtoRelative" src="/app/evil.test/x.png">"#,
            )
        );

        let root_ctx = SsrContext {
            base_path: "/".to_owned(),
            ..ctx
        };
        let root_html = render_live_nodes(
            &[img_node(5, "backslash_proto_rel_logo", "RootBackslash")],
            0,
            &root_ctx,
        )
        .expect("render root base backslash img");
        assert_eq!(
            root_html,
            r#"<img alt="RootBackslash" src="/evil.test/x.png">"#,
        );
    }

    #[test]
    fn actor_route_ops_are_strictly_scoped_per_actor_without_global_fallback() {
        use crate::ir_bin::{SsrRouteOp, decode_ssr_context, encode_ssr_context};

        let link = LiveNode::Element {
            node_id: 1,
            tag: "a".to_owned(),
            is_svg: false,
            control_id: None,
            attrs: FlatMap::from_unsorted(vec![
                ("data-route-op".to_owned(), "push_route".to_owned()),
                (
                    "data-route-arg".to_owned(),
                    r#"{"tag":"Detail","value":{"id":"42"}}"#.to_owned(),
                ),
            ]),
            props: FlatMap::new(),
            listeners: FlatMap::new(),
            dialog_open: None,
            popover_open: None,
            observe_snapshot: None,
            host: None,
            children: Vec::new(),
        };
        let route_op = SsrRouteOp {
            op_name: "push_route".to_owned(),
            cfg_json: r#"{"routes":{"Detail":{"path":"/items/:id"}}}"#.to_owned(),
        };

        // When `actor_route_ops` is populated, lookup is strictly per-actor and
        // MUST NOT fall back to `ctx.route_ops` even if `ctx.route_ops` is non-empty.
        let scoped_ctx = SsrContext {
            base_path: "/app".to_owned(),
            profile: "web-uix-1".to_owned(),
            route_ops: vec![route_op.clone()],
            actor_route_ops: vec![vec![route_op.clone()], Vec::new()],
            ..SsrContext::default()
        };
        let encoded = encode_ssr_context(&scoped_ctx);
        assert_eq!(decode_ssr_context(&encoded), Ok(scoped_ctx.clone()));

        let actor0_html = render_live_nodes(std::slice::from_ref(&link), 0, &scoped_ctx).unwrap();
        assert!(
            actor0_html.contains(r#"href="/app/items/42""#),
            "authorized actor 0 should get formatted href, got: {actor0_html}"
        );
        let actor1_html = render_live_nodes(std::slice::from_ref(&link), 1, &scoped_ctx).unwrap();
        assert!(
            !actor1_html.contains("href="),
            "unauthorized actor 1 must NOT get href or fall back to route_ops, got: {actor1_html}"
        );
        let actor2_html = render_live_nodes(std::slice::from_ref(&link), 2, &scoped_ctx).unwrap();
        assert!(
            !actor2_html.contains("href="),
            "out-of-range actor 2 must NOT fall back to route_ops, got: {actor2_html}"
        );

        // Legacy callers with empty `actor_route_ops` still resolve via `ctx.route_ops`,
        // and legacy 5-field wire payloads decode cleanly with empty `actor_route_ops`.
        let legacy_ctx = SsrContext {
            base_path: "/app".to_owned(),
            profile: "web-uix-1".to_owned(),
            route_ops: vec![route_op],
            actor_route_ops: Vec::new(),
            ..SsrContext::default()
        };
        let legacy_encoded = encode_ssr_context(&legacy_ctx);
        // Strip the trailing 4-byte empty `actor_route_ops` count to simulate a v1 5-field buffer.
        let legacy_v1_bytes = &legacy_encoded[..legacy_encoded.len() - 4];
        assert_eq!(decode_ssr_context(legacy_v1_bytes), Ok(legacy_ctx.clone()));
        let legacy_html = render_live_nodes(std::slice::from_ref(&link), 1, &legacy_ctx).unwrap();
        assert!(
            legacy_html.contains(r#"href="/app/items/42""#),
            "legacy empty actor_route_ops should fall back to route_ops, got: {legacy_html}"
        );
    }
}
