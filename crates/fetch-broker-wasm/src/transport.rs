//! Panic-free, zero-dependency transport request canonicalization, Wire/Neutral
//! plan lowering, request/response byte-budget accounting, and neutral
//! stream-start rule matching inside `fetch-broker-wasm` (Pre-Stage 6B).
//!
//! Moves canonical URL/path/query/header construction, Wire/Neutral plan
//! lowering, `checkRequestByteBudget`, `measureResponseHeaders`, and
//! `evaluateNeutralStreamStart` out of `dom-shell.mjs` into bounded,
//! deterministic Rust while keeping host `credential_headers` value-oblivious
//! (raw credential bytes never enter broker linear memory).

use std::collections::{BTreeMap, BTreeSet};

use fetch_boundary_checked::dispatch::Field;

use crate::{
    unified::{COMPLETION_END, COMPLETION_OK},
    wire::{
        self, CHANNEL_HEADER, CHANNEL_PATH, CHANNEL_QUERY, ERR_INVALID_TAG, ERR_LIMIT_EXCEEDED,
        ERR_TRAILING_BYTES, ERR_TRUNCATED, METHOD_DELETE, METHOD_GET, METHOD_PATCH, METHOD_POST,
        METHOD_PUT, ORIGIN_NONE, ORIGIN_SAME,
    },
};

/// Versioned ABI identifier for the broker transport lowering, budget,
/// response-header measurement, and stream-start rule matching exports.
pub const TRANSPORT_BROKER_ABI_VERSION: u32 = 1;

/// Upper input buffer size for transport lowering / header measurement (16 MiB).
pub const MAX_TRANSPORT_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// Upper count of headers accepted in a single transport wire frame so
/// `header_count > max_headers` yields a structured budget refusal rather than
/// a wire decode error.
pub const MAX_TRANSPORT_HEADERS: usize = 65_536;
/// Upper count of rules/segments/params in a single transport wire frame.
pub const MAX_TRANSPORT_ITEMS: usize = 4_096;
/// Upper JSON nesting depth for Wire plan argument decoding.
pub const MAX_JSON_DEPTH: usize = 64;

pub const DEFAULT_MAX_RESPONSE_HEADERS: usize = 1_024;
pub const NEUTRAL_MAX_TRANSPORT_URL_BYTES: usize = 65_536;
pub const WIRE_MAX_ROUTE_URL_BYTES: usize = 8_192;

// Transport kinds (`u8`).
pub const TRANSPORT_OTHER: u8 = 0;
pub const TRANSPORT_WIRE: u8 = 1;
pub const TRANSPORT_NEUTRAL: u8 = 2;

// Request lowering modes (`u8`).
pub const LOWER_MODE_RAW_FETCH: u8 = 0;
pub const LOWER_MODE_WASM_CAP: u8 = 1;
pub const LOWER_MODE_DIRECT_ROUTE: u8 = 2;

// Wire parameter locations (`u8`).
pub const WIRE_PARAM_PATH: u8 = 0;
pub const WIRE_PARAM_QUERY: u8 = 1;

// Structured lowering error classes (`u8`).
pub const ERR_KIND_DENIED: u8 = 0;
pub const ERR_KIND_PROTOCOL: u8 = 1;
pub const ERR_KIND_BUDGET: u8 = 2;

// Response header budget error codes (`u8`).
pub const RESP_HDR_OK: u8 = 0;
pub const RESP_HDR_COUNT_EXCEEDED: u8 = 1;
pub const RESP_HDR_BYTES_EXCEEDED: u8 = 2;

// ---------------------------------------------------------------------------
// Bounded binary reader / writer helpers (supports payloads up to 16 MiB)

struct TransportDecoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> TransportDecoder<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn finish(self) -> Result<(), i32> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(ERR_TRAILING_BYTES)
        }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Result<u8, i32> {
        let &b = self.bytes.get(self.pos).ok_or(ERR_TRUNCATED)?;
        self.pos += 1;
        Ok(b)
    }

    fn read_bool(&mut self) -> Result<bool, i32> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ERR_INVALID_TAG),
        }
    }

    fn read_u32(&mut self) -> Result<u32, i32> {
        let end = self.pos.checked_add(4).ok_or(ERR_TRUNCATED)?;
        if end > self.bytes.len() {
            return Err(ERR_TRUNCATED);
        }
        let val = u32::from_le_bytes([
            self.bytes[self.pos],
            self.bytes[self.pos + 1],
            self.bytes[self.pos + 2],
            self.bytes[self.pos + 3],
        ]);
        self.pos = end;
        Ok(val)
    }

    fn read_usize(&mut self) -> Result<usize, i32> {
        usize::try_from(self.read_u32()?).map_err(|_| ERR_LIMIT_EXCEEDED)
    }

    fn read_count(&mut self, max: usize) -> Result<usize, i32> {
        let n = self.read_usize()?;
        if n > max {
            return Err(ERR_LIMIT_EXCEEDED);
        }
        Ok(n)
    }

    fn read_bytes_bounded(&mut self, max: usize) -> Result<Vec<u8>, i32> {
        let len = self.read_count(max)?;
        let end = self.pos.checked_add(len).ok_or(ERR_TRUNCATED)?;
        if end > self.bytes.len() {
            return Err(ERR_TRUNCATED);
        }
        let out = self.bytes[self.pos..end].to_vec();
        self.pos = end;
        Ok(out)
    }

    fn read_slice_bounded(&mut self, max: usize) -> Result<&'a [u8], i32> {
        let len = self.read_count(max)?;
        let end = self.pos.checked_add(len).ok_or(ERR_TRUNCATED)?;
        if end > self.bytes.len() {
            return Err(ERR_TRUNCATED);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
}

