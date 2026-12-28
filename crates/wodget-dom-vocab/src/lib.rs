//! Shared closed DOM vocabulary for Wodget compiler admission, SSR serialization,
//! WIR admission, and `fetch-broker-wasm` frame/adopt verification.
//!
//! `no_std`, allocation-free, panic-free, and WASM-friendly.

#![no_std]
#![forbid(unsafe_code)]

/// Versioned ABI identifier for the closed HTML/SVG DOM vocabulary.
pub const DOM_VOCAB_ABI_VERSION: u32 = 1;

pub const MAX_TAG_NAME_BYTES: usize = 64;
pub const MAX_ATTR_NAME_BYTES: usize = 128;
pub const MAX_ATTR_VALUE_BYTES: usize = 4096;

/// Validation context controlling runtime-only exceptions (controlled `data-wodget-cid`,
/// typed `--*` CSS custom properties on `style`, and `native:range` metadata).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrContext {
    /// Compiler template admission (strictest: no `style`, no `data-wodget*`, no `native:*`).
    CompilerStatic,
    /// SSR HTML serialization of actor-authored attributes (no `style`, no `data-wodget*`).
    SsrSerialize,
    /// SSR `adopt` DOM walk (allows controlled `data-wodget-cid`, forbids `style` and all other `data-wodget*`).
    SsrAdopt,
    /// Runtime `WFRM` `OP_SET_ATTR` validation (allows controlled `data-wodget-cid`,
    /// `--*`-only CSS custom properties in `style`, and `native:range` on `<input>`).
    WfrmPatch,
}

/// Deterministic failure reasons returned by [`validate_attr`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VocabError {
    InvalidTag = 1,
    InvalidAttrName = 2,
    EventHandlerAttr = 3,
    ReservedAttr = 4,
    DisallowedAttr = 5,
    UnsafeUrl = 6,
    UnsafeStyle = 7,
    UnsafeSvgUrlRef = 8,
    AttrValueTooLong = 9,
}

/// Legacy profile tag allowlist (HTML + SVG), matching `src/backends/web/admission.rs::TAGS`.
pub const LEGACY_TAGS: &[&str] = &[
    "section",
    "div",
    "article",
    "header",
    "footer",
    "main",
    "nav",
    "aside",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "p",
    "span",
    "strong",
    "em",
    "small",
    "b",
    "i",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "caption",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "label",
    "input",
    "textarea",
    "button",
    "form",
    "output",
    "br",
    "hr",
    "select",
    "option",
    "svg",
    "g",
    "circle",
    "rect",
    "line",
    "path",
    "text",
    "polyline",
    "polygon",
    "ellipse",
    "tspan",
    "defs",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "marker",
    "dialog",
    "a",
];

/// Additional HTML tags enabled by `web-uix-1`, matching `src/backends/web/native.rs::CORE_TAGS`.
pub const UIX1_EXTRA_HTML_TAGS: &[&str] = &[
    "img",
    "fieldset",
    "legend",
    "optgroup",
    "details",
    "summary",
    "pre",
    "code",
    "blockquote",
    "mark",
    "s",
    "del",
    "ins",
    "kbd",
    "figure",
    "figcaption",
    "progress",
    "meter",
];

/// Closed SVG element allowlist (exact case-sensitive SVG tag names).
pub const SVG_TAGS: &[&str] = &[
    "svg",
    "g",
    "circle",
    "rect",
    "line",
    "path",
    "text",
    "polyline",
    "polygon",
    "ellipse",
    "tspan",
    "defs",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "marker",
];

/// HTML5 void element names (no closing tag, no child nodes).
pub const HTML_VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Closed set of URL-bearing HTML/SVG attribute names (lowercase canonical form).
pub const URL_ATTRS: &[&str] = &[
    "href",
    "src",
    "action",
    "formaction",
    "xlink:href",
    "cite",
    "poster",
    "data",
    "background",
    "ping",
    "srcset",
    "manifest",
    "codebase",
    "longdesc",
    "usemap",
    "profile",
    "dynsrc",
    "lowsrc",
];

