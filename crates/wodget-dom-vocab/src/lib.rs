//! Shared closed DOM vocabulary for Wodget compiler admission, SSR serialization,
//! WIR admission, and `fetch-broker-wasm` frame/adopt verification.
//!
//! `no_std`, allocation-free, panic-free, and WASM-friendly.

#![no_std]
#![forbid(unsafe_code)]

pub mod currency;

/// Versioned ABI identifier for the closed HTML/SVG DOM vocabulary.
pub const DOM_VOCAB_ABI_VERSION: u32 = 1;

pub const MAX_TAG_NAME_BYTES: usize = 64;
pub const MAX_ATTR_NAME_BYTES: usize = 128;
pub const MAX_ATTR_VALUE_BYTES: usize = 4096;
/// Maximum byte length of non-SVG `<input value="...">`, matching Wodget's
/// named text scalar limit (`400_000` bytes). All other attributes remain
/// capped at [`MAX_ATTR_VALUE_BYTES`].
pub const MAX_INPUT_VALUE_ATTR_BYTES: usize = 400_000;
/// Maximum byte length of a canonical controlled `data-wodget-cid` value.
pub const MAX_CID_BYTES: usize = 256;
/// Maximum byte length of a controlled compile-time CSS scope token (`data-w-s`).
pub const MAX_SCOPE_TOKEN_BYTES: usize = 32;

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

/// Returns `true` strictly for the compiler-emitted scoped CSS attribute `data-w-s`.
pub fn is_scope_token_attr(name: &str) -> bool {
    name == "data-w-s"
}

/// Validates a controlled compile-time CSS scope token value for `data-w-s`
/// (e.g. `s4b91e0a2c7`). Must be non-empty, `<= MAX_SCOPE_TOKEN_BYTES`, start
/// with an ASCII lowercase alphanumeric byte, and contain only ASCII lowercase
/// alphanumeric bytes, `-`, or `_`.
pub fn is_safe_scope_token_value(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SCOPE_TOKEN_BYTES {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'-' | b'_'))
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

const CID_HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";
const CID_HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

fn is_cid_unreserved_byte(b: u8, allow_slash: bool) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(b, b'-' | b'_' | b'.' | b'~')
        || (allow_slash && b == b'/')
}