fn push_u32(out: &mut Vec<u8>, v: usize) -> Result<(), i32> {
    let u = u32::try_from(v).map_err(|_| ERR_LIMIT_EXCEEDED)?;
    out.extend_from_slice(&u.to_le_bytes());
    Ok(())
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), i32> {
    push_u32(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

// ---------------------------------------------------------------------------
// Public domain structures (also usable directly from Rust tests)

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteMeta {
    pub local_only: bool,
    pub transport: u8,
    pub has_stream_limits: bool,
    pub has_request_bytes: bool,
    pub request_bytes: usize,
    pub has_route_origin: bool,
    pub route_origin: String,
    pub route_plan_origin: usize,
    pub page_origin: String,
    pub page_href: String,
    pub origins: Vec<(String, usize)>,
}

pub struct CanonicalLoweredRequest {
    pub origin_id: usize,
    pub method_code: u8,
    pub credentials_code: u8,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub fields: Vec<Field>,
    pub has_body: bool,
    pub body_bytes: Vec<u8>,
}

impl std::fmt::Debug for CanonicalLoweredRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanonicalLoweredRequest")
            .field("origin_id", &self.origin_id)
            .field("method_code", &self.method_code)
            .field("credentials_code", &self.credentials_code)
            .field("url", &self.url)
            .field("headers", &self.headers)
            .field("fields_len", &self.fields.len())
            .field("has_body", &self.has_body)
            .field("body_bytes_len", &self.body_bytes.len())
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LowerError {
    pub kind: u8,
    pub message: String,
}

impl LowerError {
    fn denied(msg: impl Into<String>) -> Self {
        Self {
            kind: ERR_KIND_DENIED,
            message: msg.into(),
        }
    }

    fn protocol(msg: impl Into<String>) -> Self {
        Self {
            kind: ERR_KIND_PROTOCOL,
            message: msg.into(),
        }
    }

    fn budget(msg: impl Into<String>) -> Self {
        Self {
            kind: ERR_KIND_BUDGET,
            message: msg.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestBudgetInput {
    pub transport: u8,
    pub local_only: bool,
    pub has_stream_limits: bool,
    pub has_request_bytes: bool,
    pub request_bytes: usize,
    pub url: Vec<u8>,
    pub header_bytes: usize,
    pub field_value_bytes: usize,
    pub body_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResponseHeaderBudgetOutput {
    pub ok: bool,
    pub header_count: u32,
    pub header_bytes: u32,
    pub has_remaining: bool,
    pub remaining_body_bytes: u32,
    pub err_code: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamStartRule {
    pub valid_rule: bool,
    pub status: u32,
    pub has_body_sha256: bool,
    pub completion_tag: u8,
    pub headers_valid: bool,
    pub headers: Vec<(Vec<u8>, Vec<u8>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamStartMatchOutput {
    pub matched: bool,
    pub first_match_idx: u32,
    pub match_count: u32,
    pub has_hash_rules: bool,
}

// ---------------------------------------------------------------------------
// Path / URL / Query / Header canonicalization primitives

/// Returns `true` iff `seg` is a safe single path segment with no control
/// chars, slash, backslash, percent, empty, `.`, or `..`.
pub fn is_safe_wire_path_segment(seg: &[u8]) -> bool {
    if seg.is_empty() || seg == b"." || seg == b".." {
        return false;
    }
    seg.iter()
        .all(|&b| b >= 0x20 && b != 0x7f && b != b'/' && b != b'\\' && b != b'%')
}

/// Validates HTTP header name / value bytes against CRLF and NUL injection.
pub fn is_safe_header_pair(name: &[u8], value: &[u8]) -> bool {
    if name.is_empty() {
        return false;
    }
    let name_ok = name.iter().all(|&b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#'
                    | b'$'
                    | b'%'
                    | b'&'
                    | b'\''
                    | b'*'
                    | b'+'
                    | b'-'
                    | b'.'
                    | b'^'
                    | b'_'
                    | b'`'
                    | b'|'
                    | b'~'
            )
    });
    if !name_ok {
        return false;
    }
    // Reject CR, LF, NUL, and DEL in header values (HTTP header splitting / smuggling).
    value
        .iter()
        .all(|&b| b != b'\r' && b != b'\n' && b != 0 && b != 0x7f)
}

fn hex_upper(nibble: u8) -> char {
    match nibble & 0x0f {
        0..=9 => (b'0' + (nibble & 0x0f)) as char,
        n => (b'A' + (n - 10)) as char,
    }
}

fn from_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Exact ECMAScript `encodeURIComponent` encoding over UTF-8 bytes.
pub fn percent_encode_uri_component(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
    out
}

/// Exact WHATWG `application/x-www-form-urlencoded` serializer (`URLSearchParams.toString()`).
pub fn encode_form_urlencoded_component(out: &mut String, bytes: &[u8]) {
    for &b in bytes {
        if b == b' ' {
            out.push('+');
        } else if b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
}

/// Exact WHATWG `URLSearchParams` parser for a raw query string (without leading `?`).
pub fn decode_form_urlencoded_query(raw_query: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    if raw_query.is_empty() {
        return out;
    }
    for part in raw_query.split(|&b| b == b'&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = match part.iter().position(|&b| b == b'=') {
            Some(eq) => (&part[..eq], &part[eq + 1..]),
            None => (part, &[][..]),
        };
        out.push((decode_form_component(k), decode_form_component(v)));
    }
    out
}

fn decode_form_component(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'+' {
            out.push(b' ');
            i += 1;
        } else if b == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) =
                (from_hex_digit(bytes[i + 1]), from_hex_digit(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

/// Trims leading and trailing HTTP whitespace (`SP` 0x20 and `HTAB` 0x09).
pub fn trim_http_whitespace(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&b| b != b' ' && b != b'\t')
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&b| b != b' ' && b != b'\t')
        .map_or(start, |p| p + 1);
    &bytes[start..end]
}

fn is_valid_method_code(code: u8) -> bool {
    matches!(
        code,
        METHOD_GET | METHOD_POST | METHOD_PUT | METHOD_PATCH | METHOD_DELETE
    )
}

fn parse_scheme_prefix(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b':' {
            return Some((&s[..i], &s[i + 1..]));
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
            return None;
        }
        i += 1;
    }
    None
}

fn canonicalize_http_authority(
    scheme_lower: &str,
    raw_authority: &str,
) -> Result<String, LowerError> {
    if raw_authority.is_empty() {
        return Err(LowerError::denied("malformed URL"));
    }
    if raw_authority.contains('@') {
        return Err(LowerError::denied("userinfo not permitted in fetch URL"));
    }
    if raw_authority
        .bytes()
        .any(|b| b <= 0x20 || b >= 0x7f || matches!(b, b'/' | b'\\' | b'?' | b'#'))
    {
        return Err(LowerError::denied("malformed URL"));
    }

    let (host_raw, port_opt) = if raw_authority.starts_with('[') {
        let close = raw_authority
            .find(']')
            .ok_or_else(|| LowerError::denied("malformed URL"))?;
        let host = &raw_authority[..=close];
        let rest = &raw_authority[close + 1..];
        if rest.is_empty() {
            (host, None)
        } else if let Some(port_str) = rest.strip_prefix(':') {
            (host, Some(port_str))
        } else {
            return Err(LowerError::denied("malformed URL"));
        }
    } else {
        match raw_authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (raw_authority, None),
        }
    };

    if host_raw.is_empty() {
        return Err(LowerError::denied("malformed URL"));
    }
    let host_lower = if host_raw.starts_with('[') {
        let inner = &host_raw[1..host_raw.len() - 1];
        if inner.is_empty()
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return Err(LowerError::denied("malformed URL"));
        }
        host_raw.to_ascii_lowercase()
    } else {
        if host_raw
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
        {
            return Err(LowerError::denied("malformed URL"));
        }
        let lower = host_raw.to_ascii_lowercase();
        if lower.starts_with('.') || lower.contains("..") {
            return Err(LowerError::denied("malformed URL"));
        }
        lower
    };

    let default_port: u16 = if scheme_lower == "https" { 443 } else { 80 };
    let port_norm: Option<u16> = match port_opt {
        None | Some("") => None,
        Some(p) => {
            if !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(LowerError::denied("malformed URL"));
            }
            let parsed: u16 = p.parse().map_err(|_| LowerError::denied("malformed URL"))?;
            if parsed == default_port {
                None
            } else {
                Some(parsed)
            }
        }
    };

    Ok(match port_norm {
        Some(p) => format!("{scheme_lower}://{host_lower}:{p}"),
        None => format!("{scheme_lower}://{host_lower}"),
    })
}

/// Parses an absolute HTTP(S) URL or origin string (e.g. `approvedOrigin` or `baseHref`).
fn parse_absolute_http_base(raw: &str) -> Result<(String, String), LowerError> {
    if raw.is_empty() || raw.bytes().any(|b| b < 0x20 || b == 0x7f || b == b'\\') {
        return Err(LowerError::denied("malformed URL"));
    }
    let no_frag = raw.split('#').next().unwrap_or(raw);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let Some((scheme, after_colon)) = parse_scheme_prefix(no_query) else {
        return Err(LowerError::denied("malformed URL"));
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "http" && scheme_lower != "https" {
        return Err(LowerError::denied("disallowed URL protocol"));
    }
    let Some(rest) = after_colon.strip_prefix("//") else {
        return Err(LowerError::denied("malformed URL"));
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let origin = canonicalize_http_authority(&scheme_lower, authority)?;
    Ok((origin, path.to_owned()))
}

fn whatwg_encode_query(raw_query: &str) -> String {
    let mut out = String::with_capacity(raw_query.len());
    for &b in raw_query.as_bytes() {
        // WHATWG special-URL query percent-encode set: C0 controls, SP, `"`, `#`, `<`, `>`, `'`, and > 0x7e.
        if b <= 0x20 || b > 0x7e || matches!(b, b'"' | b'#' | b'<' | b'>' | b'\'') {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Returns `true` iff every byte in a raw path segment passes through WHATWG
/// `new URL` pathname parsing unchanged (preventing raw-vs-normalized divergence).
fn is_unencoded_whatwg_path_segment(seg: &[u8]) -> bool {
    if !is_safe_wire_path_segment(seg) {
        return false;
    }
    // Reject bytes that WHATWG URL path percent-encode set alters in `pathname`:
    // SP (0x20), `"`, `#`, `<`, `>`, `?`, `` ` ``, `{`, `}`, and non-ASCII >= 0x80.
    seg.iter().all(|&b| {
        (0x21..=0x7e).contains(&b)
            && !matches!(b, b'"' | b'#' | b'<' | b'>' | b'?' | b'`' | b'{' | b'}')
    })
}

fn resolve_origin_id(origin: &str, meta: &RouteMeta) -> usize {
    if meta.has_route_origin && !meta.route_origin.is_empty() {
        if origin == meta.route_origin {
            return if meta.route_plan_origin >= 1 {
                meta.route_plan_origin
            } else {
                ORIGIN_NONE
            };
        }
        if let Some(&(_, id)) = meta.origins.iter().find(|(o, _)| o == origin) {
            return id;
        }
        if origin == meta.page_origin {
            return ORIGIN_SAME;
        }
        return ORIGIN_NONE;
    }
    if origin == meta.page_origin {
        return ORIGIN_SAME;
    }
    if let Some(&(_, id)) = meta.origins.iter().find(|(o, _)| o == origin) {
        return id;
    }
    ORIGIN_NONE
}

fn origin_by_id(id: usize, meta: &RouteMeta) -> Option<&str> {
    if id == ORIGIN_SAME && (!meta.has_route_origin || meta.route_origin.is_empty()) {
        return (!meta.page_origin.is_empty()).then_some(meta.page_origin.as_str());
    }
    if let Some((orig, _)) = meta.origins.iter().find(|(_, oid)| *oid == id) {
        return Some(orig.as_str());
    }
    if id == ORIGIN_SAME && !meta.page_origin.is_empty() {
        return Some(meta.page_origin.as_str());
    }
    None
}

fn approved_origin_str(meta: &RouteMeta) -> &str {
    if meta.has_route_origin && !meta.route_origin.is_empty() {
        meta.route_origin.as_str()
    } else {
        meta.page_origin.as_str()
    }
}

/// Checks route request byte budget using checked arithmetic (zero overflow).
// Credential injection charges the larger representation once, including
// the body in either case. Both the ordinary check and the later masked
// injection check must use the same canonical byte accounting.
fn request_base_bytes(input: &RequestBudgetInput) -> Option<usize> {
    let http = input.url.len().checked_add(input.header_bytes)?;
    http.max(input.field_value_bytes)
        .checked_add(input.body_bytes)
}

fn unbounded_request(input: &RequestBudgetInput) -> bool {
    input.transport == TRANSPORT_NEUTRAL
        && !input.local_only
        && !input.has_stream_limits
        && input.request_bytes == 0
}

pub fn check_request_byte_budget(input: &RequestBudgetInput) -> bool {
    if !input.has_request_bytes {
        return true;
    }
    if input.transport == TRANSPORT_WIRE {
        let rel_url_bytes = if input.url.is_empty() {
            0usize
        } else {
            let Ok(url_str) = std::str::from_utf8(&input.url) else {
                return false;
            };
            let Ok((_, path_and_more)) = parse_absolute_http_base_with_search(url_str) else {
                return false;
            };
            path_and_more.len()
        };
        if rel_url_bytes > WIRE_MAX_ROUTE_URL_BYTES {
            return false;
        }
        return rel_url_bytes
            .checked_add(input.body_bytes)
            .is_some_and(|total| total <= input.request_bytes);
    }

    if input.transport == TRANSPORT_NEUTRAL && input.url.len() > NEUTRAL_MAX_TRANSPORT_URL_BYTES {
        return false;
    }
    unbounded_request(input)
        || request_base_bytes(input).is_some_and(|bytes| bytes <= input.request_bytes)
}

fn parse_absolute_http_base_with_search(raw: &str) -> Result<(String, String), LowerError> {
    let no_frag = raw.split('#').next().unwrap_or(raw);
    let (before_q, q_opt) = match no_frag.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (no_frag, None),
    };
    let (origin, path) = parse_absolute_http_base(before_q)?;
    let rel = match q_opt {
        Some(q) if !q.is_empty() => format!("{path}?{q}"),
        _ => path,
    };
    Ok((origin, rel))
}

fn sum_field_value_bytes(fields: &[Field]) -> Option<usize> {
    let mut total = 0usize;
    for f in fields {
        total = total.checked_add(f.value.len())?;
    }
    Some(total)
}

fn sum_header_bytes(headers: &[(String, String)]) -> Option<usize> {
    let mut total = 0usize;
    for (k, v) in headers {
        total = total.checked_add(k.len())?.checked_add(v.len())?;
    }
    Some(total)
}

fn enforce_budget_or_err(
    meta: &RouteMeta,
    url: &str,
    headers: &[(String, String)],
    fields: &[Field],
    body_bytes: usize,
    budget_msg: &str,
) -> Result<(), LowerError> {
    let Some(header_bytes) = sum_header_bytes(headers) else {
        return Err(LowerError::budget(budget_msg));
    };
    let Some(field_value_bytes) = sum_field_value_bytes(fields) else {
        return Err(LowerError::budget(budget_msg));
    };
    let ok = check_request_byte_budget(&RequestBudgetInput {
        transport: meta.transport,
        local_only: meta.local_only,
        has_stream_limits: meta.has_stream_limits,
        has_request_bytes: meta.has_request_bytes,
        request_bytes: meta.request_bytes,
        url: url.as_bytes().to_vec(),
        header_bytes,
        field_value_bytes,
        body_bytes,
    });
    if !ok {
        return Err(LowerError::budget(budget_msg));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Mode 0: Raw/JS fetch URL canonicalization

#[allow(clippy::too_many_arguments)]
pub fn lower_raw_fetch_request(
    raw_url: &[u8],
    method_code: u8,
    credentials_code: u8,
    has_body: bool,
    body_len: usize,
    raw_headers: &[(Vec<u8>, Vec<u8>)],
    meta: &RouteMeta,
    check_budget: bool,
) -> Result<CanonicalLoweredRequest, LowerError> {
    if meta.local_only {
        return Err(LowerError::denied(
            "local-only capability has no transport authority",
        ));
    }
    if !is_valid_method_code(method_code) {
        return Err(LowerError::denied("invalid HTTP method code"));
    }
    let raw_str = std::str::from_utf8(raw_url)
        .map_err(|_| LowerError::denied("invalid UTF-8 in fetch URL"))?;
    if raw_str.is_empty() || raw_str.bytes().any(|b| b < 0x20 || b == 0x7f || b == b'\\') {
        return Err(LowerError::denied(
            "invalid control character or backslash in URL",
        ));
    }
    let no_frag = raw_str.split('#').next().unwrap_or(raw_str);
    let (no_frag_query, raw_query_opt) = match no_frag.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (no_frag, None),
    };
    if no_frag_query.starts_with("//") {
        return Err(LowerError::denied("scheme-relative URL rejected"));
    }

    let base_href = if meta.has_route_origin && !meta.route_origin.is_empty() {
        meta.route_origin.as_str()
    } else {
        meta.page_href.as_str()
    };

    let (parsed_origin, raw_path, has_nested_base_dir): (String, &str, bool) =
        if let Some((scheme, after_colon)) = parse_scheme_prefix(no_frag_query) {
            let scheme_lower = scheme.to_ascii_lowercase();
            if scheme_lower != "http" && scheme_lower != "https" {
                return Err(LowerError::denied("disallowed URL protocol"));
            }
            let Some(rest) = after_colon.strip_prefix("//") else {
                return Err(LowerError::denied("malformed URL"));
            };
            let (authority, path_slice) = match rest.find('/') {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, "/"),
            };
            let origin = canonicalize_http_authority(&scheme_lower, authority)?;
            (origin, path_slice, false)
        } else {
            let (base_origin, base_path) = parse_absolute_http_base(base_href)?;
            if no_frag_query.starts_with('/') {
                (base_origin, no_frag_query, false)
            } else {
                // Relative path against baseHref's directory prefix.
                let dir_prefix = match base_path.rfind('/') {
                    Some(i) => &base_path[..=i],
                    None => "/",
                };
                let has_nested = dir_prefix.split('/').any(|s| !s.is_empty());
                (base_origin, no_frag_query, has_nested)
            }
        };

    let segs: Vec<&str> = if raw_path.is_empty() || raw_path == "/" {
        Vec::new()
    } else {
        let trimmed = raw_path.strip_prefix('/').unwrap_or(raw_path);
        let parts: Vec<&str> = trimmed.split('/').collect();
        for &s in &parts {
            if s.is_empty() || s == "." || s == ".." || s.contains('\\') || s.contains('%') {
                return Err(LowerError::denied(
                    "empty, dot, percent, or backslash path segment rejected",
                ));
            }
            if !is_unencoded_whatwg_path_segment(s.as_bytes()) {
                return Err(LowerError::denied(
                    "normalized URL path diverged from raw path segments",
                ));
            }
        }
        parts
    };

    // Match JS `parsedSegs` divergence check for non-leading-slash relative paths on nested bases.
    if has_nested_base_dir && !segs.is_empty() {
        return Err(LowerError::denied(
            "normalized URL path diverged from raw path segments",
        ));
    }

    let approved = approved_origin_str(meta);
    let approved_canon = if !approved.is_empty() {
        parse_absolute_http_base(approved)?.0
    } else {
        String::new()
    };
    if meta.has_route_origin && !approved_canon.is_empty() && parsed_origin != approved_canon {
        return Err(LowerError::denied(format!(
            "origin {parsed_origin} does not match approved origin {approved_canon}"
        )));
    }
    let origin_id = resolve_origin_id(&parsed_origin, meta);

    let mut fields = Vec::new();
    let mut idx = 0usize;
    for &s in &segs {
        fields.push(Field {
            name: idx,
            channel: CHANNEL_PATH,
            value: s.as_bytes().to_vec(),
        });
        idx += 1;
    }

    let query_pairs = match raw_query_opt {
        Some(q) => decode_form_urlencoded_query(q.as_bytes()),
        None => Vec::new(),
    };
    for (qk, qv) in &query_pairs {
        fields.push(Field {
            name: idx,
            channel: CHANNEL_QUERY,
            value: qk.clone(),
        });
        idx += 1;
        fields.push(Field {
            name: idx,
            channel: CHANNEL_QUERY,
            value: qv.clone(),
        });
        idx += 1;
    }

    let mut headers_map: BTreeMap<String, String> = BTreeMap::new();
    let mut header_order: Vec<String> = Vec::new();
    for (hk, hv) in raw_headers {
        if !is_safe_header_pair(hk, hv) {
            return Err(LowerError::denied("invalid or unsafe HTTP header"));
        }
        let hk_str = std::str::from_utf8(hk)
            .map_err(|_| LowerError::denied("invalid UTF-8 in header name"))?;
        let hv_str = std::str::from_utf8(hv)
            .map_err(|_| LowerError::denied("invalid UTF-8 in header value"))?;
        let lk = hk_str.to_ascii_lowercase();
        fields.push(Field {
            name: idx,
            channel: CHANNEL_HEADER,
            value: lk.as_bytes().to_vec(),
        });
        idx += 1;
        fields.push(Field {
            name: idx,
            channel: CHANNEL_HEADER,
            value: hv_str.as_bytes().to_vec(),
        });
        idx += 1;
        if !headers_map.contains_key(&lk) {
            header_order.push(lk.clone());
        }
        headers_map.insert(lk, hv_str.to_owned());
    }
    let headers: Vec<(String, String)> = header_order
        .into_iter()
        .filter_map(|k| headers_map.remove(&k).map(|v| (k, v)))
        .collect();

    let canonical_path = if segs.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segs.join("/"))
    };
    let canonical_url = match raw_query_opt {
        Some(q) if !q.is_empty() => {
            format!("{parsed_origin}{canonical_path}?{}", whatwg_encode_query(q))
        }
        _ => format!("{parsed_origin}{canonical_path}"),
    };

    if check_budget {
        enforce_budget_or_err(
            meta,
            &canonical_url,
            &headers,
            &fields,
            if has_body { body_len } else { 0 },
            "REQUEST_BUDGET_EXCEEDED: request exceeds route request_bytes",
        )?;
    }

    Ok(CanonicalLoweredRequest {
        origin_id,
        method_code,
        credentials_code,
        url: canonical_url,
        headers,
        fields,
        has_body,
        body_bytes: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Mode 1: WASM capability request canonicalization

pub struct WasmCapLowerInput {
    pub method_code: u8,
    pub cap_origin_id: usize,
    pub cap_origin_str: Option<String>,
    pub credentials_code: u8,
    pub has_body: bool,
    pub body_len: usize,
    pub path_segments: Vec<Vec<u8>>,
    pub query_pairs: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    pub header_pairs: Vec<(Vec<u8>, Vec<u8>)>,
    pub route_query_params: Vec<(Vec<u8>, bool)>,
}

pub fn lower_wasm_cap_request(
    input: &WasmCapLowerInput,
    meta: &RouteMeta,
) -> Result<CanonicalLoweredRequest, LowerError> {
    if meta.local_only {
        return Err(LowerError::denied(
            "local-only capability has no transport authority",
        ));
    }
    if !is_valid_method_code(input.method_code) {
        return Err(LowerError::denied("invalid capability HTTP method code"));
    }

    let mut fields = Vec::new();
    let mut idx = 0usize;
    let mut encoded_path_segs = Vec::with_capacity(input.path_segments.len());

    for seg in &input.path_segments {
        if !is_safe_wire_path_segment(seg) {
            return Err(LowerError::denied("unsafe capability path segment"));
        }
        fields.push(Field {
            name: idx,
            channel: CHANNEL_PATH,
            value: seg.clone(),
        });
        idx += 1;
        encoded_path_segs.push(percent_encode_uri_component(seg));
    }

    let mut qs = String::new();
    if !input.route_query_params.is_empty() {
        if input.query_pairs.len() != input.route_query_params.len() {
            return Err(LowerError::denied(
                "capability query parameter count mismatch",
            ));
        }
        for ((q_name, q_req), (pair_k, pair_v)) in input
            .route_query_params
            .iter()
            .zip(input.query_pairs.iter())
        {
            if pair_k != q_name {
                let k_str = String::from_utf8_lossy(pair_k);
                return Err(LowerError::denied(format!(
                    "capability query parameter name mismatch: {k_str}"
                )));
            }
            if *q_req {
                let Some(val) = pair_v else {
                    let k_str = String::from_utf8_lossy(pair_k);
                    return Err(LowerError::protocol(format!(
                        "missing required query parameter {k_str}"
                    )));
                };
                fields.push(Field {
                    name: idx,
                    channel: CHANNEL_QUERY,
                    value: pair_k.clone(),
                });
                idx += 1;
                fields.push(Field {
                    name: idx,
                    channel: CHANNEL_QUERY,
                    value: val.clone(),
                });
                idx += 1;
                if !qs.is_empty() {
                    qs.push('&');
                }
                encode_form_urlencoded_component(&mut qs, pair_k);
                qs.push('=');
                encode_form_urlencoded_component(&mut qs, val);
            } else {
                let encoded_opt = wire::encode_optional_query_value(pair_v.as_deref());
                fields.push(Field {
                    name: idx,
                    channel: CHANNEL_QUERY,
                    value: pair_k.clone(),
                });
                idx += 1;
                fields.push(Field {
                    name: idx,
                    channel: CHANNEL_QUERY,
                    value: encoded_opt,
                });
                idx += 1;
                if let Some(val) = pair_v {
                    if !qs.is_empty() {
                        qs.push('&');
                    }
                    encode_form_urlencoded_component(&mut qs, pair_k);
                    qs.push('=');
                    encode_form_urlencoded_component(&mut qs, val);
                }
            }
        }
    } else {
        for (pair_k, pair_v) in &input.query_pairs {
            let Some(val) = pair_v else {
                let k_str = String::from_utf8_lossy(pair_k);
                return Err(LowerError::protocol(format!(
                    "missing required query parameter {k_str}"
                )));
            };
            fields.push(Field {
                name: idx,
                channel: CHANNEL_QUERY,
                value: pair_k.clone(),
            });
            idx += 1;
            fields.push(Field {
                name: idx,
                channel: CHANNEL_QUERY,
                value: val.clone(),
            });
            idx += 1;
            if !qs.is_empty() {
                qs.push('&');
            }
            encode_form_urlencoded_component(&mut qs, pair_k);
            qs.push('=');
            encode_form_urlencoded_component(&mut qs, val);
        }
    }

    let mut headers_map: BTreeMap<String, String> = BTreeMap::new();
    let mut header_order: Vec<String> = Vec::new();
    for (hk, hv) in &input.header_pairs {
        if !is_safe_header_pair(hk, hv) {
            return Err(LowerError::denied("invalid or unsafe capability header"));
        }
        let hk_str = std::str::from_utf8(hk)
            .map_err(|_| LowerError::denied("invalid UTF-8 in header name"))?;
        let hv_str = std::str::from_utf8(hv)
            .map_err(|_| LowerError::denied("invalid UTF-8 in header value"))?;
        let lk = hk_str.to_ascii_lowercase();
        fields.push(Field {
            name: idx,
            channel: CHANNEL_HEADER,
            value: lk.as_bytes().to_vec(),
        });
        idx += 1;
        fields.push(Field {
            name: idx,
            channel: CHANNEL_HEADER,
            value: hv_str.as_bytes().to_vec(),
        });
        idx += 1;
        if !headers_map.contains_key(&lk) {
            header_order.push(lk.clone());
        }
        headers_map.insert(lk, hv_str.to_owned());
    }
    let headers: Vec<(String, String)> = header_order
        .into_iter()
        .filter_map(|k| headers_map.remove(&k).map(|v| (k, v)))
        .collect();

    let approved = approved_origin_str(meta);
    let (approved_canon, _) = parse_absolute_http_base(approved)
        .map_err(|_| LowerError::denied("malformed canonical capability URL"))?;
    let Some(resolved_orig) = origin_by_id(input.cap_origin_id, meta) else {
        return Err(LowerError::denied(format!(
            "unapproved capability origin_id {}",
            input.cap_origin_id
        )));
    };
    let (resolved_canon, _) = parse_absolute_http_base(resolved_orig)
        .map_err(|_| LowerError::denied("malformed canonical capability URL"))?;
    if resolved_canon != approved_canon {
        return Err(LowerError::denied(format!(
            "capability origin_id {} ({resolved_canon}) does not match approved origin {approved_canon}",
            input.cap_origin_id
        )));
    }
    if let Some(ref cap_orig_s) = input.cap_origin_str
        && !cap_orig_s.is_empty()
        && cap_orig_s != &approved_canon
    {
        return Err(LowerError::denied(format!(
            "capability origin {cap_orig_s} does not match approved origin {approved_canon}"
        )));
    }
    if resolve_origin_id(&approved_canon, meta) != input.cap_origin_id {
        return Err(LowerError::denied(
            "constructed capability URL origin mismatch",
        ));
    }

    let mut canonical_url = format!("{approved_canon}/{}", encoded_path_segs.join("/"));
    if !qs.is_empty() {
        canonical_url.push('?');
        canonical_url.push_str(&qs);
    }

    enforce_budget_or_err(
        meta,
        &canonical_url,
        &headers,
        &fields,
        if input.has_body { input.body_len } else { 0 },
        "REQUEST_BUDGET_EXCEEDED: WASM capability request exceeds route request_bytes",
    )?;

    Ok(CanonicalLoweredRequest {
        origin_id: input.cap_origin_id,
        method_code: input.method_code,
        credentials_code: input.credentials_code,
        url: canonical_url,
        headers,
        fields,
        has_body: input.has_body,
        body_bytes: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Minimal panic-free RFC 8259 JSON parser (for Mode 2 Wire plan lowering)

#[derive(Clone, Debug)]
pub(crate) enum JsonVal<'a> {
    Null,
    Bool(bool),
    Number(&'a str),
    String(String),
    Array(&'a str),
    Object(Vec<(String, JsonVal<'a>)>, &'a str),
}

impl<'a> JsonVal<'a> {
    pub(crate) fn raw_slice(&self) -> Option<&'a str> {
        match self {
            JsonVal::Number(s) | JsonVal::Array(s) | JsonVal::Object(_, s) => Some(*s),
            _ => None,
        }
    }

    pub(crate) fn as_scalar_string(&self) -> Option<String> {
        match self {
            JsonVal::String(s) => Some(s.clone()),
            JsonVal::Number(n) => Some((*n).to_owned()),
            JsonVal::Bool(true) => Some("true".to_owned()),
            JsonVal::Bool(false) => Some("false".to_owned()),
            JsonVal::Null | JsonVal::Array(..) | JsonVal::Object(..) => None,
        }
    }

    pub(crate) fn to_json_bytes(&self) -> Vec<u8> {
        if let Some(raw) = self.raw_slice() {
            return raw.as_bytes().to_vec();
        }
        match self {
            JsonVal::Null => b"null".to_vec(),
            JsonVal::Bool(true) => b"true".to_vec(),
            JsonVal::Bool(false) => b"false".to_vec(),
            JsonVal::String(s) => encode_json_string(s).into_bytes(),
            JsonVal::Number(s) | JsonVal::Array(s) | JsonVal::Object(_, s) => s.as_bytes().to_vec(),
        }
    }
}

pub(crate) fn encode_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let v = c as u32;
                out.push_str("\\u00");
                out.push(hex_upper((v >> 4) as u8).to_ascii_lowercase());
                out.push(hex_upper((v & 0x0f) as u8).to_ascii_lowercase());
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl<'a> JsonVal<'a> {
    pub(crate) fn parse(src: &'a str) -> Result<Self, ()> {
        JsonParser::new(src).parse_root()
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Self> {
        json_object_get(self, key)
    }

    pub(crate) fn text(&self) -> Option<&str> {
        if let Self::String(s) = self {
            Some(s)
        } else {
            None
        }
    }

    pub(crate) fn uint(&self) -> Option<u32> {
        let Self::Number(s) = self else { return None };
        // Identity fields are exact. Never round a fractional token onto
        // another actor, effect or transaction, even near u32::MAX.
        let (base, exponent) = s.split_once(['e', 'E']).unwrap_or((s, "0"));
        let (whole, fraction) = base.split_once('.').unwrap_or((base, ""));
        let digits = whole.bytes().chain(fraction.bytes());
        if digits.clone().all(|b| matches!(b, b'0' | b'-')) {
            return Some(0);
        }
        let scale = exponent
            .parse::<i32>()
            .ok()?
            .checked_sub(i32::try_from(fraction.len()).ok()?)?;
        let keep = whole
            .len()
            .checked_add(fraction.len())?
            .checked_sub(scale.unsigned_abs() as usize * usize::from(scale < 0))?;
        let mut value = 0u32;
        for (i, digit) in digits.enumerate() {
            if i >= keep {
                if digit != b'0' {
                    return None;
                }
            } else {
                value = value
                    .checked_mul(10)?
                    .checked_add(u32::from(digit.checked_sub(b'0')?))?;
            }
        }
        value.checked_mul(10u32.checked_pow(scale.max(0) as u32)?)
    }

    /// Array slices come from parse_array, which already validated syntax and nesting.
    /// Visit one element at a time so the host cannot amplify a large array into a tree.
    pub(crate) fn each<E>(&self, mut visit: impl FnMut(Self) -> Result<(), E>) -> Result<(), E>
    where
        E: From<()>,
    {
        let Self::Array(s) = self else {
            return Err(().into());
        };
        let mut parser = JsonParser::new(s);
        loop {
            parser.pos += 1;
            parser.skip_ws();
            if parser.bytes.get(parser.pos) == Some(&b']') {
                return Ok(());
            }
            visit(parser.parse_value(1)?)?;
            parser.skip_ws();
            if parser.bytes.get(parser.pos) == Some(&b']') {
                return Ok(());
            }
        }
    }
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_root(&mut self) -> Result<JsonVal<'a>, ()> {
        self.skip_ws();
        let val = self.parse_value(0)?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(());
        }
        Ok(val)
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonVal<'a>, ()> {
        if depth > MAX_JSON_DEPTH {
            return Err(());
        }
        self.skip_ws();
        let &b = self.bytes.get(self.pos).ok_or(())?;
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonVal::String),
            b't' => self.expect_lit(b"true").map(|()| JsonVal::Bool(true)),
            b'f' => self.expect_lit(b"false").map(|()| JsonVal::Bool(false)),
            b'n' => self.expect_lit(b"null").map(|()| JsonVal::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(JsonVal::Number),
            _ => Err(()),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<(), ()> {
        let end = self.pos.checked_add(lit.len()).ok_or(())?;
        if self.bytes.get(self.pos..end) == Some(lit) {
            self.pos = end;
            Ok(())
        } else {
            Err(())
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, ()> {
        let end = self.pos.checked_add(4).ok_or(())?;
        if end > self.bytes.len() {
            return Err(());
        }
        let mut v = 0u16;
        for &b in &self.bytes[self.pos..end] {
            let d = from_hex_digit(b).ok_or(())?;
            v = (v << 4) | u16::from(d);
        }
        self.pos = end;
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(());
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(());
            }
            if b == b'\\' {
                self.pos += 1;
                let &esc = self.bytes.get(self.pos).ok_or(())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err(());
                            }
                            self.pos += 2;
                            let lo = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&lo) {
                                return Err(());
                            }
                            let cp = 0x10000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(lo) - 0xDC00);
                            out.push(char::from_u32(cp).ok_or(())?);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(());
                        } else {
                            out.push(char::from_u32(u32::from(code)).ok_or(())?);
                        }
                    }
                    _ => return Err(()),
                }
            } else {
                let ch = self.src[self.pos..].chars().next().ok_or(())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(())
    }

    fn parse_number(&mut self) -> Result<&'a str, ()> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.bytes.get(self.pos) {
            Some(&b'0') => self.pos += 1,
            Some(&(b'1'..=b'9')) => {
                self.pos += 1;
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(()),
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(&self.src[start..self.pos])
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonVal<'a>, ()> {
        let start = self.pos;
        self.pos += 1; // '['
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(&self.src[start..self.pos]));
        }
        loop {
            let _ = self.parse_value(depth)?;
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(&self.src[start..self.pos]));
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonVal<'a>, ()> {
        let start = self.pos;
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(entries, &self.src[start..self.pos]));
        }
        loop {
            self.skip_ws();
            let k = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(());
            }
            self.pos += 1;
            let v = self.parse_value(depth)?;
            entries.push((k, v));
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(entries, &self.src[start..self.pos]));
                }
                _ => return Err(()),
            }
        }
    }
}