/// Returns `true` if `tag` is in the closed SVG tag allowlist (case-sensitive).
pub fn is_svg_tag(tag: &str) -> bool {
    SVG_TAGS.contains(&tag)
}

/// Returns `true` for non-interactive SVG definition / text-span tags.
pub fn is_svg_non_interactive_tag(tag: &str) -> bool {
    matches!(
        tag,
        "defs" | "linearGradient" | "radialGradient" | "stop" | "clipPath" | "marker" | "tspan"
    )
}

/// Returns `true` for SVG tags that accept a `transform` attribute.
pub fn is_svg_transform_tag(tag: &str) -> bool {
    matches!(
        tag,
        "g" | "rect" | "circle" | "ellipse" | "line" | "path" | "polyline" | "polygon" | "text"
    )
}

/// Returns `true` for SVG tags that accept `marker-start` / `marker-mid` / `marker-end`.
pub fn is_svg_marker_target_tag(tag: &str) -> bool {
    matches!(tag, "line" | "path" | "polyline" | "polygon")
}

/// Returns `true` if `tag` is an allowed HTML tag (exact lowercase match).
pub fn is_allowed_html_tag(tag: &str) -> bool {
    (!is_svg_tag(tag) && LEGACY_TAGS.contains(&tag)) || UIX1_EXTRA_HTML_TAGS.contains(&tag)
}

/// Returns `true` if `tag` matches an allowed HTML tag ASCII case-insensitively.
pub fn is_allowed_html_tag_ci(tag: &str) -> bool {
    if tag.is_empty() || tag.len() > MAX_TAG_NAME_BYTES {
        return false;
    }
    LEGACY_TAGS
        .iter()
        .any(|&t| !is_svg_tag(t) && tag.eq_ignore_ascii_case(t))
        || UIX1_EXTRA_HTML_TAGS
            .iter()
            .any(|&t| tag.eq_ignore_ascii_case(t))
}

/// Returns `true` if `tag` is allowed in the requested namespace (`is_svg`).
///
/// HTML tags match ASCII case-insensitively (to accept normalized browser `tagName`
/// during SSR `adopt`), whereas SVG tags match exact case (`linearGradient`, `clipPath`, etc.).
pub fn is_allowed_tag(tag: &str, is_svg: bool) -> bool {
    if tag.is_empty() || tag.len() > MAX_TAG_NAME_BYTES {
        return false;
    }
    if is_svg {
        is_svg_tag(tag)
    } else {
        is_allowed_html_tag_ci(tag)
    }
}

/// Returns `true` if `tag` is allowed in either HTML or SVG namespace.
pub fn is_allowed_tag_any_ns(tag: &str) -> bool {
    is_allowed_html_tag_ci(tag) || is_svg_tag(tag)
}

/// Returns `true` if `tag` is an HTML5 void element (case-insensitive).
pub fn is_html_void_element(tag: &str) -> bool {
    HTML_VOID_ELEMENTS
        .iter()
        .any(|&t| tag.eq_ignore_ascii_case(t))
}

/// Returns `true` for SVG shape/stop tags that cannot have children inside `<defs>` / shapes.
pub fn is_svg_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "rect" | "circle" | "ellipse" | "line" | "path" | "polyline" | "polygon" | "stop"
    )
}

/// Returns `true` for reserved host/framework attributes (`data-wodget`, `data-wodget-*`,
/// `data-actor-root`, `data-compartment`, `data-ifc-actor`), matched ASCII case-insensitively.
pub fn is_reserved_wodget_attr(name: &str) -> bool {
    name.eq_ignore_ascii_case("data-wodget")
        || (name.len() >= 12 && name.as_bytes()[..12].eq_ignore_ascii_case(b"data-wodget-"))
        || name.eq_ignore_ascii_case("data-actor-root")
        || name.eq_ignore_ascii_case("data-compartment")
        || name.eq_ignore_ascii_case("data-ifc-actor")
}