fn decimal_u64_len(mut n: u64) -> usize {
    let mut digits = 1usize;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

fn encoded_cid_part_len(s: &str, allow_slash: bool) -> usize {
    let mut len = 0usize;
    for &b in s.as_bytes() {
        len = len.saturating_add(if is_cid_unreserved_byte(b, allow_slash) {
            1
        } else {
            3
        });
    }
    len
}

fn write_encoded_cid_part<W: core::fmt::Write>(
    out: &mut W,
    s: &str,
    allow_slash: bool,
) -> core::fmt::Result {
    for &b in s.as_bytes() {
        if is_cid_unreserved_byte(b, allow_slash) {
            out.write_char(b as char)?;
        } else {
            out.write_char('%')?;
            out.write_char(CID_HEX_UPPER[(b >> 4) as usize] as char)?;
            out.write_char(CID_HEX_UPPER[(b & 0x0F) as usize] as char)?;
        }
    }
    Ok(())
}

/// Self-contained, `#![no_std]`, zero-dependency SHA-256 (FIPS 180-4) used for
/// deterministic collision-free fallback encoding of oversized `data-wodget-cid`
/// control identities.
struct CidSha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl CidSha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    const fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().enumerate().take(16) {
            let j = i * 4;
            *slot = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (i, &wi) in w.iter().enumerate() {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn update_len_prefixed(&mut self, bytes: &[u8]) {
        self.update(&(bytes.len() as u64).to_le_bytes());
        self.update(bytes);
    }

    fn update_opt_str(&mut self, val: Option<&str>) {
        match val {
            Some(s) => {
                self.update(&[1u8]);
                self.update_len_prefixed(s.as_bytes());
            }
            None => {
                self.update(&[0u8]);
            }
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.state, &block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

/// Encodes one canonical, deterministic, collision-free `data-wodget-cid` value
/// guaranteed to satisfy [`is_safe_cid_value`] (`<= MAX_CID_BYTES`) for ALL
/// admitted UTF-8 control/radio values (including spaces, Unicode, delimiters,
/// punctuation, HTML metacharacters, and long strings up to `MAX_ATTR_VALUE_BYTES`).
///
/// Short identities use an injective uppercase percent-encoded form
/// (`a{actor}/{path}[|t=...][|n=...][|v=...][|id=...]`). Identities whose
/// percent-encoded form exceeds [`MAX_CID_BYTES`] deterministically fall back to
/// a domain-disjoint fixed-length SHA-256 digest (`cid1:a{actor}:{sha256_hex}`)
/// computed over the exact length-prefixed canonical input tuple.
pub fn encode_control_id_into<W: core::fmt::Write>(
    out: &mut W,
    actor_idx: usize,
    elem_tree_path: &str,
    input_type: Option<&str>,
    radio_name: Option<&str>,
    radio_value: Option<&str>,
    elem_id: Option<&str>,
) -> core::fmt::Result {
    let norm_id = elem_id.filter(|s| !s.is_empty());
    let actor_u64 = actor_idx as u64;
    let mut inline_len = 1usize
        .saturating_add(decimal_u64_len(actor_u64))
        .saturating_add(1)
        .saturating_add(encoded_cid_part_len(elem_tree_path, true));
    if let Some(t) = input_type {
        inline_len = inline_len
            .saturating_add(3)
            .saturating_add(encoded_cid_part_len(t, false));
    }
    if let Some(n) = radio_name {
        inline_len = inline_len
            .saturating_add(3)
            .saturating_add(encoded_cid_part_len(n, false));
    }
    if let Some(v) = radio_value {
        inline_len = inline_len
            .saturating_add(3)
            .saturating_add(encoded_cid_part_len(v, false));
    }
    if let Some(id) = norm_id {
        inline_len = inline_len
            .saturating_add(4)
            .saturating_add(encoded_cid_part_len(id, false));
    }

    if inline_len <= MAX_CID_BYTES {
        core::write!(out, "a{actor_u64}/")?;
        write_encoded_cid_part(out, elem_tree_path, true)?;
        if let Some(t) = input_type {
            out.write_str("|t=")?;
            write_encoded_cid_part(out, t, false)?;
        }
        if let Some(n) = radio_name {
            out.write_str("|n=")?;
            write_encoded_cid_part(out, n, false)?;
        }
        if let Some(v) = radio_value {
            out.write_str("|v=")?;
            write_encoded_cid_part(out, v, false)?;
        }
        if let Some(id) = norm_id {
            out.write_str("|id=")?;
            write_encoded_cid_part(out, id, false)?;
        }
        return Ok(());
    }

    let mut hasher = CidSha256::new();
    hasher.update(b"wodget-cid-v1\0");
    hasher.update(&actor_u64.to_le_bytes());
    hasher.update_len_prefixed(elem_tree_path.as_bytes());
    hasher.update_opt_str(input_type);
    hasher.update_opt_str(radio_name);
    hasher.update_opt_str(radio_value);
    hasher.update_opt_str(norm_id);
    let digest = hasher.finalize();
    core::write!(out, "cid1:a{actor_u64}:")?;
    for byte in digest {
        out.write_char(CID_HEX_LOWER[(byte >> 4) as usize] as char)?;
        out.write_char(CID_HEX_LOWER[(byte & 0x0F) as usize] as char)?;
    }
    Ok(())
}

/// Validates a controlled pre-hydration `data-wodget-cid` value such as
/// `a0/0/1|t=text`, `a0/0/1|t=radio|n=grp|v=New%20York`, or `cid1:a0:<64-hex>`.
pub fn is_safe_cid_value(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_CID_BYTES {
        return false;
    }
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if !(0x21..=0x7E).contains(&b) || matches!(b, b'<' | b'>' | b'"' | b'\'' | b'\\') {
            return false;
        }
        if b == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
            continue;
        }
        i += 1;
    }
    true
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

/// Closed list of admitted `aria-*` attribute suffixes (without the `aria-` prefix).
pub const ARIA_ATTR_SUFFIXES: &[&str] = &[
    "activedescendant",
    "atomic",
    "autocomplete",
    "busy",
    "checked",
    "colcount",
    "colindex",
    "colspan",
    "controls",
    "current",
    "describedby",
    "description",
    "details",
    "disabled",
    "errormessage",
    "expanded",
    "haspopup",
    "hidden",
    "invalid",
    "keyshortcuts",
    "label",
    "labelledby",
    "level",
    "live",
    "modal",
    "multiselectable",
    "orientation",
    "owns",
    "placeholder",
    "posinset",
    "pressed",
    "readonly",
    "relevant",
    "required",
    "roledescription",
    "rowcount",
    "rowindex",
    "rowspan",
    "selected",
    "setsize",
    "sort",
    "valuemax",
    "valuemin",
    "valuenow",
    "valuetext",
];

/// Closed list of admitted ARIA roles across Wodget profiles and accessible primitives.
pub const ALLOWED_ARIA_ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "banner",
    "button",
    "cell",
    "checkbox",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "dialog",
    "form",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "none",
    "note",
    "option",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "textbox",
    "tooltip",
    "tree",
    "treeitem",
];

/// Returns `true` if `role` is in the closed ARIA role vocabulary.
pub fn is_valid_aria_role(role: &str) -> bool {
    ALLOWED_ARIA_ROLES.contains(&role)
}

/// Returns `true` if `tag` is a natively interactive HTML element.
pub fn is_interactive_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "button" | "input" | "select" | "textarea" | "summary" | "details" | "option"
    ) || tag.eq_ignore_ascii_case("a")
        || tag.eq_ignore_ascii_case("button")
        || tag.eq_ignore_ascii_case("input")
        || tag.eq_ignore_ascii_case("select")
        || tag.eq_ignore_ascii_case("textarea")
        || tag.eq_ignore_ascii_case("summary")
        || tag.eq_ignore_ascii_case("details")
        || tag.eq_ignore_ascii_case("option")
}

/// Returns `Some(1..=6)` if `tag` is an HTML heading (`h1`..`h6`).
pub fn heading_level(tag: &str) -> Option<u8> {
    if tag.len() == 2 && tag.as_bytes()[0].eq_ignore_ascii_case(&b'h') {
        let digit = tag.as_bytes()[1];
        if (b'1'..=b'6').contains(&digit) {
            return Some(digit - b'0');
        }
    }
    None
}

/// Returns `true` if `tag` is a labelable HTML form control (`input`, `select`, `textarea`).
pub fn is_form_control_tag(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("input")
        || tag.eq_ignore_ascii_case("select")
        || tag.eq_ignore_ascii_case("textarea")
}

/// Validates a static value for an admitted `aria-*` attribute against closed ARIA value domains.
pub fn aria_attr_accepts_value(name: &str, value: &str) -> bool {
    let Some(suffix) = name.strip_prefix("aria-") else {
        return false;
    };
    if !ARIA_ATTR_SUFFIXES.contains(&suffix) {
        return false;
    }
    match suffix {
        "atomic" | "busy" | "disabled" | "expanded" | "hidden" | "modal" | "multiselectable"
        | "readonly" | "required" | "selected" => matches!(value, "true" | "false"),
        "checked" | "pressed" => matches!(value, "true" | "false" | "mixed"),
        "live" => matches!(value, "off" | "polite" | "assertive"),
        "orientation" => matches!(value, "horizontal" | "vertical"),
        "autocomplete" => matches!(value, "none" | "inline" | "list" | "both"),
        "haspopup" => matches!(
            value,
            "false" | "true" | "menu" | "listbox" | "tree" | "grid" | "dialog"
        ),
        "sort" => matches!(value, "none" | "ascending" | "descending" | "other"),
        "current" => matches!(
            value,
            "false" | "page" | "step" | "location" | "date" | "time" | "true"
        ),
        "invalid" => matches!(value, "false" | "true" | "grammar" | "spelling"),
        "relevant" => {
            !value.is_empty()
                && value
                    .split_whitespace()
                    .all(|tok| matches!(tok, "additions" | "removals" | "text" | "all"))
        }
        "level" | "colcount" | "colindex" | "colspan" | "posinset" | "rowcount" | "rowindex"
        | "rowspan" | "setsize" => value.parse::<i32>().is_ok_and(|n| n >= -1),
        "valuemax" | "valuemin" | "valuenow" => value.parse::<f64>().is_ok_and(f64::is_finite),
        "activedescendant" | "controls" | "describedby" | "details" | "errormessage"
        | "labelledby" | "owns" => {
            !value.is_empty() && value.split_whitespace().all(is_ascii_ident)
        }
        "label" | "description" | "keyshortcuts" | "placeholder" | "roledescription"
        | "valuetext" => true,
        _ => false,
    }
}

/// Returns `true` when `role` conflicts with the native HTML semantics of `tag`.
pub fn role_conflicts_with_native_tag(tag: &str, input_type: Option<&str>, role: &str) -> bool {
    if !is_valid_aria_role(role) {
        return true;
    }
    if tag.eq_ignore_ascii_case("button") {
        return !matches!(
            role,
            "button"
                | "checkbox"
                | "combobox"
                | "gridcell"
                | "link"
                | "menuitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "option"
                | "radio"
                | "separator"
                | "slider"
                | "switch"
                | "tab"
                | "treeitem"
        );
    }
    if tag.eq_ignore_ascii_case("a") {
        return !matches!(
            role,
            "link"
                | "button"
                | "checkbox"
                | "menuitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "option"
                | "radio"
                | "switch"
                | "tab"
                | "treeitem"
        );
    }
    if tag.eq_ignore_ascii_case("input") {
        let ty = input_type.unwrap_or("text");
        return match ty {
            "checkbox" => !matches!(role, "checkbox" | "switch" | "menuitemcheckbox" | "option"),
            "radio" => !matches!(role, "radio" | "menuitemradio"),
            "range" => role != "slider",
            "number" => role != "spinbutton",
            _ => !matches!(role, "textbox" | "searchbox" | "combobox" | "spinbutton"),
        };
    }
    if tag.eq_ignore_ascii_case("textarea") {
        return role != "textbox";
    }
    if tag.eq_ignore_ascii_case("select") {
        return !matches!(role, "combobox" | "listbox" | "menu");
    }
    if tag.eq_ignore_ascii_case("dialog") {
        return !matches!(role, "dialog" | "alertdialog");
    }
    if tag.eq_ignore_ascii_case("table") {
        return !matches!(role, "table" | "grid" | "presentation" | "none");
    }
    if tag.eq_ignore_ascii_case("main") {
        return role != "main";
    }
    if tag.eq_ignore_ascii_case("nav") {
        return !matches!(
            role,
            "navigation" | "menu" | "menubar" | "tablist" | "none" | "presentation"
        );
    }
    if heading_level(tag).is_some() {
        return !matches!(role, "heading" | "tab" | "presentation" | "none");
    }
    false
}

/// Checks whether `name` is a valid `aria-*` attribute in the closed ARIA subset.
pub fn is_allowed_aria_attr(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix("aria-") else {
        return false;
    };
    ARIA_ATTR_SUFFIXES.contains(&suffix)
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
    if name.eq_ignore_ascii_case("data-w-s") {
        if !is_scope_token_attr(name) || !is_safe_scope_token_value(value) {
            return Err(VocabError::ReservedAttr);
        }
        return Ok(());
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
    let max_attr_value_bytes =
        if !is_svg && tag.eq_ignore_ascii_case("input") && name.eq_ignore_ascii_case("value") {
            MAX_INPUT_VALUE_ATTR_BYTES
        } else {
            MAX_ATTR_VALUE_BYTES
        };
    if value.len() > max_attr_value_bytes {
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

pub mod external;
pub mod host;
pub mod layout;

/// Ordered native DOM payloads following the DomEvent tag and listener ID.
/// Both writers expand this list. Keep the actor decoder independent so
/// a round trip also checks the order and field types against the reader.
#[macro_export]
macro_rules! dom_event_payloads {
    ($emit:ident) => {
        $emit! {
            0 None { mods: u8 }
            1 Input { value: str, checked: bool, number: optional_f64 }
            2 Key { key: str, code: str, mods: u8, repeat: bool, composing: bool,
                    value: str, time_stamp: f64 }
            3 Pointer { mods: u8, x: f64, y: f64, button: i32, buttons: u32, pointer_id: i32 }
            4 Toggle { open: bool }
            5 Cancel { reason: str }
            6 Json { json: str }
        }
    };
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

    #[test]
    fn canonical_cid_sha256_matches_nist_vectors() {
        extern crate alloc;
        use alloc::string::String;
        let hex = |bytes: &[u8]| -> String {
            let mut h = CidSha256::new();
            h.update(bytes);
            let out = h.finalize();
            let mut s = String::with_capacity(64);
            for b in out {
                s.push(CID_HEX_LOWER[(b >> 4) as usize] as char);
                s.push(CID_HEX_LOWER[(b & 0x0F) as usize] as char);
            }
            s
        };
        assert_eq!(
            hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn canonical_cid_encodes_all_radio_values_deterministically_and_collision_free() {
        extern crate alloc;
        use alloc::string::String;
        let encode = |actor: usize,
                      path: &str,
                      ty: Option<&str>,
                      name: Option<&str>,
                      val: Option<&str>,
                      id: Option<&str>| {
            let mut s = String::new();
            encode_control_id_into(&mut s, actor, path, ty, name, val, id).unwrap();
            s
        };

        // Spaces, Unicode, punctuation, and delimiter characters all encode safely.
        for opt in [
            "New York",
            "東京",
            "café",
            "a:b/c?d=e&f#g|h",
            "100% <quoted> \"a\" 'b' \\c",
            "  leading and trailing  ",
            "line1\nline2\ttab",
        ] {
            let cid = encode(0, "n0/n1", Some("radio"), Some("city"), Some(opt), None);
            assert!(
                is_safe_cid_value(&cid),
                "encoded CID must pass is_safe_cid_value for {opt:?}: {cid}"
            );
            assert!(cid.len() <= MAX_CID_BYTES);
            assert_eq!(
                validate_attr(
                    "input",
                    false,
                    "data-wodget-cid",
                    &cid,
                    AttrContext::SsrAdopt
                ),
                Ok(())
            );
            assert_eq!(
                validate_attr(
                    "input",
                    false,
                    "data-wodget-cid",
                    &cid,
                    AttrContext::WfrmPatch
                ),
                Ok(())
            );
        }

        // Delimiter injection cannot collide distinct (name, value) tuples!
        let c1 = encode(0, "n0", Some("radio"), Some("a|v=b"), Some("c"), None);
        let c2 = encode(0, "n0", Some("radio"), Some("a"), Some("b|v=c"), None);
        assert_ne!(c1, c2);

        // Long valid option values (up to MAX_ATTR_VALUE_BYTES) sharing a 4095-byte
        // prefix and differing only at the last byte stay <= MAX_CID_BYTES and never collide!
        let mut long_a = String::with_capacity(MAX_ATTR_VALUE_BYTES);
        for _ in 0..(MAX_ATTR_VALUE_BYTES - 1) {
            long_a.push('x');
        }
        let mut long_b = long_a.clone();
        long_a.push('1');
        long_b.push('2');
        let cid_a = encode(
            0,
            "n0/e0:row",
            Some("radio"),
            Some("grp"),
            Some(&long_a),
            None,
        );
        let cid_b = encode(
            0,
            "n0/e0:row",
            Some("radio"),
            Some("grp"),
            Some(&long_b),
            None,
        );
        assert!(cid_a.starts_with("cid1:a0:"));
        assert!(cid_b.starts_with("cid1:a0:"));
        assert!(cid_a.len() <= MAX_CID_BYTES);
        assert!(cid_b.len() <= MAX_CID_BYTES);
        assert_ne!(cid_a, cid_b);
        assert!(is_safe_cid_value(&cid_a));
        assert!(is_safe_cid_value(&cid_b));

        // Deterministic across repeated calls.
        assert_eq!(
            cid_a,
            encode(
                0,
                "n0/e0:row",
                Some("radio"),
                Some("grp"),
                Some(&long_a),
                None
            )
        );

        // Malformed / unsafe CIDs continue to be rejected fail-closed.
        for bad in [
            "",
            "has space",
            "raw東京",
            "bad<tag>",
            "bad\"quote",
            "bad\\slash",
            "bad%ZZescape",
            "bad%2",
        ] {
            assert!(
                !is_safe_cid_value(bad),
                "should reject malformed CID: {bad:?}"
            );
            assert_eq!(
                validate_attr(
                    "input",
                    false,
                    "data-wodget-cid",
                    bad,
                    AttrContext::SsrAdopt
                ),
                Err(VocabError::ReservedAttr)
            );
        }
        let mut too_long = String::with_capacity(MAX_CID_BYTES + 1);
        for _ in 0..=MAX_CID_BYTES {
            too_long.push('a');
        }
        assert!(!is_safe_cid_value(&too_long));
    }

    #[test]
    fn input_value_attr_allows_up_to_400k_bytes_while_other_attrs_stay_capped_at_4k() {
        extern crate alloc;
        use alloc::string::String;

        let val_5k: String = core::iter::repeat_n('v', 5_000).collect();
        let val_400k: String = core::iter::repeat_n('v', MAX_INPUT_VALUE_ATTR_BYTES).collect();
        let val_400k_plus_1: String =
            core::iter::repeat_n('v', MAX_INPUT_VALUE_ATTR_BYTES + 1).collect();

        for ctx in [
            AttrContext::CompilerStatic,
            AttrContext::SsrSerialize,
            AttrContext::SsrAdopt,
            AttrContext::WfrmPatch,
        ] {
            assert_eq!(validate_attr("input", false, "value", &val_5k, ctx), Ok(()));
            assert_eq!(validate_attr("INPUT", false, "value", &val_5k, ctx), Ok(()));
            assert_eq!(
                validate_attr("input", false, "value", &val_400k, ctx),
                Ok(())
            );
            assert_eq!(
                validate_attr("input", false, "value", &val_400k_plus_1, ctx),
                Err(VocabError::AttrValueTooLong)
            );
            // Non-value attrs on <input> remain strictly capped at MAX_ATTR_VALUE_BYTES (4096 B).
            assert_eq!(
                validate_attr("input", false, "title", &val_5k, ctx),
                Err(VocabError::AttrValueTooLong)
            );
            assert_eq!(
                validate_attr("input", false, "class", &val_5k, ctx),
                Err(VocabError::AttrValueTooLong)
            );
            // `value` on other tags remains strictly capped at MAX_ATTR_VALUE_BYTES (4096 B).
            assert_eq!(
                validate_attr("option", false, "value", &val_5k, ctx),
                Err(VocabError::AttrValueTooLong)
            );
            assert_eq!(
                validate_attr("button", false, "value", &val_5k, ctx),
                Err(VocabError::AttrValueTooLong)
            );
        }
    }

    #[test]
    fn controlled_scope_token_attr_validates_strictly_while_preserving_wodget_protections() {
        for ctx in [
            AttrContext::CompilerStatic,
            AttrContext::SsrSerialize,
            AttrContext::SsrAdopt,
            AttrContext::WfrmPatch,
        ] {
            assert_eq!(
                validate_attr("article", false, "data-w-s", "s4b91e0a2c7", ctx),
                Ok(())
            );
            assert_eq!(
                validate_attr("svg", true, "data-w-s", "s0123abcd_9-a", ctx),
                Ok(())
            );
            for bad in [
                "",
                "UPPERCASE",
                "-starts-dash",
                "bad value",
                "bad!token",
                "s123456789012345678901234567890123",
            ] {
                assert!(
                    !is_safe_scope_token_value(bad),
                    "expected unsafe scope token: {bad:?}"
                );
                assert_eq!(
                    validate_attr("div", false, "data-w-s", bad, ctx),
                    Err(VocabError::ReservedAttr)
                );
            }
            assert_eq!(
                validate_attr("div", false, "DATA-W-S", "s4b91e0a2c7", ctx),
                Err(VocabError::ReservedAttr)
            );
            assert_eq!(
                validate_attr("div", false, "data-wodget-slot", "s1", ctx),
                Err(VocabError::ReservedAttr)
            );
        }
    }

    #[test]
    fn aria_vocab_helpers_validate_roles_values_and_native_conflicts() {
        assert!(is_valid_aria_role("dialog"));
        assert!(is_valid_aria_role("tree"));
        assert!(is_valid_aria_role("treeitem"));
        assert!(!is_valid_aria_role("not-a-role"));

        assert!(aria_attr_accepts_value("aria-expanded", "true"));
        assert!(aria_attr_accepts_value("aria-expanded", "false"));
        assert!(!aria_attr_accepts_value("aria-expanded", "maybe"));
        assert!(aria_attr_accepts_value("aria-live", "polite"));
        assert!(aria_attr_accepts_value("aria-live", "assertive"));
        assert!(!aria_attr_accepts_value("aria-live", "loud"));
        assert!(aria_attr_accepts_value("aria-level", "2"));
        assert!(!aria_attr_accepts_value("aria-level", "abc"));
        assert!(aria_attr_accepts_value("aria-controls", "panel-1"));
        assert!(!aria_attr_accepts_value("aria-unknown", "true"));

        assert!(!role_conflicts_with_native_tag("button", None, "tab"));
        assert!(role_conflicts_with_native_tag("button", None, "heading"));
        assert!(role_conflicts_with_native_tag("a", None, "textbox"));
        assert!(role_conflicts_with_native_tag(
            "input",
            Some("checkbox"),
            "button"
        ));
        assert!(!role_conflicts_with_native_tag(
            "input",
            Some("checkbox"),
            "switch"
        ));
        assert!(role_conflicts_with_native_tag("h1", None, "button"));
        assert_eq!(heading_level("h1"), Some(1));
        assert_eq!(heading_level("H6"), Some(6));
        assert_eq!(heading_level("h7"), None);
        assert!(is_interactive_html_tag("button"));
        assert!(!is_interactive_html_tag("div"));
    }
}