fn json_object_get<'a, 'b>(val: &'b JsonVal<'a>, key: &str) -> Option<&'b JsonVal<'a>> {
    let JsonVal::Object(entries, _) = val else {
        return None;
    };
    // Match JS `JSON.parse` last-key-wins semantics if duplicate keys ever occur.
    entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

// ---------------------------------------------------------------------------
// Mode 2: Direct Wire / Neutral / Default route lowering

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireParamSpec {
    pub field: String,
    pub location: u8,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireBodySpec {
    pub field: Option<String>,
    pub nonempty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectWirePlan {
    pub path_template: String,
    pub parameters: Vec<WireParamSpec>,
    pub body: Option<WireBodySpec>,
    pub route_query_params: Vec<(String, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectRouteLowerInput {
    pub method_code: u8,
    pub credentials_code: u8,
    pub route_path: String,
    pub arg_json: Vec<u8>,
    pub emit_content_type: bool,
    pub wire_plan: Option<DirectWirePlan>,
}

pub fn lower_direct_route_request(
    input: &DirectRouteLowerInput,
    meta: &RouteMeta,
) -> Result<CanonicalLoweredRequest, LowerError> {
    if meta.local_only {
        return Err(LowerError::denied(
            "local-only capability has no transport authority",
        ));
    }
    if !is_valid_method_code(input.method_code) {
        return Err(LowerError::denied("invalid HTTP method code"));
    }

    let Some(wp) = input.wire_plan.as_ref() else {
        let has_body = input.method_code != METHOD_GET;
        let body_bytes = if has_body {
            if input.arg_json.is_empty() {
                b"{}".to_vec()
            } else {
                input.arg_json.clone()
            }
        } else {
            Vec::new()
        };
        let raw_headers: Vec<(Vec<u8>, Vec<u8>)> = if has_body && input.emit_content_type {
            vec![(b"content-type".to_vec(), b"application/json".to_vec())]
        } else {
            Vec::new()
        };
        let mut lowered = lower_raw_fetch_request(
            input.route_path.as_bytes(),
            input.method_code,
            input.credentials_code,
            has_body,
            body_bytes.len(),
            &raw_headers,
            meta,
            true,
        )?;
        lowered.body_bytes = body_bytes;
        return Ok(lowered);
    };

    // Wire plan lowering.
    let arg_str = if input.arg_json.is_empty() {
        "{}"
    } else {
        std::str::from_utf8(&input.arg_json)
            .map_err(|_| LowerError::protocol("malformed wire argument JSON"))?
    };
    let arg = JsonParser::new(arg_str)
        .parse_root()
        .map_err(|()| LowerError::protocol("malformed wire argument JSON"))?;

    let tpl = if wp.path_template.is_empty() {
        input.route_path.as_str()
    } else {
        wp.path_template.as_str()
    };

    let mut fields = Vec::new();
    let mut url_segs = Vec::new();
    let mut idx = 0usize;

    for seg in tpl.split('/').filter(|s| !s.is_empty()) {
        if let Some(param_name) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let Some(mapping) = wp
                .parameters
                .iter()
                .find(|p| p.location == WIRE_PARAM_PATH && p.name == param_name)
            else {
                return Err(LowerError::protocol(format!(
                    "missing wire path parameter {param_name}"
                )));
            };
            let Some(raw_val) = json_object_get(&arg, &mapping.field) else {
                return Err(LowerError::protocol(format!(
                    "missing wire path parameter {param_name}"
                )));
            };
            let Some(str_val) = raw_val.as_scalar_string() else {
                return Err(LowerError::protocol(format!(
                    "invalid wire path parameter {param_name}"
                )));
            };
            if !is_safe_wire_path_segment(str_val.as_bytes()) {
                return Err(LowerError::denied(format!(
                    "unsafe wire path segment for {param_name}"
                )));
            }
            fields.push(Field {
                name: idx,
                channel: CHANNEL_PATH,
                value: str_val.as_bytes().to_vec(),
            });
            idx += 1;
            url_segs.push(percent_encode_uri_component(str_val.as_bytes()));
        } else {
            fields.push(Field {
                name: idx,
                channel: CHANNEL_PATH,
                value: seg.as_bytes().to_vec(),
            });
            idx += 1;
            url_segs.push(percent_encode_uri_component(seg.as_bytes()));
        }
    }

    let mut qs = String::new();
    for p in &wp.parameters {
        if p.location != WIRE_PARAM_QUERY {
            continue;
        }
        let required = wp
            .route_query_params
            .iter()
            .find(|(name, _)| name == &p.name)
            .is_some_and(|(_, req)| *req);
        let raw_opt = json_object_get(&arg, &p.field);
        let scalar_opt: Option<String> = match raw_opt {
            None | Some(JsonVal::Null) => None,
            Some(v) => match v.as_scalar_string() {
                Some(s) => Some(s),
                None => {
                    return Err(LowerError::protocol(format!(
                        "invalid wire query parameter {}",
                        p.name
                    )));
                }
            },
        };
        if required {
            let Some(str_val) = scalar_opt else {
                return Err(LowerError::protocol(format!(
                    "missing required wire query parameter {}",
                    p.name
                )));
            };
            fields.push(Field {
                name: idx,
                channel: CHANNEL_QUERY,
                value: p.name.as_bytes().to_vec(),
            });
            idx += 1;
            fields.push(Field {
                name: idx,
                channel: CHANNEL_QUERY,
                value: str_val.as_bytes().to_vec(),
            });
            idx += 1;
            if !qs.is_empty() {
                qs.push('&');
            }
            encode_form_urlencoded_component(&mut qs, p.name.as_bytes());
            qs.push('=');
            encode_form_urlencoded_component(&mut qs, str_val.as_bytes());
        } else {
            let encoded_opt =
                wire::encode_optional_query_value(scalar_opt.as_ref().map(|s| s.as_bytes()));
            fields.push(Field {
                name: idx,
                channel: CHANNEL_QUERY,
                value: p.name.as_bytes().to_vec(),
            });
            idx += 1;
            fields.push(Field {
                name: idx,
                channel: CHANNEL_QUERY,
                value: encoded_opt,
            });
            idx += 1;
            if let Some(str_val) = scalar_opt {
                if !qs.is_empty() {
                    qs.push('&');
                }
                encode_form_urlencoded_component(&mut qs, p.name.as_bytes());
                qs.push('=');
                encode_form_urlencoded_component(&mut qs, str_val.as_bytes());
            }
        }
    }

    let mut has_body = false;
    let mut body_bytes = Vec::new();
    let mut headers = Vec::new();
    if input.method_code != METHOD_GET
        && let Some(body_plan) = wp.body.as_ref()
    {
        let selected: &JsonVal<'_> = if let Some(ref field_name) = body_plan.field {
            json_object_get(&arg, field_name).ok_or_else(|| {
                LowerError::protocol(format!("missing wire body field {field_name}"))
            })?
        } else {
            &arg
        };
        if body_plan.nonempty {
            let is_nonempty_obj = match selected {
                JsonVal::Object(entries, _) => !entries.is_empty(),
                _ => false,
            };
            if !is_nonempty_obj {
                return Err(LowerError::budget("empty wire body rejected"));
            }
        }
        has_body = true;
        body_bytes = selected.to_json_bytes();
        headers.push(("content-type".to_owned(), "application/json".to_owned()));
        fields.push(Field {
            name: idx,
            channel: CHANNEL_HEADER,
            value: b"content-type".to_vec(),
        });
        idx += 1;
        fields.push(Field {
            name: idx,
            channel: CHANNEL_HEADER,
            value: b"application/json".to_vec(),
        });
    }

    let approved = approved_origin_str(meta);
    let (approved_canon, _) = parse_absolute_http_base(approved)
        .map_err(|_| LowerError::denied("invalid canonical wire URL"))?;
    let mut canonical_url = format!("{approved_canon}/{}", url_segs.join("/"));
    if !qs.is_empty() {
        canonical_url.push('?');
        canonical_url.push_str(&qs);
    }
    let origin_id = resolve_origin_id(&approved_canon, meta);

    enforce_budget_or_err(
        meta,
        &canonical_url,
        &headers,
        &fields,
        if has_body { body_bytes.len() } else { 0 },
        "REQUEST_BUDGET_EXCEEDED: request exceeds route request_bytes",
    )?;

    Ok(CanonicalLoweredRequest {
        origin_id,
        method_code: input.method_code,
        credentials_code: input.credentials_code,
        url: canonical_url,
        headers,
        fields,
        has_body,
        body_bytes,
    })
}

// ---------------------------------------------------------------------------
// Response header measurement (`broker_measure_response_headers`)

pub fn measure_response_headers(
    is_wire_transport: bool,
    has_byte_limit: bool,
    max_resp_bytes: usize,
    max_headers: usize,
    raw_headers: &[(Vec<u8>, Vec<u8>)],
) -> ResponseHeaderBudgetOutput {
    if is_wire_transport {
        return ResponseHeaderBudgetOutput {
            ok: true,
            header_count: 0,
            header_bytes: 0,
            has_remaining: has_byte_limit,
            remaining_body_bytes: if has_byte_limit {
                u32::try_from(max_resp_bytes).unwrap_or(u32::MAX)
            } else {
                0
            },
            err_code: RESP_HDR_OK,
        };
    }

    let mut seen: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut header_count: usize = 0;
    let mut header_bytes: usize = 0;

    for (raw_k, raw_v) in raw_headers {
        let lower_k: Vec<u8> = raw_k.iter().map(u8::to_ascii_lowercase).collect();
        if lower_k.as_slice() == b"set-cookie" {
            continue;
        }
        let v = trim_http_whitespace(raw_v);
        if seen.insert(lower_k.clone()) {
            let Some(next_count) = header_count.checked_add(1) else {
                return ResponseHeaderBudgetOutput {
                    ok: false,
                    header_count: u32::MAX,
                    header_bytes: u32::try_from(header_bytes).unwrap_or(u32::MAX),
                    has_remaining: false,
                    remaining_body_bytes: 0,
                    err_code: RESP_HDR_COUNT_EXCEEDED,
                };
            };
            header_count = next_count;
            if header_count > max_headers {
                return ResponseHeaderBudgetOutput {
                    ok: false,
                    header_count: u32::try_from(header_count).unwrap_or(u32::MAX),
                    header_bytes: u32::try_from(header_bytes).unwrap_or(u32::MAX),
                    has_remaining: false,
                    remaining_body_bytes: 0,
                    err_code: RESP_HDR_COUNT_EXCEEDED,
                };
            }
            let Some(next_bytes) = header_bytes
                .checked_add(lower_k.len())
                .and_then(|n| n.checked_add(v.len()))
            else {
                return ResponseHeaderBudgetOutput {
                    ok: false,
                    header_count: u32::try_from(header_count).unwrap_or(u32::MAX),
                    header_bytes: u32::MAX,
                    has_remaining: false,
                    remaining_body_bytes: 0,
                    err_code: RESP_HDR_BYTES_EXCEEDED,
                };
            };
            header_bytes = next_bytes;
        } else {
            let Some(next_bytes) = header_bytes
                .checked_add(2)
                .and_then(|n| n.checked_add(v.len()))
            else {
                return ResponseHeaderBudgetOutput {
                    ok: false,
                    header_count: u32::try_from(header_count).unwrap_or(u32::MAX),
                    header_bytes: u32::MAX,
                    has_remaining: false,
                    remaining_body_bytes: 0,
                    err_code: RESP_HDR_BYTES_EXCEEDED,
                };
            };
            header_bytes = next_bytes;
        }

        if has_byte_limit && header_bytes > max_resp_bytes {
            return ResponseHeaderBudgetOutput {
                ok: false,
                header_count: u32::try_from(header_count).unwrap_or(u32::MAX),
                header_bytes: u32::try_from(header_bytes).unwrap_or(u32::MAX),
                has_remaining: false,
                remaining_body_bytes: 0,
                err_code: RESP_HDR_BYTES_EXCEEDED,
            };
        }
    }

    let remaining = if has_byte_limit {
        max_resp_bytes.saturating_sub(header_bytes)
    } else {
        0
    };
    ResponseHeaderBudgetOutput {
        ok: true,
        header_count: u32::try_from(header_count).unwrap_or(u32::MAX),
        header_bytes: u32::try_from(header_bytes).unwrap_or(u32::MAX),
        has_remaining: has_byte_limit,
        remaining_body_bytes: u32::try_from(remaining).unwrap_or(u32::MAX),
        err_code: RESP_HDR_OK,
    }
}

// ---------------------------------------------------------------------------
// Neutral stream-start rule matching (`broker_match_stream_start`)

pub fn match_stream_start_rules(
    resp_status: u32,
    resp_headers: &[(Vec<u8>, Vec<u8>)],
    rules: &[StreamStartRule],
) -> StreamStartMatchOutput {
    if resp_status > 65_535 {
        return StreamStartMatchOutput {
            matched: false,
            first_match_idx: 0,
            match_count: 0,
            has_hash_rules: false,
        };
    }

    // Normalize response headers identically to JS `normalizeResponseHeaders(..., true)`.
    let mut norm: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    for (raw_k, raw_v) in resp_headers {
        let lk: Vec<u8> = raw_k.iter().map(u8::to_ascii_lowercase).collect();
        if lk.as_slice() == b"set-cookie" {
            continue;
        }
        let v = trim_http_whitespace(raw_v);
        if let Some(existing) = norm.get_mut(&lk) {
            existing.extend_from_slice(b", ");
            existing.extend_from_slice(v);
        } else {
            norm.insert(lk, v.to_vec());
        }
    }

    let mut match_count: u32 = 0;
    let mut first_match_idx: u32 = 0;
    let mut has_hash_rules = false;

    for (idx, rule) in rules.iter().enumerate() {
        if !rule.valid_rule || !rule.headers_valid || rule.status != resp_status {
            continue;
        }
        if rule.completion_tag != COMPLETION_OK && rule.completion_tag != COMPLETION_END {
            continue;
        }
        let mut hdrs_ok = true;
        for (hk, hv) in &rule.headers {
            let lk: Vec<u8> = hk.iter().map(u8::to_ascii_lowercase).collect();
            if lk.as_slice() == b"set-cookie" {
                hdrs_ok = false;
                break;
            }
            if norm.get(&lk) != Some(hv) {
                hdrs_ok = false;
                break;
            }
        }
        if !hdrs_ok {
            continue;
        }
        if match_count == 0 {
            first_match_idx = u32::try_from(idx).unwrap_or(u32::MAX);
        }
        match_count = match_count.saturating_add(1);
        if rule.has_body_sha256 {
            has_hash_rules = true;
        }
    }

    let matched = match_count == 1 || (match_count > 1 && has_hash_rules);
    StreamStartMatchOutput {
        matched,
        first_match_idx,
        match_count,
        has_hash_rules,
    }
}

// ---------------------------------------------------------------------------
// Wire codecs & C-ABI dispatchers

fn decode_route_meta(dec: &mut TransportDecoder<'_>) -> Result<RouteMeta, i32> {
    let local_only = dec.read_bool()?;
    let transport = dec.read_u8()?;
    if transport > TRANSPORT_NEUTRAL {
        return Err(ERR_INVALID_TAG);
    }
    let has_stream_limits = dec.read_bool()?;
    let has_request_bytes = dec.read_bool()?;
    let request_bytes = dec.read_usize()?;
    let has_route_origin = dec.read_bool()?;
    let route_origin =
        String::from_utf8(dec.read_bytes_bounded(4096)?).map_err(|_| ERR_INVALID_TAG)?;
    let route_plan_origin = dec.read_usize()?;
    let page_origin =
        String::from_utf8(dec.read_bytes_bounded(4096)?).map_err(|_| ERR_INVALID_TAG)?;
    let page_href =
        String::from_utf8(dec.read_bytes_bounded(65_536)?).map_err(|_| ERR_INVALID_TAG)?;
    let origin_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
    let mut origins = Vec::with_capacity(origin_count.min(dec.remaining() / 8));
    for _ in 0..origin_count {
        let orig = String::from_utf8(dec.read_bytes_bounded(4096)?).map_err(|_| ERR_INVALID_TAG)?;
        let id = dec.read_usize()?;
        origins.push((orig, id));
    }
    Ok(RouteMeta {
        local_only,
        transport,
        has_stream_limits,
        has_request_bytes,
        request_bytes,
        has_route_origin,
        route_origin,
        route_plan_origin,
        page_origin,
        page_href,
        origins,
    })
}

fn encode_lower_result(res: Result<CanonicalLoweredRequest, LowerError>, out: &mut Vec<u8>) -> i32 {
    out.clear();
    match res {
        Ok(req) => {
            out.push(1);
            if push_u32(out, req.origin_id).is_err() {
                out.clear();
                return ERR_LIMIT_EXCEEDED;
            }
            out.push(req.method_code);
            out.push(req.credentials_code);
            if push_bytes(out, req.url.as_bytes()).is_err()
                || push_u32(out, req.headers.len()).is_err()
            {
                out.clear();
                return ERR_LIMIT_EXCEEDED;
            }
            for (k, v) in &req.headers {
                if push_bytes(out, k.as_bytes()).is_err() || push_bytes(out, v.as_bytes()).is_err()
                {
                    out.clear();
                    return ERR_LIMIT_EXCEEDED;
                }
            }
            if push_u32(out, req.fields.len()).is_err() {
                out.clear();
                return ERR_LIMIT_EXCEEDED;
            }
            for f in &req.fields {
                if push_u32(out, f.name).is_err() {
                    out.clear();
                    return ERR_LIMIT_EXCEEDED;
                }
                out.push(f.channel);
                if push_bytes(out, &f.value).is_err() {
                    out.clear();
                    return ERR_LIMIT_EXCEEDED;
                }
            }
            out.push(u8::from(req.has_body));
            if push_bytes(out, &req.body_bytes).is_err() {
                out.clear();
                return ERR_LIMIT_EXCEEDED;
            }
            1
        }
        Err(err) => {
            out.push(0);
            out.push(err.kind);
            if push_bytes(out, err.message.as_bytes()).is_err() {
                out.clear();
                return ERR_LIMIT_EXCEEDED;
            }
            0
        }
    }
}

pub fn dispatch_lower_transport_request(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    if bytes.len() > MAX_TRANSPORT_INPUT_BYTES {
        return ERR_LIMIT_EXCEEDED;
    }
    let mut dec = TransportDecoder::new(bytes);
    let mode = match dec.read_u8() {
        Ok(m) => m,
        Err(code) => return code,
    };
    let meta = match decode_route_meta(&mut dec) {
        Ok(m) => m,
        Err(code) => return code,
    };

    let result = match mode {
        LOWER_MODE_RAW_FETCH => {
            let decoded: Result<_, i32> = (|| {
                let raw_url = dec.read_slice_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                let method_code = dec.read_u8()?;
                let credentials_code = dec.read_u8()?;
                let has_body = dec.read_bool()?;
                let body_len = dec.read_usize()?;
                let check_budget = dec.read_bool()?;
                let h_count = dec.read_count(MAX_TRANSPORT_HEADERS)?;
                let mut hdrs = Vec::with_capacity(h_count.min(dec.remaining() / 8));
                for _ in 0..h_count {
                    let k = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                    let v = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                    hdrs.push((k, v));
                }
                dec.finish()?;
                Ok((
                    raw_url,
                    method_code,
                    credentials_code,
                    has_body,
                    body_len,
                    check_budget,
                    hdrs,
                ))
            })();
            match decoded {
                Ok((
                    raw_url,
                    method_code,
                    credentials_code,
                    has_body,
                    body_len,
                    check_budget,
                    hdrs,
                )) => lower_raw_fetch_request(
                    raw_url,
                    method_code,
                    credentials_code,
                    has_body,
                    body_len,
                    &hdrs,
                    &meta,
                    check_budget,
                ),
                Err(code) => return code,
            }
        }
        LOWER_MODE_WASM_CAP => {
            let decoded: Result<WasmCapLowerInput, i32> = (|| {
                let method_code = dec.read_u8()?;
                let cap_origin_id = dec.read_usize()?;
                let has_cap_origin = dec.read_bool()?;
                let cap_origin_str = if has_cap_origin {
                    Some(
                        String::from_utf8(dec.read_bytes_bounded(4096)?)
                            .map_err(|_| ERR_INVALID_TAG)?,
                    )
                } else {
                    None
                };
                let credentials_code = dec.read_u8()?;
                let has_body = dec.read_bool()?;
                let body_len = dec.read_usize()?;

                let seg_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
                let mut path_segments = Vec::with_capacity(seg_count.min(dec.remaining() / 4));
                for _ in 0..seg_count {
                    path_segments.push(dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?);
                }

                let q_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
                let mut query_pairs = Vec::with_capacity(q_count.min(dec.remaining() / 5));
                for _ in 0..q_count {
                    let k = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                    let present = dec.read_bool()?;
                    let v = if present {
                        Some(dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?)
                    } else {
                        None
                    };
                    query_pairs.push((k, v));
                }

                let h_count = dec.read_count(MAX_TRANSPORT_HEADERS)?;
                let mut header_pairs = Vec::with_capacity(h_count.min(dec.remaining() / 8));
                for _ in 0..h_count {
                    let k = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                    let v = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                    header_pairs.push((k, v));
                }

                let rq_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
                let mut route_query_params = Vec::with_capacity(rq_count.min(dec.remaining() / 5));
                for _ in 0..rq_count {
                    let name = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                    let required = dec.read_bool()?;
                    route_query_params.push((name, required));
                }
                dec.finish()?;
                Ok(WasmCapLowerInput {
                    method_code,
                    cap_origin_id,
                    cap_origin_str,
                    credentials_code,
                    has_body,
                    body_len,
                    path_segments,
                    query_pairs,
                    header_pairs,
                    route_query_params,
                })
            })();
            match decoded {
                Ok(input) => lower_wasm_cap_request(&input, &meta),
                Err(code) => return code,
            }
        }
        LOWER_MODE_DIRECT_ROUTE => {
            let decoded: Result<DirectRouteLowerInput, i32> = (|| {
                let method_code = dec.read_u8()?;
                let credentials_code = dec.read_u8()?;
                let route_path = String::from_utf8(dec.read_bytes_bounded(65_536)?)
                    .map_err(|_| ERR_INVALID_TAG)?;
                let arg_json = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                let emit_content_type = dec.read_bool()?;
                let has_wire_plan = dec.read_bool()?;
                let wire_plan = if has_wire_plan {
                    let path_template = String::from_utf8(dec.read_bytes_bounded(65_536)?)
                        .map_err(|_| ERR_INVALID_TAG)?;
                    let p_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
                    let mut parameters = Vec::with_capacity(p_count.min(dec.remaining() / 9));
                    for _ in 0..p_count {
                        let field = String::from_utf8(dec.read_bytes_bounded(4096)?)
                            .map_err(|_| ERR_INVALID_TAG)?;
                        let location = dec.read_u8()?;
                        if location > WIRE_PARAM_QUERY {
                            return Err(ERR_INVALID_TAG);
                        }
                        let name = String::from_utf8(dec.read_bytes_bounded(4096)?)
                            .map_err(|_| ERR_INVALID_TAG)?;
                        parameters.push(WireParamSpec {
                            field,
                            location,
                            name,
                        });
                    }
                    let has_body_plan = dec.read_bool()?;
                    let body = if has_body_plan {
                        let has_field = dec.read_bool()?;
                        let field = if has_field {
                            Some(
                                String::from_utf8(dec.read_bytes_bounded(4096)?)
                                    .map_err(|_| ERR_INVALID_TAG)?,
                            )
                        } else {
                            None
                        };
                        let nonempty = dec.read_bool()?;
                        Some(WireBodySpec { field, nonempty })
                    } else {
                        None
                    };
                    let rq_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
                    let mut route_query_params =
                        Vec::with_capacity(rq_count.min(dec.remaining() / 5));
                    for _ in 0..rq_count {
                        let name = String::from_utf8(dec.read_bytes_bounded(4096)?)
                            .map_err(|_| ERR_INVALID_TAG)?;
                        let required = dec.read_bool()?;
                        route_query_params.push((name, required));
                    }
                    Some(DirectWirePlan {
                        path_template,
                        parameters,
                        body,
                        route_query_params,
                    })
                } else {
                    None
                };
                dec.finish()?;
                Ok(DirectRouteLowerInput {
                    method_code,
                    credentials_code,
                    route_path,
                    arg_json,
                    emit_content_type,
                    wire_plan,
                })
            })();
            match decoded {
                Ok(input) => lower_direct_route_request(&input, &meta),
                Err(code) => return code,
            }
        }
        _ => return ERR_INVALID_TAG,
    };

    encode_lower_result(result, out)
}

pub fn dispatch_check_request_budget(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    if bytes.len() > MAX_TRANSPORT_INPUT_BYTES {
        return ERR_LIMIT_EXCEEDED;
    }
    let mut dec = TransportDecoder::new(bytes);
    // The 6C credential path requests an additional base charge and
    // unbounded flag. Keep the 6B single-byte result for ordinary inputs.
    let mut charge = false;
    let parsed: Result<RequestBudgetInput, i32> = (|| {
        let tag = dec.read_u8()?;
        charge = cfg!(feature = "candidate-host") && tag & 0x80 != 0;
        let transport = if charge { tag & 0x7f } else { tag };
        if transport > TRANSPORT_NEUTRAL {
            return Err(ERR_INVALID_TAG);
        }
        let local_only = dec.read_bool()?;
        let has_stream_limits = dec.read_bool()?;
        let has_request_bytes = dec.read_bool()?;
        if charge && !has_request_bytes {
            return Err(ERR_INVALID_TAG);
        }
        let request_bytes = dec.read_usize()?;
        let url = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
        let header_bytes = dec.read_usize()?;
        let field_value_bytes = dec.read_usize()?;
        let body_bytes = dec.read_usize()?;
        dec.finish()?;
        Ok(RequestBudgetInput {
            transport,
            local_only,
            has_stream_limits,
            has_request_bytes,
            request_bytes,
            url,
            header_bytes,
            field_value_bytes,
            body_bytes,
        })
    })();
    let input = match parsed {
        Ok(v) => v,
        Err(code) => return code,
    };
    if !check_request_byte_budget(&input) {
        out.push(0);
        return 0;
    }
    out.push(1);
    if charge {
        let Some(base) = request_base_bytes(&input).and_then(|n| u32::try_from(n).ok()) else {
            out[0] = 0;
            return 0;
        };
        out.extend_from_slice(&base.to_le_bytes());
        out.push(u8::from(unbounded_request(&input)));
    }
    1
}

type RawHeaderPairs = Vec<(Vec<u8>, Vec<u8>)>;
type DecodedMeasureHeaders = (bool, bool, usize, usize, RawHeaderPairs);
type DecodedStreamStart = (u32, RawHeaderPairs, Vec<StreamStartRule>);

pub fn dispatch_measure_response_headers(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    if bytes.len() > MAX_TRANSPORT_INPUT_BYTES {
        return ERR_LIMIT_EXCEEDED;
    }
    let mut dec = TransportDecoder::new(bytes);
    let parsed: Result<DecodedMeasureHeaders, i32> = (|| {
        let is_wire = dec.read_bool()?;
        let has_byte_limit = dec.read_bool()?;
        let max_resp_bytes = dec.read_usize()?;
        let max_headers = dec.read_usize()?;
        let h_count = dec.read_count(MAX_TRANSPORT_HEADERS)?;
        let mut headers = Vec::with_capacity(h_count.min(dec.remaining() / 8));
        for _ in 0..h_count {
            let k = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
            let v = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
            headers.push((k, v));
        }
        dec.finish()?;
        Ok((
            is_wire,
            has_byte_limit,
            max_resp_bytes,
            max_headers,
            headers,
        ))
    })();
    let (is_wire, has_byte_limit, max_resp_bytes, max_headers, headers) = match parsed {
        Ok(v) => v,
        Err(code) => return code,
    };
    let res = measure_response_headers(
        is_wire,
        has_byte_limit,
        max_resp_bytes,
        max_headers,
        &headers,
    );
    out.reserve(15);
    out.push(u8::from(res.ok));
    out.extend_from_slice(&res.header_count.to_le_bytes());
    out.extend_from_slice(&res.header_bytes.to_le_bytes());
    out.push(u8::from(res.has_remaining));
    out.extend_from_slice(&res.remaining_body_bytes.to_le_bytes());
    out.push(res.err_code);
    i32::from(res.ok)
}

pub fn dispatch_match_stream_start(bytes: &[u8], out: &mut Vec<u8>) -> i32 {
    out.clear();
    if bytes.len() > MAX_TRANSPORT_INPUT_BYTES {
        return ERR_LIMIT_EXCEEDED;
    }
    let mut dec = TransportDecoder::new(bytes);
    let parsed: Result<DecodedStreamStart, i32> = (|| {
        let resp_status = dec.read_u32()?;
        let rh_count = dec.read_count(MAX_TRANSPORT_HEADERS)?;
        let mut resp_headers = Vec::with_capacity(rh_count.min(dec.remaining() / 8));
        for _ in 0..rh_count {
            let k = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
            let v = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
            resp_headers.push((k, v));
        }
        let rule_count = dec.read_count(MAX_TRANSPORT_ITEMS)?;
        let mut rules = Vec::with_capacity(rule_count.min(dec.remaining() / 12));
        for _ in 0..rule_count {
            let valid_rule = dec.read_bool()?;
            let status = dec.read_u32()?;
            let has_body_sha256 = dec.read_bool()?;
            let completion_tag = dec.read_u8()?;
            let headers_valid = dec.read_bool()?;
            let h_count = dec.read_count(MAX_TRANSPORT_HEADERS)?;
            let mut headers = Vec::with_capacity(h_count.min(dec.remaining() / 8));
            for _ in 0..h_count {
                let k = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                let v = dec.read_bytes_bounded(MAX_TRANSPORT_INPUT_BYTES)?;
                headers.push((k, v));
            }
            rules.push(StreamStartRule {
                valid_rule,
                status,
                has_body_sha256,
                completion_tag,
                headers_valid,
                headers,
            });
        }
        dec.finish()?;
        Ok((resp_status, resp_headers, rules))
    })();
    let (resp_status, resp_headers, rules) = match parsed {
        Ok(v) => v,
        Err(code) => return code,
    };
    let res = match_stream_start_rules(resp_status, &resp_headers, &rules);
    out.reserve(10);
    out.push(u8::from(res.matched));
    out.extend_from_slice(&res.first_match_idx.to_le_bytes());
    out.extend_from_slice(&res.match_count.to_le_bytes());
    out.push(u8::from(res.has_hash_rules));
    i32::from(res.matched)
}