/// Returns `true` strictly for the controlled pre-hydration control ID attribute `data-wodget-cid`.
pub fn is_controlled_cid_attr(name: &str) -> bool {
    name == "data-wodget-cid"
}

/// Returns `true` if `name` is blocked as a reserved attribute under `allow_controlled_cid`.
pub fn is_blocked_actor_attr(name: &str, allow_controlled_cid: bool) -> bool {
    is_reserved_wodget_attr(name) && !(allow_controlled_cid && is_controlled_cid_attr(name))
}

/// Returns `true` if `name` is an inline `on*` event handler attribute (case-insensitive).
pub fn is_event_handler_attr(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 2 && bytes[..2].eq_ignore_ascii_case(b"on")
}

/// Returns `true` if `name` satisfies strict ASCII attribute-name grammar and is not `on*`.
pub fn is_valid_attr_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_ATTR_NAME_BYTES {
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
    !is_event_handler_attr(name)
}

/// Returns `true` if `name` is a URL-bearing attribute (ASCII case-insensitive).
pub fn is_url_attr(name: &str) -> bool {
    URL_ATTRS.iter().any(|&a| name.eq_ignore_ascii_case(a))
}

/// Checks whether a URL attribute value uses a safe scheme (`http://`, `https://`, or
/// relative/fragment/query/path reference without a scheme) and contains no control
/// characters, leading/trailing whitespace, protocol-relative `//`, or backslash prefixes.
///
/// Rejects `javascript:`, `vbscript:`, `data:`, `blob:`, `file:`, obfuscated control-char
/// schemes (`java\tscript:`), protocol-relative `//evil.test`, and `/\evil.test`.
pub fn is_safe_url_value(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return true;
    }
    if bytes.len() > MAX_ATTR_VALUE_BYTES {
        return false;
    }
    // Reject leading/trailing ASCII whitespace and any ASCII control char anywhere.
    if bytes[0].is_ascii_whitespace() || bytes[bytes.len() - 1].is_ascii_whitespace() {
        return false;
    }
    if bytes.iter().any(|&b| b < 0x20 || b == 0x7F) {
        return false;
    }
    // Reject protocol-relative and backslash-prefixed authority tricks.
    if value.starts_with("//") || value.starts_with("/\\") || value.starts_with('\\') {
        return false;
    }
    // Find first delimiter among ':', '/', '?', '#'.
    let mut colon_pos: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b':' => {
                colon_pos = Some(i);
                break;
            }
            b'/' | b'?' | b'#' => break,
            _ => {}
        }
    }
    let Some(idx) = colon_pos else {
        // Relative URL, root-relative path, query, fragment, or asset symbol token.
        return true;
    };
    let scheme = &value[..idx];
    let rest = &value[idx + 1..];
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")) {
        return false;
    }
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return false;
    };
    let authority_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let authority = &after_slashes[..authority_end];
    !authority.is_empty() && !authority.contains('\\')
}

/// Validates a safe internal SVG `url(#ident)` reference (no external URLs or quotes).
pub fn is_safe_svg_url_ref(value: &str) -> bool {
    let Some(inner) = value
        .strip_prefix("url(#")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return false;
    };
    is_ascii_ident(inner)
}

fn is_ascii_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_'))
}

/// Validates a controlled pre-hydration `data-wodget-cid` value such as
/// `a0/0/1|t=text` or `a0/0/1|t=radio|n=grp|v=opt1|id=myid`.
fn is_safe_cid_value(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 256 {
        return false;
    }
    bytes
        .iter()
        .all(|&b| (0x21..=0x7E).contains(&b) && !matches!(b, b'<' | b'>' | b'"' | b'\'' | b'\\'))
}

/// Validates that a `style` attribute value emitted in `WFRM` contains ONLY safe
/// CSS custom property declarations (`--name:value;...`) with no `url(`, `expression(`,
/// `@import`, braces, quotes, or control characters.
pub fn is_safe_css_custom_properties(value: &str) -> bool {
    if value.len() > MAX_ATTR_VALUE_BYTES {
        return false;
    }
    if value.is_empty() {
        return true;
    }
    if value.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return false;
    }
    let mut count = 0usize;
    for raw_decl in value.split(';') {
        let decl = raw_decl.trim();
        if decl.is_empty() {
            continue;
        }
        count += 1;
        if count > 64 {
            return false;
        }
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            return false;
        };
        let prop = raw_prop.trim();
        let val = raw_val.trim();
        let Some(var_name) = prop.strip_prefix("--") else {
            return false;
        };
        if !is_ascii_ident(var_name) || val.is_empty() {
            return false;
        }
        if val.bytes().any(|b| {
            matches!(
                b,
                b'{' | b'}' | b'<' | b'>' | b'"' | b'\'' | b'\\' | b';' | b'(' | b')' | b'@'
            )
        }) {
            return false;
        }
    }
    true
}

/// Checks whether `name` is a valid `aria-*` attribute in the closed ARIA subset.
pub fn is_allowed_aria_attr(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix("aria-") else {
        return false;
    };
    matches!(
        suffix,
        "activedescendant"
            | "atomic"
            | "autocomplete"
            | "busy"
            | "checked"
            | "colcount"
            | "colindex"
            | "colspan"
            | "controls"
            | "current"
            | "describedby"
            | "description"
            | "details"
            | "disabled"
            | "errormessage"
            | "expanded"
            | "haspopup"
            | "hidden"
            | "invalid"
            | "keyshortcuts"
            | "label"
            | "labelledby"
            | "level"
            | "live"
            | "modal"
            | "multiselectable"
            | "orientation"
            | "owns"
            | "placeholder"
            | "posinset"
            | "pressed"
            | "readonly"
            | "relevant"
            | "required"
            | "roledescription"
            | "rowcount"
            | "rowindex"
            | "rowspan"
            | "selected"
            | "setsize"
            | "sort"
            | "valuemax"
            | "valuemin"
            | "valuenow"
            | "valuetext"
    )
}

/// Checks whether `name` is a safe non-reserved `data-*` attribute.
pub fn is_allowed_data_attr(name: &str, allow_controlled_cid: bool) -> bool {
    if is_blocked_actor_attr(name, allow_controlled_cid) {
        return false;
    }
    let Some(suffix) = name.strip_prefix("data-") else {
        return false;
    };
    !suffix.is_empty()
        && name.len() <= MAX_ATTR_NAME_BYTES
        && suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn is_global_html_attr(name: &str) -> bool {
    matches!(
        name,
        "id" | "class"
            | "title"
            | "role"
            | "tabindex"
            | "hidden"
            | "inert"
            | "spellcheck"
            | "draggable"
            | "popover"
            | "focus-on-mount"
            | "scroll-key"
            | "scroll-root"
            | "behavior-scope"
            | "anchor"
    )
}

fn is_per_tag_html_attr(tag: &str, name: &str) -> bool {
    if tag.eq_ignore_ascii_case("a") {
        return matches!(name, "href" | "target" | "rel" | "download");
    }
    if tag.eq_ignore_ascii_case("img") {
        return matches!(
            name,
            "src" | "alt" | "width" | "height" | "loading" | "decoding"
        );
    }
    if tag.eq_ignore_ascii_case("input") {
        return matches!(
            name,
            "type"
                | "name"
                | "value"
                | "placeholder"
                | "disabled"
                | "checked"
                | "readonly"
                | "required"
                | "autofocus"
                | "autocomplete"
                | "min"
                | "max"
                | "step"
                | "minlength"
                | "maxlength"
                | "inputmode"
                | "enterkeyhint"
                | "indeterminate"
                | "group"
                | "option"
                | "list"
                | "pattern"
                | "size"
                | "multiple"
        );
    }
    if tag.eq_ignore_ascii_case("textarea") {
        return matches!(
            name,
            "name"
                | "value"
                | "placeholder"
                | "rows"
                | "cols"
                | "disabled"
                | "readonly"
                | "required"
                | "autofocus"
                | "autocomplete"
                | "minlength"
                | "maxlength"
                | "inputmode"
                | "enterkeyhint"
                | "wrap"
        );
    }
    if tag.eq_ignore_ascii_case("select") {
        return matches!(
            name,
            "name"
                | "value"
                | "disabled"
                | "required"
                | "autofocus"
                | "autocomplete"
                | "multiple"
                | "size"
        );
    }
    if tag.eq_ignore_ascii_case("option") {
        return matches!(name, "value" | "selected" | "disabled" | "label");
    }
    if tag.eq_ignore_ascii_case("optgroup") {
        return matches!(name, "label" | "disabled");
    }
    if tag.eq_ignore_ascii_case("button") {
        return matches!(name, "type" | "name" | "value" | "disabled" | "autofocus");
    }
    if tag.eq_ignore_ascii_case("form") {
        return matches!(name, "novalidate" | "autocomplete" | "name");
    }
    if tag.eq_ignore_ascii_case("label") {
        return name == "for";
    }
    if tag.eq_ignore_ascii_case("fieldset") {
        return matches!(name, "disabled" | "name");
    }
    if tag.eq_ignore_ascii_case("output") {
        return matches!(name, "for" | "name");
    }
    if tag.eq_ignore_ascii_case("dialog") {
        return matches!(name, "open" | "closedby");
    }
    if tag.eq_ignore_ascii_case("details") {
        return name == "open";
    }
    if tag.eq_ignore_ascii_case("progress") {
        return matches!(name, "value" | "max");
    }
    if tag.eq_ignore_ascii_case("meter") {
        return matches!(name, "value" | "min" | "max" | "low" | "high" | "optimum");
    }
    if tag.eq_ignore_ascii_case("td") {
        return matches!(name, "colspan" | "rowspan" | "headers");
    }
    if tag.eq_ignore_ascii_case("th") {
        return matches!(name, "colspan" | "rowspan" | "headers" | "scope" | "abbr");
    }
    if tag.eq_ignore_ascii_case("ol") {
        return matches!(name, "start" | "reversed" | "type");
    }
    if tag.eq_ignore_ascii_case("li") {
        return name == "value";
    }
    if tag.eq_ignore_ascii_case("del") || tag.eq_ignore_ascii_case("ins") {
        return name == "datetime";
    }
    false
}

fn is_allowed_svg_attr(tag: &str, name: &str) -> bool {
    if matches!(
        name,
        "id" | "class"
            | "title"
            | "role"
            | "tabindex"
            | "fill"
            | "stroke"
            | "stroke-width"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "opacity"
            | "fill-opacity"
            | "stroke-opacity"
            | "clip-path"
            | "pointer-events"
            | "width"
            | "height"
            | "x"
            | "y"
            | "x1"
            | "x2"
            | "y1"
            | "y2"
            | "cx"
            | "cy"
            | "r"
            | "d"
            | "points"
    ) {
        return true;
    }
    if name == "transform" && is_svg_transform_tag(tag) {
        return true;
    }
    if matches!(name, "marker-start" | "marker-mid" | "marker-end") && is_svg_marker_target_tag(tag)
    {
        return true;
    }
    match tag {
        "svg" => matches!(name, "viewBox" | "preserveAspectRatio"),
        "rect" | "ellipse" => matches!(name, "rx" | "ry"),
        "text" | "tspan" => matches!(name, "dx" | "dy" | "dominant-baseline" | "text-anchor"),
        "linearGradient" | "radialGradient" => matches!(name, "fx" | "fy" | "gradientUnits"),
        "clipPath" => name == "clipPathUnits",
        "stop" => matches!(name, "offset" | "stop-color" | "stop-opacity"),
        "marker" => matches!(
            name,
            "viewBox" | "refX" | "refY" | "markerWidth" | "markerHeight" | "markerUnits" | "orient"
        ),
        _ => false,
    }
}

fn is_svg_url_ref_attr(name: &str) -> bool {
    matches!(
        name,
        "fill" | "stroke" | "clip-path" | "marker-start" | "marker-mid" | "marker-end"
    )
}

/// Checks whether attribute `name` is allowed on `(tag, is_svg)` under `ctx` (ignoring value).
pub fn is_allowed_attr_name_for_tag(tag: &str, is_svg: bool, name: &str, ctx: AttrContext) -> bool {
    if !is_allowed_tag(tag, is_svg) || !is_valid_attr_name(name) {
        return false;
    }
    let allow_cid = matches!(ctx, AttrContext::WfrmPatch | AttrContext::SsrAdopt);
    if is_blocked_actor_attr(name, allow_cid) {
        return false;
    }
    if name.eq_ignore_ascii_case("style") {
        return matches!(ctx, AttrContext::WfrmPatch);
    }
    if name == "native:range" {
        return matches!(ctx, AttrContext::WfrmPatch)
            && !is_svg
            && tag.eq_ignore_ascii_case("input");
    }
    if name.starts_with("aria-") {
        return is_allowed_aria_attr(name);
    }
    if name.starts_with("data-") {
        return is_allowed_data_attr(name, allow_cid);
    }
    if is_svg {
        is_allowed_svg_attr(tag, name)
    } else {
        is_global_html_attr(name) || is_per_tag_html_attr(tag, name)
    }
}

/// Validates `(tag, is_svg, name, value)` against the closed DOM vocabulary for `ctx`.
pub fn validate_attr(
    tag: &str,
    is_svg: bool,
    name: &str,
    value: &str,
    ctx: AttrContext,
) -> Result<(), VocabError> {
    if !is_allowed_tag(tag, is_svg) {
        return Err(VocabError::InvalidTag);
    }
    if is_event_handler_attr(name) {
        return Err(VocabError::EventHandlerAttr);
    }
    if !is_valid_attr_name(name) {
        return Err(VocabError::InvalidAttrName);
    }
    let allow_cid = matches!(ctx, AttrContext::WfrmPatch | AttrContext::SsrAdopt);
    if is_blocked_actor_attr(name, allow_cid) {
        return Err(VocabError::ReservedAttr);
    }
    if is_controlled_cid_attr(name) {
        if !allow_cid {
            return Err(VocabError::ReservedAttr);
        }
        return if is_safe_cid_value(value) {
            Ok(())
        } else {
            Err(VocabError::ReservedAttr)
        };
    }
    if name.eq_ignore_ascii_case("style") {
        if !matches!(ctx, AttrContext::WfrmPatch) {
            return Err(VocabError::UnsafeStyle);
        }
        return if is_safe_css_custom_properties(value) {
            Ok(())
        } else {
            Err(VocabError::UnsafeStyle)
        };
    }
    if !is_allowed_attr_name_for_tag(tag, is_svg, name, ctx) {
        return Err(VocabError::DisallowedAttr);
    }
    if value.len() > MAX_ATTR_VALUE_BYTES {
        return Err(VocabError::AttrValueTooLong);
    }
    if is_url_attr(name) && !is_safe_url_value(value) {
        return Err(VocabError::UnsafeUrl);
    }
    if is_svg
        && is_svg_url_ref_attr(name)
        && value.len() >= 4
        && value.as_bytes()[..4].eq_ignore_ascii_case(b"url(")
        && !is_safe_svg_url_ref(value)
    {
        return Err(VocabError::UnsafeSvgUrlRef);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dangerous_and_unknown_tags() {
        for bad in [
            "",
            "script",
            "SCRIPT",
            "iframe",
            "object",
            "embed",
            "style",
            "template",
            "base",
            "meta",
            "link",
            "noscript",
            "title",
            "xmp",
            "foreignObject",
            "animate",
            "use",
            "image",
            "filter",
            "feGaussianBlur",
            "custom-el",
        ] {
            assert!(!is_allowed_tag(bad, false), "HTML should reject {bad}");
            assert!(!is_allowed_tag(bad, true), "SVG should reject {bad}");
            assert!(!is_allowed_tag_any_ns(bad), "any_ns should reject {bad}");
        }
    }

    #[test]
    fn admits_closed_html_and_svg_tags_with_namespace_isolation() {
        for tag in [
            "div", "section", "button", "input", "img", "dialog", "details", "a", "DIV",
        ] {
            assert!(is_allowed_tag(tag, false), "HTML should allow {tag}");
            assert!(!is_allowed_tag(tag, true), "SVG should reject HTML {tag}");
        }
        for tag in [
            "svg",
            "g",
            "path",
            "rect",
            "circle",
            "ellipse",
            "tspan",
            "defs",
            "linearGradient",
            "radialGradient",
            "stop",
            "clipPath",
            "marker",
        ] {
            assert!(is_allowed_tag(tag, true), "SVG should allow {tag}");
            assert!(!is_allowed_tag(tag, false), "HTML should reject SVG {tag}");
        }
        // SVG tag names are case-sensitive.
        assert!(!is_allowed_tag("lineargradient", true));
        assert!(!is_allowed_tag("clippath", true));
    }

    #[test]
    fn void_elements_match_html5_and_svg_rules() {
        for v in [
            "br", "hr", "img", "input", "BR", "IMG", "meta", "link", "wbr",
        ] {
            assert!(is_html_void_element(v), "{v} should be void");
        }
        for non_void in ["div", "span", "textarea", "select", "button", "svg"] {
            assert!(!is_html_void_element(non_void), "{non_void} is not void");
        }
        assert!(is_svg_void_tag("rect"));
        assert!(is_svg_void_tag("stop"));
        assert!(!is_svg_void_tag("g"));
        assert!(!is_svg_void_tag("defs"));
    }

    #[test]
    fn blocks_event_handler_and_reserved_attributes() {
        for ev in [
            "onclick",
            "ONCLICK",
            "onload",
            "onerror",
            "onmouseover",
            "onfocus",
            "on",
        ] {
            assert!(is_event_handler_attr(ev));
            assert_eq!(
                validate_attr("div", false, ev, "alert(1)", AttrContext::WfrmPatch),
                Err(VocabError::EventHandlerAttr)
            );
            assert_eq!(
                validate_attr("div", false, ev, "alert(1)", AttrContext::SsrAdopt),
                Err(VocabError::EventHandlerAttr)
            );
        }
        for res in [
            "data-wodget",
            "data-wodget-slot",
            "data-wodget-ssr",
            "data-wodget-replay",
            "data-wodget-swap",
            "data-wodget-prefix",
            "DATA-WODGET-SLOT",
            "data-actor-root",
            "data-compartment",
            "data-ifc-actor",
        ] {
            assert!(is_reserved_wodget_attr(res));
            assert_eq!(
                validate_attr("div", false, res, "a0", AttrContext::WfrmPatch),
                Err(VocabError::ReservedAttr)
            );
            assert_eq!(
                validate_attr("div", false, res, "a0", AttrContext::SsrAdopt),
                Err(VocabError::ReservedAttr)
            );
        }
        // Controlled `data-wodget-cid` is allowed in WfrmPatch/SsrAdopt with valid ident, blocked in CompilerStatic/SsrSerialize.
        assert_eq!(
            validate_attr(
                "input",
                false,
                "data-wodget-cid",
                "c_1",
                AttrContext::WfrmPatch
            ),
            Ok(())
        );
        assert_eq!(
            validate_attr(
                "input",
                false,
                "data-wodget-cid",
                "c_1",
                AttrContext::SsrAdopt
            ),
            Ok(())
        );
        assert_eq!(
            validate_attr(
                "input",
                false,
                "data-wodget-cid",
                "bad val!",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::ReservedAttr)
        );
        assert_eq!(
            validate_attr(
                "input",
                false,
                "data-wodget-cid",
                "c_1",
                AttrContext::CompilerStatic
            ),
            Err(VocabError::ReservedAttr)
        );
    }

    #[test]
    fn url_attribute_scheme_filtering_blocks_dangerous_schemes() {
        for attr in ["href", "src", "HREF", "formaction", "xlink:href", "action"] {
            assert!(is_url_attr(attr), "{attr} should be URL attr");
        }
        for safe in [
            "",
            "/",
            "/items/42",
            "./assets/logo.png",
            "logo_sym",
            "#section-1",
            "?page=2",
            "https://example.com/path?a=1#h",
            "http://127.0.0.1:8080/api",
        ] {
            assert!(is_safe_url_value(safe), "expected safe URL: {safe}");
        }
        for unsafe_url in [
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "  javascript:alert(1)",
            "java\tscript:alert(1)",
            "java\nscript:alert(1)",
            "vbscript:msgbox(1)",
            "data:text/html,<script>alert(1)</script>",
            "data:image/svg+xml,<svg onload=alert(1)>",
            "blob:https://example.com/uuid",
            "file:///etc/passwd",
            "//evil.example/x.js",
            "/\\evil.example/x.js",
            "\\evil.example",
            "https://",
        ] {
            assert!(
                !is_safe_url_value(unsafe_url),
                "expected unsafe URL: {unsafe_url}"
            );
            assert_eq!(
                validate_attr("a", false, "href", unsafe_url, AttrContext::WfrmPatch),
                Err(VocabError::UnsafeUrl)
            );
            assert_eq!(
                validate_attr("img", false, "src", unsafe_url, AttrContext::SsrAdopt),
                Err(VocabError::UnsafeUrl)
            );
        }
    }

    #[test]
    fn enforces_style_csp_and_svg_attributes() {
        // WFRM allows strict CSS custom properties only.
        assert_eq!(
            validate_attr(
                "div",
                false,
                "style",
                "--gap:12px;--alpha:0.5",
                AttrContext::WfrmPatch
            ),
            Ok(())
        );
        assert_eq!(
            validate_attr(
                "div",
                false,
                "style",
                "background:url(javascript:alert(1))",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::UnsafeStyle)
        );
        assert_eq!(
            validate_attr(
                "div",
                false,
                "style",
                "--x:url(https://evil.test)",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::UnsafeStyle)
        );
        // SSR adopt never allows style.
        assert_eq!(
            validate_attr("div", false, "style", "--gap:12px", AttrContext::SsrAdopt),
            Err(VocabError::UnsafeStyle)
        );
        // SVG attributes and internal url(#id) vs external url(...).
        assert_eq!(
            validate_attr(
                "svg",
                true,
                "viewBox",
                "0 0 100 100",
                AttrContext::WfrmPatch
            ),
            Ok(())
        );
        assert_eq!(
            validate_attr("rect", true, "fill", "url(#grad1)", AttrContext::WfrmPatch),
            Ok(())
        );
        assert_eq!(
            validate_attr(
                "rect",
                true,
                "fill",
                "url(https://evil.test/g#a)",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::UnsafeSvgUrlRef)
        );
        assert_eq!(
            validate_attr(
                "linearGradient",
                true,
                "href",
                "#other",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::DisallowedAttr)
        );
        assert_eq!(
            validate_attr(
                "form",
                false,
                "action",
                "https://evil.test",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::DisallowedAttr)
        );
        assert_eq!(
            validate_attr(
                "button",
                false,
                "formaction",
                "https://evil.test",
                AttrContext::WfrmPatch
            ),
            Err(VocabError::DisallowedAttr)
        );
        assert_eq!(
            validate_attr("div", false, "aria-label", "Main", AttrContext::WfrmPatch),
            Ok(())
        );
        assert_eq!(
            validate_attr("div", false, "aria-unknown", "x", AttrContext::WfrmPatch),
            Err(VocabError::DisallowedAttr)
        );
        assert_eq!(
            validate_attr(
                "div",
                false,
                "data-drag-source",
                "card-1",
                AttrContext::WfrmPatch
            ),
            Ok(())
        );
    }
}
